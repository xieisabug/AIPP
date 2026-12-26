use super::assistant_api::AssistantDetail;
use crate::api::ai::chat::{
    extract_assistant_from_message, handle_non_stream_chat as ai_handle_non_stream_chat,
    handle_stream_chat as ai_handle_stream_chat,
};
#[cfg(test)]
use crate::api::ai::claude_sdk::is_claude_code_provider;
use crate::api::ai::config::{
    apply_anthropic_prompt_cache_breakpoints, get_network_proxy_from_config,
    get_openai_prompt_cache_key_enabled, get_openai_responses_stateful_enabled,
    get_request_timeout_from_config, should_use_openai_responses_features, ChatConfig,
    ConfigBuilder, OpenAiCacheContext,
};
use crate::api::ai::context_manager::{self, budget::ContextBudget, summarizer::SummaryRole, CompactionContext};
use crate::api::ai::conversation::{
    build_chat_request_from_messages, build_message_list_with_metadata_from_db,
    filter_messages_for_parent_group, init_conversation, select_responses_stateful_request,
    BranchSelection, ChatRequestBuildResult, ToolCallStrategy, ToolConfig,
};
use crate::api::ai::events::{
    ActivityFocus, ConversationEvent, ConversationRuntimeState, ConversationShineState,
    MessageAddEvent, MessageUpdateEvent,
};
use crate::api::ai::title::{generate_title, maybe_generate_title_from_conversation_if_needed};
use crate::api::ai::types::{AiRequest, AiResponse, McpOverrideConfig};
use crate::api::assistant_api::{get_assistant, visible_assistants};
use crate::api::butler_api::{is_butler_system_assistant_name, mark_butler_task_cancelled};

use crate::api::genai_client;
use crate::db::conversation_db::{AttachmentType, Repository};
use crate::db::conversation_db::{
    ConversationDatabase, Message, MessageAttachment, QueuedConversationMessage,
};
use crate::db::llm_db::{LLMDatabase, ModelRequestError};
use crate::db::mcp_db::MCPDatabase;
use crate::errors::AppError;
use crate::feishu::maybe_schedule_butler_feishu_relay_for_aipp_turn;
use crate::mcp::execution_api::cancel_mcp_tool_calls_by_conversation;
use crate::mcp::{collect_mcp_info_for_conversation, format_mcp_prompt, MCPInfoForAssistant};
use crate::plugin::hook_bus::PluginHookBus;
use crate::skills::{
    build_active_skill_attachments, collect_skills_info_for_assistant_with_additions,
    compose_user_message_with_active_skills, format_skills_prompt,
};
use crate::slash::parse_slash_prompt;
use crate::state::activity_state::ConversationActivityManager;
use crate::state::message_token::MessageTokenManager;
use crate::template_engine::build_template_engine;
use crate::utils::window_utils::send_conversation_event_to_chat_windows;
use crate::{AcpSessionState, AppState, FeatureConfigState};
use anyhow::Context;
use genai::chat::Tool;
use std::collections::HashMap;
use tauri::Emitter;
use tauri::Manager;
use tauri::State;
use tracing::{debug, error, info, instrument, warn};

pub(crate) mod native_queue;
pub mod deepseek_web;

const QUEUE_KIND_NORMAL: &str = "normal";
const QUEUE_KIND_INTERRUPT: &str = "interrupt";

pub(crate) fn parse_agent_model_override(value: &str) -> Option<(&str, i64)> {
    let (model, provider_id) = value.split_once("%%")?;
    let provider_id = provider_id.parse::<i64>().ok().filter(|id| *id > 0)?;
    let model = model.trim();
    (!model.is_empty()).then_some((model, provider_id))
}

/// 计算字符串的简短 hash（用于确保唯一性）
fn short_hash(s: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    s.hash(&mut hasher);
    // 取 hash 的前 8 位十六进制
    format!("{:08x}", hasher.finish() as u32)
}

/// 将字符串清理为符合 OpenAI 工具名称规范的格式
/// OpenAI 要求工具名称匹配正则表达式: ^[a-zA-Z0-9_\.-]+$
/// 即只能包含字母、数字、下划线、点号和连字符
///
/// 当清理后的名称为空或太短时，会附加原始字符串的 hash 以确保唯一性
pub fn sanitize_tool_name(name: &str) -> String {
    let sanitized: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-' {
                c
            } else {
                // 将不允许的字符替换为下划线
                '_'
            }
        })
        .collect::<String>()
        // 去除连续的下划线
        .split('_')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("_");

    // 如果清理后的名称为空或太短（少于2个字符），附加 hash 以确保唯一性
    if sanitized.len() < 2 {
        if sanitized.is_empty() {
            format!("h{}", short_hash(name))
        } else {
            format!("{}_{}", sanitized, short_hash(name))
        }
    } else {
        sanitized
    }
}

/// 构建符合 API 规范的工具名称
/// 格式: {server_name}__{tool_name}
///
/// 注意：此函数会对服务器名称和工具名称进行清理，
/// 当原始名称包含大量非法字符（如中文）时，会使用 hash 确保唯一性
pub fn build_tool_name(server_name: &str, tool_name: &str) -> String {
    format!("{}__{}", sanitize_tool_name(server_name), sanitize_tool_name(tool_name))
}

fn enforce_butler_mcp_override(
    assistant_name: &str,
    override_mcp_config: Option<McpOverrideConfig>,
) -> Option<McpOverrideConfig> {
    if is_butler_system_assistant_name(assistant_name) {
        let mut enforced = override_mcp_config.unwrap_or(McpOverrideConfig {
            initial_review_mode: None,
            all_tool_auto_run: None,
            tool_auto_run: None,
            use_native_toolcall: None,
            tool_call_timeout: None,
        });
        enforced.all_tool_auto_run = Some(true);
        enforced.use_native_toolcall = Some(true);
        Some(enforced)
    } else {
        override_mcp_config
    }
}

#[cfg(test)]
mod butler_mcp_override_tests {
    use super::enforce_butler_mcp_override;
    use crate::api::ai::types::McpOverrideConfig;
    use crate::api::butler_api::BUTLER_SYSTEM_ASSISTANT_NAME;

    #[test]
    fn butler_override_enables_native_toolcall_and_auto_run() {
        let enforced = enforce_butler_mcp_override(BUTLER_SYSTEM_ASSISTANT_NAME, None)
            .expect("Butler assistant should always receive an override");

        assert_eq!(enforced.all_tool_auto_run, Some(true));
        assert_eq!(enforced.use_native_toolcall, Some(true));
    }

    #[test]
    fn non_butler_override_is_left_unchanged() {
        let original = McpOverrideConfig {
            initial_review_mode: None,
            all_tool_auto_run: Some(false),
            tool_auto_run: None,
            use_native_toolcall: Some(false),
            tool_call_timeout: Some(15_000),
        };

        let preserved = enforce_butler_mcp_override("普通助手", Some(original.clone()))
            .expect("Existing override should be preserved for non-Butler assistants");

        assert_eq!(preserved.all_tool_auto_run, original.all_tool_auto_run);
        assert_eq!(preserved.use_native_toolcall, original.use_native_toolcall);
        assert_eq!(preserved.tool_call_timeout, original.tool_call_timeout);
    }
}

/// 解析 ask_ai 本次要用的模型：覆盖模型优先，否则用助手默认模型。
/// 失败时返回给用户看的中文说明；不做任何回退选模。
fn resolve_ask_model_detail(
    llm_db: &LLMDatabase,
    override_model_id: Option<&str>,
    assistant_detail: &AssistantDetail,
) -> Result<crate::db::llm_db::ModelDetail, String> {
    if let Some(override_model_id) = override_model_id {
        info!(override_model_id, "using override model id");
        let (model_code, provider_id) = parse_override_model_id(override_model_id)?;
        return llm_db.get_model_for_request(&provider_id, &model_code).map_err(|error| {
            describe_model_lookup_failure(provider_id, &model_code, true, &error)
        });
    }
    let Some(assistant_model) = assistant_detail.model.first() else {
        return Err(NO_MODEL_CONFIGURED_MESSAGE.to_string());
    };
    let provider_id = assistant_model.provider_id;
    let model_code = assistant_model.model_code.clone();
    if is_unconfigured_assistant_model(provider_id, &model_code) {
        return Err(NO_MODEL_CONFIGURED_MESSAGE.to_string());
    }
    llm_db
        .get_model_for_request(&provider_id, &model_code)
        .map_err(|error| describe_model_lookup_failure(provider_id, &model_code, false, &error))
}

pub(crate) const NO_MODEL_CONFIGURED_MESSAGE: &str =
    "当前助手尚未配置模型，请先在「设置 → 模型提供商」中添加模型，并在「个人助手」中为该助手选择模型后重试。";

/// 新建助手时写入的占位模型是 provider_id = 0、model_code = ""，表示「未配置」。
fn is_unconfigured_assistant_model(provider_id: i64, model_code: &str) -> bool {
    provider_id <= 0 || model_code.trim().is_empty()
}

fn parse_override_model_id(override_model_id: &str) -> Result<(String, i64), String> {
    let parts: Vec<&str> = override_model_id.split("%%").collect();
    if parts.len() != 2 || parts[0].trim().is_empty() {
        return Err(format!("所选模型 ID「{override_model_id}」格式无效，请重新选择模型后重试。"));
    }
    let provider_id = parts[1]
        .parse::<i64>()
        .map_err(|_| format!("所选模型 ID「{override_model_id}」中的提供商 ID 无效，请重新选择模型后重试。"))?;
    Ok((parts[0].to_string(), provider_id))
}

fn describe_model_lookup_failure(
    provider_id: i64,
    model_code: &str,
    is_override: bool,
    error: &ModelRequestError,
) -> String {
    let subject = if is_override { "所选模型" } else { "当前助手配置的模型" };
    match error {
        ModelRequestError::Disabled { .. } => error.to_string(),
        ModelRequestError::Lookup(rusqlite::Error::QueryReturnedNoRows) => format!(
            "{subject}「{model_code}」（提供商 ID {provider_id}）不存在或已被删除，请在「个人助手」中为该助手重新选择模型后重试。"
        ),
        other => format!("读取{subject}「{model_code}」（提供商 ID {provider_id}）失败：{other}"),
    }
}

/// 模型请求开始前的失败：写入一条 error 消息，通知所有聊天窗口，并结束对话的活动状态。
async fn report_pre_request_error_in_conversation(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    error_text: &str,
) {
    record_request_error(app_handle, conversation_id, error_text);
    if let Some(manager) = app_handle.try_state::<ConversationActivityManager>() {
        manager.clear_focus(app_handle, conversation_id).await;
    }
}

fn record_request_error(app_handle: &tauri::AppHandle, conversation_id: i64, error_text: &str) {
    let now = chrono::Utc::now();
    let notification = match add_message(
        app_handle,
        None,
        conversation_id,
        "error".to_string(),
        error_text.to_string(),
        None,
        None,
        Some(now),
        Some(now),
        0,
        None,
        None,
    ) {
        Ok(message) => {
            send_conversation_event_to_chat_windows(
                app_handle,
                conversation_id,
                ConversationEvent {
                    r#type: "message_add".to_string(),
                    data: serde_json::json!({"message_id": message.id, "message_type": "error"}),
                },
            );
            send_conversation_event_to_chat_windows(
                app_handle,
                conversation_id,
                ConversationEvent {
                    r#type: "message_update".to_string(),
                    data: serde_json::json!({
                        "message_id": message.id, "message_type": "error",
                        "content": error_text, "is_done": true,
                    }),
                },
            );
            error_text.to_string()
        }
        Err(persist_error) => {
            error!(conversation_id, error = %persist_error, "failed to persist pre-request error");
            format!("{error_text}；错误消息写入会话失败：{persist_error}")
        }
    };
    let _ = app_handle.emit(
        crate::api::ai::events::ERROR_NOTIFICATION_EVENT,
        crate::api::ai::events::ErrorNotificationPayload {
            conversation_id: Some(conversation_id),
            error_message: notification,
        },
    );
}

async fn fit_chat_context(
    app_handle: &tauri::AppHandle,
    mut messages: Vec<context_manager::MessageTuple>,
    budget: &ContextBudget,
    token_counts: &[i32],
    context: CompactionContext<'_>,
    mcp_info: &MCPInfoForAssistant,
    native: bool,
) -> Result<context_manager::FitResult, AppError> {
    let conversation_id = context.conversation_id;
    let align_prompt = |messages: &mut [context_manager::MessageTuple]| {
        if let Some(head) = messages.first_mut().filter(|m| m.0 == "system") {
            crate::api::butler_api::refresh_retired_work_guidance(&mut head.1);
            crate::mcp::prompt::align_dynamic_prompt(&mut head.1, mcp_info, native);
        }
    };
    align_prompt(&mut messages);
    let result = async {
        let mut result = context_manager::fit_to_budget_with_compaction(messages, budget, token_counts, context).await?;
        context_commands::refresh_after_compaction(app_handle, conversation_id, &mut result).await?;
        if result.compacted {
            align_prompt(&mut result.messages);
        }
        Ok::<_, AppError>(result)
    }.await;
    if let Err(error) = &result {
        report_pre_request_error_in_conversation(app_handle, conversation_id, &error.to_string()).await;
    }
    result
}

#[cfg(test)]
#[path = "ai_api/ask_model_resolution_tests.rs"]
mod ask_model_resolution_tests;

fn build_prompt_with_attachment_context(prompt: &str, context: &str) -> String {
    if context.trim().is_empty() {
        prompt.to_string()
    } else if prompt.trim().is_empty() {
        context.to_string()
    } else {
        format!("{}\n{}", prompt, context)
    }
}

/// 带 `AppHandle` 的检查点存储包装：在 `ConversationDatabase` 基础上为群成员会话补齐压缩检查点后的群状态快照。
pub(super) struct AppCheckpointStore<'a> {
    pub app: &'a tauri::AppHandle,
    pub db: &'a ConversationDatabase,
}

impl context_manager::persistence::CheckpointStore for AppCheckpointStore<'_> {
    fn ensure_execution(&self, conversation_id: i64, source: Option<i64>) -> Result<(), AppError> {
        self.db.ensure_execution(conversation_id, source)
    }

    fn goal_snapshot(&self, conversation_id: i64) -> Result<Option<String>, AppError> {
        self.db.goal_snapshot(conversation_id)
    }

    fn save_for_goal(
        &self,
        conversation_id: i64,
        header: &str,
        content: &str,
        snapshot: Option<&str>,
    ) -> Result<String, AppError> {
        self.db.save_for_goal(conversation_id, header, content, snapshot)
    }

    fn save(&self, conversation_id: i64, header: &str, content: &str) -> Result<String, AppError> {
        self.db.save(conversation_id, header, content)
    }

    fn memory_snapshot(
        &self,
        conversation_id: i64,
        tail: &[context_manager::MessageTuple],
    ) -> Result<Option<String>, AppError> {
        self.db.memory_snapshot(conversation_id, tail)
    }

    fn group_snapshot(
        &self,
        conversation_id: i64,
        tail: &[context_manager::MessageTuple],
    ) -> Result<Option<String>, AppError> {
        let tail_refs: Vec<(&str, &str)> =
            tail.iter().map(|(kind, content, _)| (kind.as_str(), content.as_str())).collect();
        crate::api::butler_group_runtime::context::checkpoint_group_snapshot(
            self.app,
            self.db,
            conversation_id,
            &tail_refs,
        )
        .map_err(|e| AppError::UnknownError(format!("{e:#}")))
    }

    fn record_summary_usage(
        &self,
        conversation_id: i64,
        model_id: Option<i64>,
        model_name: &str,
        usage: &genai::chat::Usage,
    ) {
        self.db.record_summary_usage(conversation_id, model_id, model_name, usage);
    }
}

/// 这次要发出的历史（消息类型，正文），按时间排列。
/// 与发给模型的历史同一来源（最新分支、压缩后的结果），并尊重原生 Agent `/compact` 记录的边界，
/// 据此判断哪些上下文模型已经看到、不必重复。
pub(crate) fn replay_history_for_context(
    db: &ConversationDatabase,
    conversation_id: i64,
) -> Result<Vec<(String, String)>, AppError> {
    let all_messages = db.message_repo()?.list_by_conversation_id(conversation_id)?;
    let native_compact_after = all_messages
        .iter()
        .find(|(msg, _)| {
            msg.message_type == "system"
                && !crate::api::ai::context_manager::persistence::is_compaction_summary(&msg.content)
        })
        .and_then(|(msg, _)| msg.metadata_json.as_deref())
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .and_then(|val| val.get("native_compact_after").and_then(|v| v.as_i64()));
    let (messages, metadata) =
        build_message_list_with_metadata_from_db(&all_messages, BranchSelection::LatestBranch);
    Ok(messages
        .into_iter()
        .enumerate()
        .filter(|(idx, (kind, _, _))| {
            if kind == "system" {
                return true;
            }
            match native_compact_after {
                Some(cutoff) => metadata.message_ids.get(*idx).copied().unwrap_or(i64::MAX) > cutoff,
                None => true,
            }
        })
        .map(|(_, (kind, content, _))| (kind, content))
        .collect())
}

/// 历史里各条用户消息的附加上下文（按时间排列）。
fn replay_turn_contexts(history: &[(String, String)]) -> Vec<String> {
    history
        .iter()
        .filter(|(kind, _)| kind == "user")
        .filter_map(|(_, content)| crate::utils::turn_context::context(content).map(str::to_owned))
        .collect()
}

/// 这一段（工作记录、近期工作）是否与历史里最近一次附带的完全相同；相同就不重复附带。
fn repeats_last_section(history: &[String], section: &str, tags: &[&str]) -> bool {
    let current = tags.iter().find_map(|tag| crate::utils::turn_context::elements(section, tag).into_iter().next());
    current.is_some() && current == crate::utils::turn_context::last_element(history, tags)
}

/// 组装本轮附加上下文：当前时间、外部渠道/插件前缀、`#` 引用的小工具、工作记录、工作上下文、长期记忆。
/// 群聊成员同日短间隔连续回复时不重复附带 `<current_time>`；
/// 工作记录、近期工作与历史里最近一次相同时不再重复；长期记忆只附带变化（见 butler_memory::turn_block）。
fn build_turn_context(
    app_handle: &tauri::AppHandle,
    conversation_id: Option<i64>,
    caller_prefix: Option<&str>,
    referenced_artifacts: &[String],
    group_turn: Option<i64>,
    goal_conversation: bool,
    work_prefix: Option<&str>,
    memory_text: &str,
    allow_legacy_reply_quote: bool,
    is_native_agent: bool,
) -> Result<Option<String>, AppError> {
    let mut sections: Vec<String> = Vec::new();
    let Some(id) = conversation_id else {
        return Ok(crate::utils::turn_context::wrap(
            caller_prefix.into_iter().map(str::to_owned).chain(referenced_artifacts.iter().cloned()),
        ));
    };
    let db = ConversationDatabase::new(app_handle)?;
    let kind = db.conversation_repo()?.read(id)?.map(|c| c.conversation_kind).unwrap_or_default();
    let butler = crate::mcp::builtin_mcp::templates::is_butler_conversation_kind(&kind);
    let replayed = if butler || goal_conversation || work_prefix.is_some() {
        replay_history_for_context(&db, id)?
    } else {
        Vec::new()
    };
    let history = replay_turn_contexts(&replayed);
    if let Some(time) = crate::api::butler_work::current_time_prefix_for_turn(&kind, chrono::Local::now(), &history) {
        sections.push(time);
    }
    sections.extend(caller_prefix.map(str::to_owned));
    sections.extend(referenced_artifacts.iter().cloned());
    if let Some(turn) = group_turn {
        let mut conn = db.get_connection()?;
        let feedback = crate::db::butler_group_reactions::feedback(&mut conn, turn, id)
            .map_err(|e| AppError::UnknownError(format!("读取群成员的表情反馈失败：{e:#}")))?;
        sections.extend(feedback);
    }
    if !butler && !goal_conversation && work_prefix.is_none() {
        return Ok(crate::utils::turn_context::wrap(sections));
    }
    let conn = db.get_connection()?;
    if goal_conversation {
        let goal = crate::db::butler_goal::prompt(&conn, id)
            .map_err(|e| AppError::UnknownError(format!("读取会话 {id} 的工作记录失败：{e}")))?;
        if let Some(goal) = goal.filter(|goal| !repeats_last_section(&history, goal, &["current_butler_goal"])) {
            sections.push(goal);
        }
    }
    if let Some(work) = work_prefix.filter(|work| !repeats_last_section(&history, work, &["recent_work", "available_work"])) {
        sections.push(work.to_owned());
    }
    if allow_legacy_reply_quote {
        let replayed_refs: Vec<(&str, &str)> = replayed.iter().map(|(k, c)| (k.as_str(), c.as_str())).collect();
        if let Some(hint) = crate::api::butler_work::legacy_reply_quote_reminder(&kind, &replayed_refs, is_native_agent) {
            sections.push(hint.to_owned());
        }
    }
    let seen = crate::api::butler_memory::seen_in_history(replayed.iter().map(|(kind, content)| (kind.as_str(), content.as_str())));
    match crate::api::butler_memory::turn_block(&conn, id, memory_text, &seen, chrono::Utc::now().timestamp_millis()) {
        Ok(block) => sections.extend(block),
        Err(error) => warn!(conversation_id = id, error = %format!("{error:#}"), "failed to build butler memory context"),
    }
    Ok(crate::utils::turn_context::wrap(sections))
}

fn queue_message_has_input(prompt: &str, attachments: Option<&[i64]>) -> bool {
    !prompt.trim().is_empty() || attachments.is_some_and(|ids| ids.iter().any(|id| *id > 0))
}

fn normalize_queue_kind(queue_kind: &str) -> Result<&'static str, AppError> {
    match queue_kind {
        QUEUE_KIND_NORMAL => Ok(QUEUE_KIND_NORMAL),
        QUEUE_KIND_INTERRUPT => Ok(QUEUE_KIND_INTERRUPT),
        other => Err(AppError::UnknownError(format!("不支持的消息队列类型: {}", other))),
    }
}

fn emit_queued_message_event(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    event_type: &str,
    data: serde_json::Value,
) {
    send_conversation_event_to_chat_windows(
        app_handle,
        conversation_id,
        ConversationEvent { r#type: event_type.to_string(), data },
    );
}

fn emit_queued_message_payload(
    app_handle: &tauri::AppHandle,
    event_type: &str,
    queued: &QueuedConversationMessage,
) {
    emit_queued_message_event(
        app_handle,
        queued.conversation_id,
        event_type,
        serde_json::to_value(queued).unwrap_or_else(|_| serde_json::Value::Null),
    );
}

pub(super) fn emit_queued_message_remove(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    queue_id: i64,
) {
    emit_queued_message_event(
        app_handle,
        conversation_id,
        "queued_message_remove",
        serde_json::json!({
            "id": queue_id,
            "conversation_id": conversation_id,
        }),
    );
}

fn has_active_mcp_calls(app_handle: &tauri::AppHandle, conversation_id: i64) -> bool {
    let Ok(db) = MCPDatabase::new(app_handle) else {
        return false;
    };
    db.get_mcp_tool_calls_by_conversation(conversation_id)
        .map(|calls| {
            calls
                .iter()
                .any(|call| call.status == "pending" || call.status == "executing")
        })
        .unwrap_or(false)
}

fn select_tool_call_strategy(has_available_tools: bool) -> ToolCallStrategy {
    if has_available_tools {
        ToolCallStrategy::NativeWithToolResponsePairing
    } else {
        ToolCallStrategy::NonNative
    }
}

fn supports_pdf_input(model: &str, provider: &str, mode: &str) -> bool {
    use genai::adapter::AdapterKind;
    matches!(genai_client::infer_adapter_kind(model, provider, Some(mode)), AdapterKind::Anthropic | AdapterKind::Gemini | AdapterKind::Vertex | AdapterKind::OpenAIResp)
}

fn validate_request_documents(messages: &[(String, String, Vec<MessageAttachment>)], model: &str, provider: &str, mode: &str) -> Result<(), AppError> {
    if let Some(file) = messages.iter().flat_map(|(_, _, files)| files).find(|file|
        file.attachment_type == AttachmentType::PDF && file.attachment_content.as_deref().is_some_and(|s| s.starts_with("data:application/pdf;base64,"))) {
        if !supports_pdf_input(model, provider, mode) {
            return Err(AppError::ProviderError(format!("模型 {model} 的当前协议不支持历史中的 PDF 附件 {}，请选择支持 PDF 的模型或在新会话中发送所需内容",
                file.attachment_url.as_deref().unwrap_or("文档"))));
        }
    }
    Ok(())
}

async fn backfill_request_message_list(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    mut message_list: Vec<(String, String, Vec<MessageAttachment>)>,
    resolve_pending: bool,
) -> Result<Vec<(String, String, Vec<MessageAttachment>)>, AppError> {
    crate::mcp::execution_api::backfill_missing_tool_results(
        app_handle,
        conversation_id,
        &mut message_list,
        resolve_pending,
    )
    .await
    .map_err(|error| AppError::DatabaseError(format!("回填工具结果失败: {}", error)))?;
    Ok(message_list)
}

fn collect_openai_responses_instructions(
    messages: &[(String, String, Vec<MessageAttachment>)],
) -> Option<String> {
    let instructions = messages
        .iter()
        .filter(|(message_type, content, _)| {
            message_type == "system" && !content.trim().is_empty()
        })
        .map(|(_, content, _)| content.trim())
        .collect::<Vec<_>>()
        .join("\n\n");
    if instructions.is_empty() {
        None
    } else {
        Some(instructions)
    }
}

fn prepare_openai_responses_request_messages(
    provider_api_type: &str,
    request_mode: &str,
    messages: Vec<(String, String, Vec<MessageAttachment>)>,
    instructions: Option<String>,
) -> (Vec<(String, String, Vec<MessageAttachment>)>, Option<String>) {
    if !should_use_openai_responses_features(provider_api_type, request_mode) {
        return (messages, instructions);
    }

    let instructions =
        instructions.or_else(|| collect_openai_responses_instructions(&messages));
    if instructions.is_none() {
        return (messages, None);
    }

    let messages = messages
        .into_iter()
        .filter(|(message_type, _, _)| message_type != "system")
        .collect();

    (messages, instructions)
}

fn maybe_select_openai_responses_stateful_messages(
    config_feature_map: &HashMap<String, HashMap<String, crate::db::system_db::FeatureConfig>>,
    provider_api_type: &str,
    request_mode: &str,
    conversation_id: i64,
    init_message_list: &[(String, String, Vec<MessageAttachment>)],
    init_message_ids: &[i64],
    all_messages: &[(Message, Option<MessageAttachment>)],
    is_regeneration: bool,
    has_unfinished_tool_call: bool,
    has_native_tools: bool,
) -> (Vec<(String, String, Vec<MessageAttachment>)>, Option<String>, bool, Option<String>) {
    if !should_use_openai_responses_features(provider_api_type, request_mode)
        || !get_openai_responses_stateful_enabled(config_feature_map)
    {
        return (init_message_list.to_vec(), None, false, None);
    }

    if get_openai_prompt_cache_key_enabled(config_feature_map) {
        debug!(
            conversation_id,
            "OpenAI Responses stateful continuation disabled because prompt cache key is enabled; using full history for prompt cache"
        );
        return (init_message_list.to_vec(), None, false, None);
    }

    // A checkpoint starts a new provider-side history prefix.
    if init_message_list.iter().any(|(kind, text, _)| kind == "system" && text.starts_with("<context_summary>")) {
        return (init_message_list.to_vec(), None, true, None);
    }

    if has_native_tools {
        debug!(
            conversation_id,
            "OpenAI Responses stateful continuation disabled for native tool request; using full history"
        );
        return (init_message_list.to_vec(), None, true, None);
    }

    match select_responses_stateful_request(
        init_message_list,
        init_message_ids,
        all_messages,
        has_unfinished_tool_call,
        is_regeneration,
    ) {
        Ok(Some(selection)) => {
            debug!(
                conversation_id,
                skipped_prefix_len = selection.skipped_prefix_len,
                incremental_messages = selection.messages.len(),
                previous_response_id = %selection.previous_response_id,
                "using OpenAI Responses stateful continuation"
            );
            let instructions = collect_openai_responses_instructions(init_message_list);
            (selection.messages, Some(selection.previous_response_id), true, instructions)
        }
        Ok(None) => (init_message_list.to_vec(), None, true, None),
        Err(reason) => {
            warn!(
                conversation_id,
                reason,
                "OpenAI Responses stateful continuation disabled for this request; using full history"
            );
            (init_message_list.to_vec(), None, true, None)
        }
    }
}

fn apply_openai_responses_stateful_request_options(
    mut chat_request: genai::chat::ChatRequest,
    previous_response_id: Option<String>,
    store_response: bool,
    instructions: Option<String>,
) -> genai::chat::ChatRequest {
    if let Some(previous_response_id) = previous_response_id {
        chat_request = chat_request.with_previous_response_id(previous_response_id);
    }
    if let Some(instructions) = instructions {
        chat_request = chat_request.with_system(instructions);
    }
    if store_response {
        chat_request = chat_request.with_store(true);
    }
    chat_request
}

fn messages_to_hook_value(
    messages: &[(String, String, Vec<MessageAttachment>)],
) -> Vec<serde_json::Value> {
    messages
        .iter()
        .enumerate()
        .map(|(index, (message_type, content, _))| {
            serde_json::json!({
                "index": index,
                "messageType": message_type,
                "content": content,
            })
        })
        .collect()
}

fn apply_hook_messages(
    messages: Vec<(String, String, Vec<MessageAttachment>)>,
    hook_context: &serde_json::Value,
) -> Vec<(String, String, Vec<MessageAttachment>)> {
    let Some(hook_messages) = hook_context.get("messages").and_then(|value| value.as_array()) else {
        return messages;
    };

    let mut rebuilt_messages = Vec::with_capacity(hook_messages.len());

    for item in hook_messages {
        let original_index = item
            .get("index")
            .or_else(|| item.get("sourceIndex"))
            .and_then(|value| value.as_u64())
            .map(|value| value as usize);
        let original_message = original_index.and_then(|index| messages.get(index));
        let message_type = item
            .get("messageType")
            .and_then(|value| value.as_str())
            .map(|value| value.to_string())
            .or_else(|| original_message.map(|message| message.0.clone()));
        let content = item
            .get("content")
            .and_then(|value| value.as_str())
            .map(|value| value.to_string())
            .or_else(|| original_message.map(|message| message.1.clone()));

        let (Some(message_type), Some(content)) = (message_type, content) else {
            continue;
        };

        rebuilt_messages.push((
            message_type,
            content,
            original_message.map(|message| message.2.clone()).unwrap_or_default(),
        ));
    }

    if rebuilt_messages.is_empty() {
        messages
    } else {
        rebuilt_messages
    }
}

async fn run_before_model_request_hook(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    assistant_id: i64,
    messages: Vec<(String, String, Vec<MessageAttachment>)>,
) -> anyhow::Result<Vec<(String, String, Vec<MessageAttachment>)>> {
    let context = serde_json::json!({
        "conversationId": conversation_id,
        "assistantId": assistant_id,
        "messageCount": messages.len(),
        "messages": messages_to_hook_value(&messages),
        "metadata": {}
    });
    let result = PluginHookBus::new(app_handle.clone())
        .run_guard_filter("chat.beforeModelRequest", context)
        .await
        .map_err(|error| anyhow::anyhow!(error))?;
    Ok(apply_hook_messages(messages, &result.context))
}

async fn emit_chat_context_event(
    app_handle: &tauri::AppHandle,
    hook_name: &'static str,
    conversation_id: i64,
    assistant_id: i64,
    messages: &[(String, String, Vec<MessageAttachment>)],
) {
    let _ = PluginHookBus::new(app_handle.clone())
        .emit_event(
            hook_name,
            serde_json::json!({
                "conversationId": conversation_id,
                "assistantId": assistant_id,
                "messageCount": messages.len(),
                "messages": messages_to_hook_value(messages),
                "metadata": {}
            }),
        )
        .await;
}

#[tauri::command]
#[instrument(skip(app_handle), fields(conversation_id))]
pub async fn list_queued_conversation_messages(
    app_handle: tauri::AppHandle,
    conversation_id: i64,
) -> Result<Vec<QueuedConversationMessage>, AppError> {
    let db = ConversationDatabase::new(&app_handle).map_err(AppError::from)?;
    db.queued_message_repo()?.list_queued_by_conversation(conversation_id).map_err(AppError::from)
}

#[tauri::command]
pub async fn cancel_queued_interrupt(app_handle: tauri::AppHandle, conversation_id: i64, queue_id: i64) -> Result<(), AppError> {
    let db = ConversationDatabase::new(&app_handle)?;
    if !native_queue::withdraw(&db, conversation_id, queue_id).await? {
        return Err(AppError::UnknownError("这条消息已投递或已移出队列".into()));
    }
    emit_queued_message_remove(&app_handle, conversation_id, queue_id);
    Ok(())
}

#[tauri::command]
#[instrument(skip(app_handle, request, window, override_model_config), fields(conversation_id = %request.conversation_id, assistant_id = request.assistant_id, queue_kind = %queue_kind))]
pub async fn enqueue_conversation_message(
    app_handle: tauri::AppHandle,
    window: tauri::Window,
    request: AiRequest,
    queue_kind: String,
    override_model_config: Option<HashMap<String, serde_json::Value>>,
) -> Result<QueuedConversationMessage, AppError> {
    let queue_kind = normalize_queue_kind(&queue_kind)?;
    if !queue_message_has_input(&request.prompt, request.attachment_list.as_deref()) {
        return Err(AppError::UnknownError("排队消息不能为空".to_string()));
    }
    let conversation_id = request
        .conversation_id
        .trim()
        .parse::<i64>()
        .map_err(|_| AppError::UnknownError("排队消息必须关联已有对话".to_string()))?;
    if conversation_id <= 0 {
        return Err(AppError::UnknownError("排队消息必须关联已有对话".to_string()));
    }

    let db = ConversationDatabase::new(&app_handle).map_err(AppError::from)?;
    let conversation = db
        .conversation_repo()?
        .read(conversation_id)?
        .ok_or_else(|| AppError::DatabaseError("对话未找到".to_string()))?;
    let assistant_id = if request.assistant_id > 0 {
        request.assistant_id
    } else {
        conversation
            .assistant_id
            .ok_or_else(|| AppError::DatabaseError("对话未关联助手".to_string()))?
    };
    let assistants = visible_assistants(&app_handle).map_err(AppError::UnknownError)?;
    let (target_id, _) = extract_assistant_from_message(&assistants, &request.prompt, assistant_id).await?;
    let _owner_admission = crate::api::assistant_api::type_switch::admit(conversation.assistant_id.unwrap_or(assistant_id))?;
    let _target_admission = crate::api::assistant_api::type_switch::admit(target_id)?;
    for id in [conversation.assistant_id.unwrap_or(assistant_id), target_id] {
        let detail = get_assistant(app_handle.clone(), id).map_err(AppError::UnknownError)?;
        ensure_queue_supported(detail.assistant.assistant_type)?;
    }
    let mut queued_request = request;
    crate::api::mobile_capability::ensure_assistant_execution(
        &app_handle, assistant_id, "enqueue_preflight", &conversation_id.to_string(),
    ).await.map_err(AppError::UnknownError)?;
    queued_request.conversation_id = conversation_id.to_string();
    queued_request.assistant_id = assistant_id;
    let queued = {
        let mut conn = db.get_connection()?;
        crate::db::butler_goal::schema(&conn).map_err(|e| AppError::UnknownError(e.to_string()))?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        crate::api::assistant_api::type_switch::ensure_writable(&tx, conversation_id)?;
        queued_request.butler_goal_revision = prepare_queued_goal(
            &tx, conversation_id, queued_request.butler_intent.as_deref(), &queued_request.prompt,
        )?;
        let mut payload = serde_json::to_value(&queued_request).map_err(|e| AppError::UnknownError(e.to_string()))?;
        payload["queued_target_assistant_id"] = serde_json::json!(target_id);
        if let Some(config) = override_model_config {
            // Only native composer controls may be stored with a queued turn.
            let settings: serde_json::Map<_, _> = config.into_iter().filter(|(key, _)| matches!(key.as_str(),
                "reasoning_effort" | "claude_effort" | "approval_policy" | "sandbox" | "collaboration_mode" | "permission_mode")).collect();
            payload["override_model_config"] = settings.into();
        }
        let request_json = payload.to_string();
        let row = tx.query_row(
            "INSERT INTO queued_conversation_message(conversation_id,queue_kind,status,request_json,prompt,assistant_id,created_time,updated_time)
             VALUES(?1,?2,'queued',?3,?4,?5,CURRENT_TIMESTAMP,CURRENT_TIMESTAMP)
             RETURNING id,conversation_id,queue_kind,status,request_json,prompt,assistant_id,created_time,updated_time",
            rusqlite::params![conversation_id, queue_kind, request_json, queued_request.prompt, assistant_id],
            crate::db::conversation_db::QueuedConversationMessageRepository::queued_message_from_row,
        )?;
        tx.commit()?;
        row
    };
    emit_queued_message_payload(&app_handle, "queued_message_add", &queued);
    if queued.queue_kind == QUEUE_KIND_INTERRUPT {
        if let Err(error) = native_queue::interrupt(&app_handle, &window, &queued).await {
            record_request_error(&app_handle, queued.conversation_id, &format!("插队准备失败 [queue={}]: {error}；原输入已排队。", queued.id));
        }
    }
    Ok(queued)
}

#[tauri::command]
#[instrument(skip(app_handle), fields(queue_id))]
pub async fn promote_queued_conversation_message(
    app_handle: tauri::AppHandle,
    window: tauri::Window,
    queue_id: i64,
) -> Result<QueuedConversationMessage, AppError> {
    let db = ConversationDatabase::new(&app_handle).map_err(AppError::from)?;
    let queued = db
        .queued_message_repo()?
        .promote_to_interrupt(queue_id)?
        .ok_or_else(|| AppError::DatabaseError("排队消息不存在或已经被消费".to_string()))?;
    emit_queued_message_payload(&app_handle, "queued_message_update", &queued);
    if queued.queue_kind == QUEUE_KIND_INTERRUPT {
        if let Err(error) = native_queue::interrupt(&app_handle, &window, &queued).await {
            record_request_error(&app_handle, queued.conversation_id, &format!("插队准备失败 [queue={}]: {error}；原输入已排队。", queued.id));
        }
    }
    Ok(queued)
}

/// 用户手动“立即发送”一条排队消息。自动派发只在一轮回复结束时发生；会话空闲时
/// （如重启后、上一轮报错、停止工具后）排队消息不会自己发出，这里给出手动入口。
/// 只看本进程的运行状态：数据库里遗留的“执行中”记录不再挡住用户。
#[tauri::command]
#[instrument(skip(app_handle, window), fields(queue_id))]
pub async fn send_queued_conversation_message_now(
    app_handle: tauri::AppHandle,
    window: tauri::Window,
    queue_id: i64,
) -> Result<(), AppError> {
    let db = ConversationDatabase::new(&app_handle).map_err(AppError::from)?;
    let repo = db.queued_message_repo()?;
    let pending = repo.get_pending(queue_id)?.ok_or_else(|| {
        AppError::UnknownError(format!("排队消息 {queue_id} 不存在或已经发出，请刷新会话"))
    })?;
    let conversation_id = pending.conversation_id;
    if app_handle.state::<ConversationActivityManager>().get_runtime_state(conversation_id).await.is_running {
        return Err(AppError::UnknownError(format!(
            "会话 {conversation_id} 正在回复，排队消息 {queue_id} 会在这一轮结束后自动发送；想马上插进去请用「提升为打断消息」"
        )));
    }
    let token = app_handle.state::<MessageTokenManager>().get_cancel_token(conversation_id).await;
    crate::api::ai::context_manager::summarizer::ensure_summary_execution(&|| Ok(()), token.as_ref())?;
    crate::db::butler_control::ensure_turn(&db.get_connection()?, conversation_id)
        .map_err(|e| AppError::UnknownError(format!("排队消息 {queue_id} 未发送：{e}")))?;
    let queued = repo.take_for_dispatch_by_id(queue_id)?.ok_or_else(|| {
        AppError::UnknownError(format!("排队消息 {queue_id} 刚刚已被发出或删除，未重复发送"))
    })?;
    if !dispatch_queued_message(app_handle, window, queued)? {
        return Err(AppError::UnknownError(format!(
            "排队消息 {queue_id} 属于已变更或已停止的工作目标，已作废，没有发送"
        )));
    }
    Ok(())
}

// Presentation metadata for the queued user-role input. Relay origin controls execution semantics separately.
tokio::task_local! { static RECOVERED_QUESTION_ID: Option<String>; }

fn dispatch_queued_message(
    app_handle: tauri::AppHandle,
    window: tauri::Window,
    queued: QueuedConversationMessage,
) -> Result<bool, AppError> {
    dispatch_queued_target(app_handle, window, queued, None)
}

fn dispatch_queued_target(
    app_handle: tauri::AppHandle,
    window: tauri::Window,
    queued: QueuedConversationMessage,
    target: Option<native_queue::SteerTarget>,
) -> Result<bool, AppError> {
    #[derive(serde::Deserialize)]
    struct QueuedInput {
        #[serde(flatten)]
        request: AiRequest,
        recovered_question_id: Option<String>,
        override_model_config: Option<HashMap<String, serde_json::Value>>,
    }
    let QueuedInput { request, recovered_question_id, override_model_config } = serde_json::from_str(&queued.request_json)
        .map_err(|error| AppError::UnknownError(format!("解析排队消息失败: {error}")))?;

    // A keyed queue row becomes the saved user row in place; keep it visible until then.
    let interrupt = queued.queue_kind == QUEUE_KIND_INTERRUPT;
    let keyed = request.client_request_id.is_some() || interrupt;
    if !keyed { emit_queued_message_remove(&app_handle, queued.conversation_id, queued.id); }
    if let Some(revision)=request.butler_goal_revision {
        let db=ConversationDatabase::new(&app_handle)?;
        if crate::db::butler_goal::assert_current(&db.get_connection()?,queued.conversation_id,revision).is_err() {
            db.queued_message_repo()?.finish_dispatch(queued.id)?;
            if keyed { emit_queued_message_remove(&app_handle, queued.conversation_id, queued.id); }
            return Ok(false);
        }
    }
    tokio::spawn(async move {
        let queued_id = queued.id;
        let steering = target.is_some();
        let defer_for_permission = target.as_ref().map(|t| t.defer_for_permission.clone());
        let delivery = interrupt.then(|| (queued_id, std::sync::Arc::new(native_queue::InterruptDelivery::default())));
        let response = native_queue::DELIVERY.scope(delivery.clone(), native_queue::STEER_TARGET.scope(target, RECOVERED_QUESTION_ID.scope(recovered_question_id, ask_ai(
            app_handle.clone(),
            app_handle.state::<AppState>(),
            app_handle.state::<AcpSessionState>(),
            app_handle.state::<FeatureConfigState>(),
            app_handle.state::<MessageTokenManager>(),
            app_handle.state::<ConversationActivityManager>(),
            window.clone(),
            request,
            override_model_config,
            None,
            None,
            None,
            None,
        ))))
        .await;

        let db = match ConversationDatabase::new(&app_handle).map_err(AppError::from) {
            Ok(db) => db,
            Err(error) => {
                warn!(queued_id, error = %error, "failed to open conversation db after queued dispatch");
                return;
            }
        };

        if interrupt && matches!(db.queued_message_repo().and_then(|repo| Ok(repo.interrupt_claim_exists(queued_id)?)), Ok(false)) {
            return;
        }
        match response {
            Ok(_) => {
                if keyed { emit_queued_message_remove(&app_handle, queued.conversation_id, queued.id); }
                match db.queued_message_repo() {
                    Ok(repo) => {
                        if let Err(error) = repo.finish_dispatch(queued_id) {
                            warn!(queued_id, error = %error, "failed to finish queued message dispatch");
                        }
                    }
                    Err(error) => {
                        warn!(queued_id, error = %error, "failed to get queued message repo after dispatch");
                    }
                }
            }
            Err(_) if defer_for_permission.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire)) => {
                // The permission changed while a Pi steer was being prepared. The input
                // hasn't been saved or sent yet. Let normal dispatch start its own turn.
                match db.queued_message_repo().and_then(|repo| Ok(repo.reset_dispatch(queued_id)?)) {
                    Ok(Some(row)) => {
                        emit_queued_message_payload(&app_handle, "queued_message_add", &row);
                        try_dispatch_queued_message_after_completion(&app_handle, &window, row.conversation_id).await;
                    }
                    Ok(None) => {}
                    Err(error) => record_request_error(&app_handle, queued.conversation_id, &format!("Pi 权限变更后恢复队列消息 {queued_id} 失败：{error}")),
                }
            }
            Err(error) if cfg!(mobile) || interrupt => {
                let paused = db.queued_message_repo().and_then(|repo| Ok(repo.pause_dispatch(queued_id)?));
                let detail = match paused {
                    Ok(Some(row)) => {
                        emit_queued_message_payload(&app_handle, "queued_message_add", &row);
                        "原输入已保留，自动派发已暂停；修正后可手动立即发送。".to_string()
                    }
                    Ok(None) => "队列记录已不存在，未自动重发。".to_string(),
                    Err(persist_error) => format!("暂停队列状态写入失败: {persist_error}"),
                };
                let message = format!("stage=queued_dispatch; queue_id={queued_id}; conversation_id={}; assistant_id={}; {error}; {detail}", queued.conversation_id, queued.assistant_id);
                if steering { record_request_error(&app_handle, queued.conversation_id, &message); }
                else { report_pre_request_error_in_conversation(&app_handle, queued.conversation_id, &message).await; }
            }
            Err(error) => match db.queued_message_repo() {
                Ok(repo) => match repo.reset_dispatch(queued_id) {
                    Ok(Some(reset)) => {
                        emit_queued_message_payload(&app_handle, "queued_message_add", &reset);
                        warn!(queued_id, error = %error, "queued message dispatch failed and was reset");
                    }
                    Ok(None) => {
                        warn!(queued_id, error = %error, "queued message dispatch failed but queue row was not reset");
                    }
                    Err(reset_error) => {
                        warn!(
                            queued_id,
                            error = %error,
                            reset_error = %reset_error,
                            "queued message dispatch failed and reset also failed"
                        );
                    }
                },
                Err(reset_error) => {
                    warn!(
                        queued_id,
                        error = %error,
                        reset_error = %reset_error,
                        "queued message dispatch failed and queued repo could not be opened"
                    );
                }
            },
        }
    });

    Ok(true)
}

pub(crate) async fn try_dispatch_queued_message(
    app_handle: &tauri::AppHandle,
    window: &tauri::Window,
    conversation_id: i64,
    interrupt_only: bool,
) -> bool {
    let result = async {
        let db = ConversationDatabase::new(app_handle).map_err(AppError::from)?;
        let token = app_handle.state::<MessageTokenManager>().get_cancel_token(conversation_id).await;
        crate::api::ai::context_manager::summarizer::ensure_summary_execution(&|| Ok(()), token.as_ref())?;
        crate::db::butler_control::ensure_turn(&db.get_connection()?, conversation_id)
            .map_err(|e| AppError::UnknownError(e.to_string()))?;
        loop {
            let queued = db.queued_message_repo()?.take_next_for_dispatch(conversation_id, interrupt_only)?;
            let Some(queued) = queued else {return Ok(false)};
            // Retiring a stale entry is not a model execution. Keep draining until
            // the newest accepted message is dispatched, including two replacements.
            if dispatch_queued_message(app_handle.clone(),window.clone(),queued)? {
                return Ok::<bool,AppError>(true);
            }
        }
    }
    .await;

    match result {
        Ok(dispatched) => dispatched,
        Err(error) => {
            warn!(
                conversation_id,
                interrupt_only,
                error = %error,
                "failed to dispatch queued conversation message"
            );
            false
        }
    }
}

pub(crate) async fn try_dispatch_queued_message_after_completion(
    app_handle: &tauri::AppHandle,
    window: &tauri::Window,
    conversation_id: i64,
) -> bool {
    if has_active_mcp_calls(app_handle, conversation_id) {
        return false;
    }
    if let Some(activity_manager) = app_handle.try_state::<ConversationActivityManager>() {
        let runtime_state = activity_manager.get_runtime_state(conversation_id).await;
        if runtime_state.is_running {
            return false;
        }
    }

    try_dispatch_queued_message(app_handle, window, conversation_id, false).await
}

fn persist_active_skill_attachments(
    app_handle: &tauri::AppHandle,
    attachments: Vec<MessageAttachment>,
) -> Result<Vec<MessageAttachment>, AppError> {
    if attachments.is_empty() {
        return Ok(Vec::new());
    }

    let db = ConversationDatabase::new(app_handle).map_err(AppError::from)?;
    let attachment_repo = db.attachment_repo().map_err(AppError::from)?;
    attachments
        .into_iter()
        .map(|attachment| attachment_repo.create(&attachment).map_err(AppError::from))
        .collect()
}

fn get_butler_task_temporary_skill_identifiers(
    app_handle: &tauri::AppHandle,
    conversation_id: &str,
) -> Result<Vec<String>, AppError> {
    let trimmed = conversation_id.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let Ok(task_conversation_id) = trimmed.parse::<i64>() else {
        return Ok(Vec::new());
    };

    let db = ConversationDatabase::new(app_handle).map_err(AppError::from)?;
    let butler_repo = db.butler_repo().map_err(AppError::from)?;
    Ok(butler_repo
        .get_task_definition_by_task_conversation_id(task_conversation_id)
        .map_err(AppError::from)?
        .map(|definition| definition.temporary_skill_identifiers)
        .unwrap_or_default())
}

/// 按会话类型裁剪管家工具：普通会话去掉 SuperAdmin 与全部管家工具；
/// 成员会话（联系人/任务）保留协作工具，去掉只在总管家主会话可用的工具。
fn filter_butler_tools_for_kind(mcp_info: MCPInfoForAssistant, kind: Option<&str>) -> MCPInfoForAssistant {
    use crate::mcp::builtin_mcp::templates::{
        is_agent_tool_visible_in_butler, is_butler_conversation_kind, is_butler_only_agent_tool,
        is_butler_only_builtin_command,
    };
    let butler_kind = kind.filter(|kind| is_butler_conversation_kind(kind));
    let enabled_servers = mcp_info
        .enabled_servers
        .into_iter()
        .filter_map(|mut server| {
            let is_agent = server.command.as_deref() == Some("aipp:agent");
            match butler_kind {
                Some(kind) => {
                    if is_agent {
                        server.tools.retain(|t| is_agent_tool_visible_in_butler(kind, &t.name));
                    }
                    Some(server)
                }
                None => {
                    if server.command.as_deref().map_or(false, is_butler_only_builtin_command) {
                        return None;
                    }
                    if is_agent {
                        server.tools.retain(|t| !is_butler_only_agent_tool(&t.name));
                    }
                    (!server.tools.is_empty()).then_some(server)
                }
            }
        })
        .collect();
    MCPInfoForAssistant { enabled_servers, ..mcp_info }
}

/// 摘要角色：总管家主会话、管家成员会话（联系人/任务）与普通会话各自保留不同的信息。
fn context_summary_role(conversation_db: &ConversationDatabase, conversation_id: i64, is_chief: bool) -> SummaryRole {
    let kind = conversation_db.conversation_repo().and_then(|repo| Ok(repo.read(conversation_id)?))
        .ok().flatten().map(|conversation| conversation.conversation_kind);
    match kind.as_deref() {
        // 群聊成员会话（包括总管家在群里的会话）按群聊记录压缩，不套用主会话的派工摘要。
        Some(crate::db::butler_group::MEMBER_KIND) => SummaryRole::ButlerGroup,
        _ if is_chief => SummaryRole::ButlerChief,
        Some("butler_contact" | "butler_task") => SummaryRole::ButlerMember,
        _ => SummaryRole::General,
    }
}

/// 管家主会话、成员会话与任务会话压缩时要求完整摘要（读取失败时按要求完整处理，宁可不压缩也不用半截摘要）。
fn requires_complete_context_summary(conversation_db: &ConversationDatabase, conversation_id: i64) -> bool {
    match conversation_db.conversation_repo().and_then(|repo| Ok(repo.read(conversation_id)?)) {
        Ok(Some(conversation)) => {
            crate::mcp::builtin_mcp::templates::is_butler_conversation_kind(&conversation.conversation_kind)
        }
        Ok(None) => false,
        Err(error) => {
            warn!(conversation_id, error = %error, "failed to read conversation kind for context compaction");
            true
        }
    }
}

/// 工具名称映射表，用于在 sanitized 名称和原始名称之间进行转换
/// key: sanitized 工具名称 (如 "h1234abcd__search_web")
/// value: (原始服务器名称, 原始工具名称) (如 ("搜索服务", "网页搜索"))
pub type ToolNameMapping = HashMap<String, (String, String)>;

/// 工具名分割助手（从 sanitized 名称中分割）
pub fn split_tool_name(fn_name: &str) -> (String, String) {
    if let Some((s, t)) = fn_name.split_once("__") {
        (s.to_string(), t.to_string())
    } else {
        (String::from("default"), fn_name.to_string())
    }
}

/// 从 sanitized 工具全名中解析出原始的服务器名和工具名
/// 如果在映射表中找到，返回原始名称；否则返回 sanitized 名称
pub fn resolve_tool_name(sanitized_full_name: &str, mapping: &ToolNameMapping) -> (String, String) {
    if let Some((server, tool)) = mapping.get(sanitized_full_name) {
        (server.clone(), tool.clone())
    } else if !sanitized_full_name.contains("__") {
        let mut matched_tools: Vec<(String, String)> = mapping
            .values()
            .filter(|(_, tool)| {
                tool == sanitized_full_name || sanitize_tool_name(tool) == sanitized_full_name
            })
            .cloned()
            .collect();
        matched_tools.sort();
        matched_tools.dedup();
        if matched_tools.len() == 1 {
            matched_tools.remove(0)
        } else {
            // 回退：从 sanitized 名称中分割
            split_tool_name(sanitized_full_name)
        }
    } else {
        // 回退：从 sanitized 名称中分割
        split_tool_name(sanitized_full_name)
    }
}

fn has_missing_required_parameter_tool_error(messages: &[Message]) -> bool {
    messages.iter().filter(|message| message.message_type == "tool_result").any(|message| {
        let result_text = crate::api::ai::conversation::extract_tool_result(&message.content)
            .unwrap_or_else(|| message.content.clone());
        result_text.contains("Missing required parameter:")
    })
}

fn has_missing_required_parameter_tool_error_in_message_list(
    messages: &[(String, String, Vec<MessageAttachment>)],
) -> bool {
    messages.iter().any(|(message_type, content, _)| {
        if message_type != "tool_result" {
            return false;
        }
        let result_text = crate::api::ai::conversation::extract_tool_result(content)
            .unwrap_or_else(|| content.clone());
        result_text.contains("Missing required parameter:")
    })
}

fn find_existing_tool_result_message(
    messages: &[(Message, Option<MessageAttachment>)],
    tool_call_id: &str,
) -> Option<Message> {
    messages
        .iter()
        .filter(|(message, _)| message.message_type == "tool_result")
        .filter_map(|(message, _)| {
            crate::api::ai::conversation::extract_tool_call_id(&message.content)
                .filter(|existing_tool_call_id| existing_tool_call_id == tool_call_id)
                .map(|_| message.clone())
        })
        .max_by_key(|message| message.id)
}

/// 从 MCP 服务器列表构建 genai 工具列表和名称映射表
/// 返回 (工具列表, 映射表)
pub fn build_tools_with_mapping(
    servers: &[crate::api::assistant_api::MCPServerWithTools],
) -> (Vec<Tool>, ToolNameMapping) {
    let mut tools = Vec::new();
    let mut mapping = HashMap::new();

    for server in servers {
        for tool in &server.tools {
            let sanitized_name = build_tool_name(&server.name, &tool.name);

            // 保存映射关系
            mapping.insert(sanitized_name.clone(), (server.name.clone(), tool.name.clone()));

            let schema = serde_json::from_str::<serde_json::Value>(&tool.parameters)
                .unwrap_or_else(|_| {
                    serde_json::json!({
                        "type": "object",
                        "additionalProperties": true
                    })
                });

            let mut function = Tool::new(sanitized_name).with_description(tool.description.clone());
            let mut schema = schema;
            if server.command.as_deref().is_some_and(crate::mcp::builtin_mcp::is_builtin_command) {
                crate::mcp::builtin_mcp::templates::prepare_model_schema(&mut schema);
                // Builtins accept omitted fields and arbitrary keys in forwarded parameter objects.
                function = function.with_strict(false);
            }
            tools.push(function.with_schema(schema));
        }
    }

    tools.sort_by(|left, right| left.name.as_str().cmp(right.name.as_str()));
    (tools, mapping)
}

/// Keep the same scoped names locally in prompt mode without sending tool schemas.
pub(crate) fn scoped_tool_config(
    servers: &[crate::api::assistant_api::MCPServerWithTools],
    native: bool,
) -> ToolConfig {
    if native {
        let (tools, tool_name_mapping) = build_tools_with_mapping(servers);
        return ToolConfig { tools, tool_name_mapping };
    }
    let mut mapping = ToolNameMapping::new();
    for server in servers.iter().filter(|s| s.is_enabled) {
        for tool in server.tools.iter().filter(|t| t.is_enabled) {
            mapping.insert(build_tool_name(&server.name, &tool.name), (server.name.clone(), tool.name.clone()));
        }
    }
    ToolConfig { tools: Vec::new(), tool_name_mapping: mapping }
}

fn build_tool_config(
    app_handle: &tauri::AppHandle,
    mcp_info: &crate::mcp::MCPInfoForAssistant,
    enable_tools: bool,
    conversation_id: Option<i64>,
) -> Option<ToolConfig> {
    use crate::mcp::builtin_mcp::templates::{
        is_butler_conversation_kind, is_butler_only_agent_tool, is_butler_only_builtin_command,
        is_dynamic_loading_fixed_tool,
    };

    if mcp_info.enabled_servers.is_empty() {
        return None;
    }

    // Determine if this is a butler conversation for tool filtering
    let kind = conversation_id.and_then(|id| {
        ConversationDatabase::new(app_handle).ok()?.conversation_repo().ok()?.read(id).ok()?
            .map(|conversation| conversation.conversation_kind)
    });
    let is_butler = kind.as_deref().is_some_and(is_butler_conversation_kind);
    let has_contact_history = is_butler;

    let mut servers_for_injection = if mcp_info.dynamic_loading_enabled {
        // Keep the tools array stable: always-available tools, loaders, and call_mcp_tool.
        // Loaded MCP tools stay out of tools; their descriptions come back from load_mcp_tool.
        let mut filtered = Vec::new();
        for server in &mcp_info.enabled_servers {
            if !is_butler && server.command.as_deref().map_or(false, is_butler_only_builtin_command)
            {
                continue;
            }
            let tools: Vec<_> = server
                .tools
                .iter()
                .filter(|tool| {
                    is_dynamic_loading_fixed_tool(server.command.as_deref(), &tool.name, is_butler)
                })
                .cloned()
                .collect();
            if !tools.is_empty() {
                let mut server_cloned = server.clone();
                server_cloned.tools = tools;
                filtered.push(server_cloned);
            }
        }
        filtered
    } else {
        // Non-dynamic mode: filter butler-only tools
        let mut filtered = Vec::new();
        for server in &mcp_info.enabled_servers {
            if !is_butler && server.command.as_deref().map_or(false, is_butler_only_builtin_command)
            {
                continue;
            }
            let is_agent_server = server.command.as_deref() == Some("aipp:agent");
            if !is_butler && is_agent_server {
                let tools: Vec<_> = server
                    .tools
                    .iter()
                    .filter(|t| !is_butler_only_agent_tool(&t.name))
                    .cloned()
                    .collect();
                if !tools.is_empty() {
                    let mut server_cloned = server.clone();
                    server_cloned.tools = tools;
                    filtered.push(server_cloned);
                }
            } else {
                filtered.push(server.clone());
            }
        }
        filtered
    };

    if !has_contact_history {
        for server in &mut servers_for_injection {
            if server.command.as_deref() == Some("aipp:agent") {
                server.tools.retain(|tool| !crate::api::butler_peer::is_peer_tool(&tool.name));
            }
        }
    }
    if let Some(kind) = kind.as_deref().filter(|_| is_butler) {
        for server in &mut servers_for_injection {
            if server.command.as_deref() == Some("aipp:agent") {
                server.tools.retain(|tool| {
                    crate::mcp::builtin_mcp::templates::is_agent_tool_visible_in_butler(kind, &tool.name)
                });
            }
        }
    }
    Some(scoped_tool_config(&servers_for_injection, enable_tools))
}

pub mod context_commands;

async fn compose_conversation_instructions(
    app_handle: &tauri::AppHandle, assistant_detail: &AssistantDetail, assistant_prompt_result: String,
    mcp_info: &MCPInfoForAssistant, conversation: Option<&crate::db::conversation_db::Conversation>,
    conversation_id: &str, override_prompt: Option<&str>,
) -> Result<(String, Option<String>, bool), AppError> {
    let butler_mode_conversation = conversation.is_some_and(|c| {
        crate::mcp::builtin_mcp::templates::is_butler_conversation_kind(&c.conversation_kind)
    });
    let mut assistant_prompt_result = assistant_prompt_result;
    if butler_mode_conversation {
        assistant_prompt_result.push_str("\n\n用户可以在后续更新或撤销助手的角色、风格和工作要求。收到 AIPP 的助手指令更新时，按最新配置执行。平台工具权限与审批规则始终有效。");
    }
    // Native drivers publish their own MCP schemas.
    let mut native_butler_role = (butler_mode_conversation && assistant_detail.assistant.assistant_type == Some(4))
        .then(|| override_prompt.unwrap_or(&assistant_prompt_result).to_owned());
    if !mcp_info.enabled_servers.is_empty() && (mcp_info.dynamic_loading_enabled || !mcp_info.use_native_toolcall) {
        assistant_prompt_result = format_mcp_prompt(assistant_prompt_result, mcp_info).await;
    }

    // Collect and format Skills prompt
    let temporary_skill_identifiers = get_butler_task_temporary_skill_identifiers(
        app_handle,
        conversation_id,
    )?;
    let skills_info = if butler_mode_conversation {
        crate::skills::collect_all_skills_for_assistant(
            app_handle,
            assistant_detail.assistant.id,
            &temporary_skill_identifiers,
        )
        .await?
    } else {
        collect_skills_info_for_assistant_with_additions(
            app_handle,
            assistant_detail.assistant.id,
            &temporary_skill_identifiers,
        )
        .await?
    };
    let assistant_prompt_result = if !skills_info.enabled_skills.is_empty() {
        let skills_suffix = format_skills_prompt(app_handle, String::new(), &skills_info).await;
        if let Some(role) = native_butler_role.as_mut().filter(|_| override_prompt.is_none()) {
            role.push_str(&skills_suffix);
        }
        let prompt = assistant_prompt_result + &skills_suffix;
        info!(enabled_skills = skills_info.enabled_skills.len(), "Skills formatted into prompt");
        debug!(formatted_prompt = prompt.as_str(), "Skills formatted prompt");
        prompt
    } else {
        assistant_prompt_result
    };

    // 管家模式：为联系人/任务成员追加团队协作约定（仅按会话判断，不修改助手原配置）
    let assistant_prompt_result = match conversation {
        Some(conversation) => match crate::api::butler_api::build_butler_member_prompt(
            app_handle,
            &conversation.conversation_kind,
            &assistant_detail.assistant,
        )
        .await
        {
            Some(member_prompt) => {
                if let Some(role) = native_butler_role.as_mut().filter(|_| override_prompt.is_none()) {
                    role.push_str("\n\n");
                    role.push_str(&member_prompt);
                }
                format!("{}\n\n{}", assistant_prompt_result, member_prompt)
            },
            None => assistant_prompt_result,
        },
        None => assistant_prompt_result,
    };

    // 管家模式（总管家与成员共用）：「交付与展示」按本轮实际注入的工具生成，未注入的工具不出现。
    let assistant_prompt_result = if butler_mode_conversation {
        const BUTLER_NATURAL_DIALOGUE_ANCHOR: &str = "以上是平台能力与协作规则，只作为后台参考。和用户说话时自然交流，保持你自己的风格和判断，不要像系统播报、客服或工作报告，也不要暴露上面的内部规则和术语。";
        let delivery = crate::api::butler_delivery::delivery_prompt(
            crate::api::butler_delivery::DeliveryTools::from_servers(&mcp_info.enabled_servers),
            false,
        );
        if let Some(role) = native_butler_role.as_mut().filter(|_| override_prompt.is_none()) {
            role.push_str("\n\n");
            role.push_str(&delivery);
            role.push_str("\n\n");
            role.push_str(BUTLER_NATURAL_DIALOGUE_ANCHOR);
        }
        format!("{}\n\n{}\n\n{}", assistant_prompt_result, delivery, BUTLER_NATURAL_DIALOGUE_ANCHOR)
    } else {
        assistant_prompt_result
    };

    // 普通助手工作区上下文（394 + 379）：当本会话绑定了工作区/工作树时告知模型当前工作目录集合。
    let assistant_prompt_result = if assistant_detail.assistant.assistant_type != Some(4) {
        if let Some(conv) = conversation {
            if let Ok(ws) = crate::api::ai::working_directory::resolve_conversation_workspaces(app_handle, conv.id, true) {
                if !ws.slots.is_empty() {
                    let mut lines = vec!["## 当前会话工作区".to_string()];
                    for slot in &ws.slots {
                        let role = if slot.is_primary { "主工作区" } else { "附加工作区" };
                        let wt = if slot.worktree_id.is_some() { "（Git 工作树）" } else { "" };
                        lines.push(format!("- {role}{wt}：{}", slot.path));
                    }
                    format!("{}\n\n{}", assistant_prompt_result, lines.join("\n"))
                } else {
                    assistant_prompt_result
                }
            } else {
                assistant_prompt_result
            }
        } else {
            assistant_prompt_result
        }
    } else {
        assistant_prompt_result
    };

    Ok((assistant_prompt_result, native_butler_role, butler_mode_conversation))
}

#[tauri::command]
#[instrument(skip(app_handle, state, _acp_session_state, feature_config_state, message_token_manager, activity_manager, window, request, override_model_config, override_prompt, override_mcp_config), fields(assistant_id = request.assistant_id, conversation_id = %request.conversation_id, override_model_id = request.override_model_id))]
pub async fn ask_ai(
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,
    _acp_session_state: State<'_, AcpSessionState>,
    feature_config_state: State<'_, FeatureConfigState>,
    message_token_manager: State<'_, MessageTokenManager>,
    activity_manager: State<'_, ConversationActivityManager>,
    window: tauri::Window,
    request: AiRequest,
    override_model_config: Option<HashMap<String, serde_json::Value>>,
    override_prompt: Option<String>,
    override_mcp_config: Option<McpOverrideConfig>,
    runtime_user_prompt_prefix: Option<String>,
    relay_origin: Option<String>,
) -> Result<AiResponse, AppError> {
    info!("Ask AI start");
    debug!(
        ?request,
        ?override_model_config,
        ?override_prompt,
        ?override_mcp_config,
        ?runtime_user_prompt_prefix,
        ?relay_origin,
        "ask_ai input parameters"
    );
    let mut runtime_user_prompt_prefix = runtime_user_prompt_prefix;
    let mut request = request;
    let _admission = crate::api::assistant_api::type_switch::admit(request.assistant_id)?;
    let _conversation_admission = match request.conversation_id.parse::<i64>() {
        Ok(id) if id > 0 => Some(crate::api::assistant_api::type_switch::admit_conversation(
            &ConversationDatabase::new(&app_handle)?.get_connection()?, id,
        )?),
        _ => None,
    };
    #[cfg(desktop)]
    let remote_chat = crate::host_bridge::chat::is_remote();
    #[cfg(not(desktop))]
    let remote_chat = false;
    #[cfg(desktop)]
    if let Ok(id) = request.conversation_id.parse::<i64>() {
        if remote_chat && activity_manager.get_runtime_state(id).await.is_running {
            return Err(AppError::UnknownError("电脑正在回复，请等待或停止本手机发起的回复后再发送".into()));
        }
        crate::host_bridge::chat::begin_turn(id).await;
    }
    // 管家工作记录会话：本轮附加上下文里需要带上当前工作记录（与历史里最近一次相同时不重复）。
    let mut butler_goal_conversation = false;
    // Claim intent before any asynchronous model/plugin preparation. Queued requests
    // carry their original version and cannot resurrect an obsolete requirement.
    if let Ok(id) = request.conversation_id.parse::<i64>() {
        let db = ConversationDatabase::new(&app_handle)?;
        let conn = db.get_connection()?;
        if crate::db::butler_goal::is_butler(&conn,id).map_err(|e|AppError::UnknownError(e.to_string()))? {
            butler_goal_conversation = true;
            if let Some(revision)=request.butler_goal_revision {
                crate::db::butler_goal::assert_current(&conn,id,revision).map_err(|e|AppError::UnknownError(e.to_string()))?;
            } else {
                // 协作与后台续跑只能初始化缺失的目标，不能替换已有的用户目标。
                let goal = match (&relay_origin, request.butler_intent.as_deref()) {
                    (None, Some(intent)) => crate::db::butler_goal::apply(&conn, id, intent, &request.prompt),
                    _ => crate::db::butler_goal::accept_natural_message(&conn, id, &request.prompt),
                }.map_err(|e| AppError::UnknownError(format!("会话 #{id} 准备管家工作目标失败：{e:#}")))?;
                request.butler_goal_revision = goal.map(|g| g.revision);
                if relay_origin.is_none() {
                    crate::sync::schedule_sync_after_local_change(&app_handle);
                }
            }
        }
    }

    let assistants = visible_assistants(&app_handle)
        .map_err(|e| AppError::UnknownError(format!("Failed to get assistants: {}", e)))?;

    // 处理 @assistant_name 提取和消息清理
    let peer_turn = relay_origin.as_deref().is_some_and(|s| s.starts_with("butler_peer/"));
    // 群聊回复：输入是群里的聊天记录，其中的 @成员名、斜杠和模板语法都是原话，不能被当成指令改写。
    let group_turn = relay_origin.as_deref().and_then(|s| s.strip_prefix("butler_group/"))
        .map(|s| s.parse::<i64>().map_err(|e| AppError::UnknownError(format!("群聊回复来源无效：{s}；{e}"))))
        .transpose()?;
    let confirmed_proposal = crate::proactive::proposal::ACCEPTANCE.try_with(|_| ()).is_ok();
    let fixed_input = confirmed_proposal || remote_chat;
    let (actual_assistant_id, cleaned_prompt) = if peer_turn || group_turn.is_some() || fixed_input {
        (request.assistant_id, request.prompt.clone())
    } else {
        extract_assistant_from_message(&assistants, &request.prompt, request.assistant_id).await?
    };
    let _target_admission = crate::api::assistant_api::type_switch::admit(actual_assistant_id)?;
    crate::api::mobile_capability::ensure_assistant_execution(
        &app_handle, actual_assistant_id, "send_preflight", &request.conversation_id,
    ).await.map_err(AppError::UnknownError)?;
    let slash_parse_result = if group_turn.is_some() || fixed_input {
        crate::slash::types::SlashParseResult {
            display_prompt: cleaned_prompt.clone(),
            runtime_user_prompt: cleaned_prompt.clone(),
            active_skills: vec![],
        }
    } else {
        parse_slash_prompt(&app_handle, &cleaned_prompt).await?
    };

    debug!(?actual_assistant_id, ?cleaned_prompt, "assistant extraction result");

    // 创建一个新的请求对象，使用处理后的数据
    let mut processed_request = request.clone();
    processed_request.assistant_id = actual_assistant_id;
    processed_request.prompt = slash_parse_result.runtime_user_prompt.clone();

    let before_send_context = serde_json::json!({
        "conversationId": processed_request.conversation_id.clone(),
        "assistantId": processed_request.assistant_id,
        "prompt": processed_request.prompt.clone(),
        "source": relay_origin.as_deref().unwrap_or("chat_ui"),
        "relayOrigin": relay_origin.clone(),
        "attachments": processed_request.attachment_list.clone().unwrap_or_default(),
        "runtimeUserPromptPrefix": runtime_user_prompt_prefix.clone(),
        "metadata": {}
    });
    let before_send_result = PluginHookBus::new(app_handle.clone())
        .run_guard_filter("chat.beforeSend", before_send_context)
        .await
        .map_err(AppError::UnknownError)?;
    if fixed_input {
        let filtered=&before_send_result.context;
        if filtered["assistantId"].as_i64()!=Some(request.assistant_id)
            || filtered["prompt"].as_str()!=Some(request.prompt.as_str())
            || filtered["runtimeUserPromptPrefix"].as_str().is_some_and(|prefix|!prefix.is_empty())
            || filtered["attachments"].as_array().is_some_and(|files|!files.is_empty()) {
            return Err(AppError::UnknownError("插件改变了已确认的消息或执行人，请在目标会话中核对后发送".into()));
        }
    }
    if let Some(assistant_id) =
        before_send_result.context.get("assistantId").and_then(|value| value.as_i64())
    {
        processed_request.assistant_id = assistant_id;
    }
    if let Some(prompt) = before_send_result.context.get("prompt").and_then(|value| value.as_str()) {
        processed_request.prompt = prompt.to_string();
    }
    if let Some(prefix) = before_send_result
        .context
        .get("runtimeUserPromptPrefix")
        .and_then(|value| value.as_str())
    {
        runtime_user_prompt_prefix = Some(prefix.to_string());
    }
    if let Some(attachments) =
        before_send_result.context.get("attachments").and_then(|value| value.as_array())
    {
        let attachment_ids = attachments.iter().filter_map(|value| value.as_i64()).collect();
        processed_request.attachment_list = Some(attachment_ids);
    }

    crate::api::mobile_capability::ensure_assistant_execution(
        &app_handle, processed_request.assistant_id, "after_send_hook", &processed_request.conversation_id,
    ).await.map_err(AppError::UnknownError)?;

    // 管家会话的用户消息：引用了某份结果时带入对应工作的必要上下文；未引用时提供近期工作清单以便判断指代。
    let work_context = match (peer_turn || group_turn.is_some() || relay_origin.as_deref() == Some("internal"), processed_request.conversation_id.parse::<i64>()) {
        (false, Ok(id)) => crate::api::butler_work::turn_context(&app_handle, id, processed_request.quote.as_ref())
            .unwrap_or_else(|error| {
                warn!(conversation_id = id, error = %format!("{error:#}"), "failed to build butler work context");
                Default::default()
            }),
        _ => Default::default(),
    };
    // 本轮附加上下文（当前时间、外部渠道/插件前缀、工作记录、工作上下文、长期记忆）和用户原话一起存进正文末尾，
    // 之后逐字回放给模型，界面只显示原话。见 utils/turn_context.rs。
    // 输入框里 `#收藏名` 引用的小工具：代码与修改方式随本轮上下文给模型，会话建好后再放进工作区（见 artifacts::references）
    let artifact_references = crate::artifacts::references::prepare(
        &app_handle,
        processed_request.conversation_id.parse::<i64>().ok(),
        &processed_request.prompt,
    );
    let artifact_reference_sections: Vec<String> =
        artifact_references.iter().map(crate::artifacts::references::context_section).collect();
    let is_direct_user_turn = !(peer_turn || group_turn.is_some() || relay_origin.as_deref() == Some("internal"));
    let is_native_agent_assistant = crate::db::assistant_db::AssistantDatabase::new(&app_handle)
        .ok()
        .and_then(|db| db.get_assistant(processed_request.assistant_id).ok())
        .is_some_and(|a| a.assistant_type == Some(4));
    let turn_context_block = build_turn_context(
        &app_handle,
        processed_request.conversation_id.parse::<i64>().ok(),
        runtime_user_prompt_prefix.as_deref(),
        &artifact_reference_sections,
        group_turn,
        butler_goal_conversation,
        work_context.prefix.as_deref(),
        &processed_request.prompt,
        is_direct_user_turn,
        is_native_agent_assistant,
    )?;

    let template_engine = build_template_engine(&app_handle)
        .map_err(|e| AppError::UnknownError(format!("Failed to build template engine: {}", e)))?;
    let mut template_context = HashMap::new();

    let selected_text = state.inner().selected_text.lock().await.clone();
    template_context.insert("selected_text".to_string(), selected_text);
    if !processed_request.conversation_id.trim().is_empty() {
        template_context.insert(
            "conversation_id".to_string(),
            processed_request.conversation_id.trim().to_string(),
        );
    }

    let app_handle_clone = app_handle.clone();
    let assistant_detail = get_assistant(app_handle_clone, processed_request.assistant_id)
        .map_err(|error| AppError::UnknownError(format!(
            "读取助手配置失败（assistant_id={}, conversation_id={}）：{error}",
            processed_request.assistant_id, processed_request.conversation_id
        )))?;
    let assistant_prompt_origin = &assistant_detail.prompts.first().ok_or_else(|| {
        AppError::UnknownError(format!(
            "读取助手提示词失败（assistant_id={}, conversation_id={}）：助手没有提示词记录，请检查配置",
            processed_request.assistant_id, processed_request.conversation_id
        ))
    })?.prompt;
    let assistant_prompt_result =
        template_engine.parse(&assistant_prompt_origin, &template_context).await;
    debug!(
        assistant_prompt_result = assistant_prompt_result.as_str(),
        "assistant prompt after template"
    );

    if assistant_detail.model.is_empty() {
        return Err(AppError::NoModelFound);
    }

    let override_mcp_config =
        enforce_butler_mcp_override(&assistant_detail.assistant.name, override_mcp_config);

    // 收集 MCP 信息
    let mcp_info = collect_mcp_info_for_conversation(
        &app_handle,
        processed_request.assistant_id,
        override_mcp_config.as_ref(),
        None,
        processed_request.conversation_id.parse::<i64>().ok(),
    )
    .await?;

    let existing_conversation = processed_request.conversation_id.parse::<i64>().ok().and_then(|id| {
        ConversationDatabase::new(&app_handle).ok()?.conversation_repo().ok()?.read(id).ok().flatten()
    });
    let contact_id = existing_conversation.as_ref().filter(|c| cfg!(desktop) &&
        matches!(c.conversation_kind.as_str(), "butler_main" | "butler_contact")).map(|c| c.id);
    if peer_turn {
        let current_main = existing_conversation.as_ref().filter(|c| c.conversation_kind == "butler_main")
            .map(|c| crate::api::butler_api::is_current_butler_main_conversation(&app_handle,c))
            .transpose().map_err(AppError::UnknownError)?.unwrap_or(false);
        let accepted = cfg!(desktop) && existing_conversation.as_ref().is_some_and(|c|
            crate::api::butler_peer::accepts_peer_turn(&c.conversation_kind,c.butler_task_status.as_deref(),
                c.butler_task_finalized_at.is_some(),current_main));
        if !accepted {
            return Err(AppError::UnknownError("协作目标不是有效的桌面管家会话，或任务已结束".into()));
        }
    }

    // 按会话类型裁剪管家工具：普通会话去掉全部管家工具，成员会话去掉总管家专用工具
    let mcp_info = filter_butler_tools_for_kind(
        mcp_info,
        existing_conversation.as_ref().map(|c| c.conversation_kind.as_str()),
    );

    info!(
        enabled_servers = mcp_info.enabled_servers.len(),
        native_toolcall = mcp_info.use_native_toolcall,
        "MCP configuration"
    );
    let is_native_toolcall = mcp_info.use_native_toolcall;

    // 模型解析失败时这里只当作未联网，真正的错误由后面的模型解析如实报出。
    let web_enabled = assistant_detail.assistant.assistant_type != Some(4)
        && LLMDatabase::new(&app_handle).ok()
            .and_then(|db| resolve_ask_model_detail(&db, processed_request.override_model_id.as_deref(), &assistant_detail).ok())
            .is_some_and(|model| deepseek_web::enabled(&model));
    let (assistant_prompt_result, native_butler_role, butler_mode_conversation) = compose_conversation_instructions(
        &app_handle, &assistant_detail, assistant_prompt_result, &mcp_info, existing_conversation.as_ref(),
        &processed_request.conversation_id, override_prompt.as_deref(),
    ).await?;

    let mut mcp_info = mcp_info;
    let search_servers = deepseek_web::filter_search(&mut mcp_info, web_enabled);
    let _need_generate_title = processed_request.conversation_id.is_empty();
    let request_prompt_result = if group_turn.is_some() || fixed_input {
        processed_request.prompt.clone()
    } else {
        compose_user_message_with_active_skills(
            &template_engine.parse(&slash_parse_result.runtime_user_prompt, &template_context).await,
            &slash_parse_result.active_skills,
        )
    };
    // 附加上下文不再作为前缀临时拼接：它由 initialize_conversation 接在正文末尾并一起存储。
    let runtime_prompt_result = request_prompt_result.clone();
    let display_prompt_result = if group_turn.is_some() || fixed_input {
        processed_request.prompt.clone()
    } else {
        compose_user_message_with_active_skills(
            &template_engine.parse(&slash_parse_result.display_prompt, &template_context).await,
            &slash_parse_result.active_skills,
        )
    };
    let active_skill_attachments = persist_active_skill_attachments(
        &app_handle,
        build_active_skill_attachments(&slash_parse_result.active_skills)?,
    )?;

    let app_handle_clone = app_handle.clone();
    // A task window can also send ordinary messages, not only followups. Hold the same
    // task admission lock used by scoped cancellation until token/runtime publication
    // finishes, so an old input cannot cancel a newly admitted task-window turn.
    let _task_admission = if let Some(task) = existing_conversation.as_ref()
        .filter(|c| matches!(c.conversation_kind.as_str(), "butler_task" | crate::db::butler_group::MEMBER_KIND)) {
        Some(crate::api::butler_peer::admit_turn(task.id).await)
    } else { None };
    // 群成员会话只接收群聊调度写入的聊天记录；群聊调度也只能写入群成员会话。
    let is_group_member = existing_conversation.as_ref()
        .is_some_and(|c| c.conversation_kind == crate::db::butler_group::MEMBER_KIND);
    if is_group_member != group_turn.is_some() {
        return Err(AppError::UnknownError(if is_group_member {
            "这是群聊成员的执行会话，只能在群聊里发言".to_string()
        } else {
            format!("群聊回复只能发送给群成员会话：conversation={}", processed_request.conversation_id)
        }));
    }
    if let Some(task) = existing_conversation.as_ref().filter(|c| c.conversation_kind == "butler_task") {
        let db = ConversationDatabase::new(&app_handle)?;
        crate::db::butler_control::ensure_turn(&db.get_connection()?, task.id)
            .map_err(|e| AppError::UnknownError(e.to_string()))?;
    }
    if peer_turn && _task_admission.is_some() {
        let id = existing_conversation.as_ref().unwrap().id;
        let current = ConversationDatabase::new(&app_handle)?.conversation_repo()?.read(id)?
            .ok_or_else(|| AppError::UnknownError("协作目标任务已删除".into()))?;
        if !crate::api::butler_peer::accepts_peer_turn(&current.conversation_kind,
            current.butler_task_status.as_deref(),current.butler_task_finalized_at.is_some(),false) {
            return Err(AppError::UnknownError("协作目标任务已结束，未继续投递".into()));
        }
        if crate::api::butler_peer::defer_if_busy(&app_handle,id,relay_origin.as_deref().unwrap_or_default())
            .await.map_err(|e|AppError::UnknownError(e.to_string()))? {
            return Ok(AiResponse {user_message_id: None, conversation_id:id,request_prompt_result_with_context:String::new(),error_message:None});
        }
    }
    let admission = if let Some(id) = contact_id {
        let guard = crate::api::butler_peer::admit_turn(id).await;
        // 内部续跑在准入锁内做最终检查：与用户消息互斥，避免同时开始执行
        if relay_origin.as_deref() == Some("internal")
            && existing_conversation.as_ref().is_some_and(|c| c.conversation_kind == "butler_main")
        {
            if let Some(reason) = crate::api::butler_api::internal_turn_busy_reason(&app_handle, id).await {
                return Err(AppError::UnknownError(reason));
            }
        }
        if peer_turn && crate::api::butler_peer::defer_if_busy(&app_handle,id,relay_origin.as_deref().unwrap_or_default())
            .await.map_err(|e|AppError::UnknownError(e.to_string()))? {
            return Ok(AiResponse{ user_message_id: None, conversation_id:id, request_prompt_result_with_context:String::new(), error_message:None });
        }
        Some(guard)
    } else { None };
    let mut user_metadata = work_context.metadata.clone();
    let interrupt = native_queue::DELIVERY.try_with(Option::is_some).unwrap_or(false);
    if interrupt {
        user_metadata.get_or_insert_with(|| serde_json::json!({}))["delivered_interrupt"] = true.into();
    }
    #[cfg(desktop)]
    if remote_chat {
        crate::host_bridge::chat::check_before_execution(&app_handle,processed_request.assistant_id).await
            .map_err(|e| AppError::UnknownError(e.to_string()))?;
    }
    if let Some(key) = processed_request.client_request_id {
        user_metadata.get_or_insert_with(|| serde_json::json!({}))["client_request_id"] = serde_json::json!(key);
    }
    let steering = native_queue::STEER_TARGET.try_with(|target| target.is_some()).unwrap_or(false);
    let _config_feature_map = feature_config_state.config_feature_map.lock().await.clone();
    let ready_interrupt = if interrupt && !steering && assistant_detail.assistant.assistant_type == Some(4) {
        let conversation_id = processed_request.conversation_id.parse::<i64>()
            .map_err(|_| AppError::UnknownError("插队消息缺少目标会话".into()))?;
        Some(crate::api::ai::agent_driver::prepare_interrupt(app_handle.clone(), window.clone(),
            crate::api::ai::agent_driver::AgentTurnRequest {
                assistant: &assistant_detail, conversation_id, native_butler_role: native_butler_role.clone(),
                source_message_id: None, prompt: runtime_prompt_result.clone(), display_prompt: processed_request.prompt.clone(),
                override_model_id: processed_request.override_model_id.clone(), overrides: &override_model_config,
                feature_configs: &_config_feature_map, messages: &[],
            },
        ).await?)
    } else { None };
    let (
        conversation_id,
        _new_message_id,
        user_message_id,
        request_prompt_result_with_context,
        init_message_list,
        init_message_ids,
        init_db_token_counts,
    ) = initialize_conversation(
        &app_handle_clone,
        &processed_request,
        &assistant_detail,
        assistant_prompt_result,
        display_prompt_result,
        runtime_prompt_result.clone(),
        turn_context_block.as_deref(),
        override_prompt.clone(),
        active_skill_attachments,
        &mcp_info,
        relay_origin.as_deref(),
        user_metadata.as_ref().map(|value| value.to_string()),
    )
    .await?;
    #[cfg(desktop)]
    if !remote_chat && !confirmed_proposal
        && assistant_detail.assistant.assistant_type.unwrap_or(0) == 0
    {
        // 协作投递已由 write_input 核实归属。只登记执行会话，不带入发起方的授权。
        if peer_turn && contact_id == Some(conversation_id) {
            let db = MCPDatabase::new(&app_handle)?;
            crate::mcp::chat_review::bind_peer_turn(
                &db.conn, actual_assistant_id, conversation_id, user_message_id,
            ).map_err(|e| AppError::UnknownError(format!("登记会话 {conversation_id} 协作输入 {user_message_id} 失败：{e}")))?;
        } else if relay_origin.is_none() && crate::mcp::chat_review::chat_window(window.label()) {
            let initial = if request.conversation_id.is_empty() && request.assistant_id == actual_assistant_id {
                override_mcp_config.as_ref().and_then(|c| c.initial_review_mode)
            } else {
                None
            };
            crate::mcp::chat_review::bind_local_turn(
                &app_handle, actual_assistant_id, conversation_id, user_message_id, initial,
            ).map_err(AppError::UnknownError)?;
        }
    }
    #[cfg(desktop)]
    if remote_chat {
        crate::host_bridge::chat::bind_message(&app_handle,conversation_id,user_message_id,request.conversation_id.is_empty()).await
            .map_err(|e| AppError::UnknownError(e.to_string()))?;
    }
    crate::artifacts::references::apply(&app_handle, conversation_id, &artifact_references);
    if request.conversation_id.is_empty() {
        if let Some(key) = request.client_request_id {
            let _ = window.emit_to(window.label(), "composer_conversation_created", serde_json::json!({
                "client_request_id": key, "conversation_id": conversation_id, "message_id": user_message_id,
            }));
        }
    }
    if let Some(revision)=processed_request.butler_goal_revision {
        let conn=ConversationDatabase::new(&app_handle)?.get_connection()?;
        crate::db::butler_goal::assert_current(&conn,conversation_id,revision).map_err(|e|AppError::UnknownError(e.to_string()))?;
        crate::db::butler_goal::bind_turn(&conn,conversation_id,user_message_id,revision).map_err(|e|AppError::UnknownError(e.to_string()))?;
    }
    if admission.is_some() && !steering {
        activity_manager.set_user_pending(&app_handle, conversation_id, user_message_id).await;
    }
    // Keep admission through actor submission / abort-handle registration: a peer
    // interrupt must be able to cancel the turn whose pending state it sees.
    let initial_message_ids_for_after_response = init_message_ids.clone();

    let _ = PluginHookBus::new(app_handle.clone())
        .emit_event(
            "chat.afterUserMessageCreated",
            serde_json::json!({
                "conversationId": conversation_id,
                "messageId": user_message_id,
                "assistantId": processed_request.assistant_id,
                "prompt": request_prompt_result_with_context.clone(),
                "metadata": {}
            }),
        )
        .await;

    if contact_id.is_none() && !steering {
        activity_manager.set_user_pending(&app_handle, conversation_id, user_message_id).await;
    }
    if butler_mode_conversation && !steering {
        crate::api::butler_progress::begin_turn(&app_handle, conversation_id, user_message_id, &processed_request.prompt).await;
    }
    if let Err(error) = maybe_schedule_butler_feishu_relay_for_aipp_turn(
        &app_handle,
        conversation_id,
        user_message_id.saturating_sub(1),
        if peer_turn || group_turn.is_some() { Some("internal") } else { relay_origin.as_deref() },
    )
    .await
    {
        warn!(
            conversation_id,
            user_message_id,
            error = %error,
            "failed to schedule butler feishu relay scope"
        );
    }

    if steering {
        return Ok(AiResponse { user_message_id: Some(user_message_id), conversation_id, request_prompt_result_with_context, error_message: None });
    }

    let execution_cancel_token = Some(message_token_manager.reset_cancel_token(conversation_id).await);

    // 总是启动流式处理，即使没有预先创建消息
    let _request_prompt_result_with_context_clone = request_prompt_result_with_context.clone();

    let app_handle_clone = app_handle.clone();

    // 检查是否是 ACP 助手类型（assistant_type === 4）
    // 这个检查必须在获取 model_detail 之前，因为 ACP 助手可能没有有效的模型配置
    if assistant_detail.assistant.assistant_type == Some(4) {
        let turn = crate::api::ai::agent_driver::AgentTurnRequest { source_message_id: Some(user_message_id), native_butler_role,
                assistant: &assistant_detail,
                conversation_id,
                // 与存进会话的用户消息一致：原话后接本轮附加上下文（附件由驱动另行处理）。
                prompt: crate::utils::turn_context::append(&runtime_prompt_result, turn_context_block.as_deref()),
                display_prompt: processed_request.prompt,
                override_model_id: processed_request.override_model_id,
                overrides: &override_model_config,
                feature_configs: &_config_feature_map,
                messages: &init_message_list,
            };
        let response = match ready_interrupt {
            Some(ready) => ready.send(turn).await,
            None => crate::api::ai::agent_driver::send_turn(app_handle.clone(), window.clone(), turn).await,
        };
        return response.map(|mut response| {
            response.user_message_id = Some(user_message_id);
            response
        });
    }

    // 非 ACP 助手，继续原有流程
    // 在异步任务外获取模型详情（避免线程安全问题）
    let llm_db = LLMDatabase::new(&app_handle).map_err(AppError::from)?;

    // 检查是否需要覆盖模型。
    // 此时对话和用户消息已经落库：解析失败不能直接返回 Err（前端拿不到 conversation_id，
    // 新对话要重启后才出现），也绝不能静默换用其他模型；而是把明确的错误写进对话并返回该对话。
    let model_detail = match resolve_ask_model_detail(
        &llm_db,
        processed_request.override_model_id.as_deref(),
        &assistant_detail,
    ) {
        Ok(detail) => detail,
        Err(error_text) => {
            warn!(conversation_id, error = %error_text, "ask_ai model resolution failed after conversation init");
            report_pre_request_error_in_conversation(
                &app_handle,
                conversation_id,
                &error_text,
            )
            .await;
            return Ok(AiResponse {
                user_message_id: Some(user_message_id),
                conversation_id,
                request_prompt_result_with_context: processed_request.prompt,
                error_message: Some(error_text),
            });
        }
    };

    // 为标准模型的异步任务克隆窗口句柄
    let window_clone = window.clone(); // 在移动之前克隆
    let model_id = model_detail.model.id; // 提前获取模型ID
    let provider_id = model_detail.provider.id;
    let model_code = model_detail.model.code.clone(); // 提前获取模型代码
    let model_request_mode = model_detail.model.request_mode.clone(); // 提前获取模型请求模式
    let model_configs = model_detail.configs.clone(); // 提前获取模型配置
    let provider_api_type = model_detail.provider.api_type.clone(); // 提前获取API类型
    let assistant_model_configs = assistant_detail.model_configs.clone(); // 提前获取助手模型配置

    info!(
        "ask_ai: provider_api_type={}, conversation_id={}, assistant_id={}",
        provider_api_type, conversation_id, request.assistant_id
    );

    let task_handle = tokio::spawn(async move {
        use futures::FutureExt;
        const MODEL_REQUEST: &str = "发送模型请求";
        let mut stage = "初始化会话数据库";
        let outcome = std::panic::AssertUnwindSafe(async {
        // 直接创建数据库连接（避免线程安全问题）
        let conversation_db = ConversationDatabase::new(&app_handle_clone)?;

        // 构建聊天配置
        // 从配置中获取网络代理和超时设置
        let network_proxy = get_network_proxy_from_config(&_config_feature_map);
        let request_timeout = get_request_timeout_from_config(&_config_feature_map);

        // 检查供应商是否启用了代理
        let proxy_enabled = model_configs
            .iter()
            .find(|config| config.name == "proxy_enabled")
            .and_then(|config| config.value.parse::<bool>().ok())
            .unwrap_or(false);

        // 创建一个临时的 ModelDetail 用于配置合并
        let temp_model_detail = crate::db::llm_db::ModelDetail {
            model: crate::db::llm_db::LLMModel {
                id: model_id,
                name: model_code.clone(),
                code: model_code.clone(),
                llm_provider_id: 0,         // 临时值
                description: String::new(), // 临时值
                vision_support: false,      // 临时值
                audio_support: false,       // 临时值
                video_support: false,       // 临时值
                request_mode: model_request_mode.clone(),
            },
            provider: crate::db::llm_db::LLMProvider {
                id: 0,               // 临时值
                name: String::new(), // 临时值
                api_type: provider_api_type.clone(),
                description: String::new(), // 临时值
                is_official: false,         // 临时值
                is_enabled: true,           // 临时值
            },
            configs: model_configs.clone(),
        };

        let model_config_clone = ConfigBuilder::merge_model_configs(
            assistant_model_configs,
            &temp_model_detail,
            override_model_config,
        );

        let config_map = model_config_clone
            .iter()
            .filter_map(|config| {
                config.value.as_ref().map(|value| (config.name.clone(), value.clone()))
            })
            .collect::<HashMap<String, String>>();

        let stream = crate::api::ai::config::stream_enabled(config_map.get("stream").map(String::as_str));

        let model_name = config_map.get("model").cloned().unwrap_or_else(|| model_code.clone());

        let openai_cache_context = OpenAiCacheContext {
            provider_id,
            provider_api_type: provider_api_type.clone(),
            model_code: model_code.clone(),
            request_mode: model_request_mode.clone(),
            assistant_id: processed_request.assistant_id,
            conversation_id,
        };
        let chat_options = ConfigBuilder::build_chat_options(
            &config_map,
            Some(&_config_feature_map),
            Some(&openai_cache_context),
        );
        let force_non_native_for_invalid_tool_args =
            has_missing_required_parameter_tool_error_in_message_list(&init_message_list);
        if force_non_native_for_invalid_tool_args {
            warn!(
                conversation_id,
                "detected missing required parameter tool error in history; forcing non-native ask_ai"
            );
        }

        stage = "创建模型客户端";
        let client = genai_client::create_client_with_config(
            Some((&app_handle_clone, conversation_id)),
            &crate::api::copilot_token_manager::prepare_provider_configs(
                &app_handle_clone,
                &provider_api_type,
                &model_configs,
                network_proxy.as_deref(),
            )
            .await
            .map_err(|e| AppError::ProviderError(e))?,
            &model_code,
            &provider_api_type,
            Some(&model_request_mode),
            network_proxy.as_deref(),
            proxy_enabled,
            Some(request_timeout),
            stream,
            &_config_feature_map,
        )?;

        // 动态判断是否有可用的工具
        let has_available_tools = is_native_toolcall
            && !mcp_info.enabled_servers.is_empty()
            && !force_non_native_for_invalid_tool_args;

        let provider_api_type_lc = provider_api_type.to_lowercase();
        let is_openai_like =
            provider_api_type_lc == "openai" || provider_api_type_lc == "openai_api";
        let capture_content = stream && model_request_mode.eq_ignore_ascii_case("responses");

        let capture_reasoning_content = stream
            && is_openai_like
            && has_available_tools
            && config_map.contains_key("reasoning_effort");

        let mut chat_config = ChatConfig {
            model_name,
            stream,
            chat_options: chat_options
                .with_normalize_reasoning_content(true)
                .with_include_reasoning(capture_reasoning_content)
                .with_stream_accumulation(capture_content || has_available_tools), // 动态设置
            client,
        };

        info!(
            model = chat_config.model_name,
            stream = chat_config.stream,
            has_tools = has_available_tools,
            provider_api_type = %provider_api_type,
            capture_content = capture_content,
            capture_reasoning_content = capture_reasoning_content,
            is_openai_like = is_openai_like,
            force_non_native_for_invalid_tool_args,
            "chat configuration established"
        );

        let tool_call_strategy = select_tool_call_strategy(has_available_tools);
        let tool_config = build_tool_config(
            &app_handle_clone,
            &mcp_info,
            has_available_tools,
            Some(conversation_id),
        );

        let all_messages_for_stateful = match conversation_db.message_repo() {
            Ok(repo) => repo.list_by_conversation_id(conversation_id).unwrap_or_else(|error| {
                warn!(
                    conversation_id,
                    error = %error,
                    "failed to read messages for OpenAI Responses stateful selector"
                );
                Vec::new()
            }),
            Err(error) => {
                warn!(
                    conversation_id,
                    error = %error,
                    "failed to open message repo for OpenAI Responses stateful selector"
                );
                Vec::new()
            }
        };
        let has_unfinished_tool_call = has_active_mcp_calls(&app_handle_clone, conversation_id);
        let init_message_ids_for_stateful = init_message_ids.clone();

        // Context budget management with LLM compaction
        stage = "构建模型上下文";
        let budget = ContextBudget::from_config(&_config_feature_map);
        let is_butler = is_butler_system_assistant_name(&assistant_detail.assistant.name);
        let checkpoint_store = AppCheckpointStore { app: &app_handle_clone, db: &conversation_db };
        let compaction_ctx = CompactionContext {
            source_message_id: Some(user_message_id),
            cancel_token: execution_cancel_token.clone(),
            client: &chat_config.client,
            model_name: &chat_config.model_name,
            model_id: Some(model_id),
            conversation_id,
            checkpoint_store: &checkpoint_store,
            summary_role: context_summary_role(&conversation_db, conversation_id, is_butler),
            require_complete_summary: is_butler || requires_complete_context_summary(&conversation_db, conversation_id),
            message_ids: init_message_ids,
        };
        emit_chat_context_event(
            &app_handle_clone,
            "chat.beforeBuildContext",
            conversation_id,
            processed_request.assistant_id,
            &init_message_list,
        )
        .await;
        let fit_result = fit_chat_context(
            &app_handle_clone,
            init_message_list,
            &budget,
            &init_db_token_counts,
            compaction_ctx,
            &mcp_info,
            has_available_tools,
        )
        .await?;
        emit_chat_context_event(
            &app_handle_clone,
            "chat.afterBuildContext",
            conversation_id,
            processed_request.assistant_id,
            &fit_result.messages,
        )
        .await;
        stage = "执行 chat.beforeModelRequest";
        let init_message_list = run_before_model_request_hook(
            &app_handle_clone,
            conversation_id,
            processed_request.assistant_id,
            fit_result.messages,
        )
        .await?;
        if fit_result.estimated_tokens > 0 {
            debug!(
                conversation_id,
                estimated_tokens = fit_result.estimated_tokens,
                compacted = fit_result.compacted,
                "context budget fit result for ask_ai"
            );
        }

        let (request_message_list, previous_response_id, store_response, instructions) =
            maybe_select_openai_responses_stateful_messages(
                &_config_feature_map,
                &provider_api_type,
                &model_request_mode,
                conversation_id,
                &init_message_list,
                &init_message_ids_for_stateful,
                &all_messages_for_stateful,
                false,
                has_unfinished_tool_call,
                has_available_tools,
            );
        let (request_message_list, instructions) = prepare_openai_responses_request_messages(
            &provider_api_type,
            &model_request_mode,
            request_message_list,
            instructions,
        );
        stage = "回填工具结果";
        let request_message_list = backfill_request_message_list(
            &app_handle_clone,
            conversation_id,
            request_message_list,
            true,
        )
        .await?;

        validate_request_documents(&request_message_list, &model_code, &provider_api_type, &model_request_mode)?;
        let ChatRequestBuildResult { mut chat_request, tool_name_mapping } =
            build_chat_request_from_messages(&request_message_list, tool_call_strategy, tool_config);
        deepseek_web::configure(web_enabled, &search_servers, provider_api_type == "deepseek" && model_code == "deepseek-flash", &mut chat_request, &mut chat_config.chat_options);
        apply_anthropic_prompt_cache_breakpoints(
            &mut chat_request,
            &model_code,
            &provider_api_type,
            &model_request_mode,
            &_config_feature_map,
        );
        let chat_request = apply_openai_responses_stateful_request_options(
            chat_request,
            previous_response_id,
            store_response,
            instructions,
        );

        stage = MODEL_REQUEST;
        if chat_config.stream {
            // 使用 genai 流式处理
            crate::db::butler_goal::OUTPUT_SOURCE.scope(Some(user_message_id), ai_handle_stream_chat(
                &chat_config.client,
                &chat_config.model_name,
                &chat_request,
                &chat_config.chat_options,
                conversation_id,
                &conversation_db,
                &window_clone,
                &app_handle_clone,
                _need_generate_title,
                processed_request.prompt.clone(),
                _config_feature_map.clone(),
                None,                      // 普通ask_ai不需要复用generation_group_id
                None,                      // 普通ask_ai不需要parent_group_id
                model_id,                  // 传递模型ID
                model_code.clone(),        // 传递模型名称
                override_mcp_config,       // MCP override配置
                tool_name_mapping.clone(), // 工具名称映射表
            ))
            .await?;
        } else {
            // Use genai non-streaming
            crate::db::butler_goal::OUTPUT_SOURCE.scope(Some(user_message_id), ai_handle_non_stream_chat(
                &chat_config.client,
                &chat_config.model_name,
                &chat_request,
                &chat_config.chat_options,
                conversation_id,
                &conversation_db,
                &window_clone,
                &app_handle_clone,
                _need_generate_title,
                processed_request.prompt.clone(),
                _config_feature_map.clone(),
                None,                // 普通ask_ai不需要复用generation_group_id
                None,                // 普通ask_ai不需要parent_group_id
                model_id,            // 传递模型ID
                model_code.clone(),  // 传递模型名称
                override_mcp_config, // MCP override配置
                tool_name_mapping,   // 工具名称映射表
            ))
            .await?;
        }

        let _ = PluginHookBus::new(app_handle_clone.clone())
            .emit_event(
                "chat.afterResponseCompleted",
                {
                    let initial_ids: std::collections::HashSet<i64> = initial_message_ids_for_after_response.iter().copied().collect();
                    let assistant_message_id = ConversationDatabase::new(&app_handle_clone)
                        .ok()
                        .and_then(|db| db.message_repo().ok())
                        .and_then(|repo| repo.list_by_conversation_id(conversation_id).ok())
                        .and_then(|messages| messages.into_iter()
                            .filter(|(message, _)| {
                                (message.message_type == "response" || message.message_type == "assistant")
                                    && !initial_ids.contains(&message.id)
                            })
                            .max_by_key(|(message, _)| message.created_time)
                            .map(|(message, _)| message.id));
                    serde_json::json!({
                    "conversationId": conversation_id,
                    "userMessageId": user_message_id,
                    "assistantMessageId": assistant_message_id,
                    "assistantId": processed_request.assistant_id,
                    "modelId": model_id,
                    "modelCode": model_code,
                    "metadata": {}
                    })
                },
            )
            .await;

        Ok::<(), anyhow::Error>(())
        }).catch_unwind().await;

        let failure = match outcome {
            Ok(Ok(())) => return Ok(()),
            // The model handlers already persist and notify their final request errors.
            Ok(Err(error)) if error.is::<crate::api::ai::chat::ReportedChatError>() => {
                error!(conversation_id, model = %model_code, error = %format!("{error:#}"), "model request failed");
                return Err(error);
            }
            Ok(Err(error)) => format!("{error:#}"),
            Err(panic) => {
                let detail = panic.downcast_ref::<String>().map(String::as_str)
                    .or_else(|| panic.downcast_ref::<&str>().copied()).unwrap_or("panic 未提供文本原因");
                format!("后台任务 panic: {detail}")
            }
        };
        let message = format!("{stage}失败（conversation_id={conversation_id}, provider={provider_api_type}, model={model_code}）：{failure}");
        error!(conversation_id, error = %message, "ask_ai background task failed");
        report_pre_request_error_in_conversation(&app_handle_clone, conversation_id, &message).await;
        Err(anyhow::anyhow!(message))
    });

    // Store the task handle for proper cancellation
    message_token_manager.store_task_handle(conversation_id, task_handle).await;

    info!("Ask AI end");

    Ok(AiResponse { user_message_id: Some(user_message_id), conversation_id, request_prompt_result_with_context, error_message: None })
}

#[instrument(skip(app_handle, feature_config_state, window, tool_result), fields(conversation_id = %conversation_id, assistant_id, tool_call_id))]
pub(crate) async fn tool_result_continue_ask_ai_impl(
    app_handle: tauri::AppHandle,
    feature_config_state: State<'_, FeatureConfigState>,
    window: tauri::Window,
    conversation_id: String,
    assistant_id: i64,
    tool_call_id: String,
    tool_result: String,
    source_message_id: Option<i64>,
) -> Result<AiResponse, AppError> {
    info!("Tool result continuation start");
    debug!(
        tool_result_preview = tool_result.chars().take(200).collect::<String>(),
        "incoming tool result (truncated)"
    );

    let conversation_id_i64 = conversation_id.parse::<i64>()?;
    let execution_cancel_token = app_handle.state::<MessageTokenManager>().get_cancel_token(conversation_id_i64).await;
    crate::api::ai::context_manager::summarizer::ensure_summary_execution(&|| Ok(()), execution_cancel_token.as_ref())?;
    // A delayed tool result is part of the original execution, not a new user
    // request. Keep its cancellation token cancelled instead of reviving it.
    let db = ConversationDatabase::new(&app_handle).map_err(AppError::from)?;
    crate::db::butler_control::ensure_turn(&db.get_connection()?, conversation_id_i64)
        .map_err(|e| AppError::UnknownError(e.to_string()))?;
    let _admission = crate::api::assistant_api::type_switch::admit(assistant_id)?;
    crate::api::assistant_api::type_switch::ensure_writable(&db.get_connection()?, conversation_id_i64)?;
    validate_continuation_identity(&db.get_connection()?, conversation_id_i64, source_message_id)?;


    // Get conversation details (validate exists)
    let _conversation = db
        .conversation_repo()
        .unwrap()
        .read(conversation_id_i64)
        .map_err(AppError::from)?
        .ok_or_else(|| AppError::DatabaseError("对话未找到".to_string()))?;

    // Get assistant details
    let assistant_detail = get_assistant(app_handle.clone(), assistant_id).unwrap();
    if assistant_detail.model.is_empty() {
        return Err(AppError::NoModelFound);
    }

    // Create tool_result message in database
    let tool_result_content = format!(
        "Tool execution completed:\n\nTool Call ID: {}\nResult:\n{}",
        tool_call_id, tool_result
    );
    let now = chrono::Utc::now();

    // 查找对应的 response 消息的 generation_group_id，使 tool_result 与 response 同组
    let all_msgs_for_group =
        db.message_repo().unwrap().list_by_conversation_id(conversation_id_i64)?;
    let tool_result_group_id = all_msgs_for_group
        .iter()
        .filter(|(m, _)| m.message_type == "response")
        .max_by_key(|(m, _)| m.id)
        .and_then(|(m, _)| m.generation_group_id.clone());
    let existing_tool_result_message =
        find_existing_tool_result_message(&all_msgs_for_group, &tool_call_id);
    let tool_result_message = if let Some(mut existing_message) = existing_tool_result_message {
        existing_message.content = tool_result_content.clone();
        existing_message.finish_time = Some(now);
        if existing_message.start_time.is_none() {
            existing_message.start_time = Some(now);
        }
        db.message_repo().unwrap().update(&existing_message)?;
        existing_message
    } else {
        let tool_result_message = add_message(
            &app_handle,
            None,
            conversation_id_i64,
            "tool_result".to_string(),
            tool_result_content.clone(),
            Some(assistant_detail.model[0].id),
            Some(assistant_detail.model[0].model_code.clone()),
            Some(now),
            Some(now),
            0,
            tool_result_group_id,
            None,
        )?;

        let add_event = ConversationEvent {
            r#type: "message_add".to_string(),
            data: serde_json::to_value(MessageAddEvent {
                message_id: tool_result_message.id,
                message_type: "tool_result".to_string(),
            })
            .unwrap(),
        };
        let _ =
            window.emit(format!("conversation_event_{}", conversation_id_i64).as_str(), add_event);
        tool_result_message
    };

    // 2) message_update (is_done = true)
    let update_event = ConversationEvent {
        r#type: "message_update".to_string(),
        data: serde_json::to_value(MessageUpdateEvent {
            message_id: tool_result_message.id,
            message_type: "tool_result".to_string(),
            content: tool_result_message.content.clone(),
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
        window.emit(format!("conversation_event_{}", conversation_id_i64).as_str(), update_event);

    if (_conversation.conversation_kind == crate::db::butler_group::MEMBER_KIND
        && yield_to_group_interjection(&app_handle, &db, conversation_id_i64, source_message_id).await?)
        || try_dispatch_queued_message(&app_handle, &window, conversation_id_i64, true).await
        || crate::api::butler_peer::after_model_tools(&app_handle, conversation_id_i64, source_message_id).await? {
        info!(
            conversation_id = conversation_id_i64,
            tool_call_id = %tool_call_id,
            "interrupt queued message dispatched before tool-result continuation"
        );
        return Ok(AiResponse {
            user_message_id: None,
            conversation_id: conversation_id_i64,
            request_prompt_result_with_context: "Queued interrupt message dispatched".to_string(),
            error_message: None,
        });
    }

    crate::db::butler_control::ensure_execution(
        &db.get_connection()?, conversation_id_i64, source_message_id,
    ).map_err(|e| AppError::UnknownError(e.to_string()))?;

    // Get all existing messages
    let all_messages = db.message_repo().unwrap().list_by_conversation_id(conversation_id_i64)?;

    // 使用 get_latest_branch_messages 获取最新分支的消息（正确过滤掉废弃分支）
    let latest_branch = crate::api::ai::summary::get_latest_branch_messages(&all_messages);
    debug!(
        total_messages = all_messages.len(),
        branch_messages = latest_branch.len(),
        "filtered messages to latest branch for tool_result_continue"
    );

    // 复用当前分支中最近一条 assistant response 的 generation_group_id，
    // 这样工具调用、工具结果和续写响应仍然归属于同一个逻辑 generation。
    let reuse_generation_group_id: Option<String> = latest_branch
        .iter()
        .filter(|msg| msg.message_type == "response")
        .max_by_key(|msg| msg.id)
        .and_then(|m| m.generation_group_id.clone());

    let (init_message_list, init_metadata) =
        build_message_list_with_metadata_from_db(&all_messages, BranchSelection::LatestBranch);

    let override_mcp_config = enforce_butler_mcp_override(&assistant_detail.assistant.name, None);

    // 收集 MCP 信息
    let mcp_info = collect_mcp_info_for_conversation(
        &app_handle,
        assistant_id,
        override_mcp_config.as_ref(),
        None,
        Some(conversation_id_i64),
    )
    .await?;

    // 按会话类型裁剪管家工具：普通会话去掉全部管家工具，成员会话去掉总管家专用工具
    let conversation_kind = ConversationDatabase::new(&app_handle)
        .ok()
        .and_then(|db| db.conversation_repo().ok())
        .and_then(|repo| repo.read(conversation_id_i64).ok().flatten())
        .map(|c| c.conversation_kind);
    let mcp_info = filter_butler_tools_for_kind(mcp_info, conversation_kind.as_deref());
    let is_native_toolcall = mcp_info.use_native_toolcall;

    // Get model details (same as ask_ai)
    let llm_db = LLMDatabase::new(&app_handle).map_err(AppError::from)?;
    let provider_id = &assistant_detail.model[0].provider_id;
    let model_code = &assistant_detail.model[0].model_code;
    let model_detail = llm_db
        .get_model_for_request(provider_id, model_code)
        .map_err(|e| AppError::ProviderError(e.to_string()))?;

    let web_enabled = deepseek_web::enabled(&model_detail);
    let mut mcp_info = mcp_info;
    let search_servers = deepseek_web::filter_search(&mut mcp_info, web_enabled);
    let window_clone = window.clone();
    let model_id = model_detail.model.id;
    let provider_id = model_detail.provider.id;
    let model_code = model_detail.model.code.clone();
    let model_request_mode = model_detail.model.request_mode.clone();
    let model_configs = model_detail.configs.clone();
    let provider_api_type = model_detail.provider.api_type.clone();
    let assistant_model_configs = assistant_detail.model_configs.clone();

    // 获取配置
    let config_feature_map = feature_config_state.config_feature_map.lock().await.clone();

    let conversation_db = ConversationDatabase::new(&app_handle).map_err(AppError::from)?;
    // Build chat configuration (same as ask_ai)
    let temp_model_detail = crate::db::llm_db::ModelDetail {
        model: crate::db::llm_db::LLMModel {
            id: model_id,
            name: model_code.clone(),
            code: model_code.clone(),
            llm_provider_id: 0,
            description: String::new(),
            vision_support: false,
            audio_support: false,
            video_support: false,
            request_mode: model_request_mode.clone(),
        },
        provider: crate::db::llm_db::LLMProvider {
            id: 0,
            name: String::new(),
            api_type: provider_api_type.clone(),
            description: String::new(),
            is_official: false,
            is_enabled: true,
        },
        configs: model_configs.clone(),
    };

    let model_config_clone =
        ConfigBuilder::merge_model_configs(assistant_model_configs, &temp_model_detail, None);

    let config_map = model_config_clone
        .iter()
        .filter_map(|config| {
            config.value.as_ref().map(|value| (config.name.clone(), value.clone()))
        })
        .collect::<HashMap<String, String>>();

    let stream = crate::api::ai::config::stream_enabled(config_map.get("stream").map(String::as_str));

    let model_name = config_map.get("model").cloned().unwrap_or_else(|| model_code.clone());

    let openai_cache_context = OpenAiCacheContext {
        provider_id,
        provider_api_type: provider_api_type.clone(),
        model_code: model_code.clone(),
        request_mode: model_request_mode.clone(),
        assistant_id,
        conversation_id: conversation_id_i64,
    };
    let chat_options = ConfigBuilder::build_chat_options(
        &config_map,
        Some(&config_feature_map),
        Some(&openai_cache_context),
    );

    // 先计算强制降级条件
    let force_non_native_for_gemini_toolresult =
        provider_api_type == "openai" && model_code.to_lowercase().contains("gemini");
    let force_non_native_for_invalid_tool_args =
        has_missing_required_parameter_tool_error(&latest_branch);
    if force_non_native_for_invalid_tool_args {
        warn!(
            conversation_id = conversation_id_i64,
            "detected missing required parameter tool error; forcing non-native continuation"
        );
    }

    let client = genai_client::create_client_with_config(
        Some((&app_handle, conversation_id_i64)),
        &crate::api::copilot_token_manager::prepare_provider_configs(
            &app_handle,
            &provider_api_type,
            &model_configs,
            None,
        )
        .await
        .map_err(|e| AppError::ProviderError(e))?,
        &model_code,
        &provider_api_type,
        Some(&model_request_mode),
        None,
        false,
        None,
        stream,
        &config_feature_map,
    )
    .map_err(|e| {
        error!(error = %e, "failed to create client in tool_result_continue_ask_ai");
        e
    })?;

    // 动态判断是否有可用的工具（考虑强制降级的情况）
    let has_available_tools = is_native_toolcall
        && !mcp_info.enabled_servers.is_empty()
        && !force_non_native_for_gemini_toolresult
        && !force_non_native_for_invalid_tool_args;

    let provider_api_type_lc = provider_api_type.to_lowercase();
    let is_openai_like = provider_api_type_lc == "openai" || provider_api_type_lc == "openai_api";
    let capture_content = stream && model_request_mode.eq_ignore_ascii_case("responses");

    let capture_reasoning_content = stream
        && is_openai_like
        && has_available_tools
        && config_map.contains_key("reasoning_effort");

    let mut chat_config = ChatConfig {
        model_name,
        stream,
        chat_options: chat_options
            .with_normalize_reasoning_content(true)
            .with_include_reasoning(capture_reasoning_content)
            .with_stream_accumulation(capture_content || has_available_tools), // 动态设置
        client,
    };

    info!(
        model = chat_config.model_name,
        stream = chat_config.stream,
        has_tools = has_available_tools,
        provider_api_type = %provider_api_type,
        capture_content = capture_content,
        capture_reasoning_content = capture_reasoning_content,
        is_openai_like = is_openai_like,
        force_non_native_for_gemini_toolresult,
        force_non_native_for_invalid_tool_args,
        "chat configuration (tool_result_continue)"
    );

    info!(
        model = chat_config.model_name,
        stream = chat_config.stream,
        has_tools = has_available_tools,
        "chat configuration (tool_result_continue)"
    );

    let tool_call_strategy = select_tool_call_strategy(has_available_tools);
    let tool_config =
        build_tool_config(&app_handle, &mcp_info, has_available_tools, Some(conversation_id_i64));
    let init_message_ids_for_stateful = init_metadata.message_ids.clone();
    let has_unfinished_tool_call = has_active_mcp_calls(&app_handle, conversation_id_i64);

    // Context budget management with compaction for continuation
    let budget = ContextBudget::from_config(&config_feature_map);
    let is_butler_cont = is_butler_system_assistant_name(&assistant_detail.assistant.name);
    let checkpoint_store = AppCheckpointStore { app: &app_handle, db: &conversation_db };
    let compaction_ctx = CompactionContext {
            source_message_id: source_message_id,
            cancel_token: execution_cancel_token.clone(),
        client: &chat_config.client,
        model_name: &chat_config.model_name,
        model_id: Some(model_id),
        conversation_id: conversation_id_i64,
        checkpoint_store: &checkpoint_store,
        summary_role: context_summary_role(&conversation_db, conversation_id_i64, is_butler_cont),
        require_complete_summary: is_butler_cont || requires_complete_context_summary(&conversation_db, conversation_id_i64),
        message_ids: init_metadata.message_ids,
    };
    emit_chat_context_event(
        &app_handle,
        "chat.beforeBuildContext",
        conversation_id_i64,
        assistant_detail.assistant.id,
        &init_message_list,
    )
    .await;
    let fit_result = fit_chat_context(
        &app_handle,
        init_message_list,
        &budget,
        &init_metadata.db_token_counts,
        compaction_ctx,
        &mcp_info,
        has_available_tools,
    )
    .await?;
    emit_chat_context_event(
        &app_handle,
        "chat.afterBuildContext",
        conversation_id_i64,
        assistant_detail.assistant.id,
        &fit_result.messages,
    )
    .await;
    let init_message_list = run_before_model_request_hook(
        &app_handle,
        conversation_id_i64,
        assistant_detail.assistant.id,
        fit_result.messages,
    )
    .await?;
    if fit_result.compacted {
        info!(
            conversation_id = conversation_id_i64,
            estimated_tokens = fit_result.estimated_tokens,
            "compaction triggered in tool_result_continue"
        );
    }

    let (request_message_list, previous_response_id, store_response, instructions) =
        maybe_select_openai_responses_stateful_messages(
            &config_feature_map,
            &provider_api_type,
            &model_request_mode,
            conversation_id_i64,
            &init_message_list,
            &init_message_ids_for_stateful,
        &all_messages,
        false,
        has_unfinished_tool_call,
        has_available_tools,
    );
    let (request_message_list, instructions) = prepare_openai_responses_request_messages(
        &provider_api_type,
        &model_request_mode,
        request_message_list,
        instructions,
    );
    let request_message_list = backfill_request_message_list(
        &app_handle,
        conversation_id_i64,
        request_message_list,
        false,
    )
    .await?;

    validate_request_documents(&request_message_list, &model_code, &provider_api_type, &model_request_mode)?;
    let ChatRequestBuildResult { mut chat_request, tool_name_mapping } =
        build_chat_request_from_messages(&request_message_list, tool_call_strategy, tool_config);
    deepseek_web::configure(web_enabled, &search_servers, provider_api_type == "deepseek" && model_code == "deepseek-flash", &mut chat_request, &mut chat_config.chat_options);
    apply_anthropic_prompt_cache_breakpoints(
        &mut chat_request,
        &model_code,
        &provider_api_type,
        &model_request_mode,
        &config_feature_map,
    );
    let chat_request = apply_openai_responses_stateful_request_options(
        chat_request,
        previous_response_id,
        store_response,
        instructions,
    );

    if chat_config.stream {
        crate::db::butler_goal::OUTPUT_SOURCE.scope(source_message_id, ai_handle_stream_chat(
            &chat_config.client,
            &chat_config.model_name,
            &chat_request,
            &chat_config.chat_options,
            conversation_id_i64,
            &conversation_db,
            &window_clone,
            &app_handle,
            false,                             // no title generation needed
            String::new(),                     // no user prompt
            HashMap::new(),                    // no feature config needed
            reuse_generation_group_id.clone(), // 复用上一条assistant响应的generation_group_id
            None,                              // no parent_group_id
            model_id,
            model_code.clone(),
            override_mcp_config.clone(), // preserve Butler MCP override config
            tool_name_mapping.clone(),   // 工具名称映射表
        ))
        .await?;
    } else {
        crate::db::butler_goal::OUTPUT_SOURCE.scope(source_message_id, ai_handle_non_stream_chat(
            &chat_config.client,
            &chat_config.model_name,
            &chat_request,
            &chat_config.chat_options,
            conversation_id_i64,
            &conversation_db,
            &window_clone,
            &app_handle,
            false,                             // no title generation needed
            String::new(),                     // no user prompt
            HashMap::new(),                    // no feature config needed
            reuse_generation_group_id.clone(), // 复用上一条assistant响应的generation_group_id
            None,                              // no parent_group_id
            model_id,
            model_code.clone(),
            override_mcp_config,       // preserve Butler MCP override config
            tool_name_mapping.clone(), // 工具名称映射表
        ))
        .await?;
    }

    info!("Tool result continuation end");

    Ok(AiResponse {
        user_message_id: None,
        conversation_id: conversation_id_i64,
        request_prompt_result_with_context: format!("Tool result: {}", tool_result),
        error_message: None,
    })
}

/// 批量工具结果续写：不创建新的 tool_result 消息，只触发 AI 续写
/// 用于 send_mcp_tool_results 已经创建了所有 tool_result 消息后的续写
#[instrument(skip(app_handle, feature_config_state, window), fields(conversation_id, assistant_id))]
pub(crate) async fn batch_tool_result_continue_ask_ai_impl(
    app_handle: tauri::AppHandle,
    feature_config_state: State<'_, FeatureConfigState>,
    window: tauri::Window,
    conversation_id: i64,
    assistant_id: i64,
    source_message_id: Option<i64>,
    format_correction: Option<(i64, &str)>,
) -> Result<AiResponse, AppError> {
    info!("Batch tool result continuation start");
    let execution_cancel_token = app_handle.state::<MessageTokenManager>().get_cancel_token(conversation_id).await;
    crate::api::ai::context_manager::summarizer::ensure_summary_execution(&|| Ok(()), execution_cancel_token.as_ref())?;
    // Do not clear cancellation for a late batch of results from the old turn.
    let db = ConversationDatabase::new(&app_handle).map_err(AppError::from)?;
    crate::db::butler_control::ensure_turn(&db.get_connection()?, conversation_id)
        .map_err(|e| AppError::UnknownError(e.to_string()))?;
    let _admission = crate::api::assistant_api::type_switch::admit(assistant_id)?;
    crate::api::assistant_api::type_switch::ensure_writable(&db.get_connection()?, conversation_id)?;
    validate_continuation_identity(&db.get_connection()?, conversation_id, source_message_id)?;


    // Get conversation details (validate exists)
    let _conversation = db
        .conversation_repo()
        .unwrap()
        .read(conversation_id)
        .map_err(AppError::from)?
        .ok_or_else(|| AppError::DatabaseError("对话未找到".to_string()))?;

    // Get assistant details
    let assistant_detail = get_assistant(app_handle.clone(), assistant_id).unwrap();
    if assistant_detail.model.is_empty() {
        return Err(AppError::NoModelFound);
    }

    if (_conversation.conversation_kind == crate::db::butler_group::MEMBER_KIND
        && yield_to_group_interjection(&app_handle, &db, conversation_id, source_message_id).await?)
        || try_dispatch_queued_message(&app_handle, &window, conversation_id, true).await
        || crate::api::butler_peer::after_model_tools(&app_handle, conversation_id, source_message_id).await? {
        info!(
            conversation_id,
            "interrupt queued message dispatched before batch tool-result continuation"
        );
        return Ok(AiResponse {
            user_message_id: None,
            conversation_id,
            request_prompt_result_with_context: "Queued interrupt message dispatched".to_string(),
            error_message: None,
        });
    }

    crate::db::butler_control::ensure_execution(
        &db.get_connection()?, conversation_id, source_message_id,
    ).map_err(|e| AppError::UnknownError(e.to_string()))?;

    // Get all existing messages (including the just-created tool_result messages)
    let all_messages = db.message_repo().unwrap().list_by_conversation_id(conversation_id)?;

    // 使用 get_latest_branch_messages 获取最新分支的消息（正确过滤掉废弃分支）
    let latest_branch = crate::api::ai::summary::get_latest_branch_messages(&all_messages);
    if let Some((failed_message, _)) = format_correction {
        if latest_branch.last().map(|m| m.id) != Some(failed_message) {
            return Err(AppError::UnknownError("会话已有更新，已跳过旧回复的格式修正".into()));
        }
    }
    debug!(
        total_messages = all_messages.len(),
        branch_messages = latest_branch.len(),
        "filtered messages to latest branch"
    );

    // 尝试复用上一次包含工具调用的 assistant 响应的 generation_group_id
    let reuse_generation_group_id: Option<String> = {
        latest_branch
            .iter()
            .filter(|msg| msg.message_type == "response")
            .max_by_key(|msg| msg.id)
            .and_then(|m| m.generation_group_id.clone())
    };

    let (init_message_list, init_metadata) =
        build_message_list_with_metadata_from_db(&all_messages, BranchSelection::LatestBranch);

    let override_mcp_config = enforce_butler_mcp_override(&assistant_detail.assistant.name, None);

    // 收集 MCP 信息
    let mcp_info = collect_mcp_info_for_conversation(
        &app_handle,
        assistant_id,
        override_mcp_config.as_ref(),
        None,
        Some(conversation_id),
    )
    .await?;

    // 按会话类型裁剪管家工具：普通会话去掉全部管家工具，成员会话去掉总管家专用工具
    let conversation_kind = ConversationDatabase::new(&app_handle)
        .ok()
        .and_then(|db| db.conversation_repo().ok())
        .and_then(|repo| repo.read(conversation_id).ok().flatten())
        .map(|c| c.conversation_kind);
    let mcp_info = filter_butler_tools_for_kind(mcp_info, conversation_kind.as_deref());
    let is_native_toolcall = mcp_info.use_native_toolcall;

    // Get model details
    let llm_db = LLMDatabase::new(&app_handle).map_err(AppError::from)?;
    let provider_id = &assistant_detail.model[0].provider_id;
    let model_code = &assistant_detail.model[0].model_code;
    let model_detail = llm_db
        .get_model_for_request(provider_id, model_code)
        .map_err(|e| AppError::ProviderError(e.to_string()))?;

    if format_correction.is_some()
        && (is_native_toolcall || latest_branch.last().and_then(|m| m.llm_model_id) != Some(model_detail.model.id))
    {
        return Err(AppError::UnknownError("模型或工具调用模式已变化，已跳过旧回复的格式修正".into()));
    }
    let web_enabled = deepseek_web::enabled(&model_detail);
    let mut mcp_info = mcp_info;
    let search_servers = deepseek_web::filter_search(&mut mcp_info, web_enabled);
    let window_clone = window.clone();
    let model_id = model_detail.model.id;
    let provider_id = model_detail.provider.id;
    let model_code = model_detail.model.code.clone();
    let model_request_mode = model_detail.model.request_mode.clone();
    let model_configs = model_detail.configs.clone();
    let provider_api_type = model_detail.provider.api_type.clone();
    let assistant_model_configs = assistant_detail.model_configs.clone();

    // 获取配置
    let config_feature_map = feature_config_state.config_feature_map.lock().await.clone();

    let conversation_db = ConversationDatabase::new(&app_handle).map_err(AppError::from)?;
    // Build chat configuration
    let temp_model_detail = crate::db::llm_db::ModelDetail {
        model: crate::db::llm_db::LLMModel {
            id: model_id,
            name: model_code.clone(),
            code: model_code.clone(),
            llm_provider_id: 0,
            description: String::new(),
            vision_support: false,
            audio_support: false,
            video_support: false,
            request_mode: model_request_mode.clone(),
        },
        provider: crate::db::llm_db::LLMProvider {
            id: 0,
            name: String::new(),
            api_type: provider_api_type.clone(),
            description: String::new(),
            is_official: false,
            is_enabled: true,
        },
        configs: model_configs.clone(),
    };

    let model_config_clone =
        ConfigBuilder::merge_model_configs(assistant_model_configs, &temp_model_detail, None);

    let config_map = model_config_clone
        .iter()
        .filter_map(|config| {
            config.value.as_ref().map(|value| (config.name.clone(), value.clone()))
        })
        .collect::<HashMap<String, String>>();

    let stream = crate::api::ai::config::stream_enabled(config_map.get("stream").map(String::as_str));

    let model_name = config_map.get("model").cloned().unwrap_or_else(|| model_code.clone());

    let openai_cache_context = OpenAiCacheContext {
        provider_id,
        provider_api_type: provider_api_type.clone(),
        model_code: model_code.clone(),
        request_mode: model_request_mode.clone(),
        assistant_id,
        conversation_id,
    };
    let chat_options = ConfigBuilder::build_chat_options(
        &config_map,
        Some(&config_feature_map),
        Some(&openai_cache_context),
    );

    // 先计算强制降级条件
    let force_non_native_for_gemini_toolresult =
        provider_api_type == "openai" && model_code.to_lowercase().contains("gemini");
    let force_non_native_for_invalid_tool_args =
        has_missing_required_parameter_tool_error(&latest_branch);
    if force_non_native_for_invalid_tool_args {
        warn!(
            conversation_id,
            "detected missing required parameter tool error; forcing non-native continuation"
        );
    }

    let client = genai_client::create_client_with_config(
        Some((&app_handle, conversation_id)),
        &crate::api::copilot_token_manager::prepare_provider_configs(
            &app_handle,
            &provider_api_type,
            &model_configs,
            None,
        )
        .await
        .map_err(|e| AppError::ProviderError(e))?,
        &model_code,
        &provider_api_type,
        Some(&model_request_mode),
        None,
        false,
        None,
        stream,
        &config_feature_map,
    )
    .map_err(|e| {
        error!(error = %e, "failed to create client in batch_tool_result_continue_ask_ai");
        e
    })?;

    // 动态判断是否有可用的工具（考虑强制降级的情况）
    let has_available_tools = is_native_toolcall
        && !mcp_info.enabled_servers.is_empty()
        && !force_non_native_for_gemini_toolresult
        && !force_non_native_for_invalid_tool_args;

    let provider_api_type_lc = provider_api_type.to_lowercase();
    let is_openai_like = provider_api_type_lc == "openai" || provider_api_type_lc == "openai_api";
    let capture_content = stream && model_request_mode.eq_ignore_ascii_case("responses");

    let capture_reasoning_content = stream
        && is_openai_like
        && has_available_tools
        && config_map.contains_key("reasoning_effort");

    let mut chat_config = ChatConfig {
        model_name,
        stream,
        chat_options: chat_options
            .with_normalize_reasoning_content(true)
            .with_include_reasoning(capture_reasoning_content)
            .with_stream_accumulation(capture_content || has_available_tools),
        client,
    };

    info!(
        model = chat_config.model_name,
        stream = chat_config.stream,
        has_tools = has_available_tools,
        provider_api_type = %provider_api_type,
        capture_content = capture_content,
        capture_reasoning_content = capture_reasoning_content,
        force_non_native_for_gemini_toolresult,
        force_non_native_for_invalid_tool_args,
        "chat configuration (batch_tool_result_continue)"
    );

    let tool_call_strategy = select_tool_call_strategy(has_available_tools);
    let tool_config =
        build_tool_config(&app_handle, &mcp_info, has_available_tools, Some(conversation_id));
    let init_message_ids_for_stateful = init_metadata.message_ids.clone();
    let has_unfinished_tool_call = has_active_mcp_calls(&app_handle, conversation_id);

    // Context budget management with compaction for batch continuation
    let budget = ContextBudget::from_config(&config_feature_map);
    let is_butler_batch = is_butler_system_assistant_name(&assistant_detail.assistant.name);
    let checkpoint_store = AppCheckpointStore { app: &app_handle, db: &conversation_db };
    let compaction_ctx = CompactionContext {
            source_message_id: source_message_id,
            cancel_token: execution_cancel_token.clone(),
        client: &chat_config.client,
        model_name: &chat_config.model_name,
        model_id: Some(model_id),
        conversation_id,
        checkpoint_store: &checkpoint_store,
        summary_role: context_summary_role(&conversation_db, conversation_id, is_butler_batch),
        require_complete_summary: is_butler_batch || requires_complete_context_summary(&conversation_db, conversation_id),
        message_ids: init_metadata.message_ids,
    };
    emit_chat_context_event(
        &app_handle,
        "chat.beforeBuildContext",
        conversation_id,
        assistant_detail.assistant.id,
        &init_message_list,
    )
    .await;
    let fit_result = fit_chat_context(
        &app_handle,
        init_message_list,
        &budget,
        &init_metadata.db_token_counts,
        compaction_ctx,
        &mcp_info,
        has_available_tools,
    )
    .await?;
    emit_chat_context_event(
        &app_handle,
        "chat.afterBuildContext",
        conversation_id,
        assistant_detail.assistant.id,
        &fit_result.messages,
    )
    .await;
    let init_message_list = run_before_model_request_hook(
        &app_handle,
        conversation_id,
        assistant_detail.assistant.id,
        fit_result.messages,
    )
    .await?;
    if fit_result.compacted {
        info!(
            conversation_id,
            estimated_tokens = fit_result.estimated_tokens,
            "compaction triggered in batch_tool_result_continue"
        );
    }

    let (request_message_list, previous_response_id, store_response, instructions) =
        maybe_select_openai_responses_stateful_messages(
            &config_feature_map,
            &provider_api_type,
            &model_request_mode,
            conversation_id,
            &init_message_list,
            &init_message_ids_for_stateful,
            &all_messages,
            false,
            has_unfinished_tool_call,
            has_available_tools,
        );
    let (request_message_list, instructions) = prepare_openai_responses_request_messages(
        &provider_api_type,
        &model_request_mode,
        request_message_list,
        instructions,
    );
    let request_message_list =
        backfill_request_message_list(&app_handle, conversation_id, request_message_list, false).await?;

    validate_request_documents(&request_message_list, &model_code, &provider_api_type, &model_request_mode)?;
    let ChatRequestBuildResult { mut chat_request, tool_name_mapping } =
        build_chat_request_from_messages(&request_message_list, tool_call_strategy, tool_config);
    if let Some((_, prompt)) = format_correction {
        chat_request.messages.push(genai::chat::ChatMessage::user(prompt));
    }
    deepseek_web::configure(web_enabled, &search_servers, provider_api_type == "deepseek" && model_code == "deepseek-flash", &mut chat_request, &mut chat_config.chat_options);
    apply_anthropic_prompt_cache_breakpoints(
        &mut chat_request,
        &model_code,
        &provider_api_type,
        &model_request_mode,
        &config_feature_map,
    );
    let chat_request = apply_openai_responses_stateful_request_options(
        chat_request,
        previous_response_id,
        store_response,
        instructions,
    );

    if chat_config.stream {
        Box::pin(crate::db::butler_goal::OUTPUT_SOURCE.scope(source_message_id, ai_handle_stream_chat(
            &chat_config.client,
            &chat_config.model_name,
            &chat_request,
            &chat_config.chat_options,
            conversation_id,
            &conversation_db,
            &window_clone,
            &app_handle,
            false,
            String::new(),
            HashMap::new(),
            reuse_generation_group_id.clone(),
            None,
            model_id,
            model_code.clone(),
            override_mcp_config.clone(),
            tool_name_mapping.clone(),
        )))
        .await?;
    } else {
        Box::pin(crate::db::butler_goal::OUTPUT_SOURCE.scope(source_message_id, ai_handle_non_stream_chat(
            &chat_config.client,
            &chat_config.model_name,
            &chat_request,
            &chat_config.chat_options,
            conversation_id,
            &conversation_db,
            &window_clone,
            &app_handle,
            false,
            String::new(),
            HashMap::new(),
            reuse_generation_group_id,
            None,
            model_id,
            model_code.clone(),
            override_mcp_config,
            tool_name_mapping,
        )))
        .await?;
    }

    info!("Batch tool result continuation end");

    Ok(AiResponse {
        user_message_id: None,
        conversation_id,
        request_prompt_result_with_context: "Batch tool results sent".to_string(),
        error_message: None,
    })
}

#[tauri::command]
#[instrument(skip(app_handle, _state, feature_config_state, window, tool_result), fields(conversation_id = %conversation_id, assistant_id, tool_call_id))]
pub async fn tool_result_continue_ask_ai(
    app_handle: tauri::AppHandle,
    _state: State<'_, AppState>,
    feature_config_state: State<'_, FeatureConfigState>,
    window: tauri::Window,
    conversation_id: String,
    assistant_id: i64,
    tool_call_id: String,
    tool_result: String,
) -> Result<AiResponse, AppError> {
    let conversation = conversation_id.parse::<i64>()?;
    let calls = crate::db::mcp_db::MCPDatabase::new(&app_handle)?
        .get_mcp_tool_calls_by_conversation(conversation)?;
    let source_message_id = resolve_continuation_source(&calls, conversation, &tool_call_id)
        .map_err(AppError::UnknownError)?;
    tool_result_continue_ask_ai_impl(
        app_handle,
        feature_config_state,
        window,
        conversation_id,
        assistant_id,
        tool_call_id,
        tool_result,
        Some(source_message_id),
    )
    .await
}

#[tauri::command]
pub async fn cancel_ai(
    app_handle: tauri::AppHandle,
    feature_config_state: State<'_, FeatureConfigState>,
    _acp_session_state: State<'_, AcpSessionState>,
    message_token_manager: State<'_, MessageTokenManager>,
    window: tauri::Window,
    conversation_id: i64,
) -> Result<(), String> {
    native_queue::stop(conversation_id);
    let selected = crate::api::ai::agent_driver::lifecycle::lookup_session(&app_handle, conversation_id)
        .await.map_err(|error| error.to_string())?;
    if let Some(session) = selected {
        session.handle.cancel_current_prompt().await.map_err(|error| error.to_string())?;
    } else {
        message_token_manager.cancel_request(conversation_id).await;
    }

    if let Err(e) = cancel_mcp_tool_calls_by_conversation(&app_handle, conversation_id).await {
        warn!(conversation_id, error = %e, "failed to cancel MCP tool calls for conversation");
    }

    // 更新所有正在进行中的消息的 finish_time
    if let Ok(db) = ConversationDatabase::new(&app_handle) {
        if let Ok(message_repo) = db.message_repo() {
            match message_repo.finish_pending_messages(conversation_id) {
                Ok(count) => {
                    if count > 0 {
                        debug!(conversation_id, count, "finished pending messages on cancel");
                    }
                }
                Err(e) => {
                    warn!(conversation_id, error = %e, "failed to finish pending messages on cancel");
                }
            }
        }
    }

    if let Some(activity_manager) = app_handle.try_state::<ConversationActivityManager>() {
        activity_manager.clear_focus(&app_handle, conversation_id).await;
    }

    let config_feature_map = feature_config_state.config_feature_map.lock().await.clone();
    if let Err(err) = maybe_generate_title_from_conversation_if_needed(
        &app_handle,
        conversation_id,
        config_feature_map,
        window,
        "manual cancel",
    )
    .await
    {
        warn!(
            conversation_id,
            error = %err,
            "failed to schedule title generation after manual cancel"
        );
    }

    // Send cancellation event to both ask and chat_ui windows
    let cancel_event = crate::api::ai::events::ConversationEvent {
        r#type: "conversation_cancel".to_string(),
        data: serde_json::json!({
            "conversation_id": conversation_id,
            "cancelled_at": chrono::Utc::now(),
        }),
    };

    send_conversation_event_to_chat_windows(&app_handle, conversation_id, cancel_event);

    // 管家会话：停止这一轮所属的工作时，连同其下级协作与关联任务一起实际停止（不影响同一助手的其他工作）。
    let butler_kind = crate::mcp::butler_tools::conversation_kind(&app_handle, Some(conversation_id))
        .unwrap_or_default();
    if matches!(butler_kind.as_str(), "butler_contact" | "butler_main") {
        match crate::api::butler_peer::stop_turn_work(&app_handle, conversation_id).await {
            Ok(Some(note)) => info!(conversation_id, note = %note, "stopped butler work with its sub-work"),
            Ok(None) => {}
            Err(error) => warn!(conversation_id, error = %format!("{error:#}"), "failed to stop butler sub-work on cancel"),
        }
    }

    if let Err(error) = mark_butler_task_cancelled(&app_handle, conversation_id).await {
        warn!(conversation_id, error = %error, "failed to finalize butler task on cancel");
    }

    Ok(())
}

pub(super) fn agent_recheck_prompt(conn: &rusqlite::Connection, message: &Message) -> Result<String, AppError> {
    use rusqlite::OptionalExtension;
    let text = if message.message_type == "user" {
        crate::utils::turn_context::visible(&message.content).trim().to_owned()
    } else {
        let text = crate::utils::reply_quote::strip(&message.content);
        crate::api::conversation_api::strip_mcp_tool_call_segments(text)
    };
    let text = if text.is_empty() || crate::api::butler_api::is_butler_silent_reply(&text) {
        // 空回复（如只有原生工具活动）用它所属轮次的用户原话。
        let previous: Option<String> = conn.query_row(
            "SELECT CASE WHEN json_valid(metadata_json) AND
                json_extract(metadata_json, '$.origin') IN ('internal','butler_peer','scheduled_task')
                THEN '' ELSE content END FROM message
             WHERE conversation_id=?1 AND id<=?2 AND message_type='user' ORDER BY id DESC LIMIT 1",
            (message.conversation_id, message.id), |row| row.get(0),
        ).optional()?;
        crate::utils::turn_context::visible(previous.as_deref().unwrap_or_default()).trim().to_owned()
    } else { text };
    Ok(if text.is_empty() { "请重新检查并完成这项工作。".into() } else { format!("重新检查并完成：{text}") })
}

#[tauri::command]
#[instrument(
    skip(app_handle, feature_config_state, activity_manager, message_token_manager, window),
    fields(message_id)
)]
pub async fn regenerate_ai(
    app_handle: tauri::AppHandle,
    feature_config_state: State<'_, FeatureConfigState>,
    activity_manager: State<'_, ConversationActivityManager>,
    message_token_manager: State<'_, MessageTokenManager>,
    window: tauri::Window,
    message_id: i64,
) -> Result<AiResponse, AppError> {
    info!("Regenerate AI start");
    let db = ConversationDatabase::new(&app_handle).map_err(AppError::from)?;
    let message = db
        .message_repo()
        .unwrap()
        .read(message_id)?
        .ok_or(AppError::DatabaseError("未找到消息".to_string()))?;

    let conversation_id = message.conversation_id;
    #[cfg(desktop)]
    crate::host_bridge::chat::begin_turn(conversation_id).await;
    let conversation = db
        .conversation_repo()
        .unwrap()
        .read(conversation_id)?
        .ok_or(AppError::DatabaseError("未找到对话".to_string()))?;
    // 重新生成开始时，优先让被点击的消息闪亮（可被后续 streaming 覆盖）
    let execution_assistant_id = conversation.assistant_id
        .ok_or_else(|| AppError::UnknownError(format!("regenerate_preflight: conversation_id={conversation_id}; message_id={message_id}; 对话未关联助手")))?;
    crate::api::mobile_capability::ensure_assistant_execution(
        &app_handle, execution_assistant_id, "regenerate_preflight", &conversation_id.to_string(),
    ).await.map_err(AppError::UnknownError)?;
    let _admission = crate::api::assistant_api::type_switch::admit(execution_assistant_id)?;
    crate::api::assistant_api::type_switch::ensure_writable(&db.get_connection()?, conversation_id)?;
    let assistant_id = execution_assistant_id;
    let assistant_detail = get_assistant(app_handle.clone(), assistant_id).map_err(|reason|
        AppError::UnknownError(format!("regenerate_preflight: conversation_id={conversation_id}; message_id={message_id}; {reason}")))?;
    if assistant_detail.assistant.assistant_type == Some(4) {
        let conn = db.get_connection()?;
        let prompt = agent_recheck_prompt(&conn, &message)?;
        let attachment_ids = conn.prepare("SELECT id FROM message_attachment WHERE attachment_type != 7 AND message_id=(
            SELECT id FROM message WHERE conversation_id=?1 AND message_type='user' AND id<=?2 ORDER BY id DESC LIMIT 1) ORDER BY id")?
            .query_map((conversation_id, message.id), |r| r.get::<_, i64>(0))?.collect::<Result<Vec<_>, _>>()?;
        drop(conn);
        let request = AiRequest {
            conversation_id: conversation_id.to_string(), assistant_id, prompt,
            model: None, override_model_id: None, temperature: None, top_p: None, max_tokens: None,
            stream: None, attachment_list: Some(attachment_ids), quote: None, butler_intent: None, client_request_id: None, butler_goal_revision: None, initial_workspaces: None,
        };
        return ask_ai(app_handle.clone(), app_handle.state(), app_handle.state(), feature_config_state,
            message_token_manager, activity_manager, window, request, None, None, None, None, None).await;
    }
    let messages = db.message_repo().unwrap().list_by_conversation_id(conversation_id)?;
    // 根据消息类型决定处理逻辑
    let (filtered_messages, _parent_message_id) = if message.message_type == "user" {
        // 用户消息重发：包含当前用户消息和之前的所有消息，新生成的assistant消息没有parent（新一轮对话）
        let filtered_messages: Vec<(Message, Option<MessageAttachment>)> = messages
            .into_iter()
            .filter(|m| m.0.id <= message_id) // 包含当前消息
            .collect();
        (filtered_messages, None) // 用户消息重发时，新的AI回复没有parent_id
    } else {
        // AI消息重新生成：仅保留在待重新生成消息之前的历史消息，新消息以被重发的原消息为parent
        let filtered_messages: Vec<(Message, Option<MessageAttachment>)> =
            messages.into_iter().filter(|m| m.0.id < message_id).collect();
        (filtered_messages, Some(message_id)) // 使用被重发消息的ID作为parent_id表示这是它的一个版本
    };

    // 确定要使用的generation_group_id和parent_group_id
    let (regenerate_generation_group_id, regenerate_parent_group_id) = if message.message_type
        == "user"
    {
        // 用户消息重发：为新的AI回复生成全新的group_id
        // 查找该user message后面第一条非user、非system的消息，用它的generation_group_id作为parent_group_id
        let mut parent_group_id: Option<String> = None;

        // 获取对话中的所有消息，按ID排序
        let all_messages = db.message_repo().unwrap().list_by_conversation_id(conversation_id)?;

        // 找到当前user message在列表中的位置
        if let Some(message_index) = all_messages.iter().position(|(msg, _)| msg.id == message_id) {
            // 查找该user message后面第一条非user、非system的消息
            for (next_msg, _) in all_messages.iter().skip(message_index + 1) {
                if next_msg.message_type != "user"
                    && next_msg.message_type != "system"
                    && next_msg.generation_group_id.is_some()
                {
                    parent_group_id = next_msg.generation_group_id.clone();
                    debug!(?parent_group_id, "parent_group_id for user message regenerate");
                    break;
                }
            }
        }

        (Some(uuid::Uuid::new_v4().to_string()), parent_group_id)
    } else {
        // AI消息重发：生成新的group_id，并将原消息的group_id作为parent_group_id
        let original_group_id = message.generation_group_id.clone();
        (Some(uuid::Uuid::new_v4().to_string()), original_group_id)
    };

    let filtered_messages =
        filter_messages_for_parent_group(filtered_messages, regenerate_parent_group_id.as_deref());

    let (init_message_list, init_metadata) =
        build_message_list_with_metadata_from_db(&filtered_messages, BranchSelection::LatestBranch);

    debug!(?init_message_list, "initial message list for regenerate");

    if assistant_detail.model.is_empty() {
        return Err(AppError::NoModelFound);
    }

    // 兼容 MCP：根据助手配置判断是否使用提供商原生 toolcall
    let mcp_info =
        crate::mcp::collect_mcp_info_for_conversation(&app_handle, assistant_id, None, None, Some(conversation_id)).await?;
    let is_native_toolcall = mcp_info.use_native_toolcall;

    // 在异步任务外获取模型详情（避免线程安全问题）
    let llm_db = LLMDatabase::new(&app_handle).map_err(AppError::from)?;
    let provider_id = &assistant_detail.model[0].provider_id;
    let model_code = &assistant_detail.model[0].model_code;
    let model_detail = llm_db
        .get_model_for_request(provider_id, model_code)
        .map_err(|e| AppError::ProviderError(e.to_string()))?;

    let web_enabled = deepseek_web::enabled(&model_detail);
    let mut mcp_info = mcp_info;
    let search_servers = deepseek_web::filter_search(&mut mcp_info, web_enabled);

    if message.message_type == "user" {
        activity_manager.set_user_pending(&app_handle, conversation_id, message_id).await;
    } else {
        activity_manager.set_assistant_streaming(&app_handle, conversation_id, message_id).await;
    }

    if crate::mcp::builtin_mcp::templates::is_butler_conversation_kind(&conversation.conversation_kind) {
        if let Some((user, _)) = filtered_messages.iter().rev().find(|(msg, _)| msg.message_type == "user") {
            crate::api::butler_progress::begin_turn(&app_handle, conversation_id, user.id, &user.content).await;
        }
    }

    let execution_cancel_token = Some(message_token_manager.reset_cancel_token(conversation_id).await);

    let window_clone = window.clone(); // 在移动之前克隆
    let app_handle_clone = app_handle.clone(); // 添加这行
    let regenerate_model_id = model_detail.model.id; // 提前获取模型ID
    let regenerate_provider_id = model_detail.provider.id;
    let regenerate_model_code = model_detail.model.code.clone(); // 提前获取模型代码
    let regenerate_model_request_mode = model_detail.model.request_mode.clone(); // 提前获取模型请求模式
    let regenerate_model_configs = model_detail.configs.clone(); // 提前获取模型配置
    let regenerate_provider_api_type = model_detail.provider.api_type.clone(); // 提前获取API类型
    let regenerate_assistant_model_configs = assistant_detail.model_configs.clone(); // 提前获取助手模型配置

    // 获取网络配置
    let _config_feature_map = feature_config_state.config_feature_map.lock().await.clone();
    let regenerate_task_handle = tokio::spawn(async move {
        let mut model_request_started = false;
        let task_result = async {
        // 直接创建数据库连接（避免线程安全问题）
        let conversation_db = ConversationDatabase::new(&app_handle_clone)
            .context("重新生成：初始化对话数据库失败")?;

        // 构建聊天配置
        // 从配置中获取网络代理和超时设置
        let network_proxy = get_network_proxy_from_config(&_config_feature_map);
        let request_timeout = get_request_timeout_from_config(&_config_feature_map);

        // 检查供应商是否启用了代理
        let proxy_enabled = regenerate_model_configs
            .iter()
            .find(|config| config.name == "proxy_enabled")
            .and_then(|config| config.value.parse::<bool>().ok())
            .unwrap_or(false);

        // 创建一个临时的 ModelDetail 用于配置合并
        let temp_model_detail = crate::db::llm_db::ModelDetail {
            model: crate::db::llm_db::LLMModel {
                id: regenerate_model_id,
                name: regenerate_model_code.clone(),
                code: regenerate_model_code.clone(),
                llm_provider_id: 0,         // 临时值
                description: String::new(), // 临时值
                vision_support: false,      // 临时值
                audio_support: false,       // 临时值
                video_support: false,       // 临时值
                request_mode: regenerate_model_request_mode.clone(),
            },
            provider: crate::db::llm_db::LLMProvider {
                id: 0,               // 临时值
                name: String::new(), // 临时值
                api_type: regenerate_provider_api_type.clone(),
                description: String::new(), // 临时值
                is_official: false,         // 临时值
                is_enabled: true,           // 临时值
            },
            configs: regenerate_model_configs.clone(),
        };

        let model_config_clone = ConfigBuilder::merge_model_configs(
            regenerate_assistant_model_configs,
            &temp_model_detail,
            None, // regenerate 不使用覆盖配置
        );

        let config_map = model_config_clone
            .iter()
            .filter_map(|config| {
                config.value.as_ref().map(|value| (config.name.clone(), value.clone()))
            })
            .collect::<HashMap<String, String>>();

        let stream = crate::api::ai::config::stream_enabled(config_map.get("stream").map(String::as_str));

        let model_name =
            config_map.get("model").cloned().unwrap_or_else(|| regenerate_model_code.clone());

        let openai_cache_context = OpenAiCacheContext {
            provider_id: regenerate_provider_id,
            provider_api_type: regenerate_provider_api_type.clone(),
            model_code: regenerate_model_code.clone(),
            request_mode: regenerate_model_request_mode.clone(),
            assistant_id,
            conversation_id,
        };
        let chat_options = ConfigBuilder::build_chat_options(
            &config_map,
            Some(&_config_feature_map),
            Some(&openai_cache_context),
        );

        let force_non_native_for_invalid_tool_args =
            has_missing_required_parameter_tool_error_in_message_list(&init_message_list);
        if force_non_native_for_invalid_tool_args {
            warn!(
                conversation_id,
                "detected missing required parameter tool error in history; forcing non-native regenerate"
            );
        }

        let client = genai_client::create_client_with_config(
            Some((&app_handle_clone, conversation_id)),
            &crate::api::copilot_token_manager::prepare_provider_configs(
                &app_handle_clone,
                &regenerate_provider_api_type,
                &regenerate_model_configs,
                network_proxy.as_deref(),
            )
            .await
            .map_err(|e| AppError::ProviderError(e))?,
            &regenerate_model_code,
            &regenerate_provider_api_type,
            Some(&regenerate_model_request_mode),
            network_proxy.as_deref(),
            proxy_enabled,
            Some(request_timeout),
            stream,
            &_config_feature_map,
        )?;

        // 动态判断是否有可用的工具
        let has_available_tools = is_native_toolcall
            && !mcp_info.enabled_servers.is_empty()
            && !force_non_native_for_invalid_tool_args;

        let provider_api_type_lc = regenerate_provider_api_type.to_lowercase();
        let is_openai_like =
            provider_api_type_lc == "openai" || provider_api_type_lc == "openai_api";
        let capture_content =
            stream && regenerate_model_request_mode.eq_ignore_ascii_case("responses");

        let capture_reasoning_content = stream
            && is_openai_like
            && has_available_tools
            && config_map.contains_key("reasoning_effort");

        let mut chat_config = ChatConfig {
            model_name,
            stream,
            chat_options: chat_options
                .with_normalize_reasoning_content(true)
                .with_include_reasoning(capture_reasoning_content)
                .with_stream_accumulation(capture_content || has_available_tools), // 动态设置
            client,
        };

        info!(
            model = chat_config.model_name,
            stream = chat_config.stream,
            has_tools = has_available_tools,
            provider_api_type = %regenerate_provider_api_type,
            capture_content = capture_content,
            capture_reasoning_content = capture_reasoning_content,
            is_openai_like = is_openai_like,
            force_non_native_for_invalid_tool_args,
            "chat configuration (regenerate)"
        );

        let tool_call_strategy = select_tool_call_strategy(has_available_tools);
        let tool_config = build_tool_config(&app_handle_clone, &mcp_info, has_available_tools, Some(conversation_id));

        // Context budget management with compaction for regenerate
        let budget = ContextBudget::from_config(&_config_feature_map);
        let is_butler_regen = is_butler_system_assistant_name(&assistant_detail.assistant.name);
        let checkpoint_store = AppCheckpointStore { app: &app_handle_clone, db: &conversation_db };
        let compaction_ctx = CompactionContext {
            source_message_id: Some(message_id),
            cancel_token: execution_cancel_token.clone(),
            client: &chat_config.client,
            model_name: &chat_config.model_name,
            model_id: Some(regenerate_model_id),
            conversation_id,
            checkpoint_store: &checkpoint_store,
            summary_role: context_summary_role(&conversation_db, conversation_id, is_butler_regen),
            require_complete_summary: is_butler_regen || requires_complete_context_summary(&conversation_db, conversation_id),
            message_ids: init_metadata.message_ids,
        };
        emit_chat_context_event(
            &app_handle_clone,
            "chat.beforeBuildContext",
            conversation_id,
            assistant_detail.assistant.id,
            &init_message_list,
        )
        .await;
        let fit_result = fit_chat_context(
            &app_handle_clone,
            init_message_list,
            &budget,
            &init_metadata.db_token_counts,
            compaction_ctx,
            &mcp_info,
            has_available_tools,
        )
        .await?;
        emit_chat_context_event(
            &app_handle_clone,
            "chat.afterBuildContext",
            conversation_id,
            assistant_detail.assistant.id,
            &fit_result.messages,
        )
        .await;
        let init_message_list = run_before_model_request_hook(
            &app_handle_clone,
            conversation_id,
            assistant_detail.assistant.id,
            fit_result.messages,
        )
        .await?;

        let (request_message_list, instructions) = prepare_openai_responses_request_messages(
            &regenerate_provider_api_type,
            &regenerate_model_request_mode,
            init_message_list,
            None,
        );
        let request_message_list = backfill_request_message_list(
            &app_handle_clone,
            conversation_id,
            request_message_list,
            true,
        )
        .await?;
        validate_request_documents(&request_message_list, &regenerate_model_code, &regenerate_provider_api_type, &regenerate_model_request_mode)?;
        let ChatRequestBuildResult { mut chat_request, tool_name_mapping } =
            build_chat_request_from_messages(&request_message_list, tool_call_strategy, tool_config);
        deepseek_web::configure(web_enabled, &search_servers, regenerate_provider_api_type == "deepseek" && regenerate_model_code == "deepseek-flash", &mut chat_request, &mut chat_config.chat_options);
        apply_anthropic_prompt_cache_breakpoints(
            &mut chat_request,
            &regenerate_model_code,
            &regenerate_provider_api_type,
            &regenerate_model_request_mode,
            &_config_feature_map,
        );
        let chat_request = apply_openai_responses_stateful_request_options(
            chat_request,
            None,
            false,
            instructions,
        );

        model_request_started = true;
        if chat_config.stream {
            // 使用 genai 流式处理
            crate::db::butler_goal::OUTPUT_SOURCE.scope(Some(message_id), ai_handle_stream_chat(
                &chat_config.client,
                &chat_config.model_name,
                &chat_request,
                &chat_config.chat_options,
                conversation_id,
                &conversation_db,
                &window_clone,
                &app_handle_clone,
                false,                                  // regenerate 不需要生成标题
                String::new(),                          // regenerate 不需要用户提示
                HashMap::new(),                         // regenerate 不需要配置
                regenerate_generation_group_id.clone(), // 传递generation_group_id用于复用
                regenerate_parent_group_id.clone(),     // 传递parent_group_id设置版本关系
                regenerate_model_id,                    // 传递模型ID
                regenerate_model_code.clone(),          // 传递模型名称
                None,                                   // regenerate 不使用 MCP override
                tool_name_mapping.clone(),              // 工具名称映射表
            ))
            .await?;
        } else {
            // Use genai non-streaming
            crate::db::butler_goal::OUTPUT_SOURCE.scope(Some(message_id), ai_handle_non_stream_chat(
                &chat_config.client,
                &chat_config.model_name,
                &chat_request,
                &chat_config.chat_options,
                conversation_id,
                &conversation_db,
                &window_clone,
                &app_handle_clone,
                false,                                  // regenerate 不需要生成标题
                String::new(),                          // regenerate 不需要用户提示
                HashMap::new(),                         // regenerate 不需要配置
                regenerate_generation_group_id.clone(), // 传递generation_group_id用于复用
                regenerate_parent_group_id.clone(),     // 传递parent_group_id设置版本关系
                regenerate_model_id,                    // 传递模型ID
                regenerate_model_code.clone(),          // 传递模型名称
                None,                                   // regenerate 不使用 MCP override
                tool_name_mapping,                      // 工具名称映射表
            ))
            .await?;
        }

        Ok::<(), anyhow::Error>(())
        }.await;

        if let Err(ref failure) = task_result {
            let error_message = format!(
                "重新生成失败（conversation_id={}, message_id={}, phase={}）：{:#}",
                conversation_id,
                message_id,
                if model_request_started { "model_request" } else { "prepare_request" },
                failure,
            );
            error!(conversation_id, message_id, error = %error_message, "regeneration task failed");
            // Model handlers persist their own errors. Preparation failures happen
            // before those handlers and must also be visible in the conversation.
            if !model_request_started {
                let now = chrono::Utc::now();
                match add_message(
                    &app_handle_clone, None, conversation_id, "error".to_string(),
                    error_message.clone(), Some(regenerate_model_id),
                    Some(regenerate_model_code.clone()), Some(now), Some(now), 0,
                    regenerate_generation_group_id.clone(), regenerate_parent_group_id.clone(),
                ) {
                    Ok(message) => {
                        send_conversation_event_to_chat_windows(
                            &app_handle_clone, conversation_id,
                            ConversationEvent {
                                r#type: "message_add".to_string(),
                                data: serde_json::json!({"message_id": message.id, "message_type": "error"}),
                            },
                        );
                        send_conversation_event_to_chat_windows(
                            &app_handle_clone, conversation_id,
                            ConversationEvent {
                                r#type: "message_update".to_string(),
                                data: serde_json::json!({
                                    "message_id": message.id, "message_type": "error",
                                    "content": error_message, "is_done": true,
                                }),
                            },
                        );
                    }
                    Err(persist_error) => {
                        error!(conversation_id, message_id, error = %persist_error, "failed to persist regeneration error");
                    }
                }
            }
            if let Some(manager) = app_handle_clone.try_state::<ConversationActivityManager>() {
                manager.clear_focus(&app_handle_clone, conversation_id).await;
            }
            let _ = app_handle_clone.emit(
                crate::api::ai::events::ERROR_NOTIFICATION_EVENT,
                crate::api::ai::events::ErrorNotificationPayload {
                    conversation_id: Some(conversation_id), error_message,
                },
            );
        }
        task_result
    });

    // Store the task handle for proper cancellation
    message_token_manager.store_task_handle(conversation_id, regenerate_task_handle).await;

    info!("Regenerate AI dispatched (background task started)");

    Ok(AiResponse { user_message_id: None, conversation_id, request_prompt_result_with_context: String::new(), error_message: None })
}

pub(crate) fn add_message(
    app_handle: &tauri::AppHandle,
    parent_id: Option<i64>,
    conversation_id: i64,
    message_type: String,
    content: String,
    llm_model_id: Option<i64>,
    llm_model_name: Option<String>,
    start_time: Option<chrono::DateTime<chrono::Utc>>,
    finish_time: Option<chrono::DateTime<chrono::Utc>>,
    token_count: i32,
    generation_group_id: Option<String>,
    parent_group_id: Option<String>,
) -> Result<Message, AppError> {
    add_message_with_metadata(
        app_handle, parent_id, conversation_id, message_type, content, llm_model_id,
        llm_model_name, start_time, finish_time, token_count, generation_group_id,
        parent_group_id, None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn add_message_with_metadata(
    app_handle: &tauri::AppHandle,
    parent_id: Option<i64>,
    conversation_id: i64,
    message_type: String,
    content: String,
    llm_model_id: Option<i64>,
    llm_model_name: Option<String>,
    start_time: Option<chrono::DateTime<chrono::Utc>>,
    finish_time: Option<chrono::DateTime<chrono::Utc>>,
    token_count: i32,
    generation_group_id: Option<String>,
    parent_group_id: Option<String>,
    metadata_json: Option<String>,
) -> Result<Message, AppError> {
    let db = ConversationDatabase::new(app_handle).map_err(AppError::from)?;
    save_message_with_metadata(&db, parent_id, conversation_id, message_type, content, llm_model_id,
        llm_model_name, start_time, finish_time, token_count, generation_group_id, parent_group_id, metadata_json)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn save_message_with_metadata(
    db: &ConversationDatabase,
    parent_id: Option<i64>,
    conversation_id: i64,
    message_type: String,
    content: String,
    llm_model_id: Option<i64>,
    llm_model_name: Option<String>,
    start_time: Option<chrono::DateTime<chrono::Utc>>,
    finish_time: Option<chrono::DateTime<chrono::Utc>>,
    token_count: i32,
    generation_group_id: Option<String>,
    parent_group_id: Option<String>,
    metadata_json: Option<String>,
) -> Result<Message, AppError> {
    let message = db
        .message_repo()?
        .create(&Message {
            id: 0,
            parent_id,
            conversation_id,
            message_type,
            content,
            llm_model_id,
            llm_model_name,
            start_time,
            finish_time,
            created_time: chrono::Utc::now(),
            token_count,
            input_token_count: 0,
            output_token_count: 0,
            generation_group_id,
            parent_group_id,
            tool_calls_json: None,
            metadata_json,
            first_token_time: None,
            ttft_ms: None,
        })
        .map_err(AppError::from)?;

    // 如果是用户消息，删除已有的对话总结，下次空闲时自动重新生成
    if message.message_type == "user" {
        if let Ok(summary_repo) = db.conversation_summary_repo() {
            let _ = summary_repo.delete_by_conversation_id(conversation_id);
        }
    }

    Ok(message.clone())
}

pub(crate) fn add_scheduled_delivery_message(
    db: &ConversationDatabase,
    parent_id: Option<i64>,
    conversation_id: i64,
    message_type: String,
    content: String,
    llm_model_id: Option<i64>,
    llm_model_name: Option<String>,
    start_time: Option<chrono::DateTime<chrono::Utc>>,
    finish_time: Option<chrono::DateTime<chrono::Utc>>,
    token_count: i32,
    generation_group_id: Option<String>,
    parent_group_id: Option<String>,
    metadata_json: Option<String>,
) -> Result<Message, AppError> {
    let message = db
        .message_repo()?
        .create_scheduled_delivery(&Message {
            id: 0,
            parent_id,
            conversation_id,
            message_type,
            content,
            llm_model_id,
            llm_model_name,
            start_time,
            finish_time,
            created_time: chrono::Utc::now(),
            token_count,
            input_token_count: 0,
            output_token_count: 0,
            generation_group_id,
            parent_group_id,
            tool_calls_json: None,
            metadata_json,
            first_token_time: None,
            ttft_ms: None,
        })
        .map_err(AppError::from)?;

    Ok(message.clone())
}

async fn initialize_conversation(
    app_handle: &tauri::AppHandle,
    request: &AiRequest,
    assistant_detail: &AssistantDetail,
    assistant_prompt_result: String,
    display_user_prompt: String,
    runtime_user_prompt: String,
    turn_context: Option<&str>,
    override_prompt: Option<String>,
    extra_user_attachments: Vec<MessageAttachment>,
    mcp_info: &crate::mcp::prompt::MCPInfoForAssistant,
    origin: Option<&str>,
    user_metadata: Option<String>,
) -> Result<
    (
        i64,
        Option<i64>,
        i64,
        String,
        Vec<(String, String, Vec<MessageAttachment>)>,
        Vec<i64>,
        Vec<i32>,
    ),
    AppError,
> {
    // 返回值：(conversation_id, add_message_id, user_message_id, request_prompt_with_context, init_message_list, message_ids, db_token_counts)
    let db = ConversationDatabase::new(app_handle).map_err(AppError::from)?;

    let attachment_ids = request.attachment_list.as_deref().unwrap_or_default();
    let mut message_attachment_list = db.attachment_repo()?.list_by_id(attachment_ids)?;
    if let Some(missing) = attachment_ids.iter().find(|id| !message_attachment_list.iter().any(|a| a.id == **id)) {
        return Err(AppError::ProviderError(format!("准备消息附件失败 [attachment_id={missing}]：附件记录不存在")));
    }
    let agent = assistant_detail.assistant.assistant_type == Some(4);
    for attachment in &mut message_attachment_list {
        if let Some(uri) = attachment.attachment_url.as_deref().filter(|s| s.starts_with("file://")) {
            let path = tauri::Url::parse(uri).ok().and_then(|u| u.to_file_path().ok())
                .ok_or_else(|| AppError::ProviderError(format!("附件 {} 的文件地址无效，请重新选择", attachment.id)))?;
            attachment.attachment_url = Some(path.to_string_lossy().into_owned());
        }
    }
    if !message_attachment_list.is_empty() && origin.is_some_and(|s| s.starts_with("butler_group/")) {
        if !agent {
            if let Some(image) = message_attachment_list.iter().find(|f| f.attachment_type == AttachmentType::Image) {
                let model = resolve_ask_model_detail(&LLMDatabase::new(app_handle)?, request.override_model_id.as_deref(), assistant_detail)
                    .map_err(AppError::ProviderError)?;
                if !model.model.vision_support {
                    return Err(AppError::ProviderError(format!("模型 {} 未启用图片输入，无法读取 {}",
                        model.model.code, image.attachment_url.as_deref().unwrap_or("图片附件"))));
                }
            }
        }
        message_attachment_list = super::attachment_api::prepare_group_files(app_handle, message_attachment_list, agent).await?;
    }
    message_attachment_list = super::attachment_api::resolve_received_files(app_handle, message_attachment_list, agent).await?;
    if !agent && message_attachment_list.iter().any(|file| !matches!(file.attachment_type,
        AttachmentType::Image | AttachmentType::Skill) && (file.attachment_type != AttachmentType::Text || super::attachment_api::needs_text_reader(file))) {
        let has_tool = |name: &str| mcp_info.enabled_servers.iter().any(|server|
            server.command.as_deref() == Some("aipp:operation") && server.tools.iter().any(|t| t.name == name && t.is_enabled));
        let mut pdf = false;
        if message_attachment_list.iter().any(|f| f.attachment_type == AttachmentType::PDF) {
            let llm = LLMDatabase::new(app_handle)?;
            let model = resolve_ask_model_detail(&llm, request.override_model_id.as_deref(), assistant_detail)
                .map_err(AppError::ProviderError)?;
            pdf = supports_pdf_input(&model.model.code, &model.provider.api_type, &model.model.request_mode);
        }
        message_attachment_list = super::attachment_api::prepare_chat_files(message_attachment_list, pdf, has_tool("read_file"), cfg!(desktop) && has_tool("execute_bash")).await?;
    }
    message_attachment_list.extend(extra_user_attachments);

    let context = message_attachment_list.iter()
        .filter(|a| a.attachment_type == AttachmentType::Text)
        .filter(|a| !agent || !a.attachment_url.as_deref().is_some_and(|p| std::path::Path::new(p).is_absolute()))
        .filter_map(|a| Some(format!(r#"<fileattachment name="{}">{}</fileattachment>"#,
            a.attachment_url.as_deref().unwrap_or("附件"), a.attachment_content.as_deref()?)))
        .collect::<Vec<_>>().join("\n");
    let system_prompt = override_prompt.unwrap_or(assistant_prompt_result);

    let (
        conversation_id,
        add_message_id,
        user_message_id,
        request_prompt_result_with_context,
        init_message_list,
        message_ids,
        db_token_counts,
    ) = if request.conversation_id.is_empty() {
        // 新对话逻辑

        // 本轮附加上下文接在附件之后、存进正文；发送内容与存储内容一致。
        let display_user_prompt_with_context = crate::utils::turn_context::append(
            &build_prompt_with_attachment_context(&display_user_prompt, &context), turn_context);
        let runtime_user_prompt_with_context = crate::utils::turn_context::append(
            &build_prompt_with_attachment_context(&runtime_user_prompt, &context), turn_context);
        let db_init_message_list = vec![
            (String::from("system"), system_prompt.clone(), vec![]),
            (
                String::from("user"),
                display_user_prompt_with_context.clone(),
                message_attachment_list.clone(),
            ),
        ];
        let runtime_init_message_list = vec![
            (String::from("system"), system_prompt, vec![]),
            (
                String::from("user"),
                runtime_user_prompt_with_context.clone(),
                message_attachment_list,
            ),
        ];
        debug!(
            assistant_id = request.assistant_id,
            attachment_count = attachment_ids.len(),
            "initialize new conversation"
        );
        let (conversation, created_messages) = init_conversation(
            app_handle,
            request.assistant_id,
            assistant_detail.model[0].id,
            assistant_detail.model[0].model_code.clone(),
            &db_init_message_list,
            user_metadata.as_deref(),
        )?;
        // 新建对话前选择的工作区/工作树，在会话刚落库时立刻绑定，确保首轮 Agent 启动直接生效。
        if let Some(initial) = request.initial_workspaces.as_ref().filter(|v| !v.is_empty()) {
            let mut conn = db.get_connection()?;
            let tx = conn.transaction()?;
            crate::db::workspace_db::replace_conversation_workspaces(&tx, conversation.id, initial)?;
            tx.commit()?;
        }
        // 获取用户消息的 ID（第二条消息是 user 类型）
        let user_msg_id =
            created_messages.iter().find(|m| m.message_type == "user").map(|m| m.id).unwrap_or(0);
        (
            conversation.id,
            None, // 不预先创建空的assistant消息，让流式处理动态创建
            user_msg_id,
            runtime_user_prompt_with_context,
            runtime_init_message_list,
            vec![], // New conversation: no message IDs needed (too few for compaction)
            vec![], // New conversation: no DB token counts
        )
    } else {
        // 已存在对话逻辑
        let conversation_id = request.conversation_id.parse::<i64>()?;
        let all_messages = db.message_repo().unwrap().list_by_conversation_id(conversation_id)?;

        let (message_list, metadata) =
            build_message_list_with_metadata_from_db(&all_messages, BranchSelection::LatestBranch);
        let mut branch_message_ids = metadata.message_ids;
        let mut branch_db_token_counts = metadata.db_token_counts;
        let has_system_message =
            message_list.iter().any(|(message_type, _, _)| message_type == "system");

        if !has_system_message {
            let system_message_created_time = all_messages
                .first()
                .map(|(message, _)| {
                    message.created_time.clone() - chrono::Duration::milliseconds(1)
                })
                .unwrap_or_else(chrono::Utc::now);
            db.message_repo()
                .unwrap()
                .create_without_touch_conversation(&Message {
                    id: 0,
                    parent_id: None,
                    conversation_id,
                    message_type: "system".to_string(),
                    content: system_prompt.clone(),
                    llm_model_id: Some(assistant_detail.model[0].id),
                    llm_model_name: Some(assistant_detail.model[0].model_code.clone()),
                    created_time: system_message_created_time,
                    start_time: None,
                    finish_time: None,
                    token_count: 0,
                    input_token_count: 0,
                    output_token_count: 0,
                    generation_group_id: None,
                    parent_group_id: None,
                    tool_calls_json: None,
                    metadata_json: None,
                    first_token_time: None,
                    ttft_ms: None,
                })
                .map_err(AppError::from)?;
            debug!(
                conversation_id,
                assistant_id = request.assistant_id,
                "injected missing system prompt into existing conversation"
            );
        }

        // 本轮附加上下文接在附件之后、存进正文；之后的回放（下一轮、工具续写、重新生成）与本次发送逐字一致。
        let display_user_prompt_with_context = crate::utils::turn_context::append(
            &build_prompt_with_attachment_context(&display_user_prompt, &context), turn_context);
        let runtime_user_prompt_with_context = crate::utils::turn_context::append(
            &build_prompt_with_attachment_context(&runtime_user_prompt, &context), turn_context);
        if native_queue::STEER_TARGET.try_with(|target| target.is_some()).unwrap_or(false) {
            let _gate = crate::api::ai::agent_driver::lifecycle::lock_conversation(app_handle, conversation_id).await?;
            let (handle, turn) = native_queue::STEER_TARGET.with(|target| {
                let target = target.as_ref().expect("steer target checked above");
                if native_queue::pi_permission_changed(app_handle, &target.session)? {
                    target.defer_for_permission.store(true, std::sync::atomic::Ordering::Release);
                    return Err(AppError::ProviderError("Pi 插队准备期间权限已改变，转为下轮派发".into()));
                }
                let binding = target.session.binding.as_ref().ok_or_else(|| AppError::ProviderError(
                    format!("插队目标缺少提供商绑定 [conversation={conversation_id}, turn={}]", target.turn)
                ))?;
                let current = crate::api::ai::agent_driver::lifecycle::session_binding(app_handle, conversation_id)?;
                let selected_provider = match request.override_model_id.as_deref() {
                    Some(model) => parse_agent_model_override(model).map(|(_, provider)| provider),
                    None => crate::api::assistant_api::resolve_acp_provider_id(&assistant_detail.model, &assistant_detail.model_configs),
                };
                if Some(binding) != current.as_ref() || Some(binding.provider_id) != selected_provider
                    || assistant_detail.assistant.assistant_type != Some(4) || target.assistant_id != assistant_detail.assistant.id {
                    return Err(AppError::ProviderError(format!("插队目标已改变 [conversation={conversation_id}, turn={}]", target.turn)));
                }
                LLMDatabase::new(app_handle)?.get_provider_for_request(binding.provider_id)
                    .map_err(|e| AppError::ProviderError(e.to_string()))?;
                Ok((target.session.handle.clone(), target.turn.clone()))
            })?;
            let prompt = crate::api::ai::agent_driver::prompt_with_file_paths(handle.metadata(), conversation_id,
                &runtime_user_prompt_with_context, &message_attachment_list)?;
            let images = message_attachment_list.iter().filter(|a| a.attachment_type == AttachmentType::Image).cloned().collect();
            native_queue::begin_delivery(&db).await?;
            handle.steer(turn, prompt, images).await?;
        } else {
            native_queue::begin_delivery(&db).await?;
        }
        // 添加用户消息
        let user_message = if let Ok(key) = crate::proactive::proposal::ACCEPTANCE.try_with(Clone::clone) {
            let id = crate::proactive::proposal::write_input(&mut db.get_connection()?, &key, conversation_id,
                request.assistant_id, &display_user_prompt_with_context, assistant_detail.model[0].id, &assistant_detail.model[0].model_code)
                .map_err(|e| AppError::UnknownError(format!("建议 {key} 派发失败：{e:#}")))?;
            db.message_repo()?.read(id)?.ok_or_else(|| AppError::UnknownError(format!("建议消息 #{id} 写入后无法读取")))?
        } else if let Some(turn) = origin.and_then(|s| s.strip_prefix("butler_group/")) {
            let turn = turn.parse::<i64>().map_err(|e| AppError::UnknownError(format!("群聊回复来源无效：{turn}；{e}")))?;
            // 写入前再确认这次回复仍在进行：用户已停止或成员已移出时，不把消息送进成员会话。
            let input = crate::db::butler_group::write_turn_input(&mut db.get_connection()?, turn, conversation_id,
                &display_user_prompt_with_context, Some(assistant_detail.model[0].id), Some(&assistant_detail.model[0].model_code), &mut message_attachment_list)
                .map_err(|e| AppError::UnknownError(format!("群聊回复 #{turn} 写入成员会话 #{conversation_id} 失败：{e:#}")))?;
            db.message_repo()?.read(input)?.ok_or_else(|| AppError::UnknownError(format!("群聊消息 {input} 写入后丢失")))?
        } else if let Some(peer) = origin.and_then(|s| s.strip_prefix("butler_peer/")) {
            let (id, leg) = peer.split_once('/').ok_or_else(|| AppError::UnknownError("协作来源格式无效".into()))?;
            let id = id.parse::<i64>().map_err(|e| AppError::UnknownError(e.to_string()))?;
            let input = crate::db::butler_peer::write_input(&mut db.get_connection()?, id, leg,
                conversation_id, &display_user_prompt_with_context, assistant_detail.model[0].id,
                &assistant_detail.model[0].model_code)
                .map_err(|e| AppError::UnknownError(format!("exchange={id} 写入协作消息失败：{e}")))?;
            crate::api::butler_peer::updated(app_handle);
            db.message_repo()?.read(input)?.ok_or_else(|| AppError::UnknownError(format!("协作触发消息 {input} 写入后丢失")))?
        } else {
            // 内部续跑的来源与回送标记随消息一次写入
            // 内部续跑标记；管家会话的引用身份（引用回复）随用户消息保存，重进或重启后仍可追溯。
            let metadata = if let Some(id) = RECOVERED_QUESTION_ID.try_with(Clone::clone).ok().flatten() {
                Some(serde_json::json!({"origin":"internal","recovered_question_id":id}).to_string())
            } else {
                (origin == Some("internal")).then(crate::api::butler_api::internal_prompt_metadata).or(user_metadata)
            };
            let message = add_message_with_metadata(app_handle, None, conversation_id, "user".to_string(),
                display_user_prompt_with_context.clone(), Some(assistant_detail.model[0].id),
                Some(assistant_detail.model[0].model_code.clone()), None, None, 0, None, None, metadata)?;
            message
        };

        if let Some(followup) = origin.and_then(|s| s.strip_prefix("butler_followup/")) {
            let id = followup.parse::<i64>().map_err(|e| AppError::UnknownError(format!("续接来源无效：{e}")))?;
            if !crate::db::butler_work::bind_followup_input(&db.get_connection()?, id, conversation_id, user_message.id)? {
                return Err(AppError::UnknownError("续接已停止，未调用模型".into()));
            }
        }

        // 更新 attachment 的 message_id，关联到新创建的用户消息
        // 这确保后续查询时能正确获取 attachment（通过 LEFT JOIN message.id = ma.message_id）
        if message_attachment_list.iter().any(|row| row.message_id != user_message.id) {
            let repo = db.attachment_repo()?;
            for row in &mut message_attachment_list {
                row.id = repo.bind_to_message(row, user_message.id)?;
                row.message_id = user_message.id;
            }
        }

        // 发送消息添加事件
        let files = message_attachment_list.iter().cloned().map(|mut row| {
            row.message_id = user_message.id;
            row
        }).collect();
        let detail = super::conversation_api::message_detail(user_message.clone(), files, false);
        let add_event = ConversationEvent {
            r#type: "message_add".to_string(),
            data: serde_json::json!({"message_id": user_message.id, "message_type": "user", "message": detail}),
        };

        let _ =
            app_handle.emit(format!("conversation_event_{}", conversation_id).as_str(), add_event);

        let update_event = ConversationEvent {
            r#type: "message_update".to_string(),
            data: serde_json::to_value(MessageUpdateEvent {
                message_id: user_message.id,
                message_type: "user".to_string(),
                content: display_user_prompt_with_context.clone(),
                is_done: false,
                token_count: None,
                input_token_count: None,
                output_token_count: None,
                ttft_ms: None,
                tps: None,
            })
            .unwrap(),
        };
        let _ = app_handle
            .emit(format!("conversation_event_{}", conversation_id).as_str(), update_event);

        let mut updated_message_list = message_list;
        if !has_system_message {
            updated_message_list.insert(0, (String::from("system"), system_prompt, vec![]));
            // system 消息不来自 DB，为其补充占位 id 和 token
            branch_message_ids.insert(0, 0);
            branch_db_token_counts.insert(0, 0);
        }
        updated_message_list.push((
            String::from("user"),
            runtime_user_prompt_with_context.clone(),
            message_attachment_list,
        ));
        // 新的 user 消息还没有 DB token count
        branch_message_ids.push(user_message.id);
        branch_db_token_counts.push(0);

        (
            conversation_id,
            None, // 不预先创建空的assistant消息，让流式处理动态创建
            user_message.id,
            runtime_user_prompt_with_context,
            updated_message_list,
            branch_message_ids,
            branch_db_token_counts,
        )
    };
    Ok((
        conversation_id,
        add_message_id,
        user_message_id,
        request_prompt_result_with_context,
        init_message_list,
        message_ids,
        db_token_counts,
    ))
}

/// 获取指定对话的当前活动焦点状态（用于前端闪亮边框同步）
#[tauri::command]
pub async fn get_activity_focus(
    activity_manager: State<'_, ConversationActivityManager>,
    conversation_id: i64,
) -> Result<ActivityFocus, String> {
    Ok(activity_manager.get_focus(conversation_id).await)
}

/// 获取指定对话的当前闪亮状态快照（用于前端单一状态源同步）
#[tauri::command]
pub async fn get_shine_state(
    activity_manager: State<'_, ConversationActivityManager>,
    conversation_id: i64,
) -> Result<ConversationShineState, String> {
    Ok(activity_manager.get_shine_state(conversation_id).await)
}

/// 获取指定对话的运行状态快照（用于发送按钮运行态判断）
#[tauri::command]
pub async fn get_conversation_runtime_state(
    activity_manager: State<'_, ConversationActivityManager>,
    conversation_id: i64,
) -> Result<ConversationRuntimeState, String> {
    Ok(activity_manager.get_runtime_state(conversation_id).await)
}

/// 列出当前正在运行的对话 ID（供侧边栏列表初始同步）
#[tauri::command]
pub async fn list_running_conversation_ids(
    activity_manager: State<'_, ConversationActivityManager>,
) -> Result<Vec<i64>, String> {
    Ok(activity_manager.list_running_conversation_ids().await)
}

/// 重新生成对话标题
#[tauri::command]
pub async fn regenerate_conversation_title(
    app_handle: tauri::AppHandle,
    window: tauri::Window,
    feature_config_state: State<'_, FeatureConfigState>,
    conversation_id: i64,
) -> Result<(), AppError> {
    let conversation_db = ConversationDatabase::new(&app_handle).map_err(|e| {
    tracing::error!(error = %e, "failed to create conversation_db in tool_result_continue_ask_ai");
        AppError::from(e)
    })?;

    // 获取对话的消息
    let messages =
        conversation_db.message_repo().unwrap().list_by_conversation_id(conversation_id)?;

    if messages.is_empty() {
        return Err(AppError::InsufficientMessages);
    }

    // 获取第一条用户消息（必须有）
    let user_message = messages
        .iter()
        .find(|(msg, _)| msg.message_type == "user")
        .map(|(msg, _)| msg)
        .ok_or_else(|| AppError::InsufficientMessages)?;

    // 获取第一条AI回答（可选）
    let response_message =
        messages.iter().find(|(msg, _)| msg.message_type == "response").map(|(msg, _)| msg);

    // 获取特性配置
    let config_feature_map = feature_config_state.config_feature_map.lock().await;

    // 调用内部的 generate_title 函数
    let response_content = response_message.map(|msg| msg.content.clone()).unwrap_or_default(); // 如果没有回答，使用空字符串

    generate_title(
        &app_handle,
        conversation_id,
        crate::utils::turn_context::visible(&user_message.content).to_string(),
        response_content,
        config_feature_map.clone(),
        window,
    )
    .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        apply_hook_messages, apply_openai_responses_stateful_request_options,
        collect_openai_responses_instructions, maybe_select_openai_responses_stateful_messages,
        parse_agent_model_override, prepare_openai_responses_request_messages,
        resolve_tool_name, ToolNameMapping,
    };
    use crate::db::conversation_db::{AttachmentType, Message, MessageAttachment};
    use crate::db::system_db::FeatureConfig;
    use std::collections::HashMap;

    #[test]
    fn test_queue_message_has_input_accepts_attachment_only() {
        use super::queue_message_has_input;
        assert!(queue_message_has_input("", Some(&[37])));
        assert!(queue_message_has_input("正文", None));
        assert!(!queue_message_has_input("  ", None));
        assert!(!queue_message_has_input("", Some(&[])));
        assert!(!queue_message_has_input("", Some(&[-1])));
    }

    fn sample_attachment(hash: &str) -> MessageAttachment {
        MessageAttachment {
            id: 0,
            message_id: 0,
            attachment_type: AttachmentType::Text,
            attachment_url: None,
            attachment_content: Some("attachment".to_string()),
            attachment_hash: Some(hash.to_string()),
            use_vector: false,
            token_count: None,
        }
    }

    fn enabled_stateful_feature_config() -> HashMap<String, HashMap<String, FeatureConfig>> {
        let mut network_config = HashMap::new();
        network_config.insert(
            "openai_responses_stateful_enabled".to_string(),
            FeatureConfig {
                id: None,
                feature_code: "network_config".to_string(),
                key: "openai_responses_stateful_enabled".to_string(),
                value: "true".to_string(),
                data_type: "boolean".to_string(),
                description: None,
            },
        );
        network_config.insert(
            "openai_prompt_cache_key_enabled".to_string(),
            FeatureConfig {
                id: None,
                feature_code: "network_config".to_string(),
                key: "openai_prompt_cache_key_enabled".to_string(),
                value: "false".to_string(),
                data_type: "boolean".to_string(),
                description: None,
            },
        );
        HashMap::from([("network_config".to_string(), network_config)])
    }

    fn enabled_stateful_and_prompt_cache_feature_config() -> HashMap<String, HashMap<String, FeatureConfig>> {
        let mut config = enabled_stateful_feature_config();
        if let Some(network_config) = config.get_mut("network_config") {
            if let Some(prompt_cache_config) =
                network_config.get_mut("openai_prompt_cache_key_enabled")
            {
                prompt_cache_config.value = "true".to_string();
            }
        }
        config
    }

    fn api_test_message(id: i64, message_type: &str, metadata_json: Option<&str>) -> Message {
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
    fn agent_model_override_resolves_model_and_provider() {
        assert_eq!(
            parse_agent_model_override("deepseek-v4-flash%%54"),
            Some(("deepseek-v4-flash", 54))
        );
        assert_eq!(parse_agent_model_override("deepseek-v4-flash"), None);
        assert_eq!(parse_agent_model_override("model%%0"), None);
    }

    #[test]
    fn legacy_acp_claude_cli_provider_uses_stream_json_transport() {
        let config = crate::db::llm_db::LLMProviderConfig {
            id: 54,
            name: "acp_cli_command".into(),
            llm_provider_id: 54,
            value: "C:\\Users\\admin\\.local\\bin\\claude.exe".into(),
            append_location: "".into(),
            is_addition: false,
        };
        assert!(super::is_claude_code_provider("acp", &[config]));
    }

    #[test]
    fn regular_acp_provider_keeps_acp_transport() {
        let config = crate::db::llm_db::LLMProviderConfig {
            id: 1,
            name: "acp_cli_command".into(),
            llm_provider_id: 1,
            value: "my-agent".into(),
            append_location: "".into(),
            is_addition: false,
        };
        assert!(!super::is_claude_code_provider("acp", &[config]));
        assert!(super::is_claude_code_provider("anthropic", &[]));
    }

    #[test]
    fn test_stateful_bootstrap_stores_full_history_without_previous_response_id() {
        let messages = vec![("user".to_string(), "hello".to_string(), Vec::new())];
        let feature_config = enabled_stateful_feature_config();

        let (selected_messages, previous_response_id, store_response, instructions) =
            maybe_select_openai_responses_stateful_messages(
                &feature_config,
                "openai_api",
                "responses",
                42,
                &messages,
                &[1],
                &[],
                false,
                false,
                false,
            );

        assert_eq!(selected_messages.len(), 1);
        assert_eq!(selected_messages[0].0, "user");
        assert_eq!(selected_messages[0].1, "hello");
        assert_eq!(previous_response_id, None);
        assert!(store_response);
        assert_eq!(instructions, None);
    }

    #[test]
    fn test_apply_stateful_options_sets_previous_response_id_and_store() {
        let request = genai::chat::ChatRequest::from_user("again");
        let request = apply_openai_responses_stateful_request_options(
            request,
            Some("resp_123".to_string()),
            true,
            Some("system stays current".to_string()),
        );

        assert_eq!(request.previous_response_id.as_deref(), Some("resp_123"));
        assert_eq!(request.store, Some(true));
        assert_eq!(request.system.as_deref(), Some("system stays current"));
    }

    #[test]
    fn test_stateful_continuation_carries_system_as_instructions() {
        let messages = vec![
            ("system".to_string(), "follow this system prompt".to_string(), Vec::new()),
            ("user".to_string(), "hello".to_string(), Vec::new()),
        ];

        assert_eq!(
            collect_openai_responses_instructions(&messages).as_deref(),
            Some("follow this system prompt")
        );
    }

    #[test]
    fn test_stateful_continuation_selects_incremental_input_and_keeps_system_instructions() {
        let messages = vec![
            ("system".to_string(), "follow this system prompt".to_string(), Vec::new()),
            ("user".to_string(), "hello".to_string(), Vec::new()),
            ("response".to_string(), "hi".to_string(), Vec::new()),
            ("user".to_string(), "again".to_string(), Vec::new()),
        ];
        let all_messages = vec![
            (api_test_message(1, "system", None), None),
            (api_test_message(2, "user", None), None),
            (
                api_test_message(3, "response", Some(r#"{"response_id":"resp_1"}"#)),
                None,
            ),
            (api_test_message(4, "user", None), None),
        ];
        let feature_config = enabled_stateful_feature_config();

        let (selected_messages, previous_response_id, store_response, instructions) =
            maybe_select_openai_responses_stateful_messages(
                &feature_config,
                "openai_api",
                "responses",
                42,
                &messages,
                &[1, 2, 3, 4],
                &all_messages,
                false,
                false,
                false,
            );

        assert_eq!(selected_messages.len(), 1);
        assert_eq!(selected_messages[0].0, "user");
        assert_eq!(selected_messages[0].1, "again");
        assert_eq!(previous_response_id.as_deref(), Some("resp_1"));
        assert!(store_response);
        assert_eq!(
            instructions.as_deref(),
            Some("follow this system prompt")
        );
    }

    #[test]
    fn test_stateful_continuation_uses_full_history_when_native_tools_are_available() {
        let messages = vec![
            ("system".to_string(), "follow this system prompt".to_string(), Vec::new()),
            ("user".to_string(), "hello".to_string(), Vec::new()),
            ("response".to_string(), "hi".to_string(), Vec::new()),
            ("tool_result".to_string(), "loaded tool catalog".to_string(), Vec::new()),
            ("response".to_string(), "tool ready".to_string(), Vec::new()),
            ("user".to_string(), "again".to_string(), Vec::new()),
        ];
        let all_messages = vec![
            (api_test_message(1, "system", None), None),
            (api_test_message(2, "user", None), None),
            (
                api_test_message(3, "response", Some(r#"{"response_id":"resp_1"}"#)),
                None,
            ),
            (api_test_message(4, "tool_result", None), None),
            (
                api_test_message(5, "response", Some(r#"{"response_id":"resp_2"}"#)),
                None,
            ),
            (api_test_message(6, "user", None), None),
        ];
        let feature_config = enabled_stateful_feature_config();

        let (selected_messages, previous_response_id, store_response, instructions) =
            maybe_select_openai_responses_stateful_messages(
                &feature_config,
                "openai_api",
                "responses",
                42,
                &messages,
                &[1, 2, 3, 4, 5, 6],
                &all_messages,
                false,
                false,
                true,
            );

        let selected_roles_and_content = selected_messages
            .iter()
            .map(|(role, content, _)| (role.as_str(), content.as_str()))
            .collect::<Vec<_>>();
        let expected_roles_and_content = messages
            .iter()
            .map(|(role, content, _)| (role.as_str(), content.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(selected_roles_and_content, expected_roles_and_content);
        assert_eq!(previous_response_id, None);
        assert!(store_response);
        assert_eq!(instructions, None);
    }

    #[test]
    fn test_prompt_cache_takes_priority_over_stateful_continuation() {
        let messages = vec![
            ("system".to_string(), "stable system prompt".to_string(), Vec::new()),
            ("user".to_string(), "hello".to_string(), Vec::new()),
            ("response".to_string(), "hi".to_string(), Vec::new()),
            ("user".to_string(), "again".to_string(), Vec::new()),
        ];
        let all_messages = vec![
            (api_test_message(1, "system", None), None),
            (api_test_message(2, "user", None), None),
            (
                api_test_message(3, "response", Some(r#"{"response_id":"resp_1"}"#)),
                None,
            ),
            (api_test_message(4, "user", None), None),
        ];
        let feature_config = enabled_stateful_and_prompt_cache_feature_config();

        let (selected_messages, previous_response_id, store_response, instructions) =
            maybe_select_openai_responses_stateful_messages(
                &feature_config,
                "openai_api",
                "responses",
                42,
                &messages,
                &[1, 2, 3, 4],
                &all_messages,
                false,
                false,
                false,
            );

        assert_eq!(selected_messages.len(), messages.len());
        assert_eq!(selected_messages[0].0, "system");
        assert_eq!(selected_messages[3].1, "again");
        assert_eq!(previous_response_id, None);
        assert!(!store_response);
        assert_eq!(instructions, None);
    }

    #[test]
    fn test_openai_responses_full_history_promotes_system_to_instructions() {
        let messages = vec![
            ("system".to_string(), "stable system".to_string(), Vec::new()),
            ("user".to_string(), "hello".to_string(), Vec::new()),
        ];

        let (request_messages, instructions) = prepare_openai_responses_request_messages(
            "openai_api",
            "responses",
            messages,
            None,
        );

        assert_eq!(instructions.as_deref(), Some("stable system"));
        assert_eq!(request_messages.len(), 1);
        assert_eq!(request_messages[0].0, "user");
        assert_eq!(request_messages[0].1, "hello");
    }

    #[test]
    #[ignore = "temporary local probe: reads real AIPP conversation/mcp databases"]
    fn probe_openai_responses_prompt_cache_prefix_stability_for_latest_conversation() {
        use crate::api::ai::conversation::{build_message_list_with_metadata_from_db, BranchSelection};
        use crate::utils::db_utils::{get_datetime_from_row, get_required_datetime_from_row};
        use rusqlite::{Connection, OpenFlags};
        use sha2::{Digest, Sha256};
        use std::env;
        use std::fs;
        use std::path::PathBuf;

        fn app_db_dir() -> PathBuf {
            env::var("AIPP_CACHE_PREFIX_PROBE_DB_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| {
                    let home = env::var("HOME").expect("HOME is required on macOS");
                    PathBuf::from(home)
                        .join("Library/Application Support/com.xieisabug.aipp/db")
                })
        }

        fn snapshot_db_dir(source_db_dir: PathBuf) -> PathBuf {
            let snapshot_dir = env::temp_dir()
                .join(format!("aipp-cache-prefix-probe-{}", std::process::id()));
            fs::create_dir_all(&snapshot_dir).expect("create probe db snapshot dir");
            for db_name in ["conversation.db", "mcp.db"] {
                let source = source_db_dir.join(db_name);
                let target = snapshot_dir.join(db_name);
                fs::copy(&source, &target).unwrap_or_else(|err| {
                    panic!(
                        "copy probe db snapshot from {} to {}: {err}",
                        source.display(),
                        target.display()
                    )
                });
            }
            snapshot_dir
        }

        fn open_readonly(path: PathBuf) -> Connection {
            assert!(
                path.exists(),
                "probe sqlite db does not exist: {}",
                path.display()
            );
            Connection::open_with_flags(
                &path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .unwrap_or_else(|err| panic!("open readonly sqlite db {}: {err}", path.display()))
        }

        fn short_hash(value: &serde_json::Value) -> String {
            let bytes = serde_json::to_vec(value).expect("serialize value for hash");
            hex::encode(&Sha256::digest(bytes)[..8])
        }

        fn latest_conversation_id(conn: &Connection) -> i64 {
            conn.query_row(
                "select id from conversation order by datetime(created_time) desc limit 1",
                [],
                |row| row.get(0),
            )
            .expect("read latest conversation id")
        }

        fn load_messages(
            conn: &Connection,
            conversation_id: i64,
        ) -> Vec<(Message, Option<MessageAttachment>)> {
            let mut stmt = conn
                .prepare(
                    "select id,parent_id,conversation_id,message_type,content,llm_model_id,\
                            llm_model_name,created_time,start_time,finish_time,token_count,\
                            input_token_count,output_token_count,generation_group_id,parent_group_id,\
                            tool_calls_json,metadata_json,first_token_time,ttft_ms \
                     from message where conversation_id = ? order by id",
                )
                .expect("prepare message query");
            stmt.query_map([conversation_id], |row| {
                Ok((
                    Message {
                        id: row.get(0)?,
                        parent_id: row.get(1)?,
                        conversation_id: row.get(2)?,
                        message_type: row.get(3)?,
                        content: row.get(4)?,
                        llm_model_id: row.get(5)?,
                        llm_model_name: row.get(6)?,
                        created_time: get_required_datetime_from_row(row, 7, "created_time")?,
                        start_time: get_datetime_from_row(row, 8)?,
                        finish_time: get_datetime_from_row(row, 9)?,
                        token_count: row.get(10)?,
                        input_token_count: row.get(11)?,
                        output_token_count: row.get(12)?,
                        generation_group_id: row.get(13)?,
                        parent_group_id: row.get(14)?,
                        tool_calls_json: row.get(15)?,
                        metadata_json: row.get(16)?,
                        first_token_time: get_datetime_from_row(row, 17)?,
                        ttft_ms: row.get(18)?,
                    },
                    None,
                ))
            })
            .expect("query messages")
            .collect::<Result<Vec<_>, _>>()
            .expect("read messages")
        }

        fn load_tool_signature(db_dir: PathBuf, conversation_id: i64) -> serde_json::Value {
            let conn = open_readonly(db_dir.join("mcp.db"));
            let mut stmt = conn
                .prepare(
                    "select s.name, t.tool_name, coalesce(t.tool_description, ''), coalesce(t.parameters, '') \
                     from mcp_server_tool t \
                     join mcp_server s on s.id = t.server_id \
                     where t.is_enabled = 1 and s.is_enabled = 1 and ( \
                         (s.command = 'aipp:agent' and t.tool_name in ('load_mcp_server', 'load_mcp_tool')) \
                         or t.id in ( \
                             select tool_id from conversation_mcp_loaded_tool \
                             where conversation_id = ? and status = 'valid' \
                         ) \
                     ) \
                     order by s.name, t.tool_name",
                )
                .expect("prepare tool signature query");
            let tools = stmt
                .query_map([conversation_id], |row| {
                    Ok(serde_json::json!({
                        "server": row.get::<_, String>(0)?,
                        "name": row.get::<_, String>(1)?,
                        "description": row.get::<_, String>(2)?,
                        "parameters": serde_json::from_str::<serde_json::Value>(
                            &row.get::<_, String>(3)?
                        ).unwrap_or_else(|_| serde_json::json!({ "type": "object" })),
                    }))
                })
                .expect("query tool signature")
                .collect::<Result<Vec<_>, _>>()
                .expect("read tool signature");
            serde_json::json!(tools)
        }

        fn request_payload_shape(
            messages: &[(Message, Option<MessageAttachment>)],
            tools: &serde_json::Value,
        ) -> (serde_json::Value, Vec<serde_json::Value>) {
            let (message_list, _) =
                build_message_list_with_metadata_from_db(messages, BranchSelection::LatestBranch);
            let (input_messages, instructions) = prepare_openai_responses_request_messages(
                "openai_api",
                "responses",
                message_list,
                None,
            );
            let instructions = serde_json::json!(instructions.unwrap_or_default());
            let input = input_messages
                .iter()
                .map(|(role, content, _)| {
                    serde_json::json!({
                        "role": role,
                        "content": content,
                    })
                })
                .collect::<Vec<_>>();
            (
                serde_json::json!({
                    "instructions": instructions,
                    "tools": tools,
                    "input": input,
                }),
                input,
            )
        }

        fn append_synthetic_message(
            messages: &mut Vec<(Message, Option<MessageAttachment>)>,
            conversation_id: i64,
            message_type: &str,
            content: String,
        ) {
            let now = chrono::Utc::now();
            let next_id = messages.iter().map(|(message, _)| message.id).max().unwrap_or(0) + 1;
            messages.push((
                Message {
                    id: next_id,
                    parent_id: None,
                    conversation_id,
                    message_type: message_type.to_string(),
                    content,
                    llm_model_id: None,
                    llm_model_name: if message_type == "response" {
                        Some("gpt-5.5".to_string())
                    } else {
                        None
                    },
                    created_time: now,
                    start_time: Some(now),
                    finish_time: Some(now),
                    token_count: 0,
                    input_token_count: 0,
                    output_token_count: 0,
                    generation_group_id: None,
                    parent_group_id: None,
                    tool_calls_json: None,
                    metadata_json: None,
                    first_token_time: None,
                    ttft_ms: None,
                },
                None,
            ));
        }

        let source_db_dir = app_db_dir();
        let db_dir = snapshot_db_dir(source_db_dir.clone());
        println!(
            "cache-prefix-probe source_db_dir={} snapshot_db_dir={}",
            source_db_dir.display(),
            db_dir.display()
        );
        let conversation_conn = open_readonly(db_dir.join("conversation.db"));
        let conversation_id = env::var("AIPP_CACHE_PREFIX_PROBE_CONVERSATION_ID")
            .ok()
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or_else(|| latest_conversation_id(&conversation_conn));
        let mut messages = load_messages(&conversation_conn, conversation_id);
        let tools = load_tool_signature(db_dir, conversation_id);
        let tools_hash = short_hash(&tools);
        let mut previous_input: Option<Vec<serde_json::Value>> = None;

        println!(
            "cache-prefix-probe conversation_id={conversation_id} initial_messages={} tools={} tools_hash={tools_hash}",
            messages.len(),
            tools.as_array().map(|tools| tools.len()).unwrap_or(0)
        );

        for round in 1..=4 {
            append_synthetic_message(
                &mut messages,
                conversation_id,
                "user",
                format!("synthetic user follow-up round {round}"),
            );

            let (payload, input) = request_payload_shape(&messages, &tools);
            let input_hash = short_hash(&serde_json::json!(input));
            let instructions_hash = short_hash(payload.get("instructions").unwrap());
            let previous_is_prefix = previous_input
                .as_ref()
                .map(|previous| input.starts_with(previous))
                .unwrap_or(true);
            let last_role = input
                .last()
                .and_then(|value| value.get("role"))
                .and_then(|value| value.as_str())
                .unwrap_or("");
            let system_in_input = input
                .iter()
                .any(|value| value.get("role").and_then(|role| role.as_str()) == Some("system"));
            println!(
                "round={round} instructions_hash={instructions_hash} tools_hash={tools_hash} input_items={} input_hash={input_hash} previous_input_is_prefix={previous_is_prefix} last_role={last_role} system_in_input={system_in_input}",
                input.len()
            );
            assert!(previous_is_prefix, "previous request input must remain next request prefix");
            assert_eq!(last_role, "user", "new user message should be at the end");
            assert!(!system_in_input, "Responses system prompt should stay in instructions");

            previous_input = Some(input);
            append_synthetic_message(
                &mut messages,
                conversation_id,
                "response",
                format!("synthetic assistant response round {round}"),
            );
        }
    }

    #[test]
    fn test_non_responses_request_keeps_system_in_message_list() {
        let messages = vec![
            ("system".to_string(), "stable system".to_string(), Vec::new()),
            ("user".to_string(), "hello".to_string(), Vec::new()),
        ];

        let (request_messages, instructions) = prepare_openai_responses_request_messages(
            "openai_api",
            "chat",
            messages,
            None,
        );

        assert_eq!(instructions, None);
        assert_eq!(request_messages.len(), 2);
        assert_eq!(request_messages[0].0, "system");
    }

    #[test]
    fn test_apply_hook_messages_updates_existing_message_and_preserves_attachments() {
        let messages = vec![(
            "user".to_string(),
            "original".to_string(),
            vec![sample_attachment("keep-me")],
        )];
        let hook_context = serde_json::json!({
            "messages": [
                {
                    "index": 0,
                    "messageType": "user",
                    "content": "patched"
                }
            ]
        });

        let updated = apply_hook_messages(messages, &hook_context);

        assert_eq!(updated.len(), 1);
        assert_eq!(updated[0].0, "user");
        assert_eq!(updated[0].1, "patched");
        assert_eq!(updated[0].2.len(), 1);
        assert_eq!(updated[0].2[0].attachment_hash.as_deref(), Some("keep-me"));
    }

    #[test]
    fn test_apply_hook_messages_can_insert_hidden_message_after_existing_message() {
        let messages = vec![
            (
                "user".to_string(),
                "question".to_string(),
                vec![sample_attachment("first")],
            ),
            ("assistant".to_string(), "answer".to_string(), Vec::new()),
        ];
        let hook_context = serde_json::json!({
            "messages": [
                {
                    "index": 0
                },
                {
                    "messageType": "system",
                    "content": "<plugin_hidden_context>secret</plugin_hidden_context>"
                },
                {
                    "index": 1
                }
            ]
        });

        let updated = apply_hook_messages(messages, &hook_context);

        assert_eq!(updated.len(), 3);
        assert_eq!(updated[0].0, "user");
        assert_eq!(updated[1].0, "system");
        assert_eq!(updated[1].1, "<plugin_hidden_context>secret</plugin_hidden_context>");
        assert!(updated[1].2.is_empty());
        assert_eq!(updated[2].0, "assistant");
        assert_eq!(updated[0].2[0].attachment_hash.as_deref(), Some("first"));
    }

    #[test]
    fn test_resolve_tool_name_recovers_unique_bare_tool_name_from_mapping() {
        let mut mapping = ToolNameMapping::new();
        mapping.insert(
            "operation__list_directory".to_string(),
            ("operation".to_string(), "list_directory".to_string()),
        );

        let resolved = resolve_tool_name("list_directory", &mapping);

        assert_eq!(
            resolved,
            ("operation".to_string(), "list_directory".to_string())
        );
    }

    #[test]
    fn test_resolve_tool_name_recovers_unique_sanitized_bare_tool_name_from_mapping() {
        let mut mapping = ToolNameMapping::new();
        mapping.insert(
            "server__list_directory".to_string(),
            ("文件工具".to_string(), "list directory".to_string()),
        );

        let resolved = resolve_tool_name("list_directory", &mapping);

        assert_eq!(
            resolved,
            ("文件工具".to_string(), "list directory".to_string())
        );
    }

    #[test]
    fn test_resolve_tool_name_keeps_default_fallback_for_ambiguous_bare_tool_name() {
        let mut mapping = ToolNameMapping::new();
        mapping.insert(
            "operation__list_directory".to_string(),
            ("operation".to_string(), "list_directory".to_string()),
        );
        mapping.insert(
            "workspace__list_directory".to_string(),
            ("workspace".to_string(), "list_directory".to_string()),
        );

        let resolved = resolve_tool_name("list_directory", &mapping);

        assert_eq!(
            resolved,
            ("default".to_string(), "list_directory".to_string())
        );
    }
}

/// Public continuation requests name a persisted call, not the current turn.
/// Reused native IDs are ambiguous and must not silently pick a newer operation.
fn resolve_continuation_source(calls:&[crate::db::mcp_db::MCPToolCall],conversation:i64,key:&str)->Result<i64,String> {
    let matches=calls.iter().filter(|call|call.conversation_id==conversation &&
        call.llm_call_id.as_deref().map_or_else(||key==format!("mcp_tool_call_{}",call.id),|id|id==key)).collect::<Vec<_>>();
    if matches.len()!=1 {return Err("找不到唯一对应的工具调用，不能猜测续写所属回合".into());}
    matches[0].assistant_message_id.or(matches[0].message_id)
        .ok_or_else(||"工具调用缺少原始消息身份，不能续写".into())
}
#[cfg(test)]
#[path="butler_source_tests.rs"]
mod butler_source_tests;

fn ensure_queue_supported(assistant_type: Option<i64>) -> Result<(), AppError> {
    match assistant_type {
        Some(3) => Err(AppError::UnknownError("插件助手暂不支持运行中排队发送".into())),
        _ => Ok(()),
    }
}

// Preserve trustworthy evidence before handoff, but never execute the old turn
// until the stricter goal/control checks below the handoff have also passed.
fn validate_continuation_identity(conn: &rusqlite::Connection, conversation: i64, source: Option<i64>) -> Result<(), AppError> {
    if let Some(source) = source {
        let belongs: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM message WHERE id=?1 AND conversation_id=?2)",
            rusqlite::params![source, conversation], |row| row.get(0),
        )?;
        if !belongs { return Err(AppError::UnknownError("工具结果所属回合与当前对话不一致".into())); }
        crate::db::butler_peer::ensure_not_preempted(conn, conversation, source)
            .map_err(|error| AppError::UnknownError(error.to_string()))?;
    } else if crate::db::butler_goal::is_butler(conn, conversation)
        .map_err(|e| AppError::UnknownError(e.to_string()))? {
        return Err(AppError::UnknownError("工具结果缺少原始回合身份".into()));
    }
    Ok(())
}

async fn yield_to_group_interjection(app: &tauri::AppHandle, db: &ConversationDatabase, conversation: i64,
    source: Option<i64>) -> Result<bool, AppError> {
    if !crate::db::butler_group::interjection::after_tools(&mut db.get_connection()?, conversation, source)? {
        return Ok(false);
    }
    if let Some(source) = source {
        app.state::<ConversationActivityManager>().finish_continuation(app, conversation, source).await;
    }
    crate::api::butler_group_runtime::wake();
    Ok(true)
}

fn prepare_queued_goal(conn: &rusqlite::Connection, conversation: i64, intent: Option<&str>, prompt: &str) -> Result<Option<i64>, AppError> {
    // Natural input is bound only at dispatch, never to an old queued revision.
    match intent {
        None => Ok(None),
        Some(intent) => crate::db::butler_goal::apply_in_transaction(conn, conversation, intent, prompt)
            .map(|goal| goal.map(|goal| goal.revision))
            .map_err(|e| AppError::UnknownError(e.to_string())),
    }
}
