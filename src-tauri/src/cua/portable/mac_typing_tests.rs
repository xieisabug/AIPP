use super::*;
use super::super::tests::{ticket, visual};

fn typing(implicit: bool) -> (Target, Action) {
    let (mut target, mut action) = visual();
    target.implicit = implicit;
    action.kind = Kind::Type;
    action.value = Some("产品周会".into());
    (target, action)
}

fn control(role: &str, name: &str) -> Control {
    Control {
        object: CFString::new(name).as_CFType(), role: role.into(), name: name.into(),
        rect: Some([-1510, 300, 320, 48]),
    }
}

#[test]
fn test_macos_direct_write_requires_native_edit_path_not_web_or_unknown() {
    let native = |roles: &[&str]| {
        let mut parents = roles.iter();
        native_path(|| parents.next().map(|role| (*role).to_owned()))
    };
    assert!(native(&["AXGroup", "AXScrollArea", "AXWindow"]));
    assert!(!native(&["AXGroup", "AXWebArea", "AXWindow"]));
    assert!(!native(&["AXUnknown", "AXWindow"]));
    assert!(!native(&["AXGroup"]));
    assert!(!native_path(|| Some("AXGroup".into())));
}

#[test]
fn test_macos_keyboard_empty_tree_does_not_click_window_center_or_clear_selection() {
    let (mut target, mut action) = typing(true);
    assert!(target.validate(&action, &ticket()).is_ok());
    assert_eq!(route(&target, action.kind), Ok(Route::Current));
    assert!(check_recipient(&target, Route::Current, None, &action).is_ok());
    target.control = Some(control("AXWebArea", "会议室预约"));
    assert_eq!(route(&target, action.kind), Ok(Route::Current));
    assert_eq!(check_recipient(&target, Route::Current, None, &action), Err(UNVERIFIED));
    action.kind = Kind::Key;
    action.value = Some("Ctrl+A".into());
    assert_eq!(route(&target, action.kind), Ok(Route::Current));
    action.kind = Kind::Click;
    action.value = None;
    assert_eq!(target.validate(&action, &ticket()), Err(CHANGED));
}

#[test]
fn test_macos_coordinate_typing_clicks_once_and_checks_new_field() {
    let (mut target, action) = typing(false);
    assert_eq!(route(&target, action.kind), Ok(Route::ClickOnce));
    assert!(check_recipient(&target, Route::ClickOnce, None, &action).is_ok());
    let mut field = control("AXTextField", "会议主题");
    assert!(check_recipient(&target, Route::ClickOnce, Some(&field), &action).is_ok());
    field.rect = Some([-1510, 380, 320, 48]);
    assert_eq!(check_recipient(&target, Route::ClickOnce, Some(&field), &action), Err(UNVERIFIED));
    for field in [control("AXButton", "提交"), control("AXTextField", "验证码")] {
        assert!(check_recipient(&target, Route::ClickOnce, Some(&field), &action).is_err());
    }
    target.control = Some(control("AXButton", "重置表单"));
    assert!(route(&target, action.kind).is_err());
}

#[test]
fn test_macos_typing_known_edit_requires_same_focused_field() {
    let (mut target, action) = typing(false);
    target.control = Some(control("AXTextField", "会议主题"));
    assert_eq!(route(&target, action.kind), Ok(Route::FocusEdit));
    assert!(check_recipient(&target, Route::FocusEdit, target.control.as_ref(), &action).is_ok());
    let other = control("AXTextField", "联系人");
    assert_eq!(check_recipient(&target, Route::FocusEdit, Some(&other), &action), Err(UNVERIFIED));
    target.implicit = true;
    assert_eq!(route(&target, action.kind), Ok(Route::Current));
}

#[test]
fn test_macos_typing_allows_placeholder_to_disappear_but_not_a_new_field() {
    let before = control("AXTextField", "会议主题");
    let mut after = control("AXTextField", "会议主题");
    after.name.clear();
    assert!(same_recipient(Some(&before), Some(&after)));
    after.name = "验证码".into();
    assert!(!same_recipient(Some(&before), Some(&after)));
    after.name.clear();
    after.object = CFString::new("联系人").as_CFType();
    assert!(!same_recipient(Some(&before), Some(&after)));
}

#[test]
fn test_macos_typing_unknown_field_rejects_partial_scope_and_aipp() {
    for implicit in [true, false] {
        let (mut target, action) = typing(implicit);
        target.window.bounds[0] -= 1.;
        assert_eq!(target.validate(&action, &ticket()), Err(OUTSIDE));
        target.window.bounds[0] += 1.;
        target.window.kind = Some(protection::WindowKind::Workspace);
        assert_eq!(target.validate(&action, &ticket()), Err(UNVERIFIED));
        target.control = Some(control("AXWebArea", "聊天"));
        assert!(route(&target, action.kind).is_err());
    }
}
