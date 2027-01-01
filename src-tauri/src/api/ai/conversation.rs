use crate::api::ai::summary::get_latest_branch_messages;
use crate::api::ai::types::McpOverrideConfig;
use crate::api::ai_api::{build_tool_name, ToolNameMapping};
use crate::db::conversation_db::AttachmentType;
use crate::db::conversation_db::Repository;
use crate::db::conversation_db::{Conversation, ConversationDatabase, Message, MessageAttachment};
use crate::errors::AppError;
use crate::plugin::hook_bus::PluginHookBus;
use crate::skills::format_active_skills_prompt;
use crate::slash::ActiveSkillInvocation;
use crate::utils::mcp_tool_comments;
use base64::Engine;
use genai::chat::{
    ChatMessage, ChatRequest, ContentPart, MessageContent, Tool, ToolCall, ToolResponse,
};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use tauri::Emitter;
use tracing::{debug, info, warn};

fn strip_skill_attachment_tags(content: &str) -> String {
    let regex = Regex::new(
        r"(?is)<skillattachment\b[^>]*>[\s\S]*?</skillattachment>|<skillattachment\b[^>]*/>",
    )
    .unwrap();
    regex.replace_all(content, "").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_message(id: i64, message_type: &str, metadata_json: Option<&str>) -> Message {
        Message {
            id,
            parent_id: None,
            conversation_id: 1,
            message_type: message_type.to_string(),
            content: format!("{message_type}-{id}"),
            llm_model_id: Some(1),
            llm_model_name: Some("gpt-test".to_string()),
            created_time: chrono::Utc::now(),
            start_time: Some(chrono::Utc::now()),
            finish_time: Some(chrono::Utc::now()),
            token_count: 0,
            input_token_count: 0,
            output_token_count: 0,
            generation_group_id: None,
            parent_group_id: None,
            tool_calls_json: None,
            metadata_json: metadata_json.map(ToOwned::to_owned),
            first_token_time: None,
            ttft_ms: None,
        }
    }

    #[test]
    fn strip_skill_attachment_tags_removes_non_empty_skill_blocks() {
        let content = concat!(
            "用户正文\n\n",
            r#"<skillattachment skill_name="skill-creator" invocation="/skills(skill-creator)" identifier="agents:skill-creator">"#,
            "# Skill Creator\n请帮用户创建 Skill。",
            "</skillattachment>",
        );

        assert_eq!(strip_skill_attachment_tags(content), "用户正文");
    }

    #[test]
    fn select_responses_stateful_request_uses_latest_response_id() {
        let messages = vec![
            test_message(1, "system", None),
            test_message(2, "user", None),
            test_message(3, "response", Some(r#"{"response_id":"resp_1"}"#)),
            test_message(4, "user", None),
        ];
        let all_messages = messages.into_iter().map(|message| (message, None)).collect::<Vec<_>>();
        let init_message_list = vec![
            ("system".to_string(), "system".to_string(), vec![]),
            ("user".to_string(), "hello".to_string(), vec![]),
            ("response".to_string(), "hi".to_string(), vec![]),
            ("user".to_string(), "again".to_string(), vec![]),
        ];
        let message_ids = vec![1, 2, 3, 4];

        let selected = select_responses_stateful_request(
            &init_message_list,
            &message_ids,
            &all_messages,
            false,
            false,
        )
        .unwrap()
        .unwrap();

        assert_eq!(selected.previous_response_id, "resp_1");
        assert_eq!(selected.skipped_prefix_len, 3);
        assert_eq!(selected.messages.len(), 1);
        assert_eq!(selected.messages[0].1, "again");
    }

    #[test]
    fn select_responses_stateful_request_disables_for_branch() {
        let mut response = test_message(3, "response", Some(r#"{"response_id":"resp_1"}"#));
        response.parent_group_id = Some("old_group".to_string());
        let all_messages = vec![
            (test_message(1, "system", None), None),
            (test_message(2, "user", None), None),
            (response, None),
            (test_message(4, "user", None), None),
        ];
        let init_message_list = vec![
            ("system".to_string(), "system".to_string(), vec![]),
            ("user".to_string(), "hello".to_string(), vec![]),
            ("response".to_string(), "hi".to_string(), vec![]),
            ("user".to_string(), "again".to_string(), vec![]),
        ];
        let message_ids = vec![1, 2, 3, 4];

        let result = select_responses_stateful_request(
            &init_message_list,
            &message_ids,
            &all_messages,
            false,
            false,
        );

        assert!(matches!(result, Err("branched or regenerated history")));
    }
}

/// 发送兜底：新附件入库时已规整；这里只处理历史里超限或 MIME 标错的旧图片，
/// 否则一张大图会让该会话之后的每一轮都被模型服务拒绝。
fn image_part(mime: String, b64: String) -> ContentPart {
    match crate::utils::prompt_image::fit_base64_for_send(&mime, &b64) {
        Some((mime, b64)) => ContentPart::from_binary_base64(mime, b64, None),
        None => ContentPart::from_binary_base64(mime, b64, None),
    }
}

#[cfg(test)]
#[path = "conversation_attachment_tests.rs"]
mod attachment_tests;

fn build_user_message_with_attachments(
    content: &str,
    attachment_list: &[MessageAttachment],
) -> ChatMessage {
    let cleaned_content = strip_skill_attachment_tags(content);
    if attachment_list.is_empty() {
        return ChatMessage::user(cleaned_content);
    }

    let mut parts = Vec::new();
    if !cleaned_content.trim().is_empty() {
        parts.push(genai::chat::ContentPart::from_text(cleaned_content));
    }
    let mut active_skills = Vec::new();
    for attachment in attachment_list {
        if attachment.attachment_type == AttachmentType::Skill {
            if let Some(payload) = &attachment.attachment_content {
                match serde_json::from_str::<ActiveSkillInvocation>(payload) {
                    Ok(skill) => active_skills.push(skill),
                    Err(error) => warn!(?error, "failed to decode active skill attachment payload"),
                }
            }
            continue;
        }

        // 优先处理图片附件（OpenAI 不支持 file:// 本地 URL，需要转为 base64）
        if attachment.attachment_type == AttachmentType::Image {
            // 1) 若 attachment_content 为 data:URL，直接解析
            if let Some(content) = &attachment.attachment_content {
                if content.starts_with("data:") {
                    if let Some((mime, b64)) = parse_data_url(content) {
                        parts.push(image_part(mime, b64));
                        continue;
                    }
                }
            }

            // 2) 若 attachment_url 为 http/https，则可直接使用 URL
            if let Some(url) = &attachment.attachment_url {
                let url_lower = url.to_lowercase();
                if url_lower.starts_with("http://") || url_lower.starts_with("https://") {
                    let mime = infer_media_type_from_url(url);
                    parts.push(genai::chat::ContentPart::from_binary_url(mime, url.clone(), None));
                    continue;
                }

                // 3) 若 attachment_url 是 data:URL，则解析为 base64
                if url_lower.starts_with("data:") {
                    if let Some((mime, b64)) = parse_data_url(url) {
                        parts.push(image_part(mime, b64));
                        continue;
                    }
                }

                // 4) 其他情况（如 file:// 或本地路径）：读取文件转 base64
                let path = if url_lower.starts_with("file://") {
                    // 去掉 file:// 前缀
                    url.trim_start_matches("file://").to_string()
                } else {
                    url.clone()
                };
                // 尝试读取文件并转换
                if let Ok(bytes) = std::fs::read(&path) {
                    let mime = infer_media_type_from_url(url);
                    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
                    parts.push(image_part(mime, b64));
                    continue;
                } else {
                    // 无法读取则跳过为安全
                    warn!(url, "failed to read image file for attachment");
                }
            }
        }

        // 非图片类型或图片回退处理
        if let Some(attachment_content) = &attachment.attachment_content {
            if matches!(
                attachment.attachment_type,
                AttachmentType::Text
                    | AttachmentType::PDF
                    | AttachmentType::Word
                    | AttachmentType::PowerPoint
                    | AttachmentType::Excel
                    | AttachmentType::File
            ) {
                let file_name = attachment.attachment_url.as_deref().unwrap_or("未知文档");
                if attachment.attachment_type == AttachmentType::PDF {
                    if let Some(data) = attachment_content.strip_prefix("data:application/pdf;base64,") {
                        let name = file_name.rsplit(['/', '\\']).next().unwrap_or("document.pdf");
                        parts.push(ContentPart::from_binary_base64("application/pdf", data, Some(name.to_owned())));
                        continue;
                    }
                }
                if attachment.attachment_type == AttachmentType::Text &&
                    content.contains(&format!(r#"<fileattachment name="{}">{}</fileattachment>"#, file_name, attachment_content)) {
                    continue;
                }
                let file_type = match attachment.attachment_type {
                    AttachmentType::PDF => "PDF文档",
                    AttachmentType::Word => "Word文档",
                    AttachmentType::PowerPoint => "PowerPoint文档",
                    AttachmentType::Excel => "Excel文档",
                    _ => "文档",
                };
                parts.push(genai::chat::ContentPart::from_text(format!(
                    "\n\n[{}: {}]\n{}",
                    file_type, file_name, attachment_content
                )));
            }
        }
    }

    if !active_skills.is_empty() {
        parts.push(ContentPart::from_text(format_active_skills_prompt(&active_skills)));
    }

    ChatMessage::user(parts)
}

// History filtering needs every legacy alias. Request validation must instead use
// the single ID that will actually be sent for each tool call.
pub fn extract_tool_call_ids_from_mcp_comments(content: &str) -> HashSet<String> {
    let mut ids = HashSet::new();
    for tool_data in mcp_tool_comments::calls(content) {
        if let Some(llm_call_id) = tool_data["llm_call_id"].as_str() {
            let llm_call_id = llm_call_id.trim();
            if !llm_call_id.is_empty() {
                ids.insert(llm_call_id.to_string());
            }
        }
        if let Some(call_id) = tool_data["call_id"].as_u64() {
            ids.insert(call_id.to_string());
            ids.insert(format!("mcp_tool_call_{}", call_id));
        }
    }
    ids
}

fn request_tool_call_id(tool_data: &serde_json::Value) -> Option<String> {
    tool_data["llm_call_id"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .map(str::to_string)
        .or_else(|| tool_data["call_id"].as_u64().map(|id| format!("mcp_tool_call_{}", id)))
}

pub fn extract_request_tool_call_ids(content: &str) -> HashSet<String> {
    mcp_tool_comments::calls(content)
        .filter(|data| {
            data["server_name"].is_string()
                && data["tool_name"].is_string()
                && data["parameters"].is_string()
        })
        .filter_map(|data| request_tool_call_id(&data))
        .collect()
}

fn collect_valid_tool_call_ids(messages: &[Message]) -> HashSet<String> {
    let mut ids = HashSet::new();
    for message in messages.iter() {
        if message.message_type != "response" {
            continue;
        }
        ids.extend(extract_tool_call_ids_from_mcp_comments(&message.content));
    }
    ids
}

fn filter_tool_results_for_branch(
    conversation_id: i64,
    selection: &str,
    messages: &mut Vec<Message>,
) {
    let valid_tool_call_ids = collect_valid_tool_call_ids(messages);
    if valid_tool_call_ids.is_empty() {
        return;
    }

    let before = messages.len();
    messages.retain(|message| {
        if message.message_type != "tool_result" {
            return true;
        }
        match extract_tool_call_id(&message.content) {
            Some(tool_call_id) => {
                let keep = valid_tool_call_ids.contains(&tool_call_id);
                if !keep {
                    debug!(
                        conversation_id,
                        selection,
                        message_id = message.id,
                        tool_call_id,
                        "dropping tool_result not referenced by latest branch"
                    );
                }
                keep
            }
            None => {
                debug!(
                    conversation_id,
                    selection,
                    message_id = message.id,
                    "dropping tool_result missing tool_call_id"
                );
                false
            }
        }
    });

    let dropped = before.saturating_sub(messages.len());
    if dropped > 0 {
        debug!(
            conversation_id,
            selection,
            dropped_tool_results = dropped,
            "filtered tool_result messages"
        );
    }
}

pub fn filter_messages_for_parent_group(
    messages: Vec<(Message, Option<MessageAttachment>)>,
    parent_group_id: Option<&str>,
) -> Vec<(Message, Option<MessageAttachment>)> {
    let Some(parent_group_id) = parent_group_id else {
        return messages;
    };

    let mut removed_tool_call_ids = HashSet::new();
    for (message, _) in messages.iter() {
        if message.message_type != "response" {
            continue;
        }
        if message.generation_group_id.as_deref() == Some(parent_group_id) {
            removed_tool_call_ids.extend(extract_tool_call_ids_from_mcp_comments(&message.content));
        }
    }

    let mut removed_group = 0;
    let mut removed_tool_results = 0;
    let mut filtered = Vec::with_capacity(messages.len());
    for (message, attachment) in messages.into_iter() {
        if message.generation_group_id.as_deref() == Some(parent_group_id) {
            removed_group += 1;
            continue;
        }
        if message.message_type == "tool_result" {
            if let Some(tool_call_id) = extract_tool_call_id(&message.content) {
                if removed_tool_call_ids.contains(&tool_call_id) {
                    removed_tool_results += 1;
                    continue;
                }
            }
        }
        filtered.push((message, attachment));
    }

    if removed_group > 0 || removed_tool_results > 0 {
        debug!(
            parent_group_id,
            removed_group, removed_tool_results, "filtered messages by parent group"
        );
    }

    filtered
}

fn collect_sticky_response_ids(
    selected_messages: &[Message],
    all_messages: &[(Message, Option<MessageAttachment>)],
) -> HashSet<i64> {
    let mut tool_result_ids = HashSet::new();
    for message in selected_messages.iter() {
        if message.message_type != "tool_result" {
            continue;
        }
        if let Some(tool_call_id) = extract_tool_call_id(&message.content) {
            tool_result_ids.insert(tool_call_id);
        }
    }
    if tool_result_ids.is_empty() {
        return HashSet::new();
    }
    let mut sticky = HashSet::new();
    for (message, _) in all_messages.iter() {
        if message.message_type != "response" {
            continue;
        }
        let tool_call_ids = extract_tool_call_ids_from_mcp_comments(&message.content);
        if tool_call_ids.iter().any(|id| tool_result_ids.contains(id)) {
            sticky.insert(message.id);
        }
    }
    sticky
}
// ToolResponse carries text only. Keep every response adjacent to its tool call, then
// send one multimodal input for the batch. This adds no user turn to the stored chat.
fn collect_tool_images(parts: &mut Vec<ContentPart>, call_id: &str, attachments: &[MessageAttachment]) {
    let mut labeled = false;
    for attachment in attachments {
        if attachment.attachment_type != AttachmentType::Image {
            continue;
        }
        if let Some((mime, data)) = attachment.attachment_content.as_deref().and_then(parse_data_url) {
            if !labeled {
                parts.push(ContentPart::from_text(format!("工具调用 {call_id} 返回的图片")));
                labeled = true;
            }
            parts.push(image_part(mime, data));
        }
    }
}

fn flush_tool_images(messages: &mut Vec<ChatMessage>, parts: &mut Vec<ContentPart>) {
    if !parts.is_empty() {
        messages.push(ChatMessage::user(std::mem::take(parts)));
    }
}

pub fn build_chat_messages(
    init_message_list: &[(String, String, Vec<MessageAttachment>)],
) -> Vec<ChatMessage> {
    build_chat_messages_with_context(init_message_list, None)
}

pub fn build_chat_messages_with_context(
    init_message_list: &[(String, String, Vec<MessageAttachment>)],
    current_tool_call_id: Option<String>,
) -> Vec<ChatMessage> {
    debug!(?current_tool_call_id, "build_chat_messages_with_context called");

    let mut valid_tool_call_ids: HashSet<String> = HashSet::new();
    for (message_type, content, _) in init_message_list.iter() {
        if message_type != "response" {
            continue;
        }
        for tool_data in mcp_tool_comments::calls(content) {
            if let Some(llm_call_id) = tool_data["llm_call_id"].as_str() {
                let llm_call_id = llm_call_id.trim();
                if !llm_call_id.is_empty() {
                    valid_tool_call_ids.insert(llm_call_id.to_string());
                }
            }
        }
    }
    if let Some(ref tool_call_id) = current_tool_call_id {
        if !tool_call_id.trim().is_empty() {
            valid_tool_call_ids.insert(tool_call_id.clone());
        }
    }

    let mut chat_messages = Vec::new();
    let mut pending_images = Vec::new();
    let mut pending_reasoning_content: Option<String> = None;
    for (message_type, content, attachment_list) in init_message_list.iter() {
        debug!(message_type, preview = %content.chars().take(50).collect::<String>(), "processing message");

        // 失败轮次的错误卡片（message_type=error）只用于展示，不能作为 assistant 历史发给模型
        if message_type == "error" {
            continue;
        }

        if message_type != "tool_result" {
            flush_tool_images(&mut chat_messages, &mut pending_images);
        }
        if message_type != "reasoning" && message_type != "response" && message_type != "assistant"
        {
            flush_pending_reasoning_message(&mut chat_messages, &mut pending_reasoning_content);
        }

        match message_type.as_str() {
            "system" => chat_messages.push(ChatMessage::system(content)),
            "user" => {
                chat_messages.push(build_user_message_with_attachments(content, attachment_list));
            }
            "reasoning" => {
                append_reasoning_content(&mut pending_reasoning_content, content);
            }
            "tool_result" => {
                debug!("processing tool_result message");
                let tool_call_id =
                    current_tool_call_id.clone().or_else(|| extract_tool_call_id(content));
                if let Some(tool_call_id) = tool_call_id {
                    if !valid_tool_call_ids.contains(&tool_call_id) {
                        debug!(tool_call_id, "tool_result without matching tool_call; downgrading");
                        chat_messages.push(build_user_message_with_attachments(content, attachment_list));
                        continue;
                    }
                    debug!(tool_call_id, "using tool_call_id");

                    // Try to extract clean result, fallback to full content
                    let tool_result =
                        extract_tool_result(content).unwrap_or_else(|| content.to_string());

                    debug!(
                        preview = %tool_result.chars().take(100).collect::<String>(),
                        "tool result preview"
                    );

                    // Create ToolResponse from genai crate
                    let tool_response = ToolResponse::new(tool_call_id.clone(), tool_result);
                    debug!(tool_call_id, "created ToolResponse");
                    chat_messages.push(ChatMessage::from(tool_response));
                    collect_tool_images(&mut pending_images, &tool_call_id, attachment_list);
                } else {
                    debug!("missing tool_call_id; downgrading tool_result to user message");
                    chat_messages.push(build_user_message_with_attachments(content, attachment_list));
                }
            }
            "response" | "assistant" => {
                let reasoning_content = pending_reasoning_content.take();
                chat_messages.push(build_assistant_message_from_content(
                    content,
                    reasoning_content.as_deref(), attachment_list,
                ));
            }
            other => {
                if other == "system" {
                    chat_messages.push(ChatMessage::system(content));
                } else {
                    chat_messages.push(ChatMessage::assistant(content));
                }
            }
        }
    }
    flush_tool_images(&mut chat_messages, &mut pending_images);
    flush_pending_reasoning_message(&mut chat_messages, &mut pending_reasoning_content);
    chat_messages
}

/// 在非原生 toolcall 场景下，移除 MCP 注释并将 tool_result 转换为 user 消息，避免重新构建原生 tool_calls
pub fn sanitize_messages_for_non_native(
    init_message_list: &[(String, String, Vec<MessageAttachment>)],
) -> Vec<(String, String, Vec<MessageAttachment>)> {
    init_message_list
        .iter()
        .map(|(message_type, content, attachments)| {
            let sanitized_content = mcp_tool_comments::strip(content).into_owned();
            if message_type == "tool_result" {
                (String::from("user"), sanitized_content, attachments.clone())
            } else {
                (message_type.clone(), sanitized_content, attachments.clone())
            }
        })
        .collect()
}

#[derive(Clone, Copy, Debug)]
pub enum ToolCallStrategy {
    Native,
    NativeWithToolResponsePairing,
    NonNative,
}

#[derive(Debug, Clone)]
pub struct ToolConfig {
    pub tools: Vec<Tool>,
    pub tool_name_mapping: ToolNameMapping,
}

pub struct ChatRequestBuildResult {
    pub chat_request: ChatRequest,
    pub tool_name_mapping: ToolNameMapping,
}

#[derive(Debug, Clone)]
pub struct ResponsesStatefulRequestSelection {
    pub previous_response_id: String,
    pub messages: Vec<(String, String, Vec<MessageAttachment>)>,
    pub skipped_prefix_len: usize,
}

fn response_id_from_message_metadata(message: &Message) -> Option<String> {
    let raw = message.metadata_json.as_deref()?.trim();
    if raw.is_empty() {
        return None;
    }
    let value = serde_json::from_str::<serde_json::Value>(raw).ok()?;
    value
        .get("response_id")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

pub fn select_responses_stateful_request(
    init_message_list: &[(String, String, Vec<MessageAttachment>)],
    message_ids: &[i64],
    all_messages: &[(Message, Option<MessageAttachment>)],
    has_unfinished_tool_call: bool,
    is_regeneration: bool,
) -> Result<Option<ResponsesStatefulRequestSelection>, &'static str> {
    if is_regeneration {
        return Err("regenerate request");
    }
    if has_unfinished_tool_call {
        return Err("unfinished tool call exists");
    }
    if init_message_list.len() != message_ids.len() {
        return Err("message list metadata is not aligned");
    }

    let message_by_id: HashMap<i64, &Message> =
        all_messages.iter().map(|(message, _)| (message.id, message)).collect();

    if message_ids
        .iter()
        .filter_map(|id| message_by_id.get(id).copied())
        .any(|message| message.parent_group_id.is_some())
    {
        return Err("branched or regenerated history");
    }

    let context_boundary = all_messages.iter().filter(|(m, _)| m.message_type == "system")
        .filter_map(|(m, _)| {
            if crate::api::ai::context_manager::persistence::is_compaction_summary(&m.content) {
                return Some(m.id);
            }
            serde_json::from_str::<serde_json::Value>(m.metadata_json.as_deref()?).ok()?
                .get("context_reload_after")?.as_i64()
        }).max().unwrap_or(0);
    let mut selected: Option<(usize, String)> = None;
    for (index, message_id) in message_ids.iter().enumerate() {
        let Some(message) = message_by_id.get(message_id).copied() else {
            continue;
        };
        if message.message_type != "response" && message.message_type != "reasoning" {
            continue;
        }
        if message.id <= context_boundary || message.finish_time.is_none() {
            continue;
        }
        if let Some(response_id) = response_id_from_message_metadata(message) {
            selected = Some((index, response_id));
        }
    }

    let Some((response_index, previous_response_id)) = selected else {
        return Err("no previous response_id");
    };
    let start_index = response_index + 1;
    if start_index >= init_message_list.len() {
        return Err("no incremental messages after previous response_id");
    }

    Ok(Some(ResponsesStatefulRequestSelection {
        previous_response_id,
        messages: init_message_list[start_index..].to_vec(),
        skipped_prefix_len: start_index,
    }))
}

pub fn build_chat_request_from_messages(
    init_message_list: &[(String, String, Vec<MessageAttachment>)],
    tool_call_strategy: ToolCallStrategy,
    tool_config: Option<ToolConfig>,
) -> ChatRequestBuildResult {
    let chat_messages = match tool_call_strategy {
        ToolCallStrategy::NativeWithToolResponsePairing => {
            build_native_toolcall_paired_messages(init_message_list)
        }
        ToolCallStrategy::NonNative => {
            let sanitized = sanitize_messages_for_non_native(init_message_list);
            build_chat_messages(&sanitized)
        }
        ToolCallStrategy::Native => build_chat_messages(init_message_list),
    };

    let mut chat_request = ChatRequest::new(chat_messages);
    let tool_name_mapping =
        tool_config.as_ref().map(|config| config.tool_name_mapping.clone()).unwrap_or_default();
    if let Some(config) = tool_config {
        if !config.tools.is_empty() {
            chat_request = chat_request.with_tools(config.tools);
        }
    }

    ChatRequestBuildResult { chat_request, tool_name_mapping }
}

/// Apply only to requests from an edited history, after tool pairing and before
/// cache breakpoints. Keep the stored rows, message IDs and attachments intact.
pub(crate) fn normalize_deleted_history(messages: &mut Vec<ChatMessage>) {
    use genai::chat::ChatRole;
    let mut output: Vec<ChatMessage> = Vec::with_capacity(messages.len());
    for message in std::mem::take(messages) {
        let Some(previous) = output.last_mut() else {
            if matches!(message.role, ChatRole::Assistant) {
                output.push(ChatMessage::user("[用户消息已删除]"));
            }
            output.push(message);
            continue;
        };
        if matches!(message.role, ChatRole::Assistant) {
            // A leading reply needs a user turn. Signed reasoning and tool calls
            // must stay on their original assistant message.
            if matches!(previous.role, ChatRole::System)
                || (matches!(previous.role, ChatRole::Assistant)
                    && (!plain_reply(previous) || !plain_reply(&message)))
            {
                output.push(ChatMessage::user("[用户消息已删除]"));
                output.push(message);
                continue;
            }
        }
        if matches!((&previous.role, &message.role),
            (ChatRole::User, ChatRole::User) | (ChatRole::Assistant, ChatRole::Assistant))
        {
            if let ([ContentPart::Text(first)], [ContentPart::Text(second)]) =
                (previous.content.parts().as_slice(), message.content.parts().as_slice())
            {
                previous.content = MessageContent::from_text(format!("{first}\n\n{second}"));
            } else {
                previous.content.push(ContentPart::from_text("\n\n"));
                previous.content.extend(message.content);
            }
        } else {
            output.push(message);
        }
    }
    *messages = output;
}

fn plain_reply(message: &ChatMessage) -> bool {
    message.content.iter().all(|part| matches!(part, ContentPart::Text(_) | ContentPart::Binary(_)))
}

fn build_native_toolcall_paired_messages(
    init_message_list: &[(String, String, Vec<MessageAttachment>)],
) -> Vec<ChatMessage> {
    let mut chat_messages = Vec::new();
    let mut tool_call_to_response: HashMap<String, (String, &[MessageAttachment])> = HashMap::new();
    let mut message_trace: Vec<String> = Vec::new();
    let mut pending_reasoning_content: Option<String> = None;

    for (message_type, content, attachments) in init_message_list.iter() {
        if message_type == "tool_result" {
            if let Some(call_id) = extract_tool_call_id(content) {
                if let Some(result) = extract_tool_result(content) {
                    // Old histories may use a bare database ID instead of the
                    // prefixed ID used by persisted non-native tool results.
                    if call_id.parse::<u64>().is_ok() {
                        tool_call_to_response.insert(format!("mcp_tool_call_{}", call_id), (result.clone(), attachments));
                    }
                    tool_call_to_response.insert(call_id, (result, attachments));
                }
            }
        }
    }

    for (message_type, content, attachment_list) in init_message_list.iter() {
        // 错误卡片不进入模型上下文
        if message_type == "error" {
            continue;
        }
        if message_type != "reasoning" && message_type != "response" && message_type != "assistant"
        {
            flush_pending_reasoning_message(&mut chat_messages, &mut pending_reasoning_content);
        }

        match message_type.as_str() {
            "system" => {
                chat_messages.push(ChatMessage::system(content));
                message_trace.push("system".to_string());
            }
            "user" => {
                chat_messages.push(build_user_message_with_attachments(content, attachment_list));
                message_trace.push("user".to_string());
            }
            "reasoning" => {
                append_reasoning_content(&mut pending_reasoning_content, content);
            }
            "response" | "assistant" => {
                let reasoning_content = pending_reasoning_content.take();
                let assistant_message =
                    build_assistant_message_from_content(content, reasoning_content.as_deref(), attachment_list);
                let tool_call_ids = assistant_message
                    .content
                    .tool_calls()
                    .iter()
                    .map(|tc| tc.call_id.clone())
                    .collect::<Vec<_>>();

                chat_messages.push(assistant_message.clone());
                if tool_call_ids.is_empty() {
                    message_trace.push("assistant".to_string());
                } else {
                    message_trace.push(format!("assistant:tool_calls={:?}", tool_call_ids));
                }

                let mut images = Vec::new();
                for tool_call in assistant_message.content.tool_calls() {
                    if let Some((response_content, attachments)) = tool_call_to_response.get(&tool_call.call_id) {
                        let tool_response =
                            ToolResponse::new(tool_call.call_id.clone(), response_content.clone());
                        chat_messages.push(ChatMessage::from(tool_response));
                        collect_tool_images(&mut images, &tool_call.call_id, attachments);
                        message_trace.push(format!("tool:call_id={}", tool_call.call_id));
                    }
                }
                flush_tool_images(&mut chat_messages, &mut images);
            }
            "tool_result" => {}
            _ => {
                chat_messages.push(ChatMessage::assistant(content));
                message_trace.push("assistant".to_string());
            }
        }
    }

    flush_pending_reasoning_message(&mut chat_messages, &mut pending_reasoning_content);

    debug!(?message_trace, "toolcall paired message order");

    chat_messages
}

#[derive(Clone, Copy, Debug)]
pub enum BranchSelection {
    LatestBranch,
}

pub fn build_message_list_from_selected_messages(
    selected_messages: &[Message],
    all_messages: &[(Message, Option<MessageAttachment>)],
) -> Vec<(String, String, Vec<MessageAttachment>)> {
    let mut by_message: HashMap<i64, Vec<MessageAttachment>> = HashMap::new();
    for (message, attachment) in all_messages {
        if let Some(attachment) = attachment {
            by_message.entry(message.id).or_default().push(attachment.clone());
        }
    }

    selected_messages
        .iter()
        .map(|message| {
            let mut attachments = by_message.remove(&message.id).unwrap_or_default();
            // The context fitter carries per-message attachments through branch selection,
            // compaction and plugin reordering. Keep the replay part attached to its owner.
            let mut content = message.content.clone();
            if message.message_type == "response" {
                let metadata = message.metadata_json.as_deref()
                    .filter(|raw| raw.contains("deepseek_"))
                    .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok());
                if metadata.as_ref().is_some_and(|m| m["deepseek_filtered"] == true) { content.clear(); }
                if let Some(web) = metadata.as_ref().and_then(|m| m.get("deepseek_web")).filter(|w| w["server_tool_calls"].is_array()) {
                    let replay = serde_json::json!({"type":"deepseek_web","server_tool_calls":web["server_tool_calls"]});
                    attachments.push(MessageAttachment {
                        id: 0, message_id: message.id, attachment_type: AttachmentType::DeepSeekReplay,
                        attachment_url: None, attachment_content: Some(serde_json::json!({"part":replay, "reasoning":web["final_reasoning"]}).to_string()),
                        attachment_hash: None, use_vector: false, token_count: None,
                    });
                }
            }
            (
                message.message_type.clone(),
                content,
                attachments,
            )
        })
        .collect()
}

fn log_selected_messages(conversation_id: i64, selection: &str, messages: &[Message]) {
    debug!(
        conversation_id,
        selection,
        selected_messages = messages.len(),
        "selected messages for chat request"
    );
    for (index, msg) in messages.iter().enumerate() {
        debug!(
            conversation_id,
            selection,
            message_index = index,
            message_id = msg.id,
            message_type = %msg.message_type,
            parent_id = ?msg.parent_id,
            generation_group_id = ?msg.generation_group_id,
            parent_group_id = ?msg.parent_group_id,
            created_time = ?msg.created_time,
            tool_calls_json_len = msg.tool_calls_json.as_ref().map(|json| json.len()),
            content_len = msg.content.len(),
            "selected message item"
        );
    }
}

/// Metadata returned alongside the message list for context compaction.
pub struct MessageListMetadata {
    /// DB message IDs aligned by index with the message list.
    pub message_ids: Vec<i64>,
    /// Input token counts from previous API responses, aligned by index.
    pub db_token_counts: Vec<i32>,
}

/// Build a message list with metadata (IDs and token counts) for compaction.
pub fn build_message_list_with_metadata_from_db(
    all_messages: &[(Message, Option<MessageAttachment>)],
    branch_selection: BranchSelection,
) -> (Vec<(String, String, Vec<MessageAttachment>)>, MessageListMetadata) {
    let conversation_id =
        all_messages.first().map(|(msg, _)| msg.conversation_id).unwrap_or_default();
    debug!(
        conversation_id,
        branch_selection = ?branch_selection,
        total_messages = all_messages.len(),
        "building message list with metadata from db"
    );
    match branch_selection {
        BranchSelection::LatestBranch => {
            let mut latest_branch = get_latest_branch_messages(all_messages);
            let sticky_response_ids = collect_sticky_response_ids(&latest_branch, all_messages);
            if !sticky_response_ids.is_empty() {
                for (message, _) in all_messages.iter() {
                    if sticky_response_ids.contains(&message.id)
                        && !crate::db::message_deletion::superseded(message)
                        && !latest_branch.iter().any(|m| m.id == message.id)
                    {
                        latest_branch.push(message.clone());
                    }
                }
            }
            filter_tool_results_for_branch(conversation_id, "latest_branch", &mut latest_branch);
            // 本地生成的说明只给用户看，不进入后续模型上下文。
            latest_branch.retain(|message| {
                !crate::api::ai::chat::is_local_reply_notice(message)
            });
            log_selected_messages(conversation_id, "latest_branch", &latest_branch);
            let metadata = MessageListMetadata {
                message_ids: latest_branch.iter().map(|m| m.id).collect(),
                // input_token_count measures the entire request, not this message.
                db_token_counts: vec![0; latest_branch.len()],
            };
            let messages = build_message_list_from_selected_messages(&latest_branch, all_messages);

            // Apply compaction filter: skip messages already covered by a compaction summary
            let filter_input: Vec<(i64, String, String)> = metadata
                .message_ids
                .iter()
                .zip(messages.iter())
                .map(|(id, (msg_type, content, _))| (*id, msg_type.clone(), content.clone()))
                .collect();
            let kept_indices =
                crate::api::ai::context_manager::persistence::apply_compaction_filter(
                    &filter_input,
                );
            if kept_indices.len() < messages.len() {
                info!(
                    conversation_id,
                    original = messages.len(),
                    kept = kept_indices.len(),
                    "compaction filter removed previously compacted messages"
                );
                let messages: Vec<_> = kept_indices.iter().map(|&i| {
                    let (kind, content, attachments) = &messages[i];
                    if kind == "system" && crate::api::ai::context_manager::persistence::is_compaction_summary(content) {
                        let summary = crate::api::ai::context_manager::persistence::checkpoint_text(content);
                        return (kind.clone(), summary.to_owned(), attachments.clone());
                    }
                    messages[i].clone()
                }).collect();
                let metadata = MessageListMetadata {
                    message_ids: kept_indices.iter().map(|&i| metadata.message_ids[i]).collect(),
                    db_token_counts: kept_indices
                        .iter()
                        .map(|&i| metadata.db_token_counts[i])
                        .collect(),
                };
                (messages, metadata)
            } else {
                (messages, metadata)
            }
        }
    }
}

/// 目前仅被分支相关测试使用。
#[allow(dead_code)]
pub fn build_message_list_from_db(
    all_messages: &[(Message, Option<MessageAttachment>)],
    branch_selection: BranchSelection,
) -> Vec<(String, String, Vec<MessageAttachment>)> {
    let (messages, _metadata) =
        build_message_list_with_metadata_from_db(all_messages, branch_selection);
    messages
}

// Helper function to extract tool call ID from tool result content
pub fn extract_tool_call_id(content: &str) -> Option<String> {
    // Expected format: "Tool execution completed:\n\nTool Call ID: {id}\nResult:\n{result}"
    if let Some(start) = content.find("Tool Call ID: ") {
        let start_pos = start + "Tool Call ID: ".len();
        if let Some(end) = content[start_pos..].find('\n') {
            return Some(content[start_pos..start_pos + end].to_string());
        } else {
            // If no newline found, take rest of string (shouldn't happen with our format)
            return Some(content[start_pos..].to_string());
        }
    }
    None
}

// Helper function to extract tool result from tool result content
pub fn extract_tool_result(content: &str) -> Option<String> {
    // Expected format: "Tool execution completed:\n\nTool Call ID: {id}\nResult:\n{result}"
    if let Some(start) = content.find("Result:\n") {
        let start_pos = start + "Result:\n".len();
        return Some(content[start_pos..].to_string());
    }
    None
}

// Helper function to reconstruct assistant message with tool calls from MCP_TOOL_CALL comments
// 目前仅被测试使用。
#[allow(dead_code)]
pub fn reconstruct_assistant_with_tool_calls_from_content(content: &str) -> Option<ChatMessage> {
    reconstruct_assistant_with_tool_calls_and_reasoning(content, None)
}

fn build_assistant_message_from_content(
    content: &str,
    reasoning_content: Option<&str>,
    attachments: &[MessageAttachment],
) -> ChatMessage {
    let replay = attachments.iter().find(|a| a.attachment_type == AttachmentType::DeepSeekReplay)
        .and_then(|a| a.attachment_content.as_deref())
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok());
    let reasoning_content = replay.as_ref().and_then(|v| v["reasoning"].as_str()).or(reasoning_content);
    let mut message = reconstruct_assistant_with_tool_calls_and_reasoning(content, reasoning_content).unwrap_or_else(
        || {
            let mut message = ChatMessage::assistant(content);
            if let Some(reasoning_content) =
                reasoning_content.filter(|reasoning_content| !reasoning_content.trim().is_empty())
            {
                message = message.with_reasoning_content(Some(reasoning_content.to_string()));
            }
            message
        },
    );
    if let Some(mut replay) = replay {
        message.content.push(ContentPart::from_custom(replay["part"].take(),
            Some(genai::ModelIden::new(genai::adapter::AdapterKind::DeepSeek, "deepseek-flash"))));
    }
    message
}

fn append_reasoning_content(pending_reasoning_content: &mut Option<String>, content: &str) {
    match pending_reasoning_content {
        Some(existing) if !existing.is_empty() && !content.is_empty() => {
            existing.push_str("\n\n");
            existing.push_str(content);
        }
        Some(existing) => existing.push_str(content),
        None => *pending_reasoning_content = Some(content.to_string()),
    }
}

fn flush_pending_reasoning_message(
    chat_messages: &mut Vec<ChatMessage>,
    pending_reasoning_content: &mut Option<String>,
) {
    if let Some(reasoning_content) = pending_reasoning_content.take() {
        chat_messages.push(ChatMessage::assistant(reasoning_content));
    }
}

fn reconstruct_assistant_with_tool_calls_and_reasoning(
    content: &str,
    reasoning_content: Option<&str>,
) -> Option<ChatMessage> {
    let mut tool_calls = Vec::new();

    // 提取所有工具调用信息
    for tool_data in mcp_tool_comments::calls(content) {
        if let (Some(server_name), Some(tool_name), Some(parameters)) = (
            tool_data["server_name"].as_str(),
            tool_data["tool_name"].as_str(),
            tool_data["parameters"].as_str(),
        ) {
            // 使用正确的格式：server__tool (双下划线)，并清理名称以符合 API 规范
            let fn_name = build_tool_name(server_name, tool_name);
            let fn_arguments = serde_json::from_str::<serde_json::Value>(parameters)
                .ok()
                .filter(|value| value.is_object())
                .unwrap_or_else(|| serde_json::json!({}));

            // Use the same ID as request validation and persisted tool results.
            let call_id = request_tool_call_id(&tool_data)
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

            tool_calls.push(ToolCall {
                call_id,
                fn_name,
                fn_arguments,
                thought_signatures: None,
            });
        }
    }

    if !tool_calls.is_empty() {
        let assistant_text = mcp_tool_comments::strip(content).trim().to_string();
        let mut parts = Vec::new();
        if !assistant_text.is_empty() {
            parts.push(ContentPart::from_text(assistant_text));
        }
        parts.extend(tool_calls.into_iter().map(ContentPart::ToolCall));

        let mut message = ChatMessage::assistant(MessageContent::from_parts(parts));
        if let Some(reasoning_content) =
            reasoning_content.filter(|reasoning_content| !reasoning_content.trim().is_empty())
        {
            message = message.with_reasoning_content(Some(reasoning_content.to_string()));
        }
        return Some(message);
    }

    None
}

pub fn infer_media_type_from_url(url: &str) -> String {
    let url_lower = url.to_lowercase();
    if url_lower.ends_with(".jpg") || url_lower.ends_with(".jpeg") {
        "image/jpeg".to_string()
    } else if url_lower.ends_with(".png") {
        "image/png".to_string()
    } else if url_lower.ends_with(".gif") {
        "image/gif".to_string()
    } else if url_lower.ends_with(".webp") {
        "image/webp".to_string()
    } else if url_lower.ends_with(".bmp") {
        "image/bmp".to_string()
    } else {
        "image/jpeg".to_string()
    }
}

pub fn parse_data_url(data_url: &str) -> Option<(String, String)> {
    if !data_url.starts_with("data:") {
        return None;
    }
    let parts: Vec<&str> = data_url.splitn(2, ',').collect();
    if parts.len() != 2 {
        return None;
    }
    let header = parts[0];
    let content = parts[1];
    let header_without_data = header.strip_prefix("data:")?;
    let mime_type = if let Some(semicolon_pos) = header_without_data.find(';') {
        &header_without_data[..semicolon_pos]
    } else {
        header_without_data
    };
    if !header.contains("base64") {
        return None;
    }
    Some((mime_type.to_string(), content.to_string()))
}

pub async fn handle_message_type_end(
    message_id: i64,
    message_type: &str,
    content: &str,
    start_time: chrono::DateTime<chrono::Utc>,
    conversation_db: &ConversationDatabase,
    window: &tauri::Window,
    conversation_id: i64,
    app_handle: &tauri::AppHandle,
    skip_mcp_detection: bool,
    mcp_override_config: Option<&McpOverrideConfig>,
) -> Result<(), anyhow::Error> {
    let end_time = chrono::Utc::now();
    let duration_ms = end_time.timestamp_millis() - start_time.timestamp_millis();
    let mut final_content = content.to_string();

    conversation_db.message_repo()?.update_finish_time(message_id)?;

    // 思考中的示例不能先于正文触发工具，只有正文可以提交 XML 调用。
    if message_type == "response" && !skip_mcp_detection {
        match crate::mcp::detect_and_process_mcp_calls(
            app_handle,
            window,
            conversation_id,
            message_id,
            &final_content,
            mcp_override_config,
        )
        .await
        {
            Ok(updated_content) => {
                if let Some(new_content) = updated_content {
                    final_content = new_content;
                    if let Ok(repo) = conversation_db.message_repo() {
                        let _ = repo.update_content(message_id, &final_content);
                    }
                }
            }
            Err(e) => {
                warn!(error = %e, "failed to detect MCP calls");
            }
        }
    }

    if message_type == "response" || message_type == "reasoning" {
        match PluginHookBus::new(app_handle.clone())
            .run_guard_filter(
                "chat.beforeResponsePersist",
                serde_json::json!({
                    "conversationId": conversation_id,
                    "messageId": message_id,
                    "messageType": message_type,
                    "content": final_content,
                    "durationMs": duration_ms,
                    "metadata": {}
                }),
            )
            .await
        {
            Ok(hook_result) => {
                if let Some(content) =
                    hook_result.context.get("content").and_then(|value| value.as_str())
                {
                    final_content = content.to_string();
                    if let Ok(repo) = conversation_db.message_repo() {
                        let _ = repo.update_content(message_id, &final_content);
                    }
                }
            }
            Err(error) => {
                warn!(
                    conversation_id,
                    message_id,
                    message_type,
                    error = %error,
                    "chat.beforeResponsePersist hook rejected message persistence"
                );
                return Err(anyhow::anyhow!(
                    "chat.beforeResponsePersist hook rejected message persistence: {}",
                    error
                ));
            }
        }
    }

    let type_end_event = crate::api::ai::events::ConversationEvent {
        r#type: "message_type_end".to_string(),
        data: serde_json::to_value(crate::api::ai::events::MessageTypeEndEvent {
            message_id,
            message_type: message_type.to_string(),
            duration_ms,
            end_time,
        })
        .unwrap(),
    };
    let _ = window.emit(format!("conversation_event_{}", conversation_id).as_str(), type_end_event);

    let final_update_event = crate::api::ai::events::ConversationEvent {
        r#type: "message_update".to_string(),
        data: serde_json::to_value(crate::api::ai::events::MessageUpdateEvent {
            message_id,
            message_type: message_type.to_string(),
            content: final_content,
            is_done: true,
            token_count: None,
            input_token_count: None,
            output_token_count: None,
            ttft_ms: None,
            tps: None,
        })
        .unwrap(),
    };
    let _ =
        window.emit(format!("conversation_event_{}", conversation_id).as_str(), final_update_event);

    Ok(())
}

pub fn finish_stream_messages(
    conversation_db: &ConversationDatabase,
    reasoning_message_id: Option<i64>,
    response_message_id: Option<i64>,
    reasoning_content: &str,
    response_content: &str,
    window: &tauri::Window,
    conversation_id: i64,
) -> Result<(), anyhow::Error> {
    if let Some(msg_id) = reasoning_message_id {
        if response_message_id.is_none() {
            conversation_db.message_repo().unwrap().update_finish_time(msg_id).unwrap();
            let complete_event = crate::api::ai::events::ConversationEvent {
                r#type: "message_update".to_string(),
                data: serde_json::to_value(crate::api::ai::events::MessageUpdateEvent {
                    message_id: msg_id,
                    message_type: "reasoning".to_string(),
                    content: reasoning_content.to_string(),
                    is_done: true,
                    token_count: None,
                    input_token_count: None,
                    output_token_count: None,
                    ttft_ms: None,
                    tps: None,
                })
                .unwrap(),
            };
            let _ = window
                .emit(format!("conversation_event_{}", conversation_id).as_str(), complete_event);
        }
    }

    if let Some(msg_id) = response_message_id {
        conversation_db.message_repo().unwrap().update_finish_time(msg_id).unwrap();
        let complete_event = crate::api::ai::events::ConversationEvent {
            r#type: "message_update".to_string(),
            data: serde_json::to_value(crate::api::ai::events::MessageUpdateEvent {
                message_id: msg_id,
                message_type: "response".to_string(),
                content: response_content.to_string(),
                is_done: true,
                token_count: None,
                input_token_count: None,
                output_token_count: None,
                ttft_ms: None,
                tps: None,
            })
            .unwrap(),
        };
        let _ =
            window.emit(format!("conversation_event_{}", conversation_id).as_str(), complete_event);
    }
    Ok(())
}

pub fn init_conversation(
    app_handle: &tauri::AppHandle,
    assistant_id: i64,
    llm_model_id: i64,
    llm_model_code: String,
    messages: &[(String, String, Vec<MessageAttachment>)],
    user_metadata: Option<&str>,
) -> Result<(Conversation, Vec<Message>), AppError> {
    init_run_conversation(app_handle, assistant_id, llm_model_id, llm_model_code, messages, user_metadata, false)
}

pub(crate) fn init_run_conversation(
    app_handle: &tauri::AppHandle,
    assistant_id: i64,
    llm_model_id: i64,
    llm_model_code: String,
    messages: &[(String, String, Vec<MessageAttachment>)],
    user_metadata: Option<&str>,
    webhook: bool,
) -> Result<(Conversation, Vec<Message>), AppError> {
    let db = ConversationDatabase::new(app_handle).map_err(AppError::from)?;
    let conversation = db
        .conversation_repo()
        .unwrap()
        .create(&Conversation {
            id: 0,
            name: "新对话".to_string(),
            assistant_id: Some(assistant_id),
            created_time: chrono::Utc::now(),
            updated_time: chrono::Utc::now(),
            conversation_kind: if webhook { crate::db::message_preview::SCHEDULED_RUN_KIND } else { "normal" }.into(),
            parent_butler_conversation_id: None,
            source_task_title: None,
            is_hidden_from_normal_chat_list: webhook,
            channel_source: webhook.then(|| "webhook".into()),
            butler_task_status: None,
            butler_task_summary: None,
            butler_task_finalized_at: None,
        })
        .map_err(AppError::from)?;
    let conversation_clone = conversation.clone();
    let conversation_id = conversation_clone.id;
    let mut message_result_array = vec![];
    for (message_type, content, attachment_list) in messages {
        let message = db
            .message_repo()
            .unwrap()
            .create(&Message {
                id: 0,
                parent_id: None,
                conversation_id,
                message_type: message_type.clone(),
                content: content.clone(),
                llm_model_id: Some(llm_model_id),
                llm_model_name: Some(llm_model_code.clone()),
                created_time: chrono::Utc::now(),
                start_time: None,
                finish_time: None,
                token_count: 0,
                input_token_count: 0,
                output_token_count: 0,
                generation_group_id: None,
                parent_group_id: None,
                tool_calls_json: None,
                metadata_json: user_metadata.filter(|_| message_type == "user").map(str::to_owned),
                first_token_time: None,
                ttft_ms: None,
            })
            .map_err(AppError::from)?;
        for attachment in attachment_list {
            db.attachment_repo()?.bind_to_message(attachment, message.id)?;
        }
        message_result_array.push(message.clone());
    }
    Ok((conversation_clone, message_result_array))
}

#[cfg(test)]
mod error_message_context_tests {
    use super::build_chat_messages;

    #[test]
    fn error_cards_are_not_sent_as_history() {
        let list = vec![
            ("system".to_string(), "sys".to_string(), Vec::new()),
            ("user".to_string(), "q1".to_string(), Vec::new()),
            ("error".to_string(), "{\"message\":\"AI请求失败\"}".to_string(), Vec::new()),
            ("user".to_string(), "q2".to_string(), Vec::new()),
        ];
        let messages = build_chat_messages(&list);
        assert_eq!(messages.len(), 3);
        assert!(messages.iter().all(|m| !format!("{:?}", m.content).contains("AI请求失败")));
    }
}
