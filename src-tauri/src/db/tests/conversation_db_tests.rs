//! ConversationRepository 测试
//!
//! 对应源文件: `db/conversation_db.rs` 中的 `ConversationRepository`
//!
//! ## 测试隔离性
//! 所有测试使用 `Connection::open_in_memory()` 内存数据库，
//! 不会读写任何磁盘文件，确保与项目真实数据完全隔离。

use super::test_helpers::*;
use crate::db::conversation_db::*;
use chrono::Utc;
use rusqlite::Connection;

#[test]
fn test_butler_unread_uses_the_final_answer_for_internal_callbacks() {
    let (db, conn) = ConversationDatabase::shared_in_memory();
    db.create_tables().unwrap();
    conn.execute_batch(r#"INSERT INTO conversation(id,name,conversation_kind) VALUES(10,'总管家','butler_main');
        INSERT INTO butler_main_state(butler_conversation_id) VALUES(10);
        INSERT INTO message(id,conversation_id,message_type,content,metadata_json,finish_time) VALUES
        (1,10,'user','你好',NULL,NULL),
        (2,10,'response','上次答复',NULL,'now'),
        (3,10,'user','定时任务等待裁决','{"origin":"internal"}',NULL),
        (4,10,'response','核对🔎[[NO_REPLY]]','{"agent_final":{"start":3}}','now'),
        (5,10,'user','下一次裁决','{"origin":"internal"}',NULL),
        (6,10,'response','正在核对','{"agent_final":{"text":"  [[NO_REPLY]]\n"}}','now'),
        (7,10,'user','旧版审批','{"origin":"internal"}',NULL),
        (8,10,'response','查证[[NO_REPLY]]','{"agent_activities":[{"kind":"tool","content_offset":2}]}','now');
        INSERT INTO butler_read_reply(message_id) VALUES(2);"#).unwrap();
    let repo = db.conversation_repo().unwrap();
    let preview = || repo.butler_contact_previews().unwrap().remove(0);
    let row = preview();
    assert_eq!(row["unread"], false);
    assert_eq!(row["replyId"], 2);
    assert_eq!(row["messageId"], 2);
    assert_eq!(row["preview"], "上次答复");
    for id in [4, 6, 8] {
        assert_eq!(repo.public_butler_reply(10, id).unwrap(), None);
    }

    conn.execute_batch(r#"INSERT INTO message(id,conversation_id,message_type,content,metadata_json,finish_time) VALUES
        (9,10,'user','回调','{"origin":"internal"}',NULL),
        (10,10,'response','核对🔎审批已完成','{"agent_final":{"start":3}}','now');"#).unwrap();
    let row = preview();
    assert_eq!(row["unread"], true);
    assert_eq!(row["replyId"], 10);
    assert_eq!(row["preview"], "审批已完成");
    assert_eq!(repo.public_butler_reply(10, 10).unwrap().as_deref(), Some("审批已完成"));
    assert_eq!(crate::db::butler_contact::mark_read(&conn, 10, 10).unwrap(), 1);
    assert_eq!(preview()["unread"], false);
}

#[test]
fn test_butler_unread_follows_turns_across_background_deliveries() {
    let (db, conn) = ConversationDatabase::shared_in_memory();
    db.create_tables().unwrap();
    conn.execute_batch(r#"INSERT INTO conversation(id,assistant_id,name,conversation_kind) VALUES(10,1,'助手','butler_contact');
        INSERT INTO message(id,conversation_id,message_type,content,metadata_json,finish_time) VALUES
        (1,10,'user','提问',NULL,NULL),
        (2,10,'response','准备查找','{"agent_final":{"start":0}}','now'),
        (3,10,'user','后台触发','{"origin":"scheduled_task","role":"trigger"}',NULL),
        (4,10,'response','新闻','{"origin":"scheduled_task","role":"result"}','now'),
        (5,10,'response','查找中','{"agent_final":{"text":"查找结果"}}','now'),
        (6,10,'user','协作','{"origin":"butler_peer","audience":"peer"}',NULL),
        (7,10,'user','后台触发','{"origin":"butler_proactive","role":"trigger"}',NULL),
        (8,10,'response','简报','{"origin":"butler_proactive","role":"result"}','now'),
        (9,10,'response','仅协作者可见',NULL,'now'),
        (10,10,'user','回调','{"origin":"internal"}',NULL),
        (11,10,'response','已取消','{"end_reason":"cancelled"}','now'),
        (12,10,'user','回调','{"origin":"internal"}',NULL),
        (13,10,'response','无正文','{"agent_final":{"start":3}}','now'),
        (14,10,'user','回调','{"origin":"internal"}',NULL),
        (15,10,'response','尚未完成',NULL,NULL);"#).unwrap();
    let repo = db.conversation_repo().unwrap();
    for id in [2, 9, 11, 13, 15] {
        assert_eq!(repo.public_butler_reply(10, id).unwrap(), None, "message {id}");
    }
    for (id, text) in [(4, "新闻"), (5, "查找结果"), (8, "简报")] {
        assert_eq!(repo.public_butler_reply(10, id).unwrap().as_deref(), Some(text));
    }
    let preview = || repo.butler_contact_previews().unwrap().remove(0);
    assert_eq!(preview()["preview"], "简报");
    assert_eq!(preview()["replyId"], 8);
    conn.execute_batch("INSERT INTO butler_read_reply(message_id) VALUES(5),(8);").unwrap();
    assert_eq!(preview()["unread"], true);
    assert_eq!(crate::db::butler_contact::mark_read(&conn, 10, 8).unwrap(), 1);
    assert_eq!(preview()["unread"], false);
}

#[test]
fn test_butler_unread_keeps_visible_answer_before_silent_tools_only_for_user_turns() {
    let (db, conn) = ConversationDatabase::shared_in_memory();
    db.create_tables().unwrap();
    conn.execute_batch(r#"INSERT INTO conversation(id,assistant_id,name,conversation_kind) VALUES(10,1,'助手','butler_contact');
        INSERT INTO message(id,conversation_id,message_type,content,metadata_json,finish_time) VALUES
        (1,10,'user','提问',NULL,NULL),
        (2,10,'response','总结<!-- MCP_TOOL_CALL:{"tool_name":"butler_memory"} -->',NULL,'now'),
        (3,10,'tool_result','原始工具数据',NULL,'now'),
        (4,10,'response','[[NO_REPLY]]',NULL,'now'),
        (5,10,'user','继续',NULL,NULL),
        (6,10,'response','查🔎结果[[NO_REPLY]]','{"agent_final":{"start":4},"agent_activities":[{"kind":"command","content_offset":2},{"kind":"tool","content_offset":4}]}','now'),
        (7,10,'user','后台审批','{"origin":"internal"}',NULL),
        (8,10,'response','核对[[NO_REPLY]]','{"agent_final":{"start":2},"agent_activities":[{"kind":"tool","content_offset":2}]}','now');"#).unwrap();
    let repo = db.conversation_repo().unwrap();
    assert_eq!(repo.public_butler_reply(10, 4).unwrap().as_deref(), Some("总结"));
    assert_eq!(repo.public_butler_reply(10, 6).unwrap().as_deref(), Some("结果"));
    assert_eq!(repo.public_butler_reply(10, 8).unwrap(), None);
    let row = repo.butler_contact_previews().unwrap().remove(0);
    assert_eq!(row["preview"], "结果");
    assert_eq!(row["replyId"], 6);
    assert_eq!(crate::db::butler_contact::mark_read(&conn, 10, 6).unwrap(), 2);
    assert_eq!(repo.butler_contact_previews().unwrap()[0]["unread"], false);
}

#[test]
fn test_contact_recovery_keeps_receipts_and_only_marks_the_displayed_reply() {
    use crate::db::butler_contact;
    let (db, conn) = ConversationDatabase::shared_in_memory();
    db.create_tables().unwrap();
    conn.execute_batch("INSERT INTO conversation(id,assistant_id,name,conversation_kind,created_time,updated_time) VALUES
        (1471,1,'旧助手','butler_contact','2026-11-05','2026-12-12'),
        (1882,1,'快速使用助手','butler_contact','2026-12-07','2026-12-10'),
        (2000,1,'旧助手2','butler_contact','2026-11-10','2026-12-11'),
        (2200,1,'主动重开','butler_contact_archive','2026-11-09','2026-12-10');
        INSERT INTO message(id,conversation_id,message_type,content,finish_time) VALUES
        (1,1882,'response','已读','now'),(2,1471,'response','新闻','now'),
        (3,1471,'response','[[NO_REPLY]]','now'),(4,1471,'response','下一条','now'),
        (5,2000,'response','其他','now'),(6,2200,'response','不应提醒','now');
        INSERT INTO butler_read_reply(message_id) VALUES(1);").unwrap();
    db.create_tables().unwrap();
    db.create_tables().unwrap();
    let repo = db.conversation_repo().unwrap();
    assert_eq!(repo.open_butler_contact(1, "快速使用助手").unwrap(), 1882);
    let preview = || {
        let mut rows = repo.butler_contact_previews().unwrap();
        butler_contact::append_recovered(&conn, &mut rows).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["conversationId"], 1882);
        assert_eq!(rows[0]["unread"], false);
        rows.remove(0)
    };
    assert_eq!(preview()["recovered"], serde_json::json!({"conversationId":1471,"messageId":2,"title":"旧助手","count":3}));
    assert_eq!(butler_contact::mark_recovered_read(&conn, 2000, 2).unwrap(), 0);
    assert_eq!(butler_contact::mark_recovered_read(&conn, 1471, 3).unwrap(), 0);
    assert_eq!(butler_contact::mark_recovered_read(&conn, 1471, 4).unwrap(), 1);
    assert_eq!(preview()["recovered"]["messageId"], 2);
    assert_eq!(preview()["recovered"]["count"], 2);
    assert_eq!(butler_contact::mark_recovered_read(&conn, 1471, 2).unwrap(), 1);
    assert_eq!(preview()["recovered"]["conversationId"], 2000);
    assert_eq!(butler_contact::mark_recovered_read(&conn, 2000, 5).unwrap(), 1);
    assert!(preview()["recovered"].is_null());
    assert_eq!(conn.query_row("SELECT count(*) FROM message", [], |r| r.get::<_, i64>(0)).unwrap(), 6);
}

// ============================================================================
// ConversationRepository CRUD 测试
// ============================================================================

/// 测试对话的完整 CRUD 生命周期
///
/// 验证内容：
/// - Create: 创建对话后返回有效 ID
/// - Read: 能够根据 ID 读取完整对话信息
/// - Update: 修改对话名称后持久化成功
/// - Delete: 删除后无法再读取到该对话
#[test]
fn test_conversation_crud() {
    let conn = create_test_db();
    let repo = ConversationRepository::new(conn);

    // Test create
    let conversation = create_test_conversation(&repo);
    assert!(conversation.id > 0);
    assert_eq!(conversation.name, "Test Conversation");

    // Test read
    let read_conversation = repo.read(conversation.id).unwrap().unwrap();
    assert_eq!(read_conversation.id, conversation.id);
    assert_eq!(read_conversation.name, "Test Conversation");

    // Test update
    let mut updated_conversation = read_conversation.clone();
    updated_conversation.name = "Updated Conversation".to_string();
    repo.update(&updated_conversation).unwrap();

    let updated_read = repo.read(conversation.id).unwrap().unwrap();
    assert_eq!(updated_read.name, "Updated Conversation");

    // Test delete
    repo.delete(conversation.id).unwrap();
    let deleted_read = repo.read(conversation.id).unwrap();
    assert!(deleted_read.is_none());
}

/// 测试对话列表分页查询
///
/// 验证内容：
/// - 创建多个对话后，list 能正确返回所有对话
/// - 分页参数 (page, per_page) 正常工作
#[test]
fn test_conversation_list() {
    let conn = create_test_db();
    let repo = ConversationRepository::new(conn);

    // 创建多个对话
    for i in 1..=3 {
        let conversation = build_test_conversation(format!("Conversation {}", i), Some(i));
        repo.create(&conversation).unwrap();
    }

    // list 需要分页参数: page, per_page
    let conversations = repo.list(1, 10).unwrap();
    assert_eq!(conversations.len(), 3);
}

/// 测试不关联助手的对话
///
/// 验证内容：
/// - assistant_id 为 None 时能正确创建和读取
/// - 确保 nullable 字段处理正确
#[test]
fn test_conversation_with_none_assistant() {
    let conn = create_test_db();
    let repo = ConversationRepository::new(conn);

    let conversation = build_test_conversation("No Assistant", None);
    let created = repo.create(&conversation).unwrap();

    let read = repo.read(created.id).unwrap().unwrap();
    assert!(read.assistant_id.is_none());
}

/// 测试对话名称的 Unicode 支持
///
/// 验证内容：
/// - 中文、emoji 等特殊字符能正确存储和读取
/// - UTF-8 编码处理正确
#[test]
fn test_conversation_unicode_name() {
    let conn = create_test_db();
    let repo = ConversationRepository::new(conn);

    let conversation = build_test_conversation("中文对话名称 🎉", Some(1));
    let created = repo.create(&conversation).unwrap();

    let read = repo.read(created.id).unwrap().unwrap();
    assert_eq!(read.name, "中文对话名称 🎉");
}

// ============================================================================
// ConversationRepository 特殊更新操作测试
// ============================================================================

/// 测试批量更新对话的 assistant_id
///
/// 验证内容：
/// - 当助手被删除时，所有关联该助手的对话需要更新 assistant_id
/// - update_assistant_id 能正确批量更新所有匹配的对话
#[test]
fn test_conversation_update_assistant_id() {
    let conn = create_test_db();
    let repo = ConversationRepository::new(conn);

    // 创建多个关联同一助手的对话
    for i in 1..=3 {
        let conversation = build_test_conversation(format!("Conversation {}", i), Some(100));
        repo.create(&conversation).unwrap();
    }

    // 批量更新 assistant_id: 100 -> None (模拟助手被删除)
    repo.update_assistant_id(100, None).unwrap();

    // 验证所有对话的 assistant_id 都已更新
    let conversations = repo.list(1, 10).unwrap();
    assert_eq!(conversations.len(), 3);
    for conv in conversations {
        assert!(conv.assistant_id.is_none());
    }
}

/// 测试单独更新对话名称
///
/// 验证内容：
/// - update_name 只更新名称，不影响其他字段
/// - 与 update 方法的区别：update_name 更轻量，只更新一个字段
#[test]
fn test_conversation_update_name() {
    let conn = create_test_db();
    let repo = ConversationRepository::new(conn);

    let conversation = build_test_conversation("Original Name", Some(1));
    let created = repo.create(&conversation).unwrap();

    // 使用 update_name 只更新名称
    let mut updated = created.clone();
    updated.name = "New Name".to_string();
    repo.update_name(&updated).unwrap();

    let read = repo.read(created.id).unwrap().unwrap();
    assert_eq!(read.name, "New Name");
    assert_eq!(read.assistant_id, Some(1)); // assistant_id 保持不变
}

// ============================================================================
// 异常情况和边界测试
// ============================================================================

/// 测试读取不存在的对话
///
/// 验证内容：
/// - 读取不存在的 ID 应返回 None，而不是错误
/// - 确保不会 panic
#[test]
fn test_conversation_read_nonexistent() {
    let conn = create_test_db();
    let repo = ConversationRepository::new(conn);

    // 读取不存在的 ID
    let result = repo.read(99999).unwrap();
    assert!(result.is_none());
}

/// 测试删除不存在的对话
///
/// 验证内容：
/// - 删除不存在的 ID 不应报错（SQLite DELETE 对不存在的行不报错）
/// - 操作应该是幂等的
#[test]
fn test_conversation_delete_nonexistent() {
    let conn = create_test_db();
    let repo = ConversationRepository::new(conn);

    // 删除不存在的 ID，不应报错
    let result = repo.delete(99999);
    assert!(result.is_ok());
}

/// 测试空名称的对话
///
/// 验证内容：
/// - 空字符串作为名称应该能正常存储
/// - 这是边界情况，UI 层应该阻止，但 DB 层应该能处理
#[test]
fn test_conversation_empty_name() {
    let conn = create_test_db();
    let repo = ConversationRepository::new(conn);

    let conversation = build_test_conversation("", None);
    let created = repo.create(&conversation).unwrap();

    let read = repo.read(created.id).unwrap().unwrap();
    assert_eq!(read.name, "");
}

/// 测试超长名称的对话
///
/// 验证内容：
/// - SQLite TEXT 类型没有长度限制
/// - 超长字符串应该能正常存储和读取
#[test]
fn test_conversation_very_long_name() {
    let conn = create_test_db();
    let repo = ConversationRepository::new(conn);

    let long_name = "A".repeat(10000); // 10000 个字符
    let conversation = build_test_conversation(long_name.clone(), None);
    let created = repo.create(&conversation).unwrap();

    let read = repo.read(created.id).unwrap().unwrap();
    assert_eq!(read.name.len(), 10000);
}

/// 测试分页边界情况
///
/// 验证内容：
/// - 空数据库查询应返回空列表
/// - 超出范围的页码应返回空列表
#[test]
fn test_conversation_list_empty_and_out_of_range() {
    let conn = create_test_db();
    let repo = ConversationRepository::new(conn);

    // 空数据库
    let empty_list = repo.list(1, 10).unwrap();
    assert!(empty_list.is_empty());

    // 创建一些数据
    for i in 1..=3 {
        let conversation = build_test_conversation(format!("Conversation {}", i), None);
        repo.create(&conversation).unwrap();
    }

    // 超出范围的页码
    let out_of_range = repo.list(100, 10).unwrap();
    assert!(out_of_range.is_empty());

    // 第一页应该有数据
    let first_page = repo.list(1, 2).unwrap();
    assert_eq!(first_page.len(), 2);

    // 第二页应该有剩余数据
    let second_page = repo.list(2, 2).unwrap();
    assert_eq!(second_page.len(), 1);
}

/// 测试特殊字符处理
///
/// 验证内容：
/// - SQL 注入尝试应被正确转义
/// - 特殊字符如引号、反斜杠应正确存储
#[test]
fn test_conversation_special_characters() {
    let conn = create_test_db();
    let repo = ConversationRepository::new(conn);

    let special_names = vec![
        "Name with 'single quotes'",
        "Name with \"double quotes\"",
        "Name with \\ backslash",
        "Name with\nnewline",
        "Name with\ttab",
        "'; DROP TABLE conversation; --", // SQL 注入尝试
    ];

    for name in special_names {
        let conversation = build_test_conversation(name, None);
        let created = repo.create(&conversation).unwrap();
        let read = repo.read(created.id).unwrap().unwrap();
        assert_eq!(read.name, name);
    }
}

/// 测试隐藏的 butler 会话不会出现在普通会话列表中
#[test]
fn test_conversation_list_excludes_hidden_butler_conversations() {
    let conn = create_test_db();
    let repo = ConversationRepository::new(conn);

    let visible = build_test_conversation("Visible Conversation", None);
    let visible = repo.create(&visible).unwrap();

    let mut hidden_task = build_test_conversation("Hidden Butler Task", None);
    hidden_task.conversation_kind = "butler_task".to_string();
    hidden_task.is_hidden_from_normal_chat_list = true;
    hidden_task.source_task_title = Some("Write release notes".to_string());
    repo.create(&hidden_task).unwrap();

    let conversations = repo.list(1, 10).unwrap();
    assert_eq!(conversations.len(), 1);
    assert_eq!(conversations[0].id, visible.id);
    assert!(!conversations[0].is_hidden_from_normal_chat_list);
}

/// 测试按 butler 父会话查询时会返回隐藏的任务会话
#[test]
fn test_list_by_parent_butler_conversation_id_includes_hidden_tasks() {
    let conn = create_test_db();
    let repo = ConversationRepository::new(conn);

    let mut butler_main = build_test_conversation("Butler Main", None);
    butler_main.conversation_kind = "butler_main".to_string();
    butler_main.is_hidden_from_normal_chat_list = true;
    let butler_main = repo.create(&butler_main).unwrap();

    let mut task_a = build_test_conversation("Task A", None);
    task_a.conversation_kind = "butler_task".to_string();
    task_a.parent_butler_conversation_id = Some(butler_main.id);
    task_a.is_hidden_from_normal_chat_list = true;
    let task_a = repo.create(&task_a).unwrap();

    let mut task_b = build_test_conversation("Task B", None);
    task_b.conversation_kind = "butler_task".to_string();
    task_b.parent_butler_conversation_id = Some(butler_main.id);
    task_b.is_hidden_from_normal_chat_list = true;
    let task_b = repo.create(&task_b).unwrap();

    let mut other_main = build_test_conversation("Other Butler Main", None);
    other_main.conversation_kind = "butler_main".to_string();
    other_main.is_hidden_from_normal_chat_list = true;
    let other_main = repo.create(&other_main).unwrap();

    let mut other_task = build_test_conversation("Other Task", None);
    other_task.conversation_kind = "butler_task".to_string();
    other_task.parent_butler_conversation_id = Some(other_main.id);
    other_task.is_hidden_from_normal_chat_list = true;
    repo.create(&other_task).unwrap();

    let mut task_ids = repo
        .list_by_parent_butler_conversation_id(butler_main.id)
        .unwrap()
        .into_iter()
        .map(|conversation| {
            assert!(conversation.is_hidden_from_normal_chat_list);
            assert_eq!(conversation.parent_butler_conversation_id, Some(butler_main.id));
            conversation.id
        })
        .collect::<Vec<_>>();
    task_ids.sort_unstable();

    let mut expected = vec![task_a.id, task_b.id];
    expected.sort_unstable();
    assert_eq!(task_ids, expected);
}

#[test]
fn test_list_reconcilable_butler_task_conversation_ids_filters_terminal_tasks() {
    let conn = create_test_db();

    let mut running_task = build_test_conversation("Running Task", None);
    running_task.conversation_kind = "butler_task".to_string();
    running_task.butler_task_status = Some("running".to_string());

    let mut cancelled_without_result = build_test_conversation("Cancelled Task", None);
    cancelled_without_result.conversation_kind = "butler_task".to_string();
    cancelled_without_result.butler_task_status = Some("cancelled".to_string());
    cancelled_without_result.butler_task_finalized_at = Some(Utc::now());

    let mut finished_task = build_test_conversation("Finished Task", None);
    finished_task.conversation_kind = "butler_task".to_string();
    finished_task.butler_task_status = Some("succeeded".to_string());
    finished_task.butler_task_finalized_at = Some(Utc::now());

    let _ = conn
        .execute(
            "INSERT INTO conversation (
                name, assistant_id, created_time, updated_time, conversation_kind,
                parent_butler_conversation_id, source_task_title, is_hidden_from_normal_chat_list,
                channel_source, butler_task_status, butler_task_summary, butler_task_finalized_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            (
                &running_task.name,
                &running_task.assistant_id,
                &running_task.created_time.to_rfc3339(),
                &running_task.updated_time.to_rfc3339(),
                &running_task.conversation_kind,
                &running_task.parent_butler_conversation_id,
                &running_task.source_task_title,
                &(running_task.is_hidden_from_normal_chat_list as i64),
                &running_task.channel_source,
                &running_task.butler_task_status,
                &running_task.butler_task_summary,
                &running_task.butler_task_finalized_at.map(|value| value.to_rfc3339()),
            ),
        )
        .unwrap();
    let running_task_id = conn.last_insert_rowid();

    conn.execute(
        "INSERT INTO conversation (
            name, assistant_id, created_time, updated_time, conversation_kind,
            parent_butler_conversation_id, source_task_title, is_hidden_from_normal_chat_list,
            channel_source, butler_task_status, butler_task_summary, butler_task_finalized_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        (
            &cancelled_without_result.name,
            &cancelled_without_result.assistant_id,
            &cancelled_without_result.created_time.to_rfc3339(),
            &cancelled_without_result.updated_time.to_rfc3339(),
            &cancelled_without_result.conversation_kind,
            &cancelled_without_result.parent_butler_conversation_id,
            &cancelled_without_result.source_task_title,
            &(cancelled_without_result.is_hidden_from_normal_chat_list as i64),
            &cancelled_without_result.channel_source,
            &cancelled_without_result.butler_task_status,
            &cancelled_without_result.butler_task_summary,
            &cancelled_without_result.butler_task_finalized_at.map(|value| value.to_rfc3339()),
        ),
    )
    .unwrap();
    let cancelled_task_id = conn.last_insert_rowid();

    conn.execute(
        "INSERT INTO conversation (
            name, assistant_id, created_time, updated_time, conversation_kind,
            parent_butler_conversation_id, source_task_title, is_hidden_from_normal_chat_list,
            channel_source, butler_task_status, butler_task_summary, butler_task_finalized_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        (
            &finished_task.name,
            &finished_task.assistant_id,
            &finished_task.created_time.to_rfc3339(),
            &finished_task.updated_time.to_rfc3339(),
            &finished_task.conversation_kind,
            &finished_task.parent_butler_conversation_id,
            &finished_task.source_task_title,
            &(finished_task.is_hidden_from_normal_chat_list as i64),
            &finished_task.channel_source,
            &finished_task.butler_task_status,
            &finished_task.butler_task_summary,
            &finished_task.butler_task_finalized_at.map(|value| value.to_rfc3339()),
        ),
    )
    .unwrap();
    let finished_task_id = conn.last_insert_rowid();

    conn.execute(
        "INSERT INTO butler_task_result (
            task_conversation_id, handoff_mode, payload_json, summary, structured_output_json,
            evidence_json, artifact_refs_json, followup_suggestions_json, final_message_id,
            created_time, updated_time
         ) VALUES (?1, NULL, NULL, ?2, NULL, NULL, NULL, NULL, NULL, ?3, ?3)",
        (finished_task_id, "done", Utc::now().to_rfc3339()),
    )
    .unwrap();

    let repo = ConversationRepository::new(conn);

    let mut ids = repo.list_reconcilable_butler_task_conversation_ids().unwrap();
    ids.sort_unstable();

    assert_eq!(ids, vec![running_task_id, cancelled_task_id]);
}

#[test]
fn test_list_butler_task_conversation_ids_pending_followup_only_returns_pending_rows() {
    let conn = create_test_db();
    let now = Utc::now().to_rfc3339();

    conn.execute(
        "INSERT INTO butler_task_result (
            task_conversation_id, handoff_mode, payload_json, summary, structured_output_json,
            evidence_json, artifact_refs_json, followup_suggestions_json, followup_status,
            handoff_message_id, final_message_id, created_time, updated_time
         ) VALUES
            (101, NULL, NULL, NULL, NULL, NULL, NULL, NULL, 'pending', NULL, NULL, ?1, ?1),
            (102, NULL, NULL, NULL, NULL, NULL, NULL, NULL, 'handoff_injected', 9001, NULL, ?1, ?1),
            (103, NULL, NULL, NULL, NULL, NULL, NULL, NULL, 'enqueued', 9002, NULL, ?1, ?1),
            (104, NULL, NULL, NULL, NULL, NULL, NULL, NULL, 'dispatching', 9003, NULL, ?1, ?1)",
        [&now],
    )
    .unwrap();

    let repo = ConversationRepository::new(conn);
    let ids = repo.list_butler_task_conversation_ids_pending_followup().unwrap();

    assert_eq!(ids, vec![101, 102]);
}

#[test]
fn test_try_claim_task_result_followup_only_claims_once() {
    let conn = create_test_db();
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO butler_task_result (
            task_conversation_id, handoff_mode, payload_json, summary, structured_output_json,
            evidence_json, artifact_refs_json, followup_suggestions_json, followup_status,
            handoff_message_id, final_message_id, created_time, updated_time
         ) VALUES (?1, NULL, NULL, NULL, NULL, NULL, NULL, NULL, 'pending', NULL, NULL, ?2, ?2)",
        (201, &now),
    )
    .unwrap();

    let repo = ButlerRepository::new(conn);
    assert!(repo.try_claim_task_result_followup(201, Some(9101), "claim-a", false).unwrap());
    assert!(!repo.try_claim_task_result_followup(201, Some(9102), "claim-b", false).unwrap());

    let result = repo.get_task_result(201).unwrap().unwrap();
    assert_eq!(result.followup_status.as_deref(), Some("dispatching"));
    assert_eq!(result.handoff_message_id, Some(9101));
}

/// 发送中崩溃后：遗留的 dispatching 可被重新接手，旧执行者不能再覆盖新状态
#[test]
fn test_stale_dispatching_followup_can_be_reclaimed_and_old_claim_is_fenced() {
    let conn = create_test_db();
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO butler_task_result (
            task_conversation_id, followup_status, handoff_message_id, created_time, updated_time
         ) VALUES (?1, 'pending', NULL, ?2, ?2)",
        (301, &now),
    )
    .unwrap();
    let repo = ButlerRepository::new(conn);
    assert!(repo.try_claim_task_result_followup(301, None, "old", false).unwrap());
    // 旧执行者已注入结果消息后崩溃
    assert!(repo.update_task_result_followup_state_if_claimed(301, "handoff_injected", Some(77), "old").unwrap());
    assert!(repo.try_claim_task_result_followup(301, None, "old-2", false).unwrap(), "handoff_injected 可领取");
    // 模拟 dispatching 遗留：普通领取拒绝，确认非本进程在途后可接手
    assert!(!repo.try_claim_task_result_followup(301, None, "new", false).unwrap());
    assert!(repo.try_claim_task_result_followup(301, None, "new", true).unwrap());

    // 旧执行者的写入被拒绝
    assert!(!repo.update_task_result_followup_state_if_claimed(301, "pending", None, "old-2").unwrap());
    let result = repo.get_task_result(301).unwrap().unwrap();
    assert_eq!(result.followup_status.as_deref(), Some("dispatching"));
    assert_eq!(result.handoff_message_id, Some(77), "接手时保留已注入的结果消息，避免重复展示");

    // 续跑开始只记为 continuing；中途退出后可被重新接手
    assert!(repo.update_task_result_followup_state_if_claimed(301, "continuing", Some(77), "new").unwrap());
    assert!(!repo.try_claim_task_result_followup(301, None, "x", false).unwrap());
    assert!(repo.try_claim_task_result_followup(301, None, "resume", true).unwrap());
    assert!(repo.update_task_result_followup_state_if_claimed(301, "enqueued", Some(77), "resume").unwrap());
    assert!(!repo.try_claim_task_result_followup(301, None, "late", true).unwrap(), "已送达不再领取");
}

/// 结果与任务结束状态一起保存：任一步失败都整体回滚
#[test]
fn test_save_terminal_task_result_is_atomic() {
    let conn = create_test_db();
    let now = Utc::now();
    conn.execute(
        "INSERT INTO conversation (id, name, conversation_kind, butler_task_status, created_time, updated_time)
         VALUES (401, 'task', 'butler_task', 'running', ?1, ?1)",
        [&now],
    )
    .unwrap();
    let repo = ButlerRepository::new(conn);
    let result = ButlerTaskResult {
        id: 0,
        task_conversation_id: 401,
        handoff_mode: None,
        payload_json: None,
        summary: Some("done".into()),
        structured_output_json: None,
        evidence_json: None,
        artifact_refs_json: None,
        followup_suggestions_json: None,
        followup_status: Some("pending".into()),
        handoff_message_id: None,
        final_message_id: None,
        created_time: now,
        updated_time: now,
    };
    repo.save_terminal_task_result(&result, "succeeded", Some("done"), Some(now)).unwrap();
    assert!(repo.get_task_result(401).unwrap().is_some());
    let status: String = repo
        .conn_for_tests()
        .query_row("SELECT butler_task_status FROM conversation WHERE id = 401", [], |r| r.get(0))
        .unwrap();
    assert_eq!(status, "succeeded");

    // 第二步失败（更新任务状态被拒绝）时，结果也不能单独写入
    repo.conn_for_tests()
        .execute_batch(
            "INSERT INTO conversation (id, name, conversation_kind, butler_task_status, created_time, updated_time)
               VALUES (402, 'task2', 'butler_task', 'running', '2026-11-06T00:00:00Z', '2026-11-06T00:00:00Z');
             CREATE TRIGGER reject_402 BEFORE UPDATE ON conversation WHEN NEW.id = 402
             BEGIN SELECT RAISE(ABORT, 'reject'); END;",
        )
        .unwrap();
    let second = ButlerTaskResult { task_conversation_id: 402, ..result };
    assert!(repo.save_terminal_task_result(&second, "failed", None, Some(now)).is_err());
    assert!(repo.get_task_result(402).unwrap().is_none());
}

/// 测试旧版 conversation 表升级时不会使用 SQLite 不支持的非静态默认值
#[test]
fn test_ensure_conversation_table_migrates_legacy_schema_without_non_constant_default() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute(
        "CREATE TABLE conversation (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            assistant_id INTEGER,
            created_time DATETIME DEFAULT CURRENT_TIMESTAMP
        )",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO conversation (name, assistant_id, created_time) VALUES (?1, ?2, ?3)",
        ("Legacy Conversation", Option::<i64>::None, "2026-03-13T13:37:48Z"),
    )
    .unwrap();

    ensure_conversation_table(&conn).unwrap();

    let updated_time: String = conn
        .query_row(
            "SELECT updated_time FROM conversation WHERE name = ?1",
            ["Legacy Conversation"],
            |row| row.get(0),
        )
        .unwrap();
    let conversation_kind: String = conn
        .query_row(
            "SELECT conversation_kind FROM conversation WHERE name = ?1",
            ["Legacy Conversation"],
            |row| row.get(0),
        )
        .unwrap();
    let is_hidden: i64 = conn
        .query_row(
            "SELECT is_hidden_from_normal_chat_list FROM conversation WHERE name = ?1",
            ["Legacy Conversation"],
            |row| row.get(0),
        )
        .unwrap();

    assert_eq!(updated_time, "2026-03-13T13:37:48Z");
    assert_eq!(conversation_kind, "normal");
    assert_eq!(is_hidden, 0);
}

#[test]
fn test_ensure_conversation_table_rewrites_butler_main_archive_kind() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute(
        "CREATE TABLE conversation (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            assistant_id INTEGER,
            created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_time DATETIME DEFAULT CURRENT_TIMESTAMP,
            conversation_kind TEXT NOT NULL DEFAULT 'normal'
        )",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO conversation (name, assistant_id, created_time, updated_time, conversation_kind)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        (
            "Archived Butler Main",
            Option::<i64>::None,
            "2026-04-11T00:00:00Z",
            "2026-04-11T00:10:00Z",
            "butler_main_archive",
        ),
    )
    .unwrap();

    ensure_conversation_table(&conn).unwrap();

    let conversation_kind: String = conn
        .query_row(
            "SELECT conversation_kind FROM conversation WHERE name = ?1",
            ["Archived Butler Main"],
            |row| row.get(0),
        )
        .unwrap();

    assert_eq!(conversation_kind, "butler_main");
}

/// 验证 ACP 旧表迁移后，ACP 与 Codex thread 可以在同一对话并存。
#[test]
fn test_agent_session_table_migrates_and_isolates_agent_kinds() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute(
        "CREATE TABLE acp_session (
            conversation_id INTEGER PRIMARY KEY,
            session_id TEXT NOT NULL,
            updated_time DATETIME DEFAULT CURRENT_TIMESTAMP
        )",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO acp_session (conversation_id, session_id) VALUES (7, 'acp-old')",
        [],
    )
    .unwrap();

    ensure_agent_session_table(&conn).unwrap();
    conn.execute(
        "INSERT INTO acp_session (conversation_id, agent_kind, session_id) VALUES (7, 'codex_app_server', 'thread-7')",
        [],
    )
    .unwrap();

    let rows: Vec<(String, String)> = conn
        .prepare("SELECT agent_kind, session_id FROM acp_session WHERE conversation_id = 7 ORDER BY agent_kind")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rows, vec![("acp".to_string(), "acp-old".to_string()), ("codex_app_server".to_string(), "thread-7".to_string())]);
}

/// 删除会话时级联清理附件 / 消息 / summary / todo，不留下悬空行
#[test]
fn test_conversation_delete_cascades_children() {
    let conn = create_test_db();

    conn.execute(
        "INSERT INTO conversation (name, assistant_id, created_time) VALUES (?, ?, datetime('now'))",
        ("Cascade Conv", Some(1i64)),
    )
    .unwrap();
    let conversation_id = conn.last_insert_rowid();

    conn.execute(
        "INSERT INTO message (conversation_id, message_type, content, created_time) VALUES (?, ?, ?, datetime('now'))",
        (conversation_id, "user", "hello"),
    )
    .unwrap();
    let message_id = conn.last_insert_rowid();

    conn.execute(
        "INSERT INTO message_attachment (message_id, attachment_type, attachment_url) VALUES (?, ?, ?)",
        (message_id, 1i64, "file:///a.png"),
    )
    .unwrap();
    conn.execute(
        "INSERT INTO conversation_summary (conversation_id, summary, created_time) VALUES (?, ?, datetime('now'))",
        (conversation_id, "sum"),
    )
    .unwrap();
    conn.execute(
        "INSERT INTO conversation_todo (conversation_id, content, status, active_form, created_time, updated_time)
         VALUES (?, ?, 'pending', '', datetime('now'), datetime('now'))",
        (conversation_id, "todo"),
    )
    .unwrap();

    // Keep a sibling conversation so cascade does not wipe the whole DB.
    conn.execute(
        "INSERT INTO conversation (name, assistant_id, created_time) VALUES (?, ?, datetime('now'))",
        ("Keep Me", Some(1i64)),
    )
    .unwrap();
    let keep_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO message (conversation_id, message_type, content, created_time) VALUES (?, ?, ?, datetime('now'))",
        (keep_id, "user", "keep"),
    )
    .unwrap();

    cascade_delete_conversation(&conn, conversation_id).unwrap();

    let conv_left: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM conversation WHERE id = ?",
            [conversation_id],
            |r| r.get(0),
        )
        .unwrap();
    let msg_left: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM message WHERE conversation_id = ?",
            [conversation_id],
            |r| r.get(0),
        )
        .unwrap();
    let att_left: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM message_attachment WHERE message_id = ?",
            [message_id],
            |r| r.get(0),
        )
        .unwrap();
    let summary_left: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM conversation_summary WHERE conversation_id = ?",
            [conversation_id],
            |r| r.get(0),
        )
        .unwrap();
    let todo_left: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM conversation_todo WHERE conversation_id = ?",
            [conversation_id],
            |r| r.get(0),
        )
        .unwrap();
    let keep_msg: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM message WHERE conversation_id = ?",
            [keep_id],
            |r| r.get(0),
        )
        .unwrap();

    assert_eq!(conv_left, 0);
    assert_eq!(msg_left, 0);
    assert_eq!(att_left, 0);
    assert_eq!(summary_left, 0);
    assert_eq!(todo_left, 0);
    assert_eq!(keep_msg, 1);
}

/// Repository::delete 走同一套级联路径
#[test]
fn test_conversation_repo_delete_cascades_messages() {
    let conn = create_test_db();
    conn.execute(
        "INSERT INTO conversation (name, assistant_id, created_time) VALUES (?, ?, datetime('now'))",
        ("Repo Cascade", Some(1i64)),
    )
    .unwrap();
    let conversation_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO message (conversation_id, message_type, content, created_time) VALUES (?, ?, ?, datetime('now'))",
        (conversation_id, "user", "x"),
    )
    .unwrap();

    let repo = ConversationRepository::new(conn);
    repo.delete(conversation_id).unwrap();

    // Re-open via a fresh in-memory DB would be empty; instead verify through
    // cascade_delete_conversation coverage above. Here we only assert the
    // repository delete itself succeeds without erroring on child tables.
    assert!(repo.read(conversation_id).unwrap().is_none());
}

fn agent_session_instance_db() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    ensure_agent_session_table(&conn).unwrap();
    conn
}

fn scoped_agent_session(conn: &Connection, conversation_id: i64, driver: &str, instance: Option<i64>) -> Option<String> {
    ConversationDatabase::get_agent_session_id_for_instance_with_conn(
        conn, conversation_id, driver, instance, "",
    ).unwrap()
}

fn save_scoped_agent_session(conn: &Connection, conversation_id: i64, driver: &str, instance: Option<i64>, session_id: &str) {
    ConversationDatabase::upsert_agent_session_id_for_instance_with_conn(
        conn, conversation_id, driver, instance, session_id, "",
    ).unwrap();
}

/// The persisted owner, rather than the currently selected provider, authorizes restore.
#[test]
fn test_agent_session_instance_same_owner_restores_and_mismatches_do_not() {
    let conn = agent_session_instance_db();
    for driver in ["acp", "codex_app_server", "claude_sdk", "custom_driver"] {
        save_scoped_agent_session(&conn, 7, driver, Some(11), "owned-session");
        assert_eq!(scoped_agent_session(&conn, 7, driver, Some(11)).as_deref(), Some("owned-session"));
        assert_eq!(scoped_agent_session(&conn, 7, driver, Some(12)), None);
        assert_eq!(scoped_agent_session(&conn, 7, driver, None), None);
        assert_eq!(scoped_agent_session(&conn, 8, driver, Some(11)), None);
    }
    assert_eq!(scoped_agent_session(&conn, 7, "unknown_driver", Some(11)), None);
}

/// Existing single-driver latest mapping semantics stay intact, without A/B reuse.
#[test]
fn test_agent_session_instance_switch_replaces_latest_mapping_without_cross_restore() {
    let conn = agent_session_instance_db();
    save_scoped_agent_session(&conn, 7, "codex_app_server", Some(11), "provider-a-thread");
    assert_eq!(scoped_agent_session(&conn, 7, "codex_app_server", Some(12)), None);
    save_scoped_agent_session(&conn, 7, "codex_app_server", Some(12), "provider-b-thread");
    assert_eq!(scoped_agent_session(&conn, 7, "codex_app_server", Some(11)), None);
    assert_eq!(scoped_agent_session(&conn, 7, "codex_app_server", Some(12)).as_deref(), Some("provider-b-thread"));
    save_scoped_agent_session(&conn, 7, "codex_app_server", Some(12), "provider-b-next-thread");
    assert_eq!(scoped_agent_session(&conn, 7, "codex_app_server", Some(12)).as_deref(), Some("provider-b-next-thread"));
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM acp_session", [], |row| row.get(0)).unwrap();
    assert_eq!(count, 1);
}

/// Reads preserve historical resume behavior but cannot manufacture owner evidence.
#[test]
fn test_agent_session_instance_legacy_owner_stamped_only_by_successful_save() {
    let conn = agent_session_instance_db();
    save_scoped_agent_session(&conn, 7, "claude_sdk", None, "legacy-session");
    for requested in [None, Some(11), Some(12)] {
        assert_eq!(scoped_agent_session(&conn, 7, "claude_sdk", requested).as_deref(), Some("legacy-session"));
    }
    let owner: Option<i64> = conn.query_row(
        "SELECT provider_instance_id FROM acp_session WHERE conversation_id = 7 AND agent_kind = 'claude_sdk'",
        [], |row| row.get(0),
    ).unwrap();
    assert_eq!(owner, None, "A failed/interrupted resume must leave ownership unclaimed");
    save_scoped_agent_session(&conn, 7, "claude_sdk", Some(11), "legacy-session");
    assert_eq!(scoped_agent_session(&conn, 7, "claude_sdk", Some(11)).as_deref(), Some("legacy-session"));
    assert_eq!(scoped_agent_session(&conn, 7, "claude_sdk", Some(12)), None);
    assert_eq!(scoped_agent_session(&conn, 7, "claude_sdk", None), None);
}

#[test]
fn test_agent_session_instance_unscoped_write_cannot_erase_established_owner() {
    let conn = agent_session_instance_db();
    save_scoped_agent_session(&conn, 7, "acp", Some(11), "owned-session");
    let error = ConversationDatabase::upsert_agent_session_id_for_instance_with_conn(
        &conn, 7, "acp", None, "unowned-replacement", "",
    ).unwrap_err().to_string();
    assert!(error.contains("without instance identity"));
    assert_eq!(scoped_agent_session(&conn, 7, "acp", Some(11)).as_deref(), Some("owned-session"));
    assert_eq!(scoped_agent_session(&conn, 7, "acp", Some(12)), None);
    // Existing cleanup/delete callers intentionally use an unfiltered accessor.
    assert_eq!(ConversationDatabase::get_agent_session_id_with_conn(&conn, 7, "acp").unwrap().as_deref(), Some("owned-session"));
}

/// The oldest ACP schema migrates without discarding the session or guessing a provider.
#[test]
fn test_agent_session_instance_migrates_original_schema_without_owner_inference() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE acp_session (
            conversation_id INTEGER PRIMARY KEY,
            session_id TEXT NOT NULL,
            updated_time DATETIME DEFAULT CURRENT_TIMESTAMP
        );
        INSERT INTO acp_session VALUES (7, 'old-acp-session', '2025-01-02 03:04:05');"
    ).unwrap();
    ensure_agent_session_table(&conn).unwrap();
    ensure_agent_session_table(&conn).unwrap();
    let row: (String, String, Option<i64>, String) = conn.query_row(
        "SELECT session_id, agent_kind, provider_instance_id, updated_time FROM acp_session WHERE conversation_id = 7",
        [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    ).unwrap();
    assert_eq!(row, ("old-acp-session".into(), "acp".into(), None, "2025-01-02 03:04:05".into()));
    assert_eq!(scoped_agent_session(&conn, 7, "acp", Some(11)).as_deref(), Some("old-acp-session"));
    save_scoped_agent_session(&conn, 7, "acp", Some(11), "old-acp-session");
    assert_eq!(scoped_agent_session(&conn, 7, "acp", Some(12)), None);
}

/// The current composite-key schema gains only nullable ownership metadata.
#[test]
fn test_agent_session_instance_migrates_composite_schema_and_keeps_driver_rows() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE acp_session (
            conversation_id INTEGER NOT NULL,
            session_id TEXT NOT NULL,
            agent_kind TEXT NOT NULL DEFAULT 'acp',
            updated_time DATETIME DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (conversation_id, agent_kind)
        );
        INSERT INTO acp_session (conversation_id, agent_kind, session_id) VALUES
            (7, 'acp', 'acp-legacy'), (7, 'codex_app_server', 'codex-legacy');"
    ).unwrap();
    ensure_agent_session_table(&conn).unwrap();
    assert_eq!(scoped_agent_session(&conn, 7, "acp", Some(11)).as_deref(), Some("acp-legacy"));
    assert_eq!(scoped_agent_session(&conn, 7, "codex_app_server", Some(12)).as_deref(), Some("codex-legacy"));
    save_scoped_agent_session(&conn, 7, "codex_app_server", Some(12), "codex-legacy");
    ensure_agent_session_table(&conn).unwrap();
    assert_eq!(scoped_agent_session(&conn, 7, "codex_app_server", Some(11)), None);
    assert_eq!(scoped_agent_session(&conn, 7, "acp", Some(11)).as_deref(), Some("acp-legacy"));
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM acp_session", [], |row| row.get(0)).unwrap();
    assert_eq!(count, 2);
}

/// Rebuilding an older primary key must preserve already recorded ownership, too.
#[test]
fn test_agent_session_instance_schema_rebuild_preserves_known_owner() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE acp_session (
            conversation_id INTEGER PRIMARY KEY,
            session_id TEXT NOT NULL,
            agent_kind TEXT NOT NULL DEFAULT 'acp',
            provider_instance_id INTEGER,
            updated_time DATETIME DEFAULT CURRENT_TIMESTAMP
        );
        INSERT INTO acp_session (conversation_id, session_id, agent_kind, provider_instance_id)
            VALUES (7, 'owned-thread', 'codex_app_server', 12);"
    ).unwrap();
    ensure_agent_session_table(&conn).unwrap();
    assert_eq!(scoped_agent_session(&conn, 7, "codex_app_server", Some(12)).as_deref(), Some("owned-thread"));
    assert_eq!(scoped_agent_session(&conn, 7, "codex_app_server", Some(11)), None);
}

#[test]
fn test_agent_session_directory_change_blocks_restore_and_old_permissions() {
    let conn = agent_session_instance_db();
    for driver in ["pi", "opencode", "kiro", "antigravity", "claude_sdk", "codex_app_server", "acp"] {
        let lookup = |scope| ConversationDatabase::get_agent_session_id_for_instance_with_conn(
            &conn, 7, driver, Some(11), scope).unwrap();
        let save = |scope| ConversationDatabase::upsert_agent_session_id_for_instance_with_conn(
            &conn, 7, driver, Some(11), "same-id", scope).unwrap();
        save("");
        assert!(lookup("").is_some());
        assert!(lookup("A").is_none());
        save("A");
        assert!(lookup("A").is_some());
        assert!(lookup("B").is_none());
        assert!(lookup("").is_none());
        conn.execute("UPDATE acp_session SET next_permissions='{\"mode\":\"allow\"}' WHERE agent_kind=?1", [driver]).unwrap();
        save("B");
        assert!(lookup("A").is_none());
        let permissions: String = conn.query_row("SELECT next_permissions FROM acp_session WHERE agent_kind=?1", [driver], |r| r.get(0)).unwrap();
        assert_eq!(permissions, "{}");
    }
}
