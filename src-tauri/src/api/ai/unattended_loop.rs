//! 无头（headless）无人值守 Agentic Loop：供定时任务与管家主动整理共用。
//!
//! 每轮支持 Native / NonNative 工具调用，工具调用记录完整落库（`message` + `mcp_tool_call`），
//! 每个工具调用前必须通过调用方提供的 `UnattendedToolGate` 准入，绝不挂起等待人工审批。
use super::reply_protocol::{redact_response, ReplyCheck, ReplyFailure, ReplyMode};
use chrono::Utc;
use genai::chat::{ChatOptions, ChatResponse, ToolCall};
use std::fmt;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info};
use uuid::Uuid;

use crate::acp_mcp_bridge::dynamic;
use crate::api::ai::conversation::{build_chat_request_from_messages, ToolCallStrategy, ToolConfig};
use crate::api::ai_api::{scoped_tool_config, resolve_tool_name, ToolNameMapping};
use crate::db::conversation_db::{ConversationDatabase, MessageAttachment, Repository as ConversationRepository};
use crate::db::mcp_db::{MCPDatabase, MCPToolCall};
use crate::mcp::assistant_access::Restrictions;
use crate::mcp::tool_result::{context_overflow, ResultWindow};
use crate::mcp::MCPInfoForAssistant;
use crate::scheduler::gate::Admission;

#[derive(Debug, Clone)]
pub(crate) enum AgenticLoopStatus {
    Completed { message_id: i64 },
    Cancelled,
    MaxRoundsReached,
    LoopStuck(String),
    Timeout,
    Error(String),
}

impl fmt::Display for AgenticLoopStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AgenticLoopStatus::Completed { .. } => write!(f, "completed"),
            AgenticLoopStatus::Cancelled => write!(f, "cancelled"),
            AgenticLoopStatus::MaxRoundsReached => write!(f, "max_rounds_reached"),
            AgenticLoopStatus::LoopStuck(reason) => write!(f, "loop_stuck: {}", reason),
            AgenticLoopStatus::Timeout => write!(f, "timeout"),
            AgenticLoopStatus::Error(e) => write!(f, "error: {}", e),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct AgenticLoopResult {
    pub(crate) final_text: String,
    pub(crate) rounds: usize,
    pub(crate) tool_calls_total: usize,
    pub(crate) tool_calls_success: usize,
    pub(crate) tool_calls_failed: usize,
    pub(crate) status: AgenticLoopStatus,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct LoopLimits {
    pub(crate) max_rounds: usize,
    pub(crate) per_tool_timeout_secs: u64,
    pub(crate) total_timeout_secs: u64,
    pub(crate) retry_delays_secs: &'static [u64],
}

#[async_trait::async_trait]
pub(crate) trait UnattendedToolGate: Send + Sync {
    async fn admit(&self, call_db_id: i64, progress: &str) -> Admission;
}

pub(crate) trait UnattendedLoopObserver: Send + Sync {
    fn on_log(&self, _kind: &str, _content: String) {}
    fn on_response(&self, _response: &ChatResponse) {}
    fn on_tool_success(&self, _tool: &str, _result: &str) {}
}

pub(crate) struct UnattendedLoopContext<'a> {
    pub(crate) result_reader: bool,
    pub(crate) app_handle: &'a tauri::AppHandle,
    pub(crate) client: &'a crate::api::genai_client::Client,
    pub(crate) model_name: &'a str,
    pub(crate) chat_options: &'a ChatOptions,
    pub(crate) conversation_id: i64,
    pub(crate) conversation_db: &'a ConversationDatabase,
    pub(crate) tool_name_mapping: &'a ToolNameMapping,
    pub(crate) tool_config: Option<ToolConfig>,
    pub(crate) tool_call_strategy: ToolCallStrategy,
    pub(crate) provider_id: i64,
    pub(crate) llm_model_id: i64,
    pub(crate) llm_model_code: String,
    pub(crate) run_label: &'a str,
    pub(crate) limits: LoopLimits,
    pub(crate) cancel_token: CancellationToken,
    pub(crate) gate: &'a dyn UnattendedToolGate,
    pub(crate) observer: &'a dyn UnattendedLoopObserver,
}

/// 将 LLM ToolCall 的 arguments 归一化为 JSON 对象字符串
pub(crate) fn normalize_tool_arguments(arguments: &serde_json::Value) -> String {
    if arguments.is_object() {
        arguments.to_string()
    } else {
        "{}".to_string()
    }
}

/// 从 prompt 模式的 `<mcp_tool_call>` 标签中提取工具调用。
pub(crate) fn extract_prompt_tool_calls(content: &str) -> (Vec<ToolCall>, String) {
    let mcp_regex = regex::Regex::new(
        r"<mcp_tool_call>\s*<server_name>([^<]*)</server_name>\s*<tool_name>([^<]*)</tool_name>\s*<parameters>([\s\S]*?)</parameters>\s*</mcp_tool_call>",
    )
    .expect("valid mcp tool call regex");

    let mut tool_calls = Vec::new();
    for cap in mcp_regex.captures_iter(content) {
        let Some(server_name) = cap.get(1).map(|m| m.as_str().trim()).filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(tool_name) = cap.get(2).map(|m| m.as_str().trim()).filter(|s| !s.is_empty())
        else {
            continue;
        };
        let parameters_raw = cap.get(3).map(|m| m.as_str().trim()).unwrap_or_default();
        let Ok(fn_arguments @ serde_json::Value::Object(_)) = serde_json::from_str(parameters_raw) else {
            return (Vec::new(), content.to_string());
        };

        tool_calls.push(ToolCall {
            call_id: Uuid::new_v4().to_string(),
            fn_name: crate::api::ai_api::build_tool_name(server_name, tool_name),
            fn_arguments,
            thought_signatures: None,
        });
    }

    if tool_calls.is_empty() {
        (tool_calls, content.to_string())
    } else {
        let sanitized_content = mcp_regex.replace_all(content, "").to_string();
        (tool_calls, sanitized_content)
    }
}

pub(crate) fn build_tool_config_for_mcp(mcp_info: &MCPInfoForAssistant, enable_tools: bool) -> Option<ToolConfig> {
    use crate::mcp::builtin_mcp::templates::is_dynamic_loading_fixed_tool;
    if mcp_info.enabled_servers.is_empty() {
        return None;
    }
    let servers_for_injection = if mcp_info.dynamic_loading_enabled {
        mcp_info
            .enabled_servers
            .iter()
            .filter_map(|server| {
                let tools: Vec<_> = server
                    .tools
                    .iter()
                    .filter(|tool| is_dynamic_loading_fixed_tool(server.command.as_deref(), &tool.name, true))
                    .cloned()
                    .collect();
                (!tools.is_empty()).then(|| {
                    let mut server = server.clone();
                    server.tools = tools;
                    server
                })
            })
            .collect()
    } else {
        mcp_info.enabled_servers.clone()
    };
    Some(scoped_tool_config(&servers_for_injection, enable_tools))
}

/// 模型历史保留外层调用。审核记录、运行日志和执行使用校验后的目标。
struct ToolInvocation {
    server_name: String,
    tool_name: String,
    parameters: String,
}

impl ToolInvocation {
    fn from_call(call: &ToolCall, mapping: &ToolNameMapping) -> Self {
        let (server_name, tool_name) = resolve_tool_name(&call.fn_name, mapping);
        Self { server_name, tool_name, parameters: normalize_tool_arguments(&call.fn_arguments) }
    }

    fn resolve_dynamic(
        &self,
        db: &MCPDatabase,
        conversation_id: i64,
        access: &Restrictions,
    ) -> Result<Option<dynamic::Target>, String> {
        let source = dynamic::resolve_server(db, &self.server_name)?;
        if !source.is_builtin || source.command.as_deref() != Some("aipp:agent") {
            return Ok(None);
        }
        dynamic::resolve_target(db, source, &self.tool_name, &self.parameters, conversation_id, access).map(Some)
    }

    fn target(&self, app: &tauri::AppHandle, conversation_id: i64) -> Result<Option<dynamic::Target>, String> {
        if self.tool_name != "call_mcp_tool" {
            return Ok(None);
        }
        let db = MCPDatabase::new(app).map_err(|e| e.to_string())?;
        let access = Restrictions::conversation(app, Some(conversation_id))?;
        self.resolve_dynamic(&db, conversation_id, &access)
    }

    fn record_fields<'a>(&'a self, target: Option<&'a dynamic::Target>) -> (&'a str, &'a str, &'a str) {
        match target {
            Some(target) => (&target.server.name, &target.tool_name, &target.parameters),
            None => (&self.server_name, &self.tool_name, &self.parameters),
        }
    }

    fn hint(&self, target: Option<&dynamic::Target>, call_id: Option<i64>, llm_id: &str, error: Option<&str>) -> String {
        super::chat::build_native_tool_call_hint(
            &self.server_name, &self.tool_name, &self.parameters, call_id, llm_id, error,
            target.map(|t| self.record_fields(Some(t))),
        )
    }

    fn verify_record(
        original: &dynamic::Target,
        current: Option<&dynamic::Target>,
        record: &MCPToolCall,
    ) -> Result<(), String> {
        let Some(target) = current else {
            return Err("动态工具入口已变更，请重新调用".into());
        };
        if original.server != target.server || target.server.id != record.server_id
            || target.tool_name != record.tool_name || target.parameters != record.parameters
        {
            return Err("动态工具或参数已变更，本次审核已失效，请重新调用".into());
        }
        Ok(())
    }
}

async fn create_tool_call_record(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    response_message_id: Option<i64>,
    server_name: &str,
    tool_name: &str,
    parameters: &str,
    llm_call_id: &str,
) -> Result<i64, String> {
    crate::mcp::execution_api::create_mcp_tool_call_with_llm_id(
        app_handle.clone(),
        conversation_id,
        response_message_id,
        server_name.to_string(),
        tool_name.to_string(),
        parameters.to_string(),
        Some(llm_call_id),
        response_message_id,
    )
    .await
    .map(|record| record.id)
}

fn fail_call(mcp_db: &MCPDatabase, call_db_id: i64, error: &str) {
    let _ = mcp_db.update_mcp_tool_call_status(call_db_id, "failed", None, Some(error));
}

async fn execute_single_tool(
    app_handle: &tauri::AppHandle,
    call_db_id: i64,
    dynamic_call: Option<(&ToolInvocation, &dynamic::Target)>,
    timeout: Duration,
    cancel_token: CancellationToken,
) -> (bool, String) {
    let mcp_db = match MCPDatabase::new(app_handle) {
        Ok(db) => db,
        Err(e) => return (false, format!("Error: 初始化 MCP 数据库失败: {}", e)),
    };
    let mut record = match mcp_db.get_mcp_tool_call(call_db_id) {
        Ok(record) => record,
        Err(e) => return (false, format!("Error: 获取工具调用记录失败: {}", e)),
    };
    match mcp_db.mark_mcp_tool_call_executing_if_pending(call_db_id) {
        Ok(true) => {}
        Ok(false) => {
            if record.status == "success" {
                return (true, record.result.unwrap_or_default());
            }
            if record.status == "failed" {
                let err = record.error.unwrap_or_else(|| "工具执行失败".to_string());
                return (false, format!("Error: {}", err));
            }
            let _ = mcp_db.update_mcp_tool_call_status(call_db_id, "executing", None, None);
        }
        Err(e) => {
            let err = format!("Error: 更新工具状态失败: {}", e);
            fail_call(&mcp_db, call_db_id, &err);
            return (false, err);
        }
    }
    if let Ok(latest_record) = mcp_db.get_mcp_tool_call(call_db_id) {
        record = latest_record;
    }
    // 总管家裁决可能需要等待，执行前再次核对当前会话的权限、加载状态和已审核的目标。
    if let Some((call, original)) = dynamic_call {
        let check = call.target(app_handle, record.conversation_id)
            .and_then(|current| ToolInvocation::verify_record(original, current.as_ref(), &record))
            .and_then(|_| crate::mcp::apps::access::validate_call(&mcp_db.conn, record.server_id, call_db_id));
        if let Err(reason) = check {
            fail_call(&mcp_db, call_db_id, &reason);
            return (false, format!("Error: {reason}"));
        }
    }
    let server = match mcp_db.get_mcp_server(record.server_id) {
        Ok(s) => s,
        Err(e) => {
            let err = format!("Error: 获取 MCP 服务器失败: {}", e);
            fail_call(&mcp_db, call_db_id, &err);
            return (false, err);
        }
    };
    if cancel_token.is_cancelled() {
        let err = "Error: 工具执行已取消".to_string();
        fail_call(&mcp_db, call_db_id, &err);
        return (false, err);
    }
    if let Err(error) = crate::mcp::tool_grants::verify_call(app_handle,&mcp_db,&record,&server) {
        fail_call(&mcp_db,call_db_id,&error);
        return (false,format!("Error: {error}"));
    }
    let execution = tokio::time::timeout(
        timeout,
        crate::mcp::execution_api::execute_tool_by_transport_on_large_stack(
            app_handle,
            &server,
            &record.tool_name,
            &record.parameters,
            Some(record.conversation_id),
            Some(cancel_token.clone()),
        ),
    );
    let exec_result = tokio::select! {
        biased;
        _ = cancel_token.cancelled() => {
            let error = "工具执行已停止".to_string();
            fail_call(&mcp_db, call_db_id, &error);
            return (false, error);
        }
        result = execution => result,
    };
    match exec_result {
        Ok(Ok(result)) => {
            let _ = mcp_db.update_mcp_tool_call_status(call_db_id, "success", Some(&result), None);
            (true, result)
        }
        Ok(Err(e)) => {
            let err_str = format!("Error: {}", e);
            fail_call(&mcp_db, call_db_id, &err_str);
            (false, err_str)
        }
        Err(_) => {
            let err_str = format!("Error: 工具执行超时 ({}s)", timeout.as_secs());
            fail_call(&mcp_db, call_db_id, &err_str);
            (false, err_str)
        }
    }
}

pub(crate) enum LlmWait<T> {
    Done(T),
    Cancelled,
    Timeout,
}

/// 等待模型回复时同时监听停止信号与总时限；停止优先，保证停止后不会再按完成处理。
pub(crate) async fn await_llm_or_stop<F: std::future::Future>(
    fut: F,
    cancel_token: &CancellationToken,
    deadline: Instant,
) -> LlmWait<F::Output> {
    tokio::select! {
        biased;
        _ = cancel_token.cancelled() => LlmWait::Cancelled,
        _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => LlmWait::Timeout,
        out = fut => LlmWait::Done(out),
    }
}

/// 将非正常结束的循环状态映射为失败结果；Completed 返回 None。
pub(crate) fn loop_status_failure_with_limits(
    status: &AgenticLoopStatus,
    rounds: usize,
    tool_calls_success: usize,
    tool_calls_failed: usize,
    total_timeout_secs: u64,
    max_rounds: usize,
) -> Option<(&'static str, String)> {
    let executed = if tool_calls_success + tool_calls_failed > 0 {
        format!(
            "；停止前已执行工具 {} 次（成功 {}，失败 {}），已产生的外部操作无法撤回",
            tool_calls_success + tool_calls_failed,
            tool_calls_success,
            tool_calls_failed
        )
    } else {
        String::new()
    };
    match status {
        AgenticLoopStatus::Completed { .. } => None,
        AgenticLoopStatus::Cancelled => Some(("cancelled", format!("任务已手动停止（已进行 {rounds} 轮）{executed}"))),
        AgenticLoopStatus::Timeout => Some((
            "timeout",
            format!("执行超时：超过总时限 {total_timeout_secs}s，任务未完成（已进行 {rounds} 轮）{executed}"),
        )),
        AgenticLoopStatus::MaxRoundsReached => Some((
            "max_rounds_reached",
            format!("达到最大执行轮次 {max_rounds}，任务未完成{executed}"),
        )),
        AgenticLoopStatus::LoopStuck(reason) => Some((
            "loop_stuck",
            format!("检测到重复空转或连续工具失败，已提前收尾：{reason}（已进行 {rounds} 轮）{executed}"),
        )),
        AgenticLoopStatus::Error(e) => Some(("error", format!("{e}（已进行 {rounds} 轮）{executed}"))),
    }
}

impl UnattendedLoopContext<'_> {
    fn quota_notice(&self, error: Option<&str>) -> Result<Option<String>, String> {
        let db = self.conversation_db.get_connection().map_err(|e| e.to_string())?;
        let result = match error {
            Some(error) => super::unattended_quota::record(&db, self.provider_id, &self.llm_model_code, error),
            None => super::unattended_quota::blocked(&db, self.provider_id, &self.llm_model_code),
        };
        result.map_err(|e| format!("处理后台模型限流记录失败：{e}"))
    }
}

enum ResultStorage {
    Saved(i64),
    MessageFailed,
    ImagesFailed(i64),
}

/// 工具执行和保存记录是两件事。保留配对结果，让模型根据实际执行状态继续。
fn prepare_tool_feedback(
    message: &mut String,
    storage: ResultStorage,
    success: bool,
    results: Option<&mut ResultWindow>,
) -> Option<String> {
    let (saved_id, failure) = match storage {
        ResultStorage::Saved(id) => (Some(id), None),
        ResultStorage::MessageFailed => (None, Some("工具结果未能保存到会话")),
        ResultStorage::ImagesFailed(id) => (Some(id), Some("文字结果已保存，图片附件保存失败")),
    };
    if let Some(window) = results {
        window.prepare_output(message, saved_id);
    }
    let failure = failure?;
    let status = if success { "工具执行成功" } else { "工具调用未成功" };
    let notice = format!("{status}。{failure}。请根据本轮返回继续处理，必要时换用其他方法。不要因保存失败重复执行有副作用的操作。");
    if let Some((_, body)) = message.split_once("\nResult:\n") {
        message.insert_str(message.len() - body.len(), &format!("[{notice}]\n"));
    }
    Some(notice)
}

fn permanent_request_error(status: Option<u16>) -> bool {
    matches!(status, Some(400 | 401 | 403 | 404 | 405 | 413 | 415 | 422))
}

async fn exec_chat_with_retry(
    ctx: &UnattendedLoopContext<'_>,
    messages: &mut [(String, String, Vec<MessageAttachment>)],
    results: &mut ResultWindow,
    round: usize,
    deadline: Instant,
    mode: ReplyMode,
) -> Result<ChatResponse, AgenticLoopStatus> {
    let mut attempt = 0usize;
    let mut reduced = false;
    loop {
        if let Some(reason) = ctx.quota_notice(None).map_err(AgenticLoopStatus::Error)? {
            return Err(AgenticLoopStatus::Error(reason));
        }
        let mut request = build_chat_request_from_messages(messages, ctx.tool_call_strategy, ctx.tool_config.clone()).chat_request;
        if mode == ReplyMode::Correcting {
            if let Some(prompt) = ReplyFailure::UnexpectedNative.correction_prompt() {
                request.messages.push(genai::chat::ChatMessage::user(prompt));
            }
        }
        let options = ctx.chat_options.clone().with_capture_raw_body(true);
        let result = match await_llm_or_stop(
            ctx.client.exec_chat(ctx.model_name, request, Some(&options)),
            &ctx.cancel_token,
            deadline,
        )
        .await
        {
            LlmWait::Done(result) => result,
            LlmWait::Cancelled => {
                ctx.observer.on_log("cancel", "等待模型回复时任务已停止".to_string());
                return Err(AgenticLoopStatus::Cancelled);
            }
            LlmWait::Timeout => {
                ctx.observer.on_log(
                    "timeout",
                    format!("等待模型回复时达到总超时 ({}s)，已进入第 {} 轮", ctx.limits.total_timeout_secs, round),
                );
                return Err(AgenticLoopStatus::Timeout);
            }
        };
        let error = match result {
            Ok(response) => {
                ctx.observer.on_response(&response);
                return Ok(response);
            }
            Err(error) => error,
        };
        error!(run = ctx.run_label, round, attempt, error = %error, "LLM call failed in unattended run");
        if let Some(reason) = ctx.quota_notice(Some(&error.to_string())).map_err(AgenticLoopStatus::Error)? {
            ctx.observer.on_log("rate_limited", reason.clone());
            return Err(AgenticLoopStatus::Error(reason));
        }
        let details = super::chat::extract_http_error_details(&error);
        let overflow = context_overflow(&error.to_string())
            || details.response_body.as_deref().is_some_and(context_overflow);
        if overflow && !reduced && results.trim(messages) {
            reduced = true;
            ctx.observer.on_log("context_reduced", format!("第 {round} 轮超出上下文，缩短已有工具结果后重新请求模型"));
            continue;
        }
        if overflow || permanent_request_error(details.status_code) || super::chat::is_non_retryable_auth_error(&error) {
            return Err(AgenticLoopStatus::Error(format!(
                "运行 {} 第 {round} 轮模型请求失败，停止重复提交相同请求：{error}", ctx.run_label
            )));
        }
        let Some(delay) = ctx.limits.retry_delays_secs.get(attempt).copied() else {
            return Err(AgenticLoopStatus::Error(format!(
                "模型调用失败（已重试 {} 次）：{error}",
                ctx.limits.retry_delays_secs.len()
            )));
        };
        attempt += 1;
        ctx.observer.on_log(
            "llm_retry",
            format!("第 {round} 轮模型调用失败，{delay} 秒后第 {attempt} 次重试：{error}"),
        );
        tokio::select! {
            biased;
            _ = ctx.cancel_token.cancelled() => return Err(AgenticLoopStatus::Cancelled),
            _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => return Err(AgenticLoopStatus::Timeout),
            _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
        }
    }
}

pub(crate) struct SavedRoundResponse {
    pub(crate) message: crate::db::conversation_db::Message,
    pub(crate) tool_calls: Vec<ToolCall>,
}

impl SavedRoundResponse {
    pub(crate) fn next_step(
        self, cancel: &CancellationToken, rounds: usize, total: usize, success: usize, failed: usize,
    ) -> std::ops::ControlFlow<AgenticLoopResult, Self> {
        if !self.tool_calls.is_empty() {
            return std::ops::ControlFlow::Continue(self);
        }
        let status = if cancel.is_cancelled() {
            AgenticLoopStatus::Cancelled
        } else {
            AgenticLoopStatus::Completed { message_id: self.message.id }
        };
        std::ops::ControlFlow::Break(AgenticLoopResult {
            final_text: self.message.content,
            rounds,
            tool_calls_total: total,
            tool_calls_success: success,
            tool_calls_failed: failed,
            status,
        })
    }
}

pub(crate) fn save_round_response(
    db: &ConversationDatabase,
    conversation_id: i64,
    chat_response: &ChatResponse,
    model_id: i64,
    model_name: &str,
    generation_group: &str,
    mapping: &ToolNameMapping,
    mode: ReplyMode,
) -> Result<SavedRoundResponse, ReplyFailure> {
    let mut response_text = chat_response.texts().join("");
    let mut captured_tool_calls: Vec<ToolCall> = chat_response.tool_calls().into_iter().cloned().collect();
    let mut check = ReplyCheck::inspect(&mut response_text, &mut captured_tool_calls, mapping, mode, 0);
    let empty = response_text.trim().is_empty() && captured_tool_calls.is_empty();
    if check.needs_diagnostics(empty) {
        let raw = chat_response.captured_raw_body.as_ref().map(redact_response).unwrap_or_default();
        check.diagnose(chat_response.stop_reason.as_ref(), Some(&chat_response.usage), raw);
    }
    if check.failure.is_none() && captured_tool_calls.is_empty() {
        if let Some(details) = crate::mcp::detection::prompt_failure_details(&response_text) {
            // 参数异常时整批不执行，不能把损坏的参数替换成 {} 后继续调用。
            let reason = details["prompt_tool_errors"][0]["reason"].as_str().unwrap_or("工具参数无效");
            response_text = format!("工具调用未执行：{reason}");
            check.failure = Some(ReplyFailure::Other(reason.to_owned()));
            check.metadata.extend(details);
        } else {
            let (prompt_tool_calls, sanitized_text) = extract_prompt_tool_calls(&response_text);
            if !prompt_tool_calls.is_empty() {
                captured_tool_calls = prompt_tool_calls;
                response_text = sanitized_text;
            }
        }
    }
    let failure = check.failure.take();
    let metadata = check.into_metadata();
    let now = Utc::now();
    let message = crate::api::ai_api::save_message_with_metadata(
        db,
        None,
        conversation_id,
        "response".into(),
        response_text,
        Some(model_id),
        Some(model_name.into()),
        Some(now),
        captured_tool_calls.is_empty().then_some(now),
        0,
        Some(generation_group.into()),
        None,
        metadata,
    )
    .map_err(|e| ReplyFailure::Other(e.to_string()))?;
    if let Some(reason) = failure { return Err(reason); }
    Ok(SavedRoundResponse { message, tool_calls: captured_tool_calls })
}

const IDENTICAL_NUDGE_STREAK: usize = 3;
const IDENTICAL_BREAK_STREAK: usize = 5;
const ALL_FAILED_NUDGE_STREAK: usize = 5;
const ALL_FAILED_BREAK_STREAK: usize = 8;
const WRAP_UP_RESERVE_SECS: u64 = 60;
const WRAP_UP_MIN_TOTAL_TIMEOUT_SECS: u64 = 180;
const WRAP_UP_MAX_CALL_SECS: u64 = 45;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LoopGuardAction {
    Continue,
    Nudge(&'static str),
    Break(String),
}

#[derive(Debug, Default)]
pub(crate) struct LoopStuckDetector {
    last_signature: Option<Vec<(String, String, String)>>,
    identical_streak: usize,
    identical_nudged: bool,
    all_failed_streak: usize,
    all_failed_nudged: bool,
}

impl LoopStuckDetector {
    pub(crate) fn observe(
        &mut self,
        calls: &[(String, String, String)],
        round_success: usize,
        round_failed: usize,
    ) -> LoopGuardAction {
        let mut sig: Vec<(String, String, String)> = calls.to_vec();
        sig.sort();
        if self.last_signature.as_ref() == Some(&sig) {
            self.identical_streak += 1;
        } else {
            self.last_signature = Some(sig);
            self.identical_streak = 1;
            self.identical_nudged = false;
        }

        // 只有探查目录或加载成功时保留失败计数，避免反复「加载成功 → 调用失败」绕过熔断。
        if round_success > 0 {
            self.all_failed_streak = 0;
            self.all_failed_nudged = false;
        } else if round_failed > 0 {
            self.all_failed_streak += 1;
        }

        if self.identical_streak >= IDENTICAL_BREAK_STREAK {
            let names: Vec<String> = calls.iter().map(|(s, t, _)| format!("{s}/{t}")).collect();
            return LoopGuardAction::Break(format!(
                "连续 {} 轮调用完全相同的工具与参数（{}）",
                self.identical_streak,
                names.join(", ")
            ));
        }
        if self.all_failed_streak >= ALL_FAILED_BREAK_STREAK {
            return LoopGuardAction::Break(format!(
                "连续 {} 轮工具调用均失败或被拒绝（仅加载成功不计入）",
                self.all_failed_streak
            ));
        }
        if self.identical_streak >= IDENTICAL_NUDGE_STREAK && !self.identical_nudged {
            self.identical_nudged = true;
            return LoopGuardAction::Nudge(
                "系统提示：检测到你已连续多轮调用完全相同的工具和参数。请不要再重复相同调用；请换一种思路、检查参数，或直接基于已有结果整理最终回复。",
            );
        }
        if self.all_failed_streak >= ALL_FAILED_NUDGE_STREAK && !self.all_failed_nudged {
            self.all_failed_nudged = true;
            return LoopGuardAction::Nudge(
                "系统提示：检测到连续多轮工具调用均失败或被拒绝。请停止反复重试失败操作，改为换用可行方法，或直接整理当前进展与卡点作为最终回复。",
            );
        }
        LoopGuardAction::Continue
    }
}

async fn run_soft_wrap_up(
    ctx: &UnattendedLoopContext<'_>,
    messages: &[(String, String, Vec<MessageAttachment>)],
    generation_group_id: &str,
    deadline: Instant,
    reason: &str,
) -> String {
    if ctx.cancel_token.is_cancelled() {
        return String::new();
    }
    let now = Instant::now();
    if now >= deadline {
        return String::new();
    }
    ctx.observer.on_log("wrap_up", format!("{reason}，请求模型做最后收尾总结"));
    let mut wrap_messages = messages.to_vec();
    wrap_messages.push((
        "user".to_string(),
        format!(
            "系统提示：{reason}。请立即停止调用任何工具，直接基于目前已获取的信息整理最终回复：清楚说明已完成的结果、尚未完成的部分以及卡在哪一步。"
        ),
        Vec::new(),
    ));
    let request = build_chat_request_from_messages(&wrap_messages, ToolCallStrategy::NonNative, None).chat_request;
    let wrap_options = ctx.chat_options.clone().with_stream_accumulation(false);
    let wrap_deadline = std::cmp::min(deadline, now + Duration::from_secs(WRAP_UP_MAX_CALL_SECS));
    match ctx.quota_notice(None) {
        Ok(None) => {}
        Ok(Some(reason)) | Err(reason) => return reason,
    }
    let response = match await_llm_or_stop(
        ctx.client.exec_chat(ctx.model_name, request, Some(&wrap_options)),
        &ctx.cancel_token,
        wrap_deadline,
    )
    .await {
        LlmWait::Done(Ok(response)) => response,
        LlmWait::Done(Err(error)) => {
            return match ctx.quota_notice(Some(&error.to_string())) {
                Ok(Some(reason)) | Err(reason) => reason,
                Ok(None) => String::new(),
            };
        }
        _ => return String::new(),
    };
    ctx.observer.on_response(&response);
    match save_round_response(
        ctx.conversation_db,
        ctx.conversation_id,
        &response,
        ctx.llm_model_id,
        &ctx.llm_model_code,
        generation_group_id,
        &ToolNameMapping::new(),
        ReplyMode::Xml,
    ) {
        Ok(saved) => saved.message.content.trim().to_string(),
        Err(reason) => format!("收尾回复处理失败：{reason}"),
    }
}

pub(crate) async fn run_unattended_loop(ctx: &UnattendedLoopContext<'_>) -> AgenticLoopResult {
    let mut results = ResultWindow::default();
    let mut messages: Vec<(String, String, Vec<MessageAttachment>)> = Vec::new();
    let mut round: usize = 0;
    let mut tool_calls_total: usize = 0;
    let mut tool_calls_success: usize = 0;
    let mut tool_calls_failed: usize = 0;
    let mut final_text = String::new();
    let mut progress = String::new();
    let mut stuck_detector = LoopStuckDetector::default();
    let deadline = Instant::now() + Duration::from_secs(ctx.limits.total_timeout_secs);
    let wrap_up_at = (ctx.limits.total_timeout_secs >= WRAP_UP_MIN_TOTAL_TIMEOUT_SECS)
        .then(|| deadline - Duration::from_secs(WRAP_UP_RESERVE_SECS));

    let result = |final_text: String, rounds, total, success, failed, status| AgenticLoopResult {
        final_text,
        rounds,
        tool_calls_total: total,
        tool_calls_success: success,
        tool_calls_failed: failed,
        status,
    };

    match ctx.conversation_db.message_repo().map_err(|e| e.to_string()).and_then(|repo| {
        repo.list_by_conversation_id(ctx.conversation_id).map_err(|e| e.to_string())
    }) {
        Ok(rows) => {
            for (msg, attachment_opt) in &rows {
                let mut content = msg.content.clone();
                if ctx.result_reader && msg.message_type == "tool_result" {
                    results.prepare(&mut content, msg.id);
                }
                messages.push((msg.message_type.clone(), content, attachment_opt.iter().cloned().collect()));
            }
        }
        Err(e) => {
            return result(
                String::new(),
                0,
                0,
                0,
                0,
                AgenticLoopStatus::Error(format!("读取初始消息失败: {}", e)),
            );
        }
    }

    let generation_group_id = Uuid::new_v4().to_string();

    loop {
        if ctx.cancel_token.is_cancelled() {
            ctx.observer.on_log("cancel", "任务已停止".to_string());
            return result(final_text, round, tool_calls_total, tool_calls_success, tool_calls_failed, AgenticLoopStatus::Cancelled);
        }
        if Instant::now() >= deadline {
            ctx.observer.on_log(
                "timeout",
                format!("总超时 ({}s)，已完成 {} 轮", ctx.limits.total_timeout_secs, round),
            );
            return result(final_text, round, tool_calls_total, tool_calls_success, tool_calls_failed, AgenticLoopStatus::Timeout);
        }
        if round > 0 && wrap_up_at.is_some_and(|at| Instant::now() >= at) {
            ctx.observer.on_log(
                "timeout",
                format!("临近总超时 ({}s)，已完成 {} 轮，进入收尾", ctx.limits.total_timeout_secs, round),
            );
            let summary = run_soft_wrap_up(
                ctx,
                &messages,
                &generation_group_id,
                deadline,
                &format!("执行时间已临近总时限（{} 秒）", ctx.limits.total_timeout_secs),
            )
            .await;
            return result(summary, round, tool_calls_total, tool_calls_success, tool_calls_failed, AgenticLoopStatus::Timeout);
        }
        if round >= ctx.limits.max_rounds {
            ctx.observer.on_log("max_rounds", format!("达到最大轮次 ({})", ctx.limits.max_rounds));
            let summary = run_soft_wrap_up(
                ctx,
                &messages,
                &generation_group_id,
                deadline,
                &format!("已达到最大执行轮次（{} 轮）", ctx.limits.max_rounds),
            )
            .await;
            return result(summary, round, tool_calls_total, tool_calls_success, tool_calls_failed, AgenticLoopStatus::MaxRoundsReached);
        }

        round += 1;
        info!(run = ctx.run_label, round, "unattended loop round start");

        let native = ctx.tool_config.as_ref().is_some_and(|config| !config.tools.is_empty());
        let mut mode = ReplyMode::new(native, false);
        let saved = loop {
            let response = match exec_chat_with_retry(ctx, &mut messages, &mut results, round, deadline, mode).await {
                Ok(response) => response,
                Err(status) => return result(String::new(), round, tool_calls_total, tool_calls_success, tool_calls_failed, status),
            };
            match save_round_response(
                ctx.conversation_db, ctx.conversation_id, &response, ctx.llm_model_id,
                &ctx.llm_model_code, &generation_group_id, ctx.tool_name_mapping, mode,
            ) {
                Ok(saved) => break saved,
                Err(e @ ReplyFailure::UnexpectedNative) if mode == ReplyMode::Xml => {
                    ctx.observer.on_log("tool_format", format!("{e}，请求模型按 XML 格式重试一次"));
                    mode = ReplyMode::Correcting;
                }
                Err(e) => {
                    return result(
                        String::new(), round, tool_calls_total, tool_calls_success, tool_calls_failed,
                        AgenticLoopStatus::Error(format!("运行 {} 会话 {} 第 {round} 轮回复处理失败：{e}", ctx.run_label, ctx.conversation_id)),
                    );
                }
            }
        };
        debug!(run = ctx.run_label, round, text_len = saved.message.content.len(), tool_calls = saved.tool_calls.len(), "unattended loop response");
        let saved = match saved.next_step(&ctx.cancel_token, round, tool_calls_total, tool_calls_success, tool_calls_failed) {
            std::ops::ControlFlow::Break(completed) => {
                if matches!(completed.status, AgenticLoopStatus::Cancelled) {
                    ctx.observer.on_log("cancel", "模型已回复但任务已停止，不按完成处理".to_string());
                }
                return completed;
            }
            std::ops::ControlFlow::Continue(saved) => saved,
        };
        let response_message_id = saved.message.id;
        let mut response_content = saved.message.content;
        let captured_tool_calls = saved.tool_calls;
        if !response_content.trim().is_empty() {
            progress = response_content.clone();
        }

        ctx.observer.on_log("tool_round", format!("第 {} 轮：{} 个工具调用", round, captured_tool_calls.len()));

        let mut round_execution_success = 0;
        let mut round_failed = 0;
        let mut round_signatures = Vec::with_capacity(captured_tool_calls.len());
        let response_index = messages.len();
        messages.push(("response".to_string(), String::new(), Vec::new()));
        let calls_json = serde_json::to_string(&captured_tool_calls).ok();

        // 同一轮可能先加载再调用。逐条解析、登记和执行，让后面的调用看到前面的加载结果。
        for tc in &captured_tool_calls {
            if ctx.cancel_token.is_cancelled() {
                ctx.observer.on_log("cancel", "任务已停止".to_string());
                return result(final_text, round, tool_calls_total, tool_calls_success, tool_calls_failed, AgenticLoopStatus::Cancelled);
            }
            let invocation = ToolInvocation::from_call(tc, ctx.tool_name_mapping);
            let resolved = invocation.target(ctx.app_handle, ctx.conversation_id);
            let target = resolved.as_ref().ok().and_then(Option::as_ref);
            let (server_name, tool_name, parameters) = invocation.record_fields(target);
            let record = match &resolved {
                Ok(_) => create_tool_call_record(
                    ctx.app_handle, ctx.conversation_id, Some(response_message_id),
                    server_name, tool_name, parameters, &tc.call_id,
                ).await,
                Err(reason) => Err(reason.clone()),
            };
            let call_db_id = record.as_ref().ok().copied();
            let error = record.as_ref().err().map(String::as_str);
            response_content.push_str(&invocation.hint(target, call_db_id, &tc.call_id, error));
            if let Ok(repo) = ctx.conversation_db.message_repo() {
                if let Ok(Some(mut msg)) = repo.read(response_message_id) {
                    msg.content = response_content.clone();
                    msg.tool_calls_json = calls_json.clone();
                    let _ = repo.update(&msg);
                }
            }
            let params_json = serde_json::from_str::<serde_json::Value>(parameters)
                .unwrap_or_else(|_| serde_json::Value::String(parameters.to_string()));
            tool_calls_total += 1;
            round_signatures.push((server_name.to_string(), tool_name.to_string(), parameters.to_string()));
            ctx.observer.on_log(
                "tool_call",
                serde_json::json!({
                    "callId": tc.call_id.clone(),
                    "callDbId": call_db_id,
                    "serverName": server_name,
                    "toolName": tool_name,
                    "parameters": params_json,
                })
                .to_string(),
            );

            let (success, mut result_text) = match record {
                Ok(call_db_id) => match ctx.gate.admit(call_db_id, &progress).await {
                    Admission::Run(basis) => {
                        ctx.observer.on_log("admitted", basis);
                        execute_single_tool(
                            ctx.app_handle,
                            call_db_id,
                            target.map(|t| (&invocation, t)),
                            Duration::from_secs(ctx.limits.per_tool_timeout_secs),
                            ctx.cancel_token.clone(),
                        )
                        .await
                    }
                    Admission::Refuse(reason) => {
                        if let Ok(db) = MCPDatabase::new(ctx.app_handle) {
                            fail_call(&db, call_db_id, &reason);
                        }
                        (false, reason)
                    }
                },
                Err(reason) => (false, format!("Error: {reason}")),
            };
            let images = super::tool_images::extract(&mut result_text);
            if success {
                ctx.observer.on_tool_success(tool_name, &result_text);
                tool_calls_success += 1;
                if !matches!(invocation.tool_name.as_str(), "load_mcp_server" | "load_mcp_tool") {
                    round_execution_success += 1;
                }
            } else {
                tool_calls_failed += 1;
                round_failed += 1;
            }

            let tool_result_call_id = if tc.call_id.trim().is_empty() {
                call_db_id.map(|id| format!("mcp_tool_call_{}", id)).unwrap_or_else(|| Uuid::new_v4().to_string())
            } else {
                tc.call_id.clone()
            };
            let mut tool_result_content = format!(
                "Tool execution completed:\n\nTool Call ID: {}\nTool: {}\nServer: {}\nParameters: {}\nResult:\n{}",
                tool_result_call_id.as_str(),
                tool_name,
                server_name,
                parameters,
                result_text
            );
            let saved_result = crate::api::ai_api::add_message(
                ctx.app_handle,
                None,
                ctx.conversation_id,
                "tool_result".to_string(),
                tool_result_content.clone(),
                Some(ctx.llm_model_id),
                Some(ctx.llm_model_code.clone()),
                Some(Utc::now()),
                Some(Utc::now()),
                0,
                Some(generation_group_id.clone()),
                None,
            );
            let storage = match saved_result {
                Err(error) => {
                    tracing::warn!(%tool_name, %error, "failed to persist tool result, continuing in memory");
                    ResultStorage::MessageFailed
                }
                Ok(message) if images.is_empty() => ResultStorage::Saved(message.id),
                Ok(message) => {
                    let saved = ctx.conversation_db.attachment_repo()
                        .and_then(|repo| repo.replace_tool_images(message.id, &images).map_err(Into::into));
                    match saved {
                        Ok(_) => ResultStorage::Saved(message.id),
                        Err(error) => {
                            tracing::warn!(%tool_name, %error, "failed to persist tool images, continuing in memory");
                            ResultStorage::ImagesFailed(message.id)
                        }
                    }
                }
            };
            if let Some(notice) = prepare_tool_feedback(
                &mut tool_result_content, storage, success, ctx.result_reader.then_some(&mut results),
            ) {
                ctx.observer.on_log("tool_result_save_failed", format!("{tool_name}：{notice}"));
            }
            messages.push(("tool_result".to_string(), tool_result_content, images));
            ctx.observer.on_log(
                "tool_result",
                serde_json::json!({
                    "callId": tool_result_call_id,
                    "callDbId": call_db_id,
                    "serverName": server_name,
                    "toolName": tool_name,
                    "success": success,
                    "parameters": params_json,
                    "result": result_text,
                })
                .to_string(),
            );
        }

        messages[response_index].1 = response_content;
        if let Ok(repo) = ctx.conversation_db.message_repo() {
            if let Ok(Some(mut msg)) = repo.read(response_message_id) {
                msg.finish_time = Some(Utc::now());
                let _ = repo.update(&msg);
            }
        }
        final_text.clear();

        match stuck_detector.observe(&round_signatures, round_execution_success, round_failed) {
            LoopGuardAction::Continue => {}
            LoopGuardAction::Nudge(hint) => {
                ctx.observer.on_log("loop_nudge", hint.to_string());
                messages.push(("user".to_string(), hint.to_string(), Vec::new()));
            }
            LoopGuardAction::Break(reason) => {
                ctx.observer.on_log("loop_stuck", reason.clone());
                let summary = run_soft_wrap_up(
                    ctx,
                    &messages,
                    &generation_group_id,
                    deadline,
                    &format!("检测到执行空转（{reason}）"),
                )
                .await;
                return result(
                    summary,
                    round,
                    tool_calls_total,
                    tool_calls_success,
                    tool_calls_failed,
                    AgenticLoopStatus::LoopStuck(reason),
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "unattended_loop_tests.rs"]
mod dynamic_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_loop_stuck_detector_nudges_and_breaks_on_identical_calls() {
        let mut detector = LoopStuckDetector::default();
        let same = vec![("srv".to_string(), "fetch".to_string(), r#"{"id":1}"#.to_string())];
        assert_eq!(detector.observe(&same, 1, 0), LoopGuardAction::Continue);
        assert_eq!(detector.observe(&same, 1, 0), LoopGuardAction::Continue);
        assert!(matches!(detector.observe(&same, 1, 0), LoopGuardAction::Nudge(_)));
        assert_eq!(detector.observe(&same, 1, 0), LoopGuardAction::Continue);
        assert!(matches!(detector.observe(&same, 1, 0), LoopGuardAction::Break(ref r) if r.contains("srv/fetch")));
    }

    #[test]
    fn test_loop_stuck_detector_resets_when_calls_differ() {
        let mut detector = LoopStuckDetector::default();
        let a = vec![("srv".to_string(), "fetch".to_string(), r#"{"id":1}"#.to_string())];
        let b = vec![("srv".to_string(), "fetch".to_string(), r#"{"id":2}"#.to_string())];
        assert_eq!(detector.observe(&a, 1, 0), LoopGuardAction::Continue);
        assert_eq!(detector.observe(&a, 1, 0), LoopGuardAction::Continue);
        assert_eq!(detector.observe(&b, 1, 0), LoopGuardAction::Continue);
        assert_eq!(detector.observe(&a, 1, 0), LoopGuardAction::Continue);
    }

    #[test]
    fn test_loop_stuck_detector_nudges_and_breaks_on_consecutive_failures() {
        let mut detector = LoopStuckDetector::default();
        for i in 1..=4 {
            let call = vec![("srv".to_string(), "op".to_string(), format!(r#"{{"i":{i}}}"#))];
            assert_eq!(detector.observe(&call, 0, 1), LoopGuardAction::Continue);
        }
        let c5 = vec![("srv".to_string(), "op".to_string(), r#"{"i":5}"#.to_string())];
        assert!(matches!(detector.observe(&c5, 0, 1), LoopGuardAction::Nudge(_)));
        for i in 6..=7 {
            let call = vec![("srv".to_string(), "op".to_string(), format!(r#"{{"i":{i}}}"#))];
            assert_eq!(detector.observe(&call, 0, 1), LoopGuardAction::Continue);
        }
        let c8 = vec![("srv".to_string(), "op".to_string(), r#"{"i":8}"#.to_string())];
        assert!(matches!(detector.observe(&c8, 0, 1), LoopGuardAction::Break(ref r) if r.contains("均失败")));
    }
}
