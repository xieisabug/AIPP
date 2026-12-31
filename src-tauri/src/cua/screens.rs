use super::{live::Live, session::{Phase, Version}, Desktop};
use serde_json::json;
use std::{collections::VecDeque, sync::Arc};

const MAX_REVISITS: usize = 3;
const PREVIEW_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub(super) struct ScreenTrail {
    pub visited: Vec<usize>,
    revisits: usize,
    pub previews: VecDeque<(usize, Arc<str>)>,
}

impl ScreenTrail {
    fn advance(&mut self, from: usize, to: usize) -> Result<(), &'static str> {
        if self.visited.contains(&to) {
            if self.revisits >= MAX_REVISITS {
                return Err("已在看过的屏幕间多次往返，未执行新操作，任务已暂停。请说明要找的窗口或操作位置");
            }
            self.revisits += 1;
        } else {
            self.revisits = 0;
        }
        if !self.visited.contains(&from) { self.visited.push(from); }
        self.previews.retain(|(number, _)| *number != to);
        Ok(())
    }

    pub fn progress(&mut self) {
        self.revisits = 0;
    }

    pub fn remember(&mut self, number: usize, jpeg: String) {
        self.previews.retain(|(screen, _)| *screen != number);
        if jpeg.is_empty() || jpeg.len() > PREVIEW_BYTES { return; }
        let mut bytes = jpeg.len() + self.previews.iter().map(|(_, data)| data.len()).sum::<usize>();
        while bytes > PREVIEW_BYTES {
            let Some((_, oldest)) = self.previews.pop_front() else { break };
            bytes -= oldest.len();
        }
        self.previews.push_back((number, jpeg.into()));
    }
}

impl Live {
    #[cfg(any(windows, target_os = "macos"))]
    pub(super) fn select_monitors(&mut self, first: super::source::Source) {
        self.screens = std::mem::take(&mut self.source.additional);
        self.screens.push(first.clone());
        #[cfg(windows)]
        self.screens.sort_by_key(|s| s.monitor.map(|b| (b.x, b.y)));
        #[cfg(target_os = "macos")]
        self.screens.sort_by_key(|screen| screen.regions().next().map(|bounds| (bounds.x, bounds.y)));
        self.source = first;
    }

    pub fn screen_index(&self) -> Option<usize> {
        self.screens.iter().position(|s| s.id == self.source.id)
    }

    pub fn screen_at(&self, point: [i32; 2]) -> Option<usize> {
        self.screens.iter().position(|s| s.includes(point))
    }

    // Keep only completed exchanges, never pixels, input tickets or pending commands.
    pub(super) fn remember_exchange(&mut self, goal: &str, answer: &str) {
        let number = self.screen_index().map_or(1, |i| i + 1);
        if self.exchanges.len() >= 8 { self.exchanges.pop_front(); }
        self.exchanges.push_back((
            number, goal.chars().take(512).collect(), answer.chars().take(512).collect(),
        ));
    }

    pub(super) fn screen_context(&self) -> String {
        let Some(index) = self.screen_index() else {
            return "只有当前共享画面，不能切屏。".into();
        };
        let mut items = Vec::new();
        for (i, screen) in self.screens.iter().enumerate() {
            if let Some(b) = screen.regions().next() {
                items.push(format!("N={} {}，桌面中心({},{})", i + 1, screen.name,
                    b.x + b.width / 2, b.y + b.height / 2));
            }
        }
        let mut text = format!(
            "只有悬浮条所在屏幕提供实时画面。当前 N={}。以下桌面中心只供判断左右上下，不能作为点击坐标。{}",
            index + 1, items.join("；")
        );
        let recent: Vec<_> = self.exchanges.iter().map(|(screen, _, _)| *screen).collect();
        if !recent.is_empty() {
            let unseen: Vec<_> = (1..=self.screens.len())
                .filter(|n| *n != index + 1 && !recent.contains(n) && !self.trail.visited.contains(n))
                .collect();
            text.push_str(&format!("。最近答复所在屏幕（从早到晚）{recent:?}，其余尚未查看的屏幕 {unseen:?}。"));
        }
        if let Some(start) = self.trail.visited.first() {
            let remaining: Vec<_> = (1..=self.screens.len())
                .filter(|n| *n != index + 1 && !self.trail.visited.contains(n))
                .collect();
            text.push_str(&format!(
                "。刚从 N={start} 切到当前屏，本画面为刚到达的新屏、尚未向用户回复。其余屏幕：此前看过 {:?}",
                self.trail.visited
            ));
            if remaining.is_empty() {
                text.push_str("，本轮已看过全部屏幕，找不到目标时不要反复空切。");
            } else {
                text.push_str(&format!("，尚未查看 {remaining:?}（仅当本屏缺少所需目标时再切换）。"));
            }
        }
        text
    }
}

impl Desktop {
    pub fn switch_screen(
        &mut self,
        expected: Version,
        index: usize,
        resume: bool,
        by_model: bool,
    ) -> Result<String, String> {
        self.session.check(expected, Phase::Active)?;
        let live = self.live.as_mut().ok_or("共享已结束")?;
        let previous = live.screen_index().ok_or("当前共享范围只有一屏")?;
        let next = live.screens.get(index).ok_or("目标显示器未在本次共享范围内")?;
        if index == previous { return Err("悬浮条已经在这块显示器上".into()); }
        if live.task.confirm.is_some() { return Err("请先处理待确认的操作".into()); }
        if by_model {
            if let Err(reason) = live.trail.advance(previous + 1, index + 1) {
                super::diagnostics::record(expected, "screen_loop_paused", &[]);
                return Err(reason.into());
            }
        }
        #[cfg(windows)]
        let next = next.clone();
        #[cfg(not(windows))]
        let next = next.fresh();
        let paused = live.task.paused;
        let keep = paused || resume;
        self.session.interrupt(expected)?;
        self.session.version.scope_epoch += 1;
        let version = self.session.version;
        let trail = std::mem::take(&mut live.trail);
        live.replace_turn(version, keep);
        if by_model && resume { live.trail = trail; }
        live.task.paused = paused;
        live.task.last_point = None;
        live.previous_focus = None;
        live.clear_annotations();
        live.observe.reset();
        live.current = None;
        live.paused_notice = None;
        live.source = next;
        self.overlay_regions.clear();
        let msg = format!("已切换到{}", live.source.name);
        live.notice = msg.clone();
        if resume && !paused {
            live.task.queued = live.task.goal.clone();
            live.task.progress = "正在查看新屏幕".into();
        }
        super::diagnostics::record(version, "screen_switched", &[
            ("from", (previous + 1) as u64), ("to", (index + 1) as u64),
            ("by_model", by_model as u64), ("revisits", live.trail.revisits as u64),
        ]);
        super::replay::save(version, "screen_switch", || json!({
            "from": previous + 1, "to": index + 1, "source": live.source.name,
            "by_model": by_model, "resume": resume,
        }));
        live.wake.notify_one();
        Ok(msg)
    }
}

#[cfg(test)]
#[path = "screens_tests.rs"]
mod tests;
