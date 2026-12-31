pub mod butler_control;
#[cfg(desktop)]
pub mod cua;
pub mod butler_group;
pub mod group_apps;
pub mod butler_group_runtime;
mod butler_group_router;
pub mod ai;
pub mod ai_api;
pub(crate) mod agent_model_cache;
#[cfg(desktop)]
pub(crate) mod agent_model_prewarm;
pub mod assistant_api;
pub mod agent_workspace_api;
#[cfg(desktop)]
pub mod chat_file_preview;
pub(crate) mod approval_attention;
pub mod attachment_api;
pub mod butler_api;
pub(crate) mod butler_reporting;
pub(crate) mod butler_capabilities;
pub(crate) mod butler_delivery;
pub mod butler_contact_activity;
pub mod butler_memory;
pub mod vault_api;
pub mod butler_progress;
pub mod butler_peer;
pub mod butler_work;
pub mod conversation_api;
pub mod copilot_api;
#[cfg(desktop)]
pub mod copilot_lsp;
pub mod copilot_token_manager;
pub mod export_api;
pub mod deepseek_api;
pub mod genai_client;
pub(crate) mod vertex;
#[cfg(test)]
pub(crate) mod live_test_client;
pub mod highlight_api;
pub mod llm_api;
pub mod local_agent_defaults;
pub(crate) mod local_agent_dirs;
pub mod message_preview;
pub mod mobile_capability;
pub mod mobile_recovery;
pub mod mobile_tasks;
pub mod office_api;
pub mod office_save;
pub(crate) mod magpie;
pub(crate) mod moss;
pub(crate) mod opencode_go;
pub(crate) mod provider_quota;
pub mod operation_api;
pub mod plugin_api;
pub mod scheduled_task_api;
pub mod skill_api;
pub mod system_api;
pub mod todo_api;
pub mod token_statistics_api;
pub mod updater_api;
pub mod worktree_api;

#[cfg(test)]
mod tests;

pub(crate) mod butler_assistant_tools;

#[cfg(desktop)]
#[tauri::command]
pub async fn cua_capabilities(window: tauri::WebviewWindow) -> Result<serde_json::Value, String> {
    // Read-only detection is used by both the model settings and private chat.
    if !matches!(window.label(), "butler_experiment" | "config") {
        return Err("只能在管家私聊或设置中检测实时协助".into());
    }
    #[cfg(any(windows, target_os = "macos"))]
    let available = true;
    #[cfg(not(any(windows, target_os = "macos")))]
    let available = tokio::task::spawn_blocking(crate::cua::portable::available).await.unwrap_or(false);
    Ok(serde_json::json!({"available": available, "reason": if available { "" } else { "当前系统的共享服务不可用" }}))
}
