//! Latest-only background observation. Never enqueue video frames or turn observations into commands.
use super::{capture::Frame, live::Live, session::Version};
use std::{collections::VecDeque, sync::Arc, time::{Duration, Instant}};
use tauri::AppHandle;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub struct Observer {
    pub activity: Option<Instant>,
    pub serial: u64,
    pub description: Option<String>,
    previous: Option<Arc<Frame>>,
    in_flight: Option<CancellationToken>,
    sent: VecDeque<Instant>,
    last_change: Option<Instant>,
    retry_at: Option<Instant>,
    streak: u32,
    pub queries: usize,
    pub drawing: bool,
}

impl Observer {
    pub fn accept(&mut self, old: Option<&Frame>, frame: &Frame) {
        if old.is_some_and(|f| f.same_image(frame)) { return; }
        self.serial += 1;
        self.description = None;
        let now = Instant::now();
        if self.last_change.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(3)) {
            self.streak = 0;
        }
        self.last_change = Some(now);
    }

    pub fn preempt(&mut self) {
        self.activity = Some(Instant::now());
        if let Some(token) = self.in_flight.take() {
            token.cancel();
        }
    }

    pub fn reset(&mut self) {
        self.preempt();
        self.previous = None;
        self.description = None;
        self.retry_at = None;
        self.queries = 0;
        self.drawing = false;
        self.serial += 1;
    }

    pub fn used(&mut self, frame: Arc<Frame>) {
        self.previous = Some(frame);
        self.retry_at = None;
    }

    fn due(&mut self, frame: &Frame, now: Instant) -> bool {
        if self.in_flight.is_some() || self.queries > 0 || self.retry_at.is_some_and(|t| now < t)
            || self.previous.as_ref().is_some_and(|p| p.same_image(frame)) {
            return false;
        }
        let active = self.activity.is_some_and(|at| now.duration_since(at) < Duration::from_secs(4));
        while self.sent.front().is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60)) {
            self.sent.pop_front();
        }
        let gap = if active { 1 } else { 3 << self.streak.min(2) };
        self.sent.len() < (if active { 30 } else { 12 })
            && self.sent.back().is_none_or(|t| now.duration_since(*t) >= Duration::from_secs(gap))
    }
}

pub fn schedule(_app: &AppHandle, _version: Version, _owner: Option<i64>, _live: &mut Live) {
    // On-demand vision only: local screen capture runs continuously at zero API cost,
    // and the vision LLM is invoked only when the user asks a question or runs a task.
    // Avoids burning 12–30 VLM calls/min on idle cursors, clocks, or animations.
}

#[cfg(test)]
#[path = "observe_tests.rs"]
mod tests;
