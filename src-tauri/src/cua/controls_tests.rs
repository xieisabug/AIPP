use super::*;

fn node(name: &str, control_type: i32, left: i32) -> UiNode {
    UiNode { name: name.into(), role: role_label(control_type).unwrap(), control_type,
        rect: [left, 0, 20, 20], center: [left + 10, 10], norm: [left + 10, 10] }
}

#[test]
fn test_cua_control_matching_requires_unique_best_candidate() {
    let nodes = [node("播放视频", 50000, 10), node("播放视频", 50000, 620)];
    for hint in [None, Some([325, 10])] {
        assert!(resolve(nodes.clone(), "播放", Some(Kind::Click), hint).is_none());
    }
    assert_eq!(resolve(nodes.clone(), "播放", Some(Kind::Click), Some([622, 12])).unwrap().center, [630, 10]);
    assert!(resolve(nodes, "播放", Some(Kind::Click), Some([1200, 20])).is_none());
}

#[test]
fn test_cua_control_ranking_prioritizes_goal_and_editable_role() {
    let nodes = [node("按钮", 50000, 0), node("主题", 50020, 20), node("主题", 50004, 40)];
    assert!(control_list(&nodes, Some("填写主题")).starts_with("文本「主题」"));
    assert_eq!(resolve(nodes, "主题", Some(Kind::Type), None).unwrap().center, [50, 10]);
}
