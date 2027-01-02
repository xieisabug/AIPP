//! Conversation-scoped tools. Never persist these overrides in assistant MCP settings.
use crate::api::assistant_api::{MCPServerWithTools, MCPToolInfo};
use crate::db::conversation_db::{ConversationDatabase, Repository};
use crate::db::mcp_db::MCPDatabase;
use crate::errors::AppError;
use super::builtin_mcp::templates::{get_builtin_tools_for_command, is_butler_conversation_kind, register_builtin_tools};
use super::prompt::{collect_mcp_info_for_assistant, MCPInfoForAssistant};

pub fn conversation_kind(app: &tauri::AppHandle, id: Option<i64>) -> Result<String, AppError> {
    let Some(id) = id else { return Ok(String::new()) };
    Ok(ConversationDatabase::new(app)?.conversation_repo()?.read(id)?
        .map(|c| c.conversation_kind).unwrap_or_default())
}

pub fn is_direct_tool(kind: &str, command: Option<&str>, tool: &str) -> bool {
    if kind == crate::scheduler::escalation::APPROVAL_KIND {
        return command == Some("aipp:agent") && tool == "schedule_task";
    }
    cfg!(desktop) && is_butler_conversation_kind(kind) && match command {
        Some("aipp:superadmin") => is_superadmin_tool(tool),
        // 管家模式下所有助手（含群成员）与总管家一致：长期记忆、成员协作与定时任务都直接提供。
        // 群里读写本群与全局记忆，成员只读自己的个人记忆，看不到其他成员的个人记忆。
        Some("aipp:agent") if !super::builtin_mcp::templates::is_agent_tool_visible_in_butler(kind, tool) => false,
        Some("aipp:agent") => (kind == "butler_group_member" && crate::api::group_apps::tool_name(tool))
            || crate::api::butler_memory::is_tool(tool)
            || crate::api::butler_peer::is_peer_tool(tool)
            || (kind == "butler_main" && super::builtin_mcp::templates::is_butler_main_only_agent_tool(tool))
            || matches!(tool,"schedule_task"|"run_authorized_operation"),
        // 受托助手在自己的会话里向用户提问，问题绑定当前回合（即当前这项委托或任务）。
        Some("aipp:ui_interaction") => matches!(tool, "ask_user_question" | "present_choices"),
        _ => false,
    }
}

pub(super) fn is_superadmin_tool(tool: &str) -> bool {
    matches!(tool, "superadmin_catalog" | "superadmin_inspect" | "superadmin_execute" | "superadmin_batch" | "superadmin_undo" | "superadmin_audit_query")
}

pub fn merge_tools(servers: &mut Vec<MCPServerWithTools>, required: Vec<MCPServerWithTools>, kind: &str) {
    if !is_butler_conversation_kind(kind) {
        servers.retain(|s| s.command.as_deref() != Some("aipp:superadmin"));
    }
    for server in servers.iter_mut() {
        if server.command.as_deref() == Some("aipp:agent") && !is_butler_conversation_kind(kind) {
            server.tools.retain(|t| !super::builtin_mcp::templates::is_butler_only_agent_tool(&t.name));
        }
        if server.command.as_deref() == Some("aipp:agent") && is_butler_conversation_kind(kind) {
            server.tools.retain(|t| super::builtin_mcp::templates::is_agent_tool_visible_in_butler(kind, &t.name));
        }
    }
    if !cfg!(desktop) || !is_butler_conversation_kind(kind) { return; }
    for mut source in required {
        source.tools.retain(|t| is_direct_tool(kind, source.command.as_deref(), &t.name));
        if source.tools.is_empty() { continue; }
        source.is_enabled = true;
        for tool in &mut source.tools { tool.is_enabled = true; }
        source.tools.sort_by(|a,b| a.name.cmp(&b.name));
        if let Some(target) = servers.iter_mut().find(|s| s.id == source.id) {
            target.is_enabled = true;
            for tool in source.tools {
                target.tools.retain(|t| t.name != tool.name);
                target.tools.push(tool);
            }
            target.tools.sort_by(|a,b| a.name.cmp(&b.name));
        } else {
            servers.push(source);
        }
    }
    servers.sort_by_key(|s| s.id);
}

/// 全局启用的 MCP 服务与工具（总管家的基线能力）。内置的管家/超管工具集由直接注入负责，不在这里。
fn globally_enabled_servers(db: &MCPDatabase) -> Result<Vec<MCPServerWithTools>, AppError> {
    let server_summary_map: std::collections::HashMap<i64, String> = db
        .list_server_capability_catalog()
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| entry.summary_generated_at.is_some() && !entry.summary.trim().is_empty())
        .map(|entry| (entry.server_id, entry.summary))
        .collect();
    let mut result = Vec::new();
    for server in db.get_mcp_servers()? {
        if !server.is_enabled || matches!(server.command.as_deref(), Some("aipp:superadmin")) {
            continue;
        }
        let tools: Vec<MCPToolInfo> = db
            .get_mcp_server_tools(server.id)?
            .into_iter()
            .filter(|tool| tool.is_enabled)
            .map(|tool| MCPToolInfo {
                id: tool.id,
                name: tool.tool_name,
                description: tool.tool_description.unwrap_or_default(),
                parameters: tool.parameters.unwrap_or_else(|| "{}".to_string()),
                is_enabled: true,
                is_auto_run: tool.is_auto_run,
            })
            .collect();
        if tools.is_empty() {
            continue;
        }
        let summary = server_summary_map
            .get(&server.id)
            .cloned()
            .unwrap_or_else(|| super::schema_view::extract_first_paragraph(&server.description));
        result.push(MCPServerWithTools {
            id: server.id,
            name: server.name,
            summary,
            command: server.command,
            is_enabled: true,
            tools,
        });
    }
    Ok(result)
}

/// 把全局启用的服务与工具补进助手自己的配置（不覆盖已有条目，不写回助手设置）。
fn add_baseline(servers: &mut Vec<MCPServerWithTools>, baseline: Vec<MCPServerWithTools>) {
    for source in baseline {
        match servers.iter_mut().find(|s| s.id == source.id) {
            Some(target) => {
                target.is_enabled = true;
                for tool in source.tools {
                    match target.tools.iter_mut().find(|t| t.name == tool.name) {
                        Some(existing) => existing.is_enabled = true,
                        None => target.tools.push(tool),
                    }
                }
            }
            None => servers.push(source),
        }
    }
}

pub(crate) fn approval_tools(app: &tauri::AppHandle) -> Result<Vec<MCPServerWithTools>, AppError> {
    approval_tools_from_db(&MCPDatabase::new(app)?)
}

fn approval_tools_from_db(db: &MCPDatabase) -> Result<Vec<MCPServerWithTools>, AppError> {
    let mut servers = direct_servers(db, crate::scheduler::escalation::APPROVAL_KIND)?;
    // 保留注册工具的真实编号，模型只看到本轮可用的参数。执行时另行核对会话与请求编号。
    for tool in servers.iter_mut().flat_map(|server| &mut server.tools) {
        tool.description = "提交本次定时任务裁决，request_id 必须来自当前 scheduled_task_approval。".into();
        tool.parameters = serde_json::json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["decide"]},
                "request_id": {"type": "string"},
                "decision": {"type": "string", "enum": ["allow", "deny"]},
                "reason": {"type": "string"}
            },
            "required": ["action", "request_id", "decision", "reason"]
        }).to_string();
    }
    Ok(servers)
}

fn direct_servers(db: &MCPDatabase, kind: &str) -> Result<Vec<MCPServerWithTools>, AppError> {
    let mut required = Vec::new();
    let mut repaired = false;
    let stored = db.get_mcp_servers()?;
    for command in ["aipp:agent", "aipp:superadmin", "aipp:ui_interaction"] {
        if kind == crate::scheduler::escalation::APPROVAL_KIND && command != "aipp:agent" {
            continue;
        }
        let server = stored.iter().filter(|s| s.is_builtin && s.command.as_deref() == Some(command))
            .min_by_key(|s| (s.is_deletable, s.id))
            .ok_or_else(|| AppError::UnknownError(format!("管家工具注入失败：内置工具集 {command} 未初始化")))?;
        let definitions = get_builtin_tools_for_command(command);
        let mut tools = db.get_mcp_server_tools(server.id)?;
        let direct_definitions: Vec<_> = definitions.iter()
            .filter(|d| is_direct_tool(kind, Some(command), &d.name))
            .collect();
        if direct_definitions.iter().any(|d| !tools.iter().any(|t| t.tool_name == d.name)) {
            register_builtin_tools(db, server.id, &definitions)
                .map_err(|e| AppError::DatabaseError(format!("管家补全工具失败：{command} (server_id={})：{e:#}", server.id)))?;
            tools = db.get_mcp_server_tools(server.id)?;
            repaired = true;
        }
        let mut direct = Vec::new();
        for definition in direct_definitions {
            let stored = tools.iter().find(|t| t.tool_name == definition.name)
                .ok_or_else(|| AppError::UnknownError(format!("管家工具注入失败：{command}::{} 未初始化", definition.name)))?;
            direct.push(MCPToolInfo { id: stored.id, name: definition.name.clone(),
                description: definition.description.clone(), parameters: definition.input_schema.to_string(),
                is_enabled: true, is_auto_run: stored.is_auto_run });
        }
        required.push(MCPServerWithTools { id: server.id, name: server.name.clone(), summary: String::new(),
            command: server.command.clone(), is_enabled: true, tools: direct });
    }
    if repaired {
        db.rebuild_dynamic_mcp_catalog_force()
            .map_err(|e| AppError::DatabaseError(format!("管家补全工具后更新 MCP 目录失败：{e}")))?;
    }
    Ok(required)
}

pub fn inject(app: &tauri::AppHandle, servers: &mut Vec<MCPServerWithTools>, kind: &str) -> Result<(), AppError> {
    let mut required = Vec::new();
    if cfg!(desktop) && is_butler_conversation_kind(kind) {
        let db = MCPDatabase::new(app)?;
        required = direct_servers(&db, kind)?;
        add_baseline(servers, globally_enabled_servers(&db)?);
    }
    merge_tools(servers, required, kind);
    crate::vault::tool::inject(app, servers);
    super::builtin_mcp::office::inject(app, servers);
    Ok(())
}

/// 定时任务运行的工具：管家模式创建的任务使用管家基线（全局 MCP、SuperAdmin、定时任务）；
/// 其余按助手自己的配置。普通模型和 Agent 助手（经 MCP 桥接）用同一份。运行无人在场，去掉向用户提问和
/// 个人保险箱（填值、批准都要用户在场）；运行中不做成员协作、不写长期记忆、不派独立任务。
pub fn prepare_scheduled_run_tools(
    app: &tauri::AppHandle,
    servers: &mut Vec<MCPServerWithTools>,
    butler_mode: bool,
    has_fixed_operations: bool,
) -> Result<(), AppError> {
    let db = MCPDatabase::new(app)?;
    if butler_mode {
        add_baseline(servers, globally_enabled_servers(&db)?);
    }
    let stored = db.get_mcp_servers()?;
    let mut wanted: Vec<(&str, Vec<&str>)> = vec![("aipp:agent", vec!["schedule_task", "run_authorized_operation"])];
    if butler_mode && cfg!(desktop) {
        wanted.push(("aipp:superadmin", vec!["superadmin_catalog", "superadmin_inspect", "superadmin_execute", "superadmin_batch", "superadmin_undo", "superadmin_audit_query"]));
    }
    for (command, names) in wanted {
        let Some(server) = stored.iter().find(|s| s.is_builtin && s.command.as_deref() == Some(command)) else { continue };
        let tools = db.get_mcp_server_tools(server.id)?;
        let definitions = get_builtin_tools_for_command(command);
        let direct: Vec<MCPToolInfo> = definitions
            .iter()
            .filter(|d| names.contains(&d.name.as_str()))
            .filter_map(|d| {
                let stored = tools.iter().find(|t| t.tool_name == d.name)?;
                Some(MCPToolInfo {
                    id: stored.id,
                    name: d.name.clone(),
                    description: d.description.clone(),
                    parameters: d.input_schema.to_string(),
                    is_enabled: true,
                    is_auto_run: stored.is_auto_run,
                })
            })
            .collect();
        add_baseline(servers, vec![MCPServerWithTools {
            id: server.id,
            name: server.name.clone(),
            summary: String::new(),
            command: server.command.clone(),
            is_enabled: true,
            tools: direct,
        }]);
    }
    filter_scheduled_tools(servers, butler_mode, has_fixed_operations);
    super::builtin_mcp::office::inject(app, servers);
    servers.retain(|s| !s.tools.is_empty());
    servers.sort_by_key(|s| s.id);
    Ok(())
}

fn filter_scheduled_tools(servers: &mut Vec<MCPServerWithTools>, butler_mode: bool, has_fixed_operations: bool) {
    for server in servers.iter_mut() {
        match server.command.as_deref() {
            Some("aipp:ui_interaction") => server.tools.retain(|t| !matches!(t.name.as_str(), "ask_user_question" | "present_choices")),
            Some("aipp:agent") => server.tools.retain(|t| {
                (has_fixed_operations || t.name != "run_authorized_operation")
                    && !super::builtin_mcp::templates::is_butler_main_only_agent_tool(&t.name)
                    && !super::builtin_mcp::templates::is_proactive_only_agent_tool(&t.name)
                    && !crate::api::butler_peer::is_peer_tool(&t.name)
                    && !crate::api::butler_memory::is_tool(&t.name)
            }),
            Some("aipp:superadmin") if !butler_mode => server.tools.clear(),
            _ => {}
        }
    }
    servers.retain(|s| s.command.as_deref() != Some(crate::vault::tool::COMMAND));
}

/// 定时任务里自动审核会静默拦下操作的智能体（见 `agent_driver::unattended`）额外拿到 AIPP 命令与文件工具，
/// 被拦下的操作改用它们重试，经定时任务准入审核。
pub fn add_operation_fallback_tools(app: &tauri::AppHandle, servers: &mut Vec<MCPServerWithTools>) -> Result<(), AppError> {
    let names = crate::api::ai::agent_driver::unattended::OPERATION_FALLBACK_TOOLS;
    let db = MCPDatabase::new(app)?;
    let stored = db.get_mcp_servers()?;
    let Some(server) = stored.iter().find(|s| s.is_builtin && s.command.as_deref() == Some("aipp:operation")) else {
        return Err(AppError::UnknownError("内置工具集 aipp:operation 未初始化，无法提供定时任务接管工具".into()));
    };
    let tools = db.get_mcp_server_tools(server.id)?;
    let direct: Vec<MCPToolInfo> = get_builtin_tools_for_command("aipp:operation")
        .iter()
        .filter(|d| names.contains(&d.name.as_str()))
        .filter_map(|d| {
            let stored = tools.iter().find(|t| t.tool_name == d.name)?;
            Some(MCPToolInfo {
                id: stored.id,
                name: d.name.clone(),
                description: d.description.clone(),
                parameters: d.input_schema.to_string(),
                is_enabled: true,
                is_auto_run: stored.is_auto_run,
            })
        })
        .collect();
    add_baseline(servers, vec![MCPServerWithTools {
        id: server.id,
        name: server.name.clone(),
        summary: String::new(),
        command: server.command.clone(),
        is_enabled: true,
        tools: direct,
    }]);
    servers.sort_by_key(|s| s.id);
    Ok(())
}

/// 主动整理运行的工具：使用管家全局 MCP 基线 + 主动整理专用工具（`proactive_*`）+ 动态 MCP 加载工具
/// （`load_mcp_server` / `load_mcp_tool` / `call_mcp_tool`）+ `load_skill` + `schedule_task`（查看）。
/// 静默模式（`!allow_notifications`）不注入 `proactive_notify`；仅轻量侦察阶段注入 `proactive_escalate`；
/// 去掉需要人在线作答的交互工具、超管写操作和普通会话记忆/派工工具。
pub fn prepare_proactive_run_tools(
    app: &tauri::AppHandle,
    servers: &mut Vec<MCPServerWithTools>,
    allow_notifications: bool,
    allow_scheduled_tasks: bool,
    include_escalate: bool,
) -> Result<(), AppError> {
    let db = MCPDatabase::new(app)?;
    add_baseline(servers, globally_enabled_servers(&db)?);
    let stored = db.get_mcp_servers()?;
    if let Some(server) = stored.iter().find(|s| s.is_builtin && s.command.as_deref() == Some("aipp:agent")) {
        let mut tools = db.get_mcp_server_tools(server.id)?;
        let definitions = get_builtin_tools_for_command("aipp:agent");
        let mut wanted: Vec<&str> = vec![
            crate::proactive::tools::TOOL_LIST_CONVERSATIONS,
            crate::proactive::tools::TOOL_READ_THREAD,
            crate::proactive::tools::TOOL_LIST_ASSISTANTS,
            crate::proactive::tools::TOOL_SEARCH_HISTORY,
            crate::proactive::tools::TOOL_USAGE_STATS,
            crate::proactive::tools::TOOL_WATCH,
            crate::proactive::tools::TOOL_MEMORY,
            crate::proactive::tools::TOOL_TRACK,
            crate::proactive::tools::TOOL_PROPOSE,
            crate::proactive::tools::TOOL_NOTE,
            "load_mcp_server",
            "load_mcp_tool",
            "call_mcp_tool",
            "load_skill",
        ];
        if allow_scheduled_tasks {
            wanted.push(crate::proactive::tools::TOOL_SCHEDULED_TASKS);
            wanted.push("schedule_task");
        }
        if allow_notifications {
            wanted.push(crate::proactive::tools::TOOL_NOTIFY);
        }
        if include_escalate {
            wanted.push(crate::proactive::tools::TOOL_ESCALATE);
        }
        if wanted.iter().any(|name| !tools.iter().any(|t| t.tool_name == *name)) {
            register_builtin_tools(&db, server.id, &definitions)
                .map_err(|e| AppError::DatabaseError(format!("主动整理补全内置工具失败：{e:#}")))?;
            tools = db.get_mcp_server_tools(server.id)?;
            let _ = db.rebuild_dynamic_mcp_catalog_force();
        }
        let direct: Vec<MCPToolInfo> = definitions
            .iter()
            .filter(|d| wanted.contains(&d.name.as_str()))
            .filter_map(|d| {
                let stored = tools.iter().find(|t| t.tool_name == d.name)?;
                Some(MCPToolInfo {
                    id: stored.id,
                    name: d.name.clone(),
                    description: d.description.clone(),
                    parameters: d.input_schema.to_string(),
                    is_enabled: true,
                    is_auto_run: stored.is_auto_run,
                })
            })
            .collect();
        add_baseline(
            servers,
            vec![MCPServerWithTools {
                id: server.id,
                name: server.name.clone(),
                summary: String::new(),
                command: server.command.clone(),
                is_enabled: true,
                tools: direct,
            }],
        );
    }
    for server in servers.iter_mut() {
        match server.command.as_deref() {
            Some("aipp:ui_interaction") => {
                server.tools.retain(|t| !matches!(t.name.as_str(), "ask_user_question" | "present_choices"))
            }
            Some("aipp:agent") => server.tools.retain(|t| {
                if t.name == crate::proactive::tools::TOOL_NOTIFY {
                    return allow_notifications;
                }
                if t.name == crate::proactive::tools::TOOL_SCHEDULED_TASKS || t.name == "schedule_task" {
                    return allow_scheduled_tasks;
                }
                if t.name == crate::proactive::tools::TOOL_ESCALATE {
                    return include_escalate;
                }
                !super::builtin_mcp::templates::is_butler_main_only_agent_tool(&t.name)
                    && !crate::api::butler_peer::is_peer_tool(&t.name)
                    && !crate::api::butler_memory::is_tool(&t.name)
                    && t.name != "search_own_history"
            }),
            Some("aipp:superadmin") => server.tools.clear(),
            _ => {}
        }
    }
    crate::vault::tool::inject(app, servers);
    super::builtin_mcp::office::inject(app, servers);
    servers.retain(|s| !s.tools.is_empty());
    servers.sort_by_key(|s| s.id);
    Ok(())
}

pub async fn collect_mcp_info_for_conversation(
    app: &tauri::AppHandle, assistant_id: i64,
    overrides: Option<&crate::api::ai::types::McpOverrideConfig>,
    filters: Option<&Vec<String>>, conversation_id: Option<i64>,
) -> Result<MCPInfoForAssistant, AppError> {
    let mut info = collect_mcp_info_for_assistant(app, assistant_id, overrides, filters).await?;
    let kind = conversation_kind(app, conversation_id)?;
    inject(app, &mut info.enabled_servers, &kind)?;
    crate::api::group_apps::inject(app,&mut info.enabled_servers,&kind,conversation_id).map_err(AppError::UnknownError)?;
    Ok(info)
}

#[cfg(test)]
#[path = "butler_tools_tests.rs"]
mod tests;
