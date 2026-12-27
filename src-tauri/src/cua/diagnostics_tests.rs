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
