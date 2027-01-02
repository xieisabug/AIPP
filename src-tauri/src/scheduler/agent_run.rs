//! Agent 助手（本机智能体）执行定时任务时的运行登记与准入。
//!
//! 运行期间按会话登记任务、执行助手名、运行编号和停止令牌。两条准入：
//! - 智能体经 MCP 桥接调用 AIPP 工具：与普通模型的定时任务相同（`gate::admit`，含总管家裁决）；
//! - 智能体自己的权限请求（它的自动审核没放行、转来询问的操作）：AIPP 自动审核，不通过直接拒绝，不挂起等人。
//!
//! 没有登记的会话（运行已结束或不在本进程）一律拒绝。

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use tokio_util::sync::CancellationToken;

use crate::api::ai::acp::AcpPermissionRequestEvent;
use crate::api::ai::agent_driver::native_agents::{review_outcome, ReviewOutcome};
use crate::api::ai::agent_driver::unattended::needs_operation_fallback;
use crate::api::assistant_api::AssistantDetail;
use crate::db::llm_db::LLMDatabase;
use crate::db::mcp_db::{MCPDatabase, MCPServer};
use crate::db::scheduled_task_db::ScheduledTask;
use crate::mcp::builtin_mcp::contains_manual_review_command_keyword;
use crate::scheduler::gate::{self, Admission, GateContext};

pub(crate) struct ActiveRun {
    pub task: ScheduledTask,
    pub has_fixed_operations: bool,
    pub assistant_name: String,
    pub run_id: String,
    pub cancel: CancellationToken,
}

static ACTIVE: LazyLock<Mutex<HashMap<i64, Arc<ActiveRun>>>> = LazyLock::new(Default::default);

/// 运行结束（含出错、取消）时随作用域移除登记。
pub(crate) struct ActiveRunGuard {
    conversation_id: i64,
}

impl Drop for ActiveRunGuard {
    fn drop(&mut self) {
        ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.conversation_id);
    }
}

pub(crate) fn register(conversation_id: i64, run: ActiveRun) -> ActiveRunGuard {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).insert(conversation_id, Arc::new(run));
    ActiveRunGuard { conversation_id }
}

pub(crate) fn has_fixed_operations(conversation_id: i64) -> bool {
    active(conversation_id).is_some_and(|run| !run.cancel.is_cancelled() && run.has_fixed_operations)
}

pub(crate) fn active_task(conversation_id: i64) -> Option<ScheduledTask> {
    active(conversation_id).filter(|run| !run.cancel.is_cancelled()).map(|run| run.task.clone())
}

pub(crate) fn active_task_id(conversation_id:i64)->Option<i64>{
    active(conversation_id).filter(|run|!run.cancel.is_cancelled()).map(|run|run.task.id)
}
pub(crate) fn operation_cancel(conversation_id:i64)->CancellationToken {
    active(conversation_id).map(|run|run.cancel.child_token()).unwrap_or_default()
}

fn active(conversation_id: i64) -> Option<Arc<ActiveRun>> {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).get(&conversation_id).cloned()
}

fn log(app: &tauri::AppHandle, run: &ActiveRun, kind: &str, content: String) {
    crate::api::scheduled_task_api::log_task_message(app, run.task.id, &run.run_id, kind, content);
}

const PROGRESS_LIMIT: usize = 2000;

/// 交给总管家裁决时附带的运行进展：智能体目前为止的回复正文。
fn progress(app: &tauri::AppHandle, conversation_id: i64) -> String {
    let text: String = crate::db::conversation_db::ConversationDatabase::new(app)
        .and_then(|db| db.get_connection())
        .ok()
        .and_then(|conn| {
            conn.query_row(
                "SELECT content FROM message WHERE conversation_id = ?1 AND message_type = 'response' ORDER BY id DESC LIMIT 1",
                [conversation_id],
                |row| row.get(0),
            )
            .ok()
        })
        .unwrap_or_default();
    let text = crate::api::conversation_api::strip_mcp_tool_call_segments(&text);
    let count = text.chars().count();
    if count > PROGRESS_LIMIT {
        format!("…{}", text.chars().skip(count - PROGRESS_LIMIT).collect::<String>())
    } else {
        text
    }
}

/// 供 `acp_mcp_bridge` 调用：登记工具调用记录并执行定时任务准入；放行返回记录编号，拒绝返回原因。
pub(crate) async fn admit_proxy_tool(
    app: &tauri::AppHandle,
    conversation_id: i64,
    server: &MCPServer,
    tool_name: &str,
    parameters: &str,
) -> Result<Option<i64>, String> {
    let Some(run) = active(conversation_id) else {
        return Err("这次定时任务运行已经结束，工具没有执行".to_string());
    };
    let record = crate::mcp::execution_api::create_mcp_tool_call_with_llm_id(
        app.clone(),
        conversation_id,
        None,
        server.name.clone(),
        tool_name.to_string(),
        parameters.to_string(),
        None,
        None,
    )
    .await?;
    let ctx = GateContext {
        app,
        task: &run.task,
        assistant_name: &run.assistant_name,
        run_id: &run.run_id,
        conversation_id,
        cancel: &run.cancel,
    };
    match gate::admit(&ctx, record.id, &progress(app, conversation_id)).await {
        Admission::Run(_) => {
            let db = MCPDatabase::new(app).map_err(|e| e.to_string())?;
            let check = if record.server_id != server.id || record.tool_name != tool_name || record.parameters != parameters {
                Err("定时任务工具与登记的调用不一致".into())
            } else {
                crate::mcp::tool_grants::verify_call(app, &db, &record, server)
            };
            if let Err(reason) = check {
                let _ = db.update_mcp_tool_call_status(record.id, "failed", None, Some(&reason));
                return Err(reason);
            }
            Ok(Some(record.id))
        }
        Admission::Refuse(reason) => {
            if let Ok(db) = MCPDatabase::new(app) {
                let _ = db.update_mcp_tool_call_status(record.id, "failed", None, Some(&reason));
            }
            Err(reason)
        }
    }
}

/// 智能体自己的权限请求：安全时返回「允许一次」，否则返回拒绝选项和原因。
pub(crate) async fn review_native_permission(
    app: &tauri::AppHandle,
    conversation_id: i64,
    turn: i64,
    agent: &'static str,
    event: &AcpPermissionRequestEvent,
    working_directory: &str,
) -> Result<String, (Option<String>, String)> {
    let reject = crate::proactive::gate::select_reject_option(&event.options);
    let Some(run) = active(conversation_id) else {
        return Err((reject, "这次定时任务运行已经结束".to_string()));
    };
    let title = event.title.as_deref().unwrap_or("未命名操作");
    let params = event.parameters.as_deref().unwrap_or_default();
    if contains_manual_review_command_keyword(params) || contains_manual_review_command_keyword(title) {
        log(app, &run, "needs_user", format!("{agent}：{title} 包含 rm/删除类命令，已拒绝"));
        return Err((reject, "包含 rm/删除类命令，必须由用户亲自处理，定时任务不会执行".to_string()));
    }
    let draft = crate::mcp::tool_review::review_agent_permission(
        app,
        conversation_id,
        turn,
        agent,
        title,
        params,
        working_directory,
    )
    .await;
    match review_outcome(&event.options, &draft.verdict, &draft.reason) {
        ReviewOutcome::Allow(option_id) => {
            if run.cancel.is_cancelled() {
                return Err((reject, "本轮已停止".into()));
            }
            if run.task.is_webhook() {
                return crate::api::butler_api::ensure_butler_enabled(app).await
                    .map(|_| option_id).map_err(|reason| (reject, reason));
            }
            super::automation::check_ai_run(app, &run.task)
                .map(|_| option_id)
                .map_err(|reason| (reject, reason))
        }
        ReviewOutcome::Ask(reason) => {
            log(app, &run, "review_held", format!("{agent}：{title} 自动审核未通过（{reason}），已拒绝"));
            Err((reject, reason))
        }
    }
}

/// 执行助手绑定的本机智能体驱动（`claude_sdk`、`codex_app_server`、`cursor`……）。
pub(crate) fn agent_driver_id(app: &tauri::AppHandle, detail: &AssistantDetail) -> Result<String, String> {
    let provider_id = crate::api::assistant_api::resolve_acp_provider_id(&detail.model, &detail.model_configs)
        .ok_or("Agent 助手还没有绑定提供商，请先在助手设置里选择")?;
    let db = LLMDatabase::new(app).map_err(|e| e.to_string())?;
    let provider = db.get_provider_for_request(provider_id).map_err(|e| e.to_string())?;
    provider.ensure_enabled().map_err(|e| e.to_string())?;
    let configs = db.get_llm_provider_config(provider_id).map_err(|e| e.to_string())?;
    crate::api::ai::agent_driver::registry::registry()
        .resolve_provider(provider_id, &provider.api_type, configs)
        .map(|instance| instance.driver_id)
        .map_err(|e| e.to_string())
}

/// 这个执行助手在定时任务里是否需要 AIPP 命令与文件工具作为接管路线。
pub(crate) fn operation_fallback_needed(app: &tauri::AppHandle, detail: &AssistantDetail, driver: &str) -> bool {
    if driver != crate::api::ai::claude_sdk::CLAUDE_SDK_API_TYPE {
        return needs_operation_fallback(driver, None);
    }
    let configured = crate::api::assistant_api::resolve_acp_provider_id(&detail.model, &detail.model_configs)
        .and_then(|provider_id| LLMDatabase::new(app).ok()?.get_llm_provider_config(provider_id).ok())
        .and_then(|providers| crate::api::ai::claude_sdk::configured_claude_permission_mode(&detail.model_configs, &providers));
    needs_operation_fallback(driver, configured.as_deref())
}
