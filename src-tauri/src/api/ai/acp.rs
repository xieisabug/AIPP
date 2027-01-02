//! ACP (Agent Client Protocol) integration module
//! Handles communication with ACP-compatible agents via stdio

use crate::acp_mcp_bridge::{
    ensure_proxy_server, ACP_MCP_BRIDGE_ARG, ACP_MCP_CONVERSATION_ID_ENV, ACP_MCP_DB_PATH_ENV,
    ACP_MCP_NATIVE_DUPLICATE_FILTER_ENV, ACP_MCP_PROXY_ADDR_ENV, ACP_MCP_PROXY_TOKEN_ENV,
    ACP_MCP_SELECTED_TOOLS_ENV, ACP_MCP_SELECTED_TOOLS_FILE_ENV,
};
use crate::api::ai::config::build_proxy_env_vars;
use super::acp_thoughts::AcpThoughts;
use crate::api::ai::agent_completion::{handle_agent_success, AgentKind};
use crate::api::ai::agent_driver::events::{AgentEventIdentity, ChatWindowsEventSink, emit_to_window, emit_to_chat_windows};
use crate::api::ai::agent_driver::failure::{AgentDiagnosticBuffer, AgentFailure, AgentFailureStage, emit_normalized_failure_to_sink, emit_failure_to_window};
use crate::api::ai::conversation::{
    extract_tool_result, infer_media_type_from_url, parse_data_url,
};
use crate::api::assistant_api::resolve_acp_provider_id;
use crate::api::ai::context_manager::token_estimator::estimate_by_content;
use crate::api::ai::events::{
    ConversationEvent, ConversationListActivityEvent, MCPToolCallUpdateEvent,
    MessageUpdateEvent, TITLE_CHANGE_EVENT,
};
use crate::api::operation_api::{
    emit_permission_request_event, emit_permission_resolved_event, PermissionResolvedEvent,
    ACP_PERMISSION_RESOLVED_EVENT,
};
use crate::db::assistant_db::{AssistantDatabase, AssistantModelConfig};
use crate::db::conversation_db::{
    AttachmentType, ConversationDatabase, MessageAttachment, Repository,
};
use crate::db::llm_db::{LLMDatabase, LLMProviderConfig};
use crate::db::mcp_db::{MCPDatabase, MCPToolCall};
use crate::errors::AppError;
use crate::mcp::builtin_mcp::operation::{
    bash_ops::BashOperations,
    file_ops::{FileOperations, ReadTarget},
    permission::PermissionManager,
    state::OperationState,
    types::{
        BashProcessStatus, GetBashOutputRequest, ReadFileRequest, ReadFileResponse, WriteFileRequest,
    },
};
use crate::plugin::hook_bus::PluginHookBus;
use crate::state::activity_state::ConversationActivityManager;
use crate::utils::background_process::background_command;
use crate::utils::window_utils::{
    emit_conversation_list_activity,
};
use agent_client_protocol::schema::v1 as acp;
use agent_client_protocol::schema::ProtocolVersion;
use base64::Engine;
use serde_json::{Map as JsonMap, Value as JsonValue};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::sync::oneshot;
use tokio::sync::Mutex as TokioMutex;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use tracing::{debug, error, info, warn};

/// ACP configuration extracted from assistant_model_config
#[derive(Debug, Clone)]
pub struct AcpConfig {
    /// Provider-row identity captured when this native runtime is prepared.
    pub instance_id: Option<i64>,
    pub directory_scope: String,
    pub cli_command: String,
    pub working_directory: PathBuf,
    pub env_vars: HashMap<String, String>,
    pub additional_args: Vec<String>,
    pub model: Option<String>,
    pub thought_level: Option<String>,
    pub butler_instructions: Option<String>,
    pub selected_mcp_tools_payload: String,
    pub session_signature: String,
}

#[derive(Debug, Clone)]
pub struct AcpLaunchPlan {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub extra_env: HashMap<String, String>,
    pub proxy_strategy: String,
}

impl AcpLaunchPlan {
    fn command(&self, environment: &HashMap<String, String>) -> std::process::Command {
        let mut command = super::official_cli::command(&self.program, environment);
        command.args(&self.args).envs(&self.extra_env);
        command
    }
}

async fn build_acp_manual_mcp_servers(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    selected_mcp_tools_payload: &str,
    mcp_scope: &crate::acp_mcp_bridge::provenance::NativeMcpScope,
) -> Result<Vec<acp::McpServer>, String> {
    if selected_mcp_tools_payload.trim().is_empty() || selected_mcp_tools_payload.trim() == "[]" {
        return Ok(Vec::new());
    }

    let bridge_command = std::env::current_exe()
        .map_err(|error| format!("Failed to resolve AIPP executable for ACP MCP bridge: {error}"))?;
    let mcp_db_path = MCPDatabase::db_path(app_handle)?;
    let mut proxy_config = ensure_proxy_server(app_handle.clone()).await?;
    proxy_config.token = mcp_scope.token().to_string();
    let selected_tools_file = mcp_scope.attach_selected_tools_file(selected_mcp_tools_payload)?;
    Ok(build_acp_manual_mcp_servers_with_env(
        bridge_command,
        mcp_db_path,
        conversation_id,
        proxy_config.addr,
        proxy_config.token,
        ACP_MCP_SELECTED_TOOLS_FILE_ENV,
        selected_tools_file.display().to_string(),
    ))
}

#[cfg(test)]
fn build_acp_manual_mcp_servers_from_parts(
    bridge_command: PathBuf,
    mcp_db_path: PathBuf,
    conversation_id: i64,
    proxy_addr: String,
    proxy_token: String,
    selected_mcp_tools_payload: String,
) -> Vec<acp::McpServer> {
    build_acp_manual_mcp_servers_with_env(
        bridge_command,
        mcp_db_path,
        conversation_id,
        proxy_addr,
        proxy_token,
        ACP_MCP_SELECTED_TOOLS_ENV,
        selected_mcp_tools_payload,
    )
}

fn build_acp_manual_mcp_servers_with_env(
    bridge_command: PathBuf,
    mcp_db_path: PathBuf,
    conversation_id: i64,
    proxy_addr: String,
    proxy_token: String,
    selected_tools_env_key: &str,
    selected_tools_env_value: String,
) -> Vec<acp::McpServer> {
    vec![acp::McpServer::Stdio(
        acp::McpServerStdio::new("AIPP MCP Tools", bridge_command)
            .args(vec![ACP_MCP_BRIDGE_ARG.to_string()])
            .env(vec![
                acp::EnvVariable::new(
                    ACP_MCP_DB_PATH_ENV,
                    mcp_db_path.display().to_string(),
                ),
                acp::EnvVariable::new(
                    ACP_MCP_CONVERSATION_ID_ENV,
                    conversation_id.to_string(),
                ),
                acp::EnvVariable::new(ACP_MCP_NATIVE_DUPLICATE_FILTER_ENV, "1"),
                acp::EnvVariable::new(ACP_MCP_PROXY_ADDR_ENV, proxy_addr),
                acp::EnvVariable::new(ACP_MCP_PROXY_TOKEN_ENV, proxy_token),
                acp::EnvVariable::new(selected_tools_env_key, selected_tools_env_value),
            ]),
    )]
}

/// 构建助手当前选中的 MCP server/tool 快照（JSON 字符串，无选中时为 "[]"）。
/// ACP 与 Codex app-server 通道共用：快照通过桥接进程暴露给外部 agent。
pub fn build_selected_mcp_tools_payload(
    app_handle: &tauri::AppHandle,
    assistant_id: i64,
    conversation_id: Option<i64>,
) -> Result<String, String> {
    build_selected_mcp_tools_with_catalog(app_handle, assistant_id, conversation_id, None)
        .map(|(payload, _)| payload)
}

pub(crate) fn collect_native_dynamic_mcp_catalog(
    servers: &[crate::api::assistant_api::MCPServerWithTools],
) -> Vec<(String, String)> {
    let mut catalog: Vec<(String, String)> = servers
        .iter()
        .filter(|server| server.is_enabled)
        .filter(|server| {
            !crate::mcp::builtin_mcp::templates::is_dynamic_catalog_excluded_command(
                server.command.as_deref(),
            )
        })
        .filter_map(|server| {
            let tool_names: Vec<&str> = server
                .tools
                .iter()
                .filter(|tool| {
                    tool.is_enabled
                        && !(server.command.as_deref() == Some("aipp:operation")
                            && matches!(
                                tool.name.as_str(),
                                "read_file" | "write_file" | "execute_bash" | "get_bash_output"
                            ))
                })
                .map(|tool| tool.name.as_str())
                .collect();
            if tool_names.is_empty() {
                return None;
            }
            let summary_base = if server.summary.trim().is_empty() {
                "暂无摘要"
            } else {
                server.summary.trim()
            };
            let tool_preview = crate::mcp::builtin_mcp::dynamic_search::format_server_tool_preview(
                &tool_names,
                crate::mcp::builtin_mcp::dynamic_search::CATALOG_TOOL_PREVIEW_LIMIT,
            );
            Some((server.name.clone(), format!("{summary_base}{tool_preview}")))
        })
        .collect();
    catalog.sort_by(|left, right| left.0.cmp(&right.0));
    catalog.dedup_by(|left, right| left.0 == right.0);
    catalog
}

/// 返回 `(selected_mcp_tools_payload, dynamic_catalog)`：开启原生动态 MCP 时，
/// `dynamic_catalog` 包含可供 `load_mcp_server` / `load_mcp_tool` 发现的工具集摘要。
/// `driver` 为本轮实际使用的智能体驱动，定时任务据此决定是否提供 AIPP 接管工具。
pub fn build_selected_mcp_tools_with_catalog(
    app_handle: &tauri::AppHandle,
    assistant_id: i64,
    conversation_id: Option<i64>,
    driver: Option<&str>,
) -> Result<(String, Vec<(String, String)>), String> {
    use crate::api::assistant_api::{MCPServerWithTools, MCPToolInfo};
    let kind = crate::mcp::butler_tools::conversation_kind(app_handle, conversation_id).map_err(|e| e.to_string())?;
    if kind == crate::scheduler::escalation::APPROVAL_KIND {
        let tools = crate::mcp::butler_tools::approval_tools(app_handle).map_err(|e| e.to_string())?;
        return Ok((selected_tools_payload(tools)?, Vec::new()));
    }
    let db = AssistantDatabase::new(app_handle).map_err(|e| e.to_string())?;
    let global_experiment = app_handle
        .try_state::<crate::FeatureConfigState>()
        .and_then(|state| {
            let map = state.config_feature_map.try_lock().ok()?;
            map.get("experimental")
                .and_then(|exp| exp.get("dynamic_mcp_loading_enabled"))
                .map(|cfg| {
                    let v = cfg.value.trim().to_ascii_lowercase();
                    !v.is_empty() && !matches!(v.as_str(), "false" | "0" | "off")
                })
        })
        .unwrap_or(false);
    let dynamic = crate::mcp::prompt::assistant_dynamic_mcp_enabled(&db, assistant_id, global_experiment)?;
    let mut servers: Vec<MCPServerWithTools> = db.get_assistant_mcp_servers_with_tools(assistant_id)
        .map_err(|e| e.to_string())?.into_iter()
        .filter(|(_,name,command,enabled,_)| *enabled && name != "MCP 动态加载工具" && command.as_deref() != Some("aipp:dynamic_mcp"))
        .map(|(id,name,command,is_enabled,tools)| MCPServerWithTools {
            id,name,command,is_enabled,summary:String::new(),
            tools: tools.into_iter().filter(|(_,_,_,enabled,_,_)| *enabled)
                .map(|(id,name,description,is_enabled,is_auto_run,parameters)| MCPToolInfo {
                    id,name,description,is_enabled,is_auto_run,parameters,
                }).collect(),
        }).collect();
    let is_proactive = kind == crate::proactive::tools::PROACTIVE_RUN_KIND;
    if kind == crate::db::message_preview::SCHEDULED_RUN_KIND {
        // 与普通模型的定时任务同一份工具（不使用动态加载）；工具调用经桥接走定时任务准入。
        let butler_mode = conversation_id.is_some_and(|id| crate::scheduler::is_butler_mode_run(app_handle, id));
        let has_fixed_operations = conversation_id.is_some_and(crate::scheduler::agent_run::has_fixed_operations);
        crate::mcp::butler_tools::prepare_scheduled_run_tools(app_handle, &mut servers, butler_mode, has_fixed_operations)
            .map_err(|e| e.to_string())?;
        let mut fallback = false;
        if let Some(driver) = driver {
            let detail = crate::api::assistant_api::get_assistant(app_handle.clone(), assistant_id)?;
            if crate::scheduler::agent_run::operation_fallback_needed(app_handle, &detail, driver) {
                crate::mcp::butler_tools::add_operation_fallback_tools(app_handle, &mut servers)
                    .map_err(|e| e.to_string())?;
                fallback = true;
            }
        }
        let payload = selected_tools_payload(servers)?;
        return Ok((if fallback { mark_operation_fallback_tools(&payload)? } else { payload }, Vec::new()));
    }
    let mut dynamic_catalog = Vec::new();
    if is_proactive {
        let allow_notifications = crate::proactive::allow_notifications(app_handle).unwrap_or(true);
        let allow_scheduled_tasks = crate::proactive::allow_scheduled_tasks(app_handle).unwrap_or(true);
        servers = crate::mcp::prompt::collect_all_enabled_servers_for_dynamic_mode(app_handle)
            .map_err(|e| e.to_string())?;
        crate::mcp::butler_tools::prepare_proactive_run_tools(
            app_handle,
            &mut servers,
            allow_notifications,
            allow_scheduled_tasks,
            crate::proactive::is_light_scout(app_handle, conversation_id).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        dynamic_catalog = collect_native_dynamic_mcp_catalog(&servers);
        for server in &mut servers {
            server.tools.retain(|tool| {
                crate::mcp::builtin_mcp::templates::is_dynamic_loading_fixed_tool(
                    server.command.as_deref(),
                    &tool.name,
                    true,
                )
            });
        }
        return Ok((selected_tools_payload_with_mode(servers, true)?, dynamic_catalog));
    }
    if dynamic {
        servers = crate::mcp::prompt::collect_all_enabled_servers_for_dynamic_mode(app_handle).map_err(|e|e.to_string())?;
        let access = match conversation_id {
            Some(id) => crate::mcp::assistant_access::Restrictions::conversation(app_handle, Some(id))?,
            None => crate::mcp::assistant_access::Restrictions::load(&db, assistant_id)?,
        };
        servers.retain(|s|access.server(s.id));
        for server in &mut servers { server.tools.retain(|t|access.tool(server.id,t.id)); }
        dynamic_catalog = collect_native_dynamic_mcp_catalog(&servers);
    }
    crate::mcp::butler_tools::inject(app_handle, &mut servers, &kind).map_err(|e| e.to_string())?;
    crate::api::group_apps::inject(app_handle,&mut servers,&kind,conversation_id)?;
    // Ordinary chats must not inherit administration just because it was configured on the assistant.
    if !crate::mcp::builtin_mcp::templates::is_butler_conversation_kind(&kind) {
        servers.retain(|s| s.command.as_deref() != Some("aipp:superadmin"));
    }
    let payload = if dynamic {
        let butler = crate::mcp::builtin_mcp::templates::is_butler_conversation_kind(&kind);
        for server in &mut servers {
            server.tools.retain(|tool|crate::mcp::builtin_mcp::templates::is_dynamic_loading_fixed_tool(server.command.as_deref(),&tool.name,butler));
        }
        selected_tools_payload_with_mode(servers,true)?
    } else { selected_tools_payload(servers)? };
    Ok((payload, dynamic_catalog))
}

/// 桥接默认隐藏与智能体自带工具重名的 AIPP 命令与文件工具；定时任务的接管工具要保留，在快照里标记出来。
/// 桥接只对 `aipp:operation` 的工具做重名隐藏，按名称标记即可，不影响其他工具集。
fn mark_operation_fallback_tools(payload: &str) -> Result<String, String> {
    let mut servers: Vec<serde_json::Value> = serde_json::from_str(payload).map_err(|e| e.to_string())?;
    for server in &mut servers {
        let Some(tools) = server["tools"].as_array_mut() else { continue };
        for tool in tools {
            let name = tool["tool_name"].as_str().unwrap_or_default();
            if crate::api::ai::agent_driver::unattended::OPERATION_FALLBACK_TOOLS.contains(&name) {
                tool["keep_with_native"] = serde_json::json!(true);
            }
        }
    }
    serde_json::to_string(&servers).map_err(|e| e.to_string())
}

pub(crate) fn selected_tools_payload(servers: Vec<crate::api::assistant_api::MCPServerWithTools>) -> Result<String, String> {
    selected_tools_payload_with_mode(servers,false)
}

pub(crate) fn selected_tools_payload_with_mode(servers: Vec<crate::api::assistant_api::MCPServerWithTools>, dynamic: bool) -> Result<String,String> {
    let payload: Vec<_> = servers.into_iter().filter(|s| s.is_enabled && !s.tools.is_empty()).map(|server| {
        let tools: Vec<_> = server.tools.into_iter().map(|tool| serde_json::json!({
            "tool_id":tool.id,"server_id":server.id,"server_name":server.name,
            "tool_name":tool.name,"tool_description":tool.description,"parameters":tool.parameters,"is_enabled":true,
        })).collect();
        let mut item = serde_json::json!({"server_id":server.id,"server_name":server.name,"is_enabled":true,"tools":tools});
        if dynamic { item["dynamic_loading_enabled"] = serde_json::json!(true); }
        item
    }).collect();
    serde_json::to_string(&payload).map_err(|e| e.to_string())
}

pub fn refresh_acp_selected_mcp_tools_payload(
    app_handle: &tauri::AppHandle,
    assistant_id: i64,
    conversation_id: Option<i64>,
    config: &mut AcpConfig,
) -> Result<(), String> {
    config.selected_mcp_tools_payload = build_selected_mcp_tools_payload(app_handle, assistant_id, conversation_id)?;
    Ok(())
}

pub(crate) fn merge_acp_env_blob(env_vars: &mut HashMap<String, String>, raw: &str) {
    // Provider forms accept JSON as well as the KEY=VALUE format used by assistants.
    if let Ok(entries) = serde_json::from_str::<HashMap<String, String>>(raw) {
        for (key, value) in entries {
            insert_cli_env(env_vars, &key, value);
        }
        return;
    }
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        if let Some((key, value)) = trimmed.split_once('=') {
            let key = key.trim();
            if !key.is_empty() {
                insert_cli_env(env_vars, key, value.trim().to_string());
            }
        }
    }
}

fn insert_cli_env(env_vars: &mut HashMap<String, String>, key: &str, value: String) {
    #[cfg(windows)]
    if let Some(previous) = env_vars.keys().find(|name| name.eq_ignore_ascii_case(key) && *name != key).cloned() {
        env_vars.remove(&previous);
    }
    env_vars.insert(key.to_string(), value);
}

const CLAUDE_SETTINGS_AUTH_MODE: &str = "claude_settings";
const CLAUDE_ENV_AUTH_MODE: &str = "env_vars";
const CLAUDE_AUTH_ENV_KEYS: [&str; 3] =
    ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_BASE_URL"];

fn env_blob_contains_any_key(raw: &str, keys: &[&str]) -> bool {
    let mut environment = HashMap::new();
    merge_acp_env_blob(&mut environment, raw);
    environment.keys().any(|key| keys.iter().any(|candidate| key.eq_ignore_ascii_case(candidate)))
}

fn has_explicit_claude_auth_override(
    provider_configs: &[LLMProviderConfig],
    model_configs: &[AssistantModelConfig],
) -> bool {
    let has_provider_override = provider_configs.iter().any(|config| {
        if config.name == "acp_claude_env_vars" {
            return !config.value.trim().is_empty();
        }

        if config.name == "acp_env_vars" {
            return env_blob_contains_any_key(&config.value, &CLAUDE_AUTH_ENV_KEYS);
        }

        config.name.strip_prefix("acp_env_").is_some_and(|key| {
            CLAUDE_AUTH_ENV_KEYS.iter().any(|candidate| key.eq_ignore_ascii_case(candidate))
        })
    });

    let has_model_override = model_configs.iter().any(|config| {
        if config.name == "acp_claude_env_vars" {
            return config.value.as_deref().is_some_and(|value| !value.trim().is_empty());
        }

        if config.name == "acp_env_vars" {
            return config
                .value
                .as_deref()
                .is_some_and(|value| env_blob_contains_any_key(value, &CLAUDE_AUTH_ENV_KEYS));
        }

        config.name.strip_prefix("acp_env_").is_some_and(|key| {
            CLAUDE_AUTH_ENV_KEYS.iter().any(|candidate| key.eq_ignore_ascii_case(candidate))
        }) && config.value.as_deref().is_some_and(|value| !value.trim().is_empty())
    });

    has_provider_override || has_model_override
}

fn resolve_claude_auth_mode(
    cli_command: &str,
    explicit_mode: Option<String>,
    provider_configs: &[LLMProviderConfig],
    model_configs: &[AssistantModelConfig],
) -> Option<String> {
    if cli_command != "claude-code-acp" {
        return None;
    }

    if let Some(mode) = explicit_mode.filter(|mode| !mode.trim().is_empty()) {
        return Some(mode);
    }

    if has_explicit_claude_auth_override(provider_configs, model_configs) {
        Some(CLAUDE_ENV_AUTH_MODE.to_string())
    } else {
        Some(CLAUDE_SETTINGS_AUTH_MODE.to_string())
    }
}

fn load_claude_settings_env_vars_from_path(
    path: &Path, require_auth: bool,
) -> Result<HashMap<String, String>, AppError> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if !require_auth && error.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(error) => return Err(AppError::UnknownError(format!("读取 Claude settings.json 失败 ({}): {error}", path.display()))),
    };
    let parsed: serde_json::Value = serde_json::from_str(&raw).map_err(|e| {
        AppError::UnknownError(format!("解析 Claude settings.json 失败 ({}): {e}", path.display()))
    })?;
    let Some(env_object) = parsed.get("env").and_then(|value| value.as_object()) else {
        if !require_auth && parsed.get("env").is_none() { return Ok(HashMap::new()); }
        return Err(AppError::UnknownError(format!("Claude settings.json 中缺少 env 对象 ({})", path.display())));
    };
    let env_vars: HashMap<_, _> = env_object.iter()
        .filter_map(|(name, value)| value.as_str().map(|s| (name.clone(), s.to_owned()))).collect();
    if require_auth && env_vars.is_empty() {
        return Err(AppError::UnknownError(format!("Claude settings.json 的 env 对象为空 ({})", path.display())));
    }
    Ok(env_vars)
}

fn get_claude_model_override(
    cli_command: &str,
    env_vars: &HashMap<String, String>,
) -> Option<String> {
    if cli_command != "claude-code-acp" {
        return None;
    }

    env_vars
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("ANTHROPIC_MODEL"))
        .map(|(_, value)| value.trim().to_string())
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("default"))
}

/// 为 ACP agent client 注入标准代理环境变量，但不覆盖显式配置的代理变量。
pub fn apply_network_proxy_to_env_vars(
    env_vars: &mut HashMap<String, String>,
    proxy_url: &str,
) -> usize {
    let proxy_env_groups =
        [["HTTP_PROXY", "http_proxy"], ["HTTPS_PROXY", "https_proxy"], ["ALL_PROXY", "all_proxy"]];
    let proxy_envs = build_proxy_env_vars(proxy_url);
    let mut injected = 0;

    for env_group in proxy_env_groups {
        let has_existing = env_vars.keys().any(|existing| {
            env_group.iter().any(|candidate| existing.eq_ignore_ascii_case(candidate))
        });
        if has_existing {
            continue;
        }

        for env_name in env_group {
            if let Some(proxy_value) = proxy_envs.get(env_name) {
                env_vars.insert(env_name.to_string(), proxy_value.clone());
                injected += 1;
            }
        }
    }

    // Native HTTP/SSE servers and browser callbacks stay on the loopback interface.
    let configured = env_vars.get("no_proxy").or_else(|| env_vars.get("NO_PROXY")).cloned()
        .or_else(|| std::env::var("no_proxy").or_else(|_| std::env::var("NO_PROXY")).ok())
        .unwrap_or_default();
    let mut bypass: Vec<_> = configured.split(',').map(str::trim).filter(|host| !host.is_empty()).collect();
    for host in ["localhost", "127.0.0.1", "::1", "[::1]"] {
        if !bypass.iter().any(|existing| existing.eq_ignore_ascii_case(host)) {
            bypass.push(host);
        }
    }
    let bypass = bypass.join(",");
    env_vars.insert("no_proxy".into(), bypass.clone());
    env_vars.insert("NO_PROXY".into(), bypass);
    injected
}

#[derive(Debug, Clone)]
pub enum AcpPermissionDecision {
    Selected(String),
    Cancelled,
}

struct PendingAcpPermissionRequest {
    grant: Option<crate::mcp::tool_grants::Context>,
    presented: Option<JsonValue>,
    butler_guard: Option<crate::mcp::builtin_mcp::superadmin::approval::NativeApprovalGuard>,
    sender: oneshot::Sender<AcpPermissionDecision>,
    conversation_id: Option<i64>,
    event: AcpPermissionRequestEvent,
    scope: crate::api::ai::agent_driver::approval::AgentRequestScope,
    review_code: String,
    feishu_message_id: Option<String>,
    allowed_open_id: Option<String>,
    allowed_chat_id: Option<String>,
}

pub struct AcpPermissionResolution {
    pub conversation_id: Option<i64>,
    pub delivered: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AcpPermissionRequestSnapshot {
    pub conversation_id: Option<i64>,
    pub event: AcpPermissionRequestEvent,
    pub review_code: String,
    pub feishu_message_id: Option<String>,
    pub allowed_open_id: Option<String>,
    pub allowed_chat_id: Option<String>,
}

#[derive(Default)]
pub struct AcpPermissionState {
    pending_requests: TokioMutex<HashMap<String, PendingAcpPermissionRequest>>,
}

impl AcpPermissionState {
    pub fn new() -> Self {
        Self { pending_requests: TokioMutex::new(HashMap::new()) }
    }

    fn build_review_code(request_id: &str) -> String {
        let compact: String = request_id
            .chars()
            .filter(|value| value.is_ascii_alphanumeric())
            .take(6)
            .collect::<String>()
            .to_ascii_uppercase();
        if compact.is_empty() {
            "ACP-UNKNOWN".to_string()
        } else {
            format!("ACP-{compact}")
        }
    }

    pub async fn store_request(
        &self,
        event: AcpPermissionRequestEvent,
        sender: oneshot::Sender<AcpPermissionDecision>,
    ) {
        let mut scope = crate::api::ai::agent_driver::approval::AgentRequestScope::application(event.conversation_id);
        scope.driver_id = event.agent_kind.clone();
        if let Err(error) = self.store_request_scoped(event, sender, scope).await {
            warn!(error = %error, "Rejected duplicate ACP permission registration");
        }
    }

    pub async fn store_request_scoped(
        &self,
        event: AcpPermissionRequestEvent,
        sender: oneshot::Sender<AcpPermissionDecision>,
        scope: crate::api::ai::agent_driver::approval::AgentRequestScope,
    ) -> Result<(), String> {
        self.store_request_guarded(event, sender, scope, None).await
    }

    pub(crate) async fn store_request_guarded(
        &self, event: AcpPermissionRequestEvent, sender: oneshot::Sender<AcpPermissionDecision>,
        scope: crate::api::ai::agent_driver::approval::AgentRequestScope,
        butler_guard: Option<crate::mcp::builtin_mcp::superadmin::approval::NativeApprovalGuard>,
    ) -> Result<(), String> {
        scope.validate_conversation(event.conversation_id)?;
        if event.agent_kind != scope.driver_id {
            return Err("Permission request driver does not match its scope".into());
        }
        let request_id = event.request_id.clone();
        let conversation_id = event.conversation_id;
        let mut pending = self.pending_requests.lock().await;
        if pending.contains_key(&request_id) {
            return Err(format!("Permission request '{request_id}' is already pending"));
        }
        pending.insert(request_id.clone(), PendingAcpPermissionRequest {
            grant: None, presented: None, sender, conversation_id, event, scope, butler_guard,
            review_code: Self::build_review_code(&request_id),
            feishu_message_id: None, allowed_open_id: None, allowed_chat_id: None,
        });
        Ok(())
    }

    pub(crate) async fn set_grant_context(&self, id: &str, ctx: crate::mcp::tool_grants::Context) {
        if let Some(request) = self.pending_requests.lock().await.get_mut(id) {
            request.grant = Some(ctx);
        }
    }

    pub(crate) async fn grant_context(&self, id: &str) -> Option<crate::mcp::tool_grants::Context> {
        self.pending_requests.lock().await.get(id)?.grant.clone()
    }

    pub(crate) async fn mark_presented(&self, id: &str, payload: JsonValue) -> bool {
        if let Some(request) = self.pending_requests.lock().await.get_mut(id) {
            request.presented = Some(payload);
            return true;
        }
        false
    }

    pub(crate) async fn presented_permissions(&self, conversation_ids: &[i64]) -> Vec<JsonValue> {
        self.pending_requests.lock().await.values()
            .filter(|request| request.conversation_id.is_some_and(|id| conversation_ids.contains(&id)))
            .filter_map(|request| request.presented.clone()).collect()
    }

    pub(crate) async fn butler_guard_for_reply(
        &self, request_id: &str,
        scope: &crate::api::ai::agent_driver::approval::AgentRequestScope,
        option_id: &str,
    ) -> Result<Option<crate::mcp::builtin_mcp::superadmin::approval::NativeApprovalGuard>, String> {
        let pending = self.pending_requests.lock().await;
        let request = pending.get(request_id).ok_or("Permission request not found or already resolved")?;
        scope.validate(&request.scope, request_id)?;
        let grants = crate::api::ai::agent_driver::approval::permission_option_requires_authorization(
            &request.event.options, option_id,
        )?;
        Ok(if grants { request.butler_guard.clone() } else { None })
    }

    pub async fn request_scope(&self, request_id: &str)
        -> Option<crate::api::ai::agent_driver::approval::AgentRequestScope>
    {
        self.pending_requests.lock().await.get(request_id).map(|request| request.scope.clone())
    }

    pub async fn resolve_request(
        &self,
        request_id: &str,
        decision: AcpPermissionDecision,
    ) -> Result<Option<AcpPermissionResolution>, String> {
        let Some(scope) = self.request_scope(request_id).await else { return Ok(None); };
        self.resolve_request_scoped(request_id, &scope, decision).await
    }

    pub async fn resolve_request_scoped(
        &self,
        request_id: &str,
        scope: &crate::api::ai::agent_driver::approval::AgentRequestScope,
        decision: AcpPermissionDecision,
    ) -> Result<Option<AcpPermissionResolution>, String> {
        let mut pending = self.pending_requests.lock().await;
        let Some(request) = pending.get(request_id) else { return Ok(None); };
        scope.validate(&request.scope, request_id)?;
        if let AcpPermissionDecision::Selected(option_id) = &decision {
            if !request.event.options.iter().any(|option| option.option_id == *option_id) {
                return Err(format!(
                    "Invalid permission option ID '{}' for request '{}': option was not advertised",
                    option_id, request_id
                ));
            }
        }
        Ok(pending.remove(request_id).map(|request| AcpPermissionResolution {
            conversation_id: request.conversation_id,
            delivered: request.sender.send(decision).is_ok(),
        }))
    }

    pub async fn remove_request(&self, request_id: &str) {
        let mut pending = self.pending_requests.lock().await;
        pending.remove(request_id);
    }

    pub async fn get_request(&self, request_id: &str) -> Option<AcpPermissionRequestSnapshot> {
        let pending = self.pending_requests.lock().await;
        pending.get(request_id).map(|request| AcpPermissionRequestSnapshot {
            conversation_id: request.conversation_id,
            event: request.event.clone(),
            review_code: request.review_code.clone(),
            feishu_message_id: request.feishu_message_id.clone(),
            allowed_open_id: request.allowed_open_id.clone(),
            allowed_chat_id: request.allowed_chat_id.clone(),
        })
    }

    pub async fn find_request_by_review_code(
        &self,
        review_code: &str,
    ) -> Option<AcpPermissionRequestSnapshot> {
        let normalized = review_code.trim().to_ascii_uppercase();
        let pending = self.pending_requests.lock().await;
        pending.values().find_map(|request| {
            if request.review_code == normalized {
                Some(AcpPermissionRequestSnapshot {
                    conversation_id: request.conversation_id,
                    event: request.event.clone(),
                    review_code: request.review_code.clone(),
                    feishu_message_id: request.feishu_message_id.clone(),
                    allowed_open_id: request.allowed_open_id.clone(),
                    allowed_chat_id: request.allowed_chat_id.clone(),
                })
            } else {
                None
            }
        })
    }

    pub async fn set_feishu_delivery(
        &self,
        request_id: &str,
        feishu_message_id: Option<String>,
        allowed_open_id: Option<String>,
        allowed_chat_id: Option<String>,
    ) {
        let mut pending = self.pending_requests.lock().await;
        if let Some(request) = pending.get_mut(request_id) {
            request.feishu_message_id = feishu_message_id;
            request.allowed_open_id = allowed_open_id;
            request.allowed_chat_id = allowed_chat_id;
        }
    }

    pub async fn list_requests_for_conversation(
        &self,
        conversation_id: i64,
    ) -> Vec<AcpPermissionRequestSnapshot> {
        let pending = self.pending_requests.lock().await;
        pending
            .values()
            .filter(|request| request.conversation_id == Some(conversation_id))
            .map(|request| AcpPermissionRequestSnapshot {
                conversation_id: request.conversation_id,
                event: request.event.clone(),
                review_code: request.review_code.clone(),
                feishu_message_id: request.feishu_message_id.clone(),
                allowed_open_id: request.allowed_open_id.clone(),
                allowed_chat_id: request.allowed_chat_id.clone(),
            })
            .collect()
    }

    pub async fn has_pending_permission_for_conversation(&self, conversation_id: i64) -> bool {
        let pending = self.pending_requests.lock().await;
        pending.values().any(|request| request.conversation_id == Some(conversation_id))
    }

    /// 已转交用户且尚未处理的权限请求所属会话。
    pub(crate) async fn presented_permission_conversation_ids(&self) -> Vec<i64> {
        let pending = self.pending_requests.lock().await;
        pending.values()
            .filter(|request| request.presented.is_some())
            .filter_map(|request| request.conversation_id)
            .collect()
    }

    pub async fn cancel_requests_for_scope(
        &self,
        scope: &crate::api::ai::agent_driver::approval::AgentRequestScope,
    ) -> Vec<(String, AcpPermissionResolution)> {
        let mut pending = self.pending_requests.lock().await;
        let ids: Vec<_> = pending.iter().filter_map(|(id, request)| {
            (request.scope == *scope).then_some(id.clone())
        }).collect();
        ids.into_iter().filter_map(|id| pending.remove(&id).map(|request| {
            (id, AcpPermissionResolution {
                conversation_id: request.conversation_id,
                delivered: request.sender.send(AcpPermissionDecision::Cancelled).is_ok(),
            })
        })).collect()
    }

    pub async fn cancel_requests_for_conversation(
        &self,
        conversation_id: i64,
    ) -> Vec<(String, AcpPermissionResolution)> {
        let mut pending = self.pending_requests.lock().await;
        let ids: Vec<_> = pending.iter().filter_map(|(id, request)| {
            (request.conversation_id == Some(conversation_id)).then_some(id.clone())
        }).collect();
        ids.into_iter().filter_map(|id| pending.remove(&id).map(|request| {
            (id, AcpPermissionResolution {
                conversation_id: request.conversation_id,
                delivered: request.sender.send(AcpPermissionDecision::Cancelled).is_ok(),
            })
        })).collect()
    }
}

async fn notify_cancelled_acp_permission_requests(
    app_handle: &tauri::AppHandle,
    resolutions: Vec<(String, AcpPermissionResolution)>,
) {
    for (request_id, resolution) in resolutions {
        if let Err(error) = emit_permission_resolved_event(
            app_handle,
            ACP_PERMISSION_RESOLVED_EVENT,
            &PermissionResolvedEvent {
                request_id: request_id.clone(),
                conversation_id: resolution.conversation_id,
            },
        ) {
            warn!(
                request_id = %request_id,
                error = %error,
                "Failed to emit ACP permission cancellation resolution event"
            );
        }
        if let Some(conversation_id) = resolution.conversation_id {
            if let Err(error) =
                crate::api::butler_api::emit_butler_task_permission_state_changed(
                    app_handle,
                    conversation_id,
                    "acp",
                    false,
                )
                .await
            {
                warn!(
                    conversation_id,
                    error = %error,
                    "failed to refresh Butler ACP permission state after cancellation"
                );
            }
        }
    }
}

/// ACP elicitation（结构化提问）的用户决策。
#[derive(Debug)]
pub enum AcpElicitationDecision {
    Accepted(std::collections::BTreeMap<String, acp::ElicitationContentValue>),
    Declined,
    Cancelled,
}

struct PendingAcpElicitationRequest {
    sender: oneshot::Sender<AcpElicitationDecision>,
    conversation_id: Option<i64>,
    scope: crate::api::ai::agent_driver::approval::AgentRequestScope,
    form: Option<AcpElicitationRequestEvent>,
}

/// ACP elicitation 挂起请求状态，生命周期与 AcpPermissionState 对齐。
#[derive(Default)]
pub struct AcpElicitationState {
    pending_requests: TokioMutex<HashMap<String, PendingAcpElicitationRequest>>,
}

#[cfg(test)]
#[path="acp_elicitation_tests.rs"]
mod elicitation_tests;

impl AcpElicitationState {
    pub async fn has_pending_request_for_conversation(&self, conversation_id: i64) -> bool {
        self.pending_requests.lock().await.values().any(|request| request.conversation_id == Some(conversation_id))
    }

    pub fn new() -> Self {
        Self { pending_requests: TokioMutex::new(HashMap::new()) }
    }

    pub async fn store_request(
        &self,
        request_id: String,
        conversation_id: Option<i64>,
        sender: oneshot::Sender<AcpElicitationDecision>,
    ) {
        let scope = crate::api::ai::agent_driver::approval::AgentRequestScope::application(conversation_id);
        if let Err(error) = self.store_request_scoped(request_id, conversation_id, sender, scope).await {
            warn!(error = %error, "Rejected duplicate ACP elicitation registration");
        }
    }

    pub async fn store_request_scoped(
        &self,
        request_id: String,
        conversation_id: Option<i64>,
        sender: oneshot::Sender<AcpElicitationDecision>,
        scope: crate::api::ai::agent_driver::approval::AgentRequestScope,
    ) -> Result<(), String> {
        scope.validate_conversation(conversation_id)?;
        let mut pending = self.pending_requests.lock().await;
        if pending.contains_key(&request_id) {
            return Err(format!("Elicitation request '{request_id}' is already pending"));
        }
        pending.insert(request_id, PendingAcpElicitationRequest { sender, conversation_id, scope, form:None });
        Ok(())
    }

    pub(crate) async fn attach_form(&self,event:AcpElicitationRequestEvent)->Result<(),String> {
        let mut pending=self.pending_requests.lock().await;
        let request=pending.get_mut(&event.request_id).ok_or_else(||format!("Elicitation request '{}' ended before form publication",event.request_id))?;
        if request.conversation_id!=event.conversation_id || request.form.is_some() {
            return Err(format!("Elicitation form identity mismatch or duplicate: {}",event.request_id));
        }
        request.form=Some(event);
        Ok(())
    }

    pub(crate) async fn list_forms(&self,conversation:i64)->Vec<AcpElicitationRequestEvent> {
        let pending=self.pending_requests.lock().await;
        let mut forms=pending.values().filter(|request|request.conversation_id==Some(conversation))
            .filter_map(|request|request.form.clone()).collect::<Vec<_>>();
        forms.sort_by(|a,b|a.request_id.cmp(&b.request_id));
        forms
    }

    pub async fn request_scope(&self, request_id: &str)
        -> Option<crate::api::ai::agent_driver::approval::AgentRequestScope>
    {
        self.pending_requests.lock().await.get(request_id).map(|request| request.scope.clone())
    }

    pub async fn resolve_request(
        &self,
        request_id: &str,
        decision: AcpElicitationDecision,
    ) -> Option<AcpPermissionResolution> {
        let scope = self.request_scope(request_id).await?;
        self.resolve_request_scoped(request_id, &scope, decision).await.ok().flatten()
    }

    pub async fn resolve_request_scoped(
        &self,
        request_id: &str,
        scope: &crate::api::ai::agent_driver::approval::AgentRequestScope,
        decision: AcpElicitationDecision,
    ) -> Result<Option<AcpPermissionResolution>, String> {
        let mut pending = self.pending_requests.lock().await;
        let Some(request) = pending.get(request_id) else { return Ok(None); };
        scope.validate(&request.scope, request_id)?;
        Ok(pending.remove(request_id).map(|request| AcpPermissionResolution {
            conversation_id: request.conversation_id,
            delivered: request.sender.send(decision).is_ok(),
        }))
    }

    pub async fn remove_request(&self, request_id: &str) {
        let mut pending = self.pending_requests.lock().await;
        pending.remove(request_id);
    }

    pub async fn cancel_requests_for_scope(
        &self,
        scope: &crate::api::ai::agent_driver::approval::AgentRequestScope,
    ) -> Vec<(String, AcpPermissionResolution)> {
        let mut pending = self.pending_requests.lock().await;
        let ids: Vec<_> = pending.iter().filter_map(|(id, request)| {
            (request.scope == *scope).then_some(id.clone())
        }).collect();
        ids.into_iter().filter_map(|id| pending.remove(&id).map(|request| {
            (id, AcpPermissionResolution {
                conversation_id: request.conversation_id,
                delivered: request.sender.send(AcpElicitationDecision::Cancelled).is_ok(),
            })
        })).collect()
    }

    pub async fn cancel_requests_for_conversation(
        &self,
        conversation_id: i64,
    ) -> Vec<(String, AcpPermissionResolution)> {
        let mut pending = self.pending_requests.lock().await;
        let ids: Vec<_> = pending.iter().filter_map(|(id, request)| {
            (request.conversation_id == Some(conversation_id)).then_some(id.clone())
        }).collect();
        ids.into_iter().filter_map(|id| pending.remove(&id).map(|request| {
            (id, AcpPermissionResolution {
                conversation_id: request.conversation_id,
                delivered: request.sender.send(AcpElicitationDecision::Cancelled).is_ok(),
            })
        })).collect()
    }
}

/// 发送给前端的 elicitation 请求事件；`schema` 为 ACP `ElicitationSchema` 的 JSON 序列化。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AcpElicitationRequestEvent {
    pub(crate) request_id: String,
    pub(crate) conversation_id: Option<i64>,
    pub(crate) agent_kind: String,
    pub(crate) message: String,
    pub(crate) schema: serde_json::Value,
}

pub(crate) async fn notify_cancelled_acp_elicitation_requests(
    app_handle: &tauri::AppHandle,
    resolutions: Vec<(String, AcpPermissionResolution)>,
) {
    for (request_id, resolution) in resolutions {
        if let Err(error) = emit_permission_resolved_event(
            app_handle,
            crate::api::operation_api::ACP_ELICITATION_RESOLVED_EVENT,
            &PermissionResolvedEvent {
                request_id: request_id.clone(),
                conversation_id: resolution.conversation_id,
            },
        ) {
            warn!(
                request_id = %request_id,
                error = %error,
                "Failed to emit ACP elicitation cancellation resolution event"
            );
        }
    }
}

/// 前端 confirm_acp_elicitation 命令的 JSON 值到 ACP elicitation 内容值的转换。
pub(crate) fn json_to_acp_elicitation_value(
    value: serde_json::Value,
) -> Result<acp::ElicitationContentValue, String> {
    match value {
        serde_json::Value::String(text) => Ok(acp::ElicitationContentValue::String(text)),
        serde_json::Value::Bool(flag) => Ok(acp::ElicitationContentValue::Boolean(flag)),
        serde_json::Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                Ok(acp::ElicitationContentValue::Integer(int))
            } else if let Some(float) = number.as_f64() {
                Ok(acp::ElicitationContentValue::Number(float))
            } else {
                Err(format!("unsupported elicitation number value: {number}"))
            }
        }
        serde_json::Value::Array(items) => {
            let mut values = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    serde_json::Value::String(text) => values.push(text),
                    other => {
                        return Err(format!(
                            "elicitation array items must be strings, got: {other}"
                        ))
                    }
                }
            }
            Ok(acp::ElicitationContentValue::StringArray(values))
        }
        other => Err(format!("unsupported elicitation value type: {other}")),
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct AcpPermissionOptionPayload {
    pub(crate) option_id: String,
    pub(crate) name: String,
    pub(crate) kind: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct AcpPermissionRequestEvent {
    pub(crate) request_id: String,
    pub(crate) conversation_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent_kind: Option<String>,
    pub(crate) tool_call_id: String,
    pub(crate) title: Option<String>,
    pub(crate) kind: Option<String>,
    pub(crate) parameters: Option<String>,
    pub(crate) options: Vec<AcpPermissionOptionPayload>,
}

const ACP_SESSION_STATE_SNAPSHOT_EVENT_TYPE: &str = "acp_session_state_snapshot";

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct AcpSessionModePayload {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct AcpSessionConfigChoicePayload {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
    pub group_name: Option<String>,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct AcpSessionConfigOptionPayload {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub current_value: String,
    pub options: Vec<AcpSessionConfigChoicePayload>,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct AcpPromptCapabilitiesPayload {
    pub image: bool,
    pub audio: bool,
    pub embedded_context: bool,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct AcpPlanEntryPayload {
    pub content: String,
    pub priority: String,
    pub status: String,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct AcpAvailableCommandPayload {
    pub name: String,
    pub description: String,
    pub input_hint: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct AcpPromptUsageSummary {
    total_tokens: i64,
    input_tokens: i64,
    output_tokens: i64,
    thought_tokens: Option<i64>,
    cached_read_tokens: Option<i64>,
    cached_write_tokens: Option<i64>,
    usage_source: &'static str,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct AcpConversationSessionState {
    pub conversation_id: i64,
    pub session_id: Option<String>,
    pub title: Option<String>,
    pub updated_at: Option<String>,
    pub load_session_supported: bool,
    pub session_resume_supported: bool,
    pub restored_session_method: Option<String>,
    pub prompt_capabilities: AcpPromptCapabilitiesPayload,
    pub current_mode_id: Option<String>,
    pub modes: Vec<AcpSessionModePayload>,
    pub config_options: Vec<AcpSessionConfigOptionPayload>,
    #[serde(default)]
    pub config_options_complete: bool,
    pub plan: Vec<AcpPlanEntryPayload>,
    pub available_commands: Vec<AcpAvailableCommandPayload>,
    pub has_active_prompt: bool,
    pub current_turn_id: Option<String>,
    pub context_tokens_used: Option<u64>,
    pub context_window_size: Option<u64>,
    pub session_cost_amount: Option<f64>,
    pub session_cost_currency: Option<String>,
}

fn acp_steer_result(outcome: &JsonValue) -> Result<(), String> {
    match outcome.as_str() {
        Some("injected" | "startedNewTurn") => Ok(()),
        _ => Err(format!("ACP steering outcome: {outcome}")),
    }
}

enum AcpSessionCommand {
    Steer { turn: String, text: String, response: oneshot::Sender<Result<(), String>> },
    Start {
        window: tauri::Window,
        response: oneshot::Sender<Result<(), String>>,
    },
    Prompt {
        message_id: i64,
        prompt: String,
        attachments: Vec<MessageAttachment>,
        window: tauri::Window,
    },
    CancelCurrentPrompt {
        response: oneshot::Sender<Result<(), String>>,
    },
    SetConfigOption {
        config_id: String,
        value: String,
        response: oneshot::Sender<Result<(), String>>,
    },
}

#[derive(Clone)]
pub struct AcpSessionHandle {
    sender: mpsc::UnboundedSender<AcpSessionCommand>,
    run_id: String,
}

impl AcpSessionHandle {
    pub(crate) fn run_id(&self) -> &str { &self.run_id }

    #[cfg(test)]
    pub(crate) fn driver_test_channel() -> (
        Self,
        mpsc::UnboundedReceiver<super::agent_driver::session::TestSessionCommand>,
    ) {
        use super::agent_driver::session::TestSessionCommand;
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let (observed, observations) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(command) = receiver.recv().await {
                let command = match command {
                    AcpSessionCommand::CancelCurrentPrompt { response } => TestSessionCommand::Cancel { response },
                    AcpSessionCommand::SetConfigOption { config_id, value, response } => {
                        TestSessionCommand::SetConfig { config_id, value, response }
                    }
                    _ => panic!("unexpected command in driver control test"),
                };
                if observed.send(command).is_err() {
                    break;
                }
            }
        });
        (Self {
            sender,
            run_id: "driver-test-run".into(),
        }, observations)
    }

    pub async fn start(&self, window: tauri::Window) -> Result<(), AppError> {
        let (tx, rx) = oneshot::channel();
        self.sender
            .send(AcpSessionCommand::Start { window, response: tx })
            .map_err(|_| AppError::UnknownError("ACP session closed".to_string()))?;
        rx.await
            .map_err(|_| AppError::UnknownError("ACP session closed".to_string()))?
            .map_err(AppError::UnknownError)
    }

    pub fn send_prompt(
        &self,
        message_id: i64,
        prompt: String,
        attachments: Vec<MessageAttachment>,
        window: tauri::Window,
    ) -> Result<(), AppError> {
        self.sender
            .send(AcpSessionCommand::Prompt { message_id, prompt, attachments, window })
            .map_err(|_| AppError::UnknownError("ACP session closed".to_string()))
    }

    pub async fn steer_text(&self, turn: String, text: String) -> Result<(), AppError> {
        let (response, receipt) = oneshot::channel();
        self.sender.send(AcpSessionCommand::Steer { turn, text, response })
            .map_err(|_| AppError::ProviderError("ACP session closed".into()))?;
        receipt.await.map_err(|_| AppError::ProviderError("ACP steering receipt lost".into()))?
            .map_err(AppError::ProviderError)
    }

    pub async fn cancel_current_prompt(&self) -> Result<(), AppError> {
        let (tx, rx) = oneshot::channel();
        self.sender
            .send(AcpSessionCommand::CancelCurrentPrompt { response: tx })
            .map_err(|_| AppError::UnknownError("ACP session closed".to_string()))?;
        rx.await
            .map_err(|_| AppError::UnknownError("ACP session closed".to_string()))?
            .map_err(AppError::UnknownError)
    }

    pub async fn set_config_option(
        &self,
        config_id: String,
        value: String,
    ) -> Result<(), AppError> {
        let (tx, rx) = oneshot::channel();
        self.sender
            .send(AcpSessionCommand::SetConfigOption {
                config_id,
                value,
                response: tx,
            })
            .map_err(|_| AppError::UnknownError("ACP session closed".to_string()))?;
        rx.await
            .map_err(|_| AppError::UnknownError("ACP session closed".to_string()))?
            .map_err(AppError::UnknownError)
    }
}

#[derive(Clone)]
pub struct AcpSessionEntry {
    pub handle: AcpSessionHandle,
    pub snapshot: AcpConversationSessionState,
    pub last_activity: Instant,
    pub config_signature: String,
    pub run_id: String,
}

impl AcpSessionEntry {
    pub fn new(handle: AcpSessionHandle, conversation_id: i64, config_signature: impl Into<String>) -> Self {
        let run_id = handle.run_id.clone();
        Self {
            handle,
            snapshot: AcpConversationSessionState { conversation_id, ..Default::default() },
            last_activity: Instant::now(),
            config_signature: config_signature.into(),
            run_id,
        }
    }

    pub(crate) fn reuse_handle(&mut self, config_signature: &str) -> Option<AcpSessionHandle> {
        if self.config_signature != config_signature {
            return None;
        }
        self.touch();
        Some(self.handle.clone())
    }

    pub fn touch(&mut self) {
        self.last_activity = Instant::now();
    }

    pub fn is_idle_for(&self, idle_timeout: Duration) -> bool {
        super::agent_session_lifecycle::should_release_idle_session(
            self.snapshot.has_active_prompt,
            self.last_activity.elapsed(),
            idle_timeout,
        )
    }
}

fn flatten_session_config_choices(
    options: &acp::SessionConfigSelectOptions,
) -> Vec<AcpSessionConfigChoicePayload> {
    match options {
        acp::SessionConfigSelectOptions::Ungrouped(items) => items
            .iter()
            .map(|option| AcpSessionConfigChoicePayload {
                value: option.value.to_string(),
                name: option.name.clone(),
                description: option.description.clone(),
                group_name: None,
            })
            .collect(),
        acp::SessionConfigSelectOptions::Grouped(groups) => groups
            .iter()
            .flat_map(|group| {
                group.options.iter().map(|option| AcpSessionConfigChoicePayload {
                    value: option.value.to_string(),
                    name: option.name.clone(),
                    description: option.description.clone(),
                    group_name: Some(group.name.clone()),
                })
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn session_config_category_to_string(
    category: &acp::SessionConfigOptionCategory,
) -> String {
    match category {
        acp::SessionConfigOptionCategory::Mode => "mode".to_string(),
        acp::SessionConfigOptionCategory::Model => "model".to_string(),
        acp::SessionConfigOptionCategory::ThoughtLevel => "thought_level".to_string(),
        acp::SessionConfigOptionCategory::Other(value) => value.clone(),
        _ => "other".to_string(),
    }
}

fn session_config_option_payload(
    config_option: &acp::SessionConfigOption,
) -> Option<AcpSessionConfigOptionPayload> {
    match &config_option.kind {
        acp::SessionConfigKind::Select(select) => Some(AcpSessionConfigOptionPayload {
            id: config_option.id.to_string(),
            name: config_option.name.clone(),
            description: config_option.description.clone(),
            category: config_option.category.as_ref().map(session_config_category_to_string),
            current_value: select.current_value.to_string(),
            options: flatten_session_config_choices(&select.options),
        }),
        _ => None,
    }
}

fn acp_config_signature(config: &AcpConfig) -> String {
    let mut env_entries = config
        .env_vars
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>();
    env_entries.sort();

    format!(
        "instance_id={:?}\ndirectory_scope={}\ncli={}\ncwd={}\nmodel={}\nthought_level={}\nselected_mcp={}\nbutler={:?}\nargs={}\nenv={}",
        config.instance_id,
        config.directory_scope,
        config.cli_command,
        config.working_directory.display(),
        config.model.as_deref().unwrap_or_default(),
        config.thought_level.as_deref().unwrap_or_default(),
        config.selected_mcp_tools_payload,
        config.butler_instructions,
        config.additional_args.join("\u{1f}"),
        env_entries.join("\u{1f}")
    )
}

pub fn refresh_acp_config_signature(config: &mut AcpConfig) {
    config.session_signature = acp_config_signature(config);
}

fn apply_config_options_to_snapshot(
    snapshot: &mut AcpConversationSessionState,
    config_options: Option<&[acp::SessionConfigOption]>,
) {
    snapshot.config_options = config_options
        .unwrap_or(&[])
        .iter()
        .filter_map(session_config_option_payload)
        .collect();
    // Unknown future config kinds are omitted from the UI projection, so that
    // projection cannot claim an exhaustive list of supported IDs.
    snapshot.config_options_complete = config_options
        .is_some_and(|options| options.len() == snapshot.config_options.len());
}

pub async fn probe_acp_session_config_options(
    config: &AcpConfig,
) -> Result<Vec<AcpSessionConfigOptionPayload>, String> {
    Ok(short_session(config, None).await?.0)
}

pub(super) async fn light_text(config: &AcpConfig, model: Option<&str>, prompt: &str) -> Result<super::light_model::Reply, String> {
    Ok(short_session(config, Some((model, prompt))).await?.1)
}

async fn short_session(config: &AcpConfig, turn: Option<(Option<&str>, &str)>)
    -> Result<(Vec<AcpSessionConfigOptionPayload>, super::light_model::Reply), String> {
    if !config.working_directory.exists() {
        return Err(format!(
            "ACP 模型发现失败：工作目录不存在 ({})",
            config.working_directory.display()
        ));
    }
    if !config.working_directory.is_dir() {
        return Err(format!(
            "ACP 模型发现失败：工作目录不是目录 ({})",
            config.working_directory.display()
        ));
    }

    let resolved_cli_command = resolve_acp_cli_path(&config.cli_command, &config.env_vars).await?;
    let launch_plan = build_acp_launch_plan(
        &config.cli_command,
        &resolved_cli_command,
        &config.additional_args,
        &config.env_vars,
    );
    let mut command = Command::from(launch_plan.command(&config.env_vars));
    command
        .current_dir(&config.working_directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = command.spawn().map_err(|error| {
        format!(
            "ACP 模型发现无法启动进程 '{}' (resolved: {}, cwd: {}): {error}",
            config.cli_command,
            resolved_cli_command.display(),
            config.working_directory.display()
        )
    })?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "ACP 模型发现无法打开进程 stdin".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "ACP 模型发现无法打开进程 stdout".to_string())?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| "ACP 模型发现无法打开进程 stderr".to_string())?;
    let stderr_task = tokio::spawn(async move {
        let mut output = Vec::new();
        let _ = stderr.read_to_end(&mut output).await;
        String::from_utf8_lossy(&output).trim().to_string()
    });

    let response_text = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let received = response_text.clone();
    let connect_result = agent_client_protocol::Client
        .builder()
        .name("AIPP")
        .on_receive_notification(async move |notification: acp::SessionNotification, _cx| {
            if let acp::SessionUpdate::AgentMessageChunk(chunk) = notification.update {
                if let acp::ContentBlock::Text(text) = chunk.content {
                    received.lock().unwrap().push_str(&text.text);
                }
            }
            Ok(())
        }, agent_client_protocol::on_receive_notification!())
        .connect_with(
            agent_client_protocol::ByteStreams::new(stdin.compat_write(), stdout.compat()),
            async move |cx| {
                let to_acp_error = |message: String| {
                    agent_client_protocol::Error::internal_error()
                        .data(serde_json::Value::String(message))
                };
                let init_response = tokio::time::timeout(
                    Duration::from_secs(15),
                    cx.send_request(
                        acp::InitializeRequest::new(ProtocolVersion::V1)
                            .client_info(acp::Implementation::new("AIPP", "0.4.3")),
                    )
                    .block_task(),
                )
                .await
                .map_err(|_| to_acp_error("initialize timed out after 15 seconds".to_string()))?
                .map_err(|error| to_acp_error(format!("initialize failed: {error:?}")))?;

                let mut session_response = tokio::time::timeout(
                    Duration::from_secs(20),
                    cx.send_request(acp::NewSessionRequest::new(config.working_directory.clone()))
                        .block_task(),
                )
                .await
                .map_err(|_| to_acp_error("session/new timed out after 20 seconds".to_string()))?
                .map_err(|error| to_acp_error(format!("session/new failed: {error:?}")))?;
                let session_id = session_response.session_id.to_string();
                let options = session_response
                    .config_options
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .filter_map(session_config_option_payload)
                    .collect::<Vec<_>>();

                let mut usage = genai::chat::Usage::default();
                if let Some((model, prompt)) = turn {
                    apply_initial_session_config_override(&cx, &session_id, &mut session_response.config_options, "model", model)
                        .await.map_err(to_acp_error)?;
                    let blocks = vec![acp::ContentBlock::Text(acp::TextContent::new(prompt.to_owned()))];
                    let reply = cx.send_request(acp::PromptRequest::new(session_id.clone(), blocks)).block_task().await?;
                    if reply.usage.is_some() {
                        let u = summarize_acp_prompt_usage(&reply, &[], "", "");
                        usage = super::light_model::reported_usage(u.input_tokens, u.output_tokens, u.cached_read_tokens, u.cached_write_tokens, u.thought_tokens);
                    }
                    if reply.stop_reason != acp::StopReason::EndTurn {
                        return Err(to_acp_error(format!("ACP prompt 提前结束：{:?}", reply.stop_reason)));
                    }
                }
                if init_response
                    .agent_capabilities
                    .session_capabilities
                    .delete
                    .is_some()
                {
                    if let Err(error) = tokio::time::timeout(
                        Duration::from_secs(10),
                        cx.send_request(acp::DeleteSessionRequest::new(session_id.clone()))
                            .block_task(),
                    )
                    .await
                    {
                        warn!(session_id, error = ?error, "ACP model probe session/delete timed out");
                    }
                } else if init_response
                    .agent_capabilities
                    .session_capabilities
                    .close
                    .is_some()
                {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(5),
                        cx.send_request(acp::CloseSessionRequest::new(session_id)).block_task(),
                    )
                    .await;
                }

                Ok((options, usage))
            },
        )
        .await;

    let _ = child.kill().await;
    let _ = child.wait().await;
    let stderr = stderr_task.await.unwrap_or_default();

    let (options, usage) = connect_result.map_err(|error| {
        let stderr_detail = if stderr.is_empty() {
            "Agent stderr 未提供额外诊断".to_string()
        } else {
            format!("Agent stderr: {stderr}")
        };
        format!(
            "ACP 模型发现失败 (command: {}, cwd: {}): {error:?}; {stderr_detail}",
            config.cli_command,
            config.working_directory.display()
        )
    })?;
    let text = std::mem::take(&mut *response_text.lock().unwrap());
    Ok((options, super::light_model::Reply { text, usage, stop_reason: Some(genai::chat::StopReason::Completed("end_turn".into())) }))
}

async fn apply_initial_session_config_override(
    cx: &agent_client_protocol::ConnectionTo<agent_client_protocol::Agent>,
    session_id: &str,
    config_options: &mut Option<Vec<acp::SessionConfigOption>>,
    category: &str,
    requested_value: Option<&str>,
) -> Result<(), String> {
    let Some(requested_value) = requested_value
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(());
    };
    let option = config_options
        .as_deref()
        .unwrap_or_default()
        .iter()
        .find(|option| {
            option
                .category
                .as_ref()
                .is_some_and(|value| session_config_category_to_string(value) == category)
        })
        .and_then(session_config_option_payload)
        .ok_or_else(|| {
            format!(
                "ACP Agent 未在会话 configOptions 中提供 {category} 配置，无法应用请求值 '{requested_value}'"
            )
        })?;
    if option.current_value == requested_value {
        return Ok(());
    }
    if !option.options.iter().any(|choice| choice.value == requested_value) {
        let available = option
            .options
            .iter()
            .map(|choice| choice.value.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "ACP Agent 不支持 {category} 配置值 '{requested_value}'；可用值：{available}"
        ));
    }

    let response = cx
        .send_request(acp::SetSessionConfigOptionRequest::new(
            session_id.to_string(),
            option.id,
            requested_value,
        ))
        .block_task()
        .await
        .map_err(|error| {
            format!(
                "ACP session/set_config_option 应用 {category}='{requested_value}' 失败：{error:?}"
            )
        })?;
    *config_options = Some(response.config_options);
    Ok(())
}

fn prompt_capabilities_payload(
    capabilities: &acp::PromptCapabilities,
) -> AcpPromptCapabilitiesPayload {
    AcpPromptCapabilitiesPayload {
        image: capabilities.image,
        audio: capabilities.audio,
        embedded_context: capabilities.embedded_context,
    }
}

fn plan_entry_priority_to_string(priority: &acp::PlanEntryPriority) -> String {
    match priority {
        acp::PlanEntryPriority::High => "high".to_string(),
        acp::PlanEntryPriority::Medium => "medium".to_string(),
        acp::PlanEntryPriority::Low => "low".to_string(),
        _ => "medium".to_string(),
    }
}

fn plan_entry_status_to_string(status: &acp::PlanEntryStatus) -> String {
    match status {
        acp::PlanEntryStatus::Pending => "pending".to_string(),
        acp::PlanEntryStatus::InProgress => "in_progress".to_string(),
        acp::PlanEntryStatus::Completed => "completed".to_string(),
        _ => "pending".to_string(),
    }
}

fn plan_payload(plan: &acp::Plan) -> Vec<AcpPlanEntryPayload> {
    plan.entries
        .iter()
        .map(|entry| AcpPlanEntryPayload {
            content: entry.content.clone(),
            priority: plan_entry_priority_to_string(&entry.priority),
            status: plan_entry_status_to_string(&entry.status),
        })
        .collect()
}

fn available_command_input_hint(input: Option<&acp::AvailableCommandInput>) -> Option<String> {
    match input {
        Some(acp::AvailableCommandInput::Unstructured(unstructured)) => {
            Some(unstructured.hint.clone())
        }
        _ => None,
    }
}

fn available_commands_payload(
    commands: &[acp::AvailableCommand],
) -> Vec<AcpAvailableCommandPayload> {
    commands
        .iter()
        .map(|command| AcpAvailableCommandPayload {
            name: command.name.clone(),
            description: command.description.clone(),
            input_hint: available_command_input_hint(command.input.as_ref()),
        })
        .collect()
}

fn emit_acp_session_state_snapshot_for_identity(
    app_handle: &tauri::AppHandle,
    identity: AgentEventIdentity,
    state: Option<AcpConversationSessionState>,
) {
    let conversation_id = identity.conversation_id;
    let data = match super::agent_driver::capabilities::snapshot_event_payload(
        "acp", super::agent_driver::capabilities::AgentCapabilityDeclaration::acp(), state.as_ref(),
    ) {
        Ok(data) => data,
        Err(error) => {
            tracing::error!(conversation_id, error = %error, "ACP capability snapshot emission failed");
            return;
        }
    };
    let _ = emit_to_chat_windows(
        app_handle,
        identity,
        ConversationEvent {
            r#type: ACP_SESSION_STATE_SNAPSHOT_EVENT_TYPE.to_string(),
            data,
        },
    );
}

static AGENT_IDLE_REAPER_STARTED: OnceLock<()> = OnceLock::new();
const AGENT_IDLE_SESSION_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const AGENT_IDLE_REAPER_INTERVAL: Duration = Duration::from_secs(60);

pub fn spawn_agent_idle_reaper_once(app_handle: tauri::AppHandle) {
    if AGENT_IDLE_REAPER_STARTED.set(()).is_err() {
        return;
    }

    tokio::spawn(async move {
        let mut interval = tokio::time::interval(AGENT_IDLE_REAPER_INTERVAL);
        loop {
            interval.tick().await;

            {
                let state = app_handle.state::<crate::AcpSessionState>();
                let mut sessions = state.sessions.lock().await;
                let expired = sessions.iter().filter_map(|(id, entry)|
                    entry.is_idle_for(AGENT_IDLE_SESSION_TIMEOUT).then_some((*id, entry.run_id.clone())))
                    .collect::<Vec<_>>();
                for (conversation_id, run_id) in expired {
                    sessions.remove(&conversation_id);
                    let identity = AgentEventIdentity::new("acp", conversation_id).with_run(run_id);
                    let _ = emit_to_chat_windows(&app_handle, identity, ConversationEvent {
                        r#type: ACP_SESSION_STATE_SNAPSHOT_EVENT_TYPE.into(), data: serde_json::json!({"state": null}),
                    });
                    info!(conversation_id, idle_minutes = 15, "ACP idle session released");
                }
            }
            {
                let state = app_handle.state::<crate::CodexSessionState>();
                let mut sessions = state.sessions.lock().await;
                let expired = sessions.iter().filter_map(|(id, entry)|
                    entry.is_idle_for(AGENT_IDLE_SESSION_TIMEOUT).then_some((*id, entry.run_id.clone(), entry.handle.clone())))
                    .collect::<Vec<_>>();
                for (conversation_id, run_id, handle) in expired {
                    handle.shutdown("15 分钟无活跃请求，释放本地 Codex app-server 进程".to_string());
                    sessions.remove(&conversation_id);
                    let identity = AgentEventIdentity::new(crate::api::ai::codex_app_server::CODEX_APP_SERVER_API_TYPE, conversation_id).with_run(run_id);
                    let _ = emit_to_chat_windows(&app_handle, identity, ConversationEvent {
                        r#type: ACP_SESSION_STATE_SNAPSHOT_EVENT_TYPE.into(), data: serde_json::json!({"state": null}),
                    });
                    info!(conversation_id, idle_minutes = 15, "Codex idle session released");
                }
            }
            {
                let state = app_handle.state::<crate::ClaudeSessionState>();
                let mut sessions = state.sessions.lock().await;
                let expired = sessions.iter().filter_map(|(id, entry)|
                    entry.is_idle_for(AGENT_IDLE_SESSION_TIMEOUT).then_some((*id, entry.run_id.clone())))
                    .collect::<Vec<_>>();
                for (conversation_id, run_id) in expired {
                    sessions.remove(&conversation_id);
                    let identity = AgentEventIdentity::new(crate::api::ai::claude_sdk::CLAUDE_SDK_API_TYPE, conversation_id).with_run(run_id);
                    let _ = emit_to_chat_windows(&app_handle, identity, ConversationEvent {
                        r#type: ACP_SESSION_STATE_SNAPSHOT_EVENT_TYPE.into(), data: serde_json::json!({"state": null}),
                    });
                    info!(conversation_id, idle_minutes = 15, "Claude Code idle session released");
                }
            }
        }
    });
}

pub async fn resolve_acp_cli_path(cli_command: &str, env_vars: &HashMap<String, String>) -> Result<PathBuf, String> {
    super::official_cli::for_session(cli_command, cli_command, env_vars).await.map(|program| program.path)
}

fn has_proxy_env_vars(env_vars: &HashMap<String, String>) -> bool {
    env_vars.keys().any(|key| {
        matches!(key.to_ascii_lowercase().as_str(), "http_proxy" | "https_proxy" | "all_proxy")
    })
}

fn is_node_shebang_script(path: &Path) -> bool {
    use std::io::{BufRead, BufReader, Read};
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    let mut first_line = String::new();
    BufReader::new(file.take(4096)).read_line(&mut first_line).is_ok()
        && first_line.starts_with("#!")
        && (first_line.contains("env node") || first_line.contains("/node"))
}

fn test_node_executable(path: &Path) -> bool {
    path.exists()
        && background_command(path)
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success())
}

fn find_latest_node_in_dir(base_dir: &Path, nested_suffix: &Path) -> Option<PathBuf> {
    let Ok(entries) = fs::read_dir(base_dir) else {
        return None;
    };

    let mut version_dirs = entries
        .filter_map(|entry| entry.ok().map(|item| item.path()))
        .filter(|path| path.is_dir())
        .collect::<Vec<_>>();
    version_dirs.sort_by(|left, right| right.file_name().cmp(&left.file_name()));

    version_dirs.into_iter().find_map(|path| {
        let node_path = path.join(nested_suffix);
        test_node_executable(&node_path).then_some(node_path)
    })
}

fn resolve_node_runtime_path(environment: &HashMap<String, String>) -> Option<PathBuf> {
    let path = super::official_cli::env_value(environment, "PATH").unwrap_or_default();
    let directories: Vec<_> = std::env::split_paths(&path).filter(|dir| dir.is_absolute()).collect();
    if let Ok(node_path) = super::official_cli::find_in_dirs(if cfg!(windows) { "node.exe" } else { "node" }, &directories) {
        return Some(node_path);
    }

    let mut shell_candidates = Vec::new();
    if let Ok(shell) = std::env::var("SHELL") {
        shell_candidates.push(shell);
    }
    shell_candidates.push("/bin/zsh".to_string());
    shell_candidates.push("/bin/bash".to_string());

    for shell in shell_candidates {
        let shell_path = PathBuf::from(&shell);
        if !shell_path.exists() {
            continue;
        }

        let Ok(output) = background_command(&shell_path)
            .args(["-lc", "command -v node"])
            .output()
        else {
            continue;
        };
        if !output.status.success() {
            continue;
        }

        let resolved = String::from_utf8_lossy(&output.stdout)
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if resolved.is_empty() {
            continue;
        }

        let node_path = PathBuf::from(resolved);
        if test_node_executable(&node_path) {
            return Some(node_path);
        }
    }

    if let Some(home_dir) = dirs::home_dir() {
        if let Some(node_path) = find_latest_node_in_dir(
            &home_dir.join(".nvm").join("versions").join("node"),
            Path::new("bin").join("node").as_path(),
        ) {
            return Some(node_path);
        }

        if let Some(node_path) = find_latest_node_in_dir(
            &home_dir.join(".fnm").join("node-versions"),
            Path::new("installation").join("bin").join("node").as_path(),
        ) {
            return Some(node_path);
        }

        let volta_node = home_dir.join(".volta").join("bin").join("node");
        if test_node_executable(&volta_node) {
            return Some(volta_node);
        }
    }

    [
        PathBuf::from("/opt/homebrew/bin/node"),
        PathBuf::from("/usr/local/bin/node"),
        PathBuf::from("/usr/bin/node"),
    ]
    .into_iter()
    .find(|path| test_node_executable(path))
}

fn node_supports_use_env_proxy(node_path: &Path, environment: &HashMap<String, String>) -> bool {
    let Ok(output) = background_command(node_path).envs(environment).arg("--help").output() else {
        return false;
    };
    output.status.success() && String::from_utf8_lossy(&output.stdout).contains("--use-env-proxy")
}

/// 各 ACP CLI 预设的默认启动参数，会排在用户 additional_args 之前
fn acp_cli_preset_default_args(cli_command: &str) -> Vec<String> {
    match cli_command {
        // Kimi Code CLI 通过 `kimi acp` 子命令提供 ACP 服务
        "kimi" => vec!["acp".to_string()],
        _ => Vec::new(),
    }
}

pub fn build_acp_launch_plan(
    cli_command: &str,
    resolved_cli_command: &Path,
    additional_args: &[String],
    env_vars: &HashMap<String, String>,
) -> AcpLaunchPlan {
    let mut effective_args = acp_cli_preset_default_args(cli_command);
    effective_args.extend(additional_args.iter().cloned());

    let mut plan = AcpLaunchPlan {
        program: resolved_cli_command.to_path_buf(),
        args: effective_args.clone(),
        extra_env: HashMap::new(),
        proxy_strategy: "standard-env".to_string(),
    };

    // node-shebang 脚本（npm/bun 全局 bin，如 claude-code-acp、dsh-acp-server）
    // 在 Windows 上无法直接 spawn，统一改为显式 node 运行时启动
    if !is_node_shebang_script(resolved_cli_command) {
        if has_proxy_env_vars(env_vars) {
            plan.proxy_strategy = "standard-env-non-node-script".to_string();
        }
        return plan;
    }

    let Some(node_path) = resolve_node_runtime_path(env_vars) else {
        plan.proxy_strategy = "standard-env-node-not-found".to_string();
        return plan;
    };

    plan.program = node_path.clone();
    plan.args = vec![resolved_cli_command.display().to_string()];
    plan.args.extend(effective_args.iter().cloned());

    if has_proxy_env_vars(env_vars) {
        plan.extra_env.insert("NODE_USE_ENV_PROXY".to_string(), "1".to_string());
        if node_supports_use_env_proxy(&node_path, env_vars) {
            plan.args.insert(0, "--use-env-proxy".to_string());
            plan.proxy_strategy = "node-use-env-proxy-flag".to_string();
        } else {
            plan.proxy_strategy = "node-use-env-proxy-env".to_string();
        }
    } else {
        plan.proxy_strategy = "node-explicit-runtime".to_string();
    }

    plan
}

pub(crate) fn build_acp_command(cli_command: &str, path: &Path, args: &[String], environment: &HashMap<String, String>) -> std::process::Command {
    build_acp_launch_plan(cli_command, path, args, environment).command(environment)
}

/// Extract text content from a ContentBlock
fn extract_content_text(content: &acp::ContentBlock) -> String {
    match content {
        acp::ContentBlock::Text(text_content) => text_content.text.clone(),
        acp::ContentBlock::Image(_) => "[Image]".to_string(),
        acp::ContentBlock::Audio(_) => "[Audio]".to_string(),
        acp::ContentBlock::ResourceLink(resource_link) => resource_link.uri.clone(),
        acp::ContentBlock::Resource(resource) => {
            // Extract URI from the nested resource enum
            match &resource.resource {
                acp::EmbeddedResourceResource::TextResourceContents(text) => text.uri.clone(),
                acp::EmbeddedResourceResource::BlobResourceContents(blob) => blob.uri.clone(),
                _ => "[Resource]".to_string(),
            }
        }
        _ => "[Unknown content]".to_string(),
    }
}

fn append_buffered_content(buffer: &mut String, content: &acp::ContentBlock) -> String {
    buffer.push_str(&extract_content_text(content));
    buffer.clone()
}

fn build_prompt_to_send(prompt: String, history_prefix: Option<String>) -> String {
    if let Some(prefix) = history_prefix.filter(|value| !value.trim().is_empty()) {
        format!("{}\n\n当前用户请求:\n{}", prefix, prompt)
    } else {
        prompt
    }
}

fn estimate_tokens_for_content_block(content: &acp::ContentBlock) -> usize {
    match content {
        acp::ContentBlock::Text(text_content) => estimate_by_content(&text_content.text),
        acp::ContentBlock::Resource(resource) => match &resource.resource {
            acp::EmbeddedResourceResource::TextResourceContents(text) => {
                estimate_by_content(&text.text)
            }
            acp::EmbeddedResourceResource::BlobResourceContents(_) => 0,
            _ => 0,
        },
        _ => 0,
    }
}

fn merge_acp_usage_metadata(
    existing_metadata_json: Option<&str>,
    usage_summary: &AcpPromptUsageSummary,
) -> Result<String, AppError> {
    let mut map = match existing_metadata_json {
        Some(raw) if !raw.trim().is_empty() => match serde_json::from_str::<JsonValue>(raw) {
            Ok(JsonValue::Object(map)) => map,
            Ok(_) => JsonMap::new(),
            Err(error) => {
                warn!("ACP: Failed to parse existing metadata_json, replacing it: {}", error);
                JsonMap::new()
            }
        },
        _ => JsonMap::new(),
    };

    map.insert(
        "usage_source".to_string(),
        JsonValue::String(usage_summary.usage_source.to_string()),
    );
    if let Some(thought_tokens) = usage_summary.thought_tokens {
        map.insert(
            "thought_tokens".to_string(),
            JsonValue::Number(thought_tokens.into()),
        );
    } else {
        map.remove("thought_tokens");
    }
    if let Some(cached_read_tokens) = usage_summary.cached_read_tokens {
        map.insert(
            "cached_input_tokens".to_string(),
            JsonValue::Number(cached_read_tokens.into()),
        );
        map.insert(
            "cached_read_tokens".to_string(),
            JsonValue::Number(cached_read_tokens.into()),
        );
    } else {
        map.remove("cached_input_tokens");
        map.remove("cached_read_tokens");
    }
    if let Some(cached_write_tokens) = usage_summary.cached_write_tokens {
        map.insert(
            "cached_write_tokens".to_string(),
            JsonValue::Number(cached_write_tokens.into()),
        );
    } else {
        map.remove("cached_write_tokens");
    }

    serde_json::to_string(&JsonValue::Object(map))
        .map_err(|error| AppError::UnknownError(format!("Failed to serialize ACP usage metadata: {error}")))
}

fn attachment_display_name(attachment: &MessageAttachment) -> String {
    attachment
        .attachment_url
        .as_deref()
        .map(|value| {
            Path::new(value)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(value)
                .to_string()
        })
        .unwrap_or_else(|| "attachment".to_string())
}

fn attachment_uri(attachment: &MessageAttachment) -> String {
    if let Some(url) = attachment.attachment_url.as_deref() {
        if url.starts_with("data:") {
            return format!("aipp://attachment/{}", attachment.id);
        }
        if url.starts_with("file://") || url.starts_with("http://") || url.starts_with("https://")
        {
            return url.to_string();
        }
        return format!("file://{}", url);
    }
    format!("aipp://attachment/{}", attachment.id)
}

fn acp_image_block_from_attachment(
    attachment: &MessageAttachment,
) -> Result<acp::ContentBlock, AppError> {
    if attachment.attachment_url.as_deref().is_some_and(|p| std::path::Path::new(p).is_absolute()) {
        let image = crate::utils::prompt_image::from_attachment(attachment)?;
        return Ok(acp::ContentBlock::Image(acp::ImageContent::new(image.base64, image.mime).uri(Some(attachment_uri(attachment)))));
    }
    if let Some(content) = attachment.attachment_content.as_deref() {
        if let Some((mime, b64)) = parse_data_url(content) {
            return Ok(acp::ContentBlock::Image(
                acp::ImageContent::new(b64, mime).uri(Some(attachment_uri(attachment))),
            ));
        }
    }

    let Some(url) = attachment.attachment_url.as_deref() else {
        return Err(AppError::UnknownError(format!(
            "图片附件 {} 缺少内容，无法发送给 ACP Agent",
            attachment_display_name(attachment)
        )));
    };

    if let Some((mime, b64)) = parse_data_url(url) {
        return Ok(acp::ContentBlock::Image(
            acp::ImageContent::new(b64, mime).uri(Some(attachment_uri(attachment))),
        ));
    }

    let path = url.strip_prefix("file://").unwrap_or(url);
    let bytes = fs::read(path).map_err(|error| {
        AppError::UnknownError(format!(
            "读取图片附件失败 ({}): {}",
            attachment_display_name(attachment),
            error
        ))
    })?;
    let mime = infer_media_type_from_url(url);
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(acp::ContentBlock::Image(
        acp::ImageContent::new(b64, mime).uri(Some(attachment_uri(attachment))),
    ))
}

fn text_resource_block_from_attachment(
    attachment: &MessageAttachment,
    content: &str,
) -> acp::ContentBlock {
    let mime = match attachment.attachment_type {
        AttachmentType::Text => "text/plain",
        AttachmentType::PDF => "application/pdf",
        AttachmentType::Word => {
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        }
        AttachmentType::PowerPoint => {
            "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        }
        AttachmentType::Excel => {
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        }
        _ => "text/plain",
    };

    acp::ContentBlock::Resource(acp::EmbeddedResource::new(
        acp::EmbeddedResourceResource::TextResourceContents(
            acp::TextResourceContents::new(content.to_string(), attachment_uri(attachment))
                .mime_type(Some(mime.to_string())),
        ),
    ))
}

fn text_attachment_fallback_block(
    attachment: &MessageAttachment,
    content: &str,
) -> acp::ContentBlock {
    acp::ContentBlock::Text(acp::TextContent::new(format!(
        "\n\n[{}: {}]\n{}",
        match attachment.attachment_type {
            AttachmentType::PDF => "PDF文档",
            AttachmentType::Word => "Word文档",
            AttachmentType::PowerPoint => "PowerPoint文档",
            AttachmentType::Excel => "Excel文档",
            _ => "文档",
        },
        attachment_display_name(attachment),
        content
    )))
}

fn build_acp_prompt_blocks(
    prompt: String,
    attachments: &[MessageAttachment],
    prompt_capabilities: &acp::PromptCapabilities,
    history_prefix: Option<String>,
    instructions: Option<String>,
) -> Result<Vec<acp::ContentBlock>, AppError> {
    let prompt_to_send = build_prompt_to_send(prompt, history_prefix);
    let mut blocks = Vec::new();
    if !prompt_to_send.trim().is_empty() {
        blocks.push(acp::ContentBlock::Text(acp::TextContent::new(prompt_to_send)));
    }

    for attachment in attachments {
        match attachment.attachment_type {
            AttachmentType::Image => {
                if !prompt_capabilities.image {
                    if attachment.attachment_url.as_deref().is_some_and(|p| std::path::Path::new(p).is_file() && std::path::Path::new(p).is_absolute()) { continue; }
                    return Err(AppError::UnknownError(format!(
                        "该 ACP Agent 不支持图片输入，无法发送附件：{}",
                        attachment_display_name(attachment)
                    )));
                }
                blocks.push(acp_image_block_from_attachment(attachment)?);
            }
            AttachmentType::Text
            | AttachmentType::PDF
            | AttachmentType::Word
            | AttachmentType::PowerPoint
            | AttachmentType::Excel => {
                if let Some(path) = attachment.attachment_url.as_deref().map(std::path::Path::new).filter(|p| p.is_absolute()) {
                    if attachment.attachment_type == AttachmentType::PDF && prompt_capabilities.embedded_context {
                        let uri = tauri::Url::from_file_path(path).map_err(|_| AppError::ProviderError(format!("PDF 附件路径无效：{}", path.display())))?;
                        blocks.push(acp::ContentBlock::ResourceLink(acp::ResourceLink::new(attachment_display_name(attachment), uri.to_string()).mime_type("application/pdf".to_owned())));
                    }
                    continue;
                }
                if let Some(content) = attachment.attachment_content.as_deref() {
                    if prompt_capabilities.embedded_context {
                        blocks.push(text_resource_block_from_attachment(attachment, content));
                    } else {
                        blocks.push(text_attachment_fallback_block(attachment, content));
                    }
                }
            }
            AttachmentType::File | AttachmentType::Skill | AttachmentType::DeepSeekReplay => {}
        }
    }

    if let Some(text) = instructions {
        blocks.push(acp::ContentBlock::Text(acp::TextContent::new(text)));
    }
    Ok(blocks)
}

/// ACP 只规定 `usage` 是本轮用量，输入是否含缓存、思考是否计入输出由各 agent 自行决定
/// （例如 Claude 系 agent 的输入不含缓存读写）。按 `total` 恰好等于哪种组合来识别，
/// 统一成全应用口径：输入含缓存读写、输出含思考、总量 = 输入 + 输出。返回 (输入, 输出, 总量)。
pub(crate) fn normalize_acp_usage(
    total: i64,
    input: i64,
    output: i64,
    thought: i64,
    cache_read: i64,
    cache_write: i64,
) -> (i64, i64, i64) {
    let cache = cache_read + cache_write;
    let composes = |cache_separate: bool, thought_separate: bool| {
        total
            == input
                + output
                + if cache_separate { cache } else { 0 }
                + if thought_separate { thought } else { 0 }
    };
    let exact: Vec<(bool, bool)> = [(false, false), (false, true), (true, false), (true, true)]
        .into_iter()
        .filter(|&(cache_separate, thought_separate)| composes(cache_separate, thought_separate))
        .collect();
    // 命中缓存比输入还多，说明输入肯定不含缓存；多种组合都对得上时优先这个信号。
    let cache_must_be_separate = cache_read > input;
    let (cache_separate, thought_separate) = exact
        .iter()
        .copied()
        .find(|&(cache_separate, _)| cache_separate == cache_must_be_separate)
        .or_else(|| exact.first().copied())
        .unwrap_or((cache_must_be_separate, false));
    let input = if cache_separate { input + cache } else { input };
    let output = if thought_separate { output + thought } else { output };
    (input, output, input + output)
}

fn summarize_acp_prompt_usage(
    prompt_response: &acp::PromptResponse,
    prompt_blocks: &[acp::ContentBlock],
    final_content: &str,
    reasoning_content: &str,
) -> AcpPromptUsageSummary {
    if let Some(usage) = prompt_response.usage.as_ref() {
        let (input_tokens, output_tokens, total_tokens) = normalize_acp_usage(
            usage.total_tokens as i64,
            usage.input_tokens as i64,
            usage.output_tokens as i64,
            usage.thought_tokens.unwrap_or(0) as i64,
            usage.cached_read_tokens.unwrap_or(0) as i64,
            usage.cached_write_tokens.unwrap_or(0) as i64,
        );
        return AcpPromptUsageSummary {
            total_tokens,
            input_tokens,
            output_tokens,
            thought_tokens: usage.thought_tokens.map(|value| value as i64),
            cached_read_tokens: usage.cached_read_tokens.map(|value| value as i64),
            cached_write_tokens: usage.cached_write_tokens.map(|value| value as i64),
            usage_source: "reported",
        };
    }

    let input_tokens = prompt_blocks
        .iter()
        .map(estimate_tokens_for_content_block)
        .sum::<usize>() as i64;
    let thought_tokens = (!reasoning_content.trim().is_empty())
        .then(|| estimate_by_content(reasoning_content) as i64);
    // 与其他通道一致：思考计入输出，总量 = 输入 + 输出。
    let output_tokens = estimate_by_content(final_content) as i64 + thought_tokens.unwrap_or(0);
    let total_tokens = input_tokens + output_tokens;

    AcpPromptUsageSummary {
        total_tokens,
        input_tokens,
        output_tokens,
        thought_tokens,
        cached_read_tokens: None,
        cached_write_tokens: None,
        usage_source: "estimated",
    }
}

/// Convert ACP ToolCallStatus to string for frontend
fn tool_status_to_string(status: acp::ToolCallStatus) -> String {
    match status {
        acp::ToolCallStatus::Pending => "pending".to_string(),
        acp::ToolCallStatus::InProgress => "executing".to_string(),
        acp::ToolCallStatus::Completed => "success".to_string(),
        acp::ToolCallStatus::Failed => "failed".to_string(),
        _ => "unknown".to_string(),
    }
}

fn acp_tool_status_to_aipp_status(
    status: acp::ToolCallStatus,
    meta: Option<&acp::Meta>,
) -> String {
    match status {
        acp::ToolCallStatus::Pending => {
            if meta_requires_confirmation(meta) == Some(true) {
                "pending".to_string()
            } else {
                "executing".to_string()
            }
        }
        other => tool_status_to_string(other),
    }
}

fn acp_tool_update_status_to_aipp_status(
    status: Option<&acp::ToolCallStatus>,
    meta: Option<&acp::Meta>,
    existing_status: Option<&str>,
    has_progress_content: bool,
) -> String {
    let incoming_is_terminal = status.is_some_and(|status| {
        matches!(
            status,
            acp::ToolCallStatus::Completed | acp::ToolCallStatus::Failed
        )
    });

    if matches!(existing_status, Some("success" | "failed")) && !incoming_is_terminal {
        return existing_status.unwrap_or_default().to_string();
    }

    if let Some(status) = status {
        return acp_tool_status_to_aipp_status(status.clone(), meta);
    }

    let existing_status = existing_status.unwrap_or("executing");

    if meta_requires_confirmation(meta) == Some(true) && !has_progress_content {
        return "pending".to_string();
    }

    if has_progress_content || existing_status == "pending" {
        return "executing".to_string();
    }

    existing_status.to_string()
}

/// Convert ACP ToolCallId to i64 for frontend
fn tool_call_id_to_i64(id: &acp::ToolCallId) -> i64 {
    id.0.parse().unwrap_or_else(|_| {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        id.0.hash(&mut hasher);
        hasher.finish() as i64
    })
}

fn permission_option_kind_to_string(kind: &acp::PermissionOptionKind) -> String {
    match kind {
        acp::PermissionOptionKind::AllowOnce => "allow_once".to_string(),
        acp::PermissionOptionKind::AllowAlways => "allow_always".to_string(),
        acp::PermissionOptionKind::RejectOnce => "reject_once".to_string(),
        acp::PermissionOptionKind::RejectAlways => "reject_always".to_string(),
        _ => "unknown".to_string(),
    }
}

fn extract_string_field(value: &serde_json::Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(v) = value.get(*key) {
            if let Some(s) = v.as_str() {
                return Some(s.to_string());
            }
        }
    }
    None
}

fn extract_bool_field(value: &serde_json::Value, keys: &[&str]) -> Option<bool> {
    for key in keys {
        if let Some(v) = value.get(*key) {
            if let Some(b) = v.as_bool() {
                return Some(b);
            }
        }
    }
    None
}

fn extract_params_field(value: &serde_json::Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(v) = value.get(*key) {
            return Some(match v {
                serde_json::Value::String(s) => s.to_string(),
                _ => serde_json::to_string(v).unwrap_or_else(|_| v.to_string()),
            });
        }
    }
    None
}

fn extract_tool_call_info_from_value(
    value: &serde_json::Value,
) -> Option<(String, String, String)> {
    if !value.is_object() {
        return None;
    }

    if let Some(nested) =
        value.get("tool").or_else(|| value.get("mcp")).or_else(|| value.get("claudeCode"))
    {
        if let Some(info) = extract_tool_call_info_from_value(nested) {
            return Some(info);
        }
    }

    let server_name = extract_string_field(
        value,
        &["server_name", "serverName", "server", "mcp_server", "mcpServer"],
    )?;
    let tool_name = extract_string_field(
        value,
        &["tool_name", "toolName", "tool", "name", "mcp_tool", "mcpTool"],
    )?;
    let parameters =
        extract_params_field(value, &["parameters", "params", "arguments", "args", "input"])
            .unwrap_or_else(|| "{}".to_string());

    Some((server_name, tool_name, parameters))
}

fn acp_registered_tool_name(name: &str) -> Option<&str> {
    let (id, tool) = name.strip_prefix("aipp_t")?.split_once('_')?;
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && !tool.is_empty()).then_some(tool)
}

/// Only the AIPP bridge encodes its dynamic target in the tool arguments.
fn acp_mcp_display_info(server: &str, tool: &str, parameters: String) -> (String, String, String) {
    if matches!(server, "AIPP MCP Tools" | "AIPP_MCP_Tools" | "aipp") {
        let name = acp_registered_tool_name(tool).unwrap_or(tool);
        if name == "call_mcp_tool" {
            if let Some(target) = crate::mcp::execution_api::project_call_mcp_tool(name, &parameters) {
                return target;
            }
            return (server.to_string(), "MCP 工具调用".into(), parameters);
        }
        return (server.to_string(), name.to_string(), parameters);
    }
    (server.to_string(), tool.to_string(), parameters)
}

fn extract_acp_tool_call_info(
    title: &str,
    raw_input: Option<&serde_json::Value>,
    meta: Option<&acp::Meta>,
) -> Option<(String, String, String)> {
    if let Some(mcp) = meta.and_then(|meta| meta.get("mcp")) {
        if let Some((server, tool, meta_params)) = extract_tool_call_info_from_value(mcp) {
            let params = raw_input.map_or(meta_params, acp_input_parameters);
            return Some(acp_mcp_display_info(&server, &tool, params));
        }
    }
    let reported_name = extract_tool_name_from_meta(meta);
    let name = reported_name.as_deref().unwrap_or(title).trim();
    let name = name.strip_prefix("Run ").unwrap_or(name);
    if let Some((server, tool)) = name.strip_prefix("mcp__").and_then(|name| name.split_once("__")) {
        return Some(acp_mcp_display_info(server, tool, build_params_from_raw_input(raw_input, None)));
    }
    for prefix in ["", "mcp_aipp_", "aipp_"] {
        if let Some(registered) = name.strip_prefix(prefix).filter(|n| acp_registered_tool_name(n).is_some()) {
            return Some(acp_mcp_display_info("AIPP MCP Tools", registered, build_params_from_raw_input(raw_input, None)));
        }
    }
    let (server, tool, parameters) = raw_input.and_then(extract_tool_call_info_from_value)
        .or_else(|| extract_tool_call_info_from_value(&serde_json::Value::Object(meta?.clone())))?;
    Some(acp_mcp_display_info(&server, &tool, parameters))
}

fn extract_tool_name_from_meta(meta: Option<&acp::Meta>) -> Option<String> {
    let meta = meta?;
    let meta_value = serde_json::Value::Object(meta.clone());
    extract_string_field(&meta_value, &["toolName", "tool_name", "name"]).or_else(|| {
        meta_value
            .get("claudeCode")
            .and_then(|v| extract_string_field(v, &["toolName", "tool_name", "name"]))
    })
}

fn extract_tool_response_from_meta(meta: Option<&acp::Meta>) -> Option<String> {
    let meta = meta?;
    let meta_value = serde_json::Value::Object(meta.clone());
    let response_value = meta_value
        .get("claudeCode")
        .and_then(|v| v.get("toolResponse"))
        .or_else(|| meta_value.get("toolResponse"));
    response_value.map(|v| serde_json::to_string(v).unwrap_or_else(|_| v.to_string()))
}

fn strip_mcp_tool_call_hints(content: &str) -> String {
    crate::utils::mcp_tool_comments::strip(content).into_owned()
}

fn build_acp_history_prompt(app_handle: &tauri::AppHandle, conversation_id: i64) -> Option<String> {
    let db = ConversationDatabase::new(app_handle).ok()?;
    let messages = db.message_repo().ok()?.list_by_conversation_id(conversation_id).ok()?;
    if messages.is_empty() {
        return None;
    }

    // 使用统一的 LatestBranch 算法获取最新分支消息
    let latest_branch = crate::api::ai::summary::get_latest_branch_messages(&messages);

    // 找到最新的用户消息 ID（用于排除当前用户提问）
    let latest_user_id = latest_branch
        .iter()
        .filter(|m| m.message_type == "user")
        .max_by_key(|m| m.id)
        .map(|m| m.id);

    let mut entries: Vec<String> = Vec::new();

    for message in &latest_branch {
        if Some(message.id) == latest_user_id {
            continue;
        }

        let mut content = strip_mcp_tool_call_hints(&message.content);
        let content_trimmed = content.trim();
        if content_trimmed.is_empty() {
            continue;
        }

        let label = match message.message_type.as_str() {
            "system" => "系统",
            "user" => "用户",
            "response" | "assistant" | "reasoning" => "助手",
            "tool_result" => "工具结果",
            _ => "助手",
        };

        if message.message_type == "tool_result" {
            if let Some(result) = extract_tool_result(content_trimmed) {
                content = result;
            }
        }

        let cleaned = content.trim();
        if cleaned.is_empty() {
            continue;
        }

        entries.push(format!("{}: {}", label, cleaned));
    }

    if entries.is_empty() {
        return None;
    }

    Some(format!("以下是历史对话，请在此基础上继续：\n\n{}", entries.join("\n\n")))
}

fn build_params_from_raw_input(
    raw_input: Option<&serde_json::Value>,
    meta: Option<&acp::Meta>,
) -> String {
    if let Some(raw_input) = raw_input {
        return acp_input_parameters(raw_input);
    }

    if let Some(meta) = meta {
        let meta_value = serde_json::Value::Object(meta.clone());
        return serde_json::to_string(&meta_value).unwrap_or_else(|_| meta_value.to_string());
    }

    "{}".to_string()
}

fn acp_input_parameters(input: &JsonValue) -> String {
    input.as_str().map_or_else(|| input.to_string(), str::to_owned)
}

fn meta_requires_confirmation(meta: Option<&acp::Meta>) -> Option<bool> {
    let meta = meta?;
    let meta_value = serde_json::Value::Object(meta.clone());
    extract_bool_field(
        &meta_value,
        &[
            "requires_confirmation",
            "requiresConfirmation",
            "approval_required",
            "needs_confirmation",
        ],
    )
}

fn acp_fallback_tool_name(title: &str, meta: Option<&acp::Meta>) -> String {
    extract_tool_name_from_meta(meta)
        .filter(|name| !name.trim().is_empty())
        .or_else(|| Some(title.trim()).filter(|title| !title.is_empty()).map(str::to_owned))
        .unwrap_or_else(|| "工具调用".into())
}

/// Updates may carry just a caption, fresh arguments, or the outer bridge name.
fn merge_acp_tool_info(
    reported: Option<(String, String, String)>,
    previous: Option<&MCPToolCall>,
    input: Option<&JsonValue>,
) -> Option<(String, String, String)> {
    if let Some((server, tool, mut params)) = reported {
        if let Some(old) = previous {
            if tool == "MCP 工具调用" && old.server_name != "ACP" {
                return Some((old.server_name.clone(), old.tool_name.clone(), old.parameters.clone()));
            }
            if input.is_none() && params == "{}" && old.server_name == server && old.tool_name == tool {
                params = old.parameters.clone();
            }
        }
        return Some((server, tool, params));
    }
    let old = previous.filter(|call| call.server_name != "ACP" && call.tool_name != "acp_tool")?;
    let params = input.map_or_else(|| old.parameters.clone(), acp_input_parameters);
    Some((old.server_name.clone(), old.tool_name.clone(), params))
}

fn resolve_operation_server_name(app_handle: &tauri::AppHandle) -> String {
    if let Ok(db) = MCPDatabase::new(app_handle) {
        if let Ok(name) = db.conn.query_row(
            "SELECT name FROM mcp_server WHERE command = ? AND is_builtin = 1 LIMIT 1",
            ["aipp:operation"],
            |row| row.get::<_, String>(0),
        ) {
            return name;
        }
    }

    "操作工具".to_string()
}

fn resolve_acp_persistence_server_id(app_handle: &tauri::AppHandle) -> Option<i64> {
    let db = MCPDatabase::new(app_handle).ok()?;
    db.conn
        .query_row(
            "SELECT id
             FROM mcp_server
             WHERE is_builtin = 1
               AND command IN ('aipp:operation', 'aipp:dynamic_mcp')
             ORDER BY CASE command
                 WHEN 'aipp:operation' THEN 0
                 WHEN 'aipp:dynamic_mcp' THEN 1
                 ELSE 2
             END
             LIMIT 1",
            [],
            |row| row.get::<_, i64>(0),
        )
        .ok()
}

fn extract_command_from_title(title: &str) -> Option<String> {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return None;
    }

    if trimmed.starts_with('`') && trimmed.ends_with('`') && trimmed.len() > 2 {
        return Some(trimmed.trim_matches('`').trim().to_string());
    }

    if trimmed == "Terminal" {
        return None;
    }

    Some(trimmed.to_string())
}

fn fallback_acp_tool_call_info(
    app_handle: &tauri::AppHandle,
    tool_call: &acp::ToolCall,
) -> Option<(String, String, String)> {
    let server_name = resolve_operation_server_name(app_handle);

    match tool_call.kind {
        acp::ToolKind::Execute => {
            let command =
                extract_command_from_title(&tool_call.title).unwrap_or_else(|| "".to_string());
            let params = serde_json::json!({
                "command": command,
            })
            .to_string();
            Some((server_name, "execute_bash".to_string(), params))
        }
        acp::ToolKind::Read => {
            let location = tool_call.locations.first()?;
            let mut params = serde_json::json!({
                "file_path": location.path.to_string_lossy(),
            });
            if let Some(line) = location.line {
                params["offset"] = serde_json::Value::from(line as i64);
            }
            Some((server_name, "read_file".to_string(), params.to_string()))
        }
        _ => None,
    }
}

fn fallback_acp_tool_call_info_from_locations(
    app_handle: &tauri::AppHandle,
    locations: Option<&[acp::ToolCallLocation]>,
) -> Option<(String, String, String)> {
    let locations = locations?;
    let location = locations.first()?;
    let server_name = resolve_operation_server_name(app_handle);
    let mut params = serde_json::json!({
        "file_path": location.path.to_string_lossy(),
    });
    if let Some(line) = location.line {
        params["offset"] = serde_json::Value::from(line as i64);
    }
    Some((server_name, "read_file".to_string(), params.to_string()))
}

fn acp_permission_mcp_call(args: &acp::RequestPermissionRequest) -> Option<(&str, &serde_json::Value)> {
    let call = &args.tool_call;
    crate::acp_mcp_bridge::permission::acp_call(
        call.meta.as_ref()?, call.fields.raw_input.as_ref()?, "AIPP MCP Tools",
    )
}

fn acp_permission_event(args: &acp::RequestPermissionRequest, conversation_id: i64, request_id: String)
    -> AcpPermissionRequestEvent
{
    let options = args
        .options
        .iter()
        .map(|option| AcpPermissionOptionPayload {
            option_id: option.option_id.0.to_string(),
            name: option.name.clone(),
            kind: permission_option_kind_to_string(&option.kind),
        })
        .collect::<Vec<_>>();

    // ACP may describe an operation using locations or content without rawInput.
    let fields = &args.tool_call.fields;
    let parameters = Some(serde_json::json!({
        "kind": fields.kind, "rawInput": fields.raw_input,
        "locations": fields.locations, "content": fields.content,
    }).to_string());
    let kind = args.tool_call.fields.kind.map(|k| format!("{:?}", k));

    AcpPermissionRequestEvent {
        request_id,
        conversation_id: Some(conversation_id),
        agent_kind: Some("acp".to_string()),
        tool_call_id: args.tool_call.tool_call_id.0.to_string(),
        title: args.tool_call.fields.title.clone(),
        kind,
        parameters,
        options,
    }
}

/// Tauri client implementation that forwards ACP events to the frontend
#[derive(Clone)]
pub struct AcpTauriClient {
    pub app_handle: tauri::AppHandle,
    pub conversation_id: i64,
    instance_id: Option<i64>,
    run_id: String,
    native_session_id: Arc<TokioMutex<Option<String>>>,
    diagnostics: AgentDiagnosticBuffer,
    working_directory: PathBuf,
    prompt_scope: crate::acp_mcp_bridge::provenance::NativeMcpScope,
    pub message_id: Arc<TokioMutex<i64>>,
    pub window: Arc<TokioMutex<tauri::Window>>,
    operation_state: Arc<OperationState>,
    permission_manager: Arc<PermissionManager>,
    /// Accumulated response content buffer for database persistence
    response_content_buffer: Arc<TokioMutex<String>>,
    thoughts: Arc<TokioMutex<AcpThoughts>>,
    suppress_updates: Arc<TokioMutex<bool>>,
    output_session: Arc<tokio::sync::RwLock<Option<String>>>,
    tool_call_id_map: Arc<TokioMutex<HashMap<String, i64>>>,
    terminal_output_limits: Arc<TokioMutex<HashMap<String, usize>>>,
}

impl AcpTauriClient {
    pub fn new(
        app_handle: tauri::AppHandle,
        conversation_id: i64,
        message_id: i64,
        window: tauri::Window,
        operation_state: Arc<OperationState>,
        permission_manager: Arc<PermissionManager>,
        instance_id: Option<i64>,
        run_id: String,
        working_directory: PathBuf,
        prompt_scope: crate::acp_mcp_bridge::provenance::NativeMcpScope,
    ) -> Self {
        Self {
            app_handle,
            conversation_id,
            instance_id,
            run_id,
            working_directory,
            prompt_scope,
            native_session_id: Arc::new(TokioMutex::new(None)),
            diagnostics: AgentDiagnosticBuffer::default(),
            message_id: Arc::new(TokioMutex::new(message_id)),
            window: Arc::new(TokioMutex::new(window)),
            operation_state,
            permission_manager,
            response_content_buffer: Arc::new(TokioMutex::new(String::new())),
            thoughts: Default::default(),
            suppress_updates: Arc::new(TokioMutex::new(false)),
            output_session: Default::default(),
            tool_call_id_map: Arc::new(TokioMutex::new(HashMap::new())),
            terminal_output_limits: Arc::new(TokioMutex::new(HashMap::new())),
        }
    }

    async fn event_identity(&self) -> AgentEventIdentity {
        let mut identity = AgentEventIdentity::new("acp", self.conversation_id).with_run(self.run_id.clone());
        identity.instance_id = self.instance_id.map(|id| id.to_string());
        identity.native_session_id = self.native_session_id.lock().await.clone();
        identity.response_message_id = Some(*self.message_id.lock().await).filter(|id| *id > 0);
        identity
    }

    async fn persist_session_id(&self, native_session_id: &str, directory_scope: &str) -> Result<(), String> {
        *self.native_session_id.lock().await = Some(native_session_id.to_string());
        let identity = self.event_identity().await;
        let state = self.app_handle.state::<crate::AcpSessionState>();
        let sessions = state.sessions.lock().await;
        super::agent_driver::persistence::persist_session_id(&self.app_handle, &identity,
            sessions.get(&self.conversation_id).map(|entry| entry.run_id.as_str()), native_session_id, directory_scope)
    }

    /// Convert ACP session_id to conversation_id
    fn get_conversation_id(&self) -> Option<i64> {
        Some(self.conversation_id)
    }

    /// Update message content in database
    async fn update_message_in_db(&self, content: &str) {
        let message_id = *self.message_id.lock().await;
        if let Ok(db) = ConversationDatabase::new(&self.app_handle) {
            if let Ok(repo) = db.message_repo() {
                if let Err(e) = repo.update_content(message_id, content) {
                    error!("ACP: Failed to update message in DB: {}", e);
                }
            }
        }
    }

    async fn persist_message_usage_in_db(
        &self,
        usage_summary: &AcpPromptUsageSummary,
        final_content: &str,
    ) -> Result<(), AppError> {
        let message_id = *self.message_id.lock().await;
        let db = ConversationDatabase::new(&self.app_handle).map_err(AppError::from)?;
        let repo = db.message_repo()?;
        let Some(mut message) = repo.read(message_id).map_err(AppError::from)? else {
            return Err(AppError::UnknownError(format!(
                "ACP response message not found for usage persistence: {message_id}"
            )));
        };

        message.content = final_content.to_string();
        message.token_count = usage_summary.total_tokens as i32;
        message.input_token_count = usage_summary.input_tokens as i32;
        message.output_token_count = usage_summary.output_tokens as i32;
        if message.finish_time.is_none() {
            message.finish_time = Some(chrono::Utc::now());
        }
        message.metadata_json = Some(merge_acp_usage_metadata(
            message.metadata_json.as_deref(),
            usage_summary,
        )?);
        repo.update(&message).map_err(AppError::from)?;
        Ok(())
    }

    /// Get the accumulated response content
    pub async fn get_response_content(&self) -> String {
        self.response_content_buffer.lock().await.clone()
    }

    /// Get the accumulated reasoning content
    pub async fn get_reasoning_content(&self) -> String {
        self.thoughts.lock().await.text()
    }

    pub async fn reset_buffers(&self) {
        *self.response_content_buffer.lock().await = String::new();
        *self.thoughts.lock().await = AcpThoughts::default();
    }

    async fn update_thoughts(&self, update: impl FnOnce(&mut AcpThoughts) -> Option<JsonValue>) {
        let activity = {
            let mut thoughts = self.thoughts.lock().await;
            let Some(activity) = update(&mut thoughts) else { return };
            let Some(response_id) = activity["response_message_id"].as_i64() else { return };
            let result = ConversationDatabase::new(&self.app_handle)
                .map_err(AppError::from)
                .and_then(|db| db.message_repo())
                .map_err(|error| error.to_string())
                .and_then(|repo| super::agent_activity::persist_activities(&repo, response_id, &thoughts.items));
            if let Err(error) = result {
                error!(%error, "ACP: failed to persist thought activity");
            }
            activity
        };
        self.emit_event(ConversationEvent { r#type: "agent_activity".into(), data: activity }).await;
    }

    pub async fn set_current_message(&self, message_id: i64) {
        *self.message_id.lock().await = message_id;
    }

    pub async fn set_window(&self, window: tauri::Window) {
        *self.window.lock().await = window;
    }

    pub async fn set_suppress_updates(&self, suppress: bool) {
        *self.suppress_updates.lock().await = suppress;
    }

    async fn update_session_state<F>(&self, update: F) -> Option<AcpConversationSessionState>
    where
        F: FnOnce(&mut AcpConversationSessionState),
    {
        let session_state = self.app_handle.state::<crate::AcpSessionState>();
        let mut sessions = session_state.sessions.lock().await;
        let entry = sessions.get_mut(&self.conversation_id)?;
        if !super::agent_driver::events::matches_native_run(&entry.run_id, Some(&self.run_id)) { return None; }
        entry.touch();
        update(&mut entry.snapshot);
        Some(entry.snapshot.clone())
    }

    async fn publish_session_state(&self, state: Option<AcpConversationSessionState>) {
        let identity = self.event_identity().await;
        let session_state = self.app_handle.state::<crate::AcpSessionState>();
        let sessions = session_state.sessions.lock().await;
        if !sessions.get(&self.conversation_id).is_some_and(|entry|
            super::agent_driver::events::matches_native_run(&entry.run_id, Some(&self.run_id))) {
            return;
        }
        // Keep the ownership lock through synchronous publication so a replaced
        // actor cannot send a stale legacy snapshot after the new actor starts.
        emit_acp_session_state_snapshot_for_identity(&self.app_handle, identity, state);
    }

    async fn set_session_bootstrap(
        &self,
        session_id: &str,
        load_session_supported: bool,
        session_resume_supported: bool,
        restored_session_method: Option<&str>,
        prompt_capabilities: &acp::PromptCapabilities,
        config_options: Option<&[acp::SessionConfigOption]>,
    ) {
        *self.native_session_id.lock().await = Some(session_id.to_string());
        let state = self
            .update_session_state(|snapshot| {
                snapshot.session_id = Some(session_id.to_string());
                snapshot.load_session_supported = load_session_supported;
                snapshot.session_resume_supported = session_resume_supported;
                snapshot.restored_session_method =
                    restored_session_method.map(|method| method.to_string());
                snapshot.prompt_capabilities = prompt_capabilities_payload(prompt_capabilities);
                apply_config_options_to_snapshot(snapshot, config_options);
            })
            .await;
        self.publish_session_state(state).await;
    }

    async fn set_active_prompt(&self, has_active_prompt: bool, steerable_turn: Option<i64>) {
        let state = self
            .update_session_state(|snapshot| {
                snapshot.has_active_prompt = has_active_prompt;
                snapshot.current_turn_id = steerable_turn.map(|id| id.to_string());
            })
            .await;
        self.publish_session_state(state).await;
    }

    async fn apply_current_mode_update(&self, mode_update: &acp::CurrentModeUpdate) {
        let state = self
            .update_session_state(|snapshot| {
                snapshot.current_mode_id = Some(mode_update.current_mode_id.to_string());
            })
            .await;
        self.publish_session_state(state).await;
    }

    async fn apply_config_option_update(&self, config_update: &acp::ConfigOptionUpdate) {
        let state = self
            .update_session_state(|snapshot| {
                apply_config_options_to_snapshot(snapshot, Some(&config_update.config_options));
            })
            .await;
        self.publish_session_state(state).await;
    }

    async fn apply_plan_update(&self, plan: &acp::Plan) {
        let state = self
            .update_session_state(|snapshot| {
                snapshot.plan = plan_payload(plan);
            })
            .await;
        self.publish_session_state(state).await;
    }

    async fn apply_available_commands_update(&self, commands_update: &acp::AvailableCommandsUpdate) {
        let state = self
            .update_session_state(|snapshot| {
                snapshot.available_commands =
                    available_commands_payload(&commands_update.available_commands);
            })
            .await;
        self.publish_session_state(state).await;
    }

    async fn apply_usage_update(&self, usage_update: &acp::UsageUpdate) {
        let state = self
            .update_session_state(|snapshot| {
                snapshot.context_tokens_used = Some(usage_update.used);
                snapshot.context_window_size = Some(usage_update.size);
                snapshot.session_cost_amount = usage_update.cost.as_ref().map(|cost| cost.amount);
                snapshot.session_cost_currency =
                    usage_update.cost.as_ref().map(|cost| cost.currency.clone());
            })
            .await;
        self.publish_session_state(state).await;
    }

    async fn update_conversation_title(&self, title: &str) {
        let Ok(db) = ConversationDatabase::new(&self.app_handle) else {
            return;
        };
        let Ok(repo) = db.conversation_repo() else {
            return;
        };
        let Ok(Some(mut conversation)) = repo.read(self.conversation_id) else {
            return;
        };
        if conversation.name == title {
            return;
        }
        conversation.name = title.to_string();
        if let Err(error) = repo.update(&conversation) {
            warn!(
                conversation_id = self.conversation_id,
                error = %error,
                "ACP failed to persist conversation title"
            );
            return;
        }
        let _ = self
            .app_handle
            .emit(TITLE_CHANGE_EVENT, (self.conversation_id, title.to_string()));
    }

    async fn apply_session_info_update(&self, info_update: &acp::SessionInfoUpdate) {
        let mut title_to_persist = None;
        let state = self
            .update_session_state(|snapshot| {
                if let Some(title_state) = info_update.title.as_opt_ref() {
                    let next_title = title_state.map(ToOwned::to_owned);
                    if next_title.as_ref().is_some_and(|value| !value.is_empty())
                        && snapshot.title != next_title
                    {
                        title_to_persist = next_title.clone();
                    }
                    snapshot.title = next_title;
                }
                if let Some(updated_at_state) = info_update.updated_at.as_opt_ref() {
                    snapshot.updated_at = updated_at_state.map(ToOwned::to_owned);
                }
            })
            .await;

        if let Some(title) = title_to_persist {
            self.update_conversation_title(&title).await;
        }
        self.publish_session_state(state).await;
    }

    async fn emit_event(&self, event: ConversationEvent) {
        let _ = emit_to_chat_windows(&self.app_handle, self.event_identity().await, event);
    }

    async fn mark_assistant_streaming(&self, message_id: i64) {
        if let Some(activity_manager) = self.app_handle.try_state::<ConversationActivityManager>() {
            activity_manager
                .set_agent_streaming(&self.app_handle, &self.event_identity().await, message_id)
                .await;
        }
    }

    async fn sync_tool_shine_status(&self, call_id: i64, status: &str) {
        if let Some(activity_manager) = self.app_handle.try_state::<ConversationActivityManager>() {
            match status {
                "pending" => {
                    activity_manager
                        .set_mcp_pending(&self.app_handle, self.conversation_id, call_id)
                        .await;
                }
                "executing" => {
                    activity_manager
                        .set_mcp_executing(&self.app_handle, self.conversation_id, call_id)
                        .await;
                }
                "success" | "failed" => {
                    activity_manager
                        .finish_mcp_call(&self.app_handle, self.conversation_id, call_id)
                        .await;
                }
                _ => {}
            }
        }
    }

    async fn finish_unfinished_tool_calls(&self, status: &str, error: Option<&str>) {
        let call_ids = {
            let map = self.tool_call_id_map.lock().await;
            map.values().copied().collect::<Vec<_>>()
        };
        if call_ids.is_empty() {
            return;
        }

        let Ok(db) = MCPDatabase::new(&self.app_handle) else {
            return;
        };

        for call_id in call_ids {
            let Ok(call) = db.get_mcp_tool_call(call_id) else {
                continue;
            };
            if !matches!(call.status.as_str(), "pending" | "executing" | "unknown") {
                continue;
            }

            let error_text = if status == "failed" {
                error
                    .unwrap_or("ACP prompt ended before the agent sent a final tool status")
                    .to_string()
            } else {
                String::new()
            };
            let result = if status == "success" { call.result.as_deref() } else { None };
            let error_for_db = (status == "failed").then_some(error_text.as_str());

            if let Err(update_error) =
                db.update_mcp_tool_call_status(call_id, status, result, error_for_db)
            {
                warn!(
                    call_id,
                    status,
                    error = %update_error,
                    "ACP failed to finish unfinished tool call"
                );
                continue;
            }

            let event = ConversationEvent {
                r#type: "mcp_tool_call_update".to_string(),
                data: serde_json::to_value(MCPToolCallUpdateEvent {
                    call_id,
                    conversation_id: self.conversation_id,
                    message_id: call.message_id,
                    status: status.to_string(),
                    llm_call_id: call.llm_call_id.clone(),
                    server_name: Some(call.server_name.clone()),
                    tool_name: Some(call.tool_name.clone()),
                    parameters: Some(call.parameters.clone()),
                    result: call.result.clone(),
                    error: (status == "failed").then_some(error_text),
                    started_time: None,
                    finished_time: Some(chrono::Utc::now()),
                })
                .unwrap(),
            };
            self.emit_event(event).await;
            self.sync_tool_shine_status(call_id, status).await;
        }
    }

    async fn remember_terminal_output_limit(&self, bash_id: &str, output_byte_limit: Option<u64>) {
        if let Some(limit) = output_byte_limit.and_then(|value| usize::try_from(value).ok()) {
            self.terminal_output_limits.lock().await.insert(bash_id.to_string(), limit);
        }
    }

    async fn forget_terminal_output_limit(&self, bash_id: &str) {
        self.terminal_output_limits.lock().await.remove(bash_id);
    }

    async fn append_terminal_output_with_limit(
        state: &OperationState,
        limits: &Arc<TokioMutex<HashMap<String, usize>>>,
        bash_id: &str,
        output: &str,
    ) {
        state.append_bash_output(bash_id, output).await;
        let limit = {
            let limits = limits.lock().await;
            limits.get(bash_id).copied()
        };
        let Some(limit) = limit else {
            return;
        };
        let mut processes = state.bash_processes.lock().await;
        if let Some(info) = processes.get_mut(bash_id) {
            if info.output_buffer.len() <= limit {
                return;
            }
            let mut start = info.output_buffer.len().saturating_sub(limit);
            while start < info.output_buffer.len() && !info.output_buffer.is_char_boundary(start)
            {
                start += 1;
            }
            info.output_buffer = info.output_buffer[start..].to_string();
            info.last_read_pos = info.last_read_pos.saturating_sub(start);
        }
    }

    async fn read_terminal_stream<R>(
        state: Arc<OperationState>,
        limits: Arc<TokioMutex<HashMap<String, usize>>>,
        bash_id: String,
        mut reader: R,
        is_stderr: bool,
    ) where
        R: AsyncRead + Unpin,
    {
        let mut buffer = [0u8; 4096];
        loop {
            match reader.read(&mut buffer).await {
                Ok(0) => break,
                Ok(read) => {
                    let decoded = String::from_utf8_lossy(&buffer[..read]);
                    let formatted = if is_stderr {
                        format!("[stderr] {}", decoded)
                    } else {
                        decoded.to_string()
                    };
                    Self::append_terminal_output_with_limit(
                        &state,
                        &limits,
                        &bash_id,
                        &formatted,
                    )
                    .await;
                }
                Err(error) => {
                    let label = if is_stderr { "stderr" } else { "stdout" };
                    Self::append_terminal_output_with_limit(
                        &state,
                        &limits,
                        &bash_id,
                        &format!("[error reading {}: {}]\n", label, error),
                    )
                    .await;
                    break;
                }
            }
        }
    }

    async fn spawn_structured_terminal(
        &self,
        args: acp::CreateTerminalRequest,
    ) -> Result<String, String> {
        let bash_id = uuid::Uuid::new_v4().to_string();
        let mut cmd = Command::from(background_command(&args.command));
        cmd.args(&args.args).stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(cwd) = args.cwd.as_ref() {
            cmd.current_dir(cwd);
        }
        for env_var in &args.env {
            cmd.env(&env_var.name, &env_var.value);
        }

        let mut child = cmd.spawn().map_err(|error| {
            format!(
                "Failed to spawn terminal command '{}': {}",
                args.command, error
            )
        })?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        self.operation_state.store_bash_process(bash_id.clone(), child).await;
        self.remember_terminal_output_limit(&bash_id, args.output_byte_limit).await;

        let state = Arc::clone(&self.operation_state);
        let limits = Arc::clone(&self.terminal_output_limits);
        let bash_id_for_task = bash_id.clone();
        tokio::spawn(async move {
            let mut tasks = Vec::new();
            if let Some(stdout) = stdout {
                tasks.push(tokio::spawn(Self::read_terminal_stream(
                    Arc::clone(&state),
                    Arc::clone(&limits),
                    bash_id_for_task.clone(),
                    stdout,
                    false,
                )));
            }
            if let Some(stderr) = stderr {
                tasks.push(tokio::spawn(Self::read_terminal_stream(
                    Arc::clone(&state),
                    Arc::clone(&limits),
                    bash_id_for_task.clone(),
                    stderr,
                    true,
                )));
            }
            for task in tasks {
                let _ = task.await;
            }
            let exit_code = state.get_bash_exit_code(&bash_id_for_task).await;
            state.mark_bash_completed(&bash_id_for_task, exit_code).await;
        });

        Ok(bash_id)
    }

    async fn append_tool_call_ui_hint(
        &self,
        server_name: &str,
        tool_name: &str,
        parameters: &str,
        call_id: i64,
        llm_call_id: &str,
    ) {
        let ui_hint = format!(
            "\n\n<!-- MCP_TOOL_CALL:{} -->\n",
            serde_json::json!({
                "server_name": server_name,
                "tool_name": tool_name,
                "parameters": parameters,
                "call_id": call_id,
                "llm_call_id": llm_call_id,
            })
        );

        let full_content = {
            let mut buffer = self.response_content_buffer.lock().await;
            if buffer.contains(&format!("\"llm_call_id\":\"{}\"", llm_call_id)) {
                return;
            }
            buffer.push_str(&ui_hint);
            buffer.clone()
        };

        self.update_message_in_db(&full_content).await;

        let message_id = *self.message_id.lock().await;
        let event = ConversationEvent {
            r#type: "message_update".to_string(),
            data: serde_json::to_value(MessageUpdateEvent {
                message_id,
                message_type: "response".to_string(),
                content: full_content,
                is_done: false,
                token_count: None,
                input_token_count: None,
                output_token_count: None,
                ttft_ms: None,
                tps: None,
            })
            .unwrap(),
        };

        self.mark_assistant_streaming(message_id).await;
        self.emit_event(event).await;
    }

    async fn create_acp_tool_call_record(
        &self,
        server_name: &str,
        tool_name: &str,
        parameters: &str,
        llm_call_id: &str,
    ) -> Result<MCPToolCall, String> {
        let message_id = *self.message_id.lock().await;

        match crate::mcp::execution_api::create_mcp_tool_call_with_llm_id(
            self.app_handle.clone(),
            self.conversation_id,
            Some(message_id),
            server_name.to_string(),
            tool_name.to_string(),
            parameters.to_string(),
            Some(llm_call_id),
            Some(message_id),
        )
        .await
        {
            Ok(record) => {
                if let Ok(db) = MCPDatabase::new(&self.app_handle) {
                    let _ = db.update_mcp_tool_call_metadata(
                        record.id,
                        server_name,
                        tool_name,
                        parameters,
                    );
                }
                Ok(record)
            }
            Err(primary_error) => {
                let db = MCPDatabase::new(&self.app_handle)
                    .map_err(|error| format!("打开 MCP 数据库失败: {error}"))?;
                let persistence_server_id = resolve_acp_persistence_server_id(&self.app_handle)
                    .ok_or_else(|| {
                        format!(
                            "ACP 工具调用持久化失败，缺少可用的 MCP 持久化 server_id（原始错误: {primary_error}）"
                        )
                    })?;

                db.create_mcp_tool_call_with_server_id_and_llm_id(
                    self.conversation_id,
                    Some(message_id),
                    persistence_server_id,
                    server_name,
                    tool_name,
                    parameters,
                    Some(llm_call_id),
                    Some(message_id),
                )
                .map_err(|fallback_error| {
                    format!(
                        "ACP 工具调用持久化失败: primary={primary_error}; fallback={fallback_error}"
                    )
                })
            }
        }
    }

    /// Send completion event to frontend
    async fn send_done_event(
        &self,
        message_type: &str,
        content: &str,
        reasoning_length: usize,
        usage_summary: Option<&AcpPromptUsageSummary>,
    ) {
        let message_id = *self.message_id.lock().await;
        let event = ConversationEvent {
            r#type: "message_update".to_string(),
            data: serde_json::to_value(MessageUpdateEvent {
                message_id,
                message_type: message_type.to_string(),
                content: content.to_string(),
                is_done: true,
                token_count: usage_summary.map(|usage| usage.total_tokens as i32),
                input_token_count: usage_summary.map(|usage| usage.input_tokens as i32),
                output_token_count: usage_summary.map(|usage| usage.output_tokens as i32),
                ttft_ms: None,
                tps: None,
            })
            .unwrap(),
        };

        self.emit_event(event).await;
        if let Some(activity_manager) = self.app_handle.try_state::<ConversationActivityManager>() {
            activity_manager
                .clear_agent_focus(&self.app_handle, &self.event_identity().await, true)
                .await;
        }

        let stream_complete_event = ConversationEvent {
            r#type: "stream_complete".to_string(),
            data: serde_json::json!({
                "conversation_id": self.conversation_id,
                "response_message_id": message_id,
                "reasoning_message_id": null,
                "has_response": message_type == "response",
                "has_reasoning": reasoning_length > 0,
                "response_length": content.len(),
                "reasoning_length": reasoning_length,
            }),
        };
        self.emit_event(stream_complete_event).await;
        let identity = self.event_identity().await;
        let _ = super::agent_driver::lifecycle::publish_if_current_binding(&self.app_handle,
            self.conversation_id, &identity.driver_id, identity.run_id.as_deref(), || {
                emit_conversation_list_activity(&self.app_handle, ConversationListActivityEvent {
                    conversation_id: self.conversation_id, kind: "stream_complete".to_string(), is_running: None,
                });
            });
    }

    /// Persist once, then publish the shared message/error terminal pair.
    pub async fn send_error_event(&self, error_message: &str) {
        self.send_error_event_at_stage(error_message, AgentFailureStage::Stream).await;
    }

    async fn send_error_event_at_stage(&self, error_message: &str, stage: AgentFailureStage) {
        let identity = self.event_identity().await;
        if identity.response_message_id.is_none() { return; }
        self.update_thoughts(|thoughts| thoughts.finish(false, Some(error_message))).await;
        let failure = AgentFailure::new(identity, stage, error_message)
            .with_process_diagnostics(self.diagnostics.diagnostics(None, None));
        if let Err(error) = emit_normalized_failure_to_sink(&self.app_handle,
            &ChatWindowsEventSink(&self.app_handle), failure, "ACP", None) {
            error!(conversation_id = self.conversation_id, error = %error, "ACP failure publication incomplete");
        }
        if let Some(activity_manager) = self.app_handle.try_state::<ConversationActivityManager>() {
            activity_manager.clear_agent_focus(&self.app_handle, &self.event_identity().await, false).await;
        }
    }

}

async fn acp_notification_guard<'a>(
    output_session: &'a tokio::sync::RwLock<Option<String>>,
    args: &acp::SessionNotification,
) -> Option<tokio::sync::RwLockReadGuard<'a, Option<String>>> {
    let session = output_session.read().await;
    let turn_output = matches!(&args.update, acp::SessionUpdate::AgentMessageChunk(_) | acp::SessionUpdate::AgentThoughtChunk(_)
        | acp::SessionUpdate::ToolCall(_) | acp::SessionUpdate::ToolCallUpdate(_) | acp::SessionUpdate::Plan(_));
    (!turn_output || session.as_deref() == Some(args.session_id.0.as_ref())).then_some(session)
}

impl AcpTauriClient {
    async fn session_notification(
        &self,
        args: acp::SessionNotification,
    ) -> acp::Result<(), acp::Error> {
        if *self.suppress_updates.lock().await {
            debug!("ACP session_notification suppressed");
            return Ok(());
        }

        // Session settings can change at any time. Message output belongs only
        // to the session/prompt request that is still open on this client.
        let Some(_output_guard) = acp_notification_guard(&self.output_session, &args).await else { return Ok(()); };

        // Log the notification type for debugging
        let update_type =
            std::format!("{:?}", args.update).split('(').next().unwrap_or("Unknown").to_string();
        let message_id = *self.message_id.lock().await;
        debug!("ACP session_notification: type={}, message_id={}", update_type, message_id);

        if matches!(&args.update, acp::SessionUpdate::AgentMessageChunk(_) | acp::SessionUpdate::ToolCall(_)) {
            self.update_thoughts(|thoughts| thoughts.finish(false, None)).await;
        }

        match args.update {
            // User message streaming - just log, don't emit to UI (user message is already shown)
            acp::SessionUpdate::UserMessageChunk(acp::ContentChunk { content, .. }) => {
                let text = extract_content_text(&content);
                debug!("ACP UserMessageChunk (ignored): {}", text);
                // Note: We intentionally don't emit this to UI because:
                // 1. The user message is already displayed in the conversation
                // 2. Writing to self.message_id (which is the response message) would be wrong
            }

            // Agent response streaming - accumulate, persist to DB, and emit to frontend
            acp::SessionUpdate::AgentMessageChunk(acp::ContentChunk { content, .. }) => {
                let text = extract_content_text(&content);
                info!("ACP AgentMessageChunk: {} chars", text.len());

                // Accumulate content
                let full_content = {
                    let mut buffer = self.response_content_buffer.lock().await;
                    append_buffered_content(&mut buffer, &content)
                };

                // Persist to database
                self.update_message_in_db(&full_content).await;

                // Emit full content to frontend (matching existing UI behavior)
                let message_id = *self.message_id.lock().await;
                self.mark_assistant_streaming(message_id).await;
                let event = ConversationEvent {
                    r#type: "message_update".to_string(),
                    data: serde_json::to_value(MessageUpdateEvent {
                        message_id,
                        message_type: "response".to_string(),
                        content: full_content,
                        is_done: false,
                        token_count: None,
                        input_token_count: None,
                        output_token_count: None,
                        ttft_ms: None,
                        tps: None,
                    })
                    .unwrap(),
                };

                let window = self.window.lock().await.clone();
                match emit_to_window(&window, self.event_identity().await, event) {
                    Ok(_) => debug!("ACP: Emitted AgentMessageChunk event"),
                    Err(e) => error!("ACP: Failed to emit AgentMessageChunk event: {}", e),
                }
            }

            // A message_update with the response ID would replace the answer or its tool cards.
            acp::SessionUpdate::AgentThoughtChunk(acp::ContentChunk { content, .. }) => {
                let text = extract_content_text(&content);
                let identity = self.event_identity().await;
                let offset = self.response_content_buffer.lock().await.chars().count();
                self.mark_assistant_streaming(message_id).await;
                self.update_thoughts(|thoughts| thoughts.append(&identity, offset, &text)).await;
            }

            // New tool call initiated - emit as MCP tool call update with pending status
            acp::SessionUpdate::ToolCall(tool_call) => {
                info!(
                    "ACP ToolCall: id={:?}, title={:?}, status={:?}, kind={:?}",
                    tool_call.tool_call_id, tool_call.title, tool_call.status, tool_call.kind
                );
                debug!(?tool_call, "ACP ToolCall detail");

                if let Some(existing_call_id) = {
                    let map = self.tool_call_id_map.lock().await;
                    map.get(tool_call.tool_call_id.0.as_ref()).cloned()
                } {
                    let (server_name, tool_name, parameters) = match extract_acp_tool_call_info(
                        &tool_call.title,
                        tool_call.raw_input.as_ref(),
                        tool_call.meta.as_ref(),
                    )
                    .or_else(|| fallback_acp_tool_call_info(&self.app_handle, &tool_call))
                    {
                        Some(info) => info,
                        None => {
                            let display_name = "ACP".to_string();
                            let derived_tool_name = acp_fallback_tool_name(&tool_call.title, tool_call.meta.as_ref());
                            let derived_params = build_params_from_raw_input(
                                tool_call.raw_input.as_ref(),
                                tool_call.meta.as_ref(),
                            );
                            (display_name, derived_tool_name, derived_params)
                        }
                    };

                    let display_name = server_name;

                    if let Ok(db) = MCPDatabase::new(&self.app_handle) {
                        let _ = db.update_mcp_tool_call_metadata(
                            existing_call_id,
                            &display_name,
                            &tool_name,
                            &parameters,
                        );
                    }

                    let status_str =
                        acp_tool_status_to_aipp_status(tool_call.status, tool_call.meta.as_ref());

                    let (finished_time, result, error) = match tool_call.status {
                        acp::ToolCallStatus::Completed => {
                            (Some(chrono::Utc::now()), tool_call.raw_output.as_ref(), None)
                        }
                        acp::ToolCallStatus::Failed => {
                            (Some(chrono::Utc::now()), None, tool_call.raw_output.as_ref())
                        }
                        _ => (None, None, None),
                    };

                    let mut result_str = result.map(|r| r.to_string());
                    let mut error_str = error.map(|e| e.to_string());
                    if matches!(status_str.as_str(), "success" | "failed") {
                        if let Ok(db) = MCPDatabase::new(&self.app_handle) {
                            if let Ok(existing_call) = db.get_mcp_tool_call(existing_call_id) {
                                if status_str == "success" && result_str.is_none() {
                                    result_str = existing_call.result;
                                }
                                if status_str == "failed" && error_str.is_none() {
                                    error_str = existing_call.error;
                                }
                            }
                        }
                    }

                    if let Ok(db) = MCPDatabase::new(&self.app_handle) {
                        let _ = db.update_mcp_tool_call_status(
                            existing_call_id,
                            &status_str,
                            result_str.as_deref(),
                            error_str.as_deref(),
                        );
                    }

                    let status_for_shine = status_str.clone();
                    let event = ConversationEvent {
                        r#type: "mcp_tool_call_update".to_string(),
                        data: serde_json::to_value(MCPToolCallUpdateEvent {
                            call_id: existing_call_id,
                            conversation_id: self.conversation_id,
                            message_id: None,
                            status: status_str,
                            llm_call_id: None,
                            server_name: Some(display_name),
                            tool_name: Some(tool_name),
                            parameters: Some(parameters),
                            result: result_str,
                            error: error_str,
                            started_time: None,
                            finished_time,
                        })
                        .unwrap(),
                    };

                    self.emit_event(event).await;
                    self.sync_tool_shine_status(existing_call_id, &status_for_shine).await;
                    return Ok(());
                }

                let (server_name, tool_name, parameters) = match extract_acp_tool_call_info(
                    &tool_call.title,
                    tool_call.raw_input.as_ref(),
                    tool_call.meta.as_ref(),
                )
                .or_else(|| fallback_acp_tool_call_info(&self.app_handle, &tool_call))
                {
                    Some(info) => info,
                    None => {
                        tracing::warn!(
                            title = %tool_call.title,
                            kind = ?tool_call.kind,
                            locations = tool_call.locations.len(),
                            raw_input = ?tool_call.raw_input,
                            meta = ?tool_call.meta,
                            "ACP ToolCall missing server/tool info; using display-only UI hint"
                        );

                        let display_name = "ACP".to_string();
                        let derived_tool_name = acp_fallback_tool_name(&tool_call.title, tool_call.meta.as_ref());
                        let derived_params = build_params_from_raw_input(
                            tool_call.raw_input.as_ref(),
                            tool_call.meta.as_ref(),
                        );

                        let persisted_record = self
                            .create_acp_tool_call_record(
                                &display_name,
                                &derived_tool_name,
                                &derived_params,
                                &tool_call.tool_call_id.0,
                            )
                            .await;

                        let call_id = match persisted_record {
                            Ok(record) => {
                                {
                                    let mut map = self.tool_call_id_map.lock().await;
                                    map.insert(tool_call.tool_call_id.0.to_string(), record.id);
                                }
                                self.append_tool_call_ui_hint(
                                    &display_name,
                                    &derived_tool_name,
                                    &derived_params,
                                    record.id,
                                    &tool_call.tool_call_id.0,
                                )
                                .await;
                                record.id
                            }
                            Err(error) => {
                                tracing::warn!(error = %error, "ACP failed to create synthetic MCP tool call record");
                                let call_id = tool_call_id_to_i64(&tool_call.tool_call_id);
                                {
                                    let mut map = self.tool_call_id_map.lock().await;
                                    map.insert(tool_call.tool_call_id.0.to_string(), call_id);
                                }
                                self.append_tool_call_ui_hint(
                                    &display_name,
                                    &derived_tool_name,
                                    &derived_params,
                                    call_id,
                                    &tool_call.tool_call_id.0,
                                )
                                .await;
                                call_id
                            }
                        };

                        let status_str = acp_tool_status_to_aipp_status(
                            tool_call.status,
                            tool_call.meta.as_ref(),
                        );

                        let (finished_time, result, error) = match tool_call.status {
                            acp::ToolCallStatus::Completed => {
                                (Some(chrono::Utc::now()), tool_call.raw_output.as_ref(), None)
                            }
                            acp::ToolCallStatus::Failed => {
                                (Some(chrono::Utc::now()), None, tool_call.raw_output.as_ref())
                            }
                            _ => (None, None, None),
                        };

                        let status_for_shine = status_str.clone();
                        let event = ConversationEvent {
                            r#type: "mcp_tool_call_update".to_string(),
                            data: serde_json::to_value(MCPToolCallUpdateEvent {
                                call_id,
                                conversation_id: self.conversation_id,
                                message_id: None,
                                status: status_str,
                                llm_call_id: None,
                                server_name: Some(display_name),
                                tool_name: Some(derived_tool_name),
                                parameters: Some(derived_params),
                                result: result.map(|r| r.to_string()),
                                error: error.map(|e| e.to_string()),
                                started_time: Some(chrono::Utc::now()),
                                finished_time,
                            })
                            .unwrap(),
                        };

                        self.emit_event(event).await;
                        self.sync_tool_shine_status(call_id, &status_for_shine).await;
                        return Ok(());
                    }
                };

                let display_name = server_name;
                let tool_call_record =
                    match self
                        .create_acp_tool_call_record(
                            &display_name,
                            &tool_name,
                            &parameters,
                            &tool_call.tool_call_id.0,
                        )
                        .await
                    {
                        Ok(record) => record,
                        Err(e) => {
                            tracing::warn!(error = %e, "ACP failed to create MCP tool call record");
                            let call_id = tool_call_id_to_i64(&tool_call.tool_call_id);
                            let status_str = acp_tool_status_to_aipp_status(
                                tool_call.status,
                                tool_call.meta.as_ref(),
                            );
                            let event = ConversationEvent {
                                r#type: "mcp_tool_call_update".to_string(),
                                data: serde_json::to_value(MCPToolCallUpdateEvent {
                                    call_id,
                                    conversation_id: self.conversation_id,
                                    message_id: None,
                                    status: status_str.clone(),
                                    llm_call_id: None,
                                    server_name: Some(display_name),
                                    tool_name: Some(tool_name),
                                    parameters: Some(parameters),
                                    result: None,
                                    error: None,
                                    started_time: Some(chrono::Utc::now()),
                                    finished_time: None,
                                })
                                .unwrap(),
                            };

                            self.emit_event(event).await;
                            self.sync_tool_shine_status(call_id, &status_str).await;
                            return Ok(());
                        }
                    };

                {
                    let mut map = self.tool_call_id_map.lock().await;
                    map.insert(tool_call.tool_call_id.0.to_string(), tool_call_record.id);
                }

                self.append_tool_call_ui_hint(
                    &display_name,
                    &tool_name,
                    &parameters,
                    tool_call_record.id,
                    &tool_call.tool_call_id.0,
                )
                .await;

                let status_str =
                    acp_tool_status_to_aipp_status(tool_call.status, tool_call.meta.as_ref());

                let (finished_time, result, error) = match tool_call.status {
                    acp::ToolCallStatus::Completed => {
                        (Some(chrono::Utc::now()), tool_call.raw_output.as_ref(), None)
                    }
                    acp::ToolCallStatus::Failed => {
                        (Some(chrono::Utc::now()), None, tool_call.raw_output.as_ref())
                    }
                    _ => (None, None, None),
                };

                let result_str = result.map(|r| r.to_string());
                let error_str = error.map(|e| e.to_string());

                if let Ok(db) = MCPDatabase::new(&self.app_handle) {
                    let _ = db.update_mcp_tool_call_status(
                        tool_call_record.id,
                        &status_str,
                        result_str.as_deref(),
                        error_str.as_deref(),
                    );
                }

                let status_for_shine = status_str.clone();
                let event = ConversationEvent {
                    r#type: "mcp_tool_call_update".to_string(),
                    data: serde_json::to_value(MCPToolCallUpdateEvent {
                        call_id: tool_call_record.id,
                        conversation_id: self.conversation_id,
                        message_id: tool_call_record.message_id,
                        status: status_str,
                        llm_call_id: None,
                        server_name: Some(display_name),
                        tool_name: Some(tool_name),
                        parameters: Some(parameters),
                        result: result_str,
                        error: error_str,
                        started_time: None,
                        finished_time,
                    })
                    .unwrap(),
                };

                self.emit_event(event).await;
                self.sync_tool_shine_status(tool_call_record.id, &status_for_shine).await;
            }

            // Tool call status update - emit as MCP tool call update
            acp::SessionUpdate::ToolCallUpdate(update) => {
                info!(
                    "ACP ToolCallUpdate: id={:?}, status={:?}",
                    update.tool_call_id, update.fields.status
                );
                debug!(?update, "ACP ToolCallUpdate detail");

                let mut call_id_opt = {
                    let map = self.tool_call_id_map.lock().await;
                    map.get(update.tool_call_id.0.as_ref()).cloned()
                };

                if call_id_opt.is_none() {
                    if let Some((server_name, tool_name, parameters)) = extract_acp_tool_call_info(
                        update.fields.title.as_deref().unwrap_or_default(),
                        update.fields.raw_input.as_ref(),
                        update.meta.as_ref(),
                    )
                    .or_else(|| {
                        update
                            .fields
                            .title
                            .as_ref()
                            .map(|title| {
                                let mut tool_call =
                                    acp::ToolCall::new(update.tool_call_id.clone(), title.clone());
                                if let Some(kind) = update.fields.kind {
                                    tool_call.kind = kind;
                                }
                                if let Some(locations) = update.fields.locations.clone() {
                                    tool_call.locations = locations;
                                }
                                tool_call
                            })
                            .and_then(|tool_call| {
                                fallback_acp_tool_call_info(&self.app_handle, &tool_call)
                            })
                    })
                    .or_else(|| {
                        fallback_acp_tool_call_info_from_locations(
                            &self.app_handle,
                            update.fields.locations.as_deref(),
                        )
                    }) {
                        let display_name = server_name;
                        if let Ok(record) = self
                            .create_acp_tool_call_record(
                                &display_name,
                                &tool_name,
                                &parameters,
                                &update.tool_call_id.0,
                            )
                            .await
                        {
                            {
                                let mut map = self.tool_call_id_map.lock().await;
                                map.insert(update.tool_call_id.0.to_string(), record.id);
                            }
                            call_id_opt = Some(record.id);
                            self.append_tool_call_ui_hint(
                                &display_name,
                                &tool_name,
                                &parameters,
                                record.id,
                                &update.tool_call_id.0,
                            )
                            .await;
                        }
                    } else {
                        let display_name = "ACP".to_string();
                        let derived_tool_name = acp_fallback_tool_name(update.fields.title.as_deref().unwrap_or_default(), update.meta.as_ref());
                        let derived_params = build_params_from_raw_input(
                            update.fields.raw_input.as_ref(),
                            update.meta.as_ref(),
                        );
                        if let Ok(record) = self
                            .create_acp_tool_call_record(
                                &display_name,
                                &derived_tool_name,
                                &derived_params,
                                &update.tool_call_id.0,
                            )
                            .await
                        {
                            {
                                let mut map = self.tool_call_id_map.lock().await;
                                map.insert(update.tool_call_id.0.to_string(), record.id);
                            }
                            self.append_tool_call_ui_hint(
                                &display_name,
                                &derived_tool_name,
                                &derived_params,
                                record.id,
                                &update.tool_call_id.0,
                            )
                            .await;
                            call_id_opt = Some(record.id);
                        } else {
                            let derived_call_id = tool_call_id_to_i64(&update.tool_call_id);
                            {
                                let mut map = self.tool_call_id_map.lock().await;
                                map.insert(update.tool_call_id.0.to_string(), derived_call_id);
                            }
                            self.append_tool_call_ui_hint(
                                &display_name,
                                &derived_tool_name,
                                &derived_params,
                                derived_call_id,
                                &update.tool_call_id.0,
                            )
                            .await;
                            call_id_opt = Some(derived_call_id);
                        }
                    }
                }

                let call_id =
                    call_id_opt.unwrap_or_else(|| tool_call_id_to_i64(&update.tool_call_id));

                let existing_call = if let Ok(db) = MCPDatabase::new(&self.app_handle) {
                    db.get_mcp_tool_call(call_id).ok()
                } else {
                    None
                };
                let mut status_str = acp_tool_update_status_to_aipp_status(
                    update.fields.status.as_ref(),
                    update.meta.as_ref(),
                    existing_call.as_ref().map(|call| call.status.as_str()),
                    update.fields.content.is_some() || update.fields.raw_output.is_some(),
                );

                let meta_result = extract_tool_response_from_meta(update.meta.as_ref());

                let mut updated_server_name: Option<String> = None;
                let mut updated_tool_name: Option<String> = None;
                let mut updated_parameters: Option<String> = None;

                let reported_tool = extract_acp_tool_call_info(
                    update.fields.title.as_deref().unwrap_or_default(),
                    update.fields.raw_input.as_ref(), update.meta.as_ref(),
                );
                if reported_tool.is_some() || update.fields.title.is_some()
                    || update.fields.raw_input.is_some()
                    || update.fields.locations.is_some()
                    || update.fields.kind.is_some()
                {
                    let title = update.fields.title.as_deref().unwrap_or_default();
                    let (display_name, tool_name, parameters) = merge_acp_tool_info(
                        reported_tool, existing_call.as_ref(), update.fields.raw_input.as_ref(),
                    )
                    .or_else(|| {
                        let mut tool_call =
                            acp::ToolCall::new(update.tool_call_id.clone(), title.to_string());
                        if let Some(kind) = update.fields.kind {
                            tool_call.kind = kind;
                        }
                        if let Some(locations) = update.fields.locations.clone() {
                            tool_call.locations = locations;
                        }
                        fallback_acp_tool_call_info(&self.app_handle, &tool_call).or_else(|| {
                            fallback_acp_tool_call_info_from_locations(
                                &self.app_handle,
                                update.fields.locations.as_deref(),
                            )
                        })
                    })
                    .unwrap_or_else(|| {
                        let display_name = "ACP".to_string();
                        let derived_tool_name = acp_fallback_tool_name(title, update.meta.as_ref());
                        let derived_params = build_params_from_raw_input(
                            update.fields.raw_input.as_ref(),
                            update.meta.as_ref(),
                        );
                        (display_name, derived_tool_name, derived_params)
                    });

                    updated_server_name = Some(display_name.clone());
                    updated_tool_name = Some(tool_name.clone());
                    updated_parameters = Some(parameters.clone());

                    if let Ok(db) = MCPDatabase::new(&self.app_handle) {
                        let _ = db.update_mcp_tool_call_metadata(
                            call_id,
                            &display_name,
                            &tool_name,
                            &parameters,
                        );
                    }
                }

                let (mut finished_time, result, error) = match &update.fields.status {
                    Some(acp::ToolCallStatus::Completed) => {
                        (Some(chrono::Utc::now()), update.fields.raw_output.as_ref(), None)
                    }
                    Some(acp::ToolCallStatus::Failed) => {
                        (Some(chrono::Utc::now()), None, update.fields.raw_output.as_ref())
                    }
                    _ => (None, None, None),
                };

                let mut result_str = result.map(|r| r.to_string());
                if result_str.is_none() {
                    result_str = meta_result.clone();
                }
                if result_str.is_some() {
                    if finished_time.is_none() {
                        finished_time = Some(chrono::Utc::now());
                    }
                    if status_str == "executing" {
                        status_str = "success".to_string();
                    }
                }
                let mut error_str = error.map(|e| e.to_string());
                if status_str == "success" && result_str.is_none() {
                    result_str = existing_call.as_ref().and_then(|call| call.result.clone());
                }
                if status_str == "failed" && error_str.is_none() {
                    error_str = existing_call.as_ref().and_then(|call| call.error.clone());
                }

                if let Ok(db) = MCPDatabase::new(&self.app_handle) {
                    let _ = db.update_mcp_tool_call_status(
                        call_id,
                        &status_str,
                        result_str.as_deref(),
                        error_str.as_deref(),
                    );
                }

                let status_for_shine = status_str.clone();
                let event = ConversationEvent {
                    r#type: "mcp_tool_call_update".to_string(),
                    data: serde_json::to_value(MCPToolCallUpdateEvent {
                        call_id,
                        conversation_id: self.conversation_id,
                        message_id: None,
                        status: status_str,
                        llm_call_id: None,
                        server_name: updated_server_name,
                        tool_name: updated_tool_name,
                        parameters: updated_parameters,
                        result: result_str,
                        error: error_str,
                        started_time: None,
                        finished_time: finished_time,
                    })
                    .unwrap(),
                };

                self.emit_event(event).await;
                self.sync_tool_shine_status(call_id, &status_for_shine).await;
            }

            // Agent execution plan - log only, no UI support yet
            acp::SessionUpdate::Plan(plan) => {
                info!("ACP Plan: {} entries", plan.entries.len());
                self.apply_plan_update(&plan).await;
            }

            // Available commands update - refresh frontend slash command suggestions
            acp::SessionUpdate::AvailableCommandsUpdate(commands_update) => {
                info!(
                    "ACP AvailableCommandsUpdate: {} commands",
                    commands_update.available_commands.len()
                );
                self.apply_available_commands_update(&commands_update).await;
            }

            // Session mode change - log only, no UI support yet
            acp::SessionUpdate::CurrentModeUpdate(mode_update) => {
                info!("ACP CurrentModeUpdate: mode_id={:?}", mode_update.current_mode_id);
                self.apply_current_mode_update(&mode_update).await;
            }

            // Session info update - keep local conversation metadata in sync
            acp::SessionUpdate::SessionInfoUpdate(info_update) => {
                info!(
                    "ACP SessionInfoUpdate: title={:?}, updated_at={:?}",
                    info_update.title,
                    info_update.updated_at
                );
                self.apply_session_info_update(&info_update).await;
            }

            // Config options update - refresh frontend-visible ACP controls
            acp::SessionUpdate::ConfigOptionUpdate(config_update) => {
                debug!("ACP ConfigOptionUpdate: {:?}", config_update);
                self.apply_config_option_update(&config_update).await;
            }

            acp::SessionUpdate::UsageUpdate(usage_update) => {
                debug!(
                    "ACP UsageUpdate: used={}, size={}, cost={:?}",
                    usage_update.used,
                    usage_update.size,
                    usage_update.cost
                );
                self.apply_usage_update(&usage_update).await;
            }

            // Catch-all for any future variants
            _ => {
                debug!("ACP SessionNotification: unhandled variant");
            }
        }
        Ok(())
    }

    async fn request_permission(
        &self,
        args: acp::RequestPermissionRequest,
    ) -> acp::Result<acp::RequestPermissionResponse, acp::Error> {
        info!("ACP permission request: {:?}", args);

        let request_id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();

        let event = acp_permission_event(&args, self.conversation_id, request_id);
        let prompt = self.prompt_scope.current_prompt().map_err(|error| acp::Error::internal_error().data(error))?;
        let turn = prompt.as_ref().map(|p| p.source_message_id());
        let butler_guard = crate::mcp::builtin_mcp::superadmin::approval::NativeApprovalGuard::capture(
            &self.app_handle, self.conversation_id, turn,
            "acp.permission", serde_json::to_value(&event).map_err(|e| acp::Error::internal_error().data(e.to_string()))?,
        ).map_err(|e| acp::Error::internal_error().data(e))?;
        let scope = crate::api::ai::agent_driver::approval::AgentRequestScope::native("acp", self.instance_id, self.conversation_id, self.run_id.clone());
        let call = acp_permission_mcp_call(&args);
        let writes = if call.is_none() && turn.is_some()
            && self.native_session_id.lock().await.as_deref() == Some(args.session_id.0.as_ref())
            && self.app_handle.state::<crate::AcpSessionState>().sessions.lock().await
                .get(&self.conversation_id).is_some_and(|entry| entry.run_id == self.run_id
                    && entry.snapshot.has_active_prompt && entry.snapshot.current_mode_id.as_deref() != Some("plan"))
        {
            serde_json::to_value(&args.tool_call).ok()
                .and_then(|tool| super::agent_driver::artifact_writes::Writes::acp("acp", &tool))
        } else { None };
        super::agent_driver::native_agents::register_session_permission(&self.app_handle, &event, tx, scope,
            butler_guard.clone(), turn, "ACP", &self.working_directory, prompt.as_ref(), call, writes).await
            .map_err(|error| acp::Error::internal_error().data(error))?;
        let response = if let Some(prompt) = prompt {
            let cancellation = prompt.cancellation();
            tokio::select! {
                biased;
                _ = cancellation.cancelled() => {
                    let state = self.app_handle.state::<AcpPermissionState>();
                    if let Some(resolution) = state.resolve_request(&event.request_id, AcpPermissionDecision::Cancelled)
                        .await.map_err(|error| acp::Error::internal_error().data(error))? {
                        notify_cancelled_acp_permission_requests(&self.app_handle, vec![(event.request_id, resolution)]).await;
                    }
                    return Ok(acp::RequestPermissionResponse::new(acp::RequestPermissionOutcome::Cancelled));
                }
                response = wait_for_acp_permission_decision(rx) => response,
            }
        } else {
            wait_for_acp_permission_decision(rx).await
        };
        let grants = match &response.outcome {
            acp::RequestPermissionOutcome::Selected(selected) =>
                crate::api::ai::agent_driver::approval::permission_option_requires_authorization(
                    &event.options, &selected.option_id.0.to_string(),
                ).unwrap_or(true),
            _ => false,
        };
        if let Some(guard) = butler_guard.filter(|_| grants) {
            if let Err(error) = guard.validate(&self.app_handle) {
                warn!(%error, "Butler native approval invalidated before ACP execution");
                return Ok(acp::RequestPermissionResponse::new(acp::RequestPermissionOutcome::Cancelled));
            }
        }
        Ok(response)
    }

    /// ACP elicitation（结构化提问）：仅支持 form 模式 + session 作用域。
    /// url 模式与 request 作用域按协议返回 decline，并记录具体原因。
    async fn create_elicitation(
        &self,
        request: acp::CreateElicitationRequest,
    ) -> acp::Result<acp::CreateElicitationResponse> {
        let decline = |reason: String| {
            warn!(
                conversation_id = self.conversation_id,
                reason = %reason,
                "ACP elicitation declined"
            );
            Ok(acp::CreateElicitationResponse::new(acp::ElicitationAction::Decline))
        };

        let form = match &request.mode {
            acp::ElicitationMode::Form(form) => form,
            acp::ElicitationMode::Url(_) => {
                return decline("url-mode elicitation is not advertised/supported by AIPP".into());
            }
            acp::ElicitationMode::Other(other) => {
                return decline(format!("unknown elicitation mode: {}", other.mode));
            }
            _ => {
                return decline("unsupported elicitation mode variant".into());
            }
        };
        match &form.scope {
            acp::ElicitationScope::Session(_) => {}
            acp::ElicitationScope::Request(_) => {
                return decline(
                    "request-scoped elicitation outside a session is not supported".into(),
                );
            }
            _ => {
                return decline("unknown elicitation scope".into());
            }
        }

        let schema_json = match serde_json::to_value(&form.requested_schema) {
            Ok(value) => value,
            Err(error) => {
                error!(
                    conversation_id = self.conversation_id,
                    error = %error,
                    "ACP elicitation schema serialization failed"
                );
                return decline("elicitation schema serialization failed".into());
            }
        };
        if super::agent_driver::unattended::conversation_unattended_kind(&self.app_handle, self.conversation_id).is_some() {
            return decline("用户此刻不在场，无法填写表单".into());
        }

        let request_id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        let event = AcpElicitationRequestEvent {
            request_id: request_id.clone(),
            conversation_id: Some(self.conversation_id),
            agent_kind: "acp".to_string(),
            message: request.message.clone(),
            schema: schema_json,
        };

        let state = self.app_handle.state::<AcpElicitationState>();
        state.store_request_scoped(request_id.clone(), Some(self.conversation_id), tx,
            crate::api::ai::agent_driver::approval::AgentRequestScope::native("acp", self.instance_id, self.conversation_id, self.run_id.clone()))
            .await.map_err(|error| acp::Error::internal_error().data(serde_json::json!(error)))?;

        if let Err(error)=state.attach_form(event.clone()).await {
            state.remove_request(&request_id).await;
            return Err(acp::Error::internal_error().data(serde_json::json!(error)));
        }
        if let Err(error) = emit_permission_request_event(
            &self.app_handle,
            crate::api::operation_api::ACP_ELICITATION_REQUEST_EVENT,
            Some(self.conversation_id),
            &event,
        ) {
            state.remove_request(&request_id).await;
            error!(error = %error, "ACP elicitation request emit failed");
            return Ok(acp::CreateElicitationResponse::new(acp::ElicitationAction::Cancel));
        }

        match rx.await {
            Ok(AcpElicitationDecision::Accepted(content)) => {
                Ok(acp::CreateElicitationResponse::new(acp::ElicitationAction::Accept(
                    acp::ElicitationAcceptAction::new().content(content),
                )))
            }
            Ok(AcpElicitationDecision::Declined) => {
                Ok(acp::CreateElicitationResponse::new(acp::ElicitationAction::Decline))
            }
            Ok(AcpElicitationDecision::Cancelled) | Err(_) => {
                Ok(acp::CreateElicitationResponse::new(acp::ElicitationAction::Cancel))
            }
        }
    }

    async fn write_text_file(
        &self,
        args: acp::WriteTextFileRequest,
    ) -> acp::Result<acp::WriteTextFileResponse, acp::Error> {
        info!("ACP write_text_file: path={}", args.path.display());

        let request = WriteFileRequest {
            file_path: args.path.to_string_lossy().to_string(),
            content: args.content,
        };

        match FileOperations::write_file(
            &self.operation_state,
            &self.permission_manager,
            request,
            self.get_conversation_id(),
        )
        .await
        {
            Ok(_) => {
                info!("File written successfully: {}", args.path.display());
                Ok(acp::WriteTextFileResponse::new())
            }
            Err(e) => {
                error!("Failed to write file: {}", e);
                Err(acp::Error::internal_error().data(e))
            }
        }
    }

    async fn read_text_file(
        &self,
        args: acp::ReadTextFileRequest,
    ) -> acp::Result<acp::ReadTextFileResponse, acp::Error> {
        info!("ACP read_text_file: path={}", args.path.display());

        let request = ReadFileRequest {
            file_path: args.path.to_string_lossy().to_string(),
            offset: args.line.map(i64::from),
            limit: args.limit.map(|l| l as usize),
            ..Default::default()
        };

        match FileOperations::read_file(
            &self.operation_state,
            &self.permission_manager,
            request,
            self.get_conversation_id(),
            ReadTarget::Acp,
        )
        .await
        {
            Ok(ReadFileResponse::Text { content, .. }) => {
                info!("File read successfully: {} bytes", content.len());
                Ok(acp::ReadTextFileResponse::new(content))
            }
            Ok(ReadFileResponse::Image(_)) => Err(acp::Error::invalid_params()
                .data("read_text_file 仅支持文本，请使用支持图片的文件读取工具。")),
            Err(e) => {
                error!("Failed to read file: {}", e);
                Err(acp::Error::internal_error().data(e))
            }
        }
    }

    async fn create_terminal(
        &self,
        args: acp::CreateTerminalRequest,
    ) -> acp::Result<acp::CreateTerminalResponse, acp::Error> {
        info!("ACP create_terminal: command={}", args.command);

        match self.spawn_structured_terminal(args).await {
            Ok(bash_id) => {
                let terminal_id = acp::TerminalId::new(bash_id.clone());
                info!("Terminal created: terminal_id={}, bash_id={}", terminal_id.0, bash_id);
                Ok(acp::CreateTerminalResponse::new(terminal_id))
            }
            Err(e) => {
                error!("Failed to create terminal: {}", e);
                Err(acp::Error::internal_error().data(e))
            }
        }
    }

    async fn terminal_output(
        &self,
        args: acp::TerminalOutputRequest,
    ) -> acp::Result<acp::TerminalOutputResponse, acp::Error> {
        debug!("ACP terminal_output: terminal_id={}", args.terminal_id.0);

        let bash_id = args.terminal_id.0.to_string();

        let request = GetBashOutputRequest { bash_id: bash_id.clone(), filter: None };

        match BashOperations::get_bash_output(&self.operation_state, request).await {
            Ok(response) => {
                let exit_status = match response.status {
                    BashProcessStatus::Running => None,
                    BashProcessStatus::Completed | BashProcessStatus::Error => response
                        .exit_code
                        .map(|code| acp::TerminalExitStatus::new().exit_code(Some(code as u32))),
                };

                Ok(acp::TerminalOutputResponse::new(response.output, false)
                    .exit_status(exit_status))
            }
            Err(e) => {
                error!("Failed to get terminal output: {}", e);
                Err(acp::Error::internal_error().data(e))
            }
        }
    }

    async fn release_terminal(
        &self,
        args: acp::ReleaseTerminalRequest,
    ) -> acp::Result<acp::ReleaseTerminalResponse, acp::Error> {
        info!("ACP release_terminal: terminal_id={}", args.terminal_id.0);

        let bash_id = args.terminal_id.0.to_string();

        // Remove the bash process from state (this will kill the process)
        self.operation_state.remove_bash_process(&bash_id).await;
        self.forget_terminal_output_limit(&bash_id).await;

        info!("Terminal released: {}", bash_id);
        Ok(acp::ReleaseTerminalResponse::new())
    }

    async fn wait_for_terminal_exit(
        &self,
        args: acp::WaitForTerminalExitRequest,
    ) -> acp::Result<acp::WaitForTerminalExitResponse, acp::Error> {
        info!("ACP wait_for_terminal_exit: terminal_id={}", args.terminal_id.0);

        let bash_id = args.terminal_id.0.to_string();

        // Wait for the process to complete by polling the state
        loop {
            if !self.operation_state.bash_process_exists(&bash_id).await {
                // Process no longer exists
                break;
            }

            // Check if completed
            let (_output, completed, exit_code) = {
                let processes = self.operation_state.bash_processes.lock().await;
                if let Some(info) = processes.get(&bash_id) {
                    (info.output_buffer.clone(), info.completed, info.exit_code)
                } else {
                    break;
                }
            };

            if completed {
                let exit_status =
                    acp::TerminalExitStatus::new().exit_code(exit_code.map(|c| c as u32));
                info!("Terminal exited: terminal_id={}, exit_code={:?}", bash_id, exit_code);
                return Ok(acp::WaitForTerminalExitResponse::new(exit_status));
            }

            // Wait a bit before checking again
            tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
        }

        // If we get here, the process was removed without proper completion
        let exit_status = acp::TerminalExitStatus::new();
        Ok(acp::WaitForTerminalExitResponse::new(exit_status))
    }

    async fn kill_terminal(
        &self,
        args: acp::KillTerminalRequest,
    ) -> acp::Result<acp::KillTerminalResponse, acp::Error> {
        info!("ACP kill_terminal: terminal_id={}", args.terminal_id.0);

        let bash_id = args.terminal_id.0.to_string();

        // Remove the process which will kill it
        self.operation_state.remove_bash_process(&bash_id).await;
        self.forget_terminal_output_limit(&bash_id).await;

        info!("Terminal command killed: {}", bash_id);
        Ok(acp::KillTerminalResponse::new())
    }

    /// 在连接任务里执行 agent→client 请求处理，避免阻塞 dispatch loop。
    ///
    /// v2 SDK 的 `on_receive_request` 回调在 dispatch loop 上 inline await，
    /// 像权限审批、等待终端退出这类可能长时间挂起的处理必须移到 `cx.spawn`
    /// 任务里，handler 本体立即返回。
    fn spawn_request_task<Req, Resp, F, Fut>(
        &self,
        cx: &agent_client_protocol::ConnectionTo<agent_client_protocol::Agent>,
        request: Req,
        responder: agent_client_protocol::Responder<Resp>,
        handler: F,
    ) -> acp::Result<()>
    where
        Req: Send + 'static,
        Resp: agent_client_protocol::JsonRpcResponse,
        F: FnOnce(AcpTauriClient, Req) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = acp::Result<Resp>> + Send + 'static,
    {
        let client = self.clone();
        spawn_acp_request_task(cx, responder, async move { handler(client, request).await })
    }
}

/// Keep long-running client requests outside the SDK dispatch loop. This is
/// shared by every production request handler, including permission prompts.
fn spawn_acp_request_task<Resp, Fut>(
    cx: &agent_client_protocol::ConnectionTo<agent_client_protocol::Agent>,
    responder: agent_client_protocol::Responder<Resp>,
    handler: Fut,
) -> acp::Result<()>
where
    Resp: agent_client_protocol::JsonRpcResponse,
    Fut: std::future::Future<Output = acp::Result<Resp>> + Send + 'static,
{
    cx.spawn(async move {
        match handler.await {
            Ok(response) => responder.respond(response),
            Err(error) => responder.respond_with_error(error),
        }
    })
}

/// Preserve the protocol's fail-closed outcome when an approval waiter closes.
async fn wait_for_acp_permission_decision(
    receiver: oneshot::Receiver<AcpPermissionDecision>,
) -> acp::RequestPermissionResponse {
    let outcome = match receiver.await {
        Ok(AcpPermissionDecision::Selected(option_id)) => acp::RequestPermissionOutcome::Selected(
            acp::SelectedPermissionOutcome::new(acp::PermissionOptionId::new(option_id)),
        ),
        Ok(AcpPermissionDecision::Cancelled) | Err(_) => acp::RequestPermissionOutcome::Cancelled,
    };
    acp::RequestPermissionResponse::new(outcome)
}

/// 注册一个 agent→client 请求处理器，实际处理通过 `AcpTauriClient::spawn_request_task`
/// 移到 `cx.spawn` 任务里执行（见该方法注释）。
macro_rules! register_acp_request_handler {
    ($builder:expr, $client:expr, $req_ty:ty, $method:ident) => {{
        let builder = $builder;
        let client = $client.clone();
        builder.on_receive_request(
            async move |request: $req_ty, responder, cx| {
                client.spawn_request_task(&cx, request, responder, |client, request| async move {
                    client.$method(request).await
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
    }};
}

/// Execute an ACP session
pub fn spawn_acp_session_task(
    app_handle: tauri::AppHandle,
    conversation_id: i64,
    acp_config: AcpConfig,
) -> AcpSessionHandle {
    let (sender, receiver) = mpsc::unbounded_channel();
    let run_id = uuid::Uuid::new_v4().to_string();
    let handle = AcpSessionHandle { sender, run_id: run_id.clone() };

    let request_scope = crate::api::ai::agent_driver::approval::AgentRequestScope::native(
        "acp", acp_config.instance_id, conversation_id, run_id.clone(),
    );
    let cleanup_handle = app_handle.clone();
    // agent-client-protocol v2 SDK 不再依赖 tokio，连接 future 全是 Send，
    // 不再需要手工 current_thread runtime + LocalSet
    tokio::spawn(async move {
        let result = run_acp_session(app_handle, conversation_id, acp_config, receiver, &run_id).await;

        if let Some(permission_state) = cleanup_handle.try_state::<AcpPermissionState>() {
            let resolutions = permission_state.cancel_requests_for_scope(&request_scope).await;
            notify_cancelled_acp_permission_requests(&cleanup_handle, resolutions).await;
        }
        if let Some(elicitation_state) = cleanup_handle.try_state::<AcpElicitationState>() {
            let resolutions =
                elicitation_state.cancel_requests_for_scope(&request_scope).await;
            notify_cancelled_acp_elicitation_requests(&cleanup_handle, resolutions).await;
        }

        {
            let session_state = cleanup_handle.state::<crate::AcpSessionState>();
            let mut sessions = session_state.sessions.lock().await;
            if sessions.get(&conversation_id).is_some_and(|entry| entry.run_id == run_id) {
                sessions.remove(&conversation_id);
                let mut identity = AgentEventIdentity::new("acp", conversation_id).with_run(run_id.clone());
                identity.instance_id = request_scope.instance_id.map(|id| id.to_string());
                emit_acp_session_state_snapshot_for_identity(&cleanup_handle, identity, None);
            }
        }

        if let Err(error) = result {
            error!("ACP session task failed: {}", error);
        }
    });

    handle
}

async fn apply_next_acp_permissions<Fut>(
    cx: &agent_client_protocol::ConnectionTo<agent_client_protocol::Agent>,
    session_id: &str,
    selections: super::agent_driver::next_permissions::Selections,
    snapshot: impl Fn(Option<Vec<acp::SessionConfigOption>>) -> Fut,
) -> Result<(), AppError>
where Fut: std::future::Future<Output = Option<AcpConversationSessionState>> + Send {
    if selections.is_empty() { return Ok(()); }
    let missing_session = || AppError::ProviderError(format!("ACP 会话已切换 [session={session_id}]"));
    let mut current = snapshot(None).await.ok_or_else(missing_session)?;
    for (key, value) in &selections {
        if current.config_options.iter().any(|o| &o.id == key && &o.current_value == value) { continue; }
        let response = cx.send_request(acp::SetSessionConfigOptionRequest::new(session_id.to_string(), key.clone(), value.as_str()))
            .block_task().await.map_err(|e| AppError::ProviderError(format!("ACP 应用 {key}={value} 失败 [session={session_id}]：{e:?}")))?;
        current = snapshot(Some(response.config_options)).await.ok_or_else(missing_session)?;
    }
    for (key, value) in selections {
        if !current.config_options.iter().any(|o| o.id == key && o.current_value == value) {
            return Err(AppError::ProviderError(format!("ACP 未确认 {key}={value} [session={session_id}]")));
        }
    }
    Ok(())
}

#[derive(Debug)]
enum AcpPromptDispatchError {
    Permission(AppError),
    Preparation(AppError),
}

async fn dispatch_acp_prompt<Fut>(
    cx: &agent_client_protocol::ConnectionTo<agent_client_protocol::Agent>,
    session_id: &str,
    output_session: &tokio::sync::RwLock<Option<String>>,
    load_permissions: impl FnOnce() -> Result<super::agent_driver::next_permissions::Selections, AppError>,
    snapshot: impl Fn(Option<Vec<acp::SessionConfigOption>>) -> Fut,
    build_blocks: impl FnOnce() -> Result<Vec<acp::ContentBlock>, AppError>,
) -> Result<(Vec<acp::ContentBlock>, acp::Result<acp::PromptResponse>), AcpPromptDispatchError>
where Fut: std::future::Future<Output = Option<AcpConversationSessionState>> + Send {
    let selections = load_permissions().map_err(AcpPromptDispatchError::Permission)?;
    apply_next_acp_permissions(cx, session_id, selections, snapshot).await.map_err(AcpPromptDispatchError::Permission)?;
    let blocks = build_blocks().map_err(AcpPromptDispatchError::Preparation)?;
    *output_session.write().await = Some(session_id.to_owned());
    let response = cx.send_request(acp::PromptRequest::new(session_id.to_owned(), blocks.clone())).block_task().await;
    *output_session.write().await = None;
    Ok((blocks, response))
}

async fn process_acp_prompt(
    client_handle: &AcpTauriClient,
    cx: &agent_client_protocol::ConnectionTo<agent_client_protocol::Agent>,
    session_id: &str,
    conversation_id: i64,
    message_id: i64,
    prompt: String,
    attachments: Vec<MessageAttachment>,
    prompt_capabilities: acp::PromptCapabilities,
    window: tauri::Window,
    history_prefix: Option<String>,
    butler_instructions: Option<String>,
) -> Result<bool, AppError> {
    client_handle.set_current_message(message_id).await;
    client_handle.set_window(window).await;
    client_handle.reset_buffers().await;

    let load_permissions = || {
        let Some(provider) = client_handle.instance_id else { return Ok(Default::default()); };
        super::agent_driver::next_permissions::read(
            &ConversationDatabase::new(&client_handle.app_handle)?.get_connection()?,
            conversation_id, "acp", Some(provider), Some(session_id),
        )
    };
    let snapshot = |options: Option<Vec<acp::SessionConfigOption>>| async move {
        if let Some(options) = options {
            let state = client_handle.update_session_state(|s| apply_config_options_to_snapshot(s, Some(&options))).await?;
            client_handle.publish_session_state(Some(state.clone())).await;
            Some(state)
        } else {
            client_handle.update_session_state(|_| {}).await
        }
    };
    let dispatch = dispatch_acp_prompt(cx, session_id, &client_handle.output_session, load_permissions, snapshot, || {
        let blocks = build_acp_prompt_blocks(prompt, &attachments, &prompt_capabilities, history_prefix, butler_instructions)?;
        info!("ACP: Sending prompt (conversation_id={}, message_id={})", conversation_id, message_id);
        Ok(blocks)
    }).await;
    let (prompt_blocks, prompt_response) = match dispatch {
        Ok(sent) => sent,
        Err(AcpPromptDispatchError::Preparation(error)) => return Err(error),
        Err(AcpPromptDispatchError::Permission(error)) => {
            client_handle.send_error_event(&error.to_string()).await;
            return Ok(false);
        }
    };
    if let Err(e) = &prompt_response {
        let err_msg = format!("ACP prompt failed: {:?}", e);
        error!("ACP: {}", err_msg);
        client_handle
            .finish_unfinished_tool_calls("failed", Some(&err_msg))
            .await;
        client_handle.send_error_event(&err_msg).await;
        return Err(AppError::UnknownError(err_msg));
    }
    info!("ACP: Prompt completed successfully");

    let prompt_response = prompt_response.expect("checked above");
    let cancelled = matches!(prompt_response.stop_reason, acp::StopReason::Cancelled);
    client_handle.update_thoughts(|thoughts| thoughts.finish(cancelled, None)).await;
    let final_content = client_handle.get_response_content().await;
    let reasoning_content = client_handle.get_reasoning_content().await;
    let usage_summary = summarize_acp_prompt_usage(
        &prompt_response,
        &prompt_blocks,
        &final_content,
        &reasoning_content,
    );
    client_handle
        .persist_message_usage_in_db(&usage_summary, &final_content)
        .await?;
    let prompt_succeeded = !matches!(
        prompt_response.stop_reason,
        acp::StopReason::Cancelled | acp::StopReason::Refusal
    );
    match prompt_response.stop_reason {
        acp::StopReason::Cancelled => {
            client_handle
                .finish_unfinished_tool_calls(
                    "failed",
                    Some("ACP prompt was cancelled before the agent sent a final tool status"),
                )
                .await;
        }
        acp::StopReason::Refusal => {
            client_handle
                .finish_unfinished_tool_calls(
                    "failed",
                    Some("ACP prompt was refused before the agent sent a final tool status"),
                )
                .await;
        }
        _ => {
            client_handle.finish_unfinished_tool_calls("success", None).await;
        }
    }
    client_handle
        .send_done_event("response", &final_content, reasoning_content.len(), Some(&usage_summary))
        .await;
    if prompt_succeeded {
        let completion_window = client_handle.window.lock().await.clone();
        handle_agent_success(
            &client_handle.app_handle,
            &completion_window,
            conversation_id,
            &final_content,
            message_id,
            AgentKind::Acp,
        )
        .await;
    }
    let (assistant_id, model_id, model_code, user_message_id) = ConversationDatabase::new(&client_handle.app_handle)
        .ok()
        .and_then(|db| {
            let message = db.message_repo().ok()?.read(message_id).ok().flatten()?;
            let conversation = db.conversation_repo().ok()?.read(conversation_id).ok().flatten()?;
            Some((
                conversation.assistant_id,
                message.llm_model_id,
                message.llm_model_name,
                message.parent_id,
            ))
        })
        .unwrap_or((None, Some(0), Some("acp".to_string()), None));
    let _ = PluginHookBus::new(client_handle.app_handle.clone())
        .emit_event(
            "chat.afterResponseCompleted",
            serde_json::json!({
                "conversationId": conversation_id,
                "userMessageId": user_message_id,
                "assistantMessageId": message_id,
                "assistantId": assistant_id,
                "modelId": model_id,
                "modelCode": model_code,
                "metadata": { "acp": true }
            }),
        )
        .await;
    Ok(prompt_succeeded)
}

async fn run_acp_session(
    app_handle: tauri::AppHandle,
    conversation_id: i64,
    acp_config: AcpConfig,
    mut receiver: mpsc::UnboundedReceiver<AcpSessionCommand>,
    run_id: &str,
) -> Result<(), AppError> {
    info!("ACP session task started: conversation_id={}", conversation_id);

    let mut startup_responses: Vec<oneshot::Sender<Result<(), String>>> = Vec::new();
    let mut startup_window: Option<tauri::Window> = None;
    let mut first_prompt: Option<(i64, String, Vec<MessageAttachment>, tauri::Window)> = None;

    loop {
        match receiver.recv().await {
            Some(AcpSessionCommand::Start { window, response }) => {
                startup_window = Some(window);
                startup_responses.push(response);
                break;
            }
            Some(AcpSessionCommand::Prompt { message_id, prompt, attachments, window }) => {
                first_prompt = Some((message_id, prompt, attachments, window));
                break;
            }
            Some(AcpSessionCommand::CancelCurrentPrompt { response }) => {
                let _ = response.send(Ok(()));
            }
            Some(AcpSessionCommand::Steer { response, .. }) | Some(AcpSessionCommand::SetConfigOption { response, .. }) => {
                let _ = response.send(Err("ACP session is not ready yet".to_string()));
            }
            None => {
                info!("ACP session task ended before start: conversation_id={}", conversation_id);
                return Ok(());
            }
        }
    }

    let initial_message_id = first_prompt.as_ref().map(|(message_id, _, _, _)| *message_id).unwrap_or(0);
    let initial_window = first_prompt
        .as_ref()
        .map(|(_, _, _, window)| window.clone())
        .or(startup_window)
        .ok_or_else(|| AppError::InternalError("ACP session has no startup window".to_string()))?;

    let mut startup_identity = AgentEventIdentity::new("acp", conversation_id).with_run(run_id);
    startup_identity.instance_id = acp_config.instance_id.map(|id| id.to_string());
    let diagnostics = AgentDiagnosticBuffer::for_environment(&acp_config.env_vars);
    let send_startup_error = |msg: &str| {
        if let Some((message_id, _, _, window)) = first_prompt.as_ref() {
            if let Err(error) = emit_failure_to_window(&app_handle, startup_identity.clone(), *message_id,
                window, "ACP", AgentFailureStage::Initialize, msg) {
                error!(conversation_id, error = %error, "ACP startup failure publication incomplete");
            }
        }
    };

    macro_rules! fail_startup {
        ($err_msg:expr) => {{
            let err_msg = $err_msg;
            send_startup_error(&err_msg);
            for response in startup_responses.drain(..) {
                let _ = response.send(Err(err_msg.clone()));
            }
            return Err(AppError::UnknownError(err_msg));
        }};
    }

    let operation_state = Arc::new(
        app_handle
            .try_state::<OperationState>()
            .map(|state| state.inner().clone())
            .ok_or_else(|| AppError::InternalError("OperationState not found".to_string()))?,
    );
    let permission_manager = Arc::new(PermissionManager::new(app_handle.clone()));

    let resolved_cli_command = match resolve_acp_cli_path(&acp_config.cli_command, &acp_config.env_vars).await {
        Ok(path) => path,
        Err(error) => fail_startup!(error),
    };
    info!("ACP: Original CLI command: {}", acp_config.cli_command);
    info!("ACP: Resolved CLI path: {}", resolved_cli_command.display());

    let launch_plan = build_acp_launch_plan(
        &acp_config.cli_command,
        &resolved_cli_command,
        &acp_config.additional_args,
        &acp_config.env_vars,
    );
    let full_command = if launch_plan.args.is_empty() {
        launch_plan.program.display().to_string()
    } else {
        format!("{} {}", launch_plan.program.display(), launch_plan.args.join(" "))
    };
    info!("ACP: Full command: {} (proxy_strategy={})", full_command, launch_plan.proxy_strategy);
    info!("ACP: Working directory: {}", acp_config.working_directory.display());

    if !acp_config.working_directory.exists() {
        let err_msg = format!(
            "ACP working directory does not exist: {}",
            acp_config.working_directory.display()
        );
        error!("ACP: {}", err_msg);
        fail_startup!(err_msg);
    }
    if !acp_config.working_directory.is_dir() {
        let err_msg = format!(
            "ACP working directory is not a directory: {}",
            acp_config.working_directory.display()
        );
        error!("ACP: {}", err_msg);
        fail_startup!(err_msg);
    }

    let mut cmd = Command::from(launch_plan.command(&acp_config.env_vars));
    cmd.current_dir(&acp_config.working_directory)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    if !acp_config.env_vars.is_empty() {
        info!("ACP: Environment variables set: {}", acp_config.env_vars.len());
    }

    if !launch_plan.extra_env.is_empty() {
        info!("ACP: Runtime environment variables set: {}", launch_plan.extra_env.len());
    }


    info!("ACP: Spawning process...");
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let help_msg = match acp_config.cli_command.as_str() {
                "claude-code-acp" => "\n\n安装方法: bun add -g @zed-industries/claude-code-acp\n注意: 需要设置 ANTHROPIC_API_KEY 环境变量",
                "gemini" => "\n\n安装方法: 请参考 Google Gemini CLI 官方文档",
                "kimi" => "\n\n安装方法: 请参考 Kimi Code CLI 官方文档 (https://github.com/MoonshotAI/kimi-code)\n注意: 安装后需先运行 kimi 并 /login 完成登录",
                "dsh-acp-server" => "\n\n安装方法: npm install -g @deepseek-ai/dsh dsh-acp-server\n注意: 需要 Node.js >= 22，模型与密钥在 dsh 中配置",
                _ => "",
            };
            let err_msg = format!(
                "无法启动 ACP 进程 '{}' (resolved: {}, effective: {}, cwd: {}): {}{}",
                acp_config.cli_command,
                resolved_cli_command.display(),
                full_command,
                acp_config.working_directory.display(),
                e,
                help_msg
            );
            error!("ACP: {}", err_msg);
            fail_startup!(err_msg);
        }
    };
    info!("ACP: Process spawned successfully, PID={:?}", child.id());

    let stdin = match child.stdin.take() {
        Some(value) => value,
        None => {
            let err_msg = "Failed to open stdin for ACP process".to_string();
            fail_startup!(err_msg);
        }
    };
    let stdout = match child.stdout.take() {
        Some(value) => value,
        None => {
            let err_msg = "Failed to open stdout for ACP process".to_string();
            fail_startup!(err_msg);
        }
    };
    let stderr = match child.stderr.take() {
        Some(value) => value,
        None => {
            let err_msg = "Failed to open stderr for ACP process".to_string();
            fail_startup!(err_msg);
        }
    };
    let _ = send_startup_error;

    let mcp_scope = crate::acp_mcp_bridge::provenance::NativeMcpScope::new(conversation_id).map_err(AppError::UnknownError)?;
    let mut client_impl = AcpTauriClient::new(
        app_handle.clone(),
        conversation_id,
        initial_message_id,
        initial_window.clone(),
        operation_state,
        permission_manager,
        acp_config.instance_id,
        run_id.to_string(),
        acp_config.working_directory.clone(),
        mcp_scope,
    );
    client_impl.diagnostics = diagnostics.clone();
    let client_handle = client_impl.clone();
    let has_initial_prompt = first_prompt.is_some();

    let _stderr_task = tokio::spawn(async move {
        use tokio::io::{AsyncBufReadExt, BufReader};

        let mut stderr_reader = BufReader::new(stderr).lines();
        loop {
            match stderr_reader.next_line().await {
                Ok(Some(line)) => {
                    diagnostics.push(line.clone());
                    info!("[ACP stderr] {}", line);
                }
                Ok(None) => {
                    info!("[ACP stderr] Stream closed (EOF)");
                    break;
                }
                Err(e) => {
                    error!("[ACP stderr] Read error: {}", e);
                    break;
                }
            }
        }
    });
    info!("ACP: Stderr reader spawned");

    let notification_client = client_impl.clone();
    let builder = agent_client_protocol::Client.builder()
        .name("AIPP")
        .on_receive_notification(
            async move |notification: acp::SessionNotification, _cx| {
                notification_client.session_notification(notification).await
            },
            agent_client_protocol::on_receive_notification!(),
        );
    let builder = register_acp_request_handler!(builder, client_impl, acp::RequestPermissionRequest, request_permission);
    let builder = register_acp_request_handler!(builder, client_impl, acp::WriteTextFileRequest, write_text_file);
    let builder = register_acp_request_handler!(builder, client_impl, acp::ReadTextFileRequest, read_text_file);
    let builder = register_acp_request_handler!(builder, client_impl, acp::CreateTerminalRequest, create_terminal);
    let builder = register_acp_request_handler!(builder, client_impl, acp::TerminalOutputRequest, terminal_output);
    let builder = register_acp_request_handler!(builder, client_impl, acp::ReleaseTerminalRequest, release_terminal);
    let builder = register_acp_request_handler!(builder, client_impl, acp::WaitForTerminalExitRequest, wait_for_terminal_exit);
    let builder = register_acp_request_handler!(builder, client_impl, acp::KillTerminalRequest, kill_terminal);
    let builder = register_acp_request_handler!(builder, client_impl, acp::CreateElicitationRequest, create_elicitation);

    info!("ACP: Connecting client session...");
    let startup = AcpSessionStartup { startup_responses, first_prompt, has_initial_prompt };
    let diagnostic_client = client_handle.clone();
    let session_result = builder
        .connect_with(
            agent_client_protocol::ByteStreams::new(stdin.compat_write(), stdout.compat()),
            async move |cx| {
                run_acp_connected_session(
                    cx,
                    app_handle,
                    conversation_id,
                    acp_config,
                    client_handle,
                    receiver,
                    startup,
                )
                .await
                .map_err(|error| {
                    acp::Error::internal_error().data(serde_json::Value::String(error.to_string()))
                })
            },
        )
        .await;

    if let Err(error) = &session_result {
        error!("ACP: Session connection failed: {:?}", error);
        diagnostic_client.send_error_event_at_stage(
            &format!("ACP session connection error: {error:?}"), AgentFailureStage::Protocol,
        ).await;
    }

    info!("ACP: Session ended, cleaning up process");
    if let Err(error) = child.kill().await {
        debug!("ACP: Kill process result: {:?}", error);
    }

    session_result
        .map_err(|error| AppError::UnknownError(format!("ACP session connection error: {error:?}")))
}

/// ACP 会话启动上下文（连接建立前从命令通道收集的信息）
struct AcpSessionStartup {
    startup_responses: Vec<oneshot::Sender<Result<(), String>>>,
    first_prompt: Option<(i64, String, Vec<MessageAttachment>, tauri::Window)>,
    has_initial_prompt: bool,
}

/// 连接建立后的 ACP 会话主流程（v2 SDK 的 main_fn）。
///
/// 注意：`cx` 只能在这里（dispatch loop 之外）和 `cx.spawn` 任务里使用；
/// `on_receive_*` handler 回调内禁止 `block_task`，长阻塞处理一律走
/// `AcpTauriClient::spawn_request_task`。
async fn run_acp_connected_session(
    cx: agent_client_protocol::ConnectionTo<agent_client_protocol::Agent>,
    app_handle: tauri::AppHandle,
    conversation_id: i64,
    acp_config: AcpConfig,
    client_handle: AcpTauriClient,
    mut receiver: mpsc::UnboundedReceiver<AcpSessionCommand>,
    startup: AcpSessionStartup,
) -> Result<(), AppError> {
    let request_scope = crate::api::ai::agent_driver::approval::AgentRequestScope::native(
        "acp", acp_config.instance_id, conversation_id, client_handle.run_id.clone(),
    );
    let AcpSessionStartup { mut startup_responses, first_prompt, has_initial_prompt } = startup;

    let mut startup_failure_stage = AgentFailureStage::Initialize;
    macro_rules! fail_connected_startup {
        ($err_msg:expr) => {{
            let err_msg = $err_msg;
            if has_initial_prompt {
                client_handle.send_error_event_at_stage(&err_msg, startup_failure_stage).await;
            }
            for response in startup_responses.drain(..) {
                let _ = response.send(Err(err_msg.clone()));
            }
            return Err(AppError::UnknownError(err_msg));
        }};
    }

    info!("ACP: Initializing connection (timeout: 30s)...");
    let init_response = tokio::time::timeout(
        tokio::time::Duration::from_secs(30),
        cx.send_request(
            acp::InitializeRequest::new(ProtocolVersion::V1)
                .client_info(acp::Implementation::new("AIPP", "0.4.3"))
                .client_capabilities(
                    acp::ClientCapabilities::new()
                        .fs(
                            acp::FileSystemCapabilities::new()
                                .read_text_file(true)
                                .write_text_file(true),
                        )
                        .terminal(true)
                        .elicitation(
                            acp::ElicitationCapabilities::new()
                                .form(acp::ElicitationFormCapabilities::new()),
                        ),
                ),
        )
        .block_task(),
    )
    .await;

    let init_response = match init_response {
        Ok(result) => result,
        Err(_) => {
            let err_msg = "ACP initialize timed out after 30 seconds. The CLI might not support ACP protocol or needs '--mcp' flag.".to_string();
            error!("ACP: {}", err_msg);
            fail_connected_startup!(err_msg);
        }
    };

    let init_response = match init_response {
        Ok(response) => response,
        Err(error) => {
            let err_msg = format!("ACP initialize failed: {error:?}");
            error!("ACP: {}", err_msg);
            fail_connected_startup!(err_msg);
        }
    };
    info!(
        "ACP: Initialize success, protocol_version={:?}",
        init_response.protocol_version
    );
    info!(
        "ACP: Agent capabilities load_session={}, session_resume={}, session_close={}, session_delete={}",
        init_response.agent_capabilities.load_session,
        init_response
            .agent_capabilities
            .session_capabilities
            .resume
            .is_some(),
        init_response
            .agent_capabilities
            .session_capabilities
            .close
            .is_some(),
        init_response
            .agent_capabilities
            .session_capabilities
            .delete
            .is_some()
    );
    let agent_prompt_capabilities =
        init_response.agent_capabilities.prompt_capabilities.clone();
    let session_resume_supported = init_response
        .agent_capabilities
        .session_capabilities
        .resume
        .is_some();
    let session_close_supported = init_response
        .agent_capabilities
        .session_capabilities
        .close
        .is_some();
    startup_failure_stage = AgentFailureStage::Mcp;
    let mcp_scope = &client_handle.prompt_scope;
    let acp_mcp_servers = match build_acp_manual_mcp_servers(
        &app_handle,
        conversation_id,
        &acp_config.selected_mcp_tools_payload,
        mcp_scope,
    )
    .await
    {
        Ok(servers) => servers,
        Err(error) => {
            let err_msg = format!("ACP MCP tool bridge injection failed: {error}");
            error!("ACP: {}", err_msg);
            fail_connected_startup!(err_msg);
        }
    };
    info!(
        "ACP: Injecting {} MCP server(s) via session mcp_servers",
        acp_mcp_servers.len()
    );

    startup_failure_stage = AgentFailureStage::Persistence;
    let conversation_db = match ConversationDatabase::new(&app_handle) {
        Ok(db) => db,
        Err(error) => {
            let err_msg = format!("ACP failed to open conversation database: {error}");
            error!("ACP: {}", err_msg);
            fail_connected_startup!(err_msg);
        }
    };
    startup_failure_stage = AgentFailureStage::Resume;
    let mut session_id: Option<String> = None;
    let mut restored_session_method: Option<&'static str> = None;
    let mut should_build_history_fallback = false;
    let mut initial_config_options: Option<Vec<acp::SessionConfigOption>> = None;

    let stored_session_id = match conversation_db.get_agent_session_id_for_instance(conversation_id, "acp", acp_config.instance_id, &acp_config.directory_scope) {
        Ok(value) => value,
        Err(error) => {
            let err_msg = format!("ACP failed to read stored session id: {error}");
            error!("ACP: {}", err_msg);
            fail_connected_startup!(err_msg);
        }
    };

    if let Some(stored_session_id) = stored_session_id {
        if session_resume_supported {
            info!(
                "ACP: Resuming existing session (conversation_id={}, session_id={})",
                conversation_id, stored_session_id
            );
            client_handle.set_suppress_updates(true).await;
            let resume_result = cx
                .send_request(
                    acp::ResumeSessionRequest::new(
                        stored_session_id.clone(),
                        acp_config.working_directory.clone(),
                    )
                    .mcp_servers(acp_mcp_servers.clone()),
                )
                .block_task()
                .await;
            client_handle.set_suppress_updates(false).await;

            match resume_result {
                Ok(response) => {
                    if response.config_options.is_some() {
                        initial_config_options = response.config_options.clone();
                    }
                    session_id = Some(stored_session_id.clone());
                    restored_session_method = Some("resume");
                    if let Err(error) = client_handle.persist_session_id(session_id.as_deref().unwrap_or_default(), &acp_config.directory_scope).await {
                        let err_msg = format!("ACP failed to persist session id: {error}");
                        error!("ACP: {}", err_msg);
                        fail_connected_startup!(err_msg);
                    }
                    info!(
                        "ACP: session/resume succeeded (conversation_id={}, session_id={})",
                        conversation_id,
                        session_id.as_deref().unwrap_or_default()
                    );
                }
                Err(error) => {
                    let detail = format!("ACP session/resume failed [session_id={stored_session_id}]: {error:?}; no alternate session was started");
                    error!("ACP: {}", detail);
                    fail_connected_startup!(detail);
                }
            }
        }

        if session_id.is_none() && init_response.agent_capabilities.load_session {
            info!(
                "ACP: Loading existing session (conversation_id={}, session_id={})",
                conversation_id, stored_session_id
            );
            client_handle.set_suppress_updates(true).await;
            let load_result = cx
                .send_request(
                    acp::LoadSessionRequest::new(
                        stored_session_id.clone(),
                        acp_config.working_directory.clone(),
                    )
                    .mcp_servers(acp_mcp_servers.clone()),
                )
                .block_task()
                .await;
            client_handle.set_suppress_updates(false).await;

            match load_result {
                Ok(response) => {
                    if response.config_options.is_some() {
                        initial_config_options = response.config_options.clone();
                    }
                    session_id = Some(stored_session_id);
                    restored_session_method = Some("load");
                    if let Err(error) = client_handle.persist_session_id(session_id.as_deref().unwrap_or_default(), &acp_config.directory_scope).await {
                        let err_msg = format!("ACP failed to persist session id: {error}");
                        error!("ACP: {}", err_msg);
                        fail_connected_startup!(err_msg);
                    }
                    info!(
                        "ACP: session/load succeeded (conversation_id={}, session_id={})",
                        conversation_id,
                        session_id.as_deref().unwrap_or_default()
                    );
                }
                Err(error) => {
                    let detail = format!("ACP session/load failed [session_id={stored_session_id}]: {error:?}; no replacement session was started");
                    error!("ACP: {}", detail);
                    fail_connected_startup!(detail);
                }
            }
        }

        if session_id.is_none()
            && !session_resume_supported
            && !init_response.agent_capabilities.load_session
        {
            info!(
                "ACP: Agent does not support loadSession or session/resume; creating new session (conversation_id={})",
                conversation_id
            );
            should_build_history_fallback = true;
        } else if session_id.is_none() {
            should_build_history_fallback = true;
        }
    } else {
        info!(
            "ACP: No stored session_id found for conversation_id={}",
            conversation_id
        );
    }

    let session_id = if let Some(session_id) = session_id {
        session_id
    } else {
        info!("ACP: Creating session...");
        let session_response = cx
            .send_request(
                acp::NewSessionRequest::new(acp_config.working_directory.clone())
                    .mcp_servers(acp_mcp_servers.clone()),
            )
            .block_task()
            .await;

        let session_response = match session_response {
            Ok(response) => response,
            Err(error) => {
                let err_msg = format!("ACP new_session failed: {error:?}");
                error!("ACP: {}", err_msg);
                fail_connected_startup!(err_msg);
            }
        };
        if session_response.config_options.is_some() {
            initial_config_options = session_response.config_options.clone();
        }
        let session_id = session_response.session_id.to_string();
        info!("ACP: Session created, session_id={:?}", session_id);

        if let Err(error) = client_handle.persist_session_id(&session_id, &acp_config.directory_scope).await {
            let err_msg = format!("ACP failed to persist session id: {error}");
            error!("ACP: {}", err_msg);
            fail_connected_startup!(err_msg);
        }
        session_id
    };

    startup_failure_stage = AgentFailureStage::Configuration;
    if let Err(error) = apply_initial_session_config_override(
        &cx,
        &session_id,
        &mut initial_config_options,
        "model",
        acp_config.model.as_deref(),
    )
    .await
    {
        error!(conversation_id, session_id, error = %error, "ACP initial model override failed");
        fail_connected_startup!(error);
    }
    if let Err(error) = apply_initial_session_config_override(
        &cx,
        &session_id,
        &mut initial_config_options,
        "thought_level",
        acp_config.thought_level.as_deref(),
    )
    .await
    {
        error!(conversation_id, session_id, error = %error, "ACP initial thought-level override failed");
        fail_connected_startup!(error);
    }

    client_handle
        .set_session_bootstrap(
            &session_id,
            init_response.agent_capabilities.load_session,
            session_resume_supported,
            restored_session_method,
            &agent_prompt_capabilities,
            initial_config_options.as_deref(),
        )
        .await;

    if let Some(model_id) =
        get_claude_model_override(&acp_config.cli_command, &acp_config.env_vars)
    {
        if let Some(model_config) = initial_config_options.as_deref().and_then(|options| {
            options.iter().find(|option| {
                matches!(
                    option.category.as_ref(),
                    Some(acp::SessionConfigOptionCategory::Model)
                )
            })
        }) {
            info!(
                "ACP: Applying Claude model override through config option {}={}",
                model_config.id, model_id
            );
            let set_model_result = cx
                .send_request(acp::SetSessionConfigOptionRequest::new(
                    session_id.clone(),
                    model_config.id.clone(),
                    model_id.as_str(),
                ))
                .block_task()
                .await;

            let response_payload = match set_model_result {
                Ok(response_payload) => response_payload,
                Err(error) => {
                    let err_msg = format!(
                        "ACP set_session_config_option failed for Claude model '{}': {:?}",
                        model_id, error
                    );
                    error!("ACP: {}", err_msg);
                    fail_connected_startup!(err_msg);
                }
            };

            let state = client_handle
                .update_session_state(|snapshot| {
                    apply_config_options_to_snapshot(
                        snapshot,
                        Some(&response_payload.config_options),
                    );
                })
                .await;
            client_handle.publish_session_state(state).await;
            info!("ACP: Claude model override applied: {}", model_id);
        } else {
            warn!(
                "ACP Claude model override ignored because agent did not expose a model config option"
            );
        }
    }

    for response in startup_responses.drain(..) {
        let _ = response.send(Ok(()));
    }

    let history_fallback_prompt = if should_build_history_fallback {
        build_acp_history_prompt(&app_handle, conversation_id)
    } else {
        None
    };

    let mut prompt_queue = if let Some((message_id, prompt, attachments, window)) = first_prompt {
        VecDeque::from([(message_id, prompt, attachments, window, history_fallback_prompt)])
    } else {
        VecDeque::new()
    };
    let supports_steering = init_response.meta.as_ref().and_then(|meta| meta.get("steering"))
        .and_then(|steering| steering.get("supported")).and_then(JsonValue::as_bool) == Some(true);
    let mut steerable_turn = None;
    let mut active_prompt: Option<oneshot::Receiver<Result<bool, AppError>>> = None;
    let mut active_mcp_prompt = None;
    let mut instructions_pending = true;
    let mut agent_closed_connection = false;

    loop {
        if active_prompt.is_none() {
            if let Some((message_id, prompt, attachments, window, history_prefix)) = prompt_queue.pop_front()
            {
                active_mcp_prompt = Some(mcp_scope.begin_prompt(message_id).map_err(AppError::UnknownError)?);
                steerable_turn = supports_steering.then_some(message_id);
                client_handle.set_active_prompt(true, steerable_turn).await;
                let visible = crate::utils::turn_context::visible(&prompt);
                let command = visible.split_whitespace().next().and_then(|word| word.strip_prefix('/'))
                    .is_some_and(|name| !name.is_empty() && name.chars().all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-')));
                let instructions = if command {
                    if visible.trim() == "/compact" { instructions_pending = true; }
                    None
                } else if std::mem::take(&mut instructions_pending) {
                    acp_config.butler_instructions.clone()
                } else { None };
                let cx_prompt = cx.clone();
                let client_handle_clone = client_handle.clone();
                let session_id_clone = session_id.clone();
                let prompt_capabilities = agent_prompt_capabilities.clone();
                let (done_tx, done_rx) = oneshot::channel();
                cx.spawn(async move {
                    let result = process_acp_prompt(
                        &client_handle_clone,
                        &cx_prompt,
                        &session_id_clone,
                        conversation_id,
                        message_id,
                        prompt,
                        attachments,
                        prompt_capabilities,
                        window,
                        history_prefix,
                        instructions,
                    )
                    .await;
                    let _ = done_tx.send(result);
                    Ok(())
                })
                .map_err(|error| {
                    AppError::UnknownError(format!("ACP failed to spawn prompt task: {error:?}"))
                })?;
                active_prompt = Some(done_rx);
                continue;
            }

            if receiver.is_closed() {
                break;
            }
        }

        if let Some(prompt_done) = active_prompt.as_mut() {
            tokio::select! {
                maybe_command = receiver.recv() => {
                    match maybe_command {
                        Some(AcpSessionCommand::Prompt { message_id, prompt, attachments, window }) => {
                            prompt_queue.push_back((message_id, prompt, attachments, window, None));
                        }
                        Some(AcpSessionCommand::Start { response, .. }) => {
                            let _ = response.send(Ok(()));
                        }
                        Some(AcpSessionCommand::Steer { turn, text, response }) => {
                            if steerable_turn.is_none() || turn.parse::<i64>().ok() != steerable_turn {
                                let _ = response.send(Err("ACP turn cannot accept steering".into()));
                                continue;
                            }
                            let params = serde_json::json!({"sessionId":session_id, "prompt":[{"type":"text","text":text}],
                                "_meta":{"steering":{"idleBehavior":"promptRequired"}}});
                            let request = agent_client_protocol::UntypedMessage::new("_session/steering", &params)
                                .map_err(|e| AppError::ProviderError(e.to_string()))?;
                            let pending = cx.send_request(request);
                            cx.spawn(async move {
                                let result = pending.block_task().await.map_err(|e| e.to_string())
                                    .and_then(|result| acp_steer_result(&result["outcome"]));
                                let _ = response.send(result);
                                Ok(())
                            }).map_err(|e| AppError::UnknownError(e.to_string()))?;
                        }
                        Some(AcpSessionCommand::CancelCurrentPrompt { response }) => {
                            steerable_turn = None;
                            mcp_scope.cancel_prompt();
                            prompt_queue.clear();
                            if let Some(permission_state) = app_handle.try_state::<AcpPermissionState>() {
                                let resolutions =
                                    permission_state.cancel_requests_for_scope(&request_scope).await;
                                notify_cancelled_acp_permission_requests(&app_handle, resolutions).await;
                            }
                            if let Some(elicitation_state) = app_handle.try_state::<AcpElicitationState>() {
                                let resolutions =
                                    elicitation_state.cancel_requests_for_scope(&request_scope).await;
                                notify_cancelled_acp_elicitation_requests(&app_handle, resolutions).await;
                            }
                            let result = cx
                                .send_notification(acp::CancelNotification::new(session_id.clone()))
                                .map_err(|error| format!("ACP cancel notification send failed: {error:?}"));
                            let _ = response.send(result);
                        }
                        Some(AcpSessionCommand::SetConfigOption { config_id, value, response }) => {
                            let result = cx
                                .send_request(acp::SetSessionConfigOptionRequest::new(
                                    session_id.clone(),
                                    config_id.clone(),
                                    value.as_str(),
                                ))
                                .block_task()
                                .await
                                .map_err(|error| format!("ACP set_session_config_option failed: {error:?}"));
                            match result {
                                Ok(response_payload) => {
                                    let state = client_handle
                                        .update_session_state(|snapshot| {
                                            apply_config_options_to_snapshot(
                                                snapshot,
                                                Some(&response_payload.config_options),
                                            );
                                        })
                                        .await;
                                    client_handle.publish_session_state(state).await;
                                    let _ = response.send(Ok(()));
                                }
                                Err(error) => {
                                    let _ = response.send(Err(error));
                                }
                            }
                        }
                        None => {}
                    }
                }
                prompt_result = prompt_done => {
                    drop(active_mcp_prompt.take());
                    steerable_turn = None;
                    client_handle.set_active_prompt(false, None).await;
                    active_prompt = None;
                    match prompt_result {
                        Ok(Ok(succeeded)) => {
                            let window = client_handle.window.lock().await.clone();
                            crate::api::ai_api::native_queue::finish_turn(&app_handle, &window, conversation_id, &client_handle.run_id, succeeded).await;
                        }
                        Ok(Err(error)) => {
                            client_handle.send_error_event(&error.to_string()).await;
                            return Err(error);
                        }
                        Err(error) => {
                            let detail = format!("ACP prompt task terminated before returning its result: {error}");
                            client_handle.send_error_event_at_stage(&detail, AgentFailureStage::Process).await;
                            return Err(AppError::UnknownError(detail));
                        }
                    }
                }
                _ = cx.incoming_closed() => {
                    let err_msg = "ACP agent closed the connection unexpectedly during an active prompt (process exited or crashed)".to_string();
                    error!("ACP: {}", err_msg);
                    client_handle
                        .finish_unfinished_tool_calls("failed", Some(&err_msg))
                        .await;
                    client_handle.send_error_event(&err_msg).await;
                    return Err(AppError::UnknownError(err_msg));
                }
            }
        } else {
            tokio::select! {
                maybe_command = receiver.recv() => {
                    match maybe_command {
                        Some(AcpSessionCommand::Prompt { message_id, prompt, attachments, window }) => {
                            prompt_queue.push_back((message_id, prompt, attachments, window, None));
                        }
                        Some(AcpSessionCommand::Start { response, .. }) => {
                            let _ = response.send(Ok(()));
                        }
                        Some(AcpSessionCommand::Steer { response, .. }) => {
                            let _ = response.send(Err("ACP turn already ended".into()));
                        }
                        Some(AcpSessionCommand::CancelCurrentPrompt { response }) => {
                            let _ = response.send(Ok(()));
                        }
                        Some(AcpSessionCommand::SetConfigOption { config_id, value, response }) => {
                            let result = cx
                                .send_request(acp::SetSessionConfigOptionRequest::new(
                                    session_id.clone(),
                                    config_id.clone(),
                                    value.as_str(),
                                ))
                                .block_task()
                                .await
                                .map_err(|error| format!("ACP set_session_config_option failed: {error:?}"));
                            match result {
                                Ok(response_payload) => {
                                    let state = client_handle
                                        .update_session_state(|snapshot| {
                                            apply_config_options_to_snapshot(
                                                snapshot,
                                                Some(&response_payload.config_options),
                                            );
                                        })
                                        .await;
                                    client_handle.publish_session_state(state).await;
                                    let _ = response.send(Ok(()));
                                }
                                Err(error) => {
                                    let _ = response.send(Err(error));
                                }
                            }
                        }
                        None => break,
                    }
                }
                _ = cx.incoming_closed() => {
                    info!("ACP: agent closed the connection while idle");
                    agent_closed_connection = true;
                    break;
                }
            }
        }
    }

    // 优雅关闭：agent 声明支持 session/close 且连接仍存活时，
    // 在会话任务退出（空闲释放/对话切换等）前通知 agent 清理会话状态。
    // 失败不阻断退出，进程仍由外层统一 kill。
    if agent_closed_connection {
        info!("ACP: skip session/close because the agent already closed the connection");
    } else if session_close_supported {
        info!(
            "ACP: sending session/close before shutdown (conversation_id={}, session_id={})",
            conversation_id, session_id
        );
        let close_result = tokio::time::timeout(
            Duration::from_secs(5),
            cx.send_request(acp::CloseSessionRequest::new(session_id.clone())).block_task(),
        )
        .await;
        match close_result {
            Ok(Ok(_)) => {
                info!("ACP: session/close succeeded (session_id={})", session_id);
            }
            Ok(Err(error)) => {
                warn!("ACP: session/close failed: {error:?}");
            }
            Err(_) => {
                warn!("ACP: session/close timed out after 5 seconds");
            }
        }
    }

    Ok(())
}

/// 删除对话时调度 agent 会话清理：
/// 1. 结束 ACP、Codex、Claude Code 的本地运行实例
/// 2. ACP 按能力调用 session/delete
/// 3. 删除全部 agent_kind 的本地 session 映射
///
/// 任何一步失败只记录日志，不影响本地对话删除。
pub fn schedule_acp_session_delete(app_handle: &tauri::AppHandle, conversation_id: i64) {
    tauri::async_runtime::spawn(prepare_session_cleanup(app_handle, conversation_id));
}

/// 只释放本地进程，切换助手类型后仍保留历史会话的协议标识。
pub(crate) async fn release_live_conversation(app_handle: &tauri::AppHandle, conversation_id: i64) {
    app_handle.state::<crate::AcpSessionState>().sessions.lock().await.remove(&conversation_id);
    if let Some(entry) = app_handle.state::<crate::CodexSessionState>().sessions.lock().await.remove(&conversation_id) {
        entry.handle.shutdown("释放已结束会话的本地 Codex 进程".into());
    }
    app_handle.state::<crate::ClaudeSessionState>().sessions.lock().await.remove(&conversation_id);
    super::agent_driver::native_agents::release_conversation(conversation_id).await;
}

/// 删除事务前读取会话绑定，提交成功后再释放实例。
pub(crate) fn prepare_session_cleanup(app_handle: &tauri::AppHandle, conversation_id: i64) -> impl std::future::Future<Output = ()> + Send + 'static {
    let stored_session_id = match ConversationDatabase::new(app_handle) {
        Ok(db) => match db.get_acp_session_id(conversation_id) {
            Ok(value) => value,
            Err(error) => {
                warn!(
                    conversation_id,
                    error = %error,
                    "ACP: session delete skipped, failed to read stored session id"
                );
                None
            }
        },
        Err(error) => {
            warn!(
                conversation_id,
                error = %error,
                "ACP: session delete skipped, failed to open conversation database"
            );
            None
        }
    };
    let acp_delete_config = stored_session_id.as_ref().and_then(|_| {
        match prepare_acp_session_delete_config(app_handle, conversation_id) {
            Ok(config) => Some(config),
            Err(error) => {
                warn!(
                    conversation_id,
                    error = %error,
                    "ACP: failed to snapshot session delete config before conversation deletion"
                );
                None
            }
        }
    });

    let app_handle = app_handle.clone();
    async move {
        release_live_conversation(&app_handle, conversation_id).await;

        if let (Some(session_id), Some(acp_config)) = (stored_session_id, acp_delete_config) {
            if let Err(error) = run_acp_session_delete(
                &app_handle,
                conversation_id,
                &session_id,
                acp_config,
            )
            .await
            {
                warn!(
                    conversation_id,
                    session_id = %session_id,
                    error = %error,
                    "ACP: agent-side session/delete failed; local cleanup continues"
                );
            }
        }

        match ConversationDatabase::new(&app_handle) {
            Ok(db) => {
                for agent_kind in ["acp", "codex_app_server", "claude_sdk", "pi", "cursor", "opencode", "kiro", "antigravity"] {
                    if let Err(error) = db.delete_agent_session_id(conversation_id, agent_kind) {
                        warn!(
                            conversation_id,
                            agent_kind,
                            error = %error,
                            "Agent: failed to delete stored session id"
                        );
                    }
                }
            }
            Err(error) => {
                warn!(
                    conversation_id,
                    error = %error,
                    "ACP: failed to open conversation database for session id cleanup"
                );
            }
        }
    }
}

fn prepare_acp_session_delete_config(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
) -> Result<AcpConfig, AppError> {
    let conversation_db = ConversationDatabase::new(app_handle)?;
    let conversation = conversation_db
        .conversation_repo()?
        .read(conversation_id)?
        .ok_or_else(|| AppError::UnknownError(format!("conversation {conversation_id} not found")))?;
    let assistant_id = conversation.assistant_id.ok_or_else(|| {
        AppError::UnknownError(format!("conversation {conversation_id} has no assistant"))
    })?;
    let assistant_db = AssistantDatabase::new(app_handle)?;
    let assistant = assistant_db.get_assistant(assistant_id)?;
    if assistant.assistant_type != Some(4) {
        return Err(AppError::UnknownError(format!(
            "assistant {assistant_id} is not an ACP assistant"
        )));
    }
    let model_configs = assistant_db.get_assistant_model_configs(assistant_id)?;
    let assistant_models = assistant_db.get_assistant_model(assistant_id)?;
    let provider_id = resolve_acp_provider_id(&assistant_models, &model_configs)
        .ok_or_else(|| AppError::UnknownError("ACP assistant has no provider configured".into()))?;
    let llm_db = LLMDatabase::new(app_handle)?;
    let provider_configs = llm_db.get_llm_provider_config(provider_id)?;
    extract_acp_config(&model_configs, &provider_configs)
}

/// 启动一次性 agent 进程执行 session/delete（能力门控），完成后尽量 session/close 并退出。
async fn run_acp_session_delete(
    _app_handle: &tauri::AppHandle,
    conversation_id: i64,
    session_id: &str,
    acp_config: AcpConfig,
) -> Result<(), AppError> {
    let resolved_cli_command = resolve_acp_cli_path(&acp_config.cli_command, &acp_config.env_vars).await
        .map_err(AppError::UnknownError)?;
    let launch_plan = build_acp_launch_plan(
        &acp_config.cli_command,
        &resolved_cli_command,
        &acp_config.additional_args,
        &acp_config.env_vars,
    );

    let mut cmd = Command::from(launch_plan.command(&acp_config.env_vars));
    cmd.current_dir(&acp_config.working_directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|error| {
        AppError::UnknownError(format!(
            "failed to spawn ACP process '{}' for session/delete: {error}",
            acp_config.cli_command
        ))
    })?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| AppError::UnknownError("failed to open stdin for ACP process".into()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| AppError::UnknownError("failed to open stdout for ACP process".into()))?;

    let session_id_owned = session_id.to_string();
    let connect_result = agent_client_protocol::Client
        .builder()
        .name("AIPP")
        .connect_with(
            agent_client_protocol::ByteStreams::new(stdin.compat_write(), stdout.compat()),
            async move |cx| {
                let to_acp_error = |message: String| {
                    agent_client_protocol::Error::internal_error()
                        .data(serde_json::Value::String(message))
                };

                let init_response = tokio::time::timeout(
                    Duration::from_secs(15),
                    cx.send_request(
                        acp::InitializeRequest::new(ProtocolVersion::V1)
                            .client_info(acp::Implementation::new("AIPP", "0.4.3")),
                    )
                    .block_task(),
                )
                .await
                .map_err(|_| to_acp_error("initialize timed out after 15 seconds".to_string()))?
                .map_err(|error| to_acp_error(format!("initialize failed: {error:?}")))?;

                if init_response
                    .agent_capabilities
                    .session_capabilities
                    .delete
                    .is_none()
                {
                    info!(
                        conversation_id,
                        session_id = %session_id_owned,
                        "ACP: agent does not support session/delete; skipping agent-side cleanup"
                    );
                    return Ok(());
                }

                tokio::time::timeout(
                    Duration::from_secs(15),
                    cx.send_request(acp::DeleteSessionRequest::new(session_id_owned.clone()))
                        .block_task(),
                )
                .await
                .map_err(|_| to_acp_error("session/delete timed out after 15 seconds".to_string()))?
                .map_err(|error| to_acp_error(format!("session/delete failed: {error:?}")))?;
                info!(
                    conversation_id,
                    session_id = %session_id_owned,
                    "ACP: agent-side session/delete succeeded"
                );

                if init_response
                    .agent_capabilities
                    .session_capabilities
                    .close
                    .is_some()
                {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(5),
                        cx.send_request(acp::CloseSessionRequest::new(session_id_owned.clone()))
                            .block_task(),
                    )
                    .await;
                }
                Ok(())
            },
        )
        .await;

    let _ = child.kill().await;

    connect_result.map_err(|error| {
        AppError::UnknownError(format!("ACP session/delete connection failed: {error:?}"))
    })
}

#[tauri::command]
pub async fn get_acp_session_state(
    app_handle: tauri::AppHandle,
    conversation_id: i64,
) -> Result<Option<serde_json::Value>, String> {
    use super::agent_driver::{lifecycle, registry};
    let Some(session) = lifecycle::lookup_session(&app_handle, conversation_id)
        .await.map_err(|error| error.to_string())? else { return Ok(None); };
    let driver = registry::registry().driver(session.handle.metadata().id)
        .map_err(|error| error.to_string())?;
    let capabilities = driver.session_capabilities(&session.snapshot)
        .map_err(|error| error.to_string())?;
    capabilities.attach_to_snapshot(session.snapshot).map(Some).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn get_agent_next_permissions(app_handle: tauri::AppHandle, conversation_id: i64, driver: String, session_id: String)
    -> Result<super::agent_driver::next_permissions::Selections, AppError>
{
    super::agent_driver::next_permissions::read(&ConversationDatabase::new(&app_handle)?.get_connection()?,
        conversation_id, &driver, None, Some(&session_id))
}

#[tauri::command]
pub async fn set_acp_session_config_option(
    app_handle: tauri::AppHandle,
    conversation_id: i64,
    config_id: String,
    value: String,
    expected_session_id: Option<String>,
    expected_driver: Option<String>,
) -> Result<(), String> {
    use super::agent_driver::{lifecycle, next_permissions, registry};
    let _gate = lifecycle::lock_conversation(&app_handle, conversation_id).await.map_err(|e| e.to_string())?;
    let session = lifecycle::lookup_session(&app_handle, conversation_id)
        .await.map_err(|error| error.to_string())?
        .ok_or_else(|| "Agent session not found".to_string())?;
    let driver = registry::registry().driver(session.handle.metadata().id)
        .map_err(|error| error.to_string())?;
    driver.capabilities()
        .require_operation(super::agent_driver::capabilities::AgentOperation::SetConfigOption)
        .map_err(|error| error.to_string())?;
    let kind = session.handle.metadata().id;
    let native_id = session.snapshot["session_id"].as_str();
    if expected_driver.as_deref().is_some_and(|id| id != kind)
        || expected_session_id.as_deref().is_some_and(|id| Some(id) != native_id) {
        return Err("会话已经切换，请在当前会话重新选择".into());
    }
    let option = session.snapshot["config_options"].as_array().and_then(|items| items.iter().find(|o| o["id"] == config_id));
    if next_permissions::deferred(kind, &config_id, option.unwrap_or(&serde_json::Value::Null)) {
        if !option.and_then(|o| o["options"].as_array()).is_some_and(|choices| choices.iter().any(|c| c["value"] == value)) {
            return Err(format!("{kind} 当前会话没有提供权限选项 {config_id}={value}"));
        }
        let conversation_kind = crate::mcp::butler_tools::conversation_kind(&app_handle, Some(conversation_id)).map_err(|e| e.to_string())?;
        if super::agent_driver::unattended::UnattendedKind::of(&conversation_kind).is_some() {
            return Err("后台运行的权限由无人值守审核控制".into());
        }
        let provider = session.binding.as_ref().ok_or("权限选择缺少提供商实例")?.provider_id;
        let native_id = native_id.ok_or("权限选择缺少原生会话编号")?;
        let applied_live = kind == super::claude_sdk::CLAUDE_SDK_API_TYPE && config_id == "permission_mode";
        if applied_live {
            session.handle.set_config_option(config_id.clone(), value.clone()).await.map_err(|error| error.to_string())?;
        }
        ConversationDatabase::new(&app_handle).map_err(AppError::from).and_then(|db| db.with_write_connection(|conn|
            next_permissions::save(conn, conversation_id, kind, provider, native_id, &config_id, &value)
        )).map_err(|e| if applied_live {
            format!("当前 Claude Code 会话已切换，但保存后续消息的权限选择失败：{e}")
        } else { e.to_string() })?;
        let _ = tauri::Emitter::emit(&app_handle, "agent-next-permissions-changed", conversation_id);
        return Ok(());
    }
    // The actor remains authoritative for current catalogs, aliases and opaque
    // extension options; a discovery snapshot can become stale before dispatch.
    session.handle.set_config_option(config_id, value).await.map_err(|error| error.to_string())
}

/// Extract ACP configuration from assistant_model_config and llm_provider_config
///
/// Configuration priority:
/// 1. assistant_model_config (assistant-level override)
/// 2. llm_provider_config (provider-level default)
/// 3. hardcoded default
pub fn extract_acp_config(
    model_configs: &[AssistantModelConfig],
    provider_configs: &[LLMProviderConfig],
) -> Result<AcpConfig, AppError> {
    extract_acp_config_with_auth(model_configs, provider_configs, true)
}

/// The adapter's initialize handshake works before login. Apply any existing environment
/// settings while allowing installation detection before the auth settings file is created.
pub(crate) fn acp_installation_environment(provider_configs: &[LLMProviderConfig]) -> Result<HashMap<String, String>, AppError> {
    extract_acp_config_with_auth(&[], provider_configs, false).map(|config| config.env_vars)
}

fn extract_acp_config_with_auth(
    model_configs: &[AssistantModelConfig],
    provider_configs: &[LLMProviderConfig],
    require_auth: bool,
) -> Result<AcpConfig, AppError> {
    // Helper to get value from provider_configs
    let get_provider_config = |name: &str| -> Option<String> {
        provider_configs
            .iter()
            .find(|c| c.name == name)
            .and_then(|c| {
                let value = c.value.trim();
                (!value.is_empty()).then(|| value.to_string())
            })
    };

    // Helper to get value from model_configs
    let get_model_config = |name: &str| -> Option<String> {
        model_configs
            .iter()
            .find(|c| c.name == name)
            .and_then(|c| c.value.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    // 获取 CLI 命令
    // 只从 llm_provider_config 获取，因为这是提供商级别的配置
    // 注意：不同的 agent 需要不同的命令：
    // - Claude Code: 需要安装 @zed-industries/claude-code-acp，命令是 "claude-code-acp"
    // - Gemini: 原生支持 ACP，命令是 "gemini"
    // - Kimi Code CLI: 原生支持 ACP，命令是 "kimi"（启动时自动附加 acp 子命令）
    // - DeepSeek Harness: 需要安装 dsh-acp-server，命令是 "dsh-acp-server"
    let cli_command = get_provider_config("acp_cli_command").ok_or_else(|| {
        AppError::UnknownError(
            "当前 ACP 助手没有拿到有效的 provider CLI 配置：请先在助手配置里选择 ACP 提供商，再到模型提供商配置里选择 claude-code-acp、gemini 或其他 ACP CLI"
                .to_string(),
        )
    })?;

    debug!("ACP: cli_command from provider_config: {:?}", get_provider_config("acp_cli_command"));
    debug!("ACP: final cli_command: {}", cli_command);

    let claude_auth_mode = resolve_claude_auth_mode(
        &cli_command,
        get_model_config("acp_claude_auth_mode")
            .or_else(|| get_provider_config("acp_claude_auth_mode")),
        provider_configs,
        model_configs,
    );

    // 获取工作目录
    // 优先级: assistant_model_config > llm_provider_config > home_dir
    let working_directory = super::working_directory::from_configs(model_configs, provider_configs, true)?;

    // 收集环境变量
    // 从两个配置源收集，model_config 优先级更高
    let mut env_vars = HashMap::new();
    // 先从 provider_configs 收集
    for config in provider_configs {
        if config.name == "acp_claude_env_vars" {
            if claude_auth_mode.as_deref() == Some(CLAUDE_ENV_AUTH_MODE) {
                merge_acp_env_blob(&mut env_vars, &config.value);
            }
            continue;
        }

        if config.name == "acp_env_vars" {
            merge_acp_env_blob(&mut env_vars, &config.value);
            continue;
        }

        if let Some(key) = config.name.strip_prefix("acp_env_") {
            insert_cli_env(&mut env_vars, &key.to_uppercase(), config.value.clone());
        }
    }

    // 再从 model_configs 收集（会覆盖 provider 的同名配置）
    for config in model_configs {
        if config.name == "acp_claude_env_vars" {
            if claude_auth_mode.as_deref() == Some(CLAUDE_ENV_AUTH_MODE) {
                if let Some(value) = &config.value {
                    merge_acp_env_blob(&mut env_vars, value);
                }
            }
            continue;
        }

        if config.name == "acp_env_vars" {
            if let Some(value) = &config.value {
                merge_acp_env_blob(&mut env_vars, value);
            }
            continue;
        }

        if let Some(key) = config.name.strip_prefix("acp_env_") {
            if let Some(value) = &config.value {
                insert_cli_env(&mut env_vars, &key.to_uppercase(), value.clone());
            }
        }
    }

    if let Some(variable) = crate::api::local_agent_dirs::variable(&cli_command) {
        crate::api::local_agent_dirs::apply(&mut env_vars, provider_configs, &[variable])?;
    }
    if claude_auth_mode.as_deref() == Some(CLAUDE_SETTINGS_AUTH_MODE) {
        let dir = env_vars.get("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()).map(PathBuf::from)
            .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()).map(PathBuf::from))
            .or_else(|| dirs::home_dir().map(|p| p.join(".claude")))
            .ok_or_else(|| AppError::UnknownError("无法确定 Claude 配置目录".to_string()))?;
        let mut settings_env = load_claude_settings_env_vars_from_path(&dir.join("settings.json"), require_auth)?;
        // Explicit provider and assistant environment entries keep priority over settings.json.
        for (key, value) in env_vars {
            insert_cli_env(&mut settings_env, &key, value);
        }
        env_vars = settings_env;
    }

    // 获取额外参数：assistant_model_config > llm_provider_config > empty
    let additional_args = get_model_config("acp_additional_args")
        .or_else(|| get_provider_config("acp_additional_args"))
        .map(|args| args.split_whitespace().map(|s| s.to_string()).collect())
        .unwrap_or_default();
    // Log the extracted configuration for debugging
    info!(
        "extract_acp_config: cli_command='{}', working_directory='{}', env_vars={}, additional_args={:?}, claude_auth_mode={:?}",
        cli_command,
        working_directory.display(),
        env_vars.len(),
        additional_args,
        claude_auth_mode
    );

    let mut config = AcpConfig {
        instance_id: None,
        directory_scope: crate::api::local_agent_dirs::session_scope(provider_configs, &env_vars, crate::api::local_agent_dirs::variable(&cli_command).as_slice()),
        cli_command,
        working_directory,
        env_vars,
        additional_args,
        model: None,
        thought_level: get_model_config("reasoning_effort"),
        butler_instructions: None,
        selected_mcp_tools_payload: "[]".to_string(),
        session_signature: String::new(),
    };
    config.session_signature = acp_config_signature(&config);

    Ok(config)
}

#[cfg(test)]
mod tests {
    #[test]
    fn acp_only_consumes_steering_claimed_by_the_agent() {
        for outcome in ["injected", "startedNewTurn"] {
            assert!(super::acp_steer_result(&serde_json::json!(outcome)).is_ok());
        }
        for outcome in ["promptRequired", "failed", "unknown"] {
            assert!(super::acp_steer_result(&serde_json::json!(outcome)).is_err());
        }
        assert!(super::acp_steer_result(&serde_json::Value::Null).is_err());
    }

    use super::{
        acp_tool_status_to_aipp_status, acp_tool_update_status_to_aipp_status,
        acp_config_signature, append_buffered_content, apply_initial_session_config_override,
        apply_network_proxy_to_env_vars, build_acp_manual_mcp_servers_from_parts,
        build_acp_launch_plan, build_prompt_to_send, extract_acp_config, extract_content_text,
        get_claude_model_override,
        load_claude_settings_env_vars_from_path, session_config_option_payload,
        merge_acp_usage_metadata, normalize_acp_usage, summarize_acp_prompt_usage, AcpPromptUsageSummary,
        AcpElicitationDecision, AcpElicitationState,
        AcpPermissionDecision, AcpPermissionRequestEvent, AcpPermissionState, AcpSessionEntry,
        AcpSessionHandle,
        json_to_acp_elicitation_value,
    };
    use crate::db::assistant_db::AssistantModelConfig;
    use crate::db::llm_db::LLMProviderConfig;
    use agent_client_protocol::schema::v1 as acp;
    use agent_client_protocol::schema::ProtocolVersion;
    use agent_client_protocol::{Channel, ConnectionTo, Responder};
    use std::collections::HashMap;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;
    use tempfile::NamedTempFile;
    use tokio::sync::{mpsc, oneshot, Notify};
    use tokio::time::{timeout, Duration};

    fn provider_config(name: &str, value: &str) -> LLMProviderConfig {
        LLMProviderConfig {
            id: 0,
            name: name.to_string(),
            llm_provider_id: 1,
            value: value.to_string(),
            append_location: "header".to_string(),
            is_addition: false,
        }
    }

    fn model_config(name: &str, value: &str) -> AssistantModelConfig {
        AssistantModelConfig {
            id: 0,
            assistant_id: 1,
            assistant_model_id: 1,
            name: name.to_string(),
            value: Some(value.to_string()),
            value_type: "string".to_string(),
        }
    }

    #[derive(Clone)]
    struct FakeStreamingAgent {
        prompt_started: Arc<Notify>,
        release_prompt: Arc<Notify>,
        prompts_received: Arc<Mutex<Vec<(acp::SessionId, Vec<acp::ContentBlock>)>>>,
    }

    impl FakeStreamingAgent {
        fn new() -> Self {
            Self {
                prompt_started: Arc::new(Notify::new()),
                release_prompt: Arc::new(Notify::new()),
                prompts_received: Arc::new(Mutex::new(Vec::new())),
            }
        }
    }

    #[derive(Clone)]
    struct RecordingClient {
        session_notifications: Arc<Mutex<Vec<acp::SessionNotification>>>,
    }

    impl RecordingClient {
        fn new() -> Self {
            Self { session_notifications: Arc::new(Mutex::new(Vec::new())) }
        }
    }

    /// v2 SDK 下不再需要 `impl acp::Client/Agent` trait：
    /// 测试直接用 builder 回调注册 initialize/new_session/prompt 处理器，
    /// 并通过 `Channel::duplex()` 建立内存连接对。
    fn spawn_fake_agent(
        fake_agent: FakeStreamingAgent,
        agent_channel: Channel,
    ) -> tokio::task::JoinHandle<Result<(), agent_client_protocol::Error>> {
        tokio::spawn(async move {
            let prompt_agent = fake_agent.clone();
            agent_client_protocol::Agent
                .builder()
                .name("fake-acp-agent")
                .on_receive_request(
                    async move |request: acp::InitializeRequest,
                                responder: Responder<acp::InitializeResponse>,
                                _cx| {
                        responder.respond(acp::InitializeResponse::new(request.protocol_version))
                    },
                    agent_client_protocol::on_receive_request!(),
                )
                .on_receive_request(
                    async move |_request: acp::NewSessionRequest,
                                responder: Responder<acp::NewSessionResponse>,
                                _cx| {
                        responder.respond(acp::NewSessionResponse::new("test-session"))
                    },
                    agent_client_protocol::on_receive_request!(),
                )
                .on_receive_request(
                    async move |request: acp::PromptRequest,
                                responder: Responder<acp::PromptResponse>,
                                cx: ConnectionTo<agent_client_protocol::Client>| {
                        let session_id = request.session_id.clone();
                        prompt_agent
                            .prompts_received
                            .lock()
                            .unwrap()
                            .push((request.session_id, request.prompt));
                        prompt_agent.prompt_started.notify_one();
                        let release_prompt = prompt_agent.release_prompt.clone();
                        let task_cx = cx.clone();
                        // 在独立任务中先流式发送通知、再等待释放信号后响应 prompt，
                        // 模拟真实 agent “prompt 未结束时持续推送 session/update” 的行为。
                        cx.spawn(async move {
                            for update in [
                                acp::SessionUpdate::AgentThoughtChunk(acp::ContentChunk::new(
                                    "thinking ".into(),
                                )),
                                acp::SessionUpdate::AgentMessageChunk(acp::ContentChunk::new(
                                    "Hello ".into(),
                                )),
                                acp::SessionUpdate::AgentMessageChunk(acp::ContentChunk::new(
                                    "world".into(),
                                )),
                            ] {
                                task_cx.send_notification(acp::SessionNotification::new(
                                    session_id.clone(),
                                    update,
                                ))?;
                            }
                            release_prompt.notified().await;
                            let _ =
                                responder.respond(acp::PromptResponse::new(acp::StopReason::EndTurn));
                            Ok(())
                        })
                    },
                    agent_client_protocol::on_receive_request!(),
                )
                .connect_with(agent_channel, async move |cx| {
                    cx.incoming_closed().await;
                    Ok(())
                })
                .await
        })
    }

    #[test]
    fn extract_acp_config_parses_multiline_env_blob_and_model_overrides() {
        let provider_configs = vec![
            provider_config("acp_cli_command", "gemini"),
            provider_config("acp_env_vars", "FOO=provider\nSHARED=provider"),
        ];
        let model_configs =
            vec![model_config("acp_env_vars", "BAR=model\nSHARED=model\n# COMMENT\nINVALID")];

        let config = extract_acp_config(&model_configs, &provider_configs).unwrap();

        assert_eq!(config.env_vars.get("FOO"), Some(&"provider".to_string()));
        assert_eq!(config.env_vars.get("BAR"), Some(&"model".to_string()));
        assert_eq!(config.env_vars.get("SHARED"), Some(&"model".to_string()));
        assert!(!config.env_vars.contains_key("INVALID"));
        assert_eq!(config.selected_mcp_tools_payload, "[]");
    }

    #[test]
    fn extract_acp_config_ignores_legacy_dynamic_mcp_loading_switch() {
        let provider_configs = vec![provider_config("acp_cli_command", "gemini")];
        let model_configs = vec![model_config("dynamic_mcp_loading_enabled", "false")];

        let config = extract_acp_config(&model_configs, &provider_configs).unwrap();

        assert_eq!(config.selected_mcp_tools_payload, "[]");
        assert!(!config.session_signature.contains("dynamic_mcp"));
    }

    #[test]
    fn extract_acp_config_errors_when_cli_command_is_missing() {
        let error = extract_acp_config(&[], &[]).unwrap_err();

        assert!(
            error.to_string().contains("没有拿到有效的 provider CLI 配置"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn extract_acp_config_carries_thought_level_and_signature_changes_with_model() {
        let provider_configs = vec![provider_config("acp_cli_command", "kimi")];
        let model_configs = vec![model_config("reasoning_effort", "high")];
        let mut config = extract_acp_config(&model_configs, &provider_configs).unwrap();
        let default_signature = config.session_signature.clone();

        assert_eq!(config.thought_level.as_deref(), Some("high"));
        config.model = Some("kimi-code/k3-256k".to_string());

        assert_ne!(acp_config_signature(&config), default_signature);
    }

    #[test]
    fn session_config_option_payload_parses_kimi_model_and_thought_choices() {
        let options: Vec<acp::SessionConfigOption> = serde_json::from_value(serde_json::json!([
            {
                "type": "select",
                "id": "model",
                "name": "Model",
                "category": "model",
                "currentValue": "kimi-code/k3-256k",
                "options": [
                    {"value": "kimi-code/k3", "name": "K3"},
                    {"value": "kimi-code/k3-256k", "name": "K3-256k"}
                ]
            },
            {
                "type": "select",
                "id": "thinking",
                "name": "Thinking",
                "category": "thought_level",
                "currentValue": "high",
                "options": [
                    {"value": "low", "name": "Thinking Low"},
                    {"value": "high", "name": "Thinking High"},
                    {"value": "max", "name": "Thinking Max"}
                ]
            }
        ]))
        .unwrap();
        let payloads = options
            .iter()
            .filter_map(session_config_option_payload)
            .collect::<Vec<_>>();

        assert_eq!(payloads[0].category.as_deref(), Some("model"));
        assert_eq!(payloads[0].current_value, "kimi-code/k3-256k");
        assert_eq!(payloads[0].options[0].name, "K3");
        assert_eq!(payloads[1].category.as_deref(), Some("thought_level"));
        assert_eq!(payloads[1].options.len(), 3);
    }

    #[tokio::test]
    async fn apply_initial_session_config_override_sets_kimi_model_before_prompt() {
        let initial_options: Vec<acp::SessionConfigOption> =
            serde_json::from_value(serde_json::json!([{
                "type": "select",
                "id": "model",
                "name": "Model",
                "category": "model",
                "currentValue": "kimi-code/k3-256k",
                "options": [
                    {"value": "kimi-code/k3", "name": "K3"},
                    {"value": "kimi-code/k3-256k", "name": "K3-256k"}
                ]
            }]))
            .unwrap();
        let updated_options: Vec<acp::SessionConfigOption> =
            serde_json::from_value(serde_json::json!([{
                "type": "select",
                "id": "model",
                "name": "Model",
                "category": "model",
                "currentValue": "kimi-code/k3",
                "options": [
                    {"value": "kimi-code/k3", "name": "K3"},
                    {"value": "kimi-code/k3-256k", "name": "K3-256k"}
                ]
            }]))
            .unwrap();
        let (client_channel, agent_channel) = Channel::duplex();
        let recorded_request = Arc::new(Mutex::new(None));
        let agent_task = {
            let recorded_request = recorded_request.clone();
            tokio::spawn(async move {
                agent_client_protocol::Agent
                    .builder()
                    .name("fake-config-agent")
                    .on_receive_request(
                        move |request: acp::SetSessionConfigOptionRequest,
                              responder: Responder<acp::SetSessionConfigOptionResponse>,
                              _cx| {
                            let recorded_request = recorded_request.clone();
                            let updated_options = updated_options.clone();
                            async move {
                                *recorded_request.lock().unwrap() =
                                    Some(serde_json::to_value(&request).unwrap());
                                responder.respond(acp::SetSessionConfigOptionResponse::new(
                                    updated_options,
                                ))
                            }
                        },
                        agent_client_protocol::on_receive_request!(),
                    )
                    .connect_with(agent_channel, async move |cx| {
                        cx.incoming_closed().await;
                        Ok(())
                    })
                    .await
            })
        };
        let client_task = tokio::spawn(async move {
            agent_client_protocol::Client
                .builder()
                .name("aipp-config-test-client")
                .connect_with(client_channel, async move |cx| {
                    let mut config_options = Some(initial_options);
                    apply_initial_session_config_override(
                        &cx,
                        "test-session",
                        &mut config_options,
                        "model",
                        Some("kimi-code/k3"),
                    )
                    .await
                    .expect("model override should succeed");
                    let payload = config_options
                        .as_deref()
                        .unwrap()
                        .iter()
                        .find_map(session_config_option_payload)
                        .unwrap();
                    assert_eq!(payload.current_value, "kimi-code/k3");
                    Ok(())
                })
                .await
        });

        client_task.await.unwrap().unwrap();
        agent_task.await.unwrap().unwrap();
        let request = recorded_request.lock().unwrap().clone().unwrap();
        assert_eq!(request["sessionId"], "test-session");
        assert_eq!(request["configId"], "model");
        assert_eq!(request["value"], "kimi-code/k3");
    }

    #[test]
    fn apply_network_proxy_to_env_vars_preserves_existing_proxy_group() {
        let mut env_vars = HashMap::from([(
            "https_proxy".to_string(),
            "http://custom.example.com:8443".to_string(),
        )]);

        let injected =
            apply_network_proxy_to_env_vars(&mut env_vars, "http://proxy.example.com:8080");

        assert_eq!(injected, 4);
        assert_eq!(
            env_vars.get("https_proxy"),
            Some(&"http://custom.example.com:8443".to_string())
        );
        assert_eq!(env_vars.get("HTTP_PROXY"), Some(&"http://proxy.example.com:8080".to_string()));
        assert_eq!(env_vars.get("ALL_PROXY"), Some(&"http://proxy.example.com:8080".to_string()));
    }

    #[test]
    fn build_acp_launch_plan_uses_standard_env_for_non_node_cli() {
        let env_vars =
            HashMap::from([("HTTPS_PROXY".to_string(), "http://127.0.0.1:7897".to_string())]);
        let plan = build_acp_launch_plan(
            "gemini",
            Path::new("/tmp/gemini"),
            &["--foo".to_string()],
            &env_vars,
        );

        assert_eq!(plan.proxy_strategy, "standard-env-non-node-script");
        assert_eq!(plan.program, PathBuf::from("/tmp/gemini"));
        assert_eq!(plan.args, vec!["--foo".to_string()]);
    }

    #[test]
    fn build_acp_launch_plan_prepends_kimi_acp_subcommand() {
        let env_vars = HashMap::new();
        let plan = build_acp_launch_plan(
            "kimi",
            Path::new("/tmp/kimi"),
            &["--foo".to_string()],
            &env_vars,
        );

        assert_eq!(plan.proxy_strategy, "standard-env");
        assert_eq!(plan.program, PathBuf::from("/tmp/kimi"));
        assert_eq!(plan.args, vec!["acp".to_string(), "--foo".to_string()]);
    }

    #[test]
    fn build_acp_launch_plan_switches_non_claude_node_script_to_node_runtime() {
        let mut file = NamedTempFile::new().unwrap();
        writeln!(file, "#!/usr/bin/env node").unwrap();
        writeln!(file, "console.log('hello')").unwrap();

        let env_vars = HashMap::new();
        let plan = build_acp_launch_plan("dsh-acp-server", file.path(), &[], &env_vars);

        assert_eq!(plan.program.file_name(), Some(std::ffi::OsStr::new(if cfg!(windows) { "node.exe" } else { "node" })));
        assert!(plan.extra_env.get("NODE_USE_ENV_PROXY").is_none());
        assert_eq!(plan.proxy_strategy, "node-explicit-runtime");
        assert_eq!(plan.args.len(), 1);
        assert!(plan.args[0].contains(file.path().to_string_lossy().as_ref()));
    }

    #[test]
    fn build_acp_manual_mcp_servers_injects_stdio_tool_bridge() {
        let servers = build_acp_manual_mcp_servers_from_parts(
            PathBuf::from("Aipp.exe"),
            PathBuf::from("C:/Users/test/AppData/Roaming/aipp/db/mcp.db"),
            42,
            "127.0.0.1:12345".to_string(),
            "token-1".to_string(),
            "[{\"server_id\":7,\"server_name\":\"Search\",\"tools\":[]}]".to_string(),
        );

        assert_eq!(servers.len(), 1);
        let acp::McpServer::Stdio(server) = &servers[0] else {
            panic!("manual MCP bridge should use stdio");
        };
        assert_eq!(server.name, "AIPP MCP Tools");
        assert!(server.args.iter().any(|arg| arg == "--aipp-acp-mcp-bridge"));
        assert!(
            server
                .env
                .iter()
                .any(|env| env.name == "AIPP_ACP_CONVERSATION_ID" && env.value == "42")
        );
        assert!(server.env.iter().any(|env| {
            env.name == "AIPP_ACP_MCP_DB_PATH" && env.value.ends_with("aipp/db/mcp.db")
        }));
        assert!(server.env.iter().any(|env| {
            env.name == "AIPP_ACP_MCP_PROXY_ADDR" && env.value == "127.0.0.1:12345"
        }));
        assert!(server.env.iter().any(|env| {
            env.name == "AIPP_ACP_SELECTED_MCP_TOOLS" && env.value.contains("\"server_id\":7")
        }));
    }

    #[test]
    fn collect_native_dynamic_mcp_catalog_lists_only_loadable_non_fixed_servers() {
        use crate::api::assistant_api::{MCPServerWithTools, MCPToolInfo};
        let tool = |id: i64, name: &str| MCPToolInfo {
            id,
            name: name.into(),
            description: String::new(),
            parameters: "{}".into(),
            is_enabled: true,
            is_auto_run: false,
        };
        let servers = vec![
            MCPServerWithTools {
                id: 1,
                name: "Agent".into(),
                summary: "内置 Agent".into(),
                command: Some("aipp:agent".into()),
                is_enabled: true,
                tools: vec![tool(1, "load_mcp_server")],
            },
            MCPServerWithTools {
                id: 2,
                name: "Operation".into(),
                summary: "本机文件与命令".into(),
                command: Some("aipp:operation".into()),
                is_enabled: true,
                tools: vec![tool(2, "read_file"), tool(3, "execute_bash")],
            },
            MCPServerWithTools {
                id: 3,
                name: "Search".into(),
                summary: "联网搜索".into(),
                command: Some("aipp:search".into()),
                is_enabled: true,
                tools: vec![tool(4, "search_web")],
            },
            MCPServerWithTools {
                id: 4,
                name: "Feishu".into(),
                summary: "飞书协作".into(),
                command: None,
                is_enabled: true,
                tools: vec![tool(5, "send_message")],
            },
            MCPServerWithTools {
                id: 5,
                name: "Vault".into(),
                summary: "保险箱".into(),
                command: Some(crate::vault::tool::COMMAND.into()),
                is_enabled: true,
                tools: vec![tool(6, "vault_list")],
            },
        ];
        assert_eq!(
            super::collect_native_dynamic_mcp_catalog(&servers),
            vec![
                ("Feishu".to_string(), "飞书协作（工具：send_message）".to_string()),
                ("Search".to_string(), "联网搜索（工具：search_web）".to_string()),
            ]
        );
    }

    #[test]
    fn build_acp_launch_plan_switches_claude_node_script_to_node_runtime() {
        let mut file = NamedTempFile::new().unwrap();
        writeln!(file, "#!/usr/bin/env node").unwrap();
        writeln!(file, "console.log('hello')").unwrap();

        let env_vars =
            HashMap::from([("HTTPS_PROXY".to_string(), "http://127.0.0.1:7897".to_string())]);
        let plan = build_acp_launch_plan(
            "claude-code-acp",
            file.path(),
            &["--bar".to_string()],
            &env_vars,
        );

        assert_eq!(plan.program.file_name(), Some(std::ffi::OsStr::new(if cfg!(windows) { "node.exe" } else { "node" })));
        assert_eq!(plan.extra_env.get("NODE_USE_ENV_PROXY"), Some(&"1".to_string()));
        assert!(plan.proxy_strategy.starts_with("node-use-env-proxy"));
        assert!(plan.args.iter().any(|arg| arg == "--bar"));
        assert!(plan.args.iter().any(|arg| arg.contains(file.path().to_string_lossy().as_ref())));
    }

    #[test]
    fn build_acp_launch_plan_uses_explicit_node_runtime_without_proxy_env() {
        let mut file = NamedTempFile::new().unwrap();
        writeln!(file, "#!/usr/bin/env node").unwrap();
        writeln!(file, "console.log('hello')").unwrap();

        let env_vars = HashMap::new();
        let plan = build_acp_launch_plan("claude-code-acp", file.path(), &[], &env_vars);

        assert_eq!(plan.program.file_name(), Some(std::ffi::OsStr::new(if cfg!(windows) { "node.exe" } else { "node" })));
        assert!(plan.extra_env.get("NODE_USE_ENV_PROXY").is_none());
        assert_eq!(plan.proxy_strategy, "node-explicit-runtime");
        assert_eq!(plan.args.len(), 1);
        assert!(plan.args[0].contains(file.path().to_string_lossy().as_ref()));
    }

    #[test]
    fn load_claude_settings_env_vars_from_path_reads_env_object() {
        let mut file = NamedTempFile::new().unwrap();
        writeln!(
            file,
            "{{\"env\":{{\"ANTHROPIC_API_KEY\":\"test-key\",\"ANTHROPIC_BASE_URL\":\"https://proxy.example.com\"}}}}"
        )
        .unwrap();

        let env_vars = load_claude_settings_env_vars_from_path(file.path(), true).unwrap();

        assert_eq!(env_vars.get("ANTHROPIC_API_KEY"), Some(&"test-key".to_string()));
        assert_eq!(
            env_vars.get("ANTHROPIC_BASE_URL"),
            Some(&"https://proxy.example.com".to_string())
        );
    }

    #[test]
    fn extract_acp_config_merges_manual_claude_env_vars_when_selected() {
        let provider_configs = vec![
            provider_config("acp_cli_command", "claude-code-acp"),
            provider_config("acp_claude_auth_mode", "env_vars"),
            provider_config(
                "acp_claude_env_vars",
                "ANTHROPIC_API_KEY=provider-key\nANTHROPIC_BASE_URL=https://provider.example.com",
            ),
        ];
        let model_configs =
            vec![model_config("acp_claude_env_vars", "ANTHROPIC_API_KEY=model-key")];

        let config = extract_acp_config(&model_configs, &provider_configs).unwrap();

        assert_eq!(config.env_vars.get("ANTHROPIC_API_KEY"), Some(&"model-key".to_string()));
        assert_eq!(
            config.env_vars.get("ANTHROPIC_BASE_URL"),
            Some(&"https://provider.example.com".to_string())
        );
    }

    #[test]
    fn get_claude_model_override_returns_custom_model_only_for_claude() {
        let mut env_vars = HashMap::new();
        env_vars.insert("ANTHROPIC_MODEL".to_string(), "glm-5".to_string());

        assert_eq!(
            get_claude_model_override("claude-code-acp", &env_vars),
            Some("glm-5".to_string())
        );
        assert_eq!(get_claude_model_override("gemini", &env_vars), None);

        env_vars.insert("ANTHROPIC_MODEL".to_string(), "default".to_string());
        assert_eq!(get_claude_model_override("claude-code-acp", &env_vars), None);
    }

    #[test]
    fn acp_session_entry_idle_timeout_ignores_active_prompt() {
        let (sender, _receiver) = mpsc::unbounded_channel();
        let handle = AcpSessionHandle { sender, run_id: "test-run".to_string() };
        let mut entry = AcpSessionEntry::new(handle, 42, "test-signature");
        let idle_timeout = Duration::from_secs(15 * 60);

        entry.last_activity = Instant::now() - Duration::from_secs(16 * 60);
        assert!(entry.is_idle_for(idle_timeout));

        entry.snapshot.has_active_prompt = true;
        assert!(!entry.is_idle_for(idle_timeout));
    }

    #[test]
    fn acp_session_entry_touch_resets_idle_timeout() {
        let (sender, _receiver) = mpsc::unbounded_channel();
        let handle = AcpSessionHandle { sender, run_id: "test-run".to_string() };
        let mut entry = AcpSessionEntry::new(handle, 43, "test-signature");
        let idle_timeout = Duration::from_secs(15 * 60);

        entry.last_activity = Instant::now() - Duration::from_secs(16 * 60);
        assert!(entry.is_idle_for(idle_timeout));

        entry.touch();
        assert!(!entry.is_idle_for(idle_timeout));
    }

    #[tokio::test]
    async fn append_buffered_content_accumulates_text_chunks() {
        let mut buffer = String::new();
        let first = append_buffered_content(&mut buffer, &acp::ContentBlock::from("Hello "));
        let second = append_buffered_content(&mut buffer, &acp::ContentBlock::from("world"));

        assert_eq!(first, "Hello ");
        assert_eq!(second, "Hello world");
    }

    #[tokio::test]
    async fn cancel_requests_for_conversation_returns_cancelled_request_resolutions() {
        let state = AcpPermissionState::new();
        let (tx, rx) = oneshot::channel();
        state
            .store_request(
                AcpPermissionRequestEvent {
                    request_id: "request-1".to_string(),
                    conversation_id: Some(42),
                    agent_kind: Some("acp".to_string()),
                    tool_call_id: "tool-1".to_string(),
                    title: Some("Read file".to_string()),
                    kind: Some("read_file".to_string()),
                    parameters: None,
                    options: vec![],
                },
                tx,
            )
            .await;

        let resolutions = state.cancel_requests_for_conversation(42).await;

        assert_eq!(resolutions.len(), 1);
        assert_eq!(resolutions[0].0, "request-1");
        assert_eq!(resolutions[0].1.conversation_id, Some(42));
        assert!(resolutions[0].1.delivered);
        assert!(matches!(rx.await, Ok(AcpPermissionDecision::Cancelled)));
        assert!(state.get_request("request-1").await.is_none());
    }

    /// 测试 elicitation 挂起请求的存储/决策/取消生命周期
    ///
    /// 验证内容：
    /// - accept 决策能把 typed content 送达等待中的 handler
    /// - cancel_requests_for_conversation 会把同会话的挂起请求标记为 Cancelled
    /// - resolve 后请求从状态中移除
    #[tokio::test]
    async fn acp_elicitation_state_resolves_and_cancels_requests() {
        let state = AcpElicitationState::new();

        let (accept_tx, accept_rx) = oneshot::channel();
        state.store_request("elicit-accept".to_string(), Some(7), accept_tx).await;
        let mut content = std::collections::BTreeMap::new();
        content.insert(
            "city".to_string(),
            acp::ElicitationContentValue::String("北京".to_string()),
        );
        let resolution = state
            .resolve_request("elicit-accept", AcpElicitationDecision::Accepted(content))
            .await
            .expect("request should exist");
        assert_eq!(resolution.conversation_id, Some(7));
        assert!(resolution.delivered);
        match accept_rx.await {
            Ok(AcpElicitationDecision::Accepted(values)) => {
                assert_eq!(
                    values.get("city"),
                    Some(&acp::ElicitationContentValue::String("北京".to_string()))
                );
            }
            other => panic!("expected accept decision, got {:?}", other),
        }

        let (cancel_tx, cancel_rx) = oneshot::channel();
        state.store_request("elicit-cancel".to_string(), Some(7), cancel_tx).await;
        let resolutions = state.cancel_requests_for_conversation(7).await;
        assert_eq!(resolutions.len(), 1);
        assert_eq!(resolutions[0].0, "elicit-cancel");
        assert!(matches!(
            cancel_rx.await,
            Ok(AcpElicitationDecision::Cancelled)
        ));
        assert!(state
            .resolve_request("elicit-cancel", AcpElicitationDecision::Declined)
            .await
            .is_none());
    }

    /// 测试前端 JSON 值到 ACP ElicitationContentValue 的转换
    ///
    /// 验证内容：
    /// - string / bool / integer / number / string-array 的正确映射
    /// - 非字符串数组与不支持的类型返回具体错误
    #[test]
    fn json_to_acp_elicitation_value_maps_supported_types() {
        assert_eq!(
            json_to_acp_elicitation_value(serde_json::json!("hello")).unwrap(),
            acp::ElicitationContentValue::String("hello".to_string())
        );
        assert_eq!(
            json_to_acp_elicitation_value(serde_json::json!(true)).unwrap(),
            acp::ElicitationContentValue::Boolean(true)
        );
        assert_eq!(
            json_to_acp_elicitation_value(serde_json::json!(42)).unwrap(),
            acp::ElicitationContentValue::Integer(42)
        );
        assert_eq!(
            json_to_acp_elicitation_value(serde_json::json!(1.5)).unwrap(),
            acp::ElicitationContentValue::Number(1.5)
        );
        assert_eq!(
            json_to_acp_elicitation_value(serde_json::json!(["a", "b"])).unwrap(),
            acp::ElicitationContentValue::StringArray(vec![
                "a".to_string(),
                "b".to_string()
            ])
        );

        assert!(json_to_acp_elicitation_value(serde_json::json!([1, 2])).is_err());
        assert!(json_to_acp_elicitation_value(serde_json::json!({"k": "v"})).is_err());
        assert!(json_to_acp_elicitation_value(serde_json::Value::Null).is_err());
    }

    #[test]
    fn build_prompt_to_send_prepends_history_prefix() {
        let prompt = build_prompt_to_send(
            "Summarize the workspace".to_string(),
            Some("历史摘要".to_string()),
        );

        assert_eq!(prompt, "历史摘要\n\n当前用户请求:\nSummarize the workspace");
    }

    #[test]
    fn acp_pending_tool_without_confirmation_meta_is_treated_as_executing() {
        assert_eq!(
            acp_tool_status_to_aipp_status(acp::ToolCallStatus::Pending, None),
            "executing"
        );
        assert_eq!(
            acp_tool_update_status_to_aipp_status(
                None,
                None,
                Some("pending"),
                false,
            ),
            "executing"
        );
        assert_eq!(
            acp_tool_update_status_to_aipp_status(
                Some(&acp::ToolCallStatus::Pending),
                None,
                Some("success"),
                false,
            ),
            "success"
        );
    }

    #[tokio::test]
    async fn fake_agent_prompt_flow_streams_notifications_while_prompt_is_pending() {
        let client = RecordingClient::new();
        let fake_agent = FakeStreamingAgent::new();
        let (client_channel, agent_channel) = Channel::duplex();

        let agent_task = spawn_fake_agent(fake_agent.clone(), agent_channel);

        let client_task = {
            let client = client.clone();
            let fake_agent = fake_agent.clone();
            tokio::spawn(async move {
                let note_client = client.clone();
                agent_client_protocol::Client
                    .builder()
                    .name("aipp-test-client")
                    .on_receive_notification(
                        async move |notification: acp::SessionNotification, _cx| {
                            note_client.session_notifications.lock().unwrap().push(notification);
                            Ok(())
                        },
                        agent_client_protocol::on_receive_notification!(),
                    )
                    .connect_with(client_channel, async move |cx| {
                        cx.send_request(
                            acp::InitializeRequest::new(ProtocolVersion::V1).client_info(
                                acp::Implementation::new("aipp-test-client", "0.0.0")
                                    .title("AIPP Test Client"),
                            ),
                        )
                        .block_task()
                        .await
                        .expect("initialize should succeed");

                        let session = cx
                            .send_request(acp::NewSessionRequest::new(std::env::temp_dir()))
                            .block_task()
                            .await
                            .expect("new_session should succeed");
                        let session_id = session.session_id.clone();
                        let prompt_text = build_prompt_to_send(
                            "Summarize the workspace".to_string(),
                            Some("历史摘要".to_string()),
                        );

                        let (prompt_tx, mut prompt_rx) = oneshot::channel();
                        cx.spawn({
                            let cx = cx.clone();
                            let session_id = session_id.clone();
                            async move {
                                let result = cx
                                    .send_request(acp::PromptRequest::new(
                                        session_id,
                                        vec![prompt_text.into()],
                                    ))
                                    .block_task()
                                    .await;
                                let _ = prompt_tx.send(result);
                                Ok(())
                            }
                        })
                        .expect("prompt task should spawn");

                        timeout(Duration::from_secs(5), fake_agent.prompt_started.notified())
                            .await
                            .expect("agent should start the prompt");
                        assert!(matches!(
                            prompt_rx.try_recv(),
                            Err(oneshot::error::TryRecvError::Empty)
                        ));

                        {
                            let prompts = fake_agent.prompts_received.lock().unwrap();
                            assert_eq!(prompts.len(), 1);
                            assert_eq!(
                                extract_content_text(&prompts[0].1[0]),
                                "历史摘要\n\n当前用户请求:\nSummarize the workspace"
                            );
                        }

                        // prompt 挂起期间，agent 推送的 3 条通知应陆续到达 client。
                        timeout(Duration::from_secs(5), async {
                            loop {
                                if client.session_notifications.lock().unwrap().len() >= 3 {
                                    break;
                                }
                                tokio::time::sleep(Duration::from_millis(10)).await;
                            }
                        })
                        .await
                        .expect("notifications should stream while prompt is pending");
                        assert!(matches!(
                            prompt_rx.try_recv(),
                            Err(oneshot::error::TryRecvError::Empty)
                        ));

                        fake_agent.release_prompt.notify_one();

                        let prompt_response = timeout(Duration::from_secs(5), prompt_rx)
                            .await
                            .expect("prompt response should arrive")
                            .expect("prompt channel should deliver")
                            .expect("prompt should succeed");
                        assert!(matches!(
                            prompt_response.stop_reason,
                            acp::StopReason::EndTurn
                        ));

                        Ok::<(), agent_client_protocol::Error>(())
                    })
                    .await
            })
        };

        client_task
            .await
            .expect("client task should not panic")
            .expect("client connection should close cleanly");
        timeout(Duration::from_secs(5), agent_task)
            .await
            .expect("agent task should finish after client disconnects")
            .expect("agent task should not panic")
            .expect("agent connection should close cleanly");

        let notifications = client.session_notifications.lock().unwrap().clone();
        let mut reasoning = String::new();
        let mut response = String::new();

        for notification in notifications {
            match notification.update {
                acp::SessionUpdate::AgentThoughtChunk(acp::ContentChunk { content, .. }) => {
                    append_buffered_content(&mut reasoning, &content);
                }
                acp::SessionUpdate::AgentMessageChunk(acp::ContentChunk { content, .. }) => {
                    append_buffered_content(&mut response, &content);
                }
                _ => {}
            }
        }

        assert_eq!(reasoning, "thinking ");
        assert_eq!(response, "Hello world");
    }

    #[test]
    fn summarize_acp_prompt_usage_prefers_reported_usage() {
        let prompt_response = acp::PromptResponse::new(acp::StopReason::EndTurn).usage(
            acp::Usage::new(120, 40, 50)
                .thought_tokens(Some(20))
                .cached_read_tokens(Some(8))
                .cached_write_tokens(Some(2)),
        );

        let prompt_blocks = vec![acp::ContentBlock::Text(acp::TextContent::new(
            "ignored because usage is reported".to_string(),
        ))];

        let summary = summarize_acp_prompt_usage(
            &prompt_response,
            &prompt_blocks,
            "final response",
            "reasoning",
        );

        // total 120 = 40 + 50 + 缓存 10 + 思考 20：归一后输入含缓存、输出含思考
        assert_eq!(summary.total_tokens, 120);
        assert_eq!(summary.input_tokens, 50);
        assert_eq!(summary.output_tokens, 70);
        assert_eq!(summary.thought_tokens, Some(20));
        assert_eq!(summary.cached_read_tokens, Some(8));
        assert_eq!(summary.cached_write_tokens, Some(2));
        assert_eq!(summary.usage_source, "reported");
    }

    #[test]
    fn summarize_acp_prompt_usage_estimates_when_usage_missing() {
        let prompt_response = acp::PromptResponse::new(acp::StopReason::EndTurn);
        let prompt_blocks = vec![
            acp::ContentBlock::Text(acp::TextContent::new("hello world".to_string())),
            acp::ContentBlock::Text(acp::TextContent::new("你好".to_string())),
        ];

        let summary = summarize_acp_prompt_usage(
            &prompt_response,
            &prompt_blocks,
            "assistant output",
            "internal reasoning",
        );

        assert_eq!(summary.usage_source, "estimated");
        assert!(summary.input_tokens > 0);
        assert!(summary.output_tokens > 0);
        assert!(summary.thought_tokens.unwrap_or(0) > 0);
        assert!(summary.output_tokens > summary.thought_tokens.unwrap_or(0));
        assert_eq!(summary.total_tokens, summary.input_tokens + summary.output_tokens);
        assert_eq!(summary.cached_read_tokens, None);
        assert_eq!(summary.cached_write_tokens, None);
    }

    #[test]
    fn test_normalize_acp_usage_recognizes_agent_conventions() {
        // Claude 系：输入不含缓存，total 把缓存另外加上
        assert_eq!(normalize_acp_usage(48812, 12, 800, 0, 45000, 3000), (48012, 800, 48812));
        // OpenAI 系：输入已含缓存，输出已含思考
        assert_eq!(normalize_acp_usage(1100, 1000, 100, 30, 200, 0), (1000, 100, 1100));
        // Gemini 系：输入含缓存，思考单独计
        assert_eq!(normalize_acp_usage(1400, 1000, 100, 300, 200, 0), (1000, 400, 1400));
        // total 对不上任何组合时，只有缓存超过输入才能断定输入不含缓存
        assert_eq!(normalize_acp_usage(0, 10, 5, 0, 50, 0), (60, 5, 65));
        assert_eq!(normalize_acp_usage(0, 100, 5, 0, 50, 0), (100, 5, 105));
    }

    #[test]
    fn merge_acp_usage_metadata_preserves_unrelated_fields() {
        let summary = AcpPromptUsageSummary {
            total_tokens: 120,
            input_tokens: 40,
            output_tokens: 50,
            thought_tokens: Some(20),
            cached_read_tokens: Some(8),
            cached_write_tokens: Some(2),
            usage_source: "reported",
        };

        let merged = merge_acp_usage_metadata(
            Some(r#"{"speakerLabel":"ACP","existing":true}"#),
            &summary,
        )
        .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&merged).unwrap();

        assert_eq!(parsed["speakerLabel"], "ACP");
        assert_eq!(parsed["existing"], true);
        assert_eq!(parsed["usage_source"], "reported");
        assert_eq!(parsed["thought_tokens"], 20);
        assert_eq!(parsed["cached_input_tokens"], 8);
        assert_eq!(parsed["cached_read_tokens"], 8);
        assert_eq!(parsed["cached_write_tokens"], 2);
    }
}

#[cfg(test)]
#[path = "acp_permission_tests.rs"]
mod acp_permission_tests;

#[cfg(test)]
#[path = "acp_session_tests.rs"]
mod acp_session_tests;

#[cfg(test)]
#[path = "acp_protocol_tests.rs"]
mod acp_protocol_tests;

#[cfg(test)]
#[path = "acp_queued_permissions_tests.rs"]
mod acp_queued_permissions_tests;
