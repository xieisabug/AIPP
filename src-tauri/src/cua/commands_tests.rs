use super::*;

#[test]
fn test_cua_commands_never_execute_substrings() {
    for text in ["不要点发送", "我想知道怎么删除", "怎么点帮助", "不要往下滚", "往下翻一页然后发送", "输入“停止”然后按回车"] {
        assert!(direct(text).is_none(), "{text}");
        assert!(control(text).is_none());
    }
    assert_eq!(direct("输入‘停止’").unwrap().value.as_deref(), Some("停止"));
    assert_eq!(control("输入‘停止’"), None);
    assert_eq!(control("做到哪了"), Some(Control::Progress));
    assert_eq!(control("做到哪了？"), Some(Control::Progress));
    assert_eq!(control("继续？"), None);
    assert_eq!(control("停一下"), Some(Control::Pause));
    assert_eq!(control("停止任务！"), Some(Control::Stop));
}

#[test]
fn test_cua_rapid_actions_and_repeats() {
    assert_eq!(direct("往上翻两页").unwrap().repeat, 2);
    assert_eq!(direct("向下滚200次").unwrap().repeat, 200);
    assert!(direct("向下滚0次").is_none());
    assert_eq!(direct("点帮助").unwrap().target.as_deref(), Some("帮助"));
    assert_eq!(direct("按 Ctrl+A").unwrap().value.as_deref(), Some("Ctrl+A"));
    assert_eq!(direct("下一标签页").unwrap().value.as_deref(), Some("Ctrl+Tab"));
    assert!(direct("按Alt+F4").is_none());
}

#[test]
fn test_cua_spoken_questions_with_recognizer_punctuation_are_read_only() {
    for text in ["点帮助吗。", "你能看清屏幕吗。", "点那个呢", "点确定？"] {
        assert!(direct(text).is_none(), "{text}");
        assert!(question(text).is_some(), "{text}");
    }
    assert!(question("输入“好吗”").is_none());
    // Action commands that happen to include "怎么" should NOT be hijacked into read-only mode.
    assert!(!read_only("帮我搜一下怎么配置代理"));
    assert!(!read_only("打开设置看看怎么关闭通知"));
    assert!(read_only("怎么打开设置？"));
}
