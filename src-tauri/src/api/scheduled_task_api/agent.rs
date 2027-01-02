//! Agent 助手执行定时任务：在隐藏的运行会话里把任务交给本机智能体跑一轮，等它结束后取最终回复。
//!
//! 工具与准入和普通模型相同：AIPP 工具经 MCP 桥接走 `scheduler::gate`，智能体自己要询问的操作由
//! AIPP 自动审核（见 `scheduler::agent_run`、`agent_driver::unattended`）。停止或超时会打断这一轮，
//! 结束后释放智能体进程。

use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use tauri::Manager;
use tokio_util::sync::CancellationToken;

use super::{
    log_task_message, suppress_completion_notification, RunError, ScheduledRunOutcome,
    AGENTIC_LOOP_TOTAL_TIMEOUT_SECS,
};
use crate::api::ai::agent_driver::unattended::{
    release_background_session, stop_background_turn, FinishedReply, OPERATION_FALLBACK_PROMPT,
};
use crate::api::assistant_api::AssistantDetail;
use crate::api::conversation_api::strip_mcp_tool_call_segments;
use crate::db::butler_execution::agent_final_text;
use crate::db::conversation_db::{Conversation, ConversationDatabase, Repository};
use crate::db::scheduled_task_db::{ScheduledTask, ScheduledTaskDatabase, RUN_CANCELLED};
use crate::scheduler::agent_run;

const POLL_INTERVAL: Duration = Duration::from_millis(400);

pub(super) struct AgentRun<'a> {
    pub app_handle: &'a tauri::AppHandle,
    pub task: &'a ScheduledTask,
    pub has_fixed_operations: bool,
    pub run_id: &'a str,
    pub scheduled_for: DateTime<Utc>,
    pub cancel_token: CancellationToken,
    pub assistant_detail: &'a AssistantDetail,
    pub assistant_name: &'a str,
    pub driver: &'a str,
}

enum Ending {
    Finished(FinishedReply),
    Cancelled,
    Timeout,
}

pub(super) async fn dispatch(
    app: &tauri::AppHandle,
    assistant: &AssistantDetail,
    conversation_id: i64,
    message_id: i64,
    system_prompt: String,
    task_prompt: String,
    display_prompt: String,
) -> Result<(), String> {
    // ── 交给智能体 ──────────────────────────────────────────────────────
    let window = crate::api::butler_api::resolve_or_create_butler_execution_window(app)
        .map_err(|e| format!("获取智能体执行窗口失败：{e}"))?;
    let mut feature_configs = app.state::<crate::FeatureConfigState>().config_feature_map.lock().await.clone();
    suppress_completion_notification(&mut feature_configs);
    let messages = vec![("user".to_string(), task_prompt.clone(), Vec::new())];
    let overrides = None;
    let request = crate::api::ai::agent_driver::AgentTurnRequest {
        assistant,
        conversation_id,
        native_butler_role: Some(system_prompt),
        source_message_id: Some(message_id),
        prompt: task_prompt.clone(),
        display_prompt,
        override_model_id: None,
        overrides: &overrides,
        feature_configs: &feature_configs,
        messages: &messages,
    };
    match crate::api::ai::agent_driver::send_turn(app.clone(), window, request).await {
        Ok(response) => match response.error_message {
            Some(error) => Err(format!("智能体启动失败：{error}")),
            None => Ok(()),
        },
        Err(error) => Err(format!("智能体派发失败：{error}")),
    }
}

pub(super) async fn execute(run: AgentRun<'_>, mut system_prompt: String, task_prompt: String) -> Result<ScheduledRunOutcome, RunError> {
    let app = run.app_handle;
    let failed = |e: String| RunError::Failed(e);
    if agent_run::operation_fallback_needed(app, run.assistant_detail, run.driver) {
        system_prompt.push_str(OPERATION_FALLBACK_PROMPT);
    }

    // ── 隐藏的运行会话（先登记类型与运行关联，智能体准备工具和权限时按它判断） ──
    let db = ConversationDatabase::new(app).map_err(|e| failed(e.to_string()))?;
    let now = Utc::now();
    let conversation = db
        .conversation_repo()
        .map_err(|e| failed(e.to_string()))?
        .create(&Conversation {
            id: 0,
            name: run.task.run_title(run.scheduled_for),
            assistant_id: Some(run.task.assistant_id),
            created_time: now,
            updated_time: now,
            conversation_kind: crate::db::message_preview::SCHEDULED_RUN_KIND.to_string(),
            parent_butler_conversation_id: None,
            source_task_title: run.task.is_webhook().then(|| run.run_id.to_owned()),
            is_hidden_from_normal_chat_list: true,
            channel_source: run.task.is_webhook().then(|| "webhook".into()),
            butler_task_status: None,
            butler_task_summary: None,
            butler_task_finalized_at: None,
        })
        .map_err(|e| failed(format!("登记运行会话失败: {e}")))?;
    let conversation_id = conversation.id;
    if !run.task.is_webhook() {
        ScheduledTaskDatabase::new(app)
            .and_then(|db| db.set_run_conversation(run.run_id, conversation_id))
            .map_err(|e| failed(format!("关联运行 {} 与会话 {conversation_id} 失败：{e}", run.run_id)))?;
    }
    let _registration = agent_run::register(
        conversation_id,
        agent_run::ActiveRun {
            task: run.task.clone(),
            has_fixed_operations: run.has_fixed_operations,
            assistant_name: run.assistant_name.to_string(),
            run_id: run.run_id.to_string(),
            cancel: run.cancel_token.clone(),
        },
    );
    let user_message = crate::api::ai_api::save_message_with_metadata(
        &db,
        None,
        conversation_id,
        "user".to_string(),
        task_prompt.clone(),
        None,
        None,
        Some(now),
        Some(now),
        0,
        None,
        None,
        None,
    )
    .map_err(|e| failed(format!("写入任务指令失败：{e}")))?;
    log_task_message(app, run.task.id, run.run_id, "assistant", format!("助手: {} / 智能体: {}", run.assistant_name, run.driver));

    let dispatched = dispatch(
        app, run.assistant_detail, conversation_id, user_message.id,
        system_prompt, task_prompt.clone(), task_prompt,
    ).await;
    let ending = match dispatched {
        Ok(()) => wait_for_turn(app, conversation_id, user_message.id, &run.cancel_token).await,
        Err(error) => {
            release_background_session(app, conversation_id).await;
            return Err(failed(error));
        }
    };
    if matches!(ending, Ending::Cancelled | Ending::Timeout) {
        stop_background_turn(app, conversation_id).await;
    }
    release_background_session(app, conversation_id).await;

    let outcome = into_outcome(ending, conversation_id, run.driver, &run.task.deliver_policy, || {
        partial_reply(app, conversation_id)
    });
    log_task_message(app, run.task.id, run.run_id, "loop_done", format!("status={}, end_reason={}", outcome.status, outcome.end_reason));
    if let Some(text) = outcome.text.as_deref().filter(|t| !t.is_empty()) {
        log_task_message(app, run.task.id, run.run_id, "response", text);
    }
    Ok(outcome)
}

async fn wait_for_turn(app: &tauri::AppHandle, conversation_id: i64, user_message_id: i64, cancel: &CancellationToken) -> Ending {
    let deadline = Instant::now() + Duration::from_secs(AGENTIC_LOOP_TOTAL_TIMEOUT_SECS);
    let activity = app.state::<crate::ConversationActivityManager>();
    loop {
        if cancel.is_cancelled() {
            return Ending::Cancelled;
        }
        if Instant::now() >= deadline {
            return Ending::Timeout;
        }
        if !activity.get_runtime_state(conversation_id).await.is_running {
            if let Some(reply) = finished_reply(app, conversation_id, user_message_id) {
                return Ending::Finished(reply);
            }
        }
        tokio::select! {
            _ = cancel.cancelled() => {}
            _ = tokio::time::sleep(POLL_INTERVAL) => {}
        }
    }
}

/// 这一轮最后一条已结束的回复（失败时智能体会把它改成 `error`）。
pub(super) fn finished_reply(app: &tauri::AppHandle, conversation_id: i64, user_message_id: i64) -> Option<FinishedReply> {
    let conn = ConversationDatabase::new(app).ok()?.get_connection().ok()?;
    crate::api::ai::agent_driver::unattended::finished_reply(&conn, conversation_id, user_message_id)
        .ok().flatten()
}

/// 停止或超时前智能体已经写出的回复正文。
fn partial_reply(app: &tauri::AppHandle, conversation_id: i64) -> Option<String> {
    let conn = ConversationDatabase::new(app).ok()?.get_connection().ok()?;
    let content: String = conn
        .query_row(
            "SELECT content FROM message WHERE conversation_id = ?1 AND message_type = 'response' ORDER BY id DESC LIMIT 1",
            [conversation_id],
            |row| row.get(0),
        )
        .ok()?;
    let text = strip_mcp_tool_call_segments(&content);
    (!text.is_empty()).then_some(text)
}

fn into_outcome(
    ending: Ending,
    conversation_id: i64,
    driver: &str,
    policy: &str,
    partial_reply: impl FnOnce() -> Option<String>,
) -> ScheduledRunOutcome {
    let base = ScheduledRunOutcome {
        conversation_id: Some(conversation_id),
        llm_model_name: Some(driver.to_string()),
        ..ScheduledRunOutcome::failed("error", String::new(), None)
    };
    match ending {
        Ending::Finished(reply) if reply.message_type == "error" => ScheduledRunOutcome {
            final_message_id: Some(reply.message_id),
            error: Some(format!("智能体执行失败：{}", reply.content.trim())),
            ..base
        },
        Ending::Finished(reply) => {
            // 最终答复的字符偏移基于含进度和工具片段的原文。明确为空时不能回退到进度文字。
            let answer = agent_final_text(&reply.content, reply.metadata_json.as_deref()).unwrap_or(reply.content);
            let text = strip_mcp_tool_call_segments(&answer);
            ScheduledRunOutcome { final_message_id: Some(reply.message_id), ..base }.finish_reply(&text, policy)
        }
        Ending::Cancelled => ScheduledRunOutcome {
            status: RUN_CANCELLED.to_string(),
            end_reason: "cancelled".to_string(),
            error: Some("任务已手动停止，已产生的外部操作无法撤回".to_string()),
            text: partial_reply(),
            ..base
        },
        Ending::Timeout => ScheduledRunOutcome {
            end_reason: "timeout".to_string(),
            error: Some(format!(
                "执行超时：超过总时限 {AGENTIC_LOOP_TOTAL_TIMEOUT_SECS}s，任务未完成，已产生的外部操作无法撤回"
            )),
            text: partial_reply(),
            ..base
        },
    }
}

#[cfg(test)]
#[path = "agent_tests.rs"]
mod tests;
