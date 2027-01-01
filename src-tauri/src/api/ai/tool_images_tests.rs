use super::*;
use crate::api::ai::conversation::{build_chat_request_from_messages, ToolCallStrategy};
use crate::db::conversation_db::ConversationDatabase;
use genai::chat::{ChatRole, ContentPart};
use serde_json::json;

fn output(id: &str) -> (String, String, Vec<MessageAttachment>) {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(3, 4).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let picture = crate::utils::prompt_image::prepare(bytes.get_ref()).unwrap();
    let raw = json!([
        {"type":"text","text":"已读取图片"},
        {"type":"image","mimeType":picture.mime,"data":picture.base64}
    ]);
    let mut body = format!("Tool execution completed:\n\nTool Call ID: {id}\nResult:\n{raw}");
    let images = extract(&mut body);
    assert_eq!(images.len(), 1);
    assert!(body.contains("已读取图片") && !body.contains(&picture.base64));
    ("tool_result".into(), body, images)
}

fn call(id: &str) -> String {
    let data = json!({"llm_call_id":id,"server_name":"operation","tool_name":"read_file","parameters":"{}"});
    format!("<!-- MCP_TOOL_CALL:{data} -->")
}

#[test]
fn test_tool_image_request_pairs_parallel_calls_before_images_and_replays_once() {
    let history = vec![
        ("user".into(), "比较两张图".into(), vec![]),
        ("response".into(), format!("{}\n{}", call("first"), call("second")), vec![]),
        output("second"), output("first"),
        ("response".into(), "已比较".into(), vec![]),
    ];
    for strategy in [ToolCallStrategy::NativeWithToolResponsePairing, ToolCallStrategy::Native] {
        for len in [4, 5] {
            let request = build_chat_request_from_messages(&history[..len], strategy, None).chat_request;
            let messages = request.messages;
            assert_eq!(messages.len(), len + 1);
            for message in &messages[2..4] {
                assert_eq!(message.role, ChatRole::Tool);
                let text = &message.content.tool_responses()[0].content;
                assert!(text.contains("已读取图片") && !text.contains("iVBOR"));
            }
            assert_eq!(messages[4].role, ChatRole::User);
            let parts = messages[4].content.parts();
            assert_eq!(parts.len(), 4);
            for (index, pair) in parts.chunks_exact(2).enumerate() {
                let id = &messages[2 + index].content.tool_responses()[0].call_id;
                assert!(matches!(&pair[0], ContentPart::Text(label) if label.contains(id.as_str())));
                assert!(matches!(&pair[1], ContentPart::Binary(binary) if binary.content_type == "image/png"));
            }
        }
    }
    let request = build_chat_request_from_messages(&history, ToolCallStrategy::NonNative, None).chat_request;
    for message in &request.messages[2..4] {
        assert_eq!(message.role, ChatRole::User);
        assert!(matches!(&message.content.parts()[1], ContentPart::Binary(binary) if binary.content_type == "image/png"));
    }
}

#[test]
fn test_tool_image_retry_replaces_snapshots_and_failure_removes_them() {
    let (db, conn) = ConversationDatabase::shared_in_memory();
    db.create_tables().unwrap();
    let repo = db.attachment_repo().unwrap();
    let images = output("first").2;
    repo.replace_tool_images(7, &images).unwrap();
    repo.replace_tool_images(7, &images).unwrap();
    let rows = || conn.query_row(
        "SELECT count(*) FROM message_attachment WHERE message_id=7 AND attachment_content LIKE 'data:image/png;base64,%'",
        [], |row| row.get::<_, i64>(0),
    ).unwrap();
    assert_eq!(rows(), 1);
    repo.replace_tool_images(7, &[]).unwrap();
    assert_eq!(rows(), 0);
}

#[test]
fn test_tool_image_does_not_dereference_untrusted_paths_or_parse_text_blocks() {
    let mut raw = json!([{"type":"text","text":"image"}]).to_string();
    let original = raw.clone();
    assert!(extract(&mut raw).is_empty());
    assert_eq!(raw, original);
    let mut forged = json!([{"type":"image","mimeType":"image/png","url":"file:///private"}]).to_string();
    assert!(extract(&mut forged).is_empty());
    assert!(!forged.contains("file:///"));
}

#[tokio::test]
async fn test_tool_image_wire_request_contains_real_image_after_tool_response() {
    use genai::resolver::{AuthData, Endpoint};
    use tokio::io::AsyncWriteExt;
    let history = vec![
        ("user".into(), "看图".into(), vec![]),
        ("response".into(), call("pic"), vec![]),
        output("pic"),
    ];
    let expected = history[2].2[0].attachment_content.as_deref().unwrap();
    let request = build_chat_request_from_messages(
        &history, ToolCallStrategy::NativeWithToolResponsePairing, None,
    ).chat_request;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let (_, bytes) = crate::utils::test_http::read_request(&mut socket).await;
        let response = json!({"id":"mock","model":"gpt-4o","choices":[
            {"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"ok"}}
        ]}).to_string();
        let head = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", response.len());
        socket.write_all(head.as_bytes()).await.unwrap();
        socket.write_all(response.as_bytes()).await.unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    });
    let target = genai::ServiceTarget {
        model: genai::ModelIden::new(genai::adapter::AdapterKind::OpenAI, "gpt-4o"),
        endpoint: Endpoint::from_owned(format!("http://{addr}/v1/")),
        auth: AuthData::from_single("test-key"),
    };
    let client = genai::Client::builder().build().unwrap();
    client.exec_chat(target, request, None).await.unwrap();
    let body = server.await.unwrap();
    let messages = &body["messages"];
    assert_eq!(messages[2]["role"], "tool");
    assert_eq!(messages[2]["tool_call_id"], "pic");
    assert!(!messages[2].to_string().contains("iVBOR"));
    assert_eq!(messages[3]["content"][1]["type"], "image_url");
    assert_eq!(messages[3]["content"][1]["image_url"]["url"], expected);
    assert_eq!(body.to_string().matches("iVBOR").count(), 1);
}

#[test]
fn test_tool_image_context_budget_uses_image_estimate_instead_of_base64_length() {
    use super::super::context_manager::token_estimator::estimate_total_tokens;
    let mut history = vec![output("img")];
    let before = estimate_total_tokens(&history, &[]);
    history[0].2[0].attachment_content.as_mut().unwrap().push_str(&"A".repeat(500_000));
    assert!(before > 0 && before < 1000);
    assert_eq!(estimate_total_tokens(&history, &[]), before);
}
