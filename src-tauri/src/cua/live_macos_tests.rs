use super::*;
use crate::cua::source;

const MAIN: Bounds = Bounds { x: 0, y: 0, width: 1440, height: 900 };
const RIGHT: Bounds = Bounds { x: 1440, y: 0, width: 1920, height: 1080 };
const LEFT: Bounds = Bounds { x: -1280, y: -120, width: 1280, height: 800 };

fn vision() -> VisionModel {
    VisionModel { name: "test".into(), code: "test".into(), llm_provider_id: 1 }
}

#[test]
fn test_cua_macos_external_only_rejects_other_displays_and_duplicate_tokens() {
    let list = source::display_sources(vec![(2, LEFT), (1, MAIN)], 1).unwrap();
    assert!(list[0].name.contains("主屏"));
    let external = &list[1].id;
    assert!(Source::choose(&list, external, std::slice::from_ref(external)).is_err());
    assert!(Source::choose(&list, external, &["unknown".into()]).is_err());
    let selected = Source::choose(&list, external, &[]).unwrap();
    assert_eq!(selected.bounds().unwrap(), LEFT);
    assert!(!selected.includes([0, 0]));
    assert_eq!(capture::Transform::new(LEFT).unwrap().point([10, 10]), Some([-1270, -110]));
    let live = Live::new(selected, None, vision());
    assert!(live.screen_context().contains("不能切屏"));
    assert_eq!(live.screen_index(), None);
}

#[test]
fn test_cua_macos_only_switches_between_authorized_displays_and_resets_capture() {
    let list = source::display_sources(vec![(2, RIGHT), (1, MAIN), (3, LEFT)], 1).unwrap();
    let main = &list[0].id;
    let right = &list[2].id;
    let selection = Source::choose(&list, right, std::slice::from_ref(main)).unwrap();
    let mut live = Live::new(selection, None, vision());
    live.select_monitors(Source::choose(&list, right, &[]).unwrap());
    assert_eq!(live.screen_at([-30, 50]), None);
    assert_eq!(live.screen_at([1440, 0]), Some(1));
    assert!(live.screen_context().contains("当前 N=2"));
    assert!(live.screen_context().contains("桌面中心(2400,540)"));
    assert!(!live.screen_context().contains("1280 × 800"));
    let mut desktop = Desktop::default();
    let version = desktop.start(1, Some(live)).unwrap();
    desktop.session.ready(version).unwrap();
    assert_eq!(desktop.state()["screenCount"], 2);
    assert!(desktop.switch_screen(version, 2, false, true).is_err());
    desktop.switch_screen(version, 0, false, true).unwrap();
    let active = desktop.live.as_ref().unwrap();
    assert_eq!(active.source.bounds().unwrap(), MAIN);
    assert_eq!(active.source.tiles().count(), 1);
    assert!(active.current.is_none());
    assert!(desktop.switch_screen(version, 1, false, false).is_err());
    desktop.switch_screen(desktop.session.version, 1, false, false).unwrap();
    assert_eq!(desktop.live.as_ref().unwrap().source.bounds().unwrap(), RIGHT);
}

#[test]
fn test_cua_macos_return_requires_fresh_frame_and_preserves_only_active_task_history() {
    let list = source::display_sources(vec![(1, MAIN), (2, RIGHT)], 1).unwrap();
    let selection = Source::choose(&list, &list[0].id, std::slice::from_ref(&list[1].id)).unwrap();
    let mut live = Live::new(selection, None, vision());
    live.select_monitors(Source::choose(&list, &list[0].id, &[]).unwrap());
    let mut desktop = Desktop::default();
    let version = desktop.start(1, Some(live)).unwrap();
    desktop.session.ready(version).unwrap();
    let goal = "对比两个窗口，然后回到主屏";
    desktop.submit(version, goal).unwrap();
    for index in [1, 0, 1, 0] {
        let live = desktop.live.as_mut().unwrap();
        let old_token = live.task.token.clone();
        let bounds = live.source.bounds().unwrap();
        live.current = Some(Arc::new(Frame::from_jpeg(
            "old".into(), capture::Transform::new(bounds).unwrap(), Instant::now(), vec![],
        )));
        live.task.last_point = Some((Instant::now(), [bounds.x, bounds.y]));
        desktop.switch_screen(desktop.session.version, index, true, true).unwrap();
        let live = desktop.live.as_mut().unwrap();
        assert!(old_token.is_cancelled());
        assert!(live.current.is_none() && live.task.last_point.is_none());
        assert_eq!(live.screen_index(), Some(index));
        assert_eq!(live.task.queued.as_deref(), Some(goal));
        assert!(live.trail.previews.is_empty());
        live.trail.remember(2 - index, "reference".into());
        assert!(live.screen_context().contains("本次从 N=1 开始"));
    }
    let version = desktop.session.version;
    assert!(desktop.switch_screen(version, 1, true, true).unwrap_err().contains("已暂停"));
    assert_eq!(desktop.live.as_ref().unwrap().trail.previews.len(), 1);
    desktop.switch_screen(version, 1, false, false).unwrap();
    let live = desktop.live.as_mut().unwrap();
    assert!(live.trail.visited.is_empty() && live.trail.previews.is_empty());
    live.trail.remember(1, "previous".into());
    desktop.submit(desktop.session.version, "查看浏览器").unwrap();
    assert!(desktop.live.as_ref().unwrap().trail.previews.is_empty());
    desktop.switch_screen(desktop.session.version, 0, true, true).unwrap();
    desktop.live.as_mut().unwrap().trail.remember(2, "previous".into());
    desktop.submit(desktop.session.version, "暂停").unwrap();
    let live = desktop.live.as_ref().unwrap();
    assert!(live.task.paused && live.trail.visited.is_empty() && live.trail.previews.is_empty());
}

#[test]
#[ignore = "需要至少两块处于扩展模式的显示器"]
fn test_cua_macos_connected_displays_are_selectable_without_capturing_pixels() {
    let list = source::enumerate(&[]).unwrap();
    assert!(list.len() >= 2);
    for display in &list {
        let selected = Source::choose(&list, &display.id, &[]).unwrap();
        let bounds = selected.bounds().unwrap();
        println!("{} @ ({}, {})", selected.name, bounds.x, bounds.y);
        assert!(selected.includes([bounds.x, bounds.y]));
    }
}
