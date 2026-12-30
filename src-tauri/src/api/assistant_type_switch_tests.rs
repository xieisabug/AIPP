use super::*;

// The three schemas share a single transaction, exactly as on desktop.
fn fixture() -> (AssistantDatabase, LLMDatabase, SystemDatabase, i64, i64, i64) {
    let db = AssistantDatabase {
        conn: Connection::open_in_memory().unwrap(),
        mcp_conn: Connection::open_in_memory().unwrap(),
    };
    db.create_tables().unwrap();
    // create_tables installs the reserved quick assistant at id 1.
    let id = db.add_assistant("小林", "", Some(0), false).unwrap();
    db.conn.execute_batch("ATTACH DATABASE ':memory:' AS switch_chat;
        ATTACH DATABASE ':memory:' AS switch_mcp;
        CREATE TABLE switch_chat.conversation(id INTEGER PRIMARY KEY, name TEXT, assistant_id INTEGER, conversation_kind TEXT DEFAULT 'normal',
            created_time TEXT, updated_time TEXT, parent_butler_conversation_id INTEGER, is_hidden_from_normal_chat_list INTEGER DEFAULT 0,
            assistant_type_revision INTEGER NOT NULL DEFAULT 0,butler_task_finalized_at TEXT,butler_task_status TEXT,butler_task_summary TEXT);
        CREATE TABLE switch_chat.assistant_chat_revision(assistant_id INTEGER PRIMARY KEY,revision INTEGER);
        CREATE TABLE switch_chat.scheduled_task(id INTEGER PRIMARY KEY,name TEXT,assistant_id INTEGER,is_enabled INTEGER);
        CREATE TABLE switch_chat.scheduled_task_run(task_id INTEGER,status TEXT,run_id TEXT);
        CREATE TABLE switch_chat.queued_conversation_message(id INTEGER PRIMARY KEY,conversation_id INTEGER,status TEXT,assistant_id INTEGER,request_json TEXT);
        CREATE TABLE switch_chat.butler_peer_exchange(id INTEGER PRIMARY KEY,owner INTEGER,target INTEGER,state TEXT,stop_requested INTEGER);
        CREATE TABLE switch_chat.butler_task_definition(task_conversation_id INTEGER PRIMARY KEY);
        CREATE TABLE switch_chat.butler_task_result(task_conversation_id INTEGER PRIMARY KEY);
        CREATE TABLE switch_mcp.mcp_tool_call(conversation_id INTEGER,status TEXT);
        CREATE TABLE switch_chat.butler_chat_group(id INTEGER PRIMARY KEY,name TEXT,seq INTEGER,created_at TEXT,updated_at TEXT);
        CREATE TABLE switch_chat.butler_chat_group_member(id INTEGER PRIMARY KEY,group_id INTEGER,assistant_id INTEGER,name TEXT,
            conversation_id INTEGER,joined_after INTEGER,delivered_through INTEGER,active INTEGER);
        CREATE TABLE switch_chat.butler_chat_group_turn(id INTEGER PRIMARY KEY, group_id INTEGER,member_id INTEGER,
            trigger_seq INTEGER,origin_seq INTEGER,depth INTEGER,round INTEGER,rounds INTEGER,state TEXT,
            input_through INTEGER,input_message_id INTEGER,reply_seq INTEGER,error TEXT,created_at TEXT,updated_at TEXT,pending_interjection INTEGER);
        INSERT INTO switch_chat.conversation(id,name,assistant_id,conversation_kind) VALUES
            (101,'普通历史',2,'normal'),(102,'私聊',2,'butler_contact'),(103,'讨论',NULL,'butler_group'),
            (104,'小林',2,'butler_group_member'),(105,'另一位',9,'butler_group_member');
        INSERT INTO switch_chat.butler_chat_group VALUES(103,'讨论',7,CURRENT_TIMESTAMP,CURRENT_TIMESTAMP);
        INSERT INTO switch_chat.butler_chat_group_member VALUES(1,103,2,'小林',104,0,4,1),(2,103,9,'另一位',105,0,7,1);").unwrap();
    let llm = LLMDatabase { conn: Connection::open_in_memory().unwrap() };
    llm.create_tables().unwrap();
    llm.add_llm_provider("API", "openai", "", false, true).unwrap();
    let normal = llm.conn.last_insert_rowid();
    llm.add_llm_model("模型", normal, "chat", "", false, false, false).unwrap();
    llm.add_llm_provider("Codex", "codex_app_server", "", false, true).unwrap();
    let agent = llm.conn.last_insert_rowid();
    let sys = SystemDatabase { conn: Connection::open_in_memory().unwrap() };
    sys.create_tables().unwrap();
    db.add_assistant_prompt(id, "原始指令").unwrap();
    let model = db.add_assistant_model(id, normal, "chat", "chat").unwrap();
    db.add_assistant_model_config(id, model, "temperature", "0.25", "float").unwrap();
    (db, llm, sys, id, normal, agent)
}

#[test]
fn test_type_switch_stop_only_blocking_work_and_preserve_finished_task_results() {
    let (db, _, _, id, _, _) = fixture();
    db.conn.execute_batch("INSERT INTO conversation(id,name,assistant_id,conversation_kind,butler_task_status) VALUES
        (1185,'旧任务一',2,'butler_task','running'),(1197,'旧任务二',2,'butler_task','running'),
        (1198,'已完成',2,'butler_task','succeeded'),(1200,'其他助手任务',9,'butler_task','running'),
        (1201,'有定义的任务',2,'butler_task','cancelled'),(1202,'已经交付的任务',2,'butler_task','cancelled');
        INSERT INTO butler_task_definition VALUES(1201);
        INSERT INTO butler_task_result VALUES(1202);
        INSERT INTO queued_conversation_message VALUES
        (1,101,'queued',2,'{}'),(2,105,'paused',9,'{\"queued_target_assistant_id\":2}'),
        (3,105,'queued',9,'{}'),(4,105,'dispatching',2,'{}');
        INSERT INTO scheduled_task VALUES(1,'晨报',2,1),(2,'其他助手计划',9,1);
        INSERT INTO scheduled_task_run VALUES(1,'running','a'),(2,'running','b');").unwrap();
    let blocked = blockers(&db.conn, id, 4, &[]).unwrap();
    assert_eq!(blocked.conversations, [(101,true),(105,false),(1185,true),(1197,true)]);
    assert_eq!(blocked.runs, [(1,"a".to_string())]);
    assert_eq!(remove_blocking_queue(&db.conn, id, 101).unwrap(), [1]);
    let mut removed = remove_blocking_queue(&db.conn, id, 105).unwrap();
    removed.sort();
    assert_eq!(removed, [2]);
    assert_eq!(db.conn.query_row("SELECT count(*) FROM queued_conversation_message WHERE id IN (3,4)", [], |r| r.get::<_, i64>(0)).unwrap(), 2);
    let repo = conversation_db::ButlerRepository::new(db.conn);
    for task in [1185,1197] {
        assert!(repo.request_task_cancellation(task).unwrap());
        assert!(repo.finish_cancelled_orphan_task(task).unwrap());
        assert!(!repo.request_task_cancellation(task).unwrap());
    }
    assert!(!repo.request_task_cancellation(1198).unwrap());
    for task in [1198,1200,1201,1202] {
        assert!(!repo.finish_cancelled_orphan_task(task).unwrap());
    }
}

#[test]
fn test_type_switch_quick_assistant_preserves_ask_binding_across_restart_and_round_trip() {
    let (db, llm, system, _, normal, agent) = fixture();
    let slot = db.get_assistant_model(1).unwrap().remove(0).id;
    db.update_assistant_model(slot, normal, "chat", "chat").unwrap();
    db.conn.execute("UPDATE conversation SET assistant_id=1 WHERE id=101", []).unwrap();
    let switch = |kind, provider, code| {
        apply_in_databases(&db, &llm, &system,
            &json!({"assistant_id":1,"assistant_type":kind,"provider_id":provider,"model_code":code}),
            false, false, &[]).unwrap();
    };
    switch(4, agent, "");
    db.init_assistant().unwrap();
    assert_eq!(db.get_assistant(1).unwrap().assistant_type, Some(4));
    let binding = db.get_assistant_model(1).unwrap().remove(0);
    assert_eq!((binding.id, binding.provider_id), (slot, agent));
    assert!(is_archived(&db.conn, 101).unwrap());
    assert!(management::config_value(&db, 1, "temperature").unwrap().is_none());
    switch(0, normal, "chat");
    db.init_assistant().unwrap();
    let binding = db.get_assistant_model(1).unwrap().remove(0);
    assert_eq!((binding.id, binding.provider_id), (slot, normal));
    assert_eq!(management::config_value(&db, 1, "temperature").unwrap().as_deref(), Some("0.75"));
    assert!(is_archived(&db.conn, 101).unwrap());
}

#[test]
fn test_type_switch_round_trip_preserves_identity_settings_and_readonly_history() {
    let (db, llm, sys, id, normal, agent) = fixture();
    let switch = |kind, provider, code, dry| {
        apply_in_databases(
            &db,
            &llm,
            &sys,
            &json!({"assistant_id":id,"assistant_type":kind,"provider_id":provider,"model_code":code}),
            dry,
            false,
            &[],
        )
    };
    switch(4, agent, "", true).unwrap();
    assert!(!is_archived(&db.conn, 101).unwrap());
    let (_, out) = switch(4, agent, "", false).unwrap();
    assert_eq!(out.contact.unwrap().0, vec![102]);
    assert_eq!(out.groups, vec![103]);
    for old in [101, 102, 104] {
        assert!(ensure_writable(&db.conn, old).is_err());
    }
    for current in [103, 105] {
        ensure_writable(&db.conn, current).unwrap();
    }
    assert_eq!(db.get_assistant(id).unwrap().assistant_type, Some(4));
    assert!(db.get_assistant_model_configs(id).unwrap().iter().all(|c| c.name != "temperature"));
    let model = db.get_assistant_model(id).unwrap().remove(0);
    db.add_assistant_model_config(id, model.id, "codex_sandbox", "read-only", "string").unwrap();
    switch(0, normal, "chat", false).unwrap();
    assert_eq!(management::config_value(&db, id, "temperature").unwrap().as_deref(), Some("0.25"));
    assert_eq!(management::config_value(&db, id, "codex_sandbox").unwrap(), None);
    assert!(is_archived(&db.conn, 101).unwrap());
    switch(4, agent, "", false).unwrap();
    assert_eq!(management::config_value(&db, id, "codex_sandbox").unwrap().as_deref(), Some("read-only"));
    assert_eq!(db.get_assistant_prompt(id).unwrap()[0].prompt, "原始指令");
    assert_eq!(db.get_assistant_model(id).unwrap()[0].provider_id, agent);
}

#[test]
fn test_type_switch_blockers_and_invalid_model_roll_back_both_databases() {
    let (db, llm, sys, id, normal, agent) = fixture();
    let switch = |provider, running: &[i64]| {
        apply_in_databases(
            &db,
            &llm,
            &sys,
            &json!({"assistant_id":id,"assistant_type":4,"provider_id":provider,"model_code":""}),
            false,
            false,
            running,
        )
    };
    db.conn.execute("INSERT INTO scheduled_task VALUES(1,'晨报',?1,1)", [id]).unwrap();
    assert!(switch(agent, &[]).err().unwrap().to_string().contains("晨报"));
    db.conn.execute("UPDATE scheduled_task SET is_enabled=0", []).unwrap();
    assert!(switch(agent, &[101]).err().unwrap().to_string().contains("普通历史"));
    assert!(switch(normal, &[]).is_err());
    assert_eq!(db.get_assistant(id).unwrap().assistant_type, Some(0));
    assert_eq!(management::config_value(&db, id, "temperature").unwrap().as_deref(), Some("0.25"));
    assert_eq!(
        db.conn.query_row("SELECT count(*) FROM assistant_type_profile", [], |r| r.get::<_, i64>(0)).unwrap(),
        0
    );
    assert!(!is_archived(&db.conn, 101).unwrap());
}

#[test]
fn test_type_switch_recovery_reopens_private_and_group_contexts_once_after_interruption() {
    let (db, _, _, id, _, _) = fixture();
    db.conn
        .execute(
            "UPDATE assistant SET type_revision=25,local_type_revision=25,assistant_type=4 WHERE id=?1",
            [id],
        )
        .unwrap();
    recover_in_transaction(&db.conn).unwrap();
    let contact: i64 = db
        .conn
        .query_row(
            "SELECT id FROM conversation WHERE assistant_id=?1 AND conversation_kind='butler_contact'",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(contact, 102);
    let member: i64 = db
        .conn
        .query_row(
            "SELECT conversation_id FROM butler_chat_group_member WHERE active=1 AND assistant_id=?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(member, 104);
    recover_in_transaction(&db.conn).unwrap();
    for archived in [101, 102, 104] {
        assert!(is_archived(&db.conn, archived).unwrap());
    }
    for active in [contact, member, 105] {
        assert!(!is_archived(&db.conn, active).unwrap());
    }
}

#[test]
fn test_type_switch_recovery_archives_offline_and_legacy_chats_and_keeps_current_generation() {
    let (db, _, _, id, _, _) = fixture();
    db.conn.execute("UPDATE assistant SET type_revision=25 WHERE id=?1", [id]).unwrap();
    db.conn.execute("INSERT INTO conversation(id,assistant_id,name,assistant_type_revision) VALUES(106,?1,'新对话',25)",[id]).unwrap();
    reconcile_revisions(&db.conn).unwrap();
    assert!(is_archived(&db.conn, 101).unwrap());
    assert!(!is_archived(&db.conn, 106).unwrap());
    db.conn.execute("INSERT INTO conversation(assistant_id,name,assistant_type_revision) VALUES(?1,'离线对话',18)",[id]).unwrap();
    let offline_chat = db.conn.last_insert_rowid();
    reconcile_revisions(&db.conn).unwrap();
    assert!(is_archived(&db.conn, offline_chat).unwrap());
    assert!(is_archived(&db.conn, 102).unwrap());
    assert!(is_archived(&db.conn, 104).unwrap());
    assert!(!is_archived(&db.conn, 105).unwrap());
    assert!(!is_archived(&db.conn, 106).unwrap());
}

#[test]
fn test_type_switch_first_api_channel_has_sampling_defaults_and_preserves_launch_settings_for_same_provider()
{
    let (db, llm, system, id, normal, agent) = fixture();
    db.conn.execute("UPDATE assistant SET assistant_type=4 WHERE id=?1", [id]).unwrap();
    let model = db.get_assistant_model(id).unwrap().remove(0);
    db.update_assistant_model(model.id, agent, "", "").unwrap();
    db.add_assistant_model_config(id, model.id, "acp_env_vars", "EXAMPLE=fixture", "string").unwrap();
    let switch = |target, provider, code| {
        apply_in_databases(
            &db,
            &llm,
            &system,
            &json!({"assistant_id":id,"assistant_type":target,"provider_id":provider,"model_code":code}),
            false,
            false,
            &[],
        )
    };
    switch(0, normal, "chat").unwrap();
    for key in ["temperature", "top_p"] {
        assert_eq!(management::config_value(&db, id, key).unwrap().as_deref(), Some(""), "{key}");
    }
    let backup: String = db
        .conn
        .query_row("SELECT settings FROM assistant_type_profile WHERE assistant_type=4", [], |row| row.get(0))
        .unwrap();
    assert!(!backup.contains("EXAMPLE"));
    switch(4, agent, "").unwrap();
    assert_eq!(
        management::config_value(&db, id, "acp_env_vars").unwrap().as_deref(),
        Some("EXAMPLE=fixture")
    );
    switch(0, normal, "chat").unwrap();
    llm.add_llm_provider("第二个实例", "codex_app_server", "", false, true).unwrap();
    switch(4, llm.conn.last_insert_rowid(), "").unwrap();
    assert!(management::config_value(&db, id, "acp_env_vars").unwrap().is_none());
}
