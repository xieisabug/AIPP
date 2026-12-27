//! Whole utterance matching only. A quoted payload never goes through the command parser twice.
use super::input::Kind;

#[derive(Debug, PartialEq)]
pub enum Control {
    Pause, Resume, Stop, Progress, Clear,
}

pub fn control(text: &str) -> Option<Control> {
    match sentence(text) {
        "停一下" | "等一下" | "暂停" | "暂停任务" => Some(Control::Pause),
        "继续" | "继续任务" | "恢复任务" => Some(Control::Resume),
        "停" | "停止" | "停止任务" | "取消任务" | "别做了" => Some(Control::Stop),
        question if matches!(question.trim_end_matches(['?', '？']),
            "做到哪了" | "做到哪儿了" | "进度如何" | "现在的进度") => Some(Control::Progress),
        "清除标注" | "清空标注" | "清除绘图" | "清空绘图" | "清空画布" | "清除所有标注" | "清空所有标注" | "清空屏幕标注" => Some(Control::Clear),
        _ => None,
    }
}

fn sentence(text: &str) -> &str {
    text.trim().trim_end_matches(['。', '！', '!']).trim_end()
}

#[derive(Debug, PartialEq)]
pub struct Direct {
    pub kind: Kind,
    pub value: Option<String>,
    pub target: Option<String>,
    pub repeat: usize,
}

pub fn direct(text: &str) -> Option<Direct> {
    let text = sentence(text);
    let mut cmd = Direct { kind: Kind::Key, value: None, target: None, repeat: 1 };
    if let Some(payload) = text.strip_prefix("输入") {
        for (open, close) in [('“', '”'), ('‘', '’'), ('「', '」'), ('"', '"')] {
            if let Some(body) = payload.trim().strip_prefix(open).and_then(|s| s.strip_suffix(close)) {
                if body.is_empty() || body.contains(close) || body.chars().any(char::is_control) {
                    return None;
                }
                cmd.kind = Kind::Type;
                cmd.value = Some(body.to_owned());
                return Some(cmd);
            }
        }
        return None;
    }
    for (label, kind) in [("双击", Kind::DoubleClick), ("右击", Kind::RightClick),
        ("点击", Kind::Click), ("点", Kind::Click)] {
        if let Some(target) = text.strip_prefix(label) {
            let name = target.trim();
            if name.is_empty() || name.ends_with(['吗', '呢', '么']) || !name.chars().all(char::is_alphanumeric)
                || ["这里","那里","然后","不要","怎么","什么","在哪","一下","帮我","发送","删除","确认","提交","允许"]
                    .iter().any(|word| name.contains(word)) {
                return None;
            }
            cmd.kind = kind;
            cmd.target = Some(name.into());
            return Some(cmd);
        }
    }
    let key = match text {
        "下一标签页" | "下一个标签页" => "Ctrl+Tab",
        "上一标签页" | "上一个标签页" => "Ctrl+Shift+Tab",
        "返回" | "后退" => "Alt+Left",
        "刷新" => "Ctrl+R",
        "放大" => "Ctrl+=",
        "缩小" => "Ctrl+-",
        "按回车" | "按回车键" => "Enter",
        "全选" => "Ctrl+A",
        _ if text.starts_with('按') => {
            let key = text.trim_start_matches('按').trim();
            if !["ctrl+a","ctrl+c","ctrl+f","ctrl+z","enter","tab","escape","space","pageup","pagedown",
                "left","right","up","down","home","end"].contains(&key.to_ascii_lowercase().as_str()) {
                return None;
            }
            key
        }
        _ => {
            let (direction, suffix) = ["上","下","左","右"].into_iter().find_map(|dir| {
                let tail = text.strip_prefix(['往','向']).unwrap_or(text).strip_prefix(dir)?;
                Some((dir, tail.strip_prefix('滚').or_else(|| tail.strip_prefix('翻'))?))
            })?;
            cmd.kind = match direction {
                "上" => Kind::ScrollUp, "下" => Kind::ScrollDown,
                "左" => Kind::ScrollLeft, _ => Kind::ScrollRight,
            };
            cmd.repeat = match suffix {
                "" | "动" | "一下" | "一点" | "一页" | "一次" => 1,
                "两页" | "二页" | "两次" => 2,
                "三页" | "三次" => 3,
                _ => suffix.strip_suffix(['页','次'])?.parse::<usize>().ok().filter(|n| *n > 0)?,
            };
            return Some(cmd);
        }
    };
    cmd.value = Some(key.into());
    Some(cmd)
}

pub fn read_only(text: &str) -> bool {
    let trimmed = text.trim();
    if ["帮我", "打开", "点击", "点一下", "搜索", "查找", "输入", "去", "把", "关闭", "关掉", "切换到"]
        .iter()
        .any(|verb| trimmed.starts_with(verb))
    {
        return false;
    }
    ["只看", "只演示", "预演", "预览", "在哪", "哪里", "如何", "怎么", "？", "?"]
        .iter()
        .any(|word| trimmed.contains(word))
}

/// A question never cancels the current action or dispatches a click.
pub fn question(text: &str) -> Option<super::tools::VoiceTool> {
    use super::tools::VoiceTool;
    if direct(text).is_some() { return None; }
    let trimmed = text.trim();
    // Drawing requests use the read-only overlay, never a desktop drag or keyboard input.
    let request = trimmed.strip_prefix("帮我").unwrap_or(trimmed);
    let app_action = ["打开", "点击", "输入", "搜索", "点一下", "切换到", "按下"]
        .iter().any(|verb| request.starts_with(verb))
        || ["输入框", "主题框", "文本框", "搜索框"].iter().any(|field| {
            trimmed.contains(field) && trimmed.contains('写')
                && !trimmed.contains("旁边") && !trimmed.contains("上方") && !trimmed.contains("下方")
        });
    let drawing = trimmed.replace("画面", "").replace("动画", "").replace("画质", "");
    let screen_text = trimmed.contains('写') && [
        "屏幕", "界面", "画面", "左上", "左下", "右上", "右下", "中间", "旁边", "上方", "下方", "空白处",
    ].iter().any(|position| trimmed.contains(position));
    let draw_request = drawing.contains('画') || screen_text
        || ["绘制", "绘图", "标注", "箭头", "添加文字", "加上文字", "涂鸦", "写上", "加个圈", "打个勾"]
            .iter().any(|word| trimmed.contains(word));
    if (!app_action && draw_request)
        || ["在哪", "哪里", "圈出", "标出", "指给我", "指一下", "预演", "演示", "预览"]
            .iter().any(|p| trimmed.contains(p))
    {
        return Some(VoiceTool::Point(trimmed.into()));
    }
    if read_only(trimmed)
        || ["解释", "描述", "看一下", "看看", "读一下", "这是什么", "屏幕上有什么"]
            .iter()
            .any(|p| trimmed.starts_with(p))
        || sentence(trimmed).ends_with(['吗', '呢', '么'])
    {
        return Some(VoiceTool::See(trimmed.into()));
    }
    None
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;
