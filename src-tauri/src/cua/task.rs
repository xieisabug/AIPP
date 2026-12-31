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
    pub last_point: Option<(Instant, [i32; 2])>,
    #[cfg(any(windows, target_os = "macos"))]
    pub hover_point: Option<[i32; 2]>,
    pub hover_frame: Option<Arc<super::capture::Frame>>,
    pub preview: Option<(String, oneshot::Sender<String>)>,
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
    pub requires_review: bool,
    pub sent_input: bool,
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
        self.trail = Default::default();
        self.observe.preempt();
        self.transcribing = false;
        self.observe.queries = 0;
        self.observe.drawing = false;
        self.task.token.cancel();
        self.task.token = self.cancel.child_token();
        self.task.running = false;
        self.resume_on_frame = false;
        self.task.queued = None;
        self.task.needs_foreground = false;
        self.task.hold_until = None;
        self.task.hover_frame = None;
        self.task.preview = None;
        #[cfg(any(windows, target_os = "macos"))]
        { self.task.hover_point = None; }
        self.task.paused = false;
        if let Some(confirm) = self.task.confirm.take() {
            let _ = confirm.responder.send(false);
        }
        self.sequence.in_flight = false;
        self.epoch.store(version.turn_rev, Ordering::SeqCst);
        self.barge_in_playback();
        self.queries.clear();
        self.notice.clear();
        self.voice_error = None;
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
        super::replay::save(expected, "control", || serde_json::json!({"command": format!("{command:?}")}));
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
        let result = self.route_command(expected, text);
        super::replay::save(self.session.version, "instruction", || serde_json::json!({
            "text": text, "from_turn": expected.turn_rev, "error": result.as_ref().err(),
        }));
        result
    }

    fn route_command(&mut self, expected: Version, text: &str) -> Result<(), String> {
        if text.len() > super::TEXT_BYTES { return Err("指令超过内存预算，请分段发送".into()); }
        if let Some(control) = commands::control(text) {
            let notice = self.control_task(expected, control)?;
            self.live.as_mut().unwrap().notice = notice;
            self.session.seq += 1;
            return Ok(());
        }
        self.session.check(expected, Phase::Active)?;
        let live = self.live.as_mut().ok_or("协助已结束")?;
        if let Some(reason) = &live.paused_notice { return Err(reason.clone()); }
        // A direct veto must stop pending input immediately, even while the model is offline.
        let pure_negation = ["不要点", "别点", "不许点", "不要执行", "不执行", "不要发送", "别发送"]
            .iter().any(|p| text.starts_with(p))
            && !["，", ",", "然后", "改为", "改成", "直接", "而是", "先"].iter().any(|c| text.contains(c));
        if pure_negation {
            self.control_task(expected, Control::Pause)?;
            self.live.as_mut().unwrap().notice = "已暂停，未执行否定指令".into();
            return Ok(());
        }
        // Only explicit session controls bypass the model. Preserve the original
        // request on corrections, even if it was waiting for the first frame.
        let keep = live.task.running || live.task.queued.is_some()
            || live.task.paused || live.task.ledger.pending.is_some();
        let goal = if let Some(previous) = live.task.goal.as_deref().filter(|_| keep) {
            format!("原任务：{previous}。以最新指令为准，先核对已执行的操作。最新指令：{text}")
        } else { text.to_owned() };
        if goal.len() > super::TEXT_BYTES { return Err("任务指令超过内存预算，请结束当前任务后重新发送".into()); }
        let version = self.session.interrupt(expected)?;
        let live = self.live.as_mut().ok_or("协助已结束")?;
        live.replace_turn(version, keep);
        super::replay::save(version, "route", || serde_json::json!({
            "mode": "model", "inherited": keep, "goal": goal,
        }));
        live.task.goal = Some(goal.clone());
        live.task.queued = Some(goal);
        live.wake.notify_one();
        Ok(())
    }
}

#[cfg(test)]
#[path = "task_tests.rs"]
mod tests;
