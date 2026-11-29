use super::Destination;

#[test]
fn test_notification_opens_source_window_and_exact_conversation() {
    for (kind, expected, window) in [
        ("normal", Destination::Chat { id: Some(37) }, "chat_ui"),
        ("butler_contact", Destination::Contact { id: 37, assistant: 9 }, "butler_experiment"),
        ("butler_main", Destination::Main { id: 37, title: "原会话".into() }, "butler_experiment"),
        ("butler_contact_archive", Destination::History { id: 37, title: "原会话".into() }, "butler_experiment"),
        ("butler_group", Destination::Group { id: 37 }, "butler_experiment"),
        ("butler_group_member", Destination::Group { id: 22 }, "butler_experiment"),
    ] {
        let actual = Destination::for_conversation(37, kind, "原会话".into(), Some(9), Some(22));
        assert_eq!(actual.window(), window);
        assert_eq!(actual, expected);
    }
}
