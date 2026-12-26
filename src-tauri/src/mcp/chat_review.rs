//! 桌面端的会话审核和命令白名单。不从同步配置或远端消息读取危险模式。
//! 白名单只存执行条件的摘要，管理页从原调用读取命令。
use super::builtin_mcp::operation::{bash_ops::BashOperations, types::ExecuteBashRequest};
use crate::db::{
    assistant_db::AssistantDatabase,
    conversation_db::ConversationDatabase,
    mcp_db::{MCPDatabase, MCPServer, MCPToolCall, NewToolReviewLog},
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;
use tauri::{AppHandle, Emitter, WebviewWindow};

static SESSION: LazyLock<String> = LazyLock::new(|| uuid::Uuid::new_v4().to_string());

pub(crate) fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS chat_review_mode(
        assistant INTEGER NOT NULL, conversation INTEGER NOT NULL, session TEXT NOT NULL,
        mode TEXT NOT NULL, PRIMARY KEY(assistant,conversation));
        CREATE TABLE IF NOT EXISTS chat_local_turn(
        message INTEGER PRIMARY KEY, conversation INTEGER NOT NULL, assistant INTEGER NOT NULL, session TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS chat_peer_turn(
        message INTEGER PRIMARY KEY, conversation INTEGER NOT NULL, assistant INTEGER NOT NULL, session TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS chat_shell_grant(
        id INTEGER PRIMARY KEY AUTOINCREMENT, assistant INTEGER NOT NULL, conversation INTEGER NOT NULL,
        session TEXT NOT NULL, signature TEXT NOT NULL, source_call INTEGER NOT NULL, uses INTEGER NOT NULL DEFAULT 0,
        last_used INTEGER, UNIQUE(assistant,conversation,signature));
        CREATE TABLE IF NOT EXISTS chat_shell_use(
        call_id INTEGER PRIMARY KEY, grant_id INTEGER NOT NULL, signature TEXT NOT NULL);")?;
    for table in ["chat_review_mode", "chat_local_turn", "chat_peer_turn", "chat_shell_grant"] {
        conn.execute(
            &format!("DELETE FROM {table} WHERE session<>'' AND session<>?"),
            [SESSION.as_str()],
        )?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Off,
    AutoModel,
    Always,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::AutoModel => "auto_model",
            Self::Always => "always",
        }
    }
}

pub(crate) fn chat_window(label: &str) -> bool {
    matches!(label, "chat_ui" | "butler_experiment")
}

fn check_ui(window: &WebviewWindow) -> Result<(), String> {
    if cfg!(mobile) || !(chat_window(window.label()) || window.label() == "config") {
        return Err("仅桌面聊天和助手设置支持操作授权".into());
    }
    Ok(())
}

fn ordinary(app: &AppHandle, assistant: i64) -> Result<(), String> {
    let record = AssistantDatabase::new(app)
        .and_then(|db| db.get_assistant(assistant))
        .map_err(|e| e.to_string())?;
    if assistant <= 0 || record.assistant_type.unwrap_or(0) != 0 {
        return Err("仅支持普通助手".into());
    }
    Ok(())
}

fn scope(conn: &Connection, assistant: i64, cid: i64) -> rusqlite::Result<bool> {
    let kind: String = conn.query_row(
        "SELECT conversation_kind FROM conversation WHERE id=? AND assistant_id=?",
        [cid, assistant],
        |r| r.get(0),
    )?;
    match kind.as_str() {
        "normal" => Ok(false),
        "butler_main" | "butler_contact" => Ok(true),
        _ => Err(rusqlite::Error::QueryReturnedNoRows),
    }
}

fn put(conn: &Connection, assistant: i64, cid: i64, mode: Mode) -> rusqlite::Result<()> {
    let session = if cid == 0 { "" } else { SESSION.as_str() };
    conn.execute("INSERT OR REPLACE INTO chat_review_mode(assistant,conversation,session,mode) VALUES(?,?,?,?)",
        params![assistant,cid,session,mode.name()])?;
    Ok(())
}

pub(crate) fn bind_local_turn(
    app: &AppHandle,
    assistant: i64,
    cid: i64,
    message: i64,
    initial: Option<Mode>,
) -> Result<(), String> {
    let db = MCPDatabase::new(app).map_err(|e| e.to_string())?;
    let tx = db.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute("INSERT OR REPLACE INTO chat_local_turn(message,conversation,assistant,session) VALUES(?,?,?,?)",
        params![message,cid,assistant,SESSION.as_str()]).map_err(|e|e.to_string())?;
    if let Some(mode) = initial {
        // A conversation-created event may already have let the user switch again.
        tx.execute("INSERT OR IGNORE INTO chat_review_mode(assistant,conversation,session,mode) VALUES(?,?,?,?)",
            params![assistant,cid,SESSION.as_str(),mode.name()]).map_err(|e|e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    if initial.is_some() {
        let _ = app.emit("chat-review-changed", assistant);
    }
    Ok(())
}

// 单独登记协作来源。即使投递时还没开启「一直允许」，同一轮后续工具也能读取最新选择。
pub(crate) fn bind_peer_turn(
    conn: &Connection,
    assistant: i64,
    cid: i64,
    message: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO chat_peer_turn(message,conversation,assistant,session) VALUES(?,?,?,?)",
        params![message, cid, assistant, SESSION.as_str()],
    )?;
    Ok(())
}

fn resolve(
    conn: &Connection,
    assistant: i64,
    cid: i64,
    butler: bool,
    base: &str,
) -> rusqlite::Result<Mode> {
    let choice:Option<String>=conn.query_row("SELECT mode FROM chat_review_mode WHERE assistant=?1
        AND ((conversation=?2 AND session=?3) OR (conversation=0 AND ?4=0)) ORDER BY conversation DESC LIMIT 1",
        params![assistant,cid,SESSION.as_str(),butler],|r|r.get(0)).optional()?;
    Ok(match choice.as_deref() {
        Some("always") => Mode::Always,
        Some("auto_model") => Mode::AutoModel,
        None if butler || base == "auto_model" => Mode::AutoModel,
        _ => Mode::Off,
    })
}

#[tauri::command]
pub(crate) fn chat_review_state(
    window: WebviewWindow,
    app: AppHandle,
    assistant_id: i64,
    conversation_id: i64,
) -> Result<Value, String> {
    check_ui(&window)?;
    ordinary(&app, assistant_id)?;
    let butler = if conversation_id == 0 {
        false
    } else {
        let conn = ConversationDatabase::new(&app)
            .and_then(|db| db.get_connection())
            .map_err(|e| e.to_string())?;
        scope(&conn, assistant_id, conversation_id).map_err(|_| "当前会话不支持切换审核方式")?
    };
    let base = super::tool_review::read_review_mode(&app, assistant_id);
    let db = MCPDatabase::new(&app).map_err(|e| e.to_string())?;
    let mode = resolve(&db.conn, assistant_id, conversation_id, butler, &base)
        .map_err(|e| e.to_string())?;
    let default = resolve(&db.conn, assistant_id, 0, false, &base).map_err(|e| e.to_string())?;
    Ok(json!({"mode":mode,"persistent":default==Mode::Always,"butler":butler}))
}

#[tauri::command]
pub(crate) fn set_chat_review_mode(
    window: WebviewWindow,
    app: AppHandle,
    assistant_id: i64,
    conversation_id: i64,
    mode: Mode,
    persistent: bool,
) -> Result<(), String> {
    check_ui(&window)?;
    ordinary(&app, assistant_id)?;
    if conversation_id != 0 {
        let conn = ConversationDatabase::new(&app)
            .and_then(|db| db.get_connection())
            .map_err(|e| e.to_string())?;
        let butler = scope(&conn, assistant_id, conversation_id)
            .map_err(|_| "当前会话不支持切换审核方式")?;
        if butler && persistent {
            return Err("管家私聊只能为本会话设置审核方式".into());
        }
    } else if !persistent {
        return Err("请选择会话".into());
    }
    let db = MCPDatabase::new(&app).map_err(|e| e.to_string())?;
    let tx = db.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    if persistent {
        if mode == Mode::Always {
            put(&tx, assistant_id, 0, mode).map_err(|e| e.to_string())?;
        } else {
            tx.execute(
                "DELETE FROM chat_review_mode WHERE assistant=? AND conversation=0",
                [assistant_id],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    if conversation_id > 0 {
        if persistent {
            tx.execute(
                "DELETE FROM chat_review_mode WHERE assistant=? AND conversation=?",
                [assistant_id, conversation_id],
            )
            .map_err(|e| e.to_string())?;
        } else {
            put(&tx, assistant_id, conversation_id, mode).map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    let _ = app.emit("chat-review-changed", assistant_id);
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum TurnScope {
    Direct { butler: bool },
    Peer,
}

// 只认本机登记的本轮输入。同一个私聊还可能收到飞书消息或后台续跑。
fn local_scope(
    history: &Connection,
    local: &Connection,
    assistant: i64,
    cid: i64,
    source: i64,
) -> rusqlite::Result<TurnScope> {
    let butler = scope(history, assistant, cid)?;
    let message:i64=history.query_row("SELECT id FROM message WHERE conversation_id=? AND message_type='user' AND id<=? ORDER BY id DESC LIMIT 1",
        [cid,source],|r|r.get(0))?;
    local.query_row(
        "SELECT 0 FROM chat_local_turn
         WHERE message=?1 AND conversation=?2 AND assistant=?3 AND session=?4
         UNION ALL
         SELECT 1 FROM chat_peer_turn
         WHERE message=?1 AND conversation=?2 AND assistant=?3 AND session=?4 AND ?5",
        params![message, cid, assistant, SESSION.as_str(), butler],
        |row| match row.get::<_, bool>(0)? {
            true => Ok(TurnScope::Peer),
            false => Ok(TurnScope::Direct { butler }),
        },
    )
}

fn local_call(
    app: &AppHandle,
    db: &MCPDatabase,
    assistant: i64,
    call: &MCPToolCall,
) -> Option<TurnScope> {
    if cfg!(mobile) || call.subtask_id.is_some() {
        return None;
    }
    let history = ConversationDatabase::new(app).ok()?.get_connection().ok()?;
    local_scope(
        &history,
        &db.conn,
        assistant,
        call.conversation_id,
        call.assistant_message_id.or(call.message_id)?,
    )
    .ok()
}

fn digest(value: &Value) -> String {
    format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
}

fn signature(request: &ExecuteBashRequest, shell: &str, cwd: &str) -> String {
    digest(&json!([
        shell,
        cwd,
        request.command,
        BashOperations::resolve_timeout_ms(request.timeout),
        request.run_in_background.unwrap_or(false)
    ]))
}

fn shell_request(server: &MCPServer, call: &MCPToolCall) -> Option<ExecuteBashRequest> {
    if !server.is_builtin
        || server.id != call.server_id
        || server.command.as_deref() != Some("aipp:operation")
        || call.tool_name != "execute_bash"
    {
        return None;
    }
    let args: Value = serde_json::from_str(&call.parameters).ok()?;
    if args.as_object()?.keys().any(|key| {
        !matches!(key.as_str(), "command" | "description" | "timeout" | "run_in_background")
    }) {
        return None;
    }
    let request: ExecuteBashRequest = serde_json::from_value(args).ok()?;
    if request.command.trim().is_empty()
        || request.command.contains("<vault:")
        || request.command.contains("vault://")
    {
        return None;
    }
    Some(request)
}

fn shell_details(app: &AppHandle, server: &MCPServer, call: &MCPToolCall) -> Option<Value> {
    let request = shell_request(server, call)?;
    let program =
        BashOperations::get_shell_command(Some(app), &request.command, None).ok()?.program;
    let cwd = std::env::current_dir().ok()?.into_os_string().into_string().ok()?;
    Some(
        json!({"signature":signature(&request,&program,&cwd),"command":request.command,"shell":program,"cwd":cwd,
        "timeout":BashOperations::resolve_timeout_ms(request.timeout),"background":request.run_in_background.unwrap_or(false)}),
    )
}

fn candidate(app: &AppHandle, db: &MCPDatabase, id: i64) -> Option<Value> {
    let call = db.get_mcp_tool_call(id).ok()?;
    if call.status != "pending" {
        return None;
    }
    let server = db.get_mcp_server(call.server_id).ok()?;
    let mut target = shell_details(app, &server, &call)?;
    let assistant: i64 = db.conn.query_row(
        "SELECT assistant FROM chat_local_turn WHERE conversation=? AND message<=? ORDER BY message DESC LIMIT 1",
        [call.conversation_id, call.assistant_message_id.or(call.message_id)?],
        |row| row.get(0),
    ).ok()?;
    let TurnScope::Direct { butler } = local_call(app, db, assistant, &call)? else {
        return None;
    };
    target["assistant"] = assistant.into();
    target["conversation"] = call.conversation_id.into();
    target["butler"] = butler.into();
    Some(target)
}

#[tauri::command]
pub(crate) fn shell_grant_preview(
    window: WebviewWindow,
    app: AppHandle,
    call_id: i64,
) -> Result<Option<Value>, String> {
    check_ui(&window)?;
    let db = MCPDatabase::new(&app).map_err(|e| e.to_string())?;
    Ok(candidate(&app, &db, call_id))
}

#[tauri::command]
pub(crate) fn save_shell_grant(
    window: WebviewWindow,
    app: AppHandle,
    call_id: i64,
    preview: Value,
    persistent: bool,
) -> Result<(), String> {
    check_ui(&window)?;
    let db = MCPDatabase::new(&app).map_err(|e| e.to_string())?;
    let tx = db.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let target = candidate(&app, &db, call_id).ok_or("命令已处理或不支持授权")?;
    if target != preview || (persistent && target["butler"] == true) {
        return Err("命令或授权范围已变化，请重新确认".into());
    }
    let cid = if persistent { 0 } else { target["conversation"].as_i64().ok_or("无效会话")? };
    let session = if persistent { "" } else { SESSION.as_str() };
    tx.execute("INSERT OR IGNORE INTO chat_shell_grant(assistant,conversation,session,signature,source_call) VALUES(?,?,?,?,?)",
        params![target["assistant"].as_i64(),cid,session,target["signature"].as_str(),call_id]).map_err(|e|e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub(crate) fn shell_grants(
    window: WebviewWindow,
    app: AppHandle,
    assistant_id: i64,
    revoke: Option<i64>,
) -> Result<Vec<Value>, String> {
    check_ui(&window)?;
    let db = MCPDatabase::new(&app).map_err(|e| e.to_string())?;
    if let Some(id) = revoke {
        db.conn
            .execute("DELETE FROM chat_shell_grant WHERE assistant=? AND id=?", [assistant_id, id])
            .map_err(|e| e.to_string())?;
    }
    let mut stmt = db
        .conn
        .prepare(
            "SELECT g.id,g.conversation,g.uses,g.last_used,c.parameters FROM chat_shell_grant g
        LEFT JOIN mcp_tool_call c ON c.id=g.source_call WHERE g.assistant=? ORDER BY g.id DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows=stmt.query_map([assistant_id],|r|{
        let args=r.get::<_,Option<String>>(4)?.and_then(|s|serde_json::from_str::<ExecuteBashRequest>(&s).ok());
        Ok(json!({"id":r.get::<_,i64>(0)?,"conversation":r.get::<_,i64>(1)?,"uses":r.get::<_,i64>(2)?,
            "last_used":r.get::<_,Option<i64>>(3)?,"command":args.map(|a|a.command)}))
    }).map_err(|e|e.to_string())?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| e.to_string())
}

fn matching(
    conn: &Connection,
    assistant: i64,
    cid: i64,
    butler: bool,
    sig: &str,
) -> rusqlite::Result<Option<i64>> {
    conn.query_row("SELECT id FROM chat_shell_grant WHERE assistant=? AND signature=?
        AND ((conversation=? AND session=?) OR (conversation=0 AND ?=0)) ORDER BY conversation DESC LIMIT 1",
        params![assistant,sig,cid,SESSION.as_str(),butler],|r|r.get(0)).optional()
}

fn allow_danger(server: &MCPServer, call: &MCPToolCall) -> bool {
    // Keep mandatory approvals and indirect dispatch outside the bypass.
    !matches!(server.command.as_deref(), Some("aipp:superadmin" | "aipp:vault"))
        && !matches!(call.tool_name.as_str(), "call_mcp_tool" | "run_authorized_operation")
        && !call.parameters.contains("<vault:")
}

pub(crate) enum Decision {
    Manual,
    Review,
    Granted(&'static str),
}

pub(crate) fn decide(
    app: &AppHandle,
    db: &MCPDatabase,
    assistant: i64,
    call: &MCPToolCall,
    server: &MCPServer,
    base: &str,
) -> Result<Decision, String> {
    let Some(origin) = local_call(app, db, assistant, call) else {
        return Ok(if base == "auto_model" { Decision::Review } else { Decision::Manual });
    };
    decide_for_turn(db, assistant, call, server, base, origin, || shell_details(app, server, call))
}

fn decide_for_turn(
    db: &MCPDatabase,
    assistant: i64,
    call: &MCPToolCall,
    server: &MCPServer,
    base: &str,
    origin: TurnScope,
    shell: impl FnOnce() -> Option<Value>,
) -> Result<Decision, String> {
    let butler = match origin {
        TurnScope::Direct { butler } => butler,
        TurnScope::Peer => true,
    };
    let mode = resolve(&db.conn, assistant, call.conversation_id, butler, base)
        .map_err(|e| e.to_string())?;
    if mode == Mode::Always {
        if !allow_danger(server, call) {
            return Ok(Decision::Manual);
        }
        return record_admission(db, call, None);
    }
    // 命令白名单只适用于用户本人发起的调用。
    if origin == TurnScope::Peer {
        return Ok(Decision::Review);
    }
    if let Some(target) = shell() {
        let sig = target["signature"].as_str().ok_or("无效的命令")?;
        if let Some(id) = matching(&db.conn, assistant, call.conversation_id, butler, sig)
            .map_err(|e| e.to_string())?
        {
            return record_admission(db, call, Some((id, sig)));
        }
    }
    Ok(if mode == Mode::AutoModel { Decision::Review } else { Decision::Manual })
}

fn record_admission(
    db: &MCPDatabase,
    call: &MCPToolCall,
    grant: Option<(i64, &str)>,
) -> Result<Decision, String> {
    let tx = db.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let reason = if let Some((id, sig)) = grant {
        let changed = tx
            .execute(
                "UPDATE chat_shell_grant SET uses=uses+1,last_used=? WHERE id=? AND signature=?",
                params![chrono::Utc::now().timestamp(), id, sig],
            )
            .map_err(|e| e.to_string())?;
        if changed != 1 {
            return Err("命令授权已撤销".into());
        }
        tx.execute(
            "INSERT INTO chat_shell_use(call_id,grant_id,signature) VALUES(?,?,?)",
            params![call.id, id, sig],
        )
        .map_err(|e| e.to_string())?;
        "已按命令白名单放行"
    } else {
        "已按危险模式放行"
    };
    db.insert_tool_review_log(&NewToolReviewLog {
        conversation_id: call.conversation_id,
        mcp_tool_call_id: call.id,
        server_name: call.server_name.clone(),
        tool_name: call.tool_name.clone(),
        parameters: "{}".into(),
        model_code: "AIPP".into(),
        provider_id: None,
        verdict: "granted".into(),
        reason: reason.into(),
        duration_ms: 0,
        error_detail: None,
    })
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(Decision::Granted(reason))
}

pub(crate) fn verify(
    app: &AppHandle,
    db: &MCPDatabase,
    call: &MCPToolCall,
    server: &MCPServer,
) -> Result<(), String> {
    let used=db.conn.query_row("SELECT u.signature,g.assistant FROM chat_shell_use u LEFT JOIN chat_shell_grant g ON u.grant_id=g.id AND u.signature=g.signature WHERE u.call_id=?",
        [call.id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<i64>>(1)?))).optional().map_err(|e|e.to_string())?;
    if let Some((sig, owner)) = used {
        let error = "命令授权已撤销或命令发生变化，请重新发起调用";
        let assistant = owner.ok_or(error)?;
        if !matches!(local_call(app, db, assistant, call), Some(TurnScope::Direct { .. })) {
            return Err(error.into());
        }
        if shell_details(app, server, call).ok_or(error)?["signature"] != sig {
            return Err(error.into());
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "chat_review_tests.rs"]
mod tests;
