//! 群聊调度：判断谁来回复，按顺序启动成员回复，并在成员会话里确认最终回复后发回群里。
//!
//! 每位成员一次只处理一项回复；成员回复走与私聊相同的 `ask_ai` 通道（原生通道不降级、不换会话）。
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

use super::butler_group::{changed, database, roster, sync_roster, RosterEntry};
use super::butler_group_router::Plan;
use crate::db::butler_group::{self as group, Evidence, Outcome};

pub(crate) mod context;
mod interjection;

static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

pub fn wake() {
    WAKE.notify_one();
}

/// 执行已经空闲、却还找不到最终回复时，再等这么久才判定失败（工具轮次之间会有短暂空闲）。
const IDLE_GRACE: Duration = Duration::from_secs(15);

#[derive(Default)]
struct Runtime {
    routing: HashSet<(i64, i64)>,
    dispatching: HashSet<i64>,
    checking: HashMap<i64, Option<i64>>,
    idle: HashMap<i64, Instant>,
    unowned: HashMap<i64, (u64, Vec<i64>, Instant)>,
}

type Shared = Arc<Mutex<Runtime>>;

fn lock(state: &Shared) -> MutexGuard<'_, Runtime> {
    state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 调度任务结束（包括出错或 panic）时释放占位，避免同一条消息或同一次回复被永久卡住。
struct Release {
    state: Shared,
    routing: Option<(i64, i64)>,
    turn: Option<i64>,
}

impl Drop for Release {
    fn drop(&mut self) {
        let mut runtime = lock(&self.state);
        if let Some(key) = self.routing {
            runtime.routing.remove(&key);
        }
        if let Some(turn) = self.turn {
            runtime.dispatching.remove(&turn);
        }
        drop(runtime);
        wake();
    }
}

// 只有活动标记、未结束的工具和执行者连续不匹配时才开始计时。
// 模型正常运行或正在等待用户时没有时长上限。
fn activity_busy(state: &Shared, conversation: i64, reported: Option<(u64, &[i64])>, live: bool, now: Instant) -> bool {
    let mut runtime = lock(state);
    let Some((revision, calls)) = reported.filter(|_| !live) else {
        runtime.unowned.remove(&conversation);
        return live;
    };
    let entry = runtime.unowned.entry(conversation).or_insert_with(|| (revision, calls.to_vec(), now));
    if entry.0 != revision || entry.1 != calls {
        *entry = (revision, calls.to_vec(), now);
    }
    now.duration_since(entry.2) < IDLE_GRACE
}

async fn has_live_owner(app: &AppHandle, conversation: i64) -> anyhow::Result<bool> {
    Ok(app.state::<crate::state::message_token::MessageTokenManager>().has_running_task(conversation).await
        || super::ai_api::native_queue::bound_turn_active(app, conversation).await?
        || crate::mcp::execution_api::continuation_running(conversation).await
        || super::butler_peer::has_pending_interaction(app, conversation).await
        || app.state::<super::ai::acp::AcpElicitationState>().has_pending_request_for_conversation(conversation).await
        || !app.state::<crate::mcp::builtin_mcp::interaction::InteractionState>()
            .list_preview_code_requests_for_conversation(conversation).await.is_empty()
        || crate::vault::approval::pending_conversation_ids().contains(&conversation))
}

fn unfinished_calls(conn: &rusqlite::Connection, conversation: i64) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare("SELECT id FROM mcp_tool_call WHERE conversation_id=?1
        AND status IN ('pending','executing') ORDER BY id")?;
    let rows = stmt.query_map([conversation], |r| r.get(0))?;
    rows.collect()
}

fn abandon_unowned_calls(conn: &mut rusqlite::Connection, conversation: i64, ids: &[i64]) -> anyhow::Result<bool> {
    // 先拿数据库写锁，避免等待 SQLite 时占用所有会话的本机执行登记表。
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if unfinished_calls(&tx, conversation)? != ids { return Ok(false); }
    crate::mcp::execution_api::with_local_tool_activity(|active| {
        let held = super::approval_attention::list_held_tool_call_ids(conversation);
        if ids.iter().any(|id| active.contains(id) || held.contains(id)) {
            return Ok(false);
        }
        tx.execute("UPDATE mcp_tool_call SET status='failed',finished_time=CURRENT_TIMESTAMP,
            error='群聊工具调用已失去执行者，结果无法确认，未自动重试'
            WHERE conversation_id=?1 AND status IN ('pending','executing') AND id IN (SELECT value FROM json_each(?2))",
            rusqlite::params![conversation, serde_json::to_string(ids)?])?;
        tx.commit()?;
        Ok(true)
    })
}

pub(super) async fn reconcile_stopped_queue(app: &AppHandle, conversation: i64) -> anyhow::Result<()> {
    // 与新输入的写入、执行句柄登记互斥。用户已明确停止排队，只清理没有执行者的记录。
    let _admission = super::butler_peer::admit_turn(conversation).await;
    reconcile_activity(app, None, conversation).await?;
    Ok(())
}

async fn reconcile_activity(app: &AppHandle, poll: Option<&Shared>, conversation: i64) -> anyhow::Result<bool> {
    use crate::db::mcp_db::MCPDatabase;
    if has_live_owner(app, conversation).await? {
        if let Some(state) = poll { lock(state).unowned.remove(&conversation); }
        return Ok(true);
    }
    let manager = app.state::<crate::state::activity_state::ConversationActivityManager>();
    let focus = manager.get_runtime_state(conversation).await;
    let calls = unfinished_calls(&MCPDatabase::new(app)?.conn, conversation)?;
    let held = super::approval_attention::list_held_tool_call_ids(conversation);
    let live = calls.iter().any(|id| held.contains(id))
        || crate::mcp::tool_review::any_under_review(&calls).await
        || crate::mcp::execution_api::with_local_tool_activity(|active| calls.iter().any(|id| active.contains(id)));
    let reported = (focus.is_running || !calls.is_empty()).then_some((focus.revision, calls.as_slice()));
    if let Some(state) = poll {
        if activity_busy(state, conversation, reported, live, Instant::now()) { return Ok(true); }
    } else if live {
        return Ok(true);
    }
    if reported.is_some() {
        if has_live_owner(app, conversation).await?
            || crate::mcp::tool_review::any_under_review(&calls).await
            || manager.get_runtime_state(conversation).await.revision != focus.revision {
            return Ok(true);
        }
        if !calls.is_empty() {
            let worker = app.clone();
            let confirmed = calls.clone();
            let cleared = tokio::task::spawn_blocking(move || {
                abandon_unowned_calls(&mut MCPDatabase::new(&worker)?.conn, conversation, &confirmed)
            }).await??;
            if !cleared { return Ok(true); }
        }
        manager.clear_stale_group_focus(app, conversation, focus.revision).await;
        if let Some(state) = poll { lock(state).unowned.remove(&conversation); }
        tracing::warn!(conversation, ?calls, "reconciled abandoned group activity");
    }
    Ok(false)
}

async fn settle(app: &AppHandle, state: &Shared, turn: group::Turn) -> anyhow::Result<()> {
    if lock(state).dispatching.contains(&turn.id) {
        return Ok(());
    }
    let snapshot = turn.clone();
    let (evidence, conversation, receipts) = database(app, "确认回复", move |conn| {
        Ok((group::evidence(conn, &snapshot)?, group::member(conn, snapshot.member_id)?.conversation_id,
            crate::db::group_apps::confirm_input(conn,snapshot.id)?))
    }).await.map_err(anyhow::Error::msg)?;
    if receipts>0 {
        let _ = tauri::Emitter::emit(app,"group_receipts_changed",turn.group_id);
        crate::sync::schedule_sync_after_local_change(app);
    }
    let working = reconcile_activity(app, Some(state), conversation).await?;
    if !working && evidence == Evidence::Pending && turn.input_message_id.is_some() {
        // A declined/skipped tool batch may have no generic continuation. Its
        // recorded output can still be used to resume the group's original work.
        let id = turn.id;
        let resumed = database(app, "检查工具结束后的插话", move |conn| {
            group::interjection::resume_idle_tools(conn, id)
        }).await.map_err(anyhow::Error::msg)?;
        if resumed { changed(app, turn.group_id); return Ok(()); }
    }
    let outcome = match evidence {
        Evidence::Failed(reason) => Some(Outcome::Failed(reason)),
        Evidence::Answer(body) if !working => Some(Outcome::Reply(body)),
        Evidence::Silent if !working => Some(Outcome::Silent),
        _ if working => {
            lock(state).idle.remove(&turn.id);
            None
        }
        _ => {
            let since = *lock(state).idle.entry(turn.id).or_insert_with(Instant::now);
            (since.elapsed() >= IDLE_GRACE).then(|| Outcome::Failed(format!(
                "执行已经结束，但没有找到可以发到群里的最终回复（会话 #{conversation}，回复 #{}）；没有自动重试", turn.id)))
        }
    };
    let Some(outcome) = outcome else { return Ok(()) };
    lock(state).idle.remove(&turn.id);
    let id = turn.id;
    let finished = database(app, "公开回复", move |conn| group::finish_turn(conn, id, outcome)).await.map_err(anyhow::Error::msg)?;
    if let Some(finished) = finished {
        changed(app, turn.group_id);
        if let Some(message) = finished.reply {
            use tauri::Manager;
            let state = app.state::<crate::FeatureConfigState>();
            let config = state.config_feature_map.lock().await;
            super::ai::agent_completion::notify_butler_reply(app, turn.group_id, &message.sender_name, &message.body, &config);
        }
    }
    Ok(())
}

/// 不需要调度模型就能确定的情况，以及需要调度模型时已经确定的名单。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Routing {
    Plan(Plan),
    /// 交给调度模型：`Some` 表示名单已由用户点名确定，只判断是否需要多轮讨论。
    Ask(Option<Vec<i64>>),
}

/// 谁来回复：@ 一位成员就由他回复；@ 多位（含 @所有人）时这些人同时回复，由调度判断是否需要多轮讨论；
/// 引用成员消息时由原作者回复；只有一位成员时由他回复；其余交给调度模型。
pub(super) fn quick_route(message: &group::Message, members: &[group::Member], quoted: Option<&group::Message>) -> Routing {
    let single = |id: i64| Routing::Plan(Plan { responders: vec![id], rounds: 1 });
    let mentioned = group::parse_mentions(&message.body, members);
    if mentioned.len() == 1 {
        return single(mentioned[0]);
    }
    if mentioned.len() > 1 {
        return Routing::Ask(Some(mentioned));
    }
    if let Some(quote) = quoted {
        let author = members.iter().find(|member| Some(member.id) == quote.sender_member
            || (Some(member.assistant_id) == quote.sender_assistant && quote.seq > member.joined_after));
        if let Some(author) = author {
            return single(author.id);
        }
    }
    if members.len() == 1 {
        return single(members[0].id);
    }
    Routing::Ask(None)
}

async fn decide(app: &AppHandle, message: &group::Message) -> Result<Plan, String> {
    let roster = roster(app).await?;
    sync_roster(app, message.group_id, &roster).await?;
    let (group_id, seq, reply_to) = (message.group_id, message.seq, message.reply_to);
    let (room, members, recent, quoted) = database(app, "读取调度资料", move |conn| {
        Ok((group::get(conn, group_id)?, group::active_members(conn, group_id)?,
            group::message_page(conn, group_id, Some(seq + 1), 30, false)?,
            reply_to.map(|s| group::message(conn, group_id, s)).transpose()?))
    }).await?;
    if members.is_empty() {
        return Err("群里已经没有成员，请先邀请助手".into());
    }
    match quick_route(message, &members, quoted.as_ref()) {
        Routing::Plan(plan) => Ok(plan),
        Routing::Ask(fixed) => super::butler_group_router::choose(app, group_id, &room.name, &members, &roster, &recent, message,
            fixed.as_deref()).await,
    }
}

fn route(app: &AppHandle, state: &Shared, message: group::Message) {
    let key = (message.group_id, message.seq);
    if !lock(state).routing.insert(key) {
        return;
    }
    let app = app.clone();
    let release = Release { state: state.clone(), routing: Some(key), turn: None };
    tauri::async_runtime::spawn(async move {
        let _release = release;
        let (group_id, seq) = key;
        let result = match decide(&app, &message).await {
            Ok(plan) => database(&app, "安排回复", move |conn| group::route(conn, group_id, seq, &plan.responders, plan.rounds).map(|_| ())).await,
            Err(reason) => Err(reason),
        };
        if let Err(reason) = result {
            if let Err(error) = database(&app, "记录调度失败", move |conn| group::fail_route(conn, group_id, seq, &reason).map(|_| ())).await {
                tracing::error!(group_id, seq, %error, "failed to record group routing failure");
            }
        }
        changed(&app, group_id);
    });
}

fn turn_situation(turn: &group::Turn, peers: &[String]) -> Option<String> {
    let together = (!peers.is_empty()).then(|| format!("{} 也在同时回复，你看不到他们正在写的内容，只说你自己的看法。", peers.join("、")));
    if turn.rounds <= 1 {
        return together.map(|text| format!("本轮：{text}"));
    }
    let guidance = if turn.round == 1 {
        format!("先亮出你的观点或想法，之后还可以互相接话。{}", together.unwrap_or_default())
    } else if turn.round < turn.rounds {
        "顺着大家刚说的内容自然回应，可以赞同、补充、反对或追问，不用把自己的话从头再讲一遍。没有新内容就只回复 [[NO_REPLY]]。".into()
    } else {
        "这是最后一轮：回应还没聊透的分歧或补充最后想法，尽量收拢出结果；已经一致或没有新内容就只回复 [[NO_REPLY]]。".into()
    };
    Some(format!("讨论：第 {}/{} 轮。{guidance}", turn.round, turn.rounds))
}

/// 按本成员会话实际回放历史增量组装 `<group_chat>`：
/// 固定群规则已写入系统提示词，首次、成员/群名变化、压缩/重开后或存在本轮讨论/并行情况时才附带。
fn context_prefix_for_history(
    room: &group::Group,
    me: &group::Member,
    members: &[group::Member],
    roster: &HashMap<i64, RosterEntry>,
    turn: &group::Turn,
    peers: &[String],
    replayed: &[(&str, &str)],
    is_native_agent: bool,
) -> Option<String> {
    let snapshot = context::GroupStateSnapshot::from_group(room, me, members, roster);
    let situation = turn_situation(turn, peers);
    context::build_group_context_block(&snapshot, situation.as_deref(), replayed, is_native_agent)
}

async fn dispatch(app: &AppHandle, turn: &group::Turn, member: &group::Member, room: &group::Group, input: String, attachment_ids: Vec<i64>, peers: Vec<String>) -> Result<(), String> {
    let roster = roster(app).await?;
    let group_id = room.id;
    let members = database(app, "读取成员", move |conn| group::active_members(conn, group_id)).await?;
    let conversation_id = member.conversation_id;
    let assistant_id = member.assistant_id;
    let app_for_history = app.clone();
    let (replayed, is_native_agent) = tokio::task::spawn_blocking(move || -> Result<(Vec<(String, String)>, bool), String> {
        let db = crate::db::conversation_db::ConversationDatabase::new(&app_for_history)
            .map_err(|e| format!("打开会话数据库失败：{e}"))?;
        let replayed = super::ai_api::replay_history_for_context(&db, conversation_id)
            .map_err(|e| format!("读取成员会话历史失败：{e}"))?;
        let is_native = crate::db::assistant_db::AssistantDatabase::new(&app_for_history)
            .ok()
            .and_then(|adb| adb.get_assistant(assistant_id).ok())
            .is_some_and(|a| a.assistant_type == Some(4));
        Ok((replayed, is_native))
    })
    .await
    .map_err(|e| format!("读取群成员上下文历史调度失败：{e}"))??;
    let replayed_refs: Vec<(&str, &str)> = replayed.iter().map(|(k, c)| (k.as_str(), c.as_str())).collect();
    let prefix = context_prefix_for_history(room, member, &members, &roster, turn, &peers, &replayed_refs, is_native_agent);
    let window = super::butler_api::resolve_or_create_butler_execution_window(app)?;
    let result = super::ai_api::ask_ai(app.clone(), app.state(), app.state(), app.state(), app.state(), app.state(), window,
        super::ai::types::AiRequest {
            conversation_id: member.conversation_id.to_string(), assistant_id: member.assistant_id, prompt: input,
            model: None, override_model_id: None, temperature: None, top_p: None, max_tokens: None, stream: Some(true),
            attachment_list: Some(attachment_ids), quote: None, butler_intent: None, client_request_id: None, butler_goal_revision: None, initial_workspaces: None,
        },
        None, None, None, prefix, Some(format!("butler_group/{}", turn.id))).await
        .map_err(|e| format!("{e}"))?;
    match result.error_message {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

async fn start(app: &AppHandle, state: &Shared, turn: group::Turn) -> anyhow::Result<()> {
    if lock(state).dispatching.contains(&turn.id) {
        return Ok(());
    }
    let member_id = turn.member_id;
    let conversation = database(app, "读取成员", move |conn| Ok(group::member(conn, member_id)?.conversation_id))
        .await.map_err(anyhow::Error::msg)?;
    // 上一轮被停止后执行可能还在收尾，等它真正空闲再开始，避免与旧执行交错。
    if reconcile_activity(app, Some(state), conversation).await? {
        return Ok(());
    }
    let id = turn.id;
    let started = database(app, "开始回复", move |conn| group::start_turn(conn, id)).await.map_err(anyhow::Error::msg)?;
    let (turn, member, room, input, attachment_ids, peers) = match started {
        group::Start::Run { turn, member, group, input, attachment_ids, peers } => (turn, member, group, input, attachment_ids, peers),
        group::Start::Review(review) => {
            let worker = app.clone();
            let group_id = turn.group_id;
            lock(state).dispatching.insert(id);
            let release = Release { state: state.clone(), routing: None, turn: Some(id) };
            tauri::async_runtime::spawn(async move {
                let _release = release;
                let verdict = super::butler_group_router::review_relay(&worker, group_id, &review).await;
                if let Err(error) = database(&worker, "记录接力审核", move |conn| group::finish_relay_review(conn, id, verdict)).await {
                    tracing::error!(group_id, turn = id, %error, "failed to save relay review");
                }
                changed(&worker, group_id);
            });
            return Ok(());
        }
        group::Start::Skipped => {
            changed(app, turn.group_id);
            return Ok(());
        }
    };
    lock(state).dispatching.insert(turn.id);
    changed(app, room.id);
    let (id, group_id, conversation) = (turn.id, room.id, member.conversation_id);
    let worker = app.clone();
    let release = Release { state: state.clone(), routing: None, turn: Some(turn.id) };
    // 和管家派发任务一样在大栈线程上驱动 ask_ai：原生通道会在这里跑完整轮次，工具调用还会再进入 ask_ai，
    // debug 构建下这些 future 很深，tokio 工作线程默认 2MB 栈会溢出。
    let spawned = crate::utils::async_thread::spawn_async_thread("aipp-group-turn", move || async move {
        let _release = release;
        if let Err(error) = dispatch(&worker, &turn, &member, &room, input, attachment_ids, peers).await {
            record_failure(&worker, id, room.id, format!("{error}（会话 #{}，回复 #{id}）", member.conversation_id)).await;
        }
    });
    if let Err(error) = spawned {
        record_failure(app, id, group_id, format!("启动回复线程失败：{error}（会话 #{conversation}，回复 #{id}）")).await;
    }
    Ok(())
}

async fn record_failure(app: &AppHandle, id: i64, group_id: i64, reason: String) {
    if let Err(save) = database(app, "记录回复失败", move |conn| group::finish_turn(conn, id, Outcome::Failed(reason)).map(|_| ())).await {
        tracing::error!(turn = id, error = %save, "failed to record group dispatch failure");
    }
    changed(app, group_id);
}

struct CheckGuard {
    state: Shared,
    id: i64,
    pending: Option<i64>,
}

impl Drop for CheckGuard {
    fn drop(&mut self) {
        if lock(&self.state).checking.remove(&self.id).flatten() > self.pending { wake(); }
    }
}

async fn tick(app: &AppHandle, state: &Shared) -> anyhow::Result<()> {
    // 关闭管家只阻止新的回复；已经开始的回复照常结算。
    let running = database(app, "读取进行中的回复", |conn| group::running_turns(conn)).await.map_err(anyhow::Error::msg)?;
    for turn in running {
        let id = turn.id;
        let pending = turn.pending_interjection;
        // A post may wake this loop while an earlier check is still running.
        // Keep that wake for the member instead of waiting for the polling timer.
        if lock(state).checking.insert(id, pending).is_some() { continue; }
        let (app, state) = (app.clone(), state.clone());
        let check = CheckGuard { state: state.clone(), id, pending };
        tauri::async_runtime::spawn(async move {
            let _check = check;
            if let Err(error) = interjection::deliver(&app, &turn).await {
                tracing::warn!(turn = id, %error, "group interjection delivery failed; will recheck");
            }
            if let Err(error) = settle(&app, &state, turn).await {
                tracing::warn!(turn = id, error = %format!("{error:#}"), "group turn settle failed; will retry");
            }
        });
    }
    if super::butler_api::ensure_butler_enabled(app).await.is_err() {
        return Ok(());
    }
    for message in database(app, "读取待调度消息", |conn| group::pending_routes(conn)).await.map_err(anyhow::Error::msg)? {
        route(app, state, message);
    }
    for turn in database(app, "读取待开始的回复", |conn| group::runnable_turns(conn)).await.map_err(anyhow::Error::msg)? {
        let id = turn.id;
        if let Err(error) = start(app, state, turn).await {
            tracing::warn!(turn = id, error = %format!("{error:#}"), "group turn start failed; will retry");
        }
    }
    Ok(())
}

pub fn start_runtime(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let startup = app.clone();
        match database(&app, "恢复", move |conn| {
            let tools = crate::db::mcp_db::MCPDatabase::new(&startup)?;
            group::recover(conn, &tools.conn)
        }).await {
            Ok(groups) => groups.into_iter().for_each(|id| changed(&app, id)),
            Err(error) => tracing::error!(%error, "group recovery failed; unfinished replies will be settled by the dispatcher"),
        }
        let state = Shared::default();
        loop {
            if let Err(error) = tick(&app, &state).await {
                tracing::error!(error = %format!("{error:#}"), "group dispatch tick failed");
            }
            tokio::select! {
                _ = WAKE.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            }
        }
    });
}

#[cfg(test)]
#[path = "butler_group_runtime_tests.rs"]
mod tests;
