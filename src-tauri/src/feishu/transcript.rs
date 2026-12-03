//! Select the user-visible part of Butler main chat before external-channel rendering.
use crate::db::butler_execution::{agent_final_text, is_completed_content};
use crate::db::conversation_db::Message;
use serde_json::Value;

use super::types::RelayScopeRecord;

pub(super) struct RelayBatch {
    pub messages: Vec<Message>,
    pub through: i64,
}

fn metadata(message: &Message) -> Value {
    message.metadata_json.as_deref().and_then(|raw| serde_json::from_str(raw).ok()).unwrap_or_default()
}

fn starts_turn(message: &Message) -> bool {
    message.message_type == "user" || (message.parent_id.is_some()
        && matches!(metadata(message)["origin"].as_str(), Some("native_background_wake" | "claude_background_wake")))
}

/// Read the tool name from the envelope header only. Result payloads can themselves
/// contain pasted tool logs. Questions, choices and approvals have live delivery paths.
pub(super) fn result_tool_name(content: &str) -> Option<&str> {
    let mut lines = content.lines();
    if !matches!(lines.next(), Some("Tool execution completed:" | "Tool execution failed:")) {
        return None;
    }
    lines.take_while(|line| !matches!(*line, "Result:" | "Error:"))
        .find_map(|line| line.strip_prefix("Tool: ").map(str::trim))
}

pub(super) fn compact_batch(
    mut rows: Vec<Message>, scope: &RelayScopeRecord, input_id: i64, settled: bool,
) -> RelayBatch {
    rows.retain(|row| row.id >= input_id);
    rows.sort_by_key(|row| row.id);
    rows.dedup_by_key(|row| row.id);
    let after = scope.last_delivered_local_message_id;
    let mut through = rows.last().map_or(after, |row| row.id.max(after));
    let mut messages = Vec::new();
    if !rows.first().is_some_and(|row| row.id == input_id && row.message_type == "user") {
        return RelayBatch { messages, through };
    }
    let mut public_turn = true;
    let mut turns = rows.chunk_by(|_, next| !starts_turn(next)).peekable();
    while let Some(turn) = turns.next() {
        let first = &turn[0];
        if first.message_type == "user" {
            let meta = metadata(first);
            let origin = meta["origin"].as_str();
            // A later human input owns a separate reply target. An internal follow-up
            // may still deliver its public conclusion through the original scope.
            let internal_input = matches!(origin, Some("internal" | "butler_peer" | "scheduled_task" | "butler_proactive"));
            if first.id != input_id && !internal_input {
                break;
            }
            public_turn = match origin {
                Some("butler_peer") => meta["audience"].as_str().map_or_else(
                    || matches!(meta["leg"].as_str(), Some("reply" | "receipt")), |a| a == "user"),
                Some("butler_proactive") => false,
                _ => true,
            };
            if first.id == input_id && first.id > after && scope.origin == super::types::RELAY_ORIGIN_AIPP
                && !internal_input {
                messages.push(first.clone());
            }
        }
        if !public_turn { continue; }
        let last = turn.iter().rfind(|m| matches!(m.message_type.as_str(), "response" | "assistant" | "error"));
        for row in turn.iter().filter(|m| m.id > after) {
            if row.message_type == "tool_result" {
                if matches!(result_tool_name(&row.content), Some("preview_file" | "preview_message" | "show_artifact" | "office_edit")) {
                    messages.push(row.clone());
                }
                continue;
            }
            if last.map(|m| m.id) != Some(row.id) { continue; }
            if turns.peek().is_none() && (!settled || !is_message_ready_for_feishu_relay(row)) {
                // Later tool results can be delivered now. Keep this id eligible for a
                // subsequent poll even if the final text is updated in place.
                through = through.min(row.id - 1);
                continue;
            }
            if row.message_type == "error" {
                messages.push(row.clone());
                continue;
            }
            if let Some(reply) = final_reply(row) {
                messages.push(reply);
            }
        }
    }
    RelayBatch { messages, through }
}

fn final_reply(row: &Message) -> Option<Message> {
    let meta = metadata(row);
    if matches!(meta["end_reason"].as_str(), Some("cancelled" | "interrupted" | "failed" | "goal_superseded"))
        || meta["stream_retry"]["status"] == "interrupted" || meta["butler_goal_stale"] == true {
        return None;
    }
    let mut reply = row.clone();
    if let Some(body) = agent_final_text(&row.content, row.metadata_json.as_deref()) {
        reply.content = body;
    }
    is_completed_content(&reply.message_type, &reply.content, is_message_ready_for_feishu_relay(row),
        reply.tool_calls_json.as_deref()).then_some(reply)
}

pub(super) fn is_message_ready_for_feishu_relay(message: &Message) -> bool {
    match message.message_type.as_str() {
        "response" | "assistant" => message.finish_time.is_some(),
        _ => true,
    }
}

#[cfg(test)]
#[path = "transcript_tests.rs"]
mod tests;
