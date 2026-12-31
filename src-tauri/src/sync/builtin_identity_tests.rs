use super::*;

const ADMIN: &str = "official:mcp.server:6";
const CLASH: &str = "official:mcp.server:17";
const VAULT: &str = "official:mcp.server:20";
const TOOL: &str = "mcp.server_tool";
const SERVER: &str = "mcp.server";

fn data_db() -> Connection {
    let data = Connection::open_in_memory().unwrap();
    data.execute_batch("CREATE TABLE mcp_server(id INTEGER PRIMARY KEY, name TEXT UNIQUE, command TEXT,
        transport_type TEXT, is_builtin INTEGER, is_deletable INTEGER, is_enabled INTEGER);
        INSERT INTO mcp_server VALUES (17,'Super Admin 管理工具','aipp:superadmin','stdio',1,0,1),
            (20,'凭据保险箱','aipp:vault','stdio',1,0,0);
        CREATE TABLE mcp_server_tool(id INTEGER PRIMARY KEY, server_id INTEGER, tool_name TEXT,
            is_enabled INTEGER, is_auto_run INTEGER, UNIQUE(server_id,tool_name));
        INSERT INTO mcp_server_tool VALUES(75,17,'superadmin_inspect',1,0),(89,20,'vault_list',1,0);
        CREATE TABLE assistant_mcp_config(id INTEGER PRIMARY KEY, assistant_id INTEGER,mcp_server_id INTEGER,is_enabled INTEGER,UNIQUE(assistant_id,mcp_server_id));
        CREATE TABLE assistant_mcp_tool_config(id INTEGER PRIMARY KEY,assistant_id INTEGER,mcp_tool_id INTEGER,is_enabled INTEGER,is_auto_run INTEGER,UNIQUE(assistant_id,mcp_tool_id));
        INSERT INTO assistant_mcp_config VALUES(7,5,17,0);
        INSERT INTO assistant_mcp_tool_config VALUES(9,5,75,0,0);").unwrap();
    data
}

fn server(id: &str, name: &str, seq: i64) -> PullChange {
    let mut incoming = change(
        SERVER,
        id,
        1,
        json!({"fields":{"name":name,"transport_type":"stdio",
        "is_builtin":1,"is_deletable":0,"is_enabled":1},"refs":{}}),
    );
    incoming.seq = seq;
    incoming
}

fn apply(sync: &Connection, data: &Connection, incoming: &PullChange) -> Result<(), String> {
    apply_change_to_db(sync, data, &spec(&incoming.object_type), incoming, "local", |_| Ok(()))
}

fn scan(sync: &Connection, data: &Connection) {
    for kind in [SERVER, TOOL, "assistant.mcp_config", "assistant.mcp_tool_config"] {
        let table = spec(kind);
        incremental::scan(
            data,
            sync,
            &table,
            "local",
            None,
            &mut Default::default(),
            |_, _| Ok(true),
            |object| local_row_exists_in_db(sync, data, &table, object),
        )
        .unwrap();
    }
}

fn legacy_pair() -> (Connection, Connection) {
    let sync = sync_db();
    let data = data_db();
    save_object_map(&sync, "assistant", "assistant", 5, "helper").unwrap();
    save_object_map(&sync, SERVER, "mcp_server", 17, CLASH).unwrap();
    save_object_map(&sync, SERVER, "mcp_server", 20, VAULT).unwrap();
    sync.execute("INSERT INTO sync_object_alias VALUES('mcp.server',?1,17)", [ADMIN]).unwrap();
    upsert_shadow_from_remote(&sync, &server(ADMIN, "Super Admin 管理工具", 744)).unwrap();
    upsert_shadow_from_remote(&sync, &server(VAULT, "凭据保险箱", 46639)).unwrap();
    let confirmed = format!("official:{TOOL}:{ADMIN}:superadmin_inspect");
    sync.execute("INSERT INTO sync_object_alias VALUES('mcp.server_tool',?1,75)", [&confirmed])
        .unwrap();
    upsert_shadow_from_remote(
        &sync,
        &change(
            TOOL,
            &confirmed,
            796,
            json!({"fields":{"tool_name":"superadmin_inspect"},"refs":{"server_id":ADMIN}}),
        ),
    )
    .unwrap();
    save_object_map(
        &sync,
        TOOL,
        "mcp_server_tool",
        75,
        &format!("official:{TOOL}:{CLASH}:superadmin_inspect"),
    )
    .unwrap();
    sync.execute("INSERT INTO sync_outbox(event_id,object_type,object_id,operation,payload_json,local_version,device_id,created_at,sent_once)
        VALUES ('attempt','mcp.server',?1,'upsert',?2,1,'local','now',1)",params![CLASH,server(CLASH,"Super Admin 管理工具",1).payload.unwrap().to_string()]).unwrap();
    scan(&sync, &data);
    (sync, data)
}

#[test]
fn test_builtin_mcp_new_ids_do_not_depend_on_install_order() {
    let mut identities = Vec::new();
    for id in [17, 31] {
        let sync = sync_db();
        let data = data_db();
        data.execute("UPDATE mcp_server SET id=?1 WHERE id=17", [id]).unwrap();
        let rows = read_local_snapshots_from_db(
            &data,
            &spec(SERVER),
            &sync,
            &mut Default::default(),
            |_, _| Ok(true),
        )
        .unwrap()
        .0;
        assert!(!rows.iter().any(|row| row.payload_json.contains("aipp:superadmin")));
        identities.push(find_object_id(&sync, SERVER, id).unwrap().unwrap());
    }
    assert_eq!(identities[0], identities[1]);
    assert_eq!(identities[0], "official:mcp.server:aipp:superadmin");
}

#[test]
fn test_builtin_mcp_old_device_refs_after_new_target_scan() {
    let sync = sync_db();
    let data = data_db();
    save_object_map(&sync, "assistant", "assistant", 5, "helper").unwrap();
    save_object_map(&sync, SERVER, "mcp_server", 17, CLASH).unwrap();
    scan(&sync, &data);
    let stable = find_object_id(&sync, SERVER, 17).unwrap().unwrap();
    assert_eq!(stable, "official:mcp.server:aipp:superadmin");
    let before = load_pending_outbox_from_db(&sync, 20).unwrap();
    apply(&sync, &data, &server(CLASH, "凭据保险箱", 749)).unwrap();
    apply(&sync, &data, &server(ADMIN, "Super Admin 管理工具", 744)).unwrap();
    assert!(prepare_existing_events(&sync, &before).unwrap().is_empty());
    scan(&sync, &data);
    assert_eq!(find_object_id(&sync, SERVER, 17).unwrap().as_deref(), Some(ADMIN));
    assert_eq!(find_object_id(&sync, SERVER, 20).unwrap().as_deref(), Some(CLASH));
    let tool = format!("official:{TOOL}:{ADMIN}:superadmin_inspect");
    assert_eq!(find_object_id(&sync, TOOL, 75).unwrap().unwrap(), tool);
    let binding = find_object_id(&sync, "assistant.mcp_tool_config", 9).unwrap().unwrap();
    let parent:String=sync.query_row("SELECT json_extract(payload_json,'$.refs.mcp_tool_id') FROM sync_outbox WHERE object_id=?1",[binding],|row|row.get(0)).unwrap();
    assert_eq!(parent, tool);
    let mut duplicate = server(&stable, "Super Admin 管理工具", 700);
    duplicate.payload.as_mut().unwrap()["fields"]["is_enabled"] = json!(0);
    apply(&sync, &data, &duplicate).unwrap();
    assert_eq!(find_local_id_by_object_id(&sync, SERVER, &stable).unwrap(), Some(17));
    let mut deletion = duplicate;
    deletion.seq = 800;
    deletion.version = 2;
    deletion.operation = "delete".into();
    deletion.payload = None;
    deletion.deleted_at = Some("then".into());
    apply(&sync, &data, &deletion).unwrap();
    scan(&sync, &data);
    assert_eq!(
        data.query_row("SELECT is_enabled FROM mcp_server WHERE id=17", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        sync.query_row("SELECT COUNT(*) FROM sync_outbox WHERE object_id=?1", [stable], |row| row
            .get::<_, i64>(
            0
        ))
        .unwrap(),
        0
    );
}

#[test]
fn test_builtin_mcp_unverified_owner_and_duplicate_instances_stay_separate() {
    let sync = sync_db();
    let data = data_db();
    data.execute_batch(
        "INSERT INTO mcp_server VALUES(21,'我的保险箱','aipp:vault','stdio',1,1,1);",
    )
    .unwrap();
    scan(&sync, &data);
    assert!(!find_object_id(&sync, SERVER, 21).unwrap().unwrap().starts_with("official:"));
    let stable = find_object_id(&sync, SERVER, 17).unwrap().unwrap();
    assert!(apply(&sync, &data, &server(&stable, "凭据保险箱", 10)).is_err());
    assert!(apply(&sync, &data, &server(&stable, "我的保险箱", 11)).is_err());
    data.execute("UPDATE mcp_server SET command='aipp:vault' WHERE id=17", []).unwrap();
    assert!(apply(&sync, &data, &server(&stable, "Super Admin 管理工具", 12)).is_err());
    assert!(apply(&sync, &data, &server(ADMIN, "Super Admin 管理工具", 12)).is_err());
    assert_eq!(find_local_id_by_object_id(&sync, SERVER, &stable).unwrap(), Some(17));
}

#[test]
fn test_builtin_mcp_uncertain_child_or_tombstone_rolls_back_repair() {
    for attempted in [true, false] {
        let (sync, data) = legacy_pair();
        let mut conflict = server(CLASH, "凭据保险箱", 0);
        conflict.event_id = "attempt".into();
        builtin_identity::mark_conflict(&sync, &conflict).unwrap();
        let old_tool = find_object_id(&sync, TOOL, 75).unwrap().unwrap();
        let target = format!("official:{TOOL}:{ADMIN}:superadmin_inspect");
        if attempted {
            assert_eq!(
                sync.execute("UPDATE sync_outbox SET sent_once=1 WHERE object_id=?1", [&old_tool])
                    .unwrap(),
                1
            );
        } else {
            assert_eq!(
                sync.execute(
                    "UPDATE sync_shadow SET deleted_at='then' WHERE object_id=?1",
                    [&target]
                )
                .unwrap(),
                1
            );
        }
        let queue = || {
            sync.query_row("SELECT json_group_array(json_array(event_id,payload_json,sent_once,base_version)) FROM (SELECT * FROM sync_outbox ORDER BY id)",[],|row|row.get::<_,String>(0)).unwrap()
        };
        let before = queue();
        assert!(apply(&sync, &data, &conflict).is_err());
        assert_eq!(before, queue());
        assert_eq!(find_object_id(&sync, SERVER, 17).unwrap().as_deref(), Some(CLASH));
        assert_eq!(find_object_id(&sync, TOOL, 75).unwrap().unwrap(), old_tool);
        assert_eq!(
            sync.query_row("SELECT COUNT(*) FROM sync_shadow WHERE object_id=?1", [CLASH], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap(),
            0
        );
    }
}

#[test]
fn test_builtin_mcp_unresolved_parent_blocks_binding_not_unrelated_sync() {
    let (sync, data) = legacy_pair();
    let binding_id = find_object_id(&sync, "assistant.mcp_config", 7).unwrap().unwrap();
    let binding = change(
        "assistant.mcp_config",
        &binding_id,
        2,
        json!({"fields":{"is_enabled":1},"refs":{"assistant_id":"helper","mcp_server_id":CLASH}}),
    );
    let incoming = server(CLASH, "凭据保险箱", 749);
    apply_pull_page(&sync, &[binding.clone(), incoming], |event| apply(&sync, &data, event))
        .unwrap();
    assert_eq!(
        sync.query_row("SELECT count(*) FROM sync_dead_letter", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        2
    );
    let pending = load_pending_outbox_from_db(&sync, 40).unwrap();
    assert!(pending.iter().any(|(_, event)| event.event_id == "attempt"));
    assert!(pending.iter().any(|(_, event)| event.object_id == VAULT));
    assert!(!pending.iter().any(|(_, event)| event.object_id == binding_id));
    let mut retarget = binding;
    retarget.payload.as_mut().unwrap()["refs"]["mcp_server_id"] = json!(VAULT);
    assert!(apply(&sync, &data, &retarget).is_err());
    assert_eq!(data.query_row("SELECT count(*) FROM assistant_mcp_config WHERE id=7 AND mcp_server_id=17 AND is_enabled=0",[],|row|row.get::<_,i64>(0)).unwrap(),1);
}

#[test]
fn test_builtin_mcp_confirmed_identity_collision_is_parked_without_reassignment() {
    let (sync, data) = legacy_pair();
    upsert_shadow_from_remote(&sync, &server(CLASH, "Super Admin 管理工具", 750)).unwrap();
    let mut conflict = server(CLASH, "凭据保险箱", 0);
    conflict.version = 2;
    conflict.event_id = "attempt".into();
    builtin_identity::mark_conflict(&sync, &conflict).unwrap();
    let reason = apply(&sync, &data, &conflict).unwrap_err();
    assert!(builtin_identity::park_conflict(&sync, &conflict, &reason).unwrap());
    assert_eq!(find_object_id(&sync, SERVER, 17).unwrap().as_deref(), Some(CLASH));
    assert_eq!(sync.query_row("SELECT COUNT(*) FROM sync_outbox WHERE event_id='attempt' AND status='failed' AND outcome_known=1 AND sent_once=1",[],|row|row.get::<_,i64>(0)).unwrap(),1);
    let pending = load_pending_outbox_from_db(&sync, 40).unwrap();
    assert!(pending.iter().any(|(_, event)| event.object_id == VAULT));
    assert!(!pending.iter().any(|(_, event)| event.object_id.contains(CLASH)));
}

#[test]
fn test_builtin_mcp_unconfirmed_numeric_delete_does_not_cascade() {
    let (sync, data) = legacy_pair();
    let mut deletion = server(CLASH, "凭据保险箱", 900);
    deletion.operation = "delete".into();
    deletion.payload = None;
    deletion.deleted_at = Some("then".into());
    assert!(apply(&sync, &data, &deletion).is_err());
    deletion.object_type = TOOL.into();
    deletion.object_id = find_object_id(&sync, TOOL, 75).unwrap().unwrap();
    assert!(apply(&sync, &data, &deletion).is_err());
    assert_eq!(
        data.query_row(
            "SELECT COUNT(*) FROM mcp_server_tool WHERE id=75 AND server_id=17",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[test]
fn test_builtin_mcp_crossed_legacy_ids_require_definitive_conflict() {
    let (sync, data) = legacy_pair();
    let incoming = server(CLASH, "凭据保险箱", 749);
    record_dead_letter(&sync, &incoming, "old collision").unwrap();
    assert!(apply(&sync, &data, &incoming).is_err());
    assert_eq!(find_object_id(&sync, SERVER, 17).unwrap().as_deref(), Some(CLASH));
    let mut conflict = incoming.clone();
    conflict.seq = 0;
    conflict.device_id = "server-conflict".into();
    conflict.event_id = "attempt".into();
    assert!(apply(&sync, &data, &conflict).is_err());
    builtin_identity::mark_conflict(&sync, &conflict).unwrap();
    apply(&sync, &data, &conflict).unwrap();
    assert_eq!(replay_dead_letter_rows(&sync, |row| apply(&sync, &data, row)).unwrap(), (1, 0));
    for _ in 0..2 {
        scan(&sync, &data);
        apply(&sync, &data, &incoming).unwrap();
        assert_eq!(find_object_id(&sync, SERVER, 17).unwrap().as_deref(), Some(ADMIN));
        assert_eq!(find_object_id(&sync, SERVER, 20).unwrap().as_deref(), Some(VAULT));
        assert_eq!(find_local_id_by_object_id(&sync, SERVER, CLASH).unwrap(), Some(20));
        assert_eq!(
            find_object_id(&sync, TOOL, 75).unwrap().unwrap(),
            format!("official:{TOOL}:{ADMIN}:superadmin_inspect")
        );
        assert_eq!(sync.query_row("SELECT count(*) FROM sync_outbox WHERE object_id LIKE '%official:mcp.server:17%' OR payload_json LIKE '%official:mcp.server:17%'",[],|row|row.get::<_,i64>(0)).unwrap(),0);
        assert_eq!(data.query_row("SELECT count(*) FROM mcp_server WHERE id=20 AND is_enabled=0 AND command='aipp:vault'",[],|row|row.get::<_,i64>(0)).unwrap(),1);
        assert_eq!(data.query_row("SELECT count(*) FROM assistant_mcp_tool_config a JOIN mcp_server_tool t ON t.id=a.mcp_tool_id WHERE t.id=75 AND t.server_id=17 AND a.is_enabled=0 AND a.is_auto_run=0",[],|row|row.get::<_,i64>(0)).unwrap(),1);
    }
}
