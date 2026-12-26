use super::execute_dynamic_mcp_tool_with_db;
use crate::db::mcp_db::MCPDatabase;
use crate::mcp::assistant_access::Restrictions;
use serde_json::{json, Value};

fn fixture() -> MCPDatabase {
    let db = MCPDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    db.conn.execute_batch(
        "INSERT INTO mcp_server(id, name, command, transport_type, is_enabled, is_builtin)
         VALUES (1, 'Super Admin 管理工具', 'aipp:superadmin', 'stdio', 1, 1),
                (2, 'Ops', NULL, 'http', 1, 0);
         INSERT INTO mcp_server_tool(id, server_id, tool_name, tool_description, is_enabled, parameters)
         VALUES (10, 1, 'superadmin_catalog', '管理目录', 1, '{}'),
                (20, 2, 'list_catalog', 'SuperAdmin catalog example', 1, '{}'),
                (21, 2, 'fetch', 'Fetch', 1, '{}');",
    ).unwrap();
    db.rebuild_dynamic_mcp_catalog_force().unwrap();
    db
}

fn load(db: &MCPDatabase, access: &Restrictions, loader: &str, args: Value) -> Value {
    execute_dynamic_mcp_tool_with_db(
        db, access, &Default::default(), &Default::default(), loader, &args, Some(7),
    ).unwrap()
}

#[test]
fn test_superadmin_loading_in_normal_chat_explains_mode_before_fuzzy_search() {
    let db = fixture();
    for (loader, args) in [
        ("load_mcp_server", json!({"name":"SuperAdmin"})),
        ("load_mcp_server", json!({"name":"Super Admin 管理工具"})),
        ("load_mcp_server", json!({"name":"aipp:superadmin"})),
        ("load_mcp_tool", json!({"names":["superadmin_catalog"]})),
        ("load_mcp_tool", json!({"name":"SuperAdmin::superadmin_execute"})),
        ("load_mcp_tool", json!({"server_name":"Super Admin","names":["catalog"]})),
    ] {
        let result = load(&db, &Restrictions::default(), loader, args);
        assert_eq!(result["isError"], true);
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("只有管家模式才能使用 SuperAdmin"));
        assert!(!text.contains("关键词"));
    }
    assert!(!db.is_tool_loaded_for_conversation(7, 2, "list_catalog").unwrap());
}

#[test]
fn test_superadmin_loading_in_butler_suggests_direct_call() {
    let db = fixture();
    for kind in ["butler_main", "butler_contact", "butler_group_member", "butler_task", "scheduled_run"] {
        let access = Restrictions::for_butler_access(kind);
        let result = load(&db, &access, "load_mcp_server", json!({"name":"SuperAdmin"}));
        assert_eq!(result["isError"], true);
        assert!(result["content"][0]["text"].as_str().unwrap().contains("直接调用 superadmin_catalog"));
    }
}

#[test]
fn test_superadmin_loading_preserves_other_selectors_and_external_tools() {
    let db = fixture();
    let access = Restrictions::default();
    let result = load(&db, &access, "load_mcp_tool", json!({"names":["superadmin_catalog","Ops::fetch"]}));
    assert_eq!(result["isError"], false);
    assert_eq!(result["content"][0]["json"]["tools"].as_array().unwrap().len(), 1);
    assert!(result["content"][0]["json"]["superadmin_hint"].as_str().unwrap().contains("管家模式"));
    assert!(db.is_tool_loaded_for_conversation(7, 2, "fetch").unwrap());
    assert!(!db.is_tool_loaded_for_conversation(7, 2, "list_catalog").unwrap());

    db.upsert_mcp_server_tool(2, "superadmin_catalog", None, Some("{}")).unwrap();
    let result = load(&db, &access, "load_mcp_tool", json!({"names":["Ops::superadmin_catalog"]}));
    assert_eq!(result["isError"], false);
    assert!(db.is_tool_loaded_for_conversation(7, 2, "superadmin_catalog").unwrap());
}
