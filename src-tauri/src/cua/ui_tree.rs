//! Fast Windows UI Automation semantic tree scanner & target resolver.
//! Gives full-duplex streaming models (whose low-token video encoder cannot read
//! small 14px UI text) exact, 10ms local knowledge of visible controls and pixel centers.
use super::{
    capture::{automation, Apartment, Transform},
    input::{self, Kind},
    source::{self, Bounds, Source},
};
use ::windows::Win32::{
    Foundation::HWND,
    UI::{Accessibility::*, WindowsAndMessaging::*},
};

#[derive(Clone, Debug)]
pub struct UiNode {
    pub name: String,
    pub role: &'static str,
    pub control_type: i32,
    pub rect: [i32; 4],   // [x, y, w, h] physical pixels
    pub center: [i32; 2], // [cx, cy] physical pixels
    pub norm: [i32; 2],   // [0..1000, 0..1000] relative to shared bounds
}

fn role_label(ctrl: i32) -> Option<&'static str> {
    match ctrl {
        50000 => Some("按钮"),     // Button
        50002 => Some("复选框"),   // CheckBox
        50003 => Some("下拉框"),   // ComboBox
        50004 => Some("输入框"),   // Edit
        50005 => Some("链接"),     // Hyperlink
        50007 => Some("列表项"),   // ListItem
        50011 => Some("菜单项"),   // MenuItem
        50013 => Some("单选框"),   // RadioButton
        50015 => Some("滑块"),     // Slider
        50019 => Some("标签页"),   // TabItem
        50020 => Some("文本"),     // Text
        50026 => Some("区域"),     // Group
        _ => None,
    }
}

fn is_interactive(ctrl: i32) -> bool {
    matches!(ctrl, 50000 | 50002 | 50003 | 50004 | 50005 | 50007 | 50011 | 50013 | 50015 | 50019)
}

pub(super) fn window_title(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) }.max(0) as usize;
    let mut buf = vec![0u16; (len + 1).min(super::TEXT_BYTES / 2)];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if n > 0 {
        String::from_utf16_lossy(&buf[..n as usize])
    } else {
        String::new()
    }
}

/// Choose the target window to inspect: the shared window if single-window sharing,
/// otherwise the foreground eligible window inside the shared monitor bounds,
/// falling back to the topmost visible window intersecting the shared bounds.
pub fn active_target_hwnd(source: &Source, bounds: Bounds) -> Option<HWND> {
    if source.window.is_some() {
        return Some(source.hwnd());
    }
    let fg = HWND(input::foreground() as _);
    if !fg.0.is_null() && source.focus_target(fg.0 as isize).is_some() {
        return Some(fg);
    }
    // Fall back to window at the center of the shared monitor (e.g. when focus is on desktop/bar).
    let center = [bounds.x + bounds.width / 2, bounds.y + bounds.height / 2];
    if let Some(hit) = input::hit(source, center) {
        return Some(HWND(hit as _));
    }
    None
}

/// Collect visible UIA nodes for `hwnd` within `bounds`.
/// Scans the full window (including browser tabs and address bar) so navigation
/// controls remain discoverable alongside page content.
pub fn scan_window(hwnd: HWND, bounds: Bounds) -> (String, Vec<UiNode>) {
    let title = window_title(hwnd);
    let _apt = Apartment::open().ok();
    let Ok(uia) = automation() else {
        return (title, vec![]);
    };
    unsafe {
        let Ok(root) = uia.ElementFromHandle(hwnd) else {
            return (title, vec![]);
        };
        let Ok(cond) = uia.CreateTrueCondition() else {
            return (title, vec![]);
        };
        let Ok(all) = root.FindAll(TreeScope_Descendants, &cond) else {
            return (title, vec![]);
        };
        let len = all.Length().unwrap_or(0);
        let Ok(map) = Transform::new(bounds) else {
            return (title, vec![]);
        };
        let mut nodes: Vec<UiNode> = Vec::new();
        let start = std::time::Instant::now();
        let mut remaining = super::TEXT_BYTES;
        let mut by_name = std::collections::HashMap::<String, Vec<usize>>::new();
        for i in 0..len {
            // Don't keep a worker blocked on a changing or unresponsive accessibility tree.
            if start.elapsed() >= std::time::Duration::from_millis(1500) { break; }
            let Ok(el) = all.GetElement(i) else { continue };
            let Ok(ctrl) = el.CurrentControlType() else { continue };
            let Some(role) = role_label(ctrl.0) else { continue };
            if el.CurrentIsPassword().is_ok_and(|b| b.as_bool()) {
                continue;
            }
            if el.CurrentIsOffscreen().is_ok_and(|b| b.as_bool()) {
                continue;
            }
            let raw_name = el.CurrentName().map(|s| s.to_string()).unwrap_or_default();
            let name = raw_name.trim().replace(['\r', '\n'], " ");
            if name.is_empty() {
                continue;
            }
            let Ok(r) = el.CurrentBoundingRectangle() else { continue };
            let w = r.right - r.left;
            let h = r.bottom - r.top;
            if w <= 0 || h <= 0 || w > bounds.width || h > bounds.height {
                continue;
            }
            let cx = (r.left + r.right) / 2;
            let cy = (r.top + r.bottom) / 2;
            if !bounds.contains(cx, cy) {
                continue;
            }
            let [nx, ny] = map.normalized([cx, cy]);
            // Deduplicate nested Text child sharing the same label and position as its parent Button/Link.
            if let Some(&index) = by_name.get(&name).and_then(|indices| indices.iter().find(|&&idx| {
                let [x, y] = nodes[idx].center;
                x.abs_diff(cx) <= 12 && y.abs_diff(cy) <= 12
            })) {
                let existing = &mut nodes[index];
                if is_interactive(ctrl.0) && !is_interactive(existing.control_type) {
                    existing.role = role;
                    existing.control_type = ctrl.0;
                    existing.rect = [r.left, r.top, w, h];
                    existing.center = [cx, cy];
                    existing.norm = [nx, ny];
                }
                continue;
            }
            let Some(left) = remaining.checked_sub(name.len() * 2 + 256) else { break };
            remaining = left;
            by_name.entry(name.clone()).or_default().push(nodes.len());
            nodes.push(UiNode {
                name,
                role,
                control_type: ctrl.0,
                rect: [r.left, r.top, w, h],
                center: [cx, cy],
                norm: [nx, ny],
            });
        }
        nodes.sort_by_key(|n| (!is_interactive(n.control_type)) as u8);
        (title, nodes)
    }
}

/// Produce a compact human-and-model-readable summary of visible controls for `inspect_ui`.
pub fn summarize(source: &Source, bounds: Bounds) -> String {
    summary(source, bounds, None).0
}

pub(super) fn planning_summary(source: &Source, bounds: Bounds, goal: &str) -> (String, Option<super::vision::ControlSnapshot>) {
    summary(source, bounds, Some(goal))
}

fn summary(source: &Source, bounds: Bounds, goal: Option<&str>) -> (String, Option<super::vision::ControlSnapshot>) {
    let Some(hwnd) = active_target_hwnd(source, bounds) else {
        return ("当前共享区域内未找到活动应用窗口。".into(), None);
    };
    let (title, mut nodes) = scan_window(hwnd, bounds);
    nodes.retain(|n| source.covers(n.rect));
    let title = if goal.is_some() { title.chars().take(128).collect() } else { title };
    if nodes.is_empty() {
        return (format!("当前窗口「{title}」未暴露可读控件树，请直接根据画面坐标操作。"), None);
    }
    let list = control_list(&nodes, goal);
    let evidence = (goal.is_some() && !list.contains("其余控件已省略")).then(|| super::vision::ControlSnapshot {
        window: hwnd.0 as isize,
        title: title.clone(),
        names: nodes.iter().map(|node| node.name.clone()).collect(),
    });
    (format!("当前窗口「{title}」可见内容（0~1000坐标）：{list}"), evidence)
}

pub(super) fn control_list(nodes: &[UiNode], goal: Option<&str>) -> String {
    let render = |n: &UiNode| format!("{}「{}」[{},{}]", n.role, n.name, n.norm[0], n.norm[1]);
    let Some(goal) = goal else { return nodes.iter().map(render).collect::<Vec<_>>().join("；") };
    let mut ranked: Vec<_> = nodes.iter().collect();
    let start = goal.char_indices().rev().nth(511).map_or(0, |(index, _)| index);
    let query = &goal[start..];
    ranked.sort_by_cached_key(|n| {
        if !n.name.is_empty() && query.contains(&n.name) { 0 }
        else if is_interactive(n.control_type) { 1 }
        else { 2 }
    });
    let mut left = 2200usize;
    let mut lines = Vec::new();
    for node in ranked {
        if left < 12 { break; }
        if node.name.len() > 300 { continue; }
        let line = render(node);
        if let Some(rest) = left.checked_sub(line.chars().count() + 1) {
            left = rest;
            lines.push(line);
        }
    }
    if lines.len() < nodes.len() { lines.push("其余控件已省略".into()); }
    lines.join("；")
}

/// Resolve a semantic target name (e.g. "设置", "主题", "蓝块", "绿色区域") to the best
/// matching UIA node on the active window, preferring inputs for `Kind::Type` and
/// interactive buttons/links for clicks/drags. Uses `hint_point` proximity to disambiguate.
pub fn resolve_target(
    source: &Source,
    bounds: Bounds,
    query: &str,
    prefer_kind: Option<Kind>,
    hint_point: Option<[i32; 2]>,
) -> Option<UiNode> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }
    let hwnd = active_target_hwnd(source, bounds)?;
    let (_, nodes) = scan_window(hwnd, bounds);
    if nodes.is_empty() {
        return None;
    }
    let mut best: Option<(i32, i32, UiNode)> = None;
    let mut tied = false;
    for node in nodes {
        if !source.covers(node.rect) { continue; }
        let lower = node.name.to_lowercase();
        let text_score = if lower == q {
            100
        } else if lower.starts_with(&q) {
            82
        } else if lower.contains(&q) {
            68
        } else if q.contains(&lower) && lower.chars().count() >= 2 {
            48
        } else {
            continue;
        };
        let role_bonus = match prefer_kind {
            Some(Kind::Type) => {
                if node.control_type == 50004 || node.control_type == 50003 {
                    35
                } else if is_interactive(node.control_type) {
                    10
                } else {
                    0
                }
            }
            Some(Kind::Click | Kind::DoubleClick | Kind::RightClick | Kind::Drag | Kind::Focus) => {
                if is_interactive(node.control_type) {
                    25
                } else {
                    0
                }
            }
            _ => {
                if is_interactive(node.control_type) {
                    10
                } else {
                    0
                }
            }
        };
        let dist = hint_point.map_or(i32::MAX, |h| {
            ((node.center[0] - h[0]).abs() + (node.center[1] - h[1]).abs()) as i32
        });
        // Strong proximity bonus when the model also gave a visual coordinate near one of several duplicates.
        let prox_bonus = if hint_point.is_some() {
            if dist < 80 {
                32
            } else if dist < 180 {
                20
            } else if dist < 350 {
                10
            } else {
                0
            }
        } else {
            0
        };
        // If a visual hint is provided and the UIA node is way off (>450px) without an exact match,
        // skip it so we prefer the model's visual coordinate instead of snapping to the wrong widget.
        if hint_point.is_some() && dist > 450 && text_score < 100 {
            continue;
        }
        let total = text_score + role_bonus + prox_bonus;
        match &best {
            None => {
                tied = false;
                best = Some((total, dist, node));
            }
            Some((best_score, best_dist, _)) => {
                if total > *best_score || (total == *best_score && hint_point.is_some() && dist < *best_dist) {
                    tied = false;
                    best = Some((total, dist, node));
                } else if total == *best_score && (hint_point.is_none() || dist == *best_dist) {
                    tied = true;
                }
            }
        }
    }
    let _ = source::pid(hwnd);
    if tied && hint_point.is_none() { None } else { best.map(|(_, _, node)| node) }
}

/// Prefer focused UIA element inside the shared scope; fall back to the active
/// target window's center for keyboard/focus operations when UIA focus is unavailable
/// (e.g. Chrome/Electron renderers or custom canvases).
pub fn focused_point(source: &Source, kind: Kind) -> Option<[i32; 2]> {
    let _apartment = Apartment::open().ok();
    if let Ok(uia) = automation() {
        unsafe {
            if let Ok(el) = uia.GetFocusedElement() {
                if el.CurrentIsPassword().is_ok_and(|b| b.as_bool()) {
                    return None;
                }
                let fg = input::foreground();
                let in_scope = if source.window.is_some() {
                    source.handle == fg
                } else {
                    source.focus_target(fg).is_some()
                };
                if in_scope && !el.CurrentIsOffscreen().is_ok_and(|b| b.as_bool()) {
                    if let Ok(r) = el.CurrentBoundingRectangle() {
                        if r.right > r.left && r.bottom > r.top {
                            let p = [(r.left + r.right) / 2, (r.top + r.bottom) / 2];
                            if source.includes(p) {
                                return Some(p);
                            }
                        }
                    }
                }
            }
        }
    }
    if kind == Kind::Key || kind == Kind::Type || matches!(kind, Kind::ScrollUp | Kind::ScrollDown | Kind::ScrollLeft | Kind::ScrollRight) {
        if let Ok(bounds) = source.bounds() {
            if let Some(hwnd) = active_target_hwnd(source, bounds) {
                let mut rect = ::windows::Win32::Foundation::RECT::default();
                if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() {
                    if bounds.width <= 0 || bounds.height <= 0 { return None; }
                    let cx = rect.left.midpoint(rect.right).clamp(bounds.x, bounds.x + bounds.width - 1);
                    let cy = rect.top.midpoint(rect.bottom).clamp(bounds.y, bounds.y + bounds.height - 1);
                    if source.includes([cx, cy]) {
                        return Some([cx, cy]);
                    }
                }
            }
            let center = [bounds.x + bounds.width / 2, bounds.y + bounds.height / 2];
            if source.includes(center) {
                return Some(center);
            }
        }
    }
    None
}
