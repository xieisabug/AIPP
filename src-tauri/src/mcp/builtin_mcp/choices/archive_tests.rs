use super::*;

#[test]
fn old_collection_recovers_only_a_matching_saved_build() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE conversation(id INTEGER PRIMARY KEY); INSERT INTO conversation VALUES(7)").unwrap();
    versions::schema(&conn).unwrap();
    let files = Project::from([("index.html".into(), "eA==".into()), ("style.css".into(), "eQ==".into())]);
    let build = Project::from([("index.html".into(), "YnVpbHQ=".into())]);
    let version = versions::NewVersion {
        conversation_id: 7, artifact_key: "site", title: "Site", language: "html", preview_type: "html",
        entry_file: "index.html", db_id: None, assistant_id: None,
    };
    versions::record_version_in(&conn, files.clone(), version, "t").unwrap();
    versions::set_build_in(&conn, 7, "site", 1, &build).unwrap();
    let mut archive: Archive = serde_json::from_value(serde_json::json!({
        "candidate": {"id":"artifact", "type":"artifact","title":"Site","artifact_key":"site","entry_file":"index.html","content":"x"},
        "files": files, "build": null
    })).unwrap();
    let source = Some(r#"{"conversation_id":7,"artifact_key":"site","version":1}"#);
    let load = |origin: &versions::ArtifactVersionRef| versions::get_version_in(
        &conn, origin.conversation_id, &origin.artifact_key, Some(origin.version), true,
    );
    assert_eq!(archive.missing_build(source, load).unwrap(), Some(build));
    assert!(archive.missing_build(None, |_| panic!("no source")).unwrap().is_none());
    archive.files.as_mut().unwrap().remove("style.css");
    assert!(archive.missing_build(source, load).unwrap().is_none());
}
#[test]
fn test_choice_archive_keeps_source_assets_and_build_after_history_is_removed() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE conversation(id INTEGER PRIMARY KEY); INSERT INTO conversation VALUES(1);").unwrap();
    super::super::schema(&conn).unwrap();
    let request = serde_json::json!({"title":"test","candidates":[{"type":"artifact","id":"x","title":"site","entry_file":"index.html","content":"<img>"}]});
    conn.execute("INSERT INTO present_choices(request_id,conversation_id,boot,expires,request) VALUES('r',1,'old',0,?1)", [request.to_string()]).unwrap();
    conn.execute("INSERT INTO choice_project VALUES('r','x',?1)", [r#"{"index.html":"PGltZz4=","img.png":"YQ=="}"#]).unwrap();
    conn.execute("INSERT INTO choice_build VALUES('r','x',?1)", [r#"{"index.html":"b2s="}"#]).unwrap();
    let marker = |cid| format!("{REFERENCE}{}", serde_json::json!({"conversationId":cid,"requestId":"r","candidateId":"x"}));
    assert!(capture_from(&conn, &marker(2)).is_err());
    let code = capture_from(&conn, &marker(1)).unwrap();
    conn.execute("DELETE FROM present_choices", []).unwrap();
    let archive = Archive::decode(&code).unwrap();
    assert_eq!(archive.candidate.content.as_deref(), Some("<img>"));
    assert_eq!(archive.files.unwrap()["img.png"], "YQ==");
    assert_eq!(archive.build.unwrap()["index.html"], "b2s=");
    assert!(!code.contains('<'));
}
