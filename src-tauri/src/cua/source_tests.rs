use super::*;

fn monitor(handle: isize, x: i32, y: i32) -> Source {
    Source {
        id: handle.to_string(),
        name: format!("显示器 {handle} · 1200 × 800"),
        handle,
        window: None,
        monitor: Some(Bounds { x, y, width: 1200, height: 800 }),
        listed: Instant::now(),
        additional: vec![],
        aipp_windows: Default::default(),
    }
}

#[test]
fn test_cua_multi_monitor_keeps_negative_offsets_and_excludes_unselected_regions() {
    let all = [monitor(1, -1200, 0), monitor(2, 0, 0), monitor(3, 0, -800)];
    let selected = Source::choose(&all, "1", &["3".into()]).unwrap();
    assert_eq!(selected.name, "显示器 1、显示器 3");
    assert_eq!(
        selected.regions().reduce(Bounds::union).unwrap(),
        Bounds { x: -1200, y: -800, width: 2400, height: 1600 }
    );
    assert!(selected.includes([-1, 40]) && selected.includes([0, -800]));
    assert!(!selected.includes([0, 40]) && !selected.includes([-4, -5]));
    assert!(!selected.covers([-12, 10, 40, 40]));
    assert!(selected.covers([-100, 10, 40, 40]));
}

#[test]
fn test_cua_monitor_annotations_use_shared_pixels_without_requiring_an_action_target() {
    let all = [monitor(1, -12000, 0), monitor(2, 0, 0)];
    let selected = Source::choose(&all, "1", &["2".into()]).unwrap();
    assert!(crate::cua::input::can_annotate(&selected, [-11900, 30]));
    assert!(crate::cua::input::can_annotate(&selected, [100, 30]));
    assert!(!crate::cua::input::can_annotate(&selected, [-400, 30]));
}

#[test]
fn test_cua_monitor_selection_rejects_repeat_unknown_expired_and_mixed_tokens() {
    let mut all = [monitor(1, 0, 0), monitor(2, 1200, 0), monitor(3, 2400, 0)];
    all[1].monitor = None;
    all[1].window = Some((123, 123));
    all[2].listed -= std::time::Duration::from_secs(605);
    for key in ["1", "2", "3", "4"] {
        assert!(Source::choose(&all, "1", &[key.into()]).is_err());
    }
    assert!(Source::choose(&all, "2", &["1".into()]).is_err());
}

#[test]
fn test_cua_drawing_spans_monitors_without_extending_control_scope() {
    use crate::cua::{capture::Transform, drawing::Mark};
    let all = [monitor(1, -1200, 0), monitor(2, 0, 0)];
    let selected = Source::choose(&all, "1", &["2".into()]).unwrap();
    let bounds = selected.regions().reduce(Bounds::union).unwrap();
    let mark: Mark = serde_json::from_value(serde_json::json!({
        "shapes":[{"kind":"line","points":[[250,500],[750,500]]}]
    })).unwrap();
    let spec = mark.project(Transform::new(bounds).unwrap());
    let line = spec.shapes.into_iter().next().unwrap().resolve(&selected, bounds).unwrap();
    assert_eq!(line["points"], serde_json::json!([[-600,400],[600,400]]));
    assert!(!selected.covers([-600,400,1201,1]));
}

#[test]
fn test_cua_workspace_windows_exclude_session_controls_and_unknown_dialogs() {
    for label in [crate::cua::HOST, "chat_ui", "ask", "config", "schedule", "artifact", "artifact_preview", "artifact_collections"] {
        assert!(window_kind(label).is_some());
    }
    for label in ["cua_bar", "cua_test", "cua_overlay", "cua_overlay_2", "onboarding", "unknown"] {
        assert!(window_kind(label).is_none());
    }
    let display = monitor(1, 0, 0);
    let worker = display.clone();
    assert_eq!(window_kind("artifact_preview"), Some(WindowKind::Artifact));
    display.aipp_windows.replace(vec![(123, window_kind("config").unwrap())]);
    assert_eq!(worker.aipp_windows.kind(123), Some(WindowKind::Workspace));
    display.aipp_windows.replace(vec![]);
    assert_eq!(worker.aipp_windows.kind(123), None);
}
