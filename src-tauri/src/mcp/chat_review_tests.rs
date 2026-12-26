use super::*;

fn pending_shell() -> (MCPDatabase, MCPServer, MCPToolCall) {
    let db = MCPDatabase { conn: Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    let server_id = db
        .upsert_mcp_server_with_builtin(
            "操作工具",
            None,
            "stdio",
            Some("aipp:operation"),
            None,
            None,
            None,
            None,
            false,
            true,
            true,
            false,
            false,
        )
        .unwrap();
    let server = db.get_mcp_server(server_id).unwrap();
    let call = db
        .create_mcp_tool_call_with_server_id_and_llm_id(
            8,
            Some(9),
            server_id,
            "操作工具",
            "execute_bash",
            r#"{"command":"cd project; uv run report.py | head"}"#,
            None,
            None,
        )
        .unwrap();
    (db, server, call)
}

#[test]
fn test_chat_review_only_verified_shell_can_be_remembered() {
    let (_db, mut server, mut call) = pending_shell();
    assert!(shell_request(&server, &call).is_some());
    assert!(allow_danger(&server, &call));
    server.is_builtin = false;
    assert!(shell_request(&server, &call).is_none());
    server.is_builtin = true;
    call.parameters = r#"{"command":"echo <vault:TEST>"}"#.into();
    assert!(shell_request(&server, &call).is_none());
    assert!(!allow_danger(&server, &call));
    call.parameters = r#"{"command":"test","extra":"ignored"}"#.into();
    assert!(shell_request(&server, &call).is_none());
    server.command = Some("aipp:superadmin".into());
    assert!(!allow_danger(&server, &call));
    server.command = Some("aipp:vault".into());
    assert!(!allow_danger(&server, &call));
}

#[test]
fn test_chat_review_atomic_log_and_revoke_before_admission() {
    let (db, _, call) = pending_shell();
    db.conn.execute("INSERT INTO chat_shell_grant(assistant,conversation,session,signature,source_call) VALUES(7,0,'','exact',1)",[]).unwrap();
    assert!(record_admission(&db, &call, Some((1, "changed"))).is_err());
    assert!(db.get_tool_review_by_call_id(call.id).unwrap().is_none());
    assert!(matches!(record_admission(&db, &call, Some((1, "exact"))), Ok(Decision::Granted(_))));
    let log = db.get_tool_review_by_call_id(call.id).unwrap().unwrap();
    assert_eq!(log.verdict, "granted");
    assert_eq!(log.parameters, "{}");
    assert!(log.reason.contains("白名单"));
    assert_eq!(
        db.conn
            .query_row("SELECT uses FROM chat_shell_grant", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        1
    );
    db.conn.execute("DELETE FROM chat_shell_grant", []).unwrap();
    assert!(record_admission(&db, &call, Some((1, "exact"))).is_err());
    let (db, _, call) = pending_shell();
    assert!(matches!(record_admission(&db, &call, None), Ok(Decision::Granted(_))));
    assert!(db.get_tool_review_by_call_id(call.id).unwrap().unwrap().reason.contains("危险模式"));
    assert_eq!(
        db.conn
            .query_row("SELECT COUNT(*) FROM chat_shell_grant", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

fn local_db() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    init(&db).unwrap();
    db
}

#[test]
fn test_chat_review_switch_only_affects_next_review() {
    let db = local_db();
    let before = resolve(&db, 7, 1, false, "auto_model").unwrap();
    put(&db, 7, 1, Mode::Always).unwrap();
    assert_eq!(before, Mode::AutoModel);
    assert_eq!(resolve(&db, 7, 1, false, "auto_model").unwrap(), Mode::Always);
    assert_eq!(resolve(&db, 7, 2, false, "off").unwrap(), Mode::Off);
    assert_eq!(resolve(&db, 8, 1, false, "off").unwrap(), Mode::Off);
    put(&db, 7, 1, Mode::Off).unwrap();
    assert_eq!(resolve(&db, 7, 1, false, "auto_model").unwrap(), Mode::Off);
    assert_eq!(resolve(&db, 8, 1, false, "always").unwrap(), Mode::Off);
}

#[test]
fn test_chat_review_default_excludes_butler_and_keeps_explicit_modes() {
    let db = local_db();
    put(&db, 7, 0, Mode::Always).unwrap();
    assert_eq!(resolve(&db, 7, 3, false, "off").unwrap(), Mode::Always);
    assert_eq!(resolve(&db, 7, 4, true, "off").unwrap(), Mode::AutoModel);
    put(&db, 7, 4, Mode::Off).unwrap();
    assert_eq!(resolve(&db, 7, 4, true, "auto_model").unwrap(), Mode::Off);
    db.execute("UPDATE chat_review_mode SET session='previous' WHERE conversation>0", []).unwrap();
    init(&db).unwrap();
    assert_eq!(resolve(&db, 7, 4, true, "off").unwrap(), Mode::AutoModel);
    assert_eq!(resolve(&db, 7, 3, false, "off").unwrap(), Mode::Always);
}

#[test]
fn test_chat_review_origin_is_bound_to_turn_and_owner() {
    let db = local_db();
    let history = Connection::open_in_memory().unwrap();
    history
        .execute_batch(
            "CREATE TABLE conversation(id,assistant_id,conversation_kind);
        INSERT INTO conversation VALUES(1,7,'normal');
        CREATE TABLE message(id,conversation_id,message_type);
        INSERT INTO message VALUES(2,1,'user'),(3,1,'assistant'),(4,1,'user');",
        )
        .unwrap();
    db.execute("INSERT INTO chat_local_turn VALUES(2,1,7,?)", [SESSION.as_str()]).unwrap();
    assert_eq!(local_scope(&history, &db, 7, 1, 3).unwrap(), TurnScope::Direct { butler: false });
    assert!(local_scope(&history, &db, 7, 1, 5).is_err());
    assert!(local_scope(&history, &db, 8, 1, 3).is_err());
    for kind in [
        "scheduled_run",
        "butler_proactive_run",
        "butler_group_member",
        "butler_task",
        "normal_archive",
    ] {
        history.execute("UPDATE conversation SET conversation_kind=?", [kind]).unwrap();
        assert!(local_scope(&history, &db, 7, 1, 3).is_err());
    }
}

#[test]
fn test_chat_review_peer_switch_applies_to_next_call_in_same_turn() {
    let (db, server, call) = pending_shell();
    let history = Connection::open_in_memory().unwrap();
    history.execute_batch(
        "CREATE TABLE conversation(id,assistant_id,conversation_kind);
         INSERT INTO conversation VALUES(8,7,'butler_contact');
         CREATE TABLE message(id,conversation_id,message_type);
         INSERT INTO message VALUES(2,8,'user'),(10,8,'user'),(12,8,'user');",
    ).unwrap();
    bind_peer_turn(&db.conn, 7, 8, 2).unwrap();
    let review = |source, call: &MCPToolCall| {
        let origin = local_scope(&history, &db.conn, 7, 8, source).unwrap();
        assert_eq!(origin, TurnScope::Peer);
        decide_for_turn(&db, 7, call, &server, "auto_model", origin, || {
            panic!("协作不能使用本机用户的命令白名单")
        }).unwrap()
    };

    // 发起方、其他会话和普通聊天默认值都不能授权本次协作。
    put(&db.conn, 6, 1, Mode::Always).unwrap();
    put(&db.conn, 7, 5, Mode::Always).unwrap();
    put(&db.conn, 7, 0, Mode::Always).unwrap();
    let before = review(3, &call);
    put(&db.conn, 7, 8, Mode::Always).unwrap();
    assert!(matches!(before, Decision::Review));
    assert!(matches!(review(9, &call), Decision::Granted(_)));
    assert_eq!(db.get_tool_review_by_call_id(call.id).unwrap().unwrap().verdict, "granted");

    let mut protected = call.clone();
    protected.parameters = r#"{"command":"echo <vault:TEST>"}"#.into();
    assert!(matches!(review(9, &protected), Decision::Manual));
    put(&db.conn, 7, 8, Mode::AutoModel).unwrap();
    assert!(matches!(review(9, &call), Decision::Review));

    // 下一次协作投递到总管家也生效，后续未登记的远程输入不会沿用。
    history.execute("UPDATE conversation SET conversation_kind='butler_main'", []).unwrap();
    bind_peer_turn(&db.conn, 7, 8, 10).unwrap();
    put(&db.conn, 7, 8, Mode::Always).unwrap();
    let mut write = call.clone();
    write.id += 1;
    write.tool_name = "write_file".into();
    assert!(matches!(review(11, &write), Decision::Granted(_)));
    assert!(local_scope(&history, &db.conn, 7, 8, 13).is_err());
}

#[test]
fn test_chat_review_peer_requires_matching_session_owner_and_private_conversation() {
    let db = local_db();
    let history = Connection::open_in_memory().unwrap();
    history.execute_batch(
        "CREATE TABLE conversation(id,assistant_id,conversation_kind);
         INSERT INTO conversation VALUES(8,7,'butler_contact');
         CREATE TABLE message(id,conversation_id,message_type);
         INSERT INTO message VALUES(2,8,'user');",
    ).unwrap();
    bind_peer_turn(&db, 7, 8, 2).unwrap();
    assert!(local_scope(&history, &db, 6, 8, 3).is_err());
    for kind in ["normal", "butler_task", "butler_contact_archive", "butler_group_member",
                 "scheduled_run", "butler_proactive_run"] {
        history.execute("UPDATE conversation SET conversation_kind=?", [kind]).unwrap();
        assert!(local_scope(&history, &db, 7, 8, 3).is_err(), "{kind}");
    }
    history.execute("UPDATE conversation SET conversation_kind='butler_contact'", []).unwrap();
    db.execute("UPDATE chat_peer_turn SET session='previous'", []).unwrap();
    assert!(local_scope(&history, &db, 7, 8, 3).is_err());
}

#[test]
fn test_chat_review_shell_exact_match_and_revoke() {
    let db = local_db();
    let mut request = ExecuteBashRequest {
        command: "cd project; uv run python export.py | head".into(),
        timeout: None,
        run_in_background: None,
        description: None,
    };
    let sig = signature(&request, "pwsh", "home");
    request.description = Some("new description".into());
    request.timeout = Some(60000);
    assert_eq!(sig, signature(&request, "pwsh", "home"));
    assert_ne!(sig, signature(&request, "powershell", "home"));
    assert_ne!(sig, signature(&request, "pwsh", "other"));
    request.timeout = Some(15);
    assert_ne!(sig, signature(&request, "pwsh", "home"));
    request.timeout = None;
    request.run_in_background = Some(true);
    assert_ne!(sig, signature(&request, "pwsh", "home"));
    request.run_in_background = None;
    request.command.push_str(" ; echo extra");
    assert_ne!(sig, signature(&request, "pwsh", "home"));
    db.execute("INSERT INTO chat_shell_grant(assistant,conversation,session,signature,source_call) VALUES(7,1,?,?,9)",
        params![SESSION.as_str(),sig]).unwrap();
    assert_eq!(matching(&db, 7, 1, false, &sig).unwrap(), Some(1));
    assert_eq!(matching(&db, 8, 1, false, &sig).unwrap(), None);
    assert_eq!(matching(&db, 7, 2, false, &sig).unwrap(), None);
    db.execute("UPDATE chat_shell_grant SET conversation=0,session=''", []).unwrap();
    assert_eq!(matching(&db, 7, 2, false, &sig).unwrap(), Some(1));
    assert_eq!(matching(&db, 7, 2, true, &sig).unwrap(), None);
    db.execute("DELETE FROM chat_shell_grant", []).unwrap();
    assert_eq!(matching(&db, 7, 2, false, &sig).unwrap(), None);
}
