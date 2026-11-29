use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tracing::{info, instrument, warn};

use crate::api::ai::acp::{AcpElicitationState, AcpPermissionState};
use crate::api::ai::agent_driver::approval::{
    resolve_app_reply, AgentElicitationReply, AgentInteractionKind, AgentInteractionReply,
    AgentPermissionReply, AgentReplyTarget,
};
use crate::api::butler_api::emit_butler_task_permission_state_changed;
use crate::db::conversation_db::{ConversationDatabase, Repository};
use crate::mcp::builtin_mcp::operation::types::PermissionDecision;
use crate::mcp::builtin_mcp::OperationState;

pub(crate) const OPERATION_PERMISSION_REQUEST_EVENT: &str = "operation-permission-request";
pub(crate) const OPERATION_PERMISSION_RESOLVED_EVENT: &str = "operation-permission-resolved";
pub(crate) const ACP_PERMISSION_REQUEST_EVENT: &str = "acp-permission-request";
pub(crate) const ACP_PERMISSION_RESOLVED_EVENT: &str = "acp-permission-resolved";
pub(crate) const ACP_ELICITATION_REQUEST_EVENT: &str = "acp-elicitation-request";
pub(crate) const ACP_ELICITATION_RESOLVED_EVENT: &str = "acp-elicitation-resolved";

#[tauri::command]
pub async fn list_acp_elicitation_requests(
    app_handle:AppHandle,conversation_id:i64,
)->Result<Vec<crate::api::ai::acp::AcpElicitationRequestEvent>,String> {
    if conversation_id<=0 {return Err("结构化提问读取需要有效会话编号".into());}
    Ok(app_handle.state::<AcpElicitationState>().list_forms(conversation_id).await)
}

#[tauri::command]
pub async fn list_presented_agent_permissions(app_handle: AppHandle, conversation_ids: Vec<i64>) -> Vec<serde_json::Value> {
    let requests = app_handle.state::<AcpPermissionState>().presented_permissions(&conversation_ids).await;
    requests.into_iter().map(|request| {
        let conversation_id = request.get("conversation_id").and_then(serde_json::Value::as_i64);
        with_assistant_name(&app_handle, conversation_id, request)
    }).collect()
}

#[tauri::command]
pub async fn list_pending_operation_permissions(app_handle: AppHandle, conversation_ids: Vec<i64>)
    -> Vec<serde_json::Value>
{
    let state = app_handle.state::<OperationState>();
    let mut events = Vec::new();
    for id in conversation_ids {
        for request in state.list_permission_requests_for_conversation(id).await {
            match serde_json::to_value(&request.event) {
                Ok(event) => events.push(with_assistant_name(&app_handle, Some(id), event)),
                Err(error) => warn!(conversation_id = id, error = %error, "Failed to serialize pending operation permission"),
            }
        }
    }
    events
}

/// 审批多半来自用户没在看的其他助手：按会话附上助手名，供审批卡标明是谁在请求。
fn with_assistant_name(app_handle: &AppHandle, conversation_id: Option<i64>, mut payload: serde_json::Value) -> serde_json::Value {
    if let (Some(id), Some(fields)) = (conversation_id, payload.as_object_mut()) {
        if !fields.contains_key("assistant_name") {
            if let Some(name) = crate::api::approval_attention::conversation_assistant_name(app_handle, id) {
                fields.insert("assistant_name".into(), name.into());
            }
        }
    }
    payload
}

const BUTLER_WINDOW_LABEL: &str = "butler_experiment";

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PermissionResolvedEvent {
    pub request_id: String,
    pub conversation_id: Option<i64>,
}

fn can_route_to_visible_butler_window(
    app_handle: &AppHandle,
    conversation_id: Option<i64>,
) -> bool {
    let Some(conversation_id) = conversation_id else {
        return false;
    };
    let Some(window) = app_handle.get_webview_window(BUTLER_WINDOW_LABEL) else {
        return false;
    };
    #[cfg(desktop)]
    if !window.is_visible().unwrap_or(false) {
        return false;
    }

    let db = match ConversationDatabase::new(app_handle) {
        Ok(db) => db,
        Err(error) => {
            warn!(conversation_id, error = %error, "Failed to open conversation database for permission routing");
            return false;
        }
    };
    let repo = match db.conversation_repo() {
        Ok(repo) => repo,
        Err(error) => {
            warn!(conversation_id, error = %error, "Failed to open conversation repository for permission routing");
            return false;
        }
    };
    let Some(conversation) = (match repo.read(conversation_id) {
        Ok(conversation) => conversation,
        Err(error) => {
            warn!(conversation_id, error = %error, "Failed to read conversation for permission routing");
            return false;
        }
    }) else {
        return false;
    };

    crate::mcp::builtin_mcp::templates::is_butler_conversation_kind(&conversation.conversation_kind)
}

pub(crate) fn emit_permission_request_event<T: Serialize>(
    app_handle: &AppHandle,
    event_name: &str,
    conversation_id: Option<i64>,
    payload: &T,
) -> Result<(), String> {
    let payload = serde_json::to_value(payload).map_err(|error| format!("权限请求序列化失败：{error}"))?;
    let payload = with_assistant_name(app_handle, conversation_id, payload);
    emit_permission_request_to_windows(app_handle, event_name, conversation_id, &payload)?;
    // 所有权限请求都经过这里：登记待审批（列表黄点/头像）并在用户没看到时发系统通知。
    if crate::api::approval_attention::is_permission_request_event(event_name) {
        crate::api::approval_attention::permission_requested(app_handle, event_name, conversation_id, &payload);
    }
    Ok(())
}

fn emit_permission_request_to_windows<T: Serialize>(
    app_handle: &AppHandle,
    event_name: &str,
    conversation_id: Option<i64>,
    payload: &T,
) -> Result<(), String> {
    if can_route_to_visible_butler_window(app_handle, conversation_id) {
        if let Err(error) = app_handle.emit_to(BUTLER_WINDOW_LABEL, event_name, payload) {
            warn!(
                event_name,
                conversation_id,
                error = %error,
                "Failed to emit permission request to Butler window, falling back to broadcast"
            );
        } else {
            return Ok(());
        }
    }

    app_handle.emit(event_name, payload).map_err(|error| error.to_string())
}

pub(crate) fn emit_permission_resolved_event(
    app_handle: &AppHandle,
    event_name: &str,
    payload: &PermissionResolvedEvent,
) -> Result<(), String> {
    if crate::api::approval_attention::is_permission_resolved_event(event_name) {
        crate::api::approval_attention::permission_resolved(app_handle, payload.conversation_id, event_name, &payload.request_id);
    }
    app_handle.emit(event_name, payload).map_err(|error| error.to_string())
}

/// 确认操作权限
#[tauri::command]
#[instrument(skip(app_handle))]
pub async fn confirm_operation_permission(
    app_handle: AppHandle,
    request_id: String,
    decision: String,
) -> Result<bool, String> {
    info!(request_id = %request_id, decision = %decision, "Processing permission confirmation");

    let decision = match decision.as_str() {
        "allow" => PermissionDecision::Allow,
        "allow_for_conversation" => PermissionDecision::AllowForConversation,
        "allow_for_assistant" => PermissionDecision::AllowForAssistant,
        "allow_and_save" => PermissionDecision::AllowAndSave,
        "deny" => PermissionDecision::Deny,
        _ => {
            warn!(decision = %decision, "Invalid permission decision");
            return Err(format!("Invalid decision: {}", decision));
        }
    };

    // 获取 OperationState
    let state = app_handle
        .try_state::<OperationState>()
        .ok_or_else(|| "OperationState not found".to_string())?;

    // 解决权限请求
    let resolved = state.resolve_permission_request(&request_id, decision).await;

    if let Some(resolution) = resolved {
        if let Err(error) = emit_permission_resolved_event(
            &app_handle,
            OPERATION_PERMISSION_RESOLVED_EVENT,
            &PermissionResolvedEvent {
                request_id: request_id.clone(),
                conversation_id: resolution.conversation_id,
            },
        ) {
            warn!(request_id = %request_id, error = %error, "Failed to emit operation permission resolution event");
        }
        if let Some(conversation_id) = resolution.conversation_id {
            emit_butler_task_permission_state_changed(
                &app_handle,
                conversation_id,
                "operation",
                false,
            )
            .await?;
        }
        if resolution.delivered {
            info!(request_id = %request_id, "Permission request resolved successfully");
            Ok(true)
        } else {
            warn!(request_id = %request_id, "Permission request receiver dropped before resolution");
            Err("Permission request receiver dropped before resolution".to_string())
        }
    } else {
        warn!(request_id = %request_id, "Permission request not found or already resolved");
        Err("Permission request not found or already resolved".to_string())
    }
}

/// The public typed entry point and legacy aliases use one resolution path.
/// Legacy aliases derive ownership from the saved request, not the active driver.
#[tauri::command]
pub async fn confirm_agent_interaction(
    app_handle: AppHandle,
    target: AgentReplyTarget,
    reply: AgentInteractionReply,
) -> Result<bool, String> {
    resolve_agent_interaction_response(&app_handle, target, reply).await
}

pub(crate) async fn resolve_agent_interaction_response(
    app_handle: &AppHandle,
    target: AgentReplyTarget,
    reply: AgentInteractionReply,
) -> Result<bool, String> {
    // Serialize only the short reply handoff, never the task/model execution. The persisted
    // intent and actual reply must describe the same answer when two windows submit together.
    static QUESTION_REPLY_LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    let _question_guard = if matches!(&reply, AgentInteractionReply::AskUserQuestion(_)) {
        Some(QUESTION_REPLY_LOCK.get_or_init(|| tokio::sync::Mutex::new(())).lock().await)
    } else { None };
    let mut history_key = None;
    if let AgentInteractionReply::AskUserQuestion(ref decision) = reply {
        let state = app_handle.state::<crate::mcp::builtin_mcp::interaction::InteractionState>();
        let request = state.get_ask_user_request(&target.request_id).await
            .ok_or("问题已结束或已回答，请刷新后重试")?;
        let scope = state.ask_user_request_scope(&target.request_id).await.ok_or("问题已结束")?;
        target.scope.validate(&scope, &target.request_id)?;
        let (answers, cancelled) = match decision {
            crate::api::ai::agent_driver::approval::AgentQuestionReply::Answer { answers } => {
                if answers.is_empty() { return Err("Answers cannot be empty".into()); }
                (answers.clone(), false)
            },
            crate::api::ai::agent_driver::approval::AgentQuestionReply::Cancel => (std::collections::HashMap::new(), true),
        };
        if let Some(task) = request.conversation_id {
            let conn = crate::db::conversation_db::ConversationDatabase::new(app_handle)
                .and_then(|db| db.get_connection()).map_err(|e| format!("保存问答记录前读取失败，尚未提交：{e}"))?;
            let is_task: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM butler_task_definition WHERE task_conversation_id=?1)", [task], |r| r.get(0),
            ).map_err(|e| format!("读取任务归属失败，尚未提交：{e}"))?;
            let native_butler_question = request.call_id.is_none()
                && (crate::db::butler_goal::is_butler(&conn, task).map_err(|e| e.to_string())?
                    || crate::db::butler_interactions::is_group_member(&conn, task).map_err(|e| e.to_string())?);
            if is_task || native_butler_question {
                let key = format!("request:{}", request.request_id);
                crate::db::butler_question_history::save(&conn, task, crate::db::butler_question_history::AnswerRecord {
                    key: key.clone(), questions: serde_json::to_value(request.questions).map_err(|e| e.to_string())?,
                    metadata: serde_json::to_value(request.metadata).map_err(|e| e.to_string())?, answers, cancelled,
                    delivery_status: "pending".into(),
                }).map_err(|e| format!("保存问答记录失败，尚未提交：{e:#}"))?;
                history_key = Some((task, key));
            }
        }
    }
    let resolved_question_id=if matches!(&reply,AgentInteractionReply::AskUserQuestion(_)) {Some(target.request_id.clone())} else {None};
    if let Some(id)=&resolved_question_id {
        let conn=crate::db::conversation_db::ConversationDatabase::new(app_handle).and_then(|db|db.get_connection()).map_err(|e|e.to_string())?;
        crate::db::butler_goal::validate_question(&conn,id,chrono::Utc::now().timestamp()).map_err(|e|e.to_string())?;
    }
    let resolution = resolve_app_reply(app_handle, target, reply).await?;
    if let Some(id)=resolved_question_id {
        let conn=crate::db::conversation_db::ConversationDatabase::new(app_handle).and_then(|db|db.get_connection()).map_err(|e|e.to_string())?;
        crate::db::butler_goal::finish_question(&conn,&id).map_err(|e|e.to_string())?;
    }
    if resolution.delivered {
        if let Some((task, key)) = history_key {
            let conn = crate::db::conversation_db::ConversationDatabase::new(app_handle)
                .and_then(|db| db.get_connection()).map_err(|e| format!("回复已送达，但记录状态未确认，请勿重复提交：{e}"))?;
            crate::db::butler_question_history::finish_delivery(&conn, task, &key)
                .map_err(|e| format!("回复已送达，但记录状态未确认，请勿重复提交：{e:#}"))?;
            let _ = app_handle.emit("butler_interactions_changed", task);
            crate::api::butler_peer::updated(app_handle);
        }
    }
    let event_name = match resolution.kind {
        AgentInteractionKind::Permission => Some(ACP_PERMISSION_RESOLVED_EVENT),
        AgentInteractionKind::Elicitation => Some(ACP_ELICITATION_RESOLVED_EVENT),
        AgentInteractionKind::AskUserQuestion => None,
    };
    if let Some(event_name) = event_name {
        if let Err(error) = emit_permission_resolved_event(app_handle, event_name, &PermissionResolvedEvent {
            request_id: resolution.request_id.clone(),
            conversation_id: resolution.scope.conversation_id,
        }) {
            warn!(request_id = %resolution.request_id, error = %error, "Failed to emit interaction resolution event");
        }
    }
    if resolution.kind == AgentInteractionKind::Permission {
        if let Some(conversation_id) = resolution.scope.conversation_id {
            // The decision has already been consumed and delivered. A secondary
            // notification failure must not tell callers to retry that decision.
            if let Err(error) = emit_butler_task_permission_state_changed(
                app_handle, conversation_id, "acp", false,
            ).await {
                warn!(conversation_id, error = %error, "Failed to refresh resolved Agent permission state");
            }
        }
    }
    if resolution.delivered {
        Ok(true)
    } else {
        Err(match resolution.kind {
            AgentInteractionKind::Permission => "ACP permission receiver dropped before resolution",
            AgentInteractionKind::Elicitation => "ACP elicitation receiver dropped before resolution",
            AgentInteractionKind::AskUserQuestion => "AskUserQuestion request not found or already resolved: receiver dropped before resolution",
        }.into())
    }
}

/// Compatibility route used by ACP, Claude, MCP and Feishu callers.
#[tauri::command]
#[instrument(skip(app_handle))]
pub async fn confirm_acp_permission(
    app_handle: AppHandle,
    request_id: String,
    option_id: Option<String>,
    cancelled: Option<bool>,
) -> Result<bool, String> {
    let state = app_handle.try_state::<AcpPermissionState>()
        .ok_or("AcpPermissionState not found")?;
    let decision = AgentPermissionReply::from_legacy(option_id, cancelled.unwrap_or(false))?;
    let scope = state.request_scope(&request_id).await
        .ok_or("ACP permission request not found or already resolved")?;
    resolve_agent_interaction_response(&app_handle,
        AgentReplyTarget { request_id, scope }, AgentInteractionReply::Permission(decision)).await
}

/// ACP form elicitation retains the existing action/value command contract.
#[tauri::command]
#[instrument(skip(app_handle, values))]
pub async fn confirm_acp_elicitation(
    app_handle: AppHandle,
    request_id: String,
    action: String,
    values: Option<std::collections::HashMap<String, serde_json::Value>>,
) -> Result<bool, String> {
    let state = app_handle.try_state::<AcpElicitationState>()
        .ok_or("AcpElicitationState not found")?;
    let decision = match action.as_str() {
        "accept" => AgentElicitationReply::Accept { values: values.unwrap_or_default() },
        "decline" => AgentElicitationReply::Decline,
        "cancel" => AgentElicitationReply::Cancel,
        other => return Err(format!("Unknown ACP elicitation action: {other}")),
    };
    let scope = state.request_scope(&request_id).await
        .ok_or("ACP elicitation request not found or already resolved")?;
    resolve_agent_interaction_response(&app_handle,
        AgentReplyTarget { request_id, scope }, AgentInteractionReply::Elicitation(decision)).await
}

/// Retain the frontend Codex alias without a second decision implementation.
#[tauri::command]
#[instrument(skip(app_handle))]
pub async fn confirm_codex_permission(
    app_handle: AppHandle,
    request_id: String,
    option_id: Option<String>,
    cancelled: Option<bool>,
) -> Result<bool, String> {
    confirm_acp_permission(app_handle, request_id, option_id, cancelled).await
}
