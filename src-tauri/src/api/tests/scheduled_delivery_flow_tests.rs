use super::*;

#[test]
fn dsml_failure_preserves_original_text_in_message_metadata() {
    use genai::chat::{ChatResponse, ContentPart, MessageContent};

    let (db, keeper) = ConversationDatabase::shared_in_memory();
    db.create_tables().unwrap();
    keeper.execute("INSERT INTO conversation(name,conversation_kind) VALUES('test','scheduled_run')", []).unwrap();
    let conversation_id = keeper.last_insert_rowid();
    let intro = "查询前的说明。\r\n";
    let block = "<｜DSML｜ calls>\r\n<｜DSML｜ invoke name='query'><｜DSML｜ parameter name='ids' string='false'>[\"a\\\\b\",]</｜DSML｜ parameter></｜DSML｜ invoke>\r\n</｜DSML｜ calls>  ";
    let model = genai::ModelIden::new(genai::adapter::AdapterKind::OpenAI, "model");
    let response = ChatResponse {
        content: MessageContent::from_parts(vec![ContentPart::Text(intro.into()), ContentPart::Text(block.into())]),
        reasoning_content: None, usage: Default::default(), model_iden: model.clone(),
        provider_model_iden: model, stop_reason: None, captured_raw_body: None, response_id: None,
    };
    let mapping = [("test__query".into(), ("test".into(), "query".into()))].into();
    let error = save_round_response(&db, conversation_id, &response, 9, "model", "group", &mapping)
        .err().expect("DSML 中不合法的 JSON 应导致本轮失败");
    let (content, original, reason, calls): (String, String, String, Option<String>) = keeper.query_row(
        "SELECT content, json_extract(metadata_json,'$.dsml_error_response'),
                json_extract(metadata_json,'$.dsml_error_reason'), tool_calls_json
         FROM message WHERE conversation_id=?1", [conversation_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    ).unwrap();
    assert_eq!(content, format!("工具调用未执行：{error}"));
    assert_eq!(original, format!("{intro}{block}"));
    assert_eq!(reason, error);
    assert!(calls.is_none());
}

#[test]
fn test_scheduled_client_failure_preserves_registered_run_conversation() {
    use crate::db::scheduled_task_db::{ScheduledTaskRun, RUN_RUNNING};

    let db = ScheduledTaskDatabase::from_connection(rusqlite::Connection::open_in_memory().unwrap());
    db.create_tables().unwrap();
    let now = Utc::now();
    let input = TaskInput {
        name: "会话检查".into(), schedule: "every 1h".into(), assistant_id: 40, prompt: "检查".into(),
        deliver_to: Some(DELIVER_RUN_CONVERSATION.into()),
        ..Default::default()
    };
    let task = db.create_task(&service::build_task(&input, &TaskDefaults::default(), now).unwrap()).unwrap();
    let run_id = "client-init-failed";
    db.create_run(&ScheduledTaskRun::new(task.id, run_id, RUN_RUNNING, now)).unwrap();
    db.set_run_conversation(run_id, 43).unwrap();

    let journal = ScheduledOutcomeJournal {
        task_id: task.id, run_id: run_id.into(), finished_time: now,
        outcome: ScheduledRunOutcome::failed("error", "创建模型客户端失败".into(), None),
    };
    store_run_delivery(&db, &journal, |_| panic!("初始化失败时不应投递结果")).unwrap();
    let saved = db.read_run(run_id).unwrap().unwrap();
    let outcome: ScheduledRunOutcome = serde_json::from_str(&db.read_run_outcome(run_id).unwrap().unwrap()).unwrap();
    assert_eq!(saved.status, RUN_FAILED);
    assert_eq!(saved.conversation_id, Some(43));
    assert_eq!(outcome.conversation_id, saved.conversation_id);
}

#[test]
fn failed_news_run_keeps_explanation_and_skips_delivery() {
    use crate::db::scheduled_task_db::{ScheduledTaskRun, RUN_RUNNING};

    let db = ScheduledTaskDatabase::from_connection(rusqlite::Connection::open_in_memory().unwrap());
    db.create_tables().unwrap();
    let now = Utc::now();
    let input = TaskInput {
        name: "每日新闻".into(), schedule: "every 1h".into(), assistant_id: 40, prompt: "检索新闻".into(),
        deliver_to: Some(crate::db::scheduled_task_db::DELIVER_OWNER_CHAT.into()),
        deliver_policy: Some("always".into()), ..Default::default()
    };
    let task = db.create_task(&service::build_task(&input, &TaskDefaults::default(), now).unwrap()).unwrap();
    let run_id = "news-failed";
    db.create_run(&ScheduledTaskRun::new(task.id, run_id, RUN_RUNNING, now)).unwrap();
    let result = AgenticLoopResult {
        final_text: "[TASK_FAILED]\n检索失败，未生成简报".into(),
        rounds: 3, tool_calls_total: 2, tool_calls_success: 1, tool_calls_failed: 1,
        status: AgenticLoopStatus::Completed { message_id: 42 },
    };
    let journal = ScheduledOutcomeJournal {
        task_id: task.id, run_id: run_id.into(), finished_time: now,
        outcome: result.into_outcome(41, 9, "model".into(), &task.deliver_policy),
    };
    let (failures, _) = store_run_delivery(&db, &journal, |_| panic!("失败说明不能作为简报发送")).unwrap();
    let saved = db.read_run(run_id).unwrap().unwrap();
    assert_eq!(failures, 1);
    assert_eq!(saved.status, RUN_FAILED);
    assert_eq!(saved.error_message.as_deref(), Some("检索失败，未生成简报"));
    assert_eq!(saved.final_message_id, Some(42));
    assert!(!saved.notify);
}

#[test]
fn test_scheduled_delivery_from_due_run_through_persisted_reply_and_replay() {
    use crate::db::{butler_goal, scheduled_task_db::{ClaimResult, OccurrenceClaim}};

    let (chat_db, keeper) = ConversationDatabase::shared_in_memory();
    chat_db.create_tables().unwrap();
    let mut db = ScheduledTaskDatabase::from_connection(keeper);
    db.create_tables().unwrap();
    let defaults = TaskDefaults {
        deliver_to: crate::db::scheduled_task_db::DELIVER_OWNER_CHAT.into(),
        butler_mode: true,
        ..Default::default()
    };
    let input = TaskInput {
        name: "测试".into(), schedule: "every 1h".into(), prompt: "汇总".into(), assistant_id: 40,
        deliver_policy: Some("always".into()), ..Default::default()
    };
    let task = db.create_task(&service::build_task(&input, &defaults, Utc::now()).unwrap()).unwrap();
    let now = task.next_run_at.unwrap();
    let run_id = "regression-delivery";
    let claim = OccurrenceClaim {
        run_id: run_id.into(), now, scheduled_for: now, next_run_at: Some(now + chrono::Duration::hours(1)),
        missed: Vec::new(), main_missed: false, skip_reason: None,
    };
    assert_eq!(db.claim_occurrence(task.id, now, &claim).unwrap(), ClaimResult::Execute);
    db.conn.execute("INSERT INTO conversation(name,conversation_kind,is_hidden_from_normal_chat_list)
        VALUES('run','scheduled_run',1)", []).unwrap();
    let run_chat = db.conn.last_insert_rowid();
    db.set_run_conversation(run_id, run_chat).unwrap();
    let target = chat_db.conversation_repo().unwrap().open_butler_contact(task.assistant_id, "执行助手").unwrap();
    db.conn.execute("INSERT INTO conversation(name,assistant_id,conversation_kind,created_time)
        VALUES('被转移的旧私聊',?1,'butler_contact','2020-01-01')", [task.assistant_id]).unwrap();
    crate::db::butler_contact::initialize(&db.conn).unwrap();
    let goal = butler_goal::apply(&db.conn, target, "replace", "正在处理另一项工作").unwrap();
    let cancel = CancellationToken::new();
    let response = |text: &str| genai::chat::ChatResponse {
        content: text.to_owned().into(), reasoning_content: None, usage: Default::default(),
        model_iden: genai::ModelIden::new(genai::adapter::AdapterKind::OpenAI, "model"),
        provider_model_iden: genai::ModelIden::new(genai::adapter::AdapterKind::OpenAI, "model"),
        stop_reason: Some(genai::chat::StopReason::Completed("stop".into())), captured_raw_body: None, response_id: None,
    };
    let call = response("<mcp_tool_call><server_name>test</server_name><tool_name>query</tool_name><parameters>{}</parameters></mcp_tool_call>");
    let intermediate = save_round_response(&chat_db, run_chat, &call, 9, "model", "group", &Default::default()).unwrap();
    assert!(intermediate.next_step(&cancel, 1, 0, 0, 0).is_continue());

    // Some gateways split the progress text and the DSML invocation into separate text parts.
    let mut dsml = response("");
    dsml.content = genai::chat::MessageContent::from_parts(vec![
        genai::chat::ContentPart::Text("正在查询。\n".into()),
        genai::chat::ContentPart::Text("<｜DSML｜calls><｜DSML｜invoke name='query'></｜DSML｜invoke></｜DSML｜calls>".into()),
    ]);
    let mapping = [("test__query".into(), ("test".into(), "query".into()))].into();
    let progress = save_round_response(&chat_db, run_chat, &dsml, 9, "model", "group", &mapping).unwrap();
    assert_eq!(progress.message.content, "正在查询。\n");
    assert_eq!(progress.tool_calls[0].fn_name, "test__query");
    assert!(progress.next_step(&cancel, 2, 1, 1, 0).is_continue());

    let text = "报告中提到 mcp_tool_call 和 MCP_TOOL_CALL，均为正文。";
    let saved = save_round_response(&chat_db, run_chat, &response(text), 9, "model", "group", &Default::default()).unwrap();
    let source = saved.message.id;
    let completed = saved.next_step(&cancel, 2, 1, 1, 0).break_value().expect("纯正文应结束执行");
    let outcome = completed.into_outcome(run_chat, 9, "model".into(), &task.deliver_policy);
    let entry = ScheduledOutcomeJournal { task_id: task.id, run_id: run_id.into(), finished_time: now, outcome };
    let journal = serde_json::to_string(&entry).unwrap();
    let mut delivered_ids = Vec::new();
    for _ in 0..2 {
        let entry: ScheduledOutcomeJournal = serde_json::from_str(&journal).unwrap();
        let (failures, _) = store_run_delivery(&db, &entry, |content| {
            let target = delivery::resolve_target(&chat_db, &task, || Ok(None), || "执行助手".into())?;
            delivery::deliver_to_chat(&chat_db, &task, content, target)
        }).unwrap();
        let run = db.read_run(run_id).unwrap().unwrap();
        assert_eq!(failures, 0);
        assert_eq!(run.status, RUN_DELIVERED, "{:?}", run.delivery_error);
        assert!(run.notify && run.delivery_error.is_none());
        assert_eq!((run.conversation_id, run.final_message_id), (Some(run_chat), Some(source)));
        assert_eq!(run.delivery_conversation_id, Some(target));
        delivered_ids.push(run.delivered_message_id.unwrap());
    }
    assert_eq!(delivered_ids[0], delivered_ids[1]);
    let repo = chat_db.message_repo().unwrap();
    let result = repo.read(delivered_ids[0]).unwrap().unwrap();
    let trigger = repo.read(result.parent_id.unwrap()).unwrap().unwrap();
    assert_eq!(trigger.conversation_id, target);
    assert_eq!(trigger.message_type, "user");
    assert_eq!(result.content, text);
    assert_eq!(repo.read(source).unwrap().unwrap().content, result.content);
    assert_eq!(repo.list_by_conversation_id(target).unwrap().len(), 2);
    assert_eq!(butler_goal::current(&db.conn, target).unwrap(), goal);
}
