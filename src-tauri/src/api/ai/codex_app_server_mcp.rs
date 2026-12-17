//! A server startup notification describes tool availability. Only Codex's RPC
//! and turn results decide whether a required service prevented the turn.
use crate::api::ai::agent_driver::failure::AgentDiagnosticBuffer;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use tracing::warn;

const STATUS_METHOD: &str = "mcpServer/startupStatus/updated";
const CONTEXT_KEY: &str = "aipp_unavailable_mcp";

#[derive(PartialEq)]
enum Bridge {
    NotSelected,
    PreparationFailed,
    Registered,
}

pub(super) struct McpStartup {
    conversation_id: i64,
    diagnostics: AgentDiagnosticBuffer,
    bridge: Bridge,
    failed: BTreeMap<String, String>,
    pending: Vec<String>,
}

impl McpStartup {
    pub(super) fn new(conversation_id: i64, env: &HashMap<String, String>) -> Self {
        Self {
            conversation_id,
            diagnostics: AgentDiagnosticBuffer::for_environment(env),
            bridge: Bridge::NotSelected,
            failed: BTreeMap::new(),
            pending: Vec::new(),
        }
    }

    pub(super) fn prepare_bridge(
        &mut self,
        result: Result<Option<Map<String, Value>>, String>,
    ) -> Option<Map<String, Value>> {
        match result {
            Ok(None) => None,
            Ok(Some(overrides)) => {
                self.bridge = Bridge::Registered;
                Some(overrides)
            }
            Err(reason) => {
                self.bridge = Bridge::PreparationFailed;
                self.record_failure("aipp", &reason);
                None
            }
        }
    }

    // Leave turn-scoped frames for the normal turn identity check.
    pub(super) fn consume_status(&mut self, frame: &Value, thread_id: &str, turn_id: Option<&str>) -> bool {
        if frame["method"] != STATUS_METHOD || frame.get("id").is_some()
            || (turn_id.is_none() && frame["params"]["turnId"].is_string())
            || !super::codex_notification_matches_turn(frame, thread_id, turn_id)
        {
            return false;
        }
        self.observe(&frame["params"]);
        true
    }

    fn observe(&mut self, params: &Value) {
        let server = params["name"].as_str().unwrap_or("unknown");
        // A same-named user server cannot restore a bridge we never registered.
        if server == "aipp" && self.bridge == Bridge::PreparationFailed { return; }
        match params["status"].as_str() {
            Some("failed") => {
                let reason = params["error"].as_str()
                    .or_else(|| params["error"]["message"].as_str())
                    .or_else(|| params["failureReason"].as_str())
                    .unwrap_or("未提供失败原因");
                self.record_failure(server, reason);
            }
            Some("ready") => {
                self.failed.remove(server);
                self.pending.retain(|name| name != server);
            }
            _ => {}
        }
    }

    fn record_failure(&mut self, server: &str, reason: &str) {
        let reason: String = self.diagnostics.sanitize(reason).chars().take(2048).collect();
        if self.failed.get(server) == Some(&reason) { return; }
        warn!(conversation_id = self.conversation_id, server, %reason, "Codex MCP server unavailable");
        self.failed.insert(server.to_owned(), reason);
        if !self.pending.iter().any(|name| name == server) {
            self.pending.push(server.to_owned());
        }
    }

    pub(super) fn take_warnings(&mut self, message_id: i64) -> impl Iterator<Item = Value> + '_ {
        std::mem::take(&mut self.pending).into_iter().map(move |server| {
            let bridge = server == "aipp" && self.bridge != Bridge::NotSelected;
            let title = if bridge {
                "AIPP 工具暂不可用，仍可继续聊天".to_string()
            } else {
                format!("MCP 服务 {server} 启动失败")
            };
            json!({
                "id": format!("mcp-startup:{message_id}:{server}"),
                "type": "mcpStartupWarning",
                "bridge": bridge,
                "title": title,
                "aggregatedOutput": self.failed[&server],
            })
        })
    }

    pub(super) fn update_context(&self, context: &mut Map<String, Value>) {
        if self.failed.is_empty() {
            context.remove(CONTEXT_KEY);
            return;
        }
        // Never inject third-party diagnostics into developer instructions.
        let servers: Vec<_> = self.failed.keys().filter(|name| {
            name.len() <= 100 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        }).take(32).collect();
        let value = format!(
            "以下 MCP 服务启动失败，当前不可用：{}。仅在影响用户任务时说明限制并提供可行的替代方案，不要声称已执行未完成的操作。",
            json!(servers)
        );
        context.insert(CONTEXT_KEY.into(), json!({"kind":"application","value":value}));
    }
}

#[cfg(test)]
#[path = "codex_app_server_mcp_tests.rs"]
mod tests;
