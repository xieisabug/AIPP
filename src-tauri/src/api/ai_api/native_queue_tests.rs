use super::wait_for_interrupted_turn;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn test_native_queue_cancel_interrupt_before_delivery_prevents_submission() {
    let queue = crate::api::ai::agent_driver::queued_permission_fixture::Queue::new();
    let repo = queue.db.queued_message_repo().unwrap();
    let id = repo.enqueue(queue.cid, "interrupt", "{}", "补充", 1).unwrap().id;
    queue.dequeue(id);
    assert_eq!(repo.list_queued_by_conversation(queue.cid).unwrap()[0].id, id);
    assert!(!super::withdraw(&queue.db, queue.cid + 1, id).await.unwrap());
    assert!(super::withdraw(&queue.db, queue.cid, id).await.unwrap());
    let result = super::DELIVERY.scope(Some((id, Default::default())), super::begin_delivery(&queue.db)).await;
    assert!(result.is_err());
    assert!(repo.list_queued_by_conversation(queue.cid).unwrap().is_empty());
    let normal = queue.enqueue("{}");
    assert!(!super::withdraw(&queue.db, queue.cid, normal).await.unwrap());
}

#[tokio::test]
async fn test_native_queue_cancel_waits_for_inflight_receipt_and_honors_its_outcome() {
    let queue = crate::api::ai::agent_driver::queued_permission_fixture::Queue::new();
    let repo = queue.db.queued_message_repo().unwrap();
    for delivered in [true, false] {
        let id = repo.enqueue(queue.cid, "interrupt", "{}", "补充", 1).unwrap().id;
        queue.dequeue(id);
        let delivery = Some((id, Default::default()));
        super::DELIVERY.scope(delivery.clone(), super::begin_delivery(&queue.db)).await.unwrap();
        let cancel = super::withdraw(&queue.db, queue.cid, id);
        tokio::pin!(cancel);
        tokio::select! {
            biased;
            _ = &mut cancel => panic!("withdraw raced ahead of the receipt"),
            _ = std::future::ready(()) => {}
        }
        if delivered { repo.finish_dispatch(id).unwrap(); } else { repo.pause_dispatch(id).unwrap(); }
        drop(delivery);
        assert_eq!(cancel.await.unwrap(), !delivered);
    }
}

#[test]
fn test_native_queue_restart_pauses_unadmitted_input_and_keeps_admitted_input_in_history() {
    let queue = crate::api::ai::agent_driver::queued_permission_fixture::Queue::new();
    let repo = queue.db.queued_message_repo().unwrap();
    for key in ["saved", "waiting"] {
        let json = serde_json::json!({"client_request_id": key}).to_string();
        let id = repo.enqueue(queue.cid, "interrupt", &json, key, 1).unwrap().id;
        queue.dequeue(id);
    }
    queue.conn.execute("INSERT INTO message(conversation_id,message_type,content,created_time,metadata_json)
        VALUES (?1,'user','saved',CURRENT_TIMESTAMP,?2)", rusqlite::params![queue.cid, r#"{"client_request_id":"saved"}"#]).unwrap();
    repo.recover_interrupted_dispatches().unwrap();
    let pending = repo.list_queued_by_conversation(queue.cid).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!((&*pending[0].prompt, &*pending[0].status), ("waiting", "paused"));
}

#[test]
fn test_composer_queue_uses_its_existing_steering_drivers() {
    for driver in ["codex_app_server", "pi"] {
        assert!(super::supports_composer_steer(driver), "{driver}");
    }
    for driver in ["claude_sdk", "acp", "cursor", "opencode", "kiro", "antigravity"] {
        assert!(!super::supports_composer_steer(driver), "{driver}");
    }
}

#[tokio::test]
async fn test_native_queue_interrupt_waits_for_terminal_after_cancel_ack() {
    let (terminal, settled) = oneshot::channel();
    let acknowledged = AtomicBool::new(false);
    let stop = CancellationToken::new();
    let cancel = async { acknowledged.store(true, Ordering::SeqCst); Ok(()) };
    let mut waiting = Box::pin(wait_for_interrupted_turn(cancel, settled, &stop, "acp", "run1"));
    tokio::select! {
        biased;
        _ = &mut waiting => panic!("cancel acknowledgement started the next turn prematurely"),
        _ = std::future::ready(()) => {}
    }
    assert!(acknowledged.load(Ordering::SeqCst));
    terminal.send(Ok(())).unwrap();
    waiting.await.unwrap();
}

#[tokio::test]
async fn test_native_queue_stop_wins_over_a_delayed_terminal() {
    let (terminal, settled) = oneshot::channel();
    let stop = CancellationToken::new();
    terminal.send(Ok(())).unwrap();
    stop.cancel();
    let result = wait_for_interrupted_turn(async { panic!("must not cancel twice") }, settled, &stop, "cursor", "run2").await;
    assert!(result.unwrap_err().to_string().contains("用户已停止"));
}

#[tokio::test]
async fn test_native_queue_finished_turn_does_not_interrupt_next_prompt() {
    let (terminal, settled) = oneshot::channel();
    terminal.send(Ok(())).unwrap();
    wait_for_interrupted_turn(async { panic!("turn already settled") }, settled, &CancellationToken::new(), "claude_sdk", "run3").await.unwrap();
}

/// An actor failure after a successful cancel acknowledgement must wake the original
/// handoff with its error. A terminal from an older actor cannot settle it.
#[tokio::test]
async fn test_native_queue_actor_failure_reaches_waiting_handoff() {
    let conversation = -55001;
    let (terminal, settled) = oneshot::channel();
    let stop = CancellationToken::new();
    super::HANDOFFS.lock().unwrap().insert(conversation, super::Handoff {
        queue_id: None, stop: stop.clone(), run: "original".into(), terminal: Some(terminal),
    });
    let mut waiting = Box::pin(wait_for_interrupted_turn(async { Ok(()) }, settled, &stop, "antigravity", "original"));
    tokio::select! {
        biased;
        _ = &mut waiting => panic!("cancel acknowledgement ended the wait"),
        _ = std::future::ready(()) => {}
    }
    assert!(!super::resolve_handoff(conversation, "older", Ok(())));
    assert!(super::resolve_handoff(conversation, "original", Err(super::AppError::ProviderError("native session exited".into()))));
    assert!(!super::resolve_handoff(conversation, "original", Ok(())));
    let result = tokio::time::timeout(std::time::Duration::from_secs(1), waiting).await.unwrap();
    super::HANDOFFS.lock().unwrap().remove(&conversation);
    assert!(result.unwrap_err().to_string().contains("native session exited"));
}
