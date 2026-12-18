//! 总管家只在本机临时会话中处理当前请求，审核结论仍记在原任务的工具调用上。
use super::{agent, run_api_loop, ApiLoop, UnattendedLoopObserver, UnattendedToolGate};
use crate::api::ai::agent_driver::unattended::{release_background_session, stop_background_turn};
use crate::api::assistant_api::AssistantDetail;
use crate::db::conversation_db::ConversationDatabase;
use crate::db::mcp_db::{MCPDatabase, MCPServer};
use crate::scheduler::{escalation::APPROVAL_KIND, gate::Admission};
use tauri::Manager;
use tokio_util::sync::CancellationToken;

const ROLE: &str = "你是总管家。本轮只裁决定时任务的一个操作。仅依据提供的任务指令与本次操作资料判断，不执行任务、不调用其他工具、不上报进度。只调用 schedule_task 的 decide 一次。";

pub(crate) struct Session {
    pub id: i64,
    app: tauri::AppHandle,
    assistant: AssistantDetail,
    cancel: CancellationToken,
}

fn create_session(conn: &rusqlite::Connection, assistant_id: i64) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO conversation(name,assistant_id,conversation_kind,is_hidden_from_normal_chat_list)
         VALUES ('定时任务裁决',?1,?2,1)",
        rusqlite::params![assistant_id, APPROVAL_KIND],
    )?;
    Ok(conn.last_insert_rowid())
}

/// 上次退出时可能来不及运行异步清理。先取快照，再排除本进程已经开始运行的情况。
pub(super) fn cleanup_interrupted(app: &tauri::AppHandle) -> rusqlite::Result<()> {
    let conn = ConversationDatabase::new(app)?.get_connection()?;
    let mut stmt = conn.prepare(
        "SELECT id FROM conversation WHERE conversation_kind=?1 AND is_hidden_from_normal_chat_list=1"
    )?;
    let ids = stmt.query_map([APPROVAL_KIND], |row| row.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    drop(conn);
    if !super::scheduled_run_cancel_registry().lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
        return Ok(());
    }
    for id in ids {
        if let Err(error) = super::cleanup_conversation(app, id) {
            tracing::warn!(id, %error, "清理上次中断的裁决会话失败");
        }
    }
    Ok(())
}

impl Session {
    pub(crate) fn open(app: &tauri::AppHandle) -> Result<Self, String> {
        let main = crate::api::butler_api::active_butler_main_conversation_id(app)?
            .ok_or("当前没有总管家主会话可以转交裁决")?;
        let db = ConversationDatabase::new(app).map_err(|e| e.to_string())?;
        let assistant_id = db.get_connection().map_err(|e| e.to_string())?.query_row(
            "SELECT assistant_id FROM conversation WHERE id=?1 AND conversation_kind='butler_main'",
            [main], |row| row.get::<_, i64>(0),
        ).map_err(|e| format!("读取总管家身份失败：{e}"))?;
        let assistant = super::get_assistant(app.clone(), assistant_id)?;
        if !crate::api::butler_api::is_butler_system_assistant(&assistant.assistant) {
            return Err("无法核实总管家身份".into());
        }
        let id = db.with_write_connection(|conn| Ok(create_session(conn, assistant_id)?))
            .map_err(|e| format!("创建裁决会话失败：{e}"))?;
        Ok(Self { id, app: app.clone(), assistant, cancel: CancellationToken::new() })
    }

    pub(crate) async fn run(&self, request_id: &str, display: String, runtime: String) -> Result<(), String> {
        let app = &self.app;
        let assistant_id = self.assistant.assistant.id;
        crate::api::mobile_capability::ensure_assistant_execution(
            app, assistant_id, "scheduled_approval", &self.id.to_string(),
        ).await?;
        let db = ConversationDatabase::new(app).map_err(|e| e.to_string())?;
        let save = |role: &str, text: String| {
            let now = chrono::Utc::now();
            crate::api::ai_api::save_message_with_metadata(
                &db, None, self.id, role.into(), text, None, None,
                Some(now), Some(now), 0, None, None, None,
            ).map_err(|e| e.to_string())
        };
        if self.assistant.assistant.assistant_type == Some(4) {
            let user = save("user", runtime.clone())?;
            agent::dispatch(app, &self.assistant, self.id, user.id, ROLE.into(), runtime, display).await?;
            let activity = app.state::<crate::ConversationActivityManager>();
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                if !activity.get_runtime_state(self.id).await.is_running {
                    if let Some(reply) = agent::finished_reply(app, self.id, user.id) {
                        return if reply.message_type == "error" { Err(reply.content) } else { Ok(()) };
                    }
                }
            }
        }

        let model = self.assistant.model.first().ok_or("总管家未配置模型")?;
        let detail = super::LLMDatabase::new(app).map_err(|e| e.to_string())?
            .get_model_for_request(&model.provider_id, &model.model_code).map_err(|e| e.to_string())?;
        let tools = crate::mcp::MCPInfoForAssistant {
            use_native_toolcall: self.assistant.model_configs.iter()
                .find(|config| config.name == "use_native_toolcall")
                .and_then(|config| config.value.as_deref()) == Some("true"),
            dynamic_loading_enabled: false,
            enabled_servers: crate::mcp::butler_tools::approval_tools(app).map_err(|e| e.to_string())?,
        };
        let system = if tools.use_native_toolcall {
            ROLE.to_string()
        } else {
            super::format_mcp_prompt(ROLE.to_string(), &tools).await
        };
        save("system", system)?;
        save("user", runtime)?;
        let result = run_api_loop(ApiLoop {
            app_handle: app, conversation_db: &db, conversation_id: self.id, run_id: request_id,
            assistant_detail: &self.assistant, model_detail: &detail, mcp_info: &tools,
            cancel_token: &self.cancel, gate: self, observer: self,
        }).await?;
        match result.status {
            super::AgenticLoopStatus::Completed { .. } => Ok(()),
            status => Err(status.to_string()),
        }
    }
}

// 既覆盖正常返回，也覆盖上游在裁决期间停止或直接丢弃等待中的 future。
impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.cancel();
        let id = self.id;
        let app = self.app.clone();
        let native = self.assistant.assistant.assistant_type == Some(4);
        tauri::async_runtime::spawn(async move {
            if native {
                stop_background_turn(&app, id).await;
                release_background_session(&app, id).await;
            }
            if let Err(error) = super::cleanup_conversation(&app, id) {
                tracing::warn!(id, %error, "清理定时任务裁决会话失败");
            }
        });
    }
}

pub(crate) fn check_tool(server: &MCPServer, tool: &str, parameters: &str) -> Result<(), String> {
    if server.is_builtin && server.command.as_deref() == Some("aipp:agent") && tool == "schedule_task" {
        let args: serde_json::Value = serde_json::from_str(parameters).map_err(|e| e.to_string())?;
        if args["action"] == "decide" {
            return Ok(());
        }
    }
    Err("裁决会话只能调用 schedule_task.decide".into())
}

impl UnattendedLoopObserver for Session {}

#[async_trait::async_trait]
impl UnattendedToolGate for Session {
    async fn admit(&self, call_id: i64, _: &str) -> Admission {
        let check = || -> Result<(), String> {
            let db = MCPDatabase::new(&self.app).map_err(|e| e.to_string())?;
            let call = db.get_mcp_tool_call(call_id).map_err(|e| e.to_string())?;
            if call.conversation_id != self.id {
                return Err("裁决会话不匹配".into());
            }
            let server = db.get_mcp_server(call.server_id).map_err(|e| e.to_string())?;
            check_tool(&server, &call.tool_name, &call.parameters)
        };
        match check() {
            Ok(()) => Admission::Run("提交本次裁决".into()),
            Err(reason) => Admission::Refuse(reason),
        }
    }
}

#[cfg(test)]
#[path = "approval_tests.rs"]
mod tests;
