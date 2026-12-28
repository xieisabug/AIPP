use super::*;

fn area(x: i32, y: i32, width: i32, height: i32) -> Bounds {
    Bounds { x, y, width, height }
}

#[test]
fn test_cua_transform_rejects_out_of_bounds_and_overflow() {
    let view = Transform::new(area(-1600, 20, 1600, 1200)).unwrap();
    assert_eq!(view.point([-1, 40]), None);
    assert_eq!(view.point([1600, 40]), None);
    assert_eq!(view.rect([0, 0, 1600, 1200]), Some([-1600, 20, 1600, 1200]));
    assert_eq!(view.point([800, 600]), Some([-800, 620]));
    assert!(Transform::new(area(0, 0, 1, 1)).is_ok());
    assert!(Transform::new(area(0, 0, 16384, 16384)).is_err());
    assert!(Transform::new(area(i32::MAX, 0, 1, 1)).is_err());
    assert_eq!(view.norm_point([500.0, 500.0]), Some([-800, 620]));
    assert_eq!(view.rect([160, 0, i32::MAX, 10]), None);
    assert_eq!(view.rect([i32::MIN, i32::MAX, 10, 10]), None);
    assert!(Transform::new(area(0, 0, 0, 10)).is_err());
}

#[test]
fn test_cua_wide_desktop_transform_both_edges() {
    let view = Transform::new(area(-1280, -720, 3840, 1080)).unwrap();
    assert_eq!(view.rect([0, 0, 3840, 1080]), Some([-1280, -720, 3840, 1080]));
    assert_eq!(view.point([1920, 540]), Some([640, -180]));
    assert_eq!(view.norm_point([500.0, 500.0]), Some([640, -180]));
    assert_eq!(view.norm_point([1000.0, 1000.0]), Some([2559, 359]));
    assert_eq!(view.point([640, 1080]), None);
    assert_eq!(view.rect([0, 180, 100, 901]), None);
}

// Opt-in// Opt-in, non-activating. Never use a desktop or another process as a fallback.
#[test]
#[ignore = "requires an interactive Windows desktop and D3D11"]
fn test_cua_native_wgc_only_own_window() {
    use ::windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};
    use windows_core::w;
    struct Owned(HWND);
    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
    let _apartment = Apartment::open().unwrap();
    unsafe {
        let own = Owned(
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("AIPP 421 WGC"),
                WS_POPUP | WINDOW_STYLE(6),
                40,
                40,
                320,
                180,
                None,
                None,
                None,
                None,
            )
            .unwrap(),
        );
        let _ = ShowWindow(own.0, SW_SHOWNOACTIVATE);
        assert_eq!(crate::cua::source::pid(own.0), std::process::id());
        // Only validate monitor bounds here. The WGC fixture below captures just our window.
        let display = crate::cua::source::enumerate(&[]).unwrap().into_iter()
            .find(|item| item.monitor.is_some_and(|area| area.contains(80, 80)))
            .expect("primary display");
        assert_eq!(display.capture_bounds().unwrap(), display.monitor.unwrap());
        assert!(crate::cua::input::can_annotate(&display, [80, 80]));
        SetWindowDisplayAffinity(own.0, WDA_EXCLUDEFROMCAPTURE).unwrap();
        assert_eq!(display.capture_bounds().unwrap(), display.monitor.unwrap());
        SetWindowDisplayAffinity(own.0, WDA_NONE).unwrap();
        let source = Source {
            id: "own".into(),
            name: "test".into(),
            handle: own.0 .0 as isize,
            window: Some((std::process::id(), 0)),
            monitor: None,
            additional: vec![],
            aipp_windows: Default::default(),
            listed: Instant::now(),
        };
        assert!(source.bounds().is_err(), "unregistered AIPP windows are excluded");
        let handle = source.handle;
        let mut artifact = source.clone();
        artifact.aipp_windows.replace(vec![(handle, crate::cua::source::WindowKind::Artifact)]);
        artifact.window = crate::cua::source::identity(own.0, &artifact.aipp_windows);
        assert!(artifact.window.is_some() && artifact.bounds().is_ok());
        SetWindowDisplayAffinity(own.0, WDA_EXCLUDEFROMCAPTURE).unwrap();
        assert!(artifact.bounds().is_err());
        SetWindowDisplayAffinity(own.0, WDA_NONE).unwrap();
        let mut capture = Capture::open(&source).unwrap();
        let mut msg = MSG::default();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(4) {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if let Ok(frame) = capture.pool.TryGetNextFrame() {
                let size = frame.ContentSize().unwrap();
                let map = Transform::new(area(40, 40, size.Width, size.Height)).unwrap();
                let rgb = capture.copy(&frame, map, true).unwrap();
                let _ = frame.Close();
                if rgb.get_pixel((map.width / 2) as u32, (map.height / 2) as u32).0.iter().all(|v| *v > 210) {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        panic!("WGC did not return the fixture's white rectangle");
    }
}

#[test]
fn test_cua_selected_monitors_compose_only_their_pixels_and_map_back() {
    let full = Transform::new(area(-1600, -900, 3520, 1980)).unwrap();
    let mut combined = image::RgbImage::new(full.width as u32, full.height as u32);
    for (bounds, color) in
        [(area(-1600, -900, 1600, 900), [180, 1, 1]), (area(0, 0, 1920, 1080), [1, 1, 190])]
    {
        let part = full.tile(bounds).unwrap();
        paint_tile(&mut combined, &image::RgbImage::from_pixel(part.width as u32, part.height as u32, image::Rgb(color)), part);
    }
    for y in 0..full.height {
        for x in 0..full.width {
            let [px, py] = full.point([x, y]).unwrap();
            let expected = if px < 0 && py < 0 {
                [180, 1, 1]
            } else if px >= 0 && py >= 0 {
                [1, 1, 190]
            } else {
                [0; 3]
            };
            assert_eq!(combined.get_pixel(x as u32, y as u32).0, expected);
        }
    }
}

#[test]
fn test_cua_native_round_trip_and_per_monitor_freshness() {
    let view = Transform::new(area(0, 0, 3840, 1080)).unwrap();
    assert_eq!(view.normalized([960, 270]), [250, 250]);
    assert_eq!(view.norm_point([250., 250.]), Some([960, 270]));
    assert_eq!(view.norm_point([250., 100.]), Some([960, 108]));
    assert_eq!(view.norm_rect([200., 700., 10., 100.]), Some([768, 756, 38, 108]));
    assert_eq!(view.norm_point([250., -1.]), None);
    assert_eq!(view.norm_rect([200., 1001., 10., 100.]), None);
    let sent = Instant::now();
    let mut frame = Frame::from_jpeg(String::new(), view, sent, vec![]);
    frame.samples = vec![(area(0, 0, 1920, 1080), sent),
        (area(1920, 0, 1920, 1080), sent + Duration::from_millis(2))];
    assert!(!frame.after_at([960, 270], sent));
    assert!(frame.after_at([2000, 270], sent));
}

#[test]
fn test_cua_motion_away_from_target_does_not_invalidate_it() {
    let map = Transform::new(area(-1280, 25, 1280, 720)).unwrap();
    let point = [-640, 385];
    let mut pixels = image::RgbImage::new(1280, 720);
    let before = Frame::from_pixels(pixels.clone(), map, Instant::now());
    // An animated panel plus a blinking insertion caret next to the target.
    for x in 0..250 {
        for y in 0..600 { pixels.put_pixel(x, y, image::Rgb([225, 225, 225])); }
    }
    for y in 350..370 { pixels.put_pixel(642, y, image::Rgb([255; 3])); }
    let active = Frame::from_pixels(pixels.clone(), map, Instant::now());
    assert!(!before.same_image(&active));
    assert!(before.same_scene(&active));
    assert!(before.stable_at(&active, point));
    assert!(!before.stable_at(&active, [-1200, 225]));
    assert!(!before.stable_at(&active, [10, 385]));
    for x in 630..650 {
        for y in 350..370 { pixels.put_pixel(x, y, image::Rgb([250, 80, 40])); }
    }
    let replaced = Frame::from_pixels(pixels.clone(), map, Instant::now());
    assert!(!active.stable_at(&replaced, point));
    pixels.fill(255);
    let page = Frame::from_pixels(pixels, map, Instant::now());
    assert!(!before.same_scene(&page));
    let shifted = Transform::new(area(-1281, 25, 1280, 720)).unwrap();
    let moved = Frame::from_pixels(image::RgbImage::new(1280, 720), shifted, Instant::now());
    assert!(!before.stable_at(&moved, point));
}
