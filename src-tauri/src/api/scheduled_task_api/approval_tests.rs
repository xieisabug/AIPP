use super::*;

#[test]
fn test_approval_sessions_are_private_and_independent_of_main_and_run() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    crate::db::conversation_db::ensure_conversation_table(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO conversation(id, name, assistant_id, conversation_kind, is_hidden_from_normal_chat_list)
         VALUES(1,'日常聊天',7,'butler_main',1),(2,'任务',8,'scheduled_run',1);
         CREATE TABLE message(id INTEGER PRIMARY KEY, conversation_id INTEGER, content TEXT);
         INSERT INTO message(conversation_id,content) VALUES(1,'之前的对话'),(2,'任务进展');"
    ).unwrap();
    let first = create_session(&conn, 7).unwrap();
    let second = create_session(&conn, 7).unwrap();
    assert_ne!(first, second);
    for id in [first, second] {
        let isolated: bool = conn.query_row(
            "SELECT assistant_id=7 AND conversation_kind='scheduled_approval' AND is_hidden_from_normal_chat_list=1
             AND parent_butler_conversation_id IS NULL AND NOT EXISTS(SELECT 1 FROM message WHERE conversation_id=?1)
             FROM conversation WHERE id=?1", [id], |r| r.get(0),
        ).unwrap();
        assert!(isolated);
        conn.execute("INSERT INTO message(conversation_id,content) VALUES(?1,'裁决')", [id]).unwrap();
    }
    crate::db::conversation_db::cascade_delete_conversation(&conn, first).unwrap();
    let remaining: Vec<(i64, String)> = conn.prepare(
        "SELECT c.id,m.content FROM conversation c JOIN message m ON c.id=m.conversation_id ORDER BY c.id"
    ).unwrap().query_map([], |r| Ok((r.get(0)?,r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap();
    assert_eq!(remaining, vec![(1,"之前的对话".into()),(2,"任务进展".into()),(second,"裁决".into())]);
}

#[test]
fn test_approval_allows_only_builtin_decide() {
    let mut server: MCPServer = serde_json::from_value(serde_json::json!({
        "id": 1, "name": "Agent", "description": "", "transport_type": "stdio",
        "command": "aipp:agent", "is_long_running": false, "is_enabled": true, "is_builtin": true,
        "is_deletable": false, "proxy_enabled": false, "created_time": ""
    })).unwrap();
    let decide = r#"{"action":"decide"}"#;
    assert!(check_tool(&server, "schedule_task", decide).is_ok());
    assert!(check_tool(&server, "schedule_task", r#"{"action":"create"}"#).is_err());
    assert!(check_tool(&server, "message_bot", decide).is_err());
    server.is_builtin = false;
    assert!(check_tool(&server, "schedule_task", decide).is_err());
}
