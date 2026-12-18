//! 原生 Agent 在后台无人值守运行（主动整理、定时任务）时的权限档位。
//!
//! 两层审核：先用智能体自己的「自动审核」档（没有的就用「每次询问」），它放行的直接执行；
//! 它要询问的由 AIPP 自动审核，AIPP 不通过就拒绝。不比助手自己设置的档位更宽：
//! 用户选了「每次询问」「不问询」「规划」这类更严的档位时保持原样，只把更宽的档位收紧到自动审核。
//!
//! 有的自动审核拦下操作后不会转来询问 AIPP，而是直接告诉模型被拒（Cursor、Claude Code auto）。
//! 定时任务给这类驱动额外提供 AIPP 自己的命令与文件工具，被拦下的操作改用它们重试，由 AIPP 审核。

use crate::db::message_preview::SCHEDULED_RUN_KIND;
use crate::proactive::tools::PROACTIVE_RUN_KIND;

/// 用户不在场的后台运行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnattendedKind {
    Proactive,
    Scheduled,
    Approval,
}

impl UnattendedKind {
    pub(crate) fn of(conversation_kind: &str) -> Option<Self> {
        match conversation_kind {
            PROACTIVE_RUN_KIND => Some(Self::Proactive),
            SCHEDULED_RUN_KIND => Some(Self::Scheduled),
            crate::scheduler::escalation::APPROVAL_KIND => Some(Self::Approval),
            _ => None,
        }
    }
}

/// 读取会话类型判断是否为后台运行；读取失败按普通会话处理（普通会话走原审批流程，不会自动放行）。
pub(crate) fn conversation_unattended_kind(app: &tauri::AppHandle, conversation_id: i64) -> Option<UnattendedKind> {
    crate::mcp::butler_tools::conversation_kind(app, Some(conversation_id))
        .ok()
        .and_then(|kind| UnattendedKind::of(&kind))
}

/// Claude Code：每次询问 / 不问询 / 规划保持，其余（含跳过审核）用自动审核。
pub(crate) fn claude_permission_mode(configured: Option<&str>) -> &'static str {
    match configured {
        Some("default") => "default",
        Some("dontAsk") => "dontAsk",
        Some("plan") => "plan",
        _ => "auto",
    }
}

/// Antigravity：每次询问 / 规划保持，其余（含跳过审核）用自动审核。
pub(crate) fn antigravity_mode(configured: Option<&str>) -> &'static str {
    match configured {
        Some("default") => "default",
        Some("plan") => "plan",
        _ => "auto",
    }
}

/// Codex 没有单独的自动审核档：沙箱内直接执行就是它自己的第一层，越出沙箱时才询问。
/// 审核人固定交给 AIPP（Codex 自己的审核子代理拒绝后 AIPP 看不到，无法接管）。
pub(crate) fn codex_approval_policy(configured: Option<&str>) -> &'static str {
    match configured {
        Some("untrusted") => "untrusted",
        _ => "on-request",
    }
}

pub(crate) fn codex_sandbox(configured: Option<&str>) -> &'static str {
    match configured {
        Some("read-only") => "read-only",
        _ => "workspace-write",
    }
}

pub(crate) const CODEX_APPROVALS_REVIEWER: &str = "user";

/// 没有自动审核档的驱动一律每次询问；Cursor 只有「自动审核 / 跳过审核」，固定自动审核。
pub(crate) fn native_wire_permission(driver: &str, configured_antigravity: Option<&str>) -> Option<(&'static str, &'static str)> {
    match driver {
        "pi" => Some(("pi_approval", "all")),
        "kiro" => Some(("kiro_autopilot", "off")),
        "cursor" => Some(("cursor_auto_review", "on")),
        "opencode" => Some(("opencode_permission", "ask")),
        "antigravity" => Some(("antigravity_mode", antigravity_mode(configured_antigravity))),
        _ => None,
    }
}

/// 自动审核拦下后不会转来询问 AIPP 的驱动：定时任务需要提供 AIPP 命令与文件工具作为接管路线。
pub(crate) fn needs_operation_fallback(driver: &str, claude_configured: Option<&str>) -> bool {
    match driver {
        "cursor" => true,
        crate::api::ai::claude_sdk::CLAUDE_SDK_API_TYPE => claude_permission_mode(claude_configured) == "auto",
        _ => false,
    }
}

/// 接管路线可用的 AIPP 工具（`aipp:operation`）。
pub(crate) const OPERATION_FALLBACK_TOOLS: &[&str] = &["execute_bash", "get_bash_output", "write_file", "edit_file"];

/// 追加到定时任务系统提示里的接管说明。
pub(crate) const OPERATION_FALLBACK_PROMPT: &str = "\n\n<unattended_fallback>\n你自带的工具调用如果被你自己的自动审核拦下（提示被拒绝、被阻止或需要确认），不要放弃也不要反复用同一个工具重试：\
改用 AIPP 提供的 execute_bash、write_file、edit_file 完成同一步，它们会经过 AIPP 的自动审核。AIPP 也拒绝时，在最终回复里说明卡在哪一步。\n</unattended_fallback>";

/// 停止后台运行的当前一轮（停止令牌触发或超时），并把未结束的消息标记结束。
pub(crate) async fn stop_background_turn(app: &tauri::AppHandle, conversation_id: i64) {
    match super::lifecycle::lookup_session(app, conversation_id).await {
        Ok(Some(session)) => {
            if let Err(error) = session.handle.cancel_current_prompt().await {
                tracing::warn!(conversation_id, %error, "failed to cancel background agent turn");
            }
        }
        Ok(None) => {}
        Err(error) => tracing::warn!(conversation_id, %error, "failed to look up background agent session"),
    }
    if let Ok(db) = crate::db::conversation_db::ConversationDatabase::new(app) {
        if let Ok(repo) = db.message_repo() {
            let _ = repo.finish_pending_messages(conversation_id);
        }
    }
}

pub(crate) struct FinishedReply {
    pub message_id: i64,
    pub message_type: String,
    pub content: String,
    pub metadata_json: Option<String>,
}

/// 同一轮可能先有中间回复再失败，必须按消息顺序一起查成功和失败终态。
pub(crate) fn finished_reply(
    conn: &rusqlite::Connection,
    conversation_id: i64,
    user_message_id: i64,
) -> rusqlite::Result<Option<FinishedReply>> {
    use rusqlite::OptionalExtension;
    conn.query_row(
        "SELECT id, message_type, content, metadata_json FROM message
         WHERE conversation_id = ?1 AND parent_id = ?2 AND message_type IN ('response', 'error') AND finish_time IS NOT NULL
         ORDER BY id DESC LIMIT 1",
        rusqlite::params![conversation_id, user_message_id],
        |row| Ok(FinishedReply {
            message_id: row.get(0)?,
            message_type: row.get(1)?,
            content: row.get(2)?,
            metadata_json: row.get(3)?,
        }),
    )
    .optional()
}

/// 后台临时会话结束后释放智能体进程，避免常驻泄漏。
pub(crate) async fn release_background_session(app: &tauri::AppHandle, conversation_id: i64) {
    use tauri::Manager;
    if let Some(state) = app.try_state::<crate::AcpSessionState>() {
        state.sessions.lock().await.remove(&conversation_id);
    }
    if let Some(state) = app.try_state::<crate::CodexSessionState>() {
        if let Some(entry) = state.sessions.lock().await.remove(&conversation_id) {
            entry.handle.shutdown("后台临时会话结束，释放 Codex 进程".to_string());
        }
    }
    if let Some(state) = app.try_state::<crate::ClaudeSessionState>() {
        state.sessions.lock().await.remove(&conversation_id);
    }
    super::native_agents::release_conversation(conversation_id).await;
}

#[cfg(test)]
#[path = "unattended_tests.rs"]
mod tests;
