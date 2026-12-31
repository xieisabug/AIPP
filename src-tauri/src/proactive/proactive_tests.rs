use super::*;
use crate::db::butler_memory as memories;

#[test]
fn test_proactive_confirmation_binds_displayed_body_on_equal_revision() {
    let shown = (Some(8), 3, Some("提醒我复查"));
    assert!(!proposal::confirmation_matches(shown, (8, 3, "替我预约复查")));
    assert!(!proposal::confirmation_matches(shown, (9, 3, "提醒我复查")));
    assert!(proposal::confirmation_matches(shown, (8, 3, "提醒我复查")));
}

#[test]
fn test_proactive_config_migrates_legacy_fields_and_ignores_removed_keys() {
    let legacy = r#"{
        "enabled": true,
        "private_chats": true,
        "groups": false,
        "normal_chats": true,
        "remember": false,
        "research": false,
        "reminders": false,
        "feishu_open_id": "ou_legacy_123",
        "pulse_hours": 2,
        "daily_limit": 5,
        "quiet_start": "22:30",
        "quiet_end": "08:00",
        "release": "08:30",
        "digest": "23:00",
        "small_model": "m1%%1",
        "deep_model": "assistant:42",
        "adaptive_window": true
    }"#;
    let cfg: Config = serde_json::from_str(legacy).unwrap();
    assert!(cfg.enabled);
    assert!(cfg.scheduled_tasks, "missing scheduled_tasks should default to true");
    assert!(!cfg.allow_notifications, "legacy reminders=false should map to allow_notifications=false");
    assert!(serde_json::to_value(&cfg).unwrap().get("small_model").is_none());
    assert_eq!(cfg.deep_model, "assistant:42");
    assert_eq!(agent::parse_native_assistant_id(&cfg.deep_model), Some(42));
    assert_eq!(agent::parse_native_assistant_id("gpt-4o%%1"), None);
    assert!(cfg.validate().is_ok());
}

#[test]
fn test_proactive_disabled_config_reports_unreleased_owner_after_reload() {
    let db = SystemDatabase { conn: Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    let initial = config_view(&db).unwrap();
    assert!(initial.settings.enabled);
    assert!(!initial.release_pending);
    db.conn.execute("INSERT INTO feature_config(feature_code,key,value,data_type)
        VALUES('butler_proactive','settings','{\"enabled\":false}','string')", []).unwrap();
    for owner in ["previous-grant", "releasing", ""] {
        db.conn.execute("INSERT INTO system_config(key,value) VALUES(?1,?2)
            ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![crate::sync::PROACTIVE_OWNER_KEY, owner]).unwrap();
        let view = config_view(&db).unwrap();
        assert!(!view.settings.enabled);
        assert_eq!(view.release_pending, !owner.is_empty());
    }
}

#[test]
fn test_proactive_prompt_injects_custom_instructions_and_quiet_mode() {
    let cfg = Config {
        allow_notifications: false,
        custom_instructions: "重点关注项目截止日和未完成承诺".into(),
        ..Config::default()
    };
    let sys = prompt::system_prompt(&cfg, "digest", false);
    assert!(sys.contains("静默模式"));
    assert!(sys.contains("重点关注项目截止日和未完成承诺"));
    assert!(sys.contains("咨询做法（How-to）"));
    assert!(sys.contains("不猜测聊天外的即时手工操作"));
    let triage = prompt::light_triage_prompt(&cfg);
    assert!(triage.contains("重点关注项目截止日和未完成承诺"));
    assert!(triage.contains("咨询做法（How-to）"));
    assert!(triage.contains("不猜测聊天外的即时手工操作"));
    let propose_tool = tools::definitions()
        .into_iter()
        .find(|t| t.name == tools::TOOL_PROPOSE)
        .expect("proactive_propose tool should exist");
    assert!(propose_tool.description.contains("How-to"));
    assert!(propose_tool.input_schema["required"].as_array().unwrap().iter().any(|key| key == "reason"));
    for prompt in [sys, triage] {
        assert!(prompt.contains("pending_notices"));
        assert!(prompt.contains("不把未查到说成未完成"));
        assert!(prompt.contains("同一件事只发一条"));
    }
}

pub(super) fn db() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON;
        CREATE TABLE conversation(id INTEGER PRIMARY KEY, name TEXT, assistant_id INTEGER,conversation_kind TEXT, is_hidden_from_normal_chat_list INTEGER DEFAULT 0,updated_time TEXT);
        CREATE TABLE message(id INTEGER PRIMARY KEY, conversation_id INTEGER, message_type TEXT, content TEXT, metadata_json TEXT,created_time TEXT DEFAULT CURRENT_TIMESTAMP,
            llm_model_id INTEGER,llm_model_name TEXT, token_count INTEGER,input_token_count INTEGER,output_token_count INTEGER,
            parent_id INTEGER,start_time TEXT,finish_time TEXT);
        CREATE TABLE butler_work_followup(execution_input_id INTEGER);
        CREATE TABLE scheduled_task(assistant_id INTEGER,is_enabled INTEGER,name TEXT,task_prompt TEXT);
        CREATE TABLE conversation_summary(conversation_id INTEGER);
        CREATE TABLE butler_main_state(butler_conversation_id INTEGER);
        CREATE TABLE butler_chat_group_message(id INTEGER PRIMARY KEY,group_id INTEGER,seq INTEGER,sender_member INTEGER,kind TEXT,body TEXT,created_at TEXT DEFAULT CURRENT_TIMESTAMP);
        CREATE TABLE butler_read_reply(message_id INTEGER PRIMARY KEY);
        INSERT INTO conversation VALUES(10,'联系人',8,'butler_contact',1,NULL),(11,'普通',9,'normal',0,NULL),(12,'群',NULL,'butler_group',1,NULL);
        INSERT INTO message(id,conversation_id,message_type,content) VALUES(1,10,'user','我喜欢喝茶'),(2,11,'user','普通聊天内容'),(3,10,'response','我的推断');
        INSERT INTO message(id,conversation_id,message_type,content,metadata_json) VALUES(4,10,'user','后台转述','{\"origin\":\"butler_peer\"}');
        INSERT INTO butler_chat_group_message(group_id,seq,kind,body) VALUES(12,1,'message','群消息');").unwrap();
    memories::schema(&db).unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    db
}

#[test]
fn test_proactive_acknowledgment_preserves_due_stage_and_annual_item() {
    for yearly in [false, true] {
        let mut db = db();
        let tx = db.transaction().unwrap();
        tx.execute("INSERT INTO butler_proactive_item(id,uuid,kind,title,source_conversation_id,event_date,yearly,lead_days,next_check_at,updated_at)
            VALUES(1,'trip','milestone','行程',10,?1,?2,2,'2026-11-23',0)",
            params![if yearly { "11-25" } else { "2026-11-25" }, yearly]).unwrap();
        use chrono::TimeZone;
        let start = Local.with_ymd_and_hms(2026, 11, 23, 12, 0, 0).earliest().unwrap();
        for (offset, stage) in [(0, "prepare"), (2, "due")] {
            delivery::schedule(&tx, start + chrono::Duration::days(offset), &Config::default()).unwrap();
            let delivery: i64 = tx.query_row(
                "UPDATE butler_proactive_delivery_queue SET status='delivered' WHERE stage=?1 RETURNING id",
                [stage], |r| r.get(0),
            ).unwrap();
            acknowledge_delivery(&tx, 1, delivery, yearly).unwrap();
            assert!(acknowledge_delivery(&tx, 1, delivery, yearly).is_err());
            let status: String = tx.query_row("SELECT status FROM butler_proactive_item WHERE id=1", [], |r| r.get(0)).unwrap();
            assert_eq!(status, if yearly || stage == "prepare" { "active" } else { "done" });
        }
        assert_eq!(tx.query_row("SELECT count(*) FROM butler_proactive_delivery_queue WHERE status='acknowledged'", [], |r| r.get::<_, i64>(0)).unwrap(), 2);
        tx.commit().unwrap();
    }
}

#[test]
fn test_proactive_cursor_isolation_and_scope() {
    let db = db();
    let cfg = Config::default();
    let rows = delta::read(&db, &cfg, false).unwrap();
    assert_eq!(rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["我喜欢喝茶", "群消息"]);
    delta::advance(&db, &rows, RunTier::LightOnly).unwrap();
    assert!(delta::read(&db, &cfg, false).unwrap().is_empty());
    let digest = delta::read(&db, &cfg, true).unwrap();
    assert_eq!(digest.len(), 2);
    delta::advance(&db, &digest, RunTier::DeepOnly).unwrap();
    assert!(delta::read(&db, &cfg, true).unwrap().is_empty());
    assert_eq!(
        delta::read(&db, &Config { normal_chats: true, ..cfg }, true).unwrap()[0].text,
        "普通聊天内容"
    );
}

#[test]
fn test_proactive_oversized_source_resumes_exactly_after_unicode_excerpt() {
    let db = db();
    let message = format!("{}周五复查", "好".repeat(16000));
    db.execute("UPDATE message SET content=?1 WHERE id=1", [message]).unwrap();
    let cfg = Config::default();
    let first = delta::read(&db, &cfg, true).unwrap();
    assert_eq!(first[0].text.chars().count(), 16000);
    delta::advance(&db, &first, RunTier::DeepOnly).unwrap();
    let second = delta::read(&db, &cfg, true).unwrap();
    assert_eq!(second[0].text, "周五复查");
    delta::verify(&db, &second[0]).unwrap();
    delta::advance(&db, &second, RunTier::DeepOnly).unwrap();
    assert_eq!(delta::pending(&db, &cfg, false).unwrap().0, 0);
}

#[test]
fn test_proactive_escalation_preserves_each_conversations_unreviewed_messages() {
    let db = db();
    let cfg = Config::default();
    let initial = delta::read(&db, &cfg, true).unwrap();
    delta::advance(&db, &initial, RunTier::DeepOnly).unwrap();

    db.execute("INSERT INTO message(id,conversation_id,message_type,content) VALUES(5,10,'user','较早的事项')", []).unwrap();
    let scout = delta::read(&db, &cfg, false).unwrap();
    delta::advance(&db, &scout, RunTier::LightOnly).unwrap();
    db.execute_batch(
        "INSERT INTO message(id,conversation_id,message_type,content) VALUES(6,10,'user','需要升级的新进展');
         INSERT INTO butler_chat_group_message(group_id,seq,kind,body) VALUES(12,2,'message','群里也有新进展');",
    ).unwrap();
    let escalated = delta::read(&db, &cfg, false).unwrap();
    let positions = |rows: &[delta::Source]| {
        rows.iter().map(|r| (r.conversation, r.position)).collect::<Vec<_>>()
    };
    assert_eq!(positions(&escalated), [(10, 6), (12, 2)]);
    delta::advance(&db, &escalated, RunTier::Escalated).unwrap();

    assert!(delta::read(&db, &cfg, false).unwrap().is_empty());
    let digest = delta::read(&db, &cfg, true).unwrap();
    assert_eq!(positions(&digest), [(10, 5), (10, 6)]);
    delta::advance(&db, &digest, RunTier::DeepOnly).unwrap();
    assert!(delta::read(&db, &cfg, true).unwrap().is_empty());
}

#[test]
fn test_proactive_escalation_preserves_unreviewed_part_of_a_long_message() {
    let db = db();
    let cfg = Config { groups: false, ..Config::default() };
    let middle = "乙".repeat(16_000);
    let message = format!("{}{middle}尾", "甲".repeat(16_000));
    db.execute("UPDATE message SET content=?1 WHERE id=1", [message]).unwrap();
    let first = delta::read(&db, &cfg, true).unwrap();
    delta::advance(&db, &first, RunTier::DeepOnly).unwrap();
    let scout = delta::read(&db, &cfg, false).unwrap();
    assert_eq!(scout[0].text, middle);
    delta::advance(&db, &scout, RunTier::LightOnly).unwrap();
    let escalated = delta::read(&db, &cfg, false).unwrap();
    assert_eq!(escalated[0].text, "尾");
    delta::advance(&db, &escalated, RunTier::Escalated).unwrap();
    assert_eq!(delta::read(&db, &cfg, true).unwrap()[0].text, middle);
}

#[test]
fn test_proactive_due_work_skips_the_chat_idle_wait() {
    for kind in ["milestone", "patrol", "digest"] {
        assert_eq!(runner::chat_idle_requirements(kind, true), None);
    }
    assert_eq!(runner::chat_idle_requirements("manual", false), None);
    assert_eq!(runner::chat_idle_requirements("idle_after_chat", false), Some((4, 1200)));
    assert_eq!(runner::chat_idle_requirements("digest", false), Some((0, 600)));
}

#[test]
fn test_proactive_memory_undo_restores_source_and_respects_manual_change() {
    let db = db();
    let src = delta::read(&db, &Config::default(), true).unwrap().remove(0);
    let (old, _) =
        memories::remember(&db, memories::Scope::Assistant(8), "喜欢白开水", None, Some(8))
            .unwrap();
    memory::save(&db, &src, 8, "喜欢喝茶", Some((old.id, old.revision)), false).unwrap();
    let updated = memories::get_any(&db, old.id).unwrap().unwrap();
    assert_eq!(updated.origin, "proactive");
    memory::undo(&db, old.id, updated.revision).unwrap();
    let restored = memories::get_any(&db, old.id).unwrap().unwrap();
    assert_eq!(
        (restored.content.as_str(), restored.source_message_id, restored.origin.as_str()),
        ("喜欢白开水", None, "user_turn")
    );
    memory::save(&db, &src, 8, "喜欢喝茶", Some((old.id, restored.revision)), false).unwrap();
    let changed = memories::update(&db, None, old.id, None, "用户亲自修改", None).unwrap();
    assert!(memory::undo(&db, old.id, changed.revision).is_err());
    assert!(memory::save(&db, &src, 8, "Bearer abcdefgh", None, false).is_err());
    let group = delta::read(&db, &Config::default(), true).unwrap().pop().unwrap();
    assert!(memory::save(&db, &group, 8, "共享到其他对话", None, true).is_err());
    let fake = delta::Source { position: 3, ..src };
    assert!(memory::save(&db, &fake, 8, "助手推断", None, false).is_err());
}

#[test]
fn test_proactive_acceptance_commits_one_receipt() {
    let mut db = db();
    db.execute_batch("INSERT INTO butler_proactive_item(uuid,kind,title,action_prompt,source_conversation_id,source_position,updated_at) VALUES('x','proposal','建任务','建任务',10,1,0);
        INSERT INTO butler_proactive_acceptance(uuid,conversation_id,assistant_id,prompt,accepted_at,status) VALUES('x',10,8,'建任务',0,'pending')").unwrap();
    assert!(proposal::write_input(&mut db, "x", 10, 9, "建任务", 1, "m").is_err());
    assert!(proposal::write_input(&mut db, "x", 10, 8, "另一条指令", 1, "m").is_err());
    let id = proposal::write_input(&mut db, "x", 10, 8, "建任务", 1, "m").unwrap();
    assert!(proposal::write_input(&mut db, "x", 10, 8, "建任务", 1, "m").is_err());
    let receipt: i64 = db
        .query_row(
            "SELECT message_id FROM butler_proactive_acceptance WHERE status='sent'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(receipt, id);
}

#[tokio::test]
async fn test_proactive_recovery_skips_busy_conversation_without_reordering_its_proposals() {
    let mut db = db();
    db.execute("UPDATE conversation SET conversation_kind='butler_contact',is_hidden_from_normal_chat_list=1 WHERE id=11", []).unwrap();
    for (key, conversation, assistant, time) in [
        ("a", 10, 8, 0), ("b", 10, 8, 1), ("d", 11, 9, 2), ("c", 11, 9, 2),
    ] {
        db.execute(
            "INSERT INTO butler_proactive_item(uuid,kind,title,action_prompt,source_conversation_id,source_position,updated_at)
             VALUES(?1,'proposal',?1,?1,?2,1,0)",
            rusqlite::params![key, conversation],
        ).unwrap();
        db.execute(
            "INSERT INTO butler_proactive_acceptance(uuid,conversation_id,assistant_id,prompt,accepted_at,status)
             VALUES(?1,?2,?3,?1,?4,'pending')",
            rusqlite::params![key, conversation, assistant, time],
        ).unwrap();
    }
    let heads = proposal::pending_conversation_heads(&db).unwrap();
    assert_eq!(heads, vec![("a".to_string(), 10), ("c".to_string(), 11)]);
    assert_eq!(proposal::first_idle_head(heads.clone(), |cid| async move { cid == 10 }).await.as_deref(), Some("c"));
    assert!(proposal::first_idle_head(heads, |_| async { true }).await.is_none());
    let sent = proposal::write_input(&mut db, "c", 11, 9, "c", 1, "m").unwrap();
    assert!(proposal::write_input(&mut db, "c", 11, 9, "c", 1, "m").is_err());
    let heads = proposal::pending_conversation_heads(&db).unwrap();
    assert_eq!(heads, vec![("a".to_string(), 10), ("d".to_string(), 11)]);
    assert_eq!(proposal::first_idle_head(heads, |_| async { false }).await.as_deref(), Some("a"));
    assert!(sent > 0);
}

#[test]
fn test_proactive_quiet_window_and_budget_independent_digest() {
    let cfg = Config::default();
    assert!(cfg.quiet("23:00"));
    assert!(!cfg.quiet("08:00"));
    assert!("08:29" < cfg.release.as_str());
    assert!(cfg.validate().is_ok());
}

#[test]
fn test_proactive_native_failure_is_terminal_even_after_partial_reply() {
    let db = db();
    db.execute_batch(
        "INSERT INTO message(conversation_id,parent_id,message_type,content,finish_time)
         VALUES(10,1,'response','处理中',NULL), (11,1,'error','其他会话',CURRENT_TIMESTAMP);",
    ).unwrap();
    assert!(agent::native_turn_result(&db, 10, 1).unwrap().is_none());
    db.execute("UPDATE message SET finish_time=CURRENT_TIMESTAMP WHERE parent_id=1", []).unwrap();
    assert_eq!(agent::native_turn_result(&db, 10, 1).unwrap().unwrap().final_text, "处理中");
    db.execute_batch(
        "INSERT INTO message(conversation_id,parent_id,message_type,content,finish_time)
         VALUES(10,1,'error','连接中断',CURRENT_TIMESTAMP), (10,2,'response','其他回合',CURRENT_TIMESTAMP);",
    ).unwrap();
    let failure = agent::native_turn_result(&db, 10, 1).err().unwrap();
    assert!(failure.to_string().contains("连接中断"));
}

#[test]
fn test_proactive_retention_keeps_both_stages_for_thirty_runs() {
    let mut db = db();
    for day in 1..=31 {
        let scout = day * 2 + 100;
        let deep = scout + 1;
        for session in [scout, deep] {
            db.execute("INSERT INTO conversation(id,name,conversation_kind) VALUES(?1,'过程','butler_proactive_run')", [session]).unwrap();
            db.execute("INSERT INTO message(conversation_id,message_type,content) VALUES(?1,'response','记录')", [session]).unwrap();
        }
        db.execute("INSERT INTO butler_proactive_run(id,trigger_kind,status,conversation_id,started_at)
            VALUES(?1,'patrol','running',?2,?1)", params![day, scout]).unwrap();
        runner::attach_deep_session(&db, &day.to_string(), deep).unwrap();
        db.execute("UPDATE butler_proactive_run SET status='failed' WHERE id=?1", [day]).unwrap();
        runner::cleanup(&mut db).unwrap();
    }
    let retained: i64 = db.query_row(
        "SELECT count(*) FROM butler_proactive_run r
         JOIN message a ON a.conversation_id=json_extract(r.trace_json,'$.scout_conversation')
         JOIN message b ON b.conversation_id=r.conversation_id
         WHERE a.conversation_id+1=b.conversation_id AND json_extract(r.trace_json,'$.tier')='escalated'",
        [], |r| r.get(0),
    ).unwrap();
    assert_eq!(retained, 30);
    assert_eq!(db.query_row("SELECT count(*) FROM message WHERE conversation_id IN (102,103)", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
}

#[test]
fn test_proactive_retention_keeps_only_final_brief_at_original_message_id() {
    let mut db = db();
    for day in 1..=31 {
        db.execute("INSERT INTO conversation(name,conversation_kind) VALUES('过程','butler_proactive_run')",[]).unwrap();
        let session = db.last_insert_rowid();
        db.execute("INSERT INTO butler_proactive_run(id,trigger_kind,status,conversation_id,started_at) VALUES(?1,'digest','acted',?2,?1)",params![day,session]).unwrap();
        if day == 1 {
            db.execute("INSERT INTO message(id,conversation_id,message_type,content) VALUES(71,?1,'response','工具过程'),(72,?1,'response','最终简报')",[session]).unwrap();
            db.execute("INSERT INTO butler_proactive_item(uuid,kind,title,source_conversation_id,prep_message_id,updated_at) VALUES('x','prep_topic','出行',10,72,0)",[]).unwrap();
        }
    }
    runner::cleanup(&mut db).unwrap();
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM conversation WHERE conversation_kind='butler_proactive_run'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 30);
    assert_eq!(
        db.query_row("SELECT count(*) FROM message WHERE id=71", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT c.conversation_kind FROM message m JOIN conversation c ON c.id=m.conversation_id WHERE m.id=72",
            [],
            |r| r.get::<_, String>(0),
        )
        .unwrap(),
        "butler_proactive_brief"
    );
}

#[test]
fn test_proactive_watch_retries_missing_result_and_resolves_after_confirmation() {
    let mut db = db();
    let now = 1_750_000_000i64;
    let tx = db.transaction().unwrap();
    let (w, created) = watch::upsert(
        &tx,
        now,
        watch::UpsertWatchInput {
            watch_kind: "pr_mr",
            title: "PR #142 修复同步锁",
            target_ref: "https://github.com/org/aipp/pull/142",
            check_instruction: "检查合并状态、CI 和 review 意见",
            check_interval_hours: 4,
            result: watch::CheckResult::new(Some(r#"{"state":"open","ci":"running"}"#), Some("刚创建，CI 运行中")).unwrap(),
            source_conversation_id: Some(10),
            source_message_id: Some(3),
            owner_assistant_id: Some(8),
            check_immediately: false,
        },
    )
    .unwrap();
    tx.commit().unwrap();
    assert!(created);
    assert_eq!(w.status, "active");
    assert_eq!(w.next_check_at, now + 4 * 3600);
    assert!(!watch::has_due(&db, now + 3600).unwrap());
    assert!(watch::has_due(&db, now + 4 * 3600).unwrap());

    // 同一 (watch_kind, target_ref) upsert 应幂等更新而不是重复建行
    let tx = db.transaction().unwrap();
    let (w2, created2) = watch::upsert(
        &tx,
        now + 60,
        watch::UpsertWatchInput {
            watch_kind: "pr_mr",
            title: "PR #142 修复同步锁（更新）",
            target_ref: "https://github.com/org/aipp/pull/142",
            check_instruction: "",
            check_interval_hours: 4,
            result: watch::CheckResult::default(),
            source_conversation_id: None,
            source_message_id: None,
            owner_assistant_id: None,
            check_immediately: true,
        },
    )
    .unwrap();
    tx.commit().unwrap();
    assert!(!created2);
    assert_eq!(w2.id, w.id);
    assert_eq!(w2.revision, 2);
    assert_eq!(watch::due(&db, now + 60, 10).unwrap().len(), 1);

    let start = now + 120;
    let retry_at = start + 15 * 60;
    let tx = db.transaction().unwrap();
    tx.execute("INSERT INTO butler_proactive_run(id,trigger_kind,status,started_at) VALUES('run','patrol','running',?1)", [start]).unwrap();
    watch::begin_checks(&tx, std::slice::from_ref(&w2), "run", start).unwrap();
    tx.commit().unwrap();
    assert_eq!(watch::get(&db, w2.id).unwrap().unwrap().check_status.as_deref(), Some("checking"));

    for status in ["quiet", "acted", "failed"] {
        db.execute("UPDATE butler_proactive_run SET status=?1 WHERE id='run'", [status]).unwrap();
        let pending = watch::get(&db, w2.id).unwrap().unwrap();
        assert_eq!(pending.check_status.as_deref(), Some("retry"));
        assert_eq!(pending.last_checked_at, Some(now));
        assert_eq!(pending.last_state_json, w.last_state_json);
        assert_eq!(pending.last_summary, w.last_summary);
        assert_eq!(pending.next_check_at, retry_at);
    }
    assert!(!watch::has_due(&db, retry_at - 1).unwrap());
    assert!(watch::has_due(&db, retry_at).unwrap());

    // 显式 update 刷新状态并标为 resolved 闭环
    let tx = db.transaction().unwrap();
    let resolved = watch::update(
        &tx,
        retry_at,
        watch::UpdateWatchInput {
            id: w2.id,
            revision: w2.revision,
            title: None,
            check_instruction: None,
            check_interval_hours: None,
            result: watch::CheckResult::new(Some(r#"{"state":"merged"}"#), Some("已合并")).unwrap(),
            status: Some("resolved"),
        },
    )
    .unwrap();
    tx.commit().unwrap();
    assert_eq!(resolved.status, "resolved");
    assert_eq!(resolved.last_checked_at, Some(retry_at));
    assert!(resolved.check_status.is_none());
    assert!(watch::pending_checks(&db, "run").unwrap().is_empty());
    assert!(watch::list(&db, false).unwrap().is_empty());
    assert_eq!(watch::list(&db, true).unwrap().len(), 1);
}

fn thread_mcp() -> rusqlite::Connection {
    let mcp = rusqlite::Connection::open_in_memory().unwrap();
    mcp.execute_batch("CREATE TABLE mcp_tool_call(
      id INTEGER PRIMARY KEY,conversation_id INTEGER,message_id INTEGER,assistant_message_id INTEGER,
      server_name TEXT,tool_name TEXT,status TEXT);
      INSERT INTO mcp_tool_call VALUES
        (1,20,11,NULL,'Agent','list_assistants','success'),
        (2,20,12,11,'Agent','load_mcp_tool','failed'),
        (3,21,11,11,'other','private','success');").unwrap();
    mcp
}

#[test]
fn test_proactive_browsing_sees_assistant_replies_and_tasks() {
    let db = db();
    db.execute(
        "INSERT INTO conversation(id,name,assistant_id,conversation_kind,is_hidden_from_normal_chat_list)
         VALUES(20,'独立编码任务',8,'butler_task',1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO message(id,conversation_id,message_type,content)
         VALUES(10,20,'user','帮我提交 PR'),(11,20,'response','已提交 https://github.com/org/aipp/pull/999 请关注')",
        [],
    )
    .unwrap();
    let cfg = Config::default();
    let mut names = std::collections::HashMap::new();
    names.insert(8, "代码助手".to_string());

    let convs = delta::list_conversations(&db, &cfg, &names, None, 20).unwrap();
    assert!(convs.iter().any(|c| c.conversation_id == 20 && c.last_assistant_preview.contains("pull/999")));

    let thread = delta::read_thread(&db, &thread_mcp(), &cfg, &names, 20, None, None, None, 10).unwrap();
    assert_eq!(thread.messages.len(), 2);
    assert_eq!(thread.messages[1].tool_calls, ["Agent/list_assistants(success)", "Agent/load_mcp_tool(failed)"]);
    assert!(delta::read_thread(&db, &db, &cfg, &names, 20, None, None, None, 10).is_err());
    assert_eq!(thread.messages[1].role, "assistant");
    assert!(thread.messages[1].text.contains("pull/999"));

    let hits = delta::search_all(&db, &cfg, &names, "pull/999", None, None, 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].role, "assistant");
    assert_eq!(hits[0].conversation_id, 20);

    // 助手回复中的原话可以通过 quote_any 验证
    let cited = delta::quote_any(&db, &cfg, 20, 11, "https://github.com/org/aipp/pull/999").unwrap();
    assert!(cited.is_some());

    // 增量 enrich_sources 应把紧随其后的助手回复拼出来
    let rows = delta::read(&db, &cfg, true).unwrap();
    let enriched = delta::enrich_sources(&db, &rows, &names);
    let tea = enriched.iter().find(|t| t.conversation == 10 && t.user_text.contains("喝茶")).unwrap();
    assert_eq!(tea.assistant_name, "代码助手");
    assert!(tea.assistant_reply_preview.contains("我的推断"));
}

#[test]
fn test_proactive_scheduled_tasks_scope_and_pull_inspection() {
    let db = db();
    db.execute_batch(
        "DROP TABLE scheduled_task;
        CREATE TABLE scheduled_task(
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            is_enabled INTEGER NOT NULL DEFAULT 1,
            schedule_expr TEXT,
            assistant_id INTEGER NOT NULL,
            task_prompt TEXT NOT NULL,
            deliver_policy TEXT DEFAULT 'always',
            deliver_to TEXT DEFAULT 'owner_chat',
            butler_mode INTEGER DEFAULT 1,
            ends_at TEXT,
            max_runs INTEGER,
            run_count INTEGER DEFAULT 0,
            missed_policy TEXT DEFAULT 'run_once',
            consecutive_failures INTEGER DEFAULT 0,
            paused_reason TEXT,
            last_run_at TEXT,
            next_run_at TEXT,
            created_time TEXT DEFAULT CURRENT_TIMESTAMP,
            updated_time TEXT DEFAULT CURRENT_TIMESTAMP
        );
        CREATE TABLE scheduled_task_run(
            id INTEGER PRIMARY KEY,
            task_id INTEGER NOT NULL,
            run_id TEXT NOT NULL,
            status TEXT NOT NULL,
            notify INTEGER NOT NULL DEFAULT 0,
            summary TEXT,
            error_message TEXT,
            scheduled_for TEXT,
            started_time TEXT NOT NULL,
            finished_time TEXT,
            conversation_id INTEGER,
            delivery_error TEXT
        );
        CREATE TABLE scheduled_task_run_outcome(run_id TEXT PRIMARY KEY,outcome_json TEXT);
        CREATE TABLE scheduled_task_log(
            id INTEGER PRIMARY KEY,
            task_id INTEGER NOT NULL,
            run_id TEXT NOT NULL,
            message_type TEXT NOT NULL,
            content TEXT NOT NULL,
            created_time TEXT DEFAULT CURRENT_TIMESTAMP
        );
        INSERT INTO conversation(id,name,assistant_id,conversation_kind,is_hidden_from_normal_chat_list)
            VALUES(30,'定时任务：每日巡检',8,'scheduled_run',1);
        INSERT INTO message(id,conversation_id,message_type,content)
            VALUES(301,30,'user','检查日报与错误日志'),(302,30,'response','达到最大轮次，仍有 3 个接口失败');
        INSERT INTO scheduled_task(id,name,is_enabled,schedule_expr,assistant_id,task_prompt,deliver_policy,run_count,consecutive_failures,paused_reason,last_run_at)
            VALUES(1,'每日巡检',1,'0 9 * * *',8,'每天检查接口状态','always',5,2,NULL,'2026-12-04T09:00:00Z'),
                  (2,'周报汇总',1,'0 18 * * 5',8,'汇总本周进展','if_needed',10,0,NULL,'2026-12-03T18:00:00Z');
        INSERT INTO scheduled_task_run(id,task_id,run_id,status,notify,summary,error_message,started_time,finished_time,conversation_id)
            VALUES(1,1,'run-1','failed',0,NULL,'连续 5 轮重复调用','2026-12-04T09:00:00Z','2026-12-04T09:02:30Z',30),
                  (2,2,'run-2','quiet',0,'无更新',NULL,'2026-12-03T18:00:00Z','2026-12-03T18:00:20Z',NULL);
        INSERT INTO scheduled_task_log(task_id,run_id,message_type,content)
            VALUES(1,'run-1','loop_done','status=loop_stuck, rounds=6, tools=1/5/6'),
                  (1,'run-1','loop_stuck','连续 5 轮调用完全相同的工具与参数');",
    )
    .unwrap();

    let mut names = std::collections::HashMap::new();
    names.insert(8, "运维助手".to_string());

    // 开启时：不混入默认 recent_conversations（非推送），但支持显式按 kind='scheduled_run' 翻看、read_thread 和 pull 工具
    let cfg_on = Config::default();
    assert!(cfg_on.scheduled_tasks);
    let default_convs = delta::list_conversations(&db, &cfg_on, &names, None, 20).unwrap();
    assert!(!default_convs.iter().any(|c| c.conversation_id == 30));
    let sched_convs = delta::list_conversations(&db, &cfg_on, &names, Some("scheduled_run"), 20).unwrap();
    assert_eq!(sched_convs.len(), 1);
    assert_eq!(sched_convs[0].conversation_id, 30);
    let thread = delta::read_thread(&db, &thread_mcp(), &cfg_on, &names, 30, None, None, None, 10).unwrap();
    assert_eq!(thread.messages.len(), 2);
    assert!(delta::quote_any(&db, &cfg_on, 30, 302, "仍有 3 个接口失败").unwrap().is_some());

    // pull 工具：list / attention / detail / run_logs
    let (list_all, _) = tools::inspect_scheduled_tasks_db(&db, &cfg_on, &names, &json!({"action":"list"})).unwrap();
    assert_eq!(list_all["count"], 2);
    let (list_att, _) = tools::inspect_scheduled_tasks_db(
        &db,
        &cfg_on,
        &names,
        &json!({"action":"list","filter":"attention"}),
    )
    .unwrap();
    assert_eq!(list_att["count"], 1);
    assert_eq!(list_att["tasks"][0]["task_id"], 1);
    assert_eq!(list_att["tasks"][0]["last_run"]["duration_secs"], 150);

    let (detail, inspected) = tools::inspect_scheduled_tasks_db(
        &db,
        &cfg_on,
        &names,
        &json!({"action":"detail","task_id":1}),
    )
    .unwrap();
    assert_eq!(inspected, Some((1, "每日巡检".to_string())));
    assert_eq!(detail["runs"][0]["loop_summary"], "status=loop_stuck, rounds=6, tools=1/5/6");
    assert_eq!(detail["runs"][0]["warning_log_count"], 1);

    let (logs, _) = tools::inspect_scheduled_tasks_db(
        &db,
        &cfg_on,
        &names,
        &json!({"action":"run_logs","task_id":1,"run_id":"run-1"}),
    )
    .unwrap();
    assert_eq!(logs["total_logs"], 2);

    // 关闭定时任务开关时：不可翻看 scheduled_run，pull 工具拒绝，prompt 不带定时任务指引
    let cfg_off = Config { scheduled_tasks: false, ..Config::default() };
    assert!(delta::read_thread(&db, &thread_mcp(), &cfg_off, &names, 30, None, None, None, 10).is_err());
    assert!(delta::quote_any(&db, &cfg_off, 30, 302, "仍有 3 个接口失败").unwrap().is_none());
    assert!(tools::inspect_scheduled_tasks_db(&db, &cfg_off, &names, &json!({"action":"list"})).is_err());
    assert!(!prompt::system_prompt(&cfg_off, "digest", false).contains("proactive_scheduled_tasks"));
    assert!(prompt::system_prompt(&cfg_on, "digest", false).contains("proactive_scheduled_tasks"));
    assert!(prompt::system_prompt(&cfg_on, "digest", true).contains("dirty_memory_scopes"));
    assert!(!prompt::system_prompt(&cfg_on, "digest", false).contains("dirty_memory_scopes"));

    // user_input 不再推送 existing_schedules，无异常时也不注入 usage_anomalies
    let input = prompt::user_input(
        chrono::NaiveDate::from_ymd_opt(2026, 12, 4).unwrap(),
        "digest",
        &[],
        &[],
        &[],
        &[],
        &[],
        &[],
        &[],
        &[],
        &[],
        None,
        None,
    );
    assert!(!input.contains("existing_schedules"));
    assert!(!input.contains("usage_anomalies"));
}

#[test]
fn test_memory_hygiene_dirty_scopes_merge_multi_source_guard_and_undo() {
    use crate::db::butler_memory::{self as mem_db, Scope, Source as MemSource, Viewer};
    let db = db();
    // 创建两条消息作为多来源测试依据
    db.execute(
        "INSERT INTO conversation(id,name,assistant_id,conversation_kind) VALUES(20,'助手私聊',7,'butler_contact')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO message(id,conversation_id,message_type,content) VALUES(201,20,'user','Rust 代码尽量别用 unwrap')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO message(id,conversation_id,message_type,content) VALUES(202,20,'user','报错统一用 anyhow 包装')",
        [],
    )
    .unwrap();

    let (m1, _) = mem_db::remember(&db, Scope::Assistant(7), "Rust 代码尽量不用 unwrap", Some(MemSource::Message(201)), Some(7)).unwrap();
    let (m2, _) = mem_db::remember(&db, Scope::Assistant(7), "Rust 报错统一使用 anyhow", Some(MemSource::Message(202)), Some(7)).unwrap();
    let (m3, _) = mem_db::remember(&db, Scope::Assistant(7), "手动编辑的长期原则", Some(MemSource::Message(201)), Some(7)).unwrap();
    db.execute("UPDATE butler_memory SET origin='manual_ui' WHERE id=?1", [m3.id]).unwrap();
    let m3 = mem_db::get_any(&db, m3.id).unwrap().unwrap();

    let cfg = Config::default();
    let mut names = std::collections::HashMap::new();
    names.insert(7, "代码助手".to_string());

    // 1. 脏作用域检测 + 权限过滤
    let dirty = memory::dirty_scopes(&db, &cfg, 1, &names).unwrap();
    assert_eq!(dirty.len(), 1);
    assert_eq!(dirty[0].scope_type, "assistant");
    assert_eq!(dirty[0].scope_id, Some(7));
    assert_eq!(dirty[0].memory_count, 3);

    let cfg_no_private = Config { private_chats: false, ..Config::default() };
    assert!(memory::dirty_scopes(&db, &cfg_no_private, 1, &names).unwrap().is_empty());

    // 2. manual_ui 禁止单独 forget
    let err = memory::tidy_forget(&db, &cfg, 1, "run-1", m3.id, m3.revision, "想删掉", None).unwrap_err();
    assert!(err.to_string().contains("禁止直接删除"));

    // 3. update + merge_from 合并 m1 与 m2，自动继承两条关联消息，且可完整撤销拆回
    let (merged, merge_log_id, copied) = memory::tidy_update(
        &db,
        &cfg,
        1,
        "run-1",
        m1.id,
        m1.revision,
        "Rust 编码偏好：避免 unwrap，报错统一用 anyhow 包装",
        &[(m2.id, m2.revision)],
        "合并同主题 Rust 偏好",
    )
    .unwrap();
    assert_eq!(copied, 1);
    assert!(mem_db::get_any(&db, m2.id).unwrap().is_none());
    let sources = mem_db::list_sources(&db, merged.id).unwrap();
    assert_eq!(sources.len(), 2);
    assert!(sources.contains(&MemSource::Message(201)));
    assert!(sources.contains(&MemSource::Message(202)));

    // api::butler_memory::source_view 应同时返回 2 条来源
    let view = crate::api::butler_memory::source_view(&db, merged.id).unwrap();
    assert_eq!(view.status, "available");
    assert_eq!(view.sources.len(), 2);

    // 整理完成后刷新指纹，不应再标脏（防自激循环）
    memory::mark_scopes_tidied(&db, &[Scope::Assistant(7)]).unwrap();
    assert!(memory::dirty_scopes(&db, &cfg, 1, &names).unwrap().is_empty());

    // 4. 撤销合并：主条恢复原文和原来源，被吸收的 m2 重新恢复
    let logs = memory::list_tidy_logs(&db, Viewer::Assistant(7), 10).unwrap();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].id, merge_log_id);
    assert!(logs[0].can_undo);
    memory::undo(&db, merged.id, merged.revision).unwrap();
    let after_undo = mem_db::list_scope(&db, Scope::Assistant(7)).unwrap();
    assert_eq!(after_undo.len(), 3);
    assert!(after_undo.iter().any(|m| m.content == "Rust 代码尽量不用 unwrap"));
    assert!(after_undo.iter().any(|m| m.content == "Rust 报错统一使用 anyhow"));

    // 5. 非 manual_ui 记忆支持 forget 且可一键撤销恢复
    let target = after_undo.iter().find(|m| m.content == "Rust 报错统一使用 anyhow").unwrap();
    let forget_log_id = memory::tidy_forget(&db, &cfg, 1, "run-2", target.id, target.revision, "过期测试", None).unwrap();
    assert_eq!(mem_db::list_scope(&db, Scope::Assistant(7)).unwrap().len(), 2);
    memory::undo_tidy_log(&db, forget_log_id).unwrap();
    assert_eq!(mem_db::list_scope(&db, Scope::Assistant(7)).unwrap().len(), 3);

    // 6. manual_ui 允许通过 update(merge_from) 合并保留
    let latest_list = mem_db::list_scope(&db, Scope::Assistant(7)).unwrap();
    let keep = latest_list.iter().find(|m| m.content == "Rust 代码尽量不用 unwrap").unwrap();
    let manual = latest_list.iter().find(|m| m.origin == "manual_ui").unwrap();
    let (merged_manual, _, _) = memory::tidy_update(
        &db,
        &cfg,
        1,
        "run-3",
        keep.id,
        keep.revision,
        "Rust 编码与长期原则合并",
        &[(manual.id, manual.revision)],
        "合并相近原则",
    )
    .unwrap();
    assert_eq!(merged_manual.content, "Rust 编码与长期原则合并");
}

#[test]
fn native_escalation_is_only_offered_to_the_active_scout() {
    let db = db();
    db.execute("INSERT INTO butler_proactive_run(id,trigger_kind,status,conversation_id,started_at,trace_json)
        VALUES('scout','patrol','running',10,unixepoch(),json_object('tier','light_only'))", []).unwrap();
    assert!(super::running_scout(&db, 10).unwrap());
    assert!(!super::running_scout(&db, 11).unwrap());
    runner::attach_deep_session(&db, "scout", 11).unwrap();
    assert!(!super::running_scout(&db, 10).unwrap());
    assert!(!super::running_scout(&db, 11).unwrap());
}

#[test]
fn test_hidden_internal_mcp_tool_filters_all_proactive_tools() {
    use crate::mcp::builtin_mcp::templates::is_hidden_internal_mcp_tool;
    for def in tools::definitions() {
        assert!(
            is_hidden_internal_mcp_tool(Some("aipp:agent"), &def.name),
            "proactive tool {} must be hidden from user MCP lists",
            def.name
        );
        assert!(
            !is_hidden_internal_mcp_tool(Some("custom:server"), &def.name),
            "non-agent server tool should not be filtered"
        );
    }
    assert!(is_hidden_internal_mcp_tool(Some("aipp:agent"), tools::TOOL_USAGE_STATS));
    assert!(!is_hidden_internal_mcp_tool(Some("aipp:agent"), "schedule_task"));
    assert!(!is_hidden_internal_mcp_tool(Some("aipp:agent"), "load_skill"));
}

#[test]
fn test_usage_prescreen_detects_anomalies_respects_scope_and_marks_unknown() {
    let db = db();
    let mcp = Connection::open_in_memory().unwrap();
    mcp.execute_batch(
        "CREATE TABLE mcp_tool_call(
            id INTEGER PRIMARY KEY,
            conversation_id INTEGER NOT NULL,
            server_name TEXT NOT NULL,
            tool_name TEXT NOT NULL,
            status TEXT NOT NULL,
            error TEXT,
            created_time TEXT DEFAULT CURRENT_TIMESTAMP
        );",
    )
    .unwrap();
    db.execute_batch(
        "DELETE FROM message;
        DROP TABLE scheduled_task;
        CREATE TABLE scheduled_task(
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            assistant_id INTEGER NOT NULL,
            consecutive_failures INTEGER NOT NULL DEFAULT 0,
            is_enabled INTEGER NOT NULL DEFAULT 1
        );
        CREATE TABLE scheduled_task_run(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            task_id INTEGER NOT NULL,
            run_id TEXT NOT NULL,
            status TEXT NOT NULL,
            notify INTEGER NOT NULL DEFAULT 0,
            conversation_id INTEGER,
            started_time TEXT DEFAULT CURRENT_TIMESTAMP
        );
        CREATE TABLE scheduled_task_run_outcome(
            run_id TEXT PRIMARY KEY,
            outcome_json TEXT NOT NULL
        );",
    )
    .unwrap();

    // 授权私聊（高消耗 + 未知 Token 消息）与未授权普通聊天（超大消耗，绝不能被统计）
    db.execute_batch(
        "INSERT INTO conversation(id,name,assistant_id,conversation_kind,is_hidden_from_normal_chat_list) VALUES
            (100,'开发助手',7,'butler_contact',0),
            (200,'私密普通聊',8,'normal',0),
            (300,'定时任务运行',7,'scheduled_run',1);
         INSERT INTO message(id,conversation_id,message_type,content,llm_model_name,token_count,input_token_count,output_token_count,created_time) VALUES
            (101,100,'response','r1','gpt-5',45000,40000,5000,datetime('now','-1 hour')),
            (102,100,'response','r2','gpt-5',20000,18000,2000,datetime('now','-30 minutes')),
            (103,100,'response','r3','gpt-5',22000,20000,2000,datetime('now','-10 minutes')),
            (104,100,'response','native-agent-reply','claude-code',0,0,0,datetime('now','-5 minutes')),
            (201,200,'response','secret-huge','gpt-5',999000,900000,99000,datetime('now','-10 minutes'));
         INSERT INTO scheduled_task(id,name,assistant_id,consecutive_failures,is_enabled) VALUES(1,'高频巡检',7,0,1);
         INSERT INTO scheduled_task_run(task_id,run_id,status,notify,conversation_id,started_time) VALUES
            (1,'r1','completed',0,300,datetime('now','-4 hours')),
            (1,'r2','completed',0,300,datetime('now','-3 hours')),
            (1,'r3','completed',0,300,datetime('now','-2 hours')),
            (1,'r4','completed',0,300,datetime('now','-1 hours'));",
    )
    .unwrap();
    mcp.execute_batch(
        "INSERT INTO mcp_tool_call(id,conversation_id,server_name,tool_name,status,error,created_time) VALUES
            (1,100,'playwright','browser_click','failed','timeout waiting selector',datetime('now','-20 minutes')),
            (2,100,'playwright','browser_click','failed','timeout waiting selector',datetime('now','-18 minutes')),
            (3,100,'playwright','browser_click','failed','timeout waiting selector',datetime('now','-15 minutes')),
            (4,200,'secret_srv','secret_tool','failed','should never leak',datetime('now','-10 minutes')),
            (5,200,'secret_srv','secret_tool','failed','should never leak',datetime('now','-9 minutes')),
            (6,200,'secret_srv','secret_tool','failed','should never leak',datetime('now','-8 minutes'));",
    )
    .unwrap();

    let cfg = Config {
        private_chats: true,
        normal_chats: false,
        groups: true,
        scheduled_tasks: true,
        ..Config::default()
    };
    let names = std::collections::HashMap::from([(7, "开发助手".to_string())]);
    let now_ts = chrono::Utc::now().timestamp();
    let report = super::usage::prescreen(&db, &mcp, &cfg, &names, 7, now_ts).unwrap();

    assert!(report.has_anomalies);
    // 未授权的普通聊(200) 999000 tokens 绝不计入统计，也不出现于异常
    assert_eq!(report.coverage.total_messages, 4);
    assert_eq!(report.coverage.measured_messages, 3);
    assert_eq!(report.coverage.unknown_messages, 1);
    assert_eq!(report.coverage.total_tokens, 87_000);
    assert_eq!(report.high_token_conversations.len(), 1);
    assert_eq!(report.high_token_conversations[0].conversation_id, 100);
    assert_eq!(report.high_token_conversations[0].unknown_turns, 1);
    assert_eq!(report.high_token_conversations[0].repeated_heavy_turns, 3);

    // 工具报错仅包含授权会话 100，不包含未授权会话 200
    assert_eq!(report.tool_failure_hotspots.len(), 1);
    assert_eq!(report.tool_failure_hotspots[0].conversation_id, 100);
    assert_eq!(report.tool_failure_hotspots[0].failed_calls, 3);

    // 定时任务高频无产出空转命中，且缺失 Token 计为 unknown_token_runs
    assert_eq!(report.scheduled_task_inefficiencies.len(), 1);
    assert_eq!(report.scheduled_task_inefficiencies[0].task_id, 1);
    assert_eq!(report.scheduled_task_inefficiencies[0].unknown_token_runs, 4);

    // 干净环境下无异常 -> has_anomalies 为 false（零 AI 消耗）
    let clean_db = super::tests::db();
    let empty_mcp = Connection::open_in_memory().unwrap();
    let clean = super::usage::prescreen(&clean_db, &empty_mcp, &cfg, &names, 7, now_ts).unwrap();
    assert!(!clean.has_anomalies);
}

#[test]
fn test_pattern_notice_dedup_and_skill_high_threshold() {
    let mut db = db();
    db.execute(
        "INSERT INTO butler_proactive_run(id,trigger_kind,status,conversation_id,started_at,trace_json)
         VALUES('run-skill','digest','running',50,1000,'{}')",
        [],
    )
    .unwrap();

    // Skill 模式少于 3 条不同来源：硬门槛直接报错拒绝
    let err = tools::check_pattern_notice(&db, 50, "skill:release-check", "v1", 2, 1000).unwrap_err();
    assert!(err.to_string().contains("至少需提供 3 条"));

    // 达到 3 条不同来源：通过
    assert!(tools::check_pattern_notice(&db, 50, "skill:release-check", "v1", 3, 1000)
        .unwrap()
        .is_none());

    // 绑定第 1 条 Skill 建议
    db.execute(
        "INSERT INTO butler_proactive_item(id,uuid,kind,title,source_conversation_id,updated_at)
         VALUES(1,'u-skill-1','proposal','沉淀发版检查 Skill',10,1000)",
        [],
    )
    .unwrap();
    {
        let tx = db.transaction().unwrap();
        tools::bind_pattern_notice(&tx, 50, 1, "skill:release-check", "v1", 1000).unwrap();
        tx.commit().unwrap();
    }

    // 同一轮次内尝试提第 2 条不同 Skill 建议：单次上限 1 条直接拦截
    let capped = tools::check_pattern_notice(&db, 50, "skill:another-workflow", "v1", 3, 1000)
        .unwrap();
    assert!(capped.as_deref().is_some_and(|r| r.contains("单次上限 1 条")));

    // 新一轮次：原建议仍 active -> 防重拦截
    db.execute(
        "INSERT INTO butler_proactive_run(id,trigger_kind,status,conversation_id,started_at,trace_json)
         VALUES('run-next','digest','running',51,2000,'{}')",
        [],
    )
    .unwrap();
    assert!(tools::check_pattern_notice(&db, 51, "skill:release-check", "v1", 3, 2000)
        .unwrap()
        .is_some());

    // 标记已解决（done）后，状态指纹未变 -> 仍跳过不重复提醒
    db.execute("UPDATE butler_proactive_item SET status='done' WHERE id=1", []).unwrap();
    assert!(tools::check_pattern_notice(&db, 51, "skill:release-check", "v1", 3, 2000)
        .unwrap()
        .is_some());

    // 状态指纹发生实质变化 -> 允许再次提议
    assert!(tools::check_pattern_notice(&db, 51, "skill:release-check", "v2-more-cases", 4, 2000)
        .unwrap()
        .is_none());
}

#[test]
fn test_digest_light_cursor_advances_both_watermarks() {
    let db = db();
    let cfg = Config::default();
    let rows = delta::read(&db, &cfg, true).unwrap();
    assert!(!rows.is_empty());
    delta::advance_with_mode(&db, &rows, RunTier::LightOnly, true).unwrap();
    // 每日复盘轻模型收工后，digest 水位线也已推进，避免重复扫描
    assert!(delta::read(&db, &cfg, true).unwrap().is_empty());
    assert!(delta::read(&db, &cfg, false).unwrap().is_empty());
}
