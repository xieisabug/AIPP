use super::*;
use crate::external_channels::presentation::{render_message_for_external_channel, RenderContext};
use serde_json::json;

fn message(id: i64, kind: &str, content: &str) -> Message {
    serde_json::from_value(json!({
        "id": id, "conversation_id": 1, "message_type": kind, "content": content,
        "created_time": "2026-01-01T00:00:00Z", "finish_time": "2026-01-01T00:00:01Z",
        "token_count": 0, "input_token_count": 0, "output_token_count": 0
    })).unwrap()
}

fn scope(origin: &str) -> RelayScopeRecord {
    RelayScopeRecord {
        id: 1, channel: "feishu".into(), conversation_id: 1, origin: origin.into(),
        external_chat_id: None, external_user_id: None, anchor_external_message_id: "in".into(),
        start_after_local_message_id: 9, last_delivered_local_message_id: 9, status: "active".into(),
    }
}

#[test]
fn test_compact_relay_multiple_polls_skip_tools_and_deliver_the_final_once() {
    let render = |batch: RelayBatch, origin| batch.messages.iter().flat_map(|m|
        render_message_for_external_channel(m, &RenderContext { channel: "feishu", relay_origin: origin })
    ).collect::<Vec<_>>();
    for origin in ["aipp", "feishu"] {
        let mut scope = scope(origin);
        let mut rows = vec![message(10, "user", "请核对"), message(11, "response", "我先读文件。")];
        let batch = compact_batch(rows.clone(), &scope, 10, false);
        scope.last_delivered_local_message_id = batch.through;
        let expected = if origin == "aipp" { vec!["AIPP 用户：\n请核对"] } else { vec![] };
        assert_eq!(render(batch, origin), expected);
        rows.extend([
            message(12, "response", "正在读取<!-- MCP_TOOL_CALL:{\"tool_name\":\"read_file\"} -->"),
            message(13, "tool_result", "Tool execution completed:\nTool: read_file\nResult:\nTool: preview_file\n内部结果"),
            message(14, "reasoning", "推理"),
            message(15, "response", "核对完成。"),
        ]);
        let batch = compact_batch(rows.clone(), &scope, 10, false);
        assert!(batch.messages.is_empty());
        scope.last_delivered_local_message_id = batch.through;
        let batch = compact_batch(rows.clone(), &scope, 10, true);
        scope.last_delivered_local_message_id = batch.through;
        assert_eq!(render(batch, origin), ["核对完成。"]);
        assert!(compact_batch(rows, &scope, 10, true).messages.is_empty());
    }
}

#[test]
fn test_native_relay_uses_final_text_and_suppresses_partial_or_silent_replies() {
    let scope = scope("feishu");
    let input = message(10, "user", "查一下");
    let mut reply = message(11, "assistant", "执行过程。答复。");
    let mut streaming = reply.clone();
    streaming.finish_time = None;
    let waiting = compact_batch(vec![input.clone(), streaming], &scope, 10, true);
    assert!(waiting.messages.is_empty());
    assert_eq!(waiting.through, 10);
    let mut meta = json!({});
    crate::db::butler_execution::record_agent_final(&mut meta, &reply.content, "答复。");
    reply.metadata_json = Some(meta.to_string());
    let batch = compact_batch(vec![input.clone(), reply.clone()], &scope, 10, true);
    assert_eq!(batch.messages[0].content, "答复。");
    for meta in [
        json!({"agent_final":{"text":"[[NO_REPLY]]"}}), json!({"agent_final":{"text":""}}),
        json!({"end_reason":"cancelled"}), json!({"end_reason":"failed"}),
        json!({"stream_retry":{"status":"interrupted"}}), json!({"butler_goal_stale":true})
    ] {
        reply.metadata_json = Some(meta.to_string());
        assert!(compact_batch(vec![input.clone(), reply.clone()], &scope, 10, true).messages.is_empty());
    }
    reply.metadata_json = None;
    reply.tool_calls_json = Some("[{}]".into());
    assert!(compact_batch(vec![input, reply], &scope, 10, true).messages.is_empty());
}

#[test]
fn test_compact_relay_keeps_preview_results_and_internal_followup_answer() {
    let mut scope = scope("feishu");
    let mut rows = vec![message(10, "user", "交付文件"), message(11, "response", "正在准备")];
    for (id, tool) in [(12, "preview_file"), (13, "ask_user_question"), (14, "report_progress"),
        (15, "present_choices"), (16, "preview_message"), (17, "get_artifact_workspace"), (18, "show_artifact")] {
        rows.push(message(id, "tool_result", &format!("Tool execution completed:\nTool: {tool}\nResult:\n{{}}")));
    }
    let batch = compact_batch(rows.clone(), &scope, 10, false);
    assert_eq!(batch.messages.iter().map(|m| m.id).collect::<Vec<_>>(), [12,16,18]);
    // A later delivery must not move the cursor past the pending reply.
    assert_eq!(batch.through, 10);
    rows.push(message(19, "response", "已完成。"));
    scope.last_delivered_local_message_id = 19;
    let mut peer = message(20, "user", "内部协作");
    peer.metadata_json = Some(json!({"origin":"butler_peer","audience":"peer"}).to_string());
    let mut followup = message(22, "user", "内部续跑指令");
    followup.metadata_json = Some(json!({"origin":"internal"}).to_string());
    rows.extend([peer, message(21, "response", "内部答复"), followup, message(23, "response", "公开补充"),
        message(24, "user", "另一用户的输入"), message(25, "response", "另一用户的答复")]);
    let batch = compact_batch(rows, &scope, 10, true);
    assert_eq!(batch.messages.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(), ["公开补充"]);
}

#[test]
fn test_desktop_only_delivery_shows_the_item_instead_of_the_tool_receipt() {
    use crate::external_channels::presentation::desktop_result_for_feishu;
    let receipt = "Tool execution completed:\nTool: office_edit\nServer: Office\nResult:\n";
    let saved = r#"{"content":[{"type":"json","json":{"file_name":"核对表.xlsx","output_ref":"internal-id"}}]}"#;
    assert_eq!(desktop_result_for_feishu(&format!("{receipt}{saved}")).as_deref(),
        Some("已生成 核对表.xlsx，可在 AIPP 中打开。"));
    assert!(desktop_result_for_feishu(&format!("{receipt}Error: 未找到副本")).unwrap().contains("交付失败"));
}
