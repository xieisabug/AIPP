//! Shared key grammar for the native encoders and offline CUA evaluator.
pub(crate) fn allowed(value: &str, mac: bool) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    if lower == "win" {
        return !mac;
    }
    let mut parts = lower.split('+').map(str::trim);
    let Some(key) = parts.next_back() else { return false };
    let (mut ctrl, mut alt, mut shift) = (false, false, false);
    for part in parts {
        let flag = match part {
            "ctrl" | "control" => &mut ctrl,
            "alt" => &mut alt,
            "shift" => &mut shift,
            _ => return false,
        };
        if *flag { return false; }
        *flag = true;
    }
    if alt && matches!(key, "tab" | "f4" | "esc" | "escape" | "space") { return false; }
    if ctrl && matches!(key, "esc" | "escape") { return false; }
    if ctrl && (alt || mac) && matches!(key, "del" | "delete") { return false; }
    if mac && ctrl && (matches!(key, "space" | "q" | "h" | "`" | "backspace")
        || (shift && matches!(key, "3" | "4" | "5"))) {
        return false;
    }
    (key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric())
        || matches!(key, "backspace" | "del" | "delete" | "enter" | "return" | "tab" | "space"
            | "home" | "end" | "pageup" | "pgup" | "pagedown" | "pgdn" | "left" | "right"
            | "up" | "down" | "esc" | "escape" | "f1" | "f2" | "f3" | "f4" | "f5" | "f6"
            | "f7" | "f8" | "f9" | "f10" | "f11" | "f12" | "-" | "minus" | "=" | "equal"
            | "plus" | "[" | "]" | "\\" | ";" | "'" | "," | "." | "/" | "slash" | "`")
        || (!mac && matches!(key, "insert" | "ins"))
}
