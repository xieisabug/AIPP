use crate::api::ai::config::get_custom_headers_from_config;
use crate::errors::AppError;
use super::{magpie, opencode_go, vertex};
use genai::resolver::{AuthData, Endpoint, ServiceTargetResolver};
use genai::{adapter::AdapterKind, ModelIden, ServiceTarget};
use genai::{Client as RawClient, WebConfig};
#[path = "provider_client.rs"]
mod provider_client;
pub use provider_client::Client;
use genai::providers::magpie as magpie_provider;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use std::time::Duration;
use tracing::{debug, info, warn};

// 默认端点映射
pub const DEFAULT_ENDPOINTS: &[(AdapterKind, &str)] = &[
    (AdapterKind::OpenAI, "https://api.openai.com/v1/"),
    (AdapterKind::OpenAIResp, "https://api.openai.com/v1/"),
    (AdapterKind::Anthropic, "https://api.anthropic.com/v1/"),
    (AdapterKind::Cohere, "https://api.cohere.ai/v1/"),
    (AdapterKind::Gemini, "https://generativelanguage.googleapis.com/v1beta/"),
    (AdapterKind::Groq, "https://api.groq.com/openai/v1/"),
    (AdapterKind::Xai, "https://api.x.ai/v1/"),
    (AdapterKind::DeepSeek, "https://api.deepseek.com/"),
    (AdapterKind::Ollama, "http://localhost:11434/v1/"),
    (AdapterKind::Copilot, "https://api.individual.githubcopilot.com"),
    (AdapterKind::CopilotResp, "https://api.individual.githubcopilot.com"),
];

pub fn supports_model_request_mode(api_type: &str) -> bool {
    matches!(
        api_type.to_lowercase().as_str(),
        "openai" | "openai_api" | "anthropic" | "gemini" | "typesafe_jev" | "github_copilot" | "opencode_go" | "magpie"
    )
}

/// 推断适配器类型
pub fn infer_adapter_kind(
    model_name: &str,
    api_type: &str,
    request_mode: Option<&str>,
) -> AdapterKind {
    if api_type == opencode_go::PROVIDER {
        if let Some((adapter, _)) = opencode_go::route(request_mode) { return adapter; }
    }
    if api_type == magpie::PROVIDER {
        // Actual client construction validates the protocol before transport.
        return magpie_provider::route(request_mode, "http://127.0.0.1")
            .map(|(kind, _)| kind).unwrap_or(AdapterKind::OpenAI);
    }
    let request_mode = crate::db::llm_db::resolve_request_mode_or_default(api_type, model_name, request_mode);
    debug!(
        model_name = %model_name,
        api_type = %api_type,
        request_mode = %request_mode,
        "infer_adapter_kind called"
    );
    match api_type.to_lowercase().as_str() {
        "modelbest" | "moss" => AdapterKind::OpenAI,
        "openai" | "openai_api" => match request_mode {
            "responses" => AdapterKind::OpenAIResp,
            "anthropic_messages" => AdapterKind::Anthropic,
            _ => AdapterKind::OpenAI,
        },
        "anthropic" => AdapterKind::Anthropic,
        "cohere" => AdapterKind::Cohere,
        "gemini" => AdapterKind::Gemini,
        "vertex" => AdapterKind::Vertex,
        "groq" => AdapterKind::Groq,
        "xai" => AdapterKind::Xai,
        "deepseek" => AdapterKind::DeepSeek,
        "ollama" => AdapterKind::Ollama,
        "github_copilot" => {
            if request_mode == "responses" {
                AdapterKind::CopilotResp
            } else {
                AdapterKind::Copilot
            }
        }
        _ => {
            // 根据模型名称推断
            let model_lower = model_name.to_lowercase();
            if model_lower.contains("gpt") || model_lower.contains("o1") {
                AdapterKind::OpenAI
            } else if model_lower.contains("claude") {
                AdapterKind::Anthropic
            } else if model_lower.contains("gemini") {
                AdapterKind::Gemini
            } else if model_lower.contains("llama") || model_lower.contains("qwen") {
                AdapterKind::Ollama
            } else {
                AdapterKind::OpenAI // 默认
            }
        }
    }
}

/// 仅根据API类型推断适配器类型（用于llm_api.rs）
pub fn infer_adapter_kind_simple(api_type: &str) -> AdapterKind {
    match api_type.to_lowercase().as_str() {
        "openai" => AdapterKind::OpenAI,
        "openai_api" | "moss" => AdapterKind::OpenAI,
        "anthropic" => AdapterKind::Anthropic,
        "cohere" => AdapterKind::Cohere,
        "gemini" => AdapterKind::Gemini,
        "vertex" => AdapterKind::Vertex,
        "groq" => AdapterKind::Groq,
        "xai" => AdapterKind::Xai,
        "deepseek" => AdapterKind::DeepSeek,
        "ollama" => AdapterKind::Ollama,
        "github_copilot" => AdapterKind::Copilot, // Copilot 使用 OpenAI 兼容 API
        _ => AdapterKind::OpenAI,                 // 默认
    }
}

/// Where a provider's requests go before a model is chosen: used to confirm a vault-referenced API key
/// when the user saves the provider. The client builder re-checks the exact endpoint per request.
pub fn provider_destination(api_type: &str, endpoint_raw: Option<&str>) -> Result<String, String> {
    if api_type == opencode_go::PROVIDER {
        return opencode_go::route(Some("chat_completions")).map(|(_, base)| base.to_owned()).ok_or_else(|| "OpenCode Go 路由不可用".into());
    }
    if api_type == magpie::PROVIDER || api_type == "github_copilot" {
        return Err("此类型的 Provider 不支持保险箱引用".into());
    }
    let resolution = resolve_api_endpoint(api_type, endpoint_raw).map_err(|e| e.to_string())?;
    if api_type.eq_ignore_ascii_case(crate::decision::PROVIDER_TYPESAFE_JEV) {
        return Ok(match resolution {
            ProviderEndpointResolution::Custom(ep) => ep,
            ProviderEndpointResolution::Unset => crate::decision::DEFAULT_TYPESAFE_JEV_ENDPOINT.to_string(),
        });
    }
    Ok(effective_endpoint_url(&resolution, infer_adapter_kind("", api_type, None)))
}

// Vertex uses either the fixed Express base or a project-scoped URL. Use the same validation for
// vault binding and transport, before any adapter default (or process environment) can apply.
fn resolve_api_endpoint(api_type: &str, raw: Option<&str>) -> Result<ProviderEndpointResolution, AppError> {
    if api_type.eq_ignore_ascii_case("moss") && raw.unwrap_or_default().trim().is_empty() {
        return Ok(ProviderEndpointResolution::Custom(super::moss::ENDPOINT.into()));
    }
    if api_type.eq_ignore_ascii_case("modelbest") && raw.unwrap_or_default().trim().is_empty() {
        return Ok(ProviderEndpointResolution::Custom(crate::modelbest::ENDPOINT.into()));
    }
    if !api_type.eq_ignore_ascii_case("vertex") {
        return resolve_provider_endpoint(raw);
    }
    genai::adapter::vertex::normalize_endpoint(raw.unwrap_or_default())
        .map(ProviderEndpointResolution::Custom)
        .map_err(|_| AppError::ProviderError("Vertex AI 需要有效的 Google Cloud 项目 ID 和匹配的区域，请在提供商设置中检查这两项。".into()))
}

/// 获取默认端点
pub fn get_default_endpoint(adapter_kind: AdapterKind) -> &'static str {
    DEFAULT_ENDPOINTS
        .iter()
        .find(|(kind, _)| *kind == adapter_kind)
        .map(|(_, endpoint)| *endpoint)
        .unwrap_or("https://api.openai.com/v1/")
}

/// 提供商 Endpoint 解析结果：显式区分「未设置」与「自定义有效地址」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderEndpointResolution {
    /// 未填写 / 仅空白：产品语义上使用适配器默认端点
    Unset,
    /// 已通过严格校验的自定义端点（保证以 `/` 结尾）
    Custom(String),
}

/// 将用户填写的 Endpoint 解析为「未设置」或「自定义有效 URL」。
///
/// - 空 / 仅空白 → [`ProviderEndpointResolution::Unset`]（允许回退默认端点）
/// - 非空但无法解析为带主机的 `http`/`https` URL → 本地失败，返回字段级中文错误
/// - 有效自定义地址 → [`ProviderEndpointResolution::Custom`]，绝不静默回退到默认外网端点
pub fn resolve_provider_endpoint(raw: Option<&str>) -> Result<ProviderEndpointResolution, AppError> {
    let Some(raw) = raw else {
        return Ok(ProviderEndpointResolution::Unset);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(ProviderEndpointResolution::Unset);
    }

    // URL parsers repair inputs such as `http:///host` or `https:host`.
    // Reject those locally instead of silently choosing a repaired destination.
    let (_, authority_and_path) = trimmed
        .split_once("://")
        .ok_or_else(|| invalid_endpoint_error(trimmed))?;
    if authority_and_path.is_empty()
        || authority_and_path.starts_with('/')
        || trimmed.contains('\\')
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(invalid_endpoint_error(trimmed));
    }
    let mut parsed = reqwest::Url::parse(trimmed).map_err(|_| invalid_endpoint_error(trimmed))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(invalid_endpoint_error(trimmed));
    }
    // 必须有主机名，拒绝 `http://`、`http:///path`、相对片段等
    let host = parsed.host_str().unwrap_or("").trim();
    if host.is_empty()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(invalid_endpoint_error(trimmed));
    }

    if !parsed.path().ends_with('/') {
        parsed.set_path(&format!("{}/", parsed.path()));
    }
    Ok(ProviderEndpointResolution::Custom(parsed.to_string()))
}

fn invalid_endpoint_error(_raw: &str) -> AppError {
    // 错误文案不得包含默认外网 URL（验收：错误中不出现默认 OpenAI URL）
    AppError::ProviderError(
        "Endpoint 无效：请填写以 http:// 或 https:// 开头且包含主机名的完整基址，不含空白、反斜杠、账号密码、查询参数或片段；若要使用提供商默认端点，请将 Endpoint 留空。".to_string()
    )
}

/// 空值提示（与无效值错误文案可区分；产品上允许留空走默认端点）。
pub fn unset_endpoint_hint() -> &'static str {
    "Endpoint 未填写，将使用该提供商的默认端点。"
}

/// 解析成功后的最终请求基址（发送前可呈现）。
pub fn effective_endpoint_url(
    resolution: &ProviderEndpointResolution,
    adapter_kind: AdapterKind,
) -> String {
    match resolution {
        ProviderEndpointResolution::Unset => get_default_endpoint(adapter_kind).to_string(),
        ProviderEndpointResolution::Custom(ep) if adapter_kind == AdapterKind::Anthropic && ep == "https://api.anthropic.com/" =>
            get_default_endpoint(adapter_kind).to_string(),
        ProviderEndpointResolution::Custom(ep) => ep.clone(),
    }
}

/// Per-session HTTP pool. Credentials are still resolved and checked for each new model client.
#[derive(Default)]
pub(crate) struct SessionTransport {
    pooled: std::sync::Mutex<Option<(String, Option<Duration>, reqwest::Client)>>,
}

impl SessionTransport {
    fn warm_origin(endpoint: &str, config: &WebConfig) -> Option<String> {
        // Avoid preflight with application headers, nonstandard auth/proxy transports or URL credentials.
        if config.default_headers.is_some() || config.proxy.is_some() || config.read_timeout.is_some() {
            return None;
        }
        let url = reqwest::Url::parse(endpoint).ok()?;
        if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        Some(url.origin().ascii_serialization())
    }

    fn connect(&self, endpoint: &str, config: &WebConfig) -> Option<reqwest::Client> {
        let origin = Self::warm_origin(endpoint, config)?;
        let mut pooled = self.pooled.lock().ok()?;
        if let Some((host, timeout, client)) = pooled.as_ref() {
            if host == &origin && *timeout == config.timeout { return Some(client.clone()); }
        }
        let builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
        let client = config.apply_to_builder(builder).build().ok()?;
        *pooled = Some((origin.clone(), config.timeout, client.clone()));
        let request = client.head(origin).timeout(Duration::from_secs(3));
        tauri::async_runtime::spawn(async move { let _ = request.send().await; });
        Some(client)
    }
}

pub fn create_client_with_config(
    conversation: Option<(&tauri::AppHandle, i64)>,
    configs: &[crate::db::llm_db::LLMProviderConfig],
    model_name: &str,
    api_type: &str,
    request_mode: Option<&str>,
    network_proxy: Option<&str>,
    proxy_enabled: bool,
    request_timeout: Option<u64>, // 超时时间（秒）
    is_stream: bool,
    config_feature_map: &std::collections::HashMap<
        String,
        std::collections::HashMap<String, crate::db::system_db::FeatureConfig>,
    >,
) -> Result<Client, AppError> {
    create_client_with_transport(None, conversation, configs, model_name, api_type, request_mode,
        network_proxy, proxy_enabled, request_timeout, is_stream, config_feature_map)
}

pub(crate) fn create_client_with_transport(
    transport: Option<&SessionTransport>,
    conversation: Option<(&tauri::AppHandle, i64)>,
    configs: &[crate::db::llm_db::LLMProviderConfig],
    model_name: &str,
    api_type: &str,
    request_mode: Option<&str>,
    network_proxy: Option<&str>,
    proxy_enabled: bool,
    request_timeout: Option<u64>, // 超时时间（秒）
    is_stream: bool,
    config_feature_map: &std::collections::HashMap<
        String,
        std::collections::HashMap<String, crate::db::system_db::FeatureConfig>,
    >,
) -> Result<Client, AppError> {
    if !model_name.is_empty() && super::moss::non_chat(api_type, model_name) {
        return Err(AppError::ProviderError(format!(
            "MOSS 模型 {model_name}（{}）不能用于对话，请选择对话模型", super::moss::purpose(model_name)
        )));
    }
    if crate::modelbest::is_duplex(api_type, model_name) {
        return Err(AppError::ProviderError("全双工模型仅用于管家实时协助，请选择普通对话模型".into()));
    }
    let vertex_auth = if api_type.eq_ignore_ascii_case("vertex") {
        let proxy = if proxy_enabled { network_proxy } else { None };
        Some(vertex::configured_auth(configs, model_name, proxy).map_err(AppError::ProviderError)?)
    } else { None };
    // The vault document is never a request credential. Redact the effective key
    // from the resolved target for each Vertex request, including stream errors.
    let redactor_configs = if vertex_auth.as_ref().is_some_and(|v| v.mode == vertex::Auth::ServiceAccount) {
        &[][..]
    } else { configs };
    let redactor = std::sync::Arc::new(crate::vault::config_ref::provider_redactor(redactor_configs)
        .map_err(AppError::ProviderError)?);
    create_raw_client_with_config(transport, conversation, configs, model_name, api_type, request_mode,
        network_proxy, proxy_enabled, request_timeout, is_stream, config_feature_map)
        .map(|inner| Client::new(inner, redactor.clone()).with_vertex_auth(vertex_auth))
        .map_err(|error| match error {
            AppError::ProviderError(detail) => AppError::ProviderError(redactor.clean(&detail)),
            other => {
                let detail = other.to_string();
                let clean = redactor.clean(&detail);
                if clean == detail { other } else { AppError::ProviderError(clean) }
            }
        })
}

fn create_raw_client_with_config(
    transport: Option<&SessionTransport>,
    conversation: Option<(&tauri::AppHandle, i64)>,
    configs: &[crate::db::llm_db::LLMProviderConfig],
    model_name: &str, api_type: &str, request_mode: Option<&str>,
    network_proxy: Option<&str>, proxy_enabled: bool, request_timeout: Option<u64>,
    is_stream: bool,
    config_feature_map: &std::collections::HashMap<String, std::collections::HashMap<String, crate::db::system_db::FeatureConfig>>,
) -> Result<RawClient, AppError> {
    let resolved = crate::db::llm_db::resolve_request_mode_or_default(api_type, model_name, request_mode);
    if resolved == crate::db::llm_db::PROVIDER_MODE_MISMATCH {
        return Err(AppError::ProviderError(format!("提供商 {api_type} 与模型 {model_name} 的请求协议不匹配，请在提供商设置中重选协议")));
    }
    if crate::decision::is_decision_mode(resolved) || request_mode.is_some_and(crate::decision::is_decision_mode) {
        return Err(AppError::ProviderError(format!(
            "模型 {model_name} 配置为决策协议（System One），不能用于对话生成，请用于自动审核或群聊调度"
        )));
    }
    let mut adapter_kind = infer_adapter_kind(model_name, api_type, request_mode);

    let mut api_key = String::new();
    let mut endpoint_raw: Option<String> = None;

    for config in configs {
        match config.name.as_str() {
            "api_key" if adapter_kind != AdapterKind::Vertex => {
                api_key = config.value.clone();
            }
            "endpoint" => {
                endpoint_raw = Some(config.value.clone());
            }
            _ => {}
        }
    }

    if api_type.eq_ignore_ascii_case("moss") && api_key.trim().is_empty() {
        return Err(AppError::ProviderError("请填写 MOSS API Key".into()));
    }
    // 在发起任何网络请求前 fail-closed：非空但非法的 Endpoint 不得静默回退到默认外网地址
    let resolved_endpoint = resolve_api_endpoint(api_type, endpoint_raw.as_deref())?;
    let mut skip_proxy = false;
    let mut magpie_gateway = None;
    let (resolved_endpoint, session) = if api_type == opencode_go::PROVIDER {
        let (_, base) = opencode_go::route(request_mode).ok_or_else(|| AppError::ProviderError(
            format!("OpenCode Go 模型 {model_name} 的协议未受支持，请刷新模型目录")))?;
        if api_key.trim().is_empty() {
            return Err(AppError::ProviderError(format!("OpenCode Go 模型 {model_name} 缺少 API Key")));
        }
        let (app, id) = conversation.ok_or_else(|| AppError::ProviderError(format!(
            "OpenCode Go 模型 {model_name} 需要持久化会话，此调用没有会话标识")))?;
        let sync_id = crate::sync::conversation_sync_id(app, id).map_err(|e| AppError::ProviderError(
            format!("OpenCode Go 会话 {id} 获取同步 UUID 失败: {e}")))?;
        (ProviderEndpointResolution::Custom(base.to_owned()), Some(opencode_go::session_id(&sync_id)))
    } else if api_type == magpie::PROVIDER {
        let endpoint = match &resolved_endpoint {
            ProviderEndpointResolution::Custom(url) => Some(url.as_str()),
            ProviderEndpointResolution::Unset => None,
        };
        api_key = magpie::api_key_or_default(Some(api_key.as_str()));
        let gateway = magpie_provider::Gateway::new(endpoint, &api_key).map_err(AppError::ProviderError)?;
        let (kind, base) = magpie_provider::route(request_mode, gateway.origin()).map_err(AppError::ProviderError)?;
        adapter_kind = kind;
        skip_proxy = magpie_provider::origin_is_loopback(gateway.origin());
        magpie_gateway = Some(gateway);
        (ProviderEndpointResolution::Custom(base), None)
    } else { (resolved_endpoint, None) };
    // Wire format can vary per model. The default destination belongs to the provider.
    let endpoint_kind = if crate::db::llm_db::is_openai_http(api_type) { AdapterKind::OpenAI } else { adapter_kind };
    let final_endpoint_url = effective_endpoint_url(&resolved_endpoint, endpoint_kind);
    // A vault-referenced key goes only to a site the user confirmed for it.
    crate::vault::config_ref::check_provider_destination(configs, &api_key, &final_endpoint_url)
        .map_err(AppError::ProviderError)?;
    match &resolved_endpoint {
        ProviderEndpointResolution::Unset => {
            info!(
                endpoint = %final_endpoint_url,
                hint = %unset_endpoint_hint(),
                "provider endpoint unset; using adapter default"
            );
        }
        ProviderEndpointResolution::Custom(_) => {
            info!(
                endpoint = %final_endpoint_url,
                "provider endpoint resolved; requests will use this base URL"
            );
        }
    }

    // 构建 WebConfig 配置代理和超时
    let mut web_config = WebConfig::default();

    // 配置超时
    if let Some(timeout_secs) = request_timeout {
        if timeout_secs > 0 {
            let timeout = Duration::from_secs(timeout_secs);
            if is_stream {
                web_config = web_config.with_read_timeout(timeout);
                info!(timeout_secs, "stream read timeout configured");
            } else {
                web_config = web_config.with_timeout(timeout);
                info!(timeout_secs, "request timeout configured");
            }
        }
    }

    // Go continuations and auxiliary requests inherit the provider's proxy setting.
    let go_proxy = if session.is_some() && configs.iter().any(|c| c.name == "proxy_enabled" && c.value == "true") {
        crate::api::ai::config::get_network_proxy_from_config(config_feature_map)
    } else { None };
    let network_proxy = go_proxy.as_deref().or(network_proxy);
    if !skip_proxy && (proxy_enabled || go_proxy.is_some()) {
        if let Some(proxy_url) = network_proxy {
            if !proxy_url.trim().is_empty() {
                match web_config.clone().with_all_proxy_url(proxy_url) {
                    Ok(config_with_proxy) => {
                        web_config = config_with_proxy;
                        info!(proxy_url = %proxy_url, "proxy configured");
                    }
                    Err(e) if session.is_some() => {
                        return Err(AppError::ProviderError(format!("OpenCode Go 代理配置失败: {e}")));
                    }
                    Err(e) => {
                        warn!(error = %e, proxy_url = %proxy_url, "proxy configuration failed");
                    }
                }
            }
        }
    }

    let go_model = session.map(|_| model_name.to_owned());
    let custom_headers = get_custom_headers_from_config(config_feature_map);
    if let Some(gateway) = magpie_gateway {
        let mut headers = HeaderMap::new();
        for (key, value) in custom_headers {
            let name = HeaderName::from_bytes(key.as_bytes()).map_err(|e|
                AppError::ProviderError(format!("Magpie 自定义请求头名称无效: {e}")))?;
            let value = HeaderValue::from_str(&value).map_err(|e|
                AppError::ProviderError(format!("Magpie 自定义请求头 {key} 无效: {e}")))?;
            headers.insert(name, value);
        }
        let session = if let Some((app, id)) = conversation {
            match crate::sync::conversation_sync_id(app, id) {
                Ok(sync_id) => Some(sync_id),
                Err(e) => {
                    warn!(error = %e, conversation_id = id, "Magpie 会话标识不可用，本次请求不带 X-Magpie-Session");
                    None
                }
            }
        } else { None };
        return gateway.client(request_mode, web_config.with_default_headers(headers),
            magpie::USER_AGENT, session.as_deref()).map_err(AppError::ProviderError);
    }
    build_client(transport, adapter_kind, final_endpoint_url, api_key, go_model, session, web_config, custom_headers)
}

fn build_client(transport: Option<&SessionTransport>, adapter_kind: AdapterKind, endpoint_url: String, api_key: String,
    go_model: Option<String>, session: Option<uuid::Uuid>, mut web_config: WebConfig,
    custom_headers: std::collections::HashMap<String, String>) -> Result<RawClient, AppError> {
    if !custom_headers.is_empty() || session.is_some() {
        let mut headers = HeaderMap::new();
        for (key, value) in custom_headers {
            if let Ok(header_name) = HeaderName::from_bytes(key.as_bytes()) {
                if let Ok(header_value) = HeaderValue::from_str(&value) {
                    headers.insert(header_name, header_value);
                }
            }
        }
        if let Some(session) = session {
            headers.insert("user-agent", HeaderValue::from_static(opencode_go::USER_AGENT));
            headers.insert("x-opencode-session", HeaderValue::from_str(&session.to_string()).expect("UUID is ASCII"));
        }
        web_config = web_config.with_default_headers(headers);
        info!("custom headers configured");
    }

    // VertexAuth supplies a complete ServiceTarget per call. A second resolver
    // would replace its credential and break request-local redaction.
    if adapter_kind == AdapterKind::Vertex {
        return RawClient::builder().with_web_config(web_config).build()
            .map_err(|error| AppError::ProviderError(format!("Failed to build genai client: {error}")));
    }

    let pooled = transport.and_then(|pool| pool.connect(&endpoint_url, &web_config));
    // 使用 ServiceTargetResolver 来配置端点和认证
    let target_resolver = ServiceTargetResolver::from_resolver_fn(
        move |service_target: ServiceTarget| -> Result<ServiceTarget, genai::resolver::Error> {
            let ServiceTarget { model, .. } = service_target;
            let endpoint = Endpoint::from_owned(endpoint_url.clone());
            let auth = AuthData::from_single(api_key.clone());
            let model = match &go_model {
                Some(code) => ModelIden::new(adapter_kind, code.clone()),
                None => ModelIden::new(adapter_kind, model.model_name),
            };

            debug!(?endpoint, ?model, "resolved service target");

            Ok(ServiceTarget { endpoint, auth, model })
        },
    );

    let builder = RawClient::builder().with_service_target_resolver(target_resolver);
    let builder = match pooled {
        Some(client) => builder.with_reqwest(client),
        None => builder.with_web_config(web_config),
    };
    builder.build()
        .map_err(|error| AppError::ProviderError(format!("Failed to build genai client: {error}")))
}


#[cfg(test)]
#[path = "genai_client_tests.rs"]
mod tests;
