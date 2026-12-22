use super::*;
use rusqlite::Connection;
use serde_json::json;

fn fixture() -> (MCPDatabase,MCPServer,i64,i64) {
    let db = MCPDatabase {conn:Connection::open_in_memory().unwrap()};
    db.create_tables().unwrap();
    let agent = db.upsert_mcp_server_with_builtin("Agent",None,"stdio",Some("aipp:agent"),None,None,None,None,false,true,true,false,false).unwrap();
    let wrapper = db.upsert_mcp_server_tool(agent,"call_mcp_tool",None,Some("{}")).unwrap();
    db.update_mcp_server_tool(wrapper,true,false).unwrap();
    for name in ["load_mcp_server","load_mcp_tool"] {db.upsert_mcp_server_tool(agent,name,None,Some("{}")).unwrap();}
    let target = db.upsert_mcp_server_with_builtin("Notes",None,"http",None,None,None,Some("http://127.0.0.1/mcp"),None,false,true,false,true,false).unwrap();
    let tool = db.upsert_mcp_server_tool(target,"read_notes",None,Some("{\"type\":\"object\"}")).unwrap();
    db.update_mcp_server_tool(tool,true,false).unwrap();
    db.rebuild_dynamic_mcp_catalog().unwrap();
    let agent = db.get_mcp_server(agent).unwrap();
    (db,agent,target,tool)
}

fn arguments() -> String { json!({"server_name":"Notes","tool_name":"read_notes","parameters":{"query":"hello"}}).to_string() }

#[test]
fn test_artifact_file_native_dynamic_call_checks_loaded_scope() {
    use crate::acp_mcp_bridge::permission::{catalog, exempt_target};
    let (db, agent, _, _) = fixture();
    let wrapper = db.get_mcp_server_tools(agent.id).unwrap().into_iter()
        .find(|t| t.tool_name == "call_mcp_tool").unwrap();
    let tools = json!([{"server_id":agent.id,"tools":[{"tool_id":wrapper.id,"tool_name":wrapper.tool_name}]}]);
    let registrations = catalog(&tools.to_string()).unwrap();
    let registered = registrations.values().next().unwrap();
    let artifact = db.upsert_mcp_server_with_builtin("Artifact", None, "stdio", Some("aipp:artifact"),
        None, None, None, None, false, true, true, true, false).unwrap();
    let id = db.upsert_mcp_server_tool(artifact, "artifact_file", None, Some("{}")).unwrap();
    db.rebuild_dynamic_mcp_catalog().unwrap();
    let data = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(data.path().join("artifact_workspaces/conversation_7")).unwrap();
    let scope = crate::artifacts::files::ArtifactFiles::new(data.path(), 7);
    let resolve = |path: &str| {
        let args = json!({"server_name":"Artifact","tool_name":"artifact_file",
            "parameters":{"action":"write","file_path":path,"content":"hello"}});
        exempt_target(&db, registered, &args, 7, "", &Restrictions::default(), Some(&scope))
    };
    assert!(resolve("demo/index.html").is_none());
    db.upsert_conversation_loaded_tool(7, id, None).unwrap();
    assert_eq!(resolve("demo/index.html").unwrap().server.id, artifact);
    assert!(resolve("../demo/index.html").is_none());
    db.update_mcp_server_tool(id, false, false).unwrap();
    assert!(resolve("demo/index.html").is_none());
}

#[test]
fn test_native_review_exemption_checks_loaded_dynamic_target_in_current_conversation() {
    use crate::acp_mcp_bridge::permission::{catalog, exempt_target};
    let (db, agent, _, external_tool) = fixture();
    let wrapper = db.get_mcp_server_tools(agent.id).unwrap().into_iter().find(|t| t.tool_name == "call_mcp_tool").unwrap();
    let registrations = catalog(&json!([{"server_id":agent.id,"tools":[{"tool_id":wrapper.id,"tool_name":wrapper.tool_name}]}]).to_string()).unwrap();
    let registered = &registrations[&crate::acp_mcp_bridge::acp_loaded_tool_name(wrapper.id, &wrapper.tool_name)];
    let artifact = db.upsert_mcp_server_with_builtin("Artifact", None, "stdio", Some("aipp:artifact"),
        None, None, None, None, false, true, true, true, false).unwrap();
    let id = db.upsert_mcp_server_tool(artifact, "show_artifact", None, Some("{}")).unwrap();
    db.update_mcp_server_tool(id, true, false).unwrap();
    db.rebuild_dynamic_mcp_catalog().unwrap();
    db.upsert_conversation_loaded_tool(7, id, None).unwrap();
    db.upsert_conversation_loaded_tool(7, external_tool, None).unwrap();
    let args = json!({"server_name":"Artifact","tool_name":"show_artifact","parameters":{}});
    let resolve = |cid, args: &serde_json::Value| exempt_target(&db, registered, args, cid, "", &Restrictions::default(), None);
    assert_eq!(resolve(7, &args).unwrap().server.id, artifact);
    assert!(resolve(8, &args).is_none());
    let external = serde_json::from_str(&arguments()).unwrap();
    assert!(resolve(7, &external).is_none());
    let grant = |cid| crate::acp_mcp_bridge::permission::external_target(&db,registered,&external,cid,&Restrictions::default());
    assert!(grant(8).is_none());
    let target = grant(7).unwrap();
    assert_eq!(target.tool_name,"read_notes");
    assert_eq!(target.server.name,"Notes");
    assert_eq!(target.parameters,r#"{"query":"hello"}"#);
    db.update_mcp_server_tool(external_tool,false,false).unwrap();
    assert!(grant(7).is_none());
}

#[test]
fn test_native_dynamic_call_requires_object_parameters_even_for_loaded_target() {
    let (db, agent, _, tool) = fixture();
    db.upsert_conversation_loaded_tool(7, tool, None).unwrap();
    for value in [None, Some(json!("{}")), Some(json!([])), Some(json!(null))] {
        let mut args = json!({"server_name":"Notes","tool_name":"read_notes"});
        if let Some(value) = value { args["parameters"] = value; }
        let failure = error(resolve_target(&db, agent.clone(), "call_mcp_tool", &args.to_string(), 7, &Restrictions::default()));
        assert!(failure.contains("parameters 对象"));
    }
}
fn error(result: Result<Target,String>) -> String {match result {Ok(_)=>panic!("unexpected execution target"),Err(e)=>e}}

#[test]
fn test_native_dynamic_call_dispatches_loaded_target_instead_of_agent_wrapper() {
    let (db,agent,id,tool) = fixture();
    db.upsert_conversation_loaded_tool(7,tool,Some("load_mcp_tool")).unwrap();
    let target = resolve_target(&db,agent,"call_mcp_tool",&arguments(),7,&Restrictions::default()).unwrap();
    assert_eq!(target.server.id,id);
    assert_eq!(target.server.transport_type,"http");
    assert_eq!(target.server.command,None);
    assert_eq!(target.tool_name,"read_notes");
    assert_eq!(serde_json::from_str::<serde_json::Value>(&target.parameters).unwrap(),json!({"query":"hello"}));
}

#[test]
fn test_native_dynamic_call_requires_current_conversation_load_and_fresh_schema() {
    let (db,agent,_,tool) = fixture();
    assert!(error(resolve_target(&db,agent.clone(),"call_mcp_tool",&arguments(),7,&Restrictions::default())).contains("尚未加载"));
    db.upsert_conversation_loaded_tool(8,tool,None).unwrap();
    assert!(resolve_target(&db,agent.clone(),"call_mcp_tool",&arguments(),7,&Restrictions::default()).is_err());
    db.upsert_conversation_loaded_tool(7,tool,None).unwrap();
    db.conn.execute("UPDATE mcp_server_tool SET parameters='changed' WHERE id=?1",[tool]).unwrap();
    assert!(error(resolve_target(&db,agent,"call_mcp_tool",&arguments(),7,&Restrictions::default())).contains("已失效"));
}

#[test]
fn test_native_dynamic_call_rechecks_service_tool_and_assistant_denials() {
    let (db,agent,id,tool) = fixture();
    db.upsert_conversation_loaded_tool(7,tool,None).unwrap();
    db.update_mcp_server_tool(tool,false,false).unwrap();
    assert!(error(resolve_target(&db,agent.clone(),"call_mcp_tool",&arguments(),7,&Restrictions::default())).contains("已禁用"));
    db.update_mcp_server_tool(tool,true,false).unwrap();
    db.conn.execute("UPDATE mcp_server SET is_enabled=0 WHERE id=?1",[id]).unwrap();
    assert!(error(resolve_target(&db,agent.clone(),"call_mcp_tool",&arguments(),7,&Restrictions::default())).contains("已禁用"));
    db.conn.execute("UPDATE mcp_server SET is_enabled=1 WHERE id=?1",[id]).unwrap();
    let assistants = crate::db::assistant_db::AssistantDatabase {conn:Connection::open_in_memory().unwrap(),mcp_conn:Connection::open_in_memory().unwrap()};
    assistants.create_tables().unwrap();
    let assistant = assistants.add_assistant("test","",Some(4),false).unwrap();
    assistants.upsert_assistant_mcp_config(assistant,id,false).unwrap();
    let access = Restrictions::load(&assistants,assistant).unwrap();
    assert!(error(resolve_target(&db,agent.clone(),"call_mcp_tool",&arguments(),7,&access)).contains("已禁用"));
    assistants.upsert_assistant_mcp_config(assistant,id,true).unwrap();
    assistants.upsert_assistant_mcp_tool_config(assistant,tool,false,false).unwrap();
    let access = Restrictions::load(&assistants,assistant).unwrap();
    assert!(error(resolve_target(&db,agent,"call_mcp_tool",&arguments(),7,&access)).contains("已禁用"));
}

#[test]
fn test_native_dynamic_call_rejects_missing_target_and_recursive_wrapper() {
    let (db,agent,_,_) = fixture();
    for args in [json!({}),json!({"server_name":"missing","tool_name":"read_notes"}),
        json!({"server_name":"Notes","tool_name":"missing"}),
        json!({"server_name":"Agent","tool_name":"call_mcp_tool","parameters":{}})] {
        assert!(resolve_target(&db,agent.clone(),"call_mcp_tool",&args.to_string(),7,&Restrictions::default()).is_err());
    }
    let target = resolve_target(&db,agent.clone(),"load_mcp_tool","{\"names\":[\"read\"]}",7,&Restrictions::default()).unwrap();
    assert_eq!(target.server.id,agent.id);
    assert_eq!(target.tool_name,"load_mcp_tool");
}

#[test]
fn test_native_dynamic_call_does_not_project_third_party_tools_with_same_name() {
    let (db,_,id,_) = fixture();
    let source = db.get_mcp_server(id).unwrap();
    let target = resolve_target(&db,source,"call_mcp_tool",&arguments(),7,&Restrictions::default()).unwrap();
    assert_eq!(target.server.id,id);
    assert_eq!(target.tool_name,"call_mcp_tool");
    assert_eq!(target.parameters,arguments());
}

#[tokio::test]
async fn test_native_dynamic_call_reaches_transport_and_returns_its_result() {
    let (db,agent,id,tool) = fixture();
    db.upsert_conversation_loaded_tool(7,tool,None).unwrap();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let result = dispatch(&db,agent.clone(),"call_mcp_tool",&arguments(),7,&Restrictions::default(),|target| {
        calls.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
        assert_eq!(target.server.id,id);
        assert_eq!(target.tool_name,"read_notes");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&target.parameters).unwrap(),json!({"query":"hello"}));
        async { Ok("actual tool result".into()) }
    }).await.unwrap();
    assert_eq!(result,"actual tool result");
    let error = dispatch(&db,agent.clone(),"call_mcp_tool",&arguments(),8,&Restrictions::default(),|_| {
        calls.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
        async { Ok("must not execute".into()) }
    }).await.unwrap_err();
    assert!(error.contains("尚未加载"));
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst),1);
    let error = dispatch(&db,agent.clone(),"call_mcp_tool",&arguments(),7,&Restrictions::default(),|_| async {
        Err("original transport error".into())
    }).await.unwrap_err();
    assert_eq!(error,"original transport error");

    // When loaded in compact mode, call_mcp_tool errors append a hint to inspect fields/full schema.
    db.upsert_conversation_loaded_tool(11, tool, Some("manual_compact")).unwrap();
    let compact_error = dispatch(&db,agent,"call_mcp_tool",&arguments(),11,&Restrictions::default(),|_| async {
        Err("invalid param model".into())
    }).await.unwrap_err();
    assert!(compact_error.contains("invalid param model"));
    assert!(compact_error.contains("detail=\"full\""));
}

#[tokio::test]
async fn test_native_dynamic_entries_recheck_global_flags_after_session_start() {
    for name in ["load_mcp_server","load_mcp_tool","call_mcp_tool"] {
        let (db,agent,_,tool) = fixture();
        db.upsert_conversation_loaded_tool(7,tool,None).unwrap();
        let entry = db.get_mcp_server_tools(agent.id).unwrap().into_iter().find(|t|t.tool_name==name).unwrap();
        assert!(resolve_target(&db,agent.clone(),name,&arguments(),7,&Restrictions::default()).is_ok());
        db.update_mcp_server_tool(entry.id,false,false).unwrap();
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let failure = dispatch(&db,agent.clone(),name,&arguments(),7,&Restrictions::default(),|_| {
            calls.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
            async {Ok("must not execute".into())}
        }).await.unwrap_err();
        assert!(failure.contains("已停用"));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst),0);
        db.update_mcp_server_tool(entry.id,true,false).unwrap();
        db.conn.execute("UPDATE mcp_server SET is_enabled=0 WHERE id=?1",[agent.id]).unwrap();
        assert!(error(resolve_target(&db,agent,name,&arguments(),7,&Restrictions::default())).contains("已停用"));
    }
}

#[test]
fn test_butler_context_tool_guidance_uses_published_catalog() {
    let role = "成员角色\n- 要把其他成员的答复原样交给用户时，用 `preview_message` 展示";
    let tools = json!([{"server_id":1,"tools":[
        {"tool_id":1,"tool_name":"load_mcp_tool"},{"tool_id":2,"tool_name":"call_mcp_tool"},
        {"tool_id":3,"tool_name":"report_progress"}
    ]}]);
    let plain = crate::acp_mcp_bridge::native_butler_instructions(role, &tools.to_string()).unwrap();
    assert!(plain.starts_with("成员角色"));
    assert!(plain.contains("aipp_t3_report_progress"));
    assert!(!plain.contains("preview_message"));
    assert!(!plain.contains("call_mcp_tool"));
    let mut dynamic = tools;
    dynamic[0]["dynamic_loading_enabled"] = json!(true);
    let instructions = crate::acp_mcp_bridge::native_butler_instructions(role, &dynamic.to_string()).unwrap();
    assert!(instructions.contains("aipp_t2_call_mcp_tool"));
    assert!(instructions.contains("server_name 取加载结果的 server，tool_name 取 tool"));

    let with_server_loader = json!([{"server_id":1,"dynamic_loading_enabled":true,"tools":[
        {"tool_id":1,"tool_name":"load_mcp_tool"},{"tool_id":2,"tool_name":"call_mcp_tool"},
        {"tool_id":4,"tool_name":"load_mcp_server"}
    ]}]);
    let catalog = vec![
        ("Search".to_string(), "联网搜索与网页抓取".to_string()),
        ("Notes".to_string(), String::new()),
    ];
    let with_catalog = crate::acp_mcp_bridge::native_butler_instructions_with_catalog(
        role,
        &with_server_loader.to_string(),
        &catalog,
    )
    .unwrap();
    assert!(with_catalog.contains("aipp_t4_load_mcp_server"));
    assert!(with_catalog.contains("## 可动态加载的 MCP 工具集目录"));
    assert!(with_catalog.contains("- `Search`：联网搜索与网页抓取"));
    assert!(with_catalog.contains("- `Notes`：暂无摘要"));

    let ordinary_native = crate::acp_mcp_bridge::native_dynamic_mcp_instructions(
        &with_server_loader.to_string(),
        &catalog,
    )
    .unwrap()
    .expect("ordinary native agent turn should receive dynamic catalog instructions");
    assert!(ordinary_native.contains("aipp_t4_load_mcp_server"));
    assert!(ordinary_native.contains("aipp_t1_load_mcp_tool"));
    assert!(ordinary_native.contains("aipp_t2_call_mcp_tool"));
    assert!(ordinary_native.contains("- `Search`：联网搜索与网页抓取"));
    assert!(ordinary_native.contains("必须先调用"));

    let disabled_native = crate::acp_mcp_bridge::native_dynamic_mcp_instructions(
        &json!([{"server_id":1,"tools":[{"tool_id":1,"tool_name":"load_mcp_tool"}]}]).to_string(),
        &catalog,
    )
    .unwrap();
    assert!(disabled_native.is_none());
}
