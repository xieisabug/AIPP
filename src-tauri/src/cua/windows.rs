use super::{
    geometry::Viewport, is_cua_window, is_overlay_label, overlay_label, source::Bounds, Runtime,
    BAR, OVERLAY, TEST,
};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
#[cfg(target_os = "macos")]
#[path = "windows_macos.rs"]
pub(crate) mod macos;
#[cfg(windows)]
use webview2_com::Microsoft::Web::WebView2::Win32::{COREWEBVIEW2_COLOR, ICoreWebView2Controller2};
#[cfg(windows)]
use windows_core::Interface;
#[cfg(windows)]
use windows_sys::Win32::{
    UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, HWND_TOPMOST,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_SHOWWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    },
};

#[cfg(windows)]
pub(crate) fn workspace_handles(app: &AppHandle) -> Vec<(isize, super::source::WindowKind)> {
    app.webview_windows().into_iter()
        .filter_map(|(label, window)| {
            let kind = super::source::window_kind(&label)?;
            Some((window.hwnd().ok()?.0 as isize, kind))
        })
        .collect()
}

fn get(app: &AppHandle, label: &str) -> Result<WebviewWindow, String> {
    app.get_webview_window(label).ok_or_else(|| format!("实时协助窗口 {label} 已关闭"))
}

/// Synchronize the WebView2 controller visibility, transparent background, and bounds.
/// Without this, windows created with `visible(false)` and resized via raw `SetWindowPos`
/// can remain invisible or clipped to their initial 56×56 bounds in WebView2.
#[cfg(windows)]
fn sync_webview(window: &WebviewWindow, width: i32, height: i32) {
    let rect = ::windows::Win32::Foundation::RECT { left: 0, top: 0, right: width, bottom: height };
    let _ = window.with_webview(move |platform| unsafe {
        let controller = platform.controller();
        let _ = controller.SetIsVisible(true);
        let _ = controller.SetBounds(rect);
        if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
            let _ = c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 0, R: 0, G: 0, B: 0 });
        }
    });
}

#[cfg(windows)]
fn ensure_overlay_styles(hwnd: windows_sys::Win32::Foundation::HWND) {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let desired = ex
            | WS_EX_NOACTIVATE as isize
            | WS_EX_TOOLWINDOW as isize
            | WS_EX_TOPMOST as isize
            | WS_EX_TRANSPARENT as isize
            | WS_EX_LAYERED as isize;
        if desired != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired);
        }
    }
}

#[cfg(windows)]
fn place(window: &WebviewWindow, x: i32, y: i32, width: i32, height: i32) -> Result<(), String> {
    let hwnd = window.hwnd().map_err(|e| e.to_string())?.0;
    let is_overlay = is_overlay_label(window.label());
    unsafe {
        // Leave the transparent bar edges to WebView's antialiased CSS radius.
        // A native GDI region clips the outer edge to whole pixels.
        if is_overlay {
            ensure_overlay_styles(hwnd);
        }
        let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW | if is_overlay { SWP_FRAMECHANGED } else { 0 };
        if SetWindowPos(hwnd, HWND_TOPMOST, x, y, width, height, flags) == 0 {
            return Err(format!("定位实时协助窗口失败：{}", std::io::Error::last_os_error()));
        }
    }
    sync_webview(window, width, height);
    Ok(())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn place(window: &WebviewWindow, x: i32, y: i32, width: i32, height: i32) -> Result<(), String> {
    let overlay = is_overlay_label(window.label());
    if overlay && super::portable::wayland() {
        // Never cover the desktop with an opaque window or guess compositor coordinates.
        return Ok(());
    }
    window.set_size(tauri::PhysicalSize::new(width as u32, height as u32)).map_err(|e| e.to_string())?;
    if !super::portable::wayland() {
        window.set_position(tauri::PhysicalPosition::new(x, y)).map_err(|e| e.to_string())?;
    }
    window.show().map_err(|e| e.to_string())
}

fn work_viewport(monitor: &tauri::Monitor) -> Viewport {
    let work = monitor.work_area();
    Viewport {
        origin: [work.position.x, work.position.y],
        size: [work.size.width, work.size.height],
        scale: monitor.scale_factor(),
    }
}

pub fn bar_width(app: &AppHandle, width: f64, source: Option<&super::source::Source>) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    if let Some(source) = source {
        return macos::bar(app, source.bounds()?, width).map(|_| ());
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    if source.is_some() && super::portable::wayland() {
        let bar = get(app, BAR)?;
        let monitor = bar.primary_monitor().map_err(|e| e.to_string())?
            .or_else(|| bar.current_monitor().ok().flatten()).ok_or("显示器已断开")?;
        let [x, y, w, h] = work_viewport(&monitor).bar(width)?;
        return place(&bar, x, y, w, h);
    }
    #[cfg(not(target_os = "macos"))]
    if let Some(source) = source {
        let area = source.work_area()?;
        let scale = app
            .monitor_from_point(area.x as f64 + 1., area.y as f64 + 1.)
            .map_err(|e| e.to_string())?
            .ok_or("显示器已断开")?
            .scale_factor();
        let viewport = Viewport {
            origin: [area.x, area.y],
            size: [area.width as u32, area.height as u32],
            scale,
        };
        let [x, y, w, h] = viewport.bar(width)?;
        return place(&get(app, BAR)?, x, y, w, h);
    }
    let monitor = get(app, TEST)?
        .current_monitor()
        .map_err(|e| e.to_string())?
        .ok_or("找不到测试窗口所在的显示器")?;
    let viewport = work_viewport(&monitor);
    #[cfg(target_os = "macos")]
    return macos::place(&get(app, BAR)?, viewport.bar(width)?, viewport.scale).map(|_| ());
    #[cfg(not(target_os = "macos"))]
    {
        let [x, y, w, h] = viewport.bar(width)?;
        place(&get(app, BAR)?, x, y, w, h)
    }
}

pub fn align(app: &AppHandle) -> Result<bool, String> {
    let target = get(app, TEST)?;
    let overlay = get(app, OVERLAY)?;
    let focused = target.is_focused().unwrap_or(false) || get(app, BAR)?.is_focused().unwrap_or(false);
    if !focused || target.is_minimized().unwrap_or(true) {
        overlay.hide().map_err(|e| e.to_string())?;
        return Ok(false);
    }
    let p = target.inner_position().map_err(|e| e.to_string())?;
    let size = target.inner_size().map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    macos::place(
        &overlay,
        [p.x, p.y, size.width as i32, size.height as i32],
        target.scale_factor().map_err(|error| error.to_string())?,
    )?;
    #[cfg(not(target_os = "macos"))]
    place(&overlay, p.x, p.y, size.width as i32, size.height as i32)?;
    Ok(true)
}

fn watch(window: &WebviewWindow, generation: u64) {
    let app = window.app_handle().clone();
    let target = window.label() == TEST;
    let bar = window.label() == BAR;
    let is_extra_overlay = is_overlay_label(window.label()) && window.label() != OVERLAY;
    window.on_window_event(move |event| {
        let closed = matches!(event, WindowEvent::Destroyed);
        let moved = target
            && matches!(
                event,
                WindowEvent::Moved(_) | WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
            );
        let focus = (target || bar) && matches!(event, WindowEvent::Focused(_));
        if !closed && !moved && !focus {
            return;
        }
        if closed && is_extra_overlay {
            return;
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let runtime = app.state::<Runtime>();
            let mut desktop = runtime.0.lock().await;
            if desktop.window_generation != generation || desktop.session.owner.is_none() {
                return;
            }
            if closed {
                desktop.end(&app);
                return;
            }
            if desktop.live.is_some() || !desktop.overlay_ready {
                return;
            }
            let placement = align(&app).and_then(|visible| {
                if let Some(width) = desktop.bar_width.filter(|_| moved) {
                    bar_width(&app, width, None)?;
                }
                Ok(visible)
            });
            match placement {
                Ok(visible) => {
                    desktop.visible = visible;
                    desktop.session.seq += 1;
                    desktop.publish(&app);
                }
                Err(error) => {
                    tracing::warn!(%error, "CUA fixture alignment failed");
                    desktop.end(&app);
                }
            }
        });
    });
}

fn create_overlay(app: &AppHandle, label: &str, generation: u64) -> Result<WebviewWindow, String> {
    let window = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .title("实时协助");
    #[cfg(not(target_os = "macos"))]
    let window = window.transparent(true);
    let window = window
        .decorations(false)
        .shadow(false)
        .visible(false)
        .focused(false)
        .focusable(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .resizable(true)
        .content_protected(true)
        .inner_size(200., 200.)
        .build()
        .map_err(|e| format!("创建 {label} 失败：{e}"))?;
    #[cfg(windows)]
    window.set_ignore_cursor_events(true).map_err(|e| format!("设置标注层穿透失败：{e}"))?;
    #[cfg(not(any(windows, target_os = "macos")))]
    if !super::portable::wayland() {
        window.set_ignore_cursor_events(true).map_err(|e| e.to_string())?;
    }
    watch(&window, generation);
    Ok(window)
}

/// Align one independent DPI-accurate overlay window per selected monitor (or window).
pub fn align_live_regions(
    app: &AppHandle,
    generation: u64,
    regions: &[Bounds],
) -> Result<Vec<(String, Bounds, f64)>, String> {
    let mut aligned = Vec::with_capacity(regions.len());
    for (idx, &bounds) in regions.iter().enumerate() {
        let label = overlay_label(idx);
        let window = match app.get_webview_window(&label) {
            Some(existing) => existing,
            None => create_overlay(app, &label, generation)?,
        };
        #[cfg(target_os = "macos")]
        let scale = {
            macos::overlay(&window, bounds)?;
            macos::LIVE_SCALE
        };
        #[cfg(not(target_os = "macos"))]
        place(&window, bounds.x, bounds.y, bounds.width, bounds.height)?;
        #[cfg(not(target_os = "macos"))]
        let scale = window
            .scale_factor()
            .ok()
            .or_else(|| {
                app.monitor_from_point(bounds.x as f64 + 8., bounds.y as f64 + 8.)
                    .ok()
                    .flatten()
                    .map(|m| m.scale_factor())
            })
            .unwrap_or(1.0);
        aligned.push((label, bounds, scale));
    }
    // Hide any extra overlay windows left over from a previous wider multi-monitor selection.
    for (label, window) in app.webview_windows() {
        if is_overlay_label(&label) && !aligned.iter().any(|(used, _, _)| used == &label) {
            let _ = window.hide();
        }
    }
    Ok(aligned)
}

pub fn open(app: &AppHandle, generation: u64, fixture: bool, overlay_count: usize) -> Result<(), String> {
    let target = if fixture {
        Some(
            WebviewWindowBuilder::new(app, TEST, WebviewUrl::App("index.html".into()))
                .title("实时协助 · 本地测试窗口")
                .inner_size(985., 688.)
                .min_inner_size(400., 350.)
                .center()
                .visible(false)
                .build()
                .map_err(|e| format!("创建测试窗口失败：{e}"))?,
        )
    } else {
        None
    };

    for idx in 0..overlay_count.max(1) {
        let label = overlay_label(idx);
        let _ = create_overlay(app, &label, generation)?;
    }

    let bar = WebviewWindowBuilder::new(app, BAR, WebviewUrl::App("index.html".into()))
        .title("实时协助");
    #[cfg(not(target_os = "macos"))]
    let bar = bar.transparent(true);
    let bar = bar
        .decorations(false)
        .shadow(false)
        .visible(false)
        .focused(false)
        .focusable(true)
        .skip_taskbar(true)
        .always_on_top(true)
        .resizable(true)
        .content_protected(true)
        .inner_size(56., 56.)
        .build()
        .map_err(|e| format!("创建 {BAR} 失败：{e}"))?;
    watch(&bar, generation);

    if let Some(target) = target {
        watch(&target, generation);
        target.show().map_err(|e| e.to_string())?;
        target.set_focus().map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn show_target(app: &AppHandle) -> Result<(), String> {
    let target = get(app, TEST)?;
    target.unminimize().map_err(|e| e.to_string())?;
    target.set_focus().map_err(|e| e.to_string())
}

pub fn close(app: &AppHandle) {
    for (label, window) in app.webview_windows() {
        if is_cua_window(&label) {
            if let Err(error) = window.destroy() {
                tracing::warn!(label, %error, "Could not destroy CUA window");
            }
        }
    }
}
