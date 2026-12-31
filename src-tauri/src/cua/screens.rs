//! A multi-display selection is a list of allowed destinations. The capturer,
//! native input worker, overlay and vision prompts all use Live::source only.
use super::{live::Live, session::{Phase, Version}, Desktop};
use serde_json::json;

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
            "每次只能看到悬浮条所在屏幕。当前 N={}。以下桌面中心只供判断左右上下，不能作为点击坐标。{}",
            index + 1, items.join("；")
        );
        let recent: Vec<_> = self.exchanges.iter().map(|(screen, _, _)| *screen).collect();
        if !recent.is_empty() {
            let unseen: Vec<_> = (1..=self.screens.len())
                .filter(|n| *n != index + 1 && !recent.contains(n) && !self.visited.contains(n))
                .collect();
            text.push_str(&format!("。最近答复所在屏幕（从早到晚）{recent:?}，其余尚未查看的屏幕 {unseen:?}。"));
        }
        if !self.visited.is_empty() {
            let remaining: Vec<_> = (1..=self.screens.len())
                .filter(|n| *n != index + 1 && !self.visited.contains(n))
                .collect();
            text.push_str(&format!("。已切到当前屏，此前看过 {:?}。", self.visited));
            if remaining.is_empty() {
                text.push_str("本轮已没有其他可切换的屏幕。");
            } else {
                text.push_str(&format!("如仍需查找，可切换至 {remaining:?}。"));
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
        if by_model && live.visited.contains(&(index + 1)) {
            return Err("已看过该屏幕，请指定目标显示器".into());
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
        live.replace_turn(version, keep);
        live.task.paused = paused;
        live.task.last_point = None;
        live.previous_focus = None;
        live.clear_annotations();
        live.observe.reset();
        live.current = None;
        live.paused_notice = None;
        if by_model { live.visited.push(previous + 1); } else { live.visited.clear(); }
        live.source = next;
        self.overlay_regions.clear();
        let msg = format!("已切换到{}", live.source.name);
        live.notice = msg.clone();
        if resume && !paused {
            live.task.queued = live.task.goal.clone();
            live.task.progress = "正在查看新屏幕".into();
        }
        super::replay::save(version, "screen_switch", || json!({
            "from": previous + 1, "to": index + 1, "source": live.source.name,
            "by_model": by_model, "resume": resume,
        }));
        live.wake.notify_one();
        Ok(msg)
    }
}
