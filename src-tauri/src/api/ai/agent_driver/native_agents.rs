//! Native Pi RPC, Cursor SDK, OpenCode HTTP/SSE and Kiro/Antigravity ACP adapters. The Node transport
//! is private to these drivers; all application routing uses the shared facade.
use crate::api::ai::agent_driver::capabilities::AttachmentInput;
use super::registry::{AgentDriver, AgentDriverMetadata, AgentInstanceConfig, AgentSessionLookup, AgentSessionHost, PreparedAgentSession, AgentConfigField, AgentConfigValueType};
use super::session::{AgentSessionCapabilities, AgentSessionControl, AgentSessionHandle, AgentPromptContext};
use super::events::{AgentEventIdentity, WindowEventSink, emit_to_window};
use super::failure::{AgentDiagnosticBuffer, AgentFailure, AgentFailureStage, emit_normalized_failure_to_sink};
use super::capabilities::{AgentCapabilities, AgentCapabilityDeclaration};
use super::AgentTurnRequest;
use crate::api::ai::events::ConversationEvent;
use crate::api::ai::agent_activity::{merge_activity, settle_activity, ordered_activities, normalize_tool_activity};
use crate::db::conversation_db::{ConversationDatabase, MessageAttachment, Repository};
use crate::db::llm_db::LLMProviderConfig;
use crate::db::assistant_db::AssistantModelConfig;
use crate::errors::AppError;
use serde_json::{json, Value};
use std::{collections::HashMap, path::PathBuf, sync::{Arc, Mutex, OnceLock, atomic::{AtomicBool, Ordering}}, process::Stdio};
use tokio::{io::{AsyncBufReadExt, AsyncWriteExt, BufReader}, sync::{mpsc, oneshot}, time::{timeout, Duration}};
use tauri::Manager;

pub const DRIVER_IDS: [&str; 5] = ["pi", "cursor", "opencode", "kiro", "antigravity"];
pub const DEFAULT_MODEL: &str = "__agent_default__";
#[path = "native_agents_auth.rs"]
pub(crate) mod auth;
#[path = "antigravity_catalog.rs"]
pub(crate) mod catalog;
#[path = "native_agents_env.rs"]
pub(crate) mod env;
#[path = "native_usage.rs"]
mod usage;
use usage::TurnUsage;
pub fn is_native_agent(id: &str) -> bool { DRIVER_IDS.contains(&id) }
fn error(detail: impl std::fmt::Display) -> AppError { AppError::ProviderError(detail.to_string()) }

#[derive(Clone, Copy)]
pub(super) struct NativeDriver(pub &'static str);
impl NativeDriver {
    fn attachment_input(self) -> AttachmentInput {
        if matches!(self.0, "opencode" | "antigravity" | "kiro") { AttachmentInput::PromptTextWithImagesAndPdf }
        else { AttachmentInput::PromptTextWithImages }
    }

    fn declaration(self) -> AgentCapabilityDeclaration {
        AgentCapabilityDeclaration { respond_permission: Some(self.0 != "cursor"),
            multi_workspace: crate::api::ai::working_directory::driver_supports_multi_workspace(self.0),
            image_input: Some(true), audio_input: Some(false), embedded_context_input: Some(matches!(self.0, "kiro" | "antigravity")),
            resume_session: (self.0 != "kiro").then_some(true), load_session: (self.0 != "kiro").then_some(false),
            ..AgentCapabilityDeclaration::unknown(true, true, self.attachment_input()) }
    }
}

#[async_trait::async_trait]
impl AgentDriver for NativeDriver {
    fn metadata(&self) -> AgentDriverMetadata {
        AgentDriverMetadata { id: self.0, display_name: match self.0 { "pi" => "Pi", "cursor" => "Cursor", "kiro" => "Kiro", "antigravity" => "Antigravity", _ => "OpenCode" },
            message_model_name: self.0,
            operations: AgentSessionCapabilities { attachment_input: self.attachment_input(), cancel_prompt: true, set_config_option: true } }
    }
    fn matches_provider(&self, api_type: &str, _: &[LLMProviderConfig]) -> bool { api_type == self.0 }
    fn config_schema(&self) -> Vec<AgentConfigField> {
        ["agent_node_command", "agent_cli_command", "agent_sdk_directory", "acp_working_directory", "acp_env_vars",
            "antigravity_runtime", "antigravity_harness", "kiro_agent", "kiro_effort", "cursor_api_key",
            "pi_approval", "kiro_autopilot", "antigravity_mode", "antigravity_effort", "cursor_auto_review", "opencode_permission", "tool_review_mode"]
            .iter().map(|name| AgentConfigField { name: name.to_string(), required: false, value_type: AgentConfigValueType::String })
            .chain(std::iter::once(AgentConfigField { name: "proxy_enabled".into(), required: false, value_type: AgentConfigValueType::Boolean })).collect()
    }
    fn capabilities(&self) -> AgentCapabilities { AgentCapabilities::baseline(self.0, self.declaration()) }
    fn prepare(&self, request: &AgentTurnRequest<'_>, instance: &AgentInstanceConfig, model_override: Option<&str>) -> Result<Box<dyn PreparedAgentSession>, AppError> {
        let model = model_override.map(str::to_owned).or_else(|| request.assistant.model.first().map(|model| model.model_code.clone())).filter(|s| !s.is_empty() && s != DEFAULT_MODEL);
        let model_configs = super::launch_args::configs_for_provider(request.assistant, instance.provider_id);
        let mut config = configuration_with_review_default(&model_configs, &instance.configs, model,
            crate::mcp::tool_review::has_configured_review_model(request.feature_configs))?;
        let args = super::launch_args::assistant_args(self.0, &model_configs)?;
        if !args.is_empty() {
            config.wire["additionalArgs"] = json!(args);
        }
        let assistant_model = request.assistant.model.first().map(|saved| saved.model_code.as_str())
            .filter(|code| !code.is_empty() && *code != DEFAULT_MODEL);
        if self.0 == "antigravity" && model_override.is_some() && config.wire["model"].as_str() != assistant_model {
            config.wire["antigravity_effort"] = Value::Null;
        }
        if let Some(overrides) = request.overrides {
            for (key, value) in overrides {
                if !value.is_null() && value.as_str() != Some("") {
                    return Err(error(format!("{} does not support turn override '{key}'; no configuration was ignored", self.0)));
                }
            }
        }
        let proxy = crate::api::ai::config::agent_network_proxy(&instance.configs, request.feature_configs);
        config.apply_proxy(self.0, proxy.as_deref());
        if let Some(role) = &request.native_butler_role { config.wire["butlerInstructions"] = json!(role); }
        Ok(Box::new(Prepared { driver: *self, instance: instance.clone(), config, mcp_scope: None, mcp_payload: None }))
    }
    async fn lookup(&self, _: &tauri::AppHandle, conversation_id: i64) -> Result<Option<AgentSessionLookup>, AppError> {
        let mut entries = sessions().lock().await;
        let key = (self.0, conversation_id);
        if entries.get(&key).is_some_and(|entry| entry.control.tx.is_closed()) { entries.remove(&key); }
        Ok(entries.get(&key).map(|entry| AgentSessionLookup {
            handle: AgentSessionHandle::new(entry.control.clone(), entry.run_id.clone()),
            snapshot: entry.snapshot.lock().unwrap().clone(), run_id: entry.run_id.clone(), binding: None,
        }))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PermissionReview { Manual, Model, Unattended }

#[derive(Clone)]
pub(crate) struct NativeConfig {
    directory_scope: String,
    node: String, pub cwd: PathBuf, env: HashMap<String, String>, wire: Value,
    review: PermissionReview,
}
impl NativeConfig {
    fn load_dispatch_permissions(&mut self, conn: &rusqlite::Connection, cid: i64, driver: &str, provider: i64) -> Result<(), AppError> {
        let startup_permission = match driver {
            "pi" => Some(("pi_approval", "all")),
            "cursor" => Some(("cursor_auto_review", "on")),
            "opencode" => Some(("opencode_permission", "default")),
            _ => None,
        };
        if let Some((key, default)) = startup_permission {
            if self.wire[key].is_null() { self.wire[key] = json!(default); }
        }
        if self.review != PermissionReview::Unattended {
            let selections = super::next_permissions::read_scoped(conn, cid, driver, Some(provider), None, Some(&self.directory_scope))?;
            self.apply_next_permissions(driver, selections)?;
        }
        Ok(())
    }

    fn apply_next_permissions(&mut self, driver: &str, selections: super::next_permissions::Selections) -> Result<(), AppError> {
        for (key, value) in selections {
            let wire_key = match (driver, key.as_str()) {
                ("kiro", "autopilot") => "kiro_autopilot",
                ("pi", "pi_approval") | ("antigravity", "antigravity_mode")
                | ("cursor", "cursor_auto_review") | ("opencode", "opencode_permission") => &key,
                _ => return Err(error(format!("{driver} 不支持保存的权限选项 {key}"))),
            };
            self.wire[wire_key] = json!(value);
        }
        Ok(())
    }

    // Kiro and ordinary Antigravity modes are session RPCs. Only CLI yolo
    // changes Antigravity's launch arguments in addition to its session mode.
    fn live_permission(&self, driver: &str, signature: &mut Value) -> Option<(&'static str, String)> {
        match driver {
            "kiro" => {
                signature.as_object_mut()?.remove("kiro_autopilot");
                Some(("autopilot", self.wire["kiro_autopilot"].as_str().unwrap_or("off").into()))
            }
            "antigravity" => {
                let mode = self.wire["antigravity_mode"].as_str().unwrap_or("default");
                signature["antigravity_mode"] = json!(self.wire["runtime"].as_str().unwrap_or("cli") == "cli" && mode == "yolo");
                Some(("antigravity_mode", mode.into()))
            }
            _ => None,
        }
    }

    fn apply_conversation_permissions(&mut self, driver: &str, kind: &str) {
        if super::unattended::UnattendedKind::of(kind).is_none() { return; }
        self.review = PermissionReview::Unattended;
        self.wire["aipp_review"] = json!(true);
        let configured = self.wire["antigravity_mode"].as_str().map(str::to_owned);
        if let Some((key, value)) = super::unattended::native_wire_permission(driver, configured.as_deref()) {
            self.wire[key] = json!(value);
        }
    }

    pub(crate) fn apply_proxy(&mut self, driver: &str, proxy: Option<&str>) {
        if let Some(proxy) = proxy {
            crate::api::ai::acp::apply_network_proxy_to_env_vars(&mut self.env, proxy);
            if driver == "cursor" {
                self.env.insert("NODE_USE_ENV_PROXY".into(), "1".into());
                self.wire["useProxy"] = json!(true);
            }
        }
    }
    /// Everything a model probe depends on: launcher, working directory, environment and wire settings.
    pub(crate) fn probe_cache_key(&self, driver: &str) -> String {
        let env: std::collections::BTreeMap<_, _> = self.env.iter().collect();
        format!("{driver}:{}:{}:{}:{:?}", self.node, self.cwd.display(), self.wire, env)
    }
}
pub(crate) fn configure_instance(app: &tauri::AppHandle, provider_id: i64, driver: &str, config: &mut NativeConfig) -> Result<(), AppError> {
    if driver == "cursor" {
        config.wire["auth_store"] = json!(auth::cursor_auth_store(app, provider_id)?);
        let managed = env::managed_sdk_directory(app).map_err(error)?;
        let (directory, _) = env::cursor_sdk_directory(&config.cwd, config.wire["sdk_directory"].as_str(), Some(&managed));
        if !directory.is_dir() { return Err(error(format!("Cursor SDK 目录不存在：{}", directory.display()))); }
        if config.wire["additionalDirectories"].as_array().is_some_and(|dirs| !dirs.is_empty()) {
            let version = env::find_cursor_sdk(&directory).and_then(|(_, v)| v)
                .and_then(|v| semver::Version::parse(&v).ok());
            if !version.is_some_and(|v| v >= semver::Version::new(1, 0, 27)) {
                return Err(error("Cursor 多工作区需要 @cursor/sdk 1.0.27 或更高版本，请在提供商设置中检查 SDK"));
            }
        }
        config.wire["sdk_directory"] = json!(directory);
    }
    Ok(())
}
/// Assistant value first, then provider value; blank counts as unset.
fn setting(models: &[AssistantModelConfig], providers: &[LLMProviderConfig], key: &str) -> Option<String> {
    models.iter().find(|c| c.name == key).and_then(|c| c.value.clone())
        .or_else(|| providers.iter().find(|c| c.name == key).map(|c| c.value.clone())).filter(|s| !s.trim().is_empty())
}
pub(crate) fn expand_home(path: &str) -> PathBuf {
    shellexpand::path::tilde_with_context(std::path::Path::new(path), dirs::home_dir).into_owned()
}
/// Bridge environment overrides: dedicated credential fields, then provider and
/// assistant variables (later wins), then the chosen Node's directory on PATH.
pub(crate) fn agent_environment(models: &[AssistantModelConfig], providers: &[LLMProviderConfig], node: &str) -> Result<HashMap<String, String>, AppError> {
    let mut env = HashMap::new();
    if let Some(key) = setting(models, providers, "cursor_api_key") { env.insert("CURSOR_API_KEY".into(), key.trim().to_string()); }
    for raw in providers.iter().filter(|c|c.name == "acp_env_vars").map(|c|c.value.as_str())
        .chain(models.iter().filter(|c|c.name == "acp_env_vars").filter_map(|c|c.value.as_deref())) {
        env.extend(parse_environment(raw)?);
    }
    crate::api::local_agent_dirs::apply(&mut env, providers, crate::api::local_agent_dirs::NATIVE)?;
    with_node_on_path(node, &mut env, std::env::var_os("PATH"), false);
    Ok(env)
}
/// Auto mode puts its chosen runtime first even if an older Node occurs earlier on PATH.
/// Explicit paths keep the existing directory order when already present.
pub(crate) fn with_node_on_path(node: &str, env: &mut HashMap<String, String>, inherited: Option<std::ffi::OsString>, prefer_first: bool) {
    let node = std::path::Path::new(node);
    let Some(directory) = node.is_absolute().then(|| node.parent()).flatten() else { return; };
    let key = env.keys().find(|key| if cfg!(windows) { key.eq_ignore_ascii_case("PATH") } else { key.as_str() == "PATH" }).cloned();
    let current = key.as_ref().and_then(|key| env.get(key)).map(std::ffi::OsString::from).or(inherited).unwrap_or_default();
    let normalize = |path: &std::path::Path| {
        let text = path.to_string_lossy().trim_end_matches(['/', '\\']).to_string();
        if cfg!(windows) { text.to_lowercase() } else { text }
    };
    let directory_key = normalize(directory);
    let mut entries = std::env::split_paths(&current);
    if !prefer_first && entries.any(|entry| normalize(&entry) == directory_key) { return; }
    let remaining = std::env::split_paths(&current).filter(|entry| !current.is_empty() && normalize(entry) != directory_key);
    let Ok(joined) = std::env::join_paths(std::iter::once(directory.to_path_buf()).chain(remaining)) else { return; };
    env.insert(key.unwrap_or_else(|| "PATH".into()), joined.to_string_lossy().into_owned());
}
pub(crate) fn configuration(models: &[AssistantModelConfig], providers: &[LLMProviderConfig], model: Option<String>) -> Result<NativeConfig, AppError> {
    configuration_with_review_default(models, providers, model, false)
}

fn configuration_with_review_default(models: &[AssistantModelConfig], providers: &[LLMProviderConfig], model: Option<String>, review_model_configured: bool) -> Result<NativeConfig, AppError> {
    if setting(&[], providers, crate::api::local_agent_dirs::AGY_PENDING).is_some() {
        return Err(error(crate::api::local_agent_dirs::AGY_NOTICE));
    }
    let get = |key: &str| setting(models, providers, key);
    let cwd = crate::api::ai::working_directory::from_configs(models, providers, true)?;
    if !cwd.is_dir() { return Err(error(format!("Agent working directory does not exist: {}", cwd.display()))); }
    let node = get("agent_node_command").map(|value| value.trim().to_string()).unwrap_or_else(|| "node".into());
    let env = agent_environment(models, providers, &node)?;
    if setting(&[], providers, "acp_additional_args").is_some() {
        return Err(error("此通道不支持提供商级 acp_additional_args，请在助手的「参数与高级」中设置启动参数"));
    }
    let mode = setting(models, &[], "tool_review_mode").or_else(|| setting(&[], providers, "tool_review_mode"));
    let review = crate::mcp::tool_review::agent_permission_uses_model(mode.as_deref(), review_model_configured);
    let wire = json!({ "cwd": cwd, "command": get("agent_cli_command"), "sdk_directory": get("agent_sdk_directory"), "model": model,
        "runtime": get("antigravity_runtime"), "harness": get("antigravity_harness"),
        "kiro_agent": get("kiro_agent"), "kiro_effort": get("kiro_effort"),
        "antigravity_effort": setting(models, &[], "antigravity_effort"),
        "pi_approval": get("pi_approval"), "kiro_autopilot": get("kiro_autopilot"), "antigravity_mode": get("antigravity_mode"),
        "cursor_auto_review": setting(models, &[], "cursor_auto_review"),
        "opencode_permission": setting(models, &[], "opencode_permission"),
        // Part of the session signature, so changing the review mode restarts the native session.
        "aipp_review": review });
    let review = if review { PermissionReview::Model } else { PermissionReview::Manual };
    let directory_scope = crate::api::local_agent_dirs::session_scope(providers, &env, crate::api::local_agent_dirs::NATIVE);
    Ok(NativeConfig { directory_scope, node, cwd, env, wire, review })
}

struct Prepared {
    driver: NativeDriver, instance: AgentInstanceConfig, config: NativeConfig,
    mcp_scope: Option<crate::acp_mcp_bridge::provenance::NativeMcpScope>,
    mcp_payload: Option<String>,
}
#[async_trait::async_trait]
impl PreparedAgentSession for Prepared {
    fn metadata(&self) -> AgentDriverMetadata { self.driver.metadata() }
    async fn finalize(&mut self, app: &tauri::AppHandle, cid: i64, payload: String) -> Result<(), AppError> {
        let resolved = match crate::api::ai::working_directory::resolve_conversation_workspaces(app, cid, true) {
            Ok(resolved) => resolved,
            Err(_) if self.driver.0 == "pi" => Default::default(),
            Err(err) => return Err(err),
        };
        if let Some(primary) = resolved.primary {
            let additional = crate::api::ai::working_directory::verify_and_record_agent_workspaces(
                app, cid, self.driver.0, &primary, &resolved.additional,
            )?;
            if !additional.is_empty() {
                self.config.wire["additionalDirectories"] = json!(additional);
            }
            self.config.wire["cwd"] = json!(primary);
            self.config.cwd = primary;
        }
        configure_instance(app, self.instance.provider_id, self.driver.0, &mut self.config)?;
        let conversation = ConversationDatabase::new(app)?.conversation_repo()?.read(cid)?
            .ok_or_else(|| error(format!("无法读取原生 Agent 权限配置，会话 {cid} 不存在")))?;
        self.config.apply_conversation_permissions(self.driver.0, &conversation.conversation_kind);
        if payload.trim().is_empty() || payload.trim() == "[]" { return Ok(()); }
        use crate::acp_mcp_bridge::*;
        let proxy = ensure_proxy_server(app.clone()).await.map_err(error)?;
        let scope = provenance::NativeMcpScope::new(cid).map_err(error)?;
        let tools_file = scope.attach_selected_tools_file(&payload).map_err(error)?;
        let exe = std::env::current_exe().map_err(error)?;
        let db = crate::db::mcp_db::MCPDatabase::db_path(app).map_err(error)?;
        if let Some(seconds) = native_answer_window(app, &payload).map_err(error)? {
            self.config.wire["mcpAnswerTimeoutMs"] = json!(seconds * 1000);
        }
        self.config.wire["mcp"] = json!({ "type": "stdio", "command": exe, "args": [ACP_MCP_BRIDGE_ARG], "env": {
            (ACP_MCP_DB_PATH_ENV): db, (ACP_MCP_CONVERSATION_ID_ENV): cid.to_string(),
            (ACP_MCP_NATIVE_DUPLICATE_FILTER_ENV): "1", (ACP_MCP_PROXY_ADDR_ENV): proxy.addr,
            (ACP_MCP_PROXY_TOKEN_ENV): scope.token(), (ACP_MCP_SELECTED_TOOLS_FILE_ENV): tools_file,
        }});
        self.mcp_scope = Some(scope);
        self.mcp_payload = Some(payload);
        Ok(())
    }
    async fn acquire(mut self: Box<Self>, host: &dyn AgentSessionHost, cid: i64) -> Result<AgentSessionHandle, AppError> {
        let app = host.app_handle()?.clone();
        let db = ConversationDatabase::new(&app)?;
        self.config.load_dispatch_permissions(&db.get_connection()?, cid, self.driver.0, self.instance.provider_id)?;
        let _account = if self.driver.0 == "antigravity" {
            Some(catalog::gate(self.instance.provider_id).lock_owned().await)
        } else { None };
        let key = (self.driver.0, cid);
        // Include assistant/model/MCP selections as well as provider configuration.
        let mut signature_wire = self.config.wire.clone();
        // The provider gate serializes refresh with acquisition. A successful
        // refresh invalidates reuse without interrupting an in-flight prompt.
        if self.driver.0 == "antigravity" {
            let ticket = catalog::Catalog::open(&app, self.instance.provider_id, &self.config).map_err(error)?;
            signature_wire["catalog_generation"] = json!(ticket.generation);
        }
        let live_permission = self.config.live_permission(self.driver.0, &mut signature_wire);
        if let Some(env) = signature_wire["mcp"]["env"].as_object_mut() {
            env.remove(crate::acp_mcp_bridge::ACP_MCP_PROXY_TOKEN_ENV);
            env.remove(crate::acp_mcp_bridge::ACP_MCP_SELECTED_TOOLS_FILE_ENV);
            if let Some(payload) = &self.mcp_payload {
                env.insert(crate::acp_mcp_bridge::ACP_MCP_SELECTED_TOOLS_ENV.into(), json!(payload));
            }
        }
        let ordered_env: std::collections::BTreeMap<_, _> = self.config.env.iter().collect();
        let signature = format!("{}:{}:{}:{:?}:{:?}", self.instance.config_fingerprint, self.config.node, signature_wire, ordered_env, self.config.review);
        let existing = sessions().lock().await.get(&key).cloned();
        if let Some(entry) = existing {
            if entry.signature == signature && !entry.control.tx.is_closed() {
                if let Some((option, value)) = live_permission {
                    let confirmed = entry.snapshot.lock().unwrap()["config_options"].as_array()
                        .and_then(|options| options.iter().find(|o| o["id"] == option)).is_some_and(|o| o["current_value"] == value);
                    if !confirmed {
                        entry.control.set_config_option(option.into(), value).await?;
                    }
                }
                return Ok(AgentSessionHandle::new(entry.control.clone(), entry.run_id.clone()));
            }
            if !entry.control.tx.is_closed() {
                entry.control.request(json!({"type":"close"})).await?;
                timeout(Duration::from_secs(10), entry.control.tx.closed()).await.map_err(|_|error("Previous native session did not shut down"))?;
            }
        }
        sessions().lock().await.remove(&key);
        let session = db.get_agent_session_id_for_instance(cid, self.driver.0, Some(self.instance.provider_id), &self.config.directory_scope)?;
        let run_id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = mpsc::unbounded_channel();
        let busy = Arc::new(AtomicBool::new(false));
        let control = NativeControl { driver: self.driver, tx, busy: busy.clone() };
        let snapshot = Arc::new(Mutex::new(json!({ "conversation_id":cid, "agent_kind":self.driver.0, "session_id": null, "is_busy":false, "config_options":[] })));
        let (ready_tx, ready_rx) = oneshot::channel();
        let provider_id = self.instance.provider_id;
        let driver = self.driver;
        let actor_snapshot = snapshot.clone();
        let actor_run = run_id.clone();
        let actor_tx = control.tx.clone();
        tauri::async_runtime::spawn(async move { run_actor(app, cid, actor_run, *self, session, rx, actor_tx, busy, actor_snapshot, ready_tx).await; });
        timeout(Duration::from_secs(60), ready_rx).await.map_err(|_| error(format!("{} native initialization timed out [conversation_id={cid}, run_id={run_id}]", driver.0)))?
            .map_err(|_| error(format!("{} initialization actor closed [conversation_id={cid}, run_id={run_id}]", driver.0)))?.map_err(error)?;
        sessions().lock().await.insert(key, Entry { provider_id, control: control.clone(), run_id: run_id.clone(), signature, snapshot });
        Ok(AgentSessionHandle::new(control, run_id))
    }
}

#[derive(Clone)]
struct Entry { provider_id: i64, control: NativeControl, run_id: String, signature: String, snapshot: Arc<Mutex<Value>> }
fn sessions() -> &'static tokio::sync::Mutex<HashMap<(&'static str, i64), Entry>> {
    static SESSIONS: OnceLock<tokio::sync::Mutex<HashMap<(&'static str, i64), Entry>>> = OnceLock::new();
    SESSIONS.get_or_init(Default::default)
}
pub(crate) async fn release_conversation(conversation_id: i64) {
    let mut entries = sessions().lock().await;
    for driver in DRIVER_IDS {
        if let Some(entry) = entries.remove(&(driver, conversation_id)) {
            let _ = entry.control.tx.send(Command::Shutdown);
        }
    }
}
enum Command {
    Shutdown,
    Prompt { id: i64, text: String, attachments: Vec<MessageAttachment>, window: tauri::Window },
    Request { wire: Value, reply: oneshot::Sender<Result<Value, String>> },
    Reply { turn: i64, request_id: String, value: String },
    Answer { turn: i64, request_id: String, answers: Value },
    InteractionFailed { turn: i64, error: String },
}
#[derive(Clone)]
struct NativeControl { driver: NativeDriver, tx: mpsc::UnboundedSender<Command>, busy: Arc<AtomicBool> }
impl NativeControl {
    async fn request(&self, wire: Value) -> Result<Value, AppError> {
        let (reply, receiver) = oneshot::channel();
        let steering = wire["type"] == "steer";
        self.tx.send(Command::Request { wire, reply }).map_err(error)?;
        // Steering may be acknowledged after a long-running tool returns. A
        // local timeout would resend input that the native turn already owns.
        if steering { return receiver.await.map_err(error)?.map_err(error); }
        timeout(Duration::from_secs(35), receiver).await.map_err(|_| error(format!("{} control response timed out", self.driver.0)))?
            .map_err(error)?.map_err(error)
    }
}
#[async_trait::async_trait]
impl AgentSessionControl for NativeControl {
    fn metadata(&self) -> AgentDriverMetadata { self.driver.metadata() }
    fn send_prompt(&self, id: i64, text: String, attachments: Vec<MessageAttachment>, context: &dyn AgentPromptContext) -> Result<(), AppError> {
        let window = context.window()?;
        self.busy.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).map_err(|_|error("Native agent already has an active prompt"))?;
        self.tx.send(Command::Prompt { id, text, attachments, window }).map_err(|e| { self.busy.store(false, Ordering::SeqCst); error(e) })
    }
    async fn steer(&self, turn: String, text: String, images: Vec<MessageAttachment>) -> Result<(), AppError> {
        let images = crate::utils::prompt_image::agent_images(images).await.map_err(error)?;
        self.request(json!({"type":"steer","turn":turn,"text":text,"images":images})).await.map(|_| ())
    }
    async fn cancel_current_prompt(&self) -> Result<(), AppError> { self.request(json!({"type":"cancel"})).await.map(|_| ()) }
    async fn set_config_option(&self, key: String, value: String) -> Result<(), AppError> { self.request(json!({"type":"config", "key":key,"value":value})).await.map(|_| ()) }
}

struct BridgeFiles(PathBuf);
impl Drop for BridgeFiles { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
async fn bridge_files() -> Result<BridgeFiles, String> {
    let dir = std::env::temp_dir().join(format!("aipp-native-agents-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir(&dir).await.map_err(|e| e.to_string())?;
    let files = BridgeFiles(dir);
    for (name, content) in [
        ("bridge.mjs", include_str!("native_agents/bridge.mjs")),
        ("common.mjs", include_str!("native_agents/common.mjs")),
        ("pi.mjs", include_str!("native_agents/pi.mjs")),
        ("pi-extension.mjs", include_str!("native_agents/pi-extension.mjs")),
        ("cursor.mjs", include_str!("native_agents/cursor.mjs")),
        ("opencode.mjs", include_str!("native_agents/opencode.mjs")),
        ("opencode-workspaces.mjs", include_str!("native_agents/opencode-workspaces.mjs")),
        ("acp-native.mjs", include_str!("native_agents/acp-native.mjs")),
        ("auth-browser.mjs", include_str!("native_agents/auth-browser.mjs")),
        ("tools.mjs", include_str!("native_agents/tools.mjs")),
    ] { tokio::fs::write(files.0.join(name), content).await.map_err(|e| e.to_string())?; }
    Ok(files)
}

type PendingRequest = (Value, oneshot::Sender<Result<Value, String>>);

fn handle_bridge_response(
    frame: &Value, pending: Option<PendingRequest>,
    apply_config: impl FnOnce(&Value) -> Result<(), String>,
) -> Result<(), String> {
    let result = match frame["ok"].as_bool() {
        Some(true) => Ok(frame["data"].clone()),
        Some(false) => Err(frame["error"].as_str().unwrap_or("Native response omitted error detail").to_string()),
        None => Err("Native response omitted boolean ok status".into()),
    };
    let Some((request, reply)) = pending else { return result.map(drop); };
    if request["type"] == "steer" {
        let _ = reply.send(result);
        return Ok(());
    }
    let is_config = request["type"] == "config";
    if is_config && frame["config_rejected"] == true && frame["ok"] == false && frame["error"].is_string() {
        // The driver rejected this setting. The current turn and session can continue.
        let _ = reply.send(result);
        return Ok(());
    }
    let result = result.and_then(|data| {
        if is_config { apply_config(&request)?; }
        Ok(data)
    });
    let session_result = result.as_ref().map(|_| ()).map_err(Clone::clone);
    let _ = reply.send(result);
    session_result
}

fn is_native_output(frame: &Value) -> bool {
    match frame["type"].as_str() {
        Some("text") => frame["text"].as_str().is_some_and(|s| !s.is_empty()),
        Some("activity") => frame["id"].is_string(),
        _ => false,
    }
}

// Antigravity CLI reports a full plan in the successful update_steps tool call.
// Read the merged activity: a completion update may omit the original arguments.
fn antigravity_plan(activity: &Value) -> Option<Vec<Value>> {
    if activity["status"] != "success" || activity["metadata"]["tool"] != "update_steps"
        || !activity["metadata"]["server"].is_null() {
        return None;
    }
    activity["input"]["steps"].as_array()?.iter().map(|step| {
        let title = step["title"].as_str()?.trim();
        if title.is_empty() { return None; }
        let status = match step["status"].as_str()? {
            "pending" => "pending",
            "in_progress" => "in_progress",
            "done" => "completed",
            _ => return None,
        };
        Some(json!({"content":title, "priority":"medium", "status":status}))
    }).collect()
}

fn native_todo_plan(todos: &Value) -> Option<Vec<Value>> {
    todos.as_array()?.iter().map(|todo| {
        let content = todo["content"].as_str()?.trim();
        if content.is_empty() { return None; }
        let status = match todo["status"].as_str()? {
            "inProgress" => "in_progress",
            status @ ("pending" | "in_progress" | "completed" | "cancelled") => status,
            _ => return None,
        };
        Some(json!({"content":content, "status":status, "priority":todo["priority"].as_str().unwrap_or("medium")}))
    }).collect()
}

struct ActiveTurn { id: i64, wire_turn: String, text: String, window: tauri::Window, activities: HashMap<String, Value>, last_activity_save: tokio::time::Instant, usage: Option<TurnUsage>, _mcp_prompt: Option<crate::acp_mcp_bridge::provenance::NativeMcpPrompt>, questions: Vec<tauri::async_runtime::JoinHandle<()>> }
impl Drop for ActiveTurn { fn drop(&mut self) { for task in &self.questions { task.abort(); } } }

impl ActiveTurn {
    fn new(id: i64, wire_turn: String, window: tauri::Window) -> Self {
        Self { id, wire_turn, window, text: String::new(), activities: HashMap::new(),
            last_activity_save: tokio::time::Instant::now(), usage: None, _mcp_prompt: None, questions: Vec::new() }
    }

    fn begin(&mut self, app: &tauri::AppHandle, identity: &mut AgentEventIdentity, prepared: &Prepared,
        snapshot: &Mutex<Value>, native_session: &str) -> Result<(), String> {
        identity.response_message_id = Some(self.id);
        identity.turn_id = Some(self.wire_turn.clone());
        super::persistence::persist_session_id(app, identity, identity.run_id.as_deref(), native_session, &prepared.config.directory_scope)?;
        self._mcp_prompt = prepared.mcp_scope.as_ref().map(|scope| scope.begin_prompt(self.id)).transpose()?;
        {
            let mut state = snapshot.lock().unwrap();
            state["current_turn_id"] = json!(self.wire_turn);
            state["is_busy"] = json!(true);
        }
        publish_snapshot(app, identity, prepared.driver, snapshot)
    }
}

async fn run_actor(app: tauri::AppHandle, cid: i64, run: String, mut prepared: Prepared, session: Option<String>,
    mut commands: mpsc::UnboundedReceiver<Command>, tx: mpsc::UnboundedSender<Command>, busy: Arc<AtomicBool>, snapshot: Arc<Mutex<Value>>, ready: oneshot::Sender<Result<(), String>>) {
    let driver = prepared.driver;
    let mut identity = AgentEventIdentity::new(driver.0, cid).with_instance(prepared.instance.provider_id).with_run(&run);
    let diagnostics = AgentDiagnosticBuffer::for_environment(&prepared.config.env);
    let mut ready = Some(ready);
    let mut active: Option<ActiveTurn> = None;
    let supports_wake = matches!(driver.0, "pi" | "opencode");
    let mut pending_prompt: Option<ActiveTurn> = None;
    let mut previous: Option<(String, i64, tauri::Window)> = None;
    let mut failure_stage = AgentFailureStage::NativeSession;
    // A user may reserve the actor just before its unsolicited wake reaches Rust.
    let mut user_reserved = false;
    let mut process = None;
    let mut stderr_task = None;
    // Keep bridge-owned unpack directories alive until after process-tree
    // termination; Windows cannot remove a running harness's files.
    let bridge = bridge_files().await;
    let result: Result<(), String> = async {
        let catalog = if driver.0 == "antigravity" {
            Some(catalog::Catalog::open(&app, prepared.instance.provider_id, &prepared.config)?)
        } else { None };
        let files = bridge.as_ref().map_err(Clone::clone)?;
        prepared.config.wire["temp_root"] = json!(files.0);
        let node = env::prepare_bridge_launch(driver.0, &mut prepared.config).await?;
        let mut command = tokio::process::Command::new(&node);
        command.arg(files.0.join("bridge.mjs")).current_dir(&prepared.config.cwd).envs(&prepared.config.env)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        #[cfg(windows)] { command.creation_flags(0x08000000); }
        #[cfg(unix)] { command.process_group(0); }
        process = Some(command.spawn().map_err(|e| format!("{} Node bridge spawn failed: {e}", driver.0))?);
        let child = process.as_mut().unwrap();
        let mut stdin = child.stdin.take().ok_or("Native bridge stdin missing")?;
        let mut lines = BufReader::new(child.stdout.take().ok_or("Native bridge stdout missing")?).lines();
        let mut stderr = BufReader::new(child.stderr.take().ok_or("Native bridge stderr missing")?).lines();
        let buffer = diagnostics.clone();
        stderr_task = Some(tokio::spawn(async move { while let Ok(Some(line)) = stderr.next_line().await { buffer.push(line); } }));
        prepared.config.wire["session"] = json!(session);
        write_frame(&mut stdin, &json!({"type":"init","id":"init","driver":driver.0,"config":prepared.config.wire})).await?;
        let init = timeout(Duration::from_secs(55), lines.next_line()).await.map_err(|_| "Native initialization response timed out")?
            .map_err(|e| e.to_string())?.ok_or("Native bridge closed during initialization")?;
        let frame: Value = serde_json::from_str(&init).map_err(|e| format!("Invalid native initialization frame: {e}"))?;
        if frame["type"] != "response" || frame["id"] != "init" || frame["ok"] != true {
            return Err(format!("{} native initialization/resume failed: {}", driver.0, frame["error"]));
        }
        let native_session = frame["data"]["session"].as_str().filter(|s| !s.is_empty()).ok_or("Native bridge returned no session identity")?.to_string();
        identity = identity.clone().with_session(&native_session);
        {
            let mut state = snapshot.lock().unwrap();
            for key in ["load_session_supported", "session_resume_supported"] {
                if let Some(value) = frame["data"][key].as_bool() { state[key] = json!(value); }
            }
            if let Some(capabilities) = frame["data"]["prompt_capabilities"].as_object() {
                state["prompt_capabilities"] = json!(capabilities);
            }
            state["session_id"] = json!(native_session);
        }
        if let Some(options) = frame["data"]["config_options"].as_array() {
            if let Some(catalog) = &catalog { catalog.observe(&app, options); }
            snapshot.lock().unwrap()["config_options"] = json!(options);
        }
        if ready.take().unwrap().send(Ok(())).is_err() { return Err("Session acquisition caller disappeared".into()); }
        let mut requests: HashMap<String, PendingRequest> = HashMap::new();
        let mut next_id = 0u64;
        let mut cancel_deadline = None;
        loop {
            tokio::select! {
                command = commands.recv() => {
                    let command = command.unwrap_or(Command::Shutdown);
                    let mut wire = match command {
                        Command::Shutdown => {
                            if active.is_some() || pending_prompt.is_some() {
                                failure_stage = AgentFailureStage::Shutdown;
                                return Err("本地智能体会话已关闭，本轮执行中断".into());
                            }
                            break;
                        }
                        Command::Prompt { id, text, attachments, window } => {
                            let prompt = ActiveTurn::new(id, id.to_string(), window);
                            if supports_wake {
                                if pending_prompt.is_some() { return Err("Native session received overlapping user prompts".into()); }
                                pending_prompt = Some(prompt);
                                user_reserved = true;
                            } else {
                                if active.is_some() { return Err("Native session received overlapping prompts".into()); }
                                active = Some(prompt);
                                active.as_mut().unwrap().begin(&app, &mut identity, &prepared, &snapshot, &native_session)?;
                            }
                            let (pdfs, images): (Vec<_>, Vec<_>) = attachments.into_iter().partition(|a|
                                a.attachment_type == crate::db::conversation_db::AttachmentType::PDF);
                            let documents: Vec<_> = pdfs.iter().filter_map(|a| a.attachment_url.as_ref()).collect();
                            let has_image_paths = images.iter().all(|a| a.attachment_url.as_deref().is_some_and(|p| std::path::Path::new(p).is_absolute()));
                            let images = crate::utils::prompt_image::agent_images(images).await?;
                            json!({"type":"prompt","text":text,"turn":id.to_string(),"images":images,"documents":documents,"hasImagePaths":has_image_paths})
                        }
                        Command::Request { mut wire, reply } => {
                            if wire["type"] == "cancel" {
                                if let Some(turn) = active.as_mut() { for task in turn.questions.drain(..) { task.abort(); } }
                                if active.is_some() { cancel_deadline = Some(tokio::time::Instant::now() + Duration::from_secs(20)); }
                                if let Some(scope) = &prepared.mcp_scope { scope.cancel_prompt(); }
                                super::approval::cancel_app_requests_for_scope(&app, &super::approval::AgentRequestScope::native(driver.0, Some(prepared.instance.provider_id), cid, &run)).await;
                            }
                            if wire["type"] == "close" {
                                if active.is_some() || pending_prompt.is_some() { let _ = reply.send(Err("Cannot replace an active native agent session".into())); continue; }
                                let _ = write_frame(&mut stdin, &json!({"type":"close"})).await;
                                let _ = reply.send(Ok(Value::Null)); break;
                            }
                            next_id += 1;
                            wire["id"] = json!(next_id.to_string());
                            requests.insert(next_id.to_string(), (wire.clone(), reply));
                            wire
                        }
                        Command::Reply { turn, request_id, value } => {
                            if active.as_ref().map(|t|t.id) != Some(turn) { continue; }
                            json!({"type":"reply", "request_id":request_id,"value":value})
                        },
                        Command::Answer { turn, request_id, answers } => {
                            if active.as_ref().map(|t|t.id) != Some(turn) { continue; }
                            json!({"type":"answer", "request_id":request_id,"answers":answers})
                        },
                        Command::InteractionFailed { turn, error } => {
                            if active.as_ref().map(|t|t.id) != Some(turn) { continue; }
                            return Err(error);
                        }
                    };
                    if wire.get("id").is_none() { next_id += 1; wire["id"] = json!(next_id.to_string()); }
                    write_frame(&mut stdin, &wire).await?;
                }
                line = lines.next_line() => {
                    let line = line.map_err(|e| e.to_string())?.ok_or("Native bridge stdout closed unexpectedly")?;
                    let frame: Value = serde_json::from_str(&line).map_err(|e| format!("Invalid native event JSON: {e}"))?;
                    if frame["type"] == "fatal" { return Err(frame["error"].as_str().unwrap_or("Native fatal frame omitted error detail").into()); }
                    if frame["type"] == "config_options" {
                        let options = frame["options"].as_array().ok_or("Native configuration update omitted options")?;
                        if let Some(catalog) = &catalog { catalog.observe(&app, options); }
                        snapshot.lock().unwrap()["config_options"] = json!(options);
                        publish_snapshot(&app, &identity, driver, &snapshot)?;
                        continue;
                    }
                    if frame["type"] == "response" {
                        let pending = frame["id"].as_str().and_then(|id| requests.remove(id));
                        handle_bridge_response(&frame, pending, |wire| {
                            let key = wire["key"].as_str().unwrap_or_default();
                            let value = wire["value"].clone();
                            let mut state = snapshot.lock().unwrap();
                            let options = state["config_options"].as_array_mut().unwrap();
                            if let Some(option) = options.iter_mut().find(|option| option["id"] == key) { option["current_value"] = value; }
                            else { options.push(json!({"id":key,"name":key,"category":key,"current_value":value,"options":[]})); }
                            drop(state);
                            publish_snapshot(&app, &identity, driver, &snapshot)
                        })?;
                        continue;
                    }
                    if supports_wake && frame["type"] == "prompt_started" {
                        let prompt = pending_prompt.take().ok_or("Unexpected native prompt_started")?;
                        if active.is_some() || frame["turn"] != prompt.wire_turn {
                            return Err("Native bridge started a different or overlapping user turn".into());
                        }
                        active = Some(prompt);
                        user_reserved = false;
                        active.as_mut().unwrap().begin(&app, &mut identity, &prepared, &snapshot, &native_session)?;
                        continue;
                    }
                    if supports_wake && frame["type"] == "wake" {
                        let Some((parent_turn, parent, window)) = previous.take() else {
                            return Err("Native bridge reported a background turn without a completed parent".into());
                        };
                        let wire_turn = frame["turn"].as_str().filter(|id| id.starts_with("wake:")).ok_or("Invalid native wake turn ID")?;
                        if active.is_some() || frame["after"] != parent_turn || frame["session"] != native_session {
                            return Err("Native background turn does not match the completed session and turn".into());
                        }
                        if !super::background::can_continue(&app, cid, parent)? {
                            if pending_prompt.is_some() { return Err(format!("Native session {native_session} lost ownership before the queued prompt started")); }
                            break;
                        }
                        user_reserved |= busy.swap(true, Ordering::SeqCst);
                        let wake_identity = identity.clone().with_turn(wire_turn);
                        let id = super::background::create_reply(&app, &wake_identity, parent, driver.metadata()).map_err(|e| e.to_string())?;
                        active = Some(ActiveTurn::new(id, wire_turn.to_owned(), window));
                        active.as_mut().unwrap().begin(&app, &mut identity, &prepared, &snapshot, &native_session)?;
                        continue;
                    }
                    let Some(turn) = active.as_mut() else { continue; };
                    if frame["turn"] != turn.wire_turn { continue; }
                    if turn.text.is_empty() && turn.activities.is_empty() && is_native_output(&frame) {
                        app.state::<crate::state::activity_state::ConversationActivityManager>()
                            .set_agent_streaming(&app, &identity, turn.id).await;
                    }
                    match frame["type"].as_str() {
                        Some("usage") => {
                            if let Ok(report) = serde_json::from_value(frame["usage"].clone()) {
                                let usage = turn.usage.get_or_insert_with(TurnUsage::default);
                                usage.add(driver.0, report);
                                let saved = ConversationDatabase::new(&app).map_err(AppError::from).and_then(|db| {
                                    db.message_repo()?.update_agent_usage(turn.id, usage.input, usage.output, &usage.metadata())?;
                                    Ok(())
                                });
                                if let Err(error) = saved {
                                    tracing::warn!(conversation_id = cid, message_id = turn.id, %error, "Failed to persist native token usage");
                                }
                            }
                        }
                        Some("text") => { turn.text.push_str(frame["text"].as_str().ok_or("Native text frame omitted text")?); publish_text(&identity, turn, false); }
                        Some("plan") if matches!(driver.0, "cursor" | "opencode") => {
                            if let Some(entries) = native_todo_plan(&frame["todos"]) {
                                snapshot.lock().unwrap()["plan"] = Value::Array(entries);
                                publish_snapshot(&app, &identity, driver, &snapshot)?;
                            }
                        }
                        Some("activity") => {
                            let id = frame["id"].as_str().ok_or("Native activity omitted ID")?.to_string();
                            let mut activity = merge_activity(turn.activities.get(&id), &frame, turn.text.chars().count(), turn.activities.len() as u64);
                            if driver.0 != "pi" { normalize_tool_activity(driver.0, &mut activity); }
                            activity["conversation_id"] = json!(cid);
                            activity["response_message_id"] = json!(turn.id);
                            activity["item_id"] = json!(format!("{}:{id}", turn.id));
                            activity["agent_kind"] = json!(driver.0);
                            activity["session_id"] = json!(native_session);
                            let previous = turn.activities.insert(id, activity.clone());
                            if driver.0 == "antigravity" && previous.as_ref().is_none_or(|item| item["status"] != "success") {
                                if let Some(entries) = antigravity_plan(&activity) {
                                    snapshot.lock().unwrap()["plan"] = Value::Array(entries);
                                    publish_snapshot(&app, &identity, driver, &snapshot)?;
                                }
                            }
                            if should_save_activity(previous.as_ref(), &activity, turn.last_activity_save.elapsed()) {
                                let db = ConversationDatabase::new(&app).map_err(|e| e.to_string())?;
                                let repo = db.message_repo().map_err(|e| e.to_string())?;
                                repo.checkpoint_agent_activities(turn.id, &turn.text, &ordered_activities(&turn.activities))
                                    .map_err(|e| format!("保存智能体执行记录失败：{e}"))?;
                                turn.last_activity_save = tokio::time::Instant::now();
                            }
                            let _ = emit_to_window(&turn.window, identity.clone(), ConversationEvent { r#type:"agent_activity".into(), data:activity });
                        }
                        Some("permission") => {
                            if cancel_deadline.is_some() {
                                let reject = frame["options"].as_array().and_then(|items|items.iter().find(|item|item["kind"] == "reject_once")).ok_or("Late permission omitted rejection choice")?;
                                write_frame(&mut stdin, &json!({"type":"reply","request_id":frame["id"],"value":reject["id"]})).await?;
                                continue;
                            }
                            let prompt = prepared.mcp_scope.as_ref().map(|s| s.current_prompt()).transpose()?.flatten();
                            queue_permission(&app, &identity, turn.id, &frame, tx.clone(), &prepared, prompt.as_ref()).await?;
                        }
                        Some("question") => {
                            if cancel_deadline.is_some() {
                                write_frame(&mut stdin, &json!({"type":"answer","request_id":frame["id"],"answers":null})).await?;
                                continue;
                            }
                            turn.questions.push(queue_question(&app, &identity, turn.id, &frame, tx.clone())?);
                        }
                        Some("done") => {
                            if let Some(detail) = frame["error"].as_str() { return Err(detail.into()); }
                            let cancelled = frame["cancelled"] == true || cancel_deadline.is_some();
                            for activity in turn.activities.values_mut() {
                                if settle_activity(activity, cancelled, None) {
                                    let _ = emit_to_window(&turn.window, identity.clone(), ConversationEvent { r#type:"agent_activity".into(), data:activity.clone() });
                                }
                            }
                            let final_text = if cancelled { Some("") } else { frame["final_text"].as_str() };
                            if turn.text.is_empty() {
                                if let Some(text) = final_text { turn.text.push_str(text); }
                            }
                            persist_success(&app, turn, final_text)?;
                            publish_text(&identity, turn, true);
                            let _ = emit_to_window(&turn.window, identity.clone(), ConversationEvent { r#type:"stream_complete".into(), data:json!({"conversation_id":cid,"response_message_id":turn.id,"has_response":!turn.text.is_empty()}) });
                            if !cancelled {
                                use crate::api::ai::agent_completion::{handle_agent_success, AgentKind};
                                let kind = match driver.0 { "pi" => AgentKind::Pi, "cursor" => AgentKind::Cursor, "kiro" => AgentKind::Kiro, "antigravity" => AgentKind::Antigravity, _ => AgentKind::OpenCode };
                                handle_agent_success(&app, &turn.window, cid, &turn.text, turn.id, kind).await;
                            }
                            if let Some(manager) = app.try_state::<crate::state::activity_state::ConversationActivityManager>() { manager.clear_agent_focus(&app, &identity, false).await; }
                            let completed_window = turn.window.clone();
                            previous = (supports_wake && !cancelled).then(|| (turn.wire_turn.clone(), turn.id, turn.window.clone()));
                            active = None;
                            busy.store(user_reserved, Ordering::SeqCst);
                            cancel_deadline = None;
                            super::approval::cancel_app_requests_for_scope(&app, &super::approval::AgentRequestScope::native(driver.0, Some(prepared.instance.provider_id), cid, &run)).await;
                            snapshot.lock().unwrap()["current_turn_id"] = Value::Null;
                            snapshot.lock().unwrap()["is_busy"] = json!(user_reserved);
                            publish_snapshot(&app, &identity, driver, &snapshot)?;
                            crate::api::ai_api::native_queue::finish_turn(&app, &completed_window, cid, &run, !cancelled).await;
                        }
                        _ => {}
                    }
                }
                _ = tokio::time::sleep(Duration::from_secs(900)), if active.is_none() && pending_prompt.is_none() => { let _ = write_frame(&mut stdin, &json!({"type":"close"})).await; break; }
                _ = tokio::time::sleep_until(cancel_deadline.unwrap_or_else(||tokio::time::Instant::now() + Duration::from_secs(86400))), if cancel_deadline.is_some() => {
                    return Err("Native cancel did not reach a terminal event within 20 seconds; terminating its process tree".into());
                }
            }
        }
        Ok(())
    }.await;
    if let Some(child) = process.as_mut() { terminate_tree(child).await; }
    if let Some(task) = stderr_task { let _ = timeout(Duration::from_secs(2), task).await; }
    if let Err(detail) = result {
        let detail = diagnostics.sanitize(&detail);
        if let Some(ready) = ready { let _ = ready.send(Err(format!("{detail} [driver={}, conversation_id={cid}, run_id={run}]; {:?}", driver.0, diagnostics.diagnostics(None, None)))); }
        for mut turn in active.into_iter().chain(pending_prompt) {
            for activity in turn.activities.values_mut() {
                let interrupted = failure_stage == AgentFailureStage::Shutdown;
                if settle_activity(activity, interrupted, if interrupted { None } else { Some(&detail) }) {
                    let _ = emit_to_window(&turn.window, identity.clone(), ConversationEvent { r#type:"agent_activity".into(), data:activity.clone() });
                }
            }
            let failure = AgentFailure::new(identity.clone().with_response_message(turn.id), failure_stage, detail.clone())
                .with_process_diagnostics(diagnostics.diagnostics(process.as_mut().and_then(|p|p.try_wait().ok().flatten()).map(|s|s.to_string()), None));
            let activities = ordered_activities(&turn.activities);
            if let Err(error) = emit_normalized_failure_to_sink(&app, &WindowEventSink(&turn.window), failure, driver.metadata().display_name, Some(&activities)) {
                tracing::error!(conversation_id = cid, %run, %error, "Native agent failure publication incomplete");
            }
            if let Some(manager) = app.try_state::<crate::state::activity_state::ConversationActivityManager>() { manager.clear_agent_focus(&app, &identity, false).await; }
        }
        crate::api::ai_api::native_queue::resolve_handoff(cid, &run, Err(error(format!("{} 执行异常结束：{detail}", driver.0))));
    }
    super::approval::cancel_app_requests_for_scope(&app, &super::approval::AgentRequestScope::native(driver.0, Some(prepared.instance.provider_id), cid, &run)).await;
    busy.store(false, Ordering::SeqCst);
    let _ = super::events::emit_to_chat_windows(&app, identity, ConversationEvent { r#type: "acp_session_state_snapshot".into(), data:json!({"state":null}) });
}

fn publish_snapshot(app: &tauri::AppHandle, identity: &AgentEventIdentity, driver: NativeDriver, snapshot: &Mutex<Value>) -> Result<(), String> {
    let state = snapshot.lock().map_err(|_|"Native snapshot lock poisoned")?.clone();
    let payload = super::capabilities::snapshot_event_payload(driver.0, driver.declaration(), Some(&state)).map_err(|e|e.to_string())?;
    super::events::emit_to_chat_windows(app, identity.clone(), ConversationEvent { r#type:"acp_session_state_snapshot".into(), data:payload })
}

async fn terminate_tree(child: &mut tokio::process::Child) {
    if let Some(pid) = child.id() {
        #[cfg(windows)] {
            let mut kill = tokio::process::Command::new("taskkill.exe");
            kill.args(["/PID", &pid.to_string(), "/T", "/F"]).creation_flags(0x08000000);
            let _ = timeout(Duration::from_secs(5), kill.output()).await;
        }
        #[cfg(unix)] {
            let _ = tokio::process::Command::new("kill").args(["-TERM", "--", &format!("-{pid}")]).output().await;
        }
    }
    let _ = child.kill().await;
}

fn parse_environment(value: &str) -> Result<HashMap<String, String>, AppError> {
    if value.trim_start().starts_with('{') { return serde_json::from_str(value).map_err(|e|error(format!("Invalid agent environment JSON: {e}"))); }
    let mut env = HashMap::new();
    for line in value.lines().map(str::trim).filter(|line|!line.is_empty() && !line.starts_with('#')) {
        let (key, value) = line.split_once('=').filter(|(key,_)|!key.trim().is_empty()).ok_or_else(||error("Agent environment lines must use KEY=VALUE"))?;
        env.insert(key.trim().into(), value.trim().into());
    }
    Ok(env)
}

async fn write_frame(stdin: &mut tokio::process::ChildStdin, frame: &Value) -> Result<(), String> {
    stdin.write_all(format!("{frame}\n").as_bytes()).await.map_err(|e| e.to_string())?;
    stdin.flush().await.map_err(|e| e.to_string())
}

fn parse_models(data: &Value) -> Result<Vec<(String, String)>, String> {
    data.as_array().ok_or("Native models response is not an array")?.iter().map(|model| {
        let id = model["id"].as_str().filter(|s| !s.is_empty()).ok_or("Native model omitted ID")?;
        Ok((id.into(), model["name"].as_str().unwrap_or(id).into()))
    }).collect()
}

pub(crate) async fn probe_models(driver: &str, mut config: NativeConfig) -> Result<Vec<(String, String)>, String> {
    if !is_native_agent(driver) { return Err(format!("Unknown native agent driver: {driver}")); }
    let files = bridge_files().await?;
    config.wire["temp_root"] = json!(files.0);
    let node = env::prepare_bridge_launch(driver, &mut config).await?;
    let mut command = tokio::process::Command::new(&node);
    command.arg(files.0.join("bridge.mjs")).current_dir(&config.cwd).envs(&config.env)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)] { command.creation_flags(0x08000000); }
    #[cfg(unix)] { command.process_group(0); }
    let mut child = command.spawn().map_err(|e|format!("{driver} model discovery spawn failed: {e}"))?;
    let diagnostics = AgentDiagnosticBuffer::for_environment(&config.env);
    let buffer = diagnostics.clone();
    let mut stderr = BufReader::new(child.stderr.take().ok_or("Probe stderr missing")?).lines();
    let stderr_task = tokio::spawn(async move { while let Ok(Some(line)) = stderr.next_line().await { buffer.push(line); } });
    let result = timeout(Duration::from_secs(55), async {
        let mut stdin = child.stdin.take().ok_or("Probe stdin missing")?;
        let mut lines = BufReader::new(child.stdout.take().ok_or("Probe stdout missing")?).lines();
        write_frame(&mut stdin, &json!({"type":"probe","id":"probe","driver":driver,"config":config.wire})).await?;
        loop {
            let line = lines.next_line().await.map_err(|e|e.to_string())?.ok_or("Probe stdout closed")?;
            let frame: Value = serde_json::from_str(&line).map_err(|e|format!("Invalid model discovery JSON: {e}"))?;
            if frame["type"] == "fatal" { return Err(frame["error"].to_string()); }
            if frame["id"] != "probe" { continue; }
            if frame["ok"] != true { return Err(frame["error"].to_string()); }
            return parse_models(&frame["data"]);
        }
    }).await.unwrap_or_else(|_|Err(format!("{driver} model discovery timed out")));
    if result.is_ok() {
        // The list is all the caller needs. A Windows process-tree kill alone takes ~0.5s, so tear
        // the bridge down off the request path; the unpacked bridge files outlive its processes.
        tokio::spawn(async move {
            terminate_tree(&mut child).await;
            let _ = timeout(Duration::from_secs(2), stderr_task).await;
            drop(files);
        });
        return result;
    }
    terminate_tree(&mut child).await;
    let _ = timeout(Duration::from_secs(2), stderr_task).await;
    result.map_err(|e|format!("{}; diagnostics: {:?}", diagnostics.sanitize(&e), diagnostics.diagnostics(child.try_wait().ok().flatten().map(|s|s.to_string()), None)))
}
pub(crate) async fn light_text(driver: &str, mut config: NativeConfig, cwd: &std::path::Path, model: Option<&str>, prompt: &str) -> Result<crate::api::ai::light_model::Reply, String> {
    config.cwd = cwd.to_owned();
    config.wire["cwd"] = json!(cwd);
    config.wire["model"] = json!(model);
    config.wire["temp_root"] = json!(cwd);
    let node = env::prepare_bridge_launch(driver, &mut config).await?;
    let result = env::bridge_call(&node, cwd, &config.env,
        json!({"type":"light_text", "id":"light", "driver":driver, "config":config.wire, "text":prompt}),
        Duration::from_secs(120), |_| {}).await?;
    let text = result["text"].as_str().ok_or_else(|| format!("{driver} 未返回文本"))?.to_owned();
    let reports: Vec<usage::UsageReport> = serde_json::from_value(result["reports"].clone()).map_err(|e| format!("{driver} 用量格式错误：{e}"))?;
    let mut usage = None;
    for report in reports {
        usage.get_or_insert_with(TurnUsage::default).add(driver, report);
    }
    Ok(crate::api::ai::light_model::Reply { text, usage: usage.map(|u| u.as_usage()).unwrap_or_default(), stop_reason: None })
}

// Save starts and outcomes immediately. Coalesce streaming output between state changes.
fn should_save_activity(previous: Option<&Value>, activity: &Value, elapsed: Duration) -> bool {
    previous.is_none_or(|item| item["status"] != activity["status"])
        || activity["finished_at"].is_string()
        || elapsed >= Duration::from_secs(1)
}

fn publish_text(identity: &AgentEventIdentity, turn: &ActiveTurn, done: bool) {
    let _ = emit_to_window(&turn.window, identity.clone(), ConversationEvent { r#type:"message_update".into(),
        data: json!({"message_id":turn.id,"message_type":"response","content":turn.text,"is_done":done,
            "token_count":turn.usage.as_ref().map(TurnUsage::total), "input_token_count":turn.usage.as_ref().map(|u|u.input),
            "output_token_count":turn.usage.as_ref().map(|u|u.output)}) });
}
fn persist_success(app: &tauri::AppHandle, turn: &ActiveTurn, final_text: Option<&str>) -> Result<(), String> {
    let db = ConversationDatabase::new(app).map_err(|e|e.to_string())?;
    let repo = db.message_repo().map_err(|e|e.to_string())?;
    let mut message = repo.read(turn.id).map_err(|e|e.to_string())?.ok_or("Native response message disappeared")?;
    message.content = turn.text.clone(); message.finish_time = Some(chrono::Utc::now());
    let mut metadata: Value = message.metadata_json.as_deref().and_then(|raw|serde_json::from_str(raw).ok()).filter(Value::is_object).unwrap_or_else(||json!({}));
    metadata["agent_activities"] = json!(ordered_activities(&turn.activities));
    if let Some(text) = final_text { crate::db::butler_execution::record_agent_final(&mut metadata, &turn.text, text); }
    message.metadata_json = Some(metadata.to_string());
    repo.update(&message).map_err(|e|e.to_string())?;
    Ok(())
}

/// Pi passes its tool input as a JSON string; show and review the object itself, not escaped text.
pub(crate) fn permission_parameters(input: &Value) -> String {
    match input {
        Value::String(text) => serde_json::from_str::<Value>(text).map(|value| value.to_string()).unwrap_or_else(|_| text.clone()),
        other => other.to_string(),
    }
}

/// After AIPP's review: answer with the advertised one-time allow, or ask the user with the reason.
/// Never picks a persistent `allow_always` option on the user's behalf.
#[derive(Debug, PartialEq)]
pub(crate) enum ReviewOutcome { Allow(String), Ask(String) }

pub(crate) async fn approve_exempt_call(
    app: &tauri::AppHandle, event: &crate::api::ai::acp::AcpPermissionRequestEvent,
    scope: &super::approval::AgentRequestScope, prompt: Option<&crate::acp_mcp_bridge::provenance::CapturedNativeMcpPrompt>,
    call: Option<(&str, &Value)>,
    writes: Option<super::artifact_writes::Writes>,
) -> bool {
    use super::approval::{AgentInteractionReply, AgentPermissionReply, AgentReplyTarget};
    if event.options.iter().filter(|option| option.kind == "allow_once").count() != 1 { return false; }
    let ReviewOutcome::Allow(option_id) = review_outcome(&event.options, "safe", "") else { return false };
    if let Some(call) = call {
        let Some(prompt) = prompt else { return false };
        if !prompt.review_exempt(app, call) {
            if let Some(ctx) = prompt.grant_target(app,call) {
                app.state::<crate::api::ai::acp::AcpPermissionState>().set_grant_context(&event.request_id,ctx).await;
            }
            return false;
        }
    } else {
        let Some((cid, writes)) = event.conversation_id.zip(writes) else { return false };
        if scope.conversation_id != Some(cid) || prompt.is_some_and(|p| p.ensure_active().is_err()) {
            return false;
        }
        let Ok(files) = crate::artifacts::files::ArtifactFiles::for_conversation(app, cid) else { return false };
        if !writes.allowed(&files) { return false; }
    }
    let target = AgentReplyTarget { request_id: event.request_id.clone(), scope: scope.clone() };
    crate::api::operation_api::resolve_agent_interaction_response(app, target,
        AgentInteractionReply::Permission(AgentPermissionReply::Select { option_id })).await.is_ok()
}
pub(crate) fn review_outcome(options: &[crate::api::ai::acp::AcpPermissionOptionPayload], verdict: &str, reason: &str) -> ReviewOutcome {
    match verdict {
        "safe" => match options.iter().find(|option| option.kind == "allow_once") {
            Some(option) if options.iter().filter(|other| other.option_id == option.option_id).count() == 1
                && !option.option_id.is_empty() => ReviewOutcome::Allow(option.option_id.clone()),
            Some(_) => ReviewOutcome::Ask("智能体提供的一次性允许选项编号无效或重复，需要人工确认".into()),
            None => ReviewOutcome::Ask(format!("自动审核判定安全（{reason}），但智能体没有提供「允许一次」选项，需要人工确认")),
        },
        "risky" => ReviewOutcome::Ask(format!("自动审核认为需要人工确认：{reason}")),
        _ => ReviewOutcome::Ask(format!("自动审核未完成，需要人工确认：{reason}")),
    }
}

/// Register the native decision channel before starting the review. Both manual and
/// model replies then pass through the same scope, advertised options and Butler guard.
pub(crate) async fn register_session_permission(
    app: &tauri::AppHandle, event: &crate::api::ai::acp::AcpPermissionRequestEvent,
    sender: oneshot::Sender<crate::api::ai::acp::AcpPermissionDecision>, scope: super::approval::AgentRequestScope,
    guard: Option<crate::mcp::builtin_mcp::superadmin::approval::NativeApprovalGuard>,
    turn: Option<i64>, agent: &'static str, cwd: &std::path::Path,
    prompt: Option<&crate::acp_mcp_bridge::provenance::CapturedNativeMcpPrompt>, call: Option<(&str, &Value)>,
    writes: Option<super::artifact_writes::Writes>,
) -> Result<(), String> {
    let conversation_id = event.conversation_id.ok_or("原生权限请求缺少会话编号")?;
    let (unattended, review_turn) = {
        let db = ConversationDatabase::new(app).map_err(|e| e.to_string())?;
        let conversation = db.conversation_repo().map_err(|e| e.to_string())?.read(conversation_id)
            .map_err(|e| e.to_string())?.ok_or_else(|| format!("审核会话 {conversation_id} 不存在"))?;
        let unattended = super::unattended::UnattendedKind::of(&conversation.conversation_kind).is_some();
        let review_turn = if let Some(id) = turn {
            let uses_model = if unattended
                || crate::mcp::builtin_mcp::templates::is_butler_conversation_kind(&conversation.conversation_kind)
            {
                true
            } else if let Some(assistant_id) = conversation.assistant_id {
                let db = crate::db::assistant_db::AssistantDatabase::new(app).map_err(|e| e.to_string())?;
                let mode = crate::api::assistant_api::management::config_value(&db, assistant_id, "tool_review_mode")?;
                let state = app.state::<crate::FeatureConfigState>();
                let features = state.config_feature_map.lock().await;
                crate::mcp::tool_review::agent_permission_uses_model(mode.as_deref(),
                    crate::mcp::tool_review::has_configured_review_model(&features))
            } else { false };
            uses_model.then_some(id)
        } else if unattended {
            Some(0)
        } else { None };
        (unattended, review_turn)
    };
    let state = app.state::<crate::api::ai::acp::AcpPermissionState>();
    state.store_request_guarded(event.clone(), sender, scope.clone(), guard).await?;
    let writes = writes.filter(|_| !unattended && turn.is_some());
    if approve_exempt_call(app, event, &scope, prompt, call, writes).await { return Ok(()); }
    if let Some(turn) = review_turn {
        if unattended {
            tauri::async_runtime::spawn(review_unattended_permission(
                app.clone(), event.clone(), scope, turn, agent, cwd.display().to_string(),
            ));
        } else {
            tauri::async_runtime::spawn(review_permission(
                app.clone(), event.clone(), scope, turn, agent, cwd.display().to_string(),
            ));
        }
    } else if let Err(error) = present_permission(app, event, json!(event)).await {
        state.remove_request(&event.request_id).await;
        return Err(error);
    }
    Ok(())
}

/// 后台运行（主动整理、定时任务）的原生权限审核：安全则自动一次性放行，不安全或异常时直接自动拒绝，绝不挂起弹窗。
/// 两种运行各用自己的审核规则：主动整理放行只读核查命令，定时任务以任务指令作为用户意图。
pub(crate) async fn review_unattended_permission(
    app: tauri::AppHandle,
    event: crate::api::ai::acp::AcpPermissionRequestEvent,
    scope: super::approval::AgentRequestScope,
    turn: i64,
    agent: &'static str,
    working_directory: String,
) {
    use crate::api::ai::acp::AcpPermissionState;
    use super::approval::{AgentInteractionReply, AgentPermissionReply, AgentReplyTarget};
    let conversation_id = event.conversation_id.unwrap_or_default();
    let state = app.state::<AcpPermissionState>();
    if state.get_request(&event.request_id).await.is_none() { return; }
    let decision = match super::unattended::conversation_unattended_kind(&app, conversation_id) {
        Some(super::unattended::UnattendedKind::Approval) => Err((
            crate::proactive::gate::select_reject_option(&event.options),
            "定时任务裁决只允许提交本次结论".to_string(),
        )),
        Some(super::unattended::UnattendedKind::Scheduled) => crate::scheduler::agent_run::review_native_permission(
            &app, conversation_id, turn, agent, &event, &working_directory,
        ).await,
        _ => crate::proactive::gate::review_native_permission(
            &app, conversation_id, turn, agent, &event, &working_directory,
        ).await,
    };
    if state.get_request(&event.request_id).await.is_none() { return; }
    let target = AgentReplyTarget { request_id: event.request_id.clone(), scope };
    match decision {
        Ok(option_id) => {
            if let Err(error) = crate::api::operation_api::resolve_agent_interaction_response(
                &app, target, AgentInteractionReply::Permission(AgentPermissionReply::Select { option_id }),
            ).await {
                tracing::warn!(conversation_id, request_id = %event.request_id, agent, %error, "Unattended native permission allow failed");
            }
        }
        Err((reject_option, reason)) => {
            tracing::info!(conversation_id, request_id = %event.request_id, agent, %reason, "Unattended native permission auto-rejected");
            let reply = match reject_option {
                Some(option_id) => AgentPermissionReply::Select { option_id },
                None => AgentPermissionReply::Cancel,
            };
            let _ = crate::api::operation_api::resolve_agent_interaction_response(
                &app, target, AgentInteractionReply::Permission(reply),
            ).await;
        }
    }
}

async fn present_permission(app: &tauri::AppHandle, event: &crate::api::ai::acp::AcpPermissionRequestEvent, payload: Value) -> Result<(), String> {
    use crate::api::operation_api::{emit_permission_request_event, ACP_PERMISSION_REQUEST_EVENT};
    let state = app.state::<crate::api::ai::acp::AcpPermissionState>();
    let Some(snapshot) = state.get_request(&event.request_id).await else { return Ok(()); };
    let mut delivered = false;
    if event.agent_kind.as_deref() == Some("acp") {
        if let Some(id) = event.conversation_id {
            match crate::feishu::try_deliver_acp_permission_to_feishu(app, id, &snapshot).await {
                Ok(sent) => delivered = sent,
                Err(error) => tracing::warn!(conversation_id = id, %error, "ACP permission Feishu delivery failed"),
            }
        }
    }
    if !state.mark_presented(&event.request_id, payload.clone()).await { return Ok(()); }
    if let Err(error) = emit_permission_request_event(app, ACP_PERMISSION_REQUEST_EVENT, event.conversation_id, &payload) {
        if !delivered { return Err(error); }
        tracing::warn!(%error, "ACP permission desktop delivery failed; Feishu delivery is active");
    }
    if event.agent_kind.as_deref() == Some("acp") {
        if let Some(id) = event.conversation_id {
            if let Err(error) = crate::api::butler_api::emit_butler_task_permission_state_changed(app, id, "acp", true).await {
                tracing::warn!(conversation_id = id, %error, "Failed to refresh Butler permission state");
            }
        }
    }
    Ok(())
}

/// Review first; the card (and its notification) only appears when the review does not clear the request.
pub(crate) async fn review_permission(app: tauri::AppHandle, event: crate::api::ai::acp::AcpPermissionRequestEvent,
    scope: super::approval::AgentRequestScope, turn: i64, agent: &'static str, working_directory: String) {
    use crate::api::ai::acp::AcpPermissionState;
    use super::approval::{AgentInteractionReply, AgentPermissionReply, AgentReplyTarget};
    let conversation_id = event.conversation_id.unwrap_or_default();
    if crate::mcp::tool_review::needs_manual_review_without_model(&app).await {
        let mut payload = json!(event);
        payload["review"] = json!({"verdict": "manual", "reason": crate::mcp::tool_review::REVIEW_SETUP_HINT});
        if let Err(error) = present_permission(&app, &event, payload).await {
            tracing::warn!(conversation_id, %error, "Failed to present native permission");
            app.state::<AcpPermissionState>().remove_request(&event.request_id).await;
        }
        return;
    }
    let draft = crate::mcp::tool_review::review_agent_permission(&app, conversation_id, turn, agent,
        event.title.as_deref().unwrap_or("未命名操作"), event.parameters.as_deref().unwrap_or_default(), &working_directory).await;
    let state = app.state::<AcpPermissionState>();
    // Answered, cancelled or the turn ended while the model was reviewing.
    if state.get_request(&event.request_id).await.is_none() { return; }
    let reason = match review_outcome(&event.options, &draft.verdict, &draft.reason) {
        ReviewOutcome::Allow(option_id) => {
            let target = AgentReplyTarget { request_id: event.request_id.clone(), scope };
            match crate::api::operation_api::resolve_agent_interaction_response(&app, target,
                AgentInteractionReply::Permission(AgentPermissionReply::Select { option_id })).await {
                Ok(_) => {
                    tracing::info!(conversation_id, request_id = %event.request_id, agent, reason = %draft.reason, "Native agent permission approved by AIPP auto-review");
                    return;
                }
                Err(error) => format!("自动审核判定安全，但自动放行失败，需要人工确认：{error}"),
            }
        }
        ReviewOutcome::Ask(reason) => reason,
    };
    if state.get_request(&event.request_id).await.is_none() { return; }
    let mut payload = serde_json::to_value(&event).unwrap_or_else(|_| json!({}));
    payload["review"] = json!({ "verdict": draft.verdict, "reason": reason });
    if let Err(error) = present_permission(&app, &event, payload).await {
        tracing::warn!(conversation_id, request_id = %event.request_id, %error, "Failed to show reviewed native agent permission");
        state.remove_request(&event.request_id).await;
    }
}

async fn queue_permission(app: &tauri::AppHandle, identity: &AgentEventIdentity, turn: i64, frame: &Value, tx: mpsc::UnboundedSender<Command>,
    prepared: &Prepared, prompt: Option<&crate::acp_mcp_bridge::provenance::CapturedNativeMcpPrompt>) -> Result<(), String> {
    use crate::api::ai::acp::{AcpPermissionState, AcpPermissionRequestEvent, AcpPermissionOptionPayload, AcpPermissionDecision};
    let native_id = frame["id"].as_str().ok_or("Native permission request omitted ID")?.to_string();
    let request_id = format!("{}:{}:{}:{turn}:{native_id}", identity.driver_id, identity.conversation_id, identity.run_id.as_deref().unwrap_or_default());
    let options: Vec<AcpPermissionOptionPayload> = frame["options"].as_array().ok_or("Native permission request omitted options")?.iter().map(|option| {
        Ok(AcpPermissionOptionPayload {
            option_id: option["id"].as_str().ok_or("Permission option omitted ID")?.into(),
            name: option["name"].as_str().ok_or("Permission option omitted label")?.into(),
            kind: option["kind"].as_str().ok_or("Permission option omitted kind")?.into(),
        })
    }).collect::<Result<_, String>>()?;
    let rejected = options.iter().find(|o|o.kind == "reject_once").ok_or("Permission request omitted rejection choice")?.option_id.clone();
    let event = AcpPermissionRequestEvent { request_id, conversation_id: Some(identity.conversation_id), agent_kind: Some(identity.driver_id.clone()),
        tool_call_id: native_id.clone(), title: frame["title"].as_str().map(str::to_string), kind: Some("native_agent_permission".into()),
        parameters: Some(permission_parameters(&frame["input"])), options };
    let guard = crate::mcp::builtin_mcp::superadmin::approval::NativeApprovalGuard::capture(app, identity.conversation_id, Some(turn), "native_agent.permission", json!(event))?;
    let scope = super::approval::AgentRequestScope::native(&identity.driver_id, identity.instance_id.as_deref().and_then(|id|id.parse().ok()), identity.conversation_id, identity.run_id.as_deref().unwrap_or_default());
    let (sender, receiver) = oneshot::channel();
    app.state::<AcpPermissionState>().store_request_guarded(event.clone(), sender, scope.clone(), guard.clone()).await?;
    let pi = if identity.driver_id=="pi" {
        prompt.and_then(|p|p.take_pi_confirmation(frame["confirmation"].as_str()?,
            frame["title"].as_str()?,frame["input"].as_str()?))
    } else { None };
    let call = match identity.driver_id.as_str() {
        "pi" => pi.as_ref().map(|(name,args)|(name.as_str(),args)),
        "kiro" | "antigravity" | "opencode" => frame["toolMeta"].as_object().zip(frame.get("input"))
            .and_then(|(meta, input)| crate::acp_mcp_bridge::permission::acp_call(meta, input, "aipp")),
        _ => None,
    };
    let writes = if prepared.config.review != PermissionReview::Unattended {
        super::artifact_writes::Writes::bridge(&identity.driver_id, frame)
    } else { None };
    if !approve_exempt_call(app, &event, &scope, prompt, call, writes).await {
        let agent = prepared.driver.metadata().display_name;
        match prepared.config.review {
            PermissionReview::Unattended => {
                tauri::async_runtime::spawn(review_unattended_permission(app.clone(), event, scope, turn, agent, prepared.config.cwd.display().to_string()));
            }
            PermissionReview::Model => {
                tauri::async_runtime::spawn(review_permission(app.clone(), event, scope, turn, agent, prepared.config.cwd.display().to_string()));
            }
            PermissionReview::Manual => {
                if let Err(error) = present_permission(app, &event, json!(event)).await {
                    app.state::<AcpPermissionState>().remove_request(&event.request_id).await;
                    return Err(error);
                }
            }
        }
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut value = match receiver.await { Ok(AcpPermissionDecision::Selected(option)) => option, _ => rejected.clone() };
        if value != rejected && guard.as_ref().is_some_and(|guard|guard.validate(&app).is_err()) { value = rejected; }
        let _ = tx.send(Command::Reply { turn, request_id: native_id, value });
    });
    Ok(())
}

fn queue_question(app: &tauri::AppHandle, identity: &AgentEventIdentity, turn: i64, frame: &Value, tx: mpsc::UnboundedSender<Command>) -> Result<tauri::async_runtime::JoinHandle<()>, String> {
    use crate::mcp::builtin_mcp::interaction::{AskUserQuestionRequest, AskUserQuestionMetadata, InteractionState, request_ask_user_question_scoped};
    let request_id = frame["id"].as_str().ok_or("Native question omitted ID")?.to_string();
    let request = AskUserQuestionRequest { questions: serde_json::from_value(frame["questions"].clone()).map_err(|e|format!("Native question schema: {e}"))?,
        answers: None, metadata: Some(AskUserQuestionMetadata { source: Some(identity.driver_id.clone()) }) };
    request.validate()?;
    let app = app.clone();
    let cid = identity.conversation_id;
    let scope = super::approval::AgentRequestScope::native(&identity.driver_id, identity.instance_id.as_deref().and_then(|id|id.parse().ok()), cid, identity.run_id.as_deref().unwrap_or_default());
    Ok(tauri::async_runtime::spawn(async move {
        let result = crate::api::butler_peer::TOOL_MESSAGE.scope(Some(turn), request_ask_user_question_scoped(&app, &app.state::<InteractionState>(), Some(cid), request, Some(scope))).await;
        let command = match result {
            Ok(answers) => Command::Answer { turn, request_id, answers: json!(answers) },
            Err(error) if error == "User cancelled AskUserQuestion" => Command::Answer { turn, request_id, answers: Value::Null },
            Err(error) => Command::InteractionFailed { turn, error },
        };
        let _ = tx.send(command);
    }))
}

#[cfg(test)]
#[path = "native_agents_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "native_agents_queued_permissions_tests.rs"]
mod queued_permissions_tests;
