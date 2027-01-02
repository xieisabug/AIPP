//! 群聊命令（本地用户界面调用）。成员的执行由 `butler_group_runtime` 调度。
use std::collections::HashMap;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::db::{assistant_db::AssistantDatabase, butler_group as group, conversation_db::ConversationDatabase};
use crate::db::butler_group_reactions as reactions;

fn desktop() -> Result<(), String> {
    if !cfg!(desktop) {
        return Err("群聊仅在桌面管家中提供".into());
    }
    Ok(())
}

async fn enabled(app: &AppHandle) -> Result<(), String> {
    desktop()?;
    super::butler_api::ensure_butler_enabled(app).await
}

pub(super) async fn database<T, F>(app: &AppHandle, operation: &'static str, work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&mut rusqlite::Connection) -> anyhow::Result<T> + Send + 'static,
{
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let db = ConversationDatabase::new(&app)?;
        let mut conn = db.get_connection()?;
        work(&mut conn)
    })
    .await
    .map_err(|e| format!("群聊{operation}调度失败：{e}"))?
    .map_err(|e| format!("群聊{operation}失败：{e:#}"))
}

/// 通知界面刷新，并唤醒调度；已对接飞书群的群聊同时把新消息与进度同步到飞书。
pub(crate) fn changed(app: &AppHandle, group_id: i64) {
    let _ = app.emit("butler_group_changed", serde_json::json!({ "group_id": group_id }));
    crate::sync::schedule_sync_after_local_change(app);
    super::butler_group_runtime::wake();
    crate::feishu::group_changed(app, group_id);
}

pub(crate) fn emit_reactions(app: &AppHandle, update: &reactions::Update) {
    let _ = app.emit("butler_group_reactions_changed", update);
}

pub(super) fn reaction_result(app: &AppHandle, (update, changed): (reactions::Update, bool)) -> reactions::Update {
    if changed {
        emit_reactions(app, &update);
        crate::sync::schedule_sync_after_local_change(app);
    }
    update
}

#[tauri::command]
pub async fn list_group_custom_emoji(app_handle: AppHandle) -> Result<Vec<reactions::CustomEmoji>, String> {
    desktop()?;
    database(&app_handle, "读取自定义表情", |conn| reactions::assets(conn)).await
}

#[tauri::command]
pub async fn save_group_custom_emoji(app_handle: AppHandle, name: String, image: String) -> Result<reactions::CustomEmoji, String> {
    enabled(&app_handle).await?;
    let asset = database(&app_handle, "保存自定义表情", move |conn| reactions::save_asset(conn, &name, &image)).await?;
    let _ = app_handle.emit("group_emoji_catalog_changed", ());
    crate::sync::schedule_sync_after_local_change(&app_handle);
    Ok(asset)
}

#[tauri::command]
pub async fn set_butler_group_reaction(app_handle: AppHandle, group_id: i64, seq: i64, emoji: String, active: bool) -> Result<reactions::Update, String> {
    enabled(&app_handle).await?;
    let result = database(&app_handle, "设置表情回应", move |conn| reactions::set_user(conn, group_id, seq, &emoji, active)).await?;
    Ok(reaction_result(&app_handle, result))
}

#[tauri::command]
pub async fn list_butler_group_reactions(app_handle: AppHandle, group_id: i64, seq: i64) -> Result<Vec<reactions::Detail>, String> {
    desktop()?;
    database(&app_handle, "读取表情回应", move |conn| reactions::details(conn, group_id, seq)).await
}

/// 助手名册：总管家使用配置的显示名。
#[derive(Clone)]
pub(super) struct RosterEntry {
    pub name: String,
    pub description: String,
    pub chief: bool,
}

pub(super) async fn roster(app: &AppHandle) -> Result<HashMap<i64, RosterEntry>, String> {
    let label = super::butler_api::get_experimental_config_value(app, "butler_display_name")
        .await
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "总管家".into());
    let app = app.clone();
    tokio::task::spawn_blocking(move || -> Result<HashMap<i64, RosterEntry>, String> {
        let assistants = AssistantDatabase::new(&app).map_err(|e| format!("读取助手列表失败：{e}"))?
            .get_assistants().map_err(|e| format!("读取助手列表失败：{e}"))?;
        Ok(assistants.into_iter().map(|a| {
            let chief = super::butler_api::is_butler_system_assistant(&a);
            let entry = RosterEntry {
                name: if chief { label.clone() } else { a.name.clone() },
                description: if chief { "总管家，熟悉整个助手团队".into() } else { a.description.clone().unwrap_or_default() },
                chief,
            };
            (a.id, entry)
        }).collect())
    })
    .await
    .map_err(|e| format!("读取助手列表任务失败：{e}"))?
}

/// 让成员名单跟随助手变化：改名同步显示名；助手已删除的成员移出群聊。
pub(super) async fn sync_roster(app: &AppHandle, group_id: i64, roster: &HashMap<i64, RosterEntry>) -> Result<(), String> {
    let names = roster.iter().map(|(id, entry)| (*id, entry.name.clone())).collect::<HashMap<_, _>>();
    let present = names.keys().copied().collect::<Vec<_>>();
    let (renamed, missing) = database(app, "同步成员", move |conn| {
        let renamed = group::sync_member_names(conn, group_id, &names)?;
        let missing = group::active_members(conn, group_id)?.into_iter()
            .filter(|m| !present.contains(&m.assistant_id)).collect::<Vec<_>>();
        Ok((renamed, missing))
    }).await?;
    for member in &missing {
        // 助手已删除时仍要尽量打断它在群里的执行；打断失败写进群里，不影响打开群聊。
        if let Err(error) = remove_member_internal(app, group_id, member.id, format!("{} 已被删除，已移出群聊", member.name)).await {
            let body = format!("没能停止已删除助手 {} 的回复：{error}", member.name);
            database(app, "记录错误", move |conn| group::post_notice(conn, group_id, "error", &body)).await?;
            changed(app, group_id);
        }
    }
    if renamed && missing.is_empty() {
        changed(app, group_id);
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct MemberView {
    pub id: i64,
    pub assistant_id: i64,
    pub name: String,
    pub conversation_id: i64,
    pub is_chief: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TurnView {
    pub member_id: i64,
    pub state: String,
    /// 多轮讨论的进度；普通回复为 1/1。
    pub round: i64,
    pub rounds: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct GroupSummary {
    pub id: i64,
    pub name: String,
    pub members: Vec<MemberView>,
    pub last_message: Option<group::Message>,
    pub unread: bool,
    pub last_reply_seq: Option<i64>,
    pub waiting_answer: bool,
    pub updated_at: String,
    /// 正在回复的成员。
    pub typing: Vec<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GroupDetail {
    pub id: i64,
    pub first_unread_seq: Option<i64>,
    pub name: String,
    pub members: Vec<MemberView>,
    pub messages: Vec<group::Message>,
    pub has_more: bool,
    pub turns: Vec<TurnView>,
    pub interaction_turns: Vec<group::InteractionTurn>,
    /// 有消息正在等待判断由谁回复。
    pub routing: bool,
}

fn member_views(members: Vec<group::Member>, roster: &HashMap<i64, RosterEntry>) -> Vec<MemberView> {
    members.into_iter().filter(|m| m.active).map(|m| MemberView {
        is_chief: roster.get(&m.assistant_id).is_some_and(|entry| entry.chief),
        id: m.id, assistant_id: m.assistant_id, name: m.name, conversation_id: m.conversation_id,
    }).collect()
}

async fn summary(app: &AppHandle, group_id: i64, roster: &HashMap<i64, RosterEntry>) -> Result<GroupSummary, String> {
    let (room, members, last, last_reply_seq, unread, turns) = database(app, "读取", move |conn| {
        Ok((group::get(conn, group_id)?, group::members(conn, group_id)?, group::last_message(conn, group_id)?,
            conn.query_row("SELECT max(seq) FROM butler_chat_group_message WHERE group_id=?1 AND kind='message' AND sender_member IS NOT NULL", [group_id], |r| r.get(0))?, group::first_unread_reply(conn, group_id)?.is_some(), group::open_turns(conn, group_id)?))
    }).await?;
    let questions = app.state::<crate::mcp::builtin_mcp::interaction::InteractionState>();
    let forms = app.state::<crate::api::ai::acp::AcpElicitationState>();
    let mut waiting_answer = false;
    for member in members.iter().filter(|m| m.active) {
        let id = member.conversation_id;
        if !questions.list_requests_for_conversation(id).await.is_empty()
            || forms.has_pending_request_for_conversation(id).await
        {
            waiting_answer = true;
            break;
        }
    }
    Ok(GroupSummary {
        waiting_answer,
        id: room.id, name: room.name, members: member_views(members, roster), last_message: last, last_reply_seq, unread, updated_at: room.updated_at,
        typing: turns.into_iter().filter(|t| t.state == "running").map(|t| t.member_id).collect(),
    })
}

/// Receipts describe individual public replies. Reading an older replica cannot
/// acknowledge another device's unseen reply or roll back a newer receipt.
#[tauri::command]
pub async fn mark_butler_replies_read(app_handle: AppHandle, conversation_id: i64, through: i64,
    group: bool, visible_seqs: Option<Vec<i64>>) -> Result<(), String> {
    let changed = database(&app_handle, "记录已读", move |conn| {
        if group {
            if let Some(seqs) = visible_seqs {
                let visible = serde_json::to_string(&seqs)?;
                return Ok(conn.execute("INSERT OR IGNORE INTO butler_read_group_reply(message_id)
                    SELECT m.id FROM json_each(?2) page JOIN butler_chat_group_message m ON m.group_id=?1 AND m.seq=page.value
                    WHERE m.kind='message' AND m.sender_member IS NOT NULL AND NOT EXISTS
                    (SELECT 1 FROM butler_read_group_reply seen WHERE seen.message_id=m.id)",
                    rusqlite::params![conversation_id, visible])?);
            }
            // One-time import of a previous localStorage watermark.
            return Ok(conn.execute("INSERT OR IGNORE INTO butler_read_group_reply(message_id)
                SELECT id FROM butler_chat_group_message WHERE group_id=?1 AND seq<=?2 AND kind='message' AND sender_member IS NOT NULL
                AND EXISTS(SELECT 1 FROM butler_chat_group_message WHERE group_id=?1 AND seq=?2)", rusqlite::params![conversation_id,through])?);
        }
        if let Some(ids) = visible_seqs {
            if ids.as_slice() != [through] {
                return Err(anyhow::anyhow!("归档私聊只确认当前显示的单条回复"));
            }
            return Ok(crate::db::butler_contact::mark_recovered_read(conn, conversation_id, through)?);
        }
        Ok(crate::db::butler_contact::mark_read(conn, conversation_id, through)?)
    }).await?;
    if changed > 0 {
        crate::sync::schedule_sync_after_local_change(&app_handle);
        app_handle.emit("butler_read_changed", ()).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub async fn list_butler_groups(app_handle: AppHandle) -> Result<Vec<GroupSummary>, String> {
    desktop()?;
    let roster = roster(&app_handle).await?;
    let ids = database(&app_handle, "列表", |conn| Ok(group::list(conn)?.into_iter().map(|g| g.id).collect::<Vec<_>>())).await?;
    let mut result = Vec::new();
    for id in ids {
        sync_roster(&app_handle, id, &roster).await?;
        result.push(summary(&app_handle, id, &roster).await?);
    }
    Ok(result)
}

const PAGE: usize = 80;

#[tauri::command]
pub async fn get_butler_group(app_handle: AppHandle, group_id: i64) -> Result<GroupDetail, String> {
    desktop()?;
    let roster = roster(&app_handle).await?;
    sync_roster(&app_handle, group_id, &roster).await?;
    let (room, members, mut messages, turns, interaction_turns, routing, first_unread_seq) = database(&app_handle, "读取", move |conn| {
        Ok((group::get(conn, group_id)?, group::members(conn, group_id)?,
            group::messages(conn, group_id, None, PAGE + 1)?, group::open_turns(conn, group_id)?,
            group::interaction_turns(conn, group_id)?, group::has_pending_route(conn, group_id)?, group::first_unread_reply(conn, group_id)?))
    }).await?;
    let has_more = messages.len() > PAGE;
    if has_more {
        messages.remove(0);
    }
    Ok(GroupDetail {
        id: room.id, first_unread_seq, name: room.name, members: member_views(members, &roster), messages, has_more,
        turns: turns.into_iter().map(|t| TurnView { member_id: t.member_id, state: t.state, round: t.round, rounds: t.rounds }).collect(),
        interaction_turns, routing,
    })
}

#[tauri::command]
pub async fn list_butler_group_messages(app_handle: AppHandle, group_id: i64, before: Option<i64>, around: Option<i64>, limit: Option<usize>) -> Result<Vec<group::Message>, String> {
    desktop()?;
    let limit = limit.unwrap_or(PAGE);
    database(&app_handle, "读取消息", move |conn| match around {
        Some(seq) => group::messages_around(conn, group_id, seq, limit),
        None => group::messages(conn, group_id, before, limit),
    }).await
}

async fn invited(app: &AppHandle, assistant_ids: &[i64], include_chief: bool) -> Result<Vec<(i64, String)>, String> {
    let roster = roster(app).await?;
    let mut result = Vec::new();
    if include_chief {
        let chief = super::butler_api::load_or_create_butler_main_internal(app).await?
            .assistant_id.ok_or("总管家主会话未绑定助手")?;
        let name = roster.get(&chief).map(|entry| entry.name.clone()).ok_or("总管家助手配置不存在")?;
        result.push((chief, name));
    }
    for id in assistant_ids {
        let entry = roster.get(id).ok_or_else(|| format!("助手 #{id} 不存在或已删除"))?;
        if entry.chief || result.iter().any(|(existing, _)| existing == id) {
            continue;
        }
        result.push((*id, entry.name.clone()));
    }
    Ok(result)
}

fn default_name(members: &[(i64, String)]) -> String {
    let names = members.iter().take(3).map(|(_, n)| n.as_str()).collect::<Vec<_>>().join("、");
    let name = if members.len() > 3 { format!("{names}等") } else { names };
    name.chars().take(group::MAX_NAME_CHARS).collect()
}

#[tauri::command]
pub async fn create_butler_group(app_handle: AppHandle, name: Option<String>, assistant_ids: Vec<i64>, include_chief: bool) -> Result<GroupSummary, String> {
    enabled(&app_handle).await?;
    let members = invited(&app_handle, &assistant_ids, include_chief).await?;
    if members.len() < 2 {
        return Err("群聊至少需要两位成员".into());
    }
    let name = match name {
        Some(name) => group::validate_name(&name).map_err(|e|e.to_string())?,
        None => default_name(&members),
    };
    let created = database(&app_handle, "创建", move |conn| group::create(conn, &name, &members)).await?;
    changed(&app_handle, created.id);
    let roster = roster(&app_handle).await?;
    summary(&app_handle, created.id, &roster).await
}

#[tauri::command]
pub async fn post_butler_group_message(app_handle: AppHandle, group_id: i64, request_key: String, body: String, reply_to: Option<i64>, attachment_ids: Option<Vec<i64>>) -> Result<group::Message, String> {
    enabled(&app_handle).await?;
    let message = database(&app_handle, "发送消息", move |conn| group::post_user_files(conn, group_id, &request_key, &body, reply_to, attachment_ids.as_deref().unwrap_or_default())).await?;
    changed(&app_handle, group_id);
    Ok(message)
}

/// 飞书里新建管家群时可选的助手：总管家的显示名，以及其他助手（按编号排序）。
pub(crate) async fn invitable_assistants(app: &AppHandle) -> Result<(String, Vec<(i64, String)>), String> {
    let roster = roster(app).await?;
    let chief = roster.values().find(|entry| entry.chief).map(|entry| entry.name.clone()).unwrap_or_else(|| "总管家".into());
    let mut others = roster.into_iter().filter(|(_, entry)| !entry.chief).map(|(id, entry)| (id, entry.name)).collect::<Vec<_>>();
    crate::sync::butler_order::order_assistants(app, &mut others, |a| a.0);
    Ok((chief, others))
}

#[derive(Debug, Serialize)]
pub struct StopSummary {
    pub stopped: usize,
    pub errors: Vec<String>,
}

/// 打断仍在进行的回复。停止失败需要如实说明原因，不能当成已经停下。
async fn halt(app: &AppHandle, turns: Vec<group::Turn>) -> Vec<String> {
    let mut errors = Vec::new();
    for t in turns {
        let id = t.member_id;
        let member = match database(app, "读取成员", move |conn| group::member(conn, id)).await {
            Ok(member) => member,
            Err(error) => {
                errors.push(error);
                continue;
            }
        };
        if t.state == "queued" {
            if let Err(error) = super::butler_group_runtime::reconcile_stopped_queue(app, member.conversation_id).await {
                errors.push(format!("检查 {} 的排队状态失败：{error:#}", member.name));
            }
            continue;
        }
        if let Err(error) = super::butler_peer::halt_turn(app, member.conversation_id, member.name.clone()).await {
            errors.push(format!("停止 {} 的回复失败（群聊 #{}，回复 #{}，会话 #{}）：{error:#}", member.name, t.group_id, t.id, member.conversation_id));
        }
    }
    errors
}

#[tauri::command]
pub async fn stop_butler_group_replies(app_handle: AppHandle, group_id: i64) -> Result<StopSummary, String> {
    desktop()?;
    let targets = database(&app_handle, "停止回复", move |conn| group::stop(conn, group_id)).await?;
    let stopped = targets.iter().filter(|t| t.state == "running").count();
    let errors = halt(&app_handle, targets).await;
    changed(&app_handle, group_id);
    Ok(StopSummary { stopped, errors })
}

#[tauri::command]
pub async fn add_butler_group_members(app_handle: AppHandle, group_id: i64, assistant_ids: Vec<i64>, include_chief: bool) -> Result<(), String> {
    enabled(&app_handle).await?;
    let members = invited(&app_handle, &assistant_ids, include_chief).await?;
    database(&app_handle, "邀请成员", move |conn| group::add_members(conn, group_id, &members)).await?;
    changed(&app_handle, group_id);
    Ok(())
}

async fn remove_member_internal(app: &AppHandle, group_id: i64, member_id: i64, notice: String) -> Result<(), String> {
    let (_, running) = database(app, "移出成员", move |conn| group::remove_member(conn, group_id, member_id, &notice)).await?;
    let errors = halt(app, running).await;
    changed(app, group_id);
    if errors.is_empty() { Ok(()) } else { Err(errors.join("\n")) }
}

#[tauri::command]
pub async fn remove_butler_group_member(app_handle: AppHandle, group_id: i64, member_id: i64) -> Result<(), String> {
    desktop()?;
    let current = database(&app_handle, "读取成员", move |conn| {
        let member = group::member(conn, member_id)?;
        let remaining = group::active_members(conn, group_id)?.len();
        anyhow::ensure!(member.group_id == group_id, "成员不属于该群聊");
        anyhow::ensure!(remaining > 1 || !member.active, "群里至少要保留一位成员");
        Ok(member)
    }).await?;
    remove_member_internal(&app_handle, group_id, member_id, format!("你将 {} 移出了群聊", current.name)).await
}

#[tauri::command]
pub async fn rename_butler_group(app_handle: AppHandle, group_id: i64, name: String) -> Result<(), String> {
    desktop()?;
    database(&app_handle, "改名", move |conn| group::rename(conn, group_id, &name)).await?;
    changed(&app_handle, group_id);
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct GroupMemberResetResult {
    pub group_id: i64,
    pub assistant_id: i64,
    pub name: String,
    pub member_id: i64,
    pub conversation_id: i64,
    pub previous_member_id: i64,
    pub previous_conversation_id: i64,
    pub stopped_turns: usize,
    pub stop_errors: Vec<String>,
}

/// 重开群聊中指定成员的执行上下文。禁止成员在自己的当前群回复回合里自重开（否则会丢弃本次回复）。
pub(crate) async fn reset_butler_group_member_context(
    app_handle: &AppHandle,
    group_id: i64,
    assistant_id: i64,
    caller_conversation_id: Option<i64>,
) -> Result<GroupMemberResetResult, String> {
    enabled(app_handle).await?;
    let reset = database(app_handle, "重开成员上下文", move |conn| {
        let current = group::active_members(conn, group_id)?
            .into_iter()
            .find(|m| m.assistant_id == assistant_id)
            .ok_or_else(|| anyhow::anyhow!("助手 #{assistant_id} 不是群聊 #{group_id} 的当前成员"))?;
        if caller_conversation_id == Some(current.conversation_id) {
            anyhow::bail!("不能在当前群回复回合中重开自己的群上下文，请由其他成员或在私聊中操作");
        }
        group::reset_member_context(conn, group_id, assistant_id)
    }).await?;
    let stopped_turns = reset.running_turns.len();
    let stop_errors = halt(app_handle, reset.running_turns).await;
    changed(app_handle, group_id);
    Ok(GroupMemberResetResult {
        group_id,
        assistant_id: reset.new_member.assistant_id,
        name: reset.new_member.name,
        member_id: reset.new_member.id,
        conversation_id: reset.new_member.conversation_id,
        previous_member_id: reset.old_member.id,
        previous_conversation_id: reset.old_member.conversation_id,
        stopped_turns,
        stop_errors,
    })
}

#[tauri::command]
pub async fn reset_butler_group_context(app_handle: AppHandle, group_id: i64, conversation_ids: Vec<i64>) -> Result<StopSummary, String> {
    desktop()?;
    let running = database(&app_handle, "重置上下文", move |conn| group::reset_context(conn, group_id, &conversation_ids)).await?;
    let stopped = running.len();
    let errors = halt(&app_handle, running).await;
    changed(&app_handle, group_id);
    Ok(StopSummary { stopped, errors })
}

/// 删除群聊：先打断进行中的回复，再删除成员的群执行会话和群本身。成员的私聊不受影响。
#[tauri::command]
pub async fn delete_butler_group(app_handle: AppHandle, group_id: i64) -> Result<(), String> {
    desktop()?;
    let (running, conversations) = database(&app_handle, "删除", move |conn| {
        let running = group::stop(conn, group_id)?;
        Ok((running, group::member_conversations(conn, group_id)?))
    }).await?;
    let errors = halt(&app_handle, running).await;
    if !errors.is_empty() {
        return Err(format!("无法删除群聊：部分回复没能停止，已保留群聊以便核对。\n{}", errors.join("\n")));
    }
    for conversation in conversations {
        super::conversation_api::delete_conversation(app_handle.clone(), conversation)
            .map_err(|e| format!("删除群成员会话 #{conversation} 失败：{e}"))?;
    }
    super::conversation_api::delete_conversation(app_handle.clone(), group_id)
        .map_err(|e| format!("删除群聊 #{group_id} 失败：{e}"))?;
    changed(&app_handle, group_id);
    Ok(())
}
