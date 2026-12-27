use super::Viewport;

#[test]
fn test_cua_target_physical_position_on_negative_monitor() {
    for scale in [1.0, 1.5, 2.0] {
        let screen = Viewport { origin: [-1920, -100], size: [1920, 1080], scale };
        assert_eq!(
            screen.target([100., 200., 120., 32.]),
            Some([-1920. + 100. * scale, -100. + 200. * scale, 120. * scale, 32. * scale])
        );
    }
}

#[test]
fn test_cua_target_outside_visible_frame_is_removed() {
    let screen = Viewport { origin: [0, 0], size: [600, 400], scale: 2.0 };
    for invalid in [
        [-1., 20., 20., 20.], [290., 20., 20., 20.], [30., 185., 20., 20.],
        [30., 50., 0., 20.], [30., f64::NAN, 20., 20.],
    ] {
        assert_eq!(screen.target(invalid), None);
    }
}

#[test]
fn test_cua_bar_keeps_center_and_respects_work_area() {
    let screen = Viewport { origin: [-1500, 10], size: [1500, 900], scale: 1.5 };
    for width in [56., 89.3, 141., 382.] {
        let [x, y, w, h] = screen.bar(width).unwrap();
        assert!((x * 2 + w + 1500).abs() <= 1);
        assert_eq!(h, 84);
        assert_eq!(y + h, 882);
    }
    let narrow = Viewport { origin: [0, 0], size: [350, 600], scale: 1. };
    assert_eq!(narrow.bar(382.).unwrap(), [12, 525, 326, 56]);
    assert_eq!(narrow.bar(999.).unwrap(), [12, 525, 326, 56]);
    assert_eq!(screen.bar(880.).unwrap()[2], 1320);
    assert!(narrow.bar(f64::NAN).is_err());
}
