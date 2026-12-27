use super::*;
use crate::cua::{capture::Transform, source::Bounds};

fn frame(color: u8) -> Arc<Frame> {
    let bounds = Bounds { x: 0, y: 0, width: 1280, height: 720 };
    Arc::new(Frame::from_jpeg(String::new(), Transform::new(bounds).unwrap(), Instant::now(), vec![color]))
}

#[test]
fn test_cua_observation_same_screen_idle_and_backpressure() {
    let mut observer = Observer::default();
    let start = Instant::now();
    assert!(observer.due(&frame(0), start));
    observer.used(frame(0));
    observer.sent.push_back(start);
    assert!(!observer.due(&frame(0), start + Duration::from_secs(90)));
    assert!(observer.due(&frame(1), start + Duration::from_secs(91)));
    observer.queries = 1;
    assert!(!observer.due(&frame(2), start + Duration::from_secs(92)));
    let token = CancellationToken::new();
    observer.in_flight = Some(token.clone());
    observer.reset();
    assert!(token.is_cancelled());
    assert!(observer.due(&frame(0), start + Duration::from_secs(93)));
}

#[test]
fn test_cua_animation_limit_and_stale_observation() {
    let mut observer = Observer::default();
    let start = Instant::now();
    observer.sent.extend([start; 12]);
    assert!(!observer.due(&frame(1), start + Duration::from_secs(59)));
    assert!(observer.due(&frame(1), start + Duration::from_secs(60)));
    observer.description = Some("旧画面".into());
    observer.accept(Some(&frame(0)), &frame(1));
    assert!(observer.description.is_none());
    assert_eq!(observer.serial, 1);
}
