use crate::db::assistant_db::AssistantModelConfig;
use crate::db::system_db::FeatureConfig;
use genai::chat::{CacheControl, ChatOptions};
use crate::api::genai_client::Client;
use std::collections::HashMap;

pub(crate) const DEFAULT_STREAM: bool = false;
pub const DEFAULT_LIGHT_MODEL_KEY: &str = "default_light_model";
pub const DEFAULT_DECISION_MODEL_KEY: &str = "default_decision_model";

pub(crate) fn parse_combined_model_selection(raw: &str) -> Option<(String, i64)> {
    let trimmed = raw.trim();
    let (code, pid_str) = trimmed.rsplit_once("%%")?;
    let code = code.trim();
    let provider_id = pid_str.trim().parse::<i64>().ok().filter(|id| *id > 0)?;
    if code.is_empty() {
        return None;
    }
    Some((code.to_string(), provider_id))
}

pub(crate) fn resolve_default_light_model(
    config_feature_map: &HashMap<String, HashMap<String, FeatureConfig>>,
) -> Option<(String, i64)> {
    let raw = config_feature_map
        .get("conversation_summary")
        .and_then(|m| m.get(DEFAULT_LIGHT_MODEL_KEY))
        .map(|c| c.value.as_str())?;
    parse_combined_model_selection(raw)
}

pub(crate) fn resolve_default_decision_model(
    config_feature_map: &HashMap<String, HashMap<String, FeatureConfig>>,
) -> Option<(String, i64)> {
    let summary = config_feature_map.get("conversation_summary")?;
    let read = |key: &str| summary.get(key).map(|c| c.value.as_str());
    decision_model_selection(
        read(DEFAULT_DECISION_MODEL_KEY), read("auto_review_model"), read("auto_review_provider_id"),
    )
}

// Older expert setup saved only the review pair. A group-only choice never
// authorized automatic tool review and must not be promoted to a global model.
pub(crate) fn decision_model_selection(
    shared: Option<&str>, legacy_code: Option<&str>, legacy_provider: Option<&str>,
) -> Option<(String, i64)> {
    if let Some(raw) = shared.filter(|value| !value.trim().is_empty()) {
        return parse_combined_model_selection(raw);
    }
    parse_combined_model_selection(&format!("{}%%{}", legacy_code?, legacy_provider?))
}

/// Shared by request execution and channel configuration readback.
pub(crate) fn stream_enabled(value: Option<&str>) -> bool {
    value.and_then(|v|v.trim().parse().ok()).unwrap_or(DEFAULT_STREAM)
}

#[derive(Debug, Clone)]
pub struct ChatConfig {
    pub model_name: String,
    pub stream: bool,
    pub chat_options: ChatOptions,
    pub client: Client,
}

pub struct ConfigBuilder;

pub(crate) struct StreamCapture {
    pub reasoning: bool,
    pub accumulate: bool,
}

pub(crate) fn stream_capture(
    stream: bool, provider: &str, mode: &str, tools: bool, effort: bool,
) -> StreamCapture {
    StreamCapture {
        reasoning: stream && is_openai_like_provider(provider) && tools && effort,
        accumulate: (stream && mode.eq_ignore_ascii_case("responses")) || tools,
    }
}

#[derive(Debug, Clone)]
pub struct OpenAiCacheContext {
    pub provider_id: i64,
    pub provider_api_type: String,
    pub model_code: String,
    pub request_mode: String,
    pub assistant_id: i64,
    pub conversation_id: i64,
}

impl ConfigBuilder {
    pub fn build_chat_options(
        config_map: &HashMap<String, String>,
        feature_config_map: Option<&HashMap<String, HashMap<String, FeatureConfig>>>,
        openai_cache_context: Option<&OpenAiCacheContext>,
    ) -> ChatOptions {
        // OpenAI-compatible gateways may report usage only in the final stream frame.
        let mut chat_options = ChatOptions::default().with_include_usage(true);
        if let Some(temp_str) = config_map.get("temperature") {
            if let Ok(temp) = temp_str.parse::<f64>() {
                chat_options = chat_options.with_temperature(temp);
            }
        }
        if let Some(max_tokens_str) = config_map.get("max_tokens") {
            if let Ok(max_tokens) = max_tokens_str.parse::<u32>() {
                chat_options = chat_options.with_max_tokens(max_tokens);
            }
        }
        if let Some(top_p_str) = config_map.get("top_p") {
            if let Ok(top_p) = top_p_str.parse::<f64>() {
                chat_options = chat_options.with_top_p(top_p);
            }
        }
        if let Some(reasoning_str) = config_map.get("reasoning_effort") {
            if let Some(effort) = genai::chat::ReasoningEffort::from_keyword(reasoning_str) {
                chat_options = chat_options.with_reasoning_effort(effort);
            }
        }
        if let (Some(feature_config_map), Some(context)) =
            (feature_config_map, openai_cache_context)
        {
            chat_options =
                apply_openai_prompt_cache_options(chat_options, feature_config_map, context);
        }
        chat_options
    }

    pub fn merge_model_configs(
        base_configs: Vec<AssistantModelConfig>,
        model_detail: &crate::db::llm_db::ModelDetail,
        override_configs: Option<HashMap<String, serde_json::Value>>,
    ) -> Vec<AssistantModelConfig> {
        let mut model_config_clone = base_configs;
        model_config_clone.push(AssistantModelConfig {
            id: 0,
            assistant_id: model_detail.model.id,
            assistant_model_id: model_detail.model.id,
            name: "model".to_string(),
            value: Some(model_detail.model.code.clone()),
            value_type: "string".to_string(),
        });

        if let Some(override_configs) = override_configs {
            for (key, value) in override_configs {
                let value_type = match &value {
                    serde_json::Value::String(_) => "string",
                    serde_json::Value::Number(_) => "number",
                    serde_json::Value::Bool(_) => "boolean",
                    serde_json::Value::Array(_) => "array",
                    serde_json::Value::Object(_) => "object",
                    serde_json::Value::Null => "null",
                };

                let value_str = match value {
                    serde_json::Value::String(s) => s,
                    other => other.to_string(),
                };

                if let Some(existing_config) = model_config_clone.iter_mut().find(|c| c.name == key)
                {
                    existing_config.value = Some(value_str);
                    existing_config.value_type = value_type.to_string();
                } else {
                    model_config_clone.push(AssistantModelConfig {
                        id: 0,
                        assistant_id: model_detail.model.id,
                        assistant_model_id: model_detail.model.id,
                        name: key,
                        value: Some(value_str),
                        value_type: value_type.to_string(),
                    });
                }
            }
        }

        // 恢复默认后，流式工具调用也应按未指定思考强度处理。
        model_config_clone.retain(|config| match config.name.as_str() {
            "temperature" | "top_p" | "reasoning_effort" => {
                config.value.as_deref().is_some_and(|value| !value.trim().is_empty())
            }
            _ => true,
        });
        model_config_clone
    }
}

fn is_openai_like_provider(api_type: &str) -> bool {
    let api_type = api_type.trim().to_ascii_lowercase();
    api_type == "openai" || api_type == "openai_api"
}

fn is_enabled_feature_value(value: Option<&str>, default_value: bool) -> bool {
    match value.map(str::trim).map(str::to_ascii_lowercase) {
        Some(value) if value == "false" || value == "0" || value == "off" => false,
        Some(value) if value == "true" || value == "1" || value == "on" => true,
        _ => default_value,
    }
}

fn network_config_value<'a>(
    config_feature_map: &'a HashMap<String, HashMap<String, FeatureConfig>>,
    key: &str,
) -> Option<&'a str> {
    config_feature_map
        .get("network_config")
        .and_then(|network_config| network_config.get(key))
        .map(|config| config.value.as_str())
}

pub fn get_openai_prompt_cache_key_enabled(
    config_feature_map: &HashMap<String, HashMap<String, FeatureConfig>>,
) -> bool {
    is_enabled_feature_value(
        network_config_value(config_feature_map, "openai_prompt_cache_key_enabled"),
        true,
    )
}

pub fn get_openai_responses_stateful_enabled(
    config_feature_map: &HashMap<String, HashMap<String, FeatureConfig>>,
) -> bool {
    is_enabled_feature_value(
        network_config_value(config_feature_map, "openai_responses_stateful_enabled"),
        false,
    )
}

pub fn should_use_openai_responses_features(provider_api_type: &str, request_mode: &str) -> bool {
    is_openai_like_provider(provider_api_type) && request_mode.eq_ignore_ascii_case("responses")
}

pub fn build_openai_prompt_cache_key(context: &OpenAiCacheContext) -> String {
    format!(
        "aipp:{}:{}:{}:{}",
        context.provider_id, context.model_code, context.assistant_id, context.conversation_id
    )
}

// Match canonical GPT version numbers, including dated and namespaced model IDs.
// Unknown/custom aliases retain the existing legacy retention behavior.
fn supports_openai_prompt_cache_ttl(model_code: &str) -> bool {
    let normalized = model_code.trim().to_ascii_lowercase();
    let name = normalized.rsplit('/').next().unwrap_or(&normalized);
    let Some(version) = name.strip_prefix("gpt-") else { return false; };
    let mut parts = version.split(['.', '-']);
    let Some(major) = parts.next().and_then(|part| part.parse::<u32>().ok()) else { return false; };
    let minor = parts.next().and_then(|part| part.parse::<u32>().ok()).unwrap_or(0);
    major > 5 || (major == 5 && minor >= 6)
}

fn apply_openai_prompt_cache_options(
    mut chat_options: ChatOptions,
    config_feature_map: &HashMap<String, HashMap<String, FeatureConfig>>,
    context: &OpenAiCacheContext,
) -> ChatOptions {
    if !should_use_openai_responses_features(&context.provider_api_type, &context.request_mode)
        || !get_openai_prompt_cache_key_enabled(config_feature_map)
    {
        return chat_options;
    }

    chat_options = chat_options.with_prompt_cache_key(build_openai_prompt_cache_key(context));

    if supports_openai_prompt_cache_ttl(&context.model_code) {
        let ttl = network_config_value(config_feature_map, "openai_prompt_cache_ttl")
            .unwrap_or("30m");
        // The adapter rejects invalid values before transport, without substituting a TTL.
        return chat_options.with_prompt_cache_ttl(ttl.trim());
    }

    let retention =
        network_config_value(config_feature_map, "openai_prompt_cache_retention").unwrap_or("24h");
    if retention.trim().eq_ignore_ascii_case("24h") {
        chat_options = chat_options.with_cache_control(CacheControl::Ephemeral24h);
    } else if retention.trim().eq_ignore_ascii_case("in_memory") {
        chat_options = chat_options.with_cache_control(CacheControl::Memory);
    }

    chat_options
}

pub fn get_anthropic_prompt_cache_enabled(
    config_feature_map: &HashMap<String, HashMap<String, FeatureConfig>>,
) -> bool {
    is_enabled_feature_value(
        network_config_value(config_feature_map, "anthropic_prompt_cache_enabled"),
        true,
    )
}

pub fn should_use_anthropic_prompt_cache(
    model_code: &str,
    provider_api_type: &str,
    request_mode: &str,
) -> bool {
    crate::api::genai_client::infer_adapter_kind(model_code, provider_api_type, Some(request_mode))
        == genai::adapter::AdapterKind::Anthropic
}

fn is_anthropic_cacheable_turn_message(msg: &genai::chat::ChatMessage) -> bool {
    if !matches!(msg.role, genai::chat::ChatRole::User | genai::chat::ChatRole::Tool) {
        return false;
    }
    msg.content.parts().iter().any(|part| match part {
        genai::chat::ContentPart::Text(text) => !text.is_empty(),
        genai::chat::ContentPart::Binary(_)
        | genai::chat::ContentPart::ToolResponse(_)
        | genai::chat::ContentPart::Custom(_) => true,
        _ => false,
    })
}

fn set_message_ephemeral_cache(msg: &mut genai::chat::ChatMessage) -> bool {
    let options = msg.options.get_or_insert_with(genai::chat::MessageOptions::default);
    if options.cache_control.is_some() {
        return false;
    }
    options.cache_control = Some(CacheControl::Ephemeral);
    true
}

/// 为 Anthropic / `anthropic_messages` 协议注入显式 Prompt Cache 断点（最多 3 个 `ephemeral`）：
/// 1. 静态前缀：最后一条非空 System（同时缓存 tools + system + 压缩检查点），无 System 时退到最后一个 Tool；
/// 2. 历史滑动断点：倒数第 2 条与最后 1 条非空 User/Tool 消息（命中上轮写入并缓存本轮，避开 Assistant thinking 块）。
pub fn apply_anthropic_prompt_cache_breakpoints(
    chat_request: &mut genai::chat::ChatRequest,
    model_code: &str,
    provider_api_type: &str,
    request_mode: &str,
    config_feature_map: &HashMap<String, HashMap<String, FeatureConfig>>,
) -> bool {
    if !should_use_anthropic_prompt_cache(model_code, provider_api_type, request_mode)
        || !get_anthropic_prompt_cache_enabled(config_feature_map)
    {
        return false;
    }
    let mut marked = false;
    let last_system = chat_request
        .messages
        .iter()
        .rposition(|msg| {
            msg.role == genai::chat::ChatRole::System
                && msg.content.joined_texts().is_some_and(|t| !t.trim().is_empty())
        });
    if let Some(index) = last_system {
        marked |= set_message_ephemeral_cache(&mut chat_request.messages[index]);
    } else if let Some(last_tool) = chat_request.tools.as_mut().and_then(|tools| tools.last_mut()) {
        if last_tool.cache_control.is_none() {
            last_tool.cache_control = Some(CacheControl::Ephemeral);
            marked = true;
        }
    }

    // 连续的 User/Tool 消息（如并行工具调用的一批 tool_result）属于同一逻辑轮次，
    // 取每组最后一条作为轮次尾，确保上一轮末尾精准命中缓存、本轮末尾写入新缓存。
    let mut turn_tails: Vec<usize> = Vec::new();
    for (idx, msg) in chat_request.messages.iter().enumerate() {
        if is_anthropic_cacheable_turn_message(msg) {
            if let Some(last) = turn_tails.last_mut().filter(|prev| **prev + 1 == idx) {
                *last = idx;
            } else {
                turn_tails.push(idx);
            }
        }
    }
    let tail_start = turn_tails.len().saturating_sub(2);
    for &index in &turn_tails[tail_start..] {
        marked |= set_message_ephemeral_cache(&mut chat_request.messages[index]);
    }
    marked
}

pub const MAX_RETRY_ATTEMPTS: u32 = 3;
pub const RETRY_DELAY_BASE_MS: u64 = 2000;
pub const DEFAULT_REQUEST_TIMEOUT_SECS: u64 = 180; // 3分钟默认超时

/// 从网络配置中获取重试次数，如果没有配置则使用默认值
pub fn get_retry_attempts_from_config(
    config_feature_map: &HashMap<String, HashMap<String, crate::db::system_db::FeatureConfig>>,
) -> u32 {
    if let Some(network_config) = config_feature_map.get("network_config") {
        if let Some(retry_config) = network_config.get("retry_attempts") {
            if let Ok(attempts) = retry_config.value.parse::<u32>() {
                return attempts;
            }
        }
    }
    MAX_RETRY_ATTEMPTS
}

/// 从网络配置中获取请求超时时间（秒），如果没有配置则使用默认值
pub fn get_request_timeout_from_config(
    config_feature_map: &HashMap<String, HashMap<String, crate::db::system_db::FeatureConfig>>,
) -> u64 {
    if let Some(network_config) = config_feature_map.get("network_config") {
        if let Some(timeout_config) = network_config.get("request_timeout") {
            if let Ok(timeout) = timeout_config.value.parse::<u64>() {
                return timeout;
            }
        }
    }
    DEFAULT_REQUEST_TIMEOUT_SECS
}

/// 从网络配置中获取网络代理URL
pub fn get_network_proxy_from_config(
    config_feature_map: &HashMap<String, HashMap<String, crate::db::system_db::FeatureConfig>>,
) -> Option<String> {
    if let Some(network_config) = config_feature_map.get("network_config") {
        if let Some(proxy_config) = network_config.get("network_proxy") {
            let proxy_url = proxy_config.value.trim();
            if !proxy_url.is_empty() {
                return Some(proxy_url.to_string());
            }
        }
    }
    None
}

pub fn agent_network_proxy(
    providers: &[crate::db::llm_db::LLMProviderConfig],
    features: &HashMap<String, HashMap<String, crate::db::system_db::FeatureConfig>>,
) -> Option<String> {
    if providers.iter().any(|c| c.name == "proxy_enabled" && c.value == "true") {
        get_network_proxy_from_config(features)
    } else {
        None
    }
}

/// 根据代理地址构建常见的代理环境变量
pub fn build_proxy_env_vars(proxy_url: &str) -> HashMap<String, String> {
    let proxy_url = proxy_url.trim();
    if proxy_url.is_empty() {
        return HashMap::new();
    }

    ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"]
        .into_iter()
        .map(|key| (key.to_string(), proxy_url.to_string()))
        .collect()
}

/// 从工具错误配置中获取是否继续对话（默认开启）
pub fn get_continue_on_tool_error_from_config(
    config_feature_map: &HashMap<String, HashMap<String, crate::db::system_db::FeatureConfig>>,
) -> bool {
    if let Some(tool_config) = config_feature_map.get("tool_error_continue") {
        if let Some(enabled_config) = tool_config.get("enabled") {
            let raw_value = enabled_config.value.trim().to_lowercase();
            if raw_value == "false" || raw_value == "0" {
                return false;
            }
        }
    }
    true
}

/// 从网络配置中获取自定义 HTTP Headers
pub fn get_custom_headers_from_config(
    config_feature_map: &HashMap<String, HashMap<String, crate::db::system_db::FeatureConfig>>,
) -> HashMap<String, String> {
    if let Some(network_config) = config_feature_map.get("network_config") {
        if let Some(headers_config) = network_config.get("custom_headers") {
            let headers_json = headers_config.value.trim();
            if !headers_json.is_empty() {
                if let Ok(parsed) = serde_json::from_str::<HashMap<String, String>>(headers_json) {
                    return parsed;
                }
            }
        }
    }
    HashMap::new()
}

/// 计算重试延迟，使用指数退避策略
pub fn calculate_retry_delay(attempt: u32) -> u64 {
    RETRY_DELAY_BASE_MS * (2_u64.pow(attempt.saturating_sub(1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feature_entry(feature_code: &str, key: &str, value: &str) -> FeatureConfig {
        FeatureConfig {
            id: None,
            feature_code: feature_code.to_string(),
            key: key.to_string(),
            value: value.to_string(),
            data_type: "string".to_string(),
            description: None,
        }
    }

    #[test]
    fn test_parse_combined_model_selection() {
        assert_eq!(
            parse_combined_model_selection("gpt-4o-mini%%12"),
            Some(("gpt-4o-mini".to_string(), 12))
        );
        assert_eq!(
            parse_combined_model_selection("  vendor/model%%alias%%7  "),
            Some(("vendor/model%%alias".to_string(), 7))
        );
        assert_eq!(parse_combined_model_selection(""), None);
        assert_eq!(parse_combined_model_selection("gpt-4o-mini"), None);
        assert_eq!(parse_combined_model_selection("%%12"), None);
        assert_eq!(parse_combined_model_selection("gpt-4o-mini%%0"), None);
        assert_eq!(parse_combined_model_selection("gpt-4o-mini%%-3"), None);
        assert_eq!(parse_combined_model_selection("gpt-4o-mini%%abc"), None);
    }

    #[test]
    fn test_resolve_default_light_and_decision_models() {
        let mut map: HashMap<String, HashMap<String, FeatureConfig>> = HashMap::new();
        assert_eq!(resolve_default_light_model(&map), None);
        assert_eq!(resolve_default_decision_model(&map), None);

        let mut summary = HashMap::new();
        summary.insert(
            DEFAULT_LIGHT_MODEL_KEY.to_string(),
            feature_entry("conversation_summary", DEFAULT_LIGHT_MODEL_KEY, "flash-mini%%5"),
        );
        summary.insert(
            DEFAULT_DECISION_MODEL_KEY.to_string(),
            feature_entry("conversation_summary", DEFAULT_DECISION_MODEL_KEY, "jev-latest%%9"),
        );
        map.insert("conversation_summary".to_string(), summary);

        assert_eq!(
            resolve_default_light_model(&map),
            Some(("flash-mini".to_string(), 5))
        );
        assert_eq!(
            resolve_default_decision_model(&map),
            Some(("jev-latest".to_string(), 9))
        );
    }
}
