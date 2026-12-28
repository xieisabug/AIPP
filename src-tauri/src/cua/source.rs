//! Selection handles stay in Rust. Transient minimize/lock states pause cleanly
//! instead of tearing down an active sharing session.
use ::windows::Win32::{
    Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM, RECT},
    Graphics::{Dwm::*, Gdi::*},
    System::{StationsAndDesktops::*, Threading::*},
    UI::WindowsAndMessaging::*,
};
use std::{mem::size_of, sync::{Arc, RwLock}, time::Instant};
use windows_core::BOOL;

const CANDIDATE_TTL_SECS: u64 = 600;

pub use super::bounds::Bounds;

impl Bounds {
    fn from_rect(r: RECT) -> Self {
        Self { x: r.left, y: r.top, width: r.right - r.left, height: r.bottom - r.top }
    }
}

#[derive(Clone, Debug)]
pub struct Source {
    pub id: String,
    pub name: String,
    pub handle: isize,
    pub window: Option<(u32, u64)>,
    pub(super) monitor: Option<Bounds>,
    pub listed: Instant,
    pub additional: Vec<Source>,
    // Shared with capture and UIA workers so opening settings mid-session works.
    pub(super) aipp_windows: AippWindows,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowKind {
    Workspace,
    Artifact,
}

pub(crate) fn window_kind(label: &str) -> Option<WindowKind> {
    match label {
        super::HOST | "chat_ui" | "ask" | "config" | "schedule" | "artifact_collections" => {
            Some(WindowKind::Workspace)
        }
        "artifact" | "artifact_preview" => Some(WindowKind::Artifact),
        _ => None,
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct AippWindows(Arc<RwLock<Vec<(isize, WindowKind)>>>);

impl AippWindows {
    pub(super) fn replace(&self, handles: Vec<(isize, WindowKind)>) {
        if let Ok(mut current) = self.0.write() {
            *current = handles;
        }
    }

    pub(super) fn kind(&self, handle: isize) -> Option<WindowKind> {
        let windows = self.0.read().ok()?;
        windows.iter().find(|(hwnd, _)| *hwnd == handle).map(|(_, kind)| *kind)
    }
}

pub fn pid(hwnd: HWND) -> u32 {
    let mut id = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut id));
    }
    id
}

pub(super) fn allowed_window(hwnd: HWND, id: u32, aipp_windows: &AippWindows) -> bool {
    if id != std::process::id() {
        return id != 0;
    }
    let mut affinity = 0;
    aipp_windows.kind(hwnd.0 as isize).is_some()
        && !(unsafe { GetWindowDisplayAffinity(hwnd, &mut affinity) }.is_ok() && affinity != 0)
}

pub(super) fn identity(hwnd: HWND, aipp_windows: &AippWindows) -> Option<(u32, u64)> {
    let id = pid(hwnd);
    if !allowed_window(hwnd, id, aipp_windows) {
        return None;
    }
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()?;
        let mut birth = FILETIME::default();
        let times = GetProcessTimes(
            process,
            &mut birth,
            &mut FILETIME::default(),
            &mut FILETIME::default(),
            &mut FILETIME::default(),
        );
        let _ = CloseHandle(process);
        times.ok()?;
        Some((id, u64::from(birth.dwHighDateTime) << 32 | u64::from(birth.dwLowDateTime)))
    }
}

fn visible(hwnd: HWND) -> bool {
    unsafe {
        let mut cloaked = 0u32;
        IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
            && DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), 4).is_ok()
            && cloaked == 0
    }
}

fn frame(hwnd: HWND) -> Option<Bounds> {
    let mut rect = RECT::default();
    unsafe {
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut rect as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
        .is_err()
        {
            GetWindowRect(hwnd, &mut rect).ok()?;
        }
    }
    Some(Bounds::from_rect(rect))
}

fn monitor_info(monitor: HMONITOR) -> Option<MONITORINFOEXW> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo).as_bool().then_some(info) }
}

unsafe extern "system" fn collect(hwnd: HWND, param: LPARAM) -> BOOL {
    if visible(hwnd) {
        let list = &mut *(param.0 as *mut Vec<isize>);
        list.push(hwnd.0 as isize);
    }
    BOOL(1)
}

fn visible_list() -> Result<Vec<isize>, String> {
    let mut handles = Vec::new();
    unsafe { EnumWindows(Some(collect), LPARAM(&mut handles as *mut _ as isize)) }
        .map_err(|_| "无法检查当前桌面")?;
    Ok(handles)
}

unsafe extern "system" fn monitor_item(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    if let Some(info) = monitor_info(h) {
        let list = &mut *(data.0 as *mut Vec<Source>);
        let bounds = Bounds::from_rect(info.monitorInfo.rcMonitor);
        list.push(Source {
            id: uuid::Uuid::new_v4().to_string(),
            name: format!(
                "显示器 {} · {} × {}{}",
                list.len() + 1,
                bounds.width,
                bounds.height,
                if info.monitorInfo.dwFlags & 1 == 1 { "（主屏）" } else { "" }
            ),
            handle: h.0 as isize,
            window: None,
            monitor: Some(bounds),
            aipp_windows: AippWindows::default(),
            listed: Instant::now(),
            additional: vec![],
        });
    }
    BOOL(1)
}

pub(crate) fn enumerate(aipp_windows: &[(isize, WindowKind)]) -> Result<Vec<Source>, String> {
    let mut list: Vec<Source> = Vec::new();
    unsafe { EnumDisplayMonitors(None, None, Some(monitor_item), LPARAM(&mut list as *mut _ as isize)).ok() }
        .map_err(|_| "无法读取显示器")?;
    // Ensure the primary monitor is always first so 1-click all-monitor sharing anchors
    // the floating bar and initial AI cursor on the primary display.
    list.sort_by_key(|m| !m.name.contains("主屏"));
    let aipp_windows = AippWindows(Arc::new(RwLock::new(aipp_windows.to_vec())));
    for display in &mut list {
        display.aipp_windows = aipp_windows.clone();
    }
    for handle in visible_list()? {
        let hwnd = HWND(handle as _);
        if unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOOLWINDOW.0 != 0 {
            continue;
        }
        let Some(window) = identity(hwnd, &aipp_windows) else { continue };
        let name = super::ui_tree::window_title(hwnd);
        if name.is_empty() || !frame(hwnd).is_some_and(|r| r.width > 0 && r.height > 0) {
            continue;
        }
        list.push(Source {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            handle,
            window: Some(window),
            monitor: None,
            aipp_windows: aipp_windows.clone(),
            listed: Instant::now(),
            additional: vec![],
        });
    }
    Ok(list)
}

pub fn desktop_unlocked() -> bool {
    unsafe {
        let Ok(desktop) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) else {
            return false;
        };
        let mut name = [0u16; 64];
        let ok = GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            size_of::<[u16; 64]>() as u32,
            None,
        )
        .is_ok();
        let _ = CloseDesktop(desktop);
        ok && String::from_utf16_lossy(&name).trim_end_matches('\0').eq_ignore_ascii_case("default")
    }
}

pub enum CaptureState {
    Ready(Bounds),
    Paused(&'static str),
}

impl Source {
    pub fn choose(candidates: &[Source], first: &str, others: &[String]) -> Result<Self, String> {
        let find = |id: &str| {
            candidates
                .iter()
                .find(|s| s.id == id && s.listed.elapsed().as_secs() < CANDIDATE_TTL_SECS)
                .cloned()
                .ok_or("选择已过期，请刷新共享范围")
        };
        let mut source = find(first)?;
        for token in others {
            let extra = find(token)?;
            if source.monitor.is_none()
                || extra.monitor.is_none()
                || source.tiles().any(|s| s.handle == extra.handle)
            {
                return Err("只能组合不同的显示器".into());
            }
            source.additional.push(extra);
        }
        if !others.is_empty() {
            source.name = source
                .tiles()
                .map(|s| s.name.split(" · ").next().unwrap_or(&s.name))
                .collect::<Vec<_>>()
                .join("、");
        }
        Ok(source)
    }

    pub fn tiles(&self) -> impl Iterator<Item = &Source> {
        std::iter::once(self).chain(self.additional.iter())
    }

    pub fn regions(&self) -> impl Iterator<Item = Bounds> + '_ {
        self.tiles().filter_map(|t| {
            if t.window.is_some() {
                return None;
            }
            monitor_info(HMONITOR(t.handle as _))
                .map(|info| Bounds::from_rect(info.monitorInfo.rcMonitor))
                .or(t.monitor)
        })
    }

    /// Physical bounds for each selected target (one entry per monitor, or one entry for a window).
    pub fn overlay_regions(&self) -> Result<Vec<Bounds>, String> {
        if self.window.is_some() {
            return Ok(vec![self.bounds()?]);
        }
        let mut out = Vec::new();
        for tile in self.tiles() {
            let info = monitor_info(HMONITOR(tile.handle as _)).ok_or("显示器已断开")?;
            out.push(Bounds::from_rect(info.monitorInfo.rcMonitor));
        }
        Ok(out)
    }

    pub fn includes(&self, point: [i32; 2]) -> bool {
        if self.window.is_some() {
            return self.bounds().is_ok_and(|b| b.contains(point[0], point[1]));
        }
        self.regions().any(|b| b.contains(point[0], point[1]))
    }

    pub fn covers(&self, [x, y, w, h]: [i32; 4]) -> bool {
        if w <= 0 || h <= 0 {
            return false;
        }
        let covers =
            |r: Bounds| r.contains(x, y) && r.contains(x.saturating_add(w - 1), y.saturating_add(h - 1));
        if self.window.is_some() {
            self.bounds().is_ok_and(covers)
        } else {
            self.regions().any(covers)
        }
    }

    pub fn focus_target(&self, handle: isize) -> Option<(isize, u32, u64)> {
        self.monitor?;
        let hwnd = HWND(handle as _);
        if !visible(hwnd) || !self.regions().any(|r| frame(hwnd).is_some_and(|b| r.intersects(b))) {
            return None;
        }
        let (process, birth) = identity(hwnd, &self.aipp_windows)?;
        Some((handle, process, birth))
    }

    pub fn hwnd(&self) -> HWND {
        HWND(self.handle as _)
    }

    /// Live capture state: distinguishes transient pause (minimized / locked) from permanent closure.
    pub fn capture_state(&self) -> Result<CaptureState, String> {
        if !desktop_unlocked() {
            return Ok(CaptureState::Paused("桌面已锁定或进入受保护界面，已暂停共享"));
        }
        if self.window.is_some() {
            let hwnd = self.hwnd();
            if !unsafe { IsWindow(Some(hwnd)).as_bool() }
                || identity(hwnd, &self.aipp_windows) != self.window
            {
                return Err("共享窗口已关闭".into());
            }
            if unsafe { IsIconic(hwnd).as_bool() } || !visible(hwnd) {
                return Ok(CaptureState::Paused("共享窗口已最小化或隐藏，恢复后自动继续"));
            }
            let mut affinity = 0;
            if unsafe { GetWindowDisplayAffinity(hwnd, &mut affinity) }.is_ok() && affinity != 0 {
                return Err("此窗口不允许捕获".into());
            }
            let rect = frame(hwnd).ok_or_else(|| "无法确定窗口边界".to_string())?;
            if rect.width < 16 || rect.height < 16 {
                return Ok(CaptureState::Paused("共享窗口暂时不可见"));
            }
            return Ok(CaptureState::Ready(rect));
        }
        Ok(CaptureState::Ready(self.bounds()?))
    }

    pub fn bounds(&self) -> Result<Bounds, String> {
        if self.window.is_some() {
            let hwnd = self.hwnd();
            if identity(hwnd, &self.aipp_windows) != self.window || !visible(hwnd) {
                return Err("共享窗口已关闭、隐藏或最小化".into());
            }
            let mut affinity = 0;
            if unsafe { GetWindowDisplayAffinity(hwnd, &mut affinity) }.is_ok() && affinity != 0 {
                return Err("此窗口不允许捕获".into());
            }
            return frame(hwnd).ok_or_else(|| "无法确定窗口边界".into());
        }
        let info = monitor_info(HMONITOR(self.handle as _)).ok_or("显示器已断开")?;
        let bounds = Bounds::from_rect(info.monitorInfo.rcMonitor);
        self.additional.iter().try_fold(bounds, |area, target| Ok(area.union(target.bounds()?)))
    }

    pub fn tile_bounds(&self) -> Result<Bounds, String> {
        if self.window.is_some() {
            return self.bounds();
        }
        let info = monitor_info(HMONITOR(self.handle as _)).ok_or("显示器已断开")?;
        Ok(Bounds::from_rect(info.monitorInfo.rcMonitor))
    }

    pub fn work_area(&self) -> Result<Bounds, String> {
        let h = if self.window.is_some() {
            unsafe { MonitorFromWindow(self.hwnd(), MONITOR_DEFAULTTONEAREST) }
        } else {
            HMONITOR(self.handle as _)
        };
        Ok(Bounds::from_rect(monitor_info(h).ok_or("显示器已断开")?.monitorInfo.rcWork))
    }

    pub fn focus(&self) -> Result<(), String> {
        self.bounds()?;
        if self.window.is_some() && unsafe { GetForegroundWindow() } != self.hwnd() {
            let _ = unsafe { SetForegroundWindow(self.hwnd()) };
        }
        Ok(())
    }

    pub fn capture_bounds(&self) -> Result<Bounds, String> {
        if !desktop_unlocked() {
            return Err("桌面已锁定或进入受保护界面".into());
        }
        self.bounds()
    }
}

#[cfg(test)]
#[path = "source_tests.rs"]
mod tests;
