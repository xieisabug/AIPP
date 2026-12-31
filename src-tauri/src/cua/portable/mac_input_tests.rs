use super::*;
use core_graphics::event::{CGEventType, CGMouseButton};
use std::sync::atomic::Ordering;

pub(super) fn ticket() -> Ticket {
    Ticket {
        cancel: Default::default(),
        epoch: Default::default(),
        version: Version::default(),
        deadline: Instant::now() + Duration::from_secs(3),
        bounds: Bounds { x: -1920, y: -200, width: 1920, height: 1080 },
        foreground_allowed: Default::default(),
    }
}

pub(super) fn visual() -> (Target, Action) {
    let target = Target {
        id: "point".into(),
        version: Version::default(),
        created: Instant::now(),
        point: [-1410, 332],
        window: Window { pid: 23, id: 99, kind: None, bounds: [-1920., -200., 1920., 1080.] },
        app: CFString::new("fixture").as_CFType(),
        ax_window: None,
        control: None,
        implicit: false,
    };
    let click = Action { target_id: target.id.clone(), kind: Kind::Click, value: None, to: None };
    (target, click)
}

#[test]
fn test_macos_document_hit_allows_coordinates_but_not_a_conflicting_control() {
    for role in ["AXWebArea", "AXGroup", "AXVideo", "AXWindow"] {
        assert!(container(role));
    }
    assert!(!container("AXButton"));
    assert!(target_matches("播放", name_at(None)));
    assert!(!target_matches("播放", "下一集"));
    let (target, mut action) = visual();
    assert!(target.validate(&action, &ticket()).is_ok());
    action.kind = Kind::Key;
    action.value = Some("space".into());
    assert!(target.validate(&action, &ticket()).is_ok());
    let mut target = target;
    target.ax_window = Some(CFString::new("window").as_CFType());
    assert!(target.validate(&action, &ticket()).is_ok());
    action.kind = Kind::Type;
    assert!(target.validate(&action, &ticket()).is_ok());
}

#[test]
fn test_macos_app_shortcuts_and_system_traps() {
    use core_graphics::event::CGEventFlags;
    for valid in ["Ctrl+A", "Ctrl+L", "Ctrl+V", "Ctrl+Enter", "Shift+Tab", "Alt+Left", "Ctrl+Shift+P",
        "Ctrl+/", "F1", "F12", "Home", "Enter", "Escape", "Space", "PageDown"] {
        assert!(chord(valid).is_some(), "{valid}");
    }
    for bad in ["Win+R", "Alt+Tab", "Alt+F4", "Alt+Space", "Ctrl+Alt+Delete", "Ctrl+Shift+Esc",
        "Ctrl+Esc", "Ctrl+Ctrl+A", "Ctrl+", "Ctrl+Space", "Ctrl+Q", "Ctrl+Shift+3", "Ctrl+Backspace", "Ctrl+Delete", ""] {
        assert!(chord(bad).is_none(), "{bad}");
    }
    assert_eq!(chord("ctrl+tab").unwrap().1, CGEventFlags::CGEventFlagControl);
    assert_eq!(chord("CTRL + L").unwrap().1, CGEventFlags::CGEventFlagCommand);
}

#[test]
fn test_macos_visual_ticket_rejects_replacement_scope_wrong_id_and_delayed_confirm() {
    let (mut target, mut action) = visual();
    let mut next = ticket();
    next.version.scope_epoch += 1;
    assert_eq!(target.validate(&action, &next), Err(CHANGED));
    next.version = target.version;
    next.bounds.x = 0;
    assert_eq!(target.validate(&action, &next), Err(CHANGED));
    action.target_id = "old".into();
    assert_eq!(target.validate(&action, &ticket()), Err(CHANGED));
    action.target_id = target.id.clone();
    target.created -= Duration::from_secs(19);
    assert_eq!(target.validate(&action, &ticket()), Err(CHANGED));
}

#[test]
fn test_macos_gate_reads_live_revocation_cancellation_and_receiver() {
    let ticket = ticket();
    let (reply, receiver) = oneshot::channel();
    let gate = Gate { ticket: &ticket, reply: &reply };
    assert!(gate.check(false).is_ok());
    assert_eq!(gate.check(true), Err(Reply::Rejected("foreground_required")));
    ticket.foreground_allowed.store(true, Ordering::SeqCst);
    assert!(gate.check(true).is_ok());
    ticket.foreground_allowed.store(false, Ordering::SeqCst);
    assert!(gate.check(true).is_err());
    drop(receiver);
    assert!(gate.check(false).is_err());
    let (reply, _receiver) = oneshot::channel();
    let gate = Gate { ticket: &ticket, reply: &reply };
    ticket.cancel.cancel();
    assert!(gate.check(false).is_err());
}

#[test]
fn test_macos_ax_press_does_not_duplicate_ambiguous_clicks() {
    assert_eq!(press_result(0), Some(APPLIED));
    assert_eq!(press_result(UNSUPPORTED), None);
    assert_eq!(press_result(NOT_IMPLEMENTED), None);
    for error in [-25204, -25202, -25211] {
        assert!(matches!(press_result(error), Some(Reply::Status(_))));
    }
}

#[test]
fn test_macos_drag_is_bounded_on_negative_origin_display() {
    let (target, mut action) = visual();
    let ticket = ticket();
    action.kind = Kind::Drag;
    action.to = Some([0, 300]);
    assert_eq!(target.validate(&action, &ticket), Err(CHANGED));
    let end = [-1, -200];
    action.to = Some(end);
    assert!(target.validate(&action, &ticket).is_ok());
    let path: Vec<_> = pointer::drag_path(target.point, end).collect();
    assert_eq!(path.last(), Some(&end));
    assert!(path.iter().all(|point| ticket.bounds.contains(point[0], point[1])));
}

#[test]
fn test_macos_pointer_pairs_and_scroll_axes() {
    use CGEventType::*;
    assert!(matches!(pointer::buttons(Kind::Click), (CGMouseButton::Left, LeftMouseDown, LeftMouseUp, 1)));
    assert!(matches!(pointer::buttons(Kind::DoubleClick), (CGMouseButton::Left, LeftMouseDown, LeftMouseUp, 2)));
    assert!(matches!(pointer::buttons(Kind::RightClick), (CGMouseButton::Right, RightMouseDown, RightMouseUp, 1)));
    assert!(matches!(pointer::buttons(Kind::MiddleClick), (CGMouseButton::Center, OtherMouseDown, OtherMouseUp, 1)));
    assert_eq!(pointer::scroll(Kind::ScrollUp), Some((6, 0)));
    assert_eq!(pointer::scroll(Kind::ScrollDown), Some((-6, 0)));
    assert_eq!(pointer::scroll(Kind::ScrollLeft), Some((0, 6)));
    assert_eq!(pointer::scroll(Kind::ScrollRight), Some((0, -6)));
}
