pub mod browser;
pub mod engine_manager;
pub mod engines;
pub mod fingerprint;
pub mod handler;
pub(crate) mod recovery;
pub(crate) mod verification_budget;
pub mod http_search;
#[cfg(any(mobile, test))]
mod mobile_http;
pub mod types;

// chromiumoxide implementation (desktop only)
#[cfg(desktop)]
pub mod chromiumoxide;

pub use handler::SearchHandler;

use super::templates::BuiltinToolInfo;
use types::{SearchRequest, SearchResponse, SearchResultType};
use tracing::error;

pub(super) fn definitions() -> Vec<BuiltinToolInfo> {
    vec![
        BuiltinToolInfo {
            name: "search_http".into(),
            description: "使用搜索工具设置中选择的搜索服务（DeepSeek、Tavily、Brave、SearXNG，桌面也可以是本地浏览器搜索）搜索网络，支持手机和桌面。返回结构化的标题、URL、摘要及排名；缺配置或服务失败直接报错，不自动切换服务。使用 fetch_url 读取结果页面。".into(),
            input_schema: serde_json::json!({"type":"object","properties":{
                "query":{"type":"string","minLength":1,"maxLength":600,"description":"搜索关键词"},
                "max_results":{"type":"integer","minimum":1,"maximum":20,"default":5}
            },"required":["query"]}),
        },
        BuiltinToolInfo {
            name: "search_web".into(),
            description: "搜索网络内容（使用搜索工具设置中选择的搜索服务），当进行事实性验证、实事信息、研究特定主题等情况时使用最佳。当搜索结果没有可用时，可以尝试更改关键字进行搜索；当搜索结果的简介有限但判断该结果有可用性时，请进一步通过fetch_url工具获取到页面完整的信息。".into(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "搜索查询关键词，支持中英文和各种搜索语法"
                    },
                    "result_type": {
                        "type": "string",
                        "enum": ["markdown", "items"],
                        "default": "markdown",
                        "description": "结果格式类型：\n- markdown: 将HTML转换为Markdown格式，便于阅读和处理\n- items: 返回结构化的搜索结果列表，包含标题、URL、摘要等字段"
                    }
                },
                "required": ["query"]
            }),
        },
        BuiltinToolInfo {
            name: "fetch_url".into(),
            description: "获取网页内容，支持多种结果格式。可以返回Markdown格式的网页内容。".into(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "url": {
                        "type": "string",
                        "description": "要获取内容的URL"
                    },
                    "result_type": {
                        "type": "string",
                        "enum": ["markdown"],
                        "default": "markdown",
                        "description": "结果格式类型：- markdown: 将HTML转换为Markdown格式，便于阅读和处理"
                    }
                },
                "required": ["url"]
            }),
        },
    ]
}

pub(super) async fn dispatch(
    app_handle: &tauri::AppHandle,
    server_id: Option<i64>,
    conversation_id: Option<i64>,
    tool_name: &str,
    args: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let handler = SearchHandler::new(app_handle.clone(), server_id);
    let result = match tool_name {
        "search_http" => {
            let query = args.get("query").and_then(|v| v.as_str())
                .ok_or("search_http: stage=validate; 缺少 query 字符串")?;
            let limit = match args.get("max_results") {
                None => 5,
                Some(value) => value.as_u64().filter(|value| (1..=20).contains(value))
                    .ok_or("search_http: stage=validate; max_results 必须为 1–20 的整数")? as usize,
            };
            let value = handler.search_http(query, limit).await.map_err(|error| {
                format!("{error}; conversation_id={conversation_id:?}; tool=search_http")
            })?;
            serde_json::json!({"content": [{"type": "text", "text": value.to_string()}], "isError": false})
        }
        "search_web" => {
            let query = args
                .get("query")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "Missing required parameter: query".to_string())?;

            // 获取result_type参数，默认为markdown
            let result_type_str = args.get("result_type").and_then(|v| v.as_str());

            let result_type = SearchResultType::from_str(result_type_str);
            let request = SearchRequest { query: query.to_string(), result_type };

            match handler.search_web_with_type(request).await {
                Ok(response) => {
                    // 根据result_type返回不同格式的内容
                    match response {
                        SearchResponse::Html { html_content, search_engine, search_time_ms, .. } => {
                            serde_json::json!({
                                "content": [{"type": "text", "text": html_content}],
                                "isError": false,
                                "search_engine": search_engine,
                                "search_time_ms": search_time_ms
                            })
                        }
                        SearchResponse::Markdown { markdown_content, search_engine, search_time_ms, .. } => {
                            serde_json::json!({
                                "content": [{"type": "text", "text": markdown_content}],
                                "isError": false,
                                "search_engine": search_engine,
                                "search_time_ms": search_time_ms
                            })
                        }
                        SearchResponse::Items(search_results) => {
                            serde_json::json!({
                                "content": [{"type": "json", "json": search_results}],
                                "isError": false
                            })
                        }
                        SearchResponse::ItemsOnly(items) => {
                            serde_json::json!({
                                "content": [{"type": "json", "json": items}],
                                "isError": false
                            })
                        }
                    }
                }
                Err(e) => {
                    error!(error = %e, "search_web tool execution failed");
                    serde_json::json!({
                        "content": [{"type": "text", "text": e}],
                        "isError": true
                    })
                }
            }
        }
        "fetch_url" => {
            let url = args
                .get("url")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "Missing required parameter: url".to_string())?;

            // 获取result_type参数，默认为markdown
            let result_type =
                args.get("result_type").and_then(|v| v.as_str()).unwrap_or("markdown");

            match handler.fetch_url_with_type(url, result_type).await {
                Ok(v) => serde_json::json!({
                    "content": [{"type": "text", "text": v}],
                    "isError": false
                }),
                Err(e) => {
                    error!(error = %e, url = %url, "fetch_url tool execution failed");
                    serde_json::json!({
                        "content": [{"type": "text", "text": e}],
                        "isError": true
                    })
                }
            }
        }
        _ => serde_json::json!({
            "content": [{"type": "text", "text": format!("Unknown search tool: {}", tool_name)}],
            "isError": true
        }),
    };
    Ok(result)
}
