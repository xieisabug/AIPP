use super::*;
use crate::api::ai::reply_protocol::ReplyMode;

#[test]
fn test_failed_delivery_does_not_leave_orphan_trigger() {
    let (chats, conn) = ConversationDatabase::shared_in_memory();
    chats.create_tables().unwrap();
    let db = ScheduledTaskDatabase::from_connection(conn);
    db.create_tables().unwrap();
    let target = chats.conversation_repo().unwrap().open_butler_contact(40, "助手").unwrap();
    let input = TaskInput { name: "报表".into(), schedule: "every 1h".into(),
        assistant_id: 40, prompt: "汇总".into(),
        deliver_to: Some(crate::db::scheduled_task_db::DELIVER_OWNER_CHAT.into()), ..Default::default() };
    let task = db.create_task(&service::build_task(&input, &TaskDefaults::default(), Utc::now()).unwrap()).unwrap();
    let invalid = DeliveryContent {
        kind: crate::db::scheduled_task_db::DeliveryKind::Result,
        run_id: "unknown", scheduled_for: None, run_conversation_id: 123,
        final_message_id: Some(999), text: "无效结果", llm_model_id: None, llm_model_name: None };
    assert!(delivery::deliver_to_chat(&chats, &task, &invalid, target).is_err());
    assert!(chats.message_repo().unwrap().list_by_conversation_id(target).unwrap().is_empty());
}

#[test]
fn test_failure_notices_without_output_are_idempotent_and_require_failed_run() {
    use crate::db::scheduled_task_db::{ScheduledTaskRun, RUN_RUNNING, DELIVER_OWNER_CHAT};
    let (chats, conn) = ConversationDatabase::shared_in_memory();
    chats.create_tables().unwrap();
    let db = ScheduledTaskDatabase::from_connection(conn);
    db.create_tables().unwrap();
    let now = Utc::now();
    let target = chats.conversation_repo().unwrap().open_butler_contact(40, "助手").unwrap();
    let input = TaskInput { name: "报表".into(), schedule: "every 1h".into(),
        assistant_id: 40, prompt: "汇总".into(), deliver_to: Some(DELIVER_OWNER_CHAT.into()),
        ..Default::default() };
    let task = db.create_task(&service::build_task(&input, &TaskDefaults::default(), now).unwrap()).unwrap();
    let repo = chats.message_repo().unwrap();
    for (run_id, status) in [("second", RUN_FAILED), ("fifth", RUN_FAILED), ("active", RUN_RUNNING)] {
        db.create_run(&ScheduledTaskRun::new(task.id, run_id, status, now)).unwrap();
        let notice = DeliveryContent {
            kind: crate::db::scheduled_task_db::DeliveryKind::FailureNotice,
            run_id, scheduled_for: None, run_conversation_id: 0,
            final_message_id: None, text: "任务失败提醒", llm_model_id: None, llm_model_name: None };
        let send = || delivery::deliver_to_chat(&chats, &task, &notice, target);
        if status == RUN_RUNNING {
            assert!(send().is_err());
            continue;
        }
        if run_id == "second" {
            db.conn.execute_batch(
                "CREATE TRIGGER reject_reply BEFORE INSERT ON message
                 WHEN NEW.message_type='response' BEGIN SELECT RAISE(ABORT, 'write failed'); END;"
            ).unwrap();
            assert!(send().err().unwrap().contains("write failed"));
            assert!(repo.list_by_conversation_id(target).unwrap().is_empty());
            db.conn.execute_batch("DROP TRIGGER reject_reply").unwrap();
        }
        let id = send().unwrap().message_id;
        assert_eq!(send().unwrap().message_id, id);
        let message = repo.read(id).unwrap().unwrap();
        assert_eq!(message.content, notice.text);
        let parent = repo.read(message.parent_id.unwrap()).unwrap().unwrap();
        assert_eq!(parent.message_type, "user");
    }
    assert_eq!(repo.list_by_conversation_id(target).unwrap().len(), 4);
}

#[test]
fn test_scheduled_delivery_warns_on_second_failure_and_pauses_on_fifth() {
    use crate::db::scheduled_task_db::{ScheduledTaskRun, DELIVER_OWNER_CHAT, RUN_RUNNING};
    let (chats, conn) = ConversationDatabase::shared_in_memory();
    chats.create_tables().unwrap();
    let db = ScheduledTaskDatabase::from_connection(conn);
    db.create_tables().unwrap();
    let now = Utc::now();
    let target = chats.conversation_repo().unwrap().open_butler_contact(40, "助手").unwrap();
    let input = TaskInput {
        name: "报表".into(), schedule: "every 1h".into(), assistant_id: 40,
        prompt: "汇总".into(), deliver_to: Some(DELIVER_RUN_CONVERSATION.into()),
        ..Default::default()
    };
    let task = db.create_task(&service::build_task(&input, &TaskDefaults::default(), now).unwrap()).unwrap();
    let mut paused = 0;
    let mut sent = Vec::new();
    for index in 1..=5 {
        let run_id = format!("attempt-{index}");
        db.create_run(&ScheduledTaskRun::new(task.id, &run_id, RUN_RUNNING, now)).unwrap();
        let failures = db.save_run_outcome(&run_id, &RunFinish {
            status: RUN_FAILED.into(), error_message: Some("模型不可用".into()), ..Default::default()
        }, "{}").unwrap();
        assert_eq!(failures, index);
        handle_failure_notice(&db, task.id, &run_id, failures, || paused += 1, |destination, content| {
            assert_eq!(destination.deliver_to, DELIVER_OWNER_CHAT);
            assert_eq!(content.run_id, run_id);
            assert!(content.text.contains("模型不可用"));
            assert_eq!(content.text.contains("暂停"), index == 5);
            sent.push(index);
            delivery::deliver_to_chat(&chats, destination, content, target).unwrap();
        });
        assert_eq!(db.read_task(task.id).unwrap().unwrap().is_enabled, index < 5);
    }
    assert_eq!(sent, [2, 5]);
    assert_eq!(paused, 1);
    assert_eq!(chats.message_repo().unwrap().list_by_conversation_id(target).unwrap().len(), 4);
}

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
        provider_model_iden: model, stop_reason: None, response_headers: None, captured_raw_body: None, response_id: None,
    };
    let mapping = [("test__query".into(), ("test".into(), "query".into()))].into();
    let error = save_round_response(&db, conversation_id, &response, 9, "model", "group", &mapping, ReplyMode::Xml)
        .err().expect("DSML 中不合法的 JSON 应导致本轮失败");
    let (content, original, reason, calls): (String, String, String, Option<String>) = keeper.query_row(
        "SELECT content, json_extract(metadata_json,'$.dsml_error_response'),
                json_extract(metadata_json,'$.dsml_error_reason'), tool_calls_json
         FROM message WHERE conversation_id=?1", [conversation_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    ).unwrap();
    assert_eq!(content, format!("工具调用未执行：{error}"));
    assert_eq!(original, format!("{intro}{block}"));
    assert_eq!(reason, error.to_string());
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
fn automation_delivery_failure_preserves_execution_result() {
    use crate::db::scheduled_task_db::{ScheduledTaskRun, RUN_RUNNING, DELIVER_OWNER_CHAT};
    let (chats, keeper) = ConversationDatabase::shared_in_memory();
    chats.create_tables().unwrap();
    let db = ScheduledTaskDatabase::from_connection(keeper);
    db.create_tables().unwrap();
    let now = Utc::now();
    let input = TaskInput {
        name: "统计".into(), schedule: "every 1h".into(), assistant_id: 40, prompt: "同步".into(),
        deliver_to: Some(DELIVER_OWNER_CHAT.into()), ..Default::default()
    };
    let task = db.create_task(&service::build_task(&input, &TaskDefaults::default(), now).unwrap()).unwrap();
    for (reason,status) in [("automation_partial",RUN_FAILED),("automation_ok",RUN_DELIVERED)] {
        db.create_run(&ScheduledTaskRun::new(task.id, reason, RUN_RUNNING, now)).unwrap();
        let mut outcome = ScheduledRunOutcome::failed(reason,"步骤 2 超时".into(),Some("运行摘要".into()));
        outcome.notify = true;
        outcome.status = status.into();
        if status == RUN_DELIVERED { outcome.error = None; }
        let expected = outcome.error.clone();
        let journal = ScheduledOutcomeJournal {task_id:task.id,run_id:reason.into(),finished_time:now,outcome};
        store_run_delivery(&db,&journal,|content|{
            assert_eq!(content.text,"运行摘要");
            Err("会话不可用".into())
        }).unwrap();
        let saved = db.read_run(reason).unwrap().unwrap();
        assert_eq!(saved.status,status);
        assert_eq!(saved.error_message,expected);
        assert!(!saved.notify);
        assert_eq!(saved.delivery_error.as_deref(),Some("会话不可用"));
        assert!(service::run_status_text(&saved).contains("发送失败"));
        let before = db.read_task(task.id).unwrap();
        retry_notification(&db, task.id, reason, |_, content| {
            assert_eq!(content.run_id, reason);
            assert_eq!(content.text, "运行摘要");
            Ok(delivery::Delivered { conversation_id: 4, message_id: 8 })
        }).unwrap();
        assert_eq!(before, db.read_task(task.id).unwrap());
        let retried = db.read_run(reason).unwrap().unwrap();
        assert_eq!(retried.status, status);
        assert!(retried.notify && retried.delivery_error.is_none());
        assert!(retry_notification(&db, task.id, reason, |_, _| panic!("不可重复发送")).is_err());
    }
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
    assert_eq!(saved.end_reason.as_deref(), Some("task_failed"));
    assert_eq!(service::run_status_text(&saved), "未完成");
    assert!(!saved.notify);
}

#[test]
fn test_automation_notification_source_replay_and_retry() {
    use crate::db::scheduled_task_db::{ScheduledTaskRun, RUN_RUNNING, DELIVER_OWNER_CHAT};
    let (chats, keeper) = ConversationDatabase::shared_in_memory();
    chats.create_tables().unwrap();
    let db = ScheduledTaskDatabase::from_connection(keeper);
    db.create_tables().unwrap();
    let now = Utc::now();
    let input = TaskInput {
        name: "入库".into(), schedule: "every 1h".into(), assistant_id: 40, prompt: "同步".into(),
        deliver_to: Some(DELIVER_OWNER_CHAT.into()), ..Default::default()
    };
    let task = db.create_task(&service::build_task(&input, &TaskDefaults::default(), now).unwrap()).unwrap();
    let target = chats.conversation_repo().unwrap().open_butler_contact(task.assistant_id, "助手").unwrap();
    let repo = chats.message_repo().unwrap();
    for (run_id, notify) in [("quiet", false), ("failed", true), ("retry", true), ("legacy", true)] {
        db.create_run(&ScheduledTaskRun::new(task.id, run_id, RUN_RUNNING, now)).unwrap();
        let text = format!("步骤 1 · {run_id}");
        let mut outcome = ScheduledRunOutcome::failed("automation_failed", text.clone(), Some(text.clone()));
        outcome.notify = notify;
        if !notify {
            outcome.status = RUN_QUIET.into();
            outcome.end_reason = "automation_ok".into();
            outcome.error = None;
        }
        let entry = ScheduledOutcomeJournal { task_id: task.id, run_id: run_id.into(), finished_time: now, outcome };
        if run_id == "legacy" {
            // An older client persisted a failed delivery, including a trigger with no source.
            let content = DeliveryContent {
                kind: crate::db::scheduled_task_db::DeliveryKind::Result,
                run_id, scheduled_for: None, run_conversation_id: 0,
                final_message_id: None, text: &text, llm_model_id: None, llm_model_name: None };
            crate::api::ai_api::save_message_with_metadata(
                &chats, None, target, "user".into(), "旧版触发消息".into(),
                None, None, Some(now), Some(now), 0, None, None,
                Some(delivery::delivery_metadata(&task, &content, "trigger")),
            ).unwrap();
            let mut stored = serde_json::to_value(&entry.outcome).unwrap();
            stored["deliveryScope"] = delivery_scope(&task);
            db.save_run_outcome(run_id, &RunFinish {
                status: RUN_FAILED.into(), delivery_error: Some("旧版投递失败".into()), ..Default::default()
            }, &stored.to_string()).unwrap();
        } else {
            store_run_delivery(&db, &entry, |content| {
                assert!(notify);
                if run_id == "retry" { return Err("暂时不可用".into()); }
                delivery::deliver_to_chat(&chats, &task, content, target)
            }).unwrap();
        }
        let saved = db.read_run(run_id).unwrap().unwrap();
        if !notify {
            assert_eq!((saved.conversation_id, saved.final_message_id), (None, None));
            assert!(repo.list_by_conversation_id(target).unwrap().is_empty());
            continue;
        }
        if run_id == "failed" {
            assert!(saved.notify, "{:?}", saved.delivery_error);
            store_run_delivery(&db, &entry, |content| delivery::deliver_to_chat(&chats, &task, content, target)).unwrap();
        } else {
            assert!(!saved.notify);
            retry_notification(&db, task.id, run_id, |t, c| delivery::deliver_to_chat(&chats, t, c, target)).unwrap();
        }
        let run = db.read_run(run_id).unwrap().unwrap();
        assert!(run.notify && run.delivery_error.is_none());
        assert_eq!(run.status, RUN_FAILED);
        let cid = run.conversation_id.unwrap();
        let source = repo.read(run.final_message_id.unwrap()).unwrap().unwrap();
        assert_eq!(source.conversation_id, cid);
        assert_eq!(source.content, text);
        assert_eq!(repo.list_by_conversation_id(cid).unwrap().len(), 1);
        let hidden = chats.conversation_repo().unwrap().read(cid).unwrap().unwrap();
        assert!(hidden.is_hidden_from_normal_chat_list);
        assert_eq!(hidden.conversation_kind, crate::db::message_preview::SCHEDULED_RUN_KIND);
        assert!(db.automation_notification_source(task.id, run_id, "篡改摘要").is_err());
        let result = repo.read(run.delivered_message_id.unwrap()).unwrap().unwrap();
        assert_eq!(result.content, text);
        assert_eq!(result.conversation_id, target);
        if run_id == "legacy" {
            let parent = repo.read(result.parent_id.unwrap()).unwrap().unwrap();
            let metadata: serde_json::Value = serde_json::from_str(&parent.metadata_json.unwrap()).unwrap();
            assert_eq!(metadata["run_conversation_id"], cid);
        }
        if run_id == "failed" {
            assert_eq!(run.delivered_message_id, saved.delivered_message_id);
            assert_eq!(run.final_message_id, saved.final_message_id);
            assert_eq!(repo.list_by_conversation_id(target).unwrap().len(), 2);
        }
    }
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
    assert_eq!(db.claim_occurrence(&task, now, &claim).unwrap(), ClaimResult::Execute);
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
        stop_reason: Some(genai::chat::StopReason::Completed("stop".into())), response_headers: None, captured_raw_body: None, response_id: None,
    };
    let call = response("<mcp_tool_call><server_name>test</server_name><tool_name>query</tool_name><parameters>{}</parameters></mcp_tool_call>");
    let broken = "准备查询。\r\n<mcp_tool_call><server_name>test</server_name><tool_name>query</tool_name><parameters>{bad}</parameters></mcp_tool_call>";
    let reason = save_round_response(&chat_db, run_chat, &response(broken), 9, "model", "group", &Default::default(), ReplyMode::Xml)
        .err().expect("不得用空对象替代格式错误的工具参数");
    let (raw, saved_reason): (String, String) = db.conn.query_row(
        "SELECT json_extract(metadata_json,'$.prompt_tool_error_response'),
                json_extract(metadata_json,'$.prompt_tool_errors[0].reason')
         FROM message WHERE conversation_id=?1 ORDER BY id DESC LIMIT 1",
        [run_chat], |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!(raw, broken);
    assert_eq!(saved_reason, reason.to_string());
    let intermediate = save_round_response(&chat_db, run_chat, &call, 9, "model", "group", &Default::default(), ReplyMode::Xml).unwrap();
    assert!(intermediate.next_step(&cancel, 1, 0, 0, 0).is_continue());

    // Some gateways split the progress text and the DSML invocation into separate text parts.
    let mut dsml = response("");
    dsml.content = genai::chat::MessageContent::from_parts(vec![
        genai::chat::ContentPart::Text("正在查询。\n".into()),
        genai::chat::ContentPart::Text("<｜DSML｜calls><｜DSML｜invoke name='query'></｜DSML｜invoke></｜DSML｜calls>".into()),
    ]);
    let mapping = [("test__query".into(), ("test".into(), "query".into()))].into();
    let progress = save_round_response(&chat_db, run_chat, &dsml, 9, "model", "group", &mapping, ReplyMode::Xml).unwrap();
    assert_eq!(progress.message.content, "正在查询。\n");
    assert_eq!(progress.tool_calls[0].fn_name, "test__query");
    assert!(progress.next_step(&cancel, 2, 1, 1, 0).is_continue());

    let text = "报告中提到 mcp_tool_call 和 MCP_TOOL_CALL，均为正文。";
    let saved = save_round_response(&chat_db, run_chat, &response(text), 9, "model", "group", &Default::default(), ReplyMode::Xml).unwrap();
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

#[test]
fn test_scheduled_completion_distinguishes_partial_results_progress_and_failed_delivery() {
    for text in ["正在检索", "为你汇总新闻，正在检索各类权威来源并核对日期。", "<｜DSML｜ calls>"] {
        assert_eq!(classify_completion(text, "always").0, RUN_FAILED);
    }
    assert!(requires_online_lookup("1. 使用网络搜索工具检索当天最新新闻，核对来源。"));
    assert!(!requires_online_lookup("必要时使用网络搜索工具。"));
    assert!(!requires_online_lookup("提醒我散步。"));
    assert!(!lookup_result("load_mcp_tool", "https://example.org"));
    assert!(!lookup_result("list_assistants", "快速助手"));
    assert!(lookup_result("search_web", "检索结果"));
    assert!(lookup_result("custom_tool", "来源 https://example.org"));
    assert_eq!(classify_completion("正在检索的资料已核实。\n链接 https://example.org", "always").0, RUN_DELIVERED);
    let outcome = ScheduledRunOutcome::failed("error", String::new(), None)
        .finish_reply("[TASK_PARTIAL]\n已核对国内来源，国际部分未完成", "always");
    assert_eq!(outcome.text.as_deref(), Some("已核对国内来源，国际部分未完成"));
    assert_eq!(outcome.end_reason, "partial");
    assert_eq!(outcome.status, RUN_DELIVERED);
    assert_eq!(classify_completion("[TASK_PARTIAL]\n可用的部分", "never"), (RUN_QUIET, "partial"));
    assert_eq!(classify_completion("[TASK_PARTIAL]", "always").0, RUN_FAILED);
    assert_eq!(service::outcome_label(RUN_DELIVERED, true, Some("partial"), false), "部分完成，已发送");
    assert_eq!(service::outcome_label(RUN_DELIVERED, true, Some("completed"), false), "已发送");
    assert_eq!(service::outcome_label(RUN_DELIVERED, true, Some("result_ready"), false), "已完成，已发送");
    assert_eq!(service::outcome_label(RUN_FAILED, false, Some("result_ready"), true), "已完成，发送失败");
    assert!(!crate::db::scheduled_task_db::counts_as_failure(RUN_SKIPPED, Some("模型服务限流（429），暂停至明天")));
}
