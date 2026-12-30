use super::excluded_indices;

#[test]
fn test_cua_excludes_only_the_two_native_window_ids_in_any_order() {
    let ids = [17, 900, 25, 27, 116];
    assert_eq!(excluded_indices(ids.into_iter(), [116, 900]), Some([4, 1]));
    assert_eq!(excluded_indices(ids.into_iter(), [116, 901]), None);
    assert_eq!(excluded_indices(ids.into_iter(), [115, 900]), None);
    assert_eq!(excluded_indices(ids.into_iter(), [900, 900]), None);
}
