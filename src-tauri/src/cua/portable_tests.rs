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

fn sample(width: u32) -> Snapshot {
    let mut tree = Tree::default();
    tree.nodes.push(node());
    Ok(Sample { pixels: image::RgbImage::new(width, 80), tree })
}

fn action(id: &str) -> Action {
    Action { target_id: id.into(), kind: Kind::Type, value: Some("周会".into()), to: None }
}

fn locate(name: &str) -> Request {
    Request::Locate {
        point: node().center, expected_click: Some(name.into()),
        #[cfg(windows)]
        visual_click: false,
        #[cfg(target_os = "macos")]
        focus_window: None,
    }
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
#[cfg(target_os = "macos")]
fn test_cua_macos_single_window_cannot_expand_to_a_screen() {
    let mut list = source::display_sources(vec![(2, AREA)], 2).unwrap();
    let mut window = source::Source::new(AREA, false).unwrap();
    window.native_id = 10;
    window.window = Some((32, 88));
    list.push(window);
    for (first, other) in [(0, 1), (1, 0), (1, 1)] {
        assert!(source::Source::choose(&list, &list[first].id, std::slice::from_ref(&list[other].id)).is_err());
    }
    let chosen = source::Source::choose(&list, &list[1].id, &[]).unwrap();
    assert_eq!(chosen.window, Some((32, 88)));
    assert_eq!(chosen.native_id, 10);
    assert!(chosen.additional.is_empty());
}

#[test]
#[cfg(target_os = "macos")]
fn test_cua_macos_empty_tree_uses_only_a_shared_keyboard_anchor() {
    let source = source::Source::new(AREA, false).unwrap();
    for center in [None, Some([100, 40]), Some([50, 40])] {
        let tree = Tree { center, ..Tree::default() };
        let frame = Sample { pixels: image::RgbImage::new(100, 80), tree };
        capture::update_for(&source, Ok(frame), Instant::now()).unwrap();
        for kind in [Kind::Type, Kind::Key] {
            assert_eq!(ui_tree::focused_point(&source, kind), center.filter(|point| *point == [50, 40]));
        }
        assert_eq!(ui_tree::focused_point(&source, Kind::Click), None);
    }
}

#[test]
#[cfg(target_os = "macos")]
fn test_cua_macos_center_for_keyboard_only_and_evidence_cleared_on_pause() {
    let source = source::Source::new(AREA, false).unwrap();
    let mut frame = sample(100).unwrap();
    frame.tree.identity = Some((123, "测试窗口".into()));
    frame.tree.center = Some([50, 40]);
    capture::update_for(&source, Ok(frame), Instant::now()).unwrap();
    assert_eq!(ui_tree::focused_point(&source, Kind::Key), Some([50, 40]));
    assert_eq!(ui_tree::focused_point(&source, Kind::Type), Some([50, 40]));
    assert_eq!(ui_tree::focused_point(&source, Kind::Click), None);
    assert_eq!(ui_tree::planning_summary(&source, AREA, "主题").1.unwrap().window, 123);
    capture::update_for(&source, Err("暂停"), Instant::now()).unwrap();
    assert_eq!(ui_tree::focused_point(&source, Kind::Key), None);
    assert!(ui_tree::planning_summary(&source, AREA, "主题").1.is_none());
}

#[test]
fn test_cua_protected_frame_clears_targets_and_changed_geometry_requires_reselection() {
    let source = source::Source::new(AREA, false).unwrap();
    capture::update_for(&source, sample(100), Instant::now()).unwrap();
    assert!(ui_tree::summarize(&source, AREA).contains("会议主题"));
    assert!(matches!(
        capture::update_for(&source, Err("无法核实前台焦点"), Instant::now()),
        Ok(capture::CaptureUpdate::Paused("无法核实前台焦点"))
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
    assert!(source.shared.tree.read().unwrap().nodes.is_empty());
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
    let Reply::Located { id, .. } = worker.request_node(locate("会议主题"), ticket()).await else {
        panic!()
    };
    assert!(matches!(worker.request_node(locate("提交"), ticket()).await, Reply::Rejected(_)));
    assert!(matches!(worker.request_node(Request::Act(action(&id)), ticket()).await, Reply::Status(_)));
    assert!(commands.try_recv().is_err());
    let Reply::Located { id, .. } = worker.request_node(locate("会议主题"), ticket()).await else {
        panic!()
    };
    let (result, _) = tokio::join!(worker.request_node(Request::Act(action(&id)), ticket()), async {
        let command = match commands.recv().await.unwrap() {
            Command::Act(cmd) => cmd,
            #[cfg(target_os = "macos")]
            _ => panic!("expected desktop action"),
        };
        command.check(&node(), false).unwrap();
        command.reply.send(Reply::Applied("已提交")).unwrap();
    });
    assert!(matches!(result, Reply::Applied(_)));
    assert!(matches!(worker.request_node(Request::Act(action(&id)), ticket()).await, Reply::Status(_)));
    assert!(commands.try_recv().is_err());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn test_cua_macos_empty_tree_still_dispatches_visual_point() {
    let source = source::Source::new(AREA, false).unwrap();
    let (sender, mut commands) = mpsc::channel(1);
    *source.shared.commands.write().unwrap() = Some(sender);
    let worker = input::Worker::new(source).unwrap();
    let (result, _) = tokio::join!(worker.request(locate("播放"), ticket()), async {
        let Command::Input { job: Request::Locate { point, expected_click, .. }, reply, .. } =
            commands.recv().await.unwrap() else { panic!("missing native locate") };
        assert_eq!(point, node().center);
        assert_eq!(expected_click.as_deref(), Some("播放"));
        reply.send(Reply::Located { id: "visual".into(), name: String::new(), aipp: false, surface: None }).unwrap();
    });
    assert!(matches!(result, Reply::Located { name, .. } if name.is_empty()));
}
