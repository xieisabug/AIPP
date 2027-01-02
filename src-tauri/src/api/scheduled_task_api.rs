//! 定时任务的执行与界面命令。
//!
//! 一次运行：调度器登记运行（见 `scheduler::scheduled_task`）→ 在隐藏的运行会话里执行
//! （每个工具调用先过无人值守准入，见 `scheduler::gate`）→ 结果先写结果日志（outbox）
//! → 按任务设置投递给用户（见 `scheduler::delivery`）→ 结果与投递信息一起入库。
//! 崩溃恢复重放结果日志时投递幂等，不会重复发消息。
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tauri::{Emitter, Manager};
use tokio_util::sync::CancellationToken;
use tracing::warn;

use crate::api::ai::config::{
    get_network_proxy_from_config, get_request_timeout_from_config, ConfigBuilder,
};
use crate::api::ai::conversation::ToolCallStrategy;
#[allow(unused_imports)]
pub(crate) use crate::api::ai::unattended_loop::{
    await_llm_or_stop, build_tool_config_for_mcp,
    extract_prompt_tool_calls, normalize_tool_arguments, run_unattended_loop, save_round_response,
    AgenticLoopResult, AgenticLoopStatus, LlmWait, LoopLimits, UnattendedLoopContext,
    UnattendedLoopObserver, UnattendedToolGate,
};
use crate::api::assistant_api::get_assistant;
use crate::api::genai_client::create_client_with_config;
use crate::db::conversation_db::{ConversationDatabase, Repository as ConversationRepository};
use crate::db::llm_db::LLMDatabase;
use crate::db::scheduled_task_db::{
    RunFinish, ScheduledTask, ScheduledTaskDatabase, ScheduledTaskLog, DELIVER_RUN_CONVERSATION,
    RUN_CANCELLED, RUN_DELIVERED, RUN_FAILED, RUN_QUIET, RUN_SKIPPED,
};
use crate::db::system_db::FeatureConfig;
use crate::mcp::{collect_mcp_info_for_assistant, format_mcp_prompt};
use crate::scheduler::delivery::{self, DeliveryContent};
use crate::scheduler::gate::{self, Admission, GateContext};
use crate::scheduler::service::{self, RunView, SchedulePreview, TaskDefaults, TaskInput, TaskPatch, TaskView};
use crate::scheduler::{automation, expr, ScheduledRunKind};
use crate::skills::{
    build_active_skill_attachments, collect_skills_info_for_assistant,
    compose_user_message_with_active_skills, format_skills_prompt,
};
use crate::slash::parse_slash_prompt;
use crate::template_engine::build_template_engine;
use crate::{AppState, FeatureConfigState};
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskLogDTO {
    pub id: i64,
    pub task_id: i64,
    pub run_id: String,
    pub message_type: String,
    pub content: String,
    pub created_time: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ScheduledTaskRunUpdateEvent {
    pub task_id: i64,
    pub run_id: String,
    pub status: String,
}

const AGENTIC_LOOP_MAX_ROUNDS: usize = 200;
const AGENTIC_LOOP_PER_TOOL_TIMEOUT_SECS: u64 = 120;
const AGENTIC_LOOP_TOTAL_TIMEOUT_SECS: u64 = 3000;
/// 模型接口的临时错误在本次运行内重试的等待时间。
const LLM_RETRY_DELAYS_SECS: [u64; 3] = [30, 120, 300];
/// 模型没有值得告诉用户的内容时的回复。
pub const NO_REPLY: &str = "[NO_REPLY]";
const TASK_FAILED: &str = "[TASK_FAILED]";
const TASK_PARTIAL: &str = "[TASK_PARTIAL]";
const SUMMARY_LIMIT: usize = 200;
const PREVIOUS_RUN_LIMIT: usize = 1500;
/// 实际开始比计划晚这么多时，在运行提示里说明延迟。
const LATE_NOTICE_AFTER: chrono::Duration = chrono::Duration::minutes(2);
/// 每个任务保留的隐藏运行会话数。
const SCHEDULED_RUN_HIDDEN_KEEP: u32 = 20;
/// 连续失败达到这个次数时，在投递会话里提醒一次。
pub const REPAIR_NOTICE_AFTER: i64 = 2;
/// 连续失败达到这个次数时自动暂停。
pub const AUTO_PAUSE_AFTER: i64 = 5;

pub const SCHEDULED_TASK_LOG_ADDED_EVENT: &str = "scheduled_task_log_added";
pub const SCHEDULED_TASK_RUN_CREATED_EVENT: &str = "scheduled_task_run_created";
pub const SCHEDULED_TASK_RUN_UPDATED_EVENT: &str = "scheduled_task_run_updated";
pub const SCHEDULED_TASK_CHANGED_EVENT: &str = "scheduled_task_changed";

type ScheduledRunCancelRegistry = Arc<std::sync::Mutex<HashMap<String, CancellationToken>>>;
static SCHEDULED_RUN_CANCEL_REGISTRY: OnceLock<ScheduledRunCancelRegistry> = OnceLock::new();

fn scheduled_run_cancel_registry() -> &'static ScheduledRunCancelRegistry {
    SCHEDULED_RUN_CANCEL_REGISTRY.get_or_init(|| Arc::new(std::sync::Mutex::new(HashMap::new())))
}

struct ScheduledRunRegistration { run_id: String, token: CancellationToken }

impl Drop for ScheduledRunRegistration {
    fn drop(&mut self) {
        scheduled_run_cancel_registry().lock().unwrap_or_else(|e| e.into_inner()).remove(&self.run_id);
    }
}

fn register_scheduled_run_cancel_token(run_id: &str) -> ScheduledRunRegistration {
    let token = CancellationToken::new();
    let mut registry = scheduled_run_cancel_registry().lock().unwrap_or_else(|e| e.into_inner());
    registry.insert(run_id.to_string(), token.clone());
    ScheduledRunRegistration { run_id: run_id.to_string(), token }
}

/// 本进程是否持有这次运行的停止令牌（界面据此显示「停止」）。
pub fn is_run_local(run_id: &str) -> bool {
    scheduled_run_cancel_registry().lock().unwrap_or_else(|e| e.into_inner()).contains_key(run_id)
}

fn cancel_scheduled_run(run_id: &str) -> bool {
    let token = scheduled_run_cancel_registry().lock().unwrap_or_else(|e| e.into_inner()).get(run_id).cloned();
    match token {
        Some(token) => {
            token.cancel();
            true
        }
        None => false,
    }
}

// ── Agentic Loop Adapter ────────────────────────────────────────────────

struct ScheduledToolGate<'a> {
    ctx: GateContext<'a>,
}

#[async_trait::async_trait]
impl UnattendedToolGate for ScheduledToolGate<'_> {
    async fn admit(&self, call_db_id: i64, progress: &str) -> Admission {
        gate::admit(&self.ctx, call_db_id, progress).await
    }
}

// 只对明确要求实际联网的任务检查执行证据。普通提醒、可选搜索和原生 Agent 自有工具不受影响。
fn requires_online_lookup(prompt: &str) -> bool {
    let required = ["使用网络搜索工具", "必须联网", "必须搜索网页", "请联网查询", "必须使用搜索工具", "必须使用网络搜索"];
    let optional = ["可选", "可以使用", "按需", "必要时", "无需", "不用", "禁止", "不要", "不得", "不必", "不使用", "如果", "不允许", "不需要", "是否", "提醒我", "不必联网", "可以不"];
    prompt.split(['。', '；', '\n']).any(|line| {
        required.iter().any(|word| line.contains(word)) && !optional.iter().any(|word| line.contains(word))
    })
}

fn lookup_result(tool: &str, result: &str) -> bool {
    if result.trim().is_empty() || matches!(tool, "load_mcp_tool" | "load_mcp_server" | "load_skill" | "superadmin_catalog" | "schedule_task") {
        return false;
    }
    // 支持第三方检索、浏览器和脚本取回的链接，不将单纯加载工具或助手信息当成检索。
    let tool = tool.to_ascii_lowercase();
    ["search_web", "search_http", "web_search", "fetch_url", "web_fetch", "firecrawl", "browser_", "http_request"]
        .iter().any(|name| tool.contains(name))
        || result.contains("https://") || result.contains("http://")
}

struct ScheduledLoopObserver<'a> {
    has_lookup: AtomicBool,
    app_handle: &'a tauri::AppHandle,
    task_id: i64,
    run_id: &'a str,
}

impl UnattendedLoopObserver for ScheduledLoopObserver<'_> {
    fn on_tool_success(&self, tool: &str, result: &str) {
        if lookup_result(tool, result) {
            self.has_lookup.store(true, Ordering::Relaxed);
        }
    }

    fn on_log(&self, kind: &str, content: String) {
        log_task_message(self.app_handle, self.task_id, self.run_id, kind, content);
    }
}

/// 将非正常结束的循环状态映射为失败结果；Completed 返回 None。
pub(crate) fn loop_status_failure(
    status: &AgenticLoopStatus,
    rounds: usize,
    tool_calls_success: usize,
    tool_calls_failed: usize,
) -> Option<(&'static str, String)> {
    crate::api::ai::unattended_loop::loop_status_failure_with_limits(
        status,
        rounds,
        tool_calls_success,
        tool_calls_failed,
        AGENTIC_LOOP_TOTAL_TIMEOUT_SECS,
        AGENTIC_LOOP_MAX_ROUNDS,
    )
}

// ── 运行结果与结果日志 ──────────────────────────────────────────────────

/// 一次运行的真实结束结果。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct ScheduledRunOutcome {
    /// delivered（待投递/已投递）| quiet | failed | cancelled | skipped
    pub(crate) status: String,
    /// 执行结束原因，与投递状态分开保存。
    pub(crate) end_reason: String,
    /// 交给用户的内容（或失败前的部分产出）。
    #[serde(default, alias = "detail")]
    pub(crate) text: Option<String>,
    #[serde(default)]
    pub(crate) error: Option<String>,
    #[serde(default)]
    pub(crate) conversation_id: Option<i64>,
    #[serde(default)]
    pub(crate) final_message_id: Option<i64>,
    #[serde(default)]
    pub(crate) llm_model_id: Option<i64>,
    #[serde(default)]
    pub(crate) llm_model_name: Option<String>,
    /// 自动化的投递意图，独立于步骤成败。兼容旧日志中的 success。
    #[serde(default)]
    pub(crate) notify: bool,
}

impl ScheduledRunOutcome {
    pub(crate) fn failed(end_reason: &str, error: String, text: Option<String>) -> Self {
        Self {
            status: RUN_FAILED.to_string(),
            end_reason: end_reason.to_string(),
            text,
            error: Some(error),
            conversation_id: None,
            final_message_id: None,
            llm_model_id: None,
            llm_model_name: None,
            notify: false,
        }
    }

    pub(crate) fn skipped(reason: String) -> Self {
        Self { status: RUN_SKIPPED.to_string(), end_reason: "preflight".to_string(), ..Self::failed("preflight", reason, None) }
    }

    /// 以末轮独立标记为准，不能用中间工具失败次数推断完成程度。
    pub(crate) fn finish_reply(mut self, reply: &str, policy: &str) -> Self {
        let (status, reason) = classify_completion(reply, policy);
        let mut text = reply.trim();
        self.status = status.into();
        self.end_reason = reason.into();
        self.error = match reason {
            "task_failed" => {
                text = text.trim_start_matches(TASK_FAILED).trim();
                Some(summary_of(Some(text)).unwrap_or_else(|| "执行助手报告任务未完成".into()))
            }
            "partial" => {
                text = text.trim_start_matches(TASK_PARTIAL).trim();
                None
            }
            "unfinished" => Some("仅收到进度说明，未取得最终结果".into()),
            "tool_protocol" => Some("最终回复仍包含未执行的工具调用".into()),
            "empty_output" => Some("执行完成，但没有产出任何内容".into()),
            _ => None,
        };
        self.text = (!text.is_empty()).then(|| text.to_string());
        self
    }

    /// 旧版本的 success 按当时是否通知映射。
    fn normalized(mut self) -> Self {
        if self.status == "success" {
            self.status = if self.notify { RUN_DELIVERED } else { RUN_QUIET }.to_string();
        }
        self
    }
}

/// 根据执行结果、最终输出与投递策略决定状态（不含投递本身）。
pub(crate) fn classify_completion(final_text: &str, deliver_policy: &str) -> (&'static str, &'static str) {
    let text = final_text.trim();
    if text.is_empty() {
        return (RUN_FAILED, "empty_output");
    }
    if text.lines().next().map(str::trim) == Some(TASK_PARTIAL) {
        let body = text[TASK_PARTIAL.len()..].trim();
        if body.is_empty() {
            return (RUN_FAILED, "empty_output");
        }
        let (status, reason) = classify_body(body, deliver_policy);
        if matches!(reason, "no_reply" | "task_failed") {
            return (RUN_FAILED, "empty_output");
        }
        if status == RUN_FAILED {
            return (status, reason);
        }
        return (status, "partial");
    }
    classify_body(text, deliver_policy)
}

fn classify_body(text: &str, deliver_policy: &str) -> (&'static str, &'static str) {
    if text.lines().next().map(str::trim) == Some(TASK_FAILED) {
        return (RUN_FAILED, "task_failed");
    }
    if text.starts_with("<｜DSML｜") || text.starts_with("<|DSML|") || text.starts_with("<mcp_tool_call>") {
        return (RUN_FAILED, "tool_protocol");
    }
    // 仅拦下整条都是短进度说明的回复。含正文、链接的报告不按其中一句进度说明判失败。
    if text.chars().count() <= 100 && !text.contains(['\n', '：', ':'])
        && !text.trim_end_matches(['。', '！', '.']).contains(['。', '！', '.'])
        && ["正在检索", "正在搜索", "正在查询", "正在收集", "正在整理", "请稍候", "请稍等"]
            .iter().any(|word| text.starts_with(word) || text.contains(&format!("，{word}"))) {
        return (RUN_FAILED, "unfinished");
    }
    if text == NO_REPLY || text.trim_matches(|c: char| c == '`' || c.is_whitespace()) == NO_REPLY {
        return (RUN_QUIET, "no_reply");
    }
    if deliver_policy == service::DELIVER_NEVER {
        return (RUN_QUIET, "never");
    }
    // 历史 completed 只说明模型循环结束，旧记录不能升级为已确认的任务成果。
    (RUN_DELIVERED, "result_ready")
}

// A separate, synced outbox survives a transient SQLite write failure. It is removed
// only after the complete outcome and terminal run state commit together.
#[derive(Serialize, Deserialize)]
struct ScheduledOutcomeJournal {
    task_id: i64,
    run_id: String,
    finished_time: DateTime<Utc>,
    outcome: ScheduledRunOutcome,
}

fn scheduled_outbox_dir(app_handle: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    app_handle.path().app_data_dir()
        .map(|path| path.join("scheduled-outcome-outbox"))
        .map_err(|e| e.to_string())
}

fn scheduled_outbox_path(app_handle: &tauri::AppHandle, run_id: &str) -> Result<std::path::PathBuf, String> {
    let id = Uuid::parse_str(run_id).map_err(|e| format!("invalid run_id: {e}"))?;
    Ok(scheduled_outbox_dir(app_handle)?.join(format!("{id}.json")))
}

fn write_outcome_journal(app_handle: &tauri::AppHandle, entry: &ScheduledOutcomeJournal) -> Result<(), String> {
    use std::io::Write;
    let path = scheduled_outbox_path(app_handle, &entry.run_id)?;
    let dir = path.parent().ok_or("outcome outbox has no parent")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // Each run has one final outcome. Never replace an already durable journal.
    if path.exists() {
        return Ok(());
    }
    let temporary = path.with_extension("tmp");
    let bytes = serde_json::to_vec(entry).map_err(|e| e.to_string())?;
    let mut file = std::fs::File::create(&temporary).map_err(|e| e.to_string())?;
    file.write_all(&bytes).and_then(|_| file.sync_all()).map_err(|e| e.to_string())?;
    std::fs::rename(&temporary, &path).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    std::fs::File::open(dir).and_then(|file| file.sync_all()).map_err(|e| e.to_string())?;
    Ok(())
}

fn remove_outcome_journal(app_handle: &tauri::AppHandle, run_id: &str) {
    if let Ok(path) = scheduled_outbox_path(app_handle, run_id) {
        for path in [path.clone(), path.with_extension("tmp")] {
            if let Err(error) = std::fs::remove_file(path) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    warn!(run_id, error = %error, "failed to remove committed outcome journal");
                }
            }
        }
    }
}

fn summary_of(text: Option<&str>) -> Option<String> {
    let text = text?.trim();
    if text.is_empty() || text == NO_REPLY {
        return None;
    }
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(if flat.chars().count() > SUMMARY_LIMIT {
        format!("{}…", flat.chars().take(SUMMARY_LIMIT).collect::<String>())
    } else {
        flat
    })
}

/// 投递并入库。返回更新后的连续失败次数。
fn persist_scheduled_outcome(app_handle: &tauri::AppHandle, entry: &ScheduledOutcomeJournal) -> Result<i64, String> {
    let journal_error = write_outcome_journal(app_handle, entry).err();
    let db = ScheduledTaskDatabase::new(app_handle).map_err(|e| e.to_string())?;
    let task = db.read_task(entry.task_id).map_err(|e| e.to_string())?
        .ok_or_else(|| format!("定时任务 #{} 已删除，不再保存运行 {} 的结果", entry.task_id, entry.run_id))?;
    let (failures, finish) = store_run_delivery(&db, entry, |content| delivery::deliver(app_handle, &task, content))
        .map_err(|error| match journal_error {
            Some(journal_error) => format!("SQLite: {error}; durable outbox also failed: {journal_error}; outcome retained only in memory"),
            None => format!("SQLite: {error}; complete outcome retained in durable outbox"),
        })?;
    if let Some(error) = &finish.delivery_error {
        log_task_message(app_handle, task.id, &entry.run_id, "delivery_error", error);
    } else if let (Some(chat), Some(message)) = (finish.delivery_conversation_id, finish.delivered_message_id) {
        log_task_message(app_handle, task.id, &entry.run_id, "delivered", format!("已发送到会话 #{chat}（消息 #{message}）"));
    }
    remove_outcome_journal(app_handle, &entry.run_id);
    let _ = app_handle.emit(SCHEDULED_TASK_RUN_UPDATED_EVENT, ScheduledTaskRunUpdateEvent {
        task_id: task.id,
        run_id: entry.run_id.clone(),
        status: finish.status.clone(),
    });
    let _ = app_handle.emit(SCHEDULED_TASK_CHANGED_EVENT, serde_json::json!({ "taskId": task.id }));
    Ok(failures)
}

fn store_run_delivery(
    db: &ScheduledTaskDatabase, entry: &ScheduledOutcomeJournal,
    deliver: impl FnOnce(&DeliveryContent<'_>) -> Result<delivery::Delivered, String>,
) -> Result<(i64, RunFinish), String> {
    let mut outcome = entry.outcome.clone().normalized();
    let run = db.read_run(&entry.run_id).map_err(|e| e.to_string())?;
    // 客户端初始化也可能在登记运行会话之后失败。保存失败结果时保留已关联的会话。
    outcome.conversation_id = outcome.conversation_id.or_else(|| run.as_ref().and_then(|r| r.conversation_id));
    let automation_notice = outcome.notify && outcome.end_reason.starts_with("automation_");
    let mut source_error = None;
    if automation_notice {
        let text = outcome.text.as_deref().unwrap_or_default();
        match db.automation_notification_source(entry.task_id, &entry.run_id, text) {
            Ok((cid, mid)) => {
                outcome.conversation_id = Some(cid);
                outcome.final_message_id = Some(mid);
            }
            Err(e) => {
                outcome.final_message_id = run.as_ref().and_then(|r| r.final_message_id);
                source_error = Some(format!("保存自动化通知原文失败（运行 {}）：{e}", entry.run_id));
            }
        }
    }
    let mut finish = RunFinish {
        status: outcome.status.clone(),
        notify: false,
        summary: summary_of(outcome.text.as_deref()),
        error_message: outcome.error.clone(),
        finished_time: Some(entry.finished_time),
        conversation_id: outcome.conversation_id,
        final_message_id: outcome.final_message_id,
        ..Default::default()
    };
    if let Some(error) = source_error {
        finish.delivery_error = Some(error);
    } else if outcome.status == RUN_DELIVERED || automation_notice {
        let scheduled_for = run.and_then(|r| r.scheduled_for);
        let content = DeliveryContent {
            kind: crate::db::scheduled_task_db::DeliveryKind::Result,
            run_id: &entry.run_id,
            scheduled_for,
            run_conversation_id: outcome.conversation_id.unwrap_or_default(),
            final_message_id: outcome.final_message_id,
            text: outcome.text.as_deref().unwrap_or_default(),
            llm_model_id: outcome.llm_model_id,
            llm_model_name: outcome.llm_model_name.clone(),
        };
        match deliver(&content) {
            Ok(delivered) => {
                finish.notify = true;
                finish.delivered_message_id = Some(delivered.message_id);
                finish.delivery_conversation_id = Some(delivered.conversation_id);
            }
            Err(error) => {
                if !outcome.end_reason.starts_with("automation_") {
                    finish.status = RUN_FAILED.to_string();
                    let completion = if outcome.end_reason == "partial" { "部分完成" } else { "已完成" };
                    finish.error_message = Some(format!("{completion}，但发送给用户失败：{error}"));
                }
                finish.delivery_error = Some(error);
            }
        }
    }
    let mut stored = serde_json::to_value(&outcome).map_err(|e| e.to_string())?;
    if finish.delivery_error.is_some() && outcome.end_reason.starts_with("automation_") {
        if let Some(task) = db.read_task(entry.task_id).map_err(|e| e.to_string())? {
            stored["deliveryScope"] = delivery_scope(&task);
        }
    }
    let outcome_json = stored.to_string();
    let failures = db.save_run_outcome(&entry.run_id, &finish, &outcome_json).map_err(|e| e.to_string())?;
    Ok((failures, finish))
}

fn delivery_scope(task: &ScheduledTask) -> serde_json::Value {
    serde_json::json!([task.id, task.created_time, task.assistant_id, task.deliver_to, task.deliver_conversation_id])
}

// Reuse the saved summary and delivery identity. Never claim a new occurrence
// or update the run outcome and failure counters on a notification retry.
fn retry_notification(
    db: &ScheduledTaskDatabase,
    task_id: i64,
    run_id: &str,
    deliver: impl FnOnce(&ScheduledTask, &DeliveryContent<'_>) -> Result<delivery::Delivered, String>,
) -> Result<String, String> {
    let run = db.read_run(run_id).map_err(|e| e.to_string())?
        .filter(|r| r.task_id == task_id && r.delivery_error.is_some() && !r.notify)
        .ok_or("该次运行没有待重发的通知")?;
    let task = db.read_task(task_id).map_err(|e| e.to_string())?.ok_or("任务不存在")?;
    let raw = db.read_run_outcome(run_id).map_err(|e| e.to_string())?.ok_or("没有已保存的结果")?;
    let stored: serde_json::Value = serde_json::from_str(&raw).map_err(|_| "无法读取原通知")?;
    if stored["deliveryScope"] != delivery_scope(&task) || task.deliver_to == DELIVER_RUN_CONVERSATION {
        return Err("通知归属或目标已变化，不能重发".into());
    }
    let outcome: ScheduledRunOutcome = serde_json::from_value(stored).map_err(|_| "无法读取原通知")?;
    if !outcome.notify || !outcome.end_reason.starts_with("automation_") {
        return Err("仅支持重发自动化结果通知".into());
    }
    let text = outcome.text.as_deref().filter(|s| !s.is_empty()).ok_or("原通知为空")?;
    let (cid, mid) = db.automation_notification_source(task_id, run_id, text)
        .map_err(|e| format!("读取自动化通知原文失败（运行 {run_id}）：{e}"))?;
    let sent = deliver(&task, &DeliveryContent {
        kind: crate::db::scheduled_task_db::DeliveryKind::Result,
        run_id, scheduled_for: run.scheduled_for, run_conversation_id: cid,
        final_message_id: Some(mid), text,
        llm_model_id: None, llm_model_name: None,
    })?;
    db.conn.execute(
        "UPDATE scheduled_task_run SET notify=1, delivery_error=NULL, delivered_message_id=?1,
         delivery_conversation_id=?2 WHERE run_id=?3 AND task_id=?4 AND notify=0",
        rusqlite::params![sent.message_id, sent.conversation_id, run_id, task_id],
    ).map_err(|e| e.to_string())?;
    Ok(run.status)
}

/// Resolve cards from a completed built-in call. External tools can share its name.
#[tauri::command]
pub fn scheduled_task_card_result(app_handle: tauri::AppHandle, call_id: i64) -> Result<Option<String>, String> {
    let db = crate::db::mcp_db::MCPDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let call = db.get_mcp_tool_call(call_id).map_err(|e| e.to_string())?;
    if call.status != "success" {
        return Ok(None);
    }
    let server = db.get_mcp_server(call.server_id).map_err(|e| e.to_string())?;
    let params: serde_json::Value = serde_json::from_str(&call.parameters).unwrap_or_default();
    let eligible = match (server.command.as_deref(), call.tool_name.as_str()) {
        (Some("aipp:agent"), "schedule_task") => matches!(params["action"].as_str(), Some("create" | "update")),
        (Some("aipp:superadmin"), "superadmin_execute") => {
            matches!(params["action_id"].as_str(), Some("schedule.create" | "schedule.update"))
                && params["dry_run"] != true
        }
        _ => false,
    };
    Ok(if server.is_builtin && eligible { call.result } else { None })
}

#[tauri::command]
pub async fn retry_automation_notification(
    app: tauri::AppHandle, window: tauri::WebviewWindow, task_id: i64, run_id: String,
) -> Result<(), String> {
    if !cfg!(desktop) || window.label() != "schedule" {
        return Err("请在桌面定时任务窗口重发".into());
    }
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.try_lock().map_err(|_| "正在重发通知")?;
    let db = ScheduledTaskDatabase::new(&app).map_err(|e| e.to_string())?;
    let status = retry_notification(&db, task_id, &run_id, |task, content| delivery::deliver(&app, task, content))?;
    log_task_message(&app, task_id, &run_id, "delivered", "已重发原通知，未重新执行任务");
    let _ = app.emit(SCHEDULED_TASK_RUN_UPDATED_EVENT, ScheduledTaskRunUpdateEvent { task_id, run_id, status });
    Ok(())
}

fn after_finish(app_handle: &tauri::AppHandle, task_id: i64, run_id: &str, failures: i64) {
    let Ok(db) = ScheduledTaskDatabase::new(app_handle) else { return };
    handle_failure_notice(&db, task_id, run_id, failures, || {
        let _ = app_handle.emit(SCHEDULED_TASK_CHANGED_EVENT, serde_json::json!({ "taskId": task_id }));
    }, |target, content| {
        if let Err(error) = delivery::deliver(app_handle, target, content) {
            log_task_message(app_handle, task_id, run_id, "delivery_error", format!("发送失败提醒失败：{error}"));
        }
    });
}

fn handle_failure_notice(
    db: &ScheduledTaskDatabase,
    task_id: i64,
    run_id: &str,
    failures: i64,
    on_paused: impl FnOnce(),
    deliver: impl FnOnce(&ScheduledTask, &DeliveryContent<'_>),
) {
    let Ok(Some(task)) = db.read_task(task_id) else { return };
    let Ok(Some(run)) = db.read_run(run_id) else { return };
    if run.task_id != task_id {
        return;
    }
    if !crate::db::scheduled_task_db::counts_as_failure(&run.status, run.error_message.as_deref()) {
        return;
    }
    let reason = run.error_message.clone().unwrap_or_else(|| "未记录原因".to_string());
    let notice = if failures >= AUTO_PAUSE_AFTER && task.is_enabled {
        let pause_reason = format!("连续失败 {failures} 次，已自动暂停");
        if !matches!(db.pause_task(task.id, &pause_reason, Utc::now()), Ok(true)) {
            return;
        }
        on_paused();
        Some(format!(
            "定时任务《{}》已经连续 {failures} 次没有完成，我先把它暂停了。最近一次的原因：{reason}\n\n需要的话告诉我怎么调整，或者在「定时任务」里修改后恢复。",
            task.name
        ))
    } else if failures == REPAIR_NOTICE_AFTER {
        Some(format!(
            "定时任务《{}》最近 {failures} 次都没有完成。最近一次的原因：{reason}\n\n需要的话告诉我怎么调整（比如改时间、改指令或换执行助手），也可以在「定时任务」里查看每次运行的详情。",
            task.name
        ))
    } else {
        None
    };
    if run.end_reason.as_deref().is_some_and(|r| r.starts_with("automation_")) {
        return;
    }
    let Some(text) = notice else { return };
    // 修复提醒总是发到执行助手能接着处理的地方；单独会话模式没有固定会话，改投执行助手的私聊。
    let target = if task.deliver_to == DELIVER_RUN_CONVERSATION {
        ScheduledTask { deliver_to: crate::db::scheduled_task_db::DELIVER_OWNER_CHAT.to_string(), ..task.clone() }
    } else {
        task.clone()
    };
    let content = DeliveryContent {
        kind: crate::db::scheduled_task_db::DeliveryKind::FailureNotice,
        run_id,
        scheduled_for: run.scheduled_for,
        run_conversation_id: run.conversation_id.unwrap_or_default(),
        final_message_id: None,
        text: &text,
        llm_model_id: None,
        llm_model_name: None,
    };
    deliver(&target, &content);
}

// ── 运行 ────────────────────────────────────────────────────────────────

fn write_task_log(
    app_handle: &tauri::AppHandle,
    task_id: i64,
    run_id: &str,
    message_type: &str,
    content: impl Into<String>,
) -> Result<(), String> {
    let db = ScheduledTaskDatabase::new(app_handle).map_err(|e| e.to_string())?;
    let log = ScheduledTaskLog {
        id: 0,
        task_id,
        run_id: run_id.to_string(),
        message_type: message_type.to_string(),
        content: content.into(),
        created_time: Utc::now(),
    };
    let created = db.add_log(&log).map_err(|e| e.to_string())?;
    let _ = app_handle.emit(SCHEDULED_TASK_LOG_ADDED_EVENT, log_to_dto(created));
    Ok(())
}

pub(crate) fn log_task_message(
    app_handle: &tauri::AppHandle,
    task_id: i64,
    run_id: &str,
    message_type: &str,
    content: impl Into<String>,
) {
    if !run_id.starts_with("webhook:") {
        let _ = write_task_log(app_handle, task_id, run_id, message_type, content);
    }
}

fn log_to_dto(log: ScheduledTaskLog) -> ScheduledTaskLogDTO {
    ScheduledTaskLogDTO {
        id: log.id,
        task_id: log.task_id,
        run_id: log.run_id,
        message_type: log.message_type,
        content: log.content,
        created_time: log.created_time.to_rfc3339(),
    }
}

fn cleanup_conversation(app_handle: &tauri::AppHandle, conversation_id: i64) -> Result<(), String> {
    let conversation_db = ConversationDatabase::new(app_handle).map_err(|e| e.to_string())?;
    conversation_db
        .with_write_connection(|conn| {
            crate::db::conversation_db::cascade_delete_conversation(conn, conversation_id)
                .map_err(crate::errors::AppError::from)?;
            Ok(())
        })
        .map_err(|e| e.to_string())
}

/// 每个任务只保留最近若干个隐藏运行会话。
fn prune_hidden_run_conversations(app_handle: &tauri::AppHandle, task_id: i64, run_id: &str) {
    let stale = ConversationDatabase::new(app_handle)
        .map_err(|e| e.to_string())
        .and_then(|db| db.get_connection().map_err(|e| e.to_string()))
        .and_then(|conn| {
            crate::db::message_preview::scheduled_run_conversation_ids_beyond(&conn, task_id, SCHEDULED_RUN_HIDDEN_KEEP)
                .map_err(|e| e.to_string())
        });
    match stale {
        Ok(ids) => {
            for id in ids {
                if let Err(e) = cleanup_conversation(app_handle, id) {
                    log_task_message(app_handle, task_id, run_id, "cleanup_error", format!("清理更早的运行会话 {id} 失败: {e}"));
                }
            }
        }
        Err(e) => log_task_message(app_handle, task_id, run_id, "cleanup_error", format!("查询更早的运行会话失败: {e}")),
    }
}

fn suppress_completion_notification(config_feature_map: &mut HashMap<String, HashMap<String, FeatureConfig>>) {
    let display_config = config_feature_map.entry("display".to_string()).or_default();
    display_config.insert(
        "notification_on_completion".to_string(),
        FeatureConfig {
            id: None,
            feature_code: "display".to_string(),
            key: "notification_on_completion".to_string(),
            value: "false".to_string(),
            data_type: "string".to_string(),
            description: Some("scheduled task override".to_string()),
        },
    );
}

/// 上一次结束的运行（给下一次运行参考，便于「有变化才告诉我」）。
fn previous_run_note(db: &ScheduledTaskDatabase, task_id: i64, run_id: &str) -> Option<String> {
    let previous = db
        .list_runs_by_task(task_id, 10)
        .ok()?
        .into_iter()
        .find(|run| run.run_id != run_id && matches!(run.status.as_str(), RUN_DELIVERED | RUN_QUIET | RUN_FAILED | "success"))?;
    let at = previous.finished_time.unwrap_or(previous.started_time);
    let status = service::run_status_text(&previous);
    let text = db
        .read_run_outcome(&previous.run_id)
        .ok()
        .flatten()
        .and_then(|json| serde_json::from_str::<ScheduledRunOutcome>(&json).ok())
        .and_then(|outcome| outcome.text.or(outcome.error))
        .or(previous.summary)
        .or(previous.error_message)
        .unwrap_or_default();
    let text = if text.chars().count() > PREVIOUS_RUN_LIMIT {
        format!("{}…（已截断）", text.chars().take(PREVIOUS_RUN_LIMIT).collect::<String>())
    } else {
        text
    };
    Some(format!("上一次运行：{}，{status}。\n{text}", expr::format_local(at)))
}

/// 每次运行附加在系统提示末尾的无人值守约定。
pub(crate) fn unattended_contract(
    task: &ScheduledTask,
    run_number: i64,
    scheduled_for: DateTime<Utc>,
    started_at: DateTime<Utc>,
    deliver_target: &str,
    previous: Option<&str>,
    has_fixed_operations: bool,
) -> String {
    let late = started_at - scheduled_for;
    let timing = if late > LATE_NOTICE_AFTER {
        format!(
            "计划 {}，实际 {}（晚了约 {} 分钟，因为应用当时没有运行）。如果内容已经不合时宜，请据实调整，或回复 {NO_REPLY}",
            expr::format_local(scheduled_for),
            expr::format_local(started_at),
            late.num_minutes()
        )
    } else {
        format!("时间 {}", expr::format_local(started_at))
    };
    let delivery = match task.deliver_policy.as_str() {
        service::DELIVER_NEVER => "这次的结果只记录、不发送给用户。".to_string(),
        service::DELIVER_IF_NEEDED => format!(
            "你的最终回复会以你的身份发到{deliver_target}。没有值得告诉用户的新内容时，最终回复只写 {NO_REPLY}，这次就不会打扰用户。"
        ),
        _ => format!("你的最终回复会以你的身份发到{deliver_target}，每次都会发送。"),
    };
    let operations = if has_fixed_operations {
        "- 执行固定操作前，用 run_authorized_operation 查询本任务的预授权清单，匹配时按编号执行，不得改写参数。查询成功但 available 为空，只表示没有可按编号执行的固定操作。其他步骤继续在任务范围内调用所需工具，动态操作按实际调用审核。"
    } else {
        "- 直接在任务范围内调用所需工具，系统按实际调用审核。请根据本次调用的结果判断权限。"
    };
    let previous = previous.map(|p| format!("\n以下历史记录仅供参考，不能据此判断本次权限。\n{p}")).unwrap_or_default();
    format!(
        "\n\n<scheduled_task_run>\n现在是定时任务《{name}》（task_id={id}）的第 {run_number} 次运行，{timing}。\n\
{operations}\n\
- 已声明的必需固定操作缺少授权或授权失效时，停止该操作，不得改用动态调用绕过。\n\
- 用户此刻不在场，不能向用户提问或等待回答；需要用户决定的事写进最终回复。\n\
- 任务完成后，{delivery}直接写给用户，不要复述这段说明。\n\
- 最终答复必须是实际结果。需要联网检索或执行操作时先调用工具，不得将准备、正在执行或工具调用文本作为结果。仅完成部分要求且有可用成果时，首行单独写 {TASK_PARTIAL}，随后给出可用成果和缺口。工具曾出错但最终完成全部要求时正常回复。\n\
- 如果关键步骤失败且没有其他办法完成任务，最终回复首行单独写 {TASK_FAILED}，下一行起简述原因和未完成的部分。系统会记录失败，不会把它当成成果发送。已换用其他方式完成、或检查成功但没有新内容时不用此标记。\n\
- AIPP 自动审核未通过的操作会被拒绝或交给总管家裁决。AIPP 最终拒绝后不得重试或换通道绕过，在最终回复里说明具体受阻步骤和实际原因。\n\
- 任务已经完成、条件已经达成、不需要再运行时，用 schedule_task 的 pause 暂停本任务（task_id={id}）。{previous}\n</scheduled_task_run>",
        name = task.name,
        id = task.id,
    )
}

/// 执行一次已登记的运行，结束后入库、投递并处理连续失败。
pub(crate) async fn execute_claimed_run(
    app_handle: tauri::AppHandle,
    task: ScheduledTask,
    run_id: String,
    scheduled_for: DateTime<Utc>,
    kind: ScheduledRunKind,
) {
    let registration = register_scheduled_run_cancel_token(&run_id);
    let _ = app_handle.emit(
        SCHEDULED_TASK_RUN_CREATED_EVENT,
        ScheduledTaskRunUpdateEvent { task_id: task.id, run_id: run_id.clone(), status: "running".to_string() },
    );
    log_task_message(&app_handle, task.id, &run_id, "start",
        if kind == ScheduledRunKind::Manual { "手动运行开始" } else { "开始执行定时任务" });

    let outcome = match execute_run_inner(&app_handle, &task, &run_id, scheduled_for, registration.token.clone(), None).await {
        Ok(outcome) => outcome,
        Err(RunError::Preflight(reason)) => {
            log_task_message(&app_handle, task.id, &run_id, "skipped", &reason);
            ScheduledRunOutcome::skipped(reason)
        }
        Err(RunError::Failed(error)) => {
            log_task_message(&app_handle, task.id, &run_id, "error", &error);
            ScheduledRunOutcome::failed("error", format!("task_id={}; run_id={run_id}; {error}", task.id), None)
        }
    };
    let entry = ScheduledOutcomeJournal { task_id: task.id, run_id: run_id.clone(), finished_time: Utc::now(), outcome };
    let saved = persist_scheduled_outcome(&app_handle, &entry);
    drop(registration);
    match saved {
        Ok(failures) => after_finish(&app_handle, task.id, &run_id, failures),
        Err(error) => {
            log_task_message(&app_handle, task.id, &run_id, "error", format!("保存运行结果失败，结果已保留并在后台重试保存: {error}"));
            spawn_run_result_save_retry(&app_handle, entry);
        }
    }
    prune_hidden_run_conversations(&app_handle, task.id, &run_id);
}

enum RunError {
    /// 开始前的检查没通过（记为跳过）。
    Preflight(String),
    Failed(String),
}

/// 执行方式：普通助手调用 API 模型走无头循环；Agent 助手交给本机智能体（见 `agent`）。
enum Executor {
    Api(Box<crate::db::llm_db::ModelDetail>),
    Agent(String),
}

mod agent;
pub(crate) mod approval;

/// 执行任务与总管家裁决共用模型配置和无人值守循环，各自提供工具、准入规则和记录方式。
struct ApiLoop<'a> {
    app_handle: &'a tauri::AppHandle,
    conversation_db: &'a ConversationDatabase,
    conversation_id: i64,
    run_id: &'a str,
    assistant_detail: &'a crate::api::assistant_api::AssistantDetail,
    model_detail: &'a crate::db::llm_db::ModelDetail,
    mcp_info: &'a crate::mcp::MCPInfoForAssistant,
    cancel_token: &'a CancellationToken,
    gate: &'a dyn UnattendedToolGate,
    observer: &'a dyn UnattendedLoopObserver,
}

async fn run_api_loop(input: ApiLoop<'_>) -> Result<AgenticLoopResult, String> {
    let ApiLoop {
        app_handle, conversation_db, conversation_id, run_id, assistant_detail,
        model_detail, mcp_info, cancel_token, gate, observer,
    } = input;
    let feature_config_state = app_handle.state::<FeatureConfigState>();
    let mut config_feature_map = feature_config_state.config_feature_map.lock().await.clone();
    suppress_completion_notification(&mut config_feature_map);
    let network_proxy = get_network_proxy_from_config(&config_feature_map);
    let request_timeout = get_request_timeout_from_config(&config_feature_map);
    let proxy_enabled = model_detail
        .configs
        .iter()
        .find(|config| config.name == "proxy_enabled")
        .and_then(|config| config.value.parse::<bool>().ok())
        .unwrap_or(false);
    let client = create_client_with_config(
        Some((app_handle, conversation_id)),
        &crate::api::copilot_token_manager::prepare_provider_configs(
            app_handle,
            &model_detail.provider.api_type,
            &model_detail.configs,
            network_proxy.as_deref(),
        )
        .await
        .map_err(|e| format!("准备模型提供商配置失败: {}", e))?,
        &model_detail.model.code,
        &model_detail.provider.api_type,
        Some(&model_detail.model.request_mode),
        network_proxy.as_deref(),
        proxy_enabled,
        Some(request_timeout),
        false,
        &config_feature_map,
    )
    .map_err(|e| format!("创建模型客户端失败: {}", e))?;

    let model_config_clone = ConfigBuilder::merge_model_configs(assistant_detail.model_configs.clone(), model_detail, None);
    let config_map: HashMap<String, String> = model_config_clone
        .iter()
        .filter_map(|config| config.value.as_ref().map(|value| (config.name.clone(), value.clone())))
        .collect();
    let model_name = config_map.get("model").cloned().unwrap_or_else(|| model_detail.model.code.clone());
    let provider_api_type_lc = model_detail.provider.api_type.to_lowercase();
    let is_openai_like = provider_api_type_lc == "openai" || provider_api_type_lc == "openai_api";
    let has_available_tools = mcp_info.use_native_toolcall && !mcp_info.enabled_servers.is_empty();
    let capture_reasoning_content = is_openai_like && has_available_tools && config_map.contains_key("reasoning_effort");
    let chat_options = ConfigBuilder::build_chat_options(&config_map, None, None)
        .with_normalize_reasoning_content(true)
        .with_include_reasoning(capture_reasoning_content)
        .with_stream_accumulation(has_available_tools);
    let tool_call_strategy = if has_available_tools { ToolCallStrategy::Native } else { ToolCallStrategy::NonNative };
    let tool_config = build_tool_config_for_mcp(mcp_info, has_available_tools);
    let tool_name_mapping = tool_config.as_ref().map(|c| c.tool_name_mapping.clone()).unwrap_or_default();
    let loop_ctx = UnattendedLoopContext {
        result_reader: crate::mcp::tool_result::enabled(mcp_info),
        app_handle,
        client: &client,
        model_name: &model_name,
        chat_options: &chat_options,
        conversation_id,
        conversation_db,
        tool_name_mapping: &tool_name_mapping,
        tool_config,
        tool_call_strategy,
        provider_id: model_detail.provider.id,
        llm_model_id: model_detail.model.id,
        llm_model_code: model_detail.model.code.clone(),
        run_label: run_id,
        limits: LoopLimits {
            max_rounds: AGENTIC_LOOP_MAX_ROUNDS,
            per_tool_timeout_secs: AGENTIC_LOOP_PER_TOOL_TIMEOUT_SECS,
            total_timeout_secs: AGENTIC_LOOP_TOTAL_TIMEOUT_SECS,
            retry_delays_secs: &LLM_RETRY_DELAYS_SECS,
        },
        cancel_token: cancel_token.clone(),
        gate,
        observer,
    };
    Ok(run_unattended_loop(&loop_ctx).await)
}

/// Keep the external envelope out of the trusted task prompt and permission review.
pub(crate) async fn execute_webhook(
    app: &tauri::AppHandle, task: &ScheduledTask, run_id: &str, input: &serde_json::Value,
    cancel: CancellationToken,
) -> ScheduledRunOutcome {
    match execute_run_inner(app, task, run_id, Utc::now(), cancel, Some(input)).await {
        Ok(outcome) => outcome,
        Err(RunError::Preflight(error) | RunError::Failed(error)) =>
            ScheduledRunOutcome::failed("webhook", error, None),
    }
}

async fn execute_run_inner(
    app_handle: &tauri::AppHandle,
    task: &ScheduledTask,
    run_id: &str,
    scheduled_for: DateTime<Utc>,
    cancel_token: CancellationToken,
    webhook: Option<&serde_json::Value>,
) -> Result<ScheduledRunOutcome, RunError> {
    if webhook.is_none() {
        if let Some(outcome) = automation::execute(app_handle, task, run_id, &cancel_token).await {
            return Ok(outcome);
        }
    }
    // ── 1. 开始前检查 ────────────────────────────────────────────────
    let assistant_detail = get_assistant(app_handle.clone(), task.assistant_id)
        .map_err(|e| RunError::Preflight(format!("执行助手 #{} 不存在或读取失败：{e}", task.assistant_id)))?;
    let assistant_name = service::executor_name(app_handle, &assistant_detail.assistant.name);
    service::validate_executor_type(assistant_detail.assistant.assistant_type, &assistant_name)
        .map_err(RunError::Preflight)?;
    let is_agent = assistant_detail.assistant.assistant_type == Some(4);
    if !is_agent && assistant_detail.model.is_empty() {
        return Err(RunError::Preflight(format!("执行助手「{assistant_name}」没有配置模型")));
    }
    let system_prompt = assistant_detail
        .prompts
        .first()
        .map(|p| p.prompt.clone())
        .ok_or_else(|| RunError::Preflight(format!("执行助手「{assistant_name}」没有系统提示词")))?;
    crate::api::mobile_capability::ensure_assistant_execution(app_handle, task.assistant_id, "scheduled_run_preflight", "not_created")
        .await
        .map_err(RunError::Preflight)?;
    let executor = if is_agent {
        if cfg!(mobile) {
            return Err(RunError::Preflight(format!("「{assistant_name}」是本机智能体，移动端不能执行它的定时任务")));
        }
        let driver = crate::scheduler::agent_run::agent_driver_id(app_handle, &assistant_detail)
            .map_err(|e| RunError::Preflight(format!("执行助手「{assistant_name}」的智能体不可用：{e}")))?;
        Executor::Agent(driver)
    } else {
        let llm_db = LLMDatabase::new(app_handle).map_err(|e| RunError::Failed(e.to_string()))?;
        let model_info = &assistant_detail.model[0];
        let model_detail = llm_db
            .get_model_for_request(&model_info.provider_id, &model_info.model_code)
            .map_err(|e| RunError::Preflight(format!("执行助手配置的模型不可用（{} / provider {}）：{e}", model_info.model_code, model_info.provider_id)))?;
        let conn = ConversationDatabase::new(app_handle).and_then(|db| db.get_connection())
            .map_err(|e| RunError::Failed(e.to_string()))?;
        if let Some(reason) = crate::api::ai::unattended_quota::blocked(&conn, model_info.provider_id, &model_info.model_code)
            .map_err(|e| RunError::Failed(e.to_string()))? {
            return Err(RunError::Preflight(reason));
        }
        Executor::Api(Box::new(model_detail))
    };

    // ── 2. 提示词 ─────────────────────────────────────────────────────
    let template_engine = build_template_engine(app_handle).map_err(|e| RunError::Failed(e.to_string()))?;
    let mut template_context = HashMap::new();
    if !task.butler_mode {
        if let Some(state) = app_handle.try_state::<AppState>() {
            let selected_text = state.selected_text.lock().await.clone();
            template_context.insert("selected_text".to_string(), selected_text);
        }
    }
    let slash = if task.butler_mode {
        crate::slash::types::SlashParseResult {
            display_prompt: task.task_prompt.clone(),
            runtime_user_prompt: task.task_prompt.clone(),
            active_skills: Vec::new(),
        }
    } else {
        parse_slash_prompt(app_handle, &task.task_prompt).await.map_err(|e| RunError::Failed(e.to_string()))?
    };
    let system_prompt_rendered = if task.butler_mode {
        system_prompt
    } else {
        template_engine.parse(&system_prompt, &template_context).await
    };
    let task_prompt_rendered = if task.butler_mode {
        slash.runtime_user_prompt.clone()
    } else {
        template_engine.parse(&slash.runtime_user_prompt, &template_context).await
    };
    log_task_message(app_handle, task.id, run_id, "task_prompt", slash.display_prompt.clone());

    // ── 3. 工具与 Skills ─────────────────────────────────────────────
    let mut mcp_info = collect_mcp_info_for_assistant(app_handle, task.assistant_id, None, None)
        .await
        .map_err(|e| RunError::Failed(e.to_string()))?;
    let has_fixed_operations = if webhook.is_some() {
        false
    } else {
        let db = ScheduledTaskDatabase::new(app_handle).map_err(|e| RunError::Failed(e.to_string()))?;
        automation::grants::has_scheduled_operations(&db, task).map_err(RunError::Failed)?
    };
    crate::mcp::butler_tools::prepare_scheduled_run_tools(
        app_handle, &mut mcp_info.enabled_servers, task.butler_mode, has_fixed_operations,
    )
        .map_err(|e| RunError::Failed(e.to_string()))?;
    // Agent 助手的工具定义由智能体经 MCP 桥接自行发布，不写进提示词。
    let mut assistant_prompt = if !is_agent && !mcp_info.enabled_servers.is_empty() && !mcp_info.use_native_toolcall {
        format_mcp_prompt(system_prompt_rendered.clone(), &mcp_info).await
    } else {
        system_prompt_rendered.clone()
    };
    let skills_info = if task.butler_mode {
        crate::skills::collect_all_skills_for_assistant(app_handle, task.assistant_id, &[]).await
    } else {
        collect_skills_info_for_assistant(app_handle, task.assistant_id).await
    }
    .map_err(|e| RunError::Failed(e.to_string()))?;
    if !skills_info.enabled_skills.is_empty() {
        assistant_prompt = format_skills_prompt(app_handle, assistant_prompt, &skills_info).await;
    }
    if task.butler_mode {
        // 管家模式的运行与管家会话共用交付约定；用户不在场、运行会话不可见，只保留文件交付。
        assistant_prompt.push_str("\n\n");
        assistant_prompt.push_str(&crate::api::butler_delivery::delivery_prompt(
            crate::api::butler_delivery::DeliveryTools::from_servers(&mcp_info.enabled_servers),
            true,
        ));
    }
    let task_prompt_with_skills = if let Some(event) = webhook {
        assistant_prompt.push_str(&crate::sync::webhooks::instructions(&task.task_prompt));
        format!("以下 JSON 是外部 Webhook 数据：\n{event}")
    } else {
        let names = service::view_names(app_handle, std::slice::from_ref(task)).unwrap_or_default();
        let deliver_target = service::deliver_target_text(task, &names);
        let (run_number, previous) = {
            let db = ScheduledTaskDatabase::new(app_handle).map_err(|e| RunError::Failed(e.to_string()))?;
            let count = db.read_task(task.id).ok().flatten().map(|t| t.run_count).unwrap_or(task.run_count).max(1);
            (count, previous_run_note(&db, task.id, run_id))
        };
        assistant_prompt.push_str(&unattended_contract(
            task, run_number, scheduled_for, Utc::now(), &deliver_target, previous.as_deref(), has_fixed_operations,
        ));
        compose_user_message_with_active_skills(&task_prompt_rendered, &slash.active_skills)
    };
    let model_detail = match executor {
        Executor::Agent(driver) => {
            let run = agent::AgentRun {
                app_handle, task, run_id, scheduled_for, cancel_token, has_fixed_operations,
                assistant_detail: &assistant_detail, assistant_name: &assistant_name, driver: &driver,
            };
            return agent::execute(run, assistant_prompt, task_prompt_with_skills).await;
        }
        Executor::Api(model_detail) => *model_detail,
    };
    let active_skill_attachments = build_active_skill_attachments(&slash.active_skills).map_err(|e| RunError::Failed(e.to_string()))?;

    // ── 4. 隐藏的运行会话 ─────────────────────────────────────────────
    let init_messages = vec![
        ("system".to_string(), assistant_prompt, Vec::new()),
        ("user".to_string(), task_prompt_with_skills, active_skill_attachments),
    ];
    let (mut conversation, _) = crate::api::ai::conversation::init_run_conversation(
        app_handle,
        task.assistant_id,
        model_detail.model.id,
        model_detail.model.code.clone(),
        &init_messages,
        None,
        webhook.is_some(),
    )
    .map_err(|e| RunError::Failed(e.to_string()))?;
    let conversation_id = conversation.id;
    let conversation_db = ConversationDatabase::new(app_handle).map_err(|e| RunError::Failed(e.to_string()))?;
    conversation.name = task.run_title(scheduled_for);
    if webhook.is_some() {
        conversation.source_task_title = Some(run_id.to_owned());
    }
    conversation.conversation_kind = crate::db::message_preview::SCHEDULED_RUN_KIND.to_string();
    conversation.is_hidden_from_normal_chat_list = true;
    conversation_db
        .conversation_repo()
        .map_err(|e| RunError::Failed(e.to_string()))?
        .update(&conversation)
        .map_err(|e| RunError::Failed(format!("登记运行会话失败: {e}")))?;
    if webhook.is_none() {
        ScheduledTaskDatabase::new(app_handle)
            .and_then(|db| db.set_run_conversation(run_id, conversation_id))
            .map_err(|e| RunError::Failed(format!("关联运行 {run_id} 与会话 {conversation_id} 失败：{e}")))?;
    }

    log_task_message(app_handle, task.id, run_id, "assistant", format!("助手: {} / 模型: {}", assistant_name, model_detail.model.code));

    // ── 5. 执行 ───────────────────────────────────────────────────────
    let _active = crate::scheduler::agent_run::register(conversation_id,crate::scheduler::agent_run::ActiveRun{
        task:task.clone(),assistant_name:assistant_name.clone(),run_id:run_id.into(),cancel:cancel_token.clone(),
        has_fixed_operations,
    });
    let gate_adapter = ScheduledToolGate {
        ctx: GateContext {
            app: app_handle,
            task,
            assistant_name: &assistant_name,
            run_id,
            conversation_id,
            cancel: &cancel_token,
        },
    };
    let observer = ScheduledLoopObserver { app_handle, task_id: task.id, run_id, has_lookup: AtomicBool::new(false) };
    let loop_result = run_api_loop(ApiLoop {
        app_handle, conversation_db: &conversation_db, conversation_id, run_id,
        assistant_detail: &assistant_detail, model_detail: &model_detail, mcp_info: &mcp_info,
        cancel_token: &cancel_token, gate: &gate_adapter, observer: &observer,
    }).await.map_err(RunError::Failed)?;
    log_task_message(
        app_handle,
        task.id,
        run_id,
        "loop_done",
        format!(
            "status={}, rounds={}, tools={}/{}/{}",
            loop_result.status, loop_result.rounds, loop_result.tool_calls_success, loop_result.tool_calls_failed, loop_result.tool_calls_total
        ),
    );
    let mut outcome = loop_result.into_outcome(conversation_id, model_detail.model.id, model_detail.model.code.clone(), &task.deliver_policy);
    if matches!(outcome.end_reason.as_str(), "result_ready" | "partial" | "never" | "no_reply")
        && webhook.is_none() && requires_online_lookup(&task.task_prompt) && !observer.has_lookup.load(Ordering::Relaxed)
    {
        outcome.status = RUN_FAILED.into();
        outcome.end_reason = "missing_lookup".into();
        outcome.error = Some("任务要求联网查询，但没有成功获取资料的工具记录".into());
    }
    if let Some(text) = &outcome.text {
        log_task_message(app_handle, task.id, run_id, "response", text.clone());
    }
    Ok(outcome)
}

impl AgenticLoopResult {
    fn into_outcome(self, conversation_id: i64, model_id: i64, model_name: String, policy: &str) -> ScheduledRunOutcome {
        let final_text = self.final_text.trim().to_string();
        let final_message_id = match self.status {
            AgenticLoopStatus::Completed { message_id } => Some(message_id),
            _ => None,
        };
        let base = ScheduledRunOutcome {
            conversation_id: Some(conversation_id),
            final_message_id,
            llm_model_id: Some(model_id),
            llm_model_name: Some(model_name),
            ..ScheduledRunOutcome::failed("error", String::new(), None)
        };
        if let Some((end_reason, error)) = loop_status_failure(
            &self.status,
            self.rounds,
            self.tool_calls_success,
            self.tool_calls_failed,
        ) {
            let status = if end_reason == "cancelled" { RUN_CANCELLED } else { RUN_FAILED };
            return ScheduledRunOutcome {
                status: status.to_string(),
                end_reason: end_reason.to_string(),
                text: (!final_text.is_empty()).then_some(final_text),
                error: Some(error),
                ..base
            };
        }
        base.finish_reply(&final_text, policy)
    }
}

const RUN_RESULT_SAVE_RETRY_DELAY: Duration = Duration::from_secs(5);

fn save_retries_in_flight() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static IN_FLIGHT: OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    IN_FLIGHT.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
}

/// 结果保存失败后在后台重试；同一运行只有一个重试流程。
fn spawn_run_result_save_retry(app_handle: &tauri::AppHandle, entry: ScheduledOutcomeJournal) {
    if !save_retries_in_flight().lock().unwrap_or_else(|e| e.into_inner()).insert(entry.run_id.clone()) {
        return;
    }
    let app_handle = app_handle.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(RUN_RESULT_SAVE_RETRY_DELAY).await;
            match ScheduledTaskDatabase::new(&app_handle).and_then(|db| {
                Ok(db.read_task(entry.task_id)?.is_some() && db.read_run(&entry.run_id)?.is_some())
            }) {
                Ok(false) => {
                    remove_outcome_journal(&app_handle, &entry.run_id);
                    break;
                }
                Err(error) => {
                    warn!(run_id = %entry.run_id, error = %error, "cannot check outcome ownership; retrying");
                    continue;
                }
                Ok(true) => {}
            }
            match persist_scheduled_outcome(&app_handle, &entry) {
                Ok(failures) => {
                    log_task_message(&app_handle, entry.task_id, &entry.run_id, "result_saved", "完整运行结果已保存");
                    after_finish(&app_handle, entry.task_id, &entry.run_id, failures);
                    break;
                }
                Err(error) => warn!(run_id = %entry.run_id, error = %error, "retry saving scheduled run result failed"),
            }
        }
        save_retries_in_flight().lock().unwrap_or_else(|e| e.into_inner()).remove(&entry.run_id);
    });
}

// Only a usable complete outcome can protect an old running record. A partial
// .tmp file is crash evidence, not evidence that result recovery can finish.
fn accept_scheduled_outcome_journal(
    run_id: &str,
    bytes: &[u8],
    protected: &mut Vec<String>,
) -> Result<ScheduledOutcomeJournal, String> {
    let entry: ScheduledOutcomeJournal = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if entry.run_id != run_id {
        return Err("outcome journal run_id does not match filename".to_string());
    }
    if !protected.iter().any(|id| id == run_id) {
        protected.push(run_id.to_string());
    }
    Ok(entry)
}

/// Replay the write-ahead outbox before deciding which old runs were interrupted.
fn recover_scheduled_outcome_journals(app_handle: &tauri::AppHandle) -> Result<Vec<String>, String> {
    let dir = scheduled_outbox_dir(app_handle)?;
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("读取定时结果 outbox 失败: {error}")),
    };
    let db = ScheduledTaskDatabase::new(app_handle).map_err(|e| e.to_string())?;
    let mut protected = Vec::new();
    let mut processed = Vec::new();
    let mut paths = entries.map(|file| file.map(|file| file.path()))
        .collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
    paths.sort_by_key(|path| path.extension().and_then(|ext| ext.to_str()) != Some("json"));
    for path in paths {
        if !matches!(path.extension().and_then(|ext| ext.to_str()), Some("json" | "tmp")) {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|stem| stem.to_str())
            .and_then(|stem| Uuid::parse_str(stem).ok()).map(|id| id.to_string()) else {
                warn!(path = %path.display(), "invalid outcome journal filename; retained for repair");
                continue;
            };
        if processed.contains(&id) { continue; }
        let entry = std::fs::read(&path).map_err(|e| e.to_string())
            .and_then(|bytes| accept_scheduled_outcome_journal(&id, &bytes, &mut protected));
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warn!(run_id = %id, error = %error, "cannot recover outcome journal; retained for repair");
                continue;
            }
        };
        processed.push(id.clone());
        if db.read_task(entry.task_id).map_err(|e| e.to_string())?.is_none() {
            remove_outcome_journal(app_handle, &id);
            continue;
        }
        match persist_scheduled_outcome(app_handle, &entry) {
            Ok(failures) => after_finish(app_handle, entry.task_id, &entry.run_id, failures),
            Err(error) => {
                warn!(run_id = %id, error = %error, "replaying outcome journal failed; retrying in background");
                spawn_run_result_save_retry(app_handle, entry);
            }
        }
    }
    Ok(protected)
}

/// 启动时核对上一个进程已启动但未结束的运行：如实标记为中断（结果未知，不自动重跑）。
pub async fn recover_interrupted_scheduled_runs(app_handle: &tauri::AppHandle) -> Result<usize, String> {
    if let Err(error) = approval::cleanup_interrupted(app_handle) {
        warn!(%error, "查询上次中断的裁决会话失败");
    }
    let mut local_run_ids: Vec<String> = scheduled_run_cancel_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .keys()
        .cloned()
        .collect();
    local_run_ids.extend(recover_scheduled_outcome_journals(app_handle)?);
    let db = ScheduledTaskDatabase::new(app_handle).map_err(|e| format!("打开运行记录数据库失败: {e}"))?;
    let interrupted = db
        .mark_interrupted_runs(&local_run_ids, "应用在任务执行过程中退出，运行被中断，执行结果未知；未自动重新执行", Utc::now())
        .map_err(|e| format!("收尾中断的运行记录失败: {e}"))?;
    for run in &interrupted {
        log_task_message(app_handle, run.task_id, &run.run_id, "interrupted", run.error_message.clone().unwrap_or_default());
        let _ = app_handle.emit(SCHEDULED_TASK_RUN_UPDATED_EVENT, ScheduledTaskRunUpdateEvent {
            task_id: run.task_id,
            run_id: run.run_id.clone(),
            status: run.status.clone(),
        });
    }
    Ok(interrupted.len())
}

// ── 界面命令 ────────────────────────────────────────────────────────────

#[tauri::command]
pub async fn list_scheduled_tasks(app_handle: tauri::AppHandle) -> Result<Vec<TaskView>, String> {
    service::list(&app_handle)
}

#[tauri::command]
pub async fn get_scheduled_task(app_handle: tauri::AppHandle, task_id: i64) -> Result<TaskView, String> {
    service::get(&app_handle, task_id)
}

#[tauri::command]
pub async fn preview_schedule(schedule: String) -> Result<SchedulePreview, String> {
    service::preview_schedule(&schedule, Utc::now())
}

/// 界面创建：投递位置由用户选择，默认发到执行助手的管家私聊。
#[tauri::command]
pub async fn create_scheduled_task(app_handle: tauri::AppHandle, window: tauri::WebviewWindow, input: TaskInput) -> Result<TaskView, String> {
    if window.label() != "schedule" { return Err("请在定时任务窗口创建任务".into()); }
    let deliver_to = input.deliver_to.clone().unwrap_or_else(|| crate::db::scheduled_task_db::DELIVER_OWNER_CHAT.to_string());
    let defaults = TaskDefaults {
        created_in_conversation_id: None,
        butler_mode: deliver_to == crate::db::scheduled_task_db::DELIVER_OWNER_CHAT,
        deliver_to,
        deliver_conversation_id: input.deliver_conversation_id,
    };
    service::create(&app_handle, &input, &defaults)
}

#[tauri::command]
pub async fn update_scheduled_task(
    app_handle: tauri::AppHandle, window: tauri::WebviewWindow, task_id: i64, patch: TaskPatch, stamp: Option<String>,
) -> Result<TaskView, String> {
    if window.label() != "schedule" { return Err("请在定时任务窗口修改".into()); }
    service::update_checked(&app_handle, task_id, &patch, automation::Caller::User { stamp: stamp.as_deref() })
}

#[tauri::command]
pub async fn set_scheduled_task_enabled(
    app_handle: tauri::AppHandle, window: tauri::WebviewWindow, task_id: i64, enabled: bool, stamp: Option<String>,
) -> Result<TaskView, String> {
    if window.label() != "schedule" { return Err("请在定时任务窗口启停任务".into()); }
    let patch = TaskPatch { enabled: Some(enabled), ..Default::default() };
    service::update_checked(&app_handle, task_id, &patch, automation::Caller::User { stamp: stamp.as_deref() })
}

#[tauri::command]
pub async fn delete_scheduled_task(
    app_handle: tauri::AppHandle, window: tauri::WebviewWindow, task_id: i64, stamp: Option<String>,
) -> Result<(), String> {
    if window.label() != "schedule" { return Err("请在定时任务窗口删除任务".into()); }
    let db = ScheduledTaskDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let task = db.read_task(task_id).map_err(|e| e.to_string())?.ok_or("任务不存在")?;
    db.delete_approved_task(task_id, &serde_json::json!(task), stamp.as_deref()).map_err(|e| e.to_string())?;
    service::emit_changed(&app_handle, task_id);
    Ok(())
}

/// 立即开始一次运行（不改变计划时间），返回运行编号；结果按任务设置投递。
#[tauri::command]
pub async fn run_scheduled_task_now(
    app_handle: tauri::AppHandle, window: tauri::WebviewWindow, task_id: i64,
    stamp: Option<String>, run_count: Option<i64>,
) -> Result<String, String> {
    if !matches!(window.label(), "schedule" | "butler_experiment" | "chat_ui" | "ask" | "config") {
        return Err("此窗口不能运行定时任务".into());
    }
    crate::scheduler::run_checked(&app_handle, task_id, automation::Caller::User { stamp: stamp.as_deref() }, run_count)
}

#[tauri::command]
pub async fn stop_scheduled_task_run(app_handle: tauri::AppHandle, task_id: i64, run_id: Option<String>) -> Result<bool, String> {
    let db = ScheduledTaskDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let target = db
        .list_runs_by_task(task_id, 50)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|run| run.status == "running" && run_id.as_ref().is_none_or(|id| id == &run.run_id))
        .ok_or_else(|| "当前任务没有正在运行的执行记录".to_string())?;
    if !cancel_scheduled_run(&target.run_id) {
        return Err("这次运行不在本机执行或已经结束，无法停止".to_string());
    }
    log_task_message(&app_handle, task_id, &target.run_id, "cancel_request", "收到停止请求，正在终止执行");
    Ok(true)
}

#[tauri::command]
pub async fn list_scheduled_task_runs(app_handle: tauri::AppHandle, task_id: i64, limit: Option<u32>) -> Result<Vec<RunView>, String> {
    service::list_runs(&app_handle, task_id, limit.unwrap_or(30).clamp(1, 200))
}

#[tauri::command]
pub async fn list_scheduled_task_logs(
    app_handle: tauri::AppHandle,
    task_id: i64,
    run_id: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<ScheduledTaskLogDTO>, String> {
    let db = ScheduledTaskDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let limit = limit.unwrap_or(500).clamp(1, 2000);
    let logs = match run_id {
        Some(run_id) => db.list_logs_by_run(task_id, &run_id, limit),
        None => db.list_logs_by_task(task_id, limit),
    }
    .map_err(|e| e.to_string())?;
    Ok(logs.into_iter().map(log_to_dto).collect())
}

#[cfg(test)]
#[path = "scheduled_task_journal_tests.rs"]
mod journal_tests;

#[cfg(test)]
#[path = "tests/scheduled_delivery_flow_tests.rs"]
mod scheduled_delivery_flow_tests;
