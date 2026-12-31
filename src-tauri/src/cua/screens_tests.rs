use super::*;

#[test]
fn test_screen_trail_allows_returns_until_repeated_switches_without_progress() {
    let mut trail = ScreenTrail::default();
    for (from, to) in [(1, 2), (2, 1), (1, 2), (2, 1)] {
        trail.advance(from, to).unwrap();
    }
    trail.remember(2, "second".into());
    assert!(trail.advance(1, 2).unwrap_err().contains("未执行新操作"));
    assert_eq!(trail.visited, [1, 2]);
    assert_eq!(trail.previews.len(), 1);
    trail.progress();
    trail.advance(1, 2).unwrap();
    assert!(trail.previews.is_empty());
    trail.advance(2, 1).unwrap();
    trail.advance(1, 2).unwrap();
    trail.advance(2, 3).unwrap();
    trail.advance(3, 1).unwrap();
    assert_eq!(trail.visited, [1, 2, 3]);
    assert_eq!(trail.revisits, 1);
}

#[test]
fn test_screen_trail_keeps_latest_per_screen_and_evicts_oldest_within_budget() {
    let mut trail = ScreenTrail::default();
    trail.remember(1, "old".into());
    trail.remember(2, "second".into());
    trail.remember(1, "new".into());
    trail.remember(3, "a".repeat(PREVIEW_BYTES - 3));
    assert_eq!(trail.previews.len(), 2);
    assert_eq!(trail.previews[0], (1, Arc::from("new")));
    assert_eq!(trail.previews[1].0, 3);
    trail.remember(3, "b".repeat(PREVIEW_BYTES + 1));
    assert_eq!(trail.previews.len(), 1);
    assert_eq!(trail.previews[0].0, 1);
}
