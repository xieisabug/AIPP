use super::*;
use serde_json::json;

#[test]
fn test_artifact_file_native_registration_and_execution_recheck() {
    use crate::mcp::builtin_mcp::templates::{get_builtin_tools_for_command, register_builtin_tools};
    let db = MCPDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    let server = db.upsert_mcp_server_with_builtin("Artifact", None, "stdio", Some("aipp:artifact"),
        None, None, None, None, false, true, true, true, false).unwrap();
    register_builtin_tools(&db, server, &get_builtin_tools_for_command("aipp:artifact")).unwrap();
    let tool = db.get_mcp_server_tools(server).unwrap().into_iter()
        .find(|tool| tool.tool_name == "artifact_file").unwrap();
    let reg = Registration { server, id: tool.id, name: tool.tool_name };
    let data = tempfile::tempdir().unwrap();
    let dir = data.path().join("artifact_workspaces/conversation_7/artifacts/demo");
    std::fs::create_dir_all(&dir).unwrap();
    let scope = ArtifactFiles::new(data.path(), 7);
    let access = Restrictions::default();
    let args = json!({"action":"write","file_path":"demo/index.html","content":"hello"});
    let resolve = |kind, args: &Value| exempt_target(&db, &reg, args, 7, kind, &access, Some(&scope));
    let target = resolve("normal", &args).unwrap();
    assert!(resolve("normal", &json!({"action":"write","file_path":"../other/file"})).is_none());
    assert!(resolve(crate::proactive::tools::PROACTIVE_RUN_KIND, &args).is_none());
    let mut exemptions = Exemptions::default();
    exemptions.record(&reg, &args, &target);
    let check = || exemptions.check(server, &reg.name, &args, &target, Some(&scope));
    assert!(check().is_ok());
    let outside = data.path().join("outside");
    std::fs::write(&outside, "unrelated").unwrap();
    std::fs::hard_link(&outside, dir.join("index.html")).unwrap();
    assert!(check().is_err());
}

#[test]
fn test_proactive_registered_tools_use_patrol_restrictions_before_native_exemption() {
    let db = MCPDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    let server = db.upsert_mcp_server_with_builtin("Agent", None, "stdio", Some("aipp:agent"),
        None, None, None, None, false, true, true, true, false).unwrap();
    let register = |name: &str, enabled| {
        let id = db.upsert_mcp_server_tool(server, name, None, Some("{}")).unwrap();
        db.update_mcp_server_tool(id, enabled, false).unwrap();
        Registration { server, id, name: name.into() }
    };
    let access = Restrictions::default();
    let patrol = crate::proactive::tools::PROACTIVE_RUN_KIND;
    for definition in crate::proactive::tools::definitions() {
        let tool = register(&definition.name, true);
        assert!(exempt_target(&db, &tool, &json!({}), 1, patrol, &access, None).is_some(), "{}", tool.name);
        db.update_mcp_server_tool(tool.id, false, false).unwrap();
        assert!(exempt_target(&db, &tool, &json!({}), 1, patrol, &access, None).is_none());
    }
    let schedule = register("schedule_task", true);
    for (action, expected) in [("list", true), ("get", true), ("runs", true), ("pause", false), ("decide", false)] {
        assert_eq!(exempt_target(&db, &schedule, &json!({"action": action}), 1, patrol, &access, None).is_some(), expected);
    }
    let load = register("load_mcp_server", true);
    assert!(exempt_target(&db, &load, &json!({"server_name": "example"}), 1, patrol, &access, None).is_some());
}

#[test]
fn test_native_review_exemption_uses_registered_source_arguments_and_target() {
    let db = MCPDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    let access = Restrictions::default();
    let mut snapshot = Vec::new();
    let mut names = Vec::new();
    for (name, builtin) in [("Agent", true), ("External", false)] {
        let server = db.upsert_mcp_server_with_builtin(name, None, "stdio", Some("aipp:agent"),
            None, None, None, None, false, true, builtin, true, false).unwrap();
        let id = db.upsert_mcp_server_tool(server, "schedule_task", None, Some("{}")).unwrap();
        db.update_mcp_server_tool(id, true, false).unwrap();
        snapshot.push(json!({"server_id":server,"tools":[{"tool_id":id,"tool_name":"schedule_task"}]}));
        names.push(acp_loaded_tool_name(id, "schedule_task"));
    }
    let catalog = catalog(&json!(snapshot).to_string()).unwrap();
    let registered = &catalog[&names[0]];
    let args = json!({"action":"list"});
    let resolve = |reg, args: &Value| exempt_target(&db, reg, args, 7, "", &access, None);
    let target = resolve(registered, &args).unwrap();
    assert!(catalog.get("schedule_task").is_none());
    assert!(resolve(&catalog[&names[1]], &args).is_none());
    for non_exempt in [json!({"action":"delete"}), json!({}), json!(null), json!("{\"action\":\"list\"}")] {
        assert!(resolve(registered, &non_exempt).is_none());
    }
    let mut exemptions = Exemptions::default();
    exemptions.record(registered, &args, &target);
    assert!(exemptions.check(registered.server, &registered.name, &args, &target, None).is_ok());
    let changed = dynamic::Target { server: db.get_mcp_server(catalog[&names[1]].server).unwrap(),
        tool_name: target.tool_name, parameters: target.parameters };
    assert!(exemptions.check(registered.server, &registered.name, &args, &changed, None).is_err());
    db.update_mcp_server_tool(registered.id, false, false).unwrap();
    assert!(resolve(registered, &args).is_none());
}

#[test]
fn test_native_review_exemption_requires_protocol_identity_and_actual_arguments() {
    let registered = "aipp_t42_report_progress";
    let args = json!({"text":"working"});
    let method = "mcpServer/elicitation/request";
    let mut codex = json!({"serverName":"aipp","_meta":{"codex_approval_kind":"mcp_tool_call","tool_name":registered,"tool_params":args}});
    assert_eq!(codex_call(method, &codex), Some((registered, &args)));
    assert!(codex_call("item/commandExecution/requestApproval", &codex).is_none());
    codex["serverName"] = json!("other");
    assert!(codex_call(method, &codex).is_none());
    codex["serverName"] = json!("aipp");
    codex["_meta"].as_object_mut().unwrap().remove("tool_params");
    codex["_meta"]["tool_params_display"] = json!([{"value":args}]);
    assert!(codex_call(method, &codex).is_none());

    let mut claude = json!({"subtype":"can_use_tool","tool_name": format!("mcp__aipp__{registered}"),"input":args});
    assert_eq!(claude_call(&claude), Some((registered, &args)));
    claude["tool_name"] = json!("Bash");
    claude["input"] = json!({"tool_name":registered,"serverName":"aipp"});
    assert!(claude_call(&claude).is_none());
    let metadata = json!({"mcp":{"serverName":"AIPP MCP Tools","toolName":registered}});
    let meta = metadata.as_object().unwrap();
    assert_eq!(acp_call(meta, &args, "AIPP MCP Tools"), Some((registered, &args)));
    assert!(acp_call(meta, &args, "aipp").is_none());
    assert!(acp_call(&Default::default(), &metadata, "AIPP MCP Tools").is_none());
}
