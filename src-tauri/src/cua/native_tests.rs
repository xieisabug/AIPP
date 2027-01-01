use super::*;

#[test]
fn test_window_commands_do_not_require_an_edit_at_the_focus_point() {
    for key in [
        " Win ", "Esc", "Escape", "Tab", "Shift+Tab", "Enter", "Return", "Ctrl+Enter",
        "Home", "End", "PageUp", "PgUp", "PageDown", "PgDn", "Left", "Right", "Up",
        "Down", "Ctrl+Left", "Shift+End", "Ctrl+A", "Control + L", "Ctrl+F", "Alt+D",
        "Alt+Left", "Ctrl+Shift+P", "Ctrl+Tab", "Ctrl+/", "Insert", "Ctrl+Ins",
    ] {
        assert!(window_command(key), "{key}");
    }
    for number in 1..=12 {
        assert!(window_command(&format!("F{number}")));
    }
    for key in [
        "a", "Shift+A", "7", "Space", "Shift+/", "Minus", "Ctrl+Alt+Q", "Backspace",
        "Delete", "Shift+Del", "Ctrl+Backspace", "Ctrl+V", "Ctrl+Shift+V", "Shift+Insert",
        "Ctrl+X", "Ctrl+Z", "Ctrl+Y", "Win+R", "Alt+Tab", "Ctrl+Alt+Delete", "",
    ] {
        assert!(!window_command(key), "{key}");
    }
}

#[test]
fn test_cua_physical_pointer_negative_monitor_and_drag() {
    assert_eq!(normalize(-1920, -1920, 3840), Some(8));
    assert_eq!(normalize(1920, -1920, 3840), None);
    assert_eq!(normalize(-1921, -1920, 3840), None);
    let points = path([-120, 180], [203, 211]);
    assert_eq!(points.last(), Some(&[203, 211]));
    assert!(points.windows(2).all(|pair| pair[0][0] < pair[1][0]));
    let b = Bounds { x: -1920, y: -200, width: 3840, height: 1280 };
    let sample = movement([0, 0], b).unwrap();
    let mi = unsafe { sample.Anonymous.mi };
    assert!(mi.dwFlags.contains(MOUSEEVENTF_VIRTUALDESK));
}

#[test]
fn test_cua_balanced_shortcuts_unicode_and_invalid_keys() {
    for bad in [
        "Win+R",
        "Ctrl+Win",
        "Win+L",
        "Alt+Tab",
        "Alt+F4",
        "Alt+Space",
        "Ctrl+Alt+Delete",
        "Ctrl+Shift+Esc",
        "Ctrl+Esc",
        "Ctrl+Ctrl+A",
        "Ctrl+",
        "",
    ] {
        assert!(chord(bad).is_none(), "expected {bad} to be blocked");
    }
    assert_eq!(chord(" Win "), Some(vec![VK_LWIN]));
    let start = press(&chord("win").unwrap());
    for event in &start {
        assert!(unsafe { event.Anonymous.ki.dwFlags.contains(KEYEVENTF_EXTENDEDKEY) });
    }
    for valid in [
        "Win",
        "Ctrl+A",
        "Ctrl+Enter",
        "Shift+Tab",
        "Alt+Left",
        "Alt+D",
        "Ctrl+Shift+P",
        "Ctrl+/",
        "F1",
        "F12",
        "Home",
        "Enter",
        "Escape",
        "PageDown",
    ] {
        let keys = chord(valid).unwrap_or_else(|| panic!("expected {valid} to be allowed"));
        let actions = press(&keys);
        assert_eq!(actions.len(), 2 * keys.len());
        for (i, vk) in keys.iter().enumerate() {
            let down = unsafe { actions[i].Anonymous.ki };
            let up = unsafe { actions[actions.len() - 1 - i].Anonymous.ki };
            assert_eq!(down.wVk, *vk);
            assert_eq!(up.wVk, *vk);
            assert!(up.dwFlags.contains(KEYEVENTF_KEYUP));
        }
    }
    for c in ['汉', '🌏'] {
        let batch = unicode(c);
        let units = batch
            .chunks_exact(2)
            .map(|pair| unsafe {
                assert!(pair[1].Anonymous.ki.dwFlags.contains(KEYEVENTF_KEYUP));
                pair[0].Anonymous.ki.wScan
            })
            .collect::<Vec<_>>();
        assert_eq!(String::from_utf16(&units).unwrap(), c.to_string());
    }
}

fn pointer_action(kind: Kind) -> Action {
    Action { kind, target_id: "t".into(), value: None, to: (kind == Kind::Drag).then_some([200, 80]) }
}

#[test]
fn test_cua_pointer_dispatch_moves_settles_clicks_and_restores_independently() {
    let cases = [
        (Kind::Click, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 2, 0),
        (Kind::MiddleClick, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 2, 0),
        (Kind::RightClick, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 2, 0),
        (Kind::ScrollUp, MOUSEEVENTF_WHEEL, MOUSEEVENTF_WHEEL, 1, 360),
        (Kind::ScrollDown, MOUSEEVENTF_WHEEL, MOUSEEVENTF_WHEEL, 1, -360),
        (Kind::ScrollLeft, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_HWHEEL, 1, -360),
        (Kind::ScrollRight, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_HWHEEL, 1, 360),
    ];
    let desktop = Bounds { x: -400, y: 0, width: 1200, height: 640 };
    let saved = [300, 500];
    for (kind, down, up, len, delta) in cases {
        let mut batches: Vec<Vec<INPUT>> = vec![];
        let success = pointer_sequence(
            &pointer_action(kind),
            [10, 80],
            Some(saved),
            desktop,
            || true,
            |_| true,
            |_| false,
            || Some([10, 80]),
            |batch| {
                batches.push(batch.to_vec());
                true
            },
        );
        assert!(success);
        assert_eq!(batches.len(), 2, "move and action+restore should be separated by a brief settle");
        assert_eq!(unsafe { batches[0][0].Anonymous.mi.dx }, normalize(10, -400, 1200).unwrap());
        assert_eq!(unsafe { batches[0][0].Anonymous.mi.dy }, normalize(80, 0, 640).unwrap());
        let events = &batches[1];
        assert_eq!(events.len(), len + 1);
        let first = unsafe { events[0].Anonymous.mi };
        assert_eq!(first.dwFlags, down);
        assert_eq!(first.mouseData as i32, delta);
        assert_eq!(unsafe { events[len - 1].Anonymous.mi.dwFlags }, up);
        let last = unsafe { events.last().unwrap().Anonymous.mi };
        assert_eq!(last.dx, normalize(saved[0], -400, 1200).unwrap());
        assert_eq!(last.dy, normalize(saved[1], 0, 640).unwrap());
    }

    // If user moved their mouse during the brief settle, click still completes WITHOUT yanking cursor back.
    let mut batches: Vec<Vec<INPUT>> = vec![];
    let ok = pointer_sequence(
        &pointer_action(Kind::Click),
        [10, 80],
        Some(saved),
        desktop,
        || true,
        |_| true,
        |_| false,
        || Some([700, 400]),
        |batch| {
            batches.push(batch.to_vec());
            true
        },
    );
    assert!(ok && batches.len() == 2);
    assert_eq!(batches[1].len(), 2, "must not restore cursor when user moved it");

    // DoubleClick completes cleanly even while the user independently moves their mouse.
    let mut batch_count = 0;
    let ok = pointer_sequence(
        &pointer_action(Kind::DoubleClick),
        [10, 80],
        Some(saved),
        desktop,
        || true,
        |_| true,
        |_| false,
        || Some([700, 400]),
        |_| {
            batch_count += 1;
            true
        },
    );
    assert!(ok && batch_count == 4);
}

#[test]
fn test_cua_pointer_never_pulls_user_cursor_back_after_user_moved() {
    let desktop = Bounds { x: 0, y: 0, width: 800, height: 600 };
    let saved = [300, 500];

    // Hover ping: cursor already moved by the user during the brief hover -> no restore.
    let mut batches = 0;
    let ok = pointer_sequence(
        &pointer_action(Kind::Move),
        [10, 80],
        Some(saved),
        desktop,
        || true,
        |_| true,
        |_| false,
        || Some([600, 400]),
        |_| {
            batches += 1;
            true
        },
    );
    assert!(ok && batches == 1);

    // Drag: the held button is always released, but the cursor is not yanked back.
    let mut saw_restore = false;
    let ok = pointer_sequence(
        &pointer_action(Kind::Drag),
        [10, 80],
        Some(saved),
        desktop,
        || true,
        |_| true,
        |_| false,
        || Some([600, 400]),
        |batch| {
            let release_with_restore = batch.len() == 2
                && unsafe { batch[0].Anonymous.mi.dwFlags }.contains(MOUSEEVENTF_LEFTUP)
                && unsafe { batch[1].Anonymous.mi.dwFlags }.contains(MOUSEEVENTF_MOVE);
            if release_with_restore {
                saw_restore = true;
            }
            true
        },
    );
    assert!(ok && !saw_restore);
}

#[test]
fn test_cua_drag_interruption_and_user_takeover_release_mouse_button() {
    let desktop = Bounds { x: 0, y: 0, width: 800, height: 600 };
    for cancel in [true, false] {
        let mut flags = Vec::new();
        let active = std::cell::Cell::new(true);
        let ok = pointer_sequence(
            &pointer_action(Kind::Drag),
            [10, 80],
            Some([500, 500]),
            desktop,
            || active.get(),
            |_| true,
            |_| false,
            || Some([500, 500]),
            |batch| {
                for item in batch {
                    flags.push(unsafe { item.Anonymous.mi.dwFlags });
                }
                if cancel && flags.contains(&MOUSEEVENTF_LEFTDOWN) {
                    active.set(false);
                }
                true
            },
        );
        assert_eq!(ok, !cancel);
        assert!(flags.contains(&MOUSEEVENTF_LEFTDOWN));
        assert!(flags.contains(&MOUSEEVENTF_LEFTUP));
    }

    // User yanking the cursor yields the drag and releases the button cleanly.
    let mut flags = Vec::new();
    let ok = pointer_sequence(
        &pointer_action(Kind::Drag),
        [10, 80],
        Some([500, 500]),
        desktop,
        || true,
        |_| true,
        |[x, _]| x > 30,
        || Some([500, 500]),
        |batch| {
            for item in batch {
                flags.push(unsafe { item.Anonymous.mi.dwFlags });
            }
            true
        },
    );
    assert!(!ok);
    assert!(flags.contains(&MOUSEEVENTF_LEFTDOWN));
    assert!(flags.contains(&MOUSEEVENTF_LEFTUP));

    // Endpoint outside shared monitor is rejected before pressing.
    assert!(!pointer_sequence(
        &pointer_action(Kind::Drag),
        [10, 80],
        Some([500, 500]),
        desktop,
        || true,
        |[x, _]| x < 150,
        |_| false,
        || Some([500, 500]),
        |_| panic!("drag to an unshared display must not begin")
    ));
}

#[test]
fn test_cua_partial_input_releases_only_actually_pressed_keys() {
    let batch = press(&[VK_CONTROL, VK_SHIFT, VIRTUAL_KEY(65)]);
    let keys = |count| {
        releases_for(&batch[..count]).into_iter().map(|e| unsafe { e.Anonymous.ki.wVk }).collect::<Vec<_>>()
    };
    assert_eq!(keys(1), [VK_CONTROL]);
    assert_eq!(keys(4), [VK_SHIFT, VK_CONTROL]);
    assert!(keys(6).is_empty());
    let clicks = [mouse(MOUSEEVENTF_LEFTDOWN, 0, 0, 0), mouse(MOUSEEVENTF_LEFTUP, 0, 0, 0)];
    assert!(releases_for(&clicks).is_empty());
    assert_eq!(releases_for(&clicks[..1]).len(), 1);
}

#[test]
fn test_cua_unicode_pacing_stops_on_lost_focus_without_sending_suffix() {
    let mut out = String::new();
    let sent = type_text("测试🎯OK", |prefix, ch| {
        assert_eq!(out, prefix);
        if prefix == "测试🎯" { return false; }
        out.push(ch);
        true
    });
    assert!(!sent);
    assert_eq!(out, "测试🎯");
}

#[test]
fn test_cua_hover_holds_position_then_restores() {
    let mut count = 0;
    let started = std::time::Instant::now();
    assert!(pointer_sequence(
        &pointer_action(Kind::Move), [10, 80], Some([300, 500]),
        Bounds { x: 0, y: 0, width: 800, height: 600 },
        || true, |_| true, |_| false, || Some([10, 80]),
        |_| { count += 1; true },
    ));
    assert_eq!(count, 2);
    assert!(started.elapsed() >= Duration::from_millis(650));
}
