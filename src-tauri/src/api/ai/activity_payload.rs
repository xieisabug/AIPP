//! Keeps agent execution records small on their way to the UI.
//!
//! Inline image payloads are dropped before an activity is merged or persisted (the agent
//! keeps the original in its own session file). Conversation snapshots receive a compacted
//! projection; the stored activity is read on demand with [`find_activity_detail`]. The
//! database record itself is never rewritten here.
use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

/// Metadata smaller than this reaches views unchanged, so ordinary messages are never parsed.
pub(crate) const VIEW_COMPACT_MIN_BYTES: usize = 256 * 1024;
/// Longest string kept inside `metadata.rawResult` in a view snapshot.
pub(crate) const VIEW_RAW_STRING_LIMIT: usize = 16 * 1024;
/// Longest activity `output` kept in a view snapshot.
pub(crate) const VIEW_OUTPUT_LIMIT: usize = 64 * 1024;
/// Inline image values shorter than this (a URL, a tiny icon) are kept.
const INLINE_IMAGE_MIN_CHARS: usize = 1024;
/// Parsed records kept for repeated detail reads; one 48 MB record must not be parsed per click.
const DETAIL_CACHE_CAPACITY: usize = 4;

fn is_image_like(map: &Map<String, Value>) -> bool {
    map.get("type").and_then(Value::as_str) == Some("image")
        || ["mimeType", "mime_type", "media_type"]
            .iter()
            .any(|key| map.get(*key).and_then(Value::as_str).is_some_and(|mime| mime.starts_with("image/")))
}

/// Removes inline base64 image payloads anywhere under `value` and returns the removed
/// character count. MCP/Pi parts (`{type:"image", data}`), Pi's duplicated
/// `structuredContent` and Claude's `{type:"image", source:{data}}` are all covered; the
/// surrounding shape (type, mimeType, notes) stays so readers can still tell an image was there.
pub(crate) fn strip_inline_images(value: &mut Value) -> usize {
    match value {
        Value::Array(items) => items.iter_mut().map(strip_inline_images).sum(),
        Value::Object(map) => {
            let mut removed = 0;
            if is_image_like(map) {
                let len = map.get("data").and_then(Value::as_str).map(str::len).unwrap_or(0);
                if len >= INLINE_IMAGE_MIN_CHARS {
                    map.remove("data");
                    map.insert("aipp_omitted_chars".into(), json!(len));
                    removed += len;
                }
            }
            for child in map.values_mut() {
                removed += strip_inline_images(child);
            }
            removed
        }
        _ => 0,
    }
}

/// Cuts `text` after `limit` characters (never inside a code point) and says how much was left out.
pub(crate) fn truncate_chars(text: &str, limit: usize) -> Option<String> {
    let (cut, _) = text.char_indices().nth(limit)?;
    let omitted = text[cut..].chars().count();
    Some(format!("{}\n…[已省略 {omitted} 字符，展开查看完整内容]", &text[..cut]))
}

fn truncate_long_strings(value: &mut Value, limit: usize) -> bool {
    match value {
        Value::String(text) => match truncate_chars(text, limit) {
            Some(cut) => {
                *text = cut;
                true
            }
            None => false,
        },
        Value::Array(items) => items.iter_mut().fold(false, |acc, item| truncate_long_strings(item, limit) | acc),
        Value::Object(map) => map.values_mut().fold(false, |acc, item| truncate_long_strings(item, limit) | acc),
        _ => false,
    }
}

/// Projects one activity for display. Large values are replaced, never removed, so readers
/// that look for small structured fields (receipts, ids) keep working. Returns whether
/// anything was left out; the activity is then flagged for an on-demand detail read.
pub(crate) fn compact_activity_for_view(activity: &mut Value) -> bool {
    if !activity.is_object() {
        return false;
    }
    let mut raw_cut = false;
    if let Some(raw) = activity.pointer_mut("/metadata/rawResult") {
        raw_cut = strip_inline_images(raw) > 0;
        raw_cut |= truncate_long_strings(raw, VIEW_RAW_STRING_LIMIT);
    }
    let output = activity.get("output").and_then(Value::as_str).and_then(|text| truncate_chars(text, VIEW_OUTPUT_LIMIT));
    let output_cut = output.is_some();
    if let Some(output) = output {
        activity["output"] = json!(output);
    }
    if !(raw_cut || output_cut) {
        return false;
    }
    if !activity["metadata"].is_object() {
        activity["metadata"] = json!({});
    }
    if raw_cut {
        activity["metadata"]["aipp_view_compacted"] = json!(true);
    }
    if output_cut {
        activity["metadata"]["aipp_output_truncated"] = json!(true);
    }
    true
}

/// The view projection of a message's `metadata_json`. Small or activity-free metadata is
/// returned untouched.
pub(crate) fn compact_metadata_for_view(metadata_json: Option<String>) -> Option<String> {
    let raw = metadata_json?;
    if raw.len() < VIEW_COMPACT_MIN_BYTES || !raw.contains("\"agent_activities\"") {
        return Some(raw);
    }
    let Ok(mut metadata) = serde_json::from_str::<Value>(&raw) else { return Some(raw) };
    let Some(items) = metadata.get_mut("agent_activities").and_then(Value::as_array_mut) else { return Some(raw) };
    let changed = items.iter_mut().fold(false, |acc, activity| compact_activity_for_view(activity) | acc);
    if !changed {
        return Some(raw);
    }
    match serde_json::to_string(&metadata) {
        Ok(compact) => Some(compact),
        Err(_) => Some(raw),
    }
}

type ParsedActivities = Arc<Vec<Value>>;

fn detail_cache() -> &'static Mutex<VecDeque<(i64, usize, ParsedActivities)>> {
    static CACHE: OnceLock<Mutex<VecDeque<(i64, usize, ParsedActivities)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::new()))
}

/// Parsed activities of one message, keyed by id and stored length so a rewritten record is re-read.
fn parsed_activities(message_id: i64, metadata_json: &str) -> Result<ParsedActivities, String> {
    let stored_len = metadata_json.len();
    if let Ok(mut cache) = detail_cache().lock() {
        if let Some(position) = cache.iter().position(|(id, len, _)| *id == message_id && *len == stored_len) {
            let entry = cache.remove(position).expect("position comes from the same deque");
            let parsed = entry.2.clone();
            cache.push_front(entry);
            return Ok(parsed);
        }
    }
    let metadata: Value = serde_json::from_str(metadata_json)
        .map_err(|e| format!("消息 {message_id} 的执行记录不是有效 JSON，无法读取详情：{e}"))?;
    let mut items = match metadata {
        Value::Object(mut map) => match map.remove("agent_activities") {
            Some(Value::Array(items)) => items,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    for activity in items.iter_mut() {
        if let Some(raw) = activity.pointer_mut("/metadata/rawResult") {
            strip_inline_images(raw);
        }
    }
    let parsed = Arc::new(items);
    if let Ok(mut cache) = detail_cache().lock() {
        cache.retain(|(id, _, _)| *id != message_id);
        cache.push_front((message_id, stored_len, parsed.clone()));
        cache.truncate(DETAIL_CACHE_CAPACITY);
    }
    Ok(parsed)
}

/// The stored activity for a detail view: full text, inline images still omitted.
pub(crate) fn find_activity_detail(message_id: i64, metadata_json: &str, item_id: &str) -> Result<Option<Value>, String> {
    let parsed = parsed_activities(message_id, metadata_json)?;
    Ok(parsed.iter().find(|activity| activity.get("item_id").and_then(Value::as_str) == Some(item_id)).cloned())
}

fn is_view_projection(activity: &Value) -> bool {
    ["aipp_view_compacted", "aipp_output_truncated"]
        .iter()
        .any(|flag| activity.pointer(&format!("/metadata/{flag}")).and_then(Value::as_bool) == Some(true))
}

fn same_activity(left: &Value, right: &Value) -> bool {
    left.get("item_id") == right.get("item_id") && left.get("session_id") == right.get("session_id")
}

/// Metadata written back from a view snapshot (a plugin read the conversation, changed one
/// field and saved the whole object) must not replace the stored execution record. Compacted
/// activities are swapped back to their stored originals; every other field keeps the caller's
/// value. A compacted activity without a stored original is refused rather than saved cut down.
pub(crate) fn restore_compacted_activities(message_id: i64, incoming: &mut Value, stored_json: Option<&str>) -> Result<(), String> {
    let Some(items) = incoming.get_mut("agent_activities").and_then(Value::as_array_mut) else { return Ok(()) };
    if !items.iter().any(is_view_projection) {
        return Ok(());
    }
    let stored = match stored_json {
        Some(raw) => parsed_activities(message_id, raw)?,
        None => Arc::new(Vec::new()),
    };
    for item in items.iter_mut().filter(|activity| is_view_projection(activity)) {
        let original = stored.iter().find(|candidate| same_activity(candidate, item)).ok_or_else(|| {
            format!(
                "消息 {message_id} 的执行记录 {} 是界面精简版，库里找不到原件，已拒绝写入以免覆盖完整记录",
                item.get("item_id").and_then(Value::as_str).unwrap_or("?")
            )
        })?;
        *item = original.clone();
    }
    Ok(())
}

#[cfg(test)]
#[path = "activity_payload_tests.rs"]
mod tests;
