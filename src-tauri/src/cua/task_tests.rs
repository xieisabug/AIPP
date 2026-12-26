use super::*;

#[test]
fn test_cua_progress_does_not_stop_at_eight_or_two_hundred() {
    let mut ledger = Ledger::default();
    for n in 1..=1000 {
        ledger.pending = Some("翻页".into());
        assert!(ledger.verify("已读取订单", &format!("订单{n}")));
        assert_eq!(ledger.stalled, 0);
    }
    assert_eq!(ledger.confirmed.len(), 1000);
    assert_eq!(ledger.history.len(), 12);
    for _ in 0..3 { ledger.verify("轮播图变化", "订单1"); }
    assert_eq!(ledger.stalled, 3);
    ledger.pending = Some("提交".into());
    assert!(!ledger.verify("页面刷新", "订单1"));
    assert!(ledger.pending.is_some());
    assert!(!ledger.verify("", "订单1001"));
    assert!(ledger.pending.is_some());
}
