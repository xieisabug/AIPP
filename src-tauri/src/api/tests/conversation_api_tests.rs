use crate::api::conversation_api::{
    build_conversation_list_results, build_large_message_preview_metadata,
    fork_conversation_timestamps, process_message_versions, ForkNameStyle,
};
use crate::db::conversation_db::{Conversation, Message, MessageDetail};
use chrono::Utc;
use uuid::Uuid;

#[test]
fn test_sync_fork_timestamps_preserve_historical_conversation_and_messages() {
    let original_created = chrono::DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let copied_first = original_created + chrono::Duration::hours(1);
    let copied_last = original_created + chrono::Duration::hours(3);
    let original = Conversation {
        id: 10,
        name: "history".into(),
        assistant_id: Some(1),
        created_time: original_created,
        updated_time: original_created + chrono::Duration::days(1),
        conversation_kind: "normal".into(),
        parent_butler_conversation_id: None,
        source_task_title: None,
        is_hidden_from_normal_chat_list: false,
        channel_source: None,
        butler_task_status: None,
        butler_task_summary: None,
        butler_task_finalized_at: None,
    };
    let messages = vec![
        Message {
            id: 1,
            parent_id: None,
            conversation_id: 10,
            message_type: "user".into(),
            content: "first".into(),
            llm_model_id: None,
            llm_model_name: None,
            created_time: copied_first,
            start_time: None,
            finish_time: None,
            token_count: 0,
            input_token_count: 0,
            output_token_count: 0,
            generation_group_id: None,
            parent_group_id: None,
            tool_calls_json: None,
            metadata_json: None,
            first_token_time: None,
            ttft_ms: None,
        },
        Message {
            id: 2,
            created_time: copied_last,
            ..Message {
                id: 1,
                parent_id: None,
                conversation_id: 10,
                message_type: "assistant".into(),
                content: "last".into(),
                llm_model_id: None,
                llm_model_name: None,
                created_time: copied_last,
                start_time: None,
                finish_time: None,
                token_count: 0,
                input_token_count: 0,
                output_token_count: 0,
                generation_group_id: None,
                parent_group_id: None,
                tool_calls_json: None,
                metadata_json: None,
                first_token_time: None,
                ttft_ms: None,
            }
        },
    ];

    let (created, updated) =
        fork_conversation_timestamps(&original, &messages, ForkNameStyle::SyncDivergence);
    assert_eq!(created, original_created);
    assert_eq!(updated, copied_last);
    assert_eq!(messages[0].created_time, copied_first);
    assert_eq!(messages[1].created_time, copied_last);
}

#[test]
fn test_conversation_list_preserves_history_without_assistant() {
    use crate::db::conversation_db::Conversation;
    use std::collections::HashMap;

    let conversations: Vec<Conversation> = [None, Some(7), Some(99)]
        .into_iter()
        .enumerate()
        .map(|(index, assistant_id)| Conversation {
            id: index as i64 + 1,
            name: format!("history-{index}"),
            assistant_id,
            created_time: Utc::now(),
            updated_time: Utc::now(),
            conversation_kind: "normal".into(),
            parent_butler_conversation_id: None,
            source_task_title: None,
            is_hidden_from_normal_chat_list: false,
            channel_source: None,
            butler_task_status: None,
            butler_task_summary: None,
            butler_task_finalized_at: None,
        })
        .collect();
    let names = HashMap::from([
        (0, "must not select a placeholder".to_string()),
        (7, "existing assistant".to_string()),
    ]);

    let results = build_conversation_list_results(&conversations, &names);
    assert_eq!(results.len(), 3);
    for (result, original) in results.iter().zip(&conversations) {
        assert_eq!(result.id, original.id);
        assert_eq!(result.name, original.name);
        assert_eq!(result.created_time, original.created_time);
    }
    assert_eq!(results[0].assistant_id, 0); // Existing frontend no-assistant representation.
    assert_eq!(results[0].assistant_name, "未知");
    assert_eq!(results[1].assistant_id, 7);
    assert_eq!(results[1].assistant_name, "existing assistant");
    assert_eq!(results[2].assistant_id, 99);
    assert_eq!(results[2].assistant_name, "未知");
}

#[test]
fn test_conversation_list_empty_history_returns_empty_list() {
    assert!(build_conversation_list_results(&[], &std::collections::HashMap::new()).is_empty());
}

// ============================================================================
// 辅助函数
// ============================================================================

/// 创建测试用的 MessageDetail
fn create_message_detail(
    id: i64,
    conversation_id: i64,
    message_type: &str,
    content: &str,
    parent_id: Option<i64>,
    generation_group_id: Option<String>,
    parent_group_id: Option<String>,
    created_time: chrono::DateTime<Utc>,
) -> MessageDetail {
    MessageDetail {
        id,
        parent_id,
        conversation_id,
        message_type: message_type.to_string(),
        content: content.to_string(),
        llm_model_id: Some(1),
        created_time,
        start_time: None,
        finish_time: None,
        token_count: 100,
        input_token_count: 0,
        output_token_count: 0,
        generation_group_id,
        parent_group_id,
        attachment_list: Vec::new(),
        regenerate: Vec::new(),
        tool_calls_json: None,
        metadata_json: None,
        first_token_time: None,
        ttft_ms: None,
        large_message_preview: None,
        butler_final_text: None,
    }
}

/// 快速创建消息
fn quick_message(
    id: i64,
    msg_type: &str,
    content: &str,
    parent_id: Option<i64>,
    offset_secs: i64,
) -> MessageDetail {
    let base_time =
        chrono::DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z").unwrap().with_timezone(&Utc);
    create_message_detail(
        id,
        1,
        msg_type,
        content,
        parent_id,
        Some(Uuid::new_v4().to_string()),
        None,
        base_time + chrono::Duration::seconds(offset_secs),
    )
}

// ============================================================================
// 大消息预览元数据测试
// ============================================================================

#[test]
fn test_large_tool_result_preview_metadata() {
    let content = (0..260)
        .map(|index| format!("tool result line {}", index))
        .collect::<Vec<_>>()
        .join("\n");

    let metadata = build_large_message_preview_metadata("tool_result", &content)
        .expect("large tool result should produce preview metadata");

    assert!(metadata.should_preview);
    assert_eq!(metadata.reason, "tool_result");
    assert!(metadata.content_hash.starts_with("sha256:"));
    assert!(metadata.preview_text.contains("tool result line 0"));
    assert!(!metadata.preview_text.contains("tool result line 259"));
}

#[test]
fn test_large_mcp_payload_preview_metadata() {
    let payload = format!("<svg><!-- header -->{}</svg>", "x".repeat(5_200));
    let content = format!(
        "<!-- MCP_TOOL_CALL:{} -->\nvisible tail",
        serde_json::json!({
            "call_id": 1751,
            "tool_name": "write_file",
            "parameters": payload,
        })
    );

    let metadata = build_large_message_preview_metadata("response", &content)
        .expect("large MCP payload should produce preview metadata");

    assert!(metadata.should_preview);
    assert_eq!(metadata.reason, "mcp_payload");
    assert!(metadata.content_hash.starts_with("sha256:"));
    assert!(metadata.summary.contains("write_file"));
    assert_eq!(metadata.payload_char_count, payload.chars().count());
    assert!(metadata.preview_text.ends_with("\n\nvisible tail"));
    assert!(!metadata.preview_text.contains("</svg>"));
    assert!(!metadata.preview_text.contains(&payload));
}

#[test]
fn test_plain_large_response_does_not_preview_in_phase_one() {
    let content = (0..260)
        .map(|index| format!("plain response line {}", index))
        .collect::<Vec<_>>()
        .join("\n");

    assert!(build_large_message_preview_metadata("response", &content).is_none());
}

// ============================================================================
// 基础功能测试
// ============================================================================

#[tokio::test]
async fn test_version_management_logic() {
    let base_time = Utc::now();
    let group_id = Uuid::new_v4().to_string();

    // 创建测试消息：用户消息 -> AI回复 -> 重新生成1 -> 重新生成2（最新）
    let user_msg = create_message_detail(
        1,
        1,
        "user",
        "Original user message",
        None,
        Some(group_id.clone()),
        None,
        base_time,
    );
    let ai_msg = create_message_detail(
        2,
        1,
        "assistant",
        "Original AI response",
        None,
        Some(group_id.clone()),
        None,
        base_time + chrono::Duration::seconds(1),
    );
    let ai_msg_v2 = create_message_detail(
        3,
        1,
        "assistant",
        "Regenerated AI response v1",
        Some(2),
        Some(group_id.clone()),
        None,
        base_time + chrono::Duration::seconds(2),
    );
    let ai_msg_v3 = create_message_detail(
        4,
        1,
        "assistant",
        "Regenerated AI response v2 (latest)",
        Some(3),
        Some(group_id.clone()),
        None,
        base_time + chrono::Duration::seconds(3),
    );

    let message_details = vec![user_msg, ai_msg, ai_msg_v2, ai_msg_v3];

    // 测试核心业务逻辑
    let final_messages = process_message_versions(message_details);

    // 后端不再按 parent_id 过滤旧版本（版本选择在前端 useMessageGroups.ts 中完成），
    // 所有版本都应按时间顺序原样返回，regenerate 数组也不再由后端填充。
    let contents: Vec<&str> = final_messages.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(
        contents,
        vec![
            "Original user message",
            "Original AI response",
            "Regenerated AI response v1",
            "Regenerated AI response v2 (latest)",
        ]
    );
    assert!(final_messages.iter().all(|m| m.regenerate.is_empty()));
    assert!(final_messages.iter().all(|m| m.generation_group_id == Some(group_id.clone())));
}

#[tokio::test]
async fn test_empty_message_list() {
    let message_details: Vec<MessageDetail> = Vec::new();
    let final_messages = process_message_versions(message_details);
    assert!(final_messages.is_empty());
}

#[tokio::test]
async fn test_single_user_message() {
    let base_time = Utc::now();
    let user_msg = create_message_detail(
        1,
        1,
        "user",
        "Hello",
        None,
        Some(Uuid::new_v4().to_string()),
        None,
        base_time,
    );

    let message_details = vec![user_msg];
    let final_messages = process_message_versions(message_details);

    assert_eq!(final_messages.len(), 1);
    assert_eq!(final_messages[0].content, "Hello");
    assert_eq!(final_messages[0].message_type, "user");
}

// ============================================================================
// 版本管理高级测试
//
// 自 1c47d16 起，parent_id 不再写入，后端 process_message_versions 只负责排序，
// 不再按 parent_id 折叠版本链，也不再填充 regenerate 数组；
// 版本选择完全由前端 useMessageGroups.ts 基于 generation_group_id / parent_group_id 完成。
// 以下测试断言：即使传入了遗留的 parent_id，所有版本也都按时间顺序原样保留。
// ============================================================================

fn ids(messages: &[MessageDetail]) -> Vec<i64> {
    messages.iter().map(|m| m.id).collect()
}

/// 测试没有子版本的消息应该保持不变
#[tokio::test]
async fn test_message_without_versions() {
    let messages = vec![
        quick_message(1, "system", "You are helpful", None, 0),
        quick_message(2, "user", "Hello", None, 1),
        quick_message(3, "response", "Hi there!", None, 2),
    ];

    let result = process_message_versions(messages);

    assert_eq!(result.len(), 3);
    assert_eq!(result[0].message_type, "system");
    assert_eq!(result[1].message_type, "user");
    assert_eq!(result[2].message_type, "response");
}

/// 测试单层版本链（一次重发）
#[tokio::test]
async fn test_single_regeneration() {
    let messages = vec![
        quick_message(1, "user", "What is 2+2?", None, 0),
        quick_message(2, "response", "Original: 4", None, 1),
        quick_message(3, "response", "Regenerated: 2+2=4", Some(2), 2),
    ];

    let result = process_message_versions(messages);

    assert_eq!(ids(&result), vec![1, 2, 3]);
    assert_eq!(result[0].content, "What is 2+2?");
    assert_eq!(result[2].content, "Regenerated: 2+2=4");
}

/// 测试多层版本链（多次重发）
#[tokio::test]
async fn test_multi_level_regeneration() {
    let messages = vec![
        quick_message(1, "user", "Question", None, 0),
        quick_message(2, "response", "V1", None, 1),
        quick_message(3, "response", "V2", Some(2), 2),
        quick_message(4, "response", "V3", Some(3), 3),
        quick_message(5, "response", "V4 (latest)", Some(4), 4),
    ];

    let result = process_message_versions(messages);

    assert_eq!(ids(&result), vec![1, 2, 3, 4, 5]);
    assert_eq!(result[4].content, "V4 (latest)");
}

/// 测试多个独立消息各自有版本链
#[tokio::test]
async fn test_multiple_independent_version_chains() {
    let messages = vec![
        quick_message(1, "user", "First question", None, 0),
        quick_message(2, "response", "Answer 1 V1", None, 1),
        quick_message(3, "response", "Answer 1 V2", Some(2), 2),
        quick_message(4, "user", "Second question", None, 3),
        quick_message(5, "response", "Answer 2 V1", None, 4),
        quick_message(6, "response", "Answer 2 V2", Some(5), 5),
        quick_message(7, "response", "Answer 2 V3", Some(6), 6),
    ];

    let result = process_message_versions(messages);

    assert_eq!(ids(&result), vec![1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(result[0].content, "First question");
    assert_eq!(result[2].content, "Answer 1 V2");
    assert_eq!(result[3].content, "Second question");
    assert_eq!(result[6].content, "Answer 2 V3");
}

/// 测试带有 reasoning 和 response 的消息组
#[tokio::test]
async fn test_reasoning_and_response_group() {
    let group_id = Uuid::new_v4().to_string();
    let base_time = Utc::now();

    let messages = vec![
        create_message_detail(1, 1, "user", "What is 2+2?", None, None, None, base_time),
        create_message_detail(
            2,
            1,
            "reasoning",
            "Let me calculate...",
            None,
            Some(group_id.clone()),
            None,
            base_time + chrono::Duration::seconds(1),
        ),
        create_message_detail(
            3,
            1,
            "response",
            "The answer is 4",
            None,
            Some(group_id.clone()),
            None,
            base_time + chrono::Duration::seconds(2),
        ),
    ];

    let result = process_message_versions(messages);

    assert_eq!(result.len(), 3);
    assert_eq!(result[0].message_type, "user");
    assert_eq!(result[1].message_type, "reasoning");
    assert_eq!(result[2].message_type, "response");
    // reasoning 和 response 应该有相同的 generation_group_id
    assert_eq!(result[1].generation_group_id, result[2].generation_group_id);
}

/// 测试消息按时间排序
#[tokio::test]
async fn test_messages_sorted_by_time() {
    // 故意乱序创建消息
    let messages = vec![
        quick_message(3, "response", "Third", None, 2),
        quick_message(1, "user", "First", None, 0),
        quick_message(2, "user", "Second", None, 1),
    ];

    let result = process_message_versions(messages);

    assert_eq!(result.len(), 3);
    assert_eq!(result[0].content, "First");
    assert_eq!(result[1].content, "Second");
    assert_eq!(result[2].content, "Third");
}

/// 测试 regenerate 数组被正确填充
#[tokio::test]
async fn test_regenerate_array_populated() {
    let messages = vec![
        quick_message(1, "user", "Question", None, 0),
        quick_message(2, "response", "V1", None, 1),
        quick_message(3, "response", "V2", Some(2), 2),
        quick_message(4, "response", "V3", Some(2), 3), // 也指向 2，但时间更晚
    ];

    let result = process_message_versions(messages);

    // 后端不再填充 regenerate 数组，也不折叠版本
    assert_eq!(ids(&result), vec![1, 2, 3, 4]);
    assert!(result.iter().all(|m| m.regenerate.is_empty()));
}

// ============================================================================
// 边界条件测试
// ============================================================================

/// 测试只有 system 消息
#[tokio::test]
async fn test_only_system_message() {
    let messages = vec![quick_message(1, "system", "You are a helpful assistant", None, 0)];

    let result = process_message_versions(messages);

    assert_eq!(result.len(), 1);
    assert_eq!(result[0].message_type, "system");
}

/// 测试消息内容为空字符串
#[tokio::test]
async fn test_empty_content_message() {
    let messages =
        vec![quick_message(1, "user", "", None, 0), quick_message(2, "response", "", None, 1)];

    let result = process_message_versions(messages);

    assert_eq!(result.len(), 2);
    assert_eq!(result[0].content, "");
    assert_eq!(result[1].content, "");
}

/// 测试非常长的消息内容
#[tokio::test]
async fn test_very_long_content() {
    let long_content = "A".repeat(100000);
    let messages = vec![quick_message(1, "user", &long_content, None, 0)];

    let result = process_message_versions(messages);

    assert_eq!(result.len(), 1);
    assert_eq!(result[0].content.len(), 100000);
}

/// 测试包含特殊字符的消息
#[tokio::test]
async fn test_special_characters_in_content() {
    let special_content = r#"<script>alert('xss')</script> 中文 émojis 🎉 \n\t"#;
    let messages = vec![quick_message(1, "user", special_content, None, 0)];

    let result = process_message_versions(messages);

    assert_eq!(result.len(), 1);
    assert_eq!(result[0].content, special_content);
}

/// 测试大量消息的性能
#[tokio::test]
async fn test_many_messages() {
    let mut messages = Vec::new();
    for i in 0..1000 {
        messages.push(quick_message(i as i64, "user", &format!("Message {}", i), None, i as i64));
    }

    let result = process_message_versions(messages);

    assert_eq!(result.len(), 1000);
}

/// 测试深层嵌套的版本链
#[tokio::test]
async fn test_deep_version_chain() {
    let mut messages = vec![
        quick_message(1, "user", "Question", None, 0),
        quick_message(2, "response", "V1", None, 1),
    ];

    // 创建 50 层深的版本链
    for i in 3..53 {
        messages.push(quick_message(
            i as i64,
            "response",
            &format!("V{}", i - 1),
            Some((i - 1) as i64),
            i as i64,
        ));
    }

    let result = process_message_versions(messages);

    assert_eq!(result.len(), 52);
    assert_eq!(ids(&result), (1..53).collect::<Vec<i64>>());
    assert_eq!(result[51].content, "V51"); // 最深层版本排在最后
}

// ============================================================================
// reasoning + response 排序测试
// ============================================================================

/// 测试 reasoning 和 response 消息遵循真实时间顺序
#[tokio::test]
async fn test_reasoning_response_same_group_respects_time_order() {
    let group_id = Uuid::new_v4().to_string();
    let base_time =
        chrono::DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z").unwrap().with_timezone(&Utc);

    let messages = vec![
        create_message_detail(
            1,
            1,
            "user",
            "What is 2+2?",
            None,
            Some(group_id.clone()),
            None,
            base_time,
        ),
        // response 先创建，时间较早
        create_message_detail(
            3,
            1,
            "response",
            "2+2 equals 4",
            None,
            Some(group_id.clone()),
            None,
            base_time + chrono::Duration::seconds(1),
        ),
        // reasoning 后创建，时间较晚
        create_message_detail(
            2,
            1,
            "reasoning",
            "Let me calculate 2+2",
            None,
            Some(group_id.clone()),
            None,
            base_time + chrono::Duration::seconds(2),
        ),
    ];

    let result = process_message_versions(messages);

    assert_eq!(result.len(), 3);
    assert_eq!(result[0].message_type, "user");
    assert_eq!(result[1].message_type, "response");
    assert_eq!(result[2].message_type, "reasoning");
}

#[tokio::test]
async fn test_equal_timestamps_do_not_cluster_by_message_type() {
    let base_time =
        chrono::DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z").unwrap().with_timezone(&Utc);

    let messages = vec![
        create_message_detail(1, 1, "user", "Question 1", None, None, None, base_time),
        create_message_detail(
            2,
            1,
            "response",
            "Response 1",
            None,
            Some("g1".to_string()),
            None,
            base_time,
        ),
        create_message_detail(
            3,
            1,
            "reasoning",
            "Reasoning 2",
            None,
            Some("g2".to_string()),
            None,
            base_time,
        ),
        create_message_detail(
            4,
            1,
            "response",
            "Response 3",
            None,
            Some("g3".to_string()),
            None,
            base_time,
        ),
        create_message_detail(
            5,
            1,
            "reasoning",
            "Reasoning 4",
            None,
            Some("g4".to_string()),
            None,
            base_time,
        ),
    ];

    let result = process_message_versions(messages);
    let ids: Vec<i64> = result.iter().map(|message| message.id).collect();
    assert_eq!(ids, vec![1, 2, 3, 4, 5]);
}

#[tokio::test]
async fn test_equal_timestamps_same_group_still_put_reasoning_before_response() {
    let base_time =
        chrono::DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z").unwrap().with_timezone(&Utc);
    let group_id = Uuid::new_v4().to_string();

    let messages = vec![
        create_message_detail(1, 1, "user", "Question 1", None, None, None, base_time),
        create_message_detail(
            2,
            1,
            "response",
            "Response 1",
            None,
            Some(group_id.clone()),
            None,
            base_time + chrono::Duration::seconds(1),
        ),
        create_message_detail(
            3,
            1,
            "reasoning",
            "Reasoning 1",
            None,
            Some(group_id),
            None,
            base_time + chrono::Duration::seconds(1),
        ),
    ];

    let result = process_message_versions(messages);
    let ids: Vec<i64> = result.iter().map(|message| message.id).collect();
    assert_eq!(ids, vec![1, 3, 2]);
}

#[tokio::test]
async fn test_local_reasoning_response_tie_break_does_not_reorder_other_groups() {
    let base_time =
        chrono::DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z").unwrap().with_timezone(&Utc);

    let messages = vec![
        create_message_detail(1, 1, "user", "Question 1", None, None, None, base_time),
        create_message_detail(
            2,
            1,
            "response",
            "Response 1",
            None,
            Some("g1".to_string()),
            None,
            base_time + chrono::Duration::seconds(1),
        ),
        create_message_detail(
            3,
            1,
            "response",
            "Response 2",
            None,
            Some("g2".to_string()),
            None,
            base_time + chrono::Duration::seconds(2),
        ),
        create_message_detail(
            4,
            1,
            "reasoning",
            "Reasoning 2",
            None,
            Some("g2".to_string()),
            None,
            base_time + chrono::Duration::seconds(2),
        ),
        create_message_detail(
            5,
            1,
            "response",
            "Response 3",
            None,
            Some("g3".to_string()),
            None,
            base_time + chrono::Duration::seconds(2),
        ),
        create_message_detail(
            6,
            1,
            "reasoning",
            "Reasoning 4",
            None,
            Some("g4".to_string()),
            None,
            base_time + chrono::Duration::seconds(2),
        ),
    ];

    let result = process_message_versions(messages);
    let ids: Vec<i64> = result.iter().map(|message| message.id).collect();
    assert_eq!(ids, vec![1, 2, 4, 3, 5, 6]);
}

#[tokio::test]
async fn test_equal_timestamp_interleaved_groups_use_total_order() {
    let base_time =
        chrono::DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z").unwrap().with_timezone(&Utc);

    let messages = vec![
        create_message_detail(
            1,
            1,
            "response",
            "Response 1",
            None,
            Some("g1".to_string()),
            None,
            base_time,
        ),
        create_message_detail(
            2,
            1,
            "response",
            "Response 2",
            None,
            Some("g2".to_string()),
            None,
            base_time,
        ),
        create_message_detail(
            3,
            1,
            "reasoning",
            "Reasoning 1",
            None,
            Some("g1".to_string()),
            None,
            base_time,
        ),
    ];

    let result = process_message_versions(messages);
    let ids: Vec<i64> = result.iter().map(|message| message.id).collect();
    assert_eq!(ids, vec![3, 1, 2]);
}

/// 测试多个 reasoning+response 组的排序
#[tokio::test]
async fn test_multiple_reasoning_response_groups() {
    let base_time =
        chrono::DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z").unwrap().with_timezone(&Utc);
    let group1_id = Uuid::new_v4().to_string();
    let group2_id = Uuid::new_v4().to_string();

    let messages = vec![
        // 第一轮对话
        create_message_detail(1, 1, "user", "Question 1", None, None, None, base_time),
        create_message_detail(
            2,
            1,
            "reasoning",
            "Reasoning 1",
            None,
            Some(group1_id.clone()),
            None,
            base_time + chrono::Duration::seconds(1),
        ),
        create_message_detail(
            3,
            1,
            "response",
            "Response 1",
            None,
            Some(group1_id.clone()),
            None,
            base_time + chrono::Duration::seconds(2),
        ),
        // 第二轮对话
        create_message_detail(
            4,
            1,
            "user",
            "Question 2",
            None,
            None,
            None,
            base_time + chrono::Duration::seconds(10),
        ),
        create_message_detail(
            5,
            1,
            "reasoning",
            "Reasoning 2",
            None,
            Some(group2_id.clone()),
            None,
            base_time + chrono::Duration::seconds(11),
        ),
        create_message_detail(
            6,
            1,
            "response",
            "Response 2",
            None,
            Some(group2_id.clone()),
            None,
            base_time + chrono::Duration::seconds(12),
        ),
    ];

    let result = process_message_versions(messages);

    assert_eq!(result.len(), 6);
    assert_eq!(result[0].message_type, "user");
    assert_eq!(result[1].message_type, "reasoning");
    assert_eq!(result[2].message_type, "response");
    assert_eq!(result[3].message_type, "user");
    assert_eq!(result[4].message_type, "reasoning");
    assert_eq!(result[5].message_type, "response");
}

/// 测试 reasoning+response 带重发的情况
#[tokio::test]
async fn test_reasoning_response_with_regeneration() {
    let base_time =
        chrono::DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z").unwrap().with_timezone(&Utc);
    let group1_id = Uuid::new_v4().to_string();
    let group2_id = Uuid::new_v4().to_string();

    let messages = vec![
        create_message_detail(1, 1, "user", "What is 2+2?", None, None, None, base_time),
        // 第一组（原始）
        create_message_detail(
            2,
            1,
            "reasoning",
            "Wrong reasoning",
            None,
            Some(group1_id.clone()),
            None,
            base_time + chrono::Duration::seconds(1),
        ),
        create_message_detail(
            3,
            1,
            "response",
            "Wrong answer",
            None,
            Some(group1_id.clone()),
            None,
            base_time + chrono::Duration::seconds(2),
        ),
        // 第二组（重发）
        create_message_detail(
            4,
            1,
            "reasoning",
            "Correct reasoning",
            Some(2),
            Some(group2_id.clone()),
            Some(group1_id.clone()),
            base_time + chrono::Duration::seconds(3),
        ),
        create_message_detail(
            5,
            1,
            "response",
            "Correct answer: 4",
            Some(3),
            Some(group2_id.clone()),
            Some(group1_id),
            base_time + chrono::Duration::seconds(4),
        ),
    ];

    let result = process_message_versions(messages);

    // 两组都保留，按时间排序，每组内 reasoning 在 response 之前
    let types: Vec<&str> = result.iter().map(|m| m.message_type.as_str()).collect();
    assert_eq!(types, vec!["user", "reasoning", "response", "reasoning", "response"]);
    assert_eq!(result[3].content, "Correct reasoning");
    assert_eq!(result[4].content, "Correct answer: 4");
}
