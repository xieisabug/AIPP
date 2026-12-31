use super::*;
use crate::cua::action::{is_sensitive, needs_aipp_confirmation, Action, Kind};

#[test]
fn test_cua_protected_control_is_not_an_approval() {
    assert_eq!(check_control(true, true), Err("密码框需要手动操作"));
    assert_eq!(check_control(false, true), Err("目标控件已禁用"));
    assert_eq!(check_control(false, false), Ok(()));
    let mut action = Action { target_id: String::new(), kind: Kind::Click, value: None, to: None };
    assert!(!is_sensitive(&action, "继续播放视频"));
    assert!(is_sensitive(&action, "确认支付"));
    assert!(needs_aipp_confirmation(&action, "允许"));
    assert!(needs_aipp_confirmation(&action, ""));
    action.kind = Kind::Key;
    action.value = Some("Space".into());
    assert!(needs_aipp_confirmation(&action, "播放"));
}

#[test]
fn test_cua_protection_uses_explicit_workspace_list() {
    for label in [crate::cua::HOST, "config", "chat_ui", "ask", "schedule", "artifact_collections"] {
        assert_eq!(window_kind(label), Some(WindowKind::Workspace));
    }
    assert_eq!(window_kind("artifact_preview"), Some(WindowKind::Artifact));
    for label in [crate::cua::BAR, crate::cua::OVERLAY, "cua_overlay_2", "unknown"] {
        assert_eq!(window_kind(label), None);
    }
}
