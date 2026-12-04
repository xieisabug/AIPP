use super::*;

#[test]
fn group_apps_vote_and_relay_are_manifest_defined_and_member_scoped() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE butler_chat_group(id INTEGER PRIMARY KEY); INSERT INTO butler_chat_group VALUES(1),(2);
        CREATE TABLE butler_chat_group_turn(id INTEGER PRIMARY KEY);
        CREATE TABLE butler_chat_group_message(id INTEGER PRIMARY KEY); INSERT INTO butler_chat_group_message VALUES(5);").unwrap();
    conn.execute_batch(include_str!("../../db/group_apps.sql")).unwrap();
    let manifest: Value =
        serde_json::from_str(include_str!("../../../../plugin/group-relay/plugin.json")).unwrap();
    let relay_card: Card =
        serde_json::from_value(manifest["contributions"]["groupApp"]["card"].clone()).unwrap();
    assert!(relay_card.card_only);
    let relay = manifest["contributions"]["agentTools"][0].clone();
    assert!(relay["description"].as_str().unwrap().contains("[[NO_REPLY]]"));
    let vote = json!({"name":"group_vote_cast","scope":"group-member","description":"投票",
        "inputSchema":{"type":"object","properties":{"poll":{"type":"string"},"option":{"type":"string"}},"required":["poll","option"]},
        "handler":{"kind":"cardResponse","cardParameter":"poll","valueParameter":"option"}});
    for (tool, code, field, answer) in
        [(relay, "relay", "relay", "answer"), (vote, "poll", "poll", "option")]
    {
        let t: MemberTool = serde_json::from_value(tool).unwrap();
        t.validate().unwrap();
        let tx = conn.transaction().unwrap();
        let mut card = json!({"topic":"问题","status":"open","options":if code=="poll"{vec!["A","B"]}else{vec![]},
            "participants":[{"uid":"one"},{"uid":"two"}]});
        records::put(&tx, 1, code, "@cards", "key", Some(5), Some(&card)).unwrap();
        let args = json!({(field):"key",(answer):"A"});
        t.apply(&tx, 1, code, "one", &args).unwrap();
        t.apply(&tx, 1, code, "two", &args).unwrap();
        t.apply(&tx, 1, code, "one", &json!({(field):"key",(answer):"B"})).unwrap();
        assert!(t.apply(&tx, 2, code, "one", &args).is_err());
        assert!(t.apply(&tx, 1, code, "stranger", &args).is_err());
        if code == "poll" {
            assert!(t.apply(&tx, 1, code, "one", &json!({(field):"key",(answer):"C"})).is_err());
        }
        assert_eq!(tx.query_row("SELECT count(*) FROM group_app_current WHERE plugin=?1 AND collection='@answers/key'",[code],|r|r.get::<_,i64>(0)).unwrap(),2);
        if code == "relay" {
            // The fixture has no group timeline columns. Posting an end notice here would fail.
            close_card(&tx, 1, code, "key", true).unwrap();
            close_card(&tx, 1, code, "key", true).unwrap();
            let (_, frozen) = read_card(&tx, 1, code, "key").unwrap();
            assert_eq!(frozen["status"], "closed");
            assert_eq!(frozen["answered"], json!({"one":true,"two":true}));
        } else {
            card["status"] = json!("closed");
            records::put(&tx, 1, code, "@cards", "key", Some(5), Some(&card)).unwrap();
        }
        assert!(t.apply(&tx, 1, code, "two", &args).is_err());
        tx.commit().unwrap();
    }
}

#[test]
fn group_apps_record_tool_guards_membership_phase_and_owned_key() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE butler_chat_group(id INTEGER PRIMARY KEY); INSERT INTO butler_chat_group VALUES(1);
        CREATE TABLE butler_chat_group_message(id INTEGER PRIMARY KEY); CREATE TABLE butler_chat_group_turn(id INTEGER PRIMARY KEY);").unwrap();
    db.execute_batch(include_str!("../../db/group_apps.sql")).unwrap();
    let mut tool:MemberTool=serde_json::from_value(json!({"name":"group_event_rsvp","scope":"group-member","description":"确认是否参加",
        "inputSchema":{"type":"object","properties":{"event":{"type":"string"},"attend":{"type":"boolean"}},"required":["event","attend"]},
        "handler":{"kind":"recordPut","collection":"rsvp:{event}","key":"{caller.assistantUid}","data":{"attend":"{attend}"},
            "guard":{"collection":"events","key":"{event}","field":"phase","equals":"open","callerIn":"members"}}})).unwrap();
    tool.validate().unwrap();
    records::put(
        &db,
        1,
        "events",
        "events",
        "launch",
        None,
        Some(&json!({"phase":"open","members":["one"]})),
    )
    .unwrap();
    let args = json!({"event":"launch","attend":true});
    tool.apply(&db, 1, "events", "one", &args).unwrap();
    let data:String=db.query_row("SELECT data FROM group_app_current WHERE collection='rsvp:launch' AND record_key='one'",[],|r|r.get(0)).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&data).unwrap(), json!({"attend":true}));
    assert!(tool.apply(&db, 1, "events", "two", &args).is_err());
    assert!(tool.apply(&db, 1, "other", "one", &args).is_err());
    assert!(tool
        .apply(&db, 1, "events", "one", &json!({"event":"launch","attend":"yes"}))
        .is_err());
    records::put(
        &db,
        1,
        "events",
        "events",
        "launch",
        None,
        Some(&json!({"phase":"closed","members":["one"]})),
    )
    .unwrap();
    assert!(tool.apply(&db, 1, "events", "one", &args).is_err());
    if let Handler::RecordPut { key, .. } = &mut tool.handler {
        *key = "{other}".into();
    }
    assert!(tool.validate().is_err());
}
