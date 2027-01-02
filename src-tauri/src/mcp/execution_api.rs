//! MCP 工具调用执行与会话续写模块
//!
//! 该模块负责：
//! 1. 创建与查询 MCP 工具调用记录
//! 2. 根据不同传输类型（stdio / http / builtin）执行工具
//! 3. 统一的参数解析、响应序列化与错误处理抽象
//! 4. 将执行结果写回数据库并触发前端事件
//! 5. 在工具成功后继续驱动 AI 对话（包含重试场景）
use crate::api::ai::config::get_continue_on_tool_error_from_config;
use crate::api::ai::events::{ConversationEvent, MCPToolCallUpdateEvent};
use crate::api::ai_api::{
    batch_tool_result_continue_ask_ai_impl, sanitize_tool_name, tool_result_continue_ask_ai_impl,
};
use crate::db::assistant_db::AssistantDatabase;
use crate::db::conversation_db::{ConversationDatabase, Repository};
use crate::db::mcp_db::{ConversationLoadedMCPTool, MCPDatabase, MCPServer, MCPToolCall};
use crate::mcp::builtin_mcp::{execute_aipp_builtin_tool, is_builtin_mcp_call};
use crate::mcp::stdio_args::split_command_line;
use crate::mcp::is_dynamic_mcp_loading_enabled_for_assistant;
use crate::plugin::hook_bus::PluginHookBus;
use crate::state::activity_state::ConversationActivityManager;
use crate::utils::window_utils::send_conversation_event_to_chat_windows;
use anyhow::{anyhow, bail, Context, Result};
use rmcp::{
    model::CallToolRequestParams,
    transport::{
        ConfigureCommandExt,
    },
    ServiceExt,
};
use serde::Deserialize;
use serde_json::Map as JsonMap;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use tauri::Manager;
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, instrument, warn};

// =============================
// 常量 & 公共类型
// =============================

/// 各种传输方式统一使用的默认超时时间（毫秒）
const DEFAULT_TIMEOUT_MS: u64 = 30_000;

type ToolCancelRegistry = Arc<Mutex<HashMap<i64, CancellationToken>>>;
type ContinuationLockRegistry = Arc<Mutex<HashMap<i64, Arc<Mutex<()>>>>>;
type PendingBatchContinuationRegistry = Arc<Mutex<HashMap<i64, PendingBatchContinuation>>>;
static TOOL_CANCEL_REGISTRY: OnceLock<ToolCancelRegistry> = OnceLock::new();
static CONTINUATION_LOCKS: OnceLock<ContinuationLockRegistry> = OnceLock::new();
static PENDING_BATCH_CONTINUATIONS: OnceLock<PendingBatchContinuationRegistry> = OnceLock::new();

fn tool_cancel_registry() -> &'static ToolCancelRegistry {
    TOOL_CANCEL_REGISTRY.get_or_init(|| Arc::new(Mutex::new(HashMap::new())))
}

pub(crate) fn with_local_tool_activity<T>(read: impl FnOnce(&HashSet<i64>) -> T) -> T {
    let activity = local_tool_activity().lock().unwrap_or_else(|error| error.into_inner());
    let ids = activity.keys().copied().collect();
    read(&ids)
}

// Covers state transition, execution and final persistence, including cancellation/future drop.
fn local_tool_activity() -> &'static std::sync::Mutex<HashMap<i64, usize>> {
    static ACTIVITY: OnceLock<std::sync::Mutex<HashMap<i64, usize>>> = OnceLock::new();
    ACTIVITY.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

struct LocalToolActivity(i64);
#[cfg(test)]
pub(crate) fn hold_test_tool_execution(id: i64) -> impl Drop {
    LocalToolActivity::enter(id)
}

#[cfg(test)]
#[path = "mobile_activity_tests.rs"]
mod mobile_activity_tests;
impl LocalToolActivity {
    fn enter(id: i64) -> Self {
        *local_tool_activity().lock().unwrap_or_else(|error| error.into_inner()).entry(id).or_default() += 1;
        Self(id)
    }
}
impl Drop for LocalToolActivity {
    fn drop(&mut self) {
        let mut activity = local_tool_activity().lock().unwrap_or_else(|error| error.into_inner());
        if let Some(count) = activity.get_mut(&self.0) {
            *count -= 1;
            if *count == 0 { activity.remove(&self.0); }
        }
    }
}

fn continuation_lock_registry() -> &'static ContinuationLockRegistry {
    CONTINUATION_LOCKS.get_or_init(|| Arc::new(Mutex::new(HashMap::new())))
}

pub(crate) async fn continuation_running(conversation: i64) -> bool {
    continuation_lock_registry().lock().await.get(&conversation)
        .is_some_and(|gate| gate.try_lock().is_err())
}

fn pick_continuation_window(app_handle: &tauri::AppHandle) -> Option<tauri::Window> {
    let windows = app_handle.webview_windows();
    for label in ["butler_experiment", "chat_ui", "ask"] {
        if let Some(window) = windows.get(label) {
            return Some(window.as_ref().window());
        }
    }
    None
}

fn pending_batch_continuation_registry() -> &'static PendingBatchContinuationRegistry {
    PENDING_BATCH_CONTINUATIONS.get_or_init(|| Arc::new(Mutex::new(HashMap::new())))
}

fn is_acp_assistant(app_handle: &tauri::AppHandle, assistant_id: i64) -> Result<bool> {
    let assistant_db = AssistantDatabase::new(app_handle).context("初始化助手数据库失败")?;
    let assistant = assistant_db
        .get_assistant(assistant_id)
        .map_err(|e| anyhow!("获取助手信息失败: {}", e))?;
    Ok(assistant.assistant_type == Some(4))
}

fn is_acp_tool_call_record(
    app_handle: &tauri::AppHandle,
    tool_call: &MCPToolCall,
) -> Result<bool> {
    if tool_call.llm_call_id.is_none() {
        return Ok(false);
    }

    let conversation_db = ConversationDatabase::new(app_handle).context("初始化对话数据库失败")?;
    let conversation = conversation_db
        .conversation_repo()
        .map_err(|e| anyhow!("获取对话仓库失败: {}", e))?
        .read(tool_call.conversation_id)
        .map_err(|e| anyhow!("获取对话信息失败: {}", e))?
        .ok_or_else(|| anyhow!("未找到对话"))?;
    let Some(assistant_id) = conversation.assistant_id else {
        return Ok(false);
    };

    is_acp_assistant(app_handle, assistant_id)
}

async fn clear_conversation_focus(app_handle: &tauri::AppHandle, conversation_id: i64) {
    if let Some(activity_manager) = app_handle.try_state::<ConversationActivityManager>() {
        activity_manager.clear_focus(app_handle, conversation_id).await;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingBatchContinuation {
    anchor_message_id: Option<i64>,
}

async fn queue_pending_batch_continuation(conversation_id: i64, anchor_message_id: Option<i64>) {
    let registry = pending_batch_continuation_registry();
    let mut guard = registry.lock().await;
    guard
        .entry(conversation_id)
        .and_modify(|pending| {
            if let Some(message_id) = anchor_message_id {
                pending.anchor_message_id = Some(message_id);
            }
        })
        .or_insert(PendingBatchContinuation { anchor_message_id });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BatchContinuationDisposition {
    Executed,
    Queued,
}

async fn take_pending_batch_continuation(conversation_id: i64) -> Option<PendingBatchContinuation> {
    let registry = pending_batch_continuation_registry();
    let mut guard = registry.lock().await;
    guard.remove(&conversation_id)
}

fn dynamic_tool_is_available(
    db: &MCPDatabase,
    conversation_id: i64,
    server_id: i64,
    server_command: Option<&str>,
    tool_name: &str,
) -> crate::db::connection::Result<bool> {
    // Agent tools check their conversation scope in the dispatcher. Butler grants
    // have already been checked by the caller before checking dynamic loads.
    if server_command == Some("aipp:agent")
        || super::builtin_mcp::templates::is_dynamic_loading_fixed_tool(server_command, tool_name, false)
    {
        return Ok(true);
    }
    db.is_tool_loaded_for_conversation(conversation_id, server_id, tool_name)
}

/// When the model calls `call_mcp_tool`, project the inner target so execution,
/// audit, and the chat card use the real tool. Returns None when the arguments
/// do not name a target.
pub fn project_call_mcp_tool(tool_name: &str, parameters: &str) -> Option<(String, String, String)> {
    if tool_name != "call_mcp_tool" {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(parameters).ok()?;
    let server_name = value.get("server_name").and_then(|item| item.as_str())?.trim();
    let target_tool = value.get("tool_name").and_then(|item| item.as_str())?.trim();
    if server_name.is_empty() || target_tool.is_empty() {
        return None;
    }
    let inner = match value.get("parameters") {
        Some(inner) if inner.is_string() => inner.as_str().unwrap_or("{}").to_string(),
        Some(inner) => inner.to_string(),
        None => "{}".to_string(),
    };
    Some((server_name.to_string(), target_tool.to_string(), inner))
}

async fn drain_pending_batch_continuations<F, Fut>(
    conversation_id: i64,
    mut run_once: F,
) -> Result<()>
where
    F: FnMut(Option<i64>) -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    while let Some(pending) = take_pending_batch_continuation(conversation_id).await {
        info!(
            conversation_id,
            anchor_message_id = ?pending.anchor_message_id,
            "Detected queued batch continuation request, draining next round"
        );
        run_once(pending.anchor_message_id).await?;
    }

    Ok(())
}

async fn run_or_queue_batch_continuation<F, Fut>(
    continuation_lock: Arc<Mutex<()>>,
    conversation_id: i64,
    anchor_message_id: Option<i64>,
    mut run_once: F,
) -> Result<BatchContinuationDisposition>
where
    F: FnMut(Option<i64>) -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    if let Ok(_lock_guard) = continuation_lock.try_lock() {
        run_once(anchor_message_id).await?;
        drain_pending_batch_continuations(conversation_id, |queued_anchor_message_id| {
            run_once(queued_anchor_message_id)
        })
        .await?;
        return Ok(BatchContinuationDisposition::Executed);
    }

    queue_pending_batch_continuation(conversation_id, anchor_message_id).await;
    Ok(BatchContinuationDisposition::Queued)
}

#[cfg(test)]
mod continuation_queue_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    async fn clear_pending(conversation_id: i64) {
        let _ = take_pending_batch_continuation(conversation_id).await;
    }

    fn build_tool_call(status: &str, error: Option<&str>) -> MCPToolCall {
        MCPToolCall {
            id: 1,
            conversation_id: 2,
            message_id: Some(10),
            subtask_id: None,
            server_id: 3,
            server_name: "server".to_string(),
            tool_name: "tool".to_string(),
            parameters: "{}".to_string(),
            status: status.to_string(),
            result: None,
            error: error.map(ToString::to_string),
            created_time: "2024-01-01T00:00:00Z".to_string(),
            started_time: None,
            finished_time: None,
            llm_call_id: None,
            assistant_message_id: Some(11),
        }
    }

    #[tokio::test]
    async fn drain_pending_batch_continuations_replays_newly_queued_work() {
        let conversation_id = -901;
        clear_pending(conversation_id).await;
        queue_pending_batch_continuation(conversation_id, Some(41)).await;

        let run_count = Arc::new(AtomicUsize::new(0));
        drain_pending_batch_continuations(conversation_id, |anchor_message_id| {
            let run_count = run_count.clone();
            async move {
                let current = run_count.fetch_add(1, Ordering::SeqCst) + 1;
                if current == 1 {
                    assert_eq!(anchor_message_id, Some(41));
                } else {
                    assert_eq!(anchor_message_id, Some(42));
                }
                if current == 1 {
                    queue_pending_batch_continuation(conversation_id, Some(42)).await;
                }
                Ok(())
            }
        })
        .await
        .unwrap();

        assert_eq!(run_count.load(Ordering::SeqCst), 2);
        assert!(take_pending_batch_continuation(conversation_id).await.is_none());
    }

    #[tokio::test]
    async fn drain_pending_batch_continuations_is_noop_without_queue() {
        let conversation_id = -902;
        clear_pending(conversation_id).await;

        let run_count = Arc::new(AtomicUsize::new(0));
        drain_pending_batch_continuations(conversation_id, |_anchor_message_id| {
            let run_count = run_count.clone();
            async move {
                run_count.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        })
        .await
        .unwrap();

        assert_eq!(run_count.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn run_or_queue_batch_continuation_queues_when_lock_is_busy() {
        let conversation_id = -903;
        clear_pending(conversation_id).await;
        let continuation_lock = Arc::new(Mutex::new(()));
        let _guard = continuation_lock.lock().await;
        let run_count = Arc::new(AtomicUsize::new(0));

        let disposition = run_or_queue_batch_continuation(
            continuation_lock.clone(),
            conversation_id,
            Some(99),
            |_anchor_message_id| {
                let run_count = run_count.clone();
                async move {
                    run_count.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }
            },
        )
        .await
        .unwrap();

        assert_eq!(disposition, BatchContinuationDisposition::Queued);
        assert_eq!(run_count.load(Ordering::SeqCst), 0);
        assert_eq!(
            take_pending_batch_continuation(conversation_id).await,
            Some(PendingBatchContinuation { anchor_message_id: Some(99) })
        );
    }

    #[tokio::test]
    async fn run_or_queue_batch_continuation_drains_preexisting_queue_after_execution() {
        let conversation_id = -904;
        clear_pending(conversation_id).await;
        queue_pending_batch_continuation(conversation_id, Some(100)).await;
        let continuation_lock = Arc::new(Mutex::new(()));
        let run_count = Arc::new(AtomicUsize::new(0));

        let disposition = run_or_queue_batch_continuation(
            continuation_lock,
            conversation_id,
            Some(99),
            |anchor_message_id| {
                let run_count = run_count.clone();
                async move {
                    let current = run_count.fetch_add(1, Ordering::SeqCst) + 1;
                    if current == 1 {
                        assert_eq!(anchor_message_id, Some(99));
                    } else {
                        assert_eq!(anchor_message_id, Some(100));
                    }
                    Ok(())
                }
            },
        )
        .await
        .unwrap();

        assert_eq!(disposition, BatchContinuationDisposition::Executed);
        assert_eq!(run_count.load(Ordering::SeqCst), 2);
        assert!(take_pending_batch_continuation(conversation_id).await.is_none());
    }

    #[tokio::test]
    async fn queue_pending_batch_continuation_keeps_latest_known_anchor() {
        let conversation_id = -905;
        clear_pending(conversation_id).await;

        queue_pending_batch_continuation(conversation_id, None).await;
        queue_pending_batch_continuation(conversation_id, Some(7)).await;
        queue_pending_batch_continuation(conversation_id, None).await;
        queue_pending_batch_continuation(conversation_id, Some(8)).await;

        assert_eq!(
            take_pending_batch_continuation(conversation_id).await,
            Some(PendingBatchContinuation { anchor_message_id: Some(8) })
        );
    }

    #[tokio::test]
    async fn continuation_lock_registry_is_scoped_per_conversation() {
        let first_lock = {
            let registry = continuation_lock_registry();
            let mut guard = registry.lock().await;
            guard.entry(-906).or_insert_with(|| Arc::new(Mutex::new(()))).clone()
        };
        let same_conversation_lock = {
            let registry = continuation_lock_registry();
            let mut guard = registry.lock().await;
            guard.entry(-906).or_insert_with(|| Arc::new(Mutex::new(()))).clone()
        };
        let other_conversation_lock = {
            let registry = continuation_lock_registry();
            let mut guard = registry.lock().await;
            guard.entry(-907).or_insert_with(|| Arc::new(Mutex::new(()))).clone()
        };

        assert!(Arc::ptr_eq(&first_lock, &same_conversation_lock));
        assert!(!Arc::ptr_eq(&first_lock, &other_conversation_lock));
    }

    #[tokio::test]
    async fn busy_conversation_lock_does_not_block_other_conversations() {
        let conversation_a = -908;
        let conversation_b = -909;
        clear_pending(conversation_a).await;
        clear_pending(conversation_b).await;

        let lock_a = Arc::new(Mutex::new(()));
        let lock_b = Arc::new(Mutex::new(()));
        let _guard = lock_a.lock().await;
        let run_count = Arc::new(AtomicUsize::new(0));

        let queued = run_or_queue_batch_continuation(
            lock_a.clone(),
            conversation_a,
            Some(1),
            |_anchor_message_id| {
                let run_count = run_count.clone();
                async move {
                    run_count.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }
            },
        )
        .await
        .unwrap();

        let executed =
            run_or_queue_batch_continuation(lock_b, conversation_b, Some(2), |anchor_message_id| {
                let run_count = run_count.clone();
                async move {
                    assert_eq!(anchor_message_id, Some(2));
                    run_count.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }
            })
            .await
            .unwrap();

        assert_eq!(queued, BatchContinuationDisposition::Queued);
        assert_eq!(executed, BatchContinuationDisposition::Executed);
        assert_eq!(run_count.load(Ordering::SeqCst), 1);
        assert_eq!(
            take_pending_batch_continuation(conversation_a).await,
            Some(PendingBatchContinuation { anchor_message_id: Some(1) })
        );
        assert!(take_pending_batch_continuation(conversation_b).await.is_none());
    }

    #[test]
    fn project_call_mcp_tool_extracts_target_identity() {
        let projected = project_call_mcp_tool(
            "call_mcp_tool",
            r#"{"server_name":"Search","tool_name":"search_web","parameters":{"query":"aipp"}}"#,
        );
        assert_eq!(
            projected,
            Some((
                "Search".to_string(),
                "search_web".to_string(),
                r#"{"query":"aipp"}"#.to_string()
            ))
        );
        assert!(project_call_mcp_tool("search_web", r#"{"query":"aipp"}"#).is_none());
        assert!(project_call_mcp_tool("call_mcp_tool", r#"{"tool_name":"search_web"}"#).is_none());
    }

    #[test]
    fn continuation_anchor_prefers_assistant_message_id() {
        let tool_call = build_tool_call("failed", Some("boom"));

        assert_eq!(continuation_anchor_message_id(&tool_call), Some(11));
    }

    #[test]
    fn continuation_anchor_falls_back_to_message_id() {
        let mut tool_call = build_tool_call("failed", Some("boom"));
        tool_call.assistant_message_id = None;

        assert_eq!(continuation_anchor_message_id(&tool_call), Some(10));
    }

    #[test]
    fn continuation_anchor_is_none_without_any_message_ids() {
        let mut tool_call = build_tool_call("failed", Some("boom"));
        tool_call.assistant_message_id = None;
        tool_call.message_id = None;

        assert_eq!(continuation_anchor_message_id(&tool_call), None);
    }

    #[test]
    fn continue_with_error_requires_failed_status() {
        let tool_call = build_tool_call("executing", Some("boom"));

        assert_eq!(
            validate_continue_with_error_request(&tool_call).unwrap_err(),
            "只能从失败状态继续"
        );
    }

    #[test]
    fn continue_with_error_message_prefers_explicit_override() {
        let tool_call = build_tool_call("failed", Some("stored error"));

        assert_eq!(
            resolve_continue_with_error_message(&tool_call, Some("  override error  ")),
            "override error"
        );
    }

    #[test]
    fn continue_with_error_message_falls_back_to_stored_error_then_default() {
        let tool_call = build_tool_call("failed", Some("stored error"));
        assert_eq!(resolve_continue_with_error_message(&tool_call, Some("   ")), "stored error");

        let no_error_tool_call = build_tool_call("failed", None);
        assert_eq!(
            resolve_continue_with_error_message(&no_error_tool_call, None),
            "Tool execution failed with no error details"
        );
    }
}

async fn register_cancel_token(call_id: i64) -> CancellationToken {
    let token = CancellationToken::new();
    let mut registry = tool_cancel_registry().lock().await;
    registry.insert(call_id, token.clone());
    token
}

async fn take_cancel_token(call_id: i64) -> Option<CancellationToken> {
    let mut registry = tool_cancel_registry().lock().await;
    registry.remove(&call_id)
}

async fn cancel_tool_call_execution(call_id: i64) -> bool {
    if let Some(token) = take_cancel_token(call_id).await {
        token.cancel();
        true
    } else {
        false
    }
}

fn tool_call_history_id(tool_call: &MCPToolCall) -> String {
    tool_call.llm_call_id.clone().unwrap_or_else(|| format!("mcp_tool_call_{}", tool_call.id))
}

type ToolResultMessageKey = (String, Option<String>);

fn tool_result_message_key(
    tool_call_id: String,
    generation_group_id: Option<String>,
) -> ToolResultMessageKey {
    (tool_call_id, generation_group_id)
}

async fn build_tool_result_message_content(
    app_handle: &tauri::AppHandle,
    tool_call: &MCPToolCall,
) -> Result<Option<String>> {
    let result_content = match tool_call.status.as_str() {
        "success" => tool_call.result.clone().unwrap_or_else(|| "(空)".to_string()),
        "failed" => format!("Error: {}", tool_call.error.as_deref().unwrap_or("未知错误")),
        _ => return Ok(None),
    };

    let content = format!(
        "Tool execution completed:\n\nTool Call ID: {}\nTool: {}\nServer: {}\nParameters: {}\nResult:\n{}",
        tool_call_history_id(tool_call),
        tool_call.tool_name,
        tool_call.server_name,
        tool_call.parameters,
        result_content
    );
    let hook_result = PluginHookBus::new(app_handle.clone())
        .run_guard_filter(
            "tool.beforeResultMessage",
            serde_json::json!({
                "conversationId": tool_call.conversation_id,
                "messageId": tool_call.message_id,
                "callId": tool_call.id,
                "serverId": tool_call.server_id,
                "serverName": tool_call.server_name.clone(),
                "toolName": tool_call.tool_name.clone(),
                "parameters": tool_call.parameters.clone(),
                "status": tool_call.status.clone(),
                "result": tool_call.result.clone(),
                "error": tool_call.error.clone(),
                "content": content.clone(),
                "metadata": {}
            }),
        )
        .await
        .map_err(|error| anyhow!("tool.beforeResultMessage hook rejected result message: {}", error))?;

    Ok(Some(
        hook_result
            .context
            .get("content")
            .and_then(|value| value.as_str())
            .map(ToString::to_string)
            .unwrap_or(content),
    ))
}

fn collect_existing_tool_result_messages(
    messages: &[(
        crate::db::conversation_db::Message,
        Option<crate::db::conversation_db::MessageAttachment>,
    )],
) -> HashMap<ToolResultMessageKey, crate::db::conversation_db::Message> {
    messages
        .iter()
        .filter(|(message, _)| message.message_type == "tool_result")
        .filter_map(|(message, _)| {
            crate::api::ai::conversation::extract_tool_call_id(&message.content).map(
                |tool_call_id| {
                    (
                        tool_result_message_key(tool_call_id, message.generation_group_id.clone()),
                        message.clone(),
                    )
                },
            )
        })
        .collect()
}

fn has_followup_response_after_tool_results(
    latest_branch: &[crate::db::conversation_db::Message],
    tool_result_ids: &HashSet<String>,
) -> bool {
    let latest_tool_result_id = latest_branch
        .iter()
        .filter(|message| message.message_type == "tool_result")
        .filter_map(|message| {
            crate::api::ai::conversation::extract_tool_call_id(&message.content)
                .filter(|tool_result_id| tool_result_ids.contains(tool_result_id))
                .map(|_| message.id)
        })
        .max();

    latest_tool_result_id.is_some_and(|tool_result_id| {
        latest_branch
            .iter()
            .any(|message| message.id > tool_result_id && message.message_type == "response")
    })
}

fn emit_tool_result_message_events(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    tool_result_message: &crate::db::conversation_db::Message,
    tool_result_content: &str,
    is_new: bool,
) {
    use crate::api::ai::events::{MessageAddEvent, MessageUpdateEvent};

    if is_new {
        let add_event = ConversationEvent {
            r#type: "message_add".to_string(),
            data: serde_json::to_value(MessageAddEvent {
                message_id: tool_result_message.id,
                message_type: "tool_result".to_string(),
            })
            .unwrap(),
        };
        send_conversation_event_to_chat_windows(app_handle, conversation_id, add_event);
    }

    let update_event = ConversationEvent {
        r#type: "message_update".to_string(),
        data: serde_json::to_value(MessageUpdateEvent {
            message_id: tool_result_message.id,
            message_type: "tool_result".to_string(),
            content: tool_result_content.to_string(),
            is_done: true,
            token_count: None,
            input_token_count: None,
            output_token_count: None,
            ttft_ms: None,
            tps: None,
        })
        .unwrap(),
    };
    send_conversation_event_to_chat_windows(app_handle, conversation_id, update_event);
}

async fn resolve_tool_result_model_metadata(
    app_handle: &tauri::AppHandle,
    tool_call: &MCPToolCall,
) -> Result<(i64, String)> {
    let conversation_db = ConversationDatabase::new(app_handle).context("初始化对话数据库失败")?;

    if let Some(message_id) = tool_call.message_id {
        if let Ok(repo) = conversation_db.message_repo() {
            if let Ok(Some(message)) = repo.read(message_id) {
                if let (Some(model_id), Some(model_code)) =
                    (message.llm_model_id, message.llm_model_name.filter(|code| !code.is_empty()))
                {
                    return Ok((model_id, model_code));
                }
            }
        }
    }

    let conversation = conversation_db
        .conversation_repo()
        .context("failed to get conversation_repo")?
        .read(tool_call.conversation_id)
        .map_err(|e| anyhow!("获取对话信息失败: {}", e))?
        .ok_or_else(|| anyhow!("未找到对话"))?;
    let assistant_id = conversation.assistant_id.ok_or_else(|| anyhow!("对话未关联助手"))?;
    let assistant_detail = crate::api::assistant_api::get_assistant(app_handle.clone(), assistant_id)
        .map_err(|e| anyhow!("获取助手信息失败: {}", e))?;
    if assistant_detail.model.is_empty() {
        bail!("助手未配置模型");
    }

    Ok((
        assistant_detail.model[0].id,
        assistant_detail.model[0].model_code.clone(),
    ))
}

async fn persist_single_tool_result_message(
    app_handle: &tauri::AppHandle,
    conversation_db: &ConversationDatabase,
    conversation_id: i64,
    model_id: i64,
    model_code: &str,
    tool_call: &MCPToolCall,
    existing_tool_result_messages: &mut HashMap<
        ToolResultMessageKey,
        crate::db::conversation_db::Message,
    >,
    tool_result_group_id: Option<String>,
    prebuilt_content: Option<String>,
) -> Result<bool> {
    let tool_result_id = tool_call_history_id(tool_call);
    let tool_result_key =
        tool_result_message_key(tool_result_id.clone(), tool_result_group_id.clone());
    let mut tool_result_content = match prebuilt_content {
        Some(content) => content,
        None => {
            let Some(content) = build_tool_result_message_content(app_handle, tool_call).await? else {
                return Ok(false);
            };
            content
        }
    };

    let images = crate::api::ai::tool_images::extract(&mut tool_result_content);
    let now = chrono::Utc::now();
    let (tool_result_message, is_new) = if let Some(mut existing_message) =
        existing_tool_result_messages.get(&tool_result_key).cloned()
    {
        existing_message.content = tool_result_content.clone();
        existing_message.finish_time = Some(now);
        if existing_message.start_time.is_none() {
            existing_message.start_time = Some(now);
        }
        conversation_db
            .message_repo()
            .context("failed to get message_repo")?
            .update(&existing_message)?;
        (existing_message, false)
    } else {
        let tool_result_message = crate::api::ai_api::add_message(
            app_handle,
            None,
            conversation_id,
            "tool_result".to_string(),
            tool_result_content.clone(),
            Some(model_id),
            Some(model_code.to_string()),
            Some(now),
            Some(now),
            0,
            tool_result_group_id.clone(),
            None,
        )
        .map_err(|e| anyhow!("创建工具结果消息失败: {}", e))?;
        (tool_result_message, true)
    };

    if !is_new || !images.is_empty() {
        conversation_db.attachment_repo()?.replace_tool_images(tool_result_message.id, &images)?;
    }
    emit_tool_result_message_events(
        app_handle,
        conversation_id,
        &tool_result_message,
        &tool_result_content,
        is_new,
    );
    existing_tool_result_messages.insert(tool_result_key, tool_result_message);
    Ok(is_new)
}

pub async fn persist_terminal_tool_result_message(
    app_handle: &tauri::AppHandle,
    tool_call: &MCPToolCall,
) -> Result<Option<(i64, String)>> {
    if tool_call.status != "success" && tool_call.status != "failed" {
        return Ok(None);
    }

    let Some(tool_result_content) = build_tool_result_message_content(app_handle, tool_call).await?
    else {
        return Ok(None);
    };

    let (model_id, model_code) = resolve_tool_result_model_metadata(app_handle, tool_call).await?;
    let conversation_db = ConversationDatabase::new(app_handle).context("初始化对话数据库失败")?;
    let conversation_id = tool_call.conversation_id;
    let existing_messages = conversation_db
        .message_repo()
        .context("failed to get message_repo")?
        .list_by_conversation_id(conversation_id)
        .map_err(|e| anyhow!("获取对话消息列表失败: {}", e))?;
    let mut existing_tool_result_messages =
        collect_existing_tool_result_messages(&existing_messages);
    let tool_result_group_id = existing_messages
        .iter()
        .find(|(message, _)| {
            Some(message.id) == tool_call.assistant_message_id.or(tool_call.message_id)
        })
        .and_then(|(message, _)| message.generation_group_id.clone());

    let key = tool_result_message_key(tool_call_history_id(tool_call), tool_result_group_id.clone());
    let _ = persist_single_tool_result_message(
        app_handle,
        &conversation_db,
        conversation_id,
        model_id,
        &model_code,
        tool_call,
        &mut existing_tool_result_messages,
        tool_result_group_id,
        Some(tool_result_content.clone()),
    )
    .await?;

    let saved = existing_tool_result_messages.get(&key).context("缺少已保存的工具结果编号")?;
    Ok(Some((saved.id, tool_result_content)))
}

pub fn collect_required_tool_call_ids_from_message_list(
    message_list: &[(String, String, Vec<crate::db::conversation_db::MessageAttachment>)],
) -> HashSet<String> {
    let mut ids = HashSet::new();
    for (message_type, content, _) in message_list {
        if message_type == "response" || message_type == "assistant" {
            ids.extend(crate::api::ai::conversation::extract_request_tool_call_ids(
                content,
            ));
        }
    }
    ids
}

pub fn collect_tool_result_ids_from_message_list(
    message_list: &[(String, String, Vec<crate::db::conversation_db::MessageAttachment>)],
) -> HashSet<String> {
    message_list
        .iter()
        .filter(|(message_type, _, _)| message_type == "tool_result")
        .filter_map(|(_, content, _)| {
            crate::api::ai::conversation::extract_tool_result(content)?;
            crate::api::ai::conversation::extract_tool_call_id(content)
        })
        .flat_map(|id| {
            let mut ids = vec![id.clone()];
            if id.parse::<u64>().is_ok() { ids.push(format!("mcp_tool_call_{}", id)); }
            ids
        })
        .collect()
}

fn validate_tool_result_pairing(
    conversation_id: i64,
    message_list: &[(String, String, Vec<crate::db::conversation_db::MessageAttachment>)],
) -> Result<()> {
    let mut unresolved = collect_required_tool_call_ids_from_message_list(message_list)
        .difference(&collect_tool_result_ids_from_message_list(message_list))
        .cloned()
        .collect::<Vec<_>>();
    if !unresolved.is_empty() {
        unresolved.sort();
        bail!(
            "对话 {} 的工具结果配对校验失败，缺少结果的调用 ID：{}。调用可能仍在执行，或缺少对应记录。",
            conversation_id,
            unresolved.join(", ")
        );
    }
    Ok(())
}

fn find_tool_result_insert_index(
    message_list: &[(String, String, Vec<crate::db::conversation_db::MessageAttachment>)],
    tool_call_id: &str,
) -> Option<usize> {
    let mut response_idx = None;
    for (idx, (message_type, content, _)) in message_list.iter().enumerate() {
        if message_type == "response" || message_type == "assistant" {
            let ids =
                crate::api::ai::conversation::extract_request_tool_call_ids(content);
            if ids.contains(tool_call_id) {
                response_idx = Some(idx);
            }
        }
    }

    let response_idx = response_idx?;
    let mut insert_at = response_idx + 1;
    while insert_at < message_list.len() && message_list[insert_at].0 == "tool_result" {
        insert_at += 1;
    }
    Some(insert_at)
}

pub(crate) async fn backfill_missing_tool_results(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    message_list: &mut Vec<(String, String, Vec<crate::db::conversation_db::MessageAttachment>)>,
    resolve_pending: bool,
    mut results: Option<&mut crate::mcp::tool_result::ResultWindow>,
) -> Result<usize> {
    let required = collect_required_tool_call_ids_from_message_list(message_list);
    let existing = collect_tool_result_ids_from_message_list(message_list);
    let missing: Vec<String> = required.difference(&existing).cloned().collect();
    if missing.is_empty() {
        return Ok(0);
    }

    let mcp_db = MCPDatabase::new(app_handle).context("初始化 MCP 数据库失败")?;
    let calls = mcp_db
        .get_mcp_tool_calls_by_conversation(conversation_id)
        .map_err(|e| anyhow!("获取工具调用列表失败: {}", e))?;

    let mut backfilled = 0usize;
    for mut call in calls {
        let history_id = tool_call_history_id(&call);
        if !missing.contains(&history_id) {
            continue;
        }
        if resolve_pending && call.status == "pending" {
            if mcp_db.skip_unstarted_mcp_tool_call(
                call.id,
                crate::db::mcp_db::UNSTARTED_TOOL_CALL_SKIP_REASON,
            )? {
                call = mcp_db.get_mcp_tool_call(call.id)?;
                warn!(conversation_id, call_id = call.id, llm_call_id = ?call.llm_call_id, "skipped unstarted MCP call before new user request");
                broadcast_mcp_tool_call_update(app_handle, &call);
            } else {
                call = mcp_db.get_mcp_tool_call(call.id)?;
            }
        }
        if call.status != "success" && call.status != "failed" {
            continue;
        }
        let Some((id, mut content)) = persist_terminal_tool_result_message(app_handle, &call).await? else {
            continue;
        };
        let images = crate::api::ai::tool_images::extract(&mut content);
        if let Some(window) = results.as_deref_mut() {
            window.prepare(&mut content, id);
        }
        let result = ("tool_result".to_string(), content, images);
        if let Some(insert_at) = find_tool_result_insert_index(message_list, &history_id) {
            message_list.insert(insert_at, result);
        } else {
            message_list.push(result);
        }
        backfilled += 1;
    }

    validate_tool_result_pairing(conversation_id, message_list)?;

    Ok(backfilled)
}

async fn ensure_tool_result_messages(
    app_handle: &tauri::AppHandle,
    _window: &tauri::Window,
    conversation_db: &ConversationDatabase,
    conversation_id: i64,
    model_id: i64,
    model_code: &str,
    tool_calls: &[MCPToolCall],
) -> Result<usize> {
    let existing_messages = conversation_db
        .message_repo()
        .context("failed to get message_repo")?
        .list_by_conversation_id(conversation_id)
        .map_err(|e| anyhow!("获取对话消息列表失败: {}", e))?;
    let mut existing_tool_result_messages =
        collect_existing_tool_result_messages(&existing_messages);
    let tool_result_group_id = existing_messages
        .iter()
        .filter(|(message, _)| message.message_type == "response")
        .max_by_key(|(message, _)| message.id)
        .and_then(|(message, _)| message.generation_group_id.clone());

    let mut created_count = 0usize;
    for tool_call in tool_calls {
        if persist_single_tool_result_message(
            app_handle,
            conversation_db,
            conversation_id,
            model_id,
            model_code,
            tool_call,
            &mut existing_tool_result_messages,
            tool_result_group_id.clone(),
            None,
        )
        .await?
        {
            created_count += 1;
        }
    }

    Ok(created_count)
}

#[cfg(test)]
mod tool_result_message_tests {
    use super::*;
    use crate::db::conversation_db::Message;
    use chrono::Utc;

    fn build_tool_result_message(
        id: i64,
        tool_call_id: &str,
        generation_group_id: Option<&str>,
    ) -> Message {
        Message {
            id,
            parent_id: None,
            conversation_id: 1,
            message_type: "tool_result".to_string(),
            content: format!(
                "Tool execution completed:\n\nTool Call ID: {}\nTool: preview_file\nServer: builtin\nParameters: {{}}\nResult:\n(ok)",
                tool_call_id
            ),
            llm_model_id: None,
            llm_model_name: None,
            created_time: Utc::now(),
            start_time: None,
            finish_time: None,
            token_count: 0,
            input_token_count: 0,
            output_token_count: 0,
            generation_group_id: generation_group_id.map(ToString::to_string),
            parent_group_id: None,
            tool_calls_json: None,
            metadata_json: None,
            first_token_time: None,
            ttft_ms: None,
        }
    }

    #[test]
    fn collect_existing_tool_result_messages_distinguishes_generation_groups() {
        let messages = vec![
            (build_tool_result_message(10, "functions.UI__preview_file:5", Some("group-a")), None),
            (build_tool_result_message(11, "functions.UI__preview_file:5", Some("group-b")), None),
        ];

        let collected = collect_existing_tool_result_messages(&messages);

        assert_eq!(collected.len(), 2);
        assert_eq!(
            collected
                .get(&tool_result_message_key(
                    "functions.UI__preview_file:5".to_string(),
                    Some("group-a".to_string())
                ))
                .map(|message| message.id),
            Some(10)
        );
        assert_eq!(
            collected
                .get(&tool_result_message_key(
                    "functions.UI__preview_file:5".to_string(),
                    Some("group-b".to_string())
                ))
                .map(|message| message.id),
            Some(11)
        );
    }
}

// =============================
// 公共辅助函数 (参数解析 / 请求构建 / 结果提取)
// =============================

/// 解析工具参数字符串为 JSON 对象 Map。允许带有 ``` 包裹并做容错。
pub(super) fn parse_tool_arguments(parameters: &str) -> Result<JsonMap<String, serde_json::Value>> {
    let params_clean = normalize_parameters_json(parameters);
    let params_value: serde_json::Value =
        serde_json::from_str(&params_clean).with_context(|| "解析参数 JSON 失败")?;
    match params_value {
        serde_json::Value::Object(map) => Ok(map),
        _ => bail!("参数必须是 JSON 对象"),
    }
}

/// 构建 `CallToolRequestParam` 结构。
fn build_call_tool_request(
    tool_name: &str,
    arguments: JsonMap<String, serde_json::Value>,
) -> CallToolRequestParams {
    CallToolRequestParams::new(tool_name.to_owned()).with_arguments(arguments)
}

/// 根据响应结构统一提取并序列化返回内容；若标记错误则返回 Err。
/// 注意：部分 MCP 服务器可能返回包含二进制/不可序列化字段的内容（例如嵌入资源、blob 等），
/// 这会导致直接 JSON 序列化失败。为保证稳健性：
/// 1) 优先尝试将 content 做 JSON 序列化；
/// 2) 若失败，则回退为 Debug 字符串拼接，并进行长度截断，避免超大结果引发内存压力。
#[cfg(test)]
fn serialize_tool_response(response: &rmcp::model::CallToolResult) -> Result<String> {
    let redactor = crate::vault::placeholder::current_redactor().unwrap_or_default();
    serialize_tool_response_with_redactor(response, &redactor)
}

fn serialize_tool_response_with_redactor(response: &rmcp::model::CallToolResult, redactor: &crate::mcp::http_transport::ResponseRedactor) -> Result<String> {
    let mut content = response.content.clone();
    redactor.clean_mcp_content(&mut content);
    // 处理服务器标记的错误
    if response.is_error.unwrap_or(false) {
        return Err(anyhow!("工具执行错误: {}", serde_json::to_string(&content)?));
    }

    // 优先尝试 JSON 序列化（与之前行为保持一致）
    if let Some(structured)=&response.structured_content {
        // MCP structuredContent is model-visible; host-only _meta intentionally stays out.
        let mut structured = structured.clone();
        redactor.clean_json(&mut structured);
        content.push(rmcp::model::ContentBlock::text(serde_json::to_string(&structured)?));
    }
    match serde_json::to_string(&content) {
        Ok(s) => Ok(s),
        Err(json_err) => {
            // 回退：使用 Debug 格式串联各个 content part，确保始终有可显示的结果
            const MAX_LEN: usize = 100_000; // 保护上限，避免过大输出
            let joined = response
                .content
                .iter()
                .map(|part| format!("{:?}", part))
                .collect::<Vec<_>>()
                .join("\n");

            let joined = redactor.clean(&joined);
            let truncated = if joined.chars().count() > MAX_LEN {
                let mut s: String = joined.chars().take(MAX_LEN).collect();
                s.push_str("\n...[truncated]...");
                s
            } else {
                joined
            };

            // 记录一次警告日志，便于后续针对特定服务器/工具做更细化的适配
            warn!(error=%json_err, content_len=truncated.len(), "fallback to debug-string for tool response serialization");
            Ok(truncated)
        }
    }
}

// 发送MCP工具调用状态更新事件
/// 向前端发送工具调用状态更新事件（包括执行中 / 成功 / 失败）。
fn build_mcp_tool_call_update_event(tool_call: &MCPToolCall) -> ConversationEvent {
    let parse_ts = |s: &str| {
        chrono::DateTime::parse_from_rfc3339(s)
            .unwrap_or_else(|_| chrono::Utc::now().into())
            .with_timezone(&chrono::Utc)
    };

    ConversationEvent {
        r#type: "mcp_tool_call_update".to_string(),
        data: serde_json::to_value(MCPToolCallUpdateEvent {
            call_id: tool_call.id,
            conversation_id: tool_call.conversation_id,
            message_id: tool_call.assistant_message_id.or(tool_call.message_id),
            status: tool_call.status.clone(),
            llm_call_id: tool_call.llm_call_id.clone(),
            server_name: Some(tool_call.server_name.clone()),
            tool_name: Some(tool_call.tool_name.clone()),
            parameters: Some(tool_call.parameters.clone()),
            result: tool_call.result.clone(),
            error: tool_call.error.clone(),
            started_time: tool_call.started_time.as_deref().map(parse_ts),
            finished_time: tool_call.finished_time.as_deref().map(parse_ts),
        })
        .unwrap(),
    }
}

fn broadcast_mcp_tool_call_update(app_handle: &tauri::AppHandle, tool_call: &MCPToolCall) {
    let update_event = build_mcp_tool_call_update_event(tool_call);
    send_conversation_event_to_chat_windows(app_handle, tool_call.conversation_id, update_event);
    if tool_call.status != "pending" {
        crate::api::approval_attention::tool_call_settled(app_handle, tool_call.id);
    }
}

/// A group interjection invalidates outstanding tool proposals on this input.
/// The database claim leaves calls that have already begun alone.
pub(crate) async fn skip_group_tool_proposals(app: &tauri::AppHandle, conversation: i64, input: i64) -> Result<bool> {
    let db = MCPDatabase::new(app)?;
    let conn = ConversationDatabase::new(app)?.get_connection()?;
    let mut executing = false;
    for call in db.get_mcp_tool_calls_by_conversation(conversation)? {
        let source = call.assistant_message_id.or(call.message_id);
        if !matches!(call.status.as_str(), "pending" | "executing") || !source.is_some_and(|id| id >= input)
            || !crate::db::butler_group::interjection::tool_displaced(&conn, conversation, source)? {
            continue;
        }
        if call.status == "executing" {
            executing = true;
            continue;
        }
        if db.skip_unstarted_mcp_tool_call(call.id, crate::db::mcp_db::UNSTARTED_TOOL_CALL_SKIP_REASON)? {
            let _ = crate::mcp::tool_review::cancel_tool_review(call.id).await;
            let updated = db.get_mcp_tool_call(call.id)?;
            broadcast_mcp_tool_call_update(app, &updated);
            app.state::<ConversationActivityManager>().finish_mcp_call(app, conversation, call.id).await;
        } else if db.get_mcp_tool_call(call.id)?.status == "executing" {
            executing = true;
        }
    }
    Ok(executing)
}

fn continuation_anchor_message_id(tool_call: &MCPToolCall) -> Option<i64> {
    tool_call.assistant_message_id.or(tool_call.message_id)
}

fn newest_continuation_anchor_message_id(tool_calls: &[MCPToolCall]) -> Option<i64> {
    tool_calls.iter().rev().find_map(continuation_anchor_message_id)
}

fn expand_tool_call_round(db: &MCPDatabase, calls: &mut Vec<MCPToolCall>) -> Result<()> {
    let message_ids: HashSet<_> = calls.iter().filter_map(|call| call.message_id).collect();
    for message_id in message_ids {
        for sibling in db.get_mcp_tool_calls_by_message(message_id)? {
            if !calls.iter().any(|call| call.id == sibling.id) {
                calls.push(sibling);
            }
        }
    }
    calls.sort_by_key(|call| call.id);
    Ok(())
}

fn tool_round_ready(calls: &[MCPToolCall], continue_on_error: bool) -> bool {
    !calls.is_empty() && calls.iter().all(|call| {
        call.status == "success"
            || (call.status == "failed"
                && (continue_on_error
                    || crate::db::mcp_db::is_malformed_tool_call_error(call.error.as_deref())))
    })
}

// Manual completion can happen in any order; multi-call rounds use the same barrier as auto-run.
async fn dispatch_multi_tool_round(
    app_handle: &tauri::AppHandle,
    window: &tauri::Window,
    tool_call: &MCPToolCall,
    allow_error: bool,
) -> Result<bool> {
    let db = MCPDatabase::new(app_handle)?;
    let mut calls = vec![tool_call.clone()];
    expand_tool_call_round(&db, &mut calls)?;
    if calls.len() < 2 {
        return Ok(false);
    }
    if let Some(activity_manager) = app_handle.try_state::<ConversationActivityManager>() {
        activity_manager.finish_mcp_call(app_handle, tool_call.conversation_id, tool_call.id).await;
    }
    let app = app_handle.clone();
    let window = window.clone();
    let conversation_id = tool_call.conversation_id;
    let ids = calls.iter().map(|call| call.id).collect();
    // 续写会再次进入 ask_ai 和工具执行，debug 构建下 future 很深，阻塞线程池默认 2MB 栈会溢出。
    crate::utils::async_thread::spawn_async_thread("aipp-tool-round-continue", move || async move {
        if let Err(error) = continue_tool_round(
            &app, app.state::<crate::FeatureConfigState>(), window,
            conversation_id, ids, allow_error,
        ).await {
            warn!(conversation_id, error = %error, "manual tool round continuation failed");
        }
    }).with_context(|| format!("启动工具轮次续写线程失败：conversation={conversation_id}"))?;
    Ok(true)
}

#[cfg(test)]
#[path = "execution_api_tests.rs"]
mod execution_api_tests;

fn validate_continue_with_error_request(
    tool_call: &MCPToolCall,
) -> std::result::Result<(), String> {
    if tool_call.status != "failed" {
        return Err("只能从失败状态继续".to_string());
    }

    Ok(())
}

fn resolve_continue_with_error_message(
    tool_call: &MCPToolCall,
    override_message: Option<&str>,
) -> String {
    override_message
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| tool_call.error.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("Tool execution failed with no error details")
        .to_string()
}

async fn handoff_mcp_focus_to_origin_message(
    app_handle: &tauri::AppHandle,
    tool_call: &MCPToolCall,
) {
    let Some(activity_manager) = app_handle.try_state::<ConversationActivityManager>() else {
        return;
    };

    if let Some(message_id) = continuation_anchor_message_id(tool_call) {
        activity_manager
            .set_assistant_streaming(app_handle, tool_call.conversation_id, message_id)
            .await;
    } else {
        debug!(
            call_id = tool_call.id,
            conversation_id = tool_call.conversation_id,
            "MCP continuation handoff has no origin message id"
        );
    }

    activity_manager.finish_mcp_call(app_handle, tool_call.conversation_id, tool_call.id).await;
}

async fn mark_continuation_running_on_message(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    message_id: Option<i64>,
) {
    let Some(activity_manager) = app_handle.try_state::<ConversationActivityManager>() else {
        return;
    };

    if let Some(message_id) = message_id {
        activity_manager.set_assistant_streaming(app_handle, conversation_id, message_id).await;
    } else {
        debug!(conversation_id, "Continuation start has no anchor message id");
    }
}

// 验证工具调用是否可以执行
/// 校验当前工具调用是否允许执行；返回是否属于重试场景。
fn validate_tool_call_execution(tool_call: &MCPToolCall) -> Result<bool> {
    let is_retry = tool_call.status == "failed";
    if tool_call.status != "pending" && tool_call.status != "failed" {
        bail!("工具调用状态为 {} 时无法重新执行", tool_call.status);
    }
    if tool_call.error.as_deref()
        == Some(crate::db::mcp_db::UNSTARTED_TOOL_CALL_SKIP_REASON)
    {
        bail!("工具调用 {} 已因用户发送后续消息而跳过，不能重新执行", tool_call.id);
    }
    Ok(is_retry)
}

// 验证服务器状态
/// 校验服务器是否启用。
fn validate_server_status(server: &MCPServer) -> Result<()> {
    if !server.is_enabled && server.command.as_deref() != Some("aipp:dynamic_mcp") {
        bail!("MCP服务器已禁用");
    }
    Ok(())
}

async fn is_dynamic_loading_enabled_for_conversation(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
) -> Result<bool, String> {
    let conversation_db = ConversationDatabase::new(app_handle).map_err(|e| e.to_string())?;
    let conversation = conversation_db
        .conversation_repo()
        .unwrap()
        .read(conversation_id)
        .map_err(|e| e.to_string())?;
    let assistant_id = if let Some(conversation) = conversation {
        conversation.assistant_id.unwrap_or(1)
    } else {
        1
    };
    Ok(is_dynamic_mcp_loading_enabled_for_assistant(app_handle, assistant_id).await)
}

// 处理工具执行结果
/// 根据执行结果更新状态并尝试触发会话续写。即使续写失败也不影响主执行成功标记。
#[instrument(skip(app_handle,state,feature_config_state,window,tool_call,execution_result), fields(call_id=call_id, conversation_id=?tool_call.conversation_id, retry=?is_retry, trigger_continuation))]
async fn handle_tool_execution_result(
    app_handle: &tauri::AppHandle,
    state: &tauri::State<'_, crate::AppState>,
    feature_config_state: &tauri::State<'_, crate::FeatureConfigState>,
    window: &tauri::Window,
    call_id: i64,
    mut tool_call: MCPToolCall,
    execution_result: std::result::Result<String, String>,
    is_retry: bool,
    trigger_continuation: bool,
) -> Result<MCPToolCall, String> {
    let db = MCPDatabase::new(app_handle).map_err(|e| format!("初始化数据库失败: {}", e))?;
    let continue_on_error = {
        let config_map = feature_config_state.config_feature_map.lock().await;
        get_continue_on_tool_error_from_config(&config_map)
    };

    match execution_result {
        Ok(result) => {
            info!(tool_call_id=tool_call.id, tool_name=%tool_call.tool_name, server=%tool_call.server_name, "工具执行成功");
            let result = match PluginHookBus::new(app_handle.clone())
                .run_guard_filter(
                    "tool.afterCall",
                    serde_json::json!({
                        "conversationId": tool_call.conversation_id,
                        "messageId": tool_call.message_id,
                        "callId": tool_call.id,
                        "serverId": tool_call.server_id,
                        "serverName": tool_call.server_name.clone(),
                        "toolName": tool_call.tool_name.clone(),
                        "parameters": tool_call.parameters.clone(),
                        "result": result.clone(),
                        "metadata": {}
                    }),
                )
                .await
            {
                Ok(hook_result) => hook_result
                    .context
                    .get("result")
                    .map(|value| {
                        value.as_str().map(ToString::to_string).unwrap_or_else(|| value.to_string())
                    })
                    .unwrap_or(result),
                Err(error) => {
                    if let Err(e) =
                        db.update_mcp_tool_call_status(call_id, "failed", None, Some(&error))
                    {
                        warn!(
                            call_id,
                            error = %e,
                            "failed to persist tool.afterCall failure for MCP tool call"
                        );
                    }
                    tool_call.status = "failed".to_string();
                    tool_call.result = None;
                    tool_call.error = Some(error);
                    broadcast_mcp_tool_call_update(app_handle, &tool_call);
                    if let Some(activity_manager) =
                        app_handle.try_state::<ConversationActivityManager>()
                    {
                        activity_manager
                            .finish_mcp_call(app_handle, tool_call.conversation_id, call_id)
                            .await;
                    }
                    return Ok(tool_call);
                }
            };

            if let Err(e) = db.update_mcp_tool_call_status(call_id, "success", Some(&result), None)
            {
                warn!(
                    call_id,
                    error = %e,
                    "failed to persist success status for MCP tool call"
                );
            }

            tool_call.status = "success".to_string();
            tool_call.result = Some(result.clone());
            tool_call.error = None;

            // 广播到所有监听该对话的窗口，确保多窗口场景下事件同步
            broadcast_mcp_tool_call_update(app_handle, &tool_call);

            // 处理对话继续逻辑（仅当 trigger_continuation 为 true 时）
            if trigger_continuation {
                info!("准备触发工具成功续写，call_id={}, is_retry={}", call_id, is_retry);
                if let Err(e) = handle_tool_success_continuation(
                    app_handle,
                    state,
                    feature_config_state,
                    window,
                    &tool_call,
                    &result,
                    is_retry,
                )
                .await
                {
                    warn!(error=%e, "tool execution succeeded but continuation failed");
                    if let Some(activity_manager) =
                        app_handle.try_state::<ConversationActivityManager>()
                    {
                        activity_manager.clear_focus(app_handle, tool_call.conversation_id).await;
                    }
                }
            } else {
                debug!(
                    "trigger_continuation=false, skipping tool continuation, call_id={}",
                    call_id
                );
            }

            if !trigger_continuation {
                if let Some(activity_manager) =
                    app_handle.try_state::<ConversationActivityManager>()
                {
                    activity_manager
                        .finish_mcp_call(app_handle, tool_call.conversation_id, call_id)
                        .await;
                }
            }
        }
        Err(error) => {
            let error = if db
                .is_tool_loaded_compact_for_conversation(
                    tool_call.conversation_id,
                    tool_call.server_id,
                    &tool_call.tool_name,
                )
                .unwrap_or(false)
            {
                format!(
                    "{error}\n\n提示：该工具当前加载的是精简参数结构，若报错与参数取值或格式有关，可调用 load_mcp_tool(names=[\"{}::{}\"], fields=[\"参数名\"]) 查看具体参数文档，或传 detail=\"full\" 获取完整原始定义。",
                    tool_call.server_name, tool_call.tool_name
                )
            } else {
                error
            };
            error!(tool_call_id=tool_call.id, tool_name=%tool_call.tool_name, server=%tool_call.server_name, %error, "tool execution failed");
            let _ = PluginHookBus::new(app_handle.clone())
                .emit_event(
                    "tool.onError",
                    serde_json::json!({
                        "conversationId": tool_call.conversation_id,
                        "messageId": tool_call.message_id,
                        "callId": tool_call.id,
                        "serverId": tool_call.server_id,
                        "serverName": tool_call.server_name.clone(),
                        "toolName": tool_call.tool_name.clone(),
                        "parameters": tool_call.parameters.clone(),
                        "error": error.clone(),
                        "metadata": {}
                    }),
                )
                .await;

            if let Err(e) = db.update_mcp_tool_call_status(call_id, "failed", None, Some(&error)) {
                warn!(
                    call_id,
                    error = %e,
                    "failed to persist failed status for MCP tool call"
                );
            }

            tool_call.status = "failed".to_string();
            tool_call.error = Some(error.clone());
            tool_call.result = None;

            // 广播到所有监听该对话的窗口，确保多窗口场景下事件同步
            broadcast_mcp_tool_call_update(app_handle, &tool_call);

            let error_lower = error.to_lowercase();
            let is_user_cancelled = error_lower.contains("cancelled by user")
                || error_lower.contains("canceled by user")
                || error_lower.contains("stopped by user");
            let mut continuation_dispatched = false;
            if trigger_continuation && continue_on_error {
                if is_user_cancelled {
                    debug!(
                        call_id = tool_call.id,
                        "Skip continuation for user-cancelled tool error"
                    );
                } else {
                    info!("准备触发工具失败续写，call_id={}", call_id);
                    if let Err(e) = trigger_conversation_continuation_with_error(
                        app_handle,
                        state,
                        feature_config_state,
                        window,
                        &tool_call,
                        tool_call.error.as_deref().unwrap_or("Tool execution failed"),
                    )
                    .await
                    {
                        warn!(error=%e, "tool execution failed but continuation with error failed");
                        if let Some(activity_manager) =
                            app_handle.try_state::<ConversationActivityManager>()
                        {
                            activity_manager
                                .clear_focus(app_handle, tool_call.conversation_id)
                                .await;
                        }
                    } else {
                        continuation_dispatched = true;
                    }
                }
            }

            if continuation_dispatched {
                debug!(call_id = tool_call.id, "tool error continuation dispatched");
            } else if let Some(activity_manager) =
                app_handle.try_state::<ConversationActivityManager>()
            {
                activity_manager
                    .finish_mcp_call(app_handle, tool_call.conversation_id, call_id)
                    .await;
            }
        }
    }

    Ok(tool_call)
}

pub(crate) async fn finalize_tool_call_from_external_result(
    app_handle: &tauri::AppHandle,
    call_id: i64,
    execution_result: std::result::Result<String, String>,
) -> Result<(), String> {
    let db = MCPDatabase::new(app_handle).map_err(|e| format!("初始化数据库失败: {}", e))?;
    let tool_call =
        db.get_mcp_tool_call(call_id).map_err(|e| format!("获取工具调用信息失败: {}", e))?;
    let window = pick_continuation_window(app_handle)
        .ok_or_else(|| "No available window to continue AskUserQuestion tool call".to_string())?;
    let state = app_handle.state::<crate::AppState>();
    let feature_config_state = app_handle.state::<crate::FeatureConfigState>();
    let is_retry = tool_call.status == "failed";

    handle_tool_execution_result(
        app_handle,
        &state,
        &feature_config_state,
        &window,
        call_id,
        tool_call,
        execution_result,
        is_retry,
        true,
    )
    .await
    .map(|_| ())
}

#[derive(Debug, Clone, Deserialize)]
pub struct PreviewCodeRuntimeErrorReport {
    pub message: String,
    #[serde(default)]
    pub phase: Option<String>,
    #[serde(default)]
    pub stack: Option<String>,
    #[serde(default, alias = "scriptSrc")]
    pub script_src: Option<String>,
    #[serde(default, alias = "scriptIndex")]
    pub script_index: Option<usize>,
    #[serde(default, alias = "codeExcerpt")]
    pub code_excerpt: Option<String>,
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    let count = value.chars().count();
    if count <= max_chars {
        return value.to_string();
    }
    let truncated: String = value.chars().take(max_chars).collect();
    format!("{}...\n[truncated, total chars: {}]", truncated, count)
}

fn clean_optional_report_field(value: Option<String>, max_chars: usize) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(|value| truncate_chars(&value, max_chars))
}

fn format_preview_code_runtime_error(report: &PreviewCodeRuntimeErrorReport) -> Result<String> {
    let message = report.message.trim();
    if message.is_empty() {
        bail!("preview_code runtime error message cannot be empty");
    }

    let mut lines = vec![
        "PreviewCode runtime error after render:".to_string(),
        format!("Message: {}", truncate_chars(message, 2000)),
    ];
    if let Some(phase) = clean_optional_report_field(report.phase.clone(), 120) {
        lines.push(format!("Phase: {}", phase));
    }
    if let Some(script_src) = clean_optional_report_field(report.script_src.clone(), 1000) {
        lines.push(format!("Script source: {}", script_src));
    }
    if let Some(script_index) = report.script_index {
        lines.push(format!("Script index: {}", script_index));
    }
    if let Some(code_excerpt) = clean_optional_report_field(report.code_excerpt.clone(), 2000) {
        lines.push(format!("Code excerpt:\n{}", code_excerpt));
    }
    if let Some(stack) = clean_optional_report_field(report.stack.clone(), 5000) {
        lines.push(format!("Stack:\n{}", stack));
    }
    Ok(lines.join("\n"))
}

#[tauri::command]
#[instrument(skip(app_handle, error), fields(call_id, conversation_id, message_id))]
pub async fn report_preview_code_runtime_error(
    app_handle: tauri::AppHandle,
    call_id: i64,
    conversation_id: Option<i64>,
    message_id: Option<i64>,
    request_id: Option<String>,
    error: PreviewCodeRuntimeErrorReport,
) -> std::result::Result<bool, String> {
    let db = MCPDatabase::new(&app_handle).map_err(|e| format!("初始化数据库失败: {}", e))?;
    let tool_call = db
        .get_mcp_tool_call(call_id)
        .map_err(|e| format!("获取工具调用信息失败: {}", e))?;

    if tool_call.tool_name != "preview_code" {
        return Err(format!(
            "tool call {} is '{}', not preview_code",
            call_id, tool_call.tool_name
        ));
    }
    if let Some(conversation_id) = conversation_id {
        if tool_call.conversation_id != conversation_id {
            return Err("preview_code runtime error conversation mismatch".to_string());
        }
    }
    if let Some(message_id) = message_id {
        if tool_call.message_id != Some(message_id) {
            return Err("preview_code runtime error message mismatch".to_string());
        }
    }

    let Some(request_id) = clean_optional_report_field(request_id, 200) else {
        return Ok(false);
    };

    let mut error_message = format_preview_code_runtime_error(&error).map_err(|e| e.to_string())?;
    error_message.push_str("
Request ID: ");
    error_message.push_str(&request_id);

    let Some(interaction_state) = app_handle.try_state::<crate::mcp::builtin_mcp::InteractionState>() else {
        return Ok(false);
    };

    // Resolve the still-running preview_code call. If the original tool call already
    // returned success, do not emit a second model continuation for a late UI error.
    Ok(interaction_state
        .resolve_preview_code_request(&request_id, Err(error_message))
        .await)
}

/// 规范化从 LLM 返回的 parameters JSON，移除可能的 markdown 代码块包裹。
fn normalize_parameters_json(parameters: &str) -> String {
    let trimmed = parameters.trim();
    let candidate = if trimmed.starts_with("```") {
        // 去掉首尾 ```，并移除可能的语言标识（如 ```json）
        let without_start = trimmed.trim_start_matches("```");
        // 可能存在语言标签，截到首个换行
        let without_lang = match without_start.find('\n') {
            Some(idx) => &without_start[idx + 1..],
            None => without_start,
        };
        let without_end = without_lang.trim_end_matches("```").trim();
        without_end.to_string()
    } else {
        trimmed.to_string()
    };

    // 1) 正常 JSON
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(&candidate) {
        // 某些模型会返回双重编码字符串，尝试二次解码
        if let serde_json::Value::String(inner) = value {
            if let Ok(inner_value) = serde_json::from_str::<serde_json::Value>(&inner) {
                if inner_value.is_object() {
                    return inner;
                }
            }
        } else {
            return candidate;
        }
    }

    // 2) 容错：提取第一个完整 JSON 对象（忽略尾部脏字符）
    if let Some(extracted) = extract_first_json_object(&candidate) {
        return extracted;
    }

    candidate
}

fn extract_first_json_object(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let start = bytes.iter().position(|b| *b == b'{')?;
    let mut depth = 0i64;
    let mut in_string = false;
    let mut escaped = false;

    for (idx, ch) in input.char_indices().skip_while(|(i, _)| *i < start) {
        if in_string {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == '"' {
                in_string = false;
            }
            continue;
        }

        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(input[start..=idx].to_string());
                }
            }
            _ => {}
        }
    }

    None
}

#[tauri::command]
/// 创建一条 MCP 工具调用记录。若提供 `llm_call_id` 或 `assistant_message_id` 会写入相应字段。
#[instrument(skip(app_handle, parameters), fields(server_name=%server_name, tool_name=%tool_name, conversation_id=conversation_id))]
pub async fn create_mcp_tool_call(
    app_handle: tauri::AppHandle,
    conversation_id: i64,
    message_id: Option<i64>,
    mut server_name: String,
    mut tool_name: String,
    mut parameters: String,
    llm_call_id: Option<String>,
    assistant_message_id: Option<i64>,
) -> std::result::Result<MCPToolCall, String> {
    let db = MCPDatabase::new(&app_handle).map_err(|e| format!("初始化数据库失败: {}", e))?;

    let before_create_result = PluginHookBus::new(app_handle.clone())
        .run_guard_filter(
            "tool.beforeCreateCall",
            serde_json::json!({
                "conversationId": conversation_id,
                "messageId": message_id,
                "serverName": server_name,
                "toolName": tool_name,
                "parameters": parameters,
                "llmCallId": llm_call_id,
                "assistantMessageId": assistant_message_id
            }),
        )
        .await
        .map_err(|error| format!("插件拦截工具调用创建: {}", error))?;

    if let Some(value) = before_create_result.context.get("serverName").and_then(|v| v.as_str()) {
        server_name = value.to_string();
    }
    if let Some(value) = before_create_result.context.get("toolName").and_then(|v| v.as_str()) {
        tool_name = value.to_string();
    }
    if let Some(value) = before_create_result.context.get("parameters") {
        parameters = value
            .as_str()
            .map(ToString::to_string)
            .unwrap_or_else(|| value.to_string());
    }

    // 查找并验证服务器
    // 支持两种匹配方式：
    // 1. 精确匹配原始名称
    // 2. 匹配清理后的名称（用于处理大模型返回的 sanitized 名称）
    let servers = db.get_mcp_servers().map_err(|e| format!("获取MCP服务器列表失败: {}", e))?;
    let kind = crate::mcp::butler_tools::conversation_kind(&app_handle, Some(conversation_id)).map_err(|e| e.to_string())?;
    let server = servers
        .iter()
        .find(|s| {
            (s.is_enabled || s.command.as_deref() == Some("aipp:dynamic_mcp") || crate::mcp::butler_tools::is_direct_tool(&kind, s.command.as_deref(), &tool_name))
                && (s.name == server_name || sanitize_tool_name(&s.name) == server_name)
        })
        .ok_or_else(|| format!("服务器 '{}' 未找到或已禁用", server_name))?;

    // 根据是否提供 llm_call_id 选择相应的创建方法
    // 注意：使用 server.name（原始名称）而不是 server_name（可能是清理后的名称）
    let tool_call = if llm_call_id.is_some() || assistant_message_id.is_some() {
        db.create_mcp_tool_call_with_llm_id(
            conversation_id,
            message_id,
            server.id,
            &server.name,
            &tool_name,
            &parameters,
            llm_call_id.as_deref(),
            assistant_message_id,
        )
    } else {
        db.create_mcp_tool_call(
            conversation_id,
            message_id,
            server.id,
            &server.name,
            &tool_name,
            &parameters,
        )
    };

    let result = tool_call.map_err(|e| format!("创建MCP工具调用失败: {}", e))?;

    if let Some(activity_manager) = app_handle.try_state::<ConversationActivityManager>() {
        activity_manager.set_mcp_pending(&app_handle, result.conversation_id, result.id).await;
    }

    // 创建后立即广播 pending 状态事件，确保前端能及时显示工具调用
    broadcast_mcp_tool_call_update(&app_handle, &result);
    debug!(call_id = result.id, status = %result.status, "broadcasted pending status event after creation");

    let _ = PluginHookBus::new(app_handle.clone())
        .emit_event(
            "tool.afterCreateCall",
            serde_json::json!({
                "conversationId": result.conversation_id,
                "messageId": result.message_id,
                "toolCallId": result.id,
                "serverName": result.server_name.clone(),
                "toolName": result.tool_name.clone(),
                "parameters": result.parameters.clone(),
                "status": result.status.clone(),
                "llmCallId": result.llm_call_id.clone(),
                "assistantMessageId": result.assistant_message_id
            }),
        )
        .await;

    crate::api::butler_api::schedule_butler_task_pending_mcp_tool_attention(
        &app_handle,
        result.conversation_id,
        result.id,
    );

    Ok(result)
}

/// 兼容旧签名的创建函数，内部委托到新版实现。
#[instrument(skip(app_handle, parameters))]
pub async fn create_mcp_tool_call_with_llm_id(
    app_handle: tauri::AppHandle,
    conversation_id: i64,
    message_id: Option<i64>,
    server_name: String,
    tool_name: String,
    parameters: String,
    llm_call_id: Option<&str>,
    assistant_message_id: Option<i64>,
) -> std::result::Result<MCPToolCall, String> {
    create_mcp_tool_call(
        app_handle,
        conversation_id,
        message_id,
        server_name,
        tool_name,
        parameters,
        llm_call_id.map(|s| s.to_string()),
        assistant_message_id,
    )
    .await
}

tokio::task_local! { pub(crate) static INTERACTION_CALL_ID: i64; }

/// 调用方作用域里与工具执行相关的 task-local（工具所属消息、输出归属、续跑回送标记）。
/// task-local 不会跟着换线程，换到大栈线程执行工具时要原样重新设置。
struct ToolTaskLocals {
    tool_message: Option<Option<i64>>,
    output_source: Option<Option<i64>>,
    followup_keys: Option<Vec<String>>,
}

impl ToolTaskLocals {
    fn capture() -> Self {
        Self {
            tool_message: crate::api::butler_peer::TOOL_MESSAGE.try_with(|id| *id).ok(),
            output_source: crate::db::butler_goal::OUTPUT_SOURCE.try_with(|id| *id).ok(),
            followup_keys: crate::api::butler_api::FOLLOWUP_KEYS.try_with(|keys| keys.clone()).ok(),
        }
    }

    async fn scope<'a, T: 'a>(self, future: impl std::future::Future<Output = T> + 'a) -> T {
        let mut future: std::pin::Pin<Box<dyn std::future::Future<Output = T> + 'a>> = Box::pin(future);
        if let Some(keys) = self.followup_keys {
            future = Box::pin(crate::api::butler_api::FOLLOWUP_KEYS.scope(keys, future));
        }
        if let Some(source) = self.output_source {
            future = Box::pin(crate::db::butler_goal::OUTPUT_SOURCE.scope(source, future));
        }
        if let Some(message) = self.tool_message {
            future = Box::pin(crate::api::butler_peer::TOOL_MESSAGE.scope(message, future));
        }
        future.await
    }
}

/// 执行指定 ID 的工具调用（Tauri 命令，也是所有内部调用方的入口）。
///
/// 内置工具链的 future 在 debug 构建下很大，Tauri async 命令所在的 tokio 工作线程只有 2MB 栈，
/// 直接执行会让整个进程 STATUS_STACK_OVERFLOW。这里统一换到大栈线程执行并等待结果。
#[tauri::command]
#[instrument(skip(app_handle, window), fields(call_id = call_id, trigger_continuation))]
pub async fn execute_mcp_tool_call(
    app_handle: tauri::AppHandle,
    window: tauri::Window,
    call_id: i64,
    trigger_continuation: bool,
    pending_only: Option<bool>,
) -> std::result::Result<MCPToolCall, String> {
    let locals = ToolTaskLocals::capture();
    crate::utils::async_thread::run_on_large_stack("aipp-tool-call", move || async move {
        let state = app_handle.state::<crate::AppState>();
        let feature_config_state = app_handle.state::<crate::FeatureConfigState>();
        locals
            .scope(execute_mcp_tool_call_on_current_thread(
                app_handle.clone(),
                state,
                feature_config_state,
                window,
                call_id,
                trigger_continuation,
                pending_only.unwrap_or(false),
            ))
            .await
    })
    .await
    .map_err(|error| format!("执行工具调用 {call_id} 失败：{error}"))?
}

/// 在大栈线程上按传输类型执行工具，供不在 `spawn_async_thread` 线程里的调用方使用
/// （ACP MCP 代理、定时任务、插件运行时 bang）。调用方放弃等待时会取消这次执行。
pub async fn execute_tool_by_transport_on_large_stack(
    app_handle: &tauri::AppHandle,
    server: &MCPServer,
    tool_name: &str,
    parameters: &str,
    conversation_id: Option<i64>,
    cancel_token: Option<CancellationToken>,
) -> std::result::Result<String, String> {
    let locals = ToolTaskLocals::capture();
    // 子令牌：调用方的取消照常传下去；调用方丢弃这个 future 时只取消这一次执行。
    let token = cancel_token.map(|token| token.child_token()).unwrap_or_default();
    let _cancel_on_drop = token.clone().drop_guard();
    let app_handle = app_handle.clone();
    let server_id = server.id;
    let server = server.clone();
    let tool_name = tool_name.to_string();
    let parameters = parameters.to_string();
    let thread_tool_name = tool_name.clone();
    crate::utils::async_thread::run_on_large_stack("aipp-tool-transport", move || async move {
        let feature_config_state = app_handle.state::<crate::FeatureConfigState>();
        let preview_params = matches!((server.command.as_deref(), thread_tool_name.as_str()),
            (Some("aipp:ui_interaction"), "preview_file" | "preview_code") | (Some("aipp:agent"), "preview_message"))
            .then_some(parameters.as_str());
        let transport = locals.scope(execute_tool_by_transport(
                &app_handle,
                &feature_config_state,
                &server,
                &thread_tool_name,
                &parameters,
                conversation_id,
                Some(token),
            ));
        if let Some(raw) = preview_params {
            crate::db::butler_interactions::PREVIEW_ARGUMENTS.scope(raw.to_owned(), transport).await
        } else { transport.await }
    })
    .await
    .map_err(|error| format!("{error} (server_id={server_id}, tool={tool_name}, conversation_id={conversation_id:?})"))?
}

/// 执行指定 ID 的工具调用：
/// 1. 原子更新状态到 executing
/// 2. 按服务器传输类型派发执行
/// 3. 持久化结果并触发续写
///
/// 只能在大栈线程上调用，外部请走 [`execute_mcp_tool_call`]。
#[instrument(skip(app_handle,state,feature_config_state,window), fields(call_id=call_id, trigger_continuation))]
async fn execute_mcp_tool_call_on_current_thread(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
    feature_config_state: tauri::State<'_, crate::FeatureConfigState>,
    window: tauri::Window,
    call_id: i64,
    trigger_continuation: bool,
    pending_only: bool,
) -> std::result::Result<MCPToolCall, String> {
    let _local_activity = LocalToolActivity::enter(call_id);
    let db = MCPDatabase::new(&app_handle).map_err(|e| format!("初始化数据库失败: {}", e))?;

    // 获取工具调用信息
    let mut tool_call =
        db.get_mcp_tool_call(call_id).map_err(|e| format!("获取工具调用信息失败: {}", e))?;
    debug!(tool_call_name=%tool_call.tool_name, tool_call_server=%tool_call.server_name, tool_call_params=%tool_call.parameters, "准备调用的mcp工具");
    let goal_conn=ConversationDatabase::new(&app_handle).map_err(|e|e.to_string())?.get_connection().map_err(|e|e.to_string())?;
    crate::db::butler_goal::assert_message_current(&goal_conn,tool_call.conversation_id,
        tool_call.assistant_message_id.or(tool_call.message_id)).map_err(|e|e.to_string())?;
    drop(goal_conn);


    if is_acp_tool_call_record(&app_handle, &tool_call).map_err(|e| e.to_string())? {
        return Err(
            "ACP Agent 的工具调用由 ACP 会话处理，不能通过 AIPP MCP 卡片执行或续写".to_string(),
        );
    }

    // 验证工具调用状态
    let is_retry = validate_tool_call_execution(&tool_call).map_err(|e| e.to_string())?;
    if is_retry && pending_only { return Err("该工具审批已结束".into()); }
    debug!(retry=?is_retry, status=%tool_call.status, "validated tool call status");

    if !db
        .claim_mcp_tool_call_execution(call_id, is_retry)
        .map_err(|e| format!("更新工具调用状态失败: {}", e))?
    {
        if pending_only { return Err("该工具审批已结束".into()); }
        return db
            .get_mcp_tool_call(call_id)
            .map_err(|e| format!("获取当前工具调用状态失败: {}", e));
    }
    // 用户手动确认执行时，停止进行中的自动审核请求。
    let _ = crate::mcp::tool_review::cancel_tool_review(call_id).await;
    crate::mcp::tool_review::record_user_allow_if_review_held(&app_handle, call_id);
    tool_call = db
        .get_mcp_tool_call(call_id)
        .map_err(|e| format!("重新加载工具调用信息失败: {}", e))?;
    if let Some(activity_manager) = app_handle.try_state::<ConversationActivityManager>() {
        activity_manager.set_mcp_executing(&app_handle, tool_call.conversation_id, call_id).await;
    }
    broadcast_mcp_tool_call_update(&app_handle, &tool_call);

    // 获取并验证服务器状态；前置校验失败也写入 failed/error，便于 UI 展示和错误续写
    let mut server = match db.get_mcp_server(tool_call.server_id) {
        Ok(server) => server,
        Err(e) => {
            return handle_tool_execution_result(
                &app_handle,
                &state,
                &feature_config_state,
                &window,
                call_id,
                tool_call,
                Err(format!("获取MCP服务器信息失败: {}", e)),
                is_retry,
                trigger_continuation,
            )
            .await;
        }
    };
    let kind = match crate::mcp::butler_tools::conversation_kind(&app_handle, Some(tool_call.conversation_id)) {
        Ok(kind) => kind,
        Err(error) => return handle_tool_execution_result(
            &app_handle, &state, &feature_config_state, &window, call_id, tool_call,
            Err(format!("校验管家工具会话失败：{error}")), is_retry, trigger_continuation,
        ).await,
    };
    let butler_direct = crate::mcp::butler_tools::is_direct_tool(&kind, server.command.as_deref(), &tool_call.tool_name);
    let permission = (|| -> Result<(),String> {
        let access = crate::mcp::assistant_access::Restrictions::conversation(&app_handle,Some(tool_call.conversation_id))?;
        if !access.server(server.id) { return Err(format!("助手已禁用 MCP 服务 #{}，已加载工具也不可继续调用",server.id)); }
        let tools = db.get_mcp_server_tools(server.id).map_err(|e|e.to_string())?;
        if tools.iter().any(|t| (t.tool_name==tool_call.tool_name || sanitize_tool_name(&t.tool_name)==tool_call.tool_name) && !access.tool(server.id,t.id)) {
            return Err(format!("助手已禁用工具 {}",tool_call.tool_name));
        }
        Ok(())
    })();
    if let Err(error) = permission {
        return handle_tool_execution_result(&app_handle,&state,&feature_config_state,&window,call_id,tool_call,Err(error),is_retry,trigger_continuation).await;
    }
    if let Err(error) = crate::mcp::apps::access::validate_call(&db.conn, server.id, call_id) {
        return handle_tool_execution_result(
            &app_handle, &state, &feature_config_state, &window, call_id, tool_call,
            Err(error), is_retry, trigger_continuation,
        ).await;
    }
    if butler_direct { server.is_enabled = true; }
    if let Err(e) = validate_server_status(&server) {
        return handle_tool_execution_result(
            &app_handle,
            &state,
            &feature_config_state,
            &window,
            call_id,
            tool_call,
            Err(e.to_string()),
            is_retry,
            trigger_continuation,
        )
        .await;
    }
    debug!(server_id=server.id, transport=%server.transport_type, "server validated");

    let is_dynamic_builtin = server.command.as_deref() == Some("aipp:dynamic_mcp");
    if !is_dynamic_builtin {
        let dynamic_mode_enabled = match is_dynamic_loading_enabled_for_conversation(
            &app_handle,
            tool_call.conversation_id,
        )
        .await
        {
            Ok(enabled) => enabled,
            Err(e) => {
                return handle_tool_execution_result(
                    &app_handle,
                    &state,
                    &feature_config_state,
                    &window,
                    call_id,
                    tool_call,
                    Err(e),
                    is_retry,
                    trigger_continuation,
                )
                .await;
            }
        };
        if dynamic_mode_enabled && !butler_direct {
            if let Err(e) = db.refresh_conversation_loaded_tool_statuses(tool_call.conversation_id)
            {
                return handle_tool_execution_result(
                    &app_handle,
                    &state,
                    &feature_config_state,
                    &window,
                    call_id,
                    tool_call,
                    Err(format!("刷新已加载工具状态失败: {}", e)),
                    is_retry,
                    trigger_continuation,
                )
                .await;
            }
            let server_tools = match db.get_mcp_server_tools(tool_call.server_id) {
                Ok(tools) => tools,
                Err(e) => {
                    return handle_tool_execution_result(
                        &app_handle,
                        &state,
                        &feature_config_state,
                        &window,
                        call_id,
                        tool_call,
                        Err(format!("查询工具集工具列表失败: {}", e)),
                        is_retry,
                        trigger_continuation,
                    )
                    .await;
                }
            };
            let requested_tool_name = tool_call.tool_name.clone();
            let requested_tool_name_sanitized = sanitize_tool_name(&requested_tool_name);
            let resolved_tool = server_tools.iter().find(|tool| {
                tool.is_enabled
                    && (tool.tool_name == requested_tool_name
                        || sanitize_tool_name(&tool.tool_name) == requested_tool_name
                        || sanitize_tool_name(&tool.tool_name) == requested_tool_name_sanitized)
            });
            let Some(resolved_tool) = resolved_tool else {
                let not_found_error = format!(
                    "工具 {}::{} 不存在或已禁用。",
                    tool_call.server_name, tool_call.tool_name
                );
                return handle_tool_execution_result(
                    &app_handle,
                    &state,
                    &feature_config_state,
                    &window,
                    call_id,
                    tool_call,
                    Err(not_found_error),
                    is_retry,
                    trigger_continuation,
                )
                .await;
            };
            let resolved_tool_name = resolved_tool.tool_name.clone();
            let available = match dynamic_tool_is_available(
                &db,
                tool_call.conversation_id,
                tool_call.server_id,
                server.command.as_deref(),
                &resolved_tool_name,
            ) {
                Ok(available) => available,
                Err(e) => {
                    return handle_tool_execution_result(
                        &app_handle,
                        &state,
                        &feature_config_state,
                        &window,
                        call_id,
                        tool_call,
                        Err(format!("检查会话已加载工具失败: {}", e)),
                        is_retry,
                        trigger_continuation,
                    )
                    .await;
                }
            };
            if !available {
                let not_loaded_error = format!(
                    "工具 {}::{} 尚未加载。请先调用 load_mcp_tool 获取描述，再通过 call_mcp_tool 调用。",
                    tool_call.server_name, resolved_tool_name
                );
                return handle_tool_execution_result(
                    &app_handle,
                    &state,
                    &feature_config_state,
                    &window,
                    call_id,
                    tool_call,
                    Err(not_loaded_error),
                    is_retry,
                    trigger_continuation,
                )
                .await;
            }
        }
    }

    let before_call_result = PluginHookBus::new(app_handle.clone())
        .run_guard_filter(
            "tool.beforeCall",
            serde_json::json!({
                "conversationId": tool_call.conversation_id,
                "messageId": tool_call.message_id,
                "callId": tool_call.id,
                "serverId": tool_call.server_id,
                "serverName": tool_call.server_name.clone(),
                "toolName": tool_call.tool_name.clone(),
                "parameters": tool_call.parameters.clone(),
                "metadata": {}
            }),
        )
        .await;
    match before_call_result {
        Ok(hook_result) => {
            if let Some(parameters) = hook_result.context.get("parameters").map(|value| {
                value.as_str().map(ToString::to_string).unwrap_or_else(|| value.to_string())
            }) {
                if parameters != tool_call.parameters {
                    tool_call.parameters = parameters;
                    db.update_mcp_tool_call_metadata(
                        tool_call.id,
                        &tool_call.server_name,
                        &tool_call.tool_name,
                        &tool_call.parameters,
                    )
                    .map_err(|e| format!("更新工具调用参数失败: {}", e))?;
                }
            }
        }
        Err(error) => {
            return handle_tool_execution_result(
                &app_handle,
                &state,
                &feature_config_state,
                &window,
                call_id,
                tool_call,
                Err(error),
                is_retry,
                trigger_continuation,
            )
            .await;
        }
    }

    if !is_retry {
        if let Err(error) = super::tool_grants::verify_call(&app_handle,&db,&tool_call,&server)
            .and_then(|_| super::chat_review::verify(&app_handle, &db, &tool_call, &server)) {
            return handle_tool_execution_result(&app_handle,&state,&feature_config_state,&window,call_id,tool_call,
                Err(error),is_retry,trigger_continuation).await;
        }
    }
    // Recheck after asynchronous hooks and immediately before committing an operation.
    let goal_conn=ConversationDatabase::new(&app_handle).map_err(|e|e.to_string())?.get_connection().map_err(|e|e.to_string())?;
    let source = tool_call.assistant_message_id.or(tool_call.message_id);
    let current=crate::db::butler_goal::assert_message_current(&goal_conn,tool_call.conversation_id,source);
    let interjected = kind == crate::db::butler_group::MEMBER_KIND
        && crate::db::butler_group::interjection::tool_displaced(&goal_conn, tool_call.conversation_id, source)
            .map_err(|error| error.to_string())?;
    drop(goal_conn);
    if let Err(error)=current {
        return handle_tool_execution_result(&app_handle,&state,&feature_config_state,&window,call_id,tool_call,Err(error.to_string()),is_retry,false).await;
    }
    if interjected {
        return handle_tool_execution_result(&app_handle, &state, &feature_config_state, &window, call_id, tool_call,
            Err(crate::db::mcp_db::UNSTARTED_TOOL_CALL_SKIP_REASON.to_string()), is_retry, false).await;
    }
    // 执行工具
    let cancel_token = register_cancel_token(call_id).await;
    let execution_result = {
        let exec_future = execute_tool_by_transport(
            &app_handle,
            &feature_config_state,
            &server,
            &tool_call.tool_name,
            &tool_call.parameters,
            Some(tool_call.conversation_id),
            Some(cancel_token.clone()),
        );
        let exec_future = INTERACTION_CALL_ID.scope(call_id, exec_future);
        let exec_future = crate::api::butler_peer::TOOL_MESSAGE.scope(tool_call.assistant_message_id.or(tool_call.message_id), exec_future);
        tokio::select! {
            _ = cancel_token.cancelled() => Err("Cancelled by user".to_string()),
            res = exec_future => res,
        }
    };

    let _ = take_cancel_token(call_id).await;

    // 处理执行结果
    handle_tool_execution_result(
        &app_handle,
        &state,
        &feature_config_state,
        &window,
        call_id,
        tool_call,
        execution_result,
        is_retry,
        trigger_continuation,
    )
    .await
}

#[tauri::command]
/// 获取单个工具调用。
#[instrument(skip(app_handle))]
pub async fn get_mcp_tool_call(
    app_handle: tauri::AppHandle,
    call_id: i64,
) -> std::result::Result<MCPToolCall, String> {
    let db = MCPDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    db.get_mcp_tool_call(call_id).map_err(|e| e.to_string())
}

#[tauri::command]
/// 根据会话 ID 获取全部工具调用记录。
#[instrument(skip(app_handle))]
pub async fn get_mcp_tool_calls_by_conversation(
    app_handle: tauri::AppHandle,
    conversation_id: i64,
) -> std::result::Result<Vec<MCPToolCall>, String> {
    let db = MCPDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    db.get_mcp_tool_calls_by_conversation(conversation_id).map_err(|e| e.to_string())
}

#[tauri::command]
#[instrument(skip(app_handle))]
pub async fn get_conversation_loaded_mcp_tools(
    app_handle: tauri::AppHandle,
    conversation_id: i64,
) -> std::result::Result<Vec<ConversationLoadedMCPTool>, String> {
    let db = MCPDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    db.get_conversation_loaded_mcp_tools(conversation_id)
        .map_err(|e| format!("获取会话已加载工具失败: {}", e))
}

pub async fn cancel_mcp_tool_calls_by_conversation(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
) -> std::result::Result<Vec<i64>, String> {
    let db = MCPDatabase::new(app_handle).map_err(|e| e.to_string())?;
    let calls =
        db.get_mcp_tool_calls_by_conversation(conversation_id).map_err(|e| e.to_string())?;

    let mut cancelled_ids = Vec::new();
    for call in calls.into_iter().filter(|c| c.status == "executing" || c.status == "pending") {
        let _ = cancel_tool_call_execution(call.id).await;

        if let Err(e) =
            db.update_mcp_tool_call_status(call.id, "failed", None, Some("Cancelled by user"))
        {
            warn!(call_id = call.id, error = %e, "failed to mark MCP call as cancelled");
            continue;
        }

        match db.get_mcp_tool_call(call.id) {
            Ok(updated_call) => {
                broadcast_mcp_tool_call_update(app_handle, &updated_call);
                if let Err(error) =
                    persist_terminal_tool_result_message(app_handle, &updated_call).await
                {
                    warn!(
                        call_id = call.id,
                        conversation_id = updated_call.conversation_id,
                        error = %error,
                        "failed to persist tool_result after cancelling MCP tool call"
                    );
                }
                cancelled_ids.push(call.id);
            }
            Err(e) => {
                warn!(call_id = call.id, error = %e, "failed to reload MCP call after cancellation");
            }
        }
    }

    Ok(cancelled_ids)
}

/// 以错误继续对话：将工具调用的错误信息作为结果发送给AI，允许对话继续进行。
#[tauri::command]
#[instrument(skip(app_handle, state, feature_config_state, window), fields(call_id=call_id))]
pub async fn continue_with_error(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
    feature_config_state: tauri::State<'_, crate::FeatureConfigState>,
    window: tauri::Window,
    call_id: i64,
    error_message: Option<String>,
) -> std::result::Result<(), String> {
    let db = MCPDatabase::new(&app_handle).map_err(|e| format!("初始化数据库失败: {}", e))?;

    // 获取工具调用信息
    let tool_call =
        db.get_mcp_tool_call(call_id).map_err(|e| format!("获取工具调用信息失败: {}", e))?;

    validate_continue_with_error_request(&tool_call)?;

    // 获取错误信息，优先使用前端传入的错误文本（用于兜底保留细节）
    let error_message = resolve_continue_with_error_message(&tool_call, error_message.as_deref());

    // 触发续写
    if let Err(error) = trigger_conversation_continuation_with_error(
        &app_handle,
        &state,
        &feature_config_state,
        &window,
        &tool_call,
        &error_message,
    )
    .await
    {
        if let Some(activity_manager) = app_handle.try_state::<ConversationActivityManager>() {
            activity_manager.clear_focus(&app_handle, tool_call.conversation_id).await;
        }
        return Err(format!("续写失败: {}", error));
    }

    info!(call_id = call_id, "continued conversation with tool error");
    Ok(())
}

#[tauri::command]
#[instrument(skip(app_handle, state, feature_config_state, window), fields(call_id))]
pub async fn reject_mcp_tool_call(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
    feature_config_state: tauri::State<'_, crate::FeatureConfigState>,
    window: tauri::Window,
    call_id: i64,
) -> std::result::Result<(), String> {
    let db = MCPDatabase::new(&app_handle).map_err(|error| error.to_string())?;
    let tool_call = db.get_mcp_tool_call(call_id).map_err(|error| error.to_string())?;
    if tool_call.status != "pending" {
        return Err(format!("工具调用状态为 {} 时不能拒绝", tool_call.status));
    }

    let review_reason = db
        .get_tool_review_by_call_id(call_id)
        .ok()
        .flatten()
        .map(|review| review.reason)
        .filter(|reason| !reason.trim().is_empty())
        .unwrap_or_else(|| "用户拒绝执行".to_string());
    let error_message = format!("用户拒绝执行：{review_reason}");
    if !db.fail_pending_mcp_tool_call(call_id, &error_message).map_err(|error| error.to_string())? {
        return Err("该工具审批已结束".into());
    }
    let _ = crate::mcp::tool_review::cancel_tool_review(call_id).await;
    if let Err(error) = db.set_tool_review_user_decision(call_id, "deny") {
        warn!(call_id, error = %error, "failed to record tool review deny");
    }

    let updated = db.get_mcp_tool_call(call_id).map_err(|error| error.to_string())?;
    broadcast_mcp_tool_call_update(&app_handle, &updated);
    if let Some(activity_manager) = app_handle.try_state::<ConversationActivityManager>() {
        activity_manager
            .finish_mcp_call(&app_handle, updated.conversation_id, call_id)
            .await;
    }

    if let Err(error) = trigger_conversation_continuation_with_error(
        &app_handle,
        &state,
        &feature_config_state,
        &window,
        &updated,
        &error_message,
    )
    .await
    {
        if let Err(persist_error) = persist_terminal_tool_result_message(&app_handle, &updated).await
        {
            warn!(
                call_id,
                error = %persist_error,
                "failed to persist tool result after rejected tool call continuation failed"
            );
        }
        return Err(format!("拒绝已记录，但续写失败: {error}"));
    }

    info!(call_id, "rejected MCP tool call after review");
    Ok(())
}

/// 连续多少次格式错误后不再自动让模型重试，避免模型反复写错时无限续写。
const MAX_CONSECUTIVE_MALFORMED_TOOL_CALLS: usize = 3;

/// 提示词模式下模型写出的工具调用无法解析：直接以失败结束（不审核、不执行），
/// 并把格式错误作为工具结果交回模型重新调用。连续写错超过上限时只记录结果、不再续写。
pub(crate) async fn fail_malformed_tool_call_and_continue(
    app_handle: &tauri::AppHandle,
    window: &tauri::Window,
    call_id: i64,
    reason: &str,
) -> Result<()> {
    let db = MCPDatabase::new(app_handle).context("初始化 MCP 数据库失败")?;
    let error_message = format!(
        "{}：{}。该调用没有执行。请严格按以下格式重新调用：\
         <mcp_tool_call><server_name>服务名</server_name><tool_name>工具名</tool_name>\
         <parameters>{{JSON 对象}}</parameters></mcp_tool_call>",
        crate::db::mcp_db::MALFORMED_TOOL_CALL_REASON_PREFIX,
        reason
    );
    if !db.fail_pending_mcp_tool_call(call_id, &error_message)? {
        return Ok(());
    }
    let updated = db.get_mcp_tool_call(call_id)?;
    broadcast_mcp_tool_call_update(app_handle, &updated);
    if let Some(activity_manager) = app_handle.try_state::<ConversationActivityManager>() {
        activity_manager.finish_mcp_call(app_handle, updated.conversation_id, call_id).await;
    }

    let mut calls = db.get_mcp_tool_calls_by_conversation(updated.conversation_id)?;
    calls.sort_by_key(|call| std::cmp::Reverse(call.id));
    let streak = calls
        .iter()
        .take_while(|call| crate::db::mcp_db::is_malformed_tool_call_error(call.error.as_deref()))
        .count();
    if streak > MAX_CONSECUTIVE_MALFORMED_TOOL_CALLS {
        warn!(
            call_id,
            conversation_id = updated.conversation_id,
            streak,
            "too many consecutive malformed tool calls, stop auto continuation"
        );
        persist_terminal_tool_result_message(app_handle, &updated).await?;
        clear_conversation_focus(app_handle, updated.conversation_id).await;
        return Ok(());
    }

    let state = app_handle.state::<crate::AppState>();
    let feature_config_state = app_handle.state::<crate::FeatureConfigState>();
    if let Err(error) = trigger_conversation_continuation_with_error(
        app_handle,
        &state,
        &feature_config_state,
        window,
        &updated,
        &error_message,
    )
    .await
    {
        if let Err(persist_error) = persist_terminal_tool_result_message(app_handle, &updated).await {
            warn!(call_id, error = %persist_error, "failed to persist malformed tool call result");
        }
        clear_conversation_focus(app_handle, updated.conversation_id).await;
        return Err(error);
    }
    info!(call_id, conversation_id = updated.conversation_id, "returned malformed tool call error to model");
    Ok(())
}

#[tauri::command]
#[instrument(skip(app_handle), fields(call_id=call_id))]
pub async fn stop_mcp_tool_call(
    app_handle: tauri::AppHandle,
    call_id: i64,
) -> std::result::Result<(), String> {
    // 1. 取消执行令牌（如果正在执行）
    let _cancelled = cancel_tool_call_execution(call_id).await;

    // 2. 标记为用户主动停止
    fail_unfinished_tool_call(&app_handle, call_id, "Stopped by user").await?;
    Ok(())
}

/// 以 failed 结束仍停在 pending/executing 的工具调用：写入原因、补齐 tool_result、广播状态并移除 MCP 焦点。
/// 只处理状态，不取消执行令牌，也不触发续写。返回是否真的结束了一条调用。
pub(crate) async fn fail_unfinished_tool_call(
    app_handle: &tauri::AppHandle,
    call_id: i64,
    reason: &str,
) -> std::result::Result<bool, String> {
    let db = MCPDatabase::new(app_handle).map_err(|e| e.to_string())?;
    let current_call = db.get_mcp_tool_call(call_id).map_err(|e| e.to_string())?;
    if current_call.status != "pending" && current_call.status != "executing" {
        return Ok(false);
    }
    db.update_mcp_tool_call_status(call_id, "failed", None, Some(reason))
        .map_err(|e| e.to_string())?;

    let updated_call = db.get_mcp_tool_call(call_id).map_err(|e| e.to_string())?;
    broadcast_mcp_tool_call_update(app_handle, &updated_call);

    if let Err(error) = persist_terminal_tool_result_message(app_handle, &updated_call).await {
        warn!(
            call_id,
            conversation_id = updated_call.conversation_id,
            error = %error,
            "failed to persist tool_result after failing unfinished MCP tool call"
        );
    }

    if let Some(activity_manager) = app_handle.try_state::<ConversationActivityManager>() {
        activity_manager
            .finish_mcp_call(app_handle, current_call.conversation_id, call_id)
            .await;
    }
    Ok(true)
}

/// 批量发送工具调用结果：将指定消息下的所有工具调用结果发送给 AI 继续对话
/// 支持包含成功和失败的工具调用
///
/// 关键实现：
/// - 为每个工具调用创建独立的 tool_result 消息（使用正确的格式）
/// - 只在最后一个工具结果处理后触发 AI 续写
/// - 使用 llm_call_id 作为工具调用标识（用于原生 toolcall 模式匹配）
#[tauri::command]
#[instrument(skip(app_handle, _state, _feature_config_state, window), fields(message_id))]
pub async fn send_mcp_tool_results(
    app_handle: tauri::AppHandle,
    _state: tauri::State<'_, crate::AppState>,
    _feature_config_state: tauri::State<'_, crate::FeatureConfigState>,
    window: tauri::Window,
    message_id: i64,
) -> std::result::Result<(), String> {
    use crate::db::conversation_db::Repository;

    let mcp_db =
        MCPDatabase::new(&app_handle).map_err(|e| format!("初始化 MCP 数据库失败: {}", e))?;

    // 获取指定消息下的所有工具调用
    let tool_calls = mcp_db
        .get_mcp_tool_calls_by_message(message_id)
        .map_err(|e| format!("获取工具调用列表失败: {}", e))?;

    if tool_calls.is_empty() {
        return Err("该消息下没有找到工具调用".to_string());
    }

    // 检查是否所有工具调用都已完成（非 pending/executing）
    let has_pending =
        tool_calls.iter().any(|tc| tc.status == "pending" || tc.status == "executing");
    if has_pending {
        return Err("有工具调用尚未完成，请等待所有工具执行完成后再发送结果".to_string());
    }

    let conversation_id = tool_calls[0].conversation_id;

    // 获取对话和助手信息
    let conversation_db = ConversationDatabase::new(&app_handle)
        .map_err(|e| format!("初始化对话数据库失败: {}", e))?;
    let conversation = conversation_db
        .conversation_repo()
        .unwrap()
        .read(conversation_id)
        .map_err(|e| format!("获取对话信息失败: {}", e))?
        .ok_or_else(|| "未找到对话".to_string())?;

    let assistant_id = conversation.assistant_id.ok_or_else(|| "对话未关联助手".to_string())?;

    // 获取助手信息以获取模型详情
    let assistant_detail =
        crate::api::assistant_api::get_assistant(app_handle.clone(), assistant_id)
            .map_err(|e| format!("获取助手信息失败: {}", e))?;
    if assistant_detail.model.is_empty() {
        return Err("助手未配置模型".to_string());
    }
    let model_id = assistant_detail.model[0].id;
    let model_code = assistant_detail.model[0].model_code.clone();
    let created_tool_result_count = ensure_tool_result_messages(
        &app_handle,
        &window,
        &conversation_db,
        conversation_id,
        model_id,
        &model_code,
        &tool_calls,
    )
    .await
    .map_err(|e| e.to_string())?;

    let target_tool_result_ids =
        tool_calls.iter().map(tool_call_history_id).collect::<HashSet<_>>();
    if created_tool_result_count == 0 {
        let all_messages = conversation_db
            .message_repo()
            .map_err(|e| format!("获取消息仓库失败: {}", e))?
            .list_by_conversation_id(conversation_id)
            .map_err(|e| format!("获取对话消息列表失败: {}", e))?;
        let latest_branch = crate::api::ai::summary::get_latest_branch_messages(&all_messages);
        if has_followup_response_after_tool_results(&latest_branch, &target_tool_result_ids) {
            info!(
                conversation_id,
                message_id,
                "tool results already consumed by a later assistant response; skipping duplicate send"
            );
            return Ok(());
        }
    }

    // 使用会话级锁保证续写串行
    let continuation_lock = {
        let registry = continuation_lock_registry();
        let mut guard = registry.lock().await;
        guard.entry(conversation_id).or_insert_with(|| Arc::new(Mutex::new(()))).clone()
    };

    let _lock_guard = continuation_lock.lock().await;

    let anchor_message_id = newest_continuation_anchor_message_id(&tool_calls);

    // 触发续写 - 使用专门的批量续写实现
    let continuation_result = match run_batch_continuation_once(
        app_handle.clone(),
        window,
        conversation_id,
        assistant_id,
        tool_calls.len(),
        anchor_message_id,
    )
    .await
    {
        Ok(_) => {
            info!(
                message_id,
                tool_count = tool_calls.len(),
                "Batch tool results sent successfully"
            );
            Ok(())
        }
        Err(e) => {
            warn!(
                message_id,
                error = %e,
                "Failed to send batch tool results"
            );
            Err(format!("Anyhow错误: {}", e))
        }
    };

    continuation_result
}

/// 工具成功后的续写逻辑调度。
#[instrument(skip(app_handle,state,feature_config_state,window,result), fields(call_id=tool_call.id, conversation_id=tool_call.conversation_id, retry=?is_retry))]
async fn handle_tool_success_continuation(
    app_handle: &tauri::AppHandle,
    state: &tauri::State<'_, crate::AppState>,
    feature_config_state: &tauri::State<'_, crate::FeatureConfigState>,
    window: &tauri::Window,
    tool_call: &MCPToolCall,
    result: &str,
    is_retry: bool,
) -> Result<()> {
    let _ = is_retry;
    trigger_conversation_continuation(
        app_handle,
        state,
        feature_config_state,
        window,
        tool_call,
        result,
    )
    .await
}

/// 触发会话继续：把工具结果作为 tool_result 语义传递给 AI 继续生成。
#[instrument(skip(app_handle, _state, _feature_config_state, window, result), fields(call_id=tool_call.id, conversation_id=tool_call.conversation_id))]
async fn trigger_conversation_continuation(
    app_handle: &tauri::AppHandle,
    _state: &tauri::State<'_, crate::AppState>,
    _feature_config_state: &tauri::State<'_, crate::FeatureConfigState>,
    window: &tauri::Window,
    tool_call: &MCPToolCall,
    result: &str,
) -> Result<()> {
    info!("触发会话续写，conversation_id={}, call_id={}", tool_call.conversation_id, tool_call.id);
    let conversation_db = ConversationDatabase::new(app_handle).context("初始化对话数据库失败")?;

    // 获取对话详情
    let conversation = conversation_db
        .conversation_repo()
        .unwrap()
        .read(tool_call.conversation_id)
        .map_err(|e| anyhow!("获取对话信息失败: {}", e))?
        .ok_or_else(|| anyhow!("未找到对话"))?;

    let assistant_id = conversation.assistant_id.ok_or_else(|| anyhow!("对话未关联助手"))?;

    if is_acp_assistant(app_handle, assistant_id)? {
        info!(
            conversation_id = tool_call.conversation_id,
            call_id = tool_call.id,
            "ACP conversation owns tool-call continuation; skipping generic MCP continuation"
        );
        clear_conversation_focus(app_handle, tool_call.conversation_id).await;
        return Ok(());
    }

    if dispatch_multi_tool_round(app_handle, window, tool_call, false).await? {
        return Ok(());
    }
    handoff_mcp_focus_to_origin_message(app_handle, tool_call).await;

    // 使用数据库中保存的 llm_call_id（若存在），否则退回到兼容格式
    let tool_call_id =
        tool_call.llm_call_id.clone().unwrap_or_else(|| format!("mcp_tool_call_{}", tool_call.id));

    // 异步派发续写，避免同步栈递归导致栈溢出
    let app_handle_clone = app_handle.clone();
    let window_clone = window.clone();
    let conversation_id_str = tool_call.conversation_id.to_string();
    let continuation_call_id = tool_call.id;
    let continuation_conversation_id = tool_call.conversation_id;
    let continuation_result = result.to_string();
    let continuation_lock = {
        let registry = continuation_lock_registry();
        let mut guard = registry.lock().await;
        guard
            .entry(continuation_conversation_id)
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    };
    let source_message_id=tool_call.assistant_message_id.or(tool_call.message_id);
    // 续写会再次进入 ask_ai 和工具执行，放在大栈线程上，避免阻塞线程池默认 2MB 栈溢出。
    crate::utils::async_thread::spawn_async_thread("aipp-tool-continue", move || async move {
        {
            // 使用会话级锁保证续写串行，避免同一会话并发触发续写
            let _lock_guard = continuation_lock.lock().await;
            let feature_config_state = app_handle_clone.state::<crate::FeatureConfigState>();
            match tool_result_continue_ask_ai_impl(
                app_handle_clone.clone(),
                feature_config_state,
                window_clone.clone(),
                conversation_id_str,
                assistant_id,
                tool_call_id,
                continuation_result,
                source_message_id,
            )
            .await
            {
                Ok(_) => {
                    info!(
                        call_id = continuation_call_id,
                        conversation_id = continuation_conversation_id,
                        "triggered conversation continuation (serialized)"
                    );
                }
                Err(e) => {
                    warn!(
                        call_id = continuation_call_id,
                        conversation_id = continuation_conversation_id,
                        error = %e,
                        "failed to trigger conversation continuation (serialized)"
                    );
                }
            }

            if let Err(e) = drain_pending_batch_continuations(
                continuation_conversation_id,
                |anchor_message_id| {
                    run_batch_continuation_once(
                        app_handle_clone.clone(),
                        window_clone.clone(),
                        continuation_conversation_id,
                        assistant_id,
                        0,
                        anchor_message_id,
                    )
                },
            )
            .await
            {
                warn!(
                    conversation_id = continuation_conversation_id,
                    error = %e,
                    "failed to drain queued batch continuations after serialized continuation"
                );
            }
        }
    }).with_context(|| format!("启动工具续写线程失败：conversation={continuation_conversation_id}, call={continuation_call_id}"))?;
    Ok(())
}

/// 触发会话继续：把工具错误作为 tool_result 语义传递给 AI 继续生成。
/// 与 trigger_conversation_continuation 的区别在于消息格式表明这是错误继续。
#[instrument(skip(app_handle, _state, _feature_config_state, window, error_message), fields(call_id=tool_call.id, conversation_id=tool_call.conversation_id))]
async fn trigger_conversation_continuation_with_error(
    app_handle: &tauri::AppHandle,
    _state: &tauri::State<'_, crate::AppState>,
    _feature_config_state: &tauri::State<'_, crate::FeatureConfigState>,
    window: &tauri::Window,
    tool_call: &MCPToolCall,
    error_message: &str,
) -> Result<()> {
    info!("触发错误续写，conversation_id={}, call_id={}", tool_call.conversation_id, tool_call.id);
    let conversation_db = ConversationDatabase::new(app_handle).context("初始化对话数据库失败")?;

    // 获取对话详情
    let conversation = conversation_db
        .conversation_repo()
        .unwrap()
        .read(tool_call.conversation_id)
        .map_err(|e| anyhow!("获取对话信息失败: {}", e))?
        .ok_or_else(|| anyhow!("未找到对话"))?;

    let assistant_id = conversation.assistant_id.ok_or_else(|| anyhow!("对话未关联助手"))?;

    if is_acp_assistant(app_handle, assistant_id)? {
        info!(
            conversation_id = tool_call.conversation_id,
            call_id = tool_call.id,
            "ACP conversation owns tool-call error continuation; skipping generic MCP continuation"
        );
        clear_conversation_focus(app_handle, tool_call.conversation_id).await;
        return Ok(());
    }

    // 使用数据库中保存的 llm_call_id（若存在），否则退回到兼容格式
    let tool_call_id =
        tool_call.llm_call_id.clone().unwrap_or_else(|| format!("mcp_tool_call_{}", tool_call.id));

    if dispatch_multi_tool_round(app_handle, window, tool_call, true).await? {
        return Ok(());
    }
    handoff_mcp_focus_to_origin_message(app_handle, tool_call).await;

    // 格式化错误消息作为 tool_result，与成功结果的格式保持一致但标识为错误
    // 限制错误消息长度，避免请求过大导致 400 错误
    let error_preview = if error_message.chars().count() > 5000 {
        let truncated: String = error_message.chars().take(5000).collect();
        format!(
            "{}...\n[Error truncated, total length: {}]",
            truncated,
            error_message.chars().count()
        )
    } else {
        error_message.to_string()
    };

    let error_result = format!(
        "Tool execution failed:\n\nTool Call ID: {}\nTool: {}\nServer: {}\nParameters: {}\nError:\n{}",
        tool_call.id, tool_call.tool_name, tool_call.server_name, tool_call.parameters, error_preview
    );

    // 异步派发续写，避免同步栈递归导致栈溢出
    let app_handle_clone = app_handle.clone();
    let window_clone = window.clone();
    let conversation_id_str = tool_call.conversation_id.to_string();
    let continuation_call_id = tool_call.id;
    let continuation_conversation_id = tool_call.conversation_id;
    let continuation_lock = {
        let registry = continuation_lock_registry();
        let mut guard = registry.lock().await;
        guard
            .entry(continuation_conversation_id)
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    };
    let source_message_id=tool_call.assistant_message_id.or(tool_call.message_id);
    // 续写会再次进入 ask_ai 和工具执行，放在大栈线程上，避免阻塞线程池默认 2MB 栈溢出。
    crate::utils::async_thread::spawn_async_thread("aipp-tool-continue-error", move || async move {
        {
            // 使用会话级锁保证续写串行，避免同一会话并发触发续写
            let _lock_guard = continuation_lock.lock().await;
            let feature_config_state = app_handle_clone.state::<crate::FeatureConfigState>();
            match tool_result_continue_ask_ai_impl(
                app_handle_clone.clone(),
                feature_config_state,
                window_clone.clone(),
                conversation_id_str,
                assistant_id,
                tool_call_id,
                error_result,
                source_message_id,
            )
            .await
            {
                Ok(_) => {
                    info!(
                        call_id = continuation_call_id,
                        conversation_id = continuation_conversation_id,
                        "triggered conversation continuation with error (serialized)"
                    );
                }
                Err(e) => {
                    warn!(
                        call_id = continuation_call_id,
                        conversation_id = continuation_conversation_id,
                        error = %e,
                        "failed to trigger conversation continuation with error (serialized)"
                    );
                }
            }

            if let Err(e) = drain_pending_batch_continuations(
                continuation_conversation_id,
                |anchor_message_id| {
                    run_batch_continuation_once(
                        app_handle_clone.clone(),
                        window_clone.clone(),
                        continuation_conversation_id,
                        assistant_id,
                        0,
                        anchor_message_id,
                    )
                },
            )
            .await
            {
                warn!(
                    conversation_id = continuation_conversation_id,
                    error = %e,
                    "failed to drain queued batch continuations after serialized error continuation"
                );
            }
        }
    }).with_context(|| format!("启动工具错误续写线程失败：conversation={continuation_conversation_id}, call={continuation_call_id}"))?;
    Ok(())
}

async fn run_batch_continuation_once(
    app_handle: tauri::AppHandle,
    window: tauri::Window,
    conversation_id: i64,
    assistant_id: i64,
    tool_count: usize,
    anchor_message_id: Option<i64>,
) -> Result<()> {
    let feature_config_state = app_handle.state::<crate::FeatureConfigState>();

    if is_acp_assistant(&app_handle, assistant_id)? {
        info!(
            conversation_id,
            tool_count,
            "ACP conversation owns batch tool-call continuation; skipping generic MCP continuation"
        );
        clear_conversation_focus(&app_handle, conversation_id).await;
        return Ok(());
    }

    // Recheck under the conversation lock: another completion may already have continued this round.
    if let Some(message_id) = anchor_message_id {
        let db = MCPDatabase::new(&app_handle)?;
        let calls = db.get_mcp_tool_calls_by_message(message_id)?;
        if !calls.is_empty() {
            if !tool_round_ready(&calls, true) {
                return Ok(());
            }
            let conversation_db = ConversationDatabase::new(&app_handle)?;
            let messages = conversation_db.message_repo()?.list_by_conversation_id(conversation_id)?;
            let branch = crate::api::ai::summary::get_latest_branch_messages(&messages);
            let result_ids = calls.iter().map(tool_call_history_id).collect();
            if has_followup_response_after_tool_results(&branch, &result_ids) {
                return Ok(());
            }
        }
    }

    mark_continuation_running_on_message(&app_handle, conversation_id, anchor_message_id).await;
    match batch_tool_result_continue_ask_ai_impl(
        app_handle.clone(),
        feature_config_state,
        window,
        conversation_id,
        assistant_id,
        anchor_message_id,
        None,
    )
    .await
    {
        Ok(_) => {
            info!(conversation_id, tool_count, "Batch tool continuation succeeded");
            Ok(())
        }
        Err(e) => {
            warn!(conversation_id, error = %e, "Batch tool continuation failed");
            if let Some(activity_manager) = app_handle.try_state::<ConversationActivityManager>() {
                activity_manager.clear_focus(&app_handle, conversation_id).await;
            }
            Err(anyhow!(e.to_string()))
        }
    }
}

/// 批量续写：将多个工具执行结果一次性传递给 AI
/// 默认仅在全部成功时续写；可通过配置允许包含失败结果继续
///
/// 修复：为每个工具调用创建独立的 tool_result 消息，使用正确的格式
#[instrument(skip(app_handle, _state, feature_config_state, window), fields(conversation_id, tool_call_count = tool_call_ids.len()))]
pub async fn trigger_conversation_continuation_batch(
    app_handle: &tauri::AppHandle,
    _state: tauri::State<'_, crate::AppState>,
    feature_config_state: tauri::State<'_, crate::FeatureConfigState>,
    window: tauri::Window,
    conversation_id: i64,
    tool_call_ids: Vec<i64>,
) -> Result<()> {
    continue_tool_round(app_handle, feature_config_state, window, conversation_id, tool_call_ids, false).await
}

async fn continue_tool_round(
    app_handle: &tauri::AppHandle,
    feature_config_state: tauri::State<'_, crate::FeatureConfigState>,
    window: tauri::Window,
    conversation_id: i64,
    tool_call_ids: Vec<i64>,
    allow_error: bool,
) -> Result<()> {
    use crate::db::conversation_db::Repository;

    if tool_call_ids.is_empty() {
        debug!("No tool calls to continue, skipping batch continuation");
        return Ok(());
    }

    let continue_on_error = {
        let config_map = feature_config_state.config_feature_map.lock().await;
        allow_error || get_continue_on_tool_error_from_config(&config_map)
    };

    info!(
        conversation_id,
        tool_call_count = tool_call_ids.len(),
        "Starting batch tool continuation"
    );

    let db = MCPDatabase::new(app_handle).context("初始化 MCP 数据库失败")?;

    // 获取所有工具调用结果，并按 tool_call_id 升序排序
    let mut tool_calls = Vec::new();
    for call_id in &tool_call_ids {
        match db.get_mcp_tool_call(*call_id) {
            Ok(tc) => tool_calls.push(tc),
            Err(e) => {
                warn!(
                    call_id,
                    error = %e,
                    "Failed to get tool call for batch continuation"
                );
                return Err(anyhow!("获取工具调用信息失败: {}", e));
            }
        }
    }

    expand_tool_call_round(&db, &mut tool_calls)?;

    if tool_calls.iter().any(|call| {
        call.error.as_deref() == Some(crate::db::mcp_db::UNSTARTED_TOOL_CALL_SKIP_REASON)
    }) {
        info!(conversation_id, "Skipping continuation for a tool round superseded by a user message");
        return Ok(());
    }

    // 检查是否所有工具都执行成功（有任何失败则默认不续写）
    let all_success = tool_calls.iter().all(|tc| tc.status == "success");
    debug!(
        all_success,
        tool_statuses = ?tool_calls.iter().map(|tc| (&tc.id, &tc.status)).collect::<Vec<_>>(),
        "checking tool call statuses for batch continuation"
    );
    if !tool_round_ready(&tool_calls, continue_on_error) {
        let failed_calls: Vec<_> = tool_calls
            .iter()
            .filter(|tc| tc.status != "success")
            .map(|tc| (tc.id, &tc.server_name, &tc.tool_name, &tc.status))
            .collect();
        warn!(?failed_calls, "Not all tools succeeded, skipping batch continuation");
        return Ok(());
    }

    // 获取对话和助手信息
    let conversation_db = ConversationDatabase::new(app_handle).context("初始化对话数据库失败")?;
    let conversation = conversation_db
        .conversation_repo()
        .unwrap()
        .read(conversation_id)
        .map_err(|e| anyhow!("获取对话信息失败: {}", e))?
        .ok_or_else(|| anyhow!("未找到对话"))?;

    let assistant_id = conversation.assistant_id.ok_or_else(|| anyhow!("对话未关联助手"))?;

    // 获取助手信息以获取模型详情
    let assistant_detail =
        crate::api::assistant_api::get_assistant(app_handle.clone(), assistant_id)
            .map_err(|e| anyhow!("获取助手信息失败: {}", e))?;
    if assistant_detail.model.is_empty() {
        return Err(anyhow!("助手未配置模型"));
    }
    let model_id = assistant_detail.model[0].id;
    let model_code = assistant_detail.model[0].model_code.clone();

    let created_tool_result_count = ensure_tool_result_messages(
        app_handle,
        &window,
        &conversation_db,
        conversation_id,
        model_id,
        &model_code,
        &tool_calls,
    )
    .await?;
    let target_tool_result_ids =
        tool_calls.iter().map(tool_call_history_id).collect::<HashSet<_>>();
    if created_tool_result_count == 0 {
        let all_messages = conversation_db
            .message_repo()
            .context("failed to get message_repo")?
            .list_by_conversation_id(conversation_id)
            .map_err(|e| anyhow!("获取对话消息列表失败: {}", e))?;
        let latest_branch = crate::api::ai::summary::get_latest_branch_messages(&all_messages);
        if has_followup_response_after_tool_results(&latest_branch, &target_tool_result_ids) {
            info!(
                conversation_id,
                "tool results already consumed by a later assistant response; skipping duplicate batch continuation"
            );
            return Ok(());
        }
    }

    // 使用会话级锁保证续写串行
    let continuation_lock = {
        let registry = continuation_lock_registry();
        let mut guard = registry.lock().await;
        guard.entry(conversation_id).or_insert_with(|| Arc::new(Mutex::new(()))).clone()
    };

    // 避免在同一会话续写过程中递归等待锁导致阻塞：
    // 若锁空闲，当前请求负责执行并顺带清空排队请求；
    // 若锁已占用，仅登记“有待处理续写”，由持锁方释放前继续处理。
    let initial_tool_count = tool_calls.len();
    let initial_anchor_message_id = newest_continuation_anchor_message_id(&tool_calls);
    let disposition = run_or_queue_batch_continuation(
        continuation_lock,
        conversation_id,
        initial_anchor_message_id,
        {
            let mut is_first_run = true;
            move |anchor_message_id| {
                let current_tool_count = if is_first_run {
                    is_first_run = false;
                    initial_tool_count
                } else {
                    0
                };
                run_batch_continuation_once(
                    app_handle.clone(),
                    window.clone(),
                    conversation_id,
                    assistant_id,
                    current_tool_count,
                    anchor_message_id,
                )
            }
        },
    )
    .await?;

    if disposition == BatchContinuationDisposition::Queued {
        info!(
            conversation_id,
            tool_count = initial_tool_count,
            "Continuation lock busy, queued pending batch continuation"
        );
    }

    Ok(())
}

/// 统一的工具执行函数，根据传输类型选择相应的执行策略（公开供子任务复用）
/// 根据服务器配置的传输类型选择执行方式。
/// cancel_token 用于支持取消操作，当收到取消信号时立即终止执行。
#[instrument(skip(app_handle,feature_config_state,server,parameters,cancel_token), fields(server_id=server.id, transport=%server.transport_type, tool_name=%tool_name))]
pub async fn execute_tool_by_transport(
    app_handle: &tauri::AppHandle,
    feature_config_state: &tauri::State<'_, crate::FeatureConfigState>,
    server: &MCPServer,
    tool_name: &str,
    parameters: &str,
    conversation_id: Option<i64>,
    cancel_token: Option<CancellationToken>,
) -> std::result::Result<String, String> {
    crate::mcp::apps::access::validate_execution(app_handle, server, tool_name, conversation_id)?;
    // Recheck at the tool boundary, not only when a model turn starts.
    if let Some(id) = conversation_id {
        let db = crate::db::conversation_db::ConversationDatabase::new(app_handle).map_err(|e| e.to_string())?;
        let conn = db.get_connection().map_err(|e| e.to_string())?;
        crate::db::butler_control::ensure_turn(&conn, id).map_err(|e| e.to_string())?;
    }
    // 如果没有提供 cancel_token，创建一个永远不会取消的令牌
    if cfg!(mobile) {
        if let Some(issue) = crate::api::mobile_capability::tool_issue(
            &server.transport_type, server.command.as_deref(), Some(tool_name),
        ) {
            return Err(issue.error("tool_dispatch", &format!("server_id={}; tool={}; conversation_id={:?}", server.id, tool_name, conversation_id)));
        }
    }
    let cancel_token = cancel_token.unwrap_or_else(CancellationToken::new);

    // Vault placeholders (`<vault:key>`): ask the user, substitute into a copy of the arguments, and
    // clean whatever the tool returns. This is the only place they are resolved.
    let prepared = tokio::select! {
        prepared = crate::vault::placeholder::prepare(app_handle, conversation_id, server, tool_name, parameters) => prepared?,
        _ = cancel_token.cancelled() => return Err("工具调用已取消".to_string()),
    };
    let parameters = prepared.parameters(parameters);
    let outcome = prepared.run(async { match server.transport_type.as_str() {
        // If stdio but command is aipp:*, route to builtin executor
        "stdio" => {
            if let Some(cmd) = &server.command {
                if crate::mcp::builtin_mcp::is_builtin_mcp_call(cmd) {
                    execute_builtin_tool(
                        app_handle,
                        server,
                        tool_name,
                        parameters,
                        conversation_id,
                        Some(cancel_token.clone()),
                    )
                    .await
                    .map_err(|e| e.to_string())
                } else {
                    execute_stdio_tool(
                        app_handle,
                        server,
                        tool_name,
                        parameters,
                        Some(cancel_token.clone()),
                        conversation_id,
                    )
                    .await
                    .map_err(|e| e.to_string())
                }
            } else {
                execute_stdio_tool(
                    app_handle,
                    server,
                    tool_name,
                    parameters,
                    Some(cancel_token.clone()),
                    conversation_id,
                )
                .await
                .map_err(|e| e.to_string())
            }
        }
        "sse" => execute_sse_tool(
            app_handle,
            feature_config_state,
            server,
            tool_name,
            parameters,
            Some(cancel_token.clone()),
        )
        .await
        .map_err(|e| e.to_string()),
        "managed_cli" => tokio::select! {
            result = super::apps::managed_cli::execute(app_handle, server, tool_name, parameters, conversation_id) => result,
            _ = cancel_token.cancelled() => Err("CLI 工具调用已取消".into()),
        },
        "http_api" => tokio::select! {
            result = crate::mcp::apps::declarative::execute(app_handle, server, tool_name, parameters, conversation_id) => result,
            _ = cancel_token.cancelled() => Err("HTTP 工具调用已取消".into()),
        },
        "http" => execute_http_tool(
            app_handle,
            feature_config_state,
            server,
            tool_name,
            parameters,
            conversation_id,
            Some(cancel_token.clone()),
        )
        .await
        .map_err(|e| e.to_string()),
        // Legacy builtin type is no longer used, but keep for backward compatibility
        "builtin" => execute_builtin_tool(
            app_handle,
            server,
            tool_name,
            parameters,
            conversation_id,
            Some(cancel_token.clone()),
        )
        .await
        .map_err(|e| e.to_string()),
        _ => {
            let error_msg = format!("不支持的传输类型: {}", server.transport_type);
            Err(error_msg)
        }
    } }).await;
    prepared.finish(app_handle, outcome.as_ref().err().map(String::as_str));
    outcome.map(|result| prepared.clean_result(result)).map_err(|error| prepared.clean(error))
}
/// 通过 stdio 传输执行工具（外部进程）。
/// cancel_token 用于支持取消操作，当收到取消信号时立即终止执行。
#[instrument(skip(_app_handle,server,parameters,cancel_token), fields(server_id=server.id, tool_name=%tool_name))]
async fn execute_stdio_tool(
    _app_handle: &tauri::AppHandle,
    server: &MCPServer,
    tool_name: &str,
    parameters: &str,
    cancel_token: Option<CancellationToken>,
    conversation_id: Option<i64>,
) -> Result<String> {
    // 外部 stdio 在移动端不可执行。aipp:* 已在 execute_tool_by_transport 分流到 builtin，不会进入此函数。
    if cfg!(mobile) {
        return Err(anyhow!(crate::api::system_api::mobile_unsupported_error(
            "外部 stdio MCP",
        )));
    }

    let cancel_token = cancel_token.unwrap_or_else(CancellationToken::new);
    let command = server.command.as_ref().ok_or_else(|| anyhow!("未为 stdio 传输指定命令"))?;
    let parts = split_command_line(command);
    if parts.is_empty() {
        bail!("命令为空");
    }

    let timeout_ms = server.timeout.map(|v| v as u64).unwrap_or(DEFAULT_TIMEOUT_MS);
    let start = std::time::Instant::now();

    let (env, env_secrets) = crate::vault::config_ref::stdio_env(_app_handle, server).await.map_err(anyhow::Error::msg)?;
    // Vault values handed to the process must not come back to the model through its output.
    let redactor = crate::vault::executor::redactor_for(env_secrets.clone())
        .merged(crate::vault::placeholder::current_redactor().as_deref());

    // 定义实际的执行逻辑
    let execution = async {
        let (transport, diagnostics) = crate::mcp::apps::bundles::runtime::spawn(_app_handle, server, Command::new(&parts[0]).configure(|cmd| {
                    if parts.len() > 1 {
                        cmd.args(&parts[1..]);
                    }
                    for (key, value) in &env {
                        cmd.env(key, value);
                    }
                }), env_secrets).await.map_err(anyhow::Error::msg)?;
        let client = crate::mcp::apps::bundles::client::PluginClient { app:_app_handle.clone(),conversation_id,server_id:server.id }.serve(transport).await.map_err(|e| anyhow!(diagnostics.error("初始化 MCP",e)))?;

        let args = parse_tool_arguments(parameters).context("解析工具参数失败")?;
        let request_param = build_call_tool_request(tool_name, args);
        crate::mcp::apps::access::validate_execution(_app_handle,server,tool_name,conversation_id).map_err(anyhow::Error::msg)?;
        let response = client.call_tool(request_param).await.map_err(|e| anyhow!(diagnostics.error("调用工具", e)))?;
        debug!(is_error=?response.is_error, parts=?response.content.len(), "received stdio tool response");
        client.cancel().await.map_err(|e| anyhow!(diagnostics.error("关闭客户端连接", e)))?;
        // 不再包裹错误上下文，直接返回底层错误以保留真实原因（例如服务器返回的错误信息）
        // Plugin credentials are resolved by spawn, so its redactor is the complete secret set.
        serialize_tool_response_with_redactor(&response, diagnostics.redactor())
    };

    // 使用 select! 同时监听取消信号和超时
    let result: Result<String, anyhow::Error> = tokio::select! {
        _ = cancel_token.cancelled() => {
            Err(anyhow!("Cancelled by user"))
        }
        result = tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), execution) => {
            match result {
                Ok(Ok(r)) => Ok(r),
                Ok(Err(e)) => Err(anyhow!("工具执行失败: {}", e)),
                Err(_) => Err(anyhow!("工具执行超时")),
            }
        }
    };

    match result {
        Ok(r) => {
            info!(elapsed_ms=?start.elapsed().as_millis(), "stdio tool executed successfully");
            Ok(redactor.clean_tool_output(&r))
        }
        Err(e) => {
            let e = anyhow!(redactor.clean(&e.to_string()));
            error!(elapsed_ms=?start.elapsed().as_millis(), error=%e, "stdio tool execution failed");
            Err(e)
        }
    }
}

/// 通过 SSE 传输执行工具（rmcp >= 0.16 已移除，保留显式错误）。
#[instrument(skip_all)]
async fn execute_sse_tool(
    _app_handle: &tauri::AppHandle,
    _feature_config_state: &tauri::State<'_, crate::FeatureConfigState>,
    _server: &MCPServer,
    _tool_name: &str,
    _parameters: &str,
    _cancel_token: Option<CancellationToken>,
) -> Result<String> {
    Err(anyhow!("SSE transport 已在当前 rmcp 版本移除，请改用 HTTP transport"))
}

/// Extract protocol semantics before scrubbing only the model-visible payload.
fn builtin_response_payload(raw: &str, redactor: &crate::mcp::http_transport::ResponseRedactor) -> Result<(bool, serde_json::Value)> {
    let mut envelope: serde_json::Value = serde_json::from_str(raw).context("解析内置工具结果失败")?;
    // Read protocol fields before redaction: a credential may itself be "content" or "is_error".
    let is_error = envelope.get("is_error").or_else(|| envelope.get("isError"))
        .and_then(|value| value.as_bool()).unwrap_or(false);
    let mut content = envelope.get_mut("content").map(std::mem::take).unwrap_or(serde_json::Value::Null);
    redactor.clean_tool_content(&mut content).context("清理内置工具结果失败")?;
    Ok((is_error, content))
}

fn builtin_error_message(tool_name: &str, content: &serde_json::Value) -> String {
    // 加载卡片已有“错误原因”标签，只展示经过脱敏的错误正文。
    if matches!(tool_name, "load_mcp_server" | "load_mcp_tool") {
        if let Some([item]) = content.as_array().map(Vec::as_slice) {
            if item["type"] == "text" {
                if let Some(text) = item["text"].as_str().filter(|s| !s.trim().is_empty()) {
                    return text.to_owned();
                }
            }
        }
    }
    format!("工具执行错误: {content}")
}

/// 执行内置（aipp:*）工具：不经网络，直接在本地实现。
/// cancel_token 用于支持取消操作，当收到取消信号时立即终止执行。
#[instrument(skip(app_handle,server,parameters,cancel_token), fields(server_id=server.id, tool_name=%tool_name))]
async fn execute_builtin_tool(
    app_handle: &tauri::AppHandle,
    server: &MCPServer,
    tool_name: &str,
    parameters: &str,
    conversation_id: Option<i64>,
    cancel_token: Option<CancellationToken>,
) -> Result<String> {
    let cancel_token = cancel_token.unwrap_or_else(CancellationToken::new);
    let command = server.command.clone().unwrap_or_default();
    // 获取超时配置，使用服务器配置的超时或默认值
    let timeout_ms = server.timeout.map(|v| v as u64).unwrap_or_else(|| {
        if command == "aipp:search" {
            crate::mcp::builtin_mcp::search::recovery::SEARCH_TIMEOUT_MS as u64
        } else { DEFAULT_TIMEOUT_MS }
    });
    // 部分内置工具有自己的等待/超时语义，不应被 MCP server 的外层超时抢先截断。
    let skip_outer_timeout = (command == "aipp:ui_interaction"
        && matches!(tool_name, "ask_user_question" | "preview_code" | "present_choices"))
        || (command == "aipp:operation" && tool_name == "execute_bash")
        // Office 修改有自己的认领 / 执行超时（首次使用可能要下载 Office 组件）。
        || (command == crate::mcp::builtin_mcp::office::COMMAND && crate::mcp::builtin_mcp::office::is_tool(tool_name))
        // 填写卡片等用户输入（自带 10 分钟超时）；HTTP 请求自带请求超时（30–120 秒）。
        || (command == crate::vault::tool::COMMAND
            && matches!(tool_name, crate::vault::tool::INPUT_TOOL | crate::vault::tool::REQUEST_TOOL));
    let start = std::time::Instant::now();

    // 验证是否为内置工具调用
    if !is_builtin_mcp_call(&command) {
        error!(command=%command, "invalid builtin tool command");
        bail!("Unknown builtin tool: {} for command: {}", tool_name, command);
    }
    debug!(
        server_id = server.id,
        command = %command,
        tool_name = %tool_name,
        timeout_ms,
        skip_outer_timeout,
        "Executing builtin MCP tool"
    );

    // 定义实际的执行逻辑
    let execution = async {
        execute_aipp_builtin_tool(
            app_handle.clone(),
            command.clone(),
            tool_name.to_string(),
            normalize_parameters_json(parameters),
            conversation_id,
            Some(server.id),
        )
        .await
    };

    // 使用 select! 同时监听取消信号；需要自管等待/超时的工具不套外层超时。
    let raw: String = if skip_outer_timeout {
        tokio::select! {
            _ = cancel_token.cancelled() => {
                return Err(anyhow!("Cancelled by user"));
            }
            result = execution => {
                match result {
                    Ok(r) => r,
                    Err(e) => return Err(anyhow!("工具执行失败: {}", e)),
                }
            }
        }
    } else if command == "aipp:search" {
        tokio::select! {
            _ = cancel_token.cancelled() => return Err(anyhow!("Cancelled by user (server_id={}, tool={})", server.id, tool_name)),
            result = crate::mcp::builtin_mcp::search::verification_budget::with_search_budget(std::time::Duration::from_millis(timeout_ms), execution) => {
                match result {
                    Ok(Ok(value)) => value,
                    Ok(Err(error)) => return Err(anyhow!("工具执行失败: {}", error)),
                    Err(error) => return Err(anyhow!("{} (server_id={}, tool={}, conversation_id={:?})", error, server.id, tool_name, conversation_id)),
                }
            }
        }
    } else {
        tokio::select! {
            _ = cancel_token.cancelled() => {
                return Err(anyhow!("Cancelled by user"));
            }
            result = tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), execution) => {
                match result {
                    Ok(Ok(r)) => r,
                    Ok(Err(e)) => return Err(anyhow!("工具执行失败: {}", e)),
                    Err(_) => {
                        error!(
                            server_id = server.id,
                            command = %command,
                            tool_name = %tool_name,
                            timeout_ms,
                            elapsed_ms = start.elapsed().as_millis() as u64,
                            "Builtin tool execution timed out"
                        );
                        let detail = if command == "aipp:search" {
                            "内置搜索链路包含 Chromium 导航与结果等待，请结合 search 日志中的 stage 字段定位具体超时步骤。"
                        } else {
                            "请结合日志排查具体超时步骤。"
                        };
                        return Err(anyhow!("工具执行超时（{}ms）。{}", timeout_ms, detail));
                    },
                }
            }
        }
    };

    // raw 是序列化后的 ToolResult，提取其中的 content 字段以与其他传输保持一致
    let redactor = crate::vault::placeholder::current_redactor().unwrap_or_default();
    let (is_error, content) = builtin_response_payload(&raw, &redactor)?;
    if is_error {
        error!(tool_name=%tool_name, "builtin tool returned error flag");
        bail!("{}", builtin_error_message(tool_name, &content));
    }
    info!(
        server_id = server.id,
        command = %command,
        tool_name = %tool_name,
        elapsed_ms = start.elapsed().as_millis() as u64,
        "Builtin MCP tool executed successfully"
    );
    Ok(serde_json::to_string(&content).context("序列化结果失败")?)
}

/// 通过 HTTP (streamable) 传输执行工具。
/// cancel_token 用于支持取消操作，当收到取消信号时立即终止执行。
#[instrument(skip(app_handle,_feature_config_state,server,parameters,cancel_token), fields(server_id=server.id, tool_name=%tool_name))]
async fn execute_http_tool(
    app_handle: &tauri::AppHandle,
    _feature_config_state: &tauri::State<'_, crate::FeatureConfigState>,
    server: &MCPServer,
    tool_name: &str,
    parameters: &str,
    conversation_id: Option<i64>,
    cancel_token: Option<CancellationToken>,
) -> Result<String> {
    let cancel_token = cancel_token.unwrap_or_else(CancellationToken::new);

    let (transport, redactor, auth) = {
        let client_builder = crate::mcp::http_transport::configured_http_builder(app_handle, server).await.map_err(anyhow::Error::msg)?;
        let resolving = crate::mcp::http_transport::create_authenticated_http_transport(app_handle, server, client_builder);
        let resolved = tokio::select! {
            _ = cancel_token.cancelled() => return Err(anyhow!("Cancelled by user while preparing HTTP credentials")),
            result = tokio::time::timeout(std::time::Duration::from_millis(server.timeout.unwrap_or(30000).max(1) as u64), resolving) => result.map_err(|_| anyhow!("Timeout while preparing HTTP credentials"))?,
        };
        // Credential-stage auth failures are recorded inside create_authenticated_http_transport.
        resolved.map_err(|error| anyhow!(error))?
    };
    // Include per-call placeholder values before any response/error is serialized or logged.
    let redactor = redactor.merged(crate::vault::placeholder::current_redactor().as_deref());
    let client_info = crate::mcp::util::client_config(Some("AIPP MCP HTTP Client"));

    let start = std::time::Instant::now();
    let timeout_ms = server.timeout.map(|v| v as u64).unwrap_or(DEFAULT_TIMEOUT_MS);

    // 定义实际的执行逻辑
    let response_redactor = redactor.clone();
    let execution = async move {
        let client =
            client_info.serve(transport).await.context("Failed to initialize HTTP client")?;
        let args = parse_tool_arguments(parameters).context("解析工具参数失败")?;
        let request_param = build_call_tool_request(tool_name, args);

        crate::mcp::apps::access::validate_execution(app_handle, server, tool_name, conversation_id).map_err(anyhow::Error::msg)?;
        let response = client.call_tool(request_param).await.context("Tool call failed")?;
        debug!(is_error=?response.is_error, parts=?response.content.len(), "received http tool response");

        // Cancel the client connection
        client.cancel().await.context("Failed to cancel client")?;

        serialize_tool_response_with_redactor(&response, &response_redactor)
    };

    // 使用 select! 同时监听取消信号和超时
    let result: Result<String, anyhow::Error> = tokio::select! {
        _ = cancel_token.cancelled() => {
            Err(anyhow!("Cancelled by user"))
        }
        result = tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), execution) => {
            match result {
                Ok(Ok(r)) => Ok(r),
                Ok(Err(e)) => Err(anyhow!("Tool execution failed: {e:#}")),
                Err(_) => Err(anyhow!("Timeout while executing tool")),
            }
        }
    };

    match result {
        Ok(result) => {
            info!(elapsed_ms=?start.elapsed().as_millis(), "http tool executed successfully");
            Ok(redactor.clean_tool_output(&result))
        }
        Err(e) => {
            // Only a transport-level 401 marks the connection; tool output mentioning "401" does not.
            let e = anyhow!(crate::mcp::http_transport::explain_failure(app_handle, server, &auth, redactor.clean(&format!("{e:#}"))));
            error!(elapsed_ms=?start.elapsed().as_millis(), error=%e, "http tool execution failed");
            Err(e)
        }
    }
}
