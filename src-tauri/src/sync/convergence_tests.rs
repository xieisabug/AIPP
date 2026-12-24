use super::*;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

mod public_baseline_tests;

const TEST_TYPES: &[&str] = &[
    "llm.provider", "llm.model", "assistant", "assistant.prompt", "assistant.model", "assistant.model_config",
    "conversation", "conversation.message", "conversation.message_attachment", "conversation.summary", "conversation.todo",
];

struct Device {
    sync: Connection,
    data: Connection,
    id: &'static str,
}

impl Device {
    fn new(id: &'static str) -> Self {
        let sync = Connection::open_in_memory().unwrap();
        sync.execute_batch(SYNC_SCHEMA_SQL).unwrap();
        let data = Connection::open_in_memory().unwrap();
        data.execute_batch("PRAGMA foreign_keys=ON;
            CREATE TABLE llm_provider(id INTEGER PRIMARY KEY, name TEXT NOT NULL, is_official INTEGER DEFAULT 0);
            CREATE TABLE llm_model(id INTEGER PRIMARY KEY, name TEXT, llm_provider_id INTEGER NOT NULL REFERENCES llm_provider(id), code TEXT NOT NULL, UNIQUE(llm_provider_id, code));
            CREATE TABLE assistant(id INTEGER PRIMARY KEY, name TEXT NOT NULL);
            CREATE TABLE assistant_prompt(id INTEGER PRIMARY KEY, assistant_id INTEGER NOT NULL REFERENCES assistant(id), prompt TEXT NOT NULL, created_time TEXT);
            CREATE TABLE assistant_model(id INTEGER PRIMARY KEY, assistant_id INTEGER NOT NULL REFERENCES assistant(id), provider_id INTEGER NOT NULL, model_code TEXT NOT NULL, alias TEXT, UNIQUE(assistant_id, provider_id, model_code));
            CREATE TABLE assistant_model_config(id INTEGER PRIMARY KEY, assistant_id INTEGER NOT NULL REFERENCES assistant(id), assistant_model_id INTEGER NOT NULL, name TEXT NOT NULL, value TEXT, UNIQUE(assistant_id, name));
            CREATE TABLE conversation(id INTEGER PRIMARY KEY, name TEXT NOT NULL, assistant_id INTEGER REFERENCES assistant(id), parent_butler_conversation_id INTEGER REFERENCES conversation(id));
            CREATE TABLE message(id INTEGER PRIMARY KEY, conversation_id INTEGER NOT NULL REFERENCES conversation(id), message_type TEXT NOT NULL, content TEXT NOT NULL,
                llm_model_id INTEGER REFERENCES llm_model(id), parent_id INTEGER REFERENCES message(id), finish_time TEXT, generation_group_id TEXT, parent_group_id TEXT);
            CREATE TABLE message_attachment(id INTEGER PRIMARY KEY, message_id INTEGER NOT NULL REFERENCES message(id), attachment_type TEXT, attachment_content TEXT);
            CREATE TABLE conversation_summary(id INTEGER PRIMARY KEY, conversation_id INTEGER NOT NULL REFERENCES conversation(id), summary TEXT);
            CREATE TABLE conversation_todo(id INTEGER PRIMARY KEY, conversation_id INTEGER NOT NULL REFERENCES conversation(id), content TEXT);").unwrap();
        Self { sync, data, id }
    }

    fn scan(&self) -> Vec<LocalObjectSnapshot> {
        quick_assistant::prepare(&self.sync, &self.data).unwrap();
        let mut result = Vec::new();
        for spec in specs().into_iter().filter(|s| TEST_TYPES.contains(&s.object_type)) {
            let (rows, _) = read_local_snapshots_from_db(&self.data, &spec, &self.sync,
                &mut DanglingFkScanReport::default(), |kind, id| {
                    let spec = specs().into_iter().find(|s| s.object_type == kind).unwrap();
                    row_exists_by_id(&self.data, &spec, id)
                }).unwrap();
            for row in &rows { enqueue_snapshot_if_changed(&self.sync, row, self.id).unwrap(); }
            result.extend(rows);
        }
        result
    }

    fn apply(&self, change: &PullChange) -> Result<(), String> {
        let spec = specs().into_iter().find(|s| s.object_type == change.object_type).unwrap();
        apply_change_to_db(&self.sync, &self.data, &spec, change, self.id, |fields| {
            maybe_fork_message_in_db(&self.sync, &self.data, fields, |_, _| {
                // Any unexpected fork is a hard failure, rather than a fake fork
                // that could silently hide the very regression under test.
                Err("UNEXPECTED_FORK: importing history must keep one conversation".into())
            })
        })
    }

    fn receive(&self, changes: &[PullChange]) {
        apply_pull_page(&self.sync, changes, |change| self.apply(change)).unwrap();
    }

    fn replay(&self) -> (usize, usize) {
        replay_dead_letter_rows(&self.sync, |change| self.apply(change)).unwrap()
    }

    fn count(&self, table: &str) -> i64 {
        self.data.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
    }

    fn seed(&self, messages: i64) {
        self.data.execute_batch("INSERT INTO llm_provider VALUES(71, 'provider', 0);
            INSERT INTO llm_model VALUES(83, 'model', 71, 'model-code');
            INSERT INTO assistant VALUES(1, 'quick');
            INSERT INTO assistant_model VALUES(91, 1, 71, 'model-code', 'selected');
            INSERT INTO assistant_model_config VALUES(101, 1, 91, 'temperature', '0.7');
            INSERT INTO conversation VALUES(201, 'one conversation', 1, NULL);
            INSERT INTO conversation_summary VALUES(1, 201, 'summary');
            INSERT INTO conversation_todo VALUES(1, 201, 'todo');").unwrap();
        let tx = self.data.unchecked_transaction().unwrap();
        for i in 1..=messages {
            // Many historical regenerations share one parent, with user and
            // response rows in each generation. Writers do not set parent_id.
            tx.execute("INSERT INTO message VALUES(?1, 201, ?2, ?3, 83, NULL, 'finished', ?4, 'root')",
                params![i, if i % 2 == 1 {"user"} else {"response"}, format!("message-{i}"), format!("generation-{}", (i + 1) / 2)]).unwrap();
        }
        tx.execute("INSERT INTO message_attachment VALUES(1, 1, 'text', 'attachment')", []).unwrap();
        tx.commit().unwrap();
    }
}

fn change(kind: &str, id: &str, seq: i64, payload: JsonValue) -> PullChange {
    PullChange { seq, event_id: format!("event-{seq}"), device_id: "device-a".into(),
        object_type: kind.into(), object_id: id.into(), operation: "upsert".into(),
        version: 1, payload: Some(payload), deleted_at: None, created_at: "now".into() }
}

fn history(source: &Device) -> Vec<PullChange> {
    source.scan().into_iter().enumerate().map(|(i, row)| {
        change(&row.object_type, &row.object_id, i as i64 + 1, serde_json::from_str(&row.payload_json).unwrap())
    }).collect()
}

#[test]
fn test_tool_response_backfill_unblocks_incremental_sync_of_final_reply() {
    let source = Device::new("mac");
    let receiver = Device::new("windows");
    for device in [&source, &receiver] {
        device.data.execute_batch("ALTER TABLE message ADD COLUMN created_time TEXT;
            ALTER TABLE message ADD COLUMN first_token_time TEXT;
            ALTER TABLE message ADD COLUMN metadata_json TEXT;
            ALTER TABLE message ADD COLUMN tool_calls_json TEXT;").unwrap();
    }
    source.data.execute("INSERT INTO conversation(id,name) VALUES(201,'one chat')", []).unwrap();
    receiver.data.execute("INSERT INTO conversation(id,name) VALUES(1,'one chat')", []).unwrap();
    receiver.data.execute("INSERT INTO message(id,conversation_id,message_type,content)
        VALUES(200,1,'user','older history')", []).unwrap();
    let conv = ensure_object_id(&source.sync, "conversation", "conversation", 201).unwrap();
    remap_sync_object_map(&receiver.sync, "conversation", "conversation", 1, &conv).unwrap();
    source.data.execute_batch(r#"INSERT INTO message
        (id,conversation_id,message_type,content,parent_id,created_time,finish_time,tool_calls_json) VALUES
        (10,201,'user','question',NULL,'2026-12-06 15:23:11',NULL,NULL),
        (11,201,'response','tool one',10,'2026-12-06 15:23:39',NULL,'[{"call_id":"one"}]'),
        (12,201,'tool_result','one result',NULL,'2026-12-06 15:24:09','finished',NULL),
        (13,201,'response','tool two',11,'2026-12-06 15:24:20',NULL,'[{"call_id":"two"}]'),
        (14,201,'response','final answer',13,'2026-12-06 15:26:15','finished',NULL),
        (15,201,'response','unfinished text',NULL,'2026-12-06 16:00:00',NULL,NULL),
        (16,201,'response','unconfirmed tool',NULL,'2026-12-06 16:01:00',NULL,'[{"call_id":"three"}]');
        UPDATE message SET first_token_time='2026-12-06 15:23:40', metadata_json='{"generation_duration_ms":1234}'
        WHERE id=11;"#).unwrap();
    let spec = specs().into_iter().find(|s| s.object_type=="conversation.message").unwrap();
    let scan = || incremental::scan(&source.data, &source.sync, &spec, source.id, None,
        &mut Default::default(), |_, _| Ok(true), |_| Ok(true)).unwrap();
    assert_eq!(scan(), 2, "only question and independent tool result can upload");
    scan(); // Drain the initial reference retries before upgrading.
    let repair = || crate::db::conversation_db::backfill_tool_response_finish_times(&source.data).unwrap();
    assert_eq!(repair(), 2);
    assert_eq!(repair(), 0);
    scan();
    scan(); // Newly mapped parents wake the previously skipped final reply.
    let mut seq = 0;
    loop {
        let batch = load_pending_outbox_from_db(&source.sync, 32).unwrap();
        if batch.is_empty() { break; }
        for (id, event) in batch {
            seq += 1;
            receiver.receive(&[change(&event.object_type, &event.object_id, seq, event.payload.unwrap())]);
            source.sync.execute("DELETE FROM sync_outbox WHERE id=?1", [id]).unwrap();
        }
    }
    let lineage = receiver.data.query_row("SELECT p.content, p.finish_time, gp.content, gp.finish_time
        FROM message final JOIN message p ON p.id=final.parent_id JOIN message gp ON gp.id=p.parent_id
        WHERE final.content='final answer'", [], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,
            r.get::<_,String>(2)?,r.get::<_,String>(3)?))).unwrap();
    assert_eq!(lineage, ("tool two".into(),"2026-12-06 15:26:15".into(),
        "tool one".into(),"2026-12-06 15:23:41.234+00:00".into()));
    assert_eq!(receiver.count("message"), 6); // Includes the receiver's older message.
}

// A real new client has already initialized assistant 1 and its empty model.
// The empty-receiver fixture alone cannot catch collisions with these seeds.
fn initialized_quick_assistant_device(id: &'static str) -> Device {
    let db = crate::db::assistant_db::AssistantDatabase {
        conn: Connection::open_in_memory().unwrap(),
        mcp_conn: Connection::open_in_memory().unwrap(),
    };
    db.create_tables().unwrap();
    db.conn.execute_batch("CREATE TABLE llm_provider(id INTEGER PRIMARY KEY, name TEXT NOT NULL, is_official INTEGER DEFAULT 0);").unwrap();
    let sync = Connection::open_in_memory().unwrap();
    sync.execute_batch(SYNC_SCHEMA_SQL).unwrap();
    Device { sync, data: db.conn, id }
}

#[test]
fn test_sync_optional_remote_refs_clear_missing_targets() {
    let spec = specs().into_iter().find(|s| s.object_type == "conversation").unwrap();
    let mut fields = serde_json::Map::from_iter([
        ("name".into(), json!("historical")),
        ("assistant_id".into(), json!(49)),
        ("parent_butler_conversation_id".into(), JsonValue::Null),
    ]);
    let refs = serde_json::Map::from_iter([("assistant_id".into(), json!("missing-assistant"))]);
    resolve_remote_foreign_keys(&spec, &mut fields, &refs, |_, _| Ok(None)).unwrap();
    assert_eq!(fields.get("assistant_id"), Some(&JsonValue::Null));
}

#[test]
fn test_sync_quick_assistant_initialized_receiver_loads_explicit_model_and_configs() {
    for reversed in [false, true] {
        let source = initialized_quick_assistant_device("device-a");
        source.data.execute_batch("INSERT INTO llm_provider VALUES(71, 'selected provider', 0);
            UPDATE assistant_model SET id=91, provider_id=71, model_code='selected-model', alias='selected';
            UPDATE assistant_model_config SET assistant_model_id=91;
            UPDATE assistant_model_config SET value='0.42' WHERE name='temperature';").unwrap();
        source.data.execute("UPDATE assistant_prompt SET prompt='custom quick assistant prompt' WHERE assistant_id=1", []).unwrap();
        let mut changes = history(&source);
        if reversed { changes.reverse(); }
        let receiver = initialized_quick_assistant_device("device-b");
        // The same numeric provider ID on another device is unrelated.
        receiver.data.execute("INSERT INTO llm_provider VALUES(71, 'unrelated local provider', 0)", []).unwrap();
        receiver.scan(); // Include the case where the initialization was already scanned.
        for _ in 0..2 {
            for page in changes.chunks(1) { receiver.receive(page); }
            assert_eq!(receiver.replay().1, 0);
        }
        let db = crate::db::assistant_db::AssistantDatabase {
            conn: receiver.data,
            mcp_conn: Connection::open_in_memory().unwrap(),
        };
        db.init_assistant().unwrap(); // Reopening the app must not restore the empty selection.
        assert_eq!(db.get_assistant(1).unwrap().name, "快速使用助手");
        assert_eq!(db.get_assistant_prompt(1).unwrap()[0].prompt, "custom quick assistant prompt");
        assert_eq!(db.conn.query_row("SELECT COUNT(*) FROM assistant_prompt WHERE assistant_id=1", [], |r| r.get::<_, i64>(0)).unwrap(), 2);
        let models = db.get_assistant_model(1).unwrap();
        assert_eq!(models.len(), 1, "initialization placeholder must not become the selected model");
        let selected = &models[0];
        assert_eq!(selected.model_code, "selected-model");
        assert_ne!(selected.provider_id, 71);
        assert_ne!(selected.id, 91);
        let provider: String = db.conn.query_row("SELECT name FROM llm_provider WHERE id=?1",
            params![selected.provider_id], |r| r.get(0)).unwrap();
        assert_eq!(provider, "selected provider");
        let configs = db.get_assistant_model_configs(1).unwrap();
        assert_eq!(configs.len(), 4);
        assert!(configs.iter().all(|c| c.assistant_model_id == selected.id));
        assert_eq!(configs.iter().find(|c| c.name == "temperature").unwrap().value.as_deref(), Some("0.42"));
        assert_eq!(db.get_assistant_model_configs_with_model_id(1, selected.id).unwrap().len(), 4);
        // The fixed slot merges initialization rows and preserves old IDs as aliases.
        assert_eq!(db.conn.query_row("SELECT COUNT(*) FROM assistant_model", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    }
}

#[test]
fn test_sync_assistant_model_waits_for_its_provider_and_never_uses_local_numeric_hint() {
    let source = initialized_quick_assistant_device("source");
    source.data.execute_batch("INSERT INTO llm_provider VALUES(71, 'chosen provider', 0);
        UPDATE assistant_model SET provider_id=71, model_code='chosen-model';").unwrap();
    let changes = history(&source);
    let provider = changes.iter().find(|e| e.object_type == "llm.provider").unwrap();
    let model = changes.iter().find(|e| e.object_type == "assistant.model").unwrap();
    let receiver = initialized_quick_assistant_device("receiver");
    receiver.data.execute("INSERT INTO llm_provider VALUES(71, 'unrelated local provider', 0)", []).unwrap();
    receiver.receive(std::slice::from_ref(changes.iter().find(|e| e.object_type == "assistant").unwrap()));
    receiver.receive(std::slice::from_ref(model));
    let error: String = receiver.sync.query_row("SELECT error FROM sync_dead_letter", [], |r| r.get(0)).unwrap();
    assert!(error.contains("缺少同步依赖: assistant.model.provider_id"), "{error}");
    assert_eq!(receiver.data.query_row("SELECT COUNT(*) FROM assistant_model WHERE model_code='chosen-model'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    receiver.receive(std::slice::from_ref(provider));
    assert_eq!(receiver.replay().1, 0);
    let provider_id: i64 = receiver.data.query_row("SELECT provider_id FROM assistant_model WHERE model_code='chosen-model'", [], |r| r.get(0)).unwrap();
    assert_ne!(provider_id, 71);
}

#[test]
fn test_sync_historical_regenerations_and_repeated_replay_keep_one_conversation() {
    let source = Device::new("device-a"); source.seed(60);
    let changes = history(&source);
    let receiver = Device::new("device-b");
    for _ in 0..3 {
        for page in changes.chunks(7) { receiver.receive(page); }
        assert_eq!(receiver.replay().1, 0);
        assert_eq!(receiver.count("conversation"), 1);
        assert_eq!(receiver.count("message"), 60);
    }
    // Numeric IDs differ but a scan of imported data must enqueue no echoes.
    receiver.scan();
    assert_eq!(receiver.sync.query_row("SELECT COUNT(*) FROM sync_outbox", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    let selected: (String, String) = receiver.data.query_row("SELECT p.name, m.model_code FROM assistant_model m JOIN llm_provider p ON p.id=m.provider_id", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(selected, ("provider".into(), "model-code".into()));
}

#[test]
fn test_sync_transport_reset_preserves_history_identities_and_does_not_echo() {
    let source = Device::new("device-a"); source.seed(60);
    let changes = history(&source);
    let receiver = Device::new("device-b");
    receiver.receive(&changes);
    let before: Vec<_> = receiver.scan().into_iter().map(|s| (s.object_type, s.object_id)).collect();
    for _ in 0..3 {
        clear_sync_state(&receiver.sync).unwrap();
        ensure_initial_sync_is_safe(&receiver.sync, false, false).unwrap();
        for page in changes.chunks(7) { receiver.receive(page); }
        let after: Vec<_> = receiver.scan().into_iter().map(|s| (s.object_type, s.object_id)).collect();
        assert_eq!(before, after, "reset must not allocate replacement UUIDs");
        assert_eq!(receiver.count("conversation"), 1);
        assert_eq!(receiver.count("message"), 60);
        assert_eq!(receiver.sync.query_row("SELECT COUNT(*) FROM sync_outbox", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }
}

#[test]
fn test_sync_populated_clone_without_baseline_stops_before_upload() {
    let clone = Device::new("clone"); clone.seed(12);
    // A copied business DB has the same history but none of the sync identities.
    assert!(ensure_initial_sync_is_safe(&clone.sync, false, false).unwrap_err().contains("同步基线"));
    assert_eq!(clone.sync.query_row("SELECT COUNT(*) FROM sync_outbox", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    // An empty destination or empty server remains a supported bootstrap.
    ensure_initial_sync_is_safe(&clone.sync, true, false).unwrap();
    ensure_initial_sync_is_safe(&clone.sync, false, true).unwrap();
    // Merely having scanned and allocated fresh UUIDs is not a confirmed baseline.
    clone.scan();
    assert!(ensure_initial_sync_is_safe(&clone.sync, false, false).is_err());
}

#[test]
fn test_sync_missing_optional_reference_replay_and_reset_never_echo() {
    let receiver = Device::new("device-b");
    let event = change("conversation", "history", 1, json!({
        "fields":{"name":"history", "assistant_id":49, "parent_butler_conversation_id":null},
        "refs":{"assistant_id":"deleted-assistant"}
    }));
    for _ in 0..3 {
        receiver.receive(&[event.clone()]);
        receiver.scan();
        assert_eq!(receiver.count("conversation"), 1);
        assert_eq!(receiver.sync.query_row("SELECT COUNT(*) FROM sync_outbox", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        clear_sync_state(&receiver.sync).unwrap();
    }
}

#[test]
fn test_sync_same_device_newer_event_updates_restored_row() {
    let receiver = Device::new("device-a");
    let mut event = change("conversation", "history", 1, json!({
        "fields":{"name":"before", "assistant_id":null, "parent_butler_conversation_id":null}, "refs":{}
    }));
    receiver.receive(&[event.clone()]);
    event.seq = 2; event.version = 2; event.event_id = "own-newer".into();
    event.payload.as_mut().unwrap()["fields"]["name"] = json!("after");
    receiver.receive(&[event]);
    assert_eq!(receiver.data.query_row("SELECT name FROM conversation", [], |r| r.get::<_, String>(0)).unwrap(), "after");
    receiver.scan();
    assert_eq!(receiver.sync.query_row("SELECT COUNT(*) FROM sync_outbox", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
}

#[test]
fn test_sync_reversed_cross_page_dependency_chain_resolves_all_domains() {
    let source = Device::new("device-a"); source.seed(32);
    let mut changes = history(&source); changes.reverse();
    let receiver = Device::new("device-b");
    for page in changes.chunks(3) { receiver.receive(page); }
    assert_eq!(receiver.replay().1, 0);
    for table in ["conversation", "message_attachment", "conversation_summary", "conversation_todo", "assistant_model_config"] {
        assert_eq!(receiver.count(table), 1, "{table}");
    }
    assert_eq!(receiver.count("message"), 32);
}

#[test]
fn test_sync_legacy_parent_sibling_history_does_not_fork() {
    let source = Device::new("device-a"); source.seed(12);
    source.data.execute("UPDATE message SET parent_id=1 WHERE id>1", []).unwrap();
    let receiver = Device::new("device-b");
    for page in history(&source).chunks(2) { receiver.receive(page); }
    assert_eq!(receiver.replay().1, 0);
    assert_eq!(receiver.count("conversation"), 1);
    assert_eq!(receiver.count("message"), 12);
}

#[test]
fn test_sync_unconfirmed_same_ancestor_forks_once_and_unrelated_write_does_not() {
    let source = Device::new("device-a"); source.seed(2);
    for parent in ["other-ancestor", "root"] {
        let receiver = Device::new("device-b"); receiver.receive(&history(&source));
        let conversation_id: i64 = receiver.data.query_row("SELECT id FROM conversation", [], |r| r.get(0)).unwrap();
        receiver.data.execute("INSERT INTO message(id,conversation_id,message_type,content,generation_group_id,parent_group_id)
            VALUES(100,?1,'user','local','local-generation',?2)", params![conversation_id,parent]).unwrap();
        let mut remote = json!({"conversation_id":conversation_id,"generation_group_id":"remote-generation","parent_group_id":"root"})
            .as_object().unwrap().clone();
        let calls = std::cell::Cell::new(0);
        let fork = |_: i64, _: Option<i64>| {
            calls.set(calls.get() + 1);
            receiver.data.execute("INSERT INTO conversation(name) VALUES('sync fork')", []).map_err(|e| e.to_string())?;
            Ok(receiver.data.last_insert_rowid())
        };
        maybe_fork_message_in_db(&receiver.sync, &receiver.data, &mut remote, fork).unwrap();
        if parent == "other-ancestor" {
            assert_eq!(calls.get(), 0);
            assert_eq!(remote["conversation_id"], json!(conversation_id));
        } else {
            assert_eq!(calls.get(), 1);
            let fork_id = remote["conversation_id"].clone();
            assert_ne!(fork_id, json!(conversation_id));
            for group_parent in ["root", "remote-generation"] {
                let mut next = json!({"conversation_id":conversation_id,
                    "generation_group_id":if group_parent == "root" {"remote-generation"} else {"descendant"},
                    "parent_group_id":group_parent}).as_object().unwrap().clone();
                maybe_fork_message_in_db(&receiver.sync, &receiver.data, &mut next, |_, _| panic!("branch forked twice")).unwrap();
                assert_eq!(next["conversation_id"], fork_id);
            }
            assert_eq!(receiver.count("conversation"), 2);
        }
    }
}

fn fork_device(id: &'static str) -> Device {
    let device = Device::new(id);
    device.data.execute_batch("INSERT INTO conversation(id,name) VALUES(1,'main'),(2,'fork')").unwrap();
    for (local, remote) in [(1, "original"), (2, "fork")] {
        save_object_map(&device.sync, "conversation", "conversation", local, remote).unwrap();
    }
    device
}

fn scan_messages(device: &Device) -> usize {
    let spec = specs().into_iter().find(|s| s.object_type == "conversation.message").unwrap();
    incremental::scan(&device.data, &device.sync, &spec, device.id, None,
        &mut Default::default(), |_, _| Ok(true), |_| Ok(true)).unwrap()
}

#[test]
fn test_sync_fork_insert_and_conflict_keep_local_owner_without_echo() {
    let source = fork_device("device-a");
    source.data.execute("INSERT INTO message(id,conversation_id,message_type,content,generation_group_id)
        VALUES(10,1,'user','first','branch')", []).unwrap();
    let remote = history(&source).into_iter().find(|c| c.object_type == "conversation.message").unwrap();
    let spec = specs().into_iter().find(|s| s.object_type == "conversation.message").unwrap();
    for conflict in [false, true] {
        let receiver = fork_device("device-b");
        let fields = json!({"generation_group_id":"branch"});
        remember_sync_branch(&receiver.sync, 1, fields.as_object().unwrap(), 2).unwrap();
        if conflict {
            assert!(try_fork_message_conflict_in_db(&receiver.sync, &receiver.data, &spec, &remote).unwrap());
        } else {
            receiver.apply(&remote).unwrap();
        }
        assert_eq!(scan_messages(&receiver), 0, "routed insert, conflict={conflict}");
        let mut update = remote.clone();
        update.version += 1;
        update.seq += 1;
        update.event_id = "remote-edit".into();
        update.payload.as_mut().unwrap()["fields"]["content"] = json!("second");
        receiver.apply(&update).unwrap();
        let row: (i64, String) = receiver.data.query_row(
            "SELECT conversation_id,content FROM message", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(row, (2, "second".into()));
        assert_eq!(scan_messages(&receiver), 0, "remote update must not echo");
        receiver.data.execute("UPDATE message SET content='local edit'", []).unwrap();
        assert_eq!(scan_messages(&receiver), 1);
        let pending = load_pending_outbox_from_db(&receiver.sync, 10).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].1.base_version, Some(update.version));
        assert_eq!(pending[0].1.payload.as_ref().unwrap()["fields"]["content"], "local edit");
    }
}

#[test]
fn test_sync_required_dependencies_remain_traceable_optional_refs_do_not_block() {
    let receiver = Device::new("device-b");
    let cases = [
        ("conversation.message", "conversation_id", json!({"conversation_id":99})),
        ("conversation.message", "llm_model_id", json!({"conversation_id":null,"llm_model_id":99,"message_type":"user","content":"history"})),
        ("conversation.summary", "conversation_id", json!({"conversation_id":99})),
        ("conversation", "assistant_id", json!({"name":"history","assistant_id":99})),
        ("conversation.message_attachment", "message_id", json!({"message_id":99})),
        ("conversation.todo", "conversation_id", json!({"conversation_id":99})),
        ("conversation", "parent_butler_conversation_id", json!({"name":"history","parent_butler_conversation_id":99})),
    ];
    // Resolve the owner for the model case so it reaches the model diagnostic.
    receiver.data.execute("INSERT INTO conversation VALUES(1,'owner',NULL,NULL)", []).unwrap();
    save_object_map(&receiver.sync, "conversation", "conversation", 1, "owner").unwrap();
    for (i, (kind, column, mut fields)) in cases.into_iter().enumerate() {
        let mut refs = Map::new(); refs.insert(column.into(), json!("missing-root"));
        if column == "llm_model_id" {
            fields["conversation_id"] = json!(1); refs.insert("conversation_id".into(), json!("owner"));
        }
        let incoming = change(kind, &format!("failed-{i}"), i as i64 + 1, json!({"fields":fields,"refs":refs}));
        if ["llm_model_id", "assistant_id", "parent_butler_conversation_id"].contains(&column) {
            receiver.apply(&incoming).unwrap();
        } else {
            let err = receiver.apply(&incoming).unwrap_err();
            assert!(is_dependency_pending_error(&err) && err.contains(column) && err.contains("missing-root"), "{err}");
        }
        receiver.receive(&[incoming]);
    }
    assert_eq!(receiver.replay().1, 4);
    let replacement = change("conversation.message", "failed-0", 20,
        json!({"fields":{"conversation_id":1,"message_type":"user","content":"valid newer snapshot"},"refs":{"conversation_id":"owner"}}));
    receiver.receive(&[replacement]);
    assert_eq!(receiver.replay().1, 3);
}

#[test]
fn test_sync_dead_letter_persistence_failure_preserves_old_record_and_stops_page() {
    let receiver = Device::new("device-b");
    let old = change("conversation", "c", 1, json!({}));
    record_dead_letter(&receiver.sync, &old, "previous").unwrap();
    receiver.sync.execute_batch("CREATE TRIGGER fail_deadletter BEFORE INSERT ON sync_dead_letter
        BEGIN SELECT RAISE(ABORT,'storage failure'); END;").unwrap();
    let latest = change("conversation", "c", 2, json!({}));
    let err = apply_pull_page(&receiver.sync, &[latest], |_| Err("failure".into())).unwrap_err();
    assert!(err.contains("storage failure") && err.contains("保留拉取游标"));
    assert_eq!(receiver.sync.query_row("SELECT json_extract(change_json,'$.seq') FROM sync_dead_letter", [], |r| r.get::<_,i64>(0)).unwrap(), 1);
}

#[test]
fn test_sync_deleted_parent_with_stale_map_is_not_published_as_dependency() {
    let source = Device::new("device-a"); source.seed(2); source.scan();
    // Reproduce old business DBs with deleted assistant/model rows but retained
    // sync maps and historical numeric foreign keys.
    source.data.execute_batch("PRAGMA foreign_keys=OFF; DELETE FROM assistant; DELETE FROM llm_model;").unwrap();
    let rows = source.scan();
    let conv: JsonValue = serde_json::from_str(&rows.iter().find(|r| r.object_type == "conversation").unwrap().payload_json).unwrap();
    assert!(conv["fields"]["assistant_id"].is_null());
    assert!(conv["refs"].get("assistant_id").is_none());
    for row in rows.iter().filter(|r| r.object_type == "conversation.message") {
        let payload: JsonValue = serde_json::from_str(&row.payload_json).unwrap();
        assert!(payload["fields"]["llm_model_id"].is_null());
        assert!(payload["refs"].get("llm_model_id").is_none());
    }
    assert!(!rows.iter().any(|r| r.object_type == "assistant.model"));
    // Required ownership is blocked, never guessed or mapped to a different model.
    source.data.execute("DELETE FROM conversation", []).unwrap();
    assert!(!source.scan().iter().any(|r| r.object_type == "conversation.message"));
}

#[test]
fn test_sync_official_identity_migration_preserves_old_child_refs() {
    let device = Device::new("device-b");
    save_object_map(&device.sync, "assistant", "assistant", 1, "old-assistant-uuid").unwrap();
    assert_eq!(upsert_official_object_map(&device.sync, "assistant", "assistant", 1).unwrap(), "official:assistant:1");
    assert_eq!(find_local_id_by_object_id(&device.sync, "assistant", "old-assistant-uuid").unwrap(), Some(1));
    device.data.execute("INSERT INTO assistant VALUES(1, 'quick')", []).unwrap();
    device.apply(&change("conversation", "c", 2, json!({"fields":{"name":"one","assistant_id":99},"refs":{"assistant_id":"old-assistant-uuid"}}))).unwrap();
    assert_eq!(device.count("conversation"), 1);
}

#[test]
fn test_sync_reset_metadata_restores_own_device_history_instead_of_false_deletes() {
    let source = Device::new("device-a"); source.seed(8);
    let changes = history(&source);
    let restored = Device::new("device-a"); // Same persisted device ID, empty maps.
    for page in changes.chunks(3) { restored.receive(page); }
    assert_eq!(restored.replay().1, 0);
    assert_eq!(restored.count("conversation"), 1);
    assert_eq!(restored.count("message"), 8);
    for kind in ["conversation", "conversation.message", "assistant"] {
        let ids = restored.sync.prepare("SELECT sync_id FROM sync_object_map WHERE object_type=?1").unwrap()
            .query_map(params![kind], |r| r.get::<_, String>(0)).unwrap().collect::<Result<HashSet<_>,_>>().unwrap();
        assert!(find_deleted_candidates(&restored.sync, kind, &ids).unwrap().is_empty());
    }
}

#[test]
fn test_sync_newer_dead_letter_is_not_replaced_by_older_deferred_change() {
    let device = Device::new("device-b");
    let latest = change("conversation", "c", 20, json!({"fields":{"name":"latest"}}));
    record_dead_letter(&device.sync, &latest, "latest failure").unwrap();
    let mut old = latest.clone(); old.seq = 2;
    record_dead_letter(&device.sync, &old, "old failure").unwrap();
    let seq: i64 = device.sync.query_row("SELECT json_extract(change_json,'$.seq') FROM sync_dead_letter", [], |r| r.get(0)).unwrap();
    assert_eq!(seq, 20);
}

#[test]
fn test_sync_outbox_sends_parents_before_children_even_with_old_child_queue_entries() {
    let source = Device::new("device-a"); source.seed(4);
    let mut rows = source.scan(); source.sync.execute("DELETE FROM sync_outbox", []).unwrap();
    rows.reverse();
    for row in rows { enqueue_snapshot_if_changed(&source.sync, &row, source.id).unwrap(); }
    let mut sent = HashSet::new();
    loop {
        let batch = load_pending_outbox_from_db(&source.sync, 2).unwrap();
        if batch.is_empty() { break; }
        for (id, event) in batch {
            for reference in event.payload.as_ref().unwrap()["refs"].as_object().unwrap().values() {
                assert!(sent.contains(reference.as_str().unwrap()), "child {} sent before {}", event.object_type, reference);
            }
            sent.insert(event.object_id);
            source.sync.execute("DELETE FROM sync_outbox WHERE id=?1", params![id]).unwrap();
        }
    }
    assert_eq!(sent.len(), 13);
    assert_eq!(source.sync.query_row("SELECT COUNT(*) FROM sync_outbox", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
}

#[test]
#[ignore = "requires sync-server Python test dependencies"]
fn test_encrypted_space_real_server_roundtrip_and_retry() {
    let mut server = ServerBridge::new();
    let source = Device::new("A");
    source.seed(20);
    source.scan();
    let generation=Uuid::new_v4().to_string();
    let key=space::Cipher::generate(&generation);
    let receiver_key=space::Cipher::import(&generation,&key.export()).unwrap();
    server.request(json!({"method":"POST","path":"/v1/space","body":{"generation":generation,"proof":key.proof()}}));
    let mut count = 0;
    loop {
        let events=load_pending_outbox_from_db(&source.sync,100).unwrap();
        if events.is_empty(){break;}
        let mut req=PushRequest{device_id:"A".into(),device_name:"A".into(),events:events.iter().map(|(_,e)|e.clone()).collect()};
        key.seal_request(&mut req, &HashSet::new()).unwrap();
        let payload=json!({"method":"POST","path":"/v1/sync/push","space":generation,"body":req});
        let reply=server.request(payload.clone());
        assert_eq!(reply,server.request(payload));
        let mut body:PushResponse=serde_json::from_value(reply).unwrap();
        key.restore_push(&events,&mut body).unwrap();
        validate_push_response(&events,&body).unwrap();
        assert!(body.rejected.is_empty() && body.conflicts.is_empty());
        for (id,event) in events {
            let ack=body.accepted.iter().find(|a|a.event_id==event.event_id).unwrap();
            consume_accepted_event(&source.sync,id,&event,ack).unwrap();
            count+=1;
        }
    }
    let recipient=Device::new("B");
    let mut cursor=0;
    loop {
        let raw=server.request(json!({"path":format!("/v1/sync/pull?limit=5&cursor={cursor}"),"space":generation,"device":"B"}));
        assert!(!raw.to_string().contains("conversation.message"));
        let mut page:PullResponse=serde_json::from_value(raw).unwrap();
        receiver_key.restore_pull(&mut page.changes).unwrap();
        recipient.receive(&page.changes);
        cursor=page.cursor;
        if !page.has_more{break;}
    }
    assert_eq!(cursor,count);
    assert_eq!(recipient.replay().1,0);
    assert_eq!(recipient.count("message"),20);
    recipient.scan();
    assert!(load_pending_outbox_from_db(&recipient.sync,10).unwrap().is_empty());
}

struct ServerBridge { child: Child, input: ChildStdin, output: BufReader<ChildStdout> }

impl ServerBridge {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("sync-server");
        let python = std::env::var_os("AIPP_SYNC_TEST_PYTHON").map(PathBuf::from).unwrap_or_else(|| {
            if cfg!(windows) { root.join(".venv/Scripts/python.exe") } else { root.join(".venv/bin/python") }
        });
        let mut child = Command::new(python).args(["-u", "-m", "app.tests.sync_client_bridge"])
            .current_dir(root).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit())
            .spawn().expect("install sync-server test dependencies or set AIPP_SYNC_TEST_PYTHON");
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self { child, input, output }
    }
    fn request(&mut self, request: JsonValue) -> JsonValue {
        writeln!(self.input, "{request}").unwrap(); self.input.flush().unwrap();
        let mut line = String::new(); self.output.read_line(&mut line).unwrap();
        let response: JsonValue = serde_json::from_str(&line).expect("server bridge JSON response");
        assert_eq!(response["status"], 200, "{response}");
        response["body"].clone()
    }
    fn pull(&mut self, device: &Device, cursor: &mut i64, page_size: usize) -> Vec<PullChange> {
        let mut all = Vec::new();
        loop {
            let body = self.request(json!({"path":format!("/v1/sync/pull?cursor={cursor}&limit={page_size}"),"device":device.id}));
            let page: PullResponse = serde_json::from_value(body).unwrap();
            assert!(page.changes.iter().all(|c| c.seq > *cursor));
            device.receive(&page.changes); *cursor = page.cursor; all.extend(page.changes);
            if !page.has_more { break; }
        }
        assert_eq!(device.replay().1, 0);
        all
    }
}
impl Drop for ServerBridge {
    fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); }
}

/// Runs production Rust snapshot/outbox/FK/apply/replay logic against the actual
/// Python auth/push/merge/pull routes. Every DB on both sides lives in memory.
#[test]
#[ignore = "requires sync-server Python test dependencies; run explicitly with --ignored"]
fn test_sync_server_multidevice_roundtrip() {
    let mut server = ServerBridge::new();
    let source = Device::new("device-a"); source.seed(1200); source.scan();
    loop {
        let events = load_pending_outbox_from_db(&source.sync, 100).unwrap();
        if events.is_empty() { break; }
        let request = PushRequest { device_id: source.id.into(), device_name: "integration".into(),
            events: events.iter().map(|(_, event)| event.clone()).collect() };
        let body = json!({"method":"POST","path":"/v1/sync/push","body":request});
        let first = server.request(body.clone());
        assert_eq!(server.request(body), first, "retry after lost ACK must be idempotent");
        assert_eq!(first["conflicts"], json!([])); assert_eq!(first["rejected"], json!([]));
        for (id, event) in events {
            let ack = first["accepted"].as_array().unwrap().iter().find(|a| a["event_id"] == event.event_id).unwrap();
            apply_ack_to_shadow(&source.sync, &event.object_type, &event.object_id,
                ack["server_version"].as_i64().unwrap(), ack["server_seq"].as_i64().unwrap(), &event.operation,
                &sync_payload_hash(&source.sync, event.payload.as_ref()).unwrap()).unwrap();
            source.sync.execute("DELETE FROM sync_outbox WHERE id=?1", params![id]).unwrap();
        }
    }
    assert_eq!(source.sync.query_row("SELECT COUNT(*) FROM sync_outbox", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    let receiver = Device::new("device-b"); let mut cursor_b = 0;
    let changes = server.pull(&receiver, &mut cursor_b, 137);
    let third = Device::new("device-c"); let mut cursor_c = 0;
    server.pull(&third, &mut cursor_c, 499);
    for device in [&receiver, &third] {
        // Repeated full history replay and incremental pulls must be stable.
        for page in changes.chunks(31) { device.receive(page); }
        assert_eq!(device.replay().1, 0);
        assert_eq!(device.count("conversation"), 1);
        assert_eq!(device.count("message"), 1200);
        assert_eq!(device.count("message_attachment"), 1);
        device.scan();
        assert_eq!(device.sync.query_row("SELECT COUNT(*) FROM sync_outbox", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }
    assert!(server.pull(&receiver, &mut cursor_b, 500).is_empty());
    // Restore on the same device after metadata loss, including own-device echoes.
    let restored = Device::new("device-a"); let mut reset_cursor = 0;
    server.pull(&restored, &mut reset_cursor, 211);
    assert_eq!(restored.count("conversation"), 1); assert_eq!(restored.count("message"), 1200);
}

// Exercises the production SQLite helpers against the real FastAPI routes;
// transport loss is injected by deliberately omitting ACK consumption.
mod fixes_2_7 {
    use super::*;

    fn push(server: &mut ServerBridge, device: &Device, events: &[(i64, PushEvent)]) -> JsonValue {
        mark_events_pushing_in_db(&device.sync, events).unwrap();
        server.request(json!({"method":"POST","path":"/v1/sync/push","body":PushRequest {
            device_id:device.id.into(),device_name:"regression".into(),
            events:events.iter().map(|(_,e)|e.clone()).collect()
        }}))
    }

    fn ack(device: &Device, events: &[(i64, PushEvent)], response: &JsonValue) {
        for value in response["accepted"].as_array().unwrap() {
            let receipt: AcceptedEvent = serde_json::from_value(value.clone()).unwrap();
            let (id,event)=events.iter().find(|(_,e)|e.event_id==receipt.event_id).unwrap();
            consume_accepted_event(&device.sync,*id,event,&receipt).unwrap();
        }
    }

    fn accept_all(server: &mut ServerBridge, device: &Device) {
        loop {
            let events=load_pending_outbox_from_db(&device.sync,100).unwrap();
            if events.is_empty() {break;}
            let response=push(server,device,&events);
            assert_eq!(response["conflicts"],json!([]));assert_eq!(response["rejected"],json!([]));
            ack(device,&events,&response);
        }
    }

    #[test]
    #[ignore = "requires sync-server Python test dependencies"]
    fn test_sync_fork_distinct_placements_do_not_ping_pong() {
        let mut server = ServerBridge::new();
        let a = fork_device("device-a");
        let b = fork_device("device-b");
        for (device, owner) in [(&a, 1), (&b, 2)] {
            device.data.execute("INSERT INTO message(id,conversation_id,message_type,content,finish_time)
                VALUES(101,?1,'response','same','done')", [owner]).unwrap();
            save_object_map(&device.sync, "conversation.message", "message", 101, "one-message").unwrap();
        }
        let mut cursor = 0;
        for (sender, receiver, expected_owner, content) in [
            (&a, &b, 2, "same"), (&b, &a, 1, "edited on b"), (&a, &b, 2, "edited on a"),
        ] {
            sender.data.execute("UPDATE message SET content=?1", [content]).unwrap();
            assert_eq!(scan_messages(sender), 1);
            accept_all(&mut server, sender);
            assert_eq!(server.pull(receiver, &mut cursor, 10).len(), 1);
            let row: (i64, String) = receiver.data.query_row(
                "SELECT conversation_id,content FROM message", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            assert_eq!(row, (expected_owner, content.to_owned()));
            assert_eq!(scan_messages(receiver), 0);
            assert!(load_pending_outbox_from_db(&receiver.sync, 10).unwrap().is_empty());
        }
        assert_eq!(cursor, 3);
    }

    #[test]
    #[ignore = "requires sync-server Python test dependencies"]
    fn test_sync_lost_ack_retries_or_pull_echo_preserve_latest_edit() {
        for pull_echo in [false,true] {
            let mut server=ServerBridge::new(); let device=Device::new("writer");
            device.data.execute("INSERT INTO conversation(id,name) VALUES(1,'baseline')",[]).unwrap();
            device.scan();accept_all(&mut server,&device);
            device.data.execute("UPDATE conversation SET name='old-accepted'",[]).unwrap();device.scan();
            let first=load_pending_outbox_from_db(&device.sync,100).unwrap();
            let lost=push(&mut server,&device,&first);
            for _ in 0..20 {record_event_failure(&device.sync,first[0].0,"injected lost ACK").unwrap();}
            device.data.execute("UPDATE conversation SET name='latest-edit'",[]).unwrap();device.scan();
            assert!(load_pending_outbox_from_db(&device.sync,100).unwrap().is_empty());
            let mut cursor=0;
            if pull_echo {
                server.pull(&device,&mut cursor,100);
                assert_eq!(device.data.query_row("SELECT name FROM conversation",[],|r|r.get::<_,String>(0)).unwrap(),"latest-edit");
            } else {
                device.sync.execute("UPDATE sync_outbox SET next_retry_at=NULL",[]).unwrap();
                let retry=load_pending_outbox_from_db(&device.sync,100).unwrap();
                assert_eq!(retry.len(),1);assert_eq!(retry[0].1.event_id,first[0].1.event_id);
                let repeated=push(&mut server,&device,&retry);assert_eq!(repeated,lost);ack(&device,&retry,&repeated);
            }
            accept_all(&mut server,&device);server.pull(&device,&mut cursor,100);
            let receiver=Device::new("receiver");let mut other_cursor=0;server.pull(&receiver,&mut other_cursor,100);
            assert_eq!(receiver.data.query_row("SELECT name FROM conversation",[],|r|r.get::<_,String>(0)).unwrap(),"latest-edit");
            device.scan();assert!(load_pending_outbox_from_db(&device.sync,100).unwrap().is_empty());
        }
    }

    #[test]
    #[ignore = "requires sync-server Python test dependencies"]
    fn test_sync_attempted_creates_deleted_before_ack_converge_without_resurrection() {
        for kind in ["conversation.message","system.feature_config"] {
            let mut server=ServerBridge::new();let device=Device::new("writer");
            device.data.execute("INSERT INTO conversation(id,name) VALUES(1,'baseline')",[]).unwrap();
            device.scan();accept_all(&mut server,&device);
            device.data.execute_batch("CREATE TABLE feature_config(id INTEGER PRIMARY KEY,feature_code TEXT,key TEXT,value TEXT)").unwrap();
            if kind=="conversation.message" {
                device.data.execute("INSERT INTO message(id,conversation_id,message_type,content,finish_time) VALUES(1,1,'user','to-delete','finished')",[]).unwrap();
                device.scan();
            } else {
                device.data.execute("INSERT INTO feature_config VALUES(1,'feature','key','to-delete')",[]).unwrap();
                let spec=specs().into_iter().find(|s|s.object_type==kind).unwrap();
                let (rows,_)=read_local_snapshots_from_db(&device.data,&spec,&device.sync,&mut DanglingFkScanReport::default(),|_,_|Ok(true)).unwrap();
                enqueue_snapshot_if_changed(&device.sync,&rows[0],device.id).unwrap();
            }
            let events=load_pending_outbox_from_db(&device.sync,100).unwrap();assert_eq!(events.len(),1);
            let lost=push(&mut server,&device,&events);assert_eq!(lost["accepted"].as_array().unwrap().len(),1);
            let table=if kind=="conversation.message" {"message"} else {"feature_config"};
            device.data.execute(&format!("DELETE FROM {table}"),[]).unwrap();
            let spec=specs().into_iter().find(|s|s.object_type==kind).unwrap();
            scan_local_deletes_in_db(&device.sync,&spec,&HashSet::new(),|id|local_row_exists_in_db(&device.sync,&device.data,&spec,id)).unwrap();
            let mut cursor=0;server.pull(&device,&mut cursor,100);
            assert_eq!(device.count(table),0);
            accept_all(&mut server,&device);server.pull(&device,&mut cursor,100);
            let receiver=Device::new("receiver");receiver.data.execute_batch("CREATE TABLE feature_config(id INTEGER PRIMARY KEY,feature_code TEXT,key TEXT,value TEXT)").unwrap();
            let mut remote_cursor=0;server.pull(&receiver,&mut remote_cursor,100);
            assert_eq!(receiver.count(table),0);assert_eq!(device.replay().1,0);assert_eq!(receiver.replay().1,0);
        }
    }

    #[test]
    #[ignore = "requires sync-server Python test dependencies"]
    fn test_sync_alias_history_cannot_overwrite_later_canonical_ack() {
        let mut server=ServerBridge::new();let device=Device::new("writer");
        let remote = |server: &mut ServerBridge,id: &str,kind: &str,object: &str,base: i64,payload: JsonValue| {
            server.request(json!({"method":"POST","path":"/v1/sync/push","body":{"device_id":"legacy","events":[{
                "event_id":id,"object_type":kind,"object_id":object,"base_version":base,"operation":"upsert","payload":payload
            }]}}))
        };
        let model=|name: &str|json!({"fields":{"name":name,"code":"x","llm_provider_id":0},"refs":{"llm_provider_id":"provider"}});
        remote(&mut server,"provider-e","llm.provider","provider",0,json!({"fields":{"name":"custom","is_official":0},"refs":{}}));
        remote(&mut server,"alias-v1","llm.model","alias",0,model("alias-v1"));
        remote(&mut server,"canonical-v1","llm.model","canonical",0,model("canonical-v1"));
        let mut cursor=0;server.pull(&device,&mut cursor,100);assert_eq!(device.count("llm_model"),1);
        remote(&mut server,"alias-v2","llm.model","alias",1,model("older-alias"));
        device.data.execute("UPDATE llm_model SET name='latest-confirmed'",[]).unwrap();device.scan();accept_all(&mut server,&device);
        server.pull(&device,&mut cursor,100);
        assert_eq!(device.data.query_row("SELECT name FROM llm_model",[],|r|r.get::<_,String>(0)).unwrap(),"latest-confirmed");
        device.scan();assert!(load_pending_outbox_from_db(&device.sync,100).unwrap().is_empty());
    }

    #[test]
    #[ignore = "requires sync-server Python test dependencies"]
    fn test_sync_bootstrap_exact_receipt_recovery_precedes_new_scanning() {
        let mut server=ServerBridge::new();let device=Device::new("writer");
        device.data.execute("INSERT INTO conversation(id,name) VALUES(1,'first-upload')",[]).unwrap();
        let status=server.request(json!({"path":"/v1/sync/status"}));assert_eq!(status["remote_empty"],true);
        let account=status["account_id"].as_str().unwrap();
        bind_remote_account(&device.sync,"https://same-server",account,true).unwrap();
        device.scan();let events=load_pending_outbox_from_db(&device.sync,100).unwrap();let lost=push(&mut server,&device,&events);
        record_event_failure(&device.sync,events[0].0,"lost first receipt").unwrap();
        device.data.execute("UPDATE conversation SET name='after-first-upload'",[]).unwrap();
        let status=server.request(json!({"path":"/v1/sync/status"}));assert_eq!(status["remote_empty"],false);
        assert!(ensure_initial_sync_is_safe(&device.sync,false,false).is_err());
        ensure_bootstrap_origin(&device.sync,"https://same-server",account).unwrap();
        let retry=load_outbox_from_db(&device.sync,100,true).unwrap();assert_eq!(retry.len(),1);
        let receipt=push(&mut server,&device,&retry);assert_eq!(receipt,lost);ack(&device,&retry,&receipt);
        ensure_initial_sync_is_safe(&device.sync,false,false).unwrap();
        device.scan();accept_all(&mut server,&device);
        let receiver=Device::new("receiver");let mut cursor=0;server.pull(&receiver,&mut cursor,100);
        assert_eq!(receiver.data.query_row("SELECT name FROM conversation",[],|r|r.get::<_,String>(0)).unwrap(),"after-first-upload");
    }

    #[test]
    #[ignore = "requires sync-server Python test dependencies"]
    fn test_sync_special_or_long_model_ids_upload_with_valid_neighbor() {
        for code in ["vendor/model@2026".to_string(),"x".repeat(160)] {
            let mut server=ServerBridge::new();let device=Device::new("writer");
            device.data.execute("INSERT INTO llm_provider VALUES(71,'official',1)",[]).unwrap();device.scan();accept_all(&mut server,&device);
            device.data.execute("INSERT INTO llm_model VALUES(83,'model',71,?1)",params![code]).unwrap();
            device.data.execute("INSERT INTO conversation(id,name) VALUES(1,'valid-neighbor')",[]).unwrap();
            let rows=device.scan();let id=&rows.iter().find(|r|r.object_type=="llm.model").unwrap().object_id;
            assert!(valid_sync_id(id));assert!(id.starts_with("child-sha256:"));
            let events=load_pending_outbox_from_db(&device.sync,100).unwrap();assert_eq!(events.len(),2);
            let response=push(&mut server,&device,&events);assert_eq!(response["accepted"].as_array().unwrap().len(),2);
            ack(&device,&events,&response);device.scan();assert!(load_pending_outbox_from_db(&device.sync,100).unwrap().is_empty());
        }
    }
}

#[path = "quick_assistant_tests.rs"]
mod quick_assistant_tests;

#[path = "secrets_tests.rs"]
mod secrets_tests;

#[test]
fn test_attachment_synced_path_cannot_open_an_unrelated_local_file_or_echo_on_scan() {
    let source = Device::new("device-a");
    let receiver = Device::new("device-b");
    source.seed(2);
    for device in [&source, &receiver] {
        device.data.execute_batch("ALTER TABLE message_attachment ADD COLUMN attachment_url TEXT;
            ALTER TABLE message_attachment ADD COLUMN attachment_hash TEXT;").unwrap();
    }
    source.data.execute("UPDATE message_attachment SET attachment_url=?1, attachment_hash='abc'", [r"C:\work\report.zip"]).unwrap();
    let changes = history(&source);
    receiver.receive(&changes);
    assert_eq!(receiver.replay().1, 0);
    let path: String = receiver.data.query_row("SELECT attachment_url FROM message_attachment", [], |r| r.get(0)).unwrap();
    assert_eq!(path, "aipp-remote:/report.zip");
    receiver.scan();
    let queued: i64 = receiver.sync.query_row("SELECT COUNT(*) FROM sync_outbox WHERE object_type='conversation.message_attachment'", [], |r| r.get(0)).unwrap();
    assert_eq!(queued, 0);
}
