use super::*;
use crate::cua::{action::Action, bounds::Bounds};

const BOUNDS: Bounds = Bounds { x: -640, y: 0, width: 640, height: 360 };
const POINT: [i32; 2] = [-320, 180];
const SURFACE: Surface = Surface { window: 41, pid: 42, bounds: BOUNDS, control: false };

fn spec(kind: Kind) -> ActSpec {
    ActSpec {
        focus: Some(Focus { window: 41, point: None }),
        target: None,
        to_target: None,
        point: Some(POINT),
        action: Action { target_id: String::new(), kind, value: None, to: None },
    }
}

fn frame(sampled: Instant, value: u8, fullscreen: bool) -> Frame {
    let pixels = image::RgbImage::from_fn(640, 360, |column, row| {
        let video = (200..440).contains(&column) && (80..280).contains(&row);
        image::Rgb([if video || fullscreen { value } else { 0 }; 3])
    });
    Frame::from_pixels(pixels, Transform::new(BOUNDS).unwrap(), sampled)
}

fn click() -> Target {
    Target::new(&spec(Kind::Click), POINT, Some(SURFACE), "", false).unwrap()
}

fn retry(first: &Frame, second: &Frame) -> Motion {
    let mut initial = Motion::default();
    assert!(!first.stable_at(second, POINT));
    assert!(!initial.pin(&click(), first, second));
    assert!(!initial.pinned);
    Motion { previous: initial.next, ..Default::default() }
}

#[test]
fn test_motion_replans_once_then_pins_video_and_carousel_through_dispatch() {
    for fullscreen in [false, true] {
        let now = Instant::now();
        let first = frame(now - Duration::from_secs(4), 10, fullscreen);
        let second = frame(now - Duration::from_secs(2), 100, fullscreen);
        let third = frame(now - Duration::from_secs(1), 180, fullscreen);
        let latest = frame(now, 240, fullscreen);
        let mut motion = retry(&first, &second);
        let mut target = click();
        target.point[0] += 4;
        assert!(motion.pin(&target, &second, &third));
        assert!(motion.pin(&target, &second, &latest));
        assert!(motion.pinned && motion.next.is_none());
        assert!(!second.stable_at(&latest, POINT));
        assert!(!Motion::default().pin(&target, &third, &latest));
    }
}

#[test]
fn test_motion_rejects_reused_samples_expired_plans_and_scene_replacement() {
    let now = Instant::now();
    let first = frame(now - Duration::from_secs(4), 10, false);
    let second = frame(now - Duration::from_secs(2), 100, false);
    let page = frame(now, 200, true);
    let mut motion = retry(&first, &second);
    assert!(!motion.pin(&click(), &first, &second));
    assert!(!motion.pin(&click(), &second, &second));
    assert!(!motion.pin(&click(), &second, &page));
    let mut shifted = frame(now, 200, false);
    shifted.transform.bounds.x += 1;
    assert!(!motion.pin(&click(), &second, &shifted));
    motion.previous.as_mut().unwrap().sampled = now - Duration::from_secs(10);
    assert!(!motion.repeats(&click(), &second));
}

#[test]
fn test_motion_before_input_preserves_stable_targets_and_rechecks_pinned_scene() {
    let now = Instant::now();
    let first = frame(now - Duration::from_secs(4), 10, false);
    let second = frame(now - Duration::from_secs(2), 100, false);
    let third = frame(now - Duration::from_secs(1), 180, false);
    let page = frame(now, 240, true);
    let mut motion = Motion::default();
    assert!(accepts_point(&first, &second, [-630, 10], None, None));
    assert!(!accepts_point(&first, &second, POINT, None, Some(&click())));
    assert!(!accepts_point(&first, &second, POINT, Some(&mut motion), None));
    assert!(motion.next.is_none());
    assert!(!accepts_point(&first, &second, POINT, Some(&mut motion), Some(&click())));
    let mut retry = Motion { previous: motion.next, ..Default::default() };
    assert!(accepts_point(&second, &third, POINT, Some(&mut retry), Some(&click())));
    assert!(!accepts_point(&second, &page, POINT, Some(&mut retry), Some(&click())));
    assert!(retry.next.is_none());
}

#[test]
fn test_motion_requires_same_native_target_focus_action_and_nearby_point() {
    let baseline = click();
    for change in [
        (|target: &mut Target| target.surface.window += 1) as fn(&mut Target),
        |target| target.surface.pid += 1,
        |target| target.surface.bounds.x += 1,
        |target| target.surface.control = true,
        |target| target.focus.window += 1,
        |target| target.focus.point = Some(POINT),
        |target| target.name = "其他按钮".into(),
        |target| target.requested = Some("其他按钮".into()),
        |target| target.kind = Kind::Move,
        |target| target.point[0] += 50,
    ] {
        let mut target = click();
        change(&mut target);
        assert!(!baseline.matches(&target));
    }
}

#[test]
fn test_motion_excludes_sensitive_review_drag_and_unverified_targets() {
    for kind in [Kind::Type, Kind::Key, Kind::Drag, Kind::DoubleClick, Kind::RightClick, Kind::MiddleClick, Kind::Focus] {
        assert!(!Target::eligible(&spec(kind)));
    }
    let mut action = spec(Kind::Click);
    assert!(Target::new(&action, POINT, None, "", false).is_none());
    assert!(Target::new(&action, POINT, Some(SURFACE), "", true).is_none());
    let local = Surface { pid: std::process::id(), ..SURFACE };
    assert!(Target::new(&action, POINT, Some(local), "", false).is_none());
    for name in ["支付", "提交", "删除", "密码"] {
        assert!(Target::new(&action, POINT, Some(SURFACE), name, false).is_none());
    }
    action.target = Some("购买".into());
    assert!(Target::new(&action, POINT, Some(SURFACE), "视频", false).is_none());
    action.target = None;
    action.focus = None;
    assert!(Target::new(&action, POINT, Some(SURFACE), "", false).is_none());
}
