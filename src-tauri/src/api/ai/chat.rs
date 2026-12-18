use super::reply_protocol::{native_enabled, redact_response, FrameTail, ReplyCheck, ReplyFailure, ReplyMode};
use crate::api::ai::config::{calculate_retry_delay, get_retry_attempts_from_config};
use crate::api::ai::events::{
    ConversationEvent, ConversationListActivityEvent, MessageAddEvent, MessageUpdateEvent,
};
use crate::api::ai::title::{
    maybe_generate_title_from_conversation_if_needed, spawn_title_generation,
};
use crate::api::ai::types::McpOverrideConfig;
use crate::api::ai_api::{
    resolve_tool_name, try_dispatch_queued_message_after_completion, ToolNameMapping,
};
use crate::db::assistant_db::Assistant;
use crate::db::conversation_db::{
    AttachmentType, ConversationDatabase, Message, MessageAttachment, Repository,
};
use crate::db::system_db::FeatureConfig;
use crate::errors::AppError;
use crate::plugin::hook_bus::PluginHookBus;
use crate::state::activity_state::ConversationActivityManager;
use crate::state::message_token::MessageTokenManager;
use crate::utils::window_utils::{
    emit_conversation_list_activity,
    send_error_to_appropriate_window,
};
use anyhow::Context as _;
use futures::StreamExt;
use genai::chat::ChatStreamEvent;
use genai::chat::{Binary, BinarySource, ChatOptions, ChatRequest, ContentPart, ToolCall, Usage};
use crate::api::genai_client::Client;
use scraper::{Html, Selector};
use serde::Serialize;
use serde_json;
use std::collections::HashMap;
use tauri::Manager;
use tokio::time::{sleep, Duration};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, warn};

/// HTTP 错误详情，包含状态码、响应体、端点等
#[derive(Debug, Clone, Default)]
pub struct HttpErrorDetails {
    pub status_code: Option<u16>,
    pub response_body: Option<String>,
    pub endpoint: Option<String>,
    pub request_id: Option<String>,
}

fn positive_token_count(value: i32) -> Option<i32> {
    (value > 0).then_some(value)
}

/// LeaderAI #161: normal stop/DONE with zero assistant body.
pub(crate) const EMPTY_MODEL_REPLY_NOTICE: &str = "模型返回了空内容";
/// 只有推理、没有正文时的说明（与真正的空输出区分）。
pub(crate) const REASONING_ONLY_MODEL_REPLY_NOTICE: &str = "模型只返回了思考过程，没有给出正文";

/// 空回复或格式错误产生的本地说明：
/// 构建后续请求上下文时整条排除，避免把它当作助手说过的话发回给模型。
pub(crate) fn is_local_reply_notice(message: &Message) -> bool {
    message.message_type == "response"
        && message.metadata_json.as_deref()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
            .and_then(|metadata| metadata.get("local_reply_notice").cloned())
            .is_some_and(|notice| {
                notice.get("source").and_then(|v| v.as_str()) == Some("aipp")
                    && matches!(notice.get("kind").and_then(|v| v.as_str()),
                        Some("empty_model_reply" | "reasoning_only_model_reply" | "unexpected_native_tool_call"))
            })
}

/// Classify both streaming and non-streaming successful responses identically.
/// Provenance is stored separately from visible text: a genuine model response
/// which happens to repeat our notice remains part of the conversation context.
pub(crate) fn prepare_empty_model_reply(
    content: &mut String,
    reasoning: &str,
    tool_call_count: usize,
    binary_count: usize,
    metadata: Option<String>,
) -> Option<String> {
    if !should_announce_empty_model_reply(content, tool_call_count, binary_count) {
        return metadata;
    }
    *content = empty_model_reply_notice(reasoning).to_string();
    let mut map = metadata_object_from_raw(metadata.as_deref());
    map.insert("local_reply_notice".into(), serde_json::json!({
        "source": "aipp",
        "kind": if reasoning.trim().is_empty() {
            "empty_model_reply"
        } else {
            "reasoning_only_model_reply"
        },
    }));
    Some(serde_json::Value::Object(map).to_string())
}

pub(crate) fn empty_model_reply_notice(reasoning_content: &str) -> &'static str {
    if reasoning_content.trim().is_empty() {
        EMPTY_MODEL_REPLY_NOTICE
    } else {
        REASONING_ONLY_MODEL_REPLY_NOTICE
    }
}

pub(crate) fn should_announce_empty_model_reply(
    response_content: &str,
    tool_call_count: usize,
    binary_count: usize,
) -> bool {
    response_content.trim().is_empty() && tool_call_count == 0 && binary_count == 0
}


fn cache_creation_tokens_from_usage(usage: &Usage) -> Option<i32> {
    let details = usage.prompt_tokens_details.as_ref()?;
    let explicit = details.cache_creation_tokens.unwrap_or(0);
    let by_ttl = details
        .cache_creation_details
        .as_ref()
        .map(|ttl| {
            ttl.ephemeral_5m_tokens.unwrap_or(0) + ttl.ephemeral_1h_tokens.unwrap_or(0)
        })
        .unwrap_or(0);

    positive_token_count(explicit.max(by_ttl))
}

fn metadata_object_from_raw(existing_metadata_json: Option<&str>) -> serde_json::Map<String, serde_json::Value> {
    match existing_metadata_json {
        Some(raw) if !raw.trim().is_empty() => match serde_json::from_str::<serde_json::Value>(raw) {
            Ok(serde_json::Value::Object(map)) => map,
            Ok(_) | Err(_) => serde_json::Map::new(),
        },
        _ => serde_json::Map::new(),
    }
}


/// LeaderAI #159: tag partial stream messages from a failed/retry attempt so the UI
/// can group by attempt index instead of listing interrupted partials flat.
fn build_stream_retry_metadata_json(
    existing_metadata_json: Option<&str>,
    session_id: &str,
    attempt: u32,
    status: &str,
    error_summary: Option<&str>,
) -> String {
    let mut map = metadata_object_from_raw(existing_metadata_json);
    let mut retry_meta = serde_json::Map::new();
    retry_meta.insert("session_id".to_string(), serde_json::json!(session_id));
    retry_meta.insert("attempt".to_string(), serde_json::json!(attempt));
    retry_meta.insert("status".to_string(), serde_json::json!(status));
    if let Some(error) = error_summary.map(str::trim).filter(|value| !value.is_empty()) {
        let truncated = if error.chars().count() > 500 {
            format!("{}…", error.chars().take(500).collect::<String>())
        } else {
            error.to_string()
        };
        retry_meta.insert("error".to_string(), serde_json::json!(truncated));
    }
    map.insert(
        "stream_retry".to_string(),
        serde_json::Value::Object(retry_meta),
    );
    serde_json::to_string(&serde_json::Value::Object(map)).unwrap_or_else(|_| {
        serde_json::json!({
            "stream_retry": {
                "session_id": session_id,
                "attempt": attempt,
                "status": status,
            }
        })
        .to_string()
    })
}

fn apply_stream_retry_metadata(
    conversation_db: &ConversationDatabase,
    window: &tauri::Window,
    conversation_id: i64,
    message_ids: &[i64],
    session_id: &str,
    attempt: u32,
    status: &str,
    error_summary: Option<&str>,
) {
    if message_ids.is_empty() {
        return;
    }
    let Ok(repo) = conversation_db.message_repo() else {
        return;
    };
    let now = chrono::Utc::now();
    for &msg_id in message_ids {
        let Ok(Some(mut message)) = repo.read(msg_id) else {
            continue;
        };
        message.metadata_json = Some(build_stream_retry_metadata_json(
            message.metadata_json.as_deref(),
            session_id,
            attempt,
            status,
            error_summary,
        ));
        if status == "interrupted" && message.finish_time.is_none() {
            message.finish_time = Some(now);
        }
        if let Err(error) = repo.update(&message) {
            warn!(message_id = msg_id, error = %error, "failed to persist stream_retry metadata");
            continue;
        }

        if status == "interrupted" {
            let update_event = ConversationEvent {
                r#type: "message_update".to_string(),
                data: serde_json::to_value(MessageUpdateEvent {
                    message_id: msg_id,
                    message_type: message.message_type.clone(),
                    content: message.content.clone(),
                    is_done: true,
                    token_count: None,
                    input_token_count: None,
                    output_token_count: None,
                    ttft_ms: None,
                    tps: None,
                })
                .unwrap_or(serde_json::json!({})),
            };
            send_conversation_event_to_chat_windows(
                window.app_handle(),
                conversation_id,
                update_event,
            );
        }

        send_conversation_event_to_chat_windows(
            window.app_handle(),
            conversation_id,
            ConversationEvent {
                r#type: "message_metadata_update".to_string(),
                data: serde_json::json!({ "message_id": msg_id }),
            },
        );
    }
}


pub(crate) fn merge_chat_response_metadata(
    existing_metadata_json: Option<&str>,
    usage: Option<&Usage>,
    response_id: Option<&str>,
    billing: Option<&serde_json::Value>,
) -> Option<String> {
    if usage.is_none() && billing.is_none() && response_id.and_then(|id| (!id.trim().is_empty()).then_some(id)).is_none()
    {
        return existing_metadata_json.map(ToOwned::to_owned);
    }

    let mut map = metadata_object_from_raw(existing_metadata_json);

    if let Some(response_id) = response_id.map(str::trim).filter(|id| !id.is_empty()) {
        map.insert("response_id".to_string(), serde_json::json!(response_id));
    }

    if let Some(billing) = billing.and_then(crate::api::opencode_go::billing_metadata) {
        map.insert("opencode_go".into(), billing);
    }
    let Some(usage) = usage else {
        return serde_json::to_string(&serde_json::Value::Object(map)).ok();
    };

    let thought_tokens = usage
        .completion_tokens_details
        .as_ref()
        .and_then(|details| details.reasoning_tokens)
        .and_then(positive_token_count);
    let cached_input_tokens = usage
        .prompt_tokens_details
        .as_ref()
        .and_then(|details| details.cached_tokens)
        .filter(|value| *value >= 0);
    let cached_write_tokens = cache_creation_tokens_from_usage(usage);

    if usage.total_tokens.is_some() || usage.prompt_tokens.is_some() || usage.completion_tokens.is_some() {
        map.insert("usage_source".into(), serde_json::json!("reported"));
    }

    if thought_tokens.is_none() && cached_input_tokens.is_none() && cached_write_tokens.is_none() {
        return serde_json::to_string(&serde_json::Value::Object(map)).ok();
    }

    if let Some(value) = thought_tokens {
        map.insert("thought_tokens".to_string(), serde_json::json!(value));
    } else {
        map.remove("thought_tokens");
    }

    if let Some(value) = cached_input_tokens {
        map.insert("cached_input_tokens".to_string(), serde_json::json!(value));
        map.insert("cached_read_tokens".to_string(), serde_json::json!(value));
    } else {
        map.remove("cached_input_tokens");
        map.remove("cached_read_tokens");
    }

    if let Some(value) = cached_write_tokens {
        map.insert("cache_creation_tokens".to_string(), serde_json::json!(value));
        map.insert("cached_write_tokens".to_string(), serde_json::json!(value));
    } else {
        map.remove("cache_creation_tokens");
        map.remove("cached_write_tokens");
    }

    serde_json::to_string(&serde_json::Value::Object(map)).ok()
}

/// 从 genai::Error 中提取 HTTP 错误详情
fn extract_http_error_details(error: &genai::Error) -> HttpErrorDetails {
    let mut details = HttpErrorDetails::default();

    match error {
        genai::Error::HttpError { status, body, .. } => {
            details.status_code = Some(status.as_u16());
            details.response_body = Some(body.clone());
        }
        // WebModelCall 和 WebAdapterCall 包含 webc_error
        genai::Error::WebModelCall { webc_error, .. } | genai::Error::WebAdapterCall { webc_error, .. } => {
            extract_webc_error_details(webc_error, &mut details);
        }
        // ChatResponse 包含 body (JSON Value)
        genai::Error::ChatResponse { body, .. } => {
            details.response_body =
                Some(serde_json::to_string_pretty(body).unwrap_or_else(|_| body.to_string()));
            // 尝试从 body 中提取状态码和请求ID
            if let Some(error_obj) = body.get("error") {
                if let Some(code) = error_obj.get("code").and_then(|c| c.as_str()) {
                    // 常见的错误代码映射到 HTTP 状态码
                    details.status_code = match code {
                        "invalid_api_key" | "authentication_error" => Some(401),
                        "insufficient_quota" | "rate_limit_exceeded" => Some(429),
                        "model_not_found" => Some(404),
                        "context_length_exceeded" | "invalid_request_error" => Some(400),
                        "server_error" => Some(500),
                        _ => None,
                    };
                }
            }
            // 提取 request_id
            if let Some(req_id) = body.get("request_id").and_then(|r| r.as_str()) {
                details.request_id = Some(req_id.to_string());
            }
        }
        // WebStream 错误
        genai::Error::WebStream { cause, .. } => {
            // 尝试从 cause 字符串中解析状态码
            parse_status_from_string(cause, &mut details);
        }
        _ => {
            // 对于其他错误，尝试从错误字符串解析
            let error_str = error.to_string();
            parse_status_from_string(&error_str, &mut details);
        }
    }

    details
}

/// 从 webc::Error 中提取详情
fn extract_webc_error_details(webc_error: &genai::webc::Error, details: &mut HttpErrorDetails) {
    match webc_error {
        genai::webc::Error::ResponseFailedStatus { status, body, headers: _ } => {
            details.status_code = Some(status.as_u16());
            details.response_body = Some(body.clone());
            // 尝试从响应体中解析更多信息
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(body) {
                if let Some(req_id) = json.get("request_id").and_then(|r| r.as_str()) {
                    details.request_id = Some(req_id.to_string());
                }
            }
        }
        genai::webc::Error::ResponseFailedNotJson { content_type, .. } => {
            details.response_body =
                Some(format!("响应不是有效的 JSON，Content-Type: {}", content_type));
        }
        genai::webc::Error::Reqwest(reqwest_error) => {
            if let Some(status) = reqwest_error.status() {
                details.status_code = Some(status.as_u16());
            }
            if let Some(url) = reqwest_error.url() {
                details.endpoint = Some(display_endpoint(url));
            }
        }
        _ => {}
    }
}

/// 从错误字符串中解析状态码
fn parse_status_from_string(error_str: &str, details: &mut HttpErrorDetails) {
    // Only inspect transport diagnostics before the response body or debug headers.
    let (diagnostic, body) = error_str.split_once("Body:").unwrap_or((error_str, ""));
    let diagnostic = diagnostic.split("headers:").next().unwrap_or(diagnostic);
    if details.status_code.is_none() {
        for marker in ["Status: ", "status code '"] {
            if let Some((_, rest)) = diagnostic.split_once(marker) {
                details.status_code = rest.split(|c: char| !c.is_ascii_digit()).next()
                    .and_then(|code| code.parse().ok()).filter(|code| (100..=599).contains(code));
                if details.status_code.is_some() { break; }
            }
        }
    }
    if details.endpoint.is_none() {
        if let Some((_, rest)) = diagnostic.split_once("error sending request for url (") {
            if let Some((url, _)) = rest.split_once(')') {
                details.endpoint = reqwest::Url::parse(url).ok()
                    .filter(|url| matches!(url.scheme(), "http" | "https"))
                    .map(|url| display_endpoint(&url));
            }
        }
    }
    if details.response_body.is_none() {
        let mut values = serde_json::Deserializer::from_str(body.trim_start()).into_iter::<serde_json::Value>();
        if let Some(Ok(value)) = values.next() {
            details.response_body = Some(value.to_string());
        }
    }
}

fn display_endpoint(url: &reqwest::Url) -> String {
    let mut endpoint = url.clone();
    let _ = endpoint.set_username("");
    let _ = endpoint.set_password(None);
    endpoint.set_query(None);
    endpoint.set_fragment(None);
    endpoint.to_string()
}

/// 从 anyhow::Error 链中尝试提取 HTTP 错误详情
fn extract_http_details_from_anyhow(error: &anyhow::Error) -> HttpErrorDetails {
    // 首先尝试直接转换为 genai::Error
    if let Some(genai_error) = error.downcast_ref::<genai::Error>() {
        return extract_http_error_details(genai_error);
    }

    // 遍历错误链
    let mut details = HttpErrorDetails::default();
    let error_string = error.to_string();

    // 从错误字符串中解析
    parse_status_from_string(&error_string, &mut details);

    // 遍历 source 链
    let mut current: Option<&(dyn std::error::Error + 'static)> = error.source();
    while let Some(source) = current {
        // 尝试转换为 genai::Error
        if let Some(genai_error) = source.downcast_ref::<genai::Error>() {
            let genai_details = extract_http_error_details(genai_error);
            // 合并详情（优先使用已有的非空值）
            if details.status_code.is_none() {
                details.status_code = genai_details.status_code;
            }
            if details.response_body.is_none() {
                details.response_body = genai_details.response_body;
            }
            if details.endpoint.is_none() {
                details.endpoint = genai_details.endpoint;
            }
            if details.request_id.is_none() {
                details.request_id = genai_details.request_id;
            }
            break;
        }

        // 尝试从 source 错误字符串中解析
        let source_str = source.to_string();
        if details.status_code.is_none() || details.response_body.is_none() {
            parse_status_from_string(&source_str, &mut details);
        }

        current = source.source();
    }

    details
}

/// 删除会话中最后一条错误消息（如果最后一条是 error）
async fn cleanup_last_error_message(
    conversation_db: &ConversationDatabase,
    conversation_id: i64,
) -> anyhow::Result<()> {
    // 读取该会话的所有消息（含附件信息）
    let messages = conversation_db
        .message_repo()
        .context("failed to get message_repo for cleanup")?
        .list_by_conversation_id(conversation_id)
        .context("failed to list messages for cleanup")?;

    // 找到 id 最大的消息
    if let Some((last_msg, _)) = messages.iter().max_by_key(|(m, _)| m.id).cloned() {
        if last_msg.message_type == "error" {
            // 删除该错误消息
            let _ = conversation_db
                .message_repo()
                .context("failed to get message_repo for delete")?
                .delete(last_msg.id);
        }
    }

    Ok(())
}

/// 发送消息完成通知
/// 输出消息类型
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputType {
    None,
    Reasoning,
    Response,
}

impl Default for OutputType {
    fn default() -> Self {
        OutputType::None
    }
}

/// A tool chunk can create a response row while reasoning remains the active text stream.
fn pending_stream_ends(
    active: OutputType,
    reasoning: Option<(i64, chrono::DateTime<chrono::Utc>)>,
    response: Option<(i64, chrono::DateTime<chrono::Utc>)>,
) -> Vec<(&'static str, i64, chrono::DateTime<chrono::Utc>)> {
    if active == OutputType::None {
        return Vec::new(); // Keep the existing finish_stream_messages path for streams without text.
    }
    let mut ends = Vec::with_capacity(2);
    if active == OutputType::Reasoning {
        if let Some((id, start)) = reasoning {
            ends.push(("reasoning", id, start));
        }
    }
    if let Some((id, start)) = response {
        ends.push(("response", id, start));
    }
    ends
}

fn emit_message_add_event(
    window: &tauri::Window,
    conversation_id: i64,
    message_id: i64,
    message_type: &str,
) -> anyhow::Result<()> {
    let add_event = ConversationEvent {
        r#type: "message_add".to_string(),
        data: serde_json::to_value(MessageAddEvent {
            message_id,
            message_type: message_type.to_string(),
        })
        .unwrap(),
    };
    send_conversation_event_to_chat_windows(window.app_handle(), conversation_id, add_event);
    Ok(())
}

const FILTERED_WEB_REPLY: &str = "DeepSeek 已停止回答此问题。";

fn deepseek_web_data(content: &genai::chat::MessageContent) -> Option<&serde_json::Value> {
    content.iter().find_map(|part| match part {
        genai::chat::ContentPart::Custom(part) if part.typ() == Some("deepseek_web")
            && part.adapter_kind() == Some(genai::adapter::AdapterKind::DeepSeek) => Some(&part.data),
        _ => None,
    })
}

fn web_metadata(existing: Option<String>, web: Option<&serde_json::Value>, filtered: bool, reasoning: Option<&str>) -> Option<String> {
    if web.is_none() && !filtered { return existing; }
    let mut data = metadata_object_from_raw(existing.as_deref());
    if let Some(web) = web {
        let mut web = web.clone();
        if let Some(reasoning) = reasoning { web["final_reasoning"] = reasoning.into(); }
        data.insert("deepseek_web".into(), web);
    }
    if filtered { data.insert("deepseek_filtered".into(), true.into()); }
    Some(serde_json::Value::Object(data).to_string())
}

/// DeepSeek 服务端联网进行中：把已收到的 server_tool_event 写进回复的 metadata（deepseek_web.events），
/// 通知界面刷新卡片。结束时由完整的 deepseek_web（含 server_tool_calls）覆盖。
fn publish_live_web_events(
    conversation_db: &ConversationDatabase,
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    message_id: i64,
    events: &[serde_json::Value],
) -> anyhow::Result<()> {
    let repo = conversation_db.message_repo()?;
    let existing = repo.read(message_id)?.context("missing response for DeepSeek web progress")?;
    let metadata = web_metadata(existing.metadata_json, Some(&serde_json::json!({ "events": events })), false, None);
    repo.update_metadata(message_id, metadata.as_deref())?;
    send_conversation_event_to_chat_windows(app_handle, conversation_id, ConversationEvent {
        r#type: "message_metadata_update".into(),
        data: serde_json::json!({ "message_id": message_id }),
    });
    Ok(())
}

/// 只有调用开始/完成会改变卡片；步骤思考结束等事件不触发界面刷新。
fn is_live_web_call_event(event: &serde_json::Value) -> bool {
    matches!(event["type"].as_str(), Some("call_started" | "call_completed"))
}

fn split_captured_content(
    captured_content: genai::chat::MessageContent,
) -> (Vec<ToolCall>, Vec<Binary>) {
    let mut tool_calls = Vec::new();
    let mut binaries = Vec::new();

    for part in captured_content.into_parts() {
        match part {
            ContentPart::ToolCall(tool_call) => tool_calls.push(tool_call),
            ContentPart::Binary(binary) => binaries.push(binary),
            _ => {}
        }
    }

    (tool_calls, binaries)
}

fn infer_image_extension_from_content_type(content_type: &str) -> &'static str {
    match content_type.trim().to_ascii_lowercase().as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "image/bmp" => "bmp",
        "image/tiff" => "tiff",
        _ => "img",
    }
}

fn build_binary_attachment_url(binary: &Binary, index: usize) -> String {
    if let Some(name) = binary.name.as_deref().map(str::trim).filter(|name| !name.is_empty()) {
        return name.to_string();
    }

    if let BinarySource::Url(url) = &binary.source {
        if !url.trim().is_empty() {
            return url.clone();
        }
    }

    format!(
        "generated-image-{}.{}",
        index + 1,
        infer_image_extension_from_content_type(&binary.content_type)
    )
}

fn build_image_attachment_from_binary(
    binary: Binary,
    message_id: i64,
    index: usize,
) -> Option<MessageAttachment> {
    if !binary.is_image() {
        return None;
    }

    let attachment_url = Some(build_binary_attachment_url(&binary, index));
    let attachment_content = Some(binary.into_url());

    Some(MessageAttachment {
        id: 0,
        message_id,
        attachment_type: AttachmentType::Image,
        attachment_url,
        attachment_content,
        attachment_hash: None,
        use_vector: false,
        token_count: Some(0),
    })
}

fn persist_response_image_attachments(
    conversation_db: &ConversationDatabase,
    message_id: i64,
    binaries: Vec<Binary>,
) -> anyhow::Result<usize> {
    if binaries.is_empty() {
        return Ok(0);
    }

    let attachment_repo = conversation_db
        .attachment_repo()
        .context("failed to get attachment_repo for response image attachments")?;
    let mut persisted_count = 0;

    for (index, binary) in binaries.into_iter().enumerate() {
        let content_type = binary.content_type.clone();
        let Some(attachment) = build_image_attachment_from_binary(binary, message_id, index) else {
            debug!(
                message_id,
                index, content_type, "skipping non-image binary attachment from response"
            );
            continue;
        };

        attachment_repo.create(&attachment).with_context(|| {
            format!("failed to persist image attachment {} for message {}", index, message_id)
        })?;
        persisted_count += 1;
    }

    Ok(persisted_count)
}

/// A final error already delivered to the chat by a model handler.
#[derive(Debug, thiserror::Error)]
#[error("模型请求失败，错误已写入会话")]
pub(crate) struct ReportedChatError;

#[derive(Debug, thiserror::Error)]
#[error("写入流式消息失败（conversation_id={0}）")]
struct StreamMessageWrite(i64);

/// 创建并发出 message_add 事件，返回消息ID
/// 同时设置活动状态以显示闪亮边框
async fn ensure_stream_message(
    conversation_db: &ConversationDatabase,
    window: &tauri::Window,
    conversation_id: i64,
    message_type: &str,
    initial_content: &str,
    llm_model_id: i64,
    llm_model_name: &str,
    generation_group_id: &str,
    parent_group_id_override: Option<String>,
    start_time: Option<chrono::DateTime<chrono::Utc>>,
    first_token_time: Option<chrono::DateTime<chrono::Utc>>,
    ttft_ms: Option<i64>,
) -> anyhow::Result<i64> {
    let now = chrono::Utc::now();
    let message_start_time = start_time.unwrap_or(now);

    // 在创建新的 response 消息前，如果上一条是错误消息，则清理
    if message_type == "response" {
        let _ = cleanup_last_error_message(conversation_db, conversation_id).await;
    }

    let new_message = conversation_db
        .message_repo()
        .context(StreamMessageWrite(conversation_id))?
        .create(&Message {
            id: 0,
            parent_id: None,
            conversation_id,
            message_type: message_type.to_string(),
            content: initial_content.to_string(),
            llm_model_id: Some(llm_model_id),
            llm_model_name: Some(llm_model_name.to_string()),
            created_time: message_start_time,
            start_time: Some(message_start_time),
            finish_time: None,
            token_count: 0,
            input_token_count: 0,
            output_token_count: 0,
            generation_group_id: Some(generation_group_id.to_string()),
            parent_group_id: parent_group_id_override,
            tool_calls_json: None,
            metadata_json: None,
            first_token_time,
            ttft_ms,
        })
        .context(StreamMessageWrite(conversation_id))?;

    emit_message_add_event(window, conversation_id, new_message.id, message_type)?;

    // 设置 Assistant 消息的活动状态（闪亮边框）
    if message_type == "response" || message_type == "reasoning" {
        let app_handle = window.app_handle();
        if let Some(activity_manager) = app_handle.try_state::<ConversationActivityManager>() {
            activity_manager
                .set_assistant_streaming(&app_handle, conversation_id, new_message.id)
                .await;
        }
    }

    Ok(new_message.id)
}

/// 更新消息内容并发出 message_update
fn persist_and_emit_update(
    conversation_db: &ConversationDatabase,
    window: &tauri::Window,
    conversation_id: i64,
    msg_id: i64,
    message_type: &str,
    content: &str,
    is_done: bool,
) -> anyhow::Result<()> {
    conversation_db.message_repo().context(StreamMessageWrite(conversation_id))?
        .update_content(msg_id, content).context(StreamMessageWrite(conversation_id))?;

    let update_event = ConversationEvent {
        r#type: "message_update".to_string(),
        data: serde_json::to_value(MessageUpdateEvent {
            message_id: msg_id,
            message_type: message_type.to_string(),
            content: content.to_string(),
            is_done,
            token_count: None,
            input_token_count: None,
            output_token_count: None,
            ttft_ms: None,
            tps: None,
        })
        .unwrap(),
    };
    send_conversation_event_to_chat_windows(window.app_handle(), conversation_id, update_event);

    Ok(())
}

fn spawn_plugin_event(app_handle: tauri::AppHandle, hook_name: &'static str, context: serde_json::Value) {
    tauri::async_runtime::spawn(async move {
        let _ = PluginHookBus::new(app_handle).emit_event(hook_name, context).await;
    });
}

async fn run_before_response_persist_hook(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    message_id: i64,
    message_type: &str,
    content: String,
) -> anyhow::Result<String> {
    let original_content = content.clone();
    let hook_result = PluginHookBus::new(app_handle.clone())
        .run_guard_filter(
            "chat.beforeResponsePersist",
            serde_json::json!({
                "conversationId": conversation_id,
                "messageId": message_id,
                "messageType": message_type,
                "content": content,
                "metadata": {}
            }),
        )
        .await
        .map_err(|error| anyhow::anyhow!(error))?;

    Ok(hook_result
        .context
        .get("content")
        .and_then(|value| value.as_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            hook_result
                .context
                .get("content")
                .map(|value| value.to_string())
                .unwrap_or(original_content)
        }))
}

fn emit_chat_error_hook(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    message_id: Option<i64>,
    phase: &str,
    error: &str,
    model_name: &str,
) {
    spawn_plugin_event(
        app_handle.clone(),
        "chat.onError",
        serde_json::json!({
            "conversationId": conversation_id,
            "messageId": message_id,
            "phase": phase,
            "error": error,
            "modelName": model_name,
            "metadata": {}
        }),
    );
}

fn normalize_tool_arguments_json(arguments: &serde_json::Value) -> String {
    if arguments.is_object() {
        arguments.to_string()
    } else {
        "{}".to_string()
    }
}

fn serialize_streaming_tool_arguments(arguments: &serde_json::Value) -> String {
    match arguments {
        serde_json::Value::Object(_) => arguments.to_string(),
        serde_json::Value::String(value) => value.clone(),
        serde_json::Value::Null => String::new(),
        _ => arguments.to_string(),
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PreviewCodeStreamingState {
    title: String,
    renderer: String,
    code: String,
    loading_messages: Vec<String>,
    interaction_mode: String,
    has_renderable_dom: bool,
    contains_script: bool,
    renderable_html: String,
    source_excerpt: String,
}

#[derive(Debug, Clone, Default)]
struct PreviewCodeFragmentAnalysis {
    has_renderable_dom: bool,
    contains_script: bool,
}

fn decode_json_string_fragment(raw: &str) -> String {
    serde_json::from_str::<String>(&format!("\"{}\"", raw)).unwrap_or_else(|_| {
        raw.replace("\\n", "\n")
            .replace("\\r", "\r")
            .replace("\\t", "\t")
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
    })
}

fn extract_partial_string_field(raw: &str, field_names: &[&str]) -> Option<String> {
    for field_name in field_names {
        let exact = regex::Regex::new(
            format!(r#""{}"\s*:\s*"((?:\\.|[^"\\])*)""#, regex::escape(field_name)).as_str(),
        )
        .ok()
        .and_then(|re| re.captures(raw))
        .and_then(|caps| caps.get(1).map(|capture| decode_json_string_fragment(capture.as_str())));
        if exact.is_some() {
            return exact;
        }

        let partial = regex::Regex::new(
            format!(r#""{}"\s*:\s*"([\s\S]*)$"#, regex::escape(field_name)).as_str(),
        )
        .ok()
        .and_then(|re| re.captures(raw))
        .and_then(|caps| caps.get(1).map(|capture| decode_json_string_fragment(capture.as_str())));
        if partial.is_some() {
            return partial;
        }
    }
    None
}

fn extract_partial_string_array_field(raw: &str, field_names: &[&str]) -> Vec<String> {
    for field_name in field_names {
        let Some(captures) = regex::Regex::new(
            format!(r#""{}"\s*:\s*\[([\s\S]*?)(?:\]|$)"#, regex::escape(field_name)).as_str(),
        )
        .ok()
        .and_then(|re| re.captures(raw)) else {
            continue;
        };
        let Some(items_raw) = captures.get(1).map(|capture| capture.as_str()) else {
            continue;
        };
        let mut items = Vec::new();
        if let Ok(item_regex) = regex::Regex::new(r#""((?:\\.|[^"\\])*)""#) {
            for captures in item_regex.captures_iter(items_raw) {
                if let Some(value) = captures.get(1) {
                    items.push(decode_json_string_fragment(value.as_str()));
                }
            }
        }
        return items;
    }
    Vec::new()
}

fn analyze_preview_code_fragment(code: &str) -> PreviewCodeFragmentAnalysis {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return PreviewCodeFragmentAnalysis::default();
    }

    let sanitized_for_text_visibility = regex::Regex::new(
        r"(?is)<script\b[^>]*>.*?</script>|<style\b[^>]*>.*?</style>|<title\b[^>]*>.*?</title>",
    )
    .ok()
    .map(|re| re.replace_all(trimmed, "").into_owned())
    .unwrap_or_else(|| trimmed.to_string());
    let fragment = Html::parse_fragment(trimmed);
    let contains_script = trimmed.to_ascii_lowercase().contains("<script");
    let has_renderable_element = Selector::parse("*")
        .ok()
        .map(|selector| {
            fragment.select(&selector).any(|element| {
                !matches!(
                    element.value().name(),
                    "html" | "head" | "body" | "script" | "style" | "meta" | "link" | "title"
                )
            })
        })
        .unwrap_or(false);
    let has_visible_text = !Html::parse_fragment(&sanitized_for_text_visibility)
        .root_element()
        .text()
        .collect::<String>()
        .trim()
        .is_empty();

    PreviewCodeFragmentAnalysis {
        has_renderable_dom: has_renderable_element || has_visible_text,
        contains_script,
    }
}

fn build_preview_source_excerpt(code: &str, max_chars: usize) -> String {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let excerpt: String = trimmed.chars().take(max_chars).collect();
    if trimmed.chars().count() > max_chars {
        format!("{}…", excerpt)
    } else {
        excerpt
    }
}

fn extract_preview_code_streaming_state(
    arguments: &serde_json::Value,
) -> Option<PreviewCodeStreamingState> {
    let raw_arguments = serialize_streaming_tool_arguments(arguments);
    let object = arguments.as_object();

    let title = object
        .and_then(|record| record.get("title").and_then(|value| value.as_str()))
        .map(str::to_string)
        .or_else(|| extract_partial_string_field(&raw_arguments, &["title"]))
        .unwrap_or_else(|| "inline_preview".to_string());
    let renderer = object
        .and_then(|record| record.get("renderer").and_then(|value| value.as_str()))
        .map(str::to_string)
        .or_else(|| extract_partial_string_field(&raw_arguments, &["renderer"]))
        .unwrap_or_else(|| "html".to_string());
    let code = object
        .and_then(|record| record.get("code").and_then(|value| value.as_str()))
        .map(str::to_string)
        .or_else(|| extract_partial_string_field(&raw_arguments, &["code"]))
        .unwrap_or_default();
    let interaction_mode = object
        .and_then(|record| {
            record
                .get("interaction_mode")
                .or_else(|| record.get("interactionMode"))
                .and_then(|value| value.as_str())
        })
        .map(str::to_string)
        .or_else(|| {
            extract_partial_string_field(&raw_arguments, &["interaction_mode", "interactionMode"])
        })
        .unwrap_or_else(|| "none".to_string());
    let loading_messages = object
        .and_then(|record| {
            record
                .get("loading_messages")
                .or_else(|| record.get("loadingMessages"))
                .and_then(|value| value.as_array())
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::trim))
                        .filter(|item| !item.is_empty())
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
        })
        .unwrap_or_else(|| {
            extract_partial_string_array_field(
                &raw_arguments,
                &["loading_messages", "loadingMessages"],
            )
        });

    if title.trim().is_empty() && code.trim().is_empty() && loading_messages.is_empty() {
        return None;
    }

    let analysis = analyze_preview_code_fragment(&code);

    Some(PreviewCodeStreamingState {
        title,
        renderer,
        code: code.clone(),
        loading_messages,
        interaction_mode,
        has_renderable_dom: analysis.has_renderable_dom,
        contains_script: analysis.contains_script,
        renderable_html: if analysis.has_renderable_dom { code.clone() } else { String::new() },
        source_excerpt: build_preview_source_excerpt(&code, 600),
    })
}

fn merge_streaming_text(existing: &mut String, incoming: &str) {
    if incoming.is_empty() {
        return;
    }
    if existing.is_empty() {
        existing.push_str(incoming);
        return;
    }
    if existing == incoming || existing.ends_with(incoming) {
        return;
    }
    if incoming.starts_with(existing.as_str()) {
        *existing = incoming.to_string();
        return;
    }
    if existing.starts_with(incoming) {
        return;
    }
    existing.push_str(incoming);
}

fn merge_streaming_tool_argument_value(
    existing: &mut serde_json::Value,
    incoming: &serde_json::Value,
) {
    match (existing, incoming) {
        (serde_json::Value::String(existing_text), serde_json::Value::String(incoming_text)) => {
            merge_streaming_text(existing_text, incoming_text);
        }
        (serde_json::Value::Object(existing_map), serde_json::Value::Object(incoming_map)) => {
            for (key, incoming_value) in incoming_map {
                match existing_map.get_mut(key) {
                    Some(existing_value) => {
                        merge_streaming_tool_argument_value(existing_value, incoming_value);
                    }
                    None => {
                        existing_map.insert(key.clone(), incoming_value.clone());
                    }
                }
            }
        }
        (existing_value @ serde_json::Value::Null, incoming_value) => {
            *existing_value = incoming_value.clone();
        }
        (existing_value, incoming_value) => {
            if existing_value != incoming_value {
                *existing_value = incoming_value.clone();
            }
        }
    }
}

fn merge_streaming_tool_call(existing: &mut ToolCall, incoming: &ToolCall) {
    if !incoming.fn_name.is_empty()
        && (existing.fn_name.is_empty()
            || incoming.fn_name.starts_with(&existing.fn_name)
            || incoming.fn_name.len() > existing.fn_name.len())
    {
        existing.fn_name = incoming.fn_name.clone();
    }

    merge_streaming_tool_argument_value(&mut existing.fn_arguments, &incoming.fn_arguments);

    if incoming.thought_signatures.is_some() {
        existing.thought_signatures = incoming.thought_signatures.clone();
    }
}

/// 构建包含流式工具调用标记的显示内容。
/// 将累积的流式工具调用以 `<!-- MCP_TOOL_CALL_STREAMING:... -->` 注释追加到实际
/// 文本内容之后，供前端实时展示工具调用生成进度。
fn build_streaming_tool_call_display(
    response_content: &str,
    streaming_tool_calls: &HashMap<String, ToolCall>,
    tool_name_mapping: &ToolNameMapping,
) -> String {
    let mut display = response_content.to_string();
    // 按 call_id 排序以保持确定性顺序
    let mut sorted_calls: Vec<_> = streaming_tool_calls.values().collect();
    sorted_calls.sort_by(|a, b| a.call_id.cmp(&b.call_id));
    for tc in sorted_calls {
        let (server_name, tool_name) = resolve_tool_name(&tc.fn_name, tool_name_mapping);
        let params_str = serialize_streaming_tool_arguments(&tc.fn_arguments);
        let projected = crate::mcp::execution_api::project_call_mcp_tool(&tool_name, &params_str);
        let mut marker_payload = serde_json::json!({
            "server_name": server_name,
            "tool_name": tool_name,
            "fn_arguments": params_str,
            "llm_call_id": tc.call_id,
        });
        if let Some((display_server, display_tool, display_parameters)) = &projected {
            if let Some(marker_object) = marker_payload.as_object_mut() {
                marker_object.insert("display_server_name".to_string(), serde_json::json!(display_server));
                marker_object.insert("display_tool_name".to_string(), serde_json::json!(display_tool));
                marker_object.insert(
                    "display_parameters".to_string(),
                    serde_json::json!(display_parameters),
                );
            }
        }
        let (preview_server, preview_tool, preview_arguments) = projected
            .as_ref()
            .map(|(server, tool, parameters)| (server.as_str(), tool.as_str(), parameters.as_str()))
            .unwrap_or((server_name.as_str(), tool_name.as_str(), params_str.as_str()));
        if preview_server == "ui_interaction" && preview_tool == "preview_code" {
            let preview_value = serde_json::from_str::<serde_json::Value>(preview_arguments)
                .unwrap_or(serde_json::Value::Null);
            if let Some(preview_state) = extract_preview_code_streaming_state(&preview_value) {
                if let Some(marker_object) = marker_payload.as_object_mut() {
                    marker_object.insert(
                        "preview_state".to_string(),
                        serde_json::to_value(preview_state).unwrap_or(serde_json::Value::Null),
                    );
                }
            }
        }
        let marker = format!("\n\n<!-- MCP_TOOL_CALL_STREAMING:{} -->\n", marker_payload);
        display.push_str(&marker);
    }
    display
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_merge_chat_usage_metadata_records_cache_and_reasoning() {
        let usage = Usage {
            prompt_tokens: Some(120),
            prompt_tokens_details: Some(genai::chat::PromptTokensDetails {
                cache_creation_tokens: Some(5),
                cache_creation_details: None,
                cached_tokens: Some(30),
                audio_tokens: None,
            }),
            completion_tokens: Some(40),
            completion_tokens_details: Some(genai::chat::CompletionTokensDetails {
                accepted_prediction_tokens: None,
                rejected_prediction_tokens: None,
                reasoning_tokens: Some(12),
                audio_tokens: None,
            }),
            total_tokens: Some(160),
        };

        let merged =
            merge_chat_response_metadata(Some(r#"{"existing":true}"#), Some(&usage), None, None)
                .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&merged).unwrap();

        assert_eq!(parsed["existing"], true);
        assert_eq!(parsed["usage_source"], "reported");
        assert_eq!(parsed["thought_tokens"], 12);
        assert_eq!(parsed["cached_input_tokens"], 30);
        assert_eq!(parsed["cached_read_tokens"], 30);
        assert_eq!(parsed["cache_creation_tokens"], 5);
        assert_eq!(parsed["cached_write_tokens"], 5);
    }

    #[test]
    fn test_merge_chat_usage_metadata_marks_totals_without_cache_detail_as_reported() {
        let usage = Usage { prompt_tokens: Some(120), completion_tokens: Some(4), ..Default::default() };
        let merged = merge_chat_response_metadata(None, Some(&usage), None, None).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(parsed["usage_source"], "reported");
        assert!(parsed.get("cached_input_tokens").is_none());
    }

    #[test]
    fn test_merge_chat_response_metadata_preserves_usage_when_adding_response_id() {
        let existing = r#"{"thought_tokens":12,"cached_input_tokens":30,"cached_read_tokens":30,"cached_write_tokens":5}"#;

        let merged =
            merge_chat_response_metadata(Some(existing), None, Some("resp_123"), None).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&merged).unwrap();

        assert_eq!(parsed["response_id"], "resp_123");
        assert_eq!(parsed["thought_tokens"], 12);
        assert_eq!(parsed["cached_input_tokens"], 30);
        assert_eq!(parsed["cached_read_tokens"], 30);
        assert_eq!(parsed["cached_write_tokens"], 5);
    }

    #[test]
    fn test_build_streaming_tool_call_display_empty() {
        let mapping = ToolNameMapping::new();
        let tool_calls = HashMap::new();
        let result = build_streaming_tool_call_display("Hello world", &tool_calls, &mapping);
        assert_eq!(result, "Hello world");
    }

    #[test]
    fn test_build_streaming_tool_call_display_single_tool() {
        let mapping = ToolNameMapping::new();
        let mut tool_calls = HashMap::new();
        tool_calls.insert(
            "call_1".to_string(),
            ToolCall {
                call_id: "call_1".to_string(),
                fn_name: "server__tool_name".to_string(),
                fn_arguments: serde_json::json!({"key": "value"}),
                thought_signatures: None,
            },
        );
        let result = build_streaming_tool_call_display("Hello", &tool_calls, &mapping);
        assert!(result.starts_with("Hello"));
        assert!(result.contains("MCP_TOOL_CALL_STREAMING"));
        assert!(result.contains("tool_name"));
        assert!(result.contains("server"));
    }

    #[test]
    fn test_build_streaming_tool_call_display_multiple_tools_sorted() {
        let mapping = ToolNameMapping::new();
        let mut tool_calls = HashMap::new();
        tool_calls.insert(
            "call_b".to_string(),
            ToolCall {
                call_id: "call_b".to_string(),
                fn_name: "s1__tool_b".to_string(),
                fn_arguments: serde_json::json!({}),
                thought_signatures: None,
            },
        );
        tool_calls.insert(
            "call_a".to_string(),
            ToolCall {
                call_id: "call_a".to_string(),
                fn_name: "s2__tool_a".to_string(),
                fn_arguments: serde_json::json!({}),
                thought_signatures: None,
            },
        );
        let result = build_streaming_tool_call_display("", &tool_calls, &mapping);
        // call_a should come before call_b (sorted by call_id)
        let pos_a = result.find("call_a").unwrap();
        let pos_b = result.find("call_b").unwrap();
        assert!(pos_a < pos_b, "call_a should appear before call_b");
    }

    #[test]
    fn test_build_streaming_tool_call_display_with_mapping() {
        let mut mapping = ToolNameMapping::new();
        mapping.insert(
            "sanitized__mapped_tool".to_string(),
            ("original_server".to_string(), "original_tool".to_string()),
        );
        let mut tool_calls = HashMap::new();
        tool_calls.insert(
            "call_1".to_string(),
            ToolCall {
                call_id: "call_1".to_string(),
                fn_name: "sanitized__mapped_tool".to_string(),
                fn_arguments: serde_json::json!({"arg": 42}),
                thought_signatures: None,
            },
        );
        let result = build_streaming_tool_call_display("text", &tool_calls, &mapping);
        assert!(result.contains("original_server"));
        assert!(result.contains("original_tool"));
    }

    #[test]
    fn test_native_tool_call_setup_error_hint_reconstructs_tool_call() {
        let hint = build_native_tool_call_hint(
            "default",
            "todo_write",
            r#"{"todos":[]}"#,
            None,
            "call_setup_failed",
            Some("服务器 'default' 未找到或已禁用"),
            None,
        );

        assert!(hint.contains("\"status\":\"failed\""));
        assert!(hint.contains("\"error\""));
        let message =
            crate::api::ai::conversation::reconstruct_assistant_with_tool_calls_from_content(&hint)
                .unwrap();
        let tool_calls = message.content.tool_calls();

        assert_eq!(tool_calls.len(), 1);
        assert_eq!(tool_calls[0].call_id, "call_setup_failed");
        assert_eq!(tool_calls[0].fn_name, "default__todo_write");
        assert_eq!(tool_calls[0].fn_arguments, serde_json::json!({"todos": []}));
    }

    #[test]
    fn test_call_mcp_tool_hint_keeps_protocol_name_and_exposes_display_target() {
        let hint = build_native_tool_call_hint(
            "Agent 工具",
            "call_mcp_tool",
            r#"{"server_name":"Search","tool_name":"search_web","parameters":{"query":"aipp"}}"#,
            Some(9),
            "call_projected",
            None,
            Some(("Search", "search_web", r#"{"query":"aipp"}"#)),
        );

        assert!(hint.contains("\"tool_name\":\"call_mcp_tool\""));
        assert!(hint.contains("\"display_tool_name\":\"search_web\""));
        assert!(hint.contains("\"display_server_name\":\"Search\""));
        let message =
            crate::api::ai::conversation::reconstruct_assistant_with_tool_calls_from_content(&hint)
                .unwrap();
        let tool_calls = message.content.tool_calls();
        assert_eq!(tool_calls.len(), 1);
        assert_eq!(tool_calls[0].fn_name, "Agent__call_mcp_tool");
    }

    #[test]
    fn test_build_streaming_tool_call_display_partial_arguments() {
        let mapping = ToolNameMapping::new();
        let mut tool_calls = HashMap::new();
        // Simulate partial arguments (not valid JSON object yet)
        tool_calls.insert(
            "call_1".to_string(),
            ToolCall {
                call_id: "call_1".to_string(),
                fn_name: "server__tool".to_string(),
                fn_arguments: serde_json::json!("partial"),
                thought_signatures: None,
            },
        );
        let result = build_streaming_tool_call_display("", &tool_calls, &mapping);
        assert!(result.contains("MCP_TOOL_CALL_STREAMING"));
        assert!(result.contains("partial"));
    }

    #[test]
    fn test_build_streaming_tool_call_display_preview_code_includes_preview_state() {
        let mapping = ToolNameMapping::new();
        let mut tool_calls = HashMap::new();
        tool_calls.insert(
            "call_preview".to_string(),
            ToolCall {
                call_id: "call_preview".to_string(),
                fn_name: "ui_interaction__preview_code".to_string(),
                fn_arguments: serde_json::json!({
                    "title": "compound_interest",
                    "renderer": "html",
                    "code": "<div>Live Content</div><script>console.log('ready')</script>",
                    "loading_messages": ["正在生成交互面板"],
                    "interaction_mode": "submit_once"
                }),
                thought_signatures: None,
            },
        );

        let result = build_streaming_tool_call_display("", &tool_calls, &mapping);
        assert!(result.contains("\"preview_state\""));
        assert!(result.contains("\"hasRenderableDom\":true"));
        assert!(result.contains("\"containsScript\":true"));
        assert!(result.contains("\"title\":\"compound_interest\""));
    }

    #[test]
    fn test_build_streaming_tool_call_display_preview_code_marks_script_only_as_not_renderable() {
        let mapping = ToolNameMapping::new();
        let mut tool_calls = HashMap::new();
        tool_calls.insert(
            "call_preview".to_string(),
            ToolCall {
                call_id: "call_preview".to_string(),
                fn_name: "ui_interaction__preview_code".to_string(),
                fn_arguments: serde_json::json!({
                    "title": "script_only",
                    "renderer": "html",
                    "code": "<script>console.log('boot')</script>",
                    "loading_messages": ["正在生成交互面板"],
                    "interaction_mode": "submit_once"
                }),
                thought_signatures: None,
            },
        );

        let result = build_streaming_tool_call_display("", &tool_calls, &mapping);
        assert!(result.contains("\"preview_state\""));
        assert!(result.contains("\"hasRenderableDom\":false"));
        assert!(result.contains("\"sourceExcerpt\":\"<script>console.log('boot')</script>\""));
    }

    #[test]
    fn test_extract_preview_code_streaming_state_keeps_style_prefixed_partial_html_renderable() {
        let state = extract_preview_code_streaming_state(&serde_json::json!({
            "title": "streaming_card",
            "renderer": "html",
            "code": "<style>.card{padding:12px;}</style><section class=\"card\"><h2>Revenue</h2><p>42",
            "loading_messages": ["正在生成交互面板"],
            "interaction_mode": "submit_once"
        }))
        .expect("preview state");

        assert!(state.has_renderable_dom);
        assert!(!state.contains_script);
        assert_eq!(
            state.renderable_html,
            "<style>.card{padding:12px;}</style><section class=\"card\"><h2>Revenue</h2><p>42"
        );
        assert_eq!(state.title, "streaming_card");
    }

    #[test]
    fn test_extract_preview_code_streaming_state_defaults_omitted_mode_to_none() {
        let state = extract_preview_code_streaming_state(&serde_json::json!({
            "title": "display_only",
            "renderer": "html",
            "code": "<div>Preview</div>"
        }))
        .expect("preview state");

        assert_eq!(state.interaction_mode, "none");
    }

    #[test]
    fn test_normalize_tool_arguments_json_object() {
        let args = serde_json::json!({"key": "val"});
        let result = normalize_tool_arguments_json(&args);
        assert_eq!(result, r#"{"key":"val"}"#);
    }

    #[test]
    fn test_normalize_tool_arguments_json_non_object() {
        let args = serde_json::json!("string");
        assert_eq!(normalize_tool_arguments_json(&args), "{}");
        let args = serde_json::json!(42);
        assert_eq!(normalize_tool_arguments_json(&args), "{}");
        let args = serde_json::json!(null);
        assert_eq!(normalize_tool_arguments_json(&args), "{}");
    }

    #[test]
    fn test_serialize_streaming_tool_arguments_string() {
        let args = serde_json::json!("partial");
        assert_eq!(serialize_streaming_tool_arguments(&args), "partial");
    }

    #[test]
    fn test_merge_streaming_tool_call_appends_string_deltas() {
        let mut existing = ToolCall {
            call_id: "call_1".to_string(),
            fn_name: "ui_interaction__preview_code".to_string(),
            fn_arguments: serde_json::json!("{\"code\":\"<div"),
            thought_signatures: None,
        };
        let incoming = ToolCall {
            call_id: "call_1".to_string(),
            fn_name: "ui_interaction__preview_code".to_string(),
            fn_arguments: serde_json::json!(">Loading</div>\"}"),
            thought_signatures: None,
        };

        merge_streaming_tool_call(&mut existing, &incoming);

        assert_eq!(existing.fn_arguments, serde_json::json!("{\"code\":\"<div>Loading</div>\"}"));
    }

    #[test]
    fn test_merge_streaming_tool_call_prefers_longer_accumulated_strings() {
        let mut existing = ToolCall {
            call_id: "call_1".to_string(),
            fn_name: "ui_interaction__preview_code".to_string(),
            fn_arguments: serde_json::json!("{\"code\":\"<div"),
            thought_signatures: None,
        };
        let incoming = ToolCall {
            call_id: "call_1".to_string(),
            fn_name: "ui_interaction__preview_code".to_string(),
            fn_arguments: serde_json::json!("{\"code\":\"<div>Loading"),
            thought_signatures: None,
        };

        merge_streaming_tool_call(&mut existing, &incoming);

        assert_eq!(existing.fn_arguments, serde_json::json!("{\"code\":\"<div>Loading"));
    }

    #[test]
    fn test_split_captured_content_separates_tool_calls_and_binaries() {
        let content = genai::chat::MessageContent::from_parts(vec![
            ContentPart::from_text("hello"),
            ContentPart::Binary(Binary::from_base64(
                "image/png",
                "ZmFrZV9pbWFnZQ==",
                Some("image.png".to_string()),
            )),
            ContentPart::ToolCall(ToolCall {
                call_id: "call_1".to_string(),
                fn_name: "server__tool".to_string(),
                fn_arguments: serde_json::json!({"ok": true}),
                thought_signatures: None,
            }),
        ]);

        let (tool_calls, binaries) = split_captured_content(content);

        assert_eq!(tool_calls.len(), 1);
        assert_eq!(binaries.len(), 1);
        assert_eq!(tool_calls[0].call_id, "call_1");
        assert_eq!(binaries[0].content_type, "image/png");
    }

    #[test]
    fn test_build_image_attachment_from_binary_uses_data_url_content() {
        let binary =
            Binary::from_base64("image/png", "ZmFrZV9pbWFnZQ==", Some("preview.png".to_string()));

        let attachment =
            build_image_attachment_from_binary(binary, 42, 0).expect("image attachment");

        assert_eq!(attachment.message_id, 42);
        assert_eq!(attachment.attachment_type, AttachmentType::Image);
        assert_eq!(attachment.attachment_url.as_deref(), Some("preview.png"));
        assert_eq!(
            attachment.attachment_content.as_deref(),
            Some("data:image/png;base64,ZmFrZV9pbWFnZQ==")
        );
    }
}

pub(super) fn build_native_tool_call_hint(
    server_name: &str,
    tool_name: &str,
    parameters: &str,
    call_id: Option<i64>,
    llm_call_id: &str,
    error: Option<&str>,
    display: Option<(&str, &str, &str)>,
) -> String {
    let mut payload = serde_json::json!({
        "server_name": server_name,
        "tool_name": tool_name,
        "parameters": parameters,
        "llm_call_id": llm_call_id,
    });
    if let Some((display_server, display_tool, display_parameters)) = display {
        payload["display_server_name"] = serde_json::json!(display_server);
        payload["display_tool_name"] = serde_json::json!(display_tool);
        payload["display_parameters"] = serde_json::json!(display_parameters);
    }
    if let Some(call_id) = call_id {
        payload["call_id"] = serde_json::json!(call_id);
    }
    if let Some(error) = error {
        payload["status"] = serde_json::json!("failed");
        payload["error"] = serde_json::json!(error);
    }
    format!("\n\n<!-- MCP_TOOL_CALL:{} -->\n", payload)
}

fn persist_captured_tool_call_response(
    conversation_db: &ConversationDatabase,
    response_message_id: i64,
    response_content: &str,
    captured_tool_calls: &[genai::chat::ToolCall],
) -> anyhow::Result<()> {
    if let Some(mut msg) = conversation_db
        .message_repo()
        .context("failed to get message_repo for read")?
        .read(response_message_id)?
    {
        msg.content = response_content.to_string();
        msg.tool_calls_json = serde_json::to_string(captured_tool_calls).ok();
        conversation_db
            .message_repo()
            .context("failed to get message_repo for update")?
            .update(&msg)?;
    }
    Ok(())
}

async fn create_native_tool_setup_error_result(
    app_handle: &tauri::AppHandle,
    conversation_db: &ConversationDatabase,
    window: &tauri::Window,
    conversation_id: i64,
    response_message_id: i64,
    server_name: &str,
    tool_name: &str,
    parameters: &str,
    llm_call_id: &str,
    error: &str,
) -> anyhow::Result<()> {
    let response_message = conversation_db
        .message_repo()
        .context("failed to get message_repo")?
        .read(response_message_id)?
        .ok_or_else(|| anyhow::anyhow!("response message {} not found", response_message_id))?;
    let now = chrono::Utc::now();
    let result_content = format!(
        "Tool execution completed:\n\nTool Call ID: {}\nTool: {}\nServer: {}\nParameters: {}\nResult:\nError: {}",
        llm_call_id, tool_name, server_name, parameters, error
    );

    let existing_messages = conversation_db
        .message_repo()
        .context("failed to get message_repo")?
        .list_by_conversation_id(conversation_id)?;
    let existing_tool_result = existing_messages
        .into_iter()
        .filter(|(message, _)| message.message_type == "tool_result")
        .filter_map(|(message, _)| {
            crate::api::ai::conversation::extract_tool_call_id(&message.content)
                .filter(|existing_call_id| existing_call_id == llm_call_id)
                .map(|_| message)
        })
        .max_by_key(|message| message.id);

    let tool_result_message = if let Some(mut existing_message) = existing_tool_result {
        existing_message.content = result_content.clone();
        existing_message.finish_time = Some(now);
        if existing_message.start_time.is_none() {
            existing_message.start_time = Some(now);
        }
        conversation_db
            .message_repo()
            .context("failed to update tool_result message")?
            .update(&existing_message)?;
        existing_message
    } else {
        let tool_result_message = crate::api::ai_api::add_message(
            app_handle,
            None,
            conversation_id,
            "tool_result".to_string(),
            result_content.clone(),
            response_message.llm_model_id,
            response_message.llm_model_name.clone(),
            Some(now),
            Some(now),
            0,
            response_message.generation_group_id.clone(),
            None,
        )
        .map_err(|error| anyhow::anyhow!("创建工具错误结果消息失败: {}", error))?;

        let add_event = ConversationEvent {
            r#type: "message_add".to_string(),
            data: serde_json::to_value(MessageAddEvent {
                message_id: tool_result_message.id,
                message_type: "tool_result".to_string(),
            })
            .unwrap(),
        };
        send_conversation_event_to_chat_windows(window.app_handle(), conversation_id, add_event);
        tool_result_message
    };

    let update_event = ConversationEvent {
        r#type: "message_update".to_string(),
        data: serde_json::to_value(MessageUpdateEvent {
            message_id: tool_result_message.id,
            message_type: "tool_result".to_string(),
            content: result_content,
            is_done: true,
            token_count: None,
            input_token_count: None,
            output_token_count: None,
            ttft_ms: None,
            tps: None,
        })
        .unwrap(),
    };
    send_conversation_event_to_chat_windows(window.app_handle(), conversation_id, update_event);

    Ok(())
}

async fn trigger_continuation_for_setup_error_results(
    app_handle: &tauri::AppHandle,
    conversation_db: &ConversationDatabase,
    window: &tauri::Window,
    conversation_id: i64,
    correction: Option<(i64, &str)>,
) -> anyhow::Result<()> {
    let conversation = conversation_db
        .conversation_repo()
        .context("failed to get conversation_repo")?
        .read(conversation_id)?
        .ok_or_else(|| anyhow::anyhow!("conversation {} not found", conversation_id))?;
    let assistant_id = conversation
        .assistant_id
        .ok_or_else(|| anyhow::anyhow!("对话未关联助手"))?;
    let feature_config_state = app_handle.state::<crate::FeatureConfigState>();
    crate::api::ai_api::batch_tool_result_continue_ask_ai_impl(
        app_handle.clone(),
        feature_config_state,
        window.clone(),
        conversation_id,
        assistant_id,
        crate::db::butler_goal::OUTPUT_SOURCE.try_with(|id|*id).ok().flatten(),
        correction,
    )
    .await
    .map_err(|error| anyhow::anyhow!("工具创建失败结果续写失败: {}", error))?;
    Ok(())
}

tokio::task_local! { static CORRECTING_TOOL_FORMAT: (); }

fn can_correct_tool_format(request: &ChatRequest, mapping: &ToolNameMapping) -> bool {
    !native_enabled(request) && !mapping.is_empty() && CORRECTING_TOOL_FORMAT.try_with(|_| ()).is_err()
}

async fn continue_after_tool_format_error(
    app: &tauri::AppHandle, db: &ConversationDatabase, window: &tauri::Window,
    conversation: i64, message: i64, failure: &ReplyFailure,
) -> anyhow::Result<()> {
    let prompt = failure.correction_prompt().context("本次工具调用不能重试")?;
    CORRECTING_TOOL_FORMAT.scope((), trigger_continuation_for_setup_error_results(
        app, db, window, conversation, Some((message, &prompt)),
    )).await
}

/// 并发处理捕获到的工具调用
/// 返回: (所有工具调用ID, 需要执行的工具调用ID)
/// 仅创建 DB 记录、UI hints 并确定 auto-run ID 列表，不执行工具。
/// 流式场景使用此函数后将工具执行放到后台任务，避免阻塞消息收尾。
async fn setup_captured_tool_calls(
    app_handle: &tauri::AppHandle,
    conversation_db: &ConversationDatabase,
    window: &tauri::Window,
    conversation_id: i64,
    response_message_id: i64,
    captured_tool_calls: &[genai::chat::ToolCall],
    response_content: &mut String,
    mcp_override_config: Option<&crate::api::ai::types::McpOverrideConfig>,
    tool_name_mapping: &ToolNameMapping,
) -> anyhow::Result<(Vec<i64>, Vec<i64>, usize)> {
    // 第一步：为所有工具调用创建 DB 记录和 UI hints（保持原有顺序）
    let mut all_tool_call_ids = Vec::new();
    let mut tool_call_records: Vec<(i64, String, String, String)> = Vec::new(); // (id, server, tool, parameters)
    let mut setup_error_result_count = 0usize;

    for tool_call in captured_tool_calls {
        // 使用映射表还原原始名称，用于 UI 显示和数据库记录
        let (server_name, tool_name) =
            crate::api::ai_api::resolve_tool_name(&tool_call.fn_name, tool_name_mapping);
        let raw_params_str = tool_call.fn_arguments.to_string();
        let params_str = normalize_tool_arguments_json(&tool_call.fn_arguments);
        let projected =
            crate::mcp::execution_api::project_call_mcp_tool(&tool_name, &params_str);
        let (record_server, record_tool, record_params) = projected.clone().unwrap_or_else(|| {
            (server_name.clone(), tool_name.clone(), params_str.clone())
        });
        let display = projected
            .as_ref()
            .map(|(server, tool, parameters)| (server.as_str(), tool.as_str(), parameters.as_str()));
        info!(
            conversation_id,
            response_message_id,
            llm_call_id = %tool_call.call_id,
            fn_name = %tool_call.fn_name,
            server_name = %server_name,
            tool_name = %tool_name,
            raw_arguments = %raw_params_str,
            normalized_arguments = %params_str,
            "captured native tool call"
        );

        // 创建工具调用记录（使用原始名称）
        match crate::mcp::execution_api::create_mcp_tool_call_with_llm_id(
            app_handle.clone(),
            conversation_id,
            Some(response_message_id),
            record_server.clone(),
            record_tool.clone(),
            record_params.clone(),
            Some(&tool_call.call_id),
            Some(response_message_id),
        )
        .await
        {
            Ok(tool_call_record) => {
                tool_call_records.push((
                    tool_call_record.id,
                    record_server.clone(),
                    record_tool.clone(),
                    record_params.clone(),
                ));
                all_tool_call_ids.push(tool_call_record.id);

                // 协议层保留 call_mcp_tool，展示层使用目标工具。
                let ui_hint = build_native_tool_call_hint(
                    &server_name,
                    &tool_name,
                    &params_str,
                    Some(tool_call_record.id),
                    &tool_call.call_id,
                    None,
                    display,
                );
                response_content.push_str(&ui_hint);

                // 持久化内容
                persist_captured_tool_call_response(
                    conversation_db,
                    response_message_id,
                    response_content,
                    captured_tool_calls,
                )?;
            }
            Err(e) => {
                warn!(error = %e, "failed to create MCP tool call record");
                let ui_hint = build_native_tool_call_hint(
                    &server_name,
                    &tool_name,
                    &params_str,
                    None,
                    &tool_call.call_id,
                    Some(&e),
                    display,
                );
                response_content.push_str(&ui_hint);
                persist_captured_tool_call_response(
                    conversation_db,
                    response_message_id,
                    response_content,
                    captured_tool_calls,
                )?;
                create_native_tool_setup_error_result(
                    app_handle,
                    conversation_db,
                    window,
                    conversation_id,
                    response_message_id,
                    &server_name,
                    &tool_name,
                    &params_str,
                    &tool_call.call_id,
                    &e,
                )
                .await?;
                setup_error_result_count += 1;
            }
        }
    }

    // 第二步：筛选出需要 auto_run 的工具调用 ID
    let mut auto_run_ids = Vec::new();
    if let Ok(conv) = conversation_db
        .conversation_repo()
        .context("failed to get conversation_repo")?
        .read(conversation_id)
    {
        if let Some(assistant_id) = conv.and_then(|c| c.assistant_id) {
            let mcp_info =
                crate::mcp::collect_mcp_info_for_conversation(app_handle, assistant_id, None, None, Some(conversation_id))
                    .await
                    .ok();
            let servers = mcp_info.as_ref().map(|info| info.enabled_servers.as_slice());
            for (call_id, server_name, tool_name, parameters) in &tool_call_records {
                let mut legacy_auto_run = false;
                if let Some(servers) = servers {
                    for s in servers {
                        let name_matches = s.name == *server_name
                            || crate::api::ai_api::sanitize_tool_name(&s.name) == *server_name;
                        if name_matches && s.is_enabled {
                            if let Some(t) =
                                s.tools.iter().find(|t| t.name == *tool_name && t.is_enabled)
                            {
                                if crate::mcp::detection::should_auto_run_tool(
                                    mcp_override_config,
                                    server_name,
                                    tool_name,
                                    t.is_auto_run,
                                    s.command.as_deref(),
                                ) {
                                    legacy_auto_run = true;
                                }
                            }
                        }
                    }
                }

                if crate::mcp::tool_review::should_auto_execute_after_review(
                    app_handle,
                    assistant_id,
                    conversation_id,
                    *call_id,
                    server_name,
                    tool_name,
                    parameters,
                    legacy_auto_run,
                )
                .await
                {
                    auto_run_ids.push(*call_id);
                }
            }
        }
    }

    Ok((all_tool_call_ids, auto_run_ids, setup_error_result_count))
}

/// 并发执行指定的 auto-run 工具调用，并触发后续续写。
/// 流式场景中在后台 tokio::spawn 中调用，非流式场景内联调用。
async fn execute_and_continue_tool_calls(
    app_handle: tauri::AppHandle,
    window: tauri::Window,
    conversation_id: i64,
    exec_ids: Vec<i64>,
) {
    use futures::future::join_all;

    let state = app_handle.state::<crate::AppState>();
    let feature_config_state = app_handle.state::<crate::FeatureConfigState>();

    let mut execute_futures = Vec::new();
    for call_id in &exec_ids {
        let future = crate::mcp::execution_api::execute_mcp_tool_call(
            app_handle.clone(),
            window.clone(),
            *call_id,
            false, // 不触发续写（由批量续写统一处理）
            Some(true),
        );
        execute_futures.push(future);
    }

    let results = join_all(execute_futures).await;

    for (idx, result) in results.iter().enumerate() {
        if let Err(e) = result {
            warn!(
                call_id = exec_ids[idx],
                error = %e,
                "Concurrent tool execution failed"
            );
        }
    }

    // 批量续写
    if let Err(e) = crate::mcp::execution_api::trigger_conversation_continuation_batch(
        &app_handle,
        state,
        feature_config_state,
        window,
        conversation_id,
        exec_ids,
    )
    .await
    {
        warn!(error = %e, "batch continuation failed after concurrent tool execution");
    }
}

/// 同步版本：创建 DB 记录 + UI hints + 执行（非流式场景使用）
/// 不包含续写——续写由调用方负责。
async fn handle_captured_tool_calls_concurrent(
    app_handle: &tauri::AppHandle,
    conversation_db: &ConversationDatabase,
    window: &tauri::Window,
    conversation_id: i64,
    response_message_id: i64,
    captured_tool_calls: &[genai::chat::ToolCall],
    response_content: &mut String,
    mcp_override_config: Option<&crate::api::ai::types::McpOverrideConfig>,
    tool_name_mapping: &ToolNameMapping,
) -> anyhow::Result<(Vec<i64>, Vec<i64>, usize)> {
    use futures::future::join_all;

    let (all_ids, auto_run_ids, setup_error_result_count) = setup_captured_tool_calls(
        app_handle,
        conversation_db,
        window,
        conversation_id,
        response_message_id,
        captured_tool_calls,
        response_content,
        mcp_override_config,
        tool_name_mapping,
    )
    .await?;

    // 非流式场景：内联执行（不含续写，由调用方处理）
    if !auto_run_ids.is_empty() {
        let mut execute_futures = Vec::new();
        for call_id in &auto_run_ids {
            let future = crate::mcp::execution_api::execute_mcp_tool_call(
                app_handle.clone(),
                window.clone(),
                *call_id,
                false,
                Some(true),
            );
            execute_futures.push(future);
        }

        let results = join_all(execute_futures).await;
        for (idx, result) in results.iter().enumerate() {
            if let Err(e) = result {
                warn!(
                    call_id = auto_run_ids[idx],
                    error = %e,
                    "Concurrent tool execution failed"
                );
            }
        }
    }

    Ok((all_ids, auto_run_ids, setup_error_result_count))
}

/// 助手提及信息
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct AssistantMention {
    pub assistant_id: i64,
    pub name: String,
    pub start_pos: usize,  // 字符位置（不是字节位置）
    pub end_pos: usize,    // 结束位置
    pub raw_match: String, // 原始匹配字符串 "@assistant_name"
}

/// 消息解析结果
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct MessageParseResult {
    pub mentions: Vec<AssistantMention>,
    pub cleaned_content: String,           // 移除@mentions后的内容
    pub original_content: String,          // 原始内容
    pub primary_assistant_id: Option<i64>, // 主要助手ID（第一个匹配的）
}

/// 位置限制选项
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum PositionRestriction {
    Anywhere,     // 任何位置
    StartOnly,    // 仅开头
    WordBoundary, // 单词边界（前面是空格或开头）
}

/// 解析选项
#[derive(Debug, Clone)]
pub struct ParseOptions {
    pub first_only: bool, // 只匹配第一个
    pub position_restriction: PositionRestriction,
    pub remove_mentions: bool,       // 是否从结果中移除@mentions
    pub case_sensitive: bool,        // 大小写敏感
    pub require_word_boundary: bool, // 要求词边界（替代 require_space_after）
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self {
            first_only: true,
            position_restriction: PositionRestriction::Anywhere,
            remove_mentions: true,
            case_sensitive: false,
            require_word_boundary: true,
        }
    }
}

/// 构建统一的、可被前端解析的富错误负载（JSON字符串）
/// 保留此函数以向后兼容，内部调用带 HTTP 详情的版本
#[allow(dead_code)]
fn build_rich_error_payload(
    main_message: String,
    details: Option<String>,
    model_name: Option<String>,
    phase: &str,
    attempts: Option<i32>,
    original_error: String,
) -> String {
    build_rich_error_payload_with_http_details(
        main_message,
        details,
        model_name,
        phase,
        attempts,
        original_error,
        None,
    )
}

/// 构建统一的、可被前端解析的富错误负载（JSON字符串），包含 HTTP 错误详情
fn build_rich_error_payload_with_http_details(
    main_message: String,
    details: Option<String>,
    model_name: Option<String>,
    phase: &str,
    attempts: Option<i32>,
    original_error: String,
    http_details: Option<HttpErrorDetails>,
) -> String {
    // 根据主要信息给出建议
    let mut suggestions: Vec<&str> = Vec::new();
    let lower = main_message.to_lowercase();
    let original_lower = original_error.to_lowercase();

    // For a rejected request, response headers and request IDs are not diagnostic text.
    let bad_request = http_details.as_ref().and_then(|details| details.status_code) == Some(400);
    let check_str = if bad_request { lower } else { format!("{} {}", lower, original_lower) };

    if check_str.contains("网络")
        || check_str.contains("network")
        || check_str.contains("连接")
        || check_str.contains("connection")
    {
        suggestions.push("检查网络连接与代理设置");
    }
    if check_str.contains("认证")
        || check_str.contains("api密钥")
        || check_str.contains("unauthorized")
        || check_str.contains("401")
        || check_str.contains("api_key")
    {
        suggestions.push("检查 API Key 是否正确、是否过期");
    }
    if check_str.contains("权限") || check_str.contains("forbidden") || check_str.contains("403")
    {
        suggestions.push("检查账户或密钥是否有对应权限");
    }
    if check_str.contains("频繁")
        || check_str.contains("429")
        || check_str.contains("rate limit")
        || check_str.contains("rate_limit")
    {
        suggestions.push("降低调用频率或稍后再试");
    }
    if check_str.contains("服务器")
        || check_str.contains("503")
        || check_str.contains("502")
        || check_str.contains("500")
        || check_str.contains("server_error")
    {
        suggestions.push("服务端异常，稍后重试");
    }
    if bad_request || check_str.contains("格式") || check_str.contains("json") || check_str.contains("parse") {
        suggestions.push("检查 Base URL / 模型配置与请求参数格式");
    }
    if check_str.contains("model")
        && (check_str.contains("not found")
            || check_str.contains("not_found")
            || check_str.contains("does not exist"))
    {
        suggestions.push("检查模型名称是否正确");
    }
    if check_str.contains("context_length")
        || check_str.contains("too long")
        || check_str.contains("token")
    {
        suggestions.push("尝试减少输入内容长度");
    }

    // 提取 HTTP 详情
    let (status_code, response_body, endpoint, request_id) = if let Some(ref http) = http_details {
        (
            http.status_code,
            http.response_body.clone(),
            http.endpoint.clone(),
            http.request_id.clone(),
        )
    } else {
        (None, None, None, None)
    };

    // 优先使用 HTTP 详情中的 response_body，否则使用 details
    let final_details = response_body.or(details);

    let payload = serde_json::json!({
        "message": main_message,
        "details": final_details,
        "model": model_name,
        "phase": phase,
        "attempts": attempts,
        "original_error": original_error,
        "suggestions": suggestions,
        "status": status_code,
        "endpoint": endpoint,
        "request_id": request_id,
        "timestamp": chrono::Utc::now().to_rfc3339(),
    });
    payload.to_string()
}

/// 401/403 等认证、权限错误：重试不会改变结果，不应重复请求
pub(crate) fn is_non_retryable_auth_error<E: std::fmt::Display + ?Sized>(error: &E) -> bool {
    let error_str = error.to_string().to_lowercase();
    error_str.contains("401 unauthorized")
        || error_str.contains("403 forbidden")
        || error_str.contains("status: 401")
        || error_str.contains("status: 403")
}

fn friendly_http_error(details: &HttpErrorDetails, error: &impl std::fmt::Display) -> String {
    if details.status_code == Some(400) {
        if let Some(message) = details.response_body.as_deref()
            .and_then(|body| serde_json::from_str::<serde_json::Value>(body).ok())
            .and_then(|body| body.pointer("/error/message")?.as_str().map(str::to_owned))
        {
            return format!("请求参数无效（HTTP 400）：{message}");
        }
        return "请求无效（HTTP 400），请检查模型配置与请求参数".into();
    }
    get_user_friendly_error_message(error)
}

// 将错误信息转换为用户友好的中文提示
fn get_user_friendly_error_message<E: std::fmt::Display>(error: &E) -> String {
    let error_str = error.to_string().to_lowercase();

    if error_str.contains("network")
        || error_str.contains("connection")
        || error_str.contains("timeout")
        || error_str.contains("error sending request")
        || error_str.contains("unreachable")
        || error_str.contains("dns error")
    {
        "网络连接异常，请检查网络设置".to_string()
    } else if error_str.contains("unauthorized") || error_str.contains("401") {
        "身份认证失败，请检查API密钥".to_string()
    } else if error_str.contains("forbidden") || error_str.contains("403") {
        "访问被拒绝，请检查API权限".to_string()
    } else if error_str.contains("not found") || error_str.contains("404") {
        "请求的服务不存在，请检查配置".to_string()
    } else if error_str.contains("rate limit") || error_str.contains("429") {
        "请求过于频繁，请稍后重试".to_string()
    } else if error_str.contains("quota") || error_str.contains("exceeded") {
        "API配额已用完，请检查账户状态".to_string()
    } else if error_str.contains("server")
        || error_str.contains("500")
        || error_str.contains("502")
        || error_str.contains("503")
    {
        "服务器暂时不可用，请稍后重试".to_string()
    } else if error_str.contains("json") || error_str.contains("parse") {
        "响应数据格式异常".to_string()
    } else {
        "请求失败，请稍后重试".to_string()
    }
}

/// 检查指定位置是否为词边界结尾
fn is_word_boundary_end(chars: &[char], pos: usize) -> bool {
    if pos >= chars.len() {
        return true; // 字符串结尾是有效边界
    }

    let next_char = chars[pos];

    // 如果下一个字符不是字母、数字或某些连接符，就认为是边界
    // 这样可以自动处理所有标点符号、空格、中文标点等
    !next_char.is_alphanumeric() && next_char != '_' && next_char != '-'
}

/// 检查位置是否满足限制条件
fn check_position_restriction(
    chars: &[char],
    pos: usize,
    restriction: &PositionRestriction,
) -> bool {
    match restriction {
        PositionRestriction::Anywhere => true,
        PositionRestriction::StartOnly => pos == 0,
        PositionRestriction::WordBoundary => {
            pos == 0 || chars.get(pos.saturating_sub(1)) == Some(&' ')
        }
    }
}

/// 尝试在指定位置匹配特定助手
fn try_match_specific_assistant(
    assistant: &Assistant,
    chars: &[char],
    start_pos: usize,
    options: &ParseOptions,
) -> Option<AssistantMention> {
    if chars[start_pos] != '@' {
        return None;
    }

    let assistant_name = if options.case_sensitive {
        &assistant.name
    } else {
        // 对于不区分大小写，我们需要在比较时转换
        &assistant.name
    };

    let pattern_chars: Vec<char> = format!("@{}", assistant_name).chars().collect();

    // 检查是否有足够的字符来匹配
    if start_pos + pattern_chars.len() > chars.len() {
        return None;
    }

    // 执行字符匹配
    let match_slice = &chars[start_pos..start_pos + pattern_chars.len()];

    let matches = if options.case_sensitive {
        match_slice == &pattern_chars[..]
    } else {
        match_slice.iter().collect::<String>().to_lowercase()
            == pattern_chars.iter().collect::<String>().to_lowercase()
    };

    if !matches {
        return None;
    }

    let end_pos = start_pos + pattern_chars.len();

    // 使用改进的边界检测
    if options.require_word_boundary && !is_word_boundary_end(chars, end_pos) {
        return None;
    }

    // 即使不要求word boundary，我们也需要确保这是一个完整的助手名称匹配
    // 如果assistant name后面直接跟着字母数字字符，说明这不是一个完整匹配
    if !options.require_word_boundary && end_pos < chars.len() {
        let next_char = chars[end_pos];
        // 如果下一个字符是字母或数字，说明这不是完整匹配 (例如: @gpt4help 不应该匹配 gpt4)
        if next_char.is_alphanumeric() {
            return None;
        }
    }
    Some(AssistantMention {
        assistant_id: assistant.id,
        name: assistant.name.clone(),
        start_pos,
        end_pos,
        raw_match: pattern_chars.iter().collect(),
    })
}

/// 尝试在指定位置匹配任意助手
fn try_match_assistant_at_position(
    assistants: &Vec<Assistant>,
    chars: &[char],
    start_pos: usize,
    options: &ParseOptions,
) -> Option<AssistantMention> {
    if chars[start_pos] != '@' {
        return None;
    }

    // 检查位置限制
    if !check_position_restriction(chars, start_pos, &options.position_restriction) {
        return None;
    }

    // 按名称长度从长到短排序，优先匹配更长的名称（避免部分匹配问题）
    let mut sorted_assistants = assistants.clone();
    sorted_assistants.sort_by(|a, b| b.name.len().cmp(&a.name.len()));

    // 尝试匹配每个助手名称
    for assistant in &sorted_assistants {
        if let Some(mention) = try_match_specific_assistant(assistant, chars, start_pos, options) {
            return Some(mention);
        }
    }
    None
}

/// 从内容中移除@mentions
fn remove_mentions_from_content(content: &str, mentions: &[AssistantMention]) -> String {
    if mentions.is_empty() {
        return content.to_string();
    }

    let chars: Vec<char> = content.chars().collect();
    let mut result = Vec::new();
    let mut i = 0;

    // 按开始位置排序
    let mut sorted_mentions = mentions.to_vec();
    sorted_mentions.sort_by(|a, b| a.start_pos.cmp(&b.start_pos));

    for mention in &sorted_mentions {
        // 添加mention之前的内容
        while i < mention.start_pos {
            result.push(chars[i]);
            i += 1;
        }

        // 跳过mention内容
        i = mention.end_pos;

        // 智能处理mention后的空格和标点符号
        if i < chars.len() {
            let next_char = chars[i];

            // 如果mention后面紧跟着逗号、句号等标点符号，跳过它们前面可能的空格
            if ",.!?;:，。！？；：".contains(next_char) {
                // 跳过标点符号
                i += 1;
                // 跳过标点符号后的空格
                while i < chars.len() && chars[i].is_whitespace() {
                    i += 1;
                }
            } else if next_char.is_whitespace() {
                // 如果mention后面只是空格，跳过空格
                while i < chars.len() && chars[i].is_whitespace() {
                    i += 1;
                }
            }
        }
    }

    // 添加剩余内容
    while i < chars.len() {
        result.push(chars[i]);
        i += 1;
    }

    let result_str = result.iter().collect::<String>();

    // 清理多余的空格
    result_str.split_whitespace().collect::<Vec<&str>>().join(" ").trim().to_string()
}

/// 解析消息中的助手提及
pub fn parse_assistant_mentions(
    assistants: &Vec<Assistant>,
    content: &str,
    options: &ParseOptions,
) -> Result<MessageParseResult, AppError> {
    let mut mentions = Vec::new();
    let chars: Vec<char> = content.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '@' {
            if let Some(mention) = try_match_assistant_at_position(assistants, &chars, i, options) {
                mentions.push(mention.clone());
                i = mention.end_pos;

                // 如果只需要第一个匹配，直接退出
                if options.first_only {
                    break;
                }
            } else {
                i += 1;
            }
        } else {
            i += 1;
        }
    }

    // 根据配置处理结果
    let cleaned_content = if options.remove_mentions {
        remove_mentions_from_content(content, &mentions)
    } else {
        content.to_string()
    };

    Ok(MessageParseResult {
        primary_assistant_id: mentions.first().map(|m| m.assistant_id),
        mentions,
        cleaned_content,
        original_content: content.to_string(),
    })
}

/// 从消息中提取 @assistant_name 并返回处理后的消息和助手ID
/// 如果找到 @assistant_name，则返回对应的助手ID和清理后的消息
/// 如果没有找到或找不到对应助手，则返回原始助手ID和原始消息
///
/// 这个函数保持向后兼容，内部使用新的解析器实现
pub async fn extract_assistant_from_message(
    assistants: &Vec<Assistant>,
    prompt: &str,
    default_assistant_id: i64,
) -> Result<(i64, String), AppError> {
    // 使用默认选项，保持原有行为：只匹配开头的第一个@符号
    let options = ParseOptions::default();

    let result = parse_assistant_mentions(assistants, prompt, &options)?;

    Ok((result.primary_assistant_id.unwrap_or(default_assistant_id), result.cleaned_content))
}

/// Enforce persistent controls for every provider request, including retries and
/// tool-result continuations prepared before the user paused or changed the goal.
fn ensure_model_execution_current(
    conversation_db: &ConversationDatabase,
    conversation_id: i64,
) -> anyhow::Result<()> {
    let source = crate::db::butler_goal::OUTPUT_SOURCE.try_with(|source| *source).ok().flatten();
    crate::db::butler_control::ensure_execution(
        &conversation_db.get_connection()?, conversation_id, source,
    )
}

pub async fn handle_stream_chat(
    client: &Client,
    model_name: &str,
    chat_request: &ChatRequest,
    chat_options: &ChatOptions,
    conversation_id: i64,
    conversation_db: &ConversationDatabase,
    window: &tauri::Window,
    app_handle: &tauri::AppHandle,
    need_generate_title: bool,
    user_prompt: String,
    config_feature_map: HashMap<String, HashMap<String, FeatureConfig>>,
    generation_group_id_override: Option<String>,
    parent_group_id_override: Option<String>,
    llm_model_id: i64,
    llm_model_name: String,
    mcp_override_config: Option<McpOverrideConfig>,
    tool_name_mapping: ToolNameMapping,
) -> Result<(), anyhow::Error> {
    let mut main_attempts = 0;
    let app_handle_clone = app_handle.clone();
    let cancel_token = if let Some(token_manager) = app_handle.try_state::<MessageTokenManager>() {
        token_manager.get_cancel_token(conversation_id).await
    } else {
        None
    };

    // 从配置中获取最大重试次数
    let max_retry_attempts = get_retry_attempts_from_config(&config_feature_map);

    // 同一轮 ask 的多次流式重试共享 session_id，供前端按尝试分组（LeaderAI #159）
    let retry_session_id = uuid::Uuid::new_v4().to_string();

    // 外层重试循环，处理整个流式会话
    loop {
        ensure_model_execution_current(conversation_db, conversation_id)?;
        main_attempts += 1;
        info!(attempt = main_attempts, max_attempts = max_retry_attempts, "stream chat attempt");

        let stream_result = attempt_stream_chat(
            client,
            model_name,
            chat_request,
            chat_options,
            conversation_id,
            conversation_db,
            window,
            &app_handle_clone,
            need_generate_title,
            user_prompt.clone(),
            config_feature_map.clone(),
            generation_group_id_override.clone(),
            parent_group_id_override.clone(),
            llm_model_id,
            llm_model_name.clone(),
            mcp_override_config.clone(),
            tool_name_mapping.clone(),
            cancel_token.clone(),
            main_attempts,
            &retry_session_id,
        )
        .await;

        match stream_result {
            Ok(_) => {
                info!(attempt = main_attempts, "stream chat completed");
                return Ok(());
            }
            Err(e) => {
                warn!(attempt = main_attempts, error = %e, "stream chat failed attempt");

                // 认证/权限错误重试不会成功，直接按最终失败处理
                let http_details = extract_http_details_from_anyhow(&e);
                if main_attempts >= max_retry_attempts || http_details.status_code == Some(400) || is_non_retryable_auth_error(&e) || e.is::<StreamMessageWrite>() {
                    // 最终失败，提取 HTTP 错误详情并构建结构化错误
                    let user_friendly = friendly_http_error(&http_details, &e);

                    // 使用更友好的主消息
                    let final_main = format!("AI请求失败: {}", user_friendly);
                    let payload = build_rich_error_payload_with_http_details(
                        final_main,
                        None,
                        Some(llm_model_name.clone()),
                        "stream",
                        Some(main_attempts as i32),
                        format!("{e:#}"),
                        Some(http_details),
                    );
                    error!(
                        "[[final_stream_error]]: 流式聊天在{}次尝试后失败: {}",
                        main_attempts, e
                    );

                    // 发送错误通知到合适的窗口
                    send_error_to_appropriate_window(
                        &window,
                        &user_friendly,
                        Some(conversation_id),
                    );

                    #[cfg(mobile)]
                    {
                        let notified = super::agent_completion::notify_interruption(
                            app_handle,
                            conversation_id,
                            "stream",
                            &user_friendly,
                            &config_feature_map,
                            false,
                        );
                        crate::api::mobile_recovery::record_mobile_interruption(
                            app_handle,
                            conversation_id,
                            "stream",
                            &user_friendly,
                            notified,
                        )
                        .await;
                    }

                    // 清除活动焦点（闪亮边框）
                    if let Some(activity_manager) =
                        app_handle.try_state::<ConversationActivityManager>()
                    {
                        activity_manager.clear_focus(app_handle, conversation_id).await;
                    }

                    // 创建错误消息
                    create_error_message(
                        conversation_db,
                        conversation_id,
                        llm_model_id,
                        llm_model_name.clone(),
                        &payload,
                        generation_group_id_override.clone(),
                        parent_group_id_override.clone(),
                        window,
                    )
                    .await.with_context(|| format!("请求失败（{e:#}），保存错误消息失败"))?;
                    emit_chat_error_hook(
                        app_handle,
                        conversation_id,
                        None,
                        "stream",
                        &payload,
                        &llm_model_name,
                    );

                    if need_generate_title {
                        if let Err(err) = maybe_generate_title_from_conversation_if_needed(
                            app_handle,
                            conversation_id,
                            config_feature_map.clone(),
                            window.clone(),
                            "stream failure",
                        )
                        .await
                        {
                            warn!(
                                conversation_id,
                                error = %err,
                                "failed to schedule title generation after stream failure"
                            );
                        }
                    }

                    return Err(e.context(ReportedChatError));
                }

                let delay = calculate_retry_delay(main_attempts);
                debug!(delay_ms = delay, "retrying stream after delay");
                sleep(Duration::from_millis(delay)).await;
            }
        }
    }
}

// 单次流式聊天尝试
async fn attempt_stream_chat(
    client: &Client,
    model_name: &str,
    chat_request: &ChatRequest,
    chat_options: &ChatOptions,
    conversation_id: i64,
    conversation_db: &ConversationDatabase,
    window: &tauri::Window,
    app_handle: &tauri::AppHandle,
    need_generate_title: bool,
    user_prompt: String,
    config_feature_map: HashMap<String, HashMap<String, FeatureConfig>>,
    generation_group_id_override: Option<String>,
    parent_group_id_override: Option<String>,
    llm_model_id: i64,
    llm_model_name: String,
    mcp_override_config: Option<McpOverrideConfig>,
    tool_name_mapping: ToolNameMapping,
    cancel_token: Option<CancellationToken>,
    attempt_index: u32,
    retry_session_id: &str,
) -> Result<(), anyhow::Error> {
    if let Some(token) = cancel_token.as_ref() {
        if token.is_cancelled() {
            info!(conversation_id, "stream chat cancelled before start");
            return Ok(());
        }
    }
    // 尝试建立流式连接
    info!(model_name, "establishing stream connection");

    let generation_group_id =
        generation_group_id_override.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

    debug!("stream chat_request messages");
    for (i, msg) in chat_request.messages.iter().enumerate() {
        let preview =
            msg.content.first_text().map(|text| text.chars().take(60).collect::<String>());
        let tool_calls_count = msg.content.tool_calls().len();
        debug!(
            message_index = i,
            role = ?msg.role,
            generation_group_id = %generation_group_id,
            parent_group_id = ?parent_group_id_override,
            tool_calls_count,
            preview = preview.as_deref().unwrap_or(""),
            "stream message"
        );
        match &msg.role {
            genai::chat::ChatRole::Assistant => {
                if let Some(text) = msg.content.first_text() {
                    debug!(preview = %text.chars().take(100).collect::<String>(), "assistant content");
                } else if msg.content.contains_tool_call() {
                    let tool_calls = msg.content.tool_calls();
                    debug!(tool_calls_count = tool_calls.len(), "assistant tool calls");
                    for tc in tool_calls {
                        info!(
                            call_id = %tc.call_id,
                            fn_name = %tc.fn_name,
                            fn_arguments = %tc.fn_arguments,
                            "chat request assistant tool call"
                        );
                    }
                } else {
                    debug!("assistant content other type");
                }
            }
            genai::chat::ChatRole::Tool => {
                if let Some(text) = msg.content.first_text() {
                    debug!(
                        "    Tool response content: {}",
                        text.chars().take(100).collect::<String>()
                    );
                } else {
                    debug!("tool response other type");
                }
            }
            _ => {
                if let Some(text) = msg.content.first_text() {
                    debug!(preview = %text.chars().take(100).collect::<String>(), "other content");
                } else {
                    debug!("other content other type");
                }
            }
        }
    }

    let stream_request_start_time = chrono::Utc::now();

    ensure_model_execution_current(conversation_db, conversation_id)?;
    let native = native_enabled(chat_request);
    // Accumulate even unsolicited calls for diagnosis. Only advertised native calls can run.
    let (options, frames) = FrameTail::attach(chat_options.clone().with_stream_accumulation(true));
    let (chat_options, billing_capture) = crate::api::opencode_go::capture_billing(options);
    let mut native_chunks = 0;
    let chat_stream_response = match client
        .exec_chat_stream(model_name, chat_request.clone(), Some(&chat_options))
        .await
    {
        Ok(response) => {
            info!("stream connection established");
            response
        }
        Err(e) => {
            let context = format!("Failed to establish stream connection: {e}");
            return Err(anyhow::Error::new(e).context(context));
        }
    };

    let mut chat_stream = chat_stream_response.stream;
    let mut reasoning_content = String::new();
    let mut response_content = String::new();
    let mut reasoning_message_id: Option<i64> = None;
    let mut response_message_id: Option<i64> = None;
    // DeepSeek 服务端联网的实时事件（ChatStreamEvent::Custom），用于在正文出现前显示搜索卡片
    let mut live_web_events: Vec<serde_json::Value> = Vec::new();
    let mut captured_tool_calls: Vec<ToolCall> = Vec::new();
    // 流式工具调用追踪：在 ToolCallChunk 事件中累积，用于实时 UI 反馈
    let mut streaming_tool_calls: HashMap<String, ToolCall> = HashMap::new();

    // Diagnostics: counters for stream content
    let mut response_chunk_count: usize = 0;
    let mut response_char_count: usize = 0;
    let mut reasoning_chunk_count: usize = 0;
    let mut reasoning_char_count: usize = 0;

    let is_regeneration = parent_group_id_override.is_some();
    let mut group_merge_event_emitted = false;

    let mut current_output_type: OutputType = OutputType::None;
    let mut reasoning_start_time: Option<chrono::DateTime<chrono::Utc>> = None;
    let mut reasoning_end_time: Option<chrono::DateTime<chrono::Utc>> = None; // 记录 reasoning 结束时间
    let mut response_start_time: Option<chrono::DateTime<chrono::Utc>> = None; // 改为 None，在创建 response 时动态确定
    let mut response_first_token_time: Option<chrono::DateTime<chrono::Utc>> = None; // 首字到达时间
    let mut first_any_token_time: Option<chrono::DateTime<chrono::Utc>> = None; // 任意类型首字到达时间（用于 TPS 计算备用）

    loop {
        let stream_result = if let Some(token) = cancel_token.as_ref() {
            tokio::select! {
                _ = token.cancelled() => {
                    info!(conversation_id, "stream chat cancelled");
                    return Ok(());
                }
                result = chat_stream.next() => result,
            }
        } else {
            chat_stream.next().await
        };
        match stream_result {
            Some(Ok(stream_event)) => {
                match stream_event {
                    ChatStreamEvent::Start | ChatStreamEvent::Heartbeat => {}
                    ChatStreamEvent::Custom(part) => {
                        // DeepSeek 服务端搜索/阅读网页在正文之前进行：与流式工具调用一样先建好回复消息
                        // （不切换输出类型，思考仍写入思考消息），把进行中的调用写进 metadata，界面即时显示卡片。
                        let is_web_event = part.typ() == Some("deepseek_web_event")
                            && part.adapter_kind() == Some(genai::adapter::AdapterKind::DeepSeek);
                        if is_web_event && is_live_web_call_event(&part.data["event"]) {
                            live_web_events.push(part.data["event"].clone());
                            if response_message_id.is_none() {
                                let actual_start_time = reasoning_end_time.unwrap_or_else(|| {
                                    let now = chrono::Utc::now();
                                    response_start_time.get_or_insert(now);
                                    response_start_time.unwrap()
                                });
                                response_start_time = Some(actual_start_time);
                                let new_id = ensure_stream_message(
                                    &conversation_db,
                                    &window,
                                    conversation_id,
                                    "response",
                                    &response_content,
                                    llm_model_id,
                                    &llm_model_name,
                                    &generation_group_id,
                                    parent_group_id_override.clone(),
                                    Some(actual_start_time),
                                    response_first_token_time.clone(),
                                    None,
                                )
                                .await?;
                                response_message_id = Some(new_id);
                                spawn_plugin_event(
                                    app_handle.clone(),
                                    "chat.onResponseStarted",
                                    serde_json::json!({
                                        "conversationId": conversation_id,
                                        "messageId": new_id,
                                        "messageType": "response",
                                        "modelName": llm_model_name,
                                        "metadata": { "reason": "serverToolEvent" }
                                    }),
                                );
                                // 重新生成时首条消息要通知界面合并版本组，否则后续正文不会再建消息、也就不会再发
                                if is_regeneration && !group_merge_event_emitted {
                                    if let Some(ref parent_group_id) = parent_group_id_override {
                                        send_conversation_event_to_chat_windows(
                                            window.app_handle(),
                                            conversation_id,
                                            ConversationEvent {
                                                r#type: "group_merge".to_string(),
                                                data: serde_json::json!({
                                                    "original_group_id": parent_group_id,
                                                    "new_group_id": generation_group_id.clone(),
                                                    "is_regeneration": true,
                                                    "first_message_id": new_id,
                                                    "conversation_id": conversation_id
                                                }),
                                            },
                                        );
                                        group_merge_event_emitted = true;
                                    }
                                }
                            }
                            if let Some(id) = response_message_id {
                                if let Err(error) = publish_live_web_events(&conversation_db, app_handle, conversation_id, id, &live_web_events) {
                                    warn!(%error, conversation_id, "failed to publish DeepSeek web progress");
                                }
                            }
                        }
                    }
                    ChatStreamEvent::Chunk(chunk) => {
                        response_chunk_count += 1;
                        response_char_count += chunk.content.chars().count();

                        // 记录首字到达时间
                        if response_first_token_time.is_none() && !chunk.content.is_empty() {
                            let now = chrono::Utc::now();
                            response_first_token_time = Some(now);
                            // 同时更新任意类型首字时间（如果尚未设置）
                            if first_any_token_time.is_none() {
                                first_any_token_time = Some(now);
                            }
                        }

                        if current_output_type == OutputType::Reasoning {
                            if let (Some(msg_id), Some(start_time)) =
                                (reasoning_message_id, reasoning_start_time)
                            {
                                // 记录 reasoning 结束时间，用于后续 response 创建时使用
                                let now = chrono::Utc::now();
                                reasoning_end_time = Some(now);

                                if let Err(e) = super::conversation::handle_message_type_end(
                                    msg_id,
                                    "reasoning",
                                    &reasoning_content,
                                    start_time,
                                    &conversation_db,
                                    &window,
                                    conversation_id,
                                    &app_handle,
                                    true, // reasoning is never executable
                                    mcp_override_config.as_ref(),
                                )
                                .await
                                {
                                    warn!(error = %e, "reasoning type end failed");
                                }
                            }
                        }

                        if current_output_type != OutputType::Response {
                            current_output_type = OutputType::Response;
                        }

                        response_content.push_str(&chunk.content);
                        if response_chunk_count == 1 || response_chunk_count % 20 == 0 {
                            spawn_plugin_event(
                                app_handle.clone(),
                                "chat.onResponseChunk",
                                serde_json::json!({
                                    "conversationId": conversation_id,
                                    "messageId": response_message_id,
                                    "messageType": "response",
                                    "chunkType": "response",
                                    "chunkIndex": response_chunk_count,
                                    "content": chunk.content,
                                    "totalChars": response_char_count,
                                    "metadata": { "sampled": response_chunk_count > 1 }
                                }),
                            );
                        }

                        if response_message_id.is_none() {
                            // 如果有 reasoning 结束时间，使用它作为 response 的 start_time
                            // 这样可以确保 reasoning 的 created_time 早于 response 的 created_time
                            let actual_start_time = reasoning_end_time.unwrap_or_else(|| {
                                response_start_time.get_or_insert(stream_request_start_time);
                                response_start_time.unwrap()
                            });
                            response_start_time = Some(actual_start_time);

                            let start_time = actual_start_time;
                            let ttft_ms = response_first_token_time.as_ref().map(|ft| {
                                (ft.timestamp_millis() - start_time.timestamp_millis()).max(0)
                            });

                            let new_id = ensure_stream_message(
                                &conversation_db,
                                &window,
                                conversation_id,
                                "response",
                                &response_content,
                                llm_model_id,
                                &llm_model_name,
                                &generation_group_id,
                                parent_group_id_override.clone(),
                                Some(start_time),
                                response_first_token_time.clone(),
                                ttft_ms,
                            )
                            .await?;
                            response_message_id = Some(new_id);
                            spawn_plugin_event(
                                app_handle.clone(),
                                "chat.onResponseStarted",
                                serde_json::json!({
                                    "conversationId": conversation_id,
                                    "messageId": new_id,
                                    "messageType": "response",
                                    "modelName": llm_model_name,
                                    "metadata": {}
                                }),
                            );

                            if is_regeneration && !group_merge_event_emitted {
                                if let Some(ref parent_group_id) = parent_group_id_override {
                                    let group_merge_event = serde_json::json!({
                                        "type": "group_merge",
                                        "data": {
                                            "original_group_id": parent_group_id,
                                            "new_group_id": generation_group_id.clone(),
                                            "is_regeneration": true,
                                            "first_message_id": new_id,
                                            "conversation_id": conversation_id
                                        }
                                    });
                                    send_conversation_event_to_chat_windows(
                                        window.app_handle(),
                                        conversation_id,
                                        ConversationEvent {
                                            r#type: "group_merge".to_string(),
                                            data: group_merge_event["data"].clone(),
                                        },
                                    );
                                    group_merge_event_emitted = true;
                                }
                            }
                        }

                        if let Some(msg_id) = response_message_id {
                            let _ = persist_and_emit_update(
                                &conversation_db,
                                &window,
                                conversation_id,
                                msg_id,
                                "response",
                                &response_content,
                                false,
                            );
                        }
                    }
                    ChatStreamEvent::ReasoningChunk(reasoning_chunk) => {
                        reasoning_chunk_count += 1;
                        reasoning_char_count += reasoning_chunk.content.chars().count();

                        // 记录任意类型首字到达时间（用于 TPS 计算备用）
                        if first_any_token_time.is_none() && !reasoning_chunk.content.is_empty() {
                            first_any_token_time = Some(chrono::Utc::now());
                        }

                        if current_output_type != OutputType::Reasoning {
                            current_output_type = OutputType::Reasoning;
                        }

                        reasoning_content.push_str(&reasoning_chunk.content);
                        if reasoning_chunk_count == 1 || reasoning_chunk_count % 20 == 0 {
                            spawn_plugin_event(
                                app_handle.clone(),
                                "chat.onResponseChunk",
                                serde_json::json!({
                                    "conversationId": conversation_id,
                                    "messageId": reasoning_message_id,
                                    "messageType": "reasoning",
                                    "chunkType": "reasoning",
                                    "chunkIndex": reasoning_chunk_count,
                                    "content": reasoning_chunk.content,
                                    "totalChars": reasoning_char_count,
                                    "metadata": { "sampled": reasoning_chunk_count > 1 }
                                }),
                            );
                        }

                        if reasoning_message_id.is_none() {
                            let now = chrono::Utc::now();
                            reasoning_start_time = Some(now);

                            let new_id = ensure_stream_message(
                                &conversation_db,
                                &window,
                                conversation_id,
                                "reasoning",
                                &reasoning_content,
                                llm_model_id,
                                &llm_model_name,
                                &generation_group_id,
                                parent_group_id_override.clone(),
                                Some(now),
                                None,
                                None,
                            )
                            .await?;
                            reasoning_message_id = Some(new_id);
                            spawn_plugin_event(
                                app_handle.clone(),
                                "chat.onResponseStarted",
                                serde_json::json!({
                                    "conversationId": conversation_id,
                                    "messageId": new_id,
                                    "messageType": "reasoning",
                                    "modelName": llm_model_name,
                                    "metadata": {}
                                }),
                            );
                        }

                        if let Some(msg_id) = reasoning_message_id {
                            let _ = persist_and_emit_update(
                                &conversation_db,
                                &window,
                                conversation_id,
                                msg_id,
                                "reasoning",
                                &reasoning_content,
                                false,
                            );
                        }
                    }
                    ChatStreamEvent::ThoughtSignatureChunk(thought_chunk) => {
                        debug!(?thought_chunk, "thought signature chunk");
                    }
                    ChatStreamEvent::ToolCallChunk(tool_call_chunk) => {
                        first_any_token_time.get_or_insert_with(chrono::Utc::now);
                        native_chunks += 1;
                        if !native {
                            // Never render an executable-looking hint for a rejected call.
                            continue;
                        }
                        debug!(?tool_call_chunk, "tool call chunk");

                        // 累积流式工具调用数据
                        let tc = &tool_call_chunk.tool_call;
                        let (_stream_server_name, _stream_tool_name) =
                            resolve_tool_name(&tc.fn_name, &tool_name_mapping);
                        debug!(
                            llm_call_id = %tc.call_id,
                            fn_name = %tc.fn_name,
                            fn_arguments = %tc.fn_arguments,
                            "received native tool call chunk"
                        );
                        match streaming_tool_calls.entry(tc.call_id.clone()) {
                            std::collections::hash_map::Entry::Occupied(mut entry) => {
                                merge_streaming_tool_call(entry.get_mut(), tc);
                            }
                            std::collections::hash_map::Entry::Vacant(entry) => {
                                entry.insert(tc.clone());
                            }
                        }

                        // 确保 response 消息已创建（用于承载流式工具调用指示器）
                        if response_message_id.is_none() {
                            // Use chrono::Utc::now() as fallback instead of stream_request_start_time
                            // to ensure the response message is ordered AFTER the reasoning message.
                            let actual_start_time = reasoning_end_time.unwrap_or_else(|| {
                                let now = chrono::Utc::now();
                                response_start_time.get_or_insert(now);
                                response_start_time.unwrap()
                            });
                            response_start_time = Some(actual_start_time);

                            let new_id = ensure_stream_message(
                                &conversation_db,
                                &window,
                                conversation_id,
                                "response",
                                &response_content,
                                llm_model_id,
                                &llm_model_name,
                                &generation_group_id,
                                parent_group_id_override.clone(),
                                Some(actual_start_time),
                                response_first_token_time.clone(),
                                None,
                            )
                            .await?;
                            response_message_id = Some(new_id);
                            spawn_plugin_event(
                                app_handle.clone(),
                                "chat.onResponseStarted",
                                serde_json::json!({
                                    "conversationId": conversation_id,
                                    "messageId": new_id,
                                    "messageType": "response",
                                    "modelName": llm_model_name,
                                    "metadata": { "reason": "toolCallChunk" }
                                }),
                            );
                        }

                        // 构建包含流式工具调用标记的显示内容
                        if let Some(msg_id) = response_message_id {
                            let display_content = build_streaming_tool_call_display(
                                &response_content,
                                &streaming_tool_calls,
                                &tool_name_mapping,
                            );
                            debug!(
                                message_id = msg_id,
                                streaming_call_count = streaming_tool_calls.len(),
                                display_len = display_content.len(),
                                "emitting streaming tool call message update"
                            );
                            let update_event = ConversationEvent {
                                r#type: "message_update".to_string(),
                                data: serde_json::to_value(MessageUpdateEvent {
                                    message_id: msg_id,
                                    message_type: "response".to_string(),
                                    content: display_content,
                                    is_done: false,
                                    token_count: None,
                                    input_token_count: None,
                                    output_token_count: None,
                                    ttft_ms: None,
                                    tps: None,
                                })
                                .unwrap(),
                            };
                            send_conversation_event_to_chat_windows(
                                window.app_handle(),
                                conversation_id,
                                update_event,
                            );
                        }
                    }
                    ChatStreamEvent::End(mut end_event) => {
                        let filtered = chat_options.deepseek_web == Some(true)
                            && matches!(end_event.captured_stop_reason, Some(genai::chat::StopReason::ContentFilter(_)));
                        let web = end_event.captured_content.as_ref().and_then(deepseek_web_data).cloned();
                        if filtered { response_content = FILTERED_WEB_REPLY.into(); }
                        let captured_response_id = end_event.captured_response_id.clone();

                        let received_end = chrono::Utc::now();
                        let billing = billing_capture.lock().expect("billing capture lock").clone();
                        let normalized = end_event.captured_usage.take().map(|usage| crate::api::opencode_go::normalize_usage(usage, &billing));
                        let usage = normalized.as_ref();
                        let mut captured_binaries: Vec<Binary> = Vec::new();

                        if let Some(captured_content) = end_event.captured_content.take() {
                            let (tool_calls, binaries) = split_captured_content(captured_content);
                            captured_tool_calls = tool_calls;
                            captured_binaries = binaries;

                            debug!(count = captured_tool_calls.len(), "captured tool calls");
                            if !captured_binaries.is_empty() {
                                debug!(binary_count = captured_binaries.len(), "captured binaries");
                            }
                        }

                        let mut check = ReplyCheck::inspect(
                            &mut response_content, &mut captured_tool_calls, &tool_name_mapping,
                            ReplyMode::new(native, CORRECTING_TOOL_FORMAT.try_with(|_| ()).is_ok()), native_chunks,
                        );
                        let empty = web.is_none() && should_announce_empty_model_reply(
                            &response_content, captured_tool_calls.len(), captured_binaries.len(),
                        );
                        if check.needs_diagnostics(empty) {
                            let raw = frames.lock().expect("response frames").diagnostic();
                            check.diagnose(end_event.captured_stop_reason.as_ref(), usage, raw);
                        }
                        if response_message_id.is_none()
                            && (check.failure.is_some() || !captured_tool_calls.is_empty()
                                || !captured_binaries.is_empty() || web.is_some() || filtered)
                        {
                            let actual_start_time = reasoning_end_time.unwrap_or_else(|| {
                                let now = chrono::Utc::now();
                                response_start_time.get_or_insert(now);
                                response_start_time.unwrap()
                            });
                            response_start_time = Some(actual_start_time);
                            if current_output_type == OutputType::None {
                                current_output_type = OutputType::Response;
                            }

                            let ttft_ms = response_first_token_time.as_ref().map(|ft| {
                                (ft.timestamp_millis() - actual_start_time.timestamp_millis())
                                    .max(0)
                            });

                            let new_id = ensure_stream_message(
                                &conversation_db,
                                &window,
                                conversation_id,
                                "response",
                                &response_content,
                                llm_model_id,
                                &llm_model_name,
                                &generation_group_id,
                                parent_group_id_override.clone(),
                                Some(actual_start_time),
                                response_first_token_time.clone(),
                                ttft_ms,
                            )
                            .await?;
                            response_message_id = Some(new_id);
                            spawn_plugin_event(
                                app_handle.clone(),
                                "chat.onResponseStarted",
                                serde_json::json!({
                                    "conversationId": conversation_id,
                                    "messageId": new_id,
                                    "messageType": "response",
                                    "modelName": llm_model_name,
                                    "metadata": { "reason": "streamEnd" }
                                }),
                            );

                            if is_regeneration && !group_merge_event_emitted {
                                if let Some(ref parent_group_id) = parent_group_id_override {
                                    let group_merge_event = serde_json::json!({
                                        "type": "group_merge",
                                        "data": {
                                            "original_group_id": parent_group_id,
                                            "new_group_id": generation_group_id.clone(),
                                            "is_regeneration": true,
                                            "first_message_id": new_id,
                                            "conversation_id": conversation_id
                                        }
                                    });
                                    send_conversation_event_to_chat_windows(
                                        window.app_handle(),
                                        conversation_id,
                                        ConversationEvent {
                                            r#type: "group_merge".to_string(),
                                            data: group_merge_event["data"].clone(),
                                        },
                                    );
                                }
                            }
                        }

                        if let Some(id) = response_message_id.filter(|_| check.failure.is_some()) {
                            conversation_db.message_repo()?.update_content(id, &response_content)?;
                        }
                        // A fast client tool may start its continuation immediately. Commit the signed
                        // block before dispatch so that it belongs to this exact assistant message.
                        if let Some(id) = response_message_id.filter(|_| web.is_some() || filtered) {
                            let repo = conversation_db.message_repo()?;
                            let existing = repo.read(id)?.context("missing response for DeepSeek web tools")?;
                            let mut final_reasoning = reasoning_content.as_str();
                            if let Some(steps) = web.as_ref().and_then(|w| w["server_tool_calls"].as_array()) {
                                for step in steps {
                                    if let Some(prefix) = step["reasoning_content"].as_str() {
                                        final_reasoning = final_reasoning.strip_prefix(prefix).unwrap_or(final_reasoning);
                                    }
                                }
                            }
                            let metadata = web_metadata(existing.metadata_json, web.as_ref(), filtered, Some(final_reasoning));
                            repo.update_metadata(id, metadata.as_deref())?;
                            if filtered { persist_and_emit_update(conversation_db, window, conversation_id, id, "response", &response_content, true)?; }
                        }
                        let captured_binary_count = captured_binaries.len();
                        if let Some(msg_id) = response_message_id {
                            match persist_response_image_attachments(
                                &conversation_db,
                                msg_id,
                                captured_binaries,
                            ) {
                                Ok(persisted_count) => {
                                    if persisted_count > 0 {
                                        current_output_type = OutputType::Response;
                                        info!(
                                            message_id = msg_id,
                                            persisted_attachment_count = persisted_count,
                                            "persisted image attachments for stream response"
                                        );
                                        let _ = emit_message_add_event(
                                            &window,
                                            conversation_id,
                                            msg_id,
                                            "response",
                                        );
                                    }
                                }
                                Err(e) => {
                                    warn!(message_id = msg_id, error = %e, "failed to persist stream response image attachments");
                                }
                            }
                        } else if captured_binary_count > 0 {
                            warn!(
                                binary_count = captured_binary_count,
                                "stream response ended with binaries but no response message could be created"
                            );
                        }

                        // Info summary for easier debugging / visibility
                        info!(
                            response_chunks = response_chunk_count,
                            response_chars = response_char_count,
                            reasoning_chunks = reasoning_chunk_count,
                            reasoning_chars = reasoning_char_count,
                            response_len = response_content.chars().count(),
                            reasoning_len = reasoning_content.chars().count(),
                            has_response_message = response_message_id.is_some(),
                            captured_binaries = captured_binary_count,
                            captured_tool_calls = captured_tool_calls.len(),
                            "stream summary"
                        );

                        // If native tool calls were captured, persist UI hints and DB records,
                        // then spawn auto-run execution in background (non-blocking).
                        if !captured_tool_calls.is_empty() {
                            // Ensure we have a response message to attach UI hints
                            if response_message_id.is_none() {
                                // Create a minimal response message to host MCP UI hints
                                let now = chrono::Utc::now();
                                response_start_time.get_or_insert(now);
                                match ensure_stream_message(
                                    &conversation_db,
                                    &window,
                                    conversation_id,
                                    "response",
                                    "",
                                    llm_model_id,
                                    &llm_model_name,
                                    &generation_group_id,
                                    parent_group_id_override.clone(),
                                    response_start_time,
                                    response_first_token_time.clone(),
                                    None,
                                )
                                .await
                                {
                                    Ok(new_id) => {
                                        response_message_id = Some(new_id);
                                        spawn_plugin_event(
                                            app_handle.clone(),
                                            "chat.onResponseStarted",
                                            serde_json::json!({
                                                "conversationId": conversation_id,
                                                "messageId": new_id,
                                                "messageType": "response",
                                                "modelName": llm_model_name,
                                                "metadata": { "reason": "capturedToolCalls" }
                                            }),
                                        );
                                    }
                                    Err(e) => {
                                        return Err(e);
                                    }
                                }
                            }
                            if let Some(msg_id) = response_message_id {
                                // Setup only: create DB records + UI hints + determine auto-run IDs (fast)
                                if let Ok((_all_ids, exec_ids, setup_error_result_count)) =
                                    setup_captured_tool_calls(
                                    &app_handle,
                                    &conversation_db,
                                    &window,
                                    conversation_id,
                                    msg_id,
                                    &captured_tool_calls,
                                    &mut response_content,
                                    mcp_override_config.as_ref(),
                                    &tool_name_mapping,
                                )
                                .await
                                {
                                    let _ = persist_and_emit_update(
                                        &conversation_db,
                                        &window,
                                        conversation_id,
                                        msg_id,
                                        "response",
                                        &response_content,
                                        false,
                                    );

                                    // Spawn tool execution in background (non-blocking)
                                    // Use a dedicated thread + block_on to avoid Send
                                    // requirement (execute_mcp_tool_call uses non-Send types).
                                    if !exec_ids.is_empty() {
                                        debug!(
                                            exec_ids = ?exec_ids,
                                            "spawning background tool execution after stream end"
                                        );
                                        let app_bg = app_handle.clone();
                                        let window_bg = window.clone();
                                        let spawn_ids = exec_ids.clone();
                                        if let Err(error) = crate::utils::async_thread::spawn_async_thread(
                                            "aipp-tool-exec",
                                            move || async move {
                                                execute_and_continue_tool_calls(
                                                    app_bg,
                                                    window_bg,
                                                    conversation_id,
                                                    exec_ids,
                                                )
                                                .await;
                                            },
                                        ) {
                                            error!(
                                                conversation_id,
                                                exec_ids = ?spawn_ids,
                                                error = %error,
                                                "failed to spawn background tool execution thread"
                                            );
                                        }
                                    } else if setup_error_result_count > 0 && _all_ids.is_empty() {
                                        debug!(
                                            setup_error_result_count,
                                            "triggering continuation after native tool setup errors"
                                        );
                                        if let Err(e) =
                                            trigger_continuation_for_setup_error_results(
                                                &app_handle,
                                                &conversation_db,
                                                &window,
                                                conversation_id,
                                                None,
                                            )
                                            .await
                                        {
                                            warn!(error = %e, "failed to continue after native tool setup errors");
                                        }
                                    } else {
                                        debug!("no exec_ids, skipping batch continuation");
                                    }
                                }
                            }
                        }


                        // 正常 stop/DONE 且零正文：展示明确说明；保留原问题；不伪造回答、不自动切模型。
                        if empty {
                            let notice = empty_model_reply_notice(&reasoning_content);
                            response_content = notice.to_string();
                            if response_message_id.is_none() {
                                let now = chrono::Utc::now();
                                response_start_time.get_or_insert(now);
                                match ensure_stream_message(
                                    &conversation_db,
                                    &window,
                                    conversation_id,
                                    "response",
                                    notice,
                                    llm_model_id,
                                    &llm_model_name,
                                    &generation_group_id,
                                    parent_group_id_override.clone(),
                                    response_start_time,
                                    response_first_token_time.clone(),
                                    None,
                                )
                                .await
                                {
                                    Ok(new_id) => {
                                        response_message_id = Some(new_id);
                                    }
                                    Err(e) => {
                                        return Err(e);
                                    }
                                }
                            }
                            if let Some(msg_id) = response_message_id {
                                // Persist provenance before publishing the local notice as complete.
                                let repo = conversation_db.message_repo()
                                    .context(StreamMessageWrite(conversation_id))?;
                                let existing = repo.read(msg_id)
                                    .context(StreamMessageWrite(conversation_id))?
                                    .context("empty reply notice message missing")?;
                                let mut empty_body = String::new();
                                let metadata = prepare_empty_model_reply(
                                    &mut empty_body, &reasoning_content, 0, 0, existing.metadata_json,
                                );
                                repo.update_metadata(msg_id, metadata.as_deref())
                                    .context(StreamMessageWrite(conversation_id))?;
                                // 立刻落库并标记完成，覆盖仅有 reasoning / None 等收尾分支漏掉 response 的情况。
                                persist_and_emit_update(
                                    &conversation_db,
                                    &window,
                                    conversation_id,
                                    msg_id,
                                    "response",
                                    &response_content,
                                    true,
                                )?;
                                if let Ok(repo) = conversation_db.message_repo() {
                                    let _ = repo.update_finish_time(msg_id);
                                }
                            }
                            info!(
                                conversation_id,
                                "normal completion with empty model content; notice message prepared"
                            );
                        }

                        if let Some(id) = response_message_id.or(reasoning_message_id) {
                            let first = first_any_token_time;
                            let ttft_ms = first.map(|t| (t - stream_request_start_time).num_milliseconds().max(0));
                            let generation_ms = first.map(|t| (received_end - t).num_milliseconds()).filter(|ms| *ms > 0);
                            let input = usage.and_then(|u| u.prompt_tokens);
                            let output = usage.and_then(|u| u.completion_tokens);
                            let total = usage.and_then(|u| u.total_tokens).or_else(|| input.zip(output).map(|(i, o)| i + o));
                            let tps = output.zip(generation_ms).map(|(n, ms)| f64::from(n) * 1000.0 / ms as f64);
                            let metadata = merge_chat_response_metadata(None, usage, captured_response_id.as_deref(), Some(&billing));
                            let mut patch = metadata_object_from_raw(metadata.as_deref());
                            patch.extend(check.metadata);
                            if let Some(ms) = generation_ms {
                                patch.insert("generation_duration_ms".into(), ms.into());
                            }
                            conversation_db.message_repo().context(StreamMessageWrite(conversation_id))?
                                .update_stream_metrics(id, stream_request_start_time, first, ttft_ms, input, output, total,
                                    &serde_json::Value::Object(patch).to_string())
                                .context(StreamMessageWrite(conversation_id))?;
                            send_conversation_event_to_chat_windows(app_handle, conversation_id, ConversationEvent {
                                r#type: "message_metadata_update".into(), data: serde_json::json!({"message_id": id}),
                            });
                            if captured_tool_calls.is_empty() {
                                let response = response_message_id.is_some();
                                send_conversation_event_to_chat_windows(app_handle, conversation_id, ConversationEvent {
                                    r#type: "message_update".into(),
                                    data: serde_json::to_value(MessageUpdateEvent {
                                        message_id: id, message_type: if response { "response" } else { "reasoning" }.into(),
                                        content: if response { response_content.clone() } else { reasoning_content.clone() },
                                        is_done: true, token_count: total, input_token_count: input, output_token_count: output,
                                        ttft_ms, tps,
                                    })?,
                                });
                            }
                        }
                        let ends = pending_stream_ends(
                            current_output_type,
                            reasoning_message_id.zip(reasoning_start_time),
                            response_message_id.zip(response_start_time),
                        );
                        if ends.is_empty() {
                            super::conversation::finish_stream_messages(
                                &conversation_db,
                                reasoning_message_id,
                                response_message_id,
                                &reasoning_content,
                                &response_content,
                                &window,
                                conversation_id,
                            )?;
                            if current_output_type == OutputType::None && response_chunk_count == 0 && reasoning_chunk_count == 0 {
                                info!("stream ended with no content chunks");
                            }
                        }
                        for (kind, id, start) in ends {
                            let is_response = kind == "response";
                            let content = if is_response { &response_content } else { &reasoning_content };
                            if let Err(e) = super::conversation::handle_message_type_end(
                                id,
                                kind,
                                content,
                                start,
                                &conversation_db,
                                &window,
                                conversation_id,
                                &app_handle,
                                is_response && !captured_tool_calls.is_empty(),
                                mcp_override_config.as_ref(),
                            ).await {
                                warn!(error = %e, message_id = id, kind, "stream message finalization failed");
                            }
                        }

                        if let (Some(reason), Some(message)) = (check.failure.as_ref(), response_message_id) {
                            if can_correct_tool_format(chat_request, &tool_name_mapping) {
                                match continue_after_tool_format_error(app_handle, conversation_db, window, conversation_id, message, reason).await {
                                    Ok(()) => return Ok(()),
                                    Err(error) => warn!(%error, conversation_id, "tool format correction could not continue"),
                                }
                            }
                        }
                        if need_generate_title && !response_content.is_empty() {
                            spawn_title_generation(
                                app_handle.clone(),
                                conversation_id,
                                user_prompt.clone(),
                                response_content.clone(),
                                config_feature_map.clone(),
                                window.clone(),
                                "stream success",
                            );
                        }

                        if super::events::output_goal_current(app_handle, conversation_id, response_message_id) {
                            super::agent_completion::notify_completion(app_handle, conversation_id, response_message_id, &response_content, &config_feature_map, None);
                        }
                        #[cfg(mobile)]
                        crate::api::mobile_recovery::clear_mobile_interruption(app_handle, conversation_id).await;

                        // 清理消息焦点（保留 MCP 执行焦点）
                        let app_handle = window.app_handle();
                        if let Some(activity_manager) =
                            app_handle.try_state::<ConversationActivityManager>()
                        {
                            activity_manager
                                .clear_message_focus_keep_mcp(&app_handle, conversation_id)
                                .await;
                        }

                        // 无论是否产生内容，都向前端发送一个流式完成事件，确保 UI 能正确退出接收状态。
                        // 注意：这里必须在清理消息焦点之后发送，
                        // 这样前端在处理 stream_complete 并主动同步 shine/runtime 状态时，
                        // 能读到最终状态，而不是前一拍的 user_pending / assistant_streaming。
                        let stream_complete_event = ConversationEvent {
                            r#type: "stream_complete".to_string(),
                            data: serde_json::json!({
                                "conversation_id": conversation_id,
                                "response_message_id": response_message_id,
                                "reasoning_message_id": reasoning_message_id,
                                "has_response": response_message_id.is_some(),
                                "has_reasoning": reasoning_message_id.is_some(),
                                "response_length": response_content.len(),
                                "reasoning_length": reasoning_content.len(),
                            }),
                        };
                        send_conversation_event_to_chat_windows(
                            &app_handle,
                            conversation_id,
                            stream_complete_event,
                        );
                        emit_conversation_list_activity(
                            &app_handle,
                            ConversationListActivityEvent {
                                conversation_id,
                                kind: "stream_complete".to_string(),
                                is_running: None,
                            },
                        );

                        if try_dispatch_queued_message_after_completion(
                            &app_handle,
                            &window,
                            conversation_id,
                        )
                        .await
                        {
                            info!(
                                conversation_id,
                                "queued conversation message dispatched after stream completion"
                            );
                        }

                        // 仅在发生过重试时标记最终成功尝试，便于 UI 与中断的部分输出分组
                        if attempt_index > 1 {
                            let completed_ids: Vec<i64> = [reasoning_message_id, response_message_id]
                                .into_iter()
                                .flatten()
                                .collect();
                            apply_stream_retry_metadata(
                                conversation_db,
                                window,
                                conversation_id,
                                &completed_ids,
                                retry_session_id,
                                attempt_index,
                                "completed",
                                None,
                            );
                        }

                        return Ok(());
                    }
                }
            }
            Some(Err(e)) => {
                // genai's Display omits the transport source (for example a revoked
                // TLS certificate). Preserve it in the persisted/UI error details.
                let err = if let genai::Error::WebStream { error, .. } = &e {
                    anyhow::anyhow!(
                        "Stream processing failed: {}; transport: {:?}", e, error
                    )
                } else {
                    anyhow::anyhow!("Stream processing failed: {}", e)
                };
                let partial_ids: Vec<i64> = [reasoning_message_id, response_message_id]
                    .into_iter()
                    .flatten()
                    .collect();
                apply_stream_retry_metadata(
                    conversation_db,
                    window,
                    conversation_id,
                    &partial_ids,
                    retry_session_id,
                    attempt_index,
                    "interrupted",
                    Some(&err.to_string()),
                );
                return Err(err);
            }
            None => {
                error!(
                    conversation_id,
                    current_output_type = ?current_output_type,
                    response_chunks = response_chunk_count,
                    response_chars = response_char_count,
                    reasoning_chunks = reasoning_chunk_count,
                    reasoning_chars = reasoning_char_count,
                    captured_tool_calls = captured_tool_calls.len(),
                    has_response_message = response_message_id.is_some(),
                    has_reasoning_message = reasoning_message_id.is_some(),
                    "stream closed unexpectedly without End event"
                );
                let err = anyhow::anyhow!(
                    "Stream ended unexpectedly without End event (response_chunks={}, reasoning_chunks={}, captured_tool_calls={})",
                    response_chunk_count,
                    reasoning_chunk_count,
                    captured_tool_calls.len()
                );
                let partial_ids: Vec<i64> = [reasoning_message_id, response_message_id]
                    .into_iter()
                    .flatten()
                    .collect();
                apply_stream_retry_metadata(
                    conversation_db,
                    window,
                    conversation_id,
                    &partial_ids,
                    retry_session_id,
                    attempt_index,
                    "interrupted",
                    Some(&err.to_string()),
                );
                return Err(err);
            }
        }
    }
}

// 辅助函数：创建错误消息
async fn create_error_message(
    conversation_db: &ConversationDatabase,
    conversation_id: i64,
    llm_model_id: i64,
    llm_model_name: String,
    error_msg: &str,
    generation_group_id_override: Option<String>,
    parent_group_id_override: Option<String>,
    window: &tauri::Window,
) -> Result<(), AppError> {
    let now = chrono::Utc::now();
    let generation_group_id =
        generation_group_id_override.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

    let error_message = conversation_db.message_repo().and_then(|repo| repo.create(&Message {
        id: 0,
        parent_id: None,
        conversation_id,
        message_type: "error".to_string(),
        content: error_msg.to_string(),
        llm_model_id: Some(llm_model_id),
        llm_model_name: Some(llm_model_name),
        created_time: now,
        start_time: Some(now),
        finish_time: Some(now),
        token_count: 0,
        input_token_count: 0,
        output_token_count: 0,
        generation_group_id: Some(generation_group_id),
        parent_group_id: parent_group_id_override,
        tool_calls_json: None,
        metadata_json: None,
        first_token_time: None,
        ttft_ms: None,
    }).map_err(AppError::from))?;
    let error_event = ConversationEvent {
        r#type: "message_add".to_string(),
        data: serde_json::to_value(MessageAddEvent {
            message_id: error_message.id,
            message_type: "error".to_string(),
        })
        .unwrap(),
    };
    send_conversation_event_to_chat_windows(
        window.app_handle(),
        conversation_id,
        error_event,
    );

    let update_event = ConversationEvent {
        r#type: "message_update".to_string(),
        data: serde_json::to_value(MessageUpdateEvent {
            message_id: error_message.id,
            message_type: "error".to_string(),
            content: error_msg.to_string(),
            is_done: true,
            token_count: None,
            input_token_count: None,
            output_token_count: None,
            ttft_ms: None,
            tps: None,
        })
        .unwrap(),
    };
    send_conversation_event_to_chat_windows(
        window.app_handle(),
        conversation_id,
        update_event,
    );
    Ok(())
}

pub async fn handle_non_stream_chat(
    client: &Client,
    model_name: &str,
    chat_request: &ChatRequest,
    chat_options: &ChatOptions,
    conversation_id: i64,
    conversation_db: &ConversationDatabase,
    window: &tauri::Window,
    app_handle: &tauri::AppHandle,
    need_generate_title: bool,
    user_prompt: String,
    config_feature_map: HashMap<String, HashMap<String, FeatureConfig>>,
    generation_group_id_override: Option<String>,
    parent_group_id_override: Option<String>,
    llm_model_id: i64,
    llm_model_name: String,
    mcp_override_config: Option<McpOverrideConfig>,
    tool_name_mapping: ToolNameMapping,
) -> Result<(), anyhow::Error> {
    let generation_group_id =
        generation_group_id_override.clone().unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

    // 记录请求开始时间，用于估算非流式响应的 TTFT
    let request_start_time = chrono::Utc::now();
    let cancel_token = if let Some(token_manager) = app_handle.try_state::<MessageTokenManager>() {
        token_manager.get_cancel_token(conversation_id).await
    } else {
        None
    };
    if let Some(token) = cancel_token.as_ref() {
        if token.is_cancelled() {
            info!(conversation_id, "non-stream chat cancelled before start");
            return Ok(());
        }
    }

    // 从配置中获取最大重试次数
    let max_retry_attempts = get_retry_attempts_from_config(&config_feature_map);

    // 非流式：强制捕获工具调用，便于将工具以 UI 注释形式插入
    let non_stream_options = chat_options.clone()
        .with_stream_accumulation(true)
        .with_include_reasoning(true)
        .with_capture_raw_body(true);

    debug!("non_stream chat_request messages");
    for (i, msg) in chat_request.messages.iter().enumerate() {
        let preview =
            msg.content.first_text().map(|text| text.chars().take(60).collect::<String>());
        let tool_calls_count = msg.content.tool_calls().len();
        debug!(
            message_index = i,
            role = ?msg.role,
            generation_group_id = %generation_group_id,
            parent_group_id = ?parent_group_id_override,
            tool_calls_count,
            preview = preview.as_deref().unwrap_or(""),
            "non stream message"
        );
        match &msg.role {
            genai::chat::ChatRole::Assistant => {
                if let Some(text) = msg.content.first_text() {
                    debug!(preview = %text.chars().take(100).collect::<String>(), "assistant content non stream");
                } else if msg.content.contains_tool_call() {
                    let tool_calls = msg.content.tool_calls();
                    debug!(tool_calls_count = tool_calls.len(), "assistant tool calls non stream");
                    for tc in tool_calls {
                        info!(
                            call_id = %tc.call_id,
                            fn_name = %tc.fn_name,
                            fn_arguments = %tc.fn_arguments,
                            "chat request assistant tool call non stream"
                        );
                    }
                } else {
                    debug!("assistant content other type non stream");
                }
            }
            genai::chat::ChatRole::Tool => {
                if let Some(text) = msg.content.first_text() {
                    debug!(
                        "    Tool response content: {}",
                        text.chars().take(100).collect::<String>()
                    );
                } else {
                    debug!("tool response other type non stream");
                }
            }
            _ => {
                if let Some(text) = msg.content.first_text() {
                    debug!(preview = %text.chars().take(100).collect::<String>(), "other content non stream");
                } else {
                    debug!("other content other type non stream");
                }
            }
        }
    }

    let chat_result = {
        let mut attempts = 0;
        loop {
            attempts += 1;

            info!(attempts, max_retry_attempts, "non stream chat attempt");

            ensure_model_execution_current(conversation_db, conversation_id)?;
            let exec_result = if let Some(token) = cancel_token.as_ref() {
                tokio::select! {
                    _ = token.cancelled() => {
                        info!(conversation_id, "non-stream chat cancelled");
                        return Ok(());
                    }
                    res = client.exec_chat(model_name, chat_request.clone(), Some(&non_stream_options)) => res,
                }
            } else {
                client.exec_chat(model_name, chat_request.clone(), Some(&non_stream_options)).await
            };

            match exec_result {
                Ok(response) => {
                    info!(attempts, "non stream chat succeeded attempt");
                    break Ok(response);
                }
                Err(e) => {
                    let http_details = extract_http_error_details(&e);
                    if attempts >= max_retry_attempts || http_details.status_code == Some(400) || is_non_retryable_auth_error(&e) {
                        let raw_error = e.to_string();
                        let final_error =
                            http_details.response_body.clone().unwrap_or_else(|| raw_error.clone());

                        error!(attempts, error = %e, final_error, "final non stream chat error");

                        // 发送错误通知到合适的窗口
                        send_error_to_appropriate_window(
                            &window,
                            &final_error,
                            Some(conversation_id),
                        );

                        // 清除活动焦点（闪亮边框）
                        if let Some(activity_manager) =
                            app_handle.try_state::<ConversationActivityManager>()
                        {
                            activity_manager.clear_focus(app_handle, conversation_id).await;
                        }

                        break Err(anyhow::Error::new(e));
                    }

                    let delay = calculate_retry_delay(attempts);
                    debug!(delay_ms = delay, "retrying non-stream after delay");
                    sleep(Duration::from_millis(delay)).await;
                }
            }
        }
    };

    match chat_result {
        Ok(chat_response) => {
            // 在创建新的 response 消息前，如果上一条是错误消息，则清理
            let _ = cleanup_last_error_message(conversation_db, conversation_id).await;

            let mut content = chat_response.texts().join("");
            let response_binaries = chat_response.content.clone().into_binaries();

            // Extract token usage data
            let billing = chat_response.captured_raw_body.as_ref().map(crate::api::opencode_go::raw_billing).unwrap_or_default();
            let normalized = crate::api::opencode_go::normalize_usage(chat_response.usage.clone(), &billing);
            let usage = &normalized;
            let input_tokens = usage.prompt_tokens.unwrap_or(0);
            let output_tokens = usage.completion_tokens.unwrap_or(0);
            let total_tokens = usage.total_tokens.unwrap_or(input_tokens + output_tokens);
            let filtered = chat_options.deepseek_web == Some(true) && matches!(chat_response.stop_reason,
                Some(genai::chat::StopReason::ContentFilter(_)));
            if filtered { content = FILTERED_WEB_REPLY.into(); }
            let mut tool_calls: Vec<_> = chat_response.tool_calls().into_iter().cloned().collect();
            let mut check = ReplyCheck::inspect(
                &mut content, &mut tool_calls, &tool_name_mapping,
                ReplyMode::new(native_enabled(chat_request), CORRECTING_TOOL_FORMAT.try_with(|_| ()).is_ok()), 0,
            );
            let empty = deepseek_web_data(&chat_response.content).is_none()
                && should_announce_empty_model_reply(&content, tool_calls.len(), response_binaries.len());
            if check.needs_diagnostics(empty) {
                let raw = chat_response.captured_raw_body.as_ref().map(redact_response).unwrap_or_default();
                check.diagnose(chat_response.stop_reason.as_ref(), Some(usage), raw);
            }
            let format_error = check.failure.take();
            let response_metadata = prepare_empty_model_reply(
                &mut content,
                chat_response.reasoning_content.as_deref().unwrap_or(""),
                tool_calls.len() + usize::from(deepseek_web_data(&chat_response.content).is_some()),
                response_binaries.len(),
                merge_chat_response_metadata(
                    check.into_metadata().as_deref(),
                    Some(usage),
                    chat_response.response_id.as_deref(),
                    Some(&billing),
                ),
            );

            let response_metadata = web_metadata(response_metadata, deepseek_web_data(&chat_response.content), filtered, chat_response.reasoning_content.as_deref());

            // 现在才创建响应消息（在有实际内容后）
            let now = chrono::Utc::now();

            // 对于非流式响应，估算 TTFT 和 TPS
            // TTFT = 总响应时间 (无法区分首字时间)
            // TPS = output_tokens / 总响应时间
            let estimated_duration_ms =
                now.timestamp_millis() - request_start_time.timestamp_millis();
            let ttft_ms =
                if estimated_duration_ms > 0 { Some(estimated_duration_ms) } else { None };
            let tps = if output_tokens > 0 && estimated_duration_ms > 0 {
                Some((output_tokens as f64) * 1000.0 / estimated_duration_ms as f64)
            } else {
                None
            };

            let response_message = conversation_db
                .message_repo()
                .context("创建非流式回复仓库失败")?
                .create(&Message {
                    id: 0,
                    parent_id: None,
                    conversation_id,
                    message_type: "response".to_string(),
                    content: content.clone(),
                    llm_model_id: Some(llm_model_id),
                    llm_model_name: Some(llm_model_name.clone()),
                    // Non-stream responses don't have per-token timestamps. Use request_start_time
                    // and the time we received the full response to make duration-based TPS sane.
                    created_time: now,
                    start_time: Some(request_start_time),
                    finish_time: Some(now),
                    token_count: total_tokens,
                    input_token_count: input_tokens,
                    output_token_count: output_tokens,
                    generation_group_id: Some(generation_group_id.clone()),
                    parent_group_id: parent_group_id_override.clone(),
                    tool_calls_json: None,
                    metadata_json: response_metadata,
                    first_token_time: None, // non-stream: unknown, fallback to start_time
                    ttft_ms,
                })
                .with_context(|| format!("保存非流式回复失败（conversation_id={conversation_id}）"))?;

            info!(
                message_id = response_message.id,
                input_tokens,
                output_tokens,
                total_tokens,
                "Token usage captured for non-streaming response"
            );
            let response_message_id = response_message.id;
            spawn_plugin_event(
                app_handle.clone(),
                "chat.onResponseStarted",
                serde_json::json!({
                    "conversationId": conversation_id,
                    "messageId": response_message_id,
                    "messageType": "response",
                    "modelName": llm_model_name,
                    "metadata": { "stream": false }
                }),
            );
            spawn_plugin_event(
                app_handle.clone(),
                "chat.onResponseChunk",
                serde_json::json!({
                    "conversationId": conversation_id,
                    "messageId": response_message_id,
                    "messageType": "response",
                    "chunkType": "response",
                    "chunkIndex": 1,
                    "content": content.clone(),
                    "totalChars": content.chars().count(),
                    "metadata": { "stream": false, "sampled": false }
                }),
            );

            match persist_response_image_attachments(
                conversation_db,
                response_message_id,
                response_binaries,
            ) {
                Ok(persisted_count) => {
                    if persisted_count > 0 {
                        info!(
                            message_id = response_message_id,
                            persisted_attachment_count = persisted_count,
                            "persisted image attachments for non-stream response"
                        );
                    }
                }
                Err(e) => {
                    warn!(message_id = response_message_id, error = %e, "failed to persist non-stream response image attachments");
                }
            }

            // 现在才发送 message_add 事件（消息有内容时）
            let add_event = ConversationEvent {
                r#type: "message_add".to_string(),
                data: serde_json::to_value(MessageAddEvent {
                    message_id: response_message_id,
                    message_type: "response".to_string(),
                })
                .unwrap(),
            };
            send_conversation_event_to_chat_windows(
                window.app_handle(),
                conversation_id,
                add_event,
            );

            // 立即发送一个 is_done: false 的 message_update 事件，触发前端清理用户消息的 shine-border
            // 这与流式模式的行为保持一致
            let initial_update_event = ConversationEvent {
                r#type: "message_update".to_string(),
                data: serde_json::to_value(MessageUpdateEvent {
                    message_id: response_message_id,
                    message_type: "response".to_string(),
                    content: content.clone(),
                    is_done: false, // 关键：设置为 false 以触发前端的 shine-border 清理逻辑
                    token_count: None,
                    input_token_count: None,
                    output_token_count: None,
                    ttft_ms: None,
                    tps: None,
                })
                .unwrap(),
            };
            send_conversation_event_to_chat_windows(
                window.app_handle(),
                conversation_id,
                initial_update_event,
            );

            // 非流式：捕获原生 ToolCall 并处理（创建DB、UI注释、自动执行）
            if !tool_calls.is_empty() {
                debug!(tool_calls_count = tool_calls.len(), "non stream captured tool calls count");

                // 使用并发处理函数，返回 (所有工具ID, 需要执行的工具ID)
                if let Ok((_all_ids, exec_ids, setup_error_result_count)) =
                    handle_captured_tool_calls_concurrent(
                    app_handle,
                    conversation_db,
                    window,
                    conversation_id,
                    response_message_id,
                    &tool_calls,
                    &mut content,
                    mcp_override_config.as_ref(),
                    &tool_name_mapping,
                )
                .await
                {
                    // 批量续写：所有工具执行完成后统一触发
                    if !exec_ids.is_empty() {
                        debug!(
                            exec_ids = ?exec_ids,
                            "triggering batch continuation after non-stream concurrent tool execution"
                        );
                        let state = app_handle.state::<crate::AppState>();
                        let feature_config_state = app_handle.state::<crate::FeatureConfigState>();
                        if let Err(e) =
                            crate::mcp::execution_api::trigger_conversation_continuation_batch(
                                app_handle,
                                state,
                                feature_config_state,
                                window.clone(),
                                conversation_id,
                                exec_ids,
                            )
                            .await
                        {
                            warn!(error = %e, "batch continuation failed after non-stream concurrent tool execution");
                        }
                    } else if setup_error_result_count > 0 && _all_ids.is_empty() {
                        debug!(
                            setup_error_result_count,
                            "triggering batch continuation after non-stream native tool setup errors"
                        );
                        if let Err(e) = trigger_continuation_for_setup_error_results(
                            app_handle,
                            conversation_db,
                            window,
                            conversation_id,
                            None,
                        )
                        .await
                        {
                            warn!(error = %e, "failed to continue after non-stream native tool setup errors");
                        }
                    } else {
                        debug!("no exec_ids in non-stream, skipping batch continuation");
                    }
                }
            } else {
                // Text inside a captured call's arguments must not start another call.
                match crate::mcp::detect_and_process_mcp_calls(
                    app_handle, window, conversation_id, response_message_id,
                    &content, mcp_override_config.as_ref(),
                ).await {
                    Ok(Some(updated)) => content = updated,
                    Ok(None) => {}
                    Err(e) => warn!(error = %e, "failed to detect MCP calls in non-stream response"),
                }
            }

            content = run_before_response_persist_hook(
                app_handle,
                conversation_id,
                response_message_id,
                "response",
                content,
            )
            .await?;

            let mut message =
                conversation_db.message_repo().unwrap().read(response_message_id).unwrap().unwrap();
            message.content = content.clone();
            conversation_db.message_repo().unwrap().update(&message).unwrap();

            // finish_time already stored with ms precision at creation time for non-stream responses

            let update_event = ConversationEvent {
                r#type: "message_update".to_string(),
                data: serde_json::to_value(MessageUpdateEvent {
                    message_id: response_message_id,
                    message_type: "response".to_string(),
                    content: content.clone(),
                    is_done: true,
                    token_count: Some(total_tokens),
                    input_token_count: Some(input_tokens),
                    output_token_count: Some(output_tokens),
                    ttft_ms,
                    tps,
                })
                .unwrap(),
            };
            send_conversation_event_to_chat_windows(
                window.app_handle(),
                conversation_id,
                update_event,
            );

            if let Some(reason) = format_error.as_ref() {
                if can_correct_tool_format(chat_request, &tool_name_mapping) {
                    match continue_after_tool_format_error(app_handle, conversation_db, window, conversation_id, response_message_id, reason).await {
                        Ok(()) => return Ok(()),
                        Err(error) => warn!(%error, conversation_id, "tool format correction could not continue"),
                    }
                }
            }
            if need_generate_title && !content.is_empty() {
                spawn_title_generation(
                    app_handle.clone(),
                    conversation_id,
                    user_prompt.clone(),
                    content.clone(),
                    config_feature_map.clone(),
                    window.clone(),
                    "non-stream success",
                );
            }

            if super::events::output_goal_current(app_handle, conversation_id, Some(response_message_id)) {
                super::agent_completion::notify_completion(app_handle, conversation_id, Some(response_message_id), &content, &config_feature_map, None);
            }
            #[cfg(mobile)]
            crate::api::mobile_recovery::clear_mobile_interruption(app_handle, conversation_id).await;

            if let Some(activity_manager) = app_handle.try_state::<ConversationActivityManager>() {
                activity_manager.clear_message_focus_keep_mcp(app_handle, conversation_id).await;
            }

            if try_dispatch_queued_message_after_completion(app_handle, window, conversation_id)
                .await
            {
                info!(
                    conversation_id,
                    "queued conversation message dispatched after non-stream completion"
                );
            }

            Ok(())
        }
        Err(e) => {
            // 提取 HTTP 错误详情
            let http_details = extract_http_details_from_anyhow(&e);
            let user_friendly_error = friendly_http_error(&http_details, &e);

            let err_msg = build_rich_error_payload_with_http_details(
                format!("AI请求失败: {}", user_friendly_error),
                None,
                Some(llm_model_name.clone()),
                "non_stream",
                None,
                e.to_string(),
                Some(http_details),
            );
            let now = chrono::Utc::now();
            send_error_to_appropriate_window(&window, &user_friendly_error, Some(conversation_id));

            #[cfg(mobile)]
            {
                let notified = super::agent_completion::notify_interruption(
                    app_handle,
                    conversation_id,
                    "non_stream",
                    &user_friendly_error,
                    &config_feature_map,
                    false,
                );
                crate::api::mobile_recovery::record_mobile_interruption(
                    app_handle,
                    conversation_id,
                    "non_stream",
                    &user_friendly_error,
                    notified,
                )
                .await;
            }

            // 清除活动焦点（闪亮边框）
            if let Some(activity_manager) = app_handle.try_state::<ConversationActivityManager>() {
                activity_manager.clear_focus(app_handle, conversation_id).await;
            }

            let generation_group_id = generation_group_id_override
                .clone()
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

            let error_message = conversation_db
                .message_repo()
                .unwrap()
                .create(&Message {
                    id: 0,
                    parent_id: None,
                    conversation_id,
                    message_type: "error".to_string(),
                    content: err_msg.clone(),
                    llm_model_id: Some(llm_model_id),
                    llm_model_name: Some(llm_model_name.clone()),
                    created_time: now,
                    start_time: Some(now),
                    finish_time: Some(now),
                    token_count: 0,
                    input_token_count: 0,
                    output_token_count: 0,
                    generation_group_id: Some(generation_group_id.clone()),
                    parent_group_id: parent_group_id_override.clone(),
                    tool_calls_json: None,
                    metadata_json: None,
                    first_token_time: None,
                    ttft_ms: None,
                })
                .unwrap();

            let error_event = ConversationEvent {
                r#type: "message_add".to_string(),
                data: serde_json::to_value(MessageAddEvent {
                    message_id: error_message.id,
                    message_type: "error".to_string(),
                })
                .unwrap(),
            };
            send_conversation_event_to_chat_windows(
                window.app_handle(),
                conversation_id,
                error_event,
            );

            let update_event = ConversationEvent {
                r#type: "message_update".to_string(),
                data: serde_json::to_value(MessageUpdateEvent {
                    message_id: error_message.id,
                    message_type: "error".to_string(),
                    content: err_msg.clone(),
                    is_done: true,
                    token_count: None,
                    input_token_count: None,
                    output_token_count: None,
                    ttft_ms: None,
                    tps: None,
                })
                .unwrap(),
            };
            send_conversation_event_to_chat_windows(
                window.app_handle(),
                conversation_id,
                update_event,
            );
            emit_chat_error_hook(
                app_handle,
                conversation_id,
                Some(error_message.id),
                "non_stream",
                &err_msg,
                &llm_model_name,
            );

            if need_generate_title {
                if let Err(err) = maybe_generate_title_from_conversation_if_needed(
                    app_handle,
                    conversation_id,
                    config_feature_map.clone(),
                    window.clone(),
                    "non-stream failure",
                )
                .await
                {
                    warn!(
                        conversation_id,
                        error = %err,
                        "failed to schedule title generation after non-stream failure"
                    );
                }
            }

            error!(error = %e, "chat error");
            Err(e.context(ReportedChatError))
        }
    }
}

#[cfg(test)]
mod stream_retry_metadata_tests {
    use super::build_stream_retry_metadata_json;

    #[test]
    fn builds_interrupted_stream_retry_metadata() {
        let raw = build_stream_retry_metadata_json(
            None,
            "session-1",
            2,
            "interrupted",
            Some("stream dropped"),
        );
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let retry = value.get("stream_retry").unwrap();
        assert_eq!(retry.get("session_id").and_then(|v| v.as_str()), Some("session-1"));
        assert_eq!(retry.get("attempt").and_then(|v| v.as_u64()), Some(2));
        assert_eq!(retry.get("status").and_then(|v| v.as_str()), Some("interrupted"));
        assert_eq!(retry.get("error").and_then(|v| v.as_str()), Some("stream dropped"));
    }

    #[test]
    fn preserves_existing_metadata_fields() {
        let existing = r#"{"speakerLabel":"bot","usage_source":"reported"}"#;
        let raw = build_stream_retry_metadata_json(
            Some(existing),
            "session-2",
            1,
            "completed",
            None,
        );
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(value.get("speakerLabel").and_then(|v| v.as_str()), Some("bot"));
        assert_eq!(value.get("usage_source").and_then(|v| v.as_str()), Some("reported"));
        assert!(value.get("stream_retry").is_some());
        assert!(value.pointer("/stream_retry/error").is_none());
    }
}

#[cfg(test)]
mod pr40_error_handling_tests {
    use super::{get_user_friendly_error_message, is_non_retryable_auth_error};

    #[test]
    fn auth_errors_are_not_retried() {
        assert!(is_non_retryable_auth_error(
            "Web stream error.\nCause: HTTP error.\nStatus: 401 Unauthorized"
        ));
        assert!(is_non_retryable_auth_error("Status: 403 Forbidden"));
        assert!(!is_non_retryable_auth_error("Status: 429 Too Many Requests"));
        assert!(!is_non_retryable_auth_error("error sending request for url (http://x)"));
    }

    #[test]
    fn send_failures_are_classified_as_network() {
        assert_eq!(
            get_user_friendly_error_message(&"Cause: error sending request for url (http://10.0.2.2:18080/v1/chat/completions)"),
            "网络连接异常，请检查网络设置"
        );
    }
}


#[cfg(test)]
#[path = "chat_tests.rs"]
mod empty_model_reply_tests;

fn send_conversation_event_to_chat_windows(app:&tauri::AppHandle,conversation:i64,event:ConversationEvent) {
    crate::utils::window_utils::send_conversation_event_to_chat_windows(app,conversation,
        super::events::guard_goal_event(app,conversation,event));
}
