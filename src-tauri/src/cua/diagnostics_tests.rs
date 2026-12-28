use super::*;

#[test]
fn test_cua_diagnostic_excludes_free_text_ids_and_media() {
    let version = Version { session_id: 3, turn_rev: 8, scope_epoch: 2 };
    let packet = json!({
        "type":"response.tool_call.done", "unit_index":12,
        "call":{"name":"act","arguments":{"kind":"type","value":"private"}},
        "tool_call_id":"private", "audio":"private", "video_frames":["private"],
        "error":{"code":"private","message":"private"}
    });
    let row = packet_event(version, &packet).unwrap();
    assert_eq!(row, json!({"event":"cua","session":3,"turn":8,"scope":2,
        "stage":"tool_done","reason":"type","unit":12,"parse_error":true}));
    let unknown = json!({"type":"response.spoken.end","reason":"private"});
    assert_eq!(packet_event(version, &unknown).unwrap()["reason"],"other");
    assert!(packet_event(version, &json!({"type":"private"})).is_none());
}

#[test]
fn test_cua_model_failure_keeps_http_status_without_raw_payload() {
    let error = genai::Error::HttpError {
        status: 429u16.try_into().unwrap(),
        canonical_reason: "Too Many Requests".into(),
        body: "private response".into(),
        headers: Default::default(),
    };
    let failure = ModelFailure::from_api(&error);
    let row = failure.row(Version::default(), "vision_failed", &[("calls", 3), ("elapsed_ms", 26745)]);
    assert_eq!(row["http_status"], 429);
    assert_eq!(row["reason"], "http");
    assert_eq!(row["calls"], 3);
    assert_eq!(row["elapsed_ms"], 26745);
    assert!(!row.to_string().contains("private"));
    assert!(failure.message("视觉模型").contains("HTTP 429"));
    assert!(!failure.message("视觉模型").contains("private"));
}

#[test]
fn test_cua_non_streaming_gateway_response_is_not_a_local_timeout() {
    let error = genai::Error::StreamResponseNotSse {
        status: 200u16.try_into().unwrap(),
        content_type: "text/html".into(),
        body: "private html".into(),
    };
    let failure = ModelFailure::from_api(&error);
    assert_eq!(failure.kind, "not_sse");
    assert_eq!(failure.status, Some(200));
    assert!(!failure.message("视觉模型").contains("private"));
}
