use super::*;
use super::super::{codex_turn_start_params, CodexConversationSessionState};

#[test]
fn test_optional_mcp_failure_preserves_reply_and_terminal_frames() {
    let mut startup = McpStartup::new(2282, &HashMap::new());
    let failure = json!({"method":STATUS_METHOD, "params":{
        "name":"jianying-mcp", "status":"failed", "error":"系统找不到指定的路径。 (os error 3)"
    }});
    let delta = json!({"method":"item/agentMessage/delta", "params":{"delta":"游戏攻略"}});
    let completed = json!({"method":"turn/completed", "params":{"turn":{"status":"completed"}}});
    let mut queued = vec![failure.clone(), delta.clone(), completed.clone()];
    queued.retain(|frame| !startup.consume_status(frame, "thread", None));
    assert_eq!(queued, [delta, completed]);

    let mut context = Map::new();
    startup.update_context(&mut context);
    let params = codex_turn_start_params("thread", &CodexConversationSessionState::default(), "游戏问题", &context);
    let note = params["additionalContext"][CONTEXT_KEY]["value"].as_str().unwrap();
    assert!(note.contains("jianying-mcp"));
    assert!(!note.contains("os error"));
    assert_eq!(params["input"][0]["text"], "游戏问题");

    assert!(startup.consume_status(&failure, "thread", Some("turn")));
    let warnings: Vec<_> = startup.take_warnings(40753).collect();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0]["bridge"], false);
    assert_eq!(warnings[0]["aggregatedOutput"], failure["params"]["error"]);
    assert_eq!(startup.take_warnings(40754).count(), 0);
}

#[test]
fn test_mcp_status_does_not_consume_required_service_or_turn_errors() {
    let mut startup = McpStartup::new(1, &HashMap::new());
    for frame in [
        json!({"id":3,"error":{"message":"required MCP unavailable"}}),
        json!({"method":"error","params":{"message":"model failed"}}),
        json!({"method":"turn/completed","params":{"turn":{"status":"failed","error":{"message":"failed"}}}}),
        json!({"method":STATUS_METHOD,"params":{"threadId":"another","name":"x","status":"failed"}}),
        json!({"method":STATUS_METHOD,"params":{"turnId":"old","name":"x","status":"failed"}}),
    ] {
        assert!(!startup.consume_status(&frame, "thread", Some("turn")));
    }
    assert_eq!(startup.take_warnings(1).count(), 0);
}

#[test]
fn test_bridge_failure_redacts_diagnostics_and_ready_clears_only_its_context() {
    let env = HashMap::from([("TEST_TOKEN".into(), "sensitive-test-value".into())]);
    let mut startup = McpStartup::new(1, &env);
    startup.prepare_bridge(Ok(Some(Map::new())));
    let failed = json!({"method":STATUS_METHOD,"params":{"turnId":"turn","name":"aipp","status":"failed",
        "failureReason":"unavailable sensitive-test-value"}});
    assert!(!startup.consume_status(&failed, "thread", None));
    assert!(startup.consume_status(&failed, "thread", Some("turn")));
    let warning = startup.take_warnings(1).next().unwrap();
    assert_eq!(warning["bridge"], true);
    assert!(!warning.to_string().contains("sensitive-test-value"));
    let original = super::super::codex_application_context("保留原指令");
    let mut context = original.clone();
    startup.update_context(&mut context);
    assert!(context.contains_key(CONTEXT_KEY));
    let ready = json!({"method":STATUS_METHOD,"params":{"name":"aipp","status":"ready"}});
    assert!(startup.consume_status(&ready, "thread", None));
    startup.update_context(&mut context);
    assert_eq!(context, original);
}

#[test]
fn test_bridge_preparation_failure_omits_overrides_and_warns_once() {
    let mut startup = McpStartup::new(1, &HashMap::new());
    assert!(startup.prepare_bridge(Err("代理不可用".into())).is_none());
    let ready = json!({"method":STATUS_METHOD,"params":{"name":"aipp","status":"ready"}});
    assert!(startup.consume_status(&ready, "thread", None));
    let warning = startup.take_warnings(1).next().unwrap();
    assert_eq!(warning["bridge"], true);
    assert_eq!(warning["aggregatedOutput"], "代理不可用");
    assert_eq!(startup.take_warnings(2).count(), 0);
}
