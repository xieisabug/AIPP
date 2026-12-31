use super::*;

fn conn() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE assistant(id INTEGER PRIMARY KEY, name TEXT NOT NULL);
        CREATE TABLE assistant_skill_config(id INTEGER PRIMARY KEY AUTOINCREMENT, assistant_id INTEGER NOT NULL,
            skill_identifier TEXT NOT NULL, is_enabled BOOLEAN NOT NULL DEFAULT 1, priority INTEGER NOT NULL DEFAULT 0,
            created_time DATETIME DEFAULT CURRENT_TIMESTAMP, UNIQUE(assistant_id, skill_identifier));
        CREATE TABLE assistant_mcp_config(id INTEGER PRIMARY KEY AUTOINCREMENT, assistant_id INTEGER NOT NULL,
            mcp_server_id INTEGER NOT NULL, is_enabled BOOLEAN NOT NULL DEFAULT 1, UNIQUE(assistant_id, mcp_server_id));
        INSERT INTO assistant(id,name) VALUES(1,'a-写作'),(2,'b-编程'),(3,'c-调研');").unwrap();
    conn
}

fn ids(list: &[&str]) -> Vec<String> { list.iter().map(|s| s.to_string()).collect() }

fn enabled(conn: &Connection, skills: &[String]) -> Vec<i64> {
    read_skill_bindings(conn, skills).unwrap().into_iter().filter(|a| a.enabled).map(|a| a.id).collect()
}

fn rows_of(conn: &Connection, assistant: i64) -> i64 {
    conn.query_row("SELECT COUNT(*) FROM assistant_skill_config WHERE assistant_id=?1", [assistant], |r| r.get(0)).unwrap()
}

#[test]
fn adding_skills_only_changes_target_and_preserves_priorities() {
    let conn = conn();
    conn.execute_batch("INSERT INTO assistant_skill_config(assistant_id,skill_identifier,is_enabled,priority)
        VALUES(1,'agents:pdf',1,4),(2,'agents:pdf',0,9),(2,'agents:notes',1,3);").unwrap();
    let skills = ids(&["agents:pdf", "agents:docx"]);
    add_assistant_skills(&conn, 2, &skills).unwrap();
    add_assistant_skills(&conn, 2, &skills).unwrap();
    assert_eq!(enabled(&conn, &ids(&["agents:pdf"])), vec![1, 2]);
    assert_eq!(enabled(&conn, &skills), vec![2]);
    assert_eq!(enabled(&conn, &ids(&["agents:notes"])), vec![2]);
    let priority: i64 = conn.query_row("SELECT priority FROM assistant_skill_config
        WHERE assistant_id=2 AND skill_identifier='agents:pdf'", [], |row| row.get(0)).unwrap();
    assert_eq!(priority, 9);
    assert!(add_assistant_skills(&conn, 9, &skills).is_err());
    assert!(add_assistant_skills(&conn, 3, &ids(&["agents:pdf", "bad"])).is_err());
    assert_eq!(rows_of(&conn, 3), 0);
}

#[test]
fn binding_replaces_selection_without_adding_rows_for_others() {
    let conn = conn();
    let skills = ids(&["aipp:pdf", "aipp:docx"]);
    write_skill_bindings(&conn, &skills, &[1, 2]).unwrap();
    assert_eq!(enabled(&conn, &skills), vec![1, 2]);
    assert_eq!(rows_of(&conn, 3), 0);

    write_skill_bindings(&conn, &skills, &[2]).unwrap();
    assert_eq!(enabled(&conn, &skills), vec![2]);
    assert_eq!(rows_of(&conn, 1), 2, "unselected assistants keep their rows, switched off");
    assert_eq!(rows_of(&conn, 3), 0);
}

#[test]
fn partially_enabled_set_is_not_bound() {
    let conn = conn();
    conn.execute("INSERT INTO assistant_skill_config(assistant_id,skill_identifier) VALUES(3,'aipp:pdf')", []).unwrap();
    assert!(enabled(&conn, &ids(&["aipp:pdf", "aipp:docx"])).is_empty());
    assert_eq!(enabled(&conn, &ids(&["aipp:pdf"])), vec![3]);
}

#[test]
fn unknown_assistant_or_identifier_writes_nothing() {
    let conn = conn();
    let err = write_skill_bindings(&conn, &ids(&["aipp:pdf"]), &[1, 9]).unwrap_err();
    assert!(err.contains('9'));
    assert!(write_skill_bindings(&conn, &[], &[1]).is_err());
    assert!(write_skill_bindings(&conn, &ids(&["no-colon"]), &[1]).is_err());
    assert!(write_skill_bindings(&conn, &ids(&["aipp:"]), &[1]).is_err());
    assert_eq!(rows_of(&conn, 1), 0);
}

#[test]
fn usage_counts_explicit_enabled_rows_of_existing_assistants() {
    let conn = conn();
    conn.execute_batch("INSERT INTO assistant_skill_config(assistant_id,skill_identifier,is_enabled) VALUES
            (2,'aipp:pdf',1),(1,'aipp:pdf',1),(3,'aipp:pdf',0),(9,'aipp:pdf',1),(3,'user:notes',1);
        INSERT INTO assistant_mcp_config(assistant_id,mcp_server_id,is_enabled) VALUES(1,7,1),(2,7,0),(9,7,1),(3,8,1);").unwrap();
    let usage = read_usage(&conn).unwrap();
    assert_eq!(usage.skills.get("aipp:pdf"), Some(&vec![1, 2]));
    assert_eq!(usage.skills.get("user:notes"), Some(&vec![3]));
    assert_eq!(usage.servers.get(&7), Some(&vec![1]));
    assert_eq!(usage.servers.get(&8), Some(&vec![3]));
    assert_eq!(serde_json::to_value(&usage).unwrap()["servers"]["7"], serde_json::json!([1]));
}

#[test]
fn store_urls_validate_tab_and_sort() {
    let base_query = if cfg!(desktop) { "lang=zh-CN&local_mcp=1&mcp_query=1&mcp_instance=1&mcp_oauth_ext=1&mcp_ragflow=1&mcp_form=2" } else { "lang=zh-CN" };
    let home = home_url().unwrap();
    assert_eq!(home.as_str(), format!("{STORE_URL}/home?{base_query}"));
    let url = page_url("skills", Some("creative"), Some("newest"), Some("  视频 剪辑 "), Some(24), Some("v9")).unwrap();
    assert_eq!(url.path(), "/api/v2/skills");
    let mut expected = home.query_pairs().collect::<Vec<_>>();
    expected.extend([("category", "creative"), ("sort", "newest"), ("q", "视频 剪辑"), ("cursor", "24"), ("version", "v9")]
        .map(|(k, v)| (k.into(), v.into())));
    assert_eq!(url.query_pairs().collect::<Vec<_>>(), expected);
    let bare = page_url("apps", Some(""), None, Some("  "), None, None).unwrap();
    assert_eq!(bare.query(), Some(base_query));
    assert!(page_url("assistants", None, None, None, None, None).is_err());
    assert!(page_url("apps", None, Some("hot"), None, None, None).is_err());
}
