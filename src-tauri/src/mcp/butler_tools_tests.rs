use super::*;

#[test]
fn test_scheduled_approval_exposes_only_decide_to_both_channels() {
    let db = MCPDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    let id = db.upsert_mcp_server_with_builtin("Agent", None, "stdio", Some("aipp:agent"),
        None, None, None, None, false, true, true, false, false).unwrap();
    register_builtin_tools(&db, id, &get_builtin_tools_for_command("aipp:agent")).unwrap();
    let servers = approval_tools_from_db(&db).unwrap();
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].tools.len(), 1);
    let tool = &servers[0].tools[0];
    assert_eq!(tool.name, "schedule_task");
    let schema: serde_json::Value = serde_json::from_str(&tool.parameters).unwrap();
    assert_eq!(schema["properties"]["action"]["enum"], serde_json::json!(["decide"]));
    let payload = crate::api::ai::acp::selected_tools_payload(servers).unwrap();
    assert!(payload.contains("decide") && !payload.contains("message_bot") && !payload.contains("run_now"));
}

#[cfg(desktop)]
#[test]
fn test_builtin_upgrade_repairs_missing_tool_during_butler_send() {
    let db = MCPDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    for command in ["aipp:agent", "aipp:superadmin", "aipp:ui_interaction"] {
        let id = db.upsert_mcp_server_with_builtin(command, None, "stdio", Some(command),
            None, None, None, None, false, true, true, false, false).unwrap();
        let mut tools = get_builtin_tools_for_command(command);
        tools.retain(|t| t.name != "present_choices");
        register_builtin_tools(&db, id, &tools).unwrap();
    }
    for kind in ["butler_main", "butler_contact"] {
        let mut selected = Vec::new();
        merge_tools(&mut selected, direct_servers(&db, kind).unwrap(), kind);
        let ui = selected.iter().find(|s| s.command.as_deref() == Some("aipp:ui_interaction")).unwrap();
        let choices = ui.tools.iter().find(|t| t.name == "present_choices").unwrap();
        assert!(choices.is_enabled && !choices.is_auto_run);
        assert!(db.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM mcp_tool_catalog WHERE tool_id=?1 AND summary_generated_at IS NOT NULL)",
            [choices.id], |r| r.get::<_, bool>(0),
        ).unwrap());
    }
}

#[test]
fn test_scheduled_tools_hide_empty_fixed_operations_even_on_configured_servers() {
    for butler_mode in [false, true] {
        for has_operations in [false, true] {
            let mut servers = vec![server(1, "aipp:agent")];
            filter_scheduled_tools(&mut servers, butler_mode, has_operations);
            let has = |name: &str| servers[0].tools.iter().any(|t| t.name == name);
            assert_eq!(has("run_authorized_operation"), has_operations);
            assert!(has("schedule_task"));
        }
    }
}

fn server(id: i64, command: &str) -> MCPServerWithTools {
    MCPServerWithTools { id, name:command.into(),summary:String::new(),command:Some(command.into()),is_enabled:false,
        tools:get_builtin_tools_for_command(command).into_iter().enumerate().map(|(n,t)|MCPToolInfo {
            id:n as i64+id*100,name:t.name,description:t.description,parameters:t.input_schema.to_string(),
            is_enabled:false,is_auto_run:false,
        }).collect() }
}

#[test]
fn test_butler_tools_inject_unconfigured_assistants_in_all_butler_conversations() {
    for kind in ["butler_main","butler_contact","butler_task"] {
        for dynamic in [false,true] {
            let mut configured=Vec::new();
            merge_tools(&mut configured,vec![server(1,"aipp:agent"),server(2,"aipp:superadmin"),server(3,"aipp:ui_interaction")],kind);
            let names:Vec<_>=configured.iter().flat_map(|s|s.tools.iter().filter(move |t|
                !dynamic || super::super::builtin_mcp::templates::is_dynamic_loading_fixed_tool(s.command.as_deref(),&t.name,true)))
                .map(|t|t.name.as_str()).collect();
            // 受托助手可在自己的会话里向用户提问；其余界面交互工具仍按助手自身配置。
            assert!(!names.contains(&"preview_code"),"{kind} should not force preview tools");
            assert!(names.contains(&"preview_message"), "{kind} dynamic={dynamic} missing preview_message");
            for expected in ["list_assistants","get_assistant_details","get_assistant_exchange","stop_assistant_exchange","message_bot","read_work_context","butler_memory","superadmin_execute","superadmin_undo","ask_user_question","schedule_task"] {
                assert!(names.contains(&expected),"{kind} dynamic={dynamic} missing {expected}");
            }
            assert!(configured.iter().all(|s|s.is_enabled&&s.tools.iter().all(|t|t.is_enabled)));
            assert!(!names.contains(&"continue_work") && !names.contains(&"resume_work"));
            // Runtime overrides keep the original auto-run/review policy.
            assert!(configured.iter().flat_map(|s|&s.tools).all(|t|!t.is_auto_run));
        }
    }
}

#[test]
fn test_onboarding_aux_native_chief_scoped_tools_include_main_capabilities() {
    let mut tools = Vec::new();
    merge_tools(&mut tools, vec![server(1, "aipp:agent"), server(2, "aipp:superadmin")], "butler_main");
    let payload = crate::api::ai::acp::selected_tools_payload(tools).unwrap();
    let native: serde_json::Value = serde_json::from_str(&payload).unwrap();
    let names: Vec<_> = native.as_array().unwrap().iter().flat_map(|s| s["tools"].as_array().unwrap())
        .map(|tool| tool["tool_name"].as_str().unwrap()).collect();
    assert!(!names.contains(&"spawn_task_conversation"));
    for expected in ["task_conversation_operation", "report_progress",
        "preview_message", "superadmin_execute", "schedule_task"] {
        assert!(names.contains(&expected), "原生管家缺少 {expected}");
    }
}

#[test]
fn test_butler_tools_group_member_has_same_permissions_as_other_butler_assistants() {
    // 管家模式下所有助手与总管家权限一致，群成员也能协作、管理定时任务；只有独立任务工具留在主会话。
    let mut configured=vec![server(1,"aipp:agent")];
    for tool in &mut configured[0].tools { tool.is_enabled=true; }
    merge_tools(&mut configured,vec![server(1,"aipp:agent"),server(2,"aipp:superadmin"),server(3,"aipp:ui_interaction")],"butler_group_member");
    let names:Vec<_>=configured.iter().flat_map(|s|s.tools.iter()).map(|t|t.name.as_str()).collect();
    for expected in ["butler_memory","superadmin_execute","superadmin_undo","ask_user_question","message_bot","list_assistants","search_bot_history","schedule_task"] {
        assert!(names.contains(&expected),"group member missing {expected}");
    }
    for hidden in ["spawn_task_conversation","task_conversation_operation","preview_message"] {
        assert!(!names.contains(&hidden),"group member should not see {hidden}");
    }
    assert!(is_direct_tool("butler_group_member",Some("aipp:agent"),"message_bot"));
    assert!(is_direct_tool("butler_group_member",Some("aipp:agent"),"schedule_task"));
    assert!(is_direct_tool("butler_group_member",Some("aipp:superadmin"),"superadmin_execute"));
    // 群成员读写的是本群记忆，所以记忆工具在群里保留。
    assert!(is_direct_tool("butler_group_member",Some("aipp:agent"),"butler_memory"));
}

#[test]
fn test_butler_tools_global_baseline_merges_without_duplicates() {
    let mut configured=vec![server(5,"aipp:operation")];
    configured[0].tools.truncate(1);
    let first=configured[0].tools[0].name.clone();
    let mut baseline=server(5,"aipp:operation");
    for tool in &mut baseline.tools { tool.is_enabled=true; }
    let total=baseline.tools.len();
    let mut search=server(6,"aipp:search");
    search.is_enabled=true;
    add_baseline(&mut configured,vec![baseline,search]);
    assert_eq!(configured.len(),2);
    assert_eq!(configured[0].tools.len(),total,"已有服务补齐缺少的工具");
    assert!(configured[0].tools.iter().find(|t|t.name==first).unwrap().is_enabled,"已有工具改为启用而不是重复");
    assert!(configured.iter().all(|s|s.is_enabled));
}

#[test]
fn test_butler_group_history_tool_only_in_group_member_sessions() {
    for kind in ["butler_group_member", "butler_main", "butler_contact", "butler_task", "scheduled_run", "normal"] {
        let mut configured = vec![server(1, "aipp:agent")];
        merge_tools(&mut configured, vec![server(1, "aipp:agent")], kind);
        for name in ["read_group_history", "react_to_group_message", "list_group_emojis"] {
            let visible = configured[0].tools.iter().any(|t| t.name == name);
            assert_eq!(visible, kind == "butler_group_member", "{kind}: {name}");
            assert_eq!(is_direct_tool(kind, Some("aipp:agent"), name), visible);
        }
    }
}

#[test]
fn test_butler_tools_overrides_disabled_config_without_duplicates_or_schema_drift() {
    let mut configured=vec![server(1,"aipp:agent"),server(2,"aipp:superadmin")];
    merge_tools(&mut configured,vec![server(1,"aipp:agent"),server(2,"aipp:superadmin")],"butler_contact");
    let first=serde_json::to_value(&configured).unwrap();
    merge_tools(&mut configured,vec![server(1,"aipp:agent"),server(2,"aipp:superadmin")],"butler_contact");
    assert_eq!(first,serde_json::to_value(&configured).unwrap());
    for s in configured { let mut names=std::collections::HashSet::new(); for t in s.tools {assert!(names.insert(t.name));} }
}

#[test]
fn test_butler_tools_do_not_grant_administration_to_normal_chats() {
    for kind in ["normal","chat",""] {
        let mut configured=Vec::new();
        merge_tools(&mut configured,vec![server(1,"aipp:agent"),server(2,"aipp:superadmin")],kind);
        assert!(configured.is_empty());
        assert!(!is_direct_tool(kind,Some("aipp:superadmin"),"superadmin_execute"));
        assert!(!is_direct_tool(kind,Some("aipp:agent"),"list_assistants"));
        assert!(!is_direct_tool(kind,Some("aipp:agent"),"butler_memory"));
        let mut configured=vec![server(1,"aipp:agent"),server(2,"aipp:superadmin")];
        merge_tools(&mut configured,Vec::new(),kind);
        assert_eq!(configured.len(),1);
        assert!(!configured[0].tools.iter().any(|t|crate::api::butler_peer::is_peer_tool(&t.name)||t.name=="butler_memory"));
    }
    assert!(!is_direct_tool("butler_contact",Some("aipp:superadmin"),"not_a_tool"));
    assert!(!is_direct_tool("butler_contact",Some("aipp:operation"),"execute_command"));
}

#[tokio::test]
async fn test_butler_tools_have_direct_schemas_in_native_bridge_and_xml_only_in_prompt() {
    let mut servers=Vec::new();
    merge_tools(&mut servers,vec![server(1,"aipp:agent"),server(2,"aipp:superadmin"),server(3,"aipp:ui_interaction")],"butler_contact");
    let payload=crate::api::ai::acp::selected_tools_payload(servers.clone()).unwrap();
    let native:serde_json::Value=serde_json::from_str(&payload).unwrap();
    let names:Vec<_>=native.as_array().unwrap().iter().flat_map(|s|s["tools"].as_array().unwrap())
        .map(|t|t["tool_name"].as_str().unwrap()).collect();
    assert!(names.contains(&"butler_memory"));assert!(names.contains(&"read_work_context"));assert!(names.contains(&"superadmin_execute"));assert!(names.contains(&"get_assistant_details"));
    let info=MCPInfoForAssistant {enabled_servers:servers,use_native_toolcall:false,dynamic_loading_enabled:true};
    let prompt=super::super::prompt::format_mcp_prompt(String::new(),&info).await;
    assert!(prompt.contains("butler_memory"));assert!(prompt.contains("superadmin_execute"));assert!(prompt.contains("get_assistant_details"));
    assert!(prompt.contains("server_name: aipp:superadmin"));
    let (tools,mapping)=crate::api::ai_api::build_tools_with_mapping(&info.enabled_servers);
    assert_eq!(tools.len(),names.len());
    assert!(mapping.values().any(|(_,tool)|tool=="superadmin_execute"));

    let native_info = MCPInfoForAssistant { use_native_toolcall: true, ..info };
    let native_prompt = crate::mcp::format_mcp_prompt("role".into(), &native_info).await;
    let config = crate::api::ai_api::scoped_tool_config(&native_info.enabled_servers, true);
    for name in ["schedule_task", "ask_user_question", "superadmin_execute"] {
        assert!(config.tool_name_mapping.values().any(|(_, tool)| tool == name));
        assert!(prompt.contains(&format!("**{name}**")));
        assert!(!native_prompt.contains(name));
    }
    assert_eq!(config.tools.len(), tools.len());
    assert!(!native_prompt.contains(" - parameters:"));
    assert!(!native_prompt.contains(" - description:"));
    assert!(native_prompt.contains("call_mcp_tool"));
    assert!(native_prompt.contains("load_skill"));
}

#[test]
fn test_globally_enabled_servers_uses_catalog_summary_and_first_paragraph_fallback() {
    let db = MCPDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    db.conn.execute_batch(r#"
        INSERT INTO mcp_server(id, name, description, transport_type, is_enabled, is_builtin) VALUES
            (10, 'CustomSummarized', 'Raw English desc', 'http', 1, 0),
            (11, 'CustomUnsummarized', 'First paragraph lead.

Long billing details...', 'http', 1, 0);
        INSERT INTO mcp_server_tool(id, server_id, tool_name, tool_description, is_enabled, parameters) VALUES
            (100, 10, 't1', 'd1', 1, '{}'),
            (101, 11, 't2', 'd2', 1, '{}');
    "#).unwrap();
    db.rebuild_dynamic_mcp_catalog_force().unwrap();
    db.update_server_catalog_summary(10, "中文 AI 服务摘要").unwrap();

    let servers = globally_enabled_servers(&db).unwrap();
    let s10 = servers.iter().find(|s| s.id == 10).unwrap();
    let s11 = servers.iter().find(|s| s.id == 11).unwrap();
    assert_eq!(s10.summary, "中文 AI 服务摘要");
    assert_eq!(s11.summary, "First paragraph lead.");
}
