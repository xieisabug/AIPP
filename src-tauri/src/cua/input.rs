//! Hybrid grounding worker: UI Automation enriches control semantics and guards
//! password fields, while visual coordinate input serves as a reliable fallback
//! for modern Electron/Web/Canvas apps where UIA trees are incomplete.
use super::{
    capture::{automation, Apartment},
    diagnostics as diag, native,
    session::Version,
    source::{self, Bounds, Source},
};
use ::windows::Win32::{
    Foundation::{HWND, POINT},
    UI::{Accessibility::*, WindowsAndMessaging::*},
};
use serde::Deserialize;
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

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
    if source::pid(hwnd) == std::process::id() && !source.artifacts.contains(&(hwnd.0 as isize)) {
        return Err("命中了 AIPP 窗口，请移开悬浮条或切换到目标应用");
    }
    if source.window.is_some() && hwnd != source.hwnd() {
        return Err("目标点被其他窗口遮挡，请将共享窗口切到前台");
    }
    Ok(hwnd.0 as isize)
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Click,
    DoubleClick,
    RightClick,
    MiddleClick,
    Move,
    Drag,
    ScrollUp,
    ScrollDown,
    ScrollLeft,
    ScrollRight,
    Type,
    Key,
    Focus,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Click => "点击",
            Self::DoubleClick => "双击",
            Self::RightClick => "右击",
            Self::MiddleClick => "中键点击",
            Self::Move => "移动",
            Self::Drag => "拖动",
            Self::ScrollUp => "向上滚动",
            Self::ScrollDown => "向下滚动",
            Self::ScrollLeft => "向左滚动",
            Self::ScrollRight => "向右滚动",
            Self::Type => "输入",
            Self::Key => "按键",
            Self::Focus => "聚焦",
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct Action {
    pub target_id: String,
    pub kind: Kind,
    pub value: Option<String>,
    pub to: Option<[i32; 2]>,
}

/// Only block high-risk irreversible financial/credential actions by label;
/// normal UI labels like "确认", "删除", "允许" are allowed during active supervision.
pub fn permitted(action: &Action, name: &str) -> bool {
    let lower = name.to_lowercase();
    if !matches!(
        action.kind,
        Kind::Move | Kind::ScrollUp | Kind::ScrollDown | Kind::ScrollLeft | Kind::ScrollRight
    ) && [
        "支付",
        "付款",
        "转账",
        "永久删除",
        "密码",
        "验证码",
        "购买",
        "下单",
        "password",
        "payment",
        "transfer",
        "purchase",
        "checkout",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        return false;
    }
    if (action.kind == Kind::Drag) != action.to.is_some() {
        return false;
    }
    match action.kind {
        Kind::Type => action
            .value
            .as_deref()
            .is_some_and(|v| !v.is_empty() && v.chars().count() <= 1024 && !v.chars().any(char::is_control)),
        Kind::Key => action.value.as_deref().is_some_and(|v| v.len() <= 40 && native::chord(v).is_some()),
        _ => action.value.as_deref().is_none_or(str::is_empty),
    }
}

#[derive(Clone)]
pub struct Ticket {
    pub cancel: CancellationToken,
    pub epoch: Arc<AtomicU64>,
    pub version: Version,
    pub deadline: Instant,
    pub bounds: Bounds,
}

impl Ticket {
    pub fn check(&self) -> Result<(), &'static str> {
        if self.cancel.is_cancelled() || self.epoch.load(Ordering::SeqCst) != self.version.turn_rev {
            return Err("当前指令已结束或被新指令替换");
        }
        if Instant::now() >= self.deadline {
            return Err("操作响应超时");
        }
        Ok(())
    }

    pub fn valid(&self) -> bool {
        self.check().is_ok()
    }
}

pub enum Request {
    Locate([i32; 2]),
    Act(Action),
}

pub enum Reply {
    Located { id: String, name: String },
    Status(&'static str),
    Applied(&'static str),
}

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
                        Request::Locate(point) => {
                            target = None;
                            unsafe { Target::locate(&source, uia.as_ref(), point, &ticket) }.map(|found| {
                                let reply = Reply::Located { id: found.id.clone(), name: found.name.clone() };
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
        let locating = matches!(job, Request::Locate(_));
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
    element: Option<IUIAutomationElement>,
    rev: u64,
    created: Instant,
}

unsafe fn belongs_to_window(uia: &IUIAutomation, element: &IUIAutomationElement, root: HWND) -> bool {
    if element.CurrentProcessId().ok().map(|id| id as u32) == Some(source::pid(root)) {
        return true;
    }
    let Ok(walker) = uia.RawViewWalker() else { return false };
    let mut node = element.clone();
    for _ in 0..32 {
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

impl Target {
    /// Hybrid locate: validates screen scope & window hit, then queries UIA as an
    /// optional semantic enrichment (hard-blocking only explicit password fields or disabled controls).
    unsafe fn locate(
        source: &Source,
        uia: Option<&IUIAutomation>,
        point: [i32; 2],
        ticket: &Ticket,
    ) -> Result<Self, &'static str> {
        ticket.check()?;
        let root = hit_window(source, point)?;
        if !ticket.bounds.contains(point[0], point[1]) {
            return Err("目标不在当前共享画面内");
        }
        diag::record(
            ticket.version,
            "hit",
            &[
                ("foreground", (foreground() == root) as u64),
                ("artifact", source.artifacts.contains(&root) as u64),
            ],
        );

        let mut element = None;
        let mut name = String::new();
        if let Some(uia) = uia {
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
        Ok(Self {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            point,
            root,
            element,
            rev: ticket.version.turn_rev,
            created: Instant::now(),
        })
    }

    unsafe fn act(
        self,
        source: &Source,
        uia: Option<&IUIAutomation>,
        action: &Action,
        ticket: &Ticket,
    ) -> Result<Reply, &'static str> {
        if self.id != action.target_id
            || self.created.elapsed() > Duration::from_secs(18)
            || self.rev != ticket.version.turn_rev
            || !permitted(action, &self.name)
        {
            return Err("本次定位已过期或操作受限");
        }
        ticket.check()?;
        if !source::desktop_unlocked() {
            return Err("桌面已锁定，无法操作");
        }
        let valid = || source::desktop_unlocked() && ticket.valid();
        let visible_target = || valid() && hit(source, self.point) == Some(self.root);
        let ok = Reply::Applied("已执行操作");
        let unknown = Reply::Status("已发送输入，请核对画面效果");

        // Fast-path: native empty EDIT control supports UIA ValuePattern even without foreground focus.
        if action.kind == Kind::Type {
            let value = action.value.as_deref().ok_or("缺少输入内容")?;
            if let Some(el) = &self.element {
                if let Some(reply) = write_empty_edit(el, value, visible_target) {
                    diag::record(ticket.version, "uia_set_value", &[]);
                    return Ok(match reply {
                        Reply::Status("已核对输入内容") => Reply::Applied("已核对输入内容"),
                        other => other,
                    });
                }
            }
        }

        // If target window is not foreground, try activating it gently.
        if foreground() != self.root && action.kind != Kind::Move {
            diag::record(ticket.version, "request_focus", &[]);
            let _ = SetForegroundWindow(HWND(self.root as _));
            std::thread::sleep(Duration::from_millis(35));
        }

        match action.kind {
            Kind::Focus => {
                if let Some(el) = &self.element {
                    if el.SetFocus().is_ok() {
                        return Ok(ok);
                    }
                }
                let click = Action { target_id: self.id, kind: Kind::Click, value: None, to: None };
                return Ok(if native::pointer(&click, source, self.point, valid) { ok } else { unknown });
            }
            Kind::Type => {
                // Visual-first typing: focus the target input (Win32, Electron, Chrome, Monaco,
                // custom web controls) only if it does not already hold keyboard focus so a
                // preceding Ctrl+A selection is preserved, verify it isn't a password box, then type.
                let already_focused = self
                    .element
                    .as_ref()
                    .is_some_and(|el| el.CurrentHasKeyboardFocus().is_ok_and(|b| b.as_bool()));
                if !already_focused {
                    let click = Action { target_id: self.id.clone(), kind: Kind::Click, value: None, to: None };
                    let _ = native::pointer(&click, source, self.point, valid);
                    std::thread::sleep(Duration::from_millis(40));
                }
                if is_focused_password(uia) {
                    return Err("密码框需要手动操作");
                }
                diag::record(ticket.version, "keyboard", &[]);
                return Ok(if native::keyboard(action, valid) { ok } else { unknown });
            }
            Kind::Key => {
                if is_focused_password(uia) {
                    return Err("密码框需要手动操作");
                }
                diag::record(ticket.version, "keyboard", &[]);
                return Ok(if native::keyboard(action, valid) { ok } else { unknown });
            }
            Kind::Click => {
                // Prefer cursor-less UIA InvokePattern for native/web buttons so clicking
                // does not touch the user's real hardware mouse cursor at all.
                if let Some(el) = &self.element {
                    if let Ok(invoke) =
                        el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    {
                        if visible_target() && invoke.Invoke().is_ok() {
                            diag::record(ticket.version, "uia_invoke", &[]);
                            return Ok(ok);
                        }
                    }
                }
            }
            _ => {}
        }

        diag::record(ticket.version, "pointer", &[]);
        let submitted = native::pointer(action, source, self.point, valid);
        Ok(if submitted { ok } else { unknown })
    }
}

unsafe fn write_empty_edit(
    element: &IUIAutomationElement,
    value: &str,
    commit: impl FnOnce() -> bool,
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
    if edit.SetValue(&windows_core::BSTR::from(value)).is_ok()
        && edit.CurrentValue().is_ok_and(|v| v.to_string() == value)
    {
        Some(Reply::Status("已核对输入内容"))
    } else {
        Some(Reply::Status("输入结果待核对"))
    }
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
