//! Local task checkpoint. Keeps concrete action history and inline confirmation state.
use super::{commands::{self, Control}, live::Live, session::{Phase, Version}, tools, Desktop};
use std::{collections::{HashSet, VecDeque}, sync::{atomic::{AtomicBool, Ordering}, Arc}, time::Instant};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

pub struct PendingConfirm {
    pub prompt: String,
    pub responder: oneshot::Sender<bool>,
}

#[derive(Default)]
pub struct Task {
    pub token: CancellationToken,
    pub foreground: Arc<AtomicBool>,
    pub needs_foreground: bool,
    pub paused: bool,
    pub running: bool,
    pub queued: Option<String>,
    pub goal: Option<String>,
    pub progress: String,
    pub ledger: Ledger,
    pub recent_scroll: Option<(String, isize)>,
    pub last_point: Option<(Instant, [i32; 2])>,
    pub hold_until: Option<Instant>,
    pub confirm: Option<PendingConfirm>,
}

#[derive(Default, Clone)]
pub struct Ledger {
    pub history: VecDeque<String>,
    history_bytes: usize,
    pub pending: Option<String>,
    pub confirmed: HashSet<String>,
    pub stalled: usize,
    pub checkpoint: String,
}

impl Ledger {
    pub fn record(&mut self, line: String) {
        const HISTORY_BYTES: usize = 16 * 1024 * 1024;
        let cost = |s: &String| s.capacity() + std::mem::size_of::<String>();
        if cost(&line) > HISTORY_BYTES { return; }
        while self.history_bytes + cost(&line) > HISTORY_BYTES {
            let Some(old) = self.history.pop_front() else { break };
            self.history_bytes -= cost(&old);
        }
        self.history_bytes += cost(&line);
        self.history.push_back(line);
    }

    pub fn verify(&mut self, evidence: &str, progress_key: &str) -> bool {
        if evidence.trim().is_empty() && progress_key.trim().is_empty() {
            return false;
        }
        if !progress_key.trim().is_empty() {
            let key: String = progress_key.trim().to_owned();
            if self.confirmed.insert(key) {
                self.stalled = 0;
            } else {
                self.stalled += 1;
            }
        }
        self.pending = None;
        if !evidence.trim().is_empty() {
            self.checkpoint = evidence.to_owned();
            self.record(format!("观察：{}", self.checkpoint));
        }
        true
    }

    pub fn context(&self) -> String {
        if self.history.is_empty() {
            return "尚未执行任何步骤。".into();
        }
        format!(
            "已执行历史（最新在后）：\n{}",
            self.history.iter().cloned().collect::<Vec<_>>().join("\n")
        )
    }
}

impl Live {
    pub fn replace_turn(&mut self, version: Version, keep: bool) {
        self.observe.preempt();
        self.observe.queries = 0;
        self.observe.drawing = false;
        self.task.token.cancel();
        self.task.token = self.cancel.child_token();
        self.task.running = false;
        self.resume_on_frame = false;
        self.task.queued = None;
        self.task.needs_foreground = false;
        self.task.hold_until = None;
        self.task.paused = false;
        if let Some(confirm) = self.task.confirm.take() {
            let _ = confirm.responder.send(false);
        }
        self.sequence.in_flight = false;
        self.epoch.store(version.turn_rev, Ordering::SeqCst);
        self.barge_in_playback();
        self.queries.clear();
        self.notice.clear();
        self.ink = None;
        if !keep {
            self.task.goal = None;
            self.task.last_point = None;
            self.task.progress.clear();
            self.task.ledger = Ledger::default();
            self.sequence = tools::Sequence::default();
        }
    }
}

impl Desktop {
    pub fn control_task(&mut self, expected: Version, command: Control) -> Result<String, String> {
        self.session.check(expected, Phase::Active)?;
        let live = self.live.as_mut().ok_or("请先开始共享")?;
        match command {
            Control::Progress => return Ok(if live.task.progress.is_empty() {
                "当前没有执行中的操作".into()
            } else { live.task.progress.clone() }),
            Control::Clear => {
                live.clear_annotations();
                self.session.seq += 1;
                return Ok("已清除标注".into());
            }
            Control::Stop => {
                let version = self.session.interrupt(expected)?;
                let pending = live.task.ledger.pending.is_some();
                live.replace_turn(version, false);
                live.notice = if pending { "任务已停止，已发出的操作仍需核对" } else { "任务已停止" }.into();
            }
            Control::Pause => {
                if live.task.paused { live.resume_on_frame = false; return Ok("任务已暂停".into()); }
                let version = self.session.interrupt(expected)?;
                live.replace_turn(version, true);
                live.task.paused = true;
                live.notice = "任务已暂停".into();
            }
            Control::Resume => {
                if !live.task.paused || live.paused_notice.is_some() {
                    return Err("当前没有可继续的任务或共享画面不可用".into());
                }
                live.task.paused = false;
                live.task.queued = live.task.goal.clone();
                live.notice = "已继续，将先核对当前画面".into();
                live.wake.notify_one();
                self.session.seq += 1;
            }
        }
        Ok(live.notice.clone())
    }

    pub fn submit(&mut self, expected: Version, text: &str) -> Result<(), String> {
        if text.len() > super::TEXT_BYTES { return Err("指令超过内存预算，请分段发送".into()); }
        if let Some(control) = commands::control(text) {
            let notice = self.control_task(expected, control)?;
            self.live.as_mut().unwrap().notice = notice;
            self.session.seq += 1;
            return Ok(());
        }
        self.session.check(expected, Phase::Active)?;
        let live = self.live.as_mut().ok_or("协助已结束")?;
        if live.paused_notice.is_some() { return Err("共享画面已暂停".into()); }
        let pure_negation = ["不要", "别点", "不许", "不执行"].iter().any(|p| text.starts_with(p))
            && !["，", ",", "然后", "改为", "改成", "直接", "而是", "先"].iter().any(|c| text.contains(c));
        if pure_negation {
            self.control_task(expected, Control::Pause)?;
            self.live.as_mut().unwrap().notice = "已暂停，未执行否定指令".into();
            return Ok(());
        }
        let drawing_context = !live.drawing.shapes.is_empty() || live.observe.drawing
            || live.queries.iter().any(|q| matches!(q, tools::VoiceTool::Point(_)));
        let drawing_ref = ["图形", "箭头", "圆圈", "笔画", "标注", "矩形", "笑脸", "折线"]
            .iter().any(|word| text.contains(word));
        let edit = ["改", "换成", "移除", "删掉", "删除", "去掉", "擦"]
            .iter().any(|word| text.contains(word));
        let followup = ["再画", "再给它", "给它加", "在图上", "再添", "再加个", "再加一个", "擦掉", "擦除", "把它改", "把刚才画的"]
            .iter().any(|prefix| text.starts_with(prefix));
        let adding_to_drawing = drawing_context && commands::direct(text).is_none()
            && (followup || (drawing_ref && edit) || (text.starts_with("把第") && text.contains("改成") && text.contains('色')));
        let question = if adding_to_drawing {
            Some(super::tools::VoiceTool::Point(text.to_owned()))
        } else {
            commands::question(text)
        };
        if let Some(query) = question {
            let queued: usize = live.queries.iter().map(tools::VoiceTool::retained_bytes).sum();
            if queued + query.retained_bytes() > super::TEXT_BYTES { return Err("待处理请求占用内存过多，请稍后再试".into()); }
            live.queries.push_back(query);
            live.wake.notify_one();
            return Ok(());
        }
        let keep = live.task.running || live.task.paused || live.task.ledger.pending.is_some();
        let direct = commands::direct(text).is_some() || text == "再来一点";
        let goal = if keep && !direct {
            let previous = live.task.goal.as_deref().unwrap_or("");
            format!("原任务：{previous}。以最新指令为准，先核对已执行的操作。最新指令：{text}")
        } else { text.to_owned() };
        if goal.len() > super::TEXT_BYTES { return Err("任务指令超过内存预算，请结束当前任务后重新发送".into()); }
        let version = self.session.interrupt(expected)?;
        let live = self.live.as_mut().ok_or("协助已结束")?;
        live.replace_turn(version, keep);
        live.task.goal = Some(goal.clone());
        live.task.queued = Some(goal);
        live.wake.notify_one();
        Ok(())
    }
}

#[cfg(test)]
#[path = "task_tests.rs"]
mod tests;
