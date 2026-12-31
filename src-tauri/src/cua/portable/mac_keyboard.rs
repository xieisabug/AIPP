use core_graphics::event::{CGEvent, CGEventFlags};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use crate::cua::action::Reply;
use std::time::Duration;

pub(in crate::cua::portable) fn chord(value: &str) -> Option<(u16, CGEventFlags)> {
    let lower = value.trim().to_ascii_lowercase();
    let mut parts = lower.split('+').map(str::trim);
    let name = parts.next_back()?;
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    for part in parts {
        let modifier = match part {
            "ctrl" | "control" => &mut ctrl,
            "alt" => &mut alt,
            "shift" => &mut shift,
            _ => return None,
        };
        if *modifier { return None; }
        *modifier = true;
    }
    let code = match name {
        "a" => 0, "s" => 1, "d" => 2, "f" => 3, "h" => 4, "g" => 5, "z" => 6,
        "x" => 7, "c" => 8, "v" => 9, "b" => 11, "q" => 12, "w" => 13, "e" => 14,
        "r" => 15, "y" => 16, "t" => 17, "1" => 18, "2" => 19, "3" => 20, "4" => 21,
        "6" => 22, "5" => 23, "=" | "equal" | "plus" => 24, "9" => 25, "7" => 26,
        "-" | "minus" => 27, "8" => 28, "0" => 29, "]" => 30, "o" => 31, "u" => 32,
        "[" => 33, "i" => 34, "p" => 35, "enter" | "return" => 36, "l" => 37, "j" => 38,
        "'" => 39, "k" => 40, ";" => 41, "\\" => 42, "," => 43, "/" | "slash" => 44,
        "n" => 45, "m" => 46, "." => 47, "tab" => 48, "space" => 49, "`" => 50,
        "backspace" => 51, "escape" | "esc" => 53, "home" => 115, "pageup" | "pgup" => 116,
        "delete" | "del" => 117, "end" => 119, "pagedown" | "pgdn" => 121,
        "left" => 123, "right" => 124, "down" => 125, "up" => 126,
        "f1" => 122, "f2" => 120, "f3" => 99, "f4" => 118, "f5" => 96, "f6" => 97,
        "f7" => 98, "f8" => 100, "f9" => 101, "f10" => 109, "f11" => 103, "f12" => 111,
        _ => return None,
    };
    if (alt && matches!(code, 48 | 118 | 53 | 49)) || (ctrl && matches!(code, 53 | 49 | 12 | 4 | 50))
        || (ctrl && matches!(code, 51 | 117)) || (ctrl && shift && matches!(code, 20 | 21 | 23)) {
        return None;
    }
    let mut flags = CGEventFlags::empty();
    if shift { flags |= CGEventFlags::CGEventFlagShift; }
    if ctrl && code == 48 {
        flags |= CGEventFlags::CGEventFlagControl;
    } else if ctrl || (alt && matches!(code, 123 | 124)) {
        flags |= CGEventFlags::CGEventFlagCommand;
    }
    if alt && !matches!(code, 123 | 124) { flags |= CGEventFlags::CGEventFlagAlternate; }
    Some((code, flags))
}

fn post(pid: i32, code: u16, flags: CGEventFlags, text: Option<&str>,
    verify: &impl Fn() -> Result<(), Reply>) -> Result<(), Reply> {
    let failed = || Reply::Rejected("无法创建键盘事件");
    let source = CGEventSource::new(CGEventSourceStateID::CombinedSessionState).map_err(|_| failed())?;
    let down = CGEvent::new_keyboard_event(source.clone(), code, true).map_err(|_| failed())?;
    let up = CGEvent::new_keyboard_event(source, code, false).map_err(|_| failed())?;
    if let Some(text) = text { down.set_string(text); }
    verify()?;
    for event in [down, up] {
        event.set_flags(flags);
        event.post_to_pid(pid);
    }
    Ok(())
}

pub(super) async fn send(pid: i32, value: &str, shortcut: bool,
    verify: impl Fn() -> Result<(), Reply>) -> Result<(), Reply> {
    if shortcut {
        let (code, flags) = chord(value).ok_or(Reply::Rejected("不支持该快捷键"))?;
        return post(pid, code, flags, None, &verify);
    }
    let delay = match value.chars().count() { 1..=24 => 38, 25..=100 => 24, _ => 12 };
    for (offset, character) in value.char_indices() {
        if offset > 0 { tokio::time::sleep(Duration::from_millis(delay)).await; }
        let mut bytes = [0; 4];
        let result = post(pid, 0, CGEventFlags::empty(), Some(character.encode_utf8(&mut bytes)), &verify);
        if offset > 0 && result.is_err() {
            return Err(Reply::Status("输入中断，可能已写入部分文字，请核对内容"));
        }
        result?;
    }
    Ok(())
}
