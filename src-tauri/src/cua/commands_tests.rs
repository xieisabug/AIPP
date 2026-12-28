use super::*;

#[test]
fn test_cua_commands_never_execute_substrings() {
    for text in ["不要点发送", "我想知道怎么删除", "怎么点帮助", "不要往下滚", "往下翻一页然后发送", "输入“停止”然后按回车"] {
        assert!(control(text).is_none());
    }
    assert_eq!(control("输入‘停止’"), None);
    assert_eq!(control("做到哪了"), Some(Control::Progress));
    assert_eq!(control("做到哪了？"), Some(Control::Progress));
    assert_eq!(control("继续？"), None);
    assert_eq!(control("停一下"), Some(Control::Pause));
    assert_eq!(control("停止任务！"), Some(Control::Stop));
}
