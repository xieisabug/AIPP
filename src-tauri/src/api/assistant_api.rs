use crate::api::ai::acp::{
    apply_network_proxy_to_env_vars, build_acp_launch_plan, extract_acp_config,
    probe_acp_session_config_options, resolve_acp_cli_path,
    AcpConfig, AcpSessionConfigOptionPayload,
};
use crate::api::agent_model_cache::ProbeCache;
use crate::api::ai::codex_app_server::{
    extract_codex_app_server_config, probe_codex_model_options, CodexAppServerConfig,
    CodexModelProbe, CODEX_APP_SERVER_API_TYPE,
};
use crate::api::ai::claude_sdk::{
    claude_model_choices, extract_claude_sdk_config, is_claude_code_provider,
    CLAUDE_SDK_API_TYPE,
};
use crate::api::ai::config::get_network_proxy_from_config;
use crate::{
    api::butler_api::{is_butler_system_assistant, is_butler_system_assistant_name},
    db::{
        assistant_db::{
            Assistant, AssistantDatabase, AssistantMCPConfig, AssistantMCPToolConfig,
            AssistantModel, AssistantModelConfig, AssistantPrompt, AssistantPromptParam,
        },
        llm_db::LLMDatabase,
    },
    utils::share_utils::{
        compress_assistant_data, decompress_assistant_data, AssistantShareData, ModelConfigShare,
        SharedAssistant,
    },
    FeatureConfigState, NameCacheState,
};
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;
use tauri::{Emitter, Manager};
use tracing::{debug, info, instrument, warn};

#[derive(Debug, serde::Serialize, Clone)]
pub struct AgentModelOption {
    pub code: String,
    pub name: String,
    pub provider_id: i64,
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
    pub is_default: bool,
}

#[derive(Debug, serde::Serialize, Clone)]
pub struct AgentRuntimeInfo {
    pub claude_permission_mode: Option<String>,
    pub agent_kind: String,
    pub working_directory: String,
    pub multi_workspace: bool,
}

pub const CLAUDE_CODE_DEFAULT_MODEL: &str = "__claude_code_default__";

#[path = "assistant_management.rs"]
pub(crate) mod management;

#[path = "assistant_type_switch.rs"]
pub(crate) mod type_switch;

fn add_agent_model_option(options: &mut Vec<AgentModelOption>, option: AgentModelOption) {
    if !options.iter().any(|existing| existing.code == option.code) {
        options.push(option);
    }
}

fn add_acp_protocol_model_options(
    options: &mut Vec<AgentModelOption>,
    config_options: &[AcpSessionConfigOptionPayload],
    provider_id: i64,
    current_model: Option<&str>,
    configured_effort: Option<&str>,
) {
    let model_option =
        config_options.iter().find(|option| option.category.as_deref() == Some("model"));
    let thought_option = config_options
        .iter()
        .find(|option| option.category.as_deref() == Some("thought_level"));
    let efforts = thought_option
        .map(|option| {
            option
                .options
                .iter()
                .map(|choice| choice.value.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let effective_default_model =
        current_model.or_else(|| model_option.map(|option| option.current_value.as_str()));
    let effective_default_effort = configured_effort
        .filter(|effort| efforts.iter().any(|candidate| candidate == effort))
        .map(str::to_string)
        .or_else(|| {
            thought_option
                .map(|option| option.current_value.clone())
                .filter(|effort| efforts.contains(effort))
        });
    if let Some(model_option) = model_option {
        for choice in &model_option.options {
            let is_default = effective_default_model == Some(choice.value.as_str());
            add_agent_model_option(
                options,
                AgentModelOption {
                    code: format!("{}%%{}", choice.value, provider_id),
                    name: choice.name.clone(),
                    provider_id,
                    efforts: efforts.clone(),
                    default_effort: is_default
                        .then(|| effective_default_effort.clone())
                        .flatten(),
                    is_default,
                },
            );
        }
    }
}

/// 模型列表在这段时间内视为新鲜；更旧的缓存仍立即返回，同时后台重新探测（见 `agent_model_cache`）。
const AGENT_MODEL_PROBE_FRESH_FOR: Duration = Duration::from_secs(60);
static CODEX_MODEL_PROBES: LazyLock<ProbeCache<CodexModelProbe>> =
    LazyLock::new(|| ProbeCache::new(AGENT_MODEL_PROBE_FRESH_FOR));
static NATIVE_MODEL_PROBES: LazyLock<ProbeCache<Vec<(String, String)>>> =
    LazyLock::new(|| ProbeCache::new(AGENT_MODEL_PROBE_FRESH_FOR));
static ACP_MODEL_PROBES: LazyLock<ProbeCache<Vec<AcpSessionConfigOptionPayload>>> =
    LazyLock::new(|| ProbeCache::new(AGENT_MODEL_PROBE_FRESH_FOR));

pub(crate) fn codex_cli_updated(app: &tauri::AppHandle) {
    CODEX_MODEL_PROBES.clear();
    // 已打开的选择器和预读共享同一次冷读取，不向窗口广播模型或启动配置。
    let _ = app.emit("codex-models-changed", ());
    #[cfg(desktop)]
    crate::api::agent_model_prewarm::spawn_codex(app.clone());
}

/// 探测要拉起进程的 Agent 都只用到启动命令与参数、工作目录、环境变量，用它们区分缓存。
fn launch_cache_key(
    cli_command: &str,
    additional_args: &[String],
    working_directory: &std::path::Path,
    env_vars: &HashMap<String, String>,
) -> String {
    let env: std::collections::BTreeMap<_, _> = env_vars.iter().collect();
    format!("{cli_command}:{additional_args:?}:{}:{env:?}", working_directory.display())
}

/// Codex 的 `model/list` 每次都联网刷新目录，网络差时要等约 5s 超时，所以按启动配置缓存。
async fn probe_codex_models_cached(
    app_handle: &tauri::AppHandle,
    config: CodexAppServerConfig,
) -> Result<CodexModelProbe, String> {
    // working_directory 同时也是 config/read 的 cwd
    let key = launch_cache_key(
        &config.cli_command,
        &config.additional_args,
        &config.working_directory,
        &config.env_vars,
    );
    let notify = app_handle.clone();
    let app_handle = app_handle.clone();
    CODEX_MODEL_PROBES
        .get_or_probe_with_refresh(
            key,
            move || async move { probe_codex_model_options(&app_handle, &config).await },
            move |previous, current| {
                if previous != current {
                    let _ = notify.emit("codex-models-changed", ());
                }
            },
        )
        .await
}

/// 通用 ACP 探测要 initialize + session/new，按启动配置缓存（当前模型/思考强度不影响探测结果）。
async fn probe_acp_models_cached(config: AcpConfig) -> Result<Vec<AcpSessionConfigOptionPayload>, String> {
    let key = launch_cache_key(
        &config.cli_command,
        &config.additional_args,
        &config.working_directory,
        &config.env_vars,
    );
    ACP_MODEL_PROBES
        .get_or_probe(key, move || async move { probe_acp_session_config_options(&config).await })
        .await
}

#[tauri::command]
#[instrument(skip(app_handle), fields(assistant_id))]
pub async fn get_agent_model_options(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
    provider_id: Option<i64>,
) -> Result<Vec<AgentModelOption>, String> {
    let detail = get_assistant(app_handle.clone(), assistant_id)?;
    if detail.assistant.assistant_type != Some(4) {
        return Ok(Vec::new());
    }
    let persisted_provider_id = resolve_acp_provider_id(&detail.model, &detail.model_configs).unwrap_or_default();
    let provider_id = provider_id.filter(|value| *value > 0).unwrap_or(persisted_provider_id);
    if provider_id <= 0 {
        return Err("Agent 助手尚未配置提供商".into());
    }
    let llm_db = LLMDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let provider = llm_db.get_llm_provider(provider_id).map_err(|e| e.to_string())?;
    let provider_configs = llm_db.get_llm_provider_config(provider_id).map_err(|e| e.to_string())?;
    let current_model = detail.model.first().filter(|_| provider_id == persisted_provider_id)
        .map(|model| model.model_code.trim()).filter(|code| !code.is_empty()).map(str::to_owned);
    let configured_effort = (provider_id == persisted_provider_id && current_model.is_some())
        .then(|| {
            detail
                .model_configs
                .iter()
                .find(|config| config.name == "reasoning_effort")
                .and_then(|config| config.value.as_deref())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        })
        .flatten();
    let db_models = llm_db.get_llm_models(provider_id.to_string()).map_err(|e| e.to_string())?;
    let mut options = Vec::new();
    let mut discovery_error = None;

    let state = app_handle.state::<FeatureConfigState>();
    let proxy = crate::api::ai::config::agent_network_proxy(&provider_configs, &*state.config_feature_map.lock().await);
    match provider.api_type.as_str() {
        CODEX_APP_SERVER_API_TYPE => {
            let mut config = extract_codex_app_server_config(&detail.model_configs, &provider_configs, current_model.clone())
                .map_err(|e| e.to_string())?;
            if let Some(proxy) = &proxy { apply_network_proxy_to_env_vars(&mut config.env_vars, proxy); }
            let probe = probe_codex_models_cached(&app_handle, config).await?;
            let effective_default_model = current_model.clone().or_else(|| probe.default_model.clone());
            for entry in probe.models {
                let is_default = effective_default_model.as_deref() == Some(entry.id.as_str())
                    || (effective_default_model.is_none() && entry.is_default);
                let default_effort = if is_default {
                    configured_effort
                        .as_ref()
                        .filter(|effort| entry.supported_efforts.contains(effort))
                        .cloned()
                        .or_else(|| {
                            (probe.default_model.as_deref() == Some(entry.id.as_str()))
                                .then(|| probe.default_effort.clone())
                                .flatten()
                                .filter(|effort| entry.supported_efforts.contains(effort))
                        })
                        .or(entry.default_effort)
                } else {
                    entry.default_effort
                };
                add_agent_model_option(&mut options, AgentModelOption {
                    code: format!("{}%%{}", entry.id, provider_id),
                    name: entry.name,
                    provider_id,
                    efforts: entry.supported_efforts,
                    default_effort,
                    is_default,
                });
            }
        }
        api_type
            if api_type == CLAUDE_SDK_API_TYPE
                || (api_type == "acp"
                    && is_claude_code_provider(api_type, &provider_configs)) =>
        {
            use crate::api::ai::claude_sdk::{claude_model_efforts, CLAUDE_EFFORTS};
            let mut config = extract_claude_sdk_config(&detail.model_configs, &provider_configs, current_model.clone(), vec![])
                .map_err(|e|e.to_string())?;
            if let Some(proxy) = &proxy { apply_network_proxy_to_env_vars(&mut config.env_vars, proxy); }
            // The built-in aliases and configured models remain editable while the CLI is unavailable.
            if let Err(error) = crate::api::ai::claude_sdk::discover_claude_models(config.clone(), provider_id).await {
                warn!(provider_id, %error, "Claude Code model discovery failed");
            }
            for choice in claude_model_choices(&config, provider_id, &db_models, true) {
                let is_default = choice.value == current_model.as_deref().unwrap_or(CLAUDE_CODE_DEFAULT_MODEL);
                let efforts = claude_model_efforts(&config, provider_id, &choice.value);
                let default_effort = config.effort.as_ref().filter(|e| efforts.contains(e)).cloned()
                    .or_else(|| Some("default".into()));
                add_agent_model_option(&mut options, AgentModelOption {
                    code: format!("{}%%{provider_id}", choice.value), name: choice.name, provider_id,
                    efforts, default_effort, is_default,
                });
            }
            let efforts: Vec<String> = CLAUDE_EFFORTS.iter().copied().map(str::to_owned).collect();
            for (other_id, other_name, other_api_type, _, _, _) in llm_db.get_llm_providers().map_err(|e| e.to_string())? {
                if other_api_type != "anthropic" { continue; }
                for (_, model_name, _, code, _, _, _, _) in llm_db.get_llm_models(other_id.to_string()).map_err(|e| e.to_string())? {
                    add_agent_model_option(&mut options, AgentModelOption { code: format!("{code}%%{other_id}"), name: format!("{other_name} / {model_name}"), provider_id: other_id, efforts: efforts.clone(), default_effort: None, is_default: false });
                }
            }
        }
        "acp" => {
            let mut config = extract_acp_config(&detail.model_configs, &provider_configs)
                .map_err(|error| error.to_string())?;
            config.model = current_model.clone();
            config.thought_level = configured_effort.clone();
            if let Some(proxy) = &proxy { apply_network_proxy_to_env_vars(&mut config.env_vars, proxy); }

            match probe_acp_models_cached(config).await {
                Ok(config_options) => {
                    add_acp_protocol_model_options(
                        &mut options,
                        &config_options,
                        provider_id,
                        current_model.as_deref(),
                        configured_effort.as_deref(),
                    );
                }
                Err(error) => {
                    warn!(
                        provider_id,
                        provider_name = %provider.name,
                        error = %error,
                        "ACP protocol model discovery failed; checking configured models"
                    );
                    discovery_error = Some(error);
                }
            }
            let discovered_efforts =
                options.first().map(|option| option.efforts.clone()).unwrap_or_default();
            for (_, name, _, code, _, _, _, _) in db_models {
                let is_default = current_model.as_deref() == Some(code.as_str());
                add_agent_model_option(&mut options, AgentModelOption { code: format!("{code}%%{provider_id}"), name, provider_id, efforts: discovered_efforts.clone(), default_effort: None, is_default });
            }
            if let Some(code) = current_model {
                add_agent_model_option(&mut options, AgentModelOption { code: format!("{code}%%{provider_id}"), name: code.clone(), provider_id, efforts: discovered_efforts, default_effort: configured_effort, is_default: true });
            }
        }
        api_type if crate::api::ai::agent_driver::native_agents::is_native_agent(api_type) => {
            use crate::api::ai::agent_driver::native_agents::{configuration, probe_models, DEFAULT_MODEL};
            let mut config = configuration(&detail.model_configs, &provider_configs, None).map_err(|e|e.to_string())?;
            crate::api::ai::agent_driver::native_agents::configure_instance(&app_handle, provider_id, api_type, &mut config).map_err(|e|e.to_string())?;
            config.apply_proxy(api_type, proxy.as_deref());
            let key = config.probe_cache_key(api_type);
            let driver = api_type.to_string();
            let models = if driver == "antigravity" {
                crate::api::ai::agent_driver::native_agents::catalog::models(&app_handle, provider_id, config, false).await?
            } else {
                NATIVE_MODEL_PROBES.get_or_probe(key, move || async move { probe_models(&driver, config).await }).await?
            };
            add_agent_model_option(&mut options, AgentModelOption { code: format!("{DEFAULT_MODEL}%%{provider_id}"),
                name: "使用智能体本机默认模型".into(), provider_id, efforts: Vec::new(), default_effort: None,
                is_default: current_model.is_none() || current_model.as_deref() == Some(DEFAULT_MODEL) });
            for (code, name) in models {
                let is_default = current_model.as_deref() == Some(code.as_str());
                add_agent_model_option(&mut options, AgentModelOption { code: format!("{code}%%{provider_id}"), name, provider_id,
                    efforts: Vec::new(), default_effort: None, is_default });
            }
            if let Some(code) = current_model.filter(|code|code != DEFAULT_MODEL) {
                add_agent_model_option(&mut options, AgentModelOption { code: format!("{code}%%{provider_id}"), name: format!("当前配置 · {code}"),
                    provider_id, efforts: Vec::new(), default_effort: None, is_default: true });
            }
        }
        other => return Err(format!("不支持的 Agent 提供商类型：{other}")),
    }
    if options.is_empty() {
        if let Some(error) = discovery_error {
            return Err(format!(
                "提供商 {} 无法通过 ACP 读取可用模型，且没有配置数据库模型：{error}",
                provider.name
            ));
        }
        return Err(format!("提供商 {} 没有可用模型", provider.name));
    }
    Ok(options)
}

/// Codex 通道生效的审批策略/沙箱（新对话界面用于初始化选择）
#[derive(Debug, serde::Serialize, Clone)]
pub struct CodexAgentDefaults {
    pub approval_policy: String,
    pub sandbox: String,
}

/// 返回 Codex 助手生效的审批策略/沙箱默认值（含助手/provider 覆盖与内置默认值）；
/// 非 Codex 通道返回 None，前端据此决定是否展示对应选择项
#[tauri::command]
#[instrument(skip(app_handle), fields(assistant_id))]
pub async fn get_codex_agent_defaults(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
) -> Result<Option<CodexAgentDefaults>, String> {
    let detail = get_assistant(app_handle.clone(), assistant_id)?;
    if detail.assistant.assistant_type != Some(4) {
        return Ok(None);
    }
    let Some(provider_id) = resolve_acp_provider_id(&detail.model, &detail.model_configs) else {
        return Ok(None);
    };
    let llm_db = LLMDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let provider = llm_db.get_llm_provider(provider_id).map_err(|e| e.to_string())?;
    if provider.api_type != CODEX_APP_SERVER_API_TYPE {
        return Ok(None);
    }
    let provider_configs = llm_db.get_llm_provider_config(provider_id).map_err(|e| e.to_string())?;
    let model_code = detail
        .model
        .first()
        .map(|model| model.model_code.clone())
        .filter(|value| !value.trim().is_empty());
    let config = extract_codex_app_server_config(&detail.model_configs, &provider_configs, model_code)
        .map_err(|e| e.to_string())?;
    Ok(Some(CodexAgentDefaults {
        approval_policy: config.approval_policy.unwrap_or_else(|| "on-request".to_string()),
        sandbox: config.sandbox.unwrap_or_else(|| "workspace-write".to_string()),
    }))
}

fn reject_reserved_butler_assistant_name(name: &str) -> Result<(), String> {
    if is_butler_system_assistant_name(name) {
        Err("该助手名称为系统保留名称，不能创建或修改".to_string())
    } else {
        Ok(())
    }
}

pub(crate) fn resolve_acp_provider_id(
    models: &[AssistantModel],
    model_configs: &[AssistantModelConfig],
) -> Option<i64> {
    models
        .first()
        .map(|model| model.provider_id)
        .filter(|provider_id| *provider_id > 0)
        .or_else(|| {
            model_configs
                .iter()
                .find(|config| config.name == "acp_provider")
                .and_then(|config| config.value.as_deref())
                .and_then(|value| value.trim().parse::<i64>().ok())
                .filter(|provider_id| *provider_id > 0)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ai::acp::AcpSessionConfigChoicePayload;

    fn assistant_model(provider_id: i64) -> AssistantModel {
        AssistantModel {
            id: 1,
            assistant_id: 1,
            provider_id,
            model_code: String::new(),
            alias: String::new(),
        }
    }

    fn model_config(name: &str, value: Option<&str>) -> AssistantModelConfig {
        AssistantModelConfig {
            id: 1,
            assistant_id: 1,
            assistant_model_id: 1,
            name: name.to_string(),
            value: value.map(str::to_string),
            value_type: "string".to_string(),
        }
    }

    #[test]
    fn resolve_acp_provider_id_prefers_model_provider_id() {
        let models = vec![assistant_model(7)];
        let model_configs = vec![model_config("acp_provider", Some("9"))];

        assert_eq!(resolve_acp_provider_id(&models, &model_configs), Some(7));
    }

    #[test]
    fn resolve_acp_provider_id_uses_legacy_model_config_when_model_provider_is_empty() {
        let models = vec![assistant_model(0)];
        let model_configs = vec![model_config("acp_provider", Some("9"))];

        assert_eq!(resolve_acp_provider_id(&models, &model_configs), Some(9));
    }

    #[test]
    fn add_acp_protocol_model_options_uses_agent_models_and_thought_levels() {
        let config_options = vec![
            AcpSessionConfigOptionPayload {
                id: "model".to_string(),
                name: "Model".to_string(),
                category: Some("model".to_string()),
                current_value: "kimi-code/k3-256k".to_string(),
                options: vec![
                    AcpSessionConfigChoicePayload {
                        value: "kimi-code/k3".to_string(),
                        name: "K3".to_string(),
                        ..Default::default()
                    },
                    AcpSessionConfigChoicePayload {
                        value: "kimi-code/k3-256k".to_string(),
                        name: "K3-256k".to_string(),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
            AcpSessionConfigOptionPayload {
                id: "thinking".to_string(),
                name: "Thinking".to_string(),
                category: Some("thought_level".to_string()),
                current_value: "high".to_string(),
                options: vec![
                    AcpSessionConfigChoicePayload {
                        value: "low".to_string(),
                        name: "Thinking Low".to_string(),
                        ..Default::default()
                    },
                    AcpSessionConfigChoicePayload {
                        value: "high".to_string(),
                        name: "Thinking High".to_string(),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
        ];
        let mut options = Vec::new();

        add_acp_protocol_model_options(&mut options, &config_options, 55, None, None);

        assert_eq!(options.len(), 2);
        assert_eq!(options[0].code, "kimi-code/k3%%55");
        assert_eq!(options[0].efforts, vec!["low", "high"]);
        assert!(options[1].is_default);
        assert_eq!(options[1].default_effort.as_deref(), Some("high"));
    }

}

#[derive(Debug, serde::Serialize, serde::Deserialize, Clone)]
pub struct AssistantDetail {
    #[serde(default)]
    pub type_revision: Option<i64>,
    pub assistant: Assistant,
    pub prompts: Vec<AssistantPrompt>,
    pub model: Vec<AssistantModel>,
    pub model_configs: Vec<AssistantModelConfig>,
    pub prompt_params: Vec<AssistantPromptParam>,
    pub mcp_configs: Vec<AssistantMCPConfig>,
    pub mcp_tool_configs: Vec<AssistantMCPToolConfig>,
}


#[derive(Debug, serde::Serialize, serde::Deserialize, Clone)]
pub struct MCPToolInfo {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub is_enabled: bool,
    pub is_auto_run: bool,
    pub parameters: String,
}

#[derive(Debug, serde::Serialize, serde::Deserialize, Clone)]
pub struct MCPServerWithTools {
    pub id: i64,
    pub name: String,
    pub summary: String,
    pub command: Option<String>,
    pub is_enabled: bool,
    pub tools: Vec<MCPToolInfo>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize, Clone)]
pub struct AcpProxyEnvEntry {
    pub key: String,
    pub value: String,
}

#[derive(Debug, serde::Serialize, serde::Deserialize, Clone)]
pub struct AcpCommandProbe {
    pub success: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, serde::Serialize, serde::Deserialize, Clone)]
pub struct AcpLaunchDiagnostics {
    pub assistant_id: i64,
    pub provider_id: i64,
    pub cli_command: String,
    pub resolved_cli_path: String,
    pub working_directory: String,
    pub additional_args: Vec<String>,
    pub effective_program: String,
    pub effective_args: Vec<String>,
    pub proxy_strategy: String,
    pub proxy_enabled: bool,
    pub network_proxy: Option<String>,
    pub injected_proxy_env_count: usize,
    pub explicit_proxy_env_keys: Vec<String>,
    pub proxy_env: Vec<AcpProxyEnvEntry>,
    pub all_env_keys: Vec<String>,
    pub version_probe: AcpCommandProbe,
    pub notes: Vec<String>,
}

fn is_proxy_env_key(key: &str) -> bool {
    matches!(key.to_ascii_lowercase().as_str(), "http_proxy" | "https_proxy" | "all_proxy")
}

fn trim_probe_output(value: &[u8], env: &HashMap<String, String>) -> String {
    let text = crate::api::ai::agent_driver::failure::AgentDiagnosticBuffer::for_environment(env)
        .sanitize(String::from_utf8_lossy(value).trim());
    let mut chars = text.chars();
    let result: String = chars.by_ref().take(1000).collect();
    if chars.next().is_some() { format!("{result}...") } else { result }
}

// 列表排序和详情读取会打开多个本地数据库，避免在 WebView 的事件线程执行。
#[tauri::command(async)]
#[instrument(skip(app_handle))]
pub fn get_assistants(app_handle: tauri::AppHandle) -> Result<Vec<Assistant>, String> {
    let mut assistants = visible_assistants(&app_handle)?;
    crate::sync::butler_order::order_assistants(&app_handle, &mut assistants, |a| a.id);
    Ok(assistants)
}

// 发消息时匹配 @ 名称和预热模型都不依赖界面顺序，无需读取同步库。
pub(super) fn visible_assistants(app_handle: &tauri::AppHandle) -> Result<Vec<Assistant>, String> {
    let assistant_db = AssistantDatabase::new(app_handle).map_err(|e| e.to_string())?;
    debug!("loading assistants from database");
    let mut assistants = assistant_db.get_assistants().map_err(|e| e.to_string())?;
    assistants.retain(|assistant| !is_butler_system_assistant(assistant));
    Ok(assistants)
}

#[tauri::command(async)]
#[instrument(skip(app_handle), fields(assistant_id))]
pub fn get_assistant(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
) -> Result<AssistantDetail, String> {
    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;

    // Read one version of the assistant and its active channel configuration.
    let _snapshot = assistant_db.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let assistant = assistant_db.get_assistant(assistant_id).map_err(|e| e.to_string())?;
    info!(name = ?assistant.name, id = assistant.id, "loaded assistant");

    // 获取相关的 prompt
    let prompts = assistant_db.get_assistant_prompt(assistant_id).map_err(|e| e.to_string())?;
    debug!(count = prompts.len(), "assistant prompts loaded");

    // 获取相关的 model
    let model = assistant_db.get_assistant_model(assistant_id).map_err(|e| e.to_string())?;
    debug!(model_count = model.len(), "assistant models loaded");

    // 获取相关的 model_config
    let mut model_configs =
        assistant_db.get_assistant_model_configs(assistant_id).map_err(|e| e.to_string())?;
    if assistant.assistant_type != Some(4) {
        model_configs.retain(|c| !type_switch::launch_setting(&c.name));
    }
    debug!(model_config_count = model_configs.len(), "assistant model configs loaded");

    // 获取相关的 prompt_params
    let prompt_params =
        assistant_db.get_assistant_prompt_params(assistant_id).map_err(|e| e.to_string())?;
    debug!(prompt_param_count = prompt_params.len(), "assistant prompt params loaded");

    // 获取相关的 MCP 配置
    let mcp_configs =
        assistant_db.get_assistant_mcp_configs(assistant_id).map_err(|e| e.to_string())?;
    debug!(mcp_config_count = mcp_configs.len(), "assistant mcp configs loaded");

    // 获取相关的 MCP 工具配置
    let mcp_tool_configs =
        assistant_db.get_assistant_mcp_tool_configs(assistant_id).map_err(|e| e.to_string())?;
    debug!(mcp_tool_config_count = mcp_tool_configs.len(), "assistant mcp tool configs loaded");

    // 构建 AssistantDetail 对象
    let type_revision = assistant_db.conn.query_row(
        "SELECT type_revision FROM assistant WHERE id=?1", [assistant_id], |row| row.get(0),
    ).map_err(|e| e.to_string())?;
    let assistant_detail = AssistantDetail {
        type_revision: Some(type_revision),
        assistant,
        prompts,
        model,
        model_configs,
        prompt_params,
        mcp_configs,
        mcp_tool_configs,
    };

    Ok(assistant_detail)
}

#[tauri::command]
#[instrument(skip(app_handle, name_cache_state, assistant_detail), fields(assistant_id = assistant_detail.assistant.id))]
pub async fn save_assistant(
    app_handle: tauri::AppHandle,
    name_cache_state: tauri::State<'_, NameCacheState>,
    assistant_detail: AssistantDetail,
) -> Result<(), String> {
    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let _admission = type_switch::admit(assistant_detail.assistant.id).map_err(|e|e.to_string())?;
    info!("save assistant start");
    debug!(?assistant_detail, "assistant detail incoming");
    reject_reserved_butler_assistant_name(&assistant_detail.assistant.name)?;
    let assistant_id = assistant_detail.assistant.id;
    let selected_agent_provider_id = if assistant_detail.assistant.assistant_type == Some(4) {
        let provider_id = assistant_detail
            .model
            .first()
            .map(|model| model.provider_id)
            .filter(|provider_id| *provider_id > 0)
            .ok_or_else(|| "Agent 助手尚未选择提供商，请先选择后再保存".to_string())?;
        let llm_db = LLMDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let provider = llm_db.get_llm_provider(provider_id).map_err(|error| match error {
            rusqlite::Error::QueryReturnedNoRows => format!(
                "Agent 助手引用的提供商 ID {provider_id} 不存在，请重新选择提供商后再保存"
            ),
            other => other.to_string(),
        })?;
        let api = provider.api_type.as_str();
        let settings = if api == "acp" {
            llm_db.get_llm_provider_config(provider_id).map_err(|e| e.to_string())?
        } else {
            Vec::new()
        };
        let driver = if is_claude_code_provider(api, &settings) { CLAUDE_SDK_API_TYPE } else { api };
        crate::api::ai::agent_driver::launch_args::assistant_args(driver, &assistant_detail.model_configs)
            .map_err(|e| e.to_string())?;
        Some(provider_id)
    } else {
        None
    };
    if assistant_detail.assistant.id != 0 {
        let existing_assistant =
            assistant_db.get_assistant(assistant_detail.assistant.id).map_err(|e| e.to_string())?;
        let current_revision: i64 = assistant_db.conn.query_row(
            "SELECT type_revision FROM assistant WHERE id=?1", [assistant_id], |row| row.get(0),
        ).map_err(|e| e.to_string())?;
        if existing_assistant.assistant_type != assistant_detail.assistant.assistant_type
            || assistant_detail.type_revision.is_some_and(|revision| revision != current_revision) {
            return Err("助手类型已变化，请重新打开配置后保存".into());
        }
        if is_butler_system_assistant(&existing_assistant) {
            return Err("系统保留的总管家助手不能修改".to_string());
        }
    }

    // Save or update the Assistant
    if assistant_detail.assistant.id == 0 {
        assistant_db
            .add_assistant(
                &assistant_detail.assistant.name,
                assistant_detail.assistant.description.as_deref().unwrap_or(""),
                assistant_detail.assistant.assistant_type,
                true,
            )
            .map_err(|e| e.to_string())?;
    } else {
        assistant_db
            .update_assistant(
                assistant_detail.assistant.id,
                &assistant_detail.assistant.name,
                assistant_detail.assistant.description.as_deref().unwrap_or(""),
            )
            .map_err(|e| e.to_string())?;
    }

    // Update the name_cache_state
    let mut model_names = name_cache_state.assistant_names.lock().await;
    model_names.insert(assistant_detail.assistant.id, assistant_detail.assistant.name);

    crate::api::ai_api::context_commands::save_assistant_prompts(
        &app_handle, &assistant_db, assistant_id, &assistant_detail.prompts,
    ).map_err(|error| format!("保存助手指令失败：{error}"))?;

    // Save or update the AssistantModels
    let mut first_model_id = None;
    for mut model in assistant_detail.model {
        if model.id == 0 {
            let result_id = assistant_db
                .add_assistant_model(
                    model.assistant_id,
                    model.provider_id,
                    &model.model_code,
                    &model.alias,
                )
                .map_err(|e| e.to_string())?;
            model.id = result_id;
        } else {
            assistant_db
                .update_assistant_model(
                    model.id,
                    model.provider_id,
                    &model.model_code,
                    &model.alias,
                )
                .map_err(|e| e.to_string())?;
        }
        first_model_id.get_or_insert(model.id);
    }

    // 旧版本把 Agent provider 同时存进 acp_provider。若该字段仍存在，
    // 保存时同步为权威的 assistant_model.provider_id，避免旧值再次污染表单。
    if let Some(provider_id) = selected_agent_provider_id {
        if let Some(legacy_config) = assistant_db
            .get_assistant_model_configs(assistant_id)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|config| config.name == "acp_provider")
        {
            assistant_db
                .update_assistant_model_config(
                    legacy_config.id,
                    "acp_provider",
                    &provider_id.to_string(),
                )
                .map_err(|e| e.to_string())?;
        }
    }

    // Save or update the AssistantModelConfigs
    for mut config in assistant_detail.model_configs {
        if selected_agent_provider_id.is_some() && config.name == "acp_working_directory" {
            assistant_db.save_agent_working_directory(
                assistant_id, first_model_id.unwrap_or(config.assistant_model_id),
                config.value.as_deref().unwrap_or(""),
            ).map_err(|error| error.to_string())?;
            continue;
        }
        if config.id == 0 {
            let result_id = assistant_db
                .add_assistant_model_config(
                    config.assistant_id,
                    if config.assistant_model_id == 0 { first_model_id.unwrap_or(0) } else { config.assistant_model_id },
                    &config.name,
                    config.value.as_deref().unwrap_or(""),
                    &config.value_type,
                )
                .map_err(|e| e.to_string())?;
            config.id = result_id;
        } else {
            assistant_db
                .update_assistant_model_config(
                    config.id,
                    &config.name,
                    config.value.as_deref().unwrap_or(""),
                )
                .map_err(|e| e.to_string())?;
        }
    }

    // Save or update the AssistantPromptParams
    for param in assistant_detail.prompt_params {
        if param.id == 0 {
            assistant_db
                .add_assistant_prompt_param(
                    param.assistant_id,
                    param.assistant_prompt_id,
                    &param.param_name,
                    param.param_type.as_deref().unwrap_or(""),
                    param.param_value.as_deref().unwrap_or(""),
                )
                .map_err(|e| e.to_string())?;
        } else {
            assistant_db
                .update_assistant_prompt_param(
                    param.id,
                    &param.param_name,
                    param.param_type.as_deref().unwrap_or(""),
                    param.param_value.as_deref().unwrap_or(""),
                )
                .map_err(|e| e.to_string())?;
        }
    }

    // 广播助手列表更新事件
    let _ = app_handle.emit("assistant_list_changed", ());
    crate::sync::schedule_sync_after_local_change(&app_handle);

    Ok(())
}

fn resolve_new_assistant_model(
    models: Vec<(String, String, i64, i64)>,
    selection: &str,
    assistant_type: i64,
) -> Result<(i64, String), String> {
    let (_, code, model_id, provider_id) = models.into_iter()
        .find(|(_, code, _, provider)| format!("{code}%%{provider}") == selection)
        .ok_or_else(|| format!("新增助手失败：所选模型不可用或不适用于助手类型 {assistant_type}，请重新选择模型"))?;
    Ok((provider_id, if assistant_type == 4 && model_id == 0 { String::new() } else { code }))
}

#[cfg(test)]
#[path = "assistant_creation_tests.rs"]
mod assistant_creation_tests;

#[tauri::command]
#[instrument(skip(app_handle, name, description, prompt), fields(assistant_type))]
pub async fn add_assistant(
    app_handle: tauri::AppHandle,
    name: String,
    description: String,
    assistant_type: i64,
    model_selection: Option<String>,
    prompt: Option<String>,
) -> Result<AssistantDetail, String> {
    management::kind(&serde_json::json!(assistant_type))?;
    let mut args = serde_json::json!({"name":name,"description":description,"assistant_type":assistant_type});
    // 未提供时由创建流程写入默认提示词
    if let Some(prompt) = prompt {
        args["prompt"] = serde_json::json!(prompt);
    }
    if let Some(selection) = model_selection {
        let llm = LLMDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let models = llm.get_filtered_models_for_select(assistant_type)?;
        let (provider, code) = resolve_new_assistant_model(models, &selection, assistant_type)?;
        args["provider_id"] = serde_json::json!(provider);
        args["model_code"] = serde_json::json!(code);
    }
    let result = management::create_in_app(&app_handle, &args, false).await?;
    let id = result["assistant_id"].as_i64().ok_or("创建助手未返回 ID")?;
    management::notify(&app_handle);
    get_assistant(app_handle,id)
}

#[tauri::command]
#[instrument(skip(app_handle), fields(assistant_id))]
pub fn copy_assistant(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
) -> Result<AssistantDetail, String> {
    let result = management::profile_in_app(&app_handle,"copy",&serde_json::json!({"assistant_id":assistant_id}),false)?;
    let id = result["assistant_id"].as_i64().ok_or("复制助手未返回 ID")?;
    management::notify(&app_handle);
    get_assistant(app_handle,id)
}

#[tauri::command]
#[instrument(skip(app_handle), fields(assistant_id))]
pub fn delete_assistant(app_handle: tauri::AppHandle, assistant_id: i64) -> Result<(), String> {
    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    // 需要检查一下是不是快速使用助手，如果是，就不能够删除
    if assistant_id == 1 {
        return Err("快速使用助手不能删除".to_string());
    }
    let assistant = assistant_db.get_assistant(assistant_id).map_err(|e| e.to_string())?;
    if is_butler_system_assistant(&assistant) {
        return Err("系统保留的总管家助手不能删除".to_string());
    }

    assistant_db.delete_assistant(assistant_id).map_err(|e| e.to_string())?;

    // 广播助手列表更新事件
    let _ = app_handle.emit("assistant_list_changed", ());
    crate::sync::schedule_sync_after_local_change(&app_handle);

    Ok(())
}

#[tauri::command]
#[instrument(skip(app_handle, field_name), fields(assistant_id, field = field_name))]
pub fn get_assistant_field_value(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
    field_name: &str,
) -> Result<String, String> {
    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;

    if field_name == "prompt" {
        // Get prompts for this assistant
        let prompts = assistant_db.get_assistant_prompt(assistant_id).map_err(|e| e.to_string())?;

        debug!(prompt_count = prompts.len(), "prompts fetched for assistant");

        // Return first prompt's content
        return prompts
            .first()
            .map(|p| p.prompt.clone())
            .ok_or_else(|| "No prompt found".to_string());
    }

    // Get all model configs for this assistant
    let configs =
        assistant_db.get_assistant_model_configs(assistant_id).map_err(|e| e.to_string())?;

    debug!(config_count = configs.len(), "model configs fetched for assistant");

    // Find config with matching name
    configs
        .iter()
        .find(|config| config.name == field_name)
        .and_then(|config| config.value.clone())
        .ok_or_else(|| format!("Field '{}' not found", field_name))
}

pub(crate) fn configured_agent_workspace(
    db: &AssistantDatabase,
    llm: &LLMDatabase,
    assistant_id: i64,
) -> Result<Option<std::path::PathBuf>, String> {
    use crate::api::ai::working_directory;
    let assistant = db.get_assistant(assistant_id).map_err(|e| e.to_string())?;
    if assistant.assistant_type != Some(4) {
        return Ok(None);
    }
    let models = db.get_assistant_model(assistant_id).map_err(|e| e.to_string())?;
    let configs = db.get_assistant_model_configs(assistant_id).map_err(|e| e.to_string())?;
    let provider_id = resolve_acp_provider_id(&models, &configs).ok_or("Agent 助手尚未配置提供商")?;
    let provider = llm.get_llm_provider(provider_id).map_err(|e| e.to_string())?;
    let defaults = llm.get_llm_provider_config(provider_id).map_err(|e| e.to_string())?;
    working_directory::configured_workspace(
        &configs, &defaults, provider.api_type != CODEX_APP_SERVER_API_TYPE,
    ).map_err(|e| e.to_string())
}

#[tauri::command]
#[instrument(skip(app_handle), fields(assistant_id))]
pub fn get_acp_working_directory(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
) -> Result<String, String> {
    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let assistant = assistant_db.get_assistant(assistant_id).map_err(|e| e.to_string())?;

    if assistant.assistant_type != Some(4) {
        return Err("Assistant is not ACP type".to_string());
    }

    let model_configs =
        assistant_db.get_assistant_model_configs(assistant_id).map_err(|e| e.to_string())?;
    let assistant_models =
        assistant_db.get_assistant_model(assistant_id).map_err(|e| e.to_string())?;
    let (provider_api_type, provider_configs) = if let Some(provider_id) =
        resolve_acp_provider_id(&assistant_models, &model_configs)
    {
        let llm_db = LLMDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let provider = llm_db.get_llm_provider(provider_id).map_err(|error| match error {
            rusqlite::Error::QueryReturnedNoRows => format!(
                "Agent 助手 {assistant_id} 引用的提供商 ID {provider_id} 不存在，请在助手配置中重新选择提供商"
            ),
            other => other.to_string(),
        })?;
        let configs = llm_db.get_llm_provider_config(provider_id).map_err(|e| e.to_string())?;
        (provider.api_type, configs)
    } else {
        return Err("Agent 助手尚未配置模型提供商".to_string());
    };

    // Codex app-server 通道：使用 Codex 配置提取，不能走 ACP 的 acp_cli_command 配置
    if provider_api_type == CODEX_APP_SERVER_API_TYPE {
        let model_code = assistant_models
            .first()
            .map(|model| model.model_code.clone())
            .filter(|value| !value.trim().is_empty());
        let codex_config =
            extract_codex_app_server_config(&model_configs, &provider_configs, model_code)
                .map_err(|e| e.to_string())?;
        return Ok(codex_config.working_directory.display().to_string());
    }

    if is_claude_code_provider(&provider_api_type, &provider_configs) {
        let model_code = assistant_models
            .first()
            .map(|model| model.model_code.clone())
            .filter(|value| !value.trim().is_empty());
        let claude_config = extract_claude_sdk_config(&model_configs, &provider_configs, model_code, vec![])
            .map_err(|e| e.to_string())?;
        return Ok(claude_config.working_directory.display().to_string());
    }

    if crate::api::ai::agent_driver::native_agents::is_native_agent(&provider_api_type) {
        return crate::api::ai::agent_driver::native_agents::configuration(&model_configs, &provider_configs, None)
            .map(|config|config.cwd.display().to_string()).map_err(|e|e.to_string());
    }
    let acp_config = crate::api::ai::acp::extract_acp_config(&model_configs, &provider_configs)
        .map_err(|e| e.to_string())?;

    Ok(acp_config.working_directory.display().to_string())
}

#[tauri::command]
#[instrument(skip(app_handle), fields(assistant_id))]
pub fn get_agent_runtime_info(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
) -> Result<AgentRuntimeInfo, String> {
    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let assistant = assistant_db.get_assistant(assistant_id).map_err(|e| e.to_string())?;
    if assistant.assistant_type != Some(4) {
        return Err("Assistant is not Agent type".to_string());
    }
    let model_configs = assistant_db
        .get_assistant_model_configs(assistant_id)
        .map_err(|e| e.to_string())?;
    let assistant_models = assistant_db
        .get_assistant_model(assistant_id)
        .map_err(|e| e.to_string())?;
    let provider_id = resolve_acp_provider_id(&assistant_models, &model_configs)
        .ok_or_else(|| "Agent 助手尚未配置提供商".to_string())?;
    let llm_db = LLMDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let provider = llm_db.get_llm_provider(provider_id).map_err(|error| match error {
        rusqlite::Error::QueryReturnedNoRows => format!(
            "Agent 助手 {assistant_id} 引用的提供商 ID {provider_id} 不存在，请在助手配置中重新选择提供商"
        ),
        other => other.to_string(),
    })?;
    let provider_configs = llm_db
        .get_llm_provider_config(provider_id)
        .map_err(|e| e.to_string())?;
    let agent_kind = if is_claude_code_provider(&provider.api_type, &provider_configs) {
        CLAUDE_SDK_API_TYPE.to_string()
    } else {
        provider.api_type
    };
    let multi_workspace = crate::api::ai::working_directory::driver_supports_multi_workspace(&agent_kind);
    let working_directory = get_acp_working_directory(app_handle, assistant_id)?;
    let claude_permission_mode = (agent_kind == CLAUDE_SDK_API_TYPE).then(||
        crate::api::ai::claude_sdk::configured_claude_permission_mode(&model_configs, &provider_configs)
            .unwrap_or_else(|| "default".into()));
    Ok(AgentRuntimeInfo {
        claude_permission_mode,
        agent_kind,
        working_directory,
        multi_workspace,
    })
}

#[tauri::command]
#[instrument(skip(app_handle, window, acp_session_state, codex_session_state, claude_session_state), fields(conversation_id, assistant_id))]
pub async fn ensure_acp_session_connected(
    window: tauri::Window,
    app_handle: tauri::AppHandle,
    acp_session_state: tauri::State<'_, crate::AcpSessionState>,
    codex_session_state: tauri::State<'_, crate::CodexSessionState>,
    claude_session_state: tauri::State<'_, crate::ClaudeSessionState>,
    conversation_id: i64,
    assistant_id: i64,
) -> Result<Option<serde_json::Value>, String> {
    let _ = (&acp_session_state, &codex_session_state, &claude_session_state);
    let _admission = type_switch::admit(assistant_id).map_err(|e|e.to_string())?;
    let conn = crate::db::conversation_db::ConversationDatabase::new(&app_handle).and_then(|db|db.get_connection()).map_err(|e|e.to_string())?;
    if type_switch::is_archived(&conn, conversation_id).map_err(|e|e.to_string())? { return Ok(None); }
    use crate::api::ai::agent_driver::{lifecycle, registry, AgentTurnRequest};
    let assistant = get_assistant(app_handle.clone(), assistant_id)?;
    if assistant.assistant.assistant_type != Some(4) { return Ok(None); }
    if cfg!(mobile) {
        return Err(crate::api::system_api::mobile_unsupported_error("本地 CLI Agent（Codex/Claude/ACP）"));
    }
    let _gate = lifecycle::lock_conversation(&app_handle, conversation_id).await.map_err(|error| error.to_string())?;
    if let Some(session) = lifecycle::lookup_session(&app_handle, conversation_id).await.map_err(|error| error.to_string())? {
        let driver = registry::registry().driver(session.handle.metadata().id).map_err(|error| error.to_string())?;
        return driver.session_capabilities(&session.snapshot).and_then(|caps| caps.attach_to_snapshot(session.snapshot)).map(Some).map_err(|error| error.to_string());
    }
    // A selected actor may have exited or been reaped. Do not reconnect the
    // assistant default over that explicit provider selection; ask_ai owns the
    // next requested start/resume.
    if lifecycle::session_binding(&app_handle, conversation_id).map_err(|error| error.to_string())?.is_some() {
        return Ok(None);
    }
    let provider_id = resolve_acp_provider_id(&assistant.model, &assistant.model_configs)
        .ok_or_else(|| "Agent 助手尚未配置模型提供商".to_string())?;
    let database = LLMDatabase::new(&app_handle).map_err(|error| error.to_string())?;
    let provider = database.get_provider_for_request(provider_id).map_err(|error| format!("Agent provider {provider_id} lookup failed: {error}"))?;
    let configs = database.get_llm_provider_config(provider_id).map_err(|error| error.to_string())?;
    let instance = registry::registry().resolve_provider(provider_id, &provider.api_type, configs).map_err(|error| error.to_string())?;
    let driver = registry::registry().driver(&instance.driver_id).map_err(|error| error.to_string())?;
    let feature_state = app_handle.state::<FeatureConfigState>();
    let features = feature_state.config_feature_map.lock().await.clone();
    let overrides = None;
    let request = AgentTurnRequest { source_message_id: None, native_butler_role: None,
        assistant: &assistant, conversation_id, prompt: String::new(), display_prompt: String::new(),
        override_model_id: None, overrides: &overrides, feature_configs: &features, messages: &[],
    };
    let session = driver.warmup(&app_handle, window, &request, &instance).await.map_err(|error| error.to_string())?;
    session.map(|session| driver.session_capabilities(&session.snapshot).and_then(|caps| caps.attach_to_snapshot(session.snapshot)).map_err(|error| error.to_string())).transpose()
}

#[tauri::command]
#[instrument(skip(app_handle), fields(assistant_id))]
pub async fn get_acp_launch_diagnostics(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
) -> Result<AcpLaunchDiagnostics, String> {
    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let assistant = assistant_db.get_assistant(assistant_id).map_err(|e| e.to_string())?;

    if assistant.assistant_type != Some(4) {
        return Err("Assistant is not ACP type".to_string());
    }

    // 移动端不探测/启动本机 CLI（MOB-02）
    if cfg!(mobile) {
        return Err(crate::api::system_api::mobile_unsupported_error("本地 CLI Agent 启动诊断"));
    }

    let assistant_model_configs =
        assistant_db.get_assistant_model_configs(assistant_id).map_err(|e| e.to_string())?;
    let assistant_models =
        assistant_db.get_assistant_model(assistant_id).map_err(|e| e.to_string())?;
    let provider_id = resolve_acp_provider_id(&assistant_models, &assistant_model_configs)
        .ok_or_else(|| "ACP assistant has no provider configured".to_string())?;

    let llm_db = LLMDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let provider_configs =
        llm_db.get_llm_provider_config(provider_id).map_err(|e| e.to_string())?;

    let proxy_enabled = provider_configs
        .iter()
        .find(|config| config.name == "proxy_enabled")
        .and_then(|config| config.value.parse::<bool>().ok())
        .unwrap_or(false);

    let feature_config_state = app_handle.state::<FeatureConfigState>();
    let config_feature_map = feature_config_state.config_feature_map.lock().await.clone();
    let network_proxy =
        proxy_enabled.then(|| get_network_proxy_from_config(&config_feature_map)).flatten();

    let mut acp_config = extract_acp_config(&assistant_model_configs, &provider_configs)
        .map_err(|e| e.to_string())?;
    let explicit_proxy_env_keys =
        acp_config.env_vars.keys().filter(|key| is_proxy_env_key(key)).cloned().collect::<Vec<_>>();

    let injected_proxy_env_count = if let Some(proxy_url) = network_proxy.as_deref() {
        apply_network_proxy_to_env_vars(&mut acp_config.env_vars, proxy_url)
    } else {
        0
    };

    let resolved_cli_path = resolve_acp_cli_path(&acp_config.cli_command, &acp_config.env_vars).await?;
    let launch_plan = build_acp_launch_plan(
        &acp_config.cli_command,
        &resolved_cli_path,
        &acp_config.additional_args,
        &acp_config.env_vars,
    );
    let mut proxy_env = acp_config
        .env_vars
        .iter()
        .filter(|(key, _)| is_proxy_env_key(key))
        .map(|(key, value)| AcpProxyEnvEntry { key: key.clone(), value: value.clone() })
        .collect::<Vec<_>>();
    proxy_env.sort_by(|a, b| a.key.cmp(&b.key));

    let mut all_env_keys = acp_config.env_vars.keys().cloned().collect::<Vec<_>>();
    all_env_keys.sort();

    let probe = if acp_config.cli_command == "claude-code-acp" {
        crate::api::ai::acp_adapter_probe::probe_version(&resolved_cli_path, &acp_config.env_vars).await
            .map(|version| AcpCommandProbe { success: true, exit_code: None, stdout: version, stderr: String::new() })
    } else {
        let command = crate::api::ai::acp::build_acp_command("", &resolved_cli_path, &[], &acp_config.env_vars);
        let mut command = tokio::process::Command::from(command);
        command.arg("--version").current_dir(&acp_config.working_directory).kill_on_drop(true);
        match tokio::time::timeout(std::time::Duration::from_secs(10), command.output()).await {
            Ok(Ok(output)) => Ok(AcpCommandProbe {
                success: output.status.success(), exit_code: output.status.code(),
                stdout: trim_probe_output(&output.stdout, &acp_config.env_vars),
                stderr: trim_probe_output(&output.stderr, &acp_config.env_vars),
            }),
            Ok(Err(error)) => Err(format!("{} --version：{error}", resolved_cli_path.display())),
            Err(_) => Err(format!("{} --version 超过 10 秒未返回", resolved_cli_path.display())),
        }
    };
    let version_probe = probe.unwrap_or_else(|error| AcpCommandProbe {
        success: false, exit_code: None, stdout: String::new(), stderr: error,
    });

    let mut notes = Vec::new();
    if !proxy_enabled {
        notes.push("provider proxy_enabled=false，当前不会注入全局网络代理".to_string());
    }
    if proxy_enabled && network_proxy.is_none() {
        notes.push("provider 已启用代理，但全局 network_proxy 为空".to_string());
    }
    if proxy_enabled && network_proxy.is_some() && injected_proxy_env_count == 0 {
        notes.push(
            "未注入新的代理环境变量，可能是你已在 ACP 环境变量里显式配置了 proxy env".to_string(),
        );
    }
    if !version_probe.success {
        notes.push("CLI 版本探测失败，请检查选定的 ACP CLI 和错误输出".to_string());
    }

    Ok(AcpLaunchDiagnostics {
        assistant_id,
        provider_id,
        cli_command: acp_config.cli_command,
        resolved_cli_path: resolved_cli_path.display().to_string(),
        working_directory: acp_config.working_directory.display().to_string(),
        additional_args: acp_config.additional_args,
        effective_program: launch_plan.program.display().to_string(),
        effective_args: launch_plan.args,
        proxy_strategy: launch_plan.proxy_strategy,
        proxy_enabled,
        network_proxy,
        injected_proxy_env_count,
        explicit_proxy_env_keys,
        proxy_env,
        all_env_keys,
        version_probe,
        notes,
    })
}

// MCP Configuration Commands

#[tauri::command]
#[instrument(skip(app_handle), fields(assistant_id, mcp_server_id, is_enabled))]
pub async fn update_assistant_mcp_config(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
    mcp_server_id: i64,
    is_enabled: bool,
) -> Result<(), String> {
    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    assistant_db
        .upsert_assistant_mcp_config(assistant_id, mcp_server_id, is_enabled)
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[instrument(skip(app_handle), fields(assistant_id, mcp_tool_id, is_enabled, is_auto_run))]
pub async fn update_assistant_mcp_tool_config(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
    mcp_tool_id: i64,
    is_enabled: bool,
    is_auto_run: bool,
) -> Result<(), String> {
    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    assistant_db
        .upsert_assistant_mcp_tool_config(assistant_id, mcp_tool_id, is_enabled, is_auto_run)
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[instrument(skip(app_handle), fields(assistant_id))]
pub async fn get_assistant_mcp_servers_with_tools(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
) -> Result<Vec<MCPServerWithTools>, String> {
    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let servers_data = assistant_db
        .get_assistant_mcp_servers_with_tools(assistant_id)
        .map_err(|e| e.to_string())?;

    let servers = servers_data
        .into_iter()
        .map(|(server_id, server_name, server_command, server_is_enabled, tools_data)| {
            let tools = tools_data
                .into_iter()
                .filter(|(_, tool_name, _, _, _, _)| {
                    !crate::mcp::builtin_mcp::templates::is_hidden_internal_mcp_tool(
                        server_command.as_deref(),
                        tool_name,
                    )
                })
                .map(
                    |(
                        tool_id,
                        tool_name,
                        tool_description,
                        tool_is_enabled,
                        tool_is_auto_run,
                        tool_parameters,
                    )| {
                        MCPToolInfo {
                            id: tool_id,
                            name: tool_name,
                            description: tool_description,
                            is_enabled: tool_is_enabled,
                            is_auto_run: tool_is_auto_run,
                            parameters: tool_parameters,
                        }
                    },
                )
                .collect();

            MCPServerWithTools {
                id: server_id,
                name: server_name,
                summary: String::new(),
                command: server_command,
                is_enabled: server_is_enabled,
                tools,
            }
        })
        .collect();

    Ok(servers)
}

#[tauri::command]
#[instrument(skip(app_handle), fields(assistant_id, mcp_server_id, is_enabled, is_auto_run))]
pub async fn bulk_update_assistant_mcp_tools(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
    mcp_server_id: i64,
    is_enabled: bool,
    is_auto_run: Option<bool>,
) -> Result<(), String> {
    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;

    // Get all tools for this server from the optimized method
    let servers_data = assistant_db
        .get_assistant_mcp_servers_with_tools(assistant_id)
        .map_err(|e| e.to_string())?;

    // Find the specific server and get its tools
    let tools_data = servers_data
        .into_iter()
        .find(|(server_id, _, _, _, _)| *server_id == mcp_server_id)
        .map(|(_, _, _, _, tools)| tools)
        .unwrap_or_default();

    // Update each tool
    for (tool_id, _, _, _, current_auto_run, _) in tools_data {
        let auto_run = is_auto_run.unwrap_or(current_auto_run);
        assistant_db
            .upsert_assistant_mcp_tool_config(assistant_id, tool_id, is_enabled, auto_run)
            .map_err(|e| e.to_string())?;
    }

    Ok(())
}

#[tauri::command]
#[instrument(skip(app_handle, config_name, config_value, value_type), fields(assistant_id, config = config_name))]
pub async fn update_assistant_model_config_value(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
    config_name: String,
    config_value: String,
    value_type: String,
) -> Result<(), String> {
    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;

    // 首先尝试查找是否已存在该配置
    let existing_configs =
        assistant_db.get_assistant_model_configs(assistant_id).map_err(|e| e.to_string())?;

    if let Some(existing_config) = existing_configs.iter().find(|c| c.name == config_name) {
        // 更新现有配置
        assistant_db
            .update_assistant_model_config(existing_config.id, &config_name, &config_value)
            .map_err(|e| e.to_string())?;
    } else {
        // 创建新配置 - 需要获取assistant_model_id
        let models = assistant_db.get_assistant_model(assistant_id).map_err(|e| e.to_string())?;

        let model_id = if let Some(model) = models.first() {
            model.id
        } else {
            // 如果没有模型，创建一个默认模型
            assistant_db.add_assistant_model(assistant_id, 0, "", "").map_err(|e| e.to_string())?
        };

        assistant_db
            .add_assistant_model_config(
                assistant_id,
                model_id,
                &config_name,
                &config_value,
                &value_type,
            )
            .map_err(|e| e.to_string())?;
    }

    let _ = app_handle.emit("assistant_list_changed", ());
    Ok(())
}

// Share and Import Assistant Commands

#[tauri::command]
#[instrument(skip(app_handle), fields(assistant_id))]
pub async fn export_assistant(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
) -> Result<String, String> {
    let assistant_detail = get_assistant(app_handle, assistant_id)?;

    // Convert to share format (exclude model information)
    let share_data = AssistantShareData {
        name: assistant_detail.assistant.name.clone(),
        description: assistant_detail.assistant.description.clone(),
        assistant_type: assistant_detail.assistant.assistant_type.unwrap_or(0),
        prompt: assistant_detail.prompts.first().map(|p| p.prompt.clone()).unwrap_or_default(),
        model_configs: assistant_detail
            .model_configs
            .iter()
            .map(|config| ModelConfigShare {
                name: config.name.clone(),
                value: config.value.clone().unwrap_or_default(),
                value_type: config.value_type.clone(),
            })
            .collect(),
    };

    let shared_assistant = SharedAssistant {
        version: "1.0".to_string(),
        data_type: "assistant".to_string(),
        data: share_data,
    };

    compress_assistant_data(&shared_assistant).map_err(|e| e.to_string())
}

#[tauri::command]
#[instrument(skip(app_handle, share_code, new_name), fields(has_new_name = new_name.is_some()))]
pub async fn import_assistant(
    app_handle: tauri::AppHandle,
    share_code: String,
    new_name: Option<String>,
) -> Result<AssistantDetail, String> {
    // Decompress and validate share code
    let shared_assistant = decompress_assistant_data(&share_code).map_err(|e| e.to_string())?;

    if shared_assistant.data_type != "assistant" {
        return Err("Invalid share code: not an assistant".to_string());
    }

    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;

    // Use provided name or original name with suffix
    let assistant_name =
        new_name.unwrap_or_else(|| format!("{} (导入)", shared_assistant.data.name));

    // Create new assistant
    let new_assistant_id = assistant_db
        .add_assistant(
            &assistant_name,
            &shared_assistant.data.description.unwrap_or_default(),
            Some(shared_assistant.data.assistant_type),
            false,
        )
        .map_err(|e| e.to_string())?;

    // Add prompt
    assistant_db
        .add_assistant_prompt(new_assistant_id, &shared_assistant.data.prompt)
        .map_err(|e| e.to_string())?;

    // Add default model (will need to be configured by user)
    let model_id =
        assistant_db.add_assistant_model(new_assistant_id, 0, "", "").map_err(|e| e.to_string())?;

    // Add model configs
    for config in shared_assistant.data.model_configs {
        assistant_db
            .add_assistant_model_config(
                new_assistant_id,
                model_id,
                &config.name,
                &config.value,
                &config.value_type,
            )
            .map_err(|e| e.to_string())?;
    }

    // Broadcast assistant list update
    let _ = app_handle.emit("assistant_list_changed", ());

    // Return the created assistant detail
    get_assistant(app_handle, new_assistant_id)
}

// Assistant Workspace Commands

#[tauri::command]
#[instrument(skip(app_handle), fields(assistant_id))]
pub async fn get_assistant_workspaces(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
) -> Result<Vec<crate::db::assistant_db::AssistantWorkspace>, String> {
    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    assistant_db.get_assistant_workspaces(assistant_id).map_err(|e| e.to_string())
}

#[tauri::command]
#[instrument(skip(app_handle), fields(assistant_id, path))]
pub async fn add_assistant_workspace(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
    path: String,
) -> Result<(), String> {
    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let llm = LLMDatabase::new(&app_handle).map_err(|e|e.to_string())?;
    management::channel::workspace(&assistant_db,&llm,assistant_id,&serde_json::json!({"action":"add","path":path}),false)?;
    management::notify(&app_handle);
    info!(assistant_id, path = %path, "Added assistant workspace");
    Ok(())
}

#[tauri::command]
#[instrument(skip(app_handle), fields(id))]
pub async fn remove_assistant_workspace(
    app_handle: tauri::AppHandle,
    id: i64,
) -> Result<(), String> {
    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let assistant_id:i64 = assistant_db.conn.query_row("SELECT assistant_id FROM assistant_workspace WHERE id=?1",[id],|r|r.get(0)).map_err(|e|format!("工作区 #{id} 不存在：{e}"))?;
    let llm = LLMDatabase::new(&app_handle).map_err(|e|e.to_string())?;
    management::channel::workspace(&assistant_db,&llm,assistant_id,&serde_json::json!({"action":"remove","workspace_id":id}),false)?;
    management::notify(&app_handle);
    info!(id, "Removed assistant workspace");
    Ok(())
}

#[tauri::command]
#[instrument(skip(app_handle), fields(assistant_id, workspace_id))]
pub async fn set_primary_assistant_workspace(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
    workspace_id: i64,
) -> Result<(), String> {
    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let assistant = assistant_db.get_assistant(assistant_id).map_err(|e| e.to_string())?;
    let workspaces = assistant_db.get_assistant_workspaces(assistant_id).map_err(|e| e.to_string())?;
    let target = workspaces
        .iter()
        .find(|w| w.id == workspace_id)
        .ok_or_else(|| format!("工作区 #{workspace_id} 不存在或不属于助手 #{assistant_id}"))?;
    assistant_db
        .set_primary_assistant_workspace(assistant_id, workspace_id)
        .map_err(|e| e.to_string())?;
    if assistant.assistant_type == Some(4) {
        let llm = LLMDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let _ = management::channel::patch(
            &assistant_db,
            &llm,
            assistant_id,
            &serde_json::json!({ "acp_working_directory": target.path }),
            &serde_json::json!([]),
            false,
        );
    }
    management::notify(&app_handle);
    info!(assistant_id, workspace_id, "Updated primary assistant workspace");
    Ok(())
}
