use super::*;

fn mapping() -> ToolNameMapping {
    [("test__query".into(), ("test".into(), "query".into()))].into()
}

fn call() -> ToolCall {
    ToolCall {
        call_id: "private-id".into(),
        fn_name: "test__query".into(),
        fn_arguments: json!({"token":"private-argument"}),
        thought_signatures: None,
    }
}

const XML: &str = "<mcp_tool_call><server_name>test</server_name><tool_name>query</tool_name><parameters>{\"source\":\"xml\"}</parameters></mcp_tool_call>";

#[test]
fn xml_always_wins_over_unsolicited_native_calls() {
    for chunks in [0, 2] {
        let mut body = XML.to_owned();
        let mut calls = vec![call()];
        let check = ReplyCheck::inspect(&mut body, &mut calls, &mapping(), ReplyMode::Xml, chunks);
        assert!(calls.is_empty());
        assert!(check.failure.is_none());
        assert_eq!(body, XML);
        assert_eq!(check.metadata["unexpected_native_call"]["xml_preferred"], true);
        assert!(!check.into_metadata().unwrap().contains("private"));
    }
}

#[test]
fn malformed_xml_does_not_authorize_a_native_call_or_suppress_correction() {
    for mode in [ReplyMode::Xml, ReplyMode::Correcting] {
        let mut body = XML.replace(r#"{"source":"xml"}"#, "{broken}");
        let mut calls = vec![call()];
        let check = ReplyCheck::inspect(&mut body, &mut calls, &mapping(), mode, 0);
        assert!(calls.is_empty());
        let expected = if mode == ReplyMode::Correcting { ReplyFailure::RepeatedNative } else { ReplyFailure::UnexpectedNative };
        assert_eq!(check.failure, Some(expected));
        assert!(check.metadata["prompt_tool_error_response"].as_str().unwrap().contains("{broken}"));
        assert!(!body.contains("<mcp_tool_call>"));
        assert_eq!(body.contains("停止纠错"), mode == ReplyMode::Correcting);
    }
    let prompt = ReplyFailure::UnexpectedNative.correction_prompt().unwrap();
    assert!(prompt.contains("XML") && prompt.contains("未执行") && prompt.contains("parameters"));
}

#[test]
fn stream_chunk_alone_is_sufficient_but_usage_alone_is_not() {
    let mut text = String::new();
    let mut calls = Vec::new();
    let mut empty = ReplyCheck::inspect(&mut text, &mut calls, &mapping(), ReplyMode::Xml, 0);
    assert!(empty.needs_diagnostics(true));
    assert!(empty.failure.is_none());
    let usage = Usage { completion_tokens:Some(174), ..Default::default() };
    empty.diagnose(Some(&StopReason::from("tool_calls".to_owned())), Some(&usage), Value::Null);
    assert_eq!(empty.metadata["reply_diagnostic"]["usage"]["completion_tokens"], 174);
    assert!(empty.failure.is_none());
    let rejected = ReplyCheck::inspect(&mut text, &mut calls, &mapping(), ReplyMode::Xml, 2);
    assert_eq!(rejected.failure, Some(ReplyFailure::UnexpectedNative));
    assert!(calls.is_empty());
}

#[test]
fn native_mode_and_plain_responses_keep_normal_behavior() {
    let mut calls = vec![call()];
    let mut text = "准备查询".to_owned();
    let check = ReplyCheck::inspect(&mut text, &mut calls, &mapping(), ReplyMode::Native, 1);
    assert_eq!(calls.len(), 1);
    assert!(!check.needs_diagnostics(false));
    assert_eq!(text, "准备查询");
    let disabled = ReplyCheck::inspect(&mut text, &mut calls, &Default::default(), ReplyMode::Xml, 0);
    assert!(calls.is_empty());
    assert_eq!(disabled.failure, Some(ReplyFailure::NoTools));
    let clean = ReplyCheck::inspect(&mut text, &mut calls, &mapping(), ReplyMode::Xml, 0);
    assert!(clean.into_metadata().is_none());
}

#[test]
fn rejected_non_stream_reply_is_local_and_only_corrected_xml_reaches_the_gate() {
    use crate::api::ai::conversation::{build_message_list_with_metadata_from_db, BranchSelection};
    use crate::api::ai::unattended_loop::save_round_response;
    use crate::db::conversation_db::ConversationDatabase;
    use genai::chat::{ChatResponse, ContentPart, MessageContent};

    let (db, conn) = ConversationDatabase::shared_in_memory();
    db.create_tables().unwrap();
    conn.execute("INSERT INTO conversation(name,conversation_kind) VALUES ('test','scheduled_run')", []).unwrap();
    let id = conn.last_insert_rowid();
    let model = genai::ModelIden::new(genai::adapter::AdapterKind::OpenAI, "test");
    let mut response = ChatResponse {
        content: MessageContent::from_parts(vec![ContentPart::ToolCall(call())]),
        reasoning_content: None, usage: Default::default(), model_iden: model.clone(),
        provider_model_iden: model, stop_reason: Some(StopReason::ToolCall("tool_calls".into())),
        response_headers: None, response_id: None,
        captured_raw_body: Some(json!({"choices":[{"message":{"tool_calls":[
            {"function":{"name":"test__query","arguments":"private-argument"}}
        ]}}]})),
    };
    let save = |response: &ChatResponse, mode| {
        save_round_response(&db, id, response, 1, "test", "group", &mapping(), mode)
    };
    let failure = save(&response, ReplyMode::Xml).err().unwrap();
    assert_eq!(failure, ReplyFailure::UnexpectedNative);
    assert!(failure.correction_prompt().unwrap().contains("未执行"));
    let rows = db.message_repo().unwrap().list_by_conversation_id(id).unwrap();
    assert_eq!(rows.len(), 1);
    let notice = &rows[0].0;
    assert!(notice.content.contains("未执行"));
    assert!(notice.tool_calls_json.is_none());
    let metadata = notice.metadata_json.as_deref().unwrap();
    assert!(metadata.contains("unexpected_native_call") && metadata.contains("reply_diagnostic"));
    assert!(!metadata.contains("private"));
    let (history, _) = build_message_list_with_metadata_from_db(&rows, BranchSelection::LatestBranch);
    assert!(history.is_empty());

    response.content = MessageContent::from_parts(vec![ContentPart::Text(XML.into()), ContentPart::ToolCall(call())]);
    let saved = save(&response, ReplyMode::Correcting).unwrap();
    assert_eq!(saved.tool_calls.len(), 1);
    assert_eq!(saved.tool_calls[0].fn_arguments, json!({"source":"xml"}));
    let metadata: Value = serde_json::from_str(saved.message.metadata_json.as_deref().unwrap()).unwrap();
    assert_eq!(metadata["tool_format_retry"], true);
    assert_eq!(metadata["unexpected_native_call"]["xml_preferred"], true);
    assert!(metadata.get("local_reply_notice").is_none());
}

#[test]
fn diagnostics_mask_fragments_and_keep_tail_and_finish_reason() {
    let mut tail = FrameTail::default();
    for _ in 0..515 { tail.push("not json"); }
    tail.push(r#"{"choices":[{"delta":{"reasoning_content":"private","tool_calls":[{"id":"private","function":{"arguments":"{\"token\":\"private"}}]}}],"extra":"private"}"#);
    tail.push(r#"{"choices":[{"delta":{"tool_calls":[{"function":{"arguments":"private\"}"}}]},"finish_reason":"tool_calls"}]}"#);
    tail.push("[DONE]");
    let raw = tail.diagnostic();
    assert!(!raw.to_string().contains("private"));
    assert_eq!(raw["omitted"], 6);
    assert_eq!(raw["frames"][510]["choices"][0]["finish_reason"], "tool_calls");
    assert_eq!(raw["frames"][511], "[DONE]");
}

#[tokio::test]
async fn real_openai_stream_without_declared_tools_is_rejected_and_diagnosed() {
    use futures::StreamExt;
    use genai::chat::ChatStreamEvent;
    use genai::resolver::{AuthData, Endpoint};
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let _ = crate::utils::test_http::read_request(&mut socket).await;
        let data = [
            json!({"choices":[{"delta":{"reasoning_content":"private-thought"}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"id":"c","index":0,"type":"function","function":{"name":"test__query","arguments":"{\"query\":"}}]}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"private-argument\"}"}}]},"finish_reason":"tool_calls"}],
                "usage":{"prompt_tokens":20,"completion_tokens":174,"total_tokens":194,"completion_tokens_details":{"reasoning_tokens":76}}}),
        ];
        let mut body = data.iter().map(|frame| format!("data: {frame}\n\n")).collect::<String>();
        body.push_str("data: [DONE]\n\n");
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
    });
    let target = genai::ServiceTarget {
        model: genai::ModelIden::new(genai::adapter::AdapterKind::OpenAI, "test-model"),
        endpoint: Endpoint::from_owned(format!("http://{addr}/v1/")),
        auth: AuthData::from_single("test-key"),
    };
    let client = genai::Client::builder().build().unwrap();
    let req = ChatRequest::from_user("test");
    assert!(!native_enabled(&req));
    let (options, frames) = FrameTail::attach(ChatOptions::default().with_stream_accumulation(true));
    let (options, _) = crate::api::opencode_go::capture_billing(options);
    let mut stream = client.exec_chat_stream(target, req, Some(&options)).await.unwrap().stream;
    let mut chunks = 0;
    let mut end = None;
    while let Some(event) = stream.next().await {
        match event.unwrap() {
            ChatStreamEvent::ToolCallChunk(_) => chunks += 1,
            ChatStreamEvent::End(data) => end = Some(data),
            _ => {}
        }
    }
    server.await.unwrap();
    let end = end.unwrap();
    let mut calls: Vec<_> = end.captured_content.unwrap().tool_calls().into_iter().cloned().collect();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].fn_arguments["query"], "private-argument");
    let mut check = ReplyCheck::inspect(&mut String::new(), &mut calls, &mapping(), ReplyMode::Xml, chunks);
    assert_eq!(chunks, 2);
    assert!(calls.is_empty());
    check.diagnose(end.captured_stop_reason.as_ref(), end.captured_usage.as_ref(), frames.lock().unwrap().diagnostic());
    assert_eq!(check.metadata["reply_diagnostic"]["stop_reason"], "tool_calls");
    assert_eq!(check.metadata["reply_diagnostic"]["usage"]["completion_tokens_details"]["reasoning_tokens"], 76);
    assert!(check.metadata["reply_diagnostic"]["redacted_response"]["frames"].as_array().unwrap().len() >= 3);
    assert!(!check.into_metadata().unwrap().contains("private"));
}
