//! AX objects are owned and used exclusively by the serial capture thread.
use super::{Bounds, Dispatch, Kind, Node, Reply, Sample};
use core_foundation::{
    array::CFArray,
    base::{CFType, CFTypeID, CFTypeRef, TCFType},
    boolean::CFBoolean,
    dictionary::{CFDictionary, CFDictionaryRef},
    string::{CFString, CFStringRef},
};
use core_graphics::{
    display::CGDisplay,
    event::{CGEvent, CGEventFlags, ScrollEventUnit},
    event_source::{CGEventSource, CGEventSourceStateID},
    geometry::{CGPoint, CGSize},
};
use std::{
    ffi::c_void,
    ptr,
    time::{Duration, Instant},
};

#[path = "mac_capture.rs"]
mod screen;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
    fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
    static kAXTrustedCheckOptionPrompt: CFStringRef;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> u8;
    fn AXUIElementCreateSystemWide() -> CFTypeRef;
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

pub fn probe() -> Result<Bounds, String> {
    Ok(screen::geometry())
}

pub fn escape_pressed() -> bool {
    unsafe { CGEventSourceKeyState(0, 53) }
}

fn unlocked() -> bool {
    unsafe {
        let session = CGSessionCopyCurrentDictionary();
        if session.is_null() {
            return false;
        }
        let values = CFDictionary::<CFString, CFType>::wrap_under_create_rule(session);
        if !CGPreflightScreenCaptureAccess() {
            return false;
        }
        let locked = values
            .find(&CFString::new("CGSSessionScreenIsLocked"))
            .and_then(|v| v.downcast::<CFBoolean>());
        locked.is_none_or(|v| v == CFBoolean::false_value())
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

fn focus(root: &CFType) -> Option<Focus> {
    if !unlocked() || unsafe { AXIsProcessTrustedWithOptions(ptr::null()) } == 0 {
        return None;
    }
    let app = element(root, "AXFocusedApplication")?;
    let mut pid = 0;
    if unsafe { AXUIElementGetPid(app.as_CFTypeRef(), &mut pid) } != 0 || pid <= 0 {
        return None;
    }
    let field = element(&app, "AXFocusedUIElement");
    if field.as_ref().is_some_and(secure) {
        return None;
    }
    Some(Focus { app, pid, field })
}

fn describe(e: &CFType, focus: &Focus, key: String) -> Option<Node> {
    if secure(e)
        || attr(e, "AXEnabled")
            .and_then(|v| v.downcast::<CFBoolean>())
            .is_some_and(|v| v == CFBoolean::false_value())
    {
        return None;
    }
    let focused = focus.field.as_ref() == Some(e);
    let name = ["AXTitle", "AXDescription", "AXPlaceholderValue"]
        .iter()
        .find_map(|k| text(e, k).filter(|s| !s.is_empty()))
        .unwrap_or_default();
    if name.is_empty()
        && !focused
        && !matches!(
            text(e, "AXRole").as_deref(),
            Some("AXTextField" | "AXTextArea" | "AXButton" | "AXCheckBox")
        )
    {
        return None;
    }
    Node::new(key, name, rect(e)?, focused)
}

pub struct Backend {
    root: CFType,
    display: screen::Display,
    elements: Vec<(String, CFType)>,
    last_window: Option<(CFType, CFType)>,
}

impl Backend {
    pub async fn open(bounds: Bounds, excluded: [u32; 2]) -> Result<Self, String> {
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
            root,
            display: screen::Display::open(bounds, excluded)?,
            elements: Vec::new(),
            last_window: None,
        })
    }

    // Keep the exact AX application and window, never reactivate a reused PID.
    pub fn restore(&self, allowed: impl FnOnce() -> bool) -> bool {
        let Some((app, window)) = &self.last_window else { return false };
        if element(app, "AXFocusedWindow").as_ref() != Some(window)
            || focus(&self.root).is_none_or(|f| f.pid != std::process::id() as i32)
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

    fn controls(&mut self, current: &Focus) -> Vec<Node> {
        let previous = std::mem::take(&mut self.elements);
        if current.pid == std::process::id() as i32 {
            return vec![];
        }
        self.last_window = None;
        let Some(window) = element(&current.app, "AXFocusedWindow") else { return vec![] };
        let mut nodes = Vec::new();
        let mut stack = vec![window.clone()];
        let start = Instant::now();
        let mut budget = 2048usize;
        while let Some(e) = stack.pop() {
            if budget == 0 || start.elapsed() > Duration::from_millis(650) {
                break;
            }
            budget -= 1;
            if secure(&e) {
                continue;
            }
            if let Some(array) = attr(&e, "AXChildren").and_then(|v| v.downcast::<CFArray>()) {
                for child in array.iter().take(budget.saturating_sub(stack.len())) {
                    let object = unsafe { CFType::wrap_under_get_rule(*child) };
                    if object.type_of() == unsafe { AXUIElementGetTypeID() } {
                        stack.push(object);
                    }
                }
            }
            if let Some(mut node) =
                describe(&e, current, String::new()).filter(|n| n.inside(self.display.bounds))
            {
                // Only preserve IDs for the same AX object in the same place in the tree.
                // A newly created field with an identical label and rectangle must not inherit the ticket.
                node.key = match previous.get(nodes.len()) {
                    Some((key, old)) if old == &e => key.clone(),
                    _ => uuid::Uuid::new_v4().to_string(),
                };
                self.elements.push((node.key.clone(), e));
                nodes.push(node);
            }
        }
        if !nodes.is_empty() {
            self.last_window = Some((current.app.clone(), window));
        }
        nodes
    }

    pub async fn frame(&mut self) -> Result<Option<Sample>, String> {
        let Some(current) = focus(&self.root) else {
            self.elements.clear();
            self.last_window = None;
            return Ok(None);
        };
        let nodes = self.controls(&current);
        let frame = super::guarded_capture(
            || std::future::ready(focus(&self.root).filter(|f| f.pid == current.pid)),
            || self.display.capture(),
        )
        .await?;
        Ok(frame.map(|(pixels, _)| Sample { pixels, nodes }))
    }

    pub async fn act(&self, cmd: &Dispatch) -> Reply {
        match self.try_act(cmd) {
            Ok(()) => Reply::Applied("已提交"),
            Err(reason) => reason,
        }
    }

    fn try_act(&self, cmd: &Dispatch) -> Result<(), Reply> {
        const CHANGED: Reply = Reply::Rejected("目标或焦点已变化");
        let (key, e) = self.elements.iter().find(|(key, _)| key == &cmd.node.key).ok_or(CHANGED)?;
        let current = focus(&self.root).ok_or(CHANGED)?;
        let Some((app, window)) = &self.last_window else { return Err(CHANGED) };
        if app != &current.app || element(&current.app, "AXFocusedWindow").as_ref() != Some(window)
        {
            return Err(CHANGED);
        }
        let node = describe(e, &current, key.clone()).ok_or(CHANGED)?;
        let value = cmd.action.value.as_deref().unwrap_or_default();
        let set = |name: &str, value: CFType| unsafe {
            AXUIElementSetAttributeValue(
                e.as_CFTypeRef(),
                CFString::new(name).as_concrete_TypeRef(),
                value.as_CFTypeRef(),
            )
        };
        let key = match cmd.action.kind {
            Kind::Type => {
                if !matches!(text(e, "AXRole").as_deref(), Some("AXTextField" | "AXTextArea"))
                    || text(e, "AXValue").as_deref() != Some("")
                {
                    return Err(Reply::Rejected("仅支持写入空文本框"));
                }
                Some(CFString::new(value).as_CFType())
            }
            _ => None,
        };
        if CGDisplay::main().id != self.display.id
            || screen::geometry() != self.display.bounds
            || focus(&self.root).is_none_or(|f| f.pid != current.pid || f.field != current.field)
        {
            return Err(CHANGED);
        }
        cmd.check(&node, !matches!(cmd.action.kind, Kind::Click | Kind::Type))?;
        let code = match cmd.action.kind {
            Kind::Click => unsafe {
                AXUIElementPerformAction(
                    e.as_CFTypeRef(),
                    CFString::new("AXPress").as_concrete_TypeRef(),
                )
            },
            Kind::Type => set("AXValue", key.unwrap()),
            Kind::Focus => set("AXFocused", CFBoolean::true_value().as_CFType()),
            _ if node.focused => return post(cmd, current.pid),
            _ => return Err(CHANGED),
        };
        if code == 0 {
            Ok(())
        } else {
            Err(Reply::Rejected("控件不支持此操作"))
        }
    }
}

fn post(cmd: &Dispatch, pid: i32) -> Result<(), Reply> {
    const FAILED: Reply = Reply::Rejected("不支持此键鼠操作");
    let source =
        CGEventSource::new(CGEventSourceStateID::CombinedSessionState).map_err(|_| FAILED)?;
    if cmd.action.kind == Kind::Key {
        let key = cmd.action.value.as_deref().unwrap_or_default().to_ascii_lowercase();
        let code = match key.rsplit('+').next().unwrap_or_default() {
            "a" => 0,
            "c" => 8,
            "f" => 3,
            "z" => 6,
            "r" => 15,
            "tab" => 48,
            "enter" => 36,
            "escape" => 53,
            "space" => 49,
            "left" => 123,
            "right" => 124,
            "up" => 126,
            "down" => 125,
            "pageup" => 116,
            "pagedown" => 121,
            "home" => 115,
            "end" => 119,
            "=" => 24,
            "-" => 27,
            _ => return Err(FAILED),
        };
        let mut flags = CGEventFlags::empty();
        if key.starts_with("ctrl+") || key.starts_with("alt+") {
            flags |= CGEventFlags::CGEventFlagCommand;
        }
        if key.contains("shift+") {
            flags |= CGEventFlags::CGEventFlagShift;
        }
        let down = CGEvent::new_keyboard_event(source.clone(), code, true).map_err(|_| FAILED)?;
        let up = CGEvent::new_keyboard_event(source, code, false).map_err(|_| FAILED)?;
        cmd.check(&cmd.node, true)?;
        for event in [down, up] {
            event.set_flags(flags);
            event.post_to_pid(pid);
        }
    } else {
        let (x, y) = match cmd.action.kind {
            Kind::ScrollUp => (0, 6),
            Kind::ScrollDown => (0, -6),
            Kind::ScrollLeft => (6, 0),
            Kind::ScrollRight => (-6, 0),
            _ => return Err(FAILED),
        };
        let event = CGEvent::new_scroll_event(source, ScrollEventUnit::LINE, 2, y, x, 0)
            .map_err(|_| FAILED)?;
        event.set_location(CGPoint::new(cmd.node.center[0] as f64, cmd.node.center[1] as f64));
        cmd.check(&cmd.node, true)?;
        event.post_to_pid(pid);
    }
    Ok(())
}
