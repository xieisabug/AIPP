//! Whole utterance matching only. A quoted payload never goes through the command parser twice.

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

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;
