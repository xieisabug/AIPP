use super::*;
use super::super::{service, store_run_delivery, ScheduledOutcomeJournal, TaskDefaults, TaskInput};
use crate::api::ai::agent_driver::unattended;
use crate::db::butler_execution::record_agent_final;
use crate::db::scheduled_task_db::{
    ScheduledTaskRun, DELIVER_OWNER_CHAT, RUN_DELIVERED, RUN_FAILED, RUN_QUIET, RUN_RUNNING,
};

fn native_outcome(kind: &str, content: &str, final_text: Option<&str>) -> ScheduledRunOutcome {
    let (chat, conn) = ConversationDatabase::shared_in_memory();
    chat.create_tables().unwrap();
    let metadata = final_text.map(|text| {
        let mut meta = serde_json::json!({});
        record_agent_final(&mut meta, content, text);
        meta.to_string()
    });
    conn.execute(
        "INSERT INTO message(id, conversation_id, parent_id, message_type, content, metadata_json, finish_time)
         VALUES(42, 11, 41, ?1, ?2, ?3, CURRENT_TIMESTAMP)",
        rusqlite::params![kind, content, metadata],
    ).unwrap();
    let reply = unattended::finished_reply(&conn, 11, 41).unwrap().unwrap();
    into_outcome(Ending::Finished(reply), 11, "codex", "if_needed", || panic!("已结束的回复不应读取中间进度"))
}

#[test]
fn test_native_failure_after_progress_is_counted_without_delivery() {
    let answer = "[TASK_FAILED]\n缺少权限，未执行";
    let body = format!("我会核对同步结果🔎。{answer}");
    let outcome = native_outcome("response", &body, Some(answer));
    assert_eq!(outcome.status, RUN_FAILED);
    assert_eq!(outcome.text.as_deref(), Some("缺少权限，未执行"));

    let db = ScheduledTaskDatabase::from_connection(rusqlite::Connection::open_in_memory().unwrap());
    db.create_tables().unwrap();
    let now = Utc::now();
    let input = TaskInput {
        name: "检查".into(), schedule: "every 1h".into(), assistant_id: 40, prompt: "检查同步".into(),
        deliver_policy: Some("if_needed".into()), deliver_to: Some(DELIVER_OWNER_CHAT.into()),
        ..Default::default()
    };
    let task = db.create_task(&service::build_task(&input, &TaskDefaults::default(), now).unwrap()).unwrap();
    let run_id = "native-failed";
    db.create_run(&ScheduledTaskRun::new(task.id, run_id, RUN_RUNNING, now)).unwrap();
    let entry = ScheduledOutcomeJournal { task_id: task.id, run_id: run_id.into(), finished_time: now, outcome };
    let (failures, _) = store_run_delivery(&db, &entry, |_| panic!("失败不应投递成果")).unwrap();
    let saved = db.read_run(run_id).unwrap().unwrap();
    assert_eq!(failures, 1);
    assert_eq!(saved.status, RUN_FAILED);
    assert_eq!(service::run_status_text(&saved), "未完成");
    assert_eq!(saved.error_message.as_deref(), Some("缺少权限，未执行"));
    assert_eq!(saved.final_message_id, Some(42));
    assert!(!saved.notify);
}

#[test]
fn test_native_silence_after_progress() {
    let quiet = native_outcome("response", "我会核对。[NO_REPLY]", Some("[NO_REPLY]"));
    assert_eq!(quiet.status, RUN_QUIET);
    assert_eq!(quiet.end_reason, "no_reply");
}

#[test]
fn test_native_partial_after_progress_and_tool_call() {
    let answer = "[TASK_PARTIAL]\n只完成了第一项";
    let body = format!("我会核对。<mcp_tool_call>查询</mcp_tool_call>{answer}");
    let partial = native_outcome("response", &body, Some(answer));
    assert_eq!(partial.status, RUN_DELIVERED);
    assert_eq!(partial.end_reason, "partial");
    assert_eq!(partial.text.as_deref(), Some("只完成了第一项"));
}

#[test]
fn test_native_empty_final_does_not_deliver_progress() {
    let empty = native_outcome("response", "我会核对。", Some(""));
    assert_eq!(empty.status, RUN_FAILED);
    assert_eq!(empty.end_reason, "empty_output");
    assert!(empty.text.is_none());
}

#[test]
fn test_native_separate_final_text_and_literal_marker() {
    let answer = "已完成。以下是文档中的标记示例\n[TASK_FAILED]\n示例原因";
    let result = native_outcome("response", "我会检查文档。", Some(answer));
    assert_eq!(result.status, RUN_DELIVERED);
    assert_eq!(result.text.as_deref(), Some(answer));
}

#[test]
fn test_native_legacy_reply_and_driver_error_keep_original_content() {
    let result = native_outcome("response", "检查成功", None);
    assert_eq!(result.status, RUN_DELIVERED);
    assert_eq!(result.text.as_deref(), Some("检查成功"));
    let error = native_outcome("error", "连接中断", Some("[NO_REPLY]"));
    assert_eq!(error.status, RUN_FAILED);
    assert_eq!(error.error.as_deref(), Some("智能体执行失败：连接中断"));
}
