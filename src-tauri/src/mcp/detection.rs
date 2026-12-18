use crate::api::ai::types::McpOverrideConfig;
use crate::api::ai_api::sanitize_tool_name;
use crate::db::conversation_db::Repository;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, OnceLock};
use tokio::sync::Mutex; // for repository.read
use tracing::{debug, error, instrument, warn};

// 对话级别的 MCP 执行状态管理
type ConversationMcpState = Arc<Mutex<HashMap<i64, u32>>>;

static CONVERSATION_MCP_DEPTH: OnceLock<ConversationMcpState> = OnceLock::new();

const MAX_MCP_RECURSION_DEPTH: u32 = 3;

pub(crate) fn should_auto_run_tool(
    mcp_override_config: Option<&McpOverrideConfig>,
    server_name: &str,
    tool_name: &str,
    default_auto_run: bool,
    server_command: Option<&str>,
) -> bool {
    // ask_user_question / preview_* are themselves the user-facing interaction.
    // They must never sit in pending waiting for a separate "run" permission click.
    if server_command == Some("aipp:ui_interaction")
        && matches!(tool_name, "ask_user_question" | "preview_code" | "preview_file" | "present_choices")
    {
        return true;
    }
    // office_edit 只生成新副本，用户发出选区就是在请求修改，不再单独等“运行”确认。
    if server_command == Some(crate::mcp::builtin_mcp::office::COMMAND) && crate::mcp::builtin_mcp::office::is_tool(tool_name) {
        return true;
    }
    if let Some(all_auto_run) = mcp_override_config.and_then(|cfg| cfg.all_tool_auto_run) {
        return all_auto_run;
    }
    let Some(tool_overrides) = mcp_override_config.and_then(|cfg| cfg.tool_auto_run.as_ref())
    else {
        return default_auto_run;
    };

    let exact_key = format!("{}/{}", server_name, tool_name);
    if let Some(value) = tool_overrides.get(&exact_key) {
        return *value;
    }
    let normalized_key = format!("{}/{}", sanitize_tool_name(server_name), tool_name);
    if let Some(value) = tool_overrides.get(&normalized_key) {
        return *value;
    }

    default_auto_run
}

#[cfg(test)]
mod auto_run_tests {
    use super::*;

    #[test]
    fn test_builtin_ui_interaction_tools_auto_run_even_when_disabled_by_config() {
        let override_config = McpOverrideConfig {
            all_tool_auto_run: Some(false),
            tool_auto_run: None,
            use_native_toolcall: None,
            tool_call_timeout: None,
        };
        assert!(should_auto_run_tool(
            Some(&override_config),
            "UI交互工具",
            "preview_code",
            false,
            Some("aipp:ui_interaction"),
        ));
        assert!(should_auto_run_tool(
            Some(&override_config),
            "UI交互工具",
            "preview_file",
            false,
            Some("aipp:ui_interaction"),
        ));
        assert!(should_auto_run_tool(
            Some(&override_config),
            "UI交互工具",
            "ask_user_question",
            false,
            Some("aipp:ui_interaction"),
        ));
        assert!(!should_auto_run_tool(
            Some(&override_config),
            "other",
            "preview_code",
            false,
            Some("external-command"),
        ));
        assert!(!should_auto_run_tool(
            Some(&override_config),
            "other",
            "preview_file",
            false,
            Some("external-command"),
        ));
    }
}

/// 提示词模式工具调用块（`<mcp_tool_call>` 内部）的解析结果。
#[derive(Debug, PartialEq)]
struct PromptToolBlock {
    server_name: String,
    tool_name: String,
    /// 解析出的参数；Err 为格式错误原因。
    parameters: Result<String, String>,
    /// 原始参数文本（格式错误时用于记录与回显）。
    raw_parameters: String,
}

const MAX_RAW_PARAMETERS_CHARS: usize = 4000;

static PROMPT_TOOL_CALL: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"<mcp_tool_call>([\s\S]*?)</mcp_tool_call>").unwrap()
});

fn parameter_error(block: &PromptToolBlock) -> Option<String> {
    let parameters = match &block.parameters {
        Err(reason) => return Some(reason.clone()),
        Ok(parameters) => parameters,
    };
    match serde_json::from_str::<serde_json::Value>(parameters) {
        Ok(value) if value.is_object() => None,
        Ok(_) => Some("工具参数需要 JSON 对象".into()),
        Err(error) => Some(format!("工具参数 JSON 无效：{error}")),
    }
}

fn prompt_failure_metadata(content: &str, blocks: &[PromptToolBlock]) -> Option<serde_json::Map<String, serde_json::Value>> {
    let errors: Vec<_> = blocks.iter().enumerate().filter_map(|(index, block)| {
        parameter_error(block).map(|reason| json!({"call_index": index + 1, "reason": reason}))
    }).collect();
    if errors.is_empty() { return None; }
    let mut metadata = serde_json::Map::new();
    metadata.insert("prompt_tool_error_response".into(), json!(content));
    metadata.insert("prompt_tool_errors".into(), errors.into());
    Some(metadata)
}

fn prompt_blocks(content: &str) -> Vec<PromptToolBlock> {
    PROMPT_TOOL_CALL.captures_iter(content).map(|cap| parse_prompt_tool_block(&cap[1])).collect()
}

pub(crate) fn has_valid_prompt_call(content: &str) -> bool {
    PROMPT_TOOL_CALL.captures_iter(content)
        .any(|cap| parameter_error(&parse_prompt_tool_block(&cap[1])).is_none())
}

pub(crate) fn prompt_failure_details(content: &str) -> Option<serde_json::Map<String, serde_json::Value>> {
    prompt_failure_metadata(content, &prompt_blocks(content))
}

fn parse_prompt_tool_block(inner: &str) -> PromptToolBlock {
    let tag = |name: &str| -> Option<String> {
        let open = format!("<{name}>");
        let close = format!("</{name}>");
        let start = inner.find(&open)? + open.len();
        let end = inner[start..].find(&close)? + start;
        Some(inner[start..end].trim().to_string())
    };
    let server_name = tag("server_name");
    let tool_name = tag("tool_name");
    let raw_parameters = match inner.find("<parameters>") {
        Some(start) => inner[start + "<parameters>".len()..].trim(),
        None => inner.trim(),
    };
    let raw_parameters: String = raw_parameters.chars().take(MAX_RAW_PARAMETERS_CHARS).collect();

    let missing = |value: &Option<String>| value.as_deref().map_or(true, str::is_empty);
    let parameters = if missing(&server_name) {
        Err("缺少 <server_name>…</server_name>".to_string())
    } else if missing(&tool_name) {
        Err("缺少 <tool_name>…</tool_name>".to_string())
    } else {
        extract_prompt_tool_parameters(inner)
    };
    PromptToolBlock {
        server_name: server_name.unwrap_or_default(),
        tool_name: tool_name.unwrap_or_default(),
        parameters,
        raw_parameters,
    }
}

/// 取 `<parameters>` 的内容。标准写法直接取到 `</parameters>`；
/// 结束标签写错时（如 `</atem:parameter>`），若紧跟着一个完整的 JSON 对象就采用它。
fn extract_prompt_tool_parameters(inner: &str) -> Result<String, String> {
    const OPEN: &str = "<parameters>";
    let Some(start) = inner.find(OPEN) else {
        return Err("缺少 <parameters> 标签".to_string());
    };
    let after = &inner[start + OPEN.len()..];
    if let Some(end) = after.find("</parameters>") {
        return Ok(after[..end].trim().to_string());
    }
    let candidate = after.trim_start();
    if let Some(end) = find_json_object_end(candidate) {
        let json = &candidate[..end];
        if serde_json::from_str::<serde_json::Value>(json).is_ok_and(|value| value.is_object()) {
            return Ok(json.to_string());
        }
    }
    Err("<parameters> 缺少 </parameters> 结束标签，且其中不是完整的 JSON 对象".to_string())
}

/// 以 `{` 开头时返回与之配对的 `}` 之后的字节位置（考虑字符串与转义）。
fn find_json_object_end(text: &str) -> Option<usize> {
    if !text.starts_with('{') {
        return None;
    }
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (index, ch) in text.char_indices() {
        if in_string {
            match ch {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
            }
            _ => {}
        }
    }
    None
}

#[instrument(level = "debug", skip(app_handle, window, content), fields(conversation_id, message_id, content_len = content.len()))]
pub async fn detect_and_process_mcp_calls(
    app_handle: &tauri::AppHandle,
    window: &tauri::Window,
    conversation_id: i64,
    message_id: i64,
    content: &str,
    mcp_override_config: Option<&McpOverrideConfig>,
) -> Result<Option<String>, anyhow::Error> {
    // Check conversation-level recursion depth to prevent infinite loops
    let depth_state = CONVERSATION_MCP_DEPTH.get_or_init(|| Arc::new(Mutex::new(HashMap::new())));
    let mut depth_map = depth_state.lock().await;
    let current_depth = *depth_map.get(&conversation_id).unwrap_or(&0);

    if current_depth >= MAX_MCP_RECURSION_DEPTH {
        warn!(depth = current_depth, "MCP recursion depth limit reached, skipping detection");
        return Ok(None);
    }

    // Increment conversation-level recursion depth
    depth_map.insert(conversation_id, current_depth + 1);
    drop(depth_map); // 释放锁

    let result = async {
        let mcp_regex = &*PROMPT_TOOL_CALL;
        let blocks = prompt_blocks(content);
        if let Some(metadata) = prompt_failure_metadata(content, &blocks) {
            crate::db::conversation_db::ConversationDatabase::new(app_handle)?
                .message_repo()?.merge_metadata(message_id, &serde_json::Value::Object(metadata).to_string())?;
        }
        let mut updated_content: Option<String> = None;
        let mut temp_content = content.to_string();
        let mut auto_run_ids = Vec::new();
        let mut malformed_calls: Vec<(i64, String)> = Vec::new();

        // 处理所有匹配的 MCP 调用，支持多工具并发执行
        for block in blocks {
            let server_name = block.server_name;
            let tool_name = block.tool_name;
            let (parameters, malformed_reason) = match block.parameters {
                Ok(parameters) => (parameters, None),
                Err(reason) => (block.raw_parameters, Some(reason)),
            };
            let projected =
                crate::mcp::execution_api::project_call_mcp_tool(&tool_name, &parameters);
            let (record_server, record_tool, record_params) = projected.clone().unwrap_or_else(|| {
                (server_name.clone(), tool_name.clone(), parameters.clone())
            });

            debug!(server = %server_name, tool = %tool_name, "Detected MCP call in message");

            // 避免重复：若已存在相同 message_id/server/tool/parameters 的 pending/failed/success 记录，则复用
            let existing_call_opt = {
                let db = crate::db::mcp_db::MCPDatabase::new(app_handle).ok();
                db.and_then(|db| db.get_mcp_tool_calls_by_conversation(conversation_id).ok())
                    .and_then(|calls| {
                        calls.into_iter().find(|c| {
                            c.message_id == Some(message_id)
                                && c.server_name == record_server
                                && c.tool_name == record_tool
                                && c.parameters.trim() == record_params.trim()
                        })
                    })
            };

            let create_result = if let Some(existing) = existing_call_opt {
                Ok(existing)
            } else {
                crate::mcp::execution_api::create_mcp_tool_call_with_llm_id(
                    app_handle.clone(),
                    conversation_id,
                    Some(message_id),
                    record_server.clone(),
                    record_tool.clone(),
                    record_params.clone(),
                    None,
                    None,
                )
                .await
            };

            match create_result {
                Ok(tool_call) => {
                    debug!(call_id = tool_call.id, "Created MCP tool call");

                    // 将 MCP 标签替换为包含 call_id 的 UI 注释，确保前端能正确匹配工具调用的状态
                    let mut hint_payload = json!({
                        "server_name": server_name,
                        "tool_name": tool_name,
                        "parameters": parameters,
                        "call_id": tool_call.id,
                        "llm_call_id": tool_call.llm_call_id,
                    });
                    if let Some((display_server, display_tool, display_parameters)) = &projected {
                        hint_payload["display_server_name"] = json!(display_server);
                        hint_payload["display_tool_name"] = json!(display_tool);
                        hint_payload["display_parameters"] = json!(display_parameters);
                    }
                    let ui_hint = format!("<!-- MCP_TOOL_CALL:{} -->", hint_payload);
                    // 替换当前内容中的第一个匹配（使用 temp_content 累积更新）
                    temp_content = mcp_regex.replacen(&temp_content, 1, &ui_hint).to_string();
                    updated_content = Some(temp_content.clone());

                    // 格式错误的调用不审核、不执行，稍后以失败结束并把错误交回模型。
                    if let Some(reason) = malformed_reason {
                        warn!(call_id = tool_call.id, server = %server_name, tool = %tool_name, reason = %reason, "malformed prompt tool call");
                        malformed_calls.push((tool_call.id, reason));
                        continue;
                    }

                    // 尝试根据助手配置自动执行（is_auto_run）
                    if let Ok(conversation_db) = crate::db::conversation_db::ConversationDatabase::new(app_handle) {
                        if let Ok(repository) = conversation_db.conversation_repo() {
                            if let Ok(Some(conversation)) = repository.read(conversation_id) {
                                if let Some(assistant_id) = conversation.assistant_id {
                                    match crate::mcp::collect_mcp_info_for_conversation(
                                        app_handle,
                                        assistant_id,
                                        None,
                                        None,
                                        Some(conversation_id),
                                    )
                                    .await
                                    {
                                        Ok(mcp_info) => {
                                            let servers_with_tools = mcp_info.enabled_servers;
                                            let mut legacy_auto_run = false;
                                            for s in servers_with_tools.iter() {
                                                // 支持精确匹配和清理后名称匹配
                                                let name_matches = s.name == record_server
                                                    || sanitize_tool_name(&s.name) == record_server;
                                                if name_matches && s.is_enabled {
                                                    if let Some(tool) = s.tools.iter().find(|t| t.name == record_tool && t.is_enabled) {
                                                        let auto_run = should_auto_run_tool(
                                                            mcp_override_config,
                                                            &record_server,
                                                            &record_tool,
                                                            tool.is_auto_run,
                                                            s.command.as_deref(),
                                                        );
                                                        if auto_run {
                                                            legacy_auto_run = true;
                                                        }
                                                    }
                                                }
                                            }

                                            if crate::mcp::tool_review::should_auto_execute_after_review(
                                                app_handle,
                                                assistant_id,
                                                conversation_id,
                                                tool_call.id,
                                                &record_server,
                                                &record_tool,
                                                &record_params,
                                                legacy_auto_run,
                                            )
                                            .await
                                            {
                                                auto_run_ids.push(tool_call.id);
                                            } else if !legacy_auto_run {
                                                debug!(server = %server_name, tool = %tool_name, "MCP tool auto-run disabled");
                                            }
                                        }
                                        Err(e) => {
                                            warn!(error = %e, "Failed to load MCP configs for auto-run");
                                            if crate::mcp::tool_review::should_auto_execute_after_review(
                                                app_handle,
                                                assistant_id,
                                                conversation_id,
                                                tool_call.id,
                                                &record_server,
                                                &record_tool,
                                                &record_params,
                                                false,
                                            )
                                            .await
                                            {
                                                auto_run_ids.push(tool_call.id);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    error!(error = %e, "Failed to create MCP tool call");
                    // 记录建不起来时也替换掉原始标签，避免界面把它当成可执行的待办调用。
                    let setup_error = match &malformed_reason {
                        Some(reason) => format!("{}：{}；{}", crate::db::mcp_db::MALFORMED_TOOL_CALL_REASON_PREFIX, reason, e),
                        None => e,
                    };
                    let ui_hint = format!(
                        "<!-- MCP_TOOL_CALL:{} -->",
                        json!({
                            "server_name": server_name,
                            "tool_name": tool_name,
                            "parameters": parameters,
                            "setup_error": setup_error,
                        })
                    );
                    temp_content = mcp_regex.replacen(&temp_content, 1, ui_hint.as_str()).to_string();
                    updated_content = Some(temp_content.clone());
                }
            }
        }

        for (call_id, reason) in malformed_calls {
            if let Err(error) = crate::mcp::execution_api::fail_malformed_tool_call_and_continue(
                app_handle, window, call_id, &reason,
            )
            .await
            {
                error!(call_id, conversation_id, error = %error, "Failed to return malformed tool call error to model");
            }
        }

        // Register the whole round before a fast auto-run tool can finish and continue.
        // 工具执行完会续写，再次进入 ask_ai；debug 构建下这条链路的 future 很深，
        // 阻塞线程池默认 2MB 栈会溢出（无人值守的管家成员自动执行 ask_user_question 时触发过），
        // 因此和其他工具执行路径一样放在大栈线程上。
        for tool_call_id in auto_run_ids {
            let app = app_handle.clone();
            let window = window.clone();
            let spawned = crate::utils::async_thread::spawn_async_thread("aipp-detected-tool-exec", move || async move {
                if let Err(error) = crate::mcp::execution_api::execute_mcp_tool_call(
                    app.clone(), window, tool_call_id, true, Some(true),
                ).await {
                    error!(call_id = tool_call_id, error = %error, "Auto-execute MCP tool failed");
                }
            });
            if let Err(error) = spawned {
                error!(call_id = tool_call_id, conversation_id, error = %error, "Failed to spawn auto-execute MCP tool thread");
            }
        }

        // 如果没有检测到任何工具调用，输出日志
        if updated_content.is_none() {
            debug!("No MCP tool calls detected in message content");
        }

        Ok(updated_content)
    }
    .await;

    // Decrement conversation-level recursion depth
    let depth_state = CONVERSATION_MCP_DEPTH.get_or_init(|| Arc::new(Mutex::new(HashMap::new())));
    let mut depth_map = depth_state.lock().await;
    if let Some(depth) = depth_map.get_mut(&conversation_id) {
        if *depth > 0 {
            *depth -= 1;
        }
        if *depth == 0 {
            depth_map.remove(&conversation_id);
        }
    }

    result
}

#[cfg(test)]
mod prompt_tool_block_tests {
    use super::*;

    fn inner(parameters_part: &str) -> String {
        format!(
            "\n  <server_name>操作工具</server_name>\n  <tool_name>execute_bash</tool_name>\n  {parameters_part}\n"
        )
    }

    #[test]
    fn standard_block_keeps_parameters_verbatim() {
        let block = parse_prompt_tool_block(&inner(r#"<parameters>{"command": "ls"}</parameters>"#));
        assert_eq!(block.server_name, "操作工具");
        assert_eq!(block.tool_name, "execute_bash");
        assert_eq!(block.parameters, Ok(r#"{"command": "ls"}"#.to_string()));
    }

    #[test]
    fn failure_metadata_keeps_full_response_and_indexes_bad_calls() {
        let good = inner("<parameters>{}</parameters>");
        let long = "原".repeat(MAX_RAW_PARAMETERS_CHARS + 1);
        let bad = inner(&format!("<parameters>{{\"value\":\"{long}\",}}</parameters>"));
        let original = format!("准备查询\r\n<mcp_tool_call>{good}</mcp_tool_call>\r\n<mcp_tool_call>{bad}</mcp_tool_call>  ");
        let patch = serde_json::Value::Object(prompt_failure_details(&original).unwrap()).to_string();
        let (db, conn) = crate::db::conversation_db::ConversationDatabase::shared_in_memory();
        db.create_tables().unwrap();
        conn.execute("INSERT INTO conversation(name) VALUES ('test')", []).unwrap();
        conn.execute("INSERT INTO message(conversation_id, message_type, content, token_count, metadata_json)
                      VALUES (?1, 'response', '显示错误', 0, '{\"existing\":true}')", [conn.last_insert_rowid()]).unwrap();
        let id = conn.last_insert_rowid();
        let repo = db.message_repo().unwrap();
        repo.merge_metadata(id, &patch).unwrap();
        let saved = repo.read(id).unwrap().unwrap();
        let metadata: serde_json::Value = serde_json::from_str(&saved.metadata_json.unwrap()).unwrap();
        assert_eq!(metadata["prompt_tool_error_response"], original);
        assert_eq!(metadata["prompt_tool_errors"][0]["call_index"], 2);
        assert!(metadata["prompt_tool_errors"][0]["reason"].as_str().unwrap().contains("JSON"));
        assert_eq!(metadata["existing"], true);
    }

    #[test]
    fn wrong_closing_tag_recovers_complete_json_object() {
        // 实际遇到的输出：</parameters> 被写成 </atem:parameter>
        let block = parse_prompt_tool_block(&inner(
            r#"<parameters>{"command": "mkdir -p \"/tmp/a b\" && echo '}'", "description": "创建目录"}</atem:parameter>"#,
        ));
        assert_eq!(
            block.parameters,
            Ok(r#"{"command": "mkdir -p \"/tmp/a b\" && echo '}'", "description": "创建目录"}"#.to_string())
        );
    }

    #[test]
    fn unclosed_or_broken_json_is_malformed() {
        let block = parse_prompt_tool_block(&inner(r#"<parameters>{"command": "ls"</atem:parameter>"#));
        assert!(block.parameters.is_err());
        assert!(block.raw_parameters.starts_with(r#"{"command": "ls""#));

        let block = parse_prompt_tool_block(&inner(r#"<parameters>["ls"]"#));
        assert!(block.parameters.is_err());
    }

    #[test]
    fn missing_tags_are_malformed() {
        assert!(parse_prompt_tool_block(&inner(r#"{"command": "ls"}"#)).parameters.is_err());
        let block = parse_prompt_tool_block(r#"<tool_name>execute_bash</tool_name><parameters>{}</parameters>"#);
        assert_eq!(block.parameters, Err("缺少 <server_name>…</server_name>".to_string()));
        let block = parse_prompt_tool_block(r#"<server_name>操作工具</server_name><parameters>{}</parameters>"#);
        assert_eq!(block.parameters, Err("缺少 <tool_name>…</tool_name>".to_string()));
    }

    #[test]
    fn find_json_object_end_handles_strings_and_nesting() {
        assert_eq!(find_json_object_end(r#"{"a":{"b":"}"}} tail"#), Some(15));
        assert_eq!(find_json_object_end(r#"{"a":"\"}"} x"#), Some(11));
        assert_eq!(find_json_object_end(r#"{"a":1"#), None);
        assert_eq!(find_json_object_end("x{}"), None);
    }
}
