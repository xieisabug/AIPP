use crate::api::ai::types::McpOverrideConfig;
use crate::api::ai_api::sanitize_tool_name;
use crate::db::conversation_db::Repository;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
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
        let mcp_regex = regex::Regex::new(r"<mcp_tool_call>\s*<server_name>([^<]*)</server_name>\s*<tool_name>([^<]*)</tool_name>\s*<parameters>([\s\S]*?)</parameters>\s*</mcp_tool_call>").unwrap();
        let mut updated_content: Option<String> = None;
        let mut temp_content = content.to_string();
        let mut auto_run_ids = Vec::new();

        // 处理所有匹配的 MCP 调用，支持多工具并发执行
        for cap in mcp_regex.captures_iter(content) {
            let server_name = cap[1].trim().to_string();
            let tool_name = cap[2].trim().to_string();
            let parameters = cap[3].trim().to_string();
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
                }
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
