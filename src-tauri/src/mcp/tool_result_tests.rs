use super::*;
use serde_json::json;
use crate::mcp::builtin_mcp::operation::types::ReadUnit;

fn body(response: ReadFileResponse) -> String {
    let ReadFileResponse::Text { content, .. } = response else { panic!("expected text") };
    content
}

fn request(args: serde_json::Value) -> ReadFileRequest {
    let mut args = args;
    args["file_path"] = json!("aipp://tool-output/1");
    serde_json::from_value(args).unwrap()
}

#[test]
fn test_scheduled_read_file_returns_real_lines_and_checks_addresses() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE message(id INTEGER PRIMARY KEY, conversation_id INTEGER, message_type TEXT, content TEXT)").unwrap();
    let raw = json!([{"type":"text","text":"始\n中\n终\n"}]);
    db.execute("INSERT INTO message VALUES(1,7,'tool_result',?1)", [format!("Tool Call ID: abc\nResult:\n{raw}")]).unwrap();
    for (params, expected) in [
        (json!({"limit":2}), "始\n中\n"),
        (json!({"offset":-2}), "中\n终\n"),
        (json!({"offset":-2,"limit":1}), "中\n"),
        (json!({"offset":-1}), "终\n"),
        (json!({"offset":2,"limit":1}), "中\n"),
        (json!({"offset":-10}), "始\n中\n终\n"),
    ] {
        let response = read_page(&db, 7, &request(params)).unwrap();
        assert_eq!(body(response), expected);
    }
    for path in ["aipp://tool-output/2", "aipp://tool-output/0", "aipp://tool-output/../1",
        "aipp://tool-output/1?cid=7", "aipp://file/1", "/tmp/1"] {
        let req = ReadFileRequest { file_path: path.into(), ..Default::default() };
        assert!(read_page(&db, 7, &req).is_err());
    }
    assert!(read_page(&db, 7, &request(json!({"limit":0}))).is_err());
    let result = read_page(&db, 7, &request(json!({"query":"中","limit":1}))).unwrap();
    assert_eq!(body(result), "中\n");
    assert!(read_page(&db, 7, &request(json!({"query":""}))).is_err());
}

#[test]
fn test_scheduled_read_file_and_local_text_share_pagination_and_search() {
    use crate::mcp::builtin_mcp::operation::file_ops::FileOperations;
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE message(id INTEGER PRIMARY KEY, conversation_id INTEGER, message_type TEXT, content TEXT)").unwrap();
    let text = format!("首🔎\r\n{}🔎中间\n最后", "长".repeat(8001));
    db.execute("INSERT INTO message VALUES(1,7,'tool_result',?1)", [format!("id\nResult:\n{text}")]).unwrap();
    let both = |args| {
        let mut req = request(args);
        let output = read_page(&db, 7, &req).unwrap();
        req.file_path = "local.txt".into();
        let local = FileOperations::read_contents(std::io::Cursor::new(text.as_bytes()), &req).unwrap();
        let mut result = local.into_tool_result();
        result["metadata"]["file_path"] = json!("aipp://tool-output/1");
        assert_eq!(result, output.into_tool_result());
        result
    };

    let mut args = json!({});
    let mut joined = String::new();
    for _ in 0..3 {
        let result = both(args);
        let page = result["content"][0]["text"].as_str().unwrap();
        if result["metadata"]["has_more"] == false {
            joined.push_str(page);
            break;
        }
        let (body, _) = page.rsplit_once("\n[续读用").unwrap();
        assert_eq!(body.chars().count(), TEXT_PAGE_SIZE);
        joined.push_str(body);
        args = json!({"unit":result["metadata"]["next_unit"],"offset":result["metadata"]["next_offset"]});
    }
    assert_eq!(joined, text);
    let hit = both(json!({"query":"🔎","offset":2,"limit":1}));
    assert_eq!(hit["metadata"]["start_line"], 2);
    assert!(hit["content"][0]["text"].as_str().unwrap().starts_with("🔎中间\n"));
    let first = both(json!({"query":"🔎","limit":1}));
    assert!(first["content"][0]["text"].as_str().unwrap().starts_with("首🔎\r\n"));
    let miss = both(json!({"query":"🔎","offset":-1}));
    assert_eq!(miss["metadata"]["matched"], false);
    assert_eq!(both(json!({"unit":"char","offset":-2}))["content"][0]["text"], "最后");
    let exact = both(json!({"unit":"char","offset":2,"limit":3}));
    assert_eq!(exact["metadata"]["next_offset"], 5);
    let tail = both(json!({"unit":"char","offset":-4,"query":"后"}));
    assert_eq!(tail["content"][0]["text"], "后");
}

#[test]
fn test_scheduled_result_preview_preserves_middle_and_limits_reads_to_run() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE message(id INTEGER PRIMARY KEY, conversation_id INTEGER, message_type TEXT, content TEXT)").unwrap();
    let header = "Tool Call ID: abc\nResult:\n";
    let text = format!("开头{}🔎中间{}结尾", "长".repeat(1_000_000), "a".repeat(999_999));
    let saved = format!("{header}{text}");
    db.execute("INSERT INTO message VALUES(1,7,'tool_result',?1),(2,7,'user',?1)", [&saved]).unwrap();
    let mut preview = saved;
    let mut window = ResultWindow::default();
    window.prepare(&mut preview, 1);
    assert!(preview.starts_with(header) && preview.contains("read_file") && preview.contains("aipp://tool-output/1"));
    assert!(preview.contains("开头") && preview.ends_with("结尾"));
    assert!(!preview.contains("中间") && preview.chars().count() < EDGE * 2 + 200);
    assert!(preview.contains("offset=2001"));
    let search = request(json!({"query":"🔎","unit":"char","limit":2}));
    let found = read_page(&db, 7, &search).unwrap();
    assert!(matches!(found, ReadFileResponse::Text { next: Some((ReadUnit::Char, 1000005)), .. }));
    assert_eq!(body(found), "🔎中");
    let next = read_page(&db, 7, &request(json!({"unit":"char","offset":1000005,"limit":9000}))).unwrap();
    let page = body(next);
    assert!(page.starts_with('间'));
    assert_eq!(page.chars().count(), TEXT_PAGE_SIZE);
    assert!(read_page(&db, 8, &search).is_err());
    assert!(body(read_page(&db, 7, &request(json!({"unit":"char","offset":20000000}))).unwrap()).is_empty());
    let last = read_page(&db, 7, &request(json!({"offset":-1}))).unwrap();
    assert!(matches!(last, ReadFileResponse::Text { next: Some((ReadUnit::Char, 4001)), .. }));
    assert!(body(last).starts_with("开头"));
}

#[test]
fn test_tool_result_threshold_and_disabled_reader() {
    use crate::api::assistant_api::{MCPServerWithTools, MCPToolInfo};
    let mut info = crate::mcp::MCPInfoForAssistant {
        enabled_servers: vec![MCPServerWithTools {
            id: 1, name: "操作".into(), command: Some("aipp:operation".into()),
            summary: String::new(), is_enabled: true,
            tools: vec![MCPToolInfo {
                id: 1, name: "read_file".into(), description: String::new(), parameters: "{}".into(),
                is_enabled: false, is_auto_run: false,
            }],
        }],
        use_native_toolcall: true, dynamic_loading_enabled: false,
    };
    assert!(!enabled(&info));
    info.enabled_servers[0].tools[0].is_enabled = true;
    assert!(enabled(&info));
    info.dynamic_loading_enabled = true;
    assert!(enabled(&info));
    info.enabled_servers[0].command = Some("external".into());
    assert!(!enabled(&info));
    info.enabled_servers.clear();
    assert!(!enabled(&info));

    let header = "Tool execution completed:\n\nTool Call ID: a\nResult:\n";
    let raw = format!("{header}{}", "甲".repeat(8000));
    let mut content = raw.clone();
    let mut window = ResultWindow::default();
    window.prepare(&mut content, 3);
    assert_eq!(content, raw);
    let mut large = format!("{header}{}{}{}", "始".repeat(2000), "中".repeat(4001), "终".repeat(2000));
    window.prepare(&mut large, 4);
    assert!(large.starts_with(header));
    assert!(large.contains("aipp://tool-output/4") && large.contains("offset=2001"));
    assert!(large.ends_with(&format!("{}\n…\n{}", "始".repeat(2000), "终".repeat(2000))));
    assert!(!large.contains("中中"));
}

#[test]
fn test_tool_result_chat_history_and_overflow_preserve_pairing() {
    use genai::chat::{ChatMessage, ToolResponse};
    let mut history: Vec<MessageTuple> = (1..=10).map(|id| {
        ("tool_result".into(), format!("Tool execution completed:\n\nTool Call ID: c{id}\nResult:\n{}", "x".repeat(6000)), vec![])
    }).collect();
    let saved = history.clone();
    let mut window = ResultWindow::default();
    window.history(&mut history, &(1..=10).collect::<Vec<_>>());
    assert!(history.iter().zip(&saved).all(|(a,b)| a.1 == b.1));
    let request = ChatRequest::new(vec![
        ChatMessage::user("用户原话"),
        ChatMessage::from(ToolResponse::new("c1", "x".repeat(6000))),
        ChatMessage::user(&history[1].1),
        ChatMessage::from(ToolResponse::new("other", "z".repeat(6000))),
        ChatMessage::user(history[1].1.replace("xxx", "abc")),
    ]);
    let smaller = window.reduced(&request).unwrap();
    let ContentPart::ToolResponse(reply) = &smaller.messages[1].content.parts()[0] else { panic!() };
    assert_eq!(reply.call_id, "c1");
    assert!(reply.content.contains("aipp://tool-output/1"));
    assert!(matches!(&smaller.messages[2].content.parts()[0], ContentPart::Text(s) if s.contains("aipp://tool-output/2")));
    assert!(matches!(&smaller.messages[3].content.parts()[0], ContentPart::ToolResponse(r) if r.content.len()==6000));
    assert!(matches!(&smaller.messages[4].content.parts()[0], ContentPart::Text(s) if s.ends_with("abc")));
    assert!(window.reduced(&smaller).is_none());
    assert!(ResultWindow::default().reduced(&request).is_none());
    assert!(window.trim(&mut history));
    assert!(!window.trim(&mut history));
    assert!(history[0].1.contains("aipp://tool-output/1"));
    assert!(saved[0].1.ends_with("xxx"));
}

#[test]
fn test_tool_result_native_call_replay_and_overflow_keep_latest_output() {
    use crate::api::ai::conversation::{build_chat_request_from_messages, ToolCallStrategy};
    let mut history: Vec<MessageTuple> = vec![("user".into(), "读取结果".into(), vec![])];
    for (id, body) in [("first", "长".repeat(8001)), ("last", "完成".into())] {
        let call = json!({"server_name":"Agent","tool_name":"call_mcp_tool","llm_call_id":id,"parameters":"{}"});
        history.push(("response".into(), format!("<!-- MCP_TOOL_CALL:{call} -->"), vec![]));
        history.push(("tool_result".into(), format!("Tool execution completed:\n\nTool Call ID: {id}\nResult:\n{body}"), vec![]));
    }
    let mut window = ResultWindow::default();
    window.history(&mut history, &[10,11,12,13,14]);
    for mode in [ToolCallStrategy::Native, ToolCallStrategy::NativeWithToolResponsePairing] {
        let built = build_chat_request_from_messages(&history, mode, None);
        let retry = window.reduced(&built.chat_request).unwrap();
        let replies: Vec<_> = retry.messages.iter().flat_map(|m| m.content.parts()).filter_map(|part| {
            if let ContentPart::ToolResponse(r) = part { Some(r) } else { None }
        }).collect();
        assert_eq!(replies.len(), 2);
        assert_eq!(replies[0].call_id, "first");
        assert!(replies[0].content.ends_with("aipp://tool-output/12。"));
        assert_eq!(replies[1].call_id, "last");
        assert_eq!(replies[1].content, "完成");
    }
}

#[test]
fn test_tool_result_real_xml_request_only_shortens_saved_results() {
    use crate::api::ai::conversation::{build_chat_request_from_messages, ToolCallStrategy};
    let header = "Tool execution completed:\n\nTool Call ID: c1\nResult:\n";
    let original = format!("{header}{}\r\n", "甲".repeat(9000));
    let mut history = vec![
        ("user".into(), original.clone(), vec![]),
        ("tool_result".into(), original.clone(), vec![]),
    ];
    let mut window = ResultWindow::default();
    window.history(&mut history, &[1, 2]);
    assert_eq!(history[0].1, original);
    assert!(history[1].1.contains("aipp://tool-output/2"));
    let built = build_chat_request_from_messages(&history, ToolCallStrategy::NonNative, None);
    let retry = window.reduced(&built.chat_request).unwrap();
    assert!(matches!(&retry.messages[0].content.parts()[0], ContentPart::Text(s) if s == original.trim_end()));
    assert!(matches!(&retry.messages[1].content.parts()[0], ContentPart::Text(s) if s.ends_with("aipp://tool-output/2。")));
    assert!(window.reduced(&retry).is_none());
}

#[test]
fn test_tool_result_only_builtin_virtual_reads_are_exempt() {
    use crate::mcp::tool_review::is_review_exempt_tool;
    let command = Some("aipp:operation");
    let params = r#"{"file_path":"aipp://tool-output/1"}"#;
    assert!(is_review_exempt_tool(true, command, "read_file", params));
    assert!(!is_review_exempt_tool(false, command, "read_file", params));
    assert!(!is_review_exempt_tool(true, command, "read_file", r#"{"file_path":"/tmp/local"}"#));
    assert!(!is_review_exempt_tool(true, command, "read_file", r#"{"file_path":"aipp://tool-output/1/.."}"#));
}
