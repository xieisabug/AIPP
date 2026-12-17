use super::*;

#[test]
fn unattended_kind_covers_only_background_runs() {
    assert_eq!(UnattendedKind::of("butler_proactive_run"), Some(UnattendedKind::Proactive));
    assert_eq!(UnattendedKind::of("scheduled_run"), Some(UnattendedKind::Scheduled));
    assert_eq!(UnattendedKind::of("scheduled_approval"), Some(UnattendedKind::Approval));
    for kind in ["", "normal", "butler_main", "butler_task", "butler_contact", "butler_group_member"] {
        assert_eq!(UnattendedKind::of(kind), None, "{kind}");
    }
}

#[test]
fn stricter_user_choices_are_kept_and_wider_ones_become_auto_review() {
    for kept in ["default", "dontAsk", "plan"] {
        assert_eq!(claude_permission_mode(Some(kept)), kept);
    }
    for widened in [None, Some("acceptEdits"), Some("auto"), Some("bypassPermissions")] {
        assert_eq!(claude_permission_mode(widened), "auto", "{widened:?}");
    }
    assert_eq!(antigravity_mode(Some("default")), "default");
    assert_eq!(antigravity_mode(Some("plan")), "plan");
    for widened in [None, Some("auto_edit"), Some("auto"), Some("yolo")] {
        assert_eq!(antigravity_mode(widened), "auto", "{widened:?}");
    }
}

#[test]
fn codex_keeps_aipp_as_reviewer_inside_a_bounded_sandbox() {
    assert_eq!(codex_approval_policy(Some("untrusted")), "untrusted");
    for other in [None, Some("on-request"), Some("never")] {
        assert_eq!(codex_approval_policy(other), "on-request", "{other:?}");
    }
    assert_eq!(codex_sandbox(Some("read-only")), "read-only");
    for other in [None, Some("workspace-write"), Some("danger-full-access")] {
        assert_eq!(codex_sandbox(other), "workspace-write", "{other:?}");
    }
    assert_eq!(CODEX_APPROVALS_REVIEWER, "user");
}

#[test]
fn drivers_without_auto_review_ask_every_time() {
    assert_eq!(native_wire_permission("pi", None), Some(("pi_approval", "all")));
    assert_eq!(native_wire_permission("kiro", None), Some(("kiro_autopilot", "off")));
    assert_eq!(native_wire_permission("opencode", None), Some(("opencode_permission", "ask")));
    assert_eq!(native_wire_permission("cursor", None), Some(("cursor_auto_review", "on")));
    assert_eq!(native_wire_permission("antigravity", Some("yolo")), Some(("antigravity_mode", "auto")));
    assert_eq!(native_wire_permission("acp", None), None);
}

#[test]
fn only_silent_auto_reviews_get_the_aipp_fallback() {
    assert!(needs_operation_fallback("cursor", None));
    assert!(needs_operation_fallback("claude_sdk", None));
    assert!(needs_operation_fallback("claude_sdk", Some("bypassPermissions")));
    assert!(!needs_operation_fallback("claude_sdk", Some("default")));
    assert!(!needs_operation_fallback("claude_sdk", Some("plan")));
    for driver in ["codex_app_server", "antigravity", "pi", "kiro", "opencode", "acp"] {
        assert!(!needs_operation_fallback(driver, None), "{driver}");
    }
}
