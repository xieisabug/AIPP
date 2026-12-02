use super::*;
use crate::db::butler_interactions::save_event;
use crate::external_channels::presentation::{render_message_for_external_channel, RenderContext};
use crate::feishu::relay::is_message_ready_for_feishu_relay;
use crate::feishu::types::{RELAY_ORIGIN_AIPP, RELAY_ORIGIN_FEISHU};
use serde_json::json;

fn message(id: i64, kind: &str, content: &str) -> Message {
    serde_json::from_value(json!({
        "id": id, "conversation_id": 1, "message_type": kind, "content": content,
        "created_time": "2026-01-01T00:00:00Z", "token_count": 0, "input_token_count": 0, "output_token_count": 0
    })).unwrap()
}

#[test]
fn test_report_progress_relays_each_report_before_or_separately_from_the_finished_reply() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE message(id INTEGER PRIMARY KEY, parent_id INTEGER, conversation_id INTEGER, message_type TEXT);
        CREATE TABLE conversation(id INTEGER PRIMARY KEY);
        CREATE TABLE external_channel_message_link(channel TEXT, conversation_id INTEGER, external_message_id TEXT,
            direction TEXT, local_message_id INTEGER);
        INSERT INTO conversation VALUES(1),(2);
        INSERT INTO message VALUES(10,NULL,1,'user'),(12,10,1,'response'),(13,12,1,'tool_result'),
            (14,13,1,'response'),(20,14,1,'user'),(21,20,1,'response'),(30,NULL,2,'user');
        INSERT INTO external_channel_message_link VALUES('feishu',1,'incoming','inbound',10);").unwrap();
    for (conversation, anchor, kind, text) in [(1,12,"report","开始核对"), (1,12,"report","正在复查"),
        (1,14,"report","已找到记录"), (1,12,"code","代码预览"), (1,21,"report","另一轮"), (2,30,"report","另一会话")] {
        save_event(&conn, conversation, anchor, kind, text, &json!({"text":text}).to_string()).unwrap();
    }
    let scope = RelayScopeRecord {
        id: 1, channel: "feishu".into(), conversation_id: 1, origin: RELAY_ORIGIN_FEISHU.into(),
        external_chat_id: None, external_user_id: None, anchor_external_message_id: "incoming".into(),
        start_after_local_message_id: 9, last_delivered_local_message_id: 10, status: "active".into(),
    };
    let mut reply = message(14, "response", "核对完成。");
    assert!(!is_message_ready_for_feishu_relay(&reply));
    let reports = pending_reports(&conn, &scope, 0).unwrap();
    assert_eq!(reports.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["开始核对","正在复查","已找到记录"]);
    let last_report = reports.last().unwrap().id;
    assert_eq!(ordered_items(vec![], reports).len(), 3);
    assert!(pending_reports(&conn, &scope, last_report).unwrap().is_empty());
    let unlinked = RelayScopeRecord { anchor_external_message_id: "other-chat".into(), ..scope.clone() };
    assert!(pending_reports(&conn, &unlinked, 0).unwrap().is_empty());

    // The final message becomes ready on a later poll, or in the same poll as the reports.
    reply.finish_time = Some(chrono::Utc::now());
    assert!(is_message_ready_for_feishu_relay(&reply));
    let context = RenderContext { channel: "feishu", relay_origin: "feishu" };
    assert_eq!(render_message_for_external_channel(&reply, &context), ["核对完成。"]);
    let aipp = RelayScopeRecord { origin: RELAY_ORIGIN_AIPP.into(), anchor_external_message_id: String::new(), ..scope };
    let items = ordered_items(vec![message(10, "user", "请核对"), reply], pending_reports(&conn, &aipp, 0).unwrap());
    let texts: Vec<_> = items.into_iter().map(|item| match item {
        RelayItem::Report(r) => r.text,
        RelayItem::Message(m) => m.content,
    }).collect();
    assert_eq!(texts, ["请核对","开始核对","正在复查","已找到记录","核对完成。"]);
}

#[test]
fn test_report_progress_keeps_following_text_without_relaying_the_tool_call_or_receipt() {
    let context = RenderContext { channel: "feishu", relay_origin: "feishu" };
    let response = message(1, "response", r#"后续答复。<!-- MCP_TOOL_CALL:{"server_name":"Agent 工具","tool_name":"report_progress","parameters":"{\"text\":\"先查记录\"}"} -->"#);
    assert_eq!(render_message_for_external_channel(&response, &context), ["后续答复。"]);
    let receipt = message(2, "tool_result", "Tool execution completed:\n\nTool Call ID: c\nTool: report_progress\nServer: Agent 工具\nParameters: {}\nResult:\n{\"reported\":true}");
    assert!(render_message_for_external_channel(&receipt, &context).is_empty());
}
