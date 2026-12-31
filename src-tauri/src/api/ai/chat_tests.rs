use super::{prepare_empty_model_reply, EMPTY_MODEL_REPLY_NOTICE, REASONING_ONLY_MODEL_REPLY_NOTICE};

#[allow(dead_code)]
#[path = "../../db/tests/test_helpers.rs"]
mod reasoning_fixture;

#[test]
fn test_completed_reasoning_non_stream_preserves_response_and_usage() {
    use crate::db::conversation_db::Repository;
    let (repo, conversation) = reasoning_fixture::create_message_test_db();
    let mut response = reasoning_fixture::create_test_message(
        conversation, "response", "<!-- MCP_TOOL_CALL:{} -->", None, Some("round".into()),
    );
    response.parent_group_id = Some("parent".into());
    let thought = super::completed_reasoning_message(
        conversation, 1, "test-model", "round", response.parent_group_id.as_deref(),
        response.created_time, Some("  先核对资料  "),
    ).unwrap();
    let saved = repo.create(&thought).unwrap();
    let answer = repo.create(&response).unwrap();
    let rows = repo.list_by_conversation_id(conversation).unwrap();
    assert_eq!(rows.len(), 2);
    let first = &rows[0].0;
    assert_eq!(first.id, saved.id);
    assert_eq!(first.message_type, "reasoning");
    assert_eq!(first.content, "  先核对资料  ");
    assert_eq!(first.generation_group_id, answer.generation_group_id);
    assert_eq!(first.parent_group_id, answer.parent_group_id);
    assert!(first.finish_time.is_some());
    assert_eq!((first.token_count, first.input_token_count, first.output_token_count), (0, 0, 0));
    assert_eq!(rows[1].0.content, response.content);
    assert_eq!(rows[1].0.token_count, response.token_count);
}

#[test]
fn test_completed_reasoning_stream_end_only_precedes_existing_tool_response() {
    use crate::db::conversation_db::Repository;
    let (repo, conversation) = reasoning_fixture::create_message_test_db();
    let response = reasoning_fixture::create_test_message(
        conversation, "response", "tool", None, Some("round".into()),
    );
    repo.create(&response).unwrap();
    let fallback = |captured, streamed| super::terminal_reasoning(captured, streamed, false);
    assert_eq!(fallback(Some("摘要"), None), Some("摘要"));
    assert_eq!(fallback(Some("摘要"), Some(42)), None);
    assert_eq!(super::terminal_reasoning(Some("摘要"), None, true), None);
    for empty in [None, Some(""), Some(" \n ")] {
        assert!(super::completed_reasoning_message(
            conversation, 1, "m", "round", None, response.created_time, empty,
        ).is_none());
    }
    let thought = super::completed_reasoning_message(
        conversation, 1, "m", "round", None, response.created_time, fallback(Some("摘要"), None),
    ).unwrap();
    repo.create(&thought).unwrap();
    let rows = repo.list_by_conversation_id(conversation).unwrap();
    assert_eq!(rows[0].0.content, "摘要");
    assert_eq!(rows[1].0.content, "tool");
}

#[tokio::test]
async fn test_completed_reasoning_responses_tool_round_trip_with_and_without_streaming() {
    use crate::api::ai::conversation::{build_chat_messages, build_message_list_from_db, BranchSelection};
    use crate::db::conversation_db::Repository;
    use futures::StreamExt;
    use genai::chat::{ChatOptions, ChatRequest, ChatStreamEvent};
    use genai::resolver::{AuthData, Endpoint};
    use serde_json::json;
    use tokio::io::AsyncWriteExt;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let response = json!({
            "id":"resp_1", "status":"completed", "model":"gpt-5",
            "output":[
                {"type":"reasoning", "id":"rs_1", "encrypted_content":"signature",
                 "summary":[{"type":"summary_text", "text":"核对资料"}]},
                {"type":"function_call", "id":"fc_1", "call_id":"call_1", "name":"test__search", "arguments":"{}"}
            ]
        });
        let end = json!({"type":"response.completed", "response":response});
        for (mime, body) in [
            ("application/json", response.to_string()),
            ("text/event-stream", format!("data: {end}\n\n")),
        ] {
            let (mut socket, _) = listener.accept().await.unwrap();
            crate::utils::test_http::read_request(&mut socket).await;
            let headers = format!("HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            socket.write_all(headers.as_bytes()).await.unwrap();
            socket.write_all(body.as_bytes()).await.unwrap();
        }
    });
    let target = genai::ServiceTarget {
        model: genai::ModelIden::new(genai::adapter::AdapterKind::OpenAIResp, "gpt-5"),
        endpoint: Endpoint::from_owned(format!("http://{addr}/v1/")),
        auth: AuthData::from_single("test-key"),
    };
    let client = genai::Client::builder().build().unwrap();
    let options = ChatOptions::default().with_include_reasoning(true).with_stream_accumulation(true);
    let request = ChatRequest::from_user("test").with_tools(vec![genai::chat::Tool::new("test__search")]);
    let full = client.exec_chat(target.clone(), request.clone(), Some(&options)).await.unwrap();
    assert_eq!(full.tool_calls()[0].call_id, "call_1");
    let mut stream = client.exec_chat_stream(target, request, Some(&options)).await.unwrap().stream;
    let mut end = None;
    while let Some(event) = stream.next().await {
        match event.unwrap() {
            ChatStreamEvent::ReasoningChunk(_) => panic!("fixture has no reasoning deltas"),
            ChatStreamEvent::End(frame) => { end = Some(frame); break; }
            _ => {}
        }
    }
    server.await.unwrap();
    let end = end.unwrap();
    assert_eq!(end.captured_tool_calls().unwrap()[0].call_id, "call_1");
    let summary = super::terminal_reasoning(end.captured_reasoning_content.as_deref(), None, false);
    for captured in [full.reasoning_content.as_deref(), summary] {
        let (repo, conversation) = reasoning_fixture::create_message_test_db();
        let marker = r#"<!-- MCP_TOOL_CALL: {"server_name":"test","tool_name":"search","parameters":"{}","call_id":1,"llm_call_id":"call_1"} -->"#;
        let response = reasoning_fixture::create_test_message(conversation, "response", marker, None, Some("round".into()));
        let thought = super::completed_reasoning_message(
            conversation, 1, "gpt-5", "round", None, response.created_time, captured,
        ).unwrap();
        repo.create(&thought).unwrap();
        repo.create(&response).unwrap();
        let rows = repo.list_by_conversation_id(conversation).unwrap();
        let history = build_message_list_from_db(&rows, BranchSelection::LatestBranch);
        let replay = build_chat_messages(&history);
        assert_eq!(replay.len(), 1);
        assert_eq!(replay[0].content.joined_reasoning_content().as_deref(), Some("核对资料"));
        assert_eq!(replay[0].content.tool_calls()[0].call_id, "call_1");
    }
}

#[tokio::test]
async fn tool_format_correction_is_bounded_in_prompt_mode() {
    use super::{can_correct_tool_format, ChatRequest, ToolNameMapping, CORRECTING_TOOL_FORMAT};
    let request = ChatRequest::new(Vec::new());
    let mapping: ToolNameMapping = [("admin__catalog".into(), ("SuperAdmin".into(), "superadmin_catalog".into()))].into();
    assert!(!can_correct_tool_format(&request, &ToolNameMapping::new()));
    assert!(can_correct_tool_format(&request, &mapping));
    CORRECTING_TOOL_FORMAT.scope((), async {
        assert!(!can_correct_tool_format(&request, &mapping));
    }).await;
    assert!(can_correct_tool_format(&request, &mapping));
    assert!(!can_correct_tool_format(&request.with_tools(vec![genai::chat::Tool::new("query")]), &mapping));
}

#[test]
fn test_tool_response_finishes_even_when_last_text_was_reasoning() {
    use super::{pending_stream_ends, OutputType};
    let start = chrono::Utc::now();
    let reasoning = Some((42, start));
    let tool_response = Some((43, start));
    assert_eq!(pending_stream_ends(OutputType::Reasoning, reasoning, tool_response),
        vec![("reasoning", 42, start), ("response", 43, start)]);
    assert_eq!(pending_stream_ends(OutputType::Reasoning, reasoning, None),
        vec![("reasoning", 42, start)]);
    // A transition to text already closed the reasoning row.
    assert_eq!(pending_stream_ends(OutputType::Response, reasoning, tool_response),
        vec![("response", 43, start)]);
    assert!(pending_stream_ends(OutputType::None, None, tool_response).is_empty());
}

#[test]
fn test_http_diagnostics_reject_header_urls_and_surface_bad_request() {
    let message = "Unsupported parameter: 'temperature' is not supported with this model.";
    let body = serde_json::json!({"error": {"message": message, "param": "temperature"}});
    let error = format!("Stream processing failed: HTTP error.\nStatus: 400 Bad Request\nBody: {body}; transport: Internal(...) headers: {{\"server\": \"cloudflare\", \"report-to\": \"https://telemetry.example/report/503\"}}");
    let details = super::extract_http_details_from_anyhow(&anyhow::anyhow!(error.clone()));
    assert_eq!(details.status_code, Some(400));
    assert_eq!(details.endpoint, None);
    let friendly = super::friendly_http_error(&details, &error);
    assert!(friendly.contains(message));
    let payload = super::build_rich_error_payload_with_http_details(
        friendly, None, None, "stream", Some(1), error, Some(details),
    );
    let payload: serde_json::Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(payload["suggestions"], serde_json::json!(["检查 Base URL / 模型配置与请求参数格式"]));
}

#[test]
fn test_http_diagnostics_show_request_url_without_credentials() {
    let mut details = super::HttpErrorDetails::default();
    super::parse_status_from_string(
        "Cause: error sending request for url (http://user:secret@localhost:4000/v1/responses?key=secret)",
        &mut details,
    );
    assert_eq!(details.endpoint.as_deref(), Some("http://localhost:4000/v1/responses"));
    assert_eq!(details.status_code, None);
}

#[test]
fn test_empty_reply_classifies_bodyless_success_and_preserves_metadata() {
    for (reasoning, expected, kind) in [
        ("", EMPTY_MODEL_REPLY_NOTICE, "empty_model_reply"),
        ("  \n", EMPTY_MODEL_REPLY_NOTICE, "empty_model_reply"),
        ("先想一想", REASONING_ONLY_MODEL_REPLY_NOTICE, "reasoning_only_model_reply"),
    ] {
        let mut content = " \n".to_string();
        let metadata = prepare_empty_model_reply(
            &mut content, reasoning, 0, 0, Some(r#"{"response_id":"r1","stream_retry":{"attempt":1}}"#.into()),
        ).unwrap();
        assert_eq!(content, expected);
        let metadata: serde_json::Value = serde_json::from_str(&metadata).unwrap();
        assert_eq!(metadata["local_reply_notice"]["source"], "aipp");
        assert_eq!(metadata["local_reply_notice"]["kind"], kind);
        assert_eq!(metadata["response_id"], "r1");
        assert_eq!(metadata["stream_retry"]["attempt"], 1);
    }
}

#[test]
fn test_empty_reply_preserves_real_text_tools_and_binary_output() {
    for (body, tools, binaries) in [
        ("answer", 0, 0),
        (EMPTY_MODEL_REPLY_NOTICE, 0, 0),
        (REASONING_ONLY_MODEL_REPLY_NOTICE, 0, 0),
        ("", 1, 0),
        ("", 0, 1),
    ] {
        let mut content = body.to_string();
        let metadata = prepare_empty_model_reply(&mut content, "thinking", tools, binaries, None);
        assert_eq!(content, body);
        assert!(metadata.is_none());
    }
}
