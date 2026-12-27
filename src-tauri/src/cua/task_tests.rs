use super::*;

#[test]
fn test_cua_progress_does_not_stop_at_eight_or_two_hundred() {
    let mut ledger = Ledger::default();
    for n in 1..=1000 {
        ledger.pending = Some("翻页".into());
        assert!(ledger.verify("已读取订单", &format!("订单{n}")));
        assert_eq!(ledger.stalled, 0);
        assert!(ledger.pending.is_none());
    }
    assert_eq!(ledger.confirmed.len(), 1000);
    assert_eq!(ledger.history.len(), 1000);
    // Evidence without a business progress_key still clears pending cleanly instead of deadlocking.
    ledger.pending = Some("点击设置".into());
    assert!(ledger.verify("设置菜单已展开", ""));
    assert!(ledger.pending.is_none());
    assert!(!ledger.verify("", ""));
}


#[test]
fn test_cua_preserves_long_evidence_and_distinct_progress_keys() {
    let mut ledger = Ledger::default();
    let prefix = "步骤".repeat(500);
    assert!(ledger.verify(&prefix, &format!("{prefix}A")));
    assert!(ledger.verify(&prefix, &format!("{prefix}B")));
    assert_eq!(ledger.confirmed.len(), 2);
    assert_eq!(ledger.checkpoint, prefix);
}
