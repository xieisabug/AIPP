//! Local, bounded diagnostics. Only fixed labels and numbers cross the writer
//! boundary. Never pass instructions, window names, tool arguments or media.
use super::session::Version;
use serde_json::{json, Value};

fn event(version: Version, stage: &'static str, reason: Option<&'static str>, metrics: &[(&'static str, u64)]) -> Value {
    let mut row = json!({
        "event":"cua", "session":version.session_id, "scope":version.scope_epoch,
        "turn":version.turn_rev, "stage":stage,
    });
    if let Some(reason) = reason {
        row["reason"] = json!(reason);
    }
    for &(key, value) in metrics {
        row[key] = json!(value);
    }
    row
}

pub(crate) fn record(version: Version, stage: &'static str, metrics: &[(&'static str, u64)]) {
    crate::memory_diagnostics::record(event(version, stage, None, metrics));
}

pub(super) fn status(version: Version, stage: &'static str, reason: &'static str) {
    crate::memory_diagnostics::record(event(version, stage, Some(reason), &[]));
}

pub(super) fn received(version: Version, packet: &Value) {
    if let Some(row) = packet_event(version, packet) {
        crate::memory_diagnostics::record(row);
    }
}

fn packet_event(version: Version, packet: &Value) -> Option<Value> {
    let stage = match packet["type"].as_str() {
        Some("response.tool_call.begin") => "tool_begin",
        Some("response.tool_call.done") => "tool_done",
        Some("response.spoken.end") => "speech_end",
        Some("response.unit.started") => "unit_started",
        Some("response.unit.committed") => "unit_committed",
        _ => return None,
    };
    let reason = match packet["call"]["name"].as_str() {
        Some("act") => match packet["call"]["arguments"]["kind"].as_str() {
            Some("click") => "click",
            Some("type") => "type",
            Some("key") => "key",
            _ => "act",
        },
        Some("annotate") => "annotate",
        Some("clear_annotations") => "clear_annotations",
        Some("inspect_ui") => "inspect_ui",
        Some("see_screen") => "see_screen",
        Some("point_screen") => "point_screen",
        Some("operate_screen") => "operate_screen",
        _ => match packet["reason"].as_str() {
            Some("listen") => "listen",
            Some("turn_eos") => "turn_eos",
            Some("slot_eos") => "slot_eos",
            Some("slot_end") => "slot_end",
            _ => "other",
        },
    };
    let mut row = event(version, stage, Some(reason), &[]);
    if let Some(unit) = packet["unit_index"].as_u64() {
        row["unit"] = json!(unit);
    }
    row["parse_error"] = json!(!packet["error"].is_null());
    if stage == "tool_done" {
        let args = match &packet["call"]["arguments"] {
            Value::String(s) => serde_json::from_str::<Value>(s).ok(),
            other => Some(other.clone()),
        };
        if let Some(args) = args {
            let pt = args["point"].as_array().or_else(|| args["primary"].as_array());
            if let Some(arr) = pt {
                if let (Some(x), Some(y)) = (arr.first().and_then(Value::as_f64), arr.get(1).and_then(Value::as_f64)) {
                    row["raw_x"] = json!(x.round() as i64);
                    row["raw_y"] = json!(y.round() as i64);
                }
            }
            if let Some(arr) = args["to"].as_array() {
                if let (Some(x), Some(y)) = (arr.first().and_then(Value::as_f64), arr.get(1).and_then(Value::as_f64)) {
                    row["raw_to_x"] = json!(x.round() as i64);
                    row["raw_to_y"] = json!(y.round() as i64);
                }
            }
        }
    }
    Some(row)
}

#[cfg(test)]
#[path = "diagnostics_tests.rs"]
mod tests;
