use super::*;
use serde_json::json;

#[test]
fn test_scheduled_storage_failure_reaches_model_with_original_call_and_status() {
    use crate::api::ai::conversation::{build_chat_request_from_messages, ToolCallStrategy};
    let call = json!({"server_name":"Agent","tool_name":"call_mcp_tool","llm_call_id":"one","parameters":"{}"});
    for success in [true, false] {
        let output = if success { "已写入 3 条" } else { "请求已拒绝" };
        let mut text = format!("Tool execution completed:\n\nTool Call ID: one\nResult:\n{output}");
        let warning = prepare_tool_feedback(&mut text, ResultStorage::MessageFailed, success, None).unwrap();
        assert!(warning.contains(if success { "执行成功" } else { "调用未成功" }));
        let history = vec![
            ("user".into(), "执行任务".into(), vec![]),
            ("response".into(), format!("<!-- MCP_TOOL_CALL:{call} -->"), vec![]),
            ("tool_result".into(), text, vec![]),
        ];
        let request = build_chat_request_from_messages(&history, ToolCallStrategy::Native, None).chat_request;
        let genai::chat::ContentPart::ToolResponse(reply) = &request.messages[2].content.parts()[0] else { panic!() };
        assert_eq!(reply.call_id, "one");
        assert!(reply.content.contains("未能保存到会话"));
        assert!(reply.content.ends_with(output));
        assert!(!reply.content.contains("aipp://"));
    }
}

#[test]
fn test_scheduled_storage_failure_only_references_saved_text() {
    let mut window = ResultWindow::default();
    let original = format!("Tool Call ID: one\nResult:\n开头{}结尾", "文".repeat(9000));
    let mut lost = original.clone();
    prepare_tool_feedback(&mut lost, ResultStorage::MessageFailed, true, Some(&mut window)).unwrap();
    assert!(lost.contains("无法回读全文") && !lost.contains("aipp://"));
    assert!(lost.contains("开头") && lost.ends_with("结尾") && lost.chars().count() < 4500);
    let mut history = vec![("tool_result".into(), lost, vec![])];
    assert!(!window.trim(&mut history));

    let mut partial = original.clone();
    prepare_tool_feedback(&mut partial, ResultStorage::ImagesFailed(17), true, Some(&mut window)).unwrap();
    assert!(partial.contains("图片附件保存失败") && partial.contains("aipp://tool-output/17"));
    let mut complete = original.clone();
    assert!(prepare_tool_feedback(&mut complete, ResultStorage::Saved(18), true, None).is_none());
    assert_eq!(complete, original);
}

#[test]
fn test_scheduled_model_errors_distinguish_context_and_transient_failures() {
    assert!(context_overflow("400 Bad Request: context_length_exceeded"));
    assert!(context_overflow("Maximum context length is 32768 tokens"));
    assert!(!context_overflow("connection reset by peer"));
    for status in [400, 401, 403, 413, 422] {
        assert!(permanent_request_error(Some(status)));
    }
    for status in [408, 429, 500, 502, 503, 504] {
        assert!(!permanent_request_error(Some(status)));
    }
}

fn fixture() -> MCPDatabase {
    let db = MCPDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    db.conn.execute_batch(
        r#"
        INSERT INTO mcp_server(id, name, command, transport_type, is_enabled, is_builtin)
        VALUES (1, 'Agent 工具', 'aipp:agent', 'stdio', 1, 1),
               (2, '搜索工具', NULL, 'http', 1, 0);
        INSERT INTO mcp_server_tool(id, server_id, tool_name, is_enabled, parameters)
        VALUES (10, 1, 'call_mcp_tool', 1, '{}'),
               (11, 1, 'load_mcp_tool', 1, '{}'),
               (20, 2, 'search_web', 1, '{"type":"object"}');
        "#,
    ).unwrap();
    db.rebuild_dynamic_mcp_catalog_force().unwrap();
    db
}

fn search() -> ToolInvocation {
    let mapping = ToolNameMapping::from([(
        "Agent__call_mcp_tool".to_string(), ("Agent 工具".to_string(), "call_mcp_tool".to_string()),
    )]);
    let call = ToolCall {
        call_id: "news".into(),
        fn_name: "Agent__call_mcp_tool".into(),
        fn_arguments: json!({"server_name":"搜索工具","tool_name":"search_web","parameters":{"query":"今日要闻"}}),
        thought_signatures: None,
    };
    ToolInvocation::from_call(&call, &mapping)
}

#[test]
fn loaded_search_is_recorded_for_review_and_replayed_as_the_original_call() {
    let db = fixture();
    let access = Restrictions::default();
    let call = search();
    let load = crate::mcp::builtin_mcp::execute_dynamic_mcp_tool_with_db(
        &db, &access, &Default::default(), &Default::default(), "load_mcp_tool",
        &json!({"names":["搜索工具::search_web"]}), Some(7),
    ).unwrap();
    assert_eq!(load["isError"], false);
    let target = call.resolve_dynamic(&db, 7, &access).unwrap().unwrap();
    let (server, tool, params) = call.record_fields(Some(&target));
    let record = db.create_mcp_tool_call_with_llm_id(
        7, Some(4), target.server.id, server, tool, params, Some("news"), Some(4),
    ).unwrap();
    let reviewed = db.get_mcp_tool_call(record.id).unwrap();
    assert_eq!(reviewed.server_name, "搜索工具");
    assert_eq!(reviewed.tool_name, "search_web");
    assert_eq!(reviewed.parameters, r#"{"query":"今日要闻"}"#);
    ToolInvocation::verify_record(&target, Some(&target), &reviewed).unwrap();

    let hint = call.hint(Some(&target), Some(record.id), "news", None);
    assert!(hint.contains(&format!(r#""call_id":{}"#, record.id)));
    assert!(hint.contains(r#""display_tool_name":"search_web""#));
    let replay = crate::api::ai::conversation::reconstruct_assistant_with_tool_calls_from_content(&hint).unwrap();
    let calls = replay.content.tool_calls();
    assert_eq!(calls[0].fn_name, "Agent__call_mcp_tool");
    assert_eq!(calls[0].call_id, "news");
    assert_eq!(calls[0].fn_arguments["parameters"]["query"], "今日要闻");

    let mut changed = call.resolve_dynamic(&db, 7, &access).unwrap().unwrap();
    changed.server.url = Some("https://changed.invalid".into());
    assert!(ToolInvocation::verify_record(&target, Some(&changed), &reviewed).is_err());
    let mut changed_record = reviewed;
    changed_record.parameters = "{}".into();
    assert!(ToolInvocation::verify_record(&target, Some(&target), &changed_record).is_err());
    db.update_mcp_server_tool(20, false, false).unwrap();
    assert!(matches!(call.resolve_dynamic(&db, 7, &access), Err(e) if e.contains("已禁用")));
}

#[test]
fn other_sessions_load_and_malformed_arguments_cannot_reach_dispatch() {
    let db = fixture();
    let access = Restrictions::default();
    let mut call = search();
    db.upsert_conversation_loaded_tool(8, 20, None).unwrap();
    let reason = call.resolve_dynamic(&db, 7, &access).err().unwrap();
    assert!(reason.contains("尚未加载"));
    let hint = call.hint(None, None, "news", Some(&reason));
    assert!(!hint.contains(r#""call_id":"#));
    assert!(hint.contains(r#""llm_call_id":"news""#));
    assert!(hint.contains(r#""status":"failed""#));
    call.parameters = json!({"server_name":"搜索工具","tool_name":"search_web","parameters":[]}).to_string();
    assert!(matches!(call.resolve_dynamic(&db, 8, &access), Err(e) if e.contains("parameters 对象")));
}

#[test]
fn third_party_call_mcp_tool_is_not_an_agent_wrapper() {
    let db = fixture();
    let mut call = search();
    call.server_name = "搜索工具".into();
    db.upsert_mcp_server_tool(2, "call_mcp_tool", None, Some("{}")).unwrap();
    assert!(call.resolve_dynamic(&db, 7, &Restrictions::default()).unwrap().is_none());
    assert_eq!(call.record_fields(None).1, "call_mcp_tool");
}

#[test]
fn alternating_load_and_failed_search_triggers_guard_but_real_success_resets_it() {
    let mut guard = LoopStuckDetector::default();
    let load = [("Agent 工具".into(), "load_mcp_tool".into(), "{}".into())];
    let search = [("搜索工具".into(), "search_web".into(), "{}".into())];
    for _ in 0..ALL_FAILED_NUDGE_STREAK - 1 {
        assert_eq!(guard.observe(&load, 0, 0), LoopGuardAction::Continue);
        assert_eq!(guard.observe(&search, 0, 1), LoopGuardAction::Continue);
    }
    assert_eq!(guard.observe(&search, 1, 0), LoopGuardAction::Continue);
    for i in 1..=ALL_FAILED_BREAK_STREAK {
        assert_eq!(guard.observe(&load, 0, 0), LoopGuardAction::Continue);
        let action = guard.observe(&search, 0, 1);
        match i {
            ALL_FAILED_NUDGE_STREAK => assert!(matches!(action, LoopGuardAction::Nudge(_))),
            ALL_FAILED_BREAK_STREAK => assert!(matches!(action, LoopGuardAction::Break(_))),
            _ => assert_eq!(action, LoopGuardAction::Continue),
        }
    }
}
