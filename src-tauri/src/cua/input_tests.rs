use super::*;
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
            let mut source = source::enumerate(&[handle]).unwrap().into_iter()
                .find(|item| item.monitor.is_some_and(|area| area.contains(80, 60))).unwrap();
            let ticket = Ticket {
                cancel: CancellationToken::new(),
                epoch: Arc::new(AtomicU64::new(1)),
                version: Version { turn_rev: 1, ..Version::default() },
                deadline: Instant::now() + Duration::from_secs(3),
                bounds: source.bounds().unwrap(),
            };
            let target = Target::locate(&source, Some(&uia), [80, 60], &ticket).expect("artifact target");
            assert_eq!(target.root, handle);
            assert!(uia.CompareElements(target.element.as_ref().unwrap(), &element).unwrap().as_bool());
            assert!(write_empty_edit(&element, "cancel", || false).is_none());
            let action = Action {
                kind: Kind::Type,
                target_id: target.id.clone(),
                value: Some("测试421".into()),
                to: None,
            };
            let written = target.act(&source, Some(&uia), &action, &ticket).expect("visible edit");
            assert!(matches!(written, Reply::Applied("已核对输入内容")));
            source.artifacts.clear();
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
