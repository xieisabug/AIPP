use super::action::Kind;

#[derive(Clone, Debug)]
pub struct UiNode {
    pub name: String,
    pub role: &'static str,
    pub control_type: i32,
    pub rect: [i32; 4],
    pub center: [i32; 2],
    pub norm: [i32; 2],
}

pub(super) fn role_label(ctrl: i32) -> Option<&'static str> {
    match ctrl {
        50000 => Some("按钮"),
        50002 => Some("复选框"),
        50003 => Some("下拉框"),
        50004 => Some("输入框"),
        50005 => Some("链接"),
        50007 => Some("列表项"),
        50011 => Some("菜单项"),
        50013 => Some("单选框"),
        50015 => Some("滑块"),
        50019 => Some("标签页"),
        50020 => Some("文本"),
        50026 => Some("区域"),
        _ => None,
    }
}

pub(super) fn is_interactive(ctrl: i32) -> bool {
    matches!(ctrl, 50000 | 50002 | 50003 | 50004 | 50005 | 50007 | 50011 | 50013 | 50015 | 50019)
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

pub(super) fn resolve(nodes: impl IntoIterator<Item = UiNode>, query: &str, prefer_kind: Option<Kind>,
    hint_point: Option<[i32; 2]>) -> Option<UiNode> {
    let q = query.trim().to_lowercase();
    if q.is_empty() { return None; }
    let mut best: Option<(i32, i32, UiNode)> = None;
    let mut tied = false;
    for node in nodes {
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
            node.center[0].abs_diff(h[0]).saturating_add(node.center[1].abs_diff(h[1])).min(i32::MAX as u32) as i32
        });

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
    if tied { None } else { best.map(|(_, _, node)| node) }
}

#[cfg(test)]
#[path = "controls_tests.rs"]
mod tests;
