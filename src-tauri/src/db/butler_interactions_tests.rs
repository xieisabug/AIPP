use super::*;

#[test]
fn native_artifact_history_restores_publications_once_in_the_owning_conversation() {
    use serde_json::json;
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE conversation(id INTEGER PRIMARY KEY);
        CREATE TABLE message(id INTEGER PRIMARY KEY,conversation_id INTEGER,message_type TEXT,metadata_json TEXT);
        INSERT INTO conversation VALUES(1),(2);").unwrap();
    let mut activities = Vec::new();
    for (i, name) in ["Run mcp_aipp_aipp_t4_call_mcp_tool", "mcp__aipp__aipp_t4_call_mcp_tool", "aipp_t4_call_mcp_tool"].iter().enumerate() {
        let card = json!({"published":true,"artifact_key":"report","version":2,"title":"周报","updated_at":format!("2026-12-04T10:01:0{i}Z")});
        let mut output = json!({"content":[{"type":"json","json":card}],"isError":false});
        if i == 2 { output = json!({"content":[{"type":"text","text":output.to_string()}]}); }
        activities.push(json!({"kind":"tool","status":"success","title":name,"output":output.to_string(),
            "input":{"tool_name":"show_artifact","server_name":"Artifact 工作区工具","parameters":{"conversation_id":7}}}));
    }
    let mut foreign = activities[0].clone();
    foreign["input"]["server_name"] = json!("external server");
    let mut failed = activities[0].clone();
    failed["status"] = json!("failed");
    activities.extend([foreign, failed]);
    conn.execute("INSERT INTO message VALUES(10,1,'response',?1)", [json!({"agent_activities":activities}).to_string()]).unwrap();
    let old = list(&conn, 1).unwrap();
    assert_eq!(old.len(), 3);
    assert!(old.iter().all(|r| r.request["conversation_id"] == 7 && r.request["version"] == 2 && r.anchor == Some(10)));
    assert!(old[0].occurred_ms < old[1].occurred_ms);
    save_event(&conn, 1, 10, "artifact", &old[0].request_id, &old[0].request.to_string()).unwrap();
    assert_eq!(list(&conn, 1).unwrap().len(), 3);
    assert!(list(&conn, 2).unwrap().is_empty());
}

#[test]
fn test_onboarding_aux_native_preview_delivery_reads_only_anchored_message_references() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE conversation(id INTEGER PRIMARY KEY);
        CREATE TABLE message(id INTEGER PRIMARY KEY, conversation_id INTEGER);
        INSERT INTO conversation VALUES(1),(2); INSERT INTO message VALUES(10,1),(11,2);").unwrap();
    save_event(&conn, 1, 10, "message_preview", "p", r#"{"message_id":7,"title":"交付"}"#).unwrap();
    save_event(&conn, 1, 10, "report", "r", "{}").unwrap();
    save_event(&conn, 2, 11, "message_preview", "other", r#"{"message_id":8}"#).unwrap();
    let previews = native_message_previews(&conn, 1, 10).unwrap();
    assert_eq!(previews, vec![serde_json::json!({"message_id":7,"title":"交付"})]);
    assert!(native_message_previews(&conn, 1, 11).unwrap().is_empty());
    assert!(save_event(&conn, 1, 11, "message_preview", "foreign", r#"{"message_id":8}"#).is_err());
}

#[test]
fn test_list_restores_group_progress_answers_and_native_code_for_the_original_conversation() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE conversation(id INTEGER PRIMARY KEY,conversation_kind TEXT);
        CREATE TABLE message(id INTEGER PRIMARY KEY,conversation_id INTEGER,metadata_json TEXT,message_type TEXT);
        INSERT INTO conversation VALUES(1,'butler_group_member'), (2,'butler_contact');
        INSERT INTO message(id,conversation_id) VALUES(10,1),(11,2);").unwrap();
    assert!(is_group_member(&conn, 1).unwrap());
    assert!(!is_group_member(&conn, 2).unwrap());
    save_event(&conn, 1, 10, "report", "p", r#"{"text":"进度"}"#).unwrap();
    save_event(&conn, 1, 10, "question", "q", r#"{"request_id":"q","questions":[]}"#).unwrap();
    save_event(&conn, 2, 11, "code", "c", r#"{"parameters":"{}"}"#).unwrap();
    finish_code(&conn, 2, "c", "submitted").unwrap();
    save_event(&conn, 1, 11, "report", "foreign", "{}").unwrap();
    super::super::butler_question_history::schema(&conn).unwrap();
    conn.execute("INSERT INTO butler_task_question_answer(task_conversation_id,question_key,record_json)
        VALUES(1,'request:q',?1)", [r#"{"answers":{"格式":"PDF"},"delivery_status":"delivered"}"#]).unwrap();
    let rows = list(&conn, 1).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].request["text"], "进度");
    assert_eq!(rows[1].answers.as_ref().unwrap()["格式"], "PDF");
    assert_eq!(list(&conn, 2).unwrap()[0].request["status"], "submitted");
}

#[test]
fn test_list_keeps_native_previews_and_legacy_answer_at_the_question_time() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE conversation(id INTEGER PRIMARY KEY);
        CREATE TABLE message(id INTEGER PRIMARY KEY,conversation_id INTEGER,metadata_json TEXT,message_type TEXT);
        INSERT INTO conversation VALUES(1),(2); INSERT INTO message(id) VALUES(3),(4);").unwrap();
    super::super::butler_goal::schema(&conn).unwrap();
    super::super::butler_question_history::schema(&conn).unwrap();
    conn.execute("INSERT INTO butler_goal_question VALUES('q',1,0,86500,?1,'answered')",
        [r#"{"request_id":"q","questions":[]}"#]).unwrap();
    conn.execute("INSERT INTO butler_task_question_answer(task_conversation_id,question_key,record_json)
        VALUES(1,'request:q',?1)", [r#"{"answers":{"format":"PDF"},"delivery_status":"delivered"}"#]).unwrap();
    save_preview(&conn,1,3,"p2",110_000.5,r#"{"files":[2]}"#).unwrap();
    save_preview(&conn,1,3,"p1",110_000.1,r#"{"files":[{"title":"初稿","content":"正文"}]}"#).unwrap();
    save_preview(&conn,2,4,"foreign",120_000.0,"{}").unwrap();
    let rows = list(&conn,1).unwrap();
    assert_eq!(rows.iter().map(|row| row.request_id.as_str()).collect::<Vec<_>>(), ["q","p1","p2"]);
    assert_eq!(rows[0].occurred_ms,100_000.0);
    assert_eq!(rows[0].answers.as_ref().unwrap()["format"],"PDF");
    assert_eq!(rows[1].anchor,Some(3));
    assert_eq!(rows[1].request, serde_json::json!({"title":"初稿","count":1}));
    assert_eq!(preview_parameters(&conn,1,"p1").unwrap(),r#"{"files":[{"title":"初稿","content":"正文"}]}"#);
    assert!(preview_parameters(&conn,2,"p1").is_err());
}
