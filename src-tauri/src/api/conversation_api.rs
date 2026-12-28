use std::{collections::HashMap, sync::LazyLock};

use chrono::{DateTime, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tauri::Emitter;

use crate::{
    db::connection::params,
    db::conversation_db::{
        ConversationDatabase, LargeMessagePreviewMetadata, Message, MessageAttachment,
        MessageDetail, Repository,
    },
    errors::AppError,
    utils::mcp_tool_comments,
    NameCacheState,
};

const LARGE_TOOL_RESULT_CHAR_THRESHOLD: usize = 12_000;
const LARGE_TOOL_RESULT_LINE_THRESHOLD: usize = 240;
const LARGE_MCP_PAYLOAD_CHAR_THRESHOLD: usize = 5_000;
const LARGE_MESSAGE_PREVIEW_CHAR_LIMIT: usize = 5_000;
const LARGE_MESSAGE_PREVIEW_LINE_LIMIT: usize = 40;

static MCP_TOOL_CALL_XML_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)<mcp_tool_call[\s\S]*?</mcp_tool_call>")
        .expect("valid MCP tool call XML regex")
});

#[derive(Debug, Clone)]
struct McpToolCallPreviewInfo {
    call_id: Option<String>,
    tool_name: Option<String>,
    payload_len: usize,
}

fn line_count(content: &str) -> usize {
    if content.is_empty() {
        1
    } else {
        content.as_bytes().iter().filter(|&&byte| byte == b'\n').count() + 1
    }
}

fn char_count(content: &str) -> usize {
    content.chars().count()
}

fn content_hash(content: &str) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(content.as_bytes())))
}

fn slice_content_preview(content: &str) -> String {
    content
        .split('\n')
        .take(LARGE_MESSAGE_PREVIEW_LINE_LIMIT)
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .take(LARGE_MESSAGE_PREVIEW_CHAR_LIMIT)
        .collect()
}

fn parse_mcp_tool_call_preview_info(segment_body: &str, segment_len: usize) -> McpToolCallPreviewInfo {
    let Ok(parsed) = serde_json::from_str::<Value>(segment_body.trim()) else {
        return McpToolCallPreviewInfo {
            call_id: None,
            tool_name: None,
            payload_len: segment_len,
        };
    };

    let payload_len = parsed
        .get("parameters")
        .map(|parameters| {
            parameters
                .as_str()
                .map(char_count)
                .unwrap_or_else(|| char_count(&parameters.to_string()))
        })
        .unwrap_or(segment_len);
    let call_id = parsed.get("call_id").and_then(|value| {
        value
            .as_str()
            .map(ToOwned::to_owned)
            .or_else(|| value.as_i64().map(|id| id.to_string()))
    });
    let tool_name = parsed
        .get("tool_name")
        .or_else(|| parsed.get("name"))
        .and_then(|value| value.as_str())
        .map(ToOwned::to_owned);

    McpToolCallPreviewInfo {
        call_id,
        tool_name,
        payload_len,
    }
}

fn collect_mcp_tool_call_preview_info(content: &str) -> Vec<McpToolCallPreviewInfo> {
    let mut infos = Vec::new();

    for capture in mcp_tool_comments::COMMENTS.captures_iter(content) {
        infos.push(parse_mcp_tool_call_preview_info(&capture[2], char_count(&capture[0])));
    }

    for segment in MCP_TOOL_CALL_XML_RE.find_iter(content) {
        infos.push(McpToolCallPreviewInfo {
            call_id: None,
            tool_name: None,
            payload_len: char_count(segment.as_str()),
        });
    }

    infos
}

pub(crate) fn strip_mcp_tool_call_segments(content: &str) -> String {
    let without_comments = mcp_tool_comments::strip(content);
    MCP_TOOL_CALL_XML_RE
        .replace_all(&without_comments, "")
        .trim()
        .to_string()
}

pub fn build_large_message_preview_metadata(
    message_type: &str,
    content: &str,
) -> Option<LargeMessagePreviewMetadata> {
    if message_type == "tool_result" {
        let line_count = line_count(content);
        let content_len = char_count(content);
        let should_preview =
            content_len > LARGE_TOOL_RESULT_CHAR_THRESHOLD
            || line_count > LARGE_TOOL_RESULT_LINE_THRESHOLD;
        if !should_preview {
            return None;
        }

        return Some(LargeMessagePreviewMetadata {
            line_count,
            payload_char_count: content_len,
            content_hash: content_hash(content),
            reason: "tool_result".to_string(),
            should_preview: true,
            summary: "大型工具结果已折叠".to_string(),
            preview_text: slice_content_preview(content),
        });
    }

    if message_type != "response" {
        return None;
    }
    // A substring's char count can never exceed the outer string's byte length.
    if content.len() < LARGE_MCP_PAYLOAD_CHAR_THRESHOLD {
        return None;
    }
    if !content.contains("MCP_TOOL_CALL") && !content.contains("<mcp_tool_call") {
        return None;
    }

    let largest_payload = collect_mcp_tool_call_preview_info(content)
        .into_iter()
        .max_by_key(|payload| payload.payload_len)?;
    if largest_payload.payload_len < LARGE_MCP_PAYLOAD_CHAR_THRESHOLD {
        return None;
    }

    let line_count = line_count(content);
    let mut summary_parts = vec!["大型 MCP 工具调用已折叠".to_string()];
    if let Some(tool_name) = largest_payload.tool_name.as_deref() {
        summary_parts.push(format!("工具: {}", tool_name));
    }
    if let Some(call_id) = largest_payload.call_id.as_deref() {
        summary_parts.push(format!("Call ID: {}", call_id));
    }
    let summary = summary_parts.join(" · ");
    let visible_tail = strip_mcp_tool_call_segments(content);
    let mut preview_parts = vec![
        summary.clone(),
        format!(
            "参数约 {} 字符，完整内容可展开查看。",
            largest_payload.payload_len
        ),
    ];
    if !visible_tail.is_empty() {
        preview_parts.push(String::new());
        preview_parts.push(slice_content_preview(&visible_tail));
    }

    Some(LargeMessagePreviewMetadata {
        line_count,
        payload_char_count: largest_payload.payload_len,
        content_hash: content_hash(content),
        reason: "mcp_payload".to_string(),
        should_preview: true,
        summary,
        preview_text: preview_parts.join("\n"),
    })
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ConversationSearchHit {
    pub conversation_id: i64,
    pub conversation_name: String,
    pub assistant_name: String,
    pub message_id: Option<i64>,
    pub message_type: Option<String>,
    pub created_time: DateTime<Utc>,
    pub snippet: String,
    pub hit_type: String, // title | summary | message
}

/// 处理消息版本管理的纯函数 - 这是核心业务逻辑
/// 输入原始消息列表，返回经过版本管理处理的最终消息列表
///
/// 注意：parent_id 已不再写入（始终为 None），版本管理完全通过
/// generation_group_id / parent_group_id 在前端 useMessageGroups.ts 中实现。
/// 此函数仅按时间排序并保证 reasoning 排在 response 之前。
pub fn process_message_versions(message_details: Vec<MessageDetail>) -> Vec<MessageDetail> {
    let mut final_messages = message_details;
    let mut group_sort_info: HashMap<(i64, String), (i64, bool, bool)> = HashMap::new();

    for message in &final_messages {
        let Some(group_id) = &message.generation_group_id else {
            continue;
        };
        let info = group_sort_info
            .entry((message_order_value(message), group_id.clone()))
            .or_insert((message.id, false, false));
        info.0 = info.0.min(message.id);
        match message.message_type.as_str() {
            "reasoning" => info.1 = true,
            "response" => info.2 = true,
            _ => {}
        }
    }

    let sort_keys: HashMap<i64, (i64, i64, i64, i64)> = final_messages
        .iter()
        .map(|message| {
            let time = message_order_value(message);
            let paired_group_info = message
                .generation_group_id
                .as_ref()
                .and_then(|group_id| group_sort_info.get(&(time, group_id.clone())))
                .filter(|(_, has_reasoning, has_response)| *has_reasoning && *has_response);

            let (group_order, type_rank) =
                if let Some((group_min_id, _, _)) = paired_group_info {
                    let rank = match message.message_type.as_str() {
                        "reasoning" => 0,
                        "response" => 1,
                        _ => 2,
                    };
                    (*group_min_id, rank)
                } else {
                    (message.id, 0)
                };

            (message.id, (time, group_order, type_rank, message.id))
        })
        .collect();

    // 按消息时间顺序排序。只有在同一 generation_group_id 且时间完全相同的情况下，
    // 才用 reasoning -> response 作为兜底 tie-break，避免跨轮次按类型扎堆。
    final_messages.sort_by_key(|message| {
        sort_keys
            .get(&message.id)
            .copied()
            .unwrap_or_else(|| (message_order_value(message), message.id, 0, message.id))
    });
    final_messages
}

fn message_order_value(message: &MessageDetail) -> i64 {
    message.created_time.timestamp_millis()
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ConversationResult {
    pub id: i64,
    pub name: String,
    pub assistant_id: i64,
    pub assistant_name: String,
    pub created_time: DateTime<Utc>,
    pub updated_time: DateTime<Utc>,
    pub conversation_kind: String,
    pub parent_butler_conversation_id: Option<i64>,
    pub source_task_title: Option<String>,
    pub is_hidden_from_normal_chat_list: bool,
    pub channel_source: Option<String>,
    pub butler_task_status: Option<String>,
    pub butler_task_summary: Option<String>,
    pub butler_task_finalized_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ConversationWithMessages {
    pub conversation: ConversationResult,
    pub messages: Vec<MessageDetail>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct CreateConversationResponse {
    pub conversation_id: i64,
    pub user_message_id: Option<i64>,
    pub system_message_id: Option<i64>,
}

fn to_conversation_result(
    conversation: &crate::db::conversation_db::Conversation,
    assistant_name: String,
) -> ConversationResult {
    ConversationResult {
        id: conversation.id,
        name: conversation.name.clone(),
        assistant_id: conversation.assistant_id.unwrap_or(0),
        assistant_name,
        created_time: conversation.created_time,
        updated_time: conversation.updated_time,
        conversation_kind: conversation.conversation_kind.clone(),
        parent_butler_conversation_id: conversation.parent_butler_conversation_id,
        source_task_title: conversation.source_task_title.clone(),
        is_hidden_from_normal_chat_list: conversation.is_hidden_from_normal_chat_list,
        channel_source: conversation.channel_source.clone(),
        butler_task_status: conversation.butler_task_status.clone(),
        butler_task_summary: conversation.butler_task_summary.clone(),
        butler_task_finalized_at: conversation.butler_task_finalized_at,
    }
}

#[tauri::command]
pub async fn create_conversation_with_messages(
    app_handle: tauri::AppHandle,
    name_cache_state: tauri::State<'_, NameCacheState>,
    assistant_id: i64,
    system_prompt: Option<String>,
    user_message: Option<String>,
    conversation_name: Option<String>,
) -> Result<CreateConversationResponse, AppError> {
    let _admission = crate::api::assistant_api::type_switch::admit(assistant_id)?;
    // 验证 assistant 是否存在
    let assistant_db =
        crate::db::assistant_db::AssistantDatabase::new(&app_handle).map_err(AppError::from)?;
    let assistant = assistant_db
        .get_assistant(assistant_id)
        .map_err(|e| AppError::DatabaseError(format!("Failed to get assistant: {}", e)))?;

    // 从助手配置中获取模型信息
    let assistant_models = assistant_db
        .get_assistant_model(assistant_id)
        .map_err(|e| AppError::DatabaseError(format!("Failed to get assistant models: {}", e)))?;

    // 使用第一个模型，如果没有模型则使用默认值
    let (model_id, model_code) = if let Some(first_model) = assistant_models.first() {
        (first_model.provider_id, first_model.model_code.clone())
    } else {
        (1i64, "default".to_string()) // 默认值
    };

    // 构建消息列表
    let mut messages = Vec::new();
    let mut system_message_id = None;
    let mut user_message_id = None;

    // 添加系统消息（如果提供）
    if let Some(system_prompt) = system_prompt {
        if !system_prompt.trim().is_empty() {
            messages.push(("system".to_string(), system_prompt, Vec::new()));
        }
    }

    // 添加用户消息（如果提供）
    if let Some(user_message) = user_message {
        if !user_message.trim().is_empty() {
            messages.push(("user".to_string(), user_message, Vec::new()));
        }
    }

    // 使用现有的 init_conversation 逻辑
    let (mut conversation, created_messages) = crate::api::ai::conversation::init_conversation(
        &app_handle,
        assistant_id,
        model_id,
        model_code,
        &messages,
        None,
    )?;

    // 更新对话名称（如果提供）
    if let Some(name) = conversation_name {
        if !name.trim().is_empty() {
            conversation.name = name;
            let db = ConversationDatabase::new(&app_handle).map_err(AppError::from)?;
            db.conversation_repo().unwrap().update(&conversation).map_err(AppError::from)?;
        }
    }

    // 获取消息ID
    if created_messages.len() >= 1
        && messages.get(0).map(|(t, _, _)| t) == Some(&"system".to_string())
    {
        system_message_id = Some(created_messages[0].id);
        if created_messages.len() >= 2 {
            user_message_id = Some(created_messages[1].id);
        }
    } else if created_messages.len() >= 1 {
        user_message_id = Some(created_messages[0].id);
    }

    // 发送事件通知前端更新
    let _ = app_handle.emit("conversation_created", conversation.id);
    crate::sync::schedule_sync_after_local_change(&app_handle);

    // 更新助手名称缓存（确保UI显示正确）
    let mut assistant_name_cache = name_cache_state.assistant_names.lock().await;
    assistant_name_cache.insert(assistant_id, assistant.name.clone());

    Ok(CreateConversationResponse {
        conversation_id: conversation.id,
        user_message_id,
        system_message_id,
    })
}

#[tauri::command]
pub async fn list_conversations(
    app_handle: tauri::AppHandle,
    name_cache_state: tauri::State<'_, NameCacheState>,
    page: u32,
    page_size: u32,
) -> Result<Vec<ConversationResult>, AppError> {
    let db = ConversationDatabase::new(&app_handle).map_err(AppError::from)?;

    let conversations = db
        .conversation_repo()
        .map_err(AppError::from)?
        .list(page, page_size)
        .map_err(AppError::from)?;
    let assistant_name_cache = name_cache_state.assistant_names.lock().await;
    Ok(build_conversation_list_results(&conversations, &assistant_name_cache))
}

pub(crate) fn build_conversation_list_results(
    conversations: &[crate::db::conversation_db::Conversation],
    assistant_names: &HashMap<i64, String>,
) -> Vec<ConversationResult> {
    conversations
        .iter()
        .map(|conversation| {
            // Historical conversations remain readable after their assistant
            // is removed or its optional sync reference cannot be resolved.
            let assistant_name = conversation
                .assistant_id
                .and_then(|id| assistant_names.get(&id))
                .cloned()
                .unwrap_or_else(|| "未知".to_string());
            to_conversation_result(conversation, assistant_name)
        })
        .collect()
}

#[tauri::command]
pub fn conversation_exists(app_handle: tauri::AppHandle, conversation_id: i64) -> Result<bool, String> {
    let db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    db.conversation_repo().map_err(|e| e.to_string())?.read(conversation_id)
        .map(|row| row.is_some()).map_err(|e| e.to_string())
}

pub(crate) fn build_message_details(messages: Vec<(Message, Option<MessageAttachment>)>, butler: bool) -> Vec<MessageDetail> {
    let mut grouped: HashMap<i64, (Message, Vec<MessageAttachment>)> = HashMap::with_capacity(messages.len());
    for (message, attachment) in messages {
        let (_, attachments) = grouped.entry(message.id).or_insert_with(|| (message, Vec::new()));
        if let Some(att) = attachment {
            attachments.push(att);
        }
    }
    grouped.into_values().map(|(row, files)| message_detail(row, files, butler)).collect()
}

pub(crate) fn message_detail(message: Message, attachment_list: Vec<MessageAttachment>, butler: bool) -> MessageDetail {
    let large_message_preview = build_large_message_preview_metadata(
        &message.message_type,
        &message.content,
    );
    MessageDetail {
        butler_final_text: if butler
            && matches!(message.message_type.as_str(), "response" | "assistant") && message.finish_time.is_some() {
            crate::db::butler_execution::agent_final_text(&message.content, message.metadata_json.as_deref())
        } else { None },
        id: message.id,
        parent_id: message.parent_id,
        conversation_id: message.conversation_id,
        message_type: message.message_type,
        content: message.content,
        llm_model_id: message.llm_model_id,
        created_time: message.created_time,
        start_time: message.start_time,
        finish_time: message.finish_time,
        token_count: message.token_count,
        input_token_count: message.input_token_count,
        output_token_count: message.output_token_count,
        generation_group_id: message.generation_group_id,
        parent_group_id: message.parent_group_id,
        tool_calls_json: message.tool_calls_json,
        // Views get a compacted projection; the stored record stays complete (see activity_payload).
        metadata_json: crate::api::ai::activity_payload::compact_metadata_for_view(message.metadata_json),
        first_token_time: message.first_token_time,
        ttft_ms: message.ttft_ms,
        attachment_list,
        regenerate: Vec::new(),
        large_message_preview,
    }
}

#[tauri::command]
pub async fn get_conversation_message(
    app_handle: tauri::AppHandle, conversation_id: i64, message_id: i64,
) -> Result<Option<MessageDetail>, AppError> {
    let db = ConversationDatabase::new(&app_handle)?;
    let butler = db.conversation_repo()?.read(conversation_id)?
        .is_some_and(|c| c.conversation_kind.starts_with("butler"));
    let rows = db.message_repo()?.query_conversation_messages(conversation_id, Some(message_id))?;
    Ok(build_message_details(rows, butler).pop())
}

/// The stored agent activity for a detail view. Conversation snapshots only carry a
/// compacted projection of large execution records.
#[tauri::command]
pub async fn get_agent_activity_detail(
    app_handle: tauri::AppHandle, message_id: i64, item_id: String,
) -> Result<Option<serde_json::Value>, String> {
    tokio::task::spawn_blocking(move || {
        let db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let message = db.message_repo().map_err(|e| e.to_string())?
            .read(message_id).map_err(|e| e.to_string())?
            .ok_or_else(|| format!("执行记录所在的消息 {message_id} 不存在"))?;
        let Some(metadata) = message.metadata_json.as_deref() else { return Ok(None) };
        crate::api::ai::activity_payload::find_activity_detail(message_id, metadata, &item_id)
    })
    .await
    .map_err(|e| format!("读取消息 {message_id} 的执行记录详情失败：{e}"))?
}

#[tauri::command]
pub async fn get_conversation_with_messages(
    app_handle: tauri::AppHandle,
    name_cache_state: tauri::State<'_, NameCacheState>,
    conversation_id: i64,
) -> Result<ConversationWithMessages, String> {
    use std::time::Instant;
    let start_time = Instant::now();

    let db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;

    // Offload synchronous SQLite + message assembly to blocking pool and reuse a single connection.
    let (conversation, final_messages, conv_query_duration, msg_query_duration, process_duration, version_duration) =
        tokio::task::spawn_blocking(move || -> Result<_, String> {
            let conv_query_start = Instant::now();
            let conv_repo = db.conversation_repo().map_err(|e| e.to_string())?;
            let conversation = conv_repo
                .read(conversation_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "Conversation not found".to_string())?;
            let conv_query_duration = conv_query_start.elapsed();

            let msg_query_start = Instant::now();
            let msg_repo = crate::db::conversation_db::MessageRepository::new_with_write_lock(
                conv_repo.into_connection(),
                db.write_lock(),
            );
            let messages = msg_repo
                .list_by_conversation_id(conversation_id)
                .map_err(|e| e.to_string())?;
            let msg_query_duration = msg_query_start.elapsed();

            let process_start = Instant::now();
            let message_details = build_message_details(messages, conversation.conversation_kind.starts_with("butler"));
            let process_duration = process_start.elapsed();

            let version_start = Instant::now();
            let final_messages = process_message_versions(message_details);
            let version_duration = version_start.elapsed();

            Ok((conversation, final_messages, conv_query_duration, msg_query_duration, process_duration, version_duration))
        })
        .await
        .map_err(|e| format!("Failed to join conversation query task: {}", e))??;

    println!("[PERF] 查询 conversation 耗时: {:?}", conv_query_duration);
    println!("[PERF] 查询 messages 耗时: {:?}, 消息数量: {}", msg_query_duration, final_messages.len());
    println!("[PERF] 构建 MessageDetail 耗时: {:?}", process_duration);
    println!("[PERF] 处理消息版本管理耗时: {:?}", version_duration);

    let assistant_name_cache = name_cache_state.assistant_names.lock().await;
    let assistant_name = assistant_name_cache
        .get(&conversation.assistant_id.unwrap_or(0))
        .cloned()
        .unwrap_or_else(|| "未知".to_string());

    let total_duration = start_time.elapsed();
    #[cfg(windows)]
    crate::memory_diagnostics::snapshot_ready(conversation_id, &final_messages, total_duration);
    println!("[PERF] get_conversation_with_messages 总耗时: {:?}", total_duration);

    Ok(ConversationWithMessages {
        conversation: to_conversation_result(&conversation, assistant_name),
        messages: final_messages,
    })
}

#[tauri::command]
pub async fn delete_chat_message(
    app_handle: tauri::AppHandle, window: tauri::Window,
    activity: tauri::State<'_, crate::state::activity_state::ConversationActivityManager>,
    conversation_id: i64, message_id: i64,
) -> Result<(), String> {
    if window.label() != "chat_ui" || conversation_id <= 0 || message_id <= 0 {
        return Err("请在普通聊天中删除已保存的消息".into());
    }
    let _turn = super::butler_peer::admit_turn(conversation_id).await;
    if activity.get_runtime_state(conversation_id).await.is_running {
        return Err("正在回复，请结束后再删除消息".into());
    }
    let app = app_handle.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let db = ConversationDatabase::new(&app).map_err(|e| e.to_string())?;
        let conversation = db.conversation_repo().map_err(|e| e.to_string())?
            .read(conversation_id).map_err(|e| e.to_string())?.ok_or("会话不存在")?;
        let owner = conversation.assistant_id.ok_or("会话未绑定助手")?;
        let _guard = super::assistant_api::type_switch::admit(owner).map_err(|e| e.to_string())?;
        let assistant = crate::db::assistant_db::AssistantDatabase::new(&app)
            .and_then(|db| db.get_assistant(owner)).map_err(|e| e.to_string())?;
        if assistant.assistant_type != Some(0) {
            return Err("只有普通助手支持删除消息".into());
        }
        db.with_write_connection(|conn| {
            crate::db::message_deletion::delete(conn, conversation_id, owner, message_id)?;
            Ok(())
        }).map_err(|e| format!("删除会话 {conversation_id} 的消息 {message_id} 失败：{e}"))
    }).await.map_err(|e| e.to_string())??;
    let _ = app_handle.emit("conversation_data_changed", ());
    crate::sync::schedule_sync_after_local_change(&app_handle);
    Ok(())
}

#[tauri::command]
pub fn delete_conversation(
    app_handle: tauri::AppHandle,
    conversation_id: i64,
) -> Result<(), String> {
    delete_conversation_with_cleanup(&app_handle, conversation_id)
}

/// 删除会话的唯一完整路径：界面与 SuperAdmin `conversation.delete` 共用，
/// 保证运行实例、Office 副本、前端列表与同步都随之更新。
pub(crate) fn delete_conversation_with_cleanup(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
) -> Result<(), String> {
    // Agent 对话：释放本地运行实例；ACP 尽力通知 agent 删除其侧 session；
    // Codex / Claude Code 只清理 AIPP 映射，不擅自归档或删除 CLI 侧历史。
    // 失败只记录日志，不影响本地删除。
    crate::api::ai::acp::schedule_acp_session_delete(app_handle, conversation_id);

    let db = ConversationDatabase::new(app_handle).map_err(|e| e.to_string())?;
    db.conversation_repo().map_err(|e| e.to_string())?
        .delete(conversation_id).map_err(|e| e.to_string())?;
    crate::api::office_save::remove_conversation_outputs(app_handle, conversation_id);
    crate::artifacts::workspace::remove_conversation_workspace(app_handle, conversation_id);

    // 发送删除事件通知前端更新列表
    let _ = app_handle.emit("conversation_deleted", conversation_id);
    crate::sync::schedule_sync_after_local_change(app_handle);

    Ok(())
}

#[tauri::command]
pub fn update_conversation(
    app_handle: tauri::AppHandle,
    conversation_id: i64,
    name: String,
) -> Result<(), String> {
    let db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let mut conversation = db
        .conversation_repo()
        .unwrap()
        .read(conversation_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Conversation not found".to_string())?;
    conversation.name = name.clone();
    db.conversation_repo().unwrap().update(&conversation).map_err(|e| e.to_string())?;

    let _ = app_handle.emit("title_change", (conversation_id, name));
    crate::sync::schedule_sync_after_local_change(&app_handle);
    Ok(())
}

#[tauri::command]
pub fn update_message_content(
    app_handle: tauri::AppHandle,
    message_id: i64,
    content: String,
) -> Result<(), String> {
    let db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let conn = db.get_connection().map_err(|e|e.to_string())?;
    let conversation = conn.query_row("SELECT conversation_id FROM message WHERE id=?1",
        [message_id], |row| row.get(0)).map_err(|e|e.to_string())?;
    let _admission = crate::api::assistant_api::type_switch::admit_conversation(&conn, conversation).map_err(|e|e.to_string())?;
    db.message_repo().map_err(|e|e.to_string())?.update_content(message_id, &content).map_err(|e| e.to_string())?;
    crate::sync::schedule_sync_after_local_change(&app_handle);
    Ok(())
}

/// Name strategy when forking a conversation.
#[derive(Debug, Clone, Copy)]
pub enum ForkNameStyle {
    /// `{base} 版本{N}` — user-facing manual fork.
    Version,
    /// `{base} 同步分叉` — sync concurrent-continue auto-fork.
    SyncDivergence,
}

/// Return the historical timestamps for a forked conversation.
///
/// A sync divergence is a historical view of an existing conversation. It
/// must retain the source creation time and use the copied history's last
/// activity, otherwise every recovered fork is sorted as a new conversation.
/// User-created version forks retain the existing "created now" behavior.
pub(crate) fn fork_conversation_timestamps(
    original: &crate::db::conversation_db::Conversation,
    copied_messages: &[Message],
    name_style: ForkNameStyle,
) -> (DateTime<Utc>, DateTime<Utc>) {
    if matches!(name_style, ForkNameStyle::SyncDivergence) {
        let updated_time = copied_messages
            .iter()
            .map(|message| message.created_time)
            .max()
            .unwrap_or(original.created_time);
        (original.created_time, updated_time)
    } else {
        let now = Utc::now();
        (now, now)
    }
}

/// Internal fork used by the Tauri command and by sync auto-fork.
///
/// `fork_at_message_id`:
/// - `Some(id)` — copy messages up to and including that id (must exist).
/// - `None` — create an empty fork (no messages copied).
pub fn fork_conversation_internal(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    fork_at_message_id: Option<i64>,
    name_style: ForkNameStyle,
    schedule_sync: bool,
) -> Result<i64, String> {
    let db = ConversationDatabase::new(app_handle).map_err(|e| e.to_string())?;

    let conversation_repo = db.conversation_repo().unwrap();
    let original_conversation = conversation_repo
        .read(conversation_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Conversation not found".to_string())?;

    let message_repo = db.message_repo().unwrap();
    let all_messages_with_attachments =
        message_repo.list_by_conversation_id(conversation_id).map_err(|e| e.to_string())?;

    let mut attachment_map: HashMap<i64, Vec<MessageAttachment>> = HashMap::new();
    for (message, attachment) in &all_messages_with_attachments {
        if let Some(att) = attachment {
            attachment_map.entry(message.id).or_default().push(att.clone());
        }
    }

    let mut seen_ids = std::collections::HashSet::new();
    let all_messages: Vec<Message> = all_messages_with_attachments
        .iter()
        .filter_map(|(message, _)| {
            if seen_ids.insert(message.id) {
                Some(message.clone())
            } else {
                None
            }
        })
        .collect();

    let messages_to_copy: &[Message] = match fork_at_message_id {
        Some(message_id) => {
            let target_message_index = all_messages
                .iter()
                .position(|m| m.id == message_id)
                .ok_or_else(|| "Message not found".to_string())?;
            &all_messages[..=target_message_index]
        }
        None => &[],
    };

    let new_conversation_name = match name_style {
        ForkNameStyle::Version => {
            let version_pattern = regex::Regex::new(r"版本(\d+)$").unwrap();
            let mut version = 1;
            let base_name = if let Some(captures) = version_pattern.captures(&original_conversation.name)
            {
                version = captures.get(1).unwrap().as_str().parse::<i32>().unwrap_or(1) + 1;
                version_pattern
                    .replace(&original_conversation.name, "")
                    .trim()
                    .to_string()
            } else {
                original_conversation.name.clone()
            };
            format!("{} 版本{}", base_name, version)
        }
        ForkNameStyle::SyncDivergence => {
            let base = original_conversation
                .name
                .trim_end_matches(" 同步分叉")
                .trim()
                .to_string();
            format!("{} 同步分叉", base)
        }
    };

    let (fork_created_time, fork_updated_time) =
        fork_conversation_timestamps(&original_conversation, messages_to_copy, name_style);
    let preserve_message_history = matches!(name_style, ForkNameStyle::SyncDivergence);
    let new_conversation = crate::db::conversation_db::Conversation {
        id: 0,
        name: new_conversation_name,
        assistant_id: original_conversation.assistant_id,
        created_time: fork_created_time,
        updated_time: fork_updated_time,
        conversation_kind: "normal".to_string(),
        parent_butler_conversation_id: None,
        source_task_title: match name_style {
            ForkNameStyle::SyncDivergence => Some("sync_fork:concurrent_continue".to_string()),
            ForkNameStyle::Version => None,
        },
        is_hidden_from_normal_chat_list: false,
        channel_source: original_conversation.channel_source.clone(),
        butler_task_status: None,
        butler_task_summary: None,
        butler_task_finalized_at: None,
    };

    let created_conversation =
        conversation_repo.create(&new_conversation).map_err(|e| e.to_string())?;

    let attachment_repo = db.attachment_repo().map_err(|e| e.to_string())?;

    for message in messages_to_copy {
        let old_message_id = message.id;

        let mut new_message = message.clone();
        new_message.id = 0;
        new_message.conversation_id = created_conversation.id;
        if !preserve_message_history {
            new_message.created_time = chrono::Utc::now();
        }

        let created_message = message_repo.create(&new_message).map_err(|e| e.to_string())?;

        if let Some(attachments) = attachment_map.get(&old_message_id) {
            for attachment in attachments {
                let mut new_attachment = attachment.clone();
                new_attachment.id = 0;
                new_attachment.message_id = created_message.id;
                attachment_repo.create(&new_attachment).map_err(|e| e.to_string())?;
            }
        }
    }

    if schedule_sync {
        crate::sync::schedule_sync_after_local_change(app_handle);
    }
    Ok(created_conversation.id)
}

#[tauri::command]
pub async fn fork_conversation(
    app_handle: tauri::AppHandle,
    conversation_id: i64,
    message_id: i64,
) -> Result<i64, String> {
    let conn = ConversationDatabase::new(&app_handle).and_then(|db|db.get_connection()).map_err(|e|e.to_string())?;
    let _admission = crate::api::assistant_api::type_switch::admit_conversation(&conn, conversation_id).map_err(|e|e.to_string())?;
    fork_conversation_internal(
        &app_handle,
        conversation_id,
        Some(message_id),
        ForkNameStyle::Version,
        true,
    )
}

#[tauri::command]
pub async fn create_message(
    app_handle: tauri::AppHandle,
    markdown_text: String,
    conversation_id: i64,
) -> Result<crate::db::conversation_db::Message, String> {
    use crate::db::conversation_db::{ConversationDatabase, Message, Repository};
    use chrono::Utc;

    let db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let repo = db.message_repo().map_err(|e| e.to_string())?;

    let conn = db.get_connection().map_err(|e|e.to_string())?;
    let _admission = crate::api::assistant_api::type_switch::admit_conversation(&conn, conversation_id).map_err(|e|e.to_string())?;
    let current_time = Utc::now();

    // Create new assistant message (not user message)
    let new_message = Message {
        id: 0, // Will be set by database
        parent_id: None,
        conversation_id,
        message_type: "assistant".to_string(), // Create assistant message for plugin responses
        content: markdown_text,
        llm_model_id: None,
        llm_model_name: None,
        created_time: current_time,
        start_time: Some(current_time),
        finish_time: Some(current_time), // Mark as completed immediately
        token_count: 0,
        input_token_count: 0,
        output_token_count: 0,
        generation_group_id: None,
        parent_group_id: None,
        tool_calls_json: None,
        metadata_json: None,
        first_token_time: None,
        ttft_ms: None,
    };

    let created_message = repo.create(&new_message).map_err(|e| e.to_string())?;
    crate::sync::schedule_sync_after_local_change(&app_handle);
    Ok(created_message)
}

#[tauri::command]
pub async fn update_assistant_message(
    app_handle: tauri::AppHandle,
    message_id: i64,
    markdown_text: String,
) -> Result<(), String> {
    use crate::db::conversation_db::{ConversationDatabase, Repository};

    let db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let repo = db.message_repo().map_err(|e| e.to_string())?;

    // First, verify the message exists and is an assistant message
    let existing_message = repo.read(message_id).map_err(|e| e.to_string())?;

    match existing_message {
        Some(message) => {
            let conn = db.get_connection().map_err(|e|e.to_string())?;
            let _admission = crate::api::assistant_api::type_switch::admit_conversation(&conn, message.conversation_id).map_err(|e|e.to_string())?;
            // Only allow updating assistant messages
            if message.message_type != "assistant" {
                return Err(format!(
                    "Cannot update {} message. Only assistant messages can be updated.",
                    message.message_type
                ));
            }

            // Update message content
            repo.update_content(message_id, &markdown_text).map_err(|e| e.to_string())?;

            // Update finish time to mark when the update was completed
            repo.update_finish_time(message_id).map_err(|e| e.to_string())?;

            crate::sync::schedule_sync_after_local_change(&app_handle);
            Ok(())
        }
        None => Err(format!("Message with ID {} not found", message_id)),
    }
}

#[tauri::command]
pub async fn search_conversations(
    app_handle: tauri::AppHandle,
    name_cache_state: tauri::State<'_, NameCacheState>,
    query: String,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<ConversationSearchHit>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let assistant_name_cache = name_cache_state.assistant_names.lock().await.clone();
    let db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let conn = db.get_connection().map_err(|e| e.to_string())?;
    let search_value = format!("%{}%", trimmed);
    let max_rows = limit.unwrap_or(50).min(200);
    let offset_rows = offset.unwrap_or(0);

    let message_text = crate::utils::turn_context::visible_sql("m.content");
    let mut stmt = conn
        .prepare(&format!(
            "SELECT c.id, c.name, c.assistant_id, c.created_time, \
                NULL as message_id, NULL as message_type, c.created_time as hit_time, \
                c.name as hit_text, 'title' as hit_type \
             FROM conversation c \
             WHERE c.name LIKE ?1 COLLATE NOCASE \
                AND COALESCE(c.is_hidden_from_normal_chat_list, 0) = 0 \
                AND COALESCE(c.conversation_kind, 'normal') NOT IN ('butler_main', 'butler_task') \
             UNION ALL \
             SELECT c.id, c.name, c.assistant_id, c.created_time, \
                 NULL as message_id, NULL as message_type, cs.created_time as hit_time, \
                 cs.summary as hit_text, 'summary' as hit_type \
               FROM conversation_summary cs \
               JOIN conversation c ON cs.conversation_id = c.id \
               WHERE cs.summary LIKE ?1 COLLATE NOCASE \
                 AND COALESCE(c.is_hidden_from_normal_chat_list, 0) = 0 \
                 AND COALESCE(c.conversation_kind, 'normal') NOT IN ('butler_main', 'butler_task') \
             UNION ALL \
             SELECT c.id, c.name, c.assistant_id, c.created_time, \
                  m.id as message_id, m.message_type, m.created_time as hit_time, \
                  {message_text} as hit_text, 'message' as hit_type \
               FROM message m \
               JOIN conversation c ON m.conversation_id = c.id \
               WHERE {message_text} LIKE ?1 COLLATE NOCASE \
                 AND COALESCE(c.is_hidden_from_normal_chat_list, 0) = 0 \
                 AND COALESCE(c.conversation_kind, 'normal') NOT IN ('butler_main', 'butler_task') \
               ORDER BY hit_time DESC \
               LIMIT ?2 OFFSET ?3",
        ))
        .map_err(|e| e.to_string())?;

    let rows = stmt
        .query_map(params![search_value.clone(), max_rows, offset_rows], |row| {
            let assistant_id: Option<i64> = row.get(2)?;
            let assistant_name = assistant_id
                .and_then(|id| assistant_name_cache.get(&id).cloned())
                .unwrap_or_else(|| "未知".to_string());

            let message_id: Option<i64> = row.get(4)?;
            let message_type: Option<String> = row.get(5)?;
            let hit_time: DateTime<Utc> = row.get(6)?;
            let hit_text: String = row.get(7)?;
            let hit_type: String = row.get(8)?;

            let conversation_id: i64 = row.get(0)?;
            let conversation_name: String = row.get(1)?;
            let _conversation_created_time: DateTime<Utc> = row.get(3)?;
            let snippet = build_snippet(&hit_text, trimmed, 120);

            Ok(ConversationSearchHit {
                conversation_id,
                conversation_name,
                assistant_name,
                message_id,
                message_type,
                created_time: hit_time,
                snippet,
                hit_type,
            })
        })
        .map_err(|e| e.to_string())?;

    let mut hits: Vec<ConversationSearchHit> = Vec::new();
    for hit in rows {
        if let Ok(hit) = hit {
            hits.push(hit);
        }
    }

    Ok(hits)
}

pub(crate) fn build_snippet(text: &str, query: &str, max_len: usize) -> String {
    if text.is_empty() {
        return String::new();
    }

    let escaped_query = regex::escape(query);
    if let Ok(re) = regex::RegexBuilder::new(&escaped_query).case_insensitive(true).build() {
        if let Some(mat) = re.find(text) {
            let start_chars = text[..mat.start()].chars().count();
            let end_chars = text[..mat.end()].chars().count();
            let total_chars = text.chars().count();
            let snippet_start = start_chars.saturating_sub(40);
            let snippet_end = (end_chars + 40).min(total_chars);
            let mut snippet = slice_by_chars(text, snippet_start, snippet_end);
            if snippet_start > 0 {
                snippet = format!("...{}", snippet);
            }
            if snippet_end < total_chars {
                snippet.push_str("...");
            }
            return truncate_chars(&snippet, max_len);
        }
    }

    truncate_chars(text, max_len)
}

fn slice_by_chars(text: &str, start: usize, end: usize) -> String {
    if start >= end {
        return String::new();
    }
    text.chars().skip(start).take(end - start).collect()
}

fn truncate_chars(text: &str, max_len: usize) -> String {
    if max_len == 0 {
        return String::new();
    }
    let total_chars = text.chars().count();
    if total_chars <= max_len {
        return text.to_string();
    }
    let mut snippet = text.chars().take(max_len).collect::<String>();
    snippet.push_str("...");
    snippet
}
