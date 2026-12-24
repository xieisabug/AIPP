use super::*;

#[test]
fn test_notification_topics_route_only_requested_hints() {
    let mut topics = Topics { sync: false, webhooks: false };
    let event = "event: sync\ndata: {\"cursor\":42}";
    let hook = "event: webhook_ready\ndata: {}";
    assert!(!topics.active());
    topics.webhooks = true;
    assert!(topics.active());
    assert_eq!(topics.parse(event), None);
    assert_eq!(topics.parse(hook), Some(Hint::Webhook));
    topics.sync = true;
    assert_eq!(topics.parse(event), Some(Hint::Sync(42)));
    assert_eq!(topics.parse(hook), Some(Hint::Webhook));
    topics.webhooks = false;
    assert_eq!(topics.parse(hook), None);
    assert_eq!(topics.parse(": ping"), None);
    assert_eq!(topics.parse("event: ready\ndata: 90"), Some(Hint::Ready(90)));
}

#[test]
fn test_notification_frames_survive_fragmentation_and_reconnect_delay_is_bounded() {
    let mut buffer = String::from(": ping\r\n\r");
    assert_eq!(take_frame(&mut buffer), None);
    buffer.push_str("\nevent: webhook_ready\ndata: {}\n\nevent: sy");
    assert_eq!(take_frame(&mut buffer).as_deref(), Some(": ping"));
    assert_eq!(take_frame(&mut buffer).as_deref(), Some("event: webhook_ready\ndata: {}"));
    assert_eq!(buffer, "event: sy");
    for n in [0, 1, 5, 10, u32::MAX] {
        assert!((Duration::from_secs(1)..=Duration::from_secs(60)).contains(&retry_delay(n)));
    }
}
