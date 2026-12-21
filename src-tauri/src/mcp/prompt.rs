use crate::api::assistant_api::{
    get_assistant_mcp_servers_with_tools, MCPServerWithTools,
    MCPToolInfo,
};
use crate::db::mcp_db::MCPDatabase;
use crate::errors::AppError;
use crate::mcp::builtin_mcp::get_builtin_tools_for_command;
use crate::mcp::builtin_mcp::templates::is_dynamic_loading_fixed_tool;
use std::collections::{HashMap, HashSet};
use tauri::Manager;
use tracing::{debug, instrument, trace, warn};

#[derive(Debug, Clone)]
pub struct MCPInfoForAssistant {
    pub enabled_servers: Vec<MCPServerWithTools>,
    pub use_native_toolcall: bool,
    pub dynamic_loading_enabled: bool,
}

fn parse_bool(value: &str, default_value: bool) -> bool {
    let value = value.trim().to_lowercase();
    if value.is_empty() {
        return default_value;
    }
    !(value == "false" || value == "0" || value == "off")
}

fn is_agent_server(command: Option<&str>) -> bool {
    command == Some("aipp:agent")
}

pub async fn is_dynamic_mcp_loading_enabled_for_assistant(
    app_handle: &tauri::AppHandle,
    assistant_id: i64,
) -> bool {
    let global_enabled =
        if let Some(feature_state) = app_handle.try_state::<crate::FeatureConfigState>() {
            let config_map = feature_state.config_feature_map.lock().await;
            config_map
                .get("experimental")
                .and_then(|cfg| cfg.get("dynamic_mcp_loading_enabled"))
                .map(|cfg| parse_bool(&cfg.value, false))
                .unwrap_or(false)
        } else {
            false
        };
    let result = crate::db::assistant_db::AssistantDatabase::new(app_handle)
        .map_err(|error| error.to_string())
        .and_then(|db| assistant_dynamic_mcp_enabled(&db, assistant_id, global_enabled));
    match result {
        Ok(enabled) => enabled,
        Err(error) => {
            warn!(assistant_id, %error, "Failed to read assistant MCP loading mode");
            false
        }
    }
}

pub(crate) fn assistant_dynamic_mcp_enabled(
    db: &crate::db::assistant_db::AssistantDatabase,
    assistant_id: i64,
    global_experiment: bool,
) -> Result<bool, String> {
    use crate::api::assistant_api::management::config_value;
    let assistant = db.get_assistant(assistant_id).map_err(|e| e.to_string())?;
    if assistant.assistant_type != Some(4) && !global_experiment
        && config_value(db, assistant_id, "mcp_loading_mode_explicit")?.as_deref() != Some("true")
    {
        return Ok(false);
    }
    let saved = config_value(db, assistant_id, "dynamic_mcp_loading_enabled")?;
    Ok(saved.as_deref().is_none_or(|value| parse_bool(value, true)))
}

pub(crate) fn collect_all_enabled_servers_for_dynamic_mode(
    app_handle: &tauri::AppHandle,
) -> Result<Vec<MCPServerWithTools>, AppError> {
    let db = MCPDatabase::new(app_handle)
        .map_err(|e| AppError::DatabaseError(format!("Failed to open MCP database: {}", e)))?;
    collect_all_enabled_servers_for_dynamic_mode_from_db(&db)
}

pub(crate) fn collect_all_enabled_servers_for_dynamic_mode_from_db(
    db: &MCPDatabase,
) -> Result<Vec<MCPServerWithTools>, AppError> {
    let all_servers = db
        .get_mcp_servers()
        .map_err(|e| AppError::DatabaseError(format!("Failed to load MCP servers: {}", e)))?;
    let server_catalog = db.list_server_capability_catalog().map_err(|e| {
        AppError::DatabaseError(format!("Failed to load MCP server catalog: {}", e))
    })?;
    let tool_catalog = db
        .list_tool_catalog(None)
        .map_err(|e| AppError::DatabaseError(format!("Failed to load MCP tool catalog: {}", e)))?;

    let mut result = Vec::new();
    let mut loader_server_ids = HashSet::new();
    for server in &all_servers {
        if !server.is_enabled {
            continue;
        }
        if !is_agent_server(server.command.as_deref()) {
            continue;
        }
        let tools = db
            .get_mcp_server_tools(server.id)
            .map_err(|e| {
                AppError::DatabaseError(format!("Failed to load MCP server tools: {}", e))
            })?
            .into_iter()
            .filter(|tool| tool.is_enabled)
            .map(|tool| MCPToolInfo {
                id: tool.id,
                name: tool.tool_name,
                description: tool.tool_description.unwrap_or_default(),
                is_enabled: tool.is_enabled,
                is_auto_run: tool.is_auto_run,
                parameters: tool.parameters.unwrap_or_else(|| "{}".to_string()),
            })
            .collect::<Vec<_>>();
        if tools.is_empty() {
            continue;
        }
        loader_server_ids.insert(server.id);
        result.push(MCPServerWithTools {
            id: server.id,
            name: server.name.clone(),
            summary: String::new(),
            command: server.command.clone(),
            is_enabled: true,
            tools,
        });
    }

    let server_summary_map: HashMap<i64, String> = server_catalog
        .into_iter()
        .filter(|server| server.summary_generated_at.is_some() && !server.summary.trim().is_empty())
        .map(|server| (server.server_id, server.summary))
        .collect();
    let enabled_server_ids: Vec<i64> = all_servers
        .iter()
        .filter(|server| {
            server.is_enabled
                && server.command.as_deref() != Some("aipp:dynamic_mcp")
                && !loader_server_ids.contains(&server.id)
        })
        .map(|server| server.id)
        .collect();
    if enabled_server_ids.is_empty() {
        return Ok(result);
    }

    let summary_map: HashMap<i64, String> = tool_catalog
        .into_iter()
        .filter(|tool| tool.server_enabled && tool.tool_enabled && tool.has_generated_summary())
        .map(|tool| (tool.tool_id, tool.summary))
        .collect();
    let servers_with_tools =
        db.get_mcp_servers_with_tools_by_ids(&enabled_server_ids).map_err(|e| {
            AppError::DatabaseError(format!("Failed to load dynamic MCP tools: {}", e))
        })?;
    for (server, tools) in servers_with_tools {
        if !server.is_enabled
            || server.command.as_deref() == Some("aipp:dynamic_mcp")
            || loader_server_ids.contains(&server.id)
        {
            continue;
        }
        let tools: Vec<MCPToolInfo> = tools
            .into_iter()
            .filter(|tool| tool.is_enabled)
            .map(|tool| {
                let raw_desc = tool.tool_description.unwrap_or_default();
                let description = summary_map
                    .get(&tool.id)
                    .cloned()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        let lead = crate::mcp::schema_view::extract_first_paragraph(&raw_desc);
                        if lead.is_empty() {
                            tool.tool_name.clone()
                        } else {
                            lead
                        }
                    });
                MCPToolInfo {
                    id: tool.id,
                    name: tool.tool_name,
                    description,
                    is_enabled: true,
                    is_auto_run: tool.is_auto_run,
                    parameters: tool.parameters.unwrap_or_else(|| "{}".to_string()),
                }
            })
            .collect();

        if tools.is_empty() {
            continue;
        }

        let summary = server_summary_map
            .get(&server.id)
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| crate::mcp::schema_view::extract_first_paragraph(&server.description));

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

#[instrument(level = "debug", skip(app_handle, mcp_override_config, enabled_servers_filter), fields(assistant_id, has_override = mcp_override_config.is_some(), filter_servers = enabled_servers_filter.map(|v| v.len()).unwrap_or(0)))]
pub async fn collect_mcp_info_for_assistant(
    app_handle: &tauri::AppHandle,
    assistant_id: i64,
    mcp_override_config: Option<&crate::api::ai::types::McpOverrideConfig>,
    enabled_servers_filter: Option<&Vec<String>>, // 可选过滤：服务器名称或ID（字符串）
) -> Result<MCPInfoForAssistant, AppError> {
    crate::api::mobile_capability::ensure_assistant_execution(
        app_handle, assistant_id, "collect_tools_preflight", "unavailable_at_tool_collection",
    ).await.map_err(AppError::UnknownError)?;
    let dynamic_loading_enabled =
        is_dynamic_mcp_loading_enabled_for_assistant(app_handle, assistant_id).await;
    let use_native_toolcall = match crate::api::assistant_api::get_assistant_field_value(
        app_handle.clone(),
        assistant_id,
        "use_native_toolcall",
    ) {
        Ok(value) => value == "true",
        Err(e) => {
            warn!(error = %e, assistant_id, "Failed to get native toolcall config, using default (false)");
            false
        }
    };

    // Apply override configuration for use_native_toolcall if provided
    let final_use_native_toolcall = mcp_override_config
        .and_then(|config| config.use_native_toolcall)
        .unwrap_or(use_native_toolcall);

    let mut all_servers = if dynamic_loading_enabled {
        collect_all_enabled_servers_for_dynamic_mode(app_handle)?
    } else {
        get_assistant_mcp_servers_with_tools(app_handle.clone(), assistant_id)
            .await
            .map_err(|e| AppError::DatabaseError(format!("Failed to get MCP servers: {}", e)))?
    };
    if dynamic_loading_enabled {
        let db = crate::db::assistant_db::AssistantDatabase::new(app_handle).map_err(|e|AppError::DatabaseError(e.to_string()))?;
        let access = super::assistant_access::Restrictions::load(&db,assistant_id).map_err(AppError::DatabaseError)?;
        all_servers.retain(|s|access.server(s.id));
        for server in &mut all_servers { server.tools.retain(|t|access.tool(server.id,t.id)); }
        all_servers.retain(|s| !s.tools.is_empty());
    }
    debug!(total_servers = all_servers.len(), "Loaded assistant MCP servers");

    // 根据传入的 enabled_servers_filter 选择服务器：
    // - 如果提供了 ID 列表，就按该列表精确选择对应服务器（忽略助手层面的启用状态）
    // - 如果未提供，则只保留助手配置里启用的服务器
    let mut enabled_servers: Vec<MCPServerWithTools> = if let Some(filters) = enabled_servers_filter {
        if !filters.is_empty() {
            use std::collections::HashSet;
            let filter_set: HashSet<&String> = filters.iter().collect();

            // 1. 先加入助手"已启用"的服务器（基础集合的一部分）
            let mut picked: Vec<MCPServerWithTools> = Vec::new();
            let mut existing_id_set: HashSet<i64> = HashSet::new();
            for server in &all_servers {
                if server.is_enabled {
                    picked.push(server.clone());
                    existing_id_set.insert(server.id);
                }
            }

            // 2. 过滤列表里出现的（ID 或 名称匹配） -> 并集：即便未启用也加入
            for server in &all_servers {
                let id_str = server.id.to_string();
                if (filter_set.contains(&id_str) || filter_set.contains(&server.name))
                    && !existing_id_set.contains(&server.id)
                {
                    picked.push(server.clone());
                    existing_id_set.insert(server.id);
                }
            }

            // 3. filters 里额外的 ID（不在 all_servers 中）再批量查
            let mut extra_ids: Vec<i64> = Vec::new();
            for raw in filters.iter() {
                if let Ok(id_val) = raw.parse::<i64>() {
                    if !existing_id_set.contains(&id_val) {
                        extra_ids.push(id_val);
                    }
                }
            }

            if !extra_ids.is_empty() && !dynamic_loading_enabled {
                trace!(?extra_ids, "Fetching extra servers by id (filter not in assistant set)");
                if let Ok(db) = crate::db::mcp_db::MCPDatabase::new(app_handle) {
                    if let Ok(pairs) = db.get_mcp_servers_with_tools_by_ids(&extra_ids) {
                        for (srv, tools_raw) in pairs {
                            if existing_id_set.contains(&srv.id) {
                                continue;
                            }
                            // 只保留启用工具
                            let tools_converted: Vec<crate::api::assistant_api::MCPToolInfo> =
                                tools_raw
                                    .into_iter()
                                    .filter(|t| t.is_enabled)
                                    .map(|t| crate::api::assistant_api::MCPToolInfo {
                                        id: t.id,
                                        name: t.tool_name,
                                        description: t.tool_description.unwrap_or_default(),
                                        is_enabled: t.is_enabled,
                                        is_auto_run: t.is_auto_run,
                                        parameters: t
                                            .parameters
                                            .unwrap_or_else(|| "{}".to_string()),
                                    })
                                    .collect();
                            picked.push(MCPServerWithTools {
                                id: srv.id,
                                name: srv.name,
                                summary: String::new(),
                                command: srv.command.clone(),
                                is_enabled: srv.is_enabled,
                                tools: tools_converted,
                            });
                            existing_id_set.insert(srv.id);
                        }
                    }
                }
            }

            picked
        } else {
            // 空过滤列表 => 助手启用服务器
            all_servers.into_iter().filter(|s| s.is_enabled).collect()
        }
    } else {
        // 无过滤 => 助手启用服务器
        all_servers.into_iter().filter(|s| s.is_enabled).collect()
    };

    if cfg!(mobile) {
        let db = MCPDatabase::new(app_handle).map_err(|e| AppError::DatabaseError(e.to_string()))?;
        for configured in &mut enabled_servers {
            let server = db.get_mcp_server(configured.id).map_err(|e| AppError::DatabaseError(e.to_string()))?;
            configured.tools.retain(|tool| !crate::api::mobile_capability::hidden_mobile_tool(
                &server.transport_type, server.command.as_deref(), &tool.name,
            ));
        }
    }
    if cfg!(mobile) && !dynamic_loading_enabled {
        let db = MCPDatabase::new(app_handle).map_err(|e| AppError::DatabaseError(e.to_string()))?;
        for configured in &enabled_servers {
            let server = db.get_mcp_server(configured.id).map_err(|e| AppError::DatabaseError(e.to_string()))?;
            let context = format!("assistant_id={assistant_id}; server_id={}", server.id);
            if let Some(issue) = crate::api::mobile_capability::tool_issue(&server.transport_type, server.command.as_deref(), None) {
                return Err(AppError::UnknownError(issue.error("selected_tools_preflight", &context)));
            }
            for tool in configured.tools.iter().filter(|tool| tool.is_enabled) {
                if let Some(issue) = crate::api::mobile_capability::tool_issue(&server.transport_type, server.command.as_deref(), Some(&tool.name)) {
                    return Err(AppError::UnknownError(issue.error("selected_tools_preflight", &format!("{context}; tool={}", tool.name))));
                }
            }
        }
    }
    debug!(
        enabled_server_count = enabled_servers.len(),
        native_toolcall = final_use_native_toolcall,
        dynamic_loading_enabled,
        "Collected MCP info for assistant"
    );
    Ok(MCPInfoForAssistant {
        enabled_servers,
        use_native_toolcall: final_use_native_toolcall,
        dynamic_loading_enabled,
    })
}

const NATIVE_DYNAMIC_RULES: &str = r#"
# MCP 动态加载规范（严格遵守）

## 使用原则
1. 只能调用系统已加载的工具，禁止虚构工具名或参数
2. 仅在有助于完成任务时调用；能靠自身知识完成时不调用
3. 如需多步骤，可按需分轮调用；互不依赖的查询或加载工具可在同一轮并行调用
4. **当前工具列表中的工具可以直接调用；下方“工具集目录摘要”中的工具按需加载（`load_mcp_tool` → `call_mcp_tool`）**
5. **在告知用户没有某个外部工具或能力前，只要下方目录中存在可能相关的工具集，必须先调用 `load_mcp_server` 或 `load_mcp_tool` 核实，切勿仅凭当前已加载工具列表直接断言没有该工具**
6. 当用户明确要求使用某个 Skill / Agent 工作流时，应先调用 `load_skill` 读取该 Skill 的详细说明，再按说明执行

## 动态加载流程
1. **浏览目录**：查看下方"MCP 工具集目录摘要"，确定目标工具集或工具名
2. **查看工具列表（可选）**：如果目录中未列出所需具体工具名，调用 `load_mcp_server` 获取目标工具集的完整工具列表及摘要（传工具集名称或 1~2 个简短关键词；留空或传 `"*"` 可列出全部工具集）
3. **加载工具**：调用 `load_mcp_tool` 将目标工具加载到当前会话。**如果目录或上一步已给出具体工具名，优先直接传精确的 `server::tool` 格式**（可一次传多个）；模糊检索时请传 1~2 个简短核心关键词，不要把整句需求拼成一个长字符串。参数文档很大的工具会先返回无损精简参数结构与 `documented_fields` 索引；如需查看某个参数的完整文档，传 `fields=["参数名"]`，或传 `detail="full"` 获取全部原始定义
4. **调用工具**：使用 `call_mcp_tool`，将加载结果的 `server` 填入 `server_name`，`tool` 填入 `tool_name`，按返回的 `parameters` 定义填写实际参数对象。不要直接调用目标工具名
5. 当调用失败提示"未加载"时，先 `load_mcp_tool` 再通过 `call_mcp_tool` 重试

⚠ 严禁直接调用未出现在当前工具列表中的工具名。
"#;

const XML_DYNAMIC_RULES: &str = r#"
# MCP 动态加载规范（严格遵守）

## 使用原则
1. 只能调用系统已加载的工具，禁止虚构工具名或参数
2. 仅在有助于完成任务时调用；能靠自身知识完成时不调用
3. 每条消息最多调用一个工具；如需多步骤，分多轮依次调用
4. 工具调用必须放在消息的最末尾，调用之后禁止再输出任何文字
5. **下方“可直接调用的工具”列出了本次可用的工具名和参数。按 XML 格式直接调用；“MCP 工具集目录摘要”中的工具按需加载（`load_mcp_tool` → `call_mcp_tool`）**
6. **在告知用户没有某个外部工具或能力前，只要下方目录中存在可能相关的工具集，必须先调用 `load_mcp_server` 或 `load_mcp_tool` 核实，切勿仅凭当前已加载工具列表直接断言没有该工具**
7. 当用户明确要求使用某个 Skill / Agent 工作流时，应先调用 `load_skill` 读取该 Skill 的详细说明，再按说明执行

## 输出格式（强制）
调用工具时，必须使用下面的**裸 XML 格式**直接输出，禁止用 Markdown 代码块（```）包裹：

<mcp_tool_call>
  <server_name>工具集名称</server_name>
  <tool_name>工具名称</tool_name>
  <parameters>{"key":"value"}</parameters>
</mcp_tool_call>

### 格式要求
- `<mcp_tool_call>` 标签必须作为裸 XML 直接出现在消息中
- 参数必须是有效 JSON；无参数时写 `{}`
- 禁止伪造工具响应或猜测未返回的数据

### 错误示例（以下写法均无效，系统无法识别）
- 用代码块包裹：```xml <mcp_tool_call>...</mcp_tool_call> ```
- 工具调用后继续输出文字
- 调用未列出或未加载的工具名
- 使用原生的工具调用格式

## 动态加载流程
1. **浏览目录**：查看下方"MCP 工具集目录摘要"，确定目标工具集或工具名
2. **查看工具列表（可选）**：如果目录中未列出所需具体工具名，调用 `load_mcp_server` 获取目标工具集的完整工具列表及摘要（传工具集名称或 1~2 个简短关键词；留空或传 `"*"` 可列出全部工具集）
3. **加载工具**：调用 `load_mcp_tool` 将目标工具加载到当前会话。**如果目录或上一步已给出具体工具名，优先直接传精确的 `server::tool` 格式**（可一次传多个）；模糊检索时请传 1~2 个简短核心关键词，不要把整句需求拼成一个长字符串。参数文档很大的工具会先返回无损精简参数结构与 `documented_fields` 索引；如需查看某个参数的完整文档，传 `fields=["参数名"]`，或传 `detail="full"` 获取全部原始定义
4. **调用工具**：使用 `call_mcp_tool`，将加载结果的 `server` 填入 `server_name`，`tool` 填入 `tool_name`，按返回的 `parameters` 定义填写实际参数对象。不要直接调用目标工具名
5. 当调用失败提示"未加载"时，先 `load_mcp_tool` 再通过 `call_mcp_tool` 重试

⚠ 严禁直接调用未出现在当前工具列表中的工具名。
"#;

const DYNAMIC_CATALOG: &str = "\n## MCP 工具集目录摘要\n\n";
const DIRECT_TOOLS: &str = "\n## 可直接调用的工具\n\n";

fn xml_direct_tools(mcp_info: &MCPInfoForAssistant) -> String {
    let mut load_tools_info = String::from(DIRECT_TOOLS);
    let mut has_load_tools = false;
    for server_details in &mcp_info.enabled_servers {
        let command = server_details.command.as_deref();
        if !server_details.is_enabled {
            continue;
        }
        let scoped_server = matches!(command, Some("aipp:agent" | "aipp:ui_interaction" | "aipp:superadmin"));
        let mut direct_tools = server_details.tools.iter()
            .filter(|tool| tool.is_enabled)
            .filter(|tool| scoped_server || is_dynamic_loading_fixed_tool(command, &tool.name, false))
            .peekable();
        if direct_tools.peek().is_none() {
            continue;
        }
        load_tools_info.push_str(&format!("### 工具集: {}（server_name: {}，直接调用）\n\n", server_details.name, server_details.name));
        for tool in direct_tools {
            let description = if tool.description.trim().is_empty() {
                "暂无描述"
            } else {
                tool.description.as_str()
            };
            let parameters =
                if tool.parameters.trim().is_empty() { "{}" } else { tool.parameters.as_str() };
            load_tools_info.push_str(&format!("**{}** \n", tool.name));
            load_tools_info.push_str(&format!(" - description: {}\n", description));
            load_tools_info.push_str(&format!(" - parameters: {}\n\n", parameters));
            has_load_tools = true;
        }
    }
    if !has_load_tools {
        for tool in get_builtin_tools_for_command("aipp:agent") {
            // This fallback has no scoped group member. Group tools come from the actual injected list above.
            if super::builtin_mcp::templates::is_group_member_tool(&tool.name) { continue; }
            load_tools_info.push_str(&format!("#### {} \n", tool.name));
            load_tools_info.push_str(&format!(" - description: {}\n", tool.description));
            load_tools_info.push_str(&format!(" - parameters: {}\n\n", tool.input_schema));
        }
    }
    load_tools_info.push_str(
        r#"### 使用范例

加载某个 Skill 的详细说明：
<mcp_tool_call>
  <server_name>Agent</server_name>
  <tool_name>load_skill</tool_name>
  <parameters>{"command":"pdf","source_type":"AGENTS"}</parameters>
</mcp_tool_call>

查看 Search 工具集的工具列表：
<mcp_tool_call>
  <server_name>Agent</server_name>
  <tool_name>load_mcp_server</tool_name>
  <parameters>{"name":"Search"}</parameters>
</mcp_tool_call>

加载指定工具到会话（推荐 `server::tool` 格式）：
<mcp_tool_call>
  <server_name>Agent</server_name>
  <tool_name>load_mcp_tool</tool_name>
  <parameters>{"names":["Search::web_fetch"]}</parameters>
</mcp_tool_call>

加载返回描述后，用 call_mcp_tool 调用目标工具：
<mcp_tool_call>
  <server_name>Agent</server_name>
  <tool_name>call_mcp_tool</tool_name>
  <parameters>{"server_name":"Search","tool_name":"web_fetch","parameters":{"url":"https://example.com"}}</parameters>
</mcp_tool_call>
"#,
    );
    load_tools_info
}

fn dynamic_instructions(info: &MCPInfoForAssistant, native: bool) -> String {
    if native {
        // Native requests already carry descriptions and parameter schemas in tools.
        NATIVE_DYNAMIC_RULES.to_owned()
    } else {
        format!("{XML_DYNAMIC_RULES}\n{}", xml_direct_tools(info))
    }
}

/// Only adapt AIPP's generated block in the request copy of the saved system message.
pub(crate) fn align_dynamic_prompt(prompt: &mut String, info: &MCPInfoForAssistant, native: bool) {
    if !info.dynamic_loading_enabled || !prompt.starts_with("# 助手指令\n\n") {
        return;
    }
    let Some((head, _)) = prompt.split_once(DYNAMIC_CATALOG) else { return };
    let Some(start) = head.rfind("\n# MCP 动态加载规范（严格遵守）\n") else { return };
    let block = &head[start..];
    if let Some(tail) = block.strip_prefix(NATIVE_DYNAMIC_RULES) {
        // Older native prompts also listed direct tools. A forced XML retry needs them back.
        if tail == "\n" {
            if native { return; }
        } else if !tail.strip_prefix('\n').is_some_and(|s| s.starts_with(DIRECT_TOOLS)) {
            return;
        }
    } else if !block.starts_with(XML_DYNAMIC_RULES) {
        return;
    } else if !native && !block.contains("**continue_work**") && !block.contains("**resume_work**") {
        return;
    }

    let replacement = dynamic_instructions(info, native);
    prompt.replace_range(start..head.len(), &format!("{replacement}\n"));
}

#[instrument(level = "debug", skip(assistant_prompt_result, mcp_info), fields(server_count = mcp_info.enabled_servers.len()))]
pub async fn format_mcp_prompt(
    assistant_prompt_result: String,
    mcp_info: &MCPInfoForAssistant,
) -> String {
    format_mcp_prompt_with_filters(assistant_prompt_result, mcp_info, None, None).await
}

#[instrument(level = "trace", skip(assistant_prompt_result, mcp_info, enabled_servers, enabled_tools), fields(server_count = mcp_info.enabled_servers.len(), filter_servers = enabled_servers.map(|v| v.len()).unwrap_or(0)))]
pub async fn format_mcp_prompt_with_filters(
    assistant_prompt_result: String,
    mcp_info: &MCPInfoForAssistant,
    enabled_servers: Option<&Vec<String>>,
    enabled_tools: Option<&std::collections::HashMap<String, Vec<String>>>,
) -> String {
    if mcp_info.use_native_toolcall && !mcp_info.dynamic_loading_enabled {
        return assistant_prompt_result;
    }
    if mcp_info.dynamic_loading_enabled {
        let mut tools_info = String::from(DYNAMIC_CATALOG);
        let mut catalog_lines: Vec<(String, String)> = Vec::new();
        for server_details in &mcp_info.enabled_servers {
            if crate::mcp::builtin_mcp::templates::is_dynamic_catalog_excluded_command(
                server_details.command.as_deref(),
            ) {
                continue;
            }
            if let Some(enabled_server_id) = enabled_servers {
                if !enabled_server_id.contains(&server_details.id.to_string()) {
                    continue;
                }
            }

            if let Some(enabled_tools_map) = enabled_tools {
                if !enabled_tools_map.contains_key(&server_details.name) {
                    continue;
                }
            }
            let allowed_names = enabled_tools.and_then(|map| map.get(&server_details.name));
            let tool_names: Vec<&str> = server_details
                .tools
                .iter()
                .filter(|tool| {
                    tool.is_enabled
                        && allowed_names.is_none_or(|allowed| allowed.contains(&tool.name))
                })
                .map(|tool| tool.name.as_str())
                .collect();
            if tool_names.is_empty() {
                continue;
            }
            let summary = if server_details.summary.trim().is_empty() {
                "暂无摘要"
            } else {
                server_details.summary.as_str()
            };
            let tool_preview = crate::mcp::builtin_mcp::dynamic_search::format_server_tool_preview(
                &tool_names,
                crate::mcp::builtin_mcp::dynamic_search::CATALOG_TOOL_PREVIEW_LIMIT,
            );
            catalog_lines.push((
                server_details.name.clone(),
                format!("- 工具集 `{}`：{}{}\n", server_details.name, summary, tool_preview),
            ));
        }
        catalog_lines.sort_by(|a, b| a.0.cmp(&b.0));
        if catalog_lines.is_empty() {
            tools_info.push_str("- 暂无可动态加载的外部工具集。\n");
        } else {
            for (_, line) in catalog_lines {
                tools_info.push_str(&line);
            }
        }

        let instructions = dynamic_instructions(mcp_info, mcp_info.use_native_toolcall);
        return format!("# 助手指令\n\n{assistant_prompt_result}\n{instructions}\n{tools_info}");
    }

    let mcp_constraint_prompt: &str = r#"
# MCP 工具使用规范（严格遵守）

## 使用原则
1. 只能调用下方明确列出的工具，禁止虚构工具名或参数
2. 仅在有助于完成任务时调用；能靠自身知识完成时不调用
3. 每条消息最多调用一个工具；如需多步骤，分多轮依次调用
4. 工具调用必须放在消息的最末尾，调用之后禁止再输出任何文字

## 输出格式（强制）
调用工具时，必须使用下面的**裸 XML 格式**直接输出，禁止用 Markdown 代码块（```）包裹：

<mcp_tool_call>
  <server_name>服务器名称</server_name>
  <tool_name>工具名称</tool_name>
  <parameters>{"key":"value"}</parameters>
</mcp_tool_call>

### 格式要求
- `<mcp_tool_call>` 标签必须作为裸 XML 直接出现在消息中
- 参数必须是有效 JSON；无参数时写 `{}`
- 禁止伪造工具响应或猜测未返回的数据

### 错误示例（以下写法均无效，系统无法识别）
- 用代码块包裹：```xml <mcp_tool_call>...</mcp_tool_call> ```
- 工具调用后继续输出文字
- 一条消息中包含多个 `<mcp_tool_call>` 块
- 调用未列出的工具名
- 使用原生的工具调用格式
"#;

    let mut tools_info = String::from("\n## 可用的 MCP 工具\n\n");

    for server_details in &mcp_info.enabled_servers {
        // Check if this server is in the enabled servers list
        if let Some(enabled_server_id) = enabled_servers {
            if !enabled_server_id.contains(&server_details.id.to_string()) {
                continue;
            }
        }

        tools_info.push_str(&format!("### 服务器: {}\n", server_details.name));
        tools_info.push_str("\n#### 可用工具:\n\n");

        for tool in &server_details.tools {
            // Check if this tool is enabled for this server
            if let Some(enabled_tools_map) = enabled_tools {
                if let Some(allowed_tools) = enabled_tools_map.get(&server_details.name) {
                    if !allowed_tools.contains(&tool.name) {
                        continue;
                    }
                }
            }

            tools_info.push_str(&format!("**{}** \n", tool.name));
            tools_info.push_str(&format!(" - description: {}\n", tool.description));
            tools_info.push_str(&format!(" - parameters: {}\n", tool.parameters));
            tools_info.push_str("\n\n");
        }
        tools_info.push_str("\n---\n\n");
    }

    format!(
        "{}\n{}\n{}\n{}",
        "# 助手指令\n", assistant_prompt_result, mcp_constraint_prompt, tools_info
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::assistant_api::{MCPServerWithTools, MCPToolInfo};

    #[test]
    fn dynamic_mode_recognizes_load_skill_as_agent_loading_tool() {
        assert!(is_agent_server(Some("aipp:agent")));
        assert!(!is_agent_server(Some("aipp:search")));
        assert!(!is_agent_server(None));
    }

    #[tokio::test]
    async fn dynamic_prompt_fallback_introduces_load_skill() {
        let prompt = format_mcp_prompt_with_filters(
            "assistant prompt".to_string(),
            &MCPInfoForAssistant {
                enabled_servers: vec![MCPServerWithTools {
                    id: 1,
                    name: "Agent".to_string(),
                    summary: String::new(),
                    command: Some("aipp:agent".to_string()),
                    is_enabled: true,
                    tools: vec![],
                }],
                use_native_toolcall: false,
                dynamic_loading_enabled: true,
            },
            None,
            None,
        )
        .await;

        assert!(prompt.contains("load_skill"));
        assert!(prompt.contains("\"source_type\""));
        assert!(prompt.contains("todo_write"));
        assert!(prompt.contains("call_mcp_tool"));
        assert!(prompt.contains("不要直接调用目标工具名"));
        assert!(!prompt.contains("在后续轮次直接调用该工具"));
    }

    #[tokio::test]
    async fn dynamic_prompt_lists_load_skill_when_agent_tool_is_available() {
        let prompt = format_mcp_prompt_with_filters(
            "assistant prompt".to_string(),
            &MCPInfoForAssistant {
                enabled_servers: vec![MCPServerWithTools {
                    id: 1,
                    name: "Agent".to_string(),
                    summary: String::new(),
                    command: Some("aipp:agent".to_string()),
                    is_enabled: true,
                    tools: vec![MCPToolInfo {
                        id: 1,
                        name: "load_skill".to_string(),
                        description: "Load skill details".to_string(),
                        is_enabled: true,
                        is_auto_run: false,
                        parameters:
                            "{\"type\":\"object\",\"required\":[\"command\",\"source_type\"]}"
                                .to_string(),
                    }],
                }],
                use_native_toolcall: false,
                dynamic_loading_enabled: true,
            },
            None,
            None,
        )
        .await;

        assert!(prompt.contains("Load skill details"));
        assert!(prompt.contains("load_skill"));
    }

    #[test]
    fn dynamic_mode_includes_unsummarized_enabled_servers_and_tools() {
        let db = MCPDatabase {
            conn: rusqlite::Connection::open_in_memory().unwrap(),
        };
        db.create_tables().unwrap();
        db.conn
            .execute_batch(
                r#"
                INSERT INTO mcp_server(id, name, description, command, transport_type, is_enabled, is_builtin)
                VALUES
                    (1, 'Agent', 'Agent tools', 'aipp:agent', 'stdio', 1, 1),
                    (2, 'FreshFeishu', 'Feishu docs and calendar', NULL, 'http', 1, 0);
                INSERT INTO mcp_server_tool(id, server_id, tool_name, tool_description, is_enabled, parameters)
                VALUES
                    (10, 1, 'load_mcp_tool', 'Load MCP tool', 1, '{}'),
                    (20, 2, 'create_calendar_event', 'Create a calendar event in Feishu', 1, '{"type":"object"}');
                "#,
            )
            .unwrap();
        db.rebuild_dynamic_mcp_catalog_force().unwrap();
        // Confirm summary_generated_at is still NULL for the unsummarized custom server.
        let catalog = db.list_tool_catalog(Some(2)).unwrap();
        assert_eq!(catalog.len(), 1);
        assert!(catalog[0].summary_generated_at.is_none());

        let servers = collect_all_enabled_servers_for_dynamic_mode_from_db(&db).unwrap();
        let feishu = servers
            .iter()
            .find(|s| s.name == "FreshFeishu")
            .expect("unsummarized enabled server must still be visible in dynamic mode");
        assert_eq!(feishu.summary, "Feishu docs and calendar");
        assert_eq!(feishu.tools.len(), 1);
        assert_eq!(feishu.tools[0].name, "create_calendar_event");
        assert_eq!(feishu.tools[0].description, "Create a calendar event in Feishu");
    }

    #[tokio::test]
    async fn dynamic_prompt_includes_inline_tool_preview_and_verify_guidance() {
        let prompt = format_mcp_prompt_with_filters(
            "assistant prompt".to_string(),
            &MCPInfoForAssistant {
                enabled_servers: vec![
                    MCPServerWithTools {
                        id: 1,
                        name: "UI".to_string(),
                        summary: "UI tools".to_string(),
                        command: Some("aipp:ui_interaction".to_string()),
                        is_enabled: true,
                        tools: vec![MCPToolInfo {
                            id: 1,
                            name: "preview_file".to_string(),
                            description: "Preview file".to_string(),
                            is_enabled: true,
                            is_auto_run: false,
                            parameters: "{}".to_string(),
                        }],
                    },
                    MCPServerWithTools {
                        id: 2,
                        name: "Feishu".to_string(),
                        summary: "飞书办公协作".to_string(),
                        command: None,
                        is_enabled: true,
                        tools: vec![
                            MCPToolInfo {
                                id: 2,
                                name: "search_docs".to_string(),
                                description: "搜索飞书文档".to_string(),
                                is_enabled: true,
                                is_auto_run: false,
                                parameters: "{}".to_string(),
                            },
                            MCPToolInfo {
                                id: 3,
                                name: "create_event".to_string(),
                                description: "创建日程".to_string(),
                                is_enabled: true,
                                is_auto_run: false,
                                parameters: "{}".to_string(),
                            },
                        ],
                    },
                ],
                use_native_toolcall: true,
                dynamic_loading_enabled: true,
            },
            None,
            None,
        )
        .await;

        assert!(prompt.contains("- 工具集 `Feishu`：飞书办公协作（工具：search_docs, create_event）"));
        assert!(!prompt.contains("- 工具集 `UI`："));
        assert!(!prompt.contains(DIRECT_TOOLS));
        assert!(!prompt.contains("Preview file"));
        assert!(!prompt.contains("preview_file"));
        assert!(prompt.contains("必须先调用 `load_mcp_server` 或 `load_mcp_tool` 核实"));
        assert!(prompt.contains("可在同一轮并行调用"));
    }

    #[tokio::test]
    async fn saved_dynamic_prompt_matches_the_current_transport_and_preserves_other_sections() {
        let mut info = MCPInfoForAssistant {
            enabled_servers: vec![MCPServerWithTools {
                id: 1, name: "Agent".into(), command: Some("aipp:agent".into()),
                summary: String::new(), is_enabled: true,
                tools: vec![MCPToolInfo {
                    id: 1, name: "load_skill".into(), description: "Read skill details".into(),
                    is_enabled: true, is_auto_run: false, parameters: r#"{"type":"object"}"#.into(),
                }],
            }],
            use_native_toolcall: true,
            dynamic_loading_enabled: true,
        };
        let role = "User role\n## 可直接调用的工具\n\nCustom instructions";
        let suffix = "\n# Skills (技能指令)\n\n## my-skill\n\n## 管家团队模式";
        let native = format_mcp_prompt(role.into(), &info).await + suffix;
        let old_direct = format!("{DIRECT_TOOLS}### 工具集: Agent\n\n**load_skill** \n - parameters: {{}}\n\n");
        let mut saved = native.replacen(DYNAMIC_CATALOG, &format!("{old_direct}\n{DYNAMIC_CATALOG}"), 1);
        align_dynamic_prompt(&mut saved, &info, true);
        assert_eq!(saved, native);
        assert!(saved.contains(role));
        assert!(saved.ends_with(suffix));

        align_dynamic_prompt(&mut saved, &info, false);
        info.use_native_toolcall = false;
        assert_eq!(saved, format_mcp_prompt(role.into(), &info).await + suffix);
        assert!(saved.contains("Read skill details"));
        assert!(saved.contains("<mcp_tool_call>"));
        align_dynamic_prompt(&mut saved, &info, true);
        assert_eq!(saved, native);

        let mut custom = format!("# 助手指令\n\n{role}{DYNAMIC_CATALOG}custom");
        let original = custom.clone();
        align_dynamic_prompt(&mut custom, &info, true);
        assert_eq!(custom, original);
    }

    #[tokio::test]
    async fn dynamic_prompt_omits_servers_with_zero_enabled_tools() {
        let prompt = format_mcp_prompt_with_filters(
            "assistant prompt".to_string(),
            &MCPInfoForAssistant {
                enabled_servers: vec![
                    MCPServerWithTools {
                        id: 2,
                        name: "EmptyAfterFilter".to_string(),
                        summary: "不应该出现".to_string(),
                        command: None,
                        is_enabled: true,
                        tools: vec![MCPToolInfo {
                            id: 2,
                            name: "disabled_tool".to_string(),
                            description: "disabled".to_string(),
                            is_enabled: false,
                            is_auto_run: false,
                            parameters: "{}".to_string(),
                        }],
                    },
                    MCPServerWithTools {
                        id: 3,
                        name: "ActiveServer".to_string(),
                        summary: "正常服务".to_string(),
                        command: None,
                        is_enabled: true,
                        tools: vec![MCPToolInfo {
                            id: 3,
                            name: "run_it".to_string(),
                            description: "run".to_string(),
                            is_enabled: true,
                            is_auto_run: false,
                            parameters: "{}".to_string(),
                        }],
                    },
                ],
                use_native_toolcall: true,
                dynamic_loading_enabled: true,
            },
            None,
            None,
        )
        .await;

        assert!(!prompt.contains("EmptyAfterFilter"));
        assert!(!prompt.contains(DIRECT_TOOLS));
        assert!(!prompt.contains("todo_write"));
        assert!(prompt.contains("- 工具集 `ActiveServer`：正常服务（工具：run_it）"));
    }
}
