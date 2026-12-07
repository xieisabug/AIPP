use super::*;

#[test]
fn test_working_directory_expands_only_home_path_prefix() {
    let home = std::env::temp_dir().join("用户 home");
    for (input, expected) in [
        ("~", home.clone()),
        ("~/project", home.join("project")),
        ("~/a/../project", home.join("a/../project")),
        ("~/~project/$UNEXPANDED", home.join("~project/$UNEXPANDED")),
    ] {
        assert_eq!(resolve(Some(input), true, || Some(home.clone())).unwrap(), expected);
    }
}

#[test]
fn test_working_directory_preserves_literal_path_boundaries() {
    for input in ["~other/project", "project/~/file", "$HOME/project", "%USERPROFILE%/project"] {
        assert_eq!(resolve(Some(input), true, || panic!("literal must not query home")).unwrap(), PathBuf::from(input));
    }
    let absolute = std::env::temp_dir().join("project");
    assert_eq!(resolve(absolute.to_str(), true, || None).unwrap(), absolute);
    #[cfg(windows)]
    {
        let home = PathBuf::from(r"C:\Users\测试");
        assert_eq!(resolve(Some(r"~\project"), true, || Some(home.clone())).unwrap(), home.join("project"));
        for input in [r"\\server\share\project", r"\\?\C:\project"] {
            assert_eq!(resolve(Some(input), true, || None).unwrap(), PathBuf::from(input));
        }
    }
    #[cfg(not(windows))]
    assert_eq!(resolve(Some(r"~\project"), true, || None).unwrap(), PathBuf::from(r"~\project"));
}

#[test]
fn test_working_directory_errors_when_required_home_is_unavailable() {
    for input in [None, Some("~"), Some("~/project")] {
        assert!(resolve(input, true, || None).unwrap_err().to_string().contains("系统未提供用户主目录"));
    }
    let home = std::env::temp_dir();
    assert_eq!(resolve(None, true, || Some(home.clone())).unwrap(), home);
}

#[test]
fn test_working_directory_codex_preserves_literal_tilde() {
    for input in ["~", "~/project", r"~\project"] {
        assert_eq!(resolve(Some(input), false, || panic!("literal Codex path must not query home")).unwrap(), PathBuf::from(input));
    }
}

#[cfg(unix)]
#[test]
fn test_working_directory_preserves_non_unicode_home() {
    use std::os::unix::ffi::OsStringExt;
    let home = PathBuf::from(std::ffi::OsString::from_vec(b"/home/user\xff".to_vec()));
    assert_eq!(resolve(Some("~/project"), true, || Some(home.clone())).unwrap(), home.join("project"));
}

#[test]
fn test_driver_multi_workspace_capability_matrix() {
    assert!(driver_supports_multi_workspace("claude_sdk"));
    assert!(driver_supports_multi_workspace("codex_app_server"));
    assert!(!driver_supports_multi_workspace("acp"));
    assert!(!driver_supports_multi_workspace("pi"));
    for driver in ["kiro", "cursor", "opencode", "antigravity"] {
        assert!(driver_supports_multi_workspace(driver), "{driver}");
    }
}

#[test]
fn test_apply_conversation_overrides_preserves_primary_and_handles_removed_tombstone() {
    use crate::db::workspace_db::{normalize_slot_key, ConversationWorkspaceRecord};

    let base = ConversationWorkspaces {
        primary: Some(PathBuf::from("E:/repos/app")),
        additional: vec![PathBuf::from("E:/repos/lib")],
        slots: vec![
            ResolvedWorkspaceSlot {
                slot_key: normalize_slot_key("E:/repos/app"),
                path: "E:/repos/app".to_string(),
                is_primary: true,
                worktree_id: None,
                trusted: true,
                source: "assistant_default".to_string(),
            },
            ResolvedWorkspaceSlot {
                slot_key: normalize_slot_key("E:/repos/lib"),
                path: "E:/repos/lib".to_string(),
                is_primary: false,
                worktree_id: None,
                trusted: true,
                source: "assistant_default".to_string(),
            },
        ],
    };

    let overrides = vec![
        // Replace primary with worktree
        ConversationWorkspaceRecord {
            id: 1,
            conversation_id: 10,
            slot_key: normalize_slot_key("E:/repos/app"),
            path: "E:/worktrees/app-feat".to_string(),
            worktree_id: Some(99),
            is_primary: true,
            sort_order: 0,
            origin: "override".to_string(),
            trusted: true,
            updated_at: String::new(),
        },
        // Remove secondary default via tombstone
        ConversationWorkspaceRecord {
            id: 2,
            conversation_id: 10,
            slot_key: normalize_slot_key("E:/repos/lib"),
            path: "E:/repos/lib".to_string(),
            worktree_id: None,
            is_primary: false,
            sort_order: 1,
            origin: "removed".to_string(),
            trusted: false,
            updated_at: String::new(),
        },
        // Add a third workspace
        ConversationWorkspaceRecord {
            id: 3,
            conversation_id: 10,
            slot_key: normalize_slot_key("E:/repos/shared"),
            path: "E:/repos/shared".to_string(),
            worktree_id: None,
            is_primary: false,
            sort_order: 2,
            origin: "added".to_string(),
            trusted: true,
            updated_at: String::new(),
        },
    ];

    let resolved = apply_conversation_overrides(base, &overrides, false).unwrap();
    assert_eq!(resolved.primary, Some(PathBuf::from("E:/worktrees/app-feat")));
    assert_eq!(resolved.additional, vec![PathBuf::from("E:/repos/shared")]);
    assert_eq!(resolved.slots.len(), 2);
    assert_eq!(resolved.slots[0].worktree_id, Some(99));
    assert!(resolved.slots[0].is_primary);
    assert!(!resolved.slots[1].is_primary);
    assert!(resolved.replacement_is_primary(&normalize_slot_key("E:/repos/app")));
    assert!(!resolved.replacement_is_primary(&normalize_slot_key("E:/repos/shared")));
}
