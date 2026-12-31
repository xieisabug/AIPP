use super::*;
use crate::cua::{
    action::{target_matches, valid_args, Action, Kind, Reply, Request, Surface, Ticket},
    diagnostics, session::Version,
};
use core_graphics::geometry::CGRect;
use core_foundation::array::CFArrayRef;
use tokio::{sync::oneshot, time::sleep};

#[path = "mac_pointer.rs"]
mod pointer;

unsafe extern "C" {
    fn aipp_cua_hit(x: i32, y: i32, overlay: u32, pid: *mut i32, id: *mut u32, bounds: *mut CGRect) -> bool;
    fn AXUIElementCopyActionNames(object: CFTypeRef, names: *mut CFArrayRef) -> i32;
    fn AXUIElementCopyElementAtPosition(app: CFTypeRef, x: f32, y: f32, out: *mut CFTypeRef) -> i32;
}

const CHANGED: Reply = Reply::Rejected("目标窗口或控件已变化，请重新定位");
const UNVERIFIED: Reply = Reply::Rejected("foreground_unverified");
const ATTRIBUTE_UNSUPPORTED: i32 = -25205;
const UNSUPPORTED: i32 = -25206;
const NOT_IMPLEMENTED: i32 = -25208;
const NO_VALUE: i32 = -25212;
const APPLIED: Reply = Reply::Applied("已提交，请核对画面效果");
type Point = [i32; 2];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Window {
    pub(super) pid: i32,
    pub(super) id: u32,
    kind: Option<protection::WindowKind>,
    bounds: [f64; 4],
}

impl Window {
    fn hit(backend: &Backend, point: Point) -> Result<Self, Reply> {
        Self::at(&backend.app, &backend.display, point)
    }

    pub(super) fn at(app: &tauri::AppHandle, display: &screen::Display, [x, y]: Point) -> Result<Self, Reply> {
        if !display.bounds.contains(x, y) || !matches!(display.visible(), Ok(true)) {
            return Err(Reply::Rejected("共享范围已变化"));
        }
        let mut pid = 0;
        let mut id = 0;
        let mut bounds = CGRect::default();
        if !unsafe { aipp_cua_hit(x, y, display.overlay_id(), &mut pid, &mut id, &mut bounds) } {
            return Err(Reply::Rejected("目标被遮挡或不是可操作的应用窗口"));
        }
        if !display.accepts(id, pid) { return Err(Reply::Rejected("目标被其他窗口遮挡")); }
        let kind = if pid == std::process::id() as i32 {
            Some(crate::cua::windows::macos::workspace_kind(app, id)
                .ok_or(Reply::Rejected(protection::BLOCKED_WINDOW))?)
        } else { None };
        let bounds = [bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height];
        Ok(Self { pid, id, bounds, kind })
    }

    fn matches(&self, window: &CFType) -> bool {
        rect(window).is_some_and(|actual| {
            actual.into_iter().zip(self.bounds)
                .all(|(value, expected)| (f64::from(value) - expected).abs() <= 1.)
        })
    }

    pub(super) fn unique_window(&self, app: &CFType) -> Result<CFType, Reply> {
        let windows = attr(app, "AXWindows").and_then(|value| value.downcast::<CFArray>()).ok_or(UNVERIFIED)?;
        let mut matching = windows.iter().filter_map(|raw| {
            let candidate = unsafe { CFType::wrap_under_get_rule(*raw) };
            (candidate.type_of() == unsafe { AXUIElementGetTypeID() } && self.matches(&candidate))
                .then_some(candidate)
        });
        let first = matching.next().ok_or(UNVERIFIED)?;
        if matching.next().is_some() { return Err(UNVERIFIED); }
        Ok(first)
    }
}

struct Gate<'a> {
    ticket: &'a Ticket,
    reply: &'a oneshot::Sender<Reply>,
}

impl Gate<'_> {
    fn check(&self, foreground: bool) -> Result<(), Reply> {
        self.ticket.check().map_err(Reply::Rejected)?;
        if self.reply.is_closed() {
            return Err(Reply::Rejected("操作已取消"));
        }
        if foreground && !self.ticket.foreground_allowed() {
            return Err(Reply::Rejected("foreground_required"));
        }
        Ok(())
    }
}

#[derive(PartialEq)]
struct Control {
    object: CFType,
    role: String,
    name: String,
    rect: Option<[i32; 4]>,
}

fn container(role: &str) -> bool {
    matches!(role, "AXWindow" | "AXApplication" | "AXWebArea" | "AXScrollArea" | "AXGroup" | "AXVideo" | "AXLayoutArea")
}

fn supports_press(object: &CFType) -> Result<bool, Reply> {
    let mut names = ptr::null();
    match unsafe { AXUIElementCopyActionNames(object.as_CFTypeRef(), &mut names) } {
        0 if !names.is_null() => {}
        UNSUPPORTED | NOT_IMPLEMENTED | NO_VALUE => return Ok(false),
        _ => return Err(CHANGED),
    }
    let names = unsafe { CFArray::<CFString>::wrap_under_create_rule(names) };
    let press = CFString::new("AXPress");
    let supported = names.iter().any(|name| *name == press);
    Ok(supported)
}

#[derive(Default)]
struct Hit {
    owner: Option<CFType>,
    control: Option<Control>,
}

fn hit_control(app: &CFType, window: Window, point: Point) -> Result<Hit, Reply> {
    let mut raw = ptr::null();
    let code = unsafe {
        AXUIElementCopyElementAtPosition(app.as_CFTypeRef(), point[0] as f32, point[1] as f32, &mut raw)
    };
    match code {
        NO_VALUE | NOT_IMPLEMENTED => return Ok(Hit::default()),
        0 if !raw.is_null() => {}
        _ => return Err(Reply::Rejected("无法核实目标应用的辅助功能状态")),
    }
    let object = unsafe { CFType::wrap_under_create_rule(raw) };
    if owner_pid(&object) != Ok(window.pid) {
        return Err(CHANGED);
    }
    check_control(&object).map_err(Reply::Rejected)?;
    let role = text(&object, "AXRole").ok_or(CHANGED)?;
    let owner = if role == "AXWindow" { Some(object.clone()) } else { element(&object, "AXWindow") };
    if owner.as_ref().is_some_and(|owner| !window.matches(owner)) {
        return Err(CHANGED);
    }
    if container(&role) && !(matches!(role.as_str(), "AXGroup" | "AXVideo") && supports_press(&object)?) {
        return Ok(Hit { owner, control: None });
    }
    let name = label(&object);
    let rect = rect(&object);
    Ok(Hit { owner, control: Some(Control { object, role, name, rect }) })
}

fn name_at(control: Option<&Control>) -> &str {
    control.map_or("", |control| &control.name)
}

pub(super) struct Target {
    id: String,
    version: Version,
    created: Instant,
    point: Point,
    window: Window,
    app: CFType,
    ax_window: Option<CFType>,
    control: Option<Control>,
}

impl Target {
    fn validate(&self, action: &Action, ticket: &Ticket) -> Result<(), Reply> {
        let bounds = ticket.bounds;
        if self.id != action.target_id || self.version != ticket.version || !valid_args(action)
            || !bounds.contains(self.point[0], self.point[1])
            || action.to.is_some_and(|[x, y]| !bounds.contains(x, y))
            || (self.control.is_none() && self.created.elapsed() > Duration::from_secs(18))
        {
            return Err(CHANGED);
        }
        if let Some(control) = &self.control {
            if !control.rect.is_some_and(|[left, top, width, height]| {
                width > 0 && height > 0 && bounds.contains(left, top)
                    && bounds.contains(left.saturating_add(width - 1), top.saturating_add(height - 1))
            }) {
                return Err(Reply::Rejected("控件不在共享范围内"));
            }
        } else if action.kind == Kind::Type || (action.kind == Kind::Key && self.ax_window.is_none()) {
            return Err(Reply::Rejected("无法核对键盘目标，请先点击输入控件"));
        }
        Ok(())
    }

    async fn locate(backend: &Backend, point: Point, expected: Option<&str>, gate: &Gate<'_>) -> Result<Self, Reply> {
        optional_focus(focus(&backend.root)).map_err(|issue| Reply::Rejected(issue.reason()))?;
        let window = Window::hit(backend, point)?;
        let raw = unsafe { AXUIElementCreateApplication(window.pid) };
        if raw.is_null() { return Err(CHANGED); }
        let app = unsafe { CFType::wrap_under_create_rule(raw) };
        let Hit { owner, mut control } = hit_control(&app, window, point)?;
        let ax_window = owner.or_else(|| window.unique_window(&app).ok());
        if let Some(expected) = expected {
            for delay in [35, 65, 100] {
                if control.is_some() { break; }
                sleep(Duration::from_millis(delay)).await;
                gate.check(false)?;
                if Window::hit(backend, point)? != window { return Err(CHANGED); }
                let hit = hit_control(&app, window, point)?;
                if hit.owner.is_some() && hit.owner != ax_window { return Err(CHANGED); }
                control = hit.control;
            }
            if !target_matches(expected, name_at(control.as_ref())) {
                return Err(Reply::Rejected("目标控件名称已变化"));
            }
        }
        gate.check(false)?;
        let version = gate.ticket.version;
        diagnostics::record(version, "mac_target", &[("ax_control", control.is_some() as u64)]);
        Ok(Self {
            id: uuid::Uuid::new_v4().to_string(), version, created: Instant::now(),
            point, window, app, ax_window, control,
        })
    }

    fn verify(&self, backend: &Backend, gate: &Gate<'_>, foreground: bool) -> Result<Option<Focus>, Reply> {
        gate.check(foreground)?;
        let current = optional_focus(focus(&backend.root)).map_err(|issue| Reply::Rejected(issue.reason()))?;
        if foreground && !self.frontmost(current.as_ref()) { return Err(UNVERIFIED); }
        let hit = hit_control(&self.app, self.window, self.point)?;
        if (self.control.is_none() && self.created.elapsed() > Duration::from_secs(18))
            || hit.control != self.control || (hit.owner.is_some() && hit.owner != self.ax_window)
            || Window::hit(backend, self.point)? != self.window
        {
            return Err(CHANGED);
        }
        gate.check(foreground)?;
        Ok(current)
    }

    fn frontmost(&self, current: Option<&Focus>) -> bool {
        if let Some(current) = current {
            if current.pid != self.window.pid || current.app != self.app { return false; }
            if let Some(window) = element(&current.app, "AXFocusedWindow") {
                if let Some(expected) = &self.ax_window {
                    return expected == &window && self.window.matches(&window);
                }
                if !self.window.matches(&window) { return false; }
            }
        }
        self.window.kind.is_none() && self.control.is_none()
            && front_window() == ((self.window.pid as isize) << 32 | self.window.id as isize)
    }

    async fn activate(&self, backend: &Backend, gate: &Gate<'_>, current: Option<&Focus>) -> Result<(), Reply> {
        gate.check(true)?;
        if self.frontmost(current) { return Ok(()); }
        self.verify(backend, gate, false)?;
        gate.check(true)?;
        if let Some(window) = self.ax_window.as_ref() {
            if !self.window.matches(window) { return Err(CHANGED); }
            if element(&self.app, "AXFocusedWindow").as_ref() != Some(window) {
                gate.check(true)?;
                if perform(window, "AXRaise") != 0 { return Err(UNVERIFIED); }
            }
        } else if self.control.is_some() || self.window.kind.is_some() {
            return Err(UNVERIFIED);
        }
        gate.check(true)?;
        if set(&self.app, "AXFrontmost", CFBoolean::true_value().as_CFType()) != 0 {
            return Err(UNVERIFIED);
        }
        for _ in 0..12 {
            sleep(Duration::from_millis(25)).await;
            gate.check(true)?;
            match optional_focus(focus(&backend.root)) {
                Ok(current) if self.frontmost(current.as_ref()) => {
                    diagnostics::record(self.version, "mac_activated", &[]);
                    return Ok(());
                }
                Err(issue) if !issue.transient() => return Err(Reply::Rejected(issue.reason())),
                _ => {}
            }
        }
        Err(UNVERIFIED)
    }

    async fn act(&self, backend: &mut Backend, action: Action, gate: &Gate<'_>,
        publish: impl FnOnce(Snapshot, Instant)) -> Result<Reply, Reply> {
        self.validate(&action, gate.ticket)?;
        let current = self.verify(backend, gate, false)?;
        if let Some(control) = &self.control {
            let object = &control.object;
            if action.kind == Kind::Type && editable(&control.role) && text(object, "AXValue").as_deref() == Some("") {
                let value = CFString::new(action.value.as_deref().unwrap_or_default());
                gate.check(false)?;
                match set(object, "AXValue", value.as_CFType()) {
                    0 => return Ok(APPLIED),
                    ATTRIBUTE_UNSUPPORTED | NOT_IMPLEMENTED => {}
                    _ => return Ok(Reply::Status("写入结果待核对")),
                }
            }
            if action.kind == Kind::Click {
                diagnostics::record(self.version, "mac_ax_press", &[]);
                gate.check(false)?;
                if let Some(result) = press_result(perform(object, "AXPress")) { return Ok(result); }
            }
        }
        if pointer::scroll(action.kind).is_some() && self.window.kind.is_none() {
            return pointer::send(self, backend, &action, gate, publish).await;
        }
        self.activate(backend, gate, current.as_ref()).await?;
        let focused = self.verify(backend, gate, true)?;
        if matches!(action.kind, Kind::Key | Kind::Type) {
            let mut focused = focused.ok_or(UNVERIFIED)?;
            if action.kind == Kind::Type {
                let control = self.control.as_ref().filter(|control| editable(&control.role))
                    .ok_or(Reply::Rejected("请先定位可编辑的文本框"))?;
                if focused.field.as_ref() != Some(&control.object) {
                    gate.check(true)?;
                    if set(&control.object, "AXFocused", CFBoolean::true_value().as_CFType()) != 0 {
                        return Err(UNVERIFIED);
                    }
                    focused = self.verify(backend, gate, true)?.ok_or(UNVERIFIED)?;
                }
            }
            let field = focused.field.as_ref().ok_or(UNVERIFIED)?;
            let same = self.control.as_ref().is_some_and(|control| &control.object == field);
            if !same && (self.window.kind.is_some() || self.control.as_ref().is_some_and(|control| editable(&control.role))
                || !text(field, "AXRole").is_some_and(|role| container(&role))) {
                return Err(UNVERIFIED);
            }
            keyboard::send(focused.pid, action.value.as_deref().unwrap_or_default(), action.kind == Kind::Key, || {
                gate.check(true)?;
                let current = focus(&backend.root).map_err(|issue| Reply::Rejected(issue.reason()))?;
                if !self.frontmost(Some(&current)) || current.field.as_ref() != Some(field)
                    || Window::hit(backend, self.point)? != self.window { return Err(UNVERIFIED); }
                check_control(field).map_err(Reply::Rejected)?;
                gate.check(true)
            }).await?;
            return Ok(APPLIED);
        }
        if let Some(control) = &self.control {
            if action.kind == Kind::Focus {
                match set(&control.object, "AXFocused", CFBoolean::true_value().as_CFType()) {
                    0 => return Ok(APPLIED),
                    ATTRIBUTE_UNSUPPORTED | NOT_IMPLEMENTED => {}
                    _ => return Ok(Reply::Status("聚焦结果待核对")),
                }
            }
        }
        pointer::send(self, backend, &action, gate, publish).await
    }
}

fn editable(role: &str) -> bool {
    matches!(role, "AXTextField" | "AXTextArea" | "AXComboBox")
}

fn perform(object: &CFType, action: &str) -> i32 {
    unsafe { AXUIElementPerformAction(object.as_CFTypeRef(), CFString::new(action).as_concrete_TypeRef()) }
}

fn set(object: &CFType, key: &str, value: CFType) -> i32 {
    unsafe { AXUIElementSetAttributeValue(object.as_CFTypeRef(), CFString::new(key).as_concrete_TypeRef(), value.as_CFTypeRef()) }
}

fn press_result(code: i32) -> Option<Reply> {
    match code {
        0 => Some(APPLIED),
        UNSUPPORTED | NOT_IMPLEMENTED => None,
        _ => Some(Reply::Status("控件点击结果待核对，未重复点击")),
    }
}

impl Backend {
    pub async fn request(&mut self, job: Request, ticket: &Ticket, reply: &oneshot::Sender<Reply>,
        publish: impl FnOnce(Snapshot, Instant)) -> Reply {
        let previous = self.target.take();
        let gate = Gate { ticket, reply };
        if ticket.bounds != self.display.bounds || gate.check(false).is_err() { return CHANGED; }
        match job {
            Request::Locate { point, expected_click } => {
                match Target::locate(self, point, expected_click.as_deref(), &gate).await {
                    Ok(target) => {
                        let name = name_at(target.control.as_ref()).to_owned();
                        let id = target.id.clone();
                        let aipp = target.window.kind == Some(protection::WindowKind::Workspace);
                        let [left, top, width, height] = target.window.bounds.map(|value| value.round() as i32);
                        let surface = Surface {
                            window: target.window.id as isize, pid: target.window.pid as u32,
                            bounds: crate::cua::bounds::Bounds { x: left, y: top, width, height },
                            control: target.control.is_some(),
                        };
                        self.target = Some(target);
                        Reply::Located { id, name, aipp, surface: Some(surface) }
                    }
                    Err(reason) => reason,
                }
            }
            Request::Act(action) => {
                let Some(target) = previous else { return CHANGED };
                target.act(self, action, &gate, publish).await.unwrap_or_else(|reason| reason)
            }
        }
    }
}

#[cfg(test)]
#[path = "mac_input_tests.rs"]
mod tests;
