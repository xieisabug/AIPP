use super::*;

#[test]
fn test_replacement_rolls_back_tools_credentials_and_permissions_on_failure() {
    let db = MCPDatabase { conn: Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    init(&db.conn).unwrap();
    db.conn.execute_batch("
        INSERT INTO mcp_server(id,name,transport_type,url,is_enabled) VALUES(18,'test','http','https://old.example.org',1);
        INSERT INTO app_connection(server_id,request_id,app_id,definition,label,config,status,credential_ref)
            VALUES(18,'original','test','{}','label','{}','available','old');
        INSERT INTO mcp_server_tool(id,server_id,tool_name,is_auto_run) VALUES(42,18,'old',1);
        INSERT INTO tool_grant(assistant,server,tool,conversation,session,task,fingerprint,conditions) VALUES(1,18,'old',0,'',0,'','{}');
        ATTACH ':memory:' AS aipp_delete_assistant;
        CREATE TABLE aipp_delete_assistant.assistant_mcp_tool_config(mcp_tool_id INTEGER,is_auto_run INTEGER);
        CREATE TABLE aipp_delete_assistant.assistant_mcp_config(mcp_server_id INTEGER,is_enabled INTEGER);
        INSERT INTO assistant_mcp_config VALUES(18,1);
        INSERT INTO assistant_mcp_tool_config VALUES(42,1);
        CREATE TRIGGER refuse_tool BEFORE DELETE ON mcp_server_tool BEGIN SELECT RAISE(ABORT,'failure'); END;
    ").unwrap();
    let app:AppDefinition=serde_json::from_value(serde_json::json!({"id":"test","name":"Test","version":"1","publisher":"",
        "category":"","description":"","platforms":[],"connection":{"transport":"http","url":"https://new.example.org","auth":"fields"}})).unwrap();
    let c = Candidate {
        command: None,
        server: db.get_mcp_server(18).unwrap(),
        before: snapshot(&db.conn, 18).unwrap(),
        app,
        config: Default::default(),
        request: serde_json::from_value(
            serde_json::json!({"app_id":"test","request_id":"12345678-abcd","label":"new"}),
        )
        .unwrap(),
        reference: Some("new".into()),
        credential: credentials::Credential {
            server_id: 18,
            endpoint: "https://new.example.org".into(),
            headers: Default::default(),
            query: Default::default(),
            oauth: None,
        },
    };
    let apply = || {
        registry_api::persist_candidate(&db, &c.server, "http", (Some(vec![]), None, None), None, |conn| {
            c.replace(conn, true)
        })
    };
    let grants = || {
        db.conn
            .query_row("SELECT is_enabled,(SELECT count(*) FROM tool_grant) FROM assistant_mcp_config", [], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })
            .unwrap()
    };
    assert!(apply().unwrap_err().contains("failure"));
    assert!(snapshot(&db.conn, 18).unwrap() == c.before);
    assert_eq!(db.get_mcp_server(18).unwrap(), c.server);
    assert_eq!(grants(), (1, 1));
    db.conn.execute_batch("DROP TRIGGER refuse_tool").unwrap();
    apply().unwrap();
    assert_eq!(grants(), (0, 0));
    assert_eq!(snapshot(&db.conn, 18).unwrap().reference.as_deref(), Some("new"));
    assert!(apply().is_err());
}
