use super::*;
use crate::db::butler_interactions::save_event;
use crate::external_channels::presentation::{render_message_for_external_channel, RenderContext};
use crate::feishu::transcript::is_message_ready_for_feishu_relay;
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
    let input_id = scope_input_id(&conn, &scope).unwrap().unwrap();
    let mut cursor = NoticeCursor::default();
    let reports = pending_notices(&conn, &scope, input_id, &cursor).unwrap();
    assert_eq!(reports.iter().map(|r| match &r.content { NoticeContent::Progress(text) => text.as_str(), _ => panic!("unexpected preview") }).collect::<Vec<_>>(), ["开始核对","正在复查","已找到记录"]);
    cursor.advance(reports.last().unwrap());
    assert_eq!(ordered_items(vec![], reports).len(), 3);
    assert!(pending_notices(&conn, &scope, input_id, &cursor).unwrap().is_empty());
    let unlinked = RelayScopeRecord { anchor_external_message_id: "other-chat".into(), ..scope.clone() };
    assert!(scope_input_id(&conn, &unlinked).unwrap().is_none());

    // The final message becomes ready on a later poll, or in the same poll as the reports.
    reply.finish_time = Some(chrono::Utc::now());
    assert!(is_message_ready_for_feishu_relay(&reply));
    let context = RenderContext { channel: "feishu", relay_origin: "feishu" };
    assert_eq!(render_message_for_external_channel(&reply, &context), ["核对完成。"]);
    let aipp = RelayScopeRecord { origin: RELAY_ORIGIN_AIPP.into(), anchor_external_message_id: String::new(), ..scope };
    let items = ordered_items(vec![message(10, "user", "请核对"), reply], pending_notices(&conn, &aipp, scope_input_id(&conn, &aipp).unwrap().unwrap(), &NoticeCursor::default()).unwrap());
    let texts: Vec<_> = items.into_iter().map(|item| match item {
        RelayItem::Notice(ButlerNotice { content: NoticeContent::Progress(text), .. }) => text,
        RelayItem::Notice(_) => panic!("unexpected preview"),
        RelayItem::Message(m) => m.content,
    }).collect();
    assert_eq!(texts, ["请核对","开始核对","正在复查","已找到记录","核对完成。"]);

    // Native previews can be anchored on the input itself while the agent is still
    // streaming. Files and other interaction events have independent database ids.
    let file = r#"{"files":[{"title":"结果","type":"text","content":"文件正文"}]}"#;
    crate::db::butler_interactions::save_preview(&conn, 1, 10, "file", 1.0, file).unwrap();
    save_event(&conn, 1, 12, "message_preview", "quoted", r#"{"message_id":99}"#).unwrap();
    save_event(&conn, 1, 12, "artifact", "published", r#"{"artifact_key":"brief","title":"周报","version":2}"#).unwrap();
    let notices = pending_notices(&conn, &aipp, input_id, &cursor).unwrap();
    assert_eq!(notices.len(), 3);
    assert!(matches!(&notices[0].content, NoticeContent::FilePreview(request) if request.files.len() == 1));
    assert!(matches!(&notices[1].content, NoticeContent::MessagePreview(params) if params["message_id"] == 99));
    assert!(matches!(&notices[2].content, NoticeContent::Artifact(card) if card["title"] == "周报" && card["version"] == 2));
    for notice in &notices { cursor.advance(notice); }
    assert!(pending_notices(&conn, &aipp, input_id, &cursor).unwrap().is_empty());
}

#[test]
fn test_report_progress_keeps_following_text_without_relaying_the_tool_call_or_receipt() {
    let context = RenderContext { channel: "feishu", relay_origin: "feishu" };
    let response = message(1, "response", r#"后续答复。<!-- MCP_TOOL_CALL:{"server_name":"Agent 工具","tool_name":"report_progress","parameters":"{\"text\":\"先查记录\"}"} -->"#);
    assert_eq!(render_message_for_external_channel(&response, &context), ["后续答复。"]);
    let receipt = message(2, "tool_result", "Tool execution completed:\n\nTool Call ID: c\nTool: report_progress\nServer: Agent 工具\nParameters: {}\nResult:\n{\"reported\":true}");
    assert!(render_message_for_external_channel(&receipt, &context).is_empty());
}

#[test]
fn test_pending_notices_includes_followup_peer_and_internal_turns_but_stops_at_next_human() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE message(id INTEGER PRIMARY KEY, parent_id INTEGER, conversation_id INTEGER, message_type TEXT, metadata_json TEXT);
         CREATE TABLE conversation(id INTEGER PRIMARY KEY);
         CREATE TABLE external_channel_message_link(channel TEXT, conversation_id INTEGER, external_message_id TEXT,
             direction TEXT, local_message_id INTEGER);
         INSERT INTO conversation VALUES(1);
         INSERT INTO message VALUES
             (10, NULL, 1, 'user', NULL),
             (11, 10, 1, 'response', NULL),
             (20, 11, 1, 'user', '{\"origin\":\"butler_peer\",\"leg\":\"reply\",\"audience\":\"user\"}'),
             (21, 20, 1, 'response', NULL),
             (30, 21, 1, 'user', '{\"origin\":\"internal\"}'),
             (31, 30, 1, 'response', NULL),
             (35, 31, 1, 'user', '{\"origin\":\"butler_proactive\"}'),
             (36, 35, 1, 'response', NULL),
             (38, 36, 1, 'user', '{\"origin\":\"butler_peer\",\"leg\":\"request\",\"audience\":\"peer\"}'),
             (39, 38, 1, 'response', NULL),
             (40, 39, 1, 'user', NULL),
             (41, 40, 1, 'response', NULL);
         INSERT INTO external_channel_message_link VALUES('feishu', 1, 'incoming', 'inbound', 10);",
    )
    .unwrap();
    save_event(&conn, 1, 11, "report", "已派发给写作助手", r#"{"text":"已派发给写作助手"}"#).unwrap();
    save_event(&conn, 1, 21, "message_preview", "peer_reply", r#"{"message_id":201}"#).unwrap();
    save_event(&conn, 1, 31, "message_preview", "task_reply", r#"{"message_id":301}"#).unwrap();
    save_event(&conn, 1, 36, "report", "主动整理隐藏", r#"{"text":"主动整理隐藏"}"#).unwrap();
    save_event(&conn, 1, 39, "report", "内部协作隐藏", r#"{"text":"内部协作隐藏"}"#).unwrap();
    save_event(&conn, 1, 41, "message_preview", "next_human", r#"{"message_id":401}"#).unwrap();

    let scope = RelayScopeRecord {
        id: 1,
        channel: "feishu".into(),
        conversation_id: 1,
        origin: RELAY_ORIGIN_FEISHU.into(),
        external_chat_id: None,
        external_user_id: None,
        anchor_external_message_id: "incoming".into(),
        start_after_local_message_id: 9,
        last_delivered_local_message_id: 10,
        status: "active".into(),
    };
    let notices = pending_notices(&conn, &scope, 10, &NoticeCursor::default()).unwrap();
    assert_eq!(notices.len(), 3, "应包含初始回合、peer 公开回复回合和 internal 回流回合，跳过隐藏回合与下一条人类消息");
    assert!(matches!(&notices[0].content, NoticeContent::Progress(text) if text == "已派发给写作助手"));
    assert!(matches!(&notices[1].content, NoticeContent::MessagePreview(params) if params["message_id"] == 201));
    assert!(matches!(&notices[2].content, NoticeContent::MessagePreview(params) if params["message_id"] == 301));
}
