use super::*;
use crate::mcp::builtin_mcp::templates::{is_butler_only_agent_tool, requires_butler_chat};

#[test]
fn test_proactive_tools_use_their_own_session_guard() {
    for tool in definitions() {
        assert!(is_butler_only_agent_tool(&tool.name), "{}", tool.name);
        assert!(!requires_butler_chat(&tool.name), "{}", tool.name);
    }
    for tool in ["butler_memory", "message_bot", "spawn_task_conversation"] {
        assert!(requires_butler_chat(tool), "{tool}");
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
