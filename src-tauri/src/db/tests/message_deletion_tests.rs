use super::test_helpers::create_test_db;
use rusqlite::Connection;

fn history() -> Connection {
    let db = create_test_db();
    db.execute_batch(r#"
        INSERT INTO conversation(id,name,assistant_id,created_time) VALUES (1,'normal',7,CURRENT_TIMESTAMP),(2,'other',7,CURRENT_TIMESTAMP);
        INSERT INTO message(id,conversation_id,message_type,content,generation_group_id,created_time) VALUES
            (1,1,'system','role',NULL,CURRENT_TIMESTAMP),
            (2,1,'user','question',NULL,CURRENT_TIMESTAMP),
            (3,1,'reasoning','thinking','a',CURRENT_TIMESTAMP),
            (4,1,'response','<!-- MCP_TOOL_CALL: {"server_name":"s","tool_name":"t","parameters":"{}","llm_call_id":"c1"} -->','a',CURRENT_TIMESTAMP),
            (5,1,'tool_result','Tool Call ID: c1
Result:
ok','a',CURRENT_TIMESTAMP),
            (6,1,'response','answer','a',CURRENT_TIMESTAMP),
            (7,1,'user','followup',NULL,CURRENT_TIMESTAMP),
            (8,1,'response','second','b',CURRENT_TIMESTAMP),
            (9,2,'response','other','a',CURRENT_TIMESTAMP),
            (10,1,'system','<!-- compacted_range: 2..6 -->
<context_summary>old</context_summary>',NULL,CURRENT_TIMESTAMP);
        UPDATE message SET metadata_json='{"response_id":"stale","other":1}' WHERE id=8;
        INSERT INTO message_attachment(message_id,attachment_type,attachment_url) VALUES
            (2,1,'shared'),(2,1,'other'),(4,1,'generated'),(7,1,'shared');
        INSERT INTO conversation_summary(conversation_id,summary,created_time) VALUES(1,'old',CURRENT_TIMESTAMP);
        CREATE TABLE mcp_tool_call(id INTEGER PRIMARY KEY,conversation_id INTEGER,message_id INTEGER,assistant_message_id INTEGER,status TEXT);
        INSERT INTO mcp_tool_call VALUES(1,1,4,4,'success');
    "#).unwrap();
    db
}

fn ids(db: &Connection, sql: &str) -> Vec<i64> {
    db.prepare(sql).unwrap().query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
}

fn remove(db: &Connection, id: i64) -> rusqlite::Result<()> {
    crate::db::message_deletion::delete(db, 1, 7, id)
}

#[test]
fn test_message_deletion_user_keeps_reply_and_shared_attachment() {
    let db = history();
    remove(&db, 2).unwrap();
    assert_eq!(ids(&db, "SELECT id FROM message ORDER BY id"), [1, 3, 4, 5, 6, 7, 8, 9]);
    assert_eq!(ids(&db, "SELECT message_id FROM message_attachment ORDER BY id"), [4, 7]);
    assert!(ids(&db, "SELECT id FROM conversation_summary").is_empty());
    assert_eq!(ids(&db,"SELECT id FROM message WHERE json_extract(metadata_json,'$.other')=1 AND json_extract(metadata_json,'$.response_id') IS NULL"), [8]);
}

#[test]
fn test_message_deletion_whole_reply_and_legacy_tool_result() {
    let db = history();
    db.execute("UPDATE message SET generation_group_id=NULL WHERE id=5", []).unwrap();
    remove(&db, 6).unwrap();
    assert_eq!(ids(&db, "SELECT id FROM message ORDER BY id"), [1, 2, 7, 8, 9]);
    assert_eq!(ids(&db, "SELECT message_id FROM message_attachment ORDER BY id"), [2, 2, 7]);
    assert!(ids(&db, "SELECT id FROM mcp_tool_call").is_empty());
}

#[test]
fn test_message_deletion_cannot_target_another_chat_or_internal_row() {
    for id in [1, 3, 5, 9, 10, 999] {
        let db = history();
        assert!(remove(&db, id).is_err(), "unexpected deletion {id}");
        assert_eq!(ids(&db, "SELECT count(*) FROM message"), [10]);
    }
}

#[test]
fn test_message_deletion_rejects_non_normal_and_active_tools() {
    for sql in [
        "UPDATE conversation SET conversation_kind='butler_contact'",
        "UPDATE conversation SET conversation_kind='normal_archive'",
        "UPDATE conversation SET is_hidden_from_normal_chat_list=1",
        "UPDATE conversation SET assistant_id=8",
        "UPDATE mcp_tool_call SET status='executing'",
        "UPDATE mcp_tool_call SET status='pending'",
    ] {
        let db = history();
        db.execute(sql, []).unwrap();
        assert!(remove(&db, 2).is_err(), "{sql}");
    }
}

#[test]
fn test_message_deletion_preserves_boundaries_after_removing_middle_question() {
    let db = history();
    remove(&db, 7).unwrap();
    remove(&db, 8).unwrap();
    assert_eq!(ids(&db, "SELECT id FROM message ORDER BY id"), [1, 2, 3, 4, 5, 6, 9]);
}

#[test]
fn test_message_deletion_rolls_back_when_a_child_fails() {
    let db = history();
    db.execute_batch("CREATE TRIGGER stop BEFORE DELETE ON message WHEN OLD.id=6 BEGIN SELECT RAISE(ABORT,'busy'); END").unwrap();
    assert!(remove(&db, 6).is_err());
    assert_eq!(ids(&db, "SELECT count(*) FROM message"), [10]);
    assert_eq!(ids(&db, "SELECT count(*) FROM message_attachment"), [4]);
    assert_eq!(ids(&db, "SELECT count(*) FROM mcp_tool_call"), [1]);
}

#[test]
fn test_message_deletion_regenerated_reply_does_not_restore_superseded_history() {
    let db = history();
    db.execute("INSERT INTO message(id,conversation_id,message_type,content,generation_group_id,parent_group_id,created_time) VALUES(11,1,'response','replacement','new','a',CURRENT_TIMESTAMP)",[]).unwrap();
    remove(&db, 11).unwrap();
    let rows =
        crate::db::conversation_db::MessageRepository::query_selected_messages(&db, 1, None, None)
            .unwrap();
    let history = crate::api::ai::conversation::build_message_list_from_db(
        &rows,
        crate::api::ai::conversation::BranchSelection::LatestBranch,
    );
    assert_eq!(history.iter().map(|m| m.1.as_str()).collect::<Vec<_>>(), ["role", "question"]);
    assert_eq!(ids(&db, "SELECT id FROM message WHERE id IN (7,8,9) ORDER BY id"), [7, 8, 9]);
}

#[test]
fn test_message_deletion_clears_interrupted_attempt_and_late_tool_result() {
    let db = history();
    db.execute_batch(r#"
        UPDATE message SET generation_group_id='interrupted', metadata_json='{"stream_retry":{"session_id":"s","attempt":1}}' WHERE id=3;
        UPDATE message SET metadata_json='{"stream_retry":{"session_id":"s","attempt":2}}' WHERE id=4;
        UPDATE message SET id=12,generation_group_id=NULL WHERE id=5;
    "#).unwrap();
    remove(&db, 6).unwrap();
    assert_eq!(ids(&db, "SELECT id FROM message ORDER BY id"), [1, 2, 7, 8, 9]);
}

#[test]
fn test_message_deletion_keeps_legacy_replies_separate_in_both_directions() {
    for (target, remaining) in [(6, vec![1, 2, 8, 9]), (8, vec![1, 2, 3, 4, 5, 6, 9])] {
        let db = history();
        db.execute("UPDATE message SET generation_group_id=NULL", []).unwrap();
        remove(&db, 7).unwrap();
        remove(&db, target).unwrap();
        assert_eq!(ids(&db, "SELECT id FROM message ORDER BY id"), remaining);
    }
}

#[test]
fn test_message_deletion_sends_the_remaining_history_with_a_new_question() {
    use crate::api::ai::conversation::*;
    use crate::db::conversation_db::MessageRepository;
    let db = history();
    db.execute("DELETE FROM message_attachment", []).unwrap();
    remove(&db, 6).unwrap();
    let rows = MessageRepository::query_selected_messages(&db, 1, None, None).unwrap();
    let mut history = build_message_list_from_db(&rows, BranchSelection::LatestBranch);
    history.push(("user".into(), "next".into(), vec![]));
    let mut messages = build_chat_request_from_messages(
        &history,
        ToolCallStrategy::NativeWithToolResponsePairing,
        None,
    )
    .chat_request
    .messages;
    if crate::db::message_deletion::edited(&rows) {
        normalize_deleted_history(&mut messages);
    }
    assert_eq!(messages.len(), 4);
    assert_eq!(messages[1].content.texts().join(""), "question\n\nfollowup");
    assert_eq!(messages[2].content.first_text(), Some("second"));
    assert_eq!(messages[3].content.first_text(), Some("next"));
}
