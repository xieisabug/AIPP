//! AX objects are owned and used exclusively by the serial capture thread.
use super::{Bounds, Node, Sample, Snapshot, Tree};
use crate::cua::protection;
use core_foundation::{
    array::CFArray,
    base::{CFType, CFTypeID, CFTypeRef, TCFType},
    boolean::CFBoolean,
    dictionary::{CFDictionary, CFDictionaryRef},
    string::{CFString, CFStringRef},
};
use core_graphics::{
    event::CGEvent,
    event_source::{CGEventSource, CGEventSourceStateID},
    geometry::{CGPoint, CGRect, CGSize},
};
use std::{
    ffi::c_void,
    ptr,
    time::{Duration, Instant},
};

#[path = "mac_capture.rs"]
pub(super) mod screen;
#[path = "mac_input.rs"]
mod input;
#[path = "mac_keyboard.rs"]
mod keyboard;
pub(super) use keyboard::chord;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn aipp_cua_front_window(bounds: *mut CGRect) -> u64;
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
    fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
    static kAXTrustedCheckOptionPrompt: CFStringRef;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> u8;
    fn AXUIElementCreateSystemWide() -> CFTypeRef;
    fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    fn AXUIElementGetTypeID() -> CFTypeID;
    fn AXUIElementGetPid(element: CFTypeRef, pid: *mut i32) -> i32;
    fn AXUIElementSetMessagingTimeout(element: CFTypeRef, seconds: f32) -> i32;
    fn AXUIElementCopyAttributeValue(
        element: CFTypeRef,
        name: CFStringRef,
        out: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementSetAttributeValue(element: CFTypeRef, name: CFStringRef, value: CFTypeRef)
        -> i32;
    fn AXUIElementPerformAction(element: CFTypeRef, action: CFStringRef) -> i32;
    fn AXValueGetTypeID() -> CFTypeID;
    fn AXValueGetValue(value: CFTypeRef, kind: u32, output: *mut c_void) -> bool;
}

pub fn front_window() -> isize {
    unsafe { aipp_cua_front_window(ptr::null_mut()) as isize }
}

fn front_center() -> Option<[i32; 2]> {
    let mut bounds = CGRect::default();
    if unsafe { aipp_cua_front_window(&mut bounds) } == 0 { return None; }
    Some([
        (bounds.origin.x + bounds.size.width / 2.).floor() as i32,
        (bounds.origin.y + bounds.size.height / 2.).floor() as i32,
    ])
}

pub fn cursor_point() -> Result<[i32; 2], String> {
    let point = CGEventSource::new(CGEventSourceStateID::CombinedSessionState)
        .and_then(CGEvent::new)
        .map_err(|_| "无法读取 macOS 鼠标位置")?
        .location();
    Ok([point.x.floor() as i32, point.y.floor() as i32])
}

pub fn escape_pressed() -> bool {
    unsafe { CGEventSourceKeyState(0, 53) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusIssue {
    Session,
    Recording,
    Locked,
    Accessibility,
    Application,
    Changed,
    Secure,
}

impl FocusIssue {
    fn transient(self) -> bool {
        matches!(self, Self::Application | Self::Changed)
    }

    fn reason(self) -> &'static str {
        match self {
            Self::Session => "无法读取 macOS 登录会话",
            Self::Recording => "AIPP 没有屏幕录制权限，请在系统设置中允许",
            Self::Locked => "屏幕已锁定",
            Self::Accessibility => "AIPP 没有辅助功能权限，请在系统设置中允许",
            Self::Application => "macOS 辅助功能未能确认前台应用，请重新聚焦目标窗口",
            Self::Changed => "前台应用正在切换，请等待窗口稳定",
            Self::Secure => protection::PASSWORD_FOCUS,
        }
    }
}

fn desktop_access() -> Result<(), FocusIssue> {
    unsafe {
        let session = CGSessionCopyCurrentDictionary();
        if session.is_null() {
            return Err(FocusIssue::Session);
        }
        let values = CFDictionary::<CFString, CFType>::wrap_under_create_rule(session);
        if ["kCGSSessionOnConsoleKey", "kCGSessionLoginDoneKey"].iter().any(|key| {
            values.find(&CFString::new(key)).and_then(|value| value.downcast::<CFBoolean>())
                == Some(CFBoolean::false_value())
        }) {
            return Err(FocusIssue::Session);
        }
        if !CGPreflightScreenCaptureAccess() {
            return Err(FocusIssue::Recording);
        }
        let locked = values
            .find(&CFString::new("CGSSessionScreenIsLocked"))
            .and_then(|v| v.downcast::<CFBoolean>());
        if locked.is_some_and(|value| value == CFBoolean::true_value()) {
            return Err(FocusIssue::Locked);
        }
        if AXIsProcessTrustedWithOptions(ptr::null()) == 0 {
            return Err(FocusIssue::Accessibility);
        }
        Ok(())
    }
}

// AX Copy/Create functions return a retained CF object. Verify its concrete
// type before passing untrusted application attributes back to AX.
fn attr(element: &CFType, key: &str) -> Option<CFType> {
    let mut value = ptr::null();
    unsafe {
        let code = AXUIElementCopyAttributeValue(
            element.as_CFTypeRef(),
            CFString::new(key).as_concrete_TypeRef(),
            &mut value,
        );
        if code != 0 || value.is_null() {
            return None;
        }
        Some(CFType::wrap_under_create_rule(value))
    }
}

fn text(element: &CFType, key: &str) -> Option<String> {
    attr(element, key)?.downcast::<CFString>().map(|v| v.to_string())
}

fn element(value: &CFType, key: &str) -> Option<CFType> {
    attr(value, key).filter(|v| v.type_of() == unsafe { AXUIElementGetTypeID() })
}

fn rect(element: &CFType) -> Option<[i32; 4]> {
    let pos = attr(element, "AXPosition")?;
    let size = attr(element, "AXSize")?;
    let mut p = CGPoint::new(0., 0.);
    let mut s = CGSize::new(0., 0.);
    unsafe {
        // kAXValueCGPointType and kAXValueCGSizeType.
        if pos.type_of() != AXValueGetTypeID()
            || size.type_of() != AXValueGetTypeID()
            || !AXValueGetValue(pos.as_CFTypeRef(), 1, ptr::from_mut(&mut p).cast())
            || !AXValueGetValue(size.as_CFTypeRef(), 2, ptr::from_mut(&mut s).cast())
        {
            return None;
        }
    }
    Some([p.x.round() as i32, p.y.round() as i32, s.width.round() as i32, s.height.round() as i32])
}

struct Focus {
    app: CFType,
    pid: i32,
    field: Option<CFType>,
}

fn secure(e: &CFType) -> bool {
    text(e, "AXSubrole").as_deref() == Some("AXSecureTextField")
}

fn check_control(control: &CFType) -> Result<(), &'static str> {
    let disabled = attr(control, "AXEnabled")
        .and_then(|value| value.downcast::<CFBoolean>())
        .is_some_and(|enabled| enabled == CFBoolean::false_value());
    protection::check_control(secure(control), disabled)
}

fn label(control: &CFType) -> String {
    ["AXTitle", "AXDescription", "AXPlaceholderValue"]
        .iter()
        .find_map(|key| text(control, key).filter(|name| !name.is_empty()))
        .unwrap_or_default()
}

fn owner_pid(object: &CFType) -> Result<i32, FocusIssue> {
    let mut pid = 0;
    if unsafe { AXUIElementGetPid(object.as_CFTypeRef(), &mut pid) } != 0 || pid <= 0 {
        return Err(FocusIssue::Application);
    }
    Ok(pid)
}

fn focus(root: &CFType) -> Result<Focus, FocusIssue> {
    desktop_access()?;
    let Some(app) = element(root, "AXFocusedApplication") else {
        let field = element(root, "AXFocusedUIElement").ok_or(FocusIssue::Application)?;
        if secure(&field) {
            return Err(FocusIssue::Secure);
        }
        let pid = owner_pid(&field)?;
        let raw = unsafe { AXUIElementCreateApplication(pid) };
        if raw.is_null() {
            return Err(FocusIssue::Application);
        }
        let app = unsafe { CFType::wrap_under_create_rule(raw) };
        if attr(&app, "AXFrontmost").and_then(|value| value.downcast::<CFBoolean>()) != Some(CFBoolean::true_value())
            || element(&app, "AXFocusedUIElement").as_ref() != Some(&field)
        {
            return Err(FocusIssue::Application);
        }
        return Ok(Focus { app, pid, field: Some(field) });
    };
    let app_field = element(&app, "AXFocusedUIElement");
    let from_system = app_field.is_none();
    let field = app_field.or_else(|| element(root, "AXFocusedUIElement"));
    if field.as_ref().is_some_and(secure) {
        return Err(FocusIssue::Secure);
    }
    let pid = owner_pid(&app)?;
    if from_system && field.as_ref().is_some_and(|object| owner_pid(object).is_ok_and(|owner| owner != pid)) {
        return Err(FocusIssue::Changed);
    }
    Ok(Focus { app, pid, field })
}

fn optional_focus(result: Result<Focus, FocusIssue>) -> Result<Option<Focus>, FocusIssue> {
    match result {
        Err(FocusIssue::Application) => Ok(None),
        other => other.map(Some),
    }
}

fn describe(e: &CFType, focus: &Focus) -> Option<Node> {
    if check_control(e).is_err() {
        return None;
    }
    let focused = focus.field.as_ref() == Some(e);
    let name = label(e);
    let role = text(e, "AXRole")?;
    if name.is_empty()
        && !focused
        && !matches!(
            role.as_str(),
            "AXTextField" | "AXTextArea" | "AXButton" | "AXCheckBox"
        )
    {
        return None;
    }
    Node::new(role, name, rect(e)?, focused)
}

pub struct Backend {
    app: tauri::AppHandle,
    root: CFType,
    display: screen::Display,
    target: Option<input::Target>,
    last_window: Option<(CFType, CFType, input::Window, [i32; 2])>,
}

impl Backend {
    pub async fn open(source: &crate::cua::source::Source, app: tauri::AppHandle, excluded: [u32; 2]) -> Result<Self, String> {
        let prompt = unsafe { CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt) };
        let options = CFDictionary::from_CFType_pairs(&[(prompt, CFBoolean::true_value())]);
        let root = unsafe {
            if !CGPreflightScreenCaptureAccess() && !CGRequestScreenCaptureAccess() {
                return Err(
                    "请在系统设置 → 隐私与安全性 → 屏幕录制中允许 AIPP，重启后再共享".into()
                );
            }
            if AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef()) == 0 {
                return Err("请在系统设置 → 隐私与安全性 → 辅助功能中允许 AIPP，再重新共享".into());
            }
            let root = AXUIElementCreateSystemWide();
            if root.is_null() {
                return Err("无法连接 macOS 辅助功能".into());
            }
            let root = CFType::wrap_under_create_rule(root);
            AXUIElementSetMessagingTimeout(root.as_CFTypeRef(), 0.25);
            root
        };
        Ok(Self {
            app,
            root,
            display: screen::Display::open(source, excluded)?,
            target: None,
            last_window: None,
        })
    }

    // Keep the exact AX application and window, never reactivate a reused PID.
    pub fn restore(&self, allowed: impl FnOnce() -> bool) -> bool {
        let Some((app, window, previous, center)) = &self.last_window else { return false };
        if input::Window::at(&self.app, &self.display, *center).ok().as_ref() != Some(previous)
            || element(app, "AXFocusedWindow").as_ref() != Some(window)
            || !focus(&self.root).is_ok_and(|current| current.pid == std::process::id() as i32)
            || !allowed()
        {
            return false;
        }
        unsafe {
            AXUIElementSetAttributeValue(
                app.as_CFTypeRef(),
                CFString::new("AXFrontmost").as_concrete_TypeRef(),
                CFBoolean::true_value().as_CFTypeRef(),
            ) == 0
        }
    }

    fn controls(handle: &tauri::AppHandle, display: &screen::Display, current: &Focus,
        last_window: &mut Option<(CFType, CFType, input::Window, [i32; 2])>) -> Option<Tree> {
        let bounds = display.bounds;
        let focused = element(&current.app, "AXFocusedWindow");
        let selected = focused.as_ref().and_then(rect).and_then(|[left, top, width, height]| {
            let center = [left.checked_add(width / 2)?, top.checked_add(height / 2)?];
            let hit = input::Window::at(handle, display, center).ok()?;
            (hit.pid == current.pid).then_some((hit, center))
        });
        let (hit, center) = selected.or_else(|| {
            let center = [bounds.x + bounds.width / 2, bounds.y + bounds.height / 2];
            Some((input::Window::at(handle, display, center).ok()?, center))
        })?;
        let app = if hit.pid == current.pid { current.app.clone() } else {
            let raw = unsafe { AXUIElementCreateApplication(hit.pid) };
            if raw.is_null() { return None; }
            unsafe { CFType::wrap_under_create_rule(raw) }
        };
        let window = hit.unique_window(&app).ok()?;
        let active = hit.pid == current.pid && focused.as_ref() == Some(&window);
        let title = text(&window, "AXTitle");
        let mut complete = true;
        let mut nodes = Vec::new();
        let mut stack = vec![window.clone()];
        let start = Instant::now();
        let mut budget = 2048usize;
        while let Some(e) = stack.pop() {
            if budget == 0 || start.elapsed() > Duration::from_millis(650) {
                complete = false;
                break;
            }
            budget -= 1;
            if secure(&e) {
                continue;
            }
            if let Some(array) = attr(&e, "AXChildren").and_then(|v| v.downcast::<CFArray>()) {
                if array.len() as usize > budget.saturating_sub(stack.len()) { complete = false; }
                for child in array.iter().take(budget.saturating_sub(stack.len())) {
                    let object = unsafe { CFType::wrap_under_get_rule(*child) };
                    if object.type_of() == unsafe { AXUIElementGetTypeID() } {
                        stack.push(object);
                    }
                }
            }
            if let Some(mut node) =
                describe(&e, current).filter(|n| n.inside(bounds))
            {
                node.focused &= active;
                nodes.push(node);
            }
        }
        if input::Window::at(handle, display, center).ok()? != hit { return None; }
        let identity = title.filter(|title| complete && !title.is_empty() && title.len() <= 512
            && text(&window, "AXTitle").as_ref() == Some(title))
            .map(|title| (((hit.pid as isize) << 32) | hit.id as isize, title));
        if active && current.pid != std::process::id() as i32 {
            *last_window = Some((app, window, hit, center));
        }
        Some(Tree { nodes, center: active.then_some(center), identity })
    }

    pub async fn frame(&mut self) -> Result<Snapshot, String> {
        let hidden = "共享窗口已隐藏或最小化，请恢复窗口";
        if !self.display.visible()? {
            self.target = None;
            self.last_window = None;
            return Ok(Err(hidden));
        }
        let result = stable_frame(
            || focus(&self.root),
            |current| {
                if current.is_none_or(|app| app.pid != std::process::id() as i32) {
                    self.last_window = None;
                }
                let mut tree = current.and_then(|focus| Self::controls(&self.app, &self.display, focus, &mut self.last_window))
                    .unwrap_or_default();
                tree.center = tree.center.or_else(front_center);
                tree
            },
            || self.display.capture(),
        )
        .await;
        let frame = if self.display.visible()? { result? } else { Err(hidden) };
        if frame.is_err() {
            self.target = None;
            self.last_window = None;
        }
        Ok(frame)
    }
}

async fn stable_frame(
    mut inspect: impl FnMut() -> Result<Focus, FocusIssue>,
    mut controls: impl FnMut(Option<&Focus>) -> Tree,
    mut capture: impl FnMut() -> Result<image::RgbImage, String>,
) -> Result<Snapshot, String> {
    let started = Instant::now();
    let mut retries = 0;
    loop {
        let attempt = (|| {
            let current = optional_focus(inspect())?;
            let pid = current.as_ref().map(|app| app.pid);
            let tree = controls(if retries == 0 { current.as_ref() } else { None });
            if optional_focus(inspect())?.map(|app| app.pid) != pid {
                return Err(FocusIssue::Changed);
            }
            let pixels = capture();
            if pixels.is_ok() && optional_focus(inspect())?.map(|app| app.pid) != pid {
                return Err(FocusIssue::Changed);
            }
            Ok(pixels.map(|pixels| Sample { pixels, tree }))
        })();
        match attempt {
            Ok(result) => return result.map(Ok),
            Err(issue) if issue.transient() && retries < 2 && started.elapsed() < Duration::from_secs(1) => {
                retries += 1;
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
            Err(issue) => return Ok(Err(issue.reason())),
        }
    }
}

#[cfg(test)]
#[path = "macos_tests.rs"]
mod tests;
