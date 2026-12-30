use super::*;
use crate::cua::{action::Request, session::Version};
use std::sync::atomic::Ordering;

const AREA: Bounds = Bounds { x: 0, y: 0, width: 100, height: 80 };

fn ticket() -> Ticket {
    Ticket {
        cancel: Default::default(),
        epoch: Arc::default(),
        version: Version::default(),
        deadline: Instant::now() + Duration::from_secs(3),
        bounds: AREA,
        foreground_allowed: Arc::default(),
    }
}

fn node() -> Node {
    Node::new("id".into(), "会议主题".into(), [10, 10, 50, 20], false).unwrap()
}

fn sample(width: u32) -> Option<Sample> {
    Some(Sample { pixels: image::RgbImage::new(width, 80), nodes: vec![node()] })
}

fn action(id: &str) -> Action {
    Action { target_id: id.into(), kind: Kind::Type, value: Some("周会".into()), to: None }
}

fn locate(name: &str) -> Request {
    Request::Locate { point: node().center, expected_click: Some(name.into()) }
}

#[tokio::test]
async fn test_cua_capture_skips_protected_screen_and_discards_mid_capture_lock() {
    for (before, after) in [(false, false), (true, false), (true, true)] {
        let mut states = [before, after].into_iter();
        let mut captured = false;
        let frame = guarded_capture(
            || std::future::ready(states.next().unwrap().then_some(())),
            || {
                captured = true;
                Ok(image::RgbImage::new(1, 1))
            },
        )
        .await
        .unwrap();
        assert_eq!(captured, before);
        assert_eq!(frame.is_some(), before && after);
    }
}

#[test]
fn test_cua_protected_frame_clears_targets_and_changed_geometry_requires_reselection() {
    let source = source::Source::new(AREA, false).unwrap();
    capture::update_for(&source, sample(100), Instant::now()).unwrap();
    assert!(ui_tree::summarize(&source, AREA).contains("会议主题"));
    assert!(matches!(
        capture::update_for(&source, None, Instant::now()),
        Ok(capture::CaptureUpdate::Paused(_))
    ));
    assert!(ui_tree::summarize(&source, AREA).is_empty());
    assert!(capture::update_for(&source, sample(90), Instant::now()).is_err());
    assert_eq!(source.bounds().unwrap(), AREA);
}

#[tokio::test]
async fn test_cua_portal_uses_selected_stream_size_and_refuses_all_input() {
    let source = source::Source::new(AREA, true).unwrap();
    capture::update_for(&source, sample(95), Instant::now()).unwrap();
    assert_eq!(source.bounds().unwrap().width, 95);
    assert!(source.shared.nodes.read().unwrap().is_empty());
    let worker = input::Worker::new(source).unwrap();
    for request in [locate("会议主题"), Request::Act(action("id"))] {
        assert!(matches!(worker.request(request, ticket()).await, Reply::Rejected(_)));
    }
}

#[test]
fn test_cua_final_dispatch_rechecks_scope_focus_permission_and_cancellation() {
    let (reply, receiver) = oneshot::channel();
    let mut cmd = Dispatch { node: node(), action: action("id"), ticket: ticket(), reply };
    assert!(cmd.check(&node(), false).is_ok());
    cmd.ticket.foreground_allowed.store(true, Ordering::SeqCst);
    assert!(cmd.check(&node(), true).is_ok());
    cmd.ticket.foreground_allowed.store(false, Ordering::SeqCst);
    assert_eq!(cmd.check(&node(), true), Err(Reply::Rejected("foreground_required")));
    assert!(cmd.check(&Node { focused: true, ..node() }, false).is_err());
    assert!(cmd.check(&Node { key: "other".into(), ..node() }, false).is_err());
    cmd.ticket.bounds.width = 45;
    assert!(cmd.check(&node(), false).is_err());
    cmd.ticket = ticket();
    cmd.ticket.cancel.cancel();
    assert!(cmd.check(&node(), false).is_err());
    cmd.ticket = ticket();
    cmd.ticket.epoch.store(1, Ordering::SeqCst);
    assert!(cmd.check(&node(), false).is_err());
    cmd.ticket = ticket();
    cmd.ticket.deadline = Instant::now();
    assert!(cmd.check(&node(), false).is_err());
    cmd.ticket = ticket();
    cmd.node.name = "密码".into();
    assert!(cmd.check(&cmd.node, false).is_err());
    cmd.node = node();
    drop(receiver);
    assert!(cmd.check(&node(), false).is_err());
}

#[tokio::test]
async fn test_cua_only_the_last_successful_location_can_be_used_once() {
    let source = source::Source::new(AREA, false).unwrap();
    capture::update_for(&source, sample(100), Instant::now()).unwrap();
    let (sender, mut commands) = mpsc::channel(1);
    *source.shared.commands.write().unwrap() = Some(sender);
    let worker = input::Worker::new(source).unwrap();
    let Reply::Located { id, .. } = worker.request(locate("会议主题"), ticket()).await else {
        panic!()
    };
    assert!(matches!(worker.request(locate("提交"), ticket()).await, Reply::Rejected(_)));
    assert!(matches!(worker.request(Request::Act(action(&id)), ticket()).await, Reply::Status(_)));
    assert!(commands.try_recv().is_err());
    let Reply::Located { id, .. } = worker.request(locate("会议主题"), ticket()).await else {
        panic!()
    };
    let (result, _) = tokio::join!(worker.request(Request::Act(action(&id)), ticket()), async {
        let command = match commands.recv().await.unwrap() {
            Command::Act(cmd) => cmd,
            #[cfg(target_os = "macos")]
            _ => panic!("expected desktop action"),
        };
        command.check(&node(), false).unwrap();
        command.reply.send(Reply::Applied("已提交")).unwrap();
    });
    assert!(matches!(result, Reply::Applied(_)));
    assert!(matches!(worker.request(Request::Act(action(&id)), ticket()).await, Reply::Status(_)));
    assert!(commands.try_recv().is_err());
}
