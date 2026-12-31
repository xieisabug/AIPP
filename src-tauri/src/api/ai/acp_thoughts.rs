//! ACP streams thoughts separately from the answer. Anchor each block to the
//! response text at first sight, like the other native Agent drivers.
use super::agent_activity::{merge_activity, ordered_activities, settle_activity};
use super::agent_driver::events::AgentEventIdentity;
use serde_json::{json, Value};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct AcpThoughts {
    pub(super) items: HashMap<String, Value>,
    active: Option<String>,
}

impl AcpThoughts {
    pub(super) fn append(
        &mut self,
        identity: &AgentEventIdentity,
        offset: usize,
        delta: &str,
    ) -> Option<Value> {
        let response = identity.response_message_id?;
        if delta.is_empty() {
            return None;
        }
        let order = self.items.len() as u64;
        let id = self.active.get_or_insert_with(|| format!("{response}:thought:{order}"));
        let frame = json!({
            "id": id, "kind": "reasoning", "status": "running", "append": true, "output": delta,
        });
        let mut activity = merge_activity(self.items.get(id), &frame, offset, order);
        activity["conversation_id"] = json!(identity.conversation_id);
        activity["response_message_id"] = json!(response);
        activity["agent_kind"] = json!("acp");
        activity["session_id"] = json!(identity.native_session_id);
        self.items.insert(id.clone(), activity.clone());
        Some(activity)
    }

    pub(super) fn finish(&mut self, cancelled: bool, failure: Option<&str>) -> Option<Value> {
        let activity = self.items.get_mut(&self.active.take()?)?;
        settle_activity(activity, cancelled, failure);
        Some(activity.clone())
    }

    pub(super) fn text(&self) -> String {
        ordered_activities(&self.items)
            .into_iter()
            .filter_map(|item| item["output"].as_str())
            .collect()
    }
}

#[cfg(test)]
#[path = "acp_thoughts_tests.rs"]
mod tests;
