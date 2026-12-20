use super::is_normal_reply;

#[test]
fn test_taskbar_unread_only_counts_visible_normal_replies() {
    assert!(is_normal_reply("normal", false, Some(1), "完成"));
    assert!(is_normal_reply("normal_archive", false, Some(1), "完成"));
    assert!(!is_normal_reply("normal", true, Some(1), "完成"));
    assert!(!is_normal_reply("normal", false, None, "完成"));
    for body in ["  ", "\n[[NO_REPLY]] "] {
        assert!(!is_normal_reply("normal", false, Some(1), body));
    }
    for kind in ["butler_main", "butler_contact", "butler_group_member", "scheduled_run", "butler_task"] {
        assert!(!is_normal_reply(kind, false, Some(1), "完成"), "{kind}");
    }
}
