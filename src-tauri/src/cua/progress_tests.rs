use super::*;

fn tray(names: &[&str]) -> ControlSnapshot {
    ControlSnapshot { window: 21, title: "托盘".into(), names: names.iter().map(|n| n.to_string()).collect() }
}

#[test]
fn test_cua_evidence_needs_a_real_transition_in_the_same_window() {
    let history = VecDeque::from([tray(&["飞书", "音量"])]);
    let (summary, evidence) = completion("已退出\" gone \"飞书");
    assert_eq!(summary, "已退出");
    let evidence = evidence.unwrap();
    let mut current = tray(&["音量"]);
    assert!(supported(&history, Some(&current), &evidence, "退出飞书"));
    assert!(!supported(&history, Some(&current), &evidence, "退出微信"));
    assert!(!supported(&history, history.back(), &evidence, "退出飞书"));
    assert!(!supported(&history, None, &evidence, "退出飞书"));
    current.window += 1;
    assert!(!supported(&history, Some(&current), &evidence, "退出飞书"));
    assert!(completion("已退出").1.is_none());
    let delta = control_changes(&history, Some(&tray(&["音量"])));
    assert!(delta.contains("消失 [\"飞书\"]"));
    assert!(delta.contains("visible \"新增原名\""));
    let unchanged = control_changes(&history, Some(&tray(&["飞书", "音量"])));
    assert!(!unchanged.contains("visible \"新增原名\""));
}

#[test]
fn test_cua_feedback_is_not_generated_by_the_model() {
    assert_eq!(clean_commands("click 1 2\n[执行反馈] 成功\npress Enter"), "click 1 2");
}

#[test]
fn test_cua_stalled_repeated_actions_ignore_unrelated_animation() {
    let mut progress = Progress::default();
    for expected in 0..=2 {
        assert_eq!(progress.observe("展开托盘".into(), "可见内容：音量", false), expected);
    }
    assert_eq!(progress.observe("展开托盘".into(), "可见内容：音量、聊天", false), 0);
    assert_eq!(progress.observe("切换窗口".into(), "", true), 0);
}
