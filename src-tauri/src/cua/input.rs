//! Hybrid grounding worker: UI Automation enriches control semantics and guards
//! password fields, while visual coordinate input serves as a reliable fallback
//! for modern Electron/Web/Canvas apps where UIA trees are incomplete.
use super::{
    capture::{automation, Apartment},
    diagnostics as diag, native,
    source::{self, Source},
};
use ::windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, WPARAM},
    UI::{Accessibility::*, WindowsAndMessaging::*},
};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
#[cfg(test)]
use super::session::Version;
#[cfg(test)]
use std::sync::{atomic::{AtomicBool, AtomicU64, Ordering}, Arc};
#[cfg(test)]
use tokio_util::sync::CancellationToken;

/// Reply code: the action needs OS-level (global) input, but foreground input
/// has not been authorized for the current instruction.
pub const FOREGROUND_REQUIRED: &str = "foreground_required";
/// Reply code: foreground input was authorized, but the target window or its
/// focus could not be verified at the moment of input, so nothing was sent.
pub const FOREGROUND_UNVERIFIED: &str = "foreground_unverified";

/// Decide whether global input may be used. Pure so both the action path and
/// tests share the exact rule: authorization first, then verification.
pub fn foreground_gate(allowed: bool, verified: bool) -> Result<(), &'static str> {
    if !allowed {
        return Err(FOREGROUND_REQUIRED);
    }
    if !verified {
        return Err(FOREGROUND_UNVERIFIED);
    }
    Ok(())
}

pub fn foreground() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}

pub fn can_annotate(source: &Source, point: [i32; 2]) -> bool {
    check_annotation(source, point).is_ok()
}

pub(super) fn check_annotation(source: &Source, point: [i32; 2]) -> Result<(), &'static str> {
    if source.window.is_none() {
        source.includes(point).then_some(()).ok_or("标注位置不在选中的显示器内")
    } else {
        hit_window(source, point).map(|_| ())
    }
}

pub fn hit(source: &Source, [x, y]: [i32; 2]) -> Option<isize> {
    hit_window(source, [x, y]).ok()
}

pub(super) fn hit_window(source: &Source, [x, y]: [i32; 2]) -> Result<isize, &'static str> {
    if !source.includes([x, y]) {
        return Err("目标点不在共享范围内");
    }
    let hwnd = unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) };
    if hwnd.0.is_null() {
        return Err("目标点没有可命中的窗口");
    }
    let pid = source::pid(hwnd);
    if pid == 0 {
        return Err("目标窗口已关闭，请重新定位");
    }
    if !source::allowed_window(hwnd, pid, &source.aipp_windows) {
        return Err("目标点位于实时协助控件或受保护的 AIPP 窗口，请移开遮挡后重试");
    }
    if source.window.is_some() && hwnd != source.hwnd() {
        return Err("目标点被其他窗口遮挡，请将共享窗口切到前台");
    }
    Ok(hwnd.0 as isize)
}

pub use super::action::*;

type Job = (Request, Ticket, oneshot::Sender<Reply>);
pub struct Worker(mpsc::Sender<Job>);

impl Worker {
    pub fn new(source: Source) -> Result<Self, String> {
        let (send, mut rx) = mpsc::channel::<Job>(2);
        std::thread::Builder::new()
            .name("cua-uia".into())
            .spawn(move || {
                let Ok(_apartment) = Apartment::open() else { return };
                let uia = automation().ok();
                let mut target = None;
                while let Some((request, ticket, response)) = rx.blocking_recv() {
                    let reply = match request {
                        Request::Locate { point, expected_click } => {
                            target = None;
                            unsafe { Target::locate_for_action(&source, uia.as_ref(), point, &ticket, expected_click.as_deref()) }.map(|found| {
                                let reply = Reply::Located {
                                    id: found.id.clone(),
                                    name: found.name.clone(),
                                    aipp: source.aipp_windows.kind(found.root) == Some(source::WindowKind::Workspace),
                                };
                                target = Some(found);
                                reply
                            })
                        }
                        Request::Act(action) => target
                            .take()
                            .ok_or("目标已失效，请重新定位")
                            .and_then(|t| unsafe { t.act(&source, uia.as_ref(), &action, &ticket) }),
                    };
                    let _ = response.send(reply.unwrap_or_else(Reply::Status));
                }
            })
            .map_err(|_| "无法启动控件检查线程")?;
        Ok(Self(send))
    }

    pub async fn request(&self, job: Request, ticket: Ticket) -> Reply {
        let locating = matches!(job, Request::Locate { .. });
        let (send, rx) = oneshot::channel();
        let deadline = ticket.deadline;
        if self.0.try_send((job, ticket, send)).is_err() {
            return Reply::Status("上一步操作仍在执行中");
        }
        match tokio::time::timeout_at(deadline.into(), rx).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => Reply::Status("Windows 控件服务已中断"),
            Err(_) if locating => Reply::Status("定位超时，尚未操作"),
            Err(_) => Reply::Status("执行超时，请查看画面确认结果"),
        }
    }
}

struct Target {
    id: String,
    name: String,
    point: [i32; 2],
    root: isize,
    pid: u32,
    /// Process + process birth time of the target window; catches a closed
    /// and reopened window reusing the same handle. `None` when process metadata is unavailable.
    identity: Option<(u32, u64)>,
    element: Option<IUIAutomationElement>,
    edit: bool,
    rev: u64,
    created: Instant,
}

unsafe fn belongs_to_window(uia: &IUIAutomation, element: &IUIAutomationElement, root: HWND) -> bool {
    if element.CurrentProcessId().ok().map(|id| id as u32) == Some(source::pid(root)) {
        return true;
    }
    let Ok(walker) = uia.RawViewWalker() else { return false };
    let mut node = element.clone();
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(1500) {
        if let Ok(window) = node.CurrentNativeWindowHandle() {
            if !window.0.is_null() {
                return window == root || GetAncestor(window, GA_ROOT) == root;
            }
        }
        let Ok(parent) = walker.GetParentElement(&node) else { return false };
        node = parent;
    }
    false
}

unsafe fn is_focused_password(uia: Option<&IUIAutomation>) -> bool {
    let Some(uia) = uia else { return false };
    uia.GetFocusedElement()
        .and_then(|f| f.CurrentIsPassword())
        .is_ok_and(|b| b.as_bool())
}

// A semantic hit must agree with the requested control. A canvas with no
// accessible name still depends on the independent visual stability checks.
fn target_matches(expected: &str, actual: &str) -> bool {
    fn normalize(text: &str) -> String {
        let value = text.trim().to_lowercase();
        for suffix in ["托盘图标", "桌面快捷方式", "快捷方式", "图标", "按钮", "菜单项", "空白处"] {
            if let Some(base) = value.strip_suffix(suffix).filter(|s| !s.trim().is_empty()) {
                return base.trim().to_owned();
            }
        }
        value
    }
    let expected = normalize(expected);
    let actual = normalize(actual);
    actual.is_empty() || expected == actual || actual.strip_prefix(&expected).is_some_and(|rest|
        rest.starts_with([' ', '（', '(', '：', ':', '，', ',']))
}

impl Target {
    /// Hybrid locate: validates screen scope & window hit, then queries UIA as an
    /// optional semantic enrichment (hard-blocking only explicit password fields or disabled controls).
    /// When sharing a single window that is temporarily behind another window, still resolves
    /// to the shared window so `authorize_foreground` can bring it forward before acting.
    unsafe fn locate(
        source: &Source,
        uia: Option<&IUIAutomation>,
        point: [i32; 2],
        ticket: &Ticket,
    ) -> Result<Self, &'static str> {
        ticket.check()?;
        if !source.includes(point) || !ticket.bounds.contains(point[0], point[1]) {
            return Err("目标不在当前共享画面内");
        }
        let (root, visible_target) = match hit_window(source, point) {
            Ok(hwnd) => (hwnd, true),
            Err(_) if source.window.is_some() && ticket.foreground_allowed() => {
                // Single shared window may currently sit behind another window; bring it forward during act().
                (source.handle, false)
            }
            Err(reason) => return Err(reason),
        };
        diag::record(
            ticket.version,
            "hit",
            &[
                ("foreground", (foreground() == root) as u64),
                ("aipp_window", source.aipp_windows.kind(root).is_some() as u64),
            ],
        );

        let mut element = None;
        let mut name = String::new();
        // Never save a control from the covering window, even if both belong to AIPP.
        if let Some(uia) = uia.filter(|_| visible_target) {
            if let Ok(el) = uia.ElementFromPoint(POINT { x: point[0], y: point[1] }) {
                if el.CurrentIsPassword().is_ok_and(|b| b.as_bool()) {
                    return Err("密码框需要手动操作");
                }
                if el.CurrentIsEnabled().is_ok_and(|b| !b.as_bool()) {
                    return Err("目标控件已禁用");
                }
                diag::record(
                    ticket.version,
                    "uia_element",
                    &[
                        ("control", el.CurrentControlType().map(|v| v.0 as u64).unwrap_or_default()),
                        (
                            "same_process",
                            (el.CurrentProcessId().ok().map(|p| p as u32)
                                == Some(source::pid(HWND(root as _)))) as u64,
                        ),
                    ],
                );
                if belongs_to_window(uia, &el, HWND(root as _)) {
                    name = el.CurrentName().map(|s| s.to_string()).unwrap_or_default();
                    element = Some(el);
                }
            }
        }
        ticket.check()?;
        let root_hwnd = HWND(root as _);
        Ok(Self {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            point,
            root,
            pid: source::pid(root_hwnd),
            identity: source::identity(root_hwnd, &source.aipp_windows),
            edit: element.as_ref().is_some_and(|el|
                el.CurrentControlType().is_ok_and(|kind| kind == UIA_EditControlTypeId)),
            element,
            rev: ticket.version.turn_rev,
            created: Instant::now(),
        })
    }

    // Browsers sometimes resolve the first hit to the document. Give UIA a
    // bounded chance to expose the named child before approval or any input.
    unsafe fn locate_for_action(
        source: &Source,
        uia: Option<&IUIAutomation>,
        point: [i32; 2],
        ticket: &Ticket,
        expected: Option<&str>,
    ) -> Result<Self, &'static str> {
        let first = Self::locate(source, uia, point, ticket)?;
        let Some(expected) = expected else { return Ok(first) };
        let document = |target: &Self| target.element.as_ref().is_some_and(|el|
            el.CurrentControlType().is_ok_and(|id| id == UIA_DocumentControlTypeId));
        if !document(&first) {
            if !target_matches(expected, &first.name) {
                diag::record(ticket.version, "target_mismatch", &[]);
                super::replay::save(ticket.version, "target_changed", || serde_json::json!({
                    "check": "name", "expected": expected, "actual": first.name, "point": point,
                }));
                return Err("目标控件名称与指令不符，未操作，请重新查看控件位置");
            }
            return Ok(first);
        }
        if first.name == expected { return Ok(first); }
        for (index, delay) in [35, 65, 100].into_iter().enumerate() {
            ticket.check()?;
            std::thread::sleep(Duration::from_millis(delay));
            ticket.check()?;
            first.check_window(source, true)?;
            let next = Self::locate(source, uia, point, ticket)?;
            let still_document = document(&next);
            diag::record(ticket.version, "document_recheck", &[
                ("attempt", index as u64 + 1), ("document", still_document as u64),
                ("matched", (next.name.trim() == expected.trim()) as u64),
            ]);
            if first.accept_child(&next, expected, still_document)? {
                return Ok(next);
            }
        }
        // Canvas-only pages may never expose children. Keep the original
        // coordinate fallback and all its normal frame and identity checks.
        Ok(first)
    }

    fn accept_child(&self, next: &Self, expected: &str, document: bool) -> Result<bool, &'static str> {
        if self.root != next.root || self.pid != next.pid || self.identity != next.identity
            || self.point != next.point || self.rev != next.rev {
            return Err("重新定位时目标窗口或位置已变化，未点击");
        }
        if document && self.name == next.name { return Ok(false); }
        if document || next.name.trim().is_empty() || expected.trim().is_empty()
            || !target_matches(expected, &next.name) {
            return Err("重新定位的控件与预期名称不符，未点击");
        }
        Ok(true)
    }

    unsafe fn check_window(&self, source: &Source, check_occlusion: bool) -> Result<(), &'static str> {
        let root = HWND(self.root as _);
        if !IsWindow(Some(root)).as_bool() { return Err("目标窗口已关闭，请重新定位"); }
        let same_window = match self.identity {
            Some(id) => source::identity(root, &source.aipp_windows) == Some(id),
            None => source::pid(root) == self.pid,
        };
        if !same_window { return Err("目标窗口身份已变化，请重新定位"); }
        if !source.includes(self.point) { return Err("目标点不在共享范围内"); }
        if check_occlusion && hit_window(source, self.point)? != self.root {
            return Err("目标已被其他窗口遮挡");
        }
        Ok(())
    }

    unsafe fn verify(&self, source: &Source, uia: Option<&IUIAutomation>, check_occlusion: bool)
        -> Result<(), &'static str> {
        self.check_window(source, check_occlusion)?;
        if let Some(uia) = uia {
            if let Ok(fresh) = uia.ElementFromPoint(POINT { x: self.point[0], y: self.point[1] }) {
                if fresh.CurrentIsPassword().is_ok_and(|b| b.as_bool()) {
                    return Err("密码框需要手动操作");
                }
                if fresh.CurrentIsEnabled().is_ok_and(|b| !b.as_bool()) {
                    return Err("目标控件已禁用");
                }
                if check_occlusion && !self.name.is_empty()
                    && fresh.CurrentName().is_ok_and(|name| name.to_string() != self.name) {
                    return Err("目标控件名称已变化，未发送输入");
                }
            }
        }
        Ok(())
    }

    unsafe fn keyboard_target(&self, uia: Option<&IUIAutomation>) -> bool {
        if !self.focus_verified(uia) { return false; }
        // A known edit must still own focus, including between Unicode input batches.
        !self.edit || self.element.as_ref().is_some_and(|el|
            el.CurrentHasKeyboardFocus().is_ok_and(|active| active.as_bool()))
    }

    /// Keyboard focus check: once the target top-level window owns Windows foreground
    /// focus and the active element is not a password box, allow keyboard input even
    /// in multi-process Chrome/Edge/Electron/Canvas apps whose renderer PID differs.
    unsafe fn focus_verified(&self, uia: Option<&IUIAutomation>) -> bool {
        if foreground() != self.root {
            return false;
        }
        !is_focused_password(uia)
    }

    /// Gate for every path that uses OS-level input (SendInput, SetFocus or
    /// activating the window). Without explicit authorization nothing is sent;
    /// with authorization the window is activated and must actually reach the
    /// foreground before the caller may inject anything.
    unsafe fn authorize_foreground(&self, ticket: &Ticket, kind: Kind) -> Result<(), Reply> {
        if let Err(code) = foreground_gate(ticket.foreground_allowed(), true) {
            diag::record(ticket.version, code, &[("action", kind as u64)]);
            return Err(Reply::Rejected(code));
        }
        if foreground() != self.root {
            diag::record(ticket.version, "request_focus", &[]);
            let _ = SetForegroundWindow(HWND(self.root as _));
            for _ in 0..6 {
                if foreground() == self.root {
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
        match foreground_gate(ticket.foreground_allowed(), foreground() == self.root) {
            Ok(()) => Ok(()),
            Err(code) => {
                diag::record(ticket.version, code, &[("action", kind as u64)]);
                Err(Reply::Rejected(code))
            }
        }
    }

    unsafe fn act(
        self,
        source: &Source,
        uia: Option<&IUIAutomation>,
        action: &Action,
        ticket: &Ticket,
    ) -> Result<Reply, &'static str> {
        if self.id != action.target_id
            || self.rev != ticket.version.turn_rev
            || !valid_args(action)
        {
            return Err("本次定位已过期或操作参数无效");
        }
        ticket.check()?;
        if !source::desktop_unlocked() {
            return Err("桌面已锁定，无法操作");
        }
        // A delayed confirmation is usable only if UIA proves the original control is still
        // under the same point. Never redirect approval to a replacement button or window.
        if self.created.elapsed() > Duration::from_secs(18) {
            let (Some(uia), Some(original)) = (uia, self.element.as_ref()) else {
                return Err("无法重新核实原控件，请重新定位");
            };
            let current = uia.ElementFromPoint(POINT { x: self.point[0], y: self.point[1] })
                .map_err(|_| "无法重新核实原控件，请重新定位")?;
            if !uia.CompareElements(original, &current).is_ok_and(|same| same.as_bool())
                || !current.CurrentName().is_ok_and(|name| name.to_string() == self.name)
                || !current.CurrentIsEnabled().is_ok_and(|enabled| enabled.as_bool())
                || !current.CurrentIsPassword().is_ok_and(|password| !password.as_bool()) {
                return Err("等待期间目标控件已变化，请重新定位");
            }
        }
        let valid = || source::desktop_unlocked() && ticket.valid();
        let on_target_bg = || valid() && self.verify(source, uia, true).is_ok();
        let on_target_any = || valid() && self.verify(source, uia, false).is_ok();
        // Global input is tied to the target still owning the foreground.
        let fg_valid = || ticket.foreground_allowed() && on_target_any() && foreground() == self.root;
        self.verify(source, uia, false)?;
        let ok = Reply::Applied("已执行操作");
        let unknown = Reply::Status("已发送输入，请核对画面效果");

        // 1) Background UIA write: native empty EDIT control via ValuePattern, no focus change.
        if action.kind == Kind::Type {
            let value = action.value.as_deref().ok_or("缺少输入内容")?;
            if let Some(el) = &self.element {
                if let Some(reply) = write_empty_edit(el, value, on_target_bg) {
                    diag::record(ticket.version, "uia_set_value", &[]);
                    return Ok(match reply {
                        Reply::Status("已核对输入内容") => Reply::Applied("已核对输入内容"),
                        other => other,
                    });
                }
            }
        }

        // 2) Background UIA click: Invoke / Toggle / SelectionItem / ExpandCollapse, no focus change, no cursor.
        if action.kind == Kind::Click {
            if let Some(el) = &self.element {
                if let Some(reply) = background_click(el, ticket, on_target_bg) {
                    return Ok(reply);
                }
            }
        }

        // 2b) Background cursor-less scroll via WM_MOUSEWHEEL / WM_MOUSEHWHEEL directly to target child HWND.
        if matches!(action.kind, Kind::ScrollUp | Kind::ScrollDown | Kind::ScrollLeft | Kind::ScrollRight) {
            if let Some(reply) = background_scroll(self.root, self.point, action.kind, ticket, on_target_bg) {
                return Ok(reply);
            }
        }

        // 3) Focus without stealing it: only when the target window already owns the foreground.
        if action.kind == Kind::Focus && foreground() == self.root && self.focus_verified(uia) {
            if let Some(el) = &self.element {
                if el.SetFocus().is_ok() {
                    return Ok(ok);
                }
            }
        }

        // 4) Everything below injects global input (SendInput / SetFocus / activation):
        //    bring target window to foreground FIRST, then verify occlusion & focus.
        if let Err(reply) = self.authorize_foreground(ticket, action.kind) {
            return Ok(reply);
        }
        ticket.check()?;
        if !source::desktop_unlocked() { return Err("桌面已锁定，无法操作"); }
        self.verify(source, uia, true)?;

        match action.kind {
            Kind::Focus => {
                if let Some(el) = &self.element {
                    if self.focus_verified(uia) && el.SetFocus().is_ok() {
                        return Ok(ok);
                    }
                }
                let click = Action { target_id: self.id.clone(), kind: Kind::Click, value: None, to: None };
                return Ok(if native::pointer(&click, source, self.point, fg_valid) { ok } else { unknown });
            }
            Kind::Type => {
                // Visual-first typing: focus the target input only if it does not already hold
                // keyboard focus so a preceding Ctrl+A selection is preserved, verify the focus
                // is on the target window and not a password box, then type.
                let already_focused = self
                    .element
                    .as_ref()
                    .is_some_and(|el| el.CurrentHasKeyboardFocus().is_ok_and(|b| b.as_bool()));
                if !already_focused {
                    let click = Action { target_id: self.id.clone(), kind: Kind::Click, value: None, to: None };
                    if !native::pointer(&click, source, self.point, fg_valid) {
                        return Ok(unknown);
                    }
                    std::thread::sleep(Duration::from_millis(40));
                }
                if is_focused_password(uia) {
                    return Err("密码框需要手动操作");
                }
                if !self.keyboard_target(uia) {
                    diag::record(ticket.version, FOREGROUND_UNVERIFIED, &[("action", action.kind as u64)]);
                    return Ok(Reply::Rejected(FOREGROUND_UNVERIFIED));
                }
                diag::record(ticket.version, "keyboard", &[]);
                return Ok(if native::keyboard(action, || fg_valid() && self.keyboard_target(uia)) { ok } else { unknown });
            }
            Kind::Key => {
                if is_focused_password(uia) {
                    return Err("密码框需要手动操作");
                }
                if !self.keyboard_target(uia) {
                    diag::record(ticket.version, FOREGROUND_UNVERIFIED, &[("action", action.kind as u64)]);
                    return Ok(Reply::Rejected(FOREGROUND_UNVERIFIED));
                }
                diag::record(ticket.version, "keyboard", &[]);
                return Ok(if native::keyboard(action, || fg_valid() && self.keyboard_target(uia)) { ok } else { unknown });
            }
            _ => {}
        }

        diag::record(ticket.version, "pointer", &[]);
        let submitted = native::pointer(action, source, self.point, fg_valid);
        Ok(if submitted { ok } else { unknown })
    }
}

/// Cursor-less click via UIA patterns so no real mouse event or focus change occurs.
unsafe fn background_click(
    element: &IUIAutomationElement,
    ticket: &Ticket,
    visible: impl FnOnce() -> bool,
) -> Option<Reply> {
    if !visible() {
        return None;
    }
    if let Ok(invoke) = element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) {
        if invoke.Invoke().is_ok() {
            diag::record(ticket.version, "uia_invoke", &[]);
            return Some(Reply::Applied("已执行操作"));
        }
    }
    if let Ok(toggle) = element.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId) {
        if toggle.Toggle().is_ok() {
            diag::record(ticket.version, "uia_toggle", &[]);
            return Some(Reply::Applied("已执行操作"));
        }
    }
    if let Ok(select) = element.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId) {
        if select.Select().is_ok() {
            diag::record(ticket.version, "uia_select", &[]);
            return Some(Reply::Applied("已执行操作"));
        }
    }
    if let Ok(expand) = element.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId) {
        if let Ok(state) = expand.CurrentExpandCollapseState() {
            let res = if state == ExpandCollapseState_Collapsed {
                expand.Expand()
            } else {
                expand.Collapse()
            };
            if res.is_ok() {
                diag::record(ticket.version, "uia_expand", &[]);
                return Some(Reply::Applied("已执行操作"));
            }
        }
    }
    None
}

/// Cursor-less, focus-less scroll by posting WM_MOUSEWHEEL / WM_MOUSEHWHEEL directly to
/// the child window at `point` so the user's hardware cursor and active focus stay untouched.
unsafe fn background_scroll(
    root: isize,
    point: [i32; 2],
    kind: Kind,
    ticket: &Ticket,
    visible: impl FnOnce() -> bool,
) -> Option<Reply> {
    if !visible() {
        return None;
    }
    let child = WindowFromPoint(POINT { x: point[0], y: point[1] });
    if child.0.is_null() || GetAncestor(child, GA_ROOT) != HWND(root as _) {
        return None;
    }
    let msg = if matches!(kind, Kind::ScrollLeft | Kind::ScrollRight) {
        WM_MOUSEHWHEEL
    } else {
        WM_MOUSEWHEEL
    };
    let delta: i16 = if matches!(kind, Kind::ScrollUp | Kind::ScrollRight) { 360 } else { -360 };
    let wparam = WPARAM(((delta as u16) as usize) << 16);
    let lparam = LPARAM((((point[1] as i16) as u16 as usize) << 16 | ((point[0] as i16) as u16 as usize)) as isize);
    if PostMessageW(Some(child), msg, wparam, lparam).is_ok() {
        diag::record(ticket.version, "wm_scroll", &[]);
        return Some(Reply::Applied("已执行操作"));
    }
    None
}

unsafe fn write_empty_edit(
    element: &IUIAutomationElement,
    value: &str,
    commit: impl Fn() -> bool,
) -> Option<Reply> {
    if element.CurrentControlType().ok()? != UIA_EditControlTypeId
        || element.CurrentIsPassword().ok()?.as_bool()
    {
        return None;
    }
    // Restrict UIA ValuePattern fast-path to native Win32 EDIT controls; web inputs in
    // Chrome/Edge/Electron often ignore synthetic SetValue for DOM oninput/keydown listeners
    // or lag CurrentValue readback, so they should go through real keyboard input.
    if !element.CurrentClassName().ok()?.to_string().eq_ignore_ascii_case("Edit") {
        return None;
    }
    let edit: IUIAutomationValuePattern = element.GetCurrentPatternAs(UIA_ValuePatternId).ok()?;
    if edit.CurrentIsReadOnly().ok()?.as_bool() || !edit.CurrentValue().ok()?.is_empty() || !commit() {
        return None;
    }
    // Recheck ownership and the prefix on each write. Never overwrite a concurrent
    // user edit or fall through to keyboard injection after a partial write.
    let written = native::type_text(value, |prefix, ch| {
        if !commit() || !edit.CurrentValue().is_ok_and(|v| v.to_string() == prefix) {
            return false;
        }
        let next = &value[..prefix.len() + ch.len_utf8()];
        edit.SetValue(&windows_core::BSTR::from(next)).is_ok()
    });
    if written && edit.CurrentValue().is_ok_and(|v| v.to_string() == value)
    {
        Some(Reply::Status("已核对输入内容"))
    } else {
        Some(Reply::Status("输入结果待核对"))
    }
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
