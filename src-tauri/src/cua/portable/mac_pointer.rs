use super::*;
use core_graphics::event::{
    CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton, EventField, ScrollEventUnit,
};

unsafe extern "C" {
    fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
}

const FAILED: Reply = Reply::Rejected("无法创建键鼠事件");
const INTERRUPTED: Reply = Reply::Status("鼠标已被接管，操作中断");

fn source() -> Result<CGEventSource, Reply> {
    CGEventSource::new(CGEventSourceStateID::CombinedSessionState).map_err(|_| FAILED)
}

fn mouse_busy() -> bool {
    (0..3).any(|button| unsafe { CGEventSourceButtonState(0, button) })
}

fn position([x, y]: Point) -> CGPoint {
    CGPoint::new(f64::from(x), f64::from(y))
}

fn mouse(source: &CGEventSource, kind: CGEventType, point: Point, button: CGMouseButton) -> Result<CGEvent, Reply> {
    let event = CGEvent::new_mouse_event(source.clone(), kind, position(point), button).map_err(|_| FAILED)?;
    event.set_flags(CGEventFlags::empty());
    Ok(event)
}

struct Cursor {
    original: CGEvent,
    last: Point,
    release: Option<CGEvent>,
}

impl Cursor {
    fn check(&self) -> Result<(), Reply> {
        if cursor_point().ok() != Some(self.last) || (self.release.is_none() && mouse_busy()) {
            return Err(INTERRUPTED);
        }
        Ok(())
    }

    fn lift(&mut self) {
        if let Some(up) = self.release.take() {
            up.set_location(position(cursor_point().unwrap_or(self.last)));
            up.post(CGEventTapLocation::HID);
        }
    }
}

impl Drop for Cursor {
    fn drop(&mut self) {
        self.lift();
        if self.check().is_ok() && desktop_access().is_ok() {
            self.original.post(CGEventTapLocation::HID);
        }
    }
}

pub(super) fn drag_path(from: Point, to: Point) -> impl Iterator<Item = Point> {
    (1..=12).map(move |step| std::array::from_fn(|axis| {
        let start = i64::from(from[axis]);
        (start + (i64::from(to[axis]) - start) * step / 12) as i32
    }))
}

pub(super) fn buttons(kind: Kind) -> (CGMouseButton, CGEventType, CGEventType, i64) {
    use CGEventType::*;
    match kind {
        Kind::RightClick => (CGMouseButton::Right, RightMouseDown, RightMouseUp, 1),
        Kind::MiddleClick => (CGMouseButton::Center, OtherMouseDown, OtherMouseUp, 1),
        Kind::DoubleClick => (CGMouseButton::Left, LeftMouseDown, LeftMouseUp, 2),
        _ => (CGMouseButton::Left, LeftMouseDown, LeftMouseUp, 1),
    }
}

pub(super) fn scroll(kind: Kind) -> Option<(i32, i32)> {
    match kind {
        Kind::ScrollUp => Some((6, 0)),
        Kind::ScrollDown => Some((-6, 0)),
        Kind::ScrollLeft => Some((0, 6)),
        Kind::ScrollRight => Some((0, -6)),
        _ => None,
    }
}

pub(super) async fn send(target: &Target, backend: &mut Backend, action: &Action, gate: &Gate<'_>,
    publish: impl FnOnce(Snapshot, Instant)) -> Result<Reply, Reply> {
    if matches!(action.kind, Kind::Key | Kind::Type) { return Err(CHANGED); }
    let source = source()?;
    let point = target.point;
    let kind = action.kind;
    if let Some((vertical, horizontal)) = scroll(kind) {
        let event = CGEvent::new_scroll_event(source, ScrollEventUnit::LINE, 2, vertical, horizontal, 0)
            .map_err(|_| FAILED)?;
        event.set_location(position(point));
        target.verify(backend, gate, target.window.kind.is_some())?;
        event.post_to_pid(target.window.pid);
        return Ok(APPLIED);
    }
    if let Some(end) = action.to {
        if Window::hit(backend, end)? != target.window { return Err(CHANGED); }
        hit_control(&target.app, target.window, end)?;
    }
    for _ in 0..20 {
        if !mouse_busy() { break; }
        sleep(Duration::from_millis(25)).await;
        gate.check(true)?;
    }
    target.verify(backend, gate, true)?;
    if mouse_busy() { return Err(INTERRUPTED); }
    let original = mouse(&source, CGEventType::MouseMoved, cursor_point().map_err(|_| FAILED)?, CGMouseButton::Left)?;
    let moved = mouse(&source, CGEventType::MouseMoved, point, CGMouseButton::Left)?;
    diagnostics::record(target.version, "mac_pointer", &[("kind", kind as u64)]);
    gate.check(true)?;
    moved.post(CGEventTapLocation::HID);
    let mut cursor = Cursor { original, last: point, release: None };
    if kind == Kind::Move {
        for _ in 0..31 {
            sleep(Duration::from_millis(20)).await;
            cursor.check()?;
            gate.check(true)?;
        }
        let sampled = Instant::now();
        let sample = backend.frame().await.map_err(|_| Reply::Status("悬停画面采集失败"))?;
        if let Err(reason) = sample {
            publish(Err(reason), sampled);
            return Err(Reply::Rejected(reason));
        }
        cursor.check()?;
        gate.check(true)?;
        publish(sample, sampled);
        sleep(Duration::from_millis(60)).await;
        return Ok(APPLIED);
    }
    let (button, down_type, up_type, count) = buttons(kind);
    for click in 1..=count {
        sleep(Duration::from_millis(35)).await;
        let down = mouse(&source, down_type, point, button)?;
        let up = mouse(&source, up_type, point, button)?;
        for event in [&down, &up] { event.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, click); }
        target.verify(backend, gate, true)?;
        cursor.check()?;
        gate.check(true)?;
        cursor.release = Some(up);
        down.post(CGEventTapLocation::HID);
        diagnostics::record(target.version, "mac_mouse_down", &[("kind", kind as u64)]);
        sleep(Duration::from_millis(22)).await;
        if let Some(end) = action.to {
            for next in drag_path(point, end) {
                if !optional_focus(focus(&backend.root)).is_ok_and(|current| target.frontmost(current.as_ref()))
                    || Window::hit(backend, next)? != target.window {
                    return Err(CHANGED);
                }
                let dragged = mouse(&source, CGEventType::LeftMouseDragged, next, button)?;
                cursor.check()?;
                gate.check(true)?;
                dragged.post(CGEventTapLocation::HID);
                cursor.last = next;
                sleep(Duration::from_millis(16)).await;
            }
        }
        cursor.lift();
    }
    sleep(Duration::from_millis(25)).await;
    Ok(APPLIED)
}
