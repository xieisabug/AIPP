use super::*;
use serde_json::json;

fn base64_like(len: usize) -> String {
    "A".repeat(len)
}

#[test]
fn test_activity_payload_strips_pi_duplicate_images() {
    let data = base64_like(5000);
    let mut raw = json!({
        "content": [{"type": "text", "text": "ok"}, {"type": "image", "data": data, "mimeType": "image/png"}],
        "structuredContent": {"type": "image", "data": data, "mimeType": "image/png", "note": "n"}
    });
    assert_eq!(strip_inline_images(&mut raw), 10000);
    assert!(raw["content"][1].get("data").is_none());
    assert_eq!(raw["content"][1]["aipp_omitted_chars"], 5000);
    assert_eq!(raw["content"][1]["mimeType"], "image/png");
    assert!(raw["structuredContent"].get("data").is_none());
    assert_eq!(raw["structuredContent"]["note"], "n");
    assert_eq!(raw["content"][0]["text"], "ok");
    assert_eq!(strip_inline_images(&mut raw), 0, "stripping must be idempotent");
}

#[test]
fn test_activity_payload_strips_claude_base64_source() {
    let mut raw = json!([{"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": base64_like(2048)}}]);
    assert_eq!(strip_inline_images(&mut raw), 2048);
    assert!(raw[0]["source"].get("data").is_none());
    assert_eq!(raw[0]["source"]["media_type"], "image/jpeg");
}

#[test]
fn test_activity_payload_keeps_short_image_reference() {
    let mut raw = json!({"type": "image", "data": "https://example.com/a.png"});
    assert_eq!(strip_inline_images(&mut raw), 0);
    assert_eq!(raw["data"], "https://example.com/a.png");
}

#[test]
fn test_activity_payload_truncate_respects_char_boundary() {
    let text = "图".repeat(10);
    let cut = truncate_chars(&text, 3).expect("longer than the limit");
    assert!(cut.starts_with("图图图\n…"));
    assert!(cut.contains("已省略 7 字符"));
    assert!(truncate_chars(&text, 10).is_none());
}

#[test]
fn test_activity_payload_small_metadata_passthrough() {
    let raw = json!({"agent_activities": [{"item_id": "a", "output": "x"}]}).to_string();
    assert_eq!(compact_metadata_for_view(Some(raw.clone())), Some(raw));
    assert_eq!(compact_metadata_for_view(None), None);
}

#[test]
fn test_activity_payload_compacts_large_metadata_and_marks_activity() {
    let metadata = json!({"usage_source": "x", "agent_activities": [
        {"item_id": "img", "output": "[图片结果]", "metadata": {"tool": "read", "rawResult": {
            "content": [{"type": "image", "data": base64_like(VIEW_COMPACT_MIN_BYTES), "mimeType": "image/png"}]}}},
        {"item_id": "long", "output": "o".repeat(VIEW_OUTPUT_LIMIT + 1), "metadata": {"tool": "bash", "rawResult": {
            "content": [{"type": "text", "text": "t".repeat(VIEW_RAW_STRING_LIMIT + 10)}], "receipt": {"message_id": 7}}}},
        {"item_id": "plain", "output": "fine", "metadata": {"tool": "ls", "rawResult": "short"}}
    ]});
    let compact = compact_metadata_for_view(Some(metadata.to_string())).expect("metadata present");
    assert!(compact.len() < VIEW_COMPACT_MIN_BYTES);
    let view: Value = serde_json::from_str(&compact).expect("valid JSON");
    let acts = view["agent_activities"].as_array().expect("activities kept");
    assert_eq!(acts[0]["metadata"]["aipp_view_compacted"], true);
    assert!(acts[0]["metadata"]["rawResult"]["content"][0].get("data").is_none());
    assert_eq!(acts[1]["metadata"]["rawResult"]["receipt"]["message_id"], 7, "small structured fields survive");
    assert_eq!(acts[1]["metadata"]["aipp_output_truncated"], true);
    assert!(acts[1]["output"].as_str().expect("string output").contains("已省略 1 字符"));
    assert!(acts[2]["metadata"].get("aipp_view_compacted").is_none());
    assert_eq!(acts[2]["output"], "fine");
    assert_eq!(view["usage_source"], "x");
}

#[test]
fn test_activity_payload_detail_returns_full_text_without_images() {
    let metadata = json!({"agent_activities": [
        {"item_id": "x", "output": "d".repeat(VIEW_OUTPUT_LIMIT * 2), "metadata": {"rawResult": {
            "content": [{"type": "image", "data": base64_like(4096), "mimeType": "image/png"}]}}}
    ]}).to_string();
    let detail = find_activity_detail(-42, &metadata, "x").expect("parses").expect("found");
    assert_eq!(detail["output"].as_str().expect("string output").len(), VIEW_OUTPUT_LIMIT * 2);
    assert!(detail["metadata"]["rawResult"]["content"][0].get("data").is_none());
    assert!(find_activity_detail(-42, &metadata, "missing").expect("cached parse").is_none());
    assert!(find_activity_detail(-43, "not json", "x").is_err());
}

#[test]
fn test_activity_payload_write_back_restores_compacted_activities() {
    let long_output = "x".repeat(VIEW_COMPACT_MIN_BYTES + 1);
    let stored = json!({"agent_activities": [
        {"item_id": "a", "session_id": "s", "output": long_output, "metadata": {}},
        {"item_id": "b", "session_id": "s", "output": "small", "metadata": {}}
    ]}).to_string();
    let view = compact_metadata_for_view(Some(stored.clone())).expect("view");
    let mut incoming: Value = serde_json::from_str(&view).expect("view json");
    assert_eq!(incoming["agent_activities"][0]["metadata"]["aipp_output_truncated"], true);
    incoming["tag"] = json!("kept");
    incoming["agent_activities"][1]["output"] = json!("edited");

    restore_compacted_activities(-51, &mut incoming, Some(&stored)).expect("restored");
    assert_eq!(incoming["tag"], "kept");
    assert_eq!(incoming["agent_activities"][0]["output"].as_str().expect("output").len(), VIEW_COMPACT_MIN_BYTES + 1);
    assert!(incoming["agent_activities"][0]["metadata"].get("aipp_output_truncated").is_none());
    assert_eq!(incoming["agent_activities"][1]["output"], "edited");
}

#[test]
fn test_activity_payload_write_back_refuses_compacted_activity_without_original() {
    let mut incoming = json!({"agent_activities": [
        {"item_id": "gone", "session_id": "s", "metadata": {"aipp_view_compacted": true}}
    ]});
    assert!(restore_compacted_activities(-52, &mut incoming, None).is_err());
    let mut untouched = json!({"agent_activities": [{"item_id": "a", "metadata": {}}]});
    restore_compacted_activities(-53, &mut untouched, Some("not json")).expect("no compacted items, stored record never parsed");
}
