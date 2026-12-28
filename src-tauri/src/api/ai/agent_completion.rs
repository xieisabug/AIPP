use crate::api::ai::title::maybe_generate_title_from_conversation_if_needed;
use crate::db::assistant_db::AssistantDatabase;
use crate::db::conversation_db::{ConversationDatabase, Repository};
use crate::db::system_db::FeatureConfig;
use crate::FeatureConfigState;

#[cfg(test)]
#[path = "chat_execution_tests.rs"]
mod chat_execution_tests;
use std::collections::HashMap;
use tauri::{Emitter, Manager};
use tracing::warn;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentKind {
    Codex,
    ClaudeCode,
    Acp,
    Pi,
    Cursor,
    OpenCode,
    Kiro,
    Antigravity,
}

impl AgentKind {
    fn display_name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::ClaudeCode => "Claude Code",
            Self::Acp => "ACP",
            Self::Pi => "Pi",
            Self::Cursor => "Cursor",
            Self::OpenCode => "OpenCode",
            Self::Kiro => "Kiro",
            Self::Antigravity => "Antigravity",
        }
    }
}

fn notification_enabled(
    config_feature_map: &HashMap<String, HashMap<String, FeatureConfig>>,
) -> bool {
    config_feature_map
        .get("display")
        .and_then(|config| config.get("notification_on_completion"))
        .is_some_and(|config| matches!(config.value.as_str(), "true" | "1"))
}

fn truncate_notification_body(content: &str) -> String {
    if content.chars().count() > 60 {
        format!("{}...", content.chars().take(57).collect::<String>())
    } else {
        content.to_string()
    }
}

type ConfigMap = HashMap<String, HashMap<String, FeatureConfig>>;

fn butler_reply_notifications_enabled(config: &ConfigMap) -> bool {
    config.get("display").and_then(|c| c.get("notification_on_butler_reply"))
        .is_none_or(|c| !matches!(c.value.as_str(), "false" | "0"))
}

pub(crate) fn notify_butler_reply(app: &tauri::AppHandle, conversation_id: i64, name: &str, content: &str, config: &ConfigMap) {
    if !butler_reply_notifications_enabled(config) || matches!(content.trim(), "" | "[[NO_REPLY]]") {
        return;
    }
    let app_focused = app.webview_windows().keys().any(|label| crate::utils::window_utils::is_window_focused(app, label));
    if app_focused {
        return;
    }
    let body = truncate_notification_body(crate::utils::reply_quote::strip(content));
    crate::conversation_notification::show(app, Some(conversation_id), format!("{name} 回复了消息"), body, true);
}

#[cfg(any(target_os = "windows", test))]
fn is_normal_reply(kind: &str, hidden: bool, message_id: Option<i64>, content: &str) -> bool {
    matches!(kind, "normal" | "normal_archive")
        && !hidden
        && message_id.is_some()
        && !matches!(content.trim(), "" | "[[NO_REPLY]]")
}

pub(super) fn notify_completion(app: &tauri::AppHandle, conversation_id: i64, message_id: Option<i64>, content: &str, config: &ConfigMap, agent: Option<AgentKind>) {
    let lookup = ConversationDatabase::new(app).map_err(crate::errors::AppError::from)
        .and_then(|db| db.conversation_repo());
    let repo = match lookup {
        Ok(repo) => repo,
        Err(error) => {
            warn!(conversation_id, %error, "failed to open conversation repository for reply notification");
            return;
        }
    };
    let Ok(Some(conversation)) = repo.read(conversation_id) else { return };
    let kind = conversation.conversation_kind.as_str();
    // 普通模型（含非流式）和原生 Agent 在这里汇合。未读独立于系统通知开关，
    // 管家私聊和群聊则只认公开回复的已读记录。
    #[cfg(target_os = "windows")]
    if is_normal_reply(kind, conversation.is_hidden_from_normal_chat_list, message_id, content) {
        if let Err(error) = app.emit_to("chat_ui", "normal_reply_received", conversation_id) {
            warn!(conversation_id, %error, "failed to publish normal chat unread event");
        }
    }
    if kind == crate::scheduler::escalation::APPROVAL_KIND {
        return;
    }
    if kind == crate::db::butler_group::MEMBER_KIND {
        return; // 群成员只有在回复正式公开后才通知。
    }
    let reply;
    let content = if matches!(kind, "butler_main" | "butler_contact") {
        let Some(id) = message_id else { return };
        reply = match repo.public_butler_reply(conversation_id, id) {
            Ok(Some(text)) => text,
            Ok(None) => return,
            Err(error) => {
                warn!(conversation_id, %error, "failed to read Butler reply for notification");
                return;
            }
        };
        let _ = app.emit("butler_reply_received", conversation_id);
        reply.as_str()
    } else { content };
    if kind == "butler_main" {
        let name = config.get("experimental").and_then(|c| c.get("butler_display_name"))
            .map(|c| c.value.trim()).filter(|s| !s.is_empty()).unwrap_or("总管家");
        notify_butler_reply(app, conversation_id, name, content, config);
        return;
    }
    let name = || conversation.assistant_id
        .and_then(|id| AssistantDatabase::new(app).ok()?.get_assistant(id).ok()).map(|a| a.name);
    if kind == "butler_contact" {
        notify_butler_reply(app, conversation_id, &name().unwrap_or_else(|| "助手".into()), content, config);
        return;
    }
    if !notification_enabled(config) || crate::utils::window_utils::is_chat_or_ask_window_focused(app) {
        return;
    }
    let label = agent.map(|a| format!("{} 已完成", a.display_name())).unwrap_or_else(|| "AI 消息完成".into());
    let title = name().map(|n| format!("{label} - {n}")).unwrap_or(label);
    crate::conversation_notification::show(app, Some(conversation_id), title, truncate_notification_body(content), false);
}

pub(crate) fn format_interruption_notification_body(
    conversation_id: i64,
    stage: &str,
    reason: &str,
) -> String {
    let trimmed = reason.trim();
    let detail = if trimmed.is_empty() {
        "底层未提供具体错误原因（连接中断或进程被系统冻结）"
    } else {
        trimmed
    };
    let summary = format!("会话 #{conversation_id}（{stage}）: {detail}");
    if summary.chars().count() > 140 {
        format!("{}...", summary.chars().take(137).collect::<String>())
    } else {
        summary
    }
}

/// Send an "AI reply interrupted" system notification when enabled by `notification_on_completion`.
/// Returns true if a notification dispatch was triggered.
#[allow(dead_code)]
pub(crate) fn notify_interruption(
    app: &tauri::AppHandle,
    conversation_id: i64,
    stage: &str,
    reason: &str,
    config: &ConfigMap,
    force_when_foreground: bool,
) -> bool {
    if !notification_enabled(config) {
        return false;
    }
    if !force_when_foreground && crate::utils::window_utils::is_chat_or_ask_window_focused(app) {
        return false;
    }
    let conversation = ConversationDatabase::new(app)
        .ok()
        .and_then(|db| db.conversation_repo().ok())
        .and_then(|repo| repo.read(conversation_id).ok().flatten());
    if conversation.as_ref().is_some_and(|c| c.conversation_kind == crate::scheduler::escalation::APPROVAL_KIND) {
        return false;
    }
    let assistant_name = conversation
        .and_then(|c| c.assistant_id)
        .and_then(|id| AssistantDatabase::new(app).ok()?.get_assistant(id).ok())
        .map(|a| a.name);
    let title = assistant_name
        .map(|n| format!("回复被中断 - {n}"))
        .unwrap_or_else(|| "回复被中断".to_string());
    let body = format_interruption_notification_body(conversation_id, stage, reason);
    crate::conversation_notification::show_with_kind(
        app,
        Some(conversation_id),
        title,
        body,
        false,
        "interrupted",
    );
    true
}

pub async fn handle_agent_success(
    app_handle: &tauri::AppHandle,
    window: &tauri::Window,
    conversation_id: i64,
    content: &str,
    message_id: i64,
    agent_kind: AgentKind,
) {
    if !super::events::output_goal_current(app_handle,conversation_id,Some(message_id)) {return;}
    let config_feature_map = app_handle
        .state::<FeatureConfigState>()
        .config_feature_map
        .lock()
        .await
        .clone();

    if let Err(error) = maybe_generate_title_from_conversation_if_needed(
        app_handle,
        conversation_id,
        config_feature_map.clone(),
        window.clone(),
        "agent_success",
    )
    .await
    {
        warn!(conversation_id, agent = agent_kind.display_name(), error = %error, "failed to schedule Agent title generation");
    }

    notify_completion(app_handle, conversation_id, Some(message_id), content, &config_feature_map, Some(agent_kind));
}

#[cfg(test)]
#[path = "agent_completion_tests.rs"]
mod unread_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn feature_config(key: &str, value: &str) -> FeatureConfig {
        FeatureConfig {
            id: None,
            feature_code: "display".to_string(),
            key: key.to_string(),
            value: value.to_string(),
            data_type: "boolean".to_string(),
            description: None,
        }
    }

    #[test]
    fn test_butler_reply_notification_defaults_on_and_respects_its_own_switch() {
        let mut config = ConfigMap::new();
        assert!(butler_reply_notifications_enabled(&config));
        let display = config.entry("display".into()).or_default();
        display.insert("notification_on_completion".into(), feature_config("notification_on_completion", "true"));
        display.insert("notification_on_butler_reply".into(), feature_config("notification_on_butler_reply", "false"));
        assert!(!butler_reply_notifications_enabled(&config));
    }

    #[test]
    fn test_agent_notification_is_disabled_by_default() {
        assert!(!notification_enabled(&HashMap::new()));
    }

    #[test]
    fn test_agent_notification_uses_unified_display_switch() {
        let config = HashMap::from([(
            "display".to_string(),
            HashMap::from([(
                "notification_on_completion".to_string(),
                feature_config("notification_on_completion", "true"),
            )]),
        )]);

        assert!(notification_enabled(&config));

        let disabled = HashMap::from([(
            "display".to_string(),
            HashMap::from([(
                "notification_on_completion".to_string(),
                feature_config("notification_on_completion", "false"),
            )]),
        )]);
        assert!(!notification_enabled(&disabled));
    }

    #[test]
    fn test_agent_notification_body_truncates_unicode_safely() {
        let body = truncate_notification_body(&"好".repeat(61));
        assert_eq!(body.chars().count(), 60);
        assert!(body.ends_with("..."));
    }

    #[test]
    fn test_interruption_notification_body_includes_conversation_id_and_reason() {
        let body = format_interruption_notification_body(88, "stream", "TLS handshake timed out");
        assert!(body.contains("#88"));
        assert!(body.contains("stream"));
        assert!(body.contains("TLS handshake timed out"));

        let fallback = format_interruption_notification_body(99, "process_freeze", "   ");
        assert!(fallback.contains("#99"));
        assert!(fallback.contains("底层未提供具体错误原因"));
    }
}
