use super::*;
use crate::db::conversation_identity;

fn databases() -> (Connection, Connection) {
    let data = Connection::open_in_memory().unwrap();
    data.execute_batch("CREATE TABLE conversation(id INTEGER PRIMARY KEY, name TEXT);").unwrap();
    let sync = Connection::open_in_memory().unwrap();
    sync.execute_batch(SYNC_SCHEMA_SQL).unwrap();
    (data,sync)
}

#[test]
fn app_connection_confirmation_with_incremental_sync() {
    let (data, sync) = databases();
    data.execute_batch("CREATE TABLE mcp_server(id INTEGER PRIMARY KEY);
        INSERT INTO mcp_server VALUES(7),(8);
        CREATE TABLE app_connection(
            server_id INTEGER PRIMARY KEY REFERENCES mcp_server(id) ON DELETE CASCADE,
            request_id TEXT NOT NULL UNIQUE, app_id TEXT NOT NULL, definition TEXT NOT NULL,
            label TEXT NOT NULL, config TEXT NOT NULL, credential_ref TEXT,
            status TEXT NOT NULL, error TEXT, verified_session TEXT, id INTEGER);
        CREATE TRIGGER app_connection_sync_id AFTER INSERT ON app_connection BEGIN
            UPDATE app_connection SET id=NEW.server_id WHERE server_id=NEW.server_id;
        END;").unwrap();
    let spec = specs().into_iter().find(|s| s.object_type == "mcp.app_connection").unwrap();
    incremental::scan(&data, &sync, &spec, "device", None, &mut Default::default(),
        |_, _| Ok(true), |_| Ok(true)).unwrap();
    data.execute_batch("INSERT INTO app_connection(server_id,id,request_id,app_id,definition,label,config,status)
        VALUES(7,7,'previous','feishu','{}','Existing','{}','available')").unwrap();
    let pending = || data.query_row("SELECT epoch,rev FROM aipp_scan_epoch JOIN aipp_scan_dirty USING(kind)
        WHERE kind='mcp.app_connection' AND id=7", [], |row| Ok((row.get::<_,String>(0)?, row.get::<_,i64>(1)?))).unwrap();
    let before = pending();
    let confirm = || data.execute("INSERT INTO app_connection(server_id,request_id,app_id,definition,label,config,status)
        VALUES(8,'request','douyin','{}','Douyin','{}','connecting')
        ON CONFLICT(server_id) DO UPDATE SET status=excluded.status", []);
    assert!(confirm().unwrap_err().to_string().contains("aipp_scan_dirty.id"));

    crate::mcp::apps::init(&data).unwrap();
    crate::mcp::apps::init(&data).unwrap();
    assert_eq!(pending(), before);
    assert_eq!(data.query_row("SELECT label FROM app_connection WHERE id=7", [], |r| r.get::<_,String>(0)).unwrap(), "Existing");
    confirm().unwrap();
    let dirty = || data.query_row("SELECT membership FROM aipp_scan_dirty WHERE kind='mcp.app_connection' AND id=8",
        [], |row| row.get::<_,i64>(0)).unwrap();
    assert_eq!(dirty(), 1);
    data.execute("DELETE FROM aipp_scan_dirty WHERE id=8", []).unwrap();
    confirm().unwrap();
    assert_eq!(dirty(), 0);
    data.execute("DELETE FROM app_connection WHERE id=8 AND server_id=8", []).unwrap();
    assert_eq!(dirty(), 1);
}

fn scan_conversations(data: &Connection,sync: &Connection) -> Result<usize,String> {
    let spec = specs().into_iter().find(|spec| spec.object_type=="conversation").unwrap();
    incremental::scan(data,sync,&spec,"device",None,&mut Default::default(),|_,_| Ok(true),
        |object| {
            let id = find_local_id_by_object_id(sync,"conversation",object)?;
            data.query_row("SELECT EXISTS(SELECT 1 FROM conversation WHERE id=?1)", [id], |row| row.get(0)).map_err(|err| err.to_string())
        })
}

#[test]
fn test_webhook_backfill_after_previous_scan_and_new_delivery() {
    let (data, sync) = databases();
    data.execute_batch("ALTER TABLE conversation ADD COLUMN channel_source TEXT;
        CREATE TABLE message(id INTEGER PRIMARY KEY,conversation_id INTEGER,message_type TEXT,content TEXT,finish_time TEXT);
        INSERT INTO conversation VALUES(1,'old run','webhook'),(2,'other',NULL);
        INSERT INTO message VALUES(10,1,'user','old event',NULL),(20,2,'user','other',NULL);").unwrap();
    conversation_identity::initialize(&data, None).unwrap();
    let scan = |kind: &str| {
        let spec = specs().into_iter().find(|s| s.object_type == kind).unwrap();
        incremental::scan(&data, &sync, &spec, "device", None, &mut Default::default(),
            |_, _| Ok(true), |_| Ok(true)).unwrap()
    };
    // Simulate a clean pre-upgrade scan with no unacknowledged changes.
    for kind in ["conversation", "conversation.message"] {
        scan(kind);
        let epoch: String = data.query_row("SELECT epoch FROM aipp_scan_epoch WHERE kind=?1",
            [kind], |row| row.get(0)).unwrap();
        set_sync_meta(&sync, &format!("scan_v1:{kind}"), &format!("{epoch}/")).unwrap();
    }
    sync.execute("DELETE FROM sync_outbox", []).unwrap();
    for kind in ["conversation", "conversation.message"] {
        assert_eq!(scan(kind), 1);
        assert_eq!(scan(kind), 0);
    }
    assert_eq!(sync.query_row("SELECT count(*) FROM sync_outbox WHERE payload_json LIKE '%old event%'",
        [], |row| row.get::<_, i64>(0)).unwrap(), 1);
    data.execute_batch("INSERT INTO conversation VALUES(3,'new run','webhook');
        INSERT INTO message VALUES(30,3,'user','new event',NULL);").unwrap();
    assert_eq!(scan("conversation"), 1);
    assert_eq!(scan("conversation.message"), 1);
}

#[test]
fn test_conversation_identity_migrates_and_reads_during_sync_write() {
    let (data,sync) = databases();
    data.execute("INSERT INTO conversation VALUES(1,'old')", []).unwrap();
    let old = ensure_object_id(&sync,"conversation","conversation",1).unwrap();
    conversation_identity::initialize(&data,Some(&sync)).unwrap();
    assert_eq!(conversation_identity::get(&data,1).unwrap(),old);
    sync.execute_batch("BEGIN EXCLUSIVE;").unwrap();
    data.execute("INSERT INTO conversation VALUES(2,'new')", []).unwrap();
    let uuid = conversation_identity::get(&data,2).unwrap();
    assert_eq!(Uuid::parse_str(&uuid).unwrap().get_version_num(),4);
    sync.execute_batch("ROLLBACK").unwrap();
    scan_conversations(&data,&sync).unwrap();
    assert_eq!(find_object_id(&sync,"conversation",2).unwrap(),Some(uuid));
}

#[test]
fn test_incremental_scan_tracks_rollback_update_delete_and_ack_failure() {
    let (data,sync) = databases();
    conversation_identity::initialize(&data,None).unwrap();
    data.execute_batch("INSERT INTO conversation VALUES(1,'a'),(2,'b')").unwrap();
    assert_eq!(scan_conversations(&data,&sync).unwrap(),2);
    data.execute_batch("BEGIN; UPDATE conversation SET name='discarded'; ROLLBACK;").unwrap();
    assert_eq!(scan_conversations(&data,&sync).unwrap(),0);
    data.execute_batch("UPDATE conversation SET name='updated' WHERE id=1; DELETE FROM conversation WHERE id=2;").unwrap();
    data.execute_batch("CREATE TRIGGER reject_scan_ack BEFORE DELETE ON aipp_scan_dirty BEGIN SELECT RAISE(ABORT,'ack interrupted'); END;").unwrap();
    assert!(scan_conversations(&data,&sync).unwrap_err().contains("ack interrupted"));
    data.execute_batch("DROP TRIGGER reject_scan_ack").unwrap();
    scan_conversations(&data,&sync).unwrap();
    assert_eq!(data.query_row("SELECT count(*) FROM aipp_scan_dirty",[],|row|row.get::<_,i64>(0)).unwrap(),0);
    assert_eq!(sync.query_row("SELECT count(*) FROM sync_outbox WHERE payload_json LIKE '%updated%'",[],|row|row.get::<_,i64>(0)).unwrap(),1);
    assert_eq!(sync.query_row("SELECT count(*) FROM sync_outbox WHERE payload_json LIKE '%\"b\"%'",[],|row|row.get::<_,i64>(0)).unwrap(),0);
}

#[test]
fn test_incremental_message_scan_visits_only_changes_and_respects_reset() {
    let (data,sync) = databases();
    data.execute_batch("CREATE TABLE message(id INTEGER PRIMARY KEY,conversation_id INTEGER,content TEXT,message_type TEXT,finish_time INTEGER);
        WITH RECURSIVE ids(id) AS (VALUES(1) UNION ALL SELECT id+1 FROM ids WHERE id<150)
        INSERT INTO message SELECT id,1,'old','user',NULL FROM ids;").unwrap();
    ensure_object_id(&sync,"conversation","conversation",1).unwrap();
    let spec = specs().into_iter().find(|spec| spec.object_type=="conversation.message").unwrap();
    let visited = || {
        let mut visits = 0;
        incremental::scan(&data,&sync,&spec,"device",None,&mut Default::default(),|_,_| {
            visits += 1;
            Ok(true)
        },|_| Ok(true)).unwrap();
        visits
    };
    assert_eq!(visited(),150);
    assert_eq!(visited(),0);
    data.execute("UPDATE message SET content='edited' WHERE id=77",[]).unwrap();
    assert_eq!(visited(),1);
    assert_eq!(visited(),0);
    clear_sync_state(&sync).unwrap();
    assert_eq!(visited(),150);
}

#[test]
fn test_conversation_identity_remote_pull_and_fork() {
    let (data,sync) = databases();
    conversation_identity::initialize(&data,None).unwrap();
    let spec = specs().into_iter().find(|spec| spec.object_type=="conversation").unwrap();
    let uuid = Uuid::new_v4().to_string();
    let change = PullChange { seq: 1,event_id: "remote-event".into(),device_id: "other".into(), object_type: "conversation".into(),
        object_id: uuid.clone(), operation: "upsert".into(), version: 1, deleted_at: None, created_at: "now".into(),
        payload: Some(json!({"fields":{"name":"remote"},"refs":{}})) };
    apply_change_to_db(&sync,&data,&spec,&change,"local",|_| Ok(())).unwrap();
    let id = find_local_id_by_object_id(&sync,"conversation",&uuid).unwrap().unwrap();
    assert_eq!(conversation_identity::get(&data,id).unwrap(),uuid);
    let fork = fork_sync_conversation_in_db(&data,id,None).unwrap();
    let fork_uuid = map_conversation_identity(&data,&sync,fork).unwrap();
    assert_eq!(conversation_identity::get(&data,fork).unwrap(),fork_uuid);
    assert_ne!(fork_uuid,uuid);
}
