//! Physical input execution via Win32 SendInput.
//! Releases any partially pressed buttons/keys and yields gracefully if the user grabs the mouse.
use super::{
    input::{Action, Kind},
    source::{Bounds, Source},
};
use ::windows::Win32::{
    Foundation::POINT,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
use std::{thread::sleep, time::Duration};

fn mouse(flags: MOUSE_EVENT_FLAGS, data: i32, x: i32, y: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: x,
                dy: y,
                mouseData: data as u32,
                dwFlags: flags,
                dwExtraInfo: 0,
                time: 0,
            },
        },
    }
}

fn key(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, dwExtraInfo: 0, time: 0 },
        },
    }
}

fn normalize(value: i32, start: i32, length: i32) -> Option<i32> {
    let offset = i64::from(value) - i64::from(start);
    if length <= 0 || offset < 0 || offset >= i64::from(length) {
        return None;
    }
    Some(((2 * offset + 1) * 32768 / i64::from(length)) as i32)
}

fn movement([x, y]: [i32; 2], desktop: Bounds) -> Option<INPUT> {
    Some(mouse(
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        0,
        normalize(x, desktop.x, desktop.width)?,
        normalize(y, desktop.y, desktop.height)?,
    ))
}

fn press(keys: &[VIRTUAL_KEY]) -> Vec<INPUT> {
    let mut out = Vec::new();
    for &vk in keys {
        let flags = if matches!(
            vk,
            VK_LWIN
                | VK_LEFT
                | VK_RIGHT
                | VK_UP
                | VK_DOWN
                | VK_HOME
                | VK_END
                | VK_NEXT
                | VK_PRIOR
                | VK_DELETE
                | VK_INSERT
        ) {
            KEYEVENTF_EXTENDEDKEY
        } else {
            KEYBD_EVENT_FLAGS(0)
        };
        out.push(key(vk, 0, flags));
    }
    let ups = out
        .iter()
        .rev()
        .map(|event| unsafe {
            let down = event.Anonymous.ki;
            key(down.wVk, 0, down.dwFlags | KEYEVENTF_KEYUP)
        })
        .collect::<Vec<_>>();
    out.extend(ups);
    out
}

pub(super) fn start_key(value: &str) -> bool {
    value.trim().eq_ignore_ascii_case("win")
}

/// A point inside the focused item can hit an unrelated UIA Edit (e.g. an
/// Explorer detail column). Window commands don't need that Edit to own focus.
pub(super) fn window_command(value: &str) -> bool {
    let Some(keys) = chord(value) else { return false };
    let Some((&key, modifiers)) = keys.split_last() else { return false };
    let ctrl = modifiers.contains(&VK_CONTROL);
    let alt = modifiers.contains(&VK_MENU);
    let shift = modifiers.contains(&VK_SHIFT);
    match key {
        VK_LWIN | VK_ESCAPE | VK_TAB | VK_RETURN | VK_HOME | VK_END | VK_PRIOR | VK_NEXT
        | VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN => true,
        VK_BACK | VK_DELETE | VK_SPACE => false,
        VK_INSERT => !shift, // Shift+Insert pastes.
        VK_V | VK_X | VK_Y | VK_Z if ctrl => false, // Paste, cut, redo, undo.
        _ if (VK_F1.0..=VK_F12.0).contains(&key.0) => true,
        // Bare/shifted printable keys and AltGr (Ctrl+Alt) can insert text.
        _ => ctrl != alt,
    }
}

pub fn chord(value: &str) -> Option<Vec<VIRTUAL_KEY>> {
    if !super::shortcuts::allowed(value, false) { return None; }
    if start_key(value) {
        return Some(vec![VK_LWIN]);
    }
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let mut parts = lower.split('+').map(str::trim).collect::<Vec<_>>();
    let name = parts.pop()?;
    if name.is_empty() {
        return None;
    }
    let mut keys = vec![];
    for part in parts {
        let vk = match part {
            "shift" => VK_SHIFT,
            "ctrl" | "control" => VK_CONTROL,
            "alt" => VK_MENU,
            _ => return None,
        };
        if keys.contains(&vk) {
            return None;
        }
        keys.push(vk);
    }
    let vk = match name {
        "backspace" => VK_BACK,
        "delete" | "del" => VK_DELETE,
        "insert" | "ins" => VK_INSERT,
        "enter" | "return" => VK_RETURN,
        "tab" => VK_TAB,
        "space" => VK_SPACE,
        "home" => VK_HOME,
        "end" => VK_END,
        "pageup" | "pgup" => VK_PRIOR,
        "pagedown" | "pgdn" => VK_NEXT,
        "left" => VK_LEFT,
        "right" => VK_RIGHT,
        "up" => VK_UP,
        "down" => VK_DOWN,
        "esc" | "escape" => VK_ESCAPE,
        "f1" => VK_F1,
        "f2" => VK_F2,
        "f3" => VK_F3,
        "f4" => VK_F4,
        "f5" => VK_F5,
        "f6" => VK_F6,
        "f7" => VK_F7,
        "f8" => VK_F8,
        "f9" => VK_F9,
        "f10" => VK_F10,
        "f11" => VK_F11,
        "f12" => VK_F12,
        "-" | "minus" => VK_OEM_MINUS,
        "=" | "equal" | "plus" => VK_OEM_PLUS,
        "[" => VK_OEM_4,
        "]" => VK_OEM_6,
        "\\" => VK_OEM_5,
        ";" => VK_OEM_1,
        "'" => VK_OEM_7,
        "," => VK_OEM_COMMA,
        "." => VK_OEM_PERIOD,
        "/" | "slash" => VK_OEM_2,
        "`" => VK_OEM_3,
        _ if name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric() => {
            VIRTUAL_KEY(name.as_bytes()[0].to_ascii_uppercase() as u16)
        }
        _ => return None,
    };
    keys.push(vk);
    Some(keys)
}

fn unicode(c: char) -> Vec<INPUT> {
    let mut result = Vec::new();
    for &mut word in c.encode_utf16(&mut [0; 2]) {
        result.push(key(VIRTUAL_KEY(0), word, KEYEVENTF_UNICODE));
        result.push(key(VIRTUAL_KEY(0), word, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
    }
    result
}

fn releases_for(accepted: &[INPUT]) -> Vec<INPUT> {
    let mut releases: Vec<INPUT> = Vec::new();
    for item in accepted {
        if item.r#type == INPUT_MOUSE {
            let flag = unsafe { item.Anonymous.mi.dwFlags };
            for (down, up) in [
                (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
                (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
                (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
            ] {
                if flag.contains(down) {
                    releases.push(mouse(up, 0, 0, 0));
                }
                if flag.contains(up) {
                    releases.retain(|e| unsafe { e.r#type != INPUT_MOUSE || e.Anonymous.mi.dwFlags != up });
                }
            }
        } else {
            let k = unsafe { item.Anonymous.ki };
            if k.dwFlags.contains(KEYEVENTF_KEYUP) {
                releases.retain(|event| unsafe {
                    event.r#type != INPUT_KEYBOARD
                        || event.Anonymous.ki.wVk != k.wVk
                        || event.Anonymous.ki.wScan != k.wScan
                });
            } else {
                releases.push(key(k.wVk, k.wScan, k.dwFlags | KEYEVENTF_KEYUP));
            }
        }
    }
    releases.reverse();
    releases
}

fn dispatch(events: &[INPUT]) -> bool {
    let count = unsafe { SendInput(events, std::mem::size_of::<INPUT>() as i32) } as usize;
    if count == events.len() {
        return true;
    }
    // A partially accepted batch must never leave a button or modifier held.
    if count > 0 {
        let releases = releases_for(&events[..count]);
        if !releases.is_empty() {
            unsafe {
                SendInput(&releases, std::mem::size_of::<INPUT>() as i32);
            }
        }
    }
    false
}

pub fn keyboard(action: &Action, valid: impl Fn() -> bool) -> bool {
    let Some(value) = action.value.as_deref() else { return false };
    if action.kind == Kind::Key {
        let Some(keys) = chord(value) else { return false };
        // Never turn a standalone Start request into a chord with held modifiers.
        if keys == [VK_LWIN] && [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
            .iter().any(|vk| unsafe { GetAsyncKeyState(vk.0 as i32) < 0 })
        {
            return false;
        }
        return valid() && dispatch(&press(&keys));
    }
    type_text(value, |_, ch| valid() && dispatch(&unicode(ch)))
}

/// One Unicode scalar per dispatch, keeping both halves of surrogate pairs together.
/// A slow target cannot build up a queue of pending input after cancellation.
pub(super) fn type_text(value: &str, mut send: impl FnMut(&str, char) -> bool) -> bool {
    let delay = match value.chars().count() {
        0 => return false,
        1..=24 => 38,
        25..=100 => 24,
        _ => 12,
    };
    for (offset, ch) in value.char_indices() {
        if offset > 0 { sleep(Duration::from_millis(delay)); }
        if !send(&value[..offset], ch) { return false; }
    }
    true
}

fn path(from: [i32; 2], to: [i32; 2]) -> Vec<[i32; 2]> {
    let n = (from[0].abs_diff(to[0]).max(from[1].abs_diff(to[1])) as i32 / 24).clamp(5, 36);
    (1..=n).map(|i| [from[0] + (to[0] - from[0]) * i / n, from[1] + (to[1] - from[1]) * i / n]).collect()
}

pub fn cursor_pos() -> Option<[i32; 2]> {
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt).ok()? };
    Some([pt.x, pt.y])
}

pub fn escape_pressed() -> bool {
    unsafe { (GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8000) != 0 }
}

/// True while the user is physically holding a mouse button (e.g. dragging or selecting text).
fn user_mouse_button_held() -> bool {
    unsafe {
        ((GetAsyncKeyState(VK_LBUTTON.0 as i32)
            | GetAsyncKeyState(VK_RBUTTON.0 as i32)
            | GetAsyncKeyState(VK_MBUTTON.0 as i32)) as u16
            & 0x8000)
            != 0
    }
}

/// Wait briefly so an AI click never interrupts a user's active mouse drag or text selection.
fn wait_for_user_mouse_release(valid: &impl Fn() -> bool) {
    for _ in 0..30 {
        if !user_mouse_button_held() || !valid() {
            return;
        }
        sleep(Duration::from_millis(15));
    }
}

/// Returns true if the user physically yanked the mouse far away from where the agent placed it.
fn user_took_over(expected: [i32; 2]) -> bool {
    cursor_pos().is_some_and(|actual| {
        actual[0].abs_diff(expected[0]) > 120 || actual[1].abs_diff(expected[1]) > 120
    })
}

pub fn pointer(
    action: &Action,
    source: &Source,
    from: [i32; 2],
    valid: impl Fn() -> bool,
) -> bool {
    let desktop = unsafe {
        Bounds {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    };
    wait_for_user_mouse_release(&valid);
    let saved = cursor_pos();
    let in_scope = |p| source.includes(p);
    pointer_sequence(
        action,
        from,
        saved,
        desktop,
        valid,
        in_scope,
        user_took_over,
        cursor_pos,
        dispatch,
    )
}

fn pointer_sequence(
    action: &Action,
    from: [i32; 2],
    saved: Option<[i32; 2]>,
    desktop: Bounds,
    valid: impl Fn() -> bool,
    in_scope: impl Fn([i32; 2]) -> bool,
    took_over: impl Fn([i32; 2]) -> bool,
    cursor_now: impl Fn() -> Option<[i32; 2]>,
    mut dispatch: impl FnMut(&[INPUT]) -> bool,
) -> bool {
    if !valid() || !in_scope(from) {
        return false;
    }
    let Some(start) = movement(from, desktop) else { return false };
    let restore = saved.and_then(|p| movement(p, desktop));
    let button = |flag| mouse(flag, 0, 0, 0);
    let left = [button(MOUSEEVENTF_LEFTDOWN), button(MOUSEEVENTF_LEFTUP)];
    // True only while the real cursor is still exactly where this action parked it.
    // If the user moved their own mouse in between, never yank it back.
    let parked = |expected: [i32; 2]| cursor_now().is_some_and(|p| p == expected);
    // Append cursor restoration inside the SAME atomic SendInput batch so the user's
    // real hardware mouse never visibly jumps away or fuses with the AI's virtual pointer.
    let with_restore = |dispatch: &mut dyn FnMut(&[INPUT]) -> bool, base: &[INPUT], restore_ok: bool| -> bool {
        let mut batch = base.to_vec();
        if restore_ok {
            if let Some(back) = restore {
                batch.push(back);
            }
        }
        dispatch(&batch)
    };
    // Keep AI's virtual cursor independent from the user's real hardware cursor:
    // briefly position, settle 6 ms for Web/Electron pointerenter hit-testing,
    // click/scroll, and immediately restore the user's cursor ONLY if the user
    // did not move their mouse in the meantime (never yank the user's cursor back).
    let click_and_restore = |dispatch: &mut dyn FnMut(&[INPUT]) -> bool, events: &[INPUT]| -> bool {
        if !dispatch(&[start]) {
            return false;
        }
        sleep(Duration::from_millis(6));
        if !valid() {
            if parked(from) {
                if let Some(back) = restore {
                    let _ = dispatch(&[back]);
                }
            }
            return false;
        }
        with_restore(dispatch, events, parked(from))
    };
    match action.kind {
        Kind::Move => {
            if !dispatch(&[start]) { return false; }
            // Keep the cursor over the target long enough for tooltip capture.
            // Never pull it back once the user has moved it.
            let mut active = true;
            for _ in 0..35 {
                sleep(Duration::from_millis(20));
                if !parked(from) { return true; }
                if !valid() {
                    active = false;
                    break;
                }
            }
            if let Some(back) = restore.filter(|_| parked(from)) {
                let _ = dispatch(&[back]);
            }
            active
        }
        Kind::Click => click_and_restore(&mut dispatch, &left),
        Kind::DoubleClick => {
            if !click_and_restore(&mut dispatch, &left) {
                return false;
            }
            sleep(Duration::from_millis(30));
            valid() && click_and_restore(&mut dispatch, &left)
        }
        Kind::RightClick => click_and_restore(
            &mut dispatch,
            &[button(MOUSEEVENTF_RIGHTDOWN), button(MOUSEEVENTF_RIGHTUP)],
        ),
        Kind::MiddleClick => click_and_restore(
            &mut dispatch,
            &[button(MOUSEEVENTF_MIDDLEDOWN), button(MOUSEEVENTF_MIDDLEUP)],
        ),
        Kind::ScrollUp | Kind::ScrollDown | Kind::ScrollLeft | Kind::ScrollRight => {
            let axis = if matches!(action.kind, Kind::ScrollLeft | Kind::ScrollRight) {
                MOUSEEVENTF_HWHEEL
            } else {
                MOUSEEVENTF_WHEEL
            };
            let sign = if matches!(action.kind, Kind::ScrollUp | Kind::ScrollRight) { 1 } else { -1 };
            click_and_restore(&mut dispatch, &[mouse(axis, sign * 360, 0, 0)])
        }
        Kind::Drag => {
            let Some(end) = action.to else { return false };
            if !in_scope(end) {
                return false;
            }
            let points = path(from, end);
            // Position first so web/app pointerenter settles, then press & capture.
            if !valid() || !dispatch(&[start]) {
                return false;
            }
            sleep(Duration::from_millis(20));
            if !valid() || !dispatch(&[left[0]]) {
                if let Some(back) = restore {
                    let _ = dispatch(&[back]);
                }
                return false;
            }
            sleep(Duration::from_millis(20));
            let mut last = from;
            let moved = points.into_iter().all(|p| {
                sleep(Duration::from_millis(12));
                if !valid() || took_over(last) {
                    return false;
                }
                let ok = movement(p, desktop).is_some_and(|m| dispatch(&[m]));
                if ok {
                    last = p;
                }
                ok
            });
            sleep(Duration::from_millis(25));
            // Always release the held button; restore the cursor only if it is still ours.
            let released = with_restore(&mut dispatch, &[left[1]], parked(last));
            moved && released
        }
        _ => false,
    }
}

#[cfg(test)]
#[path = "native_tests.rs"]
mod tests;
