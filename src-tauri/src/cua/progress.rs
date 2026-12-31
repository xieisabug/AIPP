//! Compare local observations across planning rounds. Screen text is never an instruction.
use std::collections::{BTreeSet, VecDeque};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ControlSnapshot {
    pub window: isize,
    pub title: String,
    pub names: BTreeSet<String>,
}

fn previous<'a>(history: &'a VecDeque<ControlSnapshot>, current: &ControlSnapshot) -> Option<&'a ControlSnapshot> {
    history.iter().rev().find(|old| old.window == current.window && old.title == current.title)
}

pub(super) fn control_changes(history: &VecDeque<ControlSnapshot>, current: Option<&ControlSnapshot>) -> String {
    let Some(current) = current else { return String::new() };
    let Some(old) = previous(history, current) else { return String::new() };
    let added: Vec<_> = current.names.difference(&old.names).take(12).collect();
    let removed: Vec<_> = old.names.difference(&current.names).take(12).collect();
    let hint = if !added.is_empty() || !removed.is_empty() {
        "（若目标已达成且本轮无需操作，结束时按格式附 visible \"新增原名\" 或 gone \"消失原名\"）"
    } else {
        ""
    };
    format!("同一窗口控件变动（仅作证据）：新增 {added:?}，消失 {removed:?}{hint}。\n")
}

pub(super) struct Evidence {
    visible: bool,
    name: String,
}

pub(super) fn completion(report: &str) -> (String, Option<Evidence>) {
    for (separator, visible) in [("\" visible \"", true), ("\" gone \"", false)] {
        if let Some((summary, name)) = report.split_once(separator) {
            let name = name.trim();
            if summary.trim().is_empty() || name.chars().count() < 2 || name.contains('"') { break; }
            return (summary.to_owned(), Some(Evidence { visible, name: name.into() }));
        }
    }
    (report.into(), None)
}

pub(super) fn supported(history: &VecDeque<ControlSnapshot>, current: Option<&ControlSnapshot>,
    evidence: &Evidence, instruction: &str) -> bool {
    let Some(current) = current else { return false };
    let Some(old) = previous(history, current) else { return false };
    let name = &evidence.name;
    instruction.contains(name) && current.names.contains(name) == evidence.visible
        && old.names.contains(name) != evidence.visible
        && current.names.intersection(&old.names).next().is_some()
}

pub(super) fn clean_commands(raw: &str) -> String {
    raw.lines().take_while(|line| !line.trim_start().starts_with("[执行反馈]")
        && !line.trim_start().starts_with("本机执行记录")).collect::<Vec<_>>().join("\n")
}

#[derive(Default)]
pub(super) struct Progress {
    signature: String,
    controls: String,
    repeats: usize,
}

impl Progress {
    pub fn observe(&mut self, signature: String, ui: &str, stable: bool) -> usize {
        // A clock or a playing video can change individual pixels indefinitely.
        let same_controls = ui.contains("可见内容") && self.controls == ui;
        if !signature.is_empty() && signature == self.signature && (stable || same_controls) {
            self.repeats += 1;
        } else {
            self.repeats = 0;
        }
        self.signature = signature;
        self.controls = ui.to_owned();
        self.repeats
    }
}

#[cfg(test)]
#[path = "progress_tests.rs"]
mod tests;
