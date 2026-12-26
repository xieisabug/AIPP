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

fn window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if n > 0 {
        String::from_utf16_lossy(&buf[..n as usize])
    } else {
        String::new()
    }
}

/// Choose the target window to inspect: the shared window if single-window sharing,
/// otherwise the foreground non-AIPP window inside the shared monitor bounds,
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
/// For browsers/Electron apps, prefers the active web `Document` subtree first so
/// browser chrome / bookmark bars don't crowd out real page elements.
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
        // If this window contains a web Document (Chrome/Edge/Electron/WebView2), restrict
        // scanning to elements inside the Document rectangle so browser tabs/bookmarks are skipped.
        let mut doc_bounds: Option<Bounds> = None;
        for i in 0..len.min(300) {
            if let Ok(el) = all.GetElement(i) {
                if el.CurrentControlType().map(|c| c.0).unwrap_or(0) == 50030 {
                    if let Ok(r) = el.CurrentBoundingRectangle() {
                        let w = r.right - r.left;
                        let h = r.bottom - r.top;
                        if w > 120 && h > 120 {
                            doc_bounds = Some(Bounds { x: r.left, y: r.top, width: w, height: h });
                            break;
                        }
                    }
                }
            }
        }
        let mut nodes: Vec<UiNode> = Vec::new();
        for i in 0..len.min(700) {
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
            if name.is_empty() || name.chars().count() > 48 {
                continue;
            }
            let Ok(r) = el.CurrentBoundingRectangle() else { continue };
            let w = r.right - r.left;
            let h = r.bottom - r.top;
            if w < 6 || h < 6 || w > bounds.width || h > bounds.height {
                continue;
            }
            let cx = (r.left + r.right) / 2;
            let cy = (r.top + r.bottom) / 2;
            if !bounds.contains(cx, cy) {
                continue;
            }
            if let Some(doc) = doc_bounds {
                if !doc.contains(cx, cy) {
                    continue;
                }
            }
            let Ok(map) = Transform::new(bounds) else { continue };
            let [nx, ny] = map.normalized([cx, cy]);
            // Deduplicate nested Text child sharing the same label and position as its parent Button/Link.
            if let Some(existing) = nodes
                .iter_mut()
                .find(|n| n.name == name && n.center[0].abs_diff(cx) <= 12 && n.center[1].abs_diff(cy) <= 12)
            {
                if is_interactive(ctrl.0) && !is_interactive(existing.control_type) {
                    existing.role = role;
                    existing.control_type = ctrl.0;
                    existing.rect = [r.left, r.top, w, h];
                    existing.center = [cx, cy];
                    existing.norm = [nx, ny];
                }
                continue;
            }
            nodes.push(UiNode {
                name,
                role,
                control_type: ctrl.0,
                rect: [r.left, r.top, w, h],
                center: [cx, cy],
                norm: [nx, ny],
            });
            if nodes.len() >= 120 {
                break;
            }
        }
        (title, nodes)
    }
}

/// Produce a compact human-and-model-readable summary of visible controls for `inspect_ui`.
pub fn summarize(source: &Source, bounds: Bounds) -> String {
    let Some(hwnd) = active_target_hwnd(source, bounds) else {
        return "当前共享区域内未找到活动应用窗口。".into();
    };
    let (title, mut nodes) = scan_window(hwnd, bounds);
    nodes.retain(|n| source.covers(n.rect));
    if nodes.is_empty() {
        return format!("当前窗口「{title}」未暴露可读控件树，请直接根据画面坐标操作。");
    }
    let mut lines = Vec::new();
    for n in nodes.iter().take(45) {
        lines.push(format!("{}「{}」[{},{}]", n.role, n.name, n.norm[0], n.norm[1]));
    }
    format!("当前窗口「{title}」可见内容（0~1000坐标）：{}", lines.join("；"))
}

/// Resolve a semantic target name (e.g. "设置", "主题", "蓝块", "绿色区域") to the best
/// matching UIA node on the active window, preferring inputs for `Kind::Type` and
/// interactive buttons/links for clicks/drags.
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
    let mut best: Option<(i32, UiNode)> = None;
    let mut tied = false;
    for node in nodes {
        if !source.covers(node.rect) { continue; }
        let lower = node.name.to_lowercase();
        let text_score = if lower == q {
            100
        } else if lower.starts_with(&q) {
            80
        } else if lower.contains(&q) {
            65
        } else if q.contains(&lower) && lower.chars().count() >= 2 {
            45
        } else {
            continue;
        };
        if prefer_kind.is_some() && text_score != 100 {
            continue;
        }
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
        // Mild proximity bonus when the model also gave a rough visual hint near one of several duplicates.
        let prox_bonus = hint_point.map_or(0, |h| {
            let dist = ((node.center[0] - h[0]).abs() + (node.center[1] - h[1]).abs()) as i32;
            if dist < 120 {
                12
            } else if dist < 300 {
                6
            } else {
                0
            }
        });
        let total = text_score + role_bonus + prox_bonus;
        if best.as_ref().is_none_or(|(s, _)| total > *s) {
            tied = false;
            best = Some((total, node));
        } else if best.as_ref().is_some_and(|(score, _)| *score == total) {
            tied = true;
        }
    }
    let _ = source::pid(hwnd);
    if tied { None } else { best.map(|(_, node)| node) }
}

/// No guessed desktop center for keyboard input. Require a focused non-password element.
pub fn focused_point(source: &Source, kind: Kind) -> Option<[i32; 2]> {
    let _apartment = Apartment::open().ok()?;
    let uia = automation().ok()?;
    unsafe {
        let el = uia.GetFocusedElement().ok()?;
        if el.CurrentIsPassword().ok()?.as_bool() || el.CurrentIsOffscreen().ok()?.as_bool() { return None; }
        let fg = input::foreground();
        if source.window.is_some() && source.handle != fg { return None; }
        if source.window.is_none() && source.focus_target(fg).is_none() { return None; }
        if kind == Kind::Type && !matches!(el.CurrentControlType().ok()?.0, 50004 | 50030) {
            return None;
        }
        let r = el.CurrentBoundingRectangle().ok()?;
        if r.right <= r.left || r.bottom <= r.top { return None; }
        let p = [(r.left + r.right) / 2, (r.top + r.bottom) / 2];
        (input::hit(source, p) == Some(fg)).then_some(p)
    }
}
