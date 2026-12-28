use super::*;
use genai::chat::{ChatMessage, MessageContent};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogBuffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

#[test]
fn test_chat_log_keeps_call_identity_without_arguments_or_text() {
    let call = ToolCall {
        call_id: "visible-call".into(), fn_name: "visible-tool".into(),
        fn_arguments: serde_json::json!({"content":"private-argument"}),
        thought_signatures: None,
    };
    let request = ChatRequest::new(vec![
        ChatMessage::user("private-body"),
        ChatMessage::assistant(MessageContent::from_parts(vec![ContentPart::ToolCall(call)])),
    ]);
    let buffer = LogBuffer::default();
    let writer = buffer.clone();
    let subscriber = tracing_subscriber::fmt().with_max_level(tracing::Level::DEBUG)
        .with_writer(move || writer.clone()).finish();
    tracing::subscriber::with_default(subscriber, || log_chat_request(&request));
    let logs = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
    assert!(logs.contains("visible-call") && logs.contains("visible-tool"));
    assert!(!logs.contains("private-argument") && !logs.contains("private-body"));
}
