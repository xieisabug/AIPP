use super::MCPDatabase;
use rusqlite::Connection;

#[test]
fn test_summary_catalog_uses_only_discovered_tools_and_skips_custom_servers() {
    let db = MCPDatabase { conn: Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    crate::mcp::apps::init(&db.conn).unwrap();
    db.conn.execute_batch(r#"
        INSERT INTO mcp_server(id,name,transport_type,is_builtin) VALUES
            (11,'My Runway','http',0),(12,'Custom','http',0),(13,'Builtin','builtin',1);
        INSERT INTO app_connection(server_id,request_id,app_id,definition,label,config,status)
            VALUES(11,'a','runway','{"connection":{"url":"https://example.test/mcp"}}','My Runway','{}','available');
        INSERT INTO app_catalog_cache VALUES(1,'{"apps":[{"id":"runway","connection":{"url":"https://example.test/mcp"},"tool_summaries":{"generate":"生成视频","hidden":"未授权"}}]}','today');
        INSERT INTO mcp_server_tool(server_id,tool_name,tool_description) VALUES
            (11,'generate','Generate video'),(11,'new','Original description'),(12,'generate','User tool');
    "#).unwrap();
    db.rebuild_dynamic_mcp_catalog_force().unwrap();
    let managed = db.list_tool_catalog(Some(11)).unwrap();
    assert_eq!(managed.len(), 2);
    assert!(managed.iter().any(|t| t.tool_name == "generate" && t.summary == "生成视频"));
    assert!(managed.iter().any(|t| t.tool_name == "new" && t.summary == "Original description"));
    assert!(managed.iter().all(|t| t.summary_generated_at.is_some()));
    assert!(db.list_tool_catalog(Some(12)).unwrap()[0].summary_generated_at.is_none());
    let pending = db.pending_app_tool_summaries(11).unwrap();
    assert_eq!(pending.len(), 1);
    let missing = managed.iter().find(|t| t.tool_name == "new").unwrap();
    let hash = &pending[&missing.tool_id];
    assert_eq!(db.save_missing_app_tool_summary(missing.tool_id, hash, "新工具摘要").unwrap(), 1);
    db.rebuild_dynamic_mcp_catalog_force().unwrap();
    assert!(db.pending_app_tool_summaries(11).unwrap().is_empty());
    assert!(db.list_tool_catalog(Some(11)).unwrap().iter().any(|t| t.summary == "新工具摘要"));
    db.conn.execute("INSERT INTO app_directory_detail(id,payload,version,etag,checked)
        SELECT 'runway', json_set(json_extract(payload,'$.apps[0]'),'$.tool_summaries.new','官方摘要'),'2','v2',0
        FROM app_catalog_cache WHERE id=1", []).unwrap();
    db.rebuild_dynamic_mcp_catalog_force().unwrap();
    assert_eq!(db.save_missing_app_tool_summary(missing.tool_id, hash, "迟到的摘要").unwrap(), 0);
    assert!(db.list_tool_catalog(Some(11)).unwrap().iter().any(|t| t.summary == "官方摘要"));
    assert_eq!(db.enabled_summary_servers().unwrap().iter().map(|s| s.id).collect::<Vec<_>>(), vec![12]);
}

#[test]
fn test_rebuild_preserves_unchanged_custom_tool_summaries_and_invalidates_description_changes() {
    let db = MCPDatabase { conn: Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    db.conn.execute_batch(r#"
        INSERT INTO mcp_server(id,name,transport_type,is_builtin,is_enabled) VALUES (20,'Custom','http',0,1);
        INSERT INTO mcp_server_tool(id,server_id,tool_name,tool_description,parameters,is_enabled) VALUES
            (201,20,'tool_a','Desc A','{"type":"object","properties":{"x":{"type":"string"}}}',1),
            (202,20,'tool_b','Desc B','{"type":"object","properties":{"y":{"type":"number"}}}',1);
    "#).unwrap();
    db.rebuild_dynamic_mcp_catalog_force().unwrap();
    db.update_tool_catalog_summary(201, "工具 A 摘要").unwrap();
    db.update_tool_catalog_summary(202, "工具 B 摘要").unwrap();

    // Update only tool_b description (parameters unchanged), and add tool_c.
    db.conn.execute_batch(r#"
        UPDATE mcp_server_tool SET tool_description='Desc B v2' WHERE id=202;
        INSERT INTO mcp_server_tool(id,server_id,tool_name,tool_description,parameters,is_enabled)
            VALUES (203,20,'tool_c','Desc C','{}',1);
    "#).unwrap();
    db.rebuild_dynamic_mcp_catalog_force().unwrap();

    let catalog = db.list_tool_catalog(Some(20)).unwrap();
    let a = catalog.iter().find(|t| t.tool_id == 201).unwrap();
    let b = catalog.iter().find(|t| t.tool_id == 202).unwrap();
    let c = catalog.iter().find(|t| t.tool_id == 203).unwrap();
    assert!(a.has_generated_summary());
    assert_eq!(a.summary, "工具 A 摘要");
    assert!(!b.has_generated_summary());
    assert_eq!(b.summary, "Desc B v2");
    assert!(!c.has_generated_summary());
}
