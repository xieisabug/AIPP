use super::*;

#[test]
fn test_peer_delivery_native_steer_requires_tool_terminal_for_armed_recipient() {
    let dest = 913_022;
    let key = (dest, 87);
    ARMED.lock().unwrap().insert(key, None);
    let identity = AgentEventIdentity::new("pi", dest).with_run("run").with_response_message(11);
    let event = |kind: &str, status: &str| ConversationEvent {
        r#type: "agent_activity".into(), data: json!({"kind":kind,"status":status}),
    };
    observe_native_tool(&identity, &event("reasoning", "success"));
    observe_native_tool(&identity, &event("file_read", "executing"));
    observe_native_tool(&AgentEventIdentity::new("pi", dest + 1).with_run("other").with_response_message(14),
        &event("file_read", "success"));
    assert!(ARMED.lock().unwrap()[&key].is_none());
    observe_native_tool(&identity, &event("file_read", "success"));
    let point = ARMED.lock().unwrap().remove(&key).unwrap();
    assert!(matches!(point, Some(Point::NativeTool { run, response: 11 }) if run == "run"));
}
