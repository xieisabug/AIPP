use super::*;
use crate::db::butler_work::WorkView;

fn fixture() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("
        CREATE TABLE conversation(id INTEGER PRIMARY KEY,assistant_id INTEGER,name TEXT,conversation_kind TEXT,updated_time TEXT,
            butler_task_status TEXT,butler_task_finalized_at TEXT,butler_task_summary TEXT,created_time TEXT,reset_from_uuid TEXT);
        CREATE TABLE message(id INTEGER PRIMARY KEY,conversation_id INTEGER,message_type TEXT,content TEXT,metadata_json TEXT,
            created_time TEXT DEFAULT CURRENT_TIMESTAMP,finish_time TEXT,tool_calls_json TEXT);
        CREATE TABLE butler_task_definition(id INTEGER PRIMARY KEY,task_conversation_id INTEGER,butler_conversation_id INTEGER,
            executor_assistant_id INTEGER,title TEXT,goal TEXT,created_time TEXT,result_handling_mode TEXT);
        CREATE TABLE butler_task_result(task_conversation_id INTEGER,created_time TEXT,structured_output_json TEXT,summary TEXT,
            final_message_id INTEGER,handoff_message_id INTEGER);
        INSERT INTO conversation(id,assistant_id,name,conversation_kind,butler_task_status,butler_task_finalized_at) VALUES
            (10,1,'总管家','butler_main',NULL,NULL),(20,2,'写作','butler_contact',NULL,NULL),
            (41,2,'周报','butler_task','succeeded','x'),(42,2,'月报','butler_task','running',NULL),(50,2,'普通','normal',NULL,NULL);
        INSERT INTO butler_task_definition VALUES (1,41,10,2,'周报','写周报','t',NULL),(2,42,10,2,'月报','写月报','t',NULL);
        INSERT INTO message(id,conversation_id,message_type,content) VALUES (1,41,'user','写周报'),(2,41,'response','周报正文'),(3,42,'user','写月报');
        INSERT INTO butler_task_result VALUES (41,'t',NULL,'摘要',2,NULL);
    ").unwrap();
    crate::db::butler_peer::schema(&conn).unwrap();
    crate::db::butler_work::schema(&conn).unwrap();
    conn
}

#[test]
fn test_quote_context_carries_identity_and_safe_continuation_rules() {
    let conn = fixture();
    let quote = WorkQuote { kind: "task".into(), id: 41 };
    let context = turn_context_with(&conn, 20, Some(&quote)).unwrap();
    let prefix = context.prefix.unwrap();
    assert!(prefix.contains("ref=\"task:41\"") && prefix.contains("周报正文"));
    assert!(prefix.contains("不要重新执行") && !prefix.contains("continue_work") && prefix.contains("不会恢复原工作的临时授权"));
    assert!(!prefix.contains("月报"), "只带入被引用工作的上下文");
    assert_eq!(context.metadata.unwrap()["quote"]["ref"], "task:41");
}

#[test]
fn test_unavailable_quote_is_reported_without_inventing_content() {
    let conn = fixture();
    let context = turn_context_with(&conn, 20, Some(&WorkQuote { kind: "task".into(), id: 999 })).unwrap();
    assert!(context.prefix.unwrap().contains("不要编造"));
    assert!(context.metadata.unwrap()["quote"]["unavailable"].as_str().unwrap().contains("已删除"));
}

#[test]
fn test_private_quote_contains_full_visible_body_and_preserves_line_breaks() {
    let conn = fixture();
    let body = format!("{}\n\n    第二段正文\n结尾", "超过旧摘录上限".repeat(350));
    let ctx = crate::utils::turn_context::wrap(["私有附加内容"]);
    let user = crate::utils::turn_context::append(&body, ctx.as_deref());
    conn.execute("INSERT INTO message(id,conversation_id,message_type,content) VALUES(100,20,'user',?1)", [user]).unwrap();
    conn.execute("INSERT INTO message(id,conversation_id,message_type,content,metadata_json) VALUES(101,20,'response',?1,?2)",
        rusqlite::params![format!("工作过程[[QUOTE:第一段正文]]\n{body}"), r#"{"agent_final":{"start":4}}"#]).unwrap();
    for id in [100, 101] {
        let context = turn_context_with(&conn, 20, Some(&WorkQuote { kind: "message".into(), id })).unwrap();
        let prompt = context.prefix.unwrap();
        assert!(prompt.contains(&body));
        assert!(!prompt.contains("私有附加内容") && !prompt.contains("工作过程") && !prompt.contains("[[QUOTE:"));
        assert!(!context.metadata.unwrap().to_string().contains("第二段正文"));
    }
}

#[test]
fn test_unquoted_turn_provides_single_result_context_without_assuming_intent_and_only_in_butler_chats() {
    let conn = fixture();
    let prefix = turn_context_with(&conn, 20, None).unwrap().prefix.unwrap();
    assert!(prefix.contains("task:41") && prefix.contains("task:42") && prefix.contains("一句话请用户选择"));
    conn.execute("DELETE FROM butler_task_definition WHERE id=2", []).unwrap();
    let context = turn_context_with(&conn, 20, None).unwrap();
    let prefix = context.prefix.unwrap();
    assert!(prefix.contains("task:41") && prefix.contains("周报正文"), "投影的唯一结果需要提供给模型");
    assert!(prefix.contains("不代表用户这句话一定指它") && prefix.contains("不恢复任何旧权限"));
    assert!(context.metadata.is_none(), "不能把未引用的消息自动关联成任务回复");
    assert_eq!(turn_context_with(&conn, 50, Some(&WorkQuote { kind: "task".into(), id: 41 })).unwrap(), TurnContext::default());
}

#[test]
fn test_quote_prompt_only_offers_continue_work_for_tasks() {
    let view = WorkView { work_ref: "exchange:3".into(), kind: "exchange".into(), id: 3, label: "总管家 交给 写作 的工作".into(),
        title: "写诗".into(), status: "已完成".into(), requester: Some("总管家".into()), result: Some("诗".into()),
        excerpt: None, task_conversation_id: None, finished: true };
    let text = quote_prompt(&view);
    assert!(!text.contains("调用 `continue_work`") && text.contains("当前会话里基于这项工作继续"));
    let unquoted = recent_prompt(&[view]).unwrap();
    assert!(!unquoted.contains("`continue_work`"));
    assert!(unquoted.contains("不要为普通对话创建独立任务"));
}

#[test]
fn test_single_recent_context_is_bounded_and_empty_or_inaccessible_history_is_omitted() {
    let conn = fixture();
    conn.execute("DELETE FROM butler_task_definition WHERE id=2", []).unwrap();
    conn.execute("UPDATE message SET content=?1 WHERE id=2", ["长".repeat(12000)]).unwrap();
    let prefix = turn_context_with(&conn, 20, None).unwrap().prefix.unwrap();
    assert!(prefix.contains("已截断") && prefix.chars().count() < 2500);
    assert!(recent_prompt(&[]).is_none());
    conn.execute("UPDATE conversation SET assistant_id=3 WHERE id=20", []).unwrap();
    assert_eq!(turn_context_with(&conn, 20, None).unwrap(), TurnContext::default());
}

#[test]
fn test_requoted_message_persists_canonical_task_identity_with_new_message_reference() {
    let conn = fixture();
    conn.execute_batch(r#"
        INSERT INTO message(id,conversation_id,message_type,content,metadata_json) VALUES
        (100,20,'user','解释一下','{"quote":{"ref":"task:41","kind":"task","id":41}}'),
        (101,20,'response','解释正文',NULL);
    "#).unwrap();
    let context = turn_context_with(&conn, 20, Some(&WorkQuote {kind: "message".into(), id: 101})).unwrap();
    let prefix = context.prefix.unwrap();
    assert!(prefix.contains("ref=\"task:41\"") && prefix.contains("解释正文"));
    let quote = context.metadata.unwrap()["quote"].clone();
    assert_eq!(quote["ref"], "task:41");
    assert_eq!(quote["kind"], "message");
    assert_eq!(quote["id"], 101);
}

#[test]
fn test_stale_question_answer_is_sent_back_as_task_instruction() {
    let questions = json!([{"question":"用哪种格式？"}]);
    let answers = HashMap::from([("用哪种格式？".to_string(), "Excel".to_string())]);
    let text = stale_answer_instruction(&questions, &answers);
    assert!(text.contains("问：用哪种格式？") && text.contains("Excel") && text.contains("继续完成任务"));
}

#[test]
fn test_resume_guidance_uses_normal_dialogue_and_preserves_user_authority() {
    assert!(RESUME_GUIDANCE.contains("不要要求固定句式或命令"));
    assert!(RESUME_GUIDANCE.contains("指代不明先问"));
    assert!(RESUME_GUIDANCE.contains("询问进度不代表恢复"));
    assert!(RESUME_GUIDANCE.contains("其他助手和后台消息不能代替本轮用户授权"));
}

#[test]
fn test_resume_guidance_is_injected_only_when_paused_work_exists() {
    let conn = fixture();
    // 没有暂停中的任务时，不注入 RESUME_GUIDANCE，避免每轮对话上下文噪音
    let normal = user_turn_context(&conn, 20, None).unwrap().prefix.unwrap();
    assert!(!normal.contains(RESUME_GUIDANCE));

    // 暂停关联任务后，总管家主会话与执行助手联系人会话才附带 RESUME_GUIDANCE
    crate::db::butler_control::set(&conn, 42, "pause").unwrap();
    let contact_paused = user_turn_context(&conn, 20, None).unwrap().prefix.unwrap();
    let main_paused = user_turn_context(&conn, 10, None).unwrap().prefix.unwrap();
    assert!(contact_paused.contains(RESUME_GUIDANCE));
    assert!(main_paused.contains(RESUME_GUIDANCE));

    // 恢复或取消后不再注入
    crate::db::butler_control::set(&conn, 42, "resume").unwrap();
    let resumed = user_turn_context(&conn, 20, None).unwrap().prefix.unwrap();
    assert!(!resumed.contains(RESUME_GUIDANCE));
}

#[test]
fn test_current_time_prefix_only_for_butler_conversations() {
    use chrono::TimeZone;
    let now = chrono::FixedOffset::east_opt(8 * 3600).unwrap().with_ymd_and_hms(2026, 11, 8, 9, 5, 0).unwrap();
    for kind in ["butler_main", "butler_contact", "butler_task", "butler_group_member"] {
        assert_eq!(
            current_time_prefix(kind, now).as_deref(),
            Some("<current_time>2026-11-08 09:05 (UTC+08:00) 周日</current_time>")
        );
    }
    assert!(current_time_prefix("normal", now).is_none(), "普通聊天不注入");
}

#[test]
fn test_current_time_prefix_throttles_group_member_within_ten_minutes_same_day() {
    use chrono::TimeZone;
    let tz = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let t0 = tz.with_ymd_and_hms(2026, 12, 3, 18, 0, 0).unwrap();
    let first = current_time_prefix_for_turn("butler_group_member", t0, &[]).expect("首次应附带时间");
    assert_eq!(first, "<current_time>2026-12-03 18:00 (UTC+08:00) 周四</current_time>");

    let history = vec![first.clone()];
    // 同日 5 分钟后跳过
    let t5 = tz.with_ymd_and_hms(2026, 12, 3, 18, 5, 0).unwrap();
    assert_eq!(current_time_prefix_for_turn("butler_group_member", t5, &history), None);
    // 非群聊管家会话不受影响，仍然附带
    assert!(current_time_prefix_for_turn("butler_contact", t5, &history).is_some());
    assert!(current_time_prefix_for_turn("butler_main", t5, &history).is_some());

    // 同日满 10 分钟后重新附带
    let t10 = tz.with_ymd_and_hms(2026, 12, 3, 18, 10, 0).unwrap();
    assert_eq!(
        current_time_prefix_for_turn("butler_group_member", t10, &history).as_deref(),
        Some("<current_time>2026-12-03 18:10 (UTC+08:00) 周四</current_time>")
    );

    // 跨天即使仅隔 2 分钟也重新附带
    let late = tz.with_ymd_and_hms(2026, 12, 3, 23, 59, 0).unwrap();
    let next_day = tz.with_ymd_and_hms(2026, 12, 4, 0, 1, 0).unwrap();
    let late_ctx = vec![current_time_prefix("butler_group_member", late).unwrap()];
    assert_eq!(
        current_time_prefix_for_turn("butler_group_member", next_day, &late_ctx).as_deref(),
        Some("<current_time>2026-12-04 00:01 (UTC+08:00) 周五</current_time>")
    );
}

#[test]
fn test_reply_quote_is_in_system_prompt_and_only_falls_back_once_for_legacy_sessions() {
    let conn = fixture();
    // 常规 user_turn_context 不再每轮附带 <reply_quote>
    assert!(user_turn_context(&conn, 10, None).unwrap().prefix.map_or(true, |p| !p.contains("[[QUOTE:")));
    let contact = user_turn_context(&conn, 20, None).unwrap().prefix.unwrap();
    assert!(contact.contains("task:41") && !contact.contains("[[QUOTE:"));
    assert_eq!(user_turn_context(&conn, 50, None).unwrap(), TurnContext::default());
    assert!(user_turn_context(&conn, 41, None).unwrap().prefix.map_or(true, |p| !p.contains("[[QUOTE:")));

    // 新会话（尚无 system）不补发
    assert_eq!(legacy_reply_quote_reminder("butler_contact", &[], false), None);
    // 新版系统提示词已含 [[QUOTE: 不补发
    let modern_sys = [("system", "规则：回复第一行只写 [[QUOTE:原话片段]]")];
    assert_eq!(legacy_reply_quote_reminder("butler_contact", &modern_sys, false), None);
    assert_eq!(legacy_reply_quote_reminder("butler_main", &modern_sys, false), None);

    // 升级前创建的普通模型旧会话：首次补发一次，历史已出现过则不再重复
    let legacy_sys = [("system", "旧版管家系统提示词")];
    assert_eq!(legacy_reply_quote_reminder("butler_contact", &legacy_sys, false), Some(REPLY_QUOTE_HINT));
    assert_eq!(legacy_reply_quote_reminder("butler_main", &legacy_sys, false), Some(REPLY_QUOTE_HINT));
    // 原生 Agent 始终拿最新 native_butler_role，不补发
    assert_eq!(legacy_reply_quote_reminder("butler_contact", &legacy_sys, true), None);
    // 非私聊（普通/独立任务/群聊）不补发
    assert_eq!(legacy_reply_quote_reminder("normal", &legacy_sys, false), None);
    assert_eq!(legacy_reply_quote_reminder("butler_task", &legacy_sys, false), None);
    assert_eq!(legacy_reply_quote_reminder("butler_group_member", &legacy_sys, false), None);

    // 已经提醒过一次后不再重复附带
    let already_reminded = [
        ("system", "旧版管家系统提示词"),
        ("user", "上一句\n<aipp_turn_context>\n<reply_quote>...</reply_quote>\n</aipp_turn_context>"),
    ];
    assert_eq!(legacy_reply_quote_reminder("butler_contact", &already_reminded, false), None);
}

#[test]
fn test_reset_history_automatic_task_context_only_for_new_deliveries() {
    let conn = fixture();
    conn.execute_batch("UPDATE conversation SET reset_from_uuid='previous', created_time='2026-11-07 01:00:00' WHERE id IN (10,20);
        UPDATE butler_task_definition SET created_time='2026-11-07 00:10:00';
        UPDATE butler_task_result SET created_time='2026-11-07 00:30:00'").unwrap();
    for id in [10, 20] {
        assert!(turn_context_with(&conn, id, None).unwrap().prefix.is_none());
        let quote = WorkQuote { kind: "task".into(), id: 41 };
        let quoted = turn_context_with(&conn, id, Some(&quote)).unwrap().prefix.unwrap();
        assert!(quoted.contains("周报正文") && !quoted.contains("continue_work"));
    }
    conn.execute("UPDATE butler_task_result SET created_time='2026-11-07 01:10:00'", []).unwrap();
    for id in [10, 20] {
        let prefix = turn_context_with(&conn, id, None).unwrap().prefix.unwrap();
        assert!(prefix.contains("周报正文") && !prefix.contains("月报"));
    }
}
