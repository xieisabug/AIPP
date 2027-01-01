use super::*;

#[test]
fn test_visual_click_checks_risk_on_both_names() {
    for kind in [Kind::Click, Kind::DoubleClick, Kind::RightClick, Kind::MiddleClick] {
        let action = Action { kind, target_id: String::new(), value: None, to: None };
        assert!(kind.is_click());
        for actual in ["桌面", "开始"] {
            assert!(!confirm_mismatched_click(&action, "搜索", actual));
        }
        for label in ["付款", "删除", "授权", "提交", "checkout", "购买"] {
            assert!(confirm_mismatched_click(&action, "搜索", label));
            assert!(confirm_mismatched_click(&action, label, "开始"));
        }
    }
    for kind in [Kind::Drag, Kind::Type, Kind::Focus, Kind::Key, Kind::Move] {
        assert!(!kind.is_click());
    }
}
