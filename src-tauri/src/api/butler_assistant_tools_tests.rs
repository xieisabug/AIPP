use super::*;
use crate::db::butler_peer;

fn database() -> Connection {
    let conn=Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE conversation(id INTEGER PRIMARY KEY,assistant_id INTEGER,conversation_kind TEXT);
        CREATE TABLE message(id INTEGER PRIMARY KEY,conversation_id INTEGER,message_type TEXT,content TEXT,metadata_json TEXT);
        INSERT INTO conversation VALUES (10,1,'butler_main'),(20,2,'butler_contact'),(30,3,'butler_contact');").unwrap();
    butler_peer::schema(&conn).unwrap();
    conn.execute_batch("INSERT INTO butler_peer_exchange(id,root,owner,target,sender,recipient,request_key,body,state,round_no,max_rounds)
        VALUES (1,100,10,20,'总管家','写作','one','初稿','delivered',1,6),
        (2,100,10,20,'总管家','写作','two','修订','waiting',2,6),
        (3,200,20,30,'写作','审稿','three','另一个任务','queued',1,6);").unwrap();
    conn
}

#[test]
fn test_assistant_exchange_query_is_read_only_scoped_and_paginated() {
    let conn=database();
    conn.execute_batch("PRAGMA query_only=ON").unwrap();
    let first=exchange_tool(&conn,10,"get_assistant_exchange",&json!({"limit":1})).unwrap();
    assert_eq!(first["exchanges"][0]["exchange_id"],2);
    assert!(first["exchanges"][0]["request"].is_null());
    assert_eq!(first["next_before_id"],2);
    let next=exchange_tool(&conn,10,"get_assistant_exchange",&json!({"before_id":2,"include_context":true})).unwrap();
    assert_eq!(next["exchanges"].as_array().unwrap().len(),1);
    assert_eq!(next["exchanges"][0]["request"],"初稿");
    assert!(exchange_tool(&conn,30,"get_assistant_exchange",&json!({"exchange_id":1})).is_err());
    assert!(exchange_tool(&conn,10,"get_assistant_exchange",&json!({"exchange_id":999})).is_err());
}

#[test]
fn test_assistant_exchange_stop_is_idempotent_and_preserves_other_work() {
    let conn=database();
    let args=json!({"exchange_id":2,"reason":"用户要求停止本轮审稿"});
    assert!(exchange_tool(&conn,30,"stop_assistant_exchange",&args).is_err());
    let result=exchange_tool(&conn,10,"stop_assistant_exchange",&args).unwrap();
    assert_eq!((result["stopped"].as_bool(),result["chain"].as_i64()),(Some(true),Some(100)));
    exchange_tool(&conn,10,"stop_assistant_exchange",&args).unwrap();
    let records=[1,2,3].map(|id|butler_peer::get(&conn,id).unwrap().unwrap());
    assert_eq!(records.iter().find(|r|r.id==1).unwrap().state,"delivered");
    assert_eq!(records.iter().find(|r|r.id==2).unwrap().state,"stopped");
    assert_eq!(records.iter().find(|r|r.id==3).unwrap().state,"queued");
    assert!(!butler_peer::claim(&conn,records.iter().find(|r|r.id==2).unwrap()).unwrap());
    let count:i64=conn.query_row("SELECT count(*) FROM butler_peer_stop",[],|r|r.get(0)).unwrap();
    assert_eq!(count,1);
    let details=exchange_tool(&conn,10,"get_assistant_exchange",&json!({"exchange_id":2})).unwrap();
    assert_eq!(details["stop_reason"],args["reason"]);
}

#[test]
fn test_butler_agent_tools_declare_string_enum_types() {
    let tools = crate::mcp::builtin_mcp::templates::get_builtin_tools_for_command("aipp:agent");
    for (name, path) in [
        ("get_assistant_details", "/properties/sections/items"),
        ("search_own_history", "/properties/scope"),
    ] {
        let tool = tools.iter().find(|tool| tool.name == name).unwrap();
        let schema = tool.input_schema.pointer(path).unwrap();
        assert_eq!(schema["type"], "string", "{name}{path}");
        assert!(schema["enum"].as_array().unwrap().iter().all(Value::is_string));
    }
}

#[test]
fn test_assistant_details_validate_sections_and_bounds() {
    assert_eq!(sections(&json!({})).unwrap(),vec!["profile","runtime"]);
    assert!(sections(&json!({"sections":["credentials"]})).is_err());
    assert!(sections(&json!({"sections":"prompt"})).is_err());
    assert!(limit(&json!({"limit":0})).is_err());
    assert!(limit(&json!({"limit":500})).is_err());
    assert!(number(&json!({"offset":-1}),"offset",0,100).is_err());
    let result=page(vec![json!("a"),json!("b"),json!("c")],1,1);
    assert_eq!(result["items"],json!(["b"]));assert_eq!(result["next_offset"],2);
}

fn assistant(id: i64, name: &str, description: &str) -> Assistant {
    Assistant {
        id, name: name.into(), description: Some(description.into()), assistant_type: Some(4),
        is_addition: false, created_time: String::new(),
    }
}

fn directory() -> (Vec<Assistant>, AssistantFolders) {
    let assistants = vec![
        assistant(5, "未归类", "设计"),
        assistant(3, "小明", "前端开发"),
        assistant(1, crate::api::butler_api::BUTLER_SYSTEM_ASSISTANT_NAME, ""),
        assistant(4, "小明", "前端开发"),
        assistant(2, "测试", "前端测试"),
    ];
    let local: crate::sync::butler_order::folders::ContactFolders = serde_json::from_value(json!({
        "folders":[
            {"kind":"assistant","id":"a","name":"研发","members":["assistant:2","assistant:3","assistant:99"]},
            {"kind":"assistant","id":"b","name":"外协","members":["assistant:4"]},
            {"kind":"assistant","id":"c","name":"空组","members":[]},
            {"kind":"group","id":"d","name":"研发","members":["group:4"]},
            {"kind":"group","id":"e","name":"仅群聊","members":["group:5"]}
        ], "stars":["assistant:3","group:4"]
    })).unwrap();
    (assistants, local.assistant_folders())
}

#[test]
fn test_assistant_folder_listing_filters_before_paging_and_excludes_chats() {
    let (assistants, folders) = directory();
    let search = |args: Value| search_assistants(&args, assistants.clone(), &HashMap::new(), &folders, Some(2));
    let catalog = search(json!({"folders_only":true})).unwrap();
    assert_eq!(catalog["folders"], json!([
        {"name":"特别关心","count":1},{"name":"研发","count":2},{"name":"外协","count":1},
        {"name":"空组","count":0},{"name":"未分组","count":1}
    ]));
    let first = search(json!({"folder":" 研发 ","query":"前端","limit":1})).unwrap();
    assert_eq!(first["next_after_id"], 2);
    assert_eq!(first["assistants"][0]["is_self"], true);
    assert!(first["assistants"][0]["to"].is_null());
    let page = search(json!({"folder":"研发","query":"前端","limit":1,"after_id":2})).unwrap();
    assert!(page["next_after_id"].is_null());
    assert_eq!(page["assistants"][0]["to"], "#3");
    assert_eq!(page["assistants"][0]["starred"], true);
    assert_eq!(search(json!({"folder":"特别关心"})).unwrap()["assistants"], page["assistants"]);
    assert_eq!(search(json!({"folder":"未分组"})).unwrap()["assistants"][0]["assistant_id"], 5);
    assert_eq!(search(json!({"folder":"空组"})).unwrap()["assistants"], json!([]));
    assert_eq!(search(json!({"query":"小明"})).unwrap()["assistants"].as_array().unwrap().len(), 2);
    assert_eq!(search(json!({})).unwrap()["assistants"][0]["is_chief"], true);
    for bad in [json!("仅群聊"), json!("不存在"), json!(" "), json!(1)] {
        assert!(search(json!({"folder":bad})).is_err());
    }
}

#[test]
fn test_assistant_folder_rechecks_membership_for_explicit_recipient() {
    let (assistants, mut folders) = directory();
    let target = assistants.iter().find(|a| a.id == 3).unwrap();
    let args = json!({"folder":"研发","to":"#3"});
    check_recipient_folder(&args, &folders, target).unwrap();
    folders.membership.insert(3, "外协".into());
    assert!(check_recipient_folder(&args, &folders, target).is_err());
    check_recipient_folder(&json!({"folder":"特别关心"}), &folders, target).unwrap();
    folders.starred.clear();
    assert!(check_recipient_folder(&json!({"folder":"特别关心"}), &folders, target).is_err());
    check_recipient_folder(&json!({}), &folders, target).unwrap();
}

#[test]
#[cfg(desktop)]
fn test_assistant_folder_tools_allow_each_butler_role_to_enqueue_individual_collaboration() {
    use crate::mcp::butler_tools::is_direct_tool;
    let tools = crate::mcp::builtin_mcp::templates::get_builtin_tools_for_command("aipp:agent");
    let (assistants, folders) = directory();
    for kind in ["butler_main", "butler_contact", "butler_task", "butler_group_member"] {
        for name in ["list_assistants", "message_bot"] {
            assert!(is_direct_tool(kind, Some("aipp:agent"), name));
            assert!(!is_direct_tool("normal", Some("aipp:agent"), name));
            let tool = tools.iter().find(|tool| tool.name == name).unwrap();
            assert_eq!(tool.input_schema["properties"]["folder"]["type"], "string");
        }
        let mut db = database();
        db.execute("UPDATE conversation SET conversation_kind=?1 WHERE id=20", [kind]).unwrap();
        db.execute("INSERT INTO message(id,conversation_id,message_type,content) VALUES(500,20,'user','请研发组的小明检查前端')", []).unwrap();
        let args = json!({"folder":"研发","query":"小明"});
        let found = search_assistants(&args, assistants.clone(), &HashMap::new(), &folders, Some(2)).unwrap();
        let id = found["assistants"][0]["assistant_id"].as_i64().unwrap();
        let target = assistants.iter().find(|a| a.id == id).unwrap();
        check_recipient_folder(&args, &folders, target).unwrap();
        let conversation = db.query_row("SELECT id FROM conversation WHERE assistant_id=?1", [id], |r| r.get(0)).unwrap();
        let request = butler_peer::NewRequest {
            owner:20, target:conversation, sender:"测试", recipient:&target.name, key:"frontend",
            body:"检查前端", tool_message_id:None, limit:5, report_to_user:Some(false),
            delivery_mode:butler_peer::DeliveryMode::Queue, watch_completion:Some(true),
        };
        let sent = butler_peer::enqueue(&mut db, request).unwrap();
        assert_eq!((sent.owner, sent.target), (20, 30));
        assert_eq!(butler_peer::enqueue(&mut db, request).unwrap().id, sent.id);
    }
}
