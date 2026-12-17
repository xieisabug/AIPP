use super::*;
use crate::proactive::tests::db;
use crate::proactive::watch;

#[test]
fn test_proactive_overnight_watch_rechecks_both_proposal_and_notice_before_delivery() {
    let mut db = db();
    db.execute_batch(
        "INSERT INTO butler_proactive_watch(uuid,watch_kind,title,target_ref,next_check_at,last_summary,created_at,updated_at)
            VALUES('watch','project','视频返工','project',unixepoch()+3600,'旧成片 104.4 秒',0,0);
         INSERT INTO butler_proactive_item(id,uuid,kind,title,detail,source_conversation_id,updated_at)
            VALUES(1,'a','proposal','重新导出','昨晚导出中断，仍需修订。',10,0),
                  (2,'b','prep_topic','尚未导出','',10,0),
                  (3,'c','open_loop','发布前核对封面','',10,0);
         INSERT INTO butler_proactive_delivery_queue(item_id,occurrence_key,stage,occurrence,morning,deliver_after,researched)
            SELECT id,uuid,'due','2026-12-16',1,1,1 FROM butler_proactive_item;"
    ).unwrap();
    let tx = db.transaction().unwrap();
    let original = watch::get(&tx, 1).unwrap().unwrap();
    for queue in 1..=3 {
        watch::bind_notice(&tx, queue, &original).unwrap();
    }
    tx.commit().unwrap();
    db.execute("UPDATE butler_proactive_watch SET revision=revision+1,check_interval_hours=2", []).unwrap();
    cancel_stale_notices(&db).unwrap();
    let batch = due(&db, 2).unwrap();
    assert_eq!(batch.len(), 3);
    assert!(direct_summary(&batch).contains("昨晚导出中断"));
    assert_eq!(batch[0].card(false)["includes_reason"], true);
    assert_eq!(batch[0].card(true)["includes_reason"], false);

    // 投递选中后才收到更新，也不能写入旧建议。持续关注的项目本身仍然活跃。
    let tx = db.transaction().unwrap();
    tx.execute("UPDATE butler_proactive_watch SET last_summary='横竖屏均已交付，91.904 秒'", []).unwrap();
    let updated = watch::get(&tx, 1).unwrap().unwrap();
    assert_eq!(updated.pending_notices.len(), 3);
    watch::confirm_notices(&tx, &updated, &[serde_json::json!(999), serde_json::json!(3)]).unwrap();
    tx.commit().unwrap();
    let cfg = Config { quiet_start: "00:00".into(), quiet_end: "00:00".into(), ..Config::default() };
    assert!(publish(&mut db, 10, &batch, "旧建议", None, &cfg, Local::now().date_naive()).is_err());
    cancel_stale_notices(&db).unwrap();
    let current = due(&db, 2).unwrap();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].item, 3);
    assert_eq!(db.query_row("SELECT count(*) FROM butler_proactive_item WHERE status='active'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    db.execute("DELETE FROM butler_proactive_watch", []).unwrap();
    cancel_stale_notices(&db).unwrap();
    assert!(due(&db, 2).unwrap().is_empty());
}

#[test]
fn test_proactive_due_watch_waits_for_recheck_without_blocking_another_occurrence() {
    let mut db = db();
    let now = Local::now();
    let cfg = Config { quiet_start: "00:00".into(), quiet_end: "00:00".into(), ..Config::default() };
    db.execute_batch(
        "INSERT INTO butler_proactive_watch(uuid,watch_kind,title,target_ref,next_check_at,created_at,updated_at)
             VALUES('w','project','项目','project',unixepoch()+3600,0,0);
         INSERT INTO butler_proactive_item(id,uuid,kind,title,source_conversation_id,updated_at)
             VALUES(5,'trip','prep_topic','出差',10,0);
         INSERT INTO butler_proactive_delivery_queue(id,item_id,occurrence_key,stage,occurrence,deliver_after,researched)
             VALUES(21,5,'first','prepare','2026-12-17',0,1),(22,5,'second','due','2026-12-17',0,1);"
    ).unwrap();
    let tx = db.transaction().unwrap();
    let w = watch::get(&tx, 1).unwrap().unwrap();
    watch::bind_notice(&tx, 21, &w).unwrap();
    tx.commit().unwrap();
    let batch = due(&db, now.timestamp()).unwrap();
    assert_eq!(batch.len(), 2);
    db.execute("UPDATE butler_proactive_watch SET next_check_at=0", []).unwrap();
    assert!(publish(&mut db, 10, &batch, "复核前生成的内容", None, &cfg, now.date_naive()).is_err());
    let ready = |db: &Connection| due(db, now.timestamp()).unwrap().iter().map(|r| r.queue).collect::<Vec<_>>();
    assert_eq!(ready(&db), [22]);
    db.execute("UPDATE butler_proactive_watch SET next_check_at=unixepoch()+900,pending_check_run='retry'", []).unwrap();
    assert_eq!(ready(&db), [22]);
    db.execute("UPDATE butler_proactive_watch SET pending_check_run=NULL", []).unwrap();
    assert_eq!(ready(&db), [21,22]);
    db.execute("UPDATE butler_proactive_watch SET last_summary='准备工作已完成'", []).unwrap();
    cancel_stale_notices(&db).unwrap();
    assert_eq!(ready(&db), [22]);
}

#[test]
fn test_proactive_last_supported_lunar_year_still_delivers() {
    let db = db();
    let date = crate::proactive::lunar::anniversary(2100, 12, false, 30).unwrap();
    db.execute("INSERT INTO butler_proactive_item(uuid,kind,title,source_conversation_id,event_date,yearly,calendar_type,next_check_at,updated_at)
        VALUES('last','milestone','纪念日',10,'12-30',1,'lunar',?1,0)",[date.to_string()]).unwrap();
    let now = date.and_hms_opt(12, 0, 0).unwrap().and_local_timezone(Local).earliest().unwrap();
    schedule(&db, now, &Config::default()).unwrap();
    assert_eq!(
        db.query_row("SELECT stage FROM butler_proactive_delivery_queue", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "due"
    );
    assert!(db
        .query_row("SELECT next_check_at FROM butler_proactive_item", [], |r| r
            .get::<_, Option<String>>(0))
        .unwrap()
        .is_none());
}

#[test]
fn test_proactive_daily_budget_keeps_one_independent_blessing() {
    let db = db();
    let today = Local::now().date_naive();
    for _ in 0..3 {
        db.execute("INSERT INTO message(message_type,metadata_json) VALUES('response',json_object('origin','butler_proactive','blessing',0))",[]).unwrap();
    }
    assert!(!within_budget(&db, today, 3, false).unwrap());
    assert!(within_budget(&db, today, 3, true).unwrap());
    db.execute("INSERT INTO message(message_type,metadata_json) VALUES('response',json_object('origin','butler_proactive','blessing',1))",[]).unwrap();
    assert!(!within_budget(&db, today, 3, true).unwrap());
}
use chrono::TimeZone;

#[test]
fn test_proactive_night_queue_keeps_separate_annual_stages() {
    let db = db();
    let config = Config::default();
    db.execute_batch("INSERT INTO butler_proactive_item(uuid,kind,title,source_conversation_id,event_date,yearly,lead_days,next_check_at,updated_at)
        VALUES('x','milestone','生日',10,'11-25',1,2,'2026-11-23',0);").unwrap();
    let night = Local.with_ymd_and_hms(2026, 11, 23, 23, 10, 0).earliest().unwrap();
    schedule(&db, night, &config).unwrap();
    schedule(&db, night, &config).unwrap();
    let release = Local.with_ymd_and_hms(2026, 11, 24, 8, 30, 0).earliest().unwrap();
    let after: i64 = db
        .query_row(
            "SELECT deliver_after FROM butler_proactive_delivery_queue WHERE stage='prepare'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(after, release.timestamp());
    schedule(&db, night + Duration::days(2), &config).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM butler_proactive_delivery_queue", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        db.query_row("SELECT next_check_at FROM butler_proactive_item", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "2027-11-23"
    );
}

#[test]
fn test_proactive_overnight_brief_is_available_at_its_first_delivery_window() {
    let db = db();
    let cfg = Config::default();
    let night = Local.with_ymd_and_hms(2026, 11, 23, 23, 0, 0).earliest().unwrap();
    let release = Local.with_ymd_and_hms(2026, 11, 24, 8, 30, 0).earliest().unwrap();
    db.execute_batch(
        "INSERT INTO butler_proactive_item(uuid,kind,title,source_conversation_id,event_date,next_check_at,updated_at)
         VALUES('brief','prep_topic','即时简报',10,NULL,'2026-11-23',0),
               ('legacy','prep_topic','旧版简报',10,'2026-11-23','2026-11-23',0),
               ('birthday','milestone','当天祝福',10,'2026-11-23','2026-11-23',0);",
    ).unwrap();
    schedule(&db, night, &cfg).unwrap();
    db.execute("UPDATE butler_proactive_delivery_queue SET researched=1", []).unwrap();

    // 另一事项白天已经排队，直到夜里才生成简报。
    db.execute_batch(
        "INSERT INTO butler_proactive_item(uuid,kind,title,source_conversation_id,event_date,next_check_at,updated_at)
         VALUES('updated','prep_topic','补齐的简报',10,'2026-11-23','2026-11-23',0);",
    ).unwrap();
    let item = db.last_insert_rowid();
    schedule(&db, night - Duration::hours(5), &cfg).unwrap();
    assert!(update_pending_reminder(&db, item, None, night.date_naive(), "准备完成", release.timestamp(), true).unwrap().is_some());

    cancel_expired(&db, release.date_naive()).unwrap();
    assert!(due(&db, release.timestamp() - 1).unwrap().is_empty());
    let titles = |at| due(&db, at).unwrap().into_iter().map(|r| r.title).collect::<Vec<_>>();
    assert_eq!(titles(release.timestamp()), ["即时简报", "旧版简报", "补齐的简报"]);

    let next_day = release + Duration::days(1);
    cancel_expired(&db, next_day.date_naive()).unwrap();
    assert_eq!(titles(next_day.timestamp()), ["即时简报"]);
}

#[test]
fn test_proactive_dated_reminder_delivers_during_new_private_and_group_chat() {
    let mut db = db();
    let now = Local::now();
    let cfg = Config { quiet_start: "00:00".into(), quiet_end: "00:00".into(), ..Config::default() };
    db.execute(
        "INSERT INTO butler_proactive_item(uuid,kind,title,source_conversation_id,event_date,next_check_at,updated_at)
         VALUES('trip','prep_topic','行程简报',10,?1,?1,0)",
        [now.date_naive().to_string()],
    ).unwrap();
    schedule(&db, now, &cfg).unwrap();
    assert!(due(&db, now.timestamp()).unwrap().is_empty());
    db.execute("UPDATE butler_proactive_delivery_queue SET researched=1", []).unwrap();
    db.execute("INSERT INTO butler_chat_group_message(group_id,seq,kind,body) VALUES(12,2,'message','午饭吃什么？')", []).unwrap();
    let batch = due(&db, now.timestamp()).unwrap();
    assert_eq!(batch.len(), 1);

    // 消息也可能在已选出提醒、等待联系人生成文案时进入同一个私聊。
    db.execute("INSERT INTO message(conversation_id,message_type,content) VALUES(10,'user','一会儿再聊行程')", []).unwrap();
    let id = publish(&mut db, 10, &batch, "行程简报", None, &cfg, now.date_naive()).unwrap();
    let delivered: i64 = db.query_row(
        "SELECT message_id FROM butler_proactive_delivery_queue WHERE status='delivered'",
        [], |r| r.get(0),
    ).unwrap();
    assert_eq!(delivered, id);
}

#[test]
fn test_proactive_batch_delivery_is_atomic_and_backoff_counts_messages() {
    let mut db = db();
    let now = Local::now();
    let cfg = Config {
        quiet_start: "00:00".into(),
        quiet_end: "00:00".into(),
        ..Config::default()
    };
    db.execute_batch("INSERT INTO butler_proactive_item(uuid,kind,title,source_conversation_id,source_message_id,next_check_at,updated_at)
        VALUES('a','open_loop','联系医生',10,1,'2000-01-01',0),('b','prep_topic','已整理资料',10,1,'2000-01-01',0);
        UPDATE butler_proactive_item SET high_priority=1;").unwrap();
    schedule(&db, now, &cfg).unwrap();
    let batch = due(&db, now.timestamp()).unwrap();
    assert_eq!(batch.len(), 2);
    db.execute("UPDATE message SET content='联系医生' WHERE id=1", []).unwrap();
    let summary = fallback_summary(&db, &batch).unwrap();
    assert!(!summary.contains("联系医生"));
    assert!(summary.contains("已整理资料"));
    assert!(publish(&mut db, 999, &batch, &summary, None, &cfg, now.date_naive()).is_err());
    let message =
        publish(&mut db, 10, &batch, &summary, Some("原助手不可用"), &cfg, now.date_naive())
            .unwrap();
    let cards: i64 = db
        .query_row(
            "SELECT json_array_length(metadata_json,'$.cards') FROM message WHERE id=?1",
            [message],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(cards, 2);
    let (_, external) = external_summary(&db).unwrap().unwrap();
    assert_eq!(external, summary);
    assert!(!external.contains("联系医生"));
    db.execute("UPDATE butler_proactive_delivery_queue SET status='acknowledged'
        WHERE item_id=(SELECT id FROM butler_proactive_item WHERE uuid='a')", []).unwrap();
    let (_, remaining) = external_summary(&db).unwrap().unwrap();
    assert_eq!(remaining, format!("{} · 已整理资料", now.date_naive()));
    assert!(due(&db, now.timestamp()).unwrap().is_empty());
    assert!(!backoff(&db).unwrap());
    assert!(publish(&mut db, 10, &batch, &summary, None, &cfg, now.date_naive()).is_err());
    db.execute("INSERT INTO message(conversation_id,message_type,content,metadata_json) SELECT conversation_id,message_type,content,metadata_json FROM message WHERE id=?1",[message]).unwrap();
    assert!(backoff(&db).unwrap());
    db.execute(
        "INSERT INTO message(conversation_id,message_type,content) VALUES(10,'user','我回来了')",
        [],
    )
    .unwrap();
    assert!(!backoff(&db).unwrap());
}

#[test]
fn test_proactive_invalid_annual_item_does_not_block_healthy_reminder() {
    let db=db();
    db.execute_batch("INSERT INTO butler_proactive_item(uuid,kind,title,source_conversation_id,yearly,next_check_at,updated_at)
        VALUES('missing','milestone','缺少日期',10,1,'2000-01-01',0),('ok','open_loop','复查',10,0,'2000-01-01',0);").unwrap();
    schedule(&db,Local::now(),&Config::default()).unwrap();
    assert_eq!(db.query_row("SELECT count(*) FROM butler_proactive_delivery_queue",[],|r|r.get::<_,usize>(0)).unwrap(),1);
    assert!(db.query_row("SELECT summary FROM butler_proactive_run WHERE status='failed'",[],|r|r.get::<_,String>(0)).unwrap().contains("年度事项缺少日期"));
}

#[test]
fn test_proactive_quiet_preparation_does_not_consume_due_notification() {
    use crate::proactive::topics;
    for explicit in [true, false] {
        let db = db();
        let cfg = Config::default();
        let now = Local::now();
        let today = now.date_naive();
        db.execute("INSERT INTO butler_proactive_item(uuid,kind,title,source_conversation_id,event_date,lead_days,next_check_at,updated_at)
            VALUES('trip','prep_topic','出差',10,?1,1,?2,0)",
            params![today.to_string(), (today - Duration::days(1)).to_string()]).unwrap();
        let id = db.last_insert_rowid();
        schedule(&db, now - Duration::days(1), &cfg).unwrap();
        let prepare = format!("trip/{today}/prepare");
        topics::finalize_woken(&db, &[(prepare.clone(), 1)]).unwrap();
        schedule(&db, now, &cfg).unwrap();
        let (stages, items) = topics::waking_jobs(&db, &cfg, Some(id)).unwrap();
        assert_eq!(items[0]["stage"], "due");
        let key = items[0]["occurrence_key"].as_str().unwrap();
        assert!(update_pending_reminder(&db, id, Some(&prepare), today, "过期", 1, false).is_err());
        assert!(update_pending_reminder(&db, id, explicit.then_some(key), today, "航班延误", 1, false).unwrap().is_some());
        topics::finalize_woken(&db, &stages).unwrap();
        cancel_expired(&db, today).unwrap();
        let rows = due(&db, now.timestamp()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].stage, "due");
        assert_eq!(rows[0].summary, "航班延误");
    }
}

#[test]
fn test_proactive_quiet_boundary_rechecked_after_contact_wording() {
    let now=Local.with_ymd_and_hms(2026,11,23,22,29,55).earliest().unwrap();
    assert!(can_publish(&Config::default(),now.date_naive(),now));
    assert!(!can_publish(&Config::default(),now.date_naive(),now+Duration::seconds(10)));
}

#[test]
fn test_proactive_synced_brief_available_in_aipp_but_excluded_from_feishu() {
    let mut db=db();
    let cfg=Config{quiet_start:"00:00".into(),quiet_end:"00:00".into(),..Config::default()};
    db.execute_batch("INSERT INTO butler_proactive_item(uuid,kind,title,detail,source_conversation_id,source_message_id,next_check_at,updated_at,high_priority)
        VALUES('from-other-device','prep_topic','成都行前准备','最新预研全文',10,1,'2000-01-01',0,1);").unwrap();
    let now=Local::now();
    schedule(&db,now,&cfg).unwrap();
    let rows=due(&db,now.timestamp()).unwrap();
    assert!(rows[0].brief.is_none());
    let id=publish(&mut db,10,&rows,"行前简报",None,&cfg,now.date_naive()).unwrap();
    let content:String=db.query_row("SELECT b.content FROM message m JOIN butler_proactive_delivery_queue q ON q.message_id=m.id
        JOIN message b ON q.brief_message_id=b.id AND b.id=json_extract(m.metadata_json,'$.cards[0].brief') WHERE m.id=?1",[id],|r|r.get(0)).unwrap();
    assert_eq!(content,"最新预研全文");
    assert_eq!(external_summary(&db).unwrap().unwrap().1, "行前简报");
}

#[test]
fn test_proactive_feishu_only_includes_eligible_reminders_in_a_mixed_message() {
    let mut db = db();
    let cfg = Config { quiet_start: "00:00".into(), quiet_end: "00:00".into(), ..Config::default() };
    db.execute_batch("INSERT INTO butler_proactive_item(uuid,kind,title,detail,source_conversation_id,next_check_at,updated_at,high_priority)
        VALUES('local','open_loop','仅桌面可见','',10,'2000-01-01',0,0),
              ('external','prep_topic','约好复查','复查准备清单全文',10,'2000-01-01',0,1);").unwrap();
    let now = Local::now();
    schedule(&db, now, &cfg).unwrap();
    db.execute("UPDATE butler_proactive_delivery_queue SET summary='明早九点去复查，记得带检查报告。'
        WHERE item_id=(SELECT id FROM butler_proactive_item WHERE uuid='external')", []).unwrap();
    let batch = due(&db, now.timestamp()).unwrap();
    publish(&mut db, 10, &batch, "合并提醒中有仅桌面可见的内容", None, &cfg, now.date_naive()).unwrap();
    assert_eq!(external_summary(&db).unwrap().unwrap().1, "明早九点去复查，记得带检查报告。");
    db.execute("UPDATE butler_proactive_delivery_queue SET external_status='sent' WHERE external_status='queued'", []).unwrap();
    assert!(external_summary(&db).unwrap().is_none());
}

#[test]
fn test_proactive_contact_validation_supports_native_agent_and_rejects_disabled_provider() {
    let assistant_db = AssistantDatabase {
        conn: Connection::open_in_memory().unwrap(),
        mcp_conn: Connection::open_in_memory().unwrap(),
    };
    assistant_db.create_tables().unwrap();
    let llm_db = LLMDatabase { conn: Connection::open_in_memory().unwrap() };
    llm_db.create_tables().unwrap();

    llm_db.add_llm_provider("OpenAI", "openai", "", false, true).unwrap();
    let normal_provider = llm_db.conn.last_insert_rowid();
    llm_db
        .add_llm_model("GPT", normal_provider, "gpt-test", "", false, false, false)
        .unwrap();

    llm_db.add_llm_provider("Codex", "codex_app_server", "", false, true).unwrap();
    let agent_provider = llm_db.conn.last_insert_rowid();

    llm_db.add_llm_provider("Disabled Codex", "codex_app_server", "", false, false).unwrap();
    let disabled_agent_provider = llm_db.conn.last_insert_rowid();

    // Native Agent with empty model_code (provider default model, not in llm_model table)
    let agent_id = assistant_db
        .add_assistant("StreamCap产品经理", "产品与运维协同", Some(4), false)
        .unwrap();
    assistant_db.add_assistant_model(agent_id, agent_provider, "", "").unwrap();
    assert_eq!(
        validate_contact_assistant(&assistant_db, &llm_db, agent_id).unwrap(),
        "StreamCap产品经理"
    );

    // Native Agent with legacy acp_provider config and no assistant_model row
    let legacy_agent_id = assistant_db
        .add_assistant("旧版Agent联系人", "旧版绑定", Some(4), false)
        .unwrap();
    assistant_db
        .add_assistant_model_config(
            legacy_agent_id,
            0,
            "acp_provider",
            &agent_provider.to_string(),
            "string",
        )
        .unwrap();
    assert_eq!(
        validate_contact_assistant(&assistant_db, &llm_db, legacy_agent_id).unwrap(),
        "旧版Agent联系人"
    );

    // Native Agent with disabled provider must fail
    let disabled_agent_id = assistant_db
        .add_assistant("停用Agent", "", Some(4), false)
        .unwrap();
    assistant_db
        .add_assistant_model(disabled_agent_id, disabled_agent_provider, "", "")
        .unwrap();
    assert!(validate_contact_assistant(&assistant_db, &llm_db, disabled_agent_id).is_err());

    // Normal assistant with valid enabled model passes; disabling its provider makes it fail
    let normal_id = assistant_db.add_assistant("普通联系人", "", Some(0), false).unwrap();
    assistant_db
        .add_assistant_model(normal_id, normal_provider, "gpt-test", "")
        .unwrap();
    assert_eq!(
        validate_contact_assistant(&assistant_db, &llm_db, normal_id).unwrap(),
        "普通联系人"
    );
    llm_db
        .conn
        .execute("UPDATE llm_provider SET is_enabled=0 WHERE id=?1", [normal_provider])
        .unwrap();
    assert!(validate_contact_assistant(&assistant_db, &llm_db, normal_id).is_err());
}

#[test]
fn test_queued_failure_is_cancelled_if_a_newer_run_recovered() {
    let db = db();
    db.execute_batch("ALTER TABLE scheduled_task ADD COLUMN id INTEGER;
        ALTER TABLE scheduled_task ADD COLUMN updated_time TEXT;
        INSERT INTO scheduled_task(id,updated_time) VALUES(14,'today');
        CREATE TABLE scheduled_task_run(id INTEGER PRIMARY KEY, task_id INTEGER, run_id TEXT, status TEXT, started_time TEXT);
        INSERT INTO scheduled_task_run VALUES(1,14,'failed-1','failed','09:00');
        INSERT INTO butler_proactive_item(id,uuid,kind,title,source_conversation_id,updated_at)
            VALUES(1,'a','open_loop','异常',10,0);
        INSERT INTO butler_proactive_delivery_queue(occurrence_key,item_id,occurrence,stage,deliver_after)
            VALUES('key',1,'today','due',0);
        INSERT INTO butler_proactive_task_notice VALUES(1,14,'failed-1','today');").unwrap();
    let state = || db.query_row("SELECT status FROM butler_proactive_delivery_queue", [], |r| r.get::<_, String>(0)).unwrap();
    cancel_stale_task_notices(&db).unwrap();
    assert_eq!(state(), "queued");
    db.execute("INSERT INTO scheduled_task_run VALUES(2,14,'recovered','delivered','10:00')", []).unwrap();
    cancel_stale_task_notices(&db).unwrap();
    assert_eq!(state(), "cancelled");
}
