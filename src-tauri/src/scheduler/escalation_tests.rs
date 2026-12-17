use super::*;

fn request() -> Request {
    Request {
        task_id: 6,
        task_name: "日报推送".into(),
        task_prompt: "每天把日报发到飞书群「研发周会」".into(),
        assistant_name: "助理".into(),
        run_id: "run-1".into(),
        server_name: "飞书".into(),
        tool_name: "send_message".into(),
        parameters: "{\"chat\":\"研发周会\"}".into(),
        review_reason: "向外部发送消息，需要确认收件方".into(),
        progress: String::new(),
    }
}

#[test]
fn test_request_message_carries_intent_call_and_reason() {
    let message = request_message("sched-1", &request());
    for expected in ["request_id=\"sched-1\"", "日报推送", "每天把日报发到飞书群", "飞书 / send_message", "需要确认收件方", "还没有输出"] {
        assert!(message.contains(expected), "missing {expected}: {message}");
    }
    let (display, turn) = approval_input("sched-1", &request());
    assert_eq!(crate::utils::turn_context::visible(&turn), display);
    assert!(turn.contains("研发周会") && turn.contains("飞书 / send_message"));
    assert!(!crate::utils::turn_context::visible(&turn).contains("研发周会"));
    let prompt = request_prompt("sched-1", "日报推送");
    assert!(prompt.contains("decide") && prompt.contains("sched-1") && prompt.contains("不要向用户提问"));
}

#[test]
fn test_request_message_truncates_large_parameters() {
    let big = Request { parameters: "x".repeat(10_000), ..request() };
    let message = request_message("sched-2", &big);
    assert!(message.contains("已截断"));
    assert!(message.chars().count() < 6_000);
}

#[tokio::test]
async fn test_decide_delivers_once_and_rejects_unknown_requests() {
    let (sender, receiver) = oneshot::channel();
    pending().lock().unwrap().insert("sched-test".into(), Pending {
        conversation_id: 31, sender, task_name: "日报推送".into(),
    });
    assert!(decide(32, "sched-test", true, "来自其他会话").is_err());
    assert!(decide(31, "sched-test", true, "目标是用户指定的群").unwrap().contains("允许"));
    assert_eq!(receiver.await.unwrap(), Decision::Allow("目标是用户指定的群".into()));
    assert!(decide(31, "sched-test", false, "").unwrap_err().contains("不存在或已结束"));
}

#[tokio::test]
async fn test_decide_reports_when_run_already_ended() {
    let (sender, receiver) = oneshot::channel::<Decision>();
    drop(receiver);
    pending().lock().unwrap().insert("sched-gone".into(), Pending {
        conversation_id: 33, sender, task_name: "日报推送".into(),
    });
    assert!(decide(33, "sched-gone", false, "不在范围内").unwrap_err().contains("运行已结束"));
}

#[tokio::test]
async fn test_stopped_timeout_and_missing_decision_deny() {
    let cancel = CancellationToken::new();
    let (_tx, rx) = oneshot::channel();
    let missing = wait_for_decision(&cancel, rx, async { Ok(()) }, DECISION_TIMEOUT).await;
    assert!(matches!(missing, Decision::Deny(reason) if reason.contains("未提交")));
    let (_tx, rx) = oneshot::channel();
    let timeout = wait_for_decision(&cancel, rx, std::future::pending(), Duration::ZERO).await;
    assert!(matches!(timeout, Decision::Deny(reason) if reason.contains("未在")));
    let (tx, rx) = oneshot::channel();
    tx.send(Decision::Allow("已提交".into())).unwrap();
    cancel.cancel();
    assert_eq!(wait_for_decision(&cancel, rx, std::future::pending(), DECISION_TIMEOUT).await, stopped());
}

#[tokio::test]
async fn test_concurrent_sessions_do_not_consume_each_others_decisions() {
    let register = |id: &str, conversation_id| {
        let (sender, receiver) = oneshot::channel();
        pending().lock().unwrap().insert(id.into(), Pending {
            conversation_id, sender, task_name: "同名任务".into(),
        });
        receiver
    };
    let first = register("sched-a", 41);
    let second = register("sched-b", 42);
    assert!(decide(41, "sched-b", true, "").is_err());
    let finish = async {
        decide(42, "sched-b", false, "目标不明")?;
        decide(41, "sched-a", true, "已核实")?;
        Ok(())
    };
    let cancel = CancellationToken::new();
    assert_eq!(wait_for_decision(&cancel, first, finish, DECISION_TIMEOUT).await, Decision::Allow("已核实".into()));
    assert_eq!(second.await.unwrap(), Decision::Deny("目标不明".into()));
}
