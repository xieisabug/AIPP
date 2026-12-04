use super::*;

fn database() -> MCPDatabase {
    let db = MCPDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    db.conn
        .execute_batch(
            "ATTACH ':memory:' AS aipp_delete_assistant;
        CREATE TABLE aipp_delete_assistant.assistant_mcp_tool_config(mcp_tool_id INTEGER);",
        )
        .unwrap();
    db
}

fn request(name: &str) -> MCPServerRequest {
    serde_json::from_value(serde_json::json!({"name":name,"transport_type":"stdio","command":"untrusted-placeholder --option",
        "is_enabled":true,"is_long_running":true,"proxy_enabled":false})).unwrap()
}

#[test]
fn catalog_app_enables_initial_tools_and_preserves_switches_on_refresh() {
    let db = database();
    apps::init(&db.conn).unwrap();
    db.conn.execute_batch("INSERT INTO mcp_server(id,name,transport_type) VALUES(18,'app','managed_cli');
        INSERT INTO app_connection(server_id,request_id,app_id,definition,label,config,status)
        VALUES(18,'binding','sample','{}','Sample','{}','unchecked');").unwrap();
    let server = db.get_mcp_server(18).unwrap();
    let refresh = |names: &[&str]| {
        let tools = names.iter().map(|name| SimpleTool {
            name: (*name).into(), description: None, params_json: "{}".into(), signature: "{}".into(),
        }).collect();
        persist_capability_sets(&db, &server, "test", Some(tools), None, None).unwrap();
        db.get_mcp_server_tools(server.id).unwrap()
    };
    let first = refresh(&["one","two"]);
    assert_eq!(first.len(), 2);
    assert!(first.iter().all(|tool| tool.is_enabled && !tool.is_auto_run));
    let disabled = first[0].id;
    db.update_mcp_server_tool(disabled, false, false).unwrap();
    let next = refresh(&["one","two","three"]);
    assert_eq!(next.len(), 3);
    for tool in next {
        assert_eq!(tool.is_enabled, tool.id != disabled);
        assert!(!tool.is_auto_run);
    }
}

#[test]
fn test_connection_import_stays_disabled_and_name_conflict_rolls_back_whole_batch() {
    let db = database();
    import_configs(&db, &[request("original")]).unwrap();
    let before = db.get_mcp_servers().unwrap();
    assert_eq!(before.len(), 1);
    assert!(!before[0].is_enabled);
    assert!(db.get_mcp_server_tools(before[0].id).unwrap().is_empty());
    assert!(import_configs(&db, &[request("other"), request("original")]).is_err());
    assert_eq!(db.get_mcp_servers().unwrap(), before);
}

#[test]
fn test_connection_refresh_previews_permission_change_and_invalidates_old_confirmation() {
    let db = database();
    import_configs(&db, &[request("source")]).unwrap();
    let server = db.get_mcp_servers().unwrap().remove(0);
    let tools = |sig: &str| {
        vec![SimpleTool {
            name: "notes".into(),
            description: None,
            params_json: "{}".into(),
            signature: sig.into(),
        }]
    };
    let signatures = HashMap::new();
    let save = |sig: &str, expected: Option<&[MCPServerTool]>| {
        persist_reviewed(
            &db,
            &server,
            "test",
            Some(tools(sig)),
            None,
            None,
            expected.map(|e| (e, &signatures)),
        )
    };
    save("read", None).unwrap();
    let initial = db.get_mcp_server_tools(server.id).unwrap();
    assert!(!initial[0].is_enabled);
    db.update_mcp_server_tool(initial[0].id, true, true).unwrap();
    let before = db.get_mcp_server_tools(server.id).unwrap();
    let signatures = tool_signatures(&db, server.id).unwrap();
    assert!(changes(&signatures, &before, Some(&tools("read"))).changed.is_empty());
    assert_eq!(changes(&signatures, &before, Some(&tools("write"))).changed, vec!["notes"]);
    assert!(save("write", Some(&initial)).is_err());
    assert_eq!(db.get_mcp_server_tools(server.id).unwrap(), before);
    persist_reviewed(
        &db,
        &server,
        "test",
        Some(tools("write")),
        None,
        None,
        Some((&before, &signatures)),
    )
    .unwrap();
    let after = db.get_mcp_server_tools(server.id).unwrap();
    assert!(after[0].is_enabled && after[0].is_auto_run);
    assert_eq!(after[0].id, before[0].id);
    assert!(changes(&HashMap::new(), &before, Some(&tools("write"))).changed.is_empty());
}

#[test]
fn test_connection_import_rejects_local_credential_and_plugin_bindings() {
    let db = database();
    let mut foreign = request("foreign");
    foreign.headers = Some(r#"{"X-AIPP-Credential-Ref":"test-reference"}"#.into());
    assert!(import_configs(&db, &[foreign]).unwrap_err().contains("凭据引用"));
    let mut plugin = request("plugin");
    plugin.command = Some(format!("{}example", apps::bundles::runtime::PREFIX));
    assert!(import_configs(&db, &[plugin]).is_err());
    assert!(db.get_mcp_servers().unwrap().is_empty());
}

#[test]
fn test_connection_restart_quarantines_removed_tools_without_applying_new_ones() {
    let db = database();
    apps::init(&db.conn).unwrap();
    import_configs(&db, &[request("a")]).unwrap();
    let id = db.get_mcp_servers().unwrap()[0].id;
    db.toggle_mcp_server(id, true).unwrap();
    db.conn.execute("INSERT INTO app_connection(server_id,request_id,app_id,definition,label,config,status,verified_session)
        VALUES(?1,'generation','service','{}','a','{}','available','previous')",[id]).unwrap();
    let server = db.get_mcp_server(id).unwrap();
    db.upsert_mcp_server_tool(id, "removed", None, Some("{}")).unwrap();
    let retained = db.upsert_mcp_server_tool(id, "retained", None, Some("{}")).unwrap();
    db.update_mcp_server_tool(retained, true, true).unwrap();
    let old = db.get_mcp_server_tools(id).unwrap();
    let remote = [SimpleTool {
        name: "retained".into(),
        description: Some("updated description".into()),
        params_json: "{}".into(),
        signature: "null".into(),
    }, SimpleTool {
        name: "new".into(),
        description: None,
        params_json: "{}".into(),
        signature: "null".into(),
    }];
    let reason = restrict_changed_tools(
        &db,
        &server,
        &Some("generation".into()),
        &old,
        &HashMap::new(),
        Some(&remote),
    )
    .unwrap()
    .unwrap();
    assert!(reason.contains("移除 1"));
    let pending = db.get_mcp_server_tools(id).unwrap();
    assert_eq!(pending.len(), 2);
    assert!(pending[1].is_enabled && pending[1].is_auto_run);
    assert_eq!(pending[0].tool_name, "removed");
    assert!(!pending[0].is_enabled);
}

#[test]
fn test_connection_bulk_switch_preserves_auto_run_and_other_connections() {
    let db = database();
    import_configs(&db, &[request("a"), request("b")]).unwrap();
    let servers = db.get_mcp_servers().unwrap();
    let id = servers[0].id;
    let other = servers[1].id;
    let first = db.upsert_mcp_server_tool(id, "one", None, None).unwrap();
    db.update_mcp_server_tool(first, true, true).unwrap();
    db.upsert_mcp_server_tool(id, "two", None, None).unwrap();
    db.upsert_mcp_server_tool(other, "one", None, None).unwrap();
    for enabled in [false, true] {
        update_connection_tool_switches(&db, id, enabled).unwrap();
        let tools = db.get_mcp_server_tools(id).unwrap();
        assert!(tools.iter().all(|t| t.is_enabled == enabled));
        assert!(tools[0].is_auto_run);
        assert!(!tools[1].is_auto_run);
        assert!(db.get_mcp_server_tools(other).unwrap()[0].is_enabled);
    }
}

#[test]
fn test_connection_changes_explain_fields_and_ignore_json_formatting() {
    let db = database();
    import_configs(&db, &[request("diff")]).unwrap();
    let server = db.get_mcp_servers().unwrap().remove(0);
    db.upsert_mcp_server_tool(server.id, "generate", Some("old"), Some(r#"{"type":"object","properties":{"prompt":{"type":"string"}}}"#)).unwrap();
    let old = db.get_mcp_server_tools(server.id).unwrap();
    let mut new = SimpleTool {
        name: "generate".into(), description: Some("old".into()),
        params_json: r#"{ "properties": { "prompt": { "type": "string" } }, "type": "object" }"#.into(),
        signature: "null".into(),
    };
    assert!(changes(&HashMap::new(), &old, Some(std::slice::from_ref(&new))).changed.is_empty());
    new.description = Some("updated".into());
    new.params_json = r#"{"type":"object","properties":{"prompt":{"type":"string","description":"new hint"}}}"#.into();
    new.signature = r#"{"readOnlyHint":true}"#.into();
    let signatures = HashMap::from([(old[0].id, r#"{"readOnlyHint":false}"#.into())]);
    let diff = changes(&signatures, &old, Some(std::slice::from_ref(&new)));
    let details = &diff.details["generate"];
    assert_eq!(details.len(), 3);
    assert_eq!(details[0].field, "工具说明");
    assert_eq!(details[1].field, "输入参数.properties.prompt.description");
    assert_eq!(details[1].before, None);
    assert_eq!(details[1].after.as_deref(), Some("new hint"));
    assert_eq!(details[2].field, "服务声明.readOnlyHint");
}
