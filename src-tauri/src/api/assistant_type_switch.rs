//! A type change keeps the assistant identity, but starts new execution histories.
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, Weak},
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{OwnedRwLockReadGuard, RwLock};

use super::management;
use crate::db::{
    assistant_db::AssistantDatabase, butler_group, conversation_db, llm_db::LLMDatabase,
    system_db::SystemDatabase,
};
use crate::errors::AppError;
use crate::state::activity_state::ConversationActivityManager;

#[cfg(test)]
#[path = "assistant_type_switch_tests.rs"]
mod tests;

static ADMISSION: LazyLock<Mutex<HashMap<i64, Weak<RwLock<()>>>>> = LazyLock::new(Default::default);
fn gate(id: i64) -> Arc<RwLock<()>> {
    let mut gates = ADMISSION.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(gate) = gates.get(&id).and_then(Weak::upgrade) {
        return gate;
    }
    gates.retain(|_, gate| gate.strong_count() > 0);
    let gate = Arc::new(RwLock::new(()));
    gates.insert(id, Arc::downgrade(&gate));
    gate
}

pub(crate) fn admit(id: i64) -> Result<OwnedRwLockReadGuard<()>, AppError> {
    gate(id).try_read_owned().map_err(|_| AppError::UnknownError("正在切换助手类型，请稍后重试".into()))
}

pub(crate) fn is_archived(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    let archived: bool = conn
        .query_row(
            "SELECT conversation_kind IN ('normal_archive','butler_contact_archive')
        OR (conversation_kind='butler_group_member' AND EXISTS(SELECT 1 FROM butler_chat_group_member
            WHERE conversation_id=c.id AND active=0)) FROM conversation c WHERE id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(false);
    Ok(archived)
}

pub(crate) fn ensure_writable(conn: &Connection, id: i64) -> Result<(), AppError> {
    if is_archived(conn, id)? {
        return Err(AppError::UnknownError("该聊天已归档，请用当前助手开始新聊天".into()));
    }
    Ok(())
}

pub(crate) fn admit_conversation(conn: &Connection, id: i64) -> Result<OwnedRwLockReadGuard<()>, AppError> {
    let owner: Option<i64> =
        conn.query_row("SELECT assistant_id FROM conversation WHERE id=?1", [id], |row| row.get(0))?;
    let guard = admit(owner.unwrap_or(0))?;
    ensure_writable(conn, id)?;
    Ok(guard)
}

#[derive(Serialize, Deserialize)]
struct Setting {
    name: String,
    value: Option<String>,
    value_type: String,
}

// These may contain launch credentials. Keep them in their original configuration
// rows so the alternate profile cannot introduce another export or sync channel.
pub(super) fn launch_setting(name: &str) -> bool {
    name == "acp_additional_args" || name.starts_with("acp_env_")
}

fn type_setting(name: &str) -> bool {
    if launch_setting(name) {
        return false;
    }
    matches!(
        name,
        "reasoning_effort"
            | "temperature"
            | "max_tokens"
            | "top_p"
            | "stream"
            | "use_native_toolcall"
            | "tool_review_mode"
            | "tool_review_model_hint"
    ) || ["acp_", "codex_", "claude_", "pi_", "kiro_", "antigravity_", "cursor_", "opencode_"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

#[derive(Serialize)]
pub(crate) struct Preview {
    provider_id: Option<i64>,
    model_code: String,
    blockers: Vec<String>,
    can_stop: bool,
    settings: Vec<(String, String)>,
}

struct Blockers {
    reasons: Vec<String>,
    conversations: Vec<(i64, bool)>, // conversation ID and whether this assistant owns it
    runs: Vec<(i64, String)>,
}

fn blockers(conn: &Connection, id: i64, target: i64, running: &[i64]) -> Result<Blockers> {
    let mut stmt = conn.prepare(
        "SELECT name FROM scheduled_task WHERE assistant_id=?1 AND is_enabled AND ?2=4
        ORDER BY name,id",
    )?;
    let mut reasons = stmt
        .query_map(params![id, target], |r| {
            Ok(format!("请改派或停用定时任务「{}」", r.get::<_, String>(0)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let active = serde_json::to_string(running)?;
    let mut stmt = conn.prepare("SELECT c.id,c.name,c.assistant_id IS ?1 FROM conversation c WHERE c.assistant_id=?1 AND (
        c.id IN (SELECT value FROM json_each(?2))
        OR EXISTS(SELECT 1 FROM queued_conversation_message q WHERE q.conversation_id=c.id AND q.status IN ('queued','paused','dispatching'))
        OR EXISTS(SELECT 1 FROM switch_mcp.mcp_tool_call t WHERE t.conversation_id=c.id AND t.status IN ('pending','executing'))
        OR EXISTS(SELECT 1 FROM butler_chat_group_member m JOIN butler_chat_group_turn t ON t.member_id=m.id
            WHERE m.conversation_id=c.id AND m.active AND t.state IN ('queued','running'))
        OR EXISTS(SELECT 1 FROM butler_peer_exchange e WHERE (e.owner=c.id OR e.target=c.id)
            AND e.state IN ('queued','sending','waiting','returning','reply_sending') AND e.stop_requested=0)
        OR (c.conversation_kind='butler_task' AND c.butler_task_finalized_at IS NULL AND
            coalesce(c.butler_task_status,'') NOT IN ('succeeded','failed','cancelled','interrupted')))
        OR EXISTS(SELECT 1 FROM queued_conversation_message q WHERE q.conversation_id=c.id
            AND q.status IN ('queued','paused','dispatching')
            AND (q.assistant_id=?1 OR CASE WHEN json_valid(q.request_json)
                THEN json_extract(q.request_json,'$.queued_target_assistant_id')=?1 ELSE 0 END))
        ORDER BY c.id")?;
    let mut conversations = Vec::new();
    for row in stmt.query_map(params![id, active], |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get(2)?)))? {
        let (conversation, name, owned) = row?;
        reasons.push(format!("请先完成或停止会话「{name}」中的工作（#{conversation}）"));
        conversations.push((conversation, owned));
    }
    let mut stmt = conn.prepare("SELECT t.id,r.run_id FROM scheduled_task_run r JOIN scheduled_task t ON t.id=r.task_id
        WHERE t.assistant_id=?1 AND r.status='running' ORDER BY t.id,r.run_id")?;
    let runs = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    if !runs.is_empty() {
        reasons.push("请等待当前定时任务结束或停止运行".into());
    }
    Ok(Blockers { reasons, conversations, runs })
}

async fn running_conversations(app: &AppHandle) -> Vec<i64> {
    let mut ids = app.state::<ConversationActivityManager>().list_running_conversation_ids().await;
    ids.extend(crate::api::approval_attention::pending_approval_conversation_ids(app).await);
    ids
}

fn databases(app: &AppHandle) -> Result<AssistantDatabase> {
    let db = AssistantDatabase::new(app)?;
    for (name, alias) in [("conversation.db", "switch_chat"), ("mcp.db", "switch_mcp")] {
        let path = crate::db::get_db_path(app, name).map_err(anyhow::Error::msg)?;
        db.conn.execute(&format!("ATTACH DATABASE ?1 AS {alias}"), [path.to_string_lossy()])?;
    }
    Ok(db)
}

fn checked_type(db: &AssistantDatabase, id: i64, target: i64) -> Result<i64> {
    let assistant = management::editable(db, id).map_err(anyhow::Error::msg)?;
    let old = assistant.assistant_type.unwrap_or(0);
    ensure!(matches!((old, target), (0, 4) | (4, 0)), "助手类型已变化或不支持切换，请刷新助手设置");
    Ok(old)
}

fn remove_blocking_queue(conn: &Connection, assistant: i64, conversation: i64) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare("DELETE FROM queued_conversation_message
        WHERE conversation_id=?2 AND status IN ('queued','paused','dispatching')
        AND (EXISTS(SELECT 1 FROM conversation WHERE id=?2 AND assistant_id=?1)
             OR (status!='dispatching' AND (assistant_id=?1 OR CASE WHEN json_valid(request_json)
                 THEN json_extract(request_json,'$.queued_target_assistant_id')=?1 ELSE 0 END)))
        RETURNING id")?;
    let ids = stmt.query_map(params![assistant, conversation], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

async fn stop_conversation_work(app: &AppHandle, assistant: i64, conversation: i64, owned: bool) -> Result<()> {
    use crate::api::{ai_api, butler_api, butler_group as group_api, butler_peer};
    use crate::vault::{approval, input};

    let (exchanges, unfinished_task) = {
        let db = databases(app)?;
        let tx = Transaction::new_unchecked(&db.conn, TransactionBehavior::Immediate)?;
        let removed = remove_blocking_queue(&tx, assistant, conversation)?;
        let owned = owned && tx.query_row("SELECT EXISTS(SELECT 1 FROM conversation WHERE id=?1 AND assistant_id=?2)",
            params![conversation, assistant], |r| r.get::<_, bool>(0))?;
        let mut group = None;
        let mut exchanges = Vec::new();
        let mut unfinished_task = false;
        if owned {
            group = tx.query_row("SELECT group_id,id FROM butler_chat_group_member WHERE conversation_id=?1 AND active",
                [conversation], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).optional()?;
            if let Some((_, member)) = group {
                butler_group::cancel_member_turns(&tx, member, "用户在切换助手类型前停止了工作")?;
            }
            let mut stmt = tx.prepare("SELECT id FROM butler_peer_exchange WHERE (owner=?1 OR target=?1)
                AND state IN ('queued','sending','waiting','returning','reply_sending') AND stop_requested=0")?;
            exchanges = stmt.query_map([conversation], |r| r.get::<_, i64>(0))?.collect::<rusqlite::Result<_>>()?;
            unfinished_task = tx.query_row("SELECT conversation_kind='butler_task' AND butler_task_finalized_at IS NULL
                AND coalesce(butler_task_status,'') NOT IN ('succeeded','failed','cancelled','interrupted')
                FROM conversation WHERE id=?1", [conversation], |r| r.get(0))?;
        }
        tx.commit()?;
        for queue_id in removed {
            ai_api::emit_queued_message_remove(app, conversation, queue_id);
        }
        if !owned {
            // An already dispatched message may be executing alongside this conversation's own work.
            // Keep it visible until dispatch completes; cancelling the whole conversation would stop the other assistant.
            let dispatching: bool = db.conn.query_row("SELECT EXISTS(SELECT 1 FROM queued_conversation_message
                WHERE conversation_id=?2 AND status='dispatching' AND (assistant_id=?1 OR CASE WHEN json_valid(request_json)
                THEN json_extract(request_json,'$.queued_target_assistant_id')=?1 ELSE 0 END))",
                params![assistant, conversation], |r| r.get(0))?;
            ensure!(!dispatching, "该消息已在另一位助手的会话中派发，请在那里停止当前回合，或等待执行结束");
            return Ok(());
        }
        if let Some((group_id, _)) = group {
            group_api::changed(app, group_id);
        }
        (exchanges, unfinished_task)
    };
    ai_api::native_queue::stop(conversation);
    // A request may already have been resolved (or its waiting future dropped) by the time we answer.
    for request in approval::vault_list_use_requests(Some(conversation)).await.map_err(anyhow::Error::msg)? {
        let _ = approval::vault_respond_use_request(request.request_id, approval::Decision::Deny).await;
    }
    for request in input::vault_list_input_requests(Some(conversation)).await.map_err(anyhow::Error::msg)? {
        let _ = input::vault_decline_input(request.request_id).await;
    }
    app.state::<crate::state::message_token::MessageTokenManager>().cancel_request(conversation).await;
    let mut errors = Vec::new();
    for exchange in exchanges {
        if let Err(error) = butler_peer::stop_exchange_work(app, exchange, Some(conversation)).await {
            errors.push(format!("协作 #{exchange}：{error:#}"));
        }
    }
    butler_peer::halt_turn(app, conversation, format!("会话 #{conversation}")).await?;
    if unfinished_task {
        butler_api::mark_butler_task_cancelled(app, conversation).await.map_err(anyhow::Error::msg)?;
    }
    ensure!(errors.is_empty(), "{}", errors.join("\n"));
    Ok(())
}

#[tauri::command]
pub async fn stop_assistant_type_switch_work(app_handle: AppHandle, assistant_id: i64, target_type: i64) -> Result<Vec<String>, String> {
    let _admission = admit(assistant_id).map_err(|e| e.to_string())?;
    let running = running_conversations(&app_handle).await;
    let blocked = (|| -> Result<Blockers> {
        let db = databases(&app_handle)?;
        checked_type(&db, assistant_id, target_type)?;
        blockers(&db.conn, assistant_id, target_type, &running)
    })().map_err(|e| e.to_string())?;
    let mut errors = Vec::new();
    for (conversation, owned) in blocked.conversations {
        if let Err(error) = stop_conversation_work(&app_handle, assistant_id, conversation, owned).await {
            errors.push(format!("会话 #{conversation}：{error:#}"));
        }
    }
    for (task, run) in blocked.runs {
        if let Err(error) = crate::api::scheduled_task_api::stop_scheduled_task_run(app_handle.clone(), task, Some(run)).await {
            errors.push(format!("定时任务 #{task}：{error}"));
        }
    }
    Ok(errors)
}

#[tauri::command]
pub async fn preview_assistant_type_switch(
    app_handle: AppHandle,
    assistant_id: i64,
    target_type: i64,
) -> Result<Preview, String> {
    let running = running_conversations(&app_handle).await;
    (|| -> Result<Preview> {
        let db = databases(&app_handle)?;
        checked_type(&db, assistant_id, target_type)?;
        let stored = db
            .conn
            .query_row(
                "SELECT provider_id,model_code,settings FROM assistant_type_profile
            WHERE assistant_id=?1 AND assistant_type=?2",
                params![assistant_id, target_type],
                |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)),
            )
            .optional()?;
        let (provider_id, model_code, raw) = stored.unwrap_or_else(|| (None, String::new(), "[]".into()));
        let mut settings = Vec::new();
        for config in serde_json::from_str::<Vec<Setting>>(&raw)? {
            let label = match config.name.as_str() {
                "acp_working_directory" => "工作目录",
                "codex_sandbox" => "沙箱",
                "codex_approval_policy" => "审批策略",
                "temperature" => "温度",
                "max_tokens" => "最大输出词元数",
                "claude_permission_mode" => "权限模式",
                "kiro_autopilot" | "antigravity_mode" | "pi_approval" | "opencode_permission_mode"
                | "opencode_permission" | "cursor_auto_review" => {
                    "审批模式"
                }
                _ => continue,
            };
            if let Some(value) = config.value.filter(|s| !s.is_empty()) {
                settings.push((label.to_owned(), value));
            }
        }
        let blocked = blockers(&db.conn, assistant_id, target_type, &running)?;
        Ok(Preview {
            provider_id,
            model_code,
            settings,
            can_stop: !blocked.conversations.is_empty() || !blocked.runs.is_empty(),
            blockers: blocked.reasons,
        })
    })()
    .map_err(|e| e.to_string())
}

fn swap_settings(
    db: &AssistantDatabase,
    id: i64,
    old: i64,
    target: i64,
    target_provider: i64,
) -> Result<Option<i64>> {
    let configs = db.get_assistant_model_configs(id)?;
    let models = db.get_assistant_model(id)?;
    ensure!(models.len() <= 1, "助手有多个模型绑定，请先处理全部绑定");
    let provider = if old == 4 {
        super::resolve_acp_provider_id(&models, &configs)
    } else {
        models.first().map(|m| m.provider_id).filter(|id| *id > 0)
    };
    let code = models.first().map(|m| m.model_code.as_str()).unwrap_or("");
    let primary = db.get_assistant_prompt(id)?.into_iter().next();
    let model_id = match models.first() {
        Some(model) => model.id,
        None => db.add_assistant_model(id, provider.unwrap_or(0), code, code)?,
    };
    let mut settings = Vec::new();
    for config in configs.into_iter().filter(|c| type_setting(&c.name)) {
        db.conn.execute("DELETE FROM assistant_model_config WHERE id=?1", [config.id])?;
        if config.name != "acp_provider" {
            settings.push(Setting { name: config.name, value: config.value, value_type: config.value_type });
        }
    }
    db.conn.execute("INSERT INTO assistant_type_profile(assistant_id,assistant_type,provider_id,model_code,prompt,settings)
        VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(assistant_id,assistant_type) DO UPDATE SET
        provider_id=excluded.provider_id, model_code=excluded.model_code, prompt=excluded.prompt, settings=excluded.settings",
        params![id,old,provider,code,primary.as_ref().map(|p|&p.prompt),serde_json::to_string(&settings)?])?;
    let stored = db.conn.query_row("SELECT provider_id,prompt,settings FROM assistant_type_profile WHERE assistant_id=?1 AND assistant_type=?2",
        params![id,target], |r| Ok((r.get::<_,Option<i64>>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,String>(2)?))).optional()?;
    if target == 4 && stored.as_ref().and_then(|(p, _, _)| *p) != Some(target_provider) {
        // A different executable must not receive the previous provider's launch environment.
        for config in db.get_assistant_model_configs(id)?.iter().filter(|c| launch_setting(&c.name)) {
            db.conn.execute("DELETE FROM assistant_model_config WHERE id=?1", [config.id])?;
        }
    }
    let first_normal = target == 0 && stored.is_none();
    if let Some((provider, prompt, raw)) = stored {
        if let Some(prompt) = prompt {
            if let Some(primary) = primary {
                db.update_assistant_prompt(primary.id, &prompt)?;
            } else {
                db.add_assistant_prompt(id, &prompt)?;
            }
        }
        if target == 0 || provider == Some(target_provider) {
            let model = model_id;
            for config in serde_json::from_str::<Vec<Setting>>(&raw)? {
                ensure!(type_setting(&config.name) && config.name != "acp_provider", "助手备用参数无效");
                db.conn.execute("INSERT INTO assistant_model_config(assistant_id,assistant_model_id,name,value,value_type)
                    VALUES(?1,?2,?3,?4,?5)",params![id,model,config.name,config.value,config.value_type])?;
            }
        }
    } else {
        // Preserve the user's review choice for their first run in the other channel.
        if let Some(review) = settings.iter().find(|s| s.name == "tool_review_mode") {
            db.add_assistant_model_config(
                id,
                model_id,
                &review.name,
                review.value.as_deref().unwrap_or(""),
                &review.value_type,
            )?;
        }
    }
    Ok(first_normal.then_some(model_id))
}

#[derive(Default)]
struct Archived {
    contact: Option<(Vec<i64>, i64)>,
    groups: Vec<i64>,
    conversations: Vec<i64>,
}

/// Active and archived conversations retain their owning assistant. The persistent
/// revision also recognizes chats created offline before the other device switched.
fn reconcile_revisions(conn: &Connection) -> Result<()> {
    conn.execute(
        "INSERT INTO assistant_chat_revision(assistant_id,revision)
        SELECT id,type_revision FROM assistant WHERE type_revision>0
        ON CONFLICT(assistant_id) DO UPDATE SET revision=excluded.revision
        WHERE assistant_chat_revision.revision<excluded.revision",
        [],
    )?;
    conn.execute("UPDATE conversation SET conversation_kind='normal_archive'
        WHERE conversation_kind='normal' AND assistant_id IN (SELECT assistant_id FROM assistant_chat_revision)
        AND assistant_type_revision < (SELECT revision FROM assistant_chat_revision r WHERE r.assistant_id=conversation.assistant_id)",[])?;
    // A device may receive the assistant before its replacement Butler conversations,
    // or have a local conversation which the switching device has never seen.
    // Leave private chat creation to open_butler_contact so a synced current chat can be reused.
    conn.execute(
        "UPDATE conversation SET conversation_kind='butler_contact_archive'
        WHERE conversation_kind='butler_contact' AND assistant_type_revision <
        (SELECT revision FROM assistant_chat_revision r WHERE r.assistant_id=conversation.assistant_id)",
        [],
    )?;
    let stale_members = conn.prepare(
        "SELECT m.group_id,m.assistant_id FROM butler_chat_group_member m
         JOIN conversation c ON c.id=m.conversation_id JOIN assistant_chat_revision r ON r.assistant_id=m.assistant_id
         WHERE m.active AND c.assistant_type_revision<r.revision"
    )?.query_map([], |row| Ok((row.get::<_,i64>(0)?, row.get::<_,i64>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (group, assistant) in stale_members {
        butler_group::reset_member_in_transaction(conn, group, assistant)?;
    }
    Ok(())
}

pub(crate) fn recover_revisions(app: &AppHandle) -> Result<()> {
    let db = AssistantDatabase::new(app)?;
    if !db.conn.query_row("SELECT EXISTS(SELECT 1 FROM assistant WHERE type_revision>0)", [], |r| {
        r.get::<_, bool>(0)
    })? {
        return Ok(());
    }
    let path = crate::db::get_db_path(app, "conversation.db").map_err(anyhow::Error::msg)?;
    db.conn.execute("ATTACH DATABASE ?1 AS switch_chat", [path.to_string_lossy()])?;
    let tx = Transaction::new_unchecked(&db.conn, TransactionBehavior::Immediate)?;
    recover_in_transaction(&tx)?;
    tx.commit()?;
    Ok(())
}

fn recover_in_transaction(tx: &Connection) -> Result<()> {
    let pending = tx
        .prepare(
            "SELECT a.id,a.name FROM assistant a LEFT JOIN assistant_chat_revision c ON c.assistant_id=a.id
        WHERE a.type_revision=a.local_type_revision AND a.type_revision>coalesce(c.revision,0)",
        )?
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, name) in pending {
        archive(tx, id, &name)?;
    }
    reconcile_revisions(tx)
}

fn archive(conn: &Connection, id: i64, name: &str) -> Result<Archived> {
    let mut archived = Archived::default();
    archived.conversations = conn
        .prepare("SELECT id FROM conversation WHERE assistant_id=?1 AND conversation_kind='normal'")?
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    conn.execute("UPDATE conversation SET conversation_kind='normal_archive' WHERE conversation_kind='normal' AND assistant_id=?1
        AND assistant_type_revision < (SELECT type_revision FROM assistant WHERE id=?1)",[id])?;
    conn.execute("INSERT INTO assistant_chat_revision(assistant_id,revision) SELECT id,type_revision FROM assistant WHERE id=?1
        ON CONFLICT(assistant_id) DO UPDATE SET revision=excluded.revision",[id])?;
    let contact: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM conversation WHERE assistant_id=?1 AND conversation_kind='butler_contact')",[id],|r|r.get(0))?;
    if contact {
        let title = crate::api::butler_api::build_butler_archive_conversation_name(
            &format!("与{name}的私聊"),
            &chrono::Utc::now(),
        );
        let (old, new) = conversation_db::archive_contact_in_transaction(conn, id, name, &title)?;
        archived.conversations.extend(&old);
        archived.contact = Some((old, new));
    }
    archived.groups = conn
        .prepare("SELECT group_id FROM butler_chat_group_member WHERE assistant_id=?1 AND active=1")?
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for group in &archived.groups {
        let reset = butler_group::reset_member_in_transaction(conn, *group, id)?;
        archived.conversations.push(reset.old_member.conversation_id);
    }
    Ok(archived)
}

fn apply(
    app: &AppHandle,
    args: &Value,
    dry_run: bool,
    managed: bool,
    running: &[i64],
) -> Result<(Value, Archived)> {
    let db = databases(app)?;
    let llm = LLMDatabase::new(app)?;
    let system = SystemDatabase::new(app)?;
    apply_in_databases(&db, &llm, &system, args, dry_run, managed, running)
}

fn apply_in_databases(
    db: &AssistantDatabase,
    llm: &LLMDatabase,
    system: &SystemDatabase,
    args: &Value,
    dry_run: bool,
    managed: bool,
    running: &[i64],
) -> Result<(Value, Archived)> {
    let id = args["assistant_id"].as_i64().context("需要 assistant_id")?;
    let target = args["assistant_type"].as_i64().context("需要目标助手类型")?;
    let provider = args["provider_id"].as_i64().context("请选择目标模型或提供商")?;
    let _provider_lock = Transaction::new_unchecked(&llm.conn, TransactionBehavior::Immediate)?;
    let tx = Transaction::new_unchecked(&db.conn, TransactionBehavior::Immediate)?;
    let old = checked_type(db, id, target)?;
    ensure!(target != 4 || !cfg!(mobile), "本机智能体需要在桌面设备上运行");
    if target == 0 {
        let models = llm.get_filtered_models_for_select(0).map_err(anyhow::Error::msg)?;
        ensure!(
            models
                .iter()
                .any(|(_, code, _, p)| *p == provider && args["model_code"].as_str() == Some(code.as_str())),
            "所选 API 模型已不可用，请重新选择"
        );
    }
    let reasons = blockers(&tx, id, target, running)?.reasons;
    ensure!(reasons.is_empty(), "{}", reasons.join("\n"));
    let before = if managed {
        Some(management::permissions::state(&db, &llm, id).map_err(anyhow::Error::msg)?)
    } else {
        None
    };
    if let Some(model) = swap_settings(db, id, old, target, provider)? {
        let api = llm.get_llm_provider(provider)?.api_type;
        let code = args["model_code"].as_str().context("请选择目标模型")?;
        management::sampling_defaults(db, id, model, system, &api, code).map_err(anyhow::Error::msg)?;
    }
    let mut result = management::profile_in_transaction(&db, &llm, "update", args, &system, dry_run, true)
        .map_err(anyhow::Error::msg)?;
    if let Some(before) = before {
        let after = management::permissions::state(&db, &llm, id).map_err(anyhow::Error::msg)?;
        ensure!(
            !management::permissions::expands(&before, &after),
            "切换后的通道权限发生扩大，请用户在助手设置里确认切换"
        );
    }
    // WAL commits each file independently. Commit the validated profile and its durable
    // intent in assistant.db first. Archiving and the matching receipt live together
    // in conversation.db. Restart can repeat the second phase exactly once.
    tx.execute("UPDATE assistant SET type_revision=max(type_revision+1,?2),local_type_revision=max(type_revision+1,?2)
        WHERE id=?1",params![id,chrono::Utc::now().timestamp_micros()])?;
    result["effective_when"] = json!("切换后使用新聊天，旧聊天可查看");
    let name = result["name"].as_str().context("助手名称为空")?;
    if dry_run {
        let archived = archive(&tx, id, name)?;
        return Ok((result, archived));
    }
    tx.commit()?;
    let tx = Transaction::new_unchecked(&db.conn, TransactionBehavior::Immediate)
        .context("助手配置已切换，历史会话等待恢复。请重新打开应用")?;
    let pending: bool = tx.query_row(
        "SELECT a.local_type_revision=a.type_revision AND a.type_revision>coalesce(c.revision,0)
        FROM assistant a LEFT JOIN assistant_chat_revision c ON c.assistant_id=a.id WHERE a.id=?1",
        [id],
        |r| r.get(0),
    )?;
    let archived = if pending {
        archive(&tx, id, name).context("助手配置已切换，历史会话等待恢复。请重新打开应用")?
    } else {
        Archived::default()
    };
    tx.commit().context("助手配置已切换，历史会话等待恢复。请重新打开应用")?;
    Ok((result, archived))
}

pub(crate) async fn switch(
    app: &AppHandle,
    args: &Value,
    dry_run: bool,
    managed: bool,
) -> Result<Value, String> {
    let id = args["assistant_id"].as_i64().ok_or("需要 assistant_id")?;
    let _exclusive = gate(id).try_write_owned().map_err(|_| "助手有请求正在处理，请结束后重试")?;
    if !dry_run {
        recover_revisions(app).map_err(|e| format!("恢复上次切换失败：{e}"))?;
    }
    let running = running_conversations(app).await;
    let (result, archived) = apply(app, args, dry_run, managed, &running).map_err(|e| format!("{e:#}"))?;
    if !dry_run {
        let _ = app.emit("conversation_data_changed", ());
        if let Some((old, new)) = archived.contact {
            let _ = app.emit(
                "butler_contact_reset",
                json!({"assistantId":id,"conversationId":new,"archivedConversationIds":old}),
            );
        }
        for group in archived.groups {
            crate::api::butler_group::changed(app, group);
        }
        management::changed(app, id).await;
        for conversation in archived.conversations {
            crate::api::ai::acp::release_live_conversation(app, conversation).await;
        }
    }
    Ok(result)
}

#[tauri::command]
pub async fn switch_assistant_type(
    app_handle: AppHandle,
    assistant_id: i64,
    target_type: i64,
    provider_id: i64,
    model_code: String,
) -> Result<(), String> {
    switch(
        &app_handle,
        &json!({"assistant_id":assistant_id,"assistant_type":target_type,
        "provider_id":provider_id,"model_code":model_code}),
        false,
        false,
    )
    .await?;
    Ok(())
}
