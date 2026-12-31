use super::{get, is_overlay_label, work_viewport, Bounds, BAR, OVERLAY};
use std::{ffi::c_void, sync::mpsc, time::Duration};
use tauri::{AppHandle, Manager, WebviewWindow};
use crate::cua::protection::{window_kind, WindowKind};

pub(super) const LIVE_SCALE: f64 = 1.0;

unsafe extern "C" {
    fn aipp_cua_workspace(handle: *mut c_void, number: u32) -> bool;
    fn aipp_cua_place(
        view: *mut c_void,
        overlay: bool,
        left: f64,
        top: f64,
        width: f64,
        height: f64,
    ) -> i32;
}

pub(crate) fn workspace_kind(app: &AppHandle, number: u32) -> Option<WindowKind> {
    let (send, receive) = mpsc::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let kind = handle.webview_windows().into_iter().find_map(|(label, window)| {
            let kind = window_kind(&label)?;
            let native = window.ns_window().ok()?;
            unsafe { aipp_cua_workspace(native, number) }.then_some(kind)
        });
        let _ = send.send(kind);
    }).ok()?;
    receive.recv_timeout(Duration::from_millis(250)).ok().flatten()
}

fn points(rect: [i32; 4], scale: f64) -> [f64; 4] {
    rect.map(|value| f64::from(value) / scale)
}

pub(super) fn place(window: &WebviewWindow, rect: [i32; 4], scale: f64) -> Result<u32, String> {
    let overlay = is_overlay_label(window.label());
    let [left, top, width, height] = points(rect, scale);
    let (send, receive) = mpsc::channel();
    window.with_webview(move |view| {
        let result = unsafe { aipp_cua_place(view.inner(), overlay, left, top, width, height) };
        let _ = send.send(result);
    }).map_err(|error| format!("调度实时协助窗口失败：{error}"))?;
    let number = receive.recv_timeout(Duration::from_secs(3))
        .map_err(|error| format!("等待实时协助窗口失败：{error}"))?;
    let reason = match number {
        1.. => return Ok(number as u32),
        -1 => "无法获取主屏或关联的原生窗口",
        -2 => "无法启用透明背景或设置鼠标穿透",
        -3 => "窗口未能在当前桌面显示",
        _ => "AppKit 配置失败",
    };
    Err(format!("定位实时协助窗口 {} 失败：{reason}", window.label()))
}

pub(super) fn bar(app: &AppHandle, bounds: Bounds, width: f64) -> Result<u32, String> {
    let bar = get(app, BAR)?;
    let monitor = bar.available_monitors().map_err(|error| error.to_string())?
        .into_iter().filter_map(|monitor| {
            let origin = monitor.position().to_logical::<i32>(monitor.scale_factor());
            let size = monitor.size().to_logical::<i32>(monitor.scale_factor());
            let width = (origin.x + size.width).min(bounds.x + bounds.width) - origin.x.max(bounds.x);
            let height = (origin.y + size.height).min(bounds.y + bounds.height) - origin.y.max(bounds.y);
            (width > 0 && height > 0).then_some((i64::from(width) * i64::from(height), monitor))
        }).max_by_key(|(area, _)| *area).map(|(_, monitor)| monitor)
        .ok_or("找不到所选显示器的工作区，请重新共享")?;
    let viewport = work_viewport(&monitor);
    place(&bar, viewport.bar(width)?, viewport.scale)
}

pub(super) fn overlay(window: &WebviewWindow, bounds: Bounds) -> Result<u32, String> {
    let rect = [bounds.x, bounds.y, bounds.width, bounds.height];
    place(window, rect, LIVE_SCALE)
}

pub(crate) fn show_live(app: &AppHandle, bounds: Bounds, width: Option<f64>) -> Result<[u32; 2], String> {
    let bar_id = bar(app, bounds, width.unwrap_or(236.0))?;
    let overlay_id = overlay(&get(app, OVERLAY)?, bounds)?;
    Ok([bar_id, overlay_id])
}

#[cfg(test)]
#[path = "windows_macos_tests.rs"]
mod tests;
