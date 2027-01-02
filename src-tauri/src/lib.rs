#![recursion_limit = "256"]

pub mod acp_mcp_bridge;
mod api;
mod artifacts;
#[cfg(desktop)]
mod cua;
mod modelbest;
mod db;
pub mod decision;
mod errors;
mod external_channels;
mod feishu;
mod host_bridge;
mod mcp;
#[cfg(all(feature = "review-eval", desktop))]
pub use mcp::tool_review::review_eval::run_review_eval;
mod plugin;
mod scheduler;
mod proactive;
mod skills;
mod mobile_files;
mod mobile_native;
mod mobile_system_ui;
mod slash;
mod state;
mod sync;
pub use sync::prepare_assistant_recovery;
mod template_engine;
mod utils;
mod vault;
mod webview_autofill;
#[cfg(any(windows, target_os = "macos"))]
mod diagnostic_files;
#[cfg(windows)]
mod memory_diagnostics;
mod window;
mod conversation_notification;
mod onboarding;

pub use crate::feishu::{
    debug_build_feishu_interactive_payload, debug_build_feishu_markdown_card,
    debug_describe_feishu_markdown_blocks,
};

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

use crate::api::ai::acp::{
    get_acp_session_state, set_acp_session_config_option, AcpElicitationState, AcpPermissionState,
};
use crate::api::ai_api::{
    ask_ai, cancel_ai, enqueue_conversation_message, get_activity_focus,
    get_conversation_runtime_state, get_shine_state, list_queued_conversation_messages,
    list_running_conversation_ids,
    promote_queued_conversation_message, regenerate_ai, regenerate_conversation_title,
    cancel_queued_interrupt, send_queued_conversation_message_now, tool_result_continue_ask_ai,
};
use crate::api::assistant_api::{
    add_assistant, add_assistant_workspace, bulk_update_assistant_mcp_tools, copy_assistant,
    delete_assistant, ensure_acp_session_connected, export_assistant, get_acp_launch_diagnostics,
    get_acp_working_directory, get_agent_runtime_info, get_assistant, get_assistant_field_value,
    get_agent_model_options, get_codex_agent_defaults, get_assistant_mcp_servers_with_tools,
    get_assistant_workspaces, get_assistants, import_assistant, remove_assistant_workspace,
    save_assistant, set_primary_assistant_workspace, update_assistant_mcp_config,
    update_assistant_mcp_tool_config, update_assistant_model_config_value,
};
use crate::api::assistant_api::type_switch::{preview_assistant_type_switch, stop_assistant_type_switch_work, switch_assistant_type};
use crate::api::attachment_api::{add_attachment, open_attachment_with_default_app};
use crate::api::butler_api::{
    get_butler_task_detail, list_butler_tasks, list_butler_tasks_paginated,
    list_butler_contact_previews, search_butler_messages, get_butler_cache_activity, open_butler_contact, reset_butler_contact_conversation, load_butler_main_conversation, reset_butler_main_conversation,
};
use crate::api::conversation_api::{
    create_conversation_with_messages, create_message, delete_chat_message, delete_conversation, fork_conversation,
    conversation_exists, get_agent_activity_detail, get_conversation_message, get_conversation_with_messages, list_conversations, search_conversations,
    update_assistant_message, update_conversation, update_message_content,
};
use crate::api::copilot_api::{poll_github_copilot_token, start_github_copilot_device_flow};
#[cfg(desktop)]
use crate::api::copilot_lsp::{
    check_copilot_status, get_copilot_lsp_status, get_copilot_oauth_token_from_config,
    sign_in_confirm, sign_in_initiate, sign_out_copilot, stop_copilot_lsp, CopilotLspState,
};
use crate::api::copilot_token_manager::{test_copilot_token_exchange, CopilotTokenManagerState};
use crate::api::export_api::{markdown_to_docx, markdown_to_pdf};
use crate::api::highlight_api::{highlight_code, list_syntect_themes};
use crate::api::llm_api::{
    add_llm_model, add_llm_provider, delete_llm_model, delete_llm_provider, export_llm_provider,
    fetch_model_list, get_filtered_models_for_select, get_filtered_providers, get_llm_models,
    get_llm_provider_config, get_llm_providers, get_models_for_select, import_llm_provider,
    preview_model_list, test_decision_model, update_llm_model_request_mode, update_llm_provider,
    update_llm_provider_config, update_selected_models,
};
use crate::api::office_api::{
    enable_office_preview_plugin, get_office_preview_plugin_status,
    handle_office_preview_protocol_request, install_office_preview_plugin,
    open_office_file_externally, read_authorized_office_file,
    OFFICE_PREVIEW_SCHEME,
};
use crate::api::office_save::{
    get_office_file_ref_status, office_save_copy, office_write_copy, register_office_selection_ref, release_office_copy_origin,
    suggest_office_copy_path,
};
use crate::mcp::builtin_mcp::office::{
    claim_office_edit_job, complete_office_edit_job, fail_office_edit_job, read_office_edit_job_source,
    OfficeEditState,
};
use crate::api::operation_api::{confirm_agent_interaction, confirm_acp_elicitation, confirm_acp_permission, confirm_codex_permission, confirm_operation_permission};
use crate::api::plugin_api::{
    disable_plugin, enable_plugin, fetch_official_plugins, get_enabled_plugins,
    get_plugin_assistant_configs, get_plugin_avatar_assets, get_plugin_config, get_plugin_data,
    get_plugin_detail, get_plugin_hook_registrations, get_plugin_preview_image, get_plugin_root_dir,
    inspect_plugin_archive_source, install_plugin, install_plugin_archive_source,
    list_plugin_avatar_assets, list_plugin_hook_audit_logs, list_plugins,
    plugin_append_message, plugin_create_conversation, plugin_data_query, plugin_data_schema,
    plugin_get_assistant_detail, plugin_get_conversation_with_messages, plugin_storage_execute,
    plugin_storage_query, plugin_storage_schema, plugin_update_assistant_prompt,
    plugin_update_message_metadata, plugin_comfyui_test_connection,
    plugin_comfyui_generate_and_attach, plugin_execute_image_task, set_plugin_assistant_config, set_plugin_config,
    set_plugin_data, submit_js_plugin_hook_result, uninstall_plugin, verify_plugin_entry_checksum, read_plugin_script, validate_isolated_plugin_access,
};
use crate::api::scheduled_task_api::{
    create_scheduled_task, delete_scheduled_task, get_scheduled_task, list_scheduled_task_logs,
    list_scheduled_task_runs, list_scheduled_tasks, preview_schedule, run_scheduled_task_now,
    set_scheduled_task_enabled, stop_scheduled_task_run, update_scheduled_task,
};
use crate::api::skill_api::{
    bulk_update_assistant_skills, cleanup_orphaned_skill_configs, delete_skill,
    fetch_official_skills, get_assistant_skills, get_enabled_assistant_skills, get_skill,
    get_skill_content, get_skill_sources, get_skills_directory, get_skills_for_slash_completion,
    inspect_skill_archive_source, inspect_skill_install_recipe, inspect_skill_install_recipe_file,
    install_official_skill, install_skill_archive_source, install_skill_install_recipe,
    install_skill_install_recipe_file, load_skill_install_recipe_file, open_skill_parent_folder,
    open_skills_folder, open_source_url, remove_assistant_skill, scan_skills, list_skills, skill_exists,
    toggle_assistant_skill, update_assistant_skill_config,
};
use crate::api::system_api::{
    clear_butler_feishu_secret, conversation_has_feishu_target, copy_image_to_clipboard,
    debug_resend_message_to_feishu, get_all_feature_config, get_autostart_state, get_bang_list,
    get_butler_feishu_runtime_status, get_experimental_summary_task_status, get_platform,
    get_selected_text_api,
    open_data_folder, open_image, refresh_butler_feishu_runtime_command, resume_global_shortcut,
    save_butler_feishu_secret, save_feature_config, set_autostart, set_shortcut_recording,
    suspend_global_shortcut,
    trigger_conversation_summary_generation, trigger_mcp_summary_generation,
};
use crate::sync::{
    cleanup_dangling_foreign_keys, get_sync_status,
    reset_sync_state, retry_failed_sync_outbox,
    begin_sync_server_switch, inspect_sync_server_switch, cancel_sync_server_switch, commit_sync_server_switch,
    retry_sync_dead_letters, save_sync_settings, set_auto_sync, set_sync_passphrase, stop_sync,
    trigger_sync_now,
};
use crate::api::todo_api::get_todos;
use crate::api::token_statistics_api::{
    get_butler_group_token_stats, get_conversation_token_stats, get_message_token_stats,
};
use crate::api::updater_api::get_app_version;
#[cfg(desktop)]
use crate::api::updater_api::desktop::{check_app_update, claim_app_release, get_app_update_status, install_app_update};
#[cfg(target_os = "macos")]
use crate::api::updater_api::desktop::restart_after_app_update;
use crate::artifacts::artifact_bridge_api::{
    artifact_ai_ask, artifact_db_batch_execute, artifact_db_delete, artifact_db_execute,
    artifact_db_exists, artifact_db_get_columns, artifact_db_get_tables, artifact_db_list,
    artifact_db_query, artifact_get_assistants, artifact_get_config, artifact_model_ask,
};
use crate::artifacts::artifacts_db::ArtifactsDatabase;
use crate::artifacts::collection_api::{
    delete_artifact_collection, generate_artifact_metadata, get_artifact_by_id,
    get_artifacts_collection, get_artifacts_for_completion, get_artifacts_statistics,
    get_collection_source_updates, open_artifact_window, save_artifact_to_collection,
    search_artifacts_collection, update_artifact_collection, update_collection_from_source,
};
use crate::artifacts::env_installer::{
    check_acp_library, check_acp_library_update, check_bun_update, check_bun_update_with_proxy,
    check_bun_version, check_uv_update, check_uv_update_with_proxy, check_uv_version,
    get_python_info, install_acp_library, install_bun, install_python3, install_uv,
    update_acp_library, update_bun, update_bun_with_proxy, update_uv, update_uv_with_proxy,
};
use crate::artifacts::preview_router::{
    confirm_environment_install, pop_out_artifact_preview, preview_react_component, restore_artifact_preview,
    retry_preview_after_install, run_artifacts,
};
use crate::artifacts::react_preview::{
    close_react_preview, create_react_preview, create_react_preview_for_artifact,
};
use crate::artifacts::vue_preview::{
    close_vue_preview, create_vue_preview, create_vue_preview_for_artifact,
};
use crate::artifacts::workspace::list_conversation_artifacts;
use crate::artifacts::versions::{get_artifact_version, list_artifact_versions};
use crate::artifacts::{
    react_runner::{clear_react_artifact_cache, close_react_artifact, run_react_artifact},
    shared_components::clear_all_template_cache,
    vue_runner::{clear_vue_artifact_cache, close_vue_artifact, run_vue_artifact},
};
use crate::db::assistant_db::AssistantDatabase;
use crate::db::llm_db::LLMDatabase;
use crate::db::mcp_db::MCPDatabase;
use crate::db::scheduled_task_db::ScheduledTaskDatabase;
use crate::db::system_db::SystemDatabase;
use crate::feishu::FeishuButlerState;
use crate::mcp::builtin_mcp::{
    add_or_update_aipp_builtin_server, authorize_preview_code_external_resource_urls,
    authorize_preview_external_resources, execute_aipp_builtin_tool,
    get_preview_external_resource_policy, handle_preview_file_relay_request,
    init_builtin_mcp_servers, list_aipp_builtin_templates,
    list_preview_code_requests_for_conversation, prepare_preview_code_request_for_ui,
    prepare_preview_file_request_for_ui, save_preview_external_resource_policy,
    scan_preview_code_external_resources_for_ui,
    submit_ask_user_question_response, submit_preview_code_response, InteractionState,
    OperationState, PreviewFileRelayState, PreviewResourceState, TodoState,
    PREVIEW_FILE_RELAY_SCHEME,
};
use crate::mcp::execution_api::{
    continue_with_error, create_mcp_tool_call, execute_mcp_tool_call,
    get_conversation_loaded_mcp_tools, get_mcp_tool_call, get_mcp_tool_calls_by_conversation,
    reject_mcp_tool_call, report_preview_code_runtime_error, send_mcp_tool_results,
    stop_mcp_tool_call,
};
use crate::mcp::tool_review::{get_tool_review, list_tool_reviews};
use crate::mcp::registry_api::{
    add_mcp_server,
    build_mcp_prompt,
    check_disable_agent_mcp,
    check_disable_assistant_agent_mcp,
    check_disable_assistant_operation_mcp,
    check_disable_operation_mcp,
    // Skills 与操作 MCP 联动校验 API
    check_operation_mcp_for_skills,
    delete_mcp_server,
    disable_agent_mcp_with_skills,
    disable_assistant_agent_mcp_with_skills,
    disable_assistant_operation_mcp_with_skills,
    disable_operation_mcp_with_skills,
    enable_operation_mcp_and_skill,
    enable_operation_mcp_and_skills,
    get_mcp_provider,
    get_mcp_server,
    get_mcp_server_prompts,
    get_mcp_server_resources,
    get_mcp_server_tools,
    get_mcp_servers,
    refresh_mcp_server_capabilities,
    preview_connection_refresh,
    apply_connection_refresh,
    import_disabled_connections,
    list_connection_checks,
    public_connection_endpoint,
    test_mcp_connection,
    toggle_mcp_server,
    update_mcp_server,
    update_mcp_server_prompt,
    set_connection_tools_enabled,
    update_mcp_server_tool,
};
use crate::mcp::summarizer::summarize_all_mcp_catalogs;
use crate::window::{
    close_sidebar_window, create_ask_window, create_ask_window_hidden,
    create_butler_experiment_window, create_butler_experiment_window_hidden,
    create_chat_ui_window_hidden, create_config_window_hidden, create_schedule_window_hidden,
    handle_open_ask_window, is_butler_experiment_enabled,
    open_artifact_collections_window, open_artifact_preview_window, prewarm_artifact_windows, open_butler_experiment_window,
    open_butler_experiment_window_inner, open_chat_ui_window, open_chat_ui_window_inner,
    open_config_window, open_config_window_inner, open_default_home_window, open_plugin_window,
    open_schedule_window, open_sidebar_window, preferred_home_window_label,
};
#[cfg(mobile)]
use crate::window::create_chat_ui_window;
use db::conversation_db::ConversationDatabase;
use db::database_upgrade;
use db::plugin_db::PluginDatabase;
use db::system_db::FeatureConfig;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use get_selected_text::get_selected_text;
use serde::{Deserialize, Serialize};
use state::activity_state::ConversationActivityManager;
use state::message_token::MessageTokenManager;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tauri::path::BaseDirectory;
use tauri::AppHandle;
use tauri::Emitter;
#[cfg(desktop)]
use tauri::{
    menu::{MenuBuilder, MenuItemBuilder, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconEvent},
    EventId, Listener, Manager, RunEvent,
};
#[cfg(mobile)]
use tauri::{Manager, RunEvent};
use tokio::sync::Mutex as TokioMutex;
use tracing::{debug, error, info, warn};
use tracing_subscriber::{EnvFilter, FmtSubscriber};

struct AppState {
    selected_text: TokioMutex<String>,
    recording_shortcut: TokioMutex<bool>,
}

#[derive(Clone)]
struct AcpSessionState {
    sessions: Arc<TokioMutex<HashMap<i64, crate::api::ai::acp::AcpSessionEntry>>>,
}

#[derive(Clone)]
struct CodexSessionState {
    sessions: Arc<TokioMutex<HashMap<i64, crate::api::ai::codex_app_server::CodexSessionEntry>>>,
}

#[derive(Clone)]
struct ClaudeSessionState {
    sessions: Arc<TokioMutex<HashMap<i64, crate::api::ai::claude_sdk::ClaudeSessionEntry>>>,
}

impl ClaudeSessionState {
    fn new() -> Self { Self { sessions: Arc::new(TokioMutex::new(HashMap::new())) } }
}

impl CodexSessionState {
    fn new() -> Self {
        Self { sessions: Arc::new(TokioMutex::new(HashMap::new())) }
    }
}

impl AcpSessionState {
    fn new() -> Self {
        Self { sessions: Arc::new(TokioMutex::new(HashMap::new())) }
    }
}

#[derive(Clone)]
struct FeatureConfigState {
    configs: Arc<TokioMutex<Vec<FeatureConfig>>>,
    config_feature_map: Arc<TokioMutex<HashMap<String, HashMap<String, FeatureConfig>>>>,
}

#[derive(Clone)]
struct NameCacheState {
    assistant_names: Arc<TokioMutex<HashMap<i64, String>>>,
}

#[derive(Serialize, Deserialize)]
struct Config {
    selected_text: String,
}

#[cfg(desktop)]
#[derive(Debug, Clone)]
struct ChatScrollPerfAutorunConfig {
    conversation_index: usize,
    conversation_id: Option<i64>,
    direction: String,
    scroll_duration_ms: u64,
    include_return_trip: bool,
    settle_frame_count: u32,
    timeout_secs: u64,
    result_path: PathBuf,
}

#[cfg(desktop)]
fn parse_bool_env(name: &str, default: bool) -> bool {
    std::env::var(name)
        .ok()
        .and_then(|value| match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "0" | "false" | "no" | "off" => Some(false),
            _ => None,
        })
        .unwrap_or(default)
}

#[cfg(desktop)]
fn read_chat_scroll_perf_autorun_config() -> Option<ChatScrollPerfAutorunConfig> {
    if !parse_bool_env("AIPP_CHAT_SCROLL_PERF_AUTORUN", false) {
        return None;
    }

    let conversation_index = std::env::var("AIPP_CHAT_SCROLL_PERF_INDEX")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(1);
    let conversation_id = std::env::var("AIPP_CHAT_SCROLL_PERF_CONVERSATION_ID")
        .ok()
        .and_then(|value| value.trim().parse::<i64>().ok());
    let direction = std::env::var("AIPP_CHAT_SCROLL_PERF_DIRECTION")
        .ok()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| value == "up" || value == "down")
        .unwrap_or_else(|| "down".to_string());
    let scroll_duration_ms = std::env::var("AIPP_CHAT_SCROLL_PERF_DURATION_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(2200);
    let settle_frame_count = std::env::var("AIPP_CHAT_SCROLL_PERF_SETTLE_FRAMES")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(4);
    let timeout_secs = std::env::var("AIPP_CHAT_SCROLL_PERF_TIMEOUT_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(30);
    let result_path = std::env::var("AIPP_CHAT_SCROLL_PERF_RESULT_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("aipp-chat-scroll-perf-result.json"));

    Some(ChatScrollPerfAutorunConfig {
        conversation_index,
        conversation_id,
        direction,
        scroll_duration_ms,
        include_return_trip: parse_bool_env("AIPP_CHAT_SCROLL_PERF_INCLUDE_RETURN_TRIP", true),
        settle_frame_count,
        timeout_secs,
        result_path,
    })
}

#[cfg(desktop)]
fn write_chat_scroll_perf_output(path: &PathBuf, value: &serde_json::Value) {
    if let Some(parent) = path.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            error!(
                target: "chat_scroll_perf",
                path = %path.display(),
                error = %error,
                "Failed to create chat scroll perf output directory"
            );
            return;
        }
    }

    match serde_json::to_string_pretty(value) {
        Ok(serialized) => {
            if let Err(error) = std::fs::write(path, serialized) {
                error!(
                    target: "chat_scroll_perf",
                    path = %path.display(),
                    error = %error,
                    "Failed to write chat scroll perf output"
                );
            }
        }
        Err(error) => {
            error!(
                target: "chat_scroll_perf",
                path = %path.display(),
                error = %error,
                "Failed to serialize chat scroll perf output"
            );
        }
    }
}

#[cfg(desktop)]
async fn run_chat_scroll_perf_autorun(
    app_handle: AppHandle,
    config: ChatScrollPerfAutorunConfig,
) -> Result<serde_json::Value, String> {
    let Some(chat_window) = app_handle.get_webview_window("chat_ui") else {
        return Err("chat_ui window is not available".to_string());
    };

    open_chat_ui_window_inner(&app_handle, &chat_window);

    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    let sender = Arc::new(TokioMutex::new(Some(tx)));
    let last_progress = Arc::new(TokioMutex::new(None::<String>));
    let app_handle_clone = app_handle.clone();
    let listener_id: EventId =
        app_handle.listen("chat-scroll-perf-result", move |event: tauri::Event| {
            let sender_clone = sender.clone();
            let payload = event.payload().to_string();
            tokio::spawn(async move {
                if let Some(tx) = sender_clone.lock().await.take() {
                    let _ = tx.send(payload);
                }
            });
        });
    let progress_listener_state = last_progress.clone();
    let progress_listener_id: EventId =
        app_handle.listen("chat-scroll-perf-progress", move |event: tauri::Event| {
            let progress_listener_state = progress_listener_state.clone();
            let payload = event.payload().to_string();
            tokio::spawn(async move {
                *progress_listener_state.lock().await = Some(payload);
            });
        });

    tokio::time::sleep(Duration::from_millis(500)).await;

    let options_json = serde_json::json!({
        "conversationIndex": config.conversation_index,
        "conversationId": config.conversation_id,
        "direction": config.direction,
        "scrollDurationMs": config.scroll_duration_ms,
        "includeReturnTrip": config.include_return_trip,
        "settleFrameCount": config.settle_frame_count,
    });
    let timeout_ms = config.timeout_secs.saturating_mul(1000);
    let script = format!(
        r#"(async () => {{
  const options = {options_json};
  const startedAt = performance.now();
  while (!window.__AIPP_CHAT_PERF__?.runConversationScrollTest) {{
    if (performance.now() - startedAt > {timeout_ms}) {{
      console.error("[AIPP][chat-scroll-perf] timed out waiting for perf harness");
      return;
    }}
    await new Promise((resolve) => setTimeout(resolve, 100));
  }}
  await window.__AIPP_CHAT_PERF__.runConversationScrollTest(options);
}})();"#,
        options_json = options_json,
        timeout_ms = timeout_ms,
    );

    if let Err(error) = chat_window.eval(script.as_str()) {
        app_handle_clone.unlisten(listener_id);
        app_handle_clone.unlisten(progress_listener_id);
        return Err(format!("Failed to trigger chat scroll perf test: {error}"));
    }

    let payload = match tokio::time::timeout(Duration::from_secs(config.timeout_secs), rx).await {
        Ok(payload) => payload.map_err(|_| "Chat scroll perf result channel closed".to_string())?,
        Err(_) => {
            let last_progress =
                last_progress.lock().await.clone().unwrap_or_else(|| "none".to_string());
            app_handle_clone.unlisten(listener_id);
            app_handle_clone.unlisten(progress_listener_id);
            return Err(format!(
                "Timed out after {}s waiting for chat scroll perf result (last progress: {})",
                config.timeout_secs, last_progress
            ));
        }
    };

    app_handle_clone.unlisten(listener_id);
    app_handle_clone.unlisten(progress_listener_id);

    serde_json::from_str::<serde_json::Value>(&payload)
        .map_err(|error| format!("Failed to parse chat scroll perf result payload: {error}"))
}

#[cfg(desktop)]
fn spawn_chat_scroll_perf_autorun_if_requested(app_handle: &AppHandle) {
    let Some(config) = read_chat_scroll_perf_autorun_config() else {
        return;
    };

    let app_handle = app_handle.clone();
    tauri::async_runtime::spawn(async move {
        let output = match run_chat_scroll_perf_autorun(app_handle.clone(), config.clone()).await {
            Ok(result) => {
                info!(
                    target: "chat_scroll_perf",
                    path = %config.result_path.display(),
                    "Chat scroll perf autorun completed"
                );
                serde_json::json!({
                    "ok": true,
                    "result": result,
                })
            }
            Err(error) => {
                error!(
                    target: "chat_scroll_perf",
                    path = %config.result_path.display(),
                    error = %error,
                    "Chat scroll perf autorun failed"
                );
                serde_json::json!({
                    "ok": false,
                    "error": error,
                })
            }
        };

        write_chat_scroll_perf_output(&config.result_path, &output);
        if !parse_bool_env("AIPP_CHAT_SCROLL_PERF_KEEP_OPEN", false) {
            request_app_exit(&app_handle, EXIT_STATE_REQUESTED);
        }
    });
}

fn request_app_exit(app_handle: &tauri::AppHandle, requested_state: u8) {
    if EXIT_STATE
        .compare_exchange(EXIT_STATE_IDLE, requested_state, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        app_handle.exit(0);
    }
}

#[tauri::command]
async fn get_selected() -> Result<String, String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        // First try native selected-text crate
        // mut 仅在 macOS 的剪贴板回退分支中需要
        #[allow(unused_mut)]
        let mut result = get_selected_text().unwrap_or_default();

        // Fallback on macOS: simulate Cmd+C and read from clipboard, then restore clipboard
        #[cfg(target_os = "macos")]
        if result.is_empty() {
            if let Some(fallback) = copy_selection_via_clipboard_fallback() {
                result = fallback;
            }
        }
        debug!(?result, "initialization result");
        Ok(result)
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        Ok(String::new())
    }
}

#[tauri::command]
async fn save_config(state: tauri::State<'_, AppState>, config: Config) -> Result<(), String> {
    let mut selected_text = state.selected_text.lock().await;
    *selected_text = config.selected_text;
    Ok(())
}

#[tauri::command]
async fn get_config(state: tauri::State<'_, AppState>) -> Result<Config, String> {
    let selected_text = state.selected_text.lock().await;
    Ok(Config { selected_text: selected_text.clone() })
}

#[cfg(target_os = "macos")]
fn read_clipboard_text() -> Option<String> {
    use std::process::{Command, Stdio};
    let output = Command::new("pbpaste").stdout(Stdio::piped()).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&output.stdout).to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

#[cfg(target_os = "macos")]
fn write_clipboard_text(text: &str) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    if let Ok(mut child) = Command::new("pbcopy").stdin(Stdio::piped()).spawn() {
        if let Some(stdin) = child.stdin.as_mut() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = child.wait();
    }
}

#[cfg(target_os = "macos")]
fn copy_selection_via_clipboard_fallback() -> Option<String> {
    use std::thread;
    use std::time::Duration;
    let t_total = std::time::Instant::now();

    // Save current clipboard content
    let t_prev = std::time::Instant::now();
    let previous = read_clipboard_text().unwrap_or_default();
    let prev_ms = t_prev.elapsed().as_millis();

    // Ask the frontmost app to copy selection
    let t_apple = std::time::Instant::now();
    if let Err(e) = crate::artifacts::applescript::run_applescript(
        "tell application \"System Events\" to keystroke \"c\" using {command down}",
    ) {
        debug!(error=%format!("{:?}", e), "AppleScript copy failed");
    }

    // Wait a bit for clipboard to update
    thread::sleep(Duration::from_millis(180));
    let apple_ms = t_apple.elapsed().as_millis();

    // Read new clipboard
    let t_new = std::time::Instant::now();
    let new_clip = read_clipboard_text().unwrap_or_default();
    let new_ms = t_new.elapsed().as_millis();

    // Restore previous clipboard (best effort)
    let t_restore = std::time::Instant::now();
    write_clipboard_text(&previous);
    let restore_ms = t_restore.elapsed().as_millis();

    let total_ms = t_total.elapsed().as_millis();
    info!(total_ms=%total_ms, read_prev_ms=%prev_ms, apple_copy_ms=%apple_ms, read_new_ms=%new_ms, restore_ms=%restore_ms, "Clipboard fallback timings");

    if new_clip.is_empty() || new_clip == previous {
        None
    } else {
        Some(new_clip)
    }
}

// reqwest 0.13 uses Android's trust store through this verifier. Initialize it
// before the WebView can dispatch HTTPS commands, including after Activity recreation.
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_xieisabug_aipp_MainActivity_initCertificateVerifier<'local>(
    mut env: jni::EnvUnowned<'local>,
    _activity: jni::objects::JObject<'local>,
    context: jni::objects::JObject<'local>,
) {
    // The verifier keeps a global reference. Pass the application context across recreations.
    env.with_env(|env| rustls_platform_verifier::android::init_with_env(env, context))
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(all(windows, debug_assertions))]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--cua-model-probe")) {
        ensure_rustls_crypto_provider();
        let ok = cua::live::probe::run();
        std::process::exit(if ok { 0 } else { 1 });
    }
    // 初始化 tracing 日志 (RUST_LOG 环境变量可覆盖)
    // dev 构建默认 debug，release 构建默认 info
    if std::env::var("RUST_LOG").is_err() {
        let default_log = if cfg!(debug_assertions) {
            "debug,Aipp=debug,aipp=debug,rmcp=debug"
        } else {
            "info,Aipp=info,aipp=info,rmcp=warn"
        };
        std::env::set_var("RUST_LOG", default_log);
    }
    let subscriber = FmtSubscriber::builder()
        .with_env_filter(EnvFilter::from_default_env())
        .with_line_number(true)
        .with_thread_ids(false)
        .finish();
    let _ = tracing::subscriber::set_global_default(subscriber);
    ensure_rustls_crypto_provider();
    let builder = tauri::Builder::default()
        .manage(crate::api::ai::agent_driver::lifecycle::AgentSessionBindings::default())
        .register_uri_scheme_protocol(PREVIEW_FILE_RELAY_SCHEME, handle_preview_file_relay_request)
        .register_uri_scheme_protocol("aipp-choice",mcp::builtin_mcp::choices::document::serve)
        .register_uri_scheme_protocol(OFFICE_PREVIEW_SCHEME, handle_office_preview_protocol_request)
        .plugin(tauri_plugin_notification::init())
        .plugin(mobile_files::init())
        .plugin(mobile_native::init())
        .plugin(host_bridge::peer::init())
        .plugin(mobile_system_ui::init())
        .plugin(webview_autofill::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init());
    #[cfg(windows)]
    let builder = builder.plugin(memory_diagnostics::init());
    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["com.xieisabug.aipp"]),
        ));
    #[cfg(target_os = "macos")]
    let builder = builder.menu(|app| {
        use tauri::menu::{SubmenuBuilder, WINDOW_SUBMENU_ID};

        // Keep the native editing actions and their key equivalents in the menu tree.
        let edit = SubmenuBuilder::new(app, "编辑")
            .undo()
            .redo()
            .separator()
            .cut()
            .copy()
            .paste()
            .select_all()
            .build()?;
        let application = SubmenuBuilder::new(app, &app.package_info().name)
            .about(None)
            .separator()
            .item(&edit)
            .services()
            .separator()
            .hide()
            .hide_others()
            .separator()
            .quit()
            .build()?;
        let window = SubmenuBuilder::with_id(app, WINDOW_SUBMENU_ID, "窗口")
            .minimize()
            .maximize()
            .fullscreen()
            .separator()
            .close_window()
            .build()?;
        MenuBuilder::new(app).items(&[&application, &window]).build()
    });
    let app = builder
        .on_window_event(|window,event| {
            if let tauri::WindowEvent::Destroyed = event {
                mcp::builtin_mcp::choices::build::close_window(window.label());
            }
        })
        .setup(|app| {
            let app_handle = app.handle();
            #[cfg(target_os = "macos")]
            conversation_notification::initialize_macos(app_handle);
            #[cfg(windows)]
            utils::bun_utils::BunUtils::initialize_managed_bin(app_handle);

            // 系统托盘菜单和图标初始化
            #[cfg(desktop)]
            {
                let ask_item = MenuItemBuilder::with_id("ask", "Ask").build(app)?;
                let chat_item = MenuItemBuilder::with_id("chat", "Chat").build(app)?;
                let butler_item =
                    MenuItemBuilder::with_id("butler", "总管家").build(app)?;
                let config_item = MenuItemBuilder::with_id("config", "配置").build(app)?;
                let separator = PredefinedMenuItem::separator(app)?;
                let quit_item = MenuItemBuilder::with_id("quit", "退出").build(app)?;
                let tray_menu = MenuBuilder::new(app)
                    .items(&[
                        &ask_item,
                        &chat_item,
                        &butler_item,
                        &config_item,
                        &separator,
                        &quit_item,
                    ])
                    .build()?;

                let tray = app.tray_by_id("aipp").unwrap();
                tray.set_menu(Some(tray_menu))?;

                // 左键点击直接打开 Chat 窗口
                let app_handle_for_click = app_handle.clone();
                tray.on_tray_icon_event(move |_app, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        if !onboarding::intercept_home(&app_handle_for_click) {
                            open_default_home_window(&app_handle_for_click);
                        }
                    }
                });

                // 右键菜单事件处理
                tray.on_menu_event(move |app, event| match event.id().as_ref() {
                    "ask" => {
                        handle_open_ask_window(app);
                    }
                    "chat" => {
                        if let Some(chat_window) = app.get_webview_window("chat_ui") {
                            open_chat_ui_window_inner(app, &chat_window);
                        } else {
                            crate::window::create_chat_ui_window(app);
                        }
                    }
                    "butler" => {
                        if let Some(butler_window) = app.get_webview_window("butler_experiment") {
                            open_butler_experiment_window_inner(app, &butler_window);
                        } else {
                            create_butler_experiment_window(app);
                        }
                    }
                    "config" => {
                        if let Some(config_window) = app.get_webview_window("config") {
                            open_config_window_inner(app, &config_window);
                        } else {
                            crate::window::create_config_window(app);
                        }
                    }
                    "quit" => {
                        request_app_exit(app, EXIT_STATE_REQUESTED);
                    }
                    _ => {}
                });
                let _ = tray.set_show_menu_on_left_click(false);
            }

            let resource_path = app.path().resolve(
                "artifacts/templates/react/PreviewReactWindow.tsx",
                BaseDirectory::Resource,
            )?;
            debug!(?resource_path, "resource path");

            let system_db = SystemDatabase::new(&app_handle)?;
            let llm_db = LLMDatabase::new(&app_handle)?;
            let assistant_db = AssistantDatabase::new(&app_handle)?;
            let conversation_db = ConversationDatabase::new(&app_handle)?;
            let plugin_db = PluginDatabase::new(&app_handle)?;
            if db::mcp_db::MCPDatabase::recover_if_corrupted(&app_handle)? {
                warn!(
                    "Recovered corrupted MCP database by recreating a fresh local cache database"
                );
            }
            let mcp_db = MCPDatabase::new(&app_handle)?;
            let scheduled_task_db = ScheduledTaskDatabase::new(&app_handle)?;
            let artifacts_db = ArtifactsDatabase::new(&app_handle)?;
            let skill_db = db::skill_db::SkillDatabase::new(&app_handle)?;

            system_db.create_tables()?;
            llm_db.create_tables()?;
            assistant_db.create_tables()?;
            conversation_db.create_tables()?;
            #[cfg(desktop)]
            api::local_agent_dirs::migrate_antigravity(&llm_db, &conversation_db.get_connection()?,
                &app_handle.path().app_data_dir()?.join("agent-profiles").join("antigravity"))?;
            conversation_db.queued_message_repo()?.recover_interrupted_dispatches()?;
            plugin_db.create_tables()?;
            api::plugin_api::file_changes::recover(&plugin_db, &app_handle.path().app_data_dir()?)
                .map_err(std::io::Error::other)?;
            mcp_db.create_tables()?;
            scheduled_task_db.create_tables()?;
            api::assistant_api::type_switch::recover_revisions(&app_handle)?;
            artifacts_db.create_tables()?;
            crate::artifacts::storage::migrate_legacy_bindings(&artifacts_db.conn,
                &app_handle.path().app_data_dir()?.join("artifact_workspaces")).map_err(std::io::Error::other)?;
            skill_db.create_tables()?;

            // Migration: Remove old Claude Code agents/rules skill configs
            if let Err(e) = skill_db.migrate_claude_code_skills() {
                warn!(error = %e, "Failed to migrate Claude Code skills");
            }

            // 检查并执行技能迁移（独立于数据库版本，确保每次都检查）
            debug!("Checking if skill migration is needed...");
            match system_db.get_config("skills_migrated_to_agents") {
                Ok(val) if val == "1" => {
                    debug!("skills_migrated_to_agents = 1, skipping migration");
                }
                Ok(val) => {
                    debug!("skills_migrated_to_agents = '{}', will run migration", val);
                    info!("Starting skill migration...");
                    match crate::api::skill_api::migrate_skills_to_agents_dir(&app_handle) {
                        Ok(_) => {
                            info!("Skill migration completed successfully");
                        }
                        Err(e) => {
                            error!("Skill migration failed: {}", e);
                        }
                    }
                    // 即使迁移失败也设置标记，避免下次重复尝试
                    if let Err(e) = system_db.add_system_config("skills_migrated_to_agents", "1") {
                        warn!("Failed to set migration flag: {}", e);
                    } else {
                        debug!("Migration flag set to 1");
                    }
                }
                Err(e) => {
                    debug!("Failed to read skills_migrated_to_agents: {}, will run migration", e);
                    info!("Starting skill migration...");
                    match crate::api::skill_api::migrate_skills_to_agents_dir(&app_handle) {
                        Ok(_) => {
                            info!("Skill migration completed successfully");
                        }
                        Err(e) => {
                            error!("Skill migration failed: {}", e);
                        }
                    }
                    // 即使迁移失败也设置标记，避免下次重复尝试
                    if let Err(e) = system_db.add_system_config("skills_migrated_to_agents", "1") {
                        warn!("Failed to set migration flag: {}", e);
                    } else {
                        debug!("Migration flag set to 1");
                    }
                }
            }

            let _ = database_upgrade(&app_handle, system_db, llm_db, assistant_db, conversation_db);

            // 初始化内置工具集（搜索、操作），如果不存在则自动创建
            if let Err(e) = init_builtin_mcp_servers(&app_handle) {
                warn!(error = %e, "Failed to initialize builtin MCP servers");
            }

            #[cfg(desktop)]
            {
                info!("Running search profile lock cleanup on startup");
                if let Err(e) =
                    crate::mcp::builtin_mcp::search::handler::cleanup_search_profile_locks(
                        &app_handle,
                    )
                {
                    warn!(error = %e, "Failed to cleanup search profile locks on startup");
                }
            }

            // Initialize TodoState with app handle for database persistence
            let todo_state = app.state::<TodoState>();
            todo_state.set_app_handle(app_handle.clone());

            app.manage(initialize_state(&app_handle));
            #[cfg(desktop)]
            crate::api::updater_api::desktop::start(app_handle);
            app.manage(initialize_name_cache_state(&app_handle));
            let choices_app = app_handle.clone();
            match mcp::builtin_mcp::choices::unfinished_calls(&choices_app) {
                Ok(calls) => { tauri::async_runtime::spawn(mcp::builtin_mcp::choices::reconcile(choices_app, calls)); }
                Err(error) => tracing::warn!(%error, "读取待恢复的比选工具调用失败"),
            }
            crate::mcp::apps::recheck_available_connections(app_handle.clone());
            crate::api::butler_api::spawn_butler_task_reconciler(app_handle.clone());
            #[cfg(desktop)]
            crate::api::butler_peer::start(app_handle.clone());
            #[cfg(desktop)]
            crate::api::butler_group_runtime::start_runtime(app_handle.clone());
            // 后台预读 Agent 助手的模型列表，新建对话第一次打开也不用等 CLI 冷启动
            #[cfg(desktop)]
            crate::api::agent_model_prewarm::spawn(app_handle.clone());
            crate::mcp::summarizer::trigger_pending_mcp_catalog_summary_generation(
                app_handle.clone(),
            );

            // 初始化并启动定时任务调度器
            let scheduler_state = scheduler::SchedulerState::new();
            app.manage(scheduler_state.clone());
            scheduler::start_scheduler(app_handle.clone(), scheduler_state);

            // 注册全局快捷键（必须在 state 初始化之后）
            #[cfg(desktop)]
            {
                register_global_shortcuts(&app_handle);
                onboarding::setup::resume(&app_handle);
            }

            if app.get_webview_window("main").is_none() {
                // 移动端直接启动 chat_ui 窗口
                #[cfg(mobile)]
                {
                    create_chat_ui_window(&app_handle);
                }
                #[cfg(desktop)]
                {
                    create_chat_ui_window_hidden(&app_handle);
                    create_config_window_hidden(&app_handle);
                    create_schedule_window_hidden(&app_handle);
                    if is_butler_experiment_enabled(&app_handle) {
                        create_butler_experiment_window_hidden(&app_handle);
                    }
                    let show_onboarding = match onboarding::startup(&app_handle) {
                        Ok(show) => show,
                        Err(error) => {
                            tracing::error!(%error, "Failed to evaluate first-run onboarding state; falling back to default home");
                            false
                        }
                    };
                    let mut home = if show_onboarding {
                        "onboarding".into()
                    } else {
                        preferred_home_window_label(&app_handle)
                    };
                    if home == "onboarding" {
                        if let Err(error) = window::create_onboarding_window(&app_handle) {
                            tracing::error!(%error, "Failed to create onboarding window; falling back to default home");
                            home = preferred_home_window_label(&app_handle);
                        }
                    }
                    match home.as_str() {
                        "onboarding" => {
                            create_ask_window_hidden(&app_handle);
                        }
                        "chat_ui" => {
                            create_ask_window_hidden(&app_handle);
                            if let Some(chat_window) = app_handle.get_webview_window("chat_ui") {
                                open_chat_ui_window_inner(&app_handle, &chat_window);
                            }
                        }
                        "butler_experiment" => {
                            create_ask_window_hidden(&app_handle);
                            if let Some(butler_window) =
                                app_handle.get_webview_window("butler_experiment")
                            {
                                open_butler_experiment_window_inner(&app_handle, &butler_window);
                            } else {
                                create_butler_experiment_window(&app_handle);
                            }
                        }
                        _ => {
                            create_ask_window(&app_handle);
                        }
                    }
                    spawn_chat_scroll_perf_autorun_if_requested(&app_handle);
                }
            }

            crate::feishu::refresh_runtime_async(&app_handle);
            crate::sync::start_worker_from_config(app_handle.clone());
            crate::sync::webhooks::start(app_handle.clone());

            Ok(())
        })
        .manage(AppState {
            selected_text: TokioMutex::new(String::new()),
            recording_shortcut: TokioMutex::new(false),
        })
        .manage(AcpSessionState::new())
        .manage(CodexSessionState::new())
        .manage(ClaudeSessionState::new())
        .manage(MessageTokenManager::new())
        .manage(crate::window::PendingConfigNavigation::default())
        .manage(ConversationActivityManager::new())
        .manage(crate::slash::SlashRegistryCacheState::default())
        .manage(OperationState::new())
        .manage(AcpPermissionState::new())
        .manage(AcpElicitationState::new())
        .manage(TodoState::new())
        .manage(InteractionState::new())
        .manage(PreviewFileRelayState::new())
        .manage(OfficeEditState::new())
        .manage(crate::api::office_save::OfficeEditCopyOrigins::default())
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                #[cfg(desktop)]
                window.state::<crate::api::chat_file_preview::LinkedFiles>().release_window(window.label());
                window.state::<crate::api::office_save::OfficeEditCopyOrigins>().release_window(window.label());
            }
        })
        .manage(PreviewResourceState::new())
        .manage(crate::sync::SyncState::new())
        .manage(FeishuButlerState::default());
    #[cfg(desktop)]
    let app = app.manage(CopilotLspState::default())
        .manage(crate::api::chat_file_preview::LinkedFiles::default())
        .register_asynchronous_uri_scheme_protocol("aipp-file", crate::api::chat_file_preview::serve);
    let app = app.manage(CopilotTokenManagerState::new());
    #[cfg(desktop)]
    let app = app.manage(cua::Runtime::default());
    let commands: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
            modelbest::get_duplex_models_for_select,
            #[cfg(desktop)]
            cua::voice::get_voice_models_for_select,
            #[cfg(desktop)]
            cua::voice::cua_model_inputs,
            #[cfg(desktop)]
            cua::voice::cua_set_model_input,
            #[cfg(desktop)]
            cua::vision::get_vision_models_for_select,
            #[cfg(desktop)]
            api::cua::cua_snapshot,
            #[cfg(desktop)]
            api::cua::cua_drawing_preview,
            #[cfg(desktop)]
            api::cua::cua_list_sources,
            #[cfg(desktop)]
            api::cua::cua_change_source,
            #[cfg(desktop)]
            api::cua::cua_start,
            #[cfg(desktop)]
            api::cua::cua_set_voice,
            #[cfg(desktop)]
            api::cua::cua_submit_text,
            #[cfg(desktop)]
            api::cua::cua_stop_action,
            #[cfg(desktop)]
            api::cua::cua_control,
            #[cfg(desktop)]
            api::cua_capabilities,
            #[cfg(desktop)]
            api::cua::cua_reconnect,
            #[cfg(desktop)]
            api::cua::cua_end,
            #[cfg(desktop)]
            api::cua::cua_bar_width,
            #[cfg(desktop)]
            api::cua::cua_test_layout,
            #[cfg(desktop)]
            api::cua::cua_test_disconnect,
            #[cfg(desktop)]
            api::cua::cua_return,
            onboarding::get_onboarding_state,
            onboarding::open_onboarding_window,
            onboarding::choose_onboarding_path,
            onboarding::track_onboarding_provider,
            onboarding::discard_onboarding_provider,
            onboarding::save_onboarding_recharge,
            onboarding::skip_onboarding,
            onboarding::finish_onboarding,
            onboarding::check_onboarding_sync,
            onboarding::reset_onboarding_state,
            onboarding::get_default_new_chat_assistant,
            onboarding::set_default_new_chat_assistant,
            onboarding::apply::apply_onboarding_config,
            onboarding::apply::update_onboarding_roles,
            onboarding::preset::get_onboarding_preset,
            onboarding::preset::onboarding_provider_endpoints,
            onboarding::setup::get_onboarding_setup_status,
            onboarding::setup::acknowledge_onboarding_setup,
            onboarding::setup::check_onboarding_skills_ready,
            onboarding::setup::retry_onboarding_setup,
            api::llm_api::probe_chat_model,
            ask_ai,
            api::ai_api::context_commands::run_conversation_context_command,
            enqueue_conversation_message,
            list_queued_conversation_messages,
            promote_queued_conversation_message,
            send_queued_conversation_message_now,
            cancel_queued_interrupt,
            tool_result_continue_ask_ai,
            regenerate_ai,
            get_activity_focus,
            get_conversation_runtime_state,
            list_running_conversation_ids,
            get_shine_state,
            regenerate_conversation_title,
            generate_artifact_metadata,
            artifacts::collection_api::artifact_autofill_unavailable_reason,
            cancel_ai,
            get_selected,
            open_config_window,
            crate::window::take_config_navigation,
            crate::window::config_navigation_ready,
            #[cfg(desktop)]
            crate::window::hide_config_window,
            open_chat_ui_window,
            open_butler_experiment_window,
            open_plugin_window,
            open_schedule_window,
            open_artifact_preview_window,
            open_sidebar_window,
            close_sidebar_window,
            save_config,
            get_config,
            get_all_feature_config,
            save_feature_config,
            save_butler_feishu_secret,
            feishu::registration::begin_feishu_registration,
            feishu::verified_user::confirm_feishu_group_user,
            feishu::group_permissions::check_feishu_mention_permission,
            feishu::group_permissions::check_feishu_attachment_permission,
            feishu::registration::poll_feishu_registration,
            feishu::registration::cancel_feishu_registration,
            feishu::registration::apply_feishu_registration,
            feishu::registration::prepare_existing_feishu_app,
            clear_butler_feishu_secret,
            get_butler_feishu_runtime_status,
            refresh_butler_feishu_runtime_command,
            get_experimental_summary_task_status,
            trigger_mcp_summary_generation,
            trigger_conversation_summary_generation,
            debug_resend_message_to_feishu,
            conversation_has_feishu_target,
            open_data_folder,
            get_sync_status,
            retry_failed_sync_outbox,
            begin_sync_server_switch,
            inspect_sync_server_switch,
            cancel_sync_server_switch,
            commit_sync_server_switch,
            sync::member::inspect_encrypted_space,
            sync::webhooks::butler_webhooks,
            sync::member::transition::prepare_space_transition,
            sync::member::transition::perform_space_transition,
            sync::member::transition::cancel_space_transition,
            sync::member::control_member_login,
            sync::member::cancel_encrypted_space,
            sync::member::connect_encrypted_space,
            sync::member::encrypted_space_info,
            sync::member::disconnect_encrypted_space,
            sync::member::copy_space_key,
            sync::profiles::list_sync_profiles,
            sync::profiles::switch_sync_profile,
            save_sync_settings,
            set_sync_passphrase,
            trigger_sync_now,
            stop_sync,
            set_auto_sync,
            retry_sync_dead_letters,
            reset_sync_state,
            cleanup_dangling_foreign_keys,
            get_llm_providers,
            get_filtered_providers,
            update_llm_provider,
            add_llm_provider,
            delete_llm_provider,
            get_llm_provider_config,
            update_llm_provider_config,
            api::llm_api::save_opencode_directories,
            get_llm_models,
            fetch_model_list,
            api::provider_quota::get_provider_quota,
            api::provider_quota::get_chat_quota_provider,
            crate::api::deepseek_api::get_deepseek_balance,
            crate::api::deepseek_api::get_deepseek_chat_balance_provider,
            preview_model_list,
            test_decision_model,
            update_llm_model_request_mode,
            update_selected_models,
            get_models_for_select,
            get_filtered_models_for_select,
            add_llm_model,
            delete_llm_model,
            export_llm_provider,
            import_llm_provider,
            add_attachment,
            mobile_files::mobile_file_action,
            #[cfg(desktop)]
            host_bridge::commands::bridge_host_status,
            #[cfg(desktop)]
            host_bridge::commands::bridge_start,
            #[cfg(desktop)]
            host_bridge::commands::bridge_stop,
            #[cfg(desktop)]
            host_bridge::commands::bridge_invite,
            #[cfg(desktop)]
            host_bridge::commands::bridge_decide,
            #[cfg(desktop)]
            host_bridge::commands::bridge_revoke,
            #[cfg(desktop)]
            host_bridge::commands::bridge_set_chat_permission,
            #[cfg(target_os = "android")]
            host_bridge::peer::bridge_pair_phone,
            #[cfg(target_os = "android")]
            host_bridge::peer::bridge_environments,
            #[cfg(target_os = "android")]
            host_bridge::peer::bridge_connect,
            mobile_system_ui::set_android_status_bar_appearance,
            mobile_native::mobile_get_notification_permission_status,
            mobile_native::mobile_request_notification_permission,
            mobile_native::mobile_open_notification_settings,
            mobile_native::mobile_take_pending_intents,
            mobile_native::mobile_cleanup_imported_file,
            mobile_native::mobile_set_back_gesture_intercept_enabled,
            mobile_native::mobile_mark_webview_ready,
            mobile_native::mobile_trigger_haptic,
            api::skill_api::install_mobile_skill_archive,
            api::skill_api::get_mobile_skill_compatibility,
            open_attachment_with_default_app,
            get_assistants,
            get_assistant,
            onboarding::check_onboarding_agent,
            onboarding::test_onboarding_agent_model,
            get_agent_model_options,
            api::ai::agent_driver::native_agents::catalog::get_antigravity_effort_options,
            api::ai::agent_driver::native_agents::auth::refresh_antigravity_models,
            api::ai::agent_driver::native_agents::auth::cancel_native_agent_login,
            api::ai::agent_driver::native_agents::auth::login_cursor,
            api::ai::agent_driver::native_agents::auth::logout_cursor,
            api::ai::agent_driver::native_agents::env::detect_native_agent_environment,
            api::local_agent_defaults::read_local_agent_defaults,
            api::ai::agent_driver::native_agents::env::check_native_agent_update,
            api::ai::agent_driver::native_agents::env::run_native_agent_update,
            get_agent_runtime_info,
            api::agent_workspace_api::get_agent_git_status,
            api::agent_workspace_api::commit_message::generate_workspace_commit_message,
            api::agent_workspace_api::list_agent_git_changes,
            api::agent_workspace_api::list_agent_git_branches,
            api::agent_workspace_api::switch_agent_git_branch,
            api::agent_workspace_api::commit_agent_git_changes,
            api::agent_workspace_api::push_agent_git_branch,
            api::worktree_api::get_worktree_settings,
            api::worktree_api::save_worktree_settings,
            api::worktree_api::list_repo_worktrees,
            api::worktree_api::preview_worktree_path,
            api::worktree_api::create_git_worktree,
            api::worktree_api::remove_git_worktree,
            api::worktree_api::get_assistant_workspaces_preview,
            api::worktree_api::get_conversation_workspaces_info,
            api::worktree_api::update_conversation_workspaces,
            api::worktree_api::fork_conversation_with_worktree,
            api::worktree_api::get_group_workspace_overview,
            api::worktree_api::assign_group_member_workspace,
            get_codex_agent_defaults,
            get_assistant_field_value,
            get_acp_working_directory,
            ensure_acp_session_connected,
            get_acp_session_state,
            set_acp_session_config_option,
            api::ai::acp::get_agent_next_permissions,
            save_assistant,
            preview_assistant_type_switch,
            stop_assistant_type_switch_work,
            switch_assistant_type,
            add_assistant,
            delete_assistant,
            copy_assistant,
            export_assistant,
            import_assistant,
            get_assistant_workspaces,
            add_assistant_workspace,
            remove_assistant_workspace,
            set_primary_assistant_workspace,
            list_conversations,
            search_conversations,
            crate::api::butler_peer::list_butler_peer_posts,
            crate::api::butler_peer::get_butler_exchange_context,
            crate::api::message_preview::get_message_preview,
            crate::api::butler_control::control_butler_task,
            crate::api::butler_group::create_butler_group,
            crate::api::butler_group::mark_butler_replies_read,
            crate::sync::butler_order::get_butler_contact_order,
            crate::sync::butler_order::save_butler_contact_order,
            crate::sync::butler_order::folders::get_butler_contact_folders,
            crate::sync::butler_order::folders::save_butler_contact_folders,
            crate::api::butler_group::list_butler_groups,
            crate::api::butler_group::get_butler_group,
            crate::api::butler_group::list_butler_group_messages,
            crate::api::butler_group::set_butler_group_reaction,
            crate::api::butler_group::list_group_custom_emoji,
            crate::api::butler_group::save_group_custom_emoji,
            crate::api::butler_group::list_butler_group_reactions,
            crate::api::group_apps::list_group_apps,
            crate::api::group_apps::group_app_action,
            crate::api::butler_group::post_butler_group_message,
            crate::api::butler_group::stop_butler_group_replies,
            crate::feishu::group::get_butler_group_feishu,
            crate::feishu::group::sync_butler_group_to_feishu,
            crate::feishu::group::unbind_butler_group_feishu,
            crate::api::butler_group::add_butler_group_members,
            crate::api::butler_group::remove_butler_group_member,
            crate::api::butler_group::rename_butler_group,
            crate::api::butler_group::delete_butler_group,
            crate::api::butler_group::reset_butler_group_context,
            crate::api::butler_memory::list_butler_memories,
            crate::api::butler_memory::list_assistant_butler_memories,
            crate::proactive::get_butler_proactive_config,
            crate::proactive::save_butler_proactive_config,
            crate::proactive::run_butler_proactive_now,
            crate::proactive::get_butler_proactive_center,
            crate::proactive::open_butler_proactive_run,
            crate::proactive::get_butler_proactive_card,
            crate::proactive::update_butler_proactive_item,
            crate::proactive::upsert_butler_proactive_watch,
            crate::proactive::update_butler_proactive_watch,
            crate::proactive::run_butler_proactive_watch_now,
            crate::proactive::undo_butler_proactive_memory,
            crate::proactive::list_butler_memory_tidy_logs,
            crate::proactive::undo_butler_memory_tidy_log,
            crate::proactive::proposal::accept_butler_proactive_proposal,
            crate::api::vault_api::vault_capability,
            crate::api::vault_api::vault_list,
            crate::api::vault_api::vault_create,
            crate::api::vault_api::vault_update,
            crate::api::vault_api::vault_replace_secret,
            crate::api::vault_api::vault_delete,
            crate::api::vault_api::vault_usage,
            crate::api::vault_api::vault_references,
            crate::api::vault_api::vault_confirm_reference,
            crate::api::vault_api::vault_migration_candidates,
            crate::api::vault_api::vault_migrate_candidate,
            crate::vault::approval::vault_list_use_requests,
            crate::vault::approval::vault_respond_use_request,
            crate::vault::input::vault_list_input_requests,
            crate::vault::input::vault_submit_input,
            crate::vault::input::vault_decline_input,
            crate::api::butler_memory::update_butler_memory,
            crate::api::butler_memory::delete_butler_memory,
            crate::api::butler_memory::get_butler_memory_source,
            crate::api::butler_work::list_butler_contact_task_questions,
            crate::mcp::builtin_mcp::interaction::list_recoverable_butler_questions,
            crate::db::butler_interactions::list_butler_interactions,
            crate::db::butler_interactions::prepare_butler_file_preview,
            crate::api::butler_work::answer_butler_task_question,
            crate::api::butler_work::respond_butler_contact_task_question,
            list_butler_contact_previews,
            search_butler_messages,
            crate::api::butler_contact_activity::list_butler_contact_activity,
            crate::api::approval_attention::list_pending_approval_conversations,
            crate::api::approval_attention::list_held_tool_call_ids,
            crate::api::approval_attention::list_held_tool_calls,
            conversation_notification::take_notification_destination,
            crate::api::operation_api::list_presented_agent_permissions,
            crate::api::operation_api::list_pending_operation_permissions,
            crate::api::approval_attention::set_approval_surface,
            crate::api::butler_progress::get_butler_progress_summary,
            get_butler_cache_activity,
            open_butler_contact,
            reset_butler_contact_conversation,
            load_butler_main_conversation,
            list_butler_tasks,
            list_butler_tasks_paginated,
            get_butler_task_detail,
            reset_butler_main_conversation,
            api::butler_api::butler_channel_change_required,
            conversation_exists,
            get_agent_activity_detail,
            get_conversation_message,
            get_conversation_with_messages,
            #[cfg(windows)]
            memory_diagnostics::record_snapshot_event,
            crate::db::butler_reset_history::list_butler_reset_history,
            create_conversation_with_messages,
            delete_conversation,
            delete_chat_message,
            fork_conversation,
            update_conversation,
            update_message_content,
            run_artifacts,
            #[cfg(windows)]
            artifacts::powershell::open_interactive_powershell,
            list_conversation_artifacts,
            list_artifact_versions,
            get_artifact_version,
            crate::artifacts::workspace::drawio::save_drawio,
            restore_artifact_preview,
            pop_out_artifact_preview,
            crate::artifacts::workspace::capture_artifact_element,
            crate::mcp::builtin_mcp::choices::artifact_build::build_artifact_version,
            crate::mcp::builtin_mcp::choices::artifact_build::open_artifact_version_build,
            save_artifact_to_collection,
            get_artifacts_collection,
            get_artifact_by_id,
            search_artifacts_collection,
            update_artifact_collection,
            get_collection_source_updates,
            update_collection_from_source,
            delete_artifact_collection,
            open_artifact_window,
            open_artifact_collections_window,
            prewarm_artifact_windows,
            get_artifacts_statistics,
            get_artifacts_for_completion,
            // Artifact bridge API
            crate::artifacts::storage::artifact_storage_binding,
            crate::artifacts::storage::artifact_storage_choices,
            crate::artifacts::storage::set_artifact_storage,
            crate::artifacts::artifact_bridge_api::artifact_db_transaction,
            artifact_db_query,
            artifact_db_execute,
            artifact_db_batch_execute,
            artifact_db_get_tables,
            artifact_db_get_columns,
            artifact_db_exists,
            artifact_db_delete,
            artifact_db_list,
            artifact_ai_ask,
            artifact_model_ask,
            artifact_get_assistants,
            artifact_get_config,
            get_bang_list,
            get_selected_text_api,
            set_shortcut_recording,
            suspend_global_shortcut,
            resume_global_shortcut,
            copy_image_to_clipboard,
            open_image,
            check_bun_version,
            check_uv_version,
            install_bun,
            install_uv,
            check_bun_update,
            check_bun_update_with_proxy,
            check_uv_update,
            check_uv_update_with_proxy,
            update_bun,
            update_bun_with_proxy,
            update_uv,
            update_uv_with_proxy,
            get_python_info,
            install_python3,
            check_acp_library,
            check_acp_library_update,
            install_acp_library,
            update_acp_library,
            get_acp_launch_diagnostics,
            preview_react_component,
            create_react_preview,
            create_react_preview_for_artifact,
            close_react_preview,
            create_vue_preview,
            create_vue_preview_for_artifact,
            close_vue_preview,
            run_react_artifact,
            close_react_artifact,
            clear_react_artifact_cache,
            run_vue_artifact,
            close_vue_artifact,
            clear_vue_artifact_cache,
            clear_all_template_cache,
            confirm_environment_install,
            retry_preview_after_install,
            get_mcp_servers,
            get_mcp_server,
            get_mcp_provider,
            build_mcp_prompt,
            create_message,
            update_assistant_message,
            add_mcp_server,
            update_mcp_server,
            delete_mcp_server,
            toggle_mcp_server,
            get_mcp_server_tools,
            set_connection_tools_enabled,
            update_mcp_server_tool,
            get_mcp_server_resources,
            get_mcp_server_prompts,
            update_mcp_server_prompt,
            test_mcp_connection,
            refresh_mcp_server_capabilities,
            preview_connection_refresh,
            apply_connection_refresh,
            import_disabled_connections,
            list_connection_checks,
            public_connection_endpoint,
            summarize_all_mcp_catalogs,
            // Skills 与操作 MCP 联动校验 API
            check_operation_mcp_for_skills,
            enable_operation_mcp_and_skill,
            enable_operation_mcp_and_skills,
            check_disable_operation_mcp,
            disable_operation_mcp_with_skills,
            check_disable_agent_mcp,
            disable_agent_mcp_with_skills,
            check_disable_assistant_operation_mcp,
            disable_assistant_operation_mcp_with_skills,
            check_disable_assistant_agent_mcp,
            disable_assistant_agent_mcp_with_skills,
            get_assistant_mcp_servers_with_tools,
            update_assistant_mcp_config,
            update_assistant_mcp_tool_config,
            bulk_update_assistant_mcp_tools,
            update_assistant_model_config_value,
            start_github_copilot_device_flow,
            poll_github_copilot_token,
            // Copilot LSP commands
            #[cfg(desktop)]
            stop_copilot_lsp,
            #[cfg(desktop)]
            check_copilot_status,
            #[cfg(desktop)]
            sign_in_initiate,
            #[cfg(desktop)]
            sign_in_confirm,
            #[cfg(desktop)]
            sign_out_copilot,
            #[cfg(desktop)]
            get_copilot_lsp_status,
            #[cfg(desktop)]
            get_copilot_oauth_token_from_config,
            test_copilot_token_exchange,
            create_mcp_tool_call,
            execute_mcp_tool_call,
            reject_mcp_tool_call,
            get_tool_review,
            crate::mcp::tool_review_output::get_tool_review_output_capability,
            crate::mcp::tool_review_output::reset_tool_review_output_capability,
            list_tool_reviews,
            mcp::tool_grants::tool_grant_context,
            mcp::chat_review::chat_review_state,
            mcp::chat_review::set_chat_review_mode,
            mcp::chat_review::shell_grant_preview,
            mcp::chat_review::save_shell_grant,
            mcp::chat_review::shell_grants,
            mcp::tool_grants::tool_grant_catalog,
            mcp::tool_grants::save_tool_grants,
            mcp::tool_grants::revoke_tool_grants,
            get_mcp_tool_call,
            get_mcp_tool_calls_by_conversation,
            get_conversation_loaded_mcp_tools,
            report_preview_code_runtime_error,
            stop_mcp_tool_call,
            continue_with_error,
            send_mcp_tool_results,
            list_aipp_builtin_templates,
            add_or_update_aipp_builtin_server,
            execute_aipp_builtin_tool,
            prepare_preview_code_request_for_ui,
            scan_preview_code_external_resources_for_ui,
            prepare_preview_file_request_for_ui,
            authorize_preview_code_external_resource_urls,
            authorize_preview_external_resources,
            get_preview_external_resource_policy,
            save_preview_external_resource_policy,
            list_preview_code_requests_for_conversation,
            submit_ask_user_question_response,
            submit_preview_code_response,
            mcp::builtin_mcp::choices::get_present_choices,
            mcp::builtin_mcp::choices::list_native_choices,
            mcp::builtin_mcp::choices::submit_present_choices_response,
            mcp::builtin_mcp::choices::publish_choice_project,
            mcp::builtin_mcp::choices::get_choice_project,
            mcp::builtin_mcp::choices::archive::get_collected_choice,
            mcp::builtin_mcp::choices::archive::build_collected_choice,
            mcp::builtin_mcp::choices::archive::open_collected_choice_build,
            mcp::builtin_mcp::choices::authorize_choice_source,
            mcp::builtin_mcp::choices::build::build_choice_project,
            mcp::builtin_mcp::choices::build::open_choice_build,
            mcp::builtin_mcp::choices::build::close_choice_build,
            mcp::builtin_mcp::choices::document::create_choice_document,
            mcp::builtin_mcp::choices::document::close_choice_document,
            confirm_operation_permission,
            confirm_agent_interaction,
            confirm_acp_permission,
            confirm_acp_elicitation,
            crate::api::operation_api::list_acp_elicitation_requests,
            confirm_codex_permission,
            highlight_code,
            list_syntect_themes,
            // Skill commands
            scan_skills,
            list_skills,
            get_skill_sources,
            get_skill_content,
            get_skills_for_slash_completion,
            get_skill,
            skill_exists,
            get_assistant_skills,
            get_enabled_assistant_skills,
            update_assistant_skill_config,
            toggle_assistant_skill,
            remove_assistant_skill,
            bulk_update_assistant_skills,
            cleanup_orphaned_skill_configs,
            open_skills_folder,
            open_skill_parent_folder,
            get_skills_directory,
            fetch_official_skills,
            crate::mcp::apps::get_cached_app_catalog,
            crate::mcp::apps::bundles::get_cached_agent_plugin_catalog,
            crate::mcp::apps::fetch_app_catalog,
            crate::mcp::apps::directory::fetch_app_directory,
            crate::mcp::apps::directory::get_app_directory_detail,
            crate::mcp::apps::local_mcp::inspect_local_mcp,
            crate::mcp::apps::local_mcp::check_jianying_drafts,
            crate::mcp::apps::capability::fetch_store_home,
            crate::mcp::apps::capability::fetch_store_page,
            crate::mcp::apps::capability::get_skill_bindings,
            crate::mcp::apps::capability::set_skill_bindings,
            crate::mcp::apps::capability::bind_assistant_skills,
            crate::mcp::apps::capability::get_capability_usage,
            crate::mcp::apps::managed_cli::inspect_managed_cli,
            crate::mcp::apps::managed_cli::install_managed_cli,
            crate::mcp::apps::managed_cli::resume_managed_cli,
            crate::mcp::apps::managed_cli::login::managed_cli_identity,
            crate::mcp::apps::managed_cli::login::managed_cli_login,
            crate::mcp::apps::managed_cli::login::managed_cli_setup,
            crate::mcp::apps::managed_cli::login::managed_cli_setup_status,
            crate::mcp::apps::bundles::fetch_agent_plugin_catalog,
            crate::mcp::apps::bundles::inspect_agent_plugin,
            crate::mcp::apps::bundles::list_agent_plugins,
            crate::mcp::apps::bundles::install_agent_plugin,
            crate::mcp::apps::bundles::connect_agent_plugin_stdio,
            crate::mcp::apps::bundles::create_agent_plugin_assistant,
            crate::mcp::apps::bundles::rollback_agent_plugin,
            crate::mcp::apps::bundles::uninstall_agent_plugin,
            crate::mcp::apps::bundles::get_agent_plugin_connection,
            crate::mcp::apps::bundles::set_agent_plugin_assistant,
            crate::mcp::apps::bundles::get_agent_plugin_assistants,
            crate::mcp::apps::list_app_connections,
            crate::mcp::apps::rename_app_connection,
            crate::mcp::apps::connect_catalog_app,
            crate::mcp::apps::companion::install_app_skills,
            crate::mcp::apps::verify_app_connection,
            crate::mcp::apps::disconnect_app_connection,
            crate::mcp::apps::get_app_assistant_access,
            crate::mcp::apps::get_app_authorization_url,
            crate::mcp::apps::cancel_app_replacement,
            load_skill_install_recipe_file,
            inspect_skill_archive_source,
            inspect_skill_install_recipe,
            inspect_skill_install_recipe_file,
            install_skill_install_recipe,
            install_skill_install_recipe_file,
            install_skill_archive_source,
            install_official_skill,
            open_source_url,
            delete_skill,
            // Token statistics commands
            get_conversation_token_stats,
            get_butler_group_token_stats,
            get_message_token_stats,
            // Autostart commands
            get_autostart_state,
            set_autostart,
            // Platform detection command
            get_platform,
            crate::api::mobile_capability::get_assistant_execution_capability,
            crate::api::mobile_recovery::get_mobile_recovery_snapshot,
            crate::api::mobile_recovery::dismiss_mobile_interruption,
            crate::api::mobile_recovery::get_mobile_draft,
            crate::api::mobile_tasks::get_mobile_butler_overview,
            crate::api::mobile_tasks::stop_mobile_feishu_runtime,
            crate::api::mobile_recovery::save_mobile_draft,
            crate::api::plugin_api::validate_mobile_plugin_command,
            // Updater commands
            #[cfg(desktop)]
            claim_app_release,
            #[cfg(desktop)]
            get_app_update_status,
            #[cfg(desktop)]
            check_app_update,
            #[cfg(desktop)]
            install_app_update,
            #[cfg(target_os = "macos")]
            restart_after_app_update,
            get_app_version,
            scheduler::automation::review_schedule_plan,
            scheduler::automation::confirm_schedule_plan,
            scheduler::automation::change_schedule_plan,
            scheduler::automation::grants::operation_commands,
            scheduler::automation::grants::operation_command_owner,
            scheduler::automation::grants::save_operation_command,
            list_scheduled_tasks,
            api::scheduled_task_api::scheduled_task_card_result,
            get_scheduled_task,
            preview_schedule,
            create_scheduled_task,
            update_scheduled_task,
            set_scheduled_task_enabled,
            delete_scheduled_task,
            run_scheduled_task_now,
            crate::api::scheduled_task_api::retry_automation_notification,
            stop_scheduled_task_run,
            list_scheduled_task_logs,
            list_scheduled_task_runs,
            // Plugin commands
            fetch_official_plugins,
            inspect_plugin_archive_source,
            install_plugin_archive_source,
            get_plugin_detail,
            get_plugin_preview_image,
            get_plugin_avatar_assets,
            validate_isolated_plugin_access,
            read_plugin_script,
            verify_plugin_entry_checksum,
            list_plugins,
            get_enabled_plugins,
            list_plugin_avatar_assets,
            install_plugin,
            uninstall_plugin,
            enable_plugin,
            disable_plugin,
            get_plugin_root_dir,
            get_plugin_config,
            set_plugin_config,
            get_plugin_assistant_configs,
            set_plugin_assistant_config,
            get_plugin_data,
            set_plugin_data,
            get_plugin_hook_registrations,
            list_plugin_hook_audit_logs,
            submit_js_plugin_hook_result,
            plugin_data_query,
            plugin_data_schema,
            plugin_storage_query,
            plugin_storage_execute,
            plugin_storage_schema,
            plugin_get_conversation_with_messages,
            plugin_get_assistant_detail,
            plugin_update_assistant_prompt,
            plugin_create_conversation,
            plugin_append_message,
            plugin_update_message_metadata,
            plugin_comfyui_test_connection,
            plugin_comfyui_generate_and_attach,
            plugin_execute_image_task,
            // Todo commands
            get_todos,
            // Export commands
            markdown_to_docx,
            markdown_to_pdf,
            // Office preview commands
            get_office_preview_plugin_status,
            install_office_preview_plugin,
            enable_office_preview_plugin,
            read_authorized_office_file,
            #[cfg(desktop)]
            crate::api::office_api::handle_office_file_link,
            #[cfg(desktop)]
            crate::api::chat_file_preview::open_chat_preview_file,
            #[cfg(desktop)]
            crate::api::chat_file_preview::close_chat_preview_file,
            #[cfg(desktop)]
            crate::api::chat_file_preview::reveal_chat_file,
            #[cfg(desktop)]
            crate::api::chat_file_preview::resolve_chat_file_path,
            #[cfg(desktop)]
            crate::api::chat_file_preview::inspect_chat_file_paths,
            #[cfg(desktop)]
            crate::mcp::builtin_mcp::interaction::prepare_chat_text_file_preview,
            open_office_file_externally,
            register_office_selection_ref,
            get_office_file_ref_status,
            suggest_office_copy_path,
            office_save_copy,
            office_write_copy,
            release_office_copy_origin,
            claim_office_edit_job,
            read_office_edit_job_source,
            complete_office_edit_job,
            fail_office_edit_job,
        ];
    let app = app
        .invoke_handler(move |invoke| {
            // Capabilities cover plugin commands. Keep the fixture out of all other app APIs too.
            #[cfg(desktop)]
            if cua::is_cua_window(invoke.message.webview().label())
                && !invoke.message.command().starts_with("cua_")
                && invoke.message.command() != "get_platform"
            {
                return false;
            }
            commands(invoke)
        })
        .build(tauri::generate_context!())
        .expect("error while running tauri application");

    app.run(|app_handle, e| match e {
        RunEvent::ExitRequested { api, .. } => {
            match EXIT_STATE.load(Ordering::SeqCst) {
                EXIT_STATE_IDLE => {
                    api.prevent_exit();
                }
                requested @ (EXIT_STATE_REQUESTED | EXIT_STATE_RESTART_REQUESTED) => {
                    api.prevent_exit();
                    if EXIT_STATE
                        .compare_exchange(
                            requested,
                            EXIT_STATE_CLEANING,
                            Ordering::SeqCst,
                            Ordering::SeqCst,
                        )
                        .is_ok()
                    {
                        let app_handle = app_handle.clone();
                        tauri::async_runtime::spawn(async move {
                            #[cfg(desktop)]
                            if let Err(e) = crate::mcp::builtin_mcp::search::handler::shutdown_search_browser_pool().await {
                                warn!(error = %e, "Failed to shutdown search browser pool");
                            }
                            let sync_flush = crate::sync::flush_before_exit(&app_handle);
                            let _ = tokio::time::timeout(Duration::from_secs(8), sync_flush).await;
                            EXIT_STATE.store(EXIT_STATE_READY, Ordering::SeqCst);
                            if requested == EXIT_STATE_RESTART_REQUESTED {
                                app_handle.request_restart();
                            } else {
                                app_handle.exit(0);
                            }
                        });
                    }
                }
                EXIT_STATE_CLEANING => {
                    api.prevent_exit();
                }
                EXIT_STATE_READY => {}
                _ => {
                    api.prevent_exit();
                }
            }
        }
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => {
            crate::window::awaken_aipp(app_handle);
            crate::sync::schedule_sync_after_local_change(app_handle);
        }
        RunEvent::WindowEvent {
            event: tauri::WindowEvent::Focused(true),
            ..
        } => {
            crate::sync::schedule_sync_after_local_change(app_handle);
        }
        _ => {}
    });
}

fn initialize_state(app_handle: &tauri::AppHandle) -> FeatureConfigState {
    let db = SystemDatabase::new(app_handle).expect("Failed to connect to database");
    let configs = db.get_all_feature_config().expect("Failed to load feature configs");
    let mut configs_map = HashMap::new();
    for config in configs.clone().into_iter() {
        let feature_code = config.feature_code.clone();
        let key = config.key.clone();
        configs_map
            .entry(feature_code.clone())
            .or_insert(HashMap::new())
            .insert(key.clone(), config);
    }
    FeatureConfigState {
        configs: Arc::new(TokioMutex::new(configs)),
        config_feature_map: Arc::new(TokioMutex::new(configs_map)),
    }
}

fn initialize_name_cache_state(app_handle: &tauri::AppHandle) -> NameCacheState {
    let assistant_db = AssistantDatabase::new(app_handle).expect("Failed to connect to database");
    let assistants = assistant_db.get_assistants().expect("Failed to load assistants");
    let mut assistant_names = HashMap::new();
    for assistant in assistants.clone().into_iter() {
        assistant_names.insert(assistant.id, assistant.name.clone());
    }

    NameCacheState {
        assistant_names: Arc::new(TokioMutex::new(assistant_names)),
    }
}

#[cfg(desktop)]
pub(crate) fn register_global_shortcuts(app_handle: &tauri::AppHandle) {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

    info!("开始注册全局快捷键...");

    // 先安装插件（只安装一次即可）。若已安装会返回错误，忽略即可。
    let _ = app_handle.plugin(
        tauri_plugin_global_shortcut::Builder::new()
            .with_handler(|_app, _shortcut, event| {
                // 仅在按键释放时触发
                if event.state() == ShortcutState::Released {
                    let t_event = std::time::Instant::now();
                    info!("Global shortcut released: start handling");
                    // 如果正在录入快捷键，忽略全局事件
                    if let Some(state) = _app.try_state::<AppState>() {
                        if *state.recording_shortcut.blocking_lock() {
                            debug!("正在录入快捷键，忽略全局快捷键事件");
                            return;
                        }
                    }

                    // macOS：使用“先复制，再延迟聚焦，再后台读取剪贴板”的策略，绕过慢速 crate
                    if onboarding::intercept_home(_app) {
                        return;
                    }
                    #[cfg(target_os = "macos")]
                    {
                        use std::thread;
                        use std::time::Duration;

                        // 1) 读取当前剪贴板
                        let t_prev = std::time::Instant::now();
                        let previous = read_clipboard_text().unwrap_or_default();
                        let prev_ms = t_prev.elapsed().as_millis();

                        // 2) 立刻向前台应用发送 Cmd+C（尽量不等我们窗口抢焦点）
                        let t_apple = std::time::Instant::now();
                        if let Err(e) = crate::artifacts::applescript::run_applescript(
                            "tell application \"System Events\" to keystroke \"c\" using {command down}"
                        ) {
                            debug!(error=%format!("{:?}", e), "AppleScript copy dispatch failed");
                        }
                        let apple_ms = t_apple.elapsed().as_millis();

                        // 3) 稍等 25ms 再打开/聚焦 Ask 窗口，给前台应用时间处理复制
                        thread::sleep(Duration::from_millis(25));
                        let t_open = std::time::Instant::now();
                        handle_open_ask_window(_app);
                        info!(elapsed_ms=%t_open.elapsed().as_millis(), "Ask window opened/focused (mac, delayed)");

                        // 4) 后台线程：等待 150~180ms，读取剪贴板，恢复之前内容，若变更则发事件
                        let app_handle = _app.clone();
                        tauri::async_runtime::spawn_blocking(move || {
                            use std::thread;
                            use std::time::Duration;
                            let t_worker = std::time::Instant::now();
                            thread::sleep(Duration::from_millis(160));
                            let t_new = std::time::Instant::now();
                            let new_clip = read_clipboard_text().unwrap_or_default();
                            let new_ms = t_new.elapsed().as_millis();
                            let t_restore = std::time::Instant::now();
                            write_clipboard_text(&previous);
                            let restore_ms = t_restore.elapsed().as_millis();
                            info!(prev_ms=%prev_ms, apple_ms=%apple_ms, read_new_ms=%new_ms, restore_ms=%restore_ms, worker_total_ms=%t_worker.elapsed().as_millis(), "Copy-first worker timings (mac)");

                            if !new_clip.is_empty() && new_clip != previous {
                                let _ = app_handle.emit("get_selected_text_event", new_clip.clone());
                                if let Some(state) = app_handle.try_state::<AppState>() {
                                    *state.selected_text.blocking_lock() = new_clip;
                                }
                            } else {
                                debug!("Copy-first worker: no new selection or same as previous");
                            }
                        });

                        let dt_total = t_event.elapsed().as_millis();
                        info!(elapsed_ms=%dt_total, "Global shortcut (mac) initial path done");
                        return;
                    }

                    // 其他平台：保留原有快速获取 + 异步回退
                    #[cfg(not(target_os = "macos"))]
                    {
                        // 先尝试快速获取（不阻塞 UI）
                        let mut immediate: Option<String> = None;
                        let t_sel = std::time::Instant::now();
                        match get_selected_text() {
                            Ok(t) if !t.is_empty() => {
                                let dt = t_sel.elapsed().as_millis();
                                info!(elapsed_ms=%dt, len=t.len(), "Fast selected-text attempt succeeded");
                                immediate = Some(t)
                            }
                            Ok(_) => {
                                let dt = t_sel.elapsed().as_millis();
                                info!(elapsed_ms=%dt, "Fast selected-text attempt empty");
                            }
                            Err(e) => {
                                let dt = t_sel.elapsed().as_millis();
                                warn!(elapsed_ms=%dt, error=%e.to_string(), "Fast selected-text attempt failed");
                            }
                        }

                        // 立即打开 Ask 窗口，提升唤醒速度
                        let t_open = std::time::Instant::now();
                        handle_open_ask_window(_app);
                        let dt_open = t_open.elapsed().as_millis();
                        info!(elapsed_ms=%dt_open, "Ask window opened/focused (handle_open_ask_window)");

                        // 如果快速获取到了，立刻发给前端并缓存
                        if let Some(text) = immediate {
                            if !text.is_empty() {
                                let _ = _app.emit("get_selected_text_event", text.clone());
                                if let Some(state) = _app.try_state::<AppState>() {
                                    *state.selected_text.blocking_lock() = text;
                                }
                                let dt_total = t_event.elapsed().as_millis();
                                info!(elapsed_ms=%dt_total, "Global shortcut handling done (no fallback needed)");
                                return;
                            }
                        }

                        let dt_total = t_event.elapsed().as_millis();
                        info!(elapsed_ms=%dt_total, "Global shortcut handling finished initial path");
                    }
                }
            })
            .build(),
    );

    // 根据配置计算需要注册的快捷键字符串（global-hotkey 解析格式）
    let (shortcut_str, from_fallback) = {
        let state = app_handle.state::<FeatureConfigState>();
        let config_feature_map = state.config_feature_map.blocking_lock();
        if let Some(shortcuts_cfg) = config_feature_map.get("shortcuts") {
            if let Some(sc) = shortcuts_cfg.get("shortcut") {
                (sc.value.clone(), false)
            } else {
                // 兼容旧字段：modifier_key + Space
                let modifier = shortcuts_cfg
                    .get("modifier_key")
                    .map(|c| c.value.clone())
                    .unwrap_or_else(|| {
                        #[cfg(target_os = "macos")]
                        {
                            "option".to_string()
                        }
                        #[cfg(not(target_os = "macos"))]
                        {
                            "alt".to_string()
                        }
                    });
                let mk = modifier.to_lowercase();
                let mod_token = if mk == "ctrl" || mk == "control" {
                    "Ctrl"
                } else if mk == "shift" {
                    "Shift"
                } else if mk == "cmd" || mk == "command" || mk == "super" {
                    #[cfg(target_os = "macos")]
                    {
                        "Command"
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        "Super"
                    }
                } else if mk == "option" || mk == "alt" {
                    "Alt"
                } else {
                    #[cfg(target_os = "macos")]
                    {
                        "Option"
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        "Alt"
                    }
                };
                (format!("{}+Space", mod_token), true)
            }
        } else {
            // 默认值
            #[cfg(target_os = "macos")]
            let s = "Option+Space".to_string();
            #[cfg(not(target_os = "macos"))]
            let s = "Alt+Space".to_string();
            (s, true)
        }
    };

    // 先清空旧注册，再注册新快捷键
    if let Err(e) = app_handle.global_shortcut().unregister_all() {
        debug!(error=%e, "卸载旧全局快捷键失败或未注册，继续");
    }

    match app_handle.global_shortcut().register(shortcut_str.as_str()) {
        Ok(_) => {
            if from_fallback {
                info!("✓ 成功注册全局快捷键(回退): {}", shortcut_str);
            } else {
                info!("✓ 成功注册全局快捷键: {}", shortcut_str);
            }
        }
        Err(e) => {
            warn!(error=%e, shortcut=%shortcut_str, "无法注册全局快捷键 (可能格式无效或被占用)");
        }
    }
}

#[cfg(desktop)]
pub(crate) async fn reconfigure_global_shortcuts_async(app_handle: &tauri::AppHandle) {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;

    info!("开始重新注册全局快捷键(异步)...");

    // 计算当前配置的快捷键字符串（异步锁避免阻塞 runtime）
    let shortcut_str = {
        let state = app_handle.state::<FeatureConfigState>();
        let config_feature_map = state.config_feature_map.lock().await;
        if let Some(shortcuts_cfg) = config_feature_map.get("shortcuts") {
            if let Some(sc) = shortcuts_cfg.get("shortcut") {
                sc.value.clone()
            } else {
                // 回退基于旧字段 modifier_key
                let modifier = shortcuts_cfg
                    .get("modifier_key")
                    .map(|c| c.value.clone())
                    .unwrap_or_else(|| {
                        #[cfg(target_os = "macos")]
                        {
                            "option".to_string()
                        }
                        #[cfg(not(target_os = "macos"))]
                        {
                            "alt".to_string()
                        }
                    });
                let mk = modifier.to_lowercase();
                let mod_token = if mk == "ctrl" || mk == "control" {
                    "Ctrl"
                } else if mk == "shift" {
                    "Shift"
                } else if mk == "cmd" || mk == "command" || mk == "super" {
                    #[cfg(target_os = "macos")]
                    {
                        "Command"
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        "Super"
                    }
                } else if mk == "option" || mk == "alt" {
                    "Alt"
                } else {
                    #[cfg(target_os = "macos")]
                    {
                        "Option"
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        "Alt"
                    }
                };
                format!("{}+Space", mod_token)
            }
        } else {
            // 默认值
            #[cfg(target_os = "macos")]
            let s = "Option+Space".to_string();
            #[cfg(not(target_os = "macos"))]
            let s = "Alt+Space".to_string();
            s
        }
    };

    // 重新注册
    if let Err(e) = app_handle.global_shortcut().unregister_all() {
        debug!(error=%e, "卸载旧全局快捷键失败或未注册，继续");
    }
    match app_handle.global_shortcut().register(shortcut_str.as_str()) {
        Ok(_) => info!("✓ 成功注册全局快捷键: {}", shortcut_str),
        Err(e) => {
            warn!(error=%e, shortcut=%shortcut_str, "无法注册全局快捷键 (可能格式无效或被占用)")
        }
    }
}
const EXIT_STATE_IDLE: u8 = 0;
const EXIT_STATE_REQUESTED: u8 = 1;
const EXIT_STATE_CLEANING: u8 = 2;
const EXIT_STATE_READY: u8 = 3;
const EXIT_STATE_RESTART_REQUESTED: u8 = 4;
static EXIT_STATE: AtomicU8 = AtomicU8::new(EXIT_STATE_IDLE);
static RUSTLS_CRYPTO_PROVIDER_READY: OnceLock<()> = OnceLock::new();

pub(crate) fn ensure_rustls_crypto_provider() {
    RUSTLS_CRYPTO_PROVIDER_READY.get_or_init(|| {
        if let Err(error) = rustls::crypto::aws_lc_rs::default_provider().install_default() {
            debug!(
                "rustls crypto provider already initialized, keep existing provider: {:?}",
                error
            );
        }
    });
}
