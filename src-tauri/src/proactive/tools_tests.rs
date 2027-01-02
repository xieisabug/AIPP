use super::*;
use crate::mcp::builtin_mcp::templates::{is_agent_tool_visible_in_butler, is_butler_only_agent_tool, requires_butler_chat};

#[test]
fn test_proactive_tools_use_their_own_session_guard() {
    for tool in definitions() {
        assert!(is_butler_only_agent_tool(&tool.name), "{}", tool.name);
        assert!(!requires_butler_chat(&tool.name), "{}", tool.name);
    }
    for tool in ["butler_memory", "message_bot", "task_conversation_operation"] {
        assert!(requires_butler_chat(tool), "{tool}");
    }
    for kind in [PROACTIVE_RUN_KIND, "butler_main", "butler_contact"] {
        assert!(!is_agent_tool_visible_in_butler(kind, "spawn_task_conversation"));
    }

    let db = crate::proactive::tests::db();
    for id in [10, 11, 12, 999] {
        assert!(ensure_proactive_session(&db, id).is_err());
    }
}

#[test]
fn test_proactive_note_persists_in_its_run() {
    let mut db = crate::proactive::tests::db();
    db.execute("INSERT INTO conversation(id,assistant_id,conversation_kind) VALUES(13,8,?1)", [PROACTIVE_RUN_KIND]).unwrap();
    db.execute("INSERT INTO butler_proactive_run(id,trigger_kind,status,conversation_id,started_at)
        VALUES('run','digest','running',13,1)", []).unwrap();
    assert_eq!(ensure_proactive_session(&db, 13).unwrap(), 8);
    let summary = "已有对应提醒，本轮无需发送。";
    let receipt = handle_note(&mut db, 13, &json!({"summary": summary})).unwrap();
    assert_eq!(receipt, json!({"recorded": true}));
    let saved: String = db.query_row("SELECT summary FROM butler_proactive_run WHERE id='run'", [], |r| r.get(0)).unwrap();
    assert_eq!(saved, summary);
}

#[test]
fn test_proactive_watch_only_records_per_watch_results_in_a_mixed_patrol() {
    let mut db = crate::proactive::tests::db();
    db.execute("INSERT INTO butler_proactive_run(id,trigger_kind,status,conversation_id,started_at)
        VALUES('patrol','patrol','running',13,1)", []).unwrap();
    let register = |target: &str| json!({
        "action":"upsert", "watch_kind":"project", "target_ref":target, "title":target, "check_immediately":true
    });
    let start = 1_750_000_000;
    let first = handle_watch(&mut db, 13, start, &register("项目发布")).unwrap()["watch"]["id"].as_i64().unwrap();
    let second = handle_watch(&mut db, 13, start, &register("等待审批")).unwrap()["watch"]["id"].as_i64().unwrap();
    let due = watch::due(&db, start, 8).unwrap();
    assert_eq!(due.len(), 2);
    let tx = db.transaction().unwrap();
    watch::begin_checks(&tx, &due, "patrol", start).unwrap();
    tx.commit().unwrap();

    let success_at = start + 60;
    let result = handle_watch(&mut db, 13, success_at, &json!({
        "action":"update", "id":first, "revision":1, "last_state_json":"[]", "last_summary":"已查，无新发布"
    })).unwrap();
    assert_eq!(result["watch"]["last_checked_at"], success_at);
    assert_eq!(result["watch"]["next_check_at"], success_at + 6 * 3600);
    assert!(result["watch"]["check_status"].is_null());

    handle_watch(&mut db, 13, start + 90, &json!({
        "action":"upsert", "watch_kind":"project", "target_ref":"等待审批", "title":"审批进度",
        "last_state_json":"{ }", "last_summary":" "
    })).unwrap();
    handle_watch(&mut db, 13, start + 120, &json!({
        "action":"update", "id":second, "revision":2, "check_interval_hours":4, "last_state_json":"null"
    })).unwrap();
    handle_note(&mut db, 13, &json!({"summary":"审批系统查询超时"})).unwrap();
    let pending = watch::pending_checks(&db, "patrol").unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, second);
    assert_eq!(pending[0].revision, 3);
    assert_eq!(pending[0].last_checked_at, None);
    assert_eq!(pending[0].next_check_at, start + 15 * 60);
    let checked: String = db.query_row("SELECT trace_json FROM butler_proactive_run WHERE id='patrol'", [], |r| r.get(0)).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&checked).unwrap()["checked_watches"], json!([{"id":first,"label":"项目发布"}]));

    db.execute("UPDATE butler_proactive_run SET status='failed' WHERE id='patrol'", []).unwrap();
    assert!(handle_watch(&mut db, 13, start + 160, &json!({
        "action":"update", "id":second, "revision":3, "last_summary":"旧会话迟到的结果"
    })).is_err());
    assert_eq!(db.query_row("SELECT scanned FROM butler_proactive_run WHERE id='patrol'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    assert_eq!(watch::get(&db, second).unwrap().unwrap().check_status.as_deref(), Some("retry"));
    assert_eq!(watch::get(&db, first).unwrap().unwrap().last_checked_at, Some(success_at));
    db.execute("INSERT INTO butler_proactive_run(id,trigger_kind,status,conversation_id,started_at)
        VALUES('retry','patrol','running',14,2)", []).unwrap();
    let tx = db.transaction().unwrap();
    watch::begin_checks(&tx, &pending, "retry", start + 15 * 60).unwrap();
    tx.commit().unwrap();
    let verified_at = start + 16 * 60;
    let result = handle_watch(&mut db, 14, verified_at, &json!({
        "action":"update", "id":second, "revision":3, "last_summary":"已核实，仍待审批"
    })).unwrap();
    assert_eq!(result["watch"]["last_checked_at"], verified_at);
    assert_eq!(result["watch"]["next_check_at"], verified_at + 4 * 3600);
    assert!(result["watch"]["check_status"].is_null());
    assert!(watch::pending_checks(&db, "retry").unwrap().is_empty());
}

#[test]
fn test_proactive_watch_early_patrol_preserves_earlier_due_time_and_concurrent_pause() {
    let mut db = crate::proactive::tests::db();
    db.execute("INSERT INTO butler_proactive_run(id,trigger_kind,status,conversation_id,started_at)
        VALUES('manual','patrol','running',13,1)", []).unwrap();
    let created = handle_watch(&mut db, 13, 1_750_000_000, &json!({
        "action":"upsert", "watch_kind":"project", "target_ref":"审批", "title":"审批", "last_summary":"待审批"
    })).unwrap();
    let id = created["watch"]["id"].as_i64().unwrap();
    let original = watch::get(&db, id).unwrap().unwrap();
    let tx = db.transaction().unwrap();
    watch::begin_checks(&tx, std::slice::from_ref(&original), "manual", original.next_check_at - 120).unwrap();
    tx.commit().unwrap();
    let attempted = watch::get(&db, id).unwrap().unwrap();
    assert_eq!(attempted.next_check_at, original.next_check_at);
    assert_eq!(attempted.last_checked_at, original.last_checked_at);

    let tx = db.transaction().unwrap();
    watch::apply_action(&tx, original.next_check_at, id, original.revision, "pause").unwrap();
    tx.commit().unwrap();
    let stale = handle_watch(&mut db, 13, original.next_check_at + 30, &json!({
        "action":"update", "id":id, "revision":original.revision, "last_summary":"已批准"
    }));
    assert!(stale.is_err());
    let paused = watch::get(&db, id).unwrap().unwrap();
    assert_eq!(paused.status, "paused");
    assert_eq!(paused.last_summary, "待审批");
    assert!(paused.check_status.is_none());
    assert!(watch::pending_checks(&db, "manual").unwrap().is_empty());
    assert!(!watch::has_due(&db, original.next_check_at).unwrap());
}

#[test]
fn test_proactive_escalate_records_handoff_in_run_trace() {
    let mut db = crate::proactive::tests::db();
    db.execute("INSERT INTO conversation(id,assistant_id,conversation_kind) VALUES(13,8,?1)", [PROACTIVE_RUN_KIND]).unwrap();
    db.execute("INSERT INTO butler_proactive_run(id,trigger_kind,status,conversation_id,started_at)
        VALUES('run','patrol','running',13,1)", []).unwrap();
    assert!(read_escalation_handoff(&db, 13).is_none());
    let receipt = handle_escalate(
        &mut db,
        13,
        &json!({
            "reason": "发现未闭环项目的关键阻塞风险，需要深度综合分析",
            "focus_conversations": [10, 12],
            "focus_watches": [7],
            "findings_brief": "经只读核查，审批卡在财务环节超过 48 小时，且关联方案存在预算超支。"
        }),
    )
    .unwrap();
    assert_eq!(receipt["escalated"], true);
    let handoff = read_escalation_handoff(&db, 13).expect("handoff should exist");
    assert_eq!(handoff["reason"], "发现未闭环项目的关键阻塞风险，需要深度综合分析");
    assert_eq!(handoff["focus_conversations"], json!([10, 12]));
    assert_eq!(handoff["focus_watches"], json!([7]));
}

#[test]
fn memory_review_only_completes_after_all_unfiltered_pages_of_the_current_snapshot() {
    use crate::db::butler_memory::{remember, Scope};
    let mut db = crate::proactive::tests::db();
    db.execute("INSERT INTO butler_proactive_run(id,trigger_kind,status,conversation_id,started_at)
        VALUES('run','digest','running',10,1)", []).unwrap();
    let scope = Scope::Assistant(8);
    for content in ["Rust 代码", "项目周报", "文档规范"] {
        remember(&db, scope, content, None, Some(8)).unwrap();
    }
    remember(&db, Scope::Global, "全局偏好", None, Some(8)).unwrap();
    let check = |db: &Connection| memory::finish_review(db, "run", &[scope, Scope::Global]).unwrap();
    assert_eq!(check(&db), 2);
    recall_scope_page(&mut db, 10, scope, "项目", 0, 5).unwrap();
    assert_eq!(check(&db), 2);
    recall_scope_page(&mut db, 10, scope, "", 0, 1).unwrap();
    recall_scope_page(&mut db, 10, scope, "", 2, 1).unwrap();
    assert_eq!(check(&db), 2);
    recall_scope_page(&mut db, 10, scope, "", 0, 3).unwrap();
    remember(&db, scope, "新偏好", None, Some(8)).unwrap();
    assert_eq!(check(&db), 2);
    recall_scope_page(&mut db, 10, scope, "", 0, 2).unwrap();
    recall_scope_page(&mut db, 10, scope, "", 2, 2).unwrap();
    assert_eq!(check(&db), 1);
    assert_eq!(db.query_row("SELECT scope_type FROM butler_memory_hygiene_cursor", [],
        |r| r.get::<_, String>(0)).unwrap(), "assistant");
}

#[test]
fn test_scheduled_notice_needs_a_fresh_check_and_cannot_repeat() {
    let db = crate::proactive::tests::db();
    db.execute_batch(r#"ALTER TABLE scheduled_task ADD COLUMN id INTEGER;
        ALTER TABLE scheduled_task ADD COLUMN updated_time TEXT;
        INSERT INTO scheduled_task(id,updated_time) VALUES(14,'today');
        CREATE TABLE scheduled_task_run(id INTEGER PRIMARY KEY, task_id INTEGER, run_id TEXT, status TEXT, started_time TEXT);
        INSERT INTO scheduled_task_run VALUES(1,14,'failed-1','failed','09:00');
        INSERT INTO butler_proactive_item(id,uuid,kind,title,source_conversation_id,updated_at)
            VALUES(1,'a','open_loop','异常',10,0),(2,'b','open_loop','重报',10,0);
        INSERT INTO butler_proactive_run(id,trigger_kind,status,conversation_id,started_at,trace_json)
            VALUES('r','patrol','running',13,1,'{"schedule_checks":{"14":{"run":"failed-1","status":"failed","updated":"today"}}}');"#).unwrap();
    assert!(bind_task_notice(&db, 13, 1, 14, "older").is_err());
    bind_task_notice(&db, 13, 1, 14, "failed-1").unwrap();
    assert!(bind_task_notice(&db, 13, 2, 14, "failed-1").is_err());
    db.execute("INSERT INTO scheduled_task_run VALUES(2,14,'recovered','delivered','10:00')", []).unwrap();
    assert!(bind_task_notice(&db, 13, 2, 14, "failed-1").unwrap_err().to_string().contains("已变化"));
}
