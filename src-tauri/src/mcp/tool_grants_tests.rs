use super::*;

fn fixture() -> (MCPDatabase, MCPServer, Context, Change) {
    let db = MCPDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    crate::mcp::apps::init(&db.conn).unwrap();
    let id = db
        .upsert_mcp_server_with_builtin(
            "Runway",
            None,
            "http",
            None,
            None,
            None,
            Some("https://test.invalid/mcp"),
            None,
            false,
            true,
            false,
            true,
            false,
        )
        .unwrap();
    db.conn
        .execute(
            "INSERT INTO app_connection(server_id,request_id,app_id,definition,label,config,status)
        VALUES(?,'account-1','runway','{}','Runway','{}','available')",
            [id],
        )
        .unwrap();
    db.upsert_mcp_server_tool(id, "complete_upload", None, Some("{}")).unwrap();
    let server = db.get_mcp_server(id).unwrap();
    let ctx = Context::target(
        &db,
        7,
        11,
        &server,
        "complete_upload",
        r#"{"folder":"A","file":"audio"}"#,
        None,
    )
    .unwrap();
    let change = Change {
        assistant_id: 7,
        server_id: id,
        task_id: None,
        conversation_id: None,
        edit_id: None,
        expires: None,
        source: None,
        tools: vec![Selection {
            name: ctx.tool.clone(),
            fingerprint: ctx.fingerprint.clone(),
            conditions: json!({"folder":"A"}),
        }],
    };
    (db, server, ctx, change)
}

#[test]
fn dispatchers_and_builtin_transports_cannot_use_external_grants() {
    let (db, mut server, _, _) = fixture();
    for name in ["call_mcp_tool", "RunShellCommand", "execute-bash", "run_authorized_operation"] {
        db.upsert_mcp_server_tool(server.id, name, None, Some("{}")).unwrap();
        assert!(Context::target(&db, 1, 1, &server, name, "{}", None).is_none());
    }
    server.transport_type = "builtin".into();
    assert!(connection_key(&db, &server).is_err());
}

#[test]
fn test_tool_grants_explicit_match_revoke_and_log() {
    let (db, server, mut ctx, change) = fixture();
    assert!(ctx.admit(&db, &server, 1).is_none());
    save(&db, &change, "", Some(&ctx)).unwrap();
    let original = ctx.clone();
    ctx.args["file"] = json!("another");
    assert_eq!(ctx.admit(&db, &server, 1).as_deref(), Some("已通过助手授权"));
    assert!(!ctx.still_allowed(&db, &original));
    let log = db.get_tool_review_by_call_id(1).unwrap().unwrap();
    assert_eq!(log.verdict, "granted");
    assert_eq!(log.parameters, "{}");
    for args in [json!({}), json!({"folder":"AB"}), json!({"folder":["A"]})] {
        ctx.args = args;
        assert!(ctx.matching(&db, 1).unwrap().is_none());
    }
    for other in [
        Context { assistant_id: 8, ..original.clone() },
        Context { task: 2, ..original.clone() },
        Context { tool: "generate".into(), ..original.clone() },
        Context { server_id: 99, ..original.clone() },
    ] {
        assert!(other.matching(&db, 1).unwrap().is_none());
    }
    db.conn.execute("DELETE FROM tool_grant", []).unwrap();
    assert!(!original.still_allowed(&db, &original));
}

#[test]
fn test_tool_grants_conversation_process_and_expiry() {
    let (db, _, mut ctx, mut change) = fixture();
    change.conversation_id = Some(11);
    let end = chrono::Utc::now().timestamp() + 86400;
    change.expires = Some(end);
    assert!(save(&db, &change, "", None).is_err());
    save(&db, &change, "", Some(&ctx)).unwrap();
    assert!(ctx.matching(&db, end - 1).unwrap().is_some());
    assert!(ctx.matching(&db, end).unwrap().is_none());
    ctx.conversation_id = 12;
    assert!(ctx.matching(&db, end - 1).unwrap().is_none());
    ctx.conversation_id = 11;
    db.conn.execute("UPDATE tool_grant SET session='old'", []).unwrap();
    assert!(ctx.matching(&db, end - 1).unwrap().is_none());
}

#[test]
fn test_tool_grants_batch_snapshot_and_connection_change() {
    let (db, server, ctx, mut change) = fixture();
    change.tools.push(Selection {
        name: "future".into(),
        fingerprint: "fake".into(),
        conditions: json!({}),
    });
    assert!(save(&db, &change, "", None).is_err());
    assert!(ctx.matching(&db, 1).unwrap().is_none());
    db.upsert_mcp_server_tool(server.id, "future", None, None).unwrap();
    let second = Context::target(&db, 7, 11, &server, "future", "{}", None).unwrap();
    change.tools[1].fingerprint = second.fingerprint.clone();
    save(&db, &change, "", None).unwrap();
    assert!(second.matching(&db, 1).unwrap().is_some());
    assert!(save(&db, &change, "", None).is_err());
    db.upsert_mcp_server_tool(server.id, "future", Some("changed"), None).unwrap();
    let refreshed = Context::target(&db, 7, 11, &server, "future", "{}", None).unwrap();
    assert!(refreshed.still_allowed(&db, &second));
    db.conn.execute("UPDATE app_connection SET request_id='account-2'", []).unwrap();
    let next =
        Context::target(&db, 7, 11, &server, &ctx.tool, &ctx.args.to_string(), None).unwrap();
    assert!(!next.still_allowed(&db, &ctx));
    // A new call on the same saved MCP server can still use the user's rule.
    assert!(next.matching(&db, 1).unwrap().is_some());
    db.conn.execute("UPDATE app_connection SET status='disconnected'", []).unwrap();
    assert!(Context::target(&db, 7, 11, &server, &ctx.tool, "{}", None).is_none());
}

#[test]
fn test_tool_grants_legacy_name_survives_refresh_but_respects_limits_and_revocation() {
    let (db, server, ctx, change) = fixture();
    save(&db, &change, "", None).unwrap();
    db.conn.execute("UPDATE tool_grant SET fingerprint='old-definition'", []).unwrap();
    db.conn.execute("DELETE FROM mcp_server_tool WHERE server_id=?", [server.id]).unwrap();
    assert!(Context::target(&db, 7, 11, &server, &ctx.tool, "{}", None).is_none());
    db.upsert_mcp_server_tool(server.id, &ctx.tool, Some("new description"),
        Some(r#"{"properties":{"folder":{"type":"string"}}}"#)).unwrap();
    let mut refreshed = Context::target(&db, 7, 11, &server, &ctx.tool, &ctx.args.to_string(), None).unwrap();
    assert_eq!(refreshed.admit(&db, &server, 0).as_deref(), Some("已通过助手授权"));
    assert!(refreshed.still_allowed(&db, &ctx));
    refreshed.args["folder"] = json!("B");
    assert!(refreshed.admit(&db, &server, 2).is_none());
    db.conn.execute("UPDATE mcp_server_tool SET is_enabled=0", []).unwrap();
    assert!(Context::target(&db, 7, 11, &server, &ctx.tool, &ctx.args.to_string(), None).is_none());
    db.conn.execute("DELETE FROM tool_grant", []).unwrap();
    assert!(ctx.matching(&db, 1).unwrap().is_none());
}

#[test]
fn test_tool_grants_task_never_inherits_or_exports_chat_scope() {
    let (db, server, mut ctx, mut change) = fixture();
    let tool = db.get_mcp_server_tools(server.id).unwrap().remove(0);
    let key = connection_key(&db, &server).unwrap();
    change.task_id = Some(4);
    change.tools[0].fingerprint = tool_key(&key, &tool, "task-A");
    save(&db, &change, "task-A", None).unwrap();
    assert!(ctx.matching(&db, 1).unwrap().is_none());
    ctx.fingerprint = change.tools[0].fingerprint.clone();
    ctx.task = 4;
    assert!(ctx.matching(&db, 1).unwrap().is_some());
    ctx.task = 5;
    assert!(ctx.matching(&db, 1).unwrap().is_none());
    ctx.task = 4;
    ctx.fingerprint = tool_key(&key, &tool, "edited");
    assert!(ctx.matching(&db, 1).unwrap().is_none());
}

#[test]
fn test_tool_grants_reject_secrets_and_invalid_filters() {
    for filter in [json!({"api_key":"x"}), json!({"a":"<vault:key>"}), json!({"a":null}), json!([])]
    {
        assert!(validate_conditions(&filter).is_err());
    }
}
