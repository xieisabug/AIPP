use super::excluded_indices;

#[test]
fn test_macos_single_window_requires_exact_window_and_owner() {
    let display = super::Display { id: 82, bounds: super::Bounds { x: 40, y: 90, width: 960, height: 640 },
        window: Some((310, 1520)), screenshot: None, excluded: [1, 2] };
    assert!(display.accepts(82, 310));
    assert!(!display.accepts(83, 310));
    assert!(!display.accepts(82, 311));
}

#[test]
fn test_cua_excludes_only_the_two_native_window_ids_in_any_order() {
    let ids = [17, 900, 25, 27, 116];
    assert_eq!(excluded_indices(ids.into_iter(), [116, 900]), Some([4, 1]));
    assert_eq!(excluded_indices(ids.into_iter(), [116, 901]), None);
    assert_eq!(excluded_indices(ids.into_iter(), [115, 900]), None);
    assert_eq!(excluded_indices(ids.into_iter(), [900, 900]), None);
}
