use super::*;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
}

const SECURE: Reply = Reply::Rejected("macOS 安全键盘输入已开启，请手动输入");
const OUTSIDE: Reply = Reply::Rejected("无法确认键盘焦点在共享范围内，请将目标窗口完整移入共享屏幕");

fn native_path(mut parent_role: impl FnMut() -> Option<String>) -> bool {
    for _ in 0..16 {
        match parent_role().as_deref() {
            Some("AXWindow") => return true,
            Some("AXGroup" | "AXScrollArea" | "AXSplitGroup" | "AXTabGroup" | "AXToolbar" | "AXSheet") => {}
            _ => return false,
        }
    }
    false
}

pub(super) fn native_edit(control: &Control, window: Option<&CFType>) -> bool {
    let Some(window) = window else { return false };
    let mut current = control.object.clone();
    editable(&control.role) && native_path(|| {
        current = element(&current, "AXParent")?;
        let role = text(&current, "AXRole")?;
        if role == "AXWindow" && current != *window { return None; }
        Some(role)
    })
}

pub(super) fn check_secure(app: &tauri::AppHandle) -> Result<(), Reply> {
    let (sender, receiver) = std::sync::mpsc::channel();
    app.run_on_main_thread(move || {
        let _ = sender.send(unsafe { IsSecureEventInputEnabled() } != 0);
    }).map_err(|_| UNVERIFIED)?;
    match receiver.recv_timeout(Duration::from_millis(250)) {
        Ok(false) => Ok(()),
        Ok(true) => Err(SECURE),
        Err(_) => Err(UNVERIFIED),
    }
}

pub(super) fn window_in_scope(window: Window, bounds: Bounds) -> Result<(), Reply> {
    let [left, top, width, height] = window.bounds;
    if width > 0. && height > 0. && left >= f64::from(bounds.x) && top >= f64::from(bounds.y)
        && left + width <= f64::from(bounds.x + bounds.width)
        && top + height <= f64::from(bounds.y + bounds.height) {
        Ok(())
    } else { Err(OUTSIDE) }
}

pub(super) fn focused_hit(current: Option<&Focus>, window: Window) -> Result<Hit, Reply> {
    if front_window() != window.identity() { return Err(UNVERIFIED); }
    let Some(current) = current else { return Ok(Hit::default()) };
    if current.pid != window.pid { return Err(UNVERIFIED); }
    let owner = element(&current.app, "AXFocusedWindow");
    if owner.as_ref().is_some_and(|active| !window.matches(active)) { return Err(UNVERIFIED); }
    let Some(field) = &current.field else { return Ok(Hit { owner, control: None }) };
    check_control(field).map_err(Reply::Rejected)?;
    if owner_pid(field) != Ok(window.pid) || element(field, "AXWindow").is_some_and(|parent| {
        !window.matches(&parent) || owner.as_ref().is_some_and(|active| *active != parent)
    }) { return Err(UNVERIFIED); }
    let role = text(field, "AXRole").ok_or(UNVERIFIED)?;
    let control = Control { object: field.clone(), role, name: label(field), rect: rect(field) };
    Ok(Hit { owner, control: Some(control) })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route { Current, FocusEdit, ClickOnce }

pub(super) fn route(target: &Target, kind: Kind) -> Result<Route, Reply> {
    let role = target.control.as_ref().map(|control| control.role.as_str());
    if kind == Kind::Key { return Ok(Route::Current); }
    if role.is_some_and(editable) {
        return Ok(if target.implicit { Route::Current } else { Route::FocusEdit });
    }
    if target.window.kind.is_some() || role.is_some_and(|role| !container(role)) {
        return Err(Reply::Rejected("目标不是可编辑的文本框，请重新定位"));
    }
    Ok(if target.implicit { Route::Current } else { Route::ClickOnce })
}

fn recipient(target: &Target, backend: &Backend, gate: &Gate<'_>) -> Result<Option<Control>, Reply> {
    gate.check(true)?;
    check_secure(&backend.app)?;
    let current = optional_focus(focus(&backend.root)).map_err(|issue| Reply::Rejected(issue.reason()))?;
    if !target.frontmost(current.as_ref()) || Window::hit(backend, target.point)? != target.window {
        return Err(UNVERIFIED);
    }
    let field = focused_hit(current.as_ref(), target.window)?.control;
    gate.check(true)?;
    Ok(field)
}

fn same_recipient(expected: Option<&Control>, actual: Option<&Control>) -> bool {
    match (expected, actual) {
        (None, None) => true,
        (Some(before), Some(after)) => before.object == after.object && before.role == after.role
            && before.rect == after.rect && (before.name == after.name || after.name.is_empty()),
        _ => false,
    }
}

fn check_recipient(target: &Target, route: Route, field: Option<&Control>, action: &Action) -> Result<(), Reply> {
    if route != Route::ClickOnce {
        if !same_recipient(target.control.as_ref(), field) { return Err(UNVERIFIED); }
        return Ok(());
    }
    let Some(field) = field else { return Ok(()) };
    if crate::cua::action::is_sensitive(action, &field.name) {
        return Err(Reply::Rejected("点击后识别到敏感输入框，请重新确认目标"));
    }
    if container(&field.role) { return Ok(()); }
    if !editable(&field.role) { return Err(UNVERIFIED); }
    let [left, top, width, height] = field.rect.ok_or(UNVERIFIED)?;
    let [horizontal, vertical] = target.point;
    if !(left..left.saturating_add(width)).contains(&horizontal)
        || !(top..top.saturating_add(height)).contains(&vertical) { return Err(UNVERIFIED); }
    Ok(())
}

pub(super) async fn send(target: &Target, backend: &mut Backend, action: &Action, gate: &Gate<'_>,
    publish: impl FnOnce(Snapshot, Instant)) -> Result<Reply, Reply> {
    let route = route(target, action.kind)?;
    let needs_click = match route {
        Route::Current => false,
        Route::FocusEdit => {
            let control = target.control.as_ref().ok_or(UNVERIFIED)?;
            let current = target.verify(backend, gate, true)?.ok_or(UNVERIFIED)?;
            current.field.as_ref() != Some(&control.object)
        }
        Route::ClickOnce => true,
    };
    if needs_click {
        let click = Action { target_id: target.id.clone(), kind: Kind::Click, value: None, to: None };
        let reply = pointer::send(target, backend, &click, gate, publish).await?;
        if reply != APPLIED { return Ok(reply); }
        sleep(Duration::from_millis(40)).await;
    }
    let field = recipient(target, backend, gate)?;
    check_recipient(target, route, field.as_ref(), action)?;
    diagnostics::record(target.version, "mac_keyboard", &[
        ("action", action.kind as u64), ("implicit", target.implicit as u64),
        ("ax_edit", field.as_ref().is_some_and(|control| editable(&control.role)) as u64),
    ]);
    keyboard::send(target.window.pid, action.value.as_deref().unwrap_or_default(), action.kind == Kind::Key, || {
        if !same_recipient(field.as_ref(), recipient(target, backend, gate)?.as_ref()) { return Err(UNVERIFIED); }
        Ok(())
    }).await?;
    Ok(APPLIED)
}

#[cfg(test)]
#[path = "mac_typing_tests.rs"]
mod tests;
