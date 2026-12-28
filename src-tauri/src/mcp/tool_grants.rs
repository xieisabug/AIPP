//! Local, user-issued approvals for verified external MCP targets. Never grant a dispatcher.
use crate::api::ai::{acp::AcpPermissionState, agent_driver::unattended::UnattendedKind};
use crate::db::{
    assistant_db::AssistantDatabase,
    conversation_db::{ConversationDatabase, Repository},
    mcp_db::{MCPDatabase, MCPServer, MCPServerTool, MCPToolCall, NewToolReviewLog},
    scheduled_task_db::{ScheduledTask, ScheduledTaskDatabase},
};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;
use tauri::{AppHandle, Manager};

static SESSION: LazyLock<String> = LazyLock::new(|| uuid::Uuid::new_v4().to_string());

pub(crate) fn init(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS tool_grant(
        id INTEGER PRIMARY KEY AUTOINCREMENT, assistant INTEGER NOT NULL, server INTEGER NOT NULL,
        tool TEXT NOT NULL, conversation INTEGER NOT NULL, session TEXT NOT NULL, task INTEGER NOT NULL,
        fingerprint TEXT NOT NULL, conditions TEXT NOT NULL, expires INTEGER, last_used INTEGER,
        UNIQUE(assistant,server,tool,conversation,session,task));
        CREATE TABLE IF NOT EXISTS tool_grant_use(
        id INTEGER PRIMARY KEY AUTOINCREMENT, grant_id INTEGER NOT NULL, assistant INTEGER NOT NULL,
        server INTEGER NOT NULL, tool TEXT NOT NULL, task INTEGER NOT NULL, conversation INTEGER NOT NULL,
        call_id INTEGER NOT NULL, signature TEXT NOT NULL, reason TEXT NOT NULL, used INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS grant_call ON tool_grant_use(call_id);")?;
    conn.execute("DELETE FROM tool_grant WHERE session<>'' AND session<>?1", [SESSION.as_str()])?;
    Ok(())
}

fn hash(data: Value) -> String {
    format!("{:x}", Sha256::digest(data.to_string().as_bytes()))
}

pub(crate) fn task_key(task: &ScheduledTask) -> String {
    hash(json!([task.id, task.created_time, task.assistant_id, task.task_prompt, task.butler_mode]))
}

/// External dispatchers and general-purpose execution tools must still go through review.
pub(crate) fn grantable_tool(name: &str) -> bool {
    let compact = name.trim().to_ascii_lowercase().replace(['_', '-', '.'], "");
    !compact.is_empty() && !matches!(compact.as_str(),
        "callmcptool" | "loadmcptool" | "loadmcpserver" | "runauthorizedoperation"
        | "shell" | "exec" | "bash" | "powershell" | "command" | "terminal" | "eval"
        | "executeshell" | "executecommand" | "executeshellcommand" | "executebash"
        | "runshellcommand" | "runshell" | "runcommand" | "runbash" | "runterminalcommand"
        | "executecode" | "runcode" | "executescript" | "runscript" | "runpython" | "executepython"
    )
}

fn live_task(app: &AppHandle, cid: i64, id: i64) -> Option<ScheduledTask> {
    let run = crate::scheduler::agent_run::active_task(cid)?;
    let db = ScheduledTaskDatabase::new(app).ok()?;
    let current = db.read_task(id).ok()??;
    if run.id != id || task_key(&run) != task_key(&current) {
        return None;
    }
    crate::scheduler::automation::active(&db, &current).ok()?;
    Some(current)
}

pub(crate) fn connection_key(db: &MCPDatabase, server: &MCPServer) -> Result<String, String> {
    if server.is_builtin
        || !matches!(server.transport_type.as_str(), "stdio" | "http" | "sse" | "http_api" | "managed_cli")
        || !server.is_enabled
        || server.command.as_deref().is_some_and(|c| c.trim().starts_with("aipp:"))
    {
        return Err("仅支持已启用的外部应用工具".into());
    }
    let connection = db.conn.query_row(
        "SELECT request_id, credential_ref, status, definition, config FROM app_connection WHERE server_id=?",
        [server.id], |r| Ok((r.get::<_,String>(0)?, r.get::<_,Option<String>>(1)?, r.get::<_,String>(2)?,
            r.get::<_,String>(3)?, r.get::<_,String>(4)?))).optional().map_err(|e|e.to_string())?;
    let mut identity = json!([
        server.id,
        server.created_time,
        server.transport_type,
        server.command,
        server.url,
        server.environment_variables,
        server.headers
    ]);
    if let Some((request, credential, status, definition, config)) = connection {
        if matches!(status.as_str(), "connecting" | "auth_required" | "disconnected") {
            return Err("请先重新连接应用".into());
        }
        identity = json!([identity, request, credential, definition, config]);
    }
    Ok(hash(identity))
}

pub(crate) fn tool_key(connection: &str, tool: &MCPServerTool, task: &str) -> String {
    hash(json!([connection, tool.id, tool.tool_name, tool.tool_description, tool.parameters, task]))
}

// Interactive approvals follow the exact name on this MCP server. Only bind the
// pending request to the current connection so it cannot move to another account.
pub(super) fn approval_key(connection: &str, tool: &MCPServerTool, task: &str) -> String {
    if task.is_empty() {
        hash(json!([connection, tool.tool_name]))
    } else {
        tool_key(connection, tool, task)
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Context {
    assistant_id: i64,
    server_id: i64,
    conversation_id: i64,
    tool: String,
    fingerprint: String,
    #[serde(skip)]
    args: Value,
    #[serde(skip)]
    task: i64,
}

impl Context {
    pub(crate) fn interactive(
        app: &AppHandle,
        db: &MCPDatabase,
        cid: i64,
        server: &MCPServer,
        name: &str,
        parameters: &str,
    ) -> Option<Self> {
        let conv =
            ConversationDatabase::new(app).ok()?.conversation_repo().ok()?.read(cid).ok()??;
        if conv.conversation_kind == "butler_contact_archive" || UnattendedKind::of(&conv.conversation_kind).is_some() {
            return None;
        }
        let assistant = conv.assistant_id?;
        super::apps::access::validate_execution(app, server, name, Some(cid)).ok()?;
        Self::target(db, assistant, cid, server, name, parameters, None)
    }

    fn target(
        db: &MCPDatabase,
        assistant: i64,
        cid: i64,
        server: &MCPServer,
        name: &str,
        parameters: &str,
        task: Option<&ScheduledTask>,
    ) -> Option<Self> {
        if assistant <= 0 || cid <= 0 || !grantable_tool(name) {
            return None;
        }
        let args: Value = serde_json::from_str(parameters).ok()?;
        if !args.is_object() {
            return None;
        }
        let connection = connection_key(db, server).ok()?;
        let tools = db.get_mcp_server_tools(server.id).ok()?;
        let mut matches = tools.iter().filter(|t| t.tool_name == name);
        let tool = matches.next()?;
        if matches.next().is_some() || !tool.is_enabled {
            return None;
        }
        Some(Self {
            assistant_id: assistant,
            server_id: server.id,
            conversation_id: cid,
            tool: name.into(),
            fingerprint: approval_key(&connection, tool, &task.map(task_key).unwrap_or_default()),
            args,
            task: task.map_or(0, |t| t.id),
        })
    }

    pub(crate) fn still_allowed(&self, db: &MCPDatabase, previous: &Self) -> bool {
        self.signature() == previous.signature()
            && self.matching(db, chrono::Utc::now().timestamp()).ok().flatten().is_some()
    }

    fn signature(&self) -> String {
        hash(json!([self.fingerprint, self.conversation_id, self.assistant_id, self.args]))
    }

    fn matching(&self, db: &MCPDatabase, now: i64) -> rusqlite::Result<Option<(i64, String)>> {
        // task=0 includes existing interactive grants written with a definition fingerprint.
        // Keep their IDs, limits, expiry and history intact across tool refreshes.
        let mut stmt = db.conn.prepare(
            "SELECT id,conversation,conditions FROM tool_grant
            WHERE assistant=?1 AND server=?2 AND tool=?3 AND task=?4
            AND (task=0 OR fingerprint=?5)
            AND (expires IS NULL OR expires>?6)
            AND ((conversation=0 AND session='') OR (conversation=?7 AND session=?8))
            ORDER BY conversation DESC",
        )?;
        let rows = stmt.query_map(
            params![
                self.assistant_id,
                self.server_id,
                self.tool,
                self.task,
                self.fingerprint,
                now,
                self.conversation_id,
                SESSION.as_str()
            ],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)),
        )?;
        for row in rows {
            let (id, conversation, raw) = row?;
            let Ok(Value::Object(fields)) = serde_json::from_str(&raw) else { continue };
            if fields.iter().all(|(key, value)| self.args.get(key) == Some(value)) {
                let scope = if self.task > 0 {
                    "定时任务"
                } else if conversation > 0 {
                    "本会话"
                } else {
                    "助手"
                };
                return Ok(Some((id, format!("已通过{scope}授权"))));
            }
        }
        Ok(None)
    }

    pub(crate) fn admit(
        &self,
        db: &MCPDatabase,
        server: &MCPServer,
        call_id: i64,
    ) -> Option<String> {
        let now = chrono::Utc::now().timestamp();
        let tx = db.conn.unchecked_transaction().ok()?;
        let (id, reason) = self.matching(db, now).ok()??;
        tx.execute("UPDATE tool_grant SET last_used=? WHERE id=?", params![now, id]).ok()?;
        tx.execute("INSERT INTO tool_grant_use(grant_id,assistant,server,tool,task,conversation,call_id,signature,reason,used)
            VALUES(?,?,?,?,?,?,?,?,?,?)",params![id,self.assistant_id,self.server_id,self.tool,self.task,self.conversation_id,
                call_id,self.signature(),reason,now]).ok()?;
        db.insert_tool_review_log(&NewToolReviewLog {
            conversation_id: self.conversation_id,
            mcp_tool_call_id: call_id,
            server_name: server.name.clone(),
            tool_name: self.tool.clone(),
            parameters: "{}".into(),
            model_code: "AIPP".into(),
            provider_id: None,
            verdict: "granted".into(),
            reason: reason.clone(),
            duration_ms: 0,
            error_detail: None,
        })
        .ok()?;
        tx.commit().ok()?;
        Some(reason)
    }
}

pub(crate) fn admit_call(
    app: &AppHandle,
    call: &MCPToolCall,
    server: &MCPServer,
    task: Option<&ScheduledTask>,
) -> Option<String> {
    if server.is_builtin || call.id <= 0 || call.status != "pending" || server.id != call.server_id
    {
        return None;
    }
    let db = MCPDatabase::new(app).ok()?;
    super::apps::access::validate_call(&db.conn, server.id, call.id).ok()?;
    let target = if let Some(task) = task {
        let current = live_task(app, call.conversation_id, task.id)?;
        if task_key(&current) != task_key(task) {
            return None;
        }
        super::apps::access::validate_execution(
            app,
            server,
            &call.tool_name,
            Some(call.conversation_id),
        )
        .ok()?;
        Context::target(
            &db,
            task.assistant_id,
            call.conversation_id,
            server,
            &call.tool_name,
            &call.parameters,
            Some(task),
        )?
    } else {
        Context::interactive(
            app,
            &db,
            call.conversation_id,
            server,
            &call.tool_name,
            &call.parameters,
        )?
    };
    target.admit(&db, server, call.id)
}

// Recheck after plugin hooks and immediately before dispatch, including revocation during admission.
pub(crate) fn verify_call(
    app: &AppHandle,
    db: &MCPDatabase,
    call: &MCPToolCall,
    server: &MCPServer,
) -> Result<(), String> {
    if call.id <= 0 {
        return Ok(());
    }
    let used = db.conn.query_row("SELECT grant_id,task,signature FROM tool_grant_use WHERE call_id=? ORDER BY id DESC LIMIT 1",
        [call.id], |r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?))).optional().map_err(|e|e.to_string())?;
    let Some((id, task, signature)) = used else { return Ok(()) };
    let error = "授权、工具或参数已变化，请重新发起调用";
    let target = if task > 0 {
        let task = live_task(app, call.conversation_id, task).ok_or(error)?;
        Context::target(
            db,
            task.assistant_id,
            call.conversation_id,
            server,
            &call.tool_name,
            &call.parameters,
            Some(&task),
        )
    } else {
        Context::interactive(
            app,
            db,
            call.conversation_id,
            server,
            &call.tool_name,
            &call.parameters,
        )
    }
    .ok_or(error)?;
    if target.signature() != signature
        || target
            .matching(db, chrono::Utc::now().timestamp())
            .map_err(|e| e.to_string())?
            .map(|m| m.0)
            != Some(id)
    {
        return Err(error.into());
    }
    Ok(())
}

#[derive(Deserialize)]
pub(crate) struct Source {
    call_id: Option<i64>,
    request_id: Option<String>,
}

#[tauri::command]
pub(crate) async fn tool_grant_context(app: AppHandle, source: Source) -> Option<Context> {
    if let Some(id) = source.request_id {
        return app.state::<AcpPermissionState>().grant_context(&id).await;
    }
    let db = MCPDatabase::new(&app).ok()?;
    let call = db.get_mcp_tool_call(source.call_id?).ok()?;
    if call.status != "pending" {
        return None;
    }
    let server = db.get_mcp_server(call.server_id).ok()?;
    if server.is_builtin {
        return None;
    }
    super::apps::access::validate_call(&db.conn, server.id, call.id).ok()?;
    Context::interactive(
        &app,
        &db,
        call.conversation_id,
        &server,
        &call.tool_name,
        &call.parameters,
    )
}

#[path = "tool_grants_api.rs"]
mod api;
pub(crate) use api::*;
