use super::*;
use crate::cua::source::Bounds;
use windows_core::w;

// No cursor or keyboard injection. The worker receives only the handle of a
// private, non-activating Edit control created here, never a foreground handle.
#[test]
#[ignore = "requires an interactive Windows desktop with UI Automation"]
fn test_cua_native_uia_only_own_edit() {
    struct Owned(HWND);
    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
    let edit = Owned(unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("EDIT"),
            w!(""),
            WS_POPUP | WS_BORDER,
            40,
            40,
            320,
            60,
            None,
            None,
            None,
            None,
        )
        .unwrap()
    });
    unsafe {
        let _ = ShowWindow(edit.0, SW_SHOWNOACTIVATE);
    }
    let handle = (edit.0).0 as isize;
    let worker = std::thread::spawn(move || {
        let _apartment = Apartment::open().unwrap();
        let uia = automation().unwrap();
        unsafe {
            let hwnd = HWND(handle as _);
            let owned = || source::pid(hwnd) == std::process::id();
            assert!(owned());
            let element = uia.ElementFromHandle(hwnd).unwrap();
            assert_eq!(element.CurrentProcessId().unwrap() as u32, std::process::id());
            let source = source::enumerate(&[(handle, source::WindowKind::Workspace)]).unwrap().into_iter()
                .find(|item| item.monitor.is_some_and(|area| area.contains(80, 60))).unwrap();
            let ticket = Ticket {
                cancel: CancellationToken::new(),
                epoch: Arc::new(AtomicU64::new(1)),
                version: Version { turn_rev: 1, ..Version::default() },
                deadline: Instant::now() + Duration::from_secs(3),
                bounds: source.bounds().unwrap(),
                foreground_allowed: Arc::new(AtomicBool::new(false)),
            };
            let target = Target::locate(&source, Some(&uia), [80, 60], &ticket).expect("AIPP workspace target");
            assert_eq!(target.root, handle);
            assert!(uia.CompareElements(target.element.as_ref().unwrap(), &element).unwrap().as_bool());
            assert!(target.edit);
            let key = Action { kind: Kind::Key, target_id: target.id.clone(), value: Some("Win".into()), to: None };
            assert!(target.edit_focus_valid(&key));
            assert!(!target.keyboard_target(Some(&uia), &key), "an inactive window must still fail");
            assert!(write_empty_edit(&element, "cancel", || false).is_none());
            let action = Action {
                kind: Kind::Type,
                target_id: target.id.clone(),
                value: Some("测试421".into()),
                to: None,
            };
            assert!(!target.edit_focus_valid(&action));
            let started = Instant::now();
            let written = target.act(&source, Some(&uia), &action, &ticket).expect("visible edit");
            assert!(matches!(written, Reply::Applied("已核对输入内容")));
            assert!(started.elapsed() >= Duration::from_millis(130));
            source.aipp_windows.replace(vec![]);
            assert!(hit(&source, [80, 60]).is_none());
            assert!(hit_window(&source, [80, 60]).unwrap_err().contains("AIPP"));
            assert!(hit_window(&source, [i32::MIN, 60]).unwrap_err().contains("共享范围"));
            assert!(write_empty_edit(&element, "overwrite", owned).is_none());
        }
    });
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut message = MSG::default();
    while !worker.is_finished() {
        assert!(Instant::now() < deadline, "UI Automation did not return");
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    worker.join().unwrap();
    let mut text = [0u16; 32];
    let len = unsafe { GetWindowTextW(edit.0, &mut text) };
    assert_eq!(String::from_utf16_lossy(&text[..len as usize]), "测试421");
}

fn ticket_with(foreground_allowed: Arc<AtomicBool>) -> Ticket {
    Ticket {
        cancel: CancellationToken::new(),
        epoch: Arc::new(AtomicU64::new(1)),
        version: Version { turn_rev: 1, ..Version::default() },
        deadline: Instant::now() + Duration::from_secs(3),
        bounds: Bounds { x: 0, y: 0, width: 800, height: 600 },
        foreground_allowed,
    }
}

#[test]
fn test_cua_foreground_gate_requires_authorization_then_verification() {
    assert_eq!(foreground_gate(false, true), Err(FOREGROUND_REQUIRED));
    assert_eq!(foreground_gate(false, false), Err(FOREGROUND_REQUIRED));
    assert_eq!(foreground_gate(true, false), Err(FOREGROUND_UNVERIFIED));
    assert_eq!(foreground_gate(true, true), Ok(()));
    assert_eq!(Reply::Rejected(FOREGROUND_REQUIRED), Reply::Rejected("foreground_required"));
    assert_eq!(Reply::Rejected(FOREGROUND_UNVERIFIED), Reply::Rejected("foreground_unverified"));
}

#[test]
fn test_cua_foreground_flag_is_read_live_from_ticket() {
    let flag = Arc::new(AtomicBool::new(false));
    let ticket = ticket_with(flag.clone());
    assert!(ticket.valid());
    assert!(!ticket.foreground_allowed());
    flag.store(true, Ordering::SeqCst);
    assert!(ticket.foreground_allowed());
    // Cloned tickets share the same live authorization.
    let clone = ticket.clone();
    flag.store(false, Ordering::SeqCst);
    assert!(!clone.foreground_allowed());
}

#[test]
fn test_cua_permitted_guards_sensitive_labels_and_inputs() {
    let action = |kind, value: Option<&str>, to| Action {
        target_id: "t".into(),
        kind,
        value: value.map(str::to_owned),
        to,
    };
    // Sensitive labels trigger confirmation via is_sensitive(), while valid_args stays true.
    for label in ["支付", "密码", "Password", "checkout", "验证码"] {
        assert!(!permitted(&action(Kind::Click, None, None), label), "{label}");
        assert!(is_sensitive(&action(Kind::Click, None, None), label), "{label}");
        assert!(valid_args(&action(Kind::Click, None, None)));
        assert!(!permitted(&action(Kind::Type, Some("春天"), None), label), "{label}");
    }
    // Ordinary confirmation labels and non-mutating hover are allowed.
    assert!(permitted(&action(Kind::Click, None, None), "确认"));
    assert!(permitted(&action(Kind::Move, None, None), "密码"));
    // Control characters and overlong text are refused before any keystroke.
    assert!(!permitted(&action(Kind::Type, Some("春天\r\n"), None), "搜索"));
    assert!(!permitted(&action(Kind::Type, Some(""), None), "搜索"));
    assert!(permitted(&action(Kind::Type, Some(&"长".repeat(2049)), None), "搜索"));
    let over_budget = "x".repeat(crate::cua::TEXT_BYTES + 1);
    assert!(!permitted(&action(Kind::Type, Some(&over_budget), None), "搜索"));
    // OS-level shortcuts are refused by the chord table, ordinary ones accepted.
    assert!(!permitted(&action(Kind::Key, Some("Ctrl+Shift+Esc"), None), "搜索"));
    assert!(!permitted(&action(Kind::Key, Some("Alt+Space"), None), "搜索"));
    assert!(!permitted(&action(Kind::Key, Some("Win+R"), None), "搜索"));
    assert!(permitted(&action(Kind::Key, Some("Enter"), None), "搜索"));
    assert!(permitted(&action(Kind::Key, Some("Ctrl+A"), None), "搜索"));
}

#[test]
fn test_cua_aipp_approval_controls_need_separate_confirmation() {
    let mut action = Action { kind: Kind::Click, target_id: "t".into(), value: None, to: None };
    for name in ["允许一次", "总是允许", "本会话允许", "批准", ""] {
        assert!(needs_aipp_confirmation(&action, name));
    }
    assert!(!needs_aipp_confirmation(&action, "设置"));
    action.kind = Kind::Key;
    for key in ["Enter", "Space", "Ctrl + Return"] {
        action.value = Some(key.into());
        assert!(needs_aipp_confirmation(&action, "确定"));
    }
}

#[test]
fn test_cua_explorer_detail_column_does_not_block_window_commands() {
    let column = Target {
        id: String::new(), name: "修改日期".into(), point: [1088, 777], root: 1, pid: 123,
        identity: None, element: None, edit: true, rev: 1, created: Instant::now(),
    };
    let action = |kind, value: &str| Action {
        target_id: column.id.clone(), kind, value: Some(value.into()), to: None,
    };
    // No UIA element available to prove edit focus. This check never dispatches input.
    unsafe {
        for key in ["Win", "Tab", "F5", "Alt+D", "Ctrl+L", "Enter", "Down"] {
            assert!(column.edit_focus_valid(&action(Kind::Key, key)), "{key}");
        }
        assert!(!column.edit_focus_valid(&action(Kind::Type, "Win")));
        assert!(!column.edit_focus_valid(&action(Kind::Key, "Ctrl+V")));
    }
}

#[test]
fn test_cua_document_refinement_rejects_wrong_window_point_or_button() {
    let target = |name: &str| Target {
        id: String::new(), name: name.into(), point: [30, 40], root: 1, pid: 123,
        identity: Some((123, 1)), element: None, edit: false, rev: 1, created: Instant::now(),
    };
    let document = target("网页标题");
    assert_eq!(document.accept_child(&document, "点赞", true, false), Ok(false));
    for name in ["点赞", "投币", "确定"] {
        assert_eq!(document.accept_child(&target(name), name, false, false), Ok(true));
    }
    assert!(document.accept_child(&target("付款"), "点赞", false, false).is_err());
    assert!(document.accept_child(&target(""), "", false, false).is_err());
    for actual in ["桌面", "开始"] {
        let hit = target(actual);
        assert!(hit.accepts_name("搜索", true));
        assert!(!hit.accepts_name("搜索", false));
        assert_eq!(document.accept_child(&hit, "搜索", false, true), Ok(true));
        assert!(document.accept_child(&hit, "搜索", false, false).is_err());
    }
    let mut next = target("点赞");
    next.root += 1;
    assert!(document.accept_child(&next, "点赞", false, true).is_err());
    next.root -= 1;
    next.point[0] += 1;
    assert!(document.accept_child(&next, "点赞", false, true).is_err());
}

#[test]
fn test_cua_named_targets_reject_tray_conflicts_and_allow_visual_fallback() {
    assert!(!target_matches("飞书托盘图标", "音量 扬声器: 86%"));
    assert!(!target_matches("展开隐藏图标", "音量 扬声器: 86%"));
    assert!(!target_matches("保存", "另存为"));
    assert!(target_matches("飞书托盘图标", "飞书"));
    assert!(target_matches("桌面空白处", "桌面"));
    assert!(target_matches("分享按钮", "分享"));
    assert!(target_matches("背包装备", ""));
}
