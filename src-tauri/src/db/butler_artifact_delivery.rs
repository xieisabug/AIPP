use std::collections::HashSet;

use anyhow::{Context, Result};
use rusqlite::Connection;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

use super::{save_event, InteractionRow};
use crate::db::conversation_db::ConversationDatabase;

// Native drivers wrap MCP content differently. Only unwrap protocol fields and
// retain the display fields of a successful publication, never the tool arguments.
fn publication(value: &Value, depth: usize) -> Option<Value> {
    if depth > 8 || value["isError"] == true { return None; }
    if value["published"] == true && value["artifact_key"].as_str().is_some_and(|key| !key.is_empty()) {
        let mut card = json!({});
        for key in ["artifact_key", "title", "version", "language", "preview_type", "updated_at", "conversation_id", "diagnostics"] {
            if let Some(field) = value.get(key) { card[key] = field.clone(); }
        }
        return Some(card);
    }
    if let Some(raw) = value.as_str() {
        return publication(&serde_json::from_str(raw).ok()?, depth + 1);
    }
    if let Some(parts) = value.as_array() {
        return parts.iter().find_map(|part| publication(part, depth + 1));
    }
    ["content", "json", "text", "structuredContent"].iter()
        .filter_map(|key| value.get(*key)).find_map(|part| publication(part, depth + 1))
}

fn request_id(cid: i64, anchor: i64, card: &Value) -> String {
    format!("artifact:{}", json!([cid, anchor, card["artifact_key"], card["updated_at"]]))
}

pub(crate) fn record(app: &AppHandle, cid: i64, anchor: i64, raw: &str) -> Result<()> {
    let card = publication(&serde_json::from_str(raw)?, 0).context("缺少 Artifact 发布回执")?;
    let conn = ConversationDatabase::new(app)?.get_connection()?;
    save_event(&conn, cid, anchor, "artifact", &request_id(cid, anchor, &card), &card.to_string())?;
    app.emit("butler_interactions_changed", cid)?;
    Ok(())
}

fn legacy_card(activity: &Value) -> Option<Value> {
    if activity["kind"] != "tool" || activity["status"] != "success" { return None; }
    let meta = &activity["metadata"];
    let raw_name = [&meta["display_tool"], &meta["tool"], &activity["title"]].into_iter().find_map(Value::as_str)?;
    let name = raw_name.strip_prefix("Run ").unwrap_or(raw_name);
    let name = name.strip_prefix("mcp__aipp__").or_else(|| name.strip_prefix("mcp_aipp_")).unwrap_or(name);
    let name = name.strip_prefix("aipp_t").and_then(|s| s.split_once('_'))
        .filter(|(id, _)| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).map_or(name, |(_, tool)| tool);
    let input = activity.get("input").or_else(|| meta.get("arguments"))?;
    let input = if let Some(raw) = input.as_str() { serde_json::from_str(raw).ok()? } else { input.clone() };
    let params = match name {
        "show_artifact" => &input,
        "call_mcp_tool" if input["tool_name"] == "show_artifact"
            && matches!(input["server_name"].as_str(), Some("Artifact 工作区工具" | "aipp:artifact")) => &input["parameters"],
        _ => return None,
    };
    let mut card = [&activity["output"], &meta["rawResult"], &meta["result"]].into_iter().find_map(|v| publication(v, 0))?;
    let parsed;
    let params = if let Some(raw) = params.as_str() { parsed = serde_json::from_str::<Value>(raw).ok()?; &parsed } else { params };
    if card["conversation_id"].is_null() {
        if let Some(target) = params["conversation_id"].as_i64().or_else(|| params["conversation_id"].as_str()?.parse().ok()) {
            card["conversation_id"] = target.into();
        }
    }
    Some(card)
}

pub(super) fn append_history(conn: &Connection, cid: i64, rows: &mut Vec<InteractionRow>) -> Result<()> {
    let mut seen: HashSet<_> = rows.iter().filter(|row| row.kind == "artifact").map(|row| row.request_id.clone()).collect();
    let mut stmt = conn.prepare("SELECT m.id, a.key, a.value FROM message m
        JOIN json_each(CASE WHEN json_valid(m.metadata_json) THEN m.metadata_json END, '$.agent_activities') a
        WHERE m.conversation_id=?1 AND m.message_type IN ('assistant','response') AND instr(m.metadata_json,'show_artifact')>0
        AND a.type='object' AND json_extract(a.value,'$.kind')='tool' AND instr(a.value,'show_artifact')>0")?;
    let mut activities = stmt.query([cid])?;
    while let Some(row) = activities.next()? {
        let (anchor, index, raw): (i64, i64, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let activity: Value = serde_json::from_str(&raw)?;
        let Some(card) = legacy_card(&activity) else { continue };
        let request_id = request_id(cid, anchor, &card);
        if !seen.insert(request_id.clone()) { continue; }
        let time = [&activity["finished_at"], &card["updated_at"], &activity["started_at"]].into_iter()
            .filter_map(Value::as_str).find_map(|s| chrono::DateTime::parse_from_rfc3339(s).ok());
        rows.push(InteractionRow { id: -(anchor * 65536 + index + 1), kind: "artifact".into(), anchor: Some(anchor),
            request_id, occurred_ms: time.map_or(0., |t| t.timestamp_millis() as f64), request: card, answers: None });
    }
    Ok(())
}
