use super::*;

#[test]
fn test_webhook_delivers_only_final_answer_to_current_private_chat_once() {
    use crate::db::conversation_db::ConversationDatabase;
    use crate::scheduler::delivery::{deliver_to_chat, resolve_target, DeliveryContent};
    let (chats, conn) = ConversationDatabase::shared_in_memory();
    chats.create_tables().unwrap();
    let task = worker::execution_context(42, "隐私提示");
    let target = || resolve_target(&chats, &task, || Ok(None), || "开发助手".into()).unwrap();
    let old = target();
    conn.execute(
        "UPDATE conversation SET conversation_kind='butler_contact_archive' WHERE id=?",
        [old],
    )
    .unwrap();
    let current = target();
    assert_ne!(old, current);
    conn.execute_batch("INSERT INTO conversation(id,name,assistant_id,conversation_kind,is_hidden_from_normal_chat_list,channel_source,source_task_title)
        VALUES(100,'Webhook',42,'scheduled_run',1,'webhook','webhook:evt');
        INSERT INTO message(id,conversation_id,message_type,content,created_time)
        VALUES(200,100,'response','测试结果',CURRENT_TIMESTAMP);").unwrap();
    let content = DeliveryContent {
        kind: crate::db::scheduled_task_db::DeliveryKind::Result,
        run_id: "webhook:evt",
        scheduled_for: None,
        run_conversation_id: 100,
        final_message_id: Some(200),
        text: "测试结果",
        llm_model_id: None,
        llm_model_name: None,
    };
    let first = deliver_to_chat(&chats, &task, &content, current).unwrap();
    let again = deliver_to_chat(&chats, &task, &content, current).unwrap();
    assert_eq!(first, again);
    let (count,results):(i64,i64) = conn.query_row(
        "SELECT count(*),sum(content='测试结果') FROM message WHERE conversation_id=? AND json_extract(metadata_json,'$.webhook')=1",
        [current], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!((count, results), (2, 1));
    let forged = DeliveryContent { run_id: "webhook:wrong", ..content };
    assert!(deliver_to_chat(&chats, &task, &forged, current).is_err());
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM message WHERE conversation_id=? OR content LIKE '%隐私提示%'",
            [old],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}
#[test]
fn test_webhook_intent_and_private_delivery() {
    let task = worker::execution_context(42, "仅在失败时通知");
    assert!(task.is_webhook() && task.butler_mode);
    assert_eq!(task.assistant_id, 42);
    assert_eq!(task.deliver_to, "owner_chat");
    assert!(instructions(&task.task_prompt).contains("仅在失败时通知"));
    assert!(!worker::execution_context(42, "").task_prompt.is_empty());
    assert!(crate::scheduler::delivery::trigger_text(&task, None).contains("Webhook"));
    assert_eq!(
        crate::api::scheduled_task_api::classify_completion("[NO_REPLY]", &task.deliver_policy).0,
        "quiet"
    );
}
#[test]
fn test_webhook_binding_is_scoped_and_events_are_unique() {
    let db = Connection::open_in_memory().unwrap();
    setup(&db).unwrap();
    db.execute("INSERT INTO butler_webhook VALUES('user1','hook1','assistant1','prompt',1,0)", [])
        .unwrap();
    assert_eq!(
        binding(&db, "user1", "hook1").unwrap(),
        ("assistant1".into(), "prompt".into(), true)
    );
    assert!(binding(&db, "user2", "hook1").is_err());
    assert!(worker::reserve(&db, "user1", "evt", "hook1").unwrap());
    assert!(!worker::reserve(&db, "user1", "evt", "hook1").unwrap());
    assert!(worker::reserve(&db, "user2", "evt", "hook1").unwrap());
}
