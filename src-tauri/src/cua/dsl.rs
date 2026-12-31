use super::Kind;

/// Freefall-inspired ultra-compact per-line command DSL for streaming execution.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DslCommand {
    Act {
        kind: Kind,
        point: Option<[f64; 2]>,
        to: Option<[f64; 2]>,
        target: Option<String>,
        to_target: Option<String>,
        value: Option<String>,
    },
    Point {
        point: [f64; 2],
        caption: String,
    },
    Wait(u64),
    Say(String),
    Ask(String),
    Done(String),
    Answer(String),
    Annotate,
    Screen { index: usize, resume: bool },
    Detail,
    Compare(usize),
}

fn unquote(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2 && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\''))) {
        let inner = &t[1..t.len() - 1];
        inner.replace("\\\"", "\"").replace("\\'", "'").replace("\\\\", "\\")
    } else {
        t.to_owned()
    }
}

fn parse_pair(a: &str, b: &str) -> Option<[f64; 2]> {
    let x: f64 = a.trim_matches(|c: char| matches!(c, '[' | ',' | '(')).parse().ok()?;
    let y: f64 = b.trim_matches(|c: char| matches!(c, ']' | ',' | ')')).parse().ok()?;
    (x.is_finite() && y.is_finite() && (0.0..=1000.0).contains(&x) && (0.0..=1000.0).contains(&y)).then_some([x, y])
}

/// Parse one line of the Freefall-style streaming command DSL.
/// Examples:
///   `click 420 180 "搜索框"`
///   `double 300 200`
///   `right 500 500`
///   `type "AIPP 实时协助"`
///   `type 420 180 "AIPP 实时协助"`
///   `press Enter` / `press Ctrl+A`
///   `scroll down 500 500` / `scroll up`
///   `drag 100 200 600 400`
///   `move 320 440`
///   `point 420 180 "这里点设置"`
///   `wait 1000`
///   `say "正在打开设置"`
///   `ask "请确认是否发送"`
///   `done "已完成设置"`
pub(crate) fn parse_dsl_line(raw: &str) -> Option<DslCommand> {
    let line = raw.trim().trim_start_matches(|c: char| c == '-' || c == '*' || c == '•').trim();
    if line.is_empty() || line.starts_with("```") || line.starts_with('#') || line.starts_with("//") {
        return None;
    }
    let (cmd_raw, rest) = match line.split_once(char::is_whitespace) {
        Some((c, r)) => (c, r.trim()),
        None => (line, ""),
    };
    let cmd = cmd_raw.to_ascii_lowercase();
    match cmd.as_str() {
        "answer" if !rest.is_empty() => Some(DslCommand::Answer(unquote(rest))),
        "annotate" if rest.trim().is_empty() => Some(DslCommand::Annotate),
        "screen" => {
            let mut args = rest.split_whitespace();
            let index = args.next()?.parse::<usize>().ok()?.checked_sub(1)?;
            let resume = match args.next() {
                Some("continue") => true,
                None => false,
                _ => return None,
            };
            if args.next().is_some() { return None; }
            Some(DslCommand::Screen { index, resume })
        }
        "detail" if rest.is_empty() => Some(DslCommand::Detail),
        "compare" => rest.trim().parse().ok().map(DslCommand::Compare),
        "done" | "finish" => Some(DslCommand::Done(unquote(rest))),
        "ask" | "blocked" => Some(DslCommand::Ask(if rest.is_empty() {
            "需要你确认或补充信息".into()
        } else {
            unquote(rest)
        })),
        "say" | "note" | "status" => {
            let msg = unquote(rest);
            (!msg.is_empty()).then_some(DslCommand::Say(msg))
        }
        "wait" | "sleep" => {
            let ms = rest.split_whitespace().next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(1000);
            Some(DslCommand::Wait(ms))
        }
        "press" | "key" | "hotkey" => {
            let value = unquote(rest);
            (!value.is_empty()).then_some(DslCommand::Act {
                kind: Kind::Key,
                point: None,
                to: None,
                target: None,
                to_target: None,
                value: Some(value),
            })
        }
        "type" | "input" | "write" => {
            if rest.is_empty() {
                return None;
            }
            // Supports both `type "hello"` and `type 420 180 "hello"`.
            let mut parts = rest.splitn(3, char::is_whitespace);
            if let (Some(a), Some(b), Some(c)) = (parts.next(), parts.next(), parts.next()) {
                if let Some(pt) = parse_pair(a, b) {
                    let val = unquote(c);
                    if !val.is_empty() {
                        return Some(DslCommand::Act {
                            kind: Kind::Type,
                            point: Some(pt),
                            to: None,
                            target: None,
                            to_target: None,
                            value: Some(val),
                        });
                    }
                }
            }
            let val = unquote(rest);
            (!val.is_empty()).then_some(DslCommand::Act {
                kind: Kind::Type,
                point: None,
                to: None,
                target: None,
                to_target: None,
                value: Some(val),
            })
        }
        "click" | "double" | "double_click" | "right" | "right_click" | "middle" | "middle_click" | "move" | "hover" | "focus" => {
            let kind = match cmd.as_str() {
                "double" | "double_click" => Kind::DoubleClick,
                "right" | "right_click" => Kind::RightClick,
                "middle" | "middle_click" => Kind::MiddleClick,
                "move" | "hover" => Kind::Move,
                "focus" => Kind::Focus,
                _ => Kind::Click,
            };
            let tokens: Vec<&str> = rest.splitn(3, char::is_whitespace).collect();
            if tokens.len() >= 2 {
                if let Some(pt) = parse_pair(tokens[0], tokens[1]) {
                    let target = tokens.get(2).map(|s| unquote(s)).filter(|s| !s.is_empty());
                    return Some(DslCommand::Act {
                        kind,
                        point: Some(pt),
                        to: None,
                        target,
                        to_target: None,
                        value: None,
                    });
                }
            }
            let target = unquote(rest);
            (!target.is_empty()).then_some(DslCommand::Act {
                kind,
                point: None,
                to: None,
                target: Some(target),
                to_target: None,
                value: None,
            })
        }
        "point" | "annotate" => {
            let tokens: Vec<&str> = rest.splitn(3, char::is_whitespace).collect();
            if tokens.len() >= 2 {
                if let Some(pt) = parse_pair(tokens[0], tokens[1]) {
                    let caption = tokens.get(2).map(|s| unquote(s)).unwrap_or_default();
                    return Some(DslCommand::Point { point: pt, caption });
                }
            }
            None
        }
        "drag" => {
            let tokens: Vec<&str> = rest.split_whitespace().collect();
            if tokens.len() >= 4 {
                if let (Some(from), Some(to)) = (parse_pair(tokens[0], tokens[1]), parse_pair(tokens[2], tokens[3])) {
                    return Some(DslCommand::Act {
                        kind: Kind::Drag,
                        point: Some(from),
                        to: Some(to),
                        target: None,
                        to_target: None,
                        value: None,
                    });
                }
            }
            None
        }
        "scroll" | "scroll_up" | "scroll_down" | "scroll_left" | "scroll_right" => {
            let (kind, tail) = match cmd.as_str() {
                "scroll_up" => (Kind::ScrollUp, rest),
                "scroll_down" => (Kind::ScrollDown, rest),
                "scroll_left" => (Kind::ScrollLeft, rest),
                "scroll_right" => (Kind::ScrollRight, rest),
                _ => {
                    let (dir, after) = match rest.split_once(char::is_whitespace) {
                        Some((d, a)) => (d.to_ascii_lowercase(), a.trim()),
                        None => (rest.to_ascii_lowercase(), ""),
                    };
                    let k = match dir.as_str() {
                        "up" => Kind::ScrollUp,
                        "left" => Kind::ScrollLeft,
                        "right" => Kind::ScrollRight,
                        _ => Kind::ScrollDown,
                    };
                    (k, after)
                }
            };
            let tokens: Vec<&str> = tail.split_whitespace().collect();
            let point = if tokens.len() >= 2 { parse_pair(tokens[0], tokens[1]) } else { None };
            Some(DslCommand::Act {
                kind,
                point,
                to: None,
                target: None,
                to_target: None,
                value: None,
            })
        }
        _ => None,
    }
}
