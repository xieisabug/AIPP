use crate::artifacts::artifacts_db::ArtifactCollection;
use crate::db::system_db::SystemDatabase;
use tauri::webview::DownloadEvent;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri::{LogicalPosition, LogicalSize};
use tauri_plugin_notification::NotificationExt;
use tracing::{debug, error, info, warn};
use crate::api::system_api::mobile_unsupported_error;

/// 当按照显示器大小调整窗口尺寸时保留的屏幕占比（90%）
#[cfg(desktop)]
const SCREEN_MARGIN_RATIO: f64 = 0.9;

/// macOS 红黄绿按钮距窗口左缘的距离（pt），与前端
/// `src/components/window/MacTitleBar.tsx` 的 `MAC_TRAFFIC_LIGHTS_SAFE_LEFT` 配合。
#[cfg(target_os = "macos")]
const MAC_TRAFFIC_LIGHTS_X: f64 = 20.0;

/// 按钮中线：三个主窗口一致，垂直居中于 68pt 高的侧栏标题栏行与右侧头部
/// （前端 `TITLEBAR_HEIGHT` / `WINDOW_HEADER_HEIGHT`）。
#[cfg(target_os = "macos")]
const MAC_TITLEBAR_CENTER_Y: f64 = 34.0;

/// macOS 主窗口（聊天 / 管家 / 设置）使用内容延伸到标题栏的 Overlay 样式，
/// 红黄绿按钮与侧边栏顶栏的操作按钮同排，前端在顶栏左侧为它们留位。
///
/// `traffic_light_position` 的 y 不是按钮顶边：wry 把标题栏容器高度设为「按钮高 + y」，
/// 按钮在容器内的偏移保持系统默认。实测（macOS 26，y=11）按钮中线约在 y − 2.5 处，
/// 因此这里按期望的中线反推 y。
#[cfg(target_os = "macos")]
const MAC_COMPACT_TITLEBAR_CENTER_Y: f64 = 24.0;

#[cfg(target_os = "macos")]
fn with_macos_overlay_titlebar_at<'a, R: tauri::Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'a, R, M>,
    center_y: f64,
) -> WebviewWindowBuilder<'a, R, M> {
    builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(LogicalPosition::new(MAC_TRAFFIC_LIGHTS_X, center_y + 2.5))
}

#[cfg(target_os = "macos")]
fn with_macos_overlay_titlebar<'a, R: tauri::Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'a, R, M>,
) -> WebviewWindowBuilder<'a, R, M> {
    with_macos_overlay_titlebar_at(builder, MAC_TITLEBAR_CENTER_Y)
}

/// Artifact 独立窗口的紧凑标题栏（前端 48px 工具栏兼任顶栏，中线 24pt）。
#[cfg(target_os = "macos")]
fn with_macos_compact_overlay_titlebar<'a, R: tauri::Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'a, R, M>,
) -> WebviewWindowBuilder<'a, R, M> {
    with_macos_overlay_titlebar_at(builder, MAC_COMPACT_TITLEBAR_CENTER_Y)
}

/// Windows 主窗口（聊天 / 管家 / 设置）与定时任务、Artifact 合集窗口去掉系统标题栏，与 macOS 的 Overlay 布局保持一致：
/// 最小化 / 最大化 / 关闭由前端 `src/components/window/WindowTitleBar.tsx` 的 `WindowControls`
/// 画在窗口右上角，顶部空白处通过 `data-tauri-drag-region` 拖动窗口。
/// 保留系统阴影（Windows 11 上同时保留圆角与边缘缩放）。
#[cfg(target_os = "windows")]
fn with_windows_custom_titlebar<'a, R: tauri::Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'a, R, M>,
) -> WebviewWindowBuilder<'a, R, M> {
    builder.decorations(false).shadow(true)
}

/// 将隐藏的目标窗口重新定位到来源窗口所在的显示器上（居中）。
/// 仅当目标窗口不可见时才会执行重定位，避免干扰用户手动放置的窗口。
#[cfg(desktop)]
fn reposition_to_source_monitor(
    app: &AppHandle,
    target: &tauri::WebviewWindow,
    source: &tauri::WebviewWindow,
) {
    // 已可见的窗口不做重定位，尊重用户手动放置
    if target.is_visible().unwrap_or(true) {
        return;
    }

    let monitors_cache = app.available_monitors().unwrap_or_default();

    // 定位来源窗口所在显示器
    let source_monitor = source.current_monitor().ok().flatten().or_else(|| {
        source.outer_position().ok().and_then(|pos| {
            monitors_cache
                .iter()
                .find(|m| {
                    let mp = m.position();
                    let ms = m.size();
                    pos.x >= mp.x
                        && pos.x < mp.x + ms.width as i32
                        && pos.y >= mp.y
                        && pos.y < mp.y + ms.height as i32
                })
                .cloned()
        })
    });

    let Some(monitor) = source_monitor else {
        return;
    };

    let scale = monitor.scale_factor() as f64;
    let screen_width = monitor.size().width as f64 / scale;
    let screen_height = monitor.size().height as f64 / scale;

    // 获取目标窗口的当前尺寸（逻辑像素）
    let target_size = target.outer_size().unwrap_or(tauri::PhysicalSize::new(800, 600));
    let target_width = target_size.width as f64 / scale;
    let target_height = target_size.height as f64 / scale;

    let monitor_pos_x = monitor.position().x as f64 / scale;
    let monitor_pos_y = monitor.position().y as f64 / scale;

    let center_x = (monitor_pos_x + (screen_width - target_width) / 2.0).round();
    let center_y = (monitor_pos_y + (screen_height - target_height) / 2.0).round();

    let _ = target.set_position(LogicalPosition::new(center_x, center_y));
    debug!(
        target_label = %target.label(),
        source_label = %source.label(),
        x = %center_x,
        y = %center_y,
        "Repositioned window to source monitor"
    );
}

// 获取合适的窗口大小和位置
#[cfg(desktop)]
fn get_window_size_and_position(
    app: &AppHandle,
    default_width: f64,
    default_height: f64,
    reference_window_labels: &[&str],
) -> (LogicalSize<f64>, Option<LogicalPosition<f64>>) {
    // 预设窗口尺寸
    let mut window_size = LogicalSize::new(default_width, default_height);

    // 优先寻找参考窗口所在的显示器
    let mut target_monitor = None;

    // 为提升效率，提前获取一次显示器列表（若失败留空）
    let monitors_cache = app.available_monitors().unwrap_or_default();

    // 先收集窗口并按“可见优先”排序
    let mut visible_windows = Vec::new();
    let mut hidden_windows = Vec::new();

    for label in reference_window_labels {
        if let Some(w) = app.get_webview_window(label) {
            if w.is_visible().unwrap_or(false) {
                visible_windows.push(w);
            } else {
                hidden_windows.push(w);
            }
        }
    }

    // 可见窗口 → 隐藏窗口 两轮查找
    let search_lists = [visible_windows, hidden_windows];

    'search: for list in &search_lists {
        for w in list {
            // 1. 尝试使用 current_monitor()
            if let Ok(Some(m)) = w.current_monitor() {
                target_monitor = Some(m.clone());
                break 'search;
            }

            // 2. 如果失败，再根据窗口坐标匹配显示器
            if let Ok(pos) = w.outer_position() {
                for m in &monitors_cache {
                    let mp = m.position();
                    let ms = m.size();
                    // 判断窗口左上角是否位于该显示器范围内
                    if pos.x >= mp.x
                        && pos.x < mp.x + ms.width as i32
                        && pos.y >= mp.y
                        && pos.y < mp.y + ms.height as i32
                    {
                        target_monitor = Some(m.clone());
                        break 'search;
                    }
                }
            }
        }
    }

    // 如果仍未找到，则采用 primary_monitor() 兜底
    if target_monitor.is_none() {
        if let Ok(Some(m)) = app.primary_monitor() {
            target_monitor = Some(m.clone());
        }
    }

    // 计算合适的窗口位置
    if let Some(monitor) = target_monitor {
        // 将物理尺寸转换为逻辑尺寸，避免 HiDPI 误差
        let scale = monitor.scale_factor() as f64;

        let screen_width = monitor.size().width as f64 / scale;
        let screen_height = monitor.size().height as f64 / scale;

        // 留出边距
        let max_width = screen_width * SCREEN_MARGIN_RATIO;
        let max_height = screen_height * SCREEN_MARGIN_RATIO;

        window_size.width = window_size.width.min(max_width);
        window_size.height = window_size.height.min(max_height);

        // 居中到目标显示器（逻辑坐标）
        let monitor_pos_x = monitor.position().x as f64 / scale;
        let monitor_pos_y = monitor.position().y as f64 / scale;

        // 取整避免亚像素导致系统自动纠偏
        let center_x = (monitor_pos_x + (screen_width - window_size.width) / 2.0).round();
        let center_y = (monitor_pos_y + (screen_height - window_size.height) / 2.0).round();

        return (window_size, Some(LogicalPosition::new(center_x, center_y)));
    }

    // 若所有方案均失败，交给窗口构建器自行居中
    (window_size, None)
}

fn read_experimental_config_value(app_handle: &AppHandle, key: &str) -> Option<String> {
    SystemDatabase::new(app_handle)
        .ok()?
        .get_feature_config("experimental", key)
        .ok()
        .flatten()
        .map(|config| config.value)
}

fn parse_config_bool(value: Option<String>) -> bool {
    matches!(value.as_deref(), Some("true") | Some("1") | Some("yes") | Some("on"))
}

pub(crate) fn is_butler_experiment_enabled(app_handle: &AppHandle) -> bool {
    parse_config_bool(read_experimental_config_value(app_handle, "butler_experiment_enabled"))
}

pub(crate) fn preferred_home_window_label(app_handle: &AppHandle) -> String {
    match read_experimental_config_value(app_handle, "default_home_window").as_deref() {
        Some("chat_ui") => "chat_ui".to_string(),
        Some("butler_experiment") if is_butler_experiment_enabled(app_handle) => {
            "butler_experiment".to_string()
        }
        _ => "ask".to_string(),
    }
}

pub(crate) fn open_default_home_window(app_handle: &AppHandle) {
    match preferred_home_window_label(app_handle).as_str() {
        "chat_ui" => {
            if let Some(chat_window) = app_handle.get_webview_window("chat_ui") {
                open_chat_ui_window_inner(app_handle, &chat_window);
            } else {
                create_chat_ui_window(app_handle);
            }
        }
        "butler_experiment" => {
            if let Some(butler_window) = app_handle.get_webview_window("butler_experiment") {
                open_butler_experiment_window_inner(app_handle, &butler_window);
            } else {
                create_butler_experiment_window(app_handle);
            }
        }
        _ => handle_open_ask_window(app_handle),
    }
}

#[cfg(desktop)]
pub(crate) fn create_onboarding_window(app: &AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("onboarding") {
        window.unminimize().map_err(|e| e.to_string())?;
        window.show().map_err(|e| e.to_string())?;
        return window.set_focus().map_err(|e| e.to_string());
    }
    let (width, height) = app.primary_monitor().map_err(|e| e.to_string())?.map(|m| {
        let work = m.work_area().size;
        ((1024.0_f64).min(work.width as f64 / m.scale_factor()),
         (740.0_f64).min(work.height as f64 / m.scale_factor() * 0.9))
    }).unwrap_or((1024.0, 740.0));
    let builder = WebviewWindowBuilder::new(app, "onboarding", WebviewUrl::App("index.html".into()))
        .title("欢迎使用 AIPP").inner_size(width,height).resizable(false).maximizable(false).center();
    #[cfg(target_os = "macos")]
    let builder = with_macos_overlay_titlebar(builder);
    #[cfg(target_os = "windows")]
    let builder = with_windows_custom_titlebar(builder);
    let window = builder.build().map_err(|e| format!("创建首次引导窗口失败：{e}"))?;
    let handle = app.clone();
    let to_hide = window.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            let should_destroy = SystemDatabase::new(&handle)
                .map(|db| {
                    let step = db.get_config("onboarding_step").unwrap_or_default();
                    let state = db.get_config("onboarding_state").unwrap_or_default();
                    step == "applied" || matches!(state.as_str(), "completed" | "skipped")
                })
                .unwrap_or(false);
            if !should_destroy {
                api.prevent_close();
                let _ = to_hide.hide();
            }
        }
    });
    Ok(())
}

pub fn create_ask_window(app: &AppHandle) {
    create_ask_window_with_visibility(app, true);
}

pub fn create_ask_window_hidden(app: &AppHandle) {
    create_ask_window_with_visibility(app, false);
}

fn create_ask_window_with_visibility(app: &AppHandle, visible: bool) {
    let t_build_total = std::time::Instant::now();

    #[cfg(desktop)]
    let window_builder =
        WebviewWindowBuilder::new(app, "ask", WebviewUrl::App("index.html".into()))
            .title("Aipp")
            .inner_size(800.0, 450.0)
            .fullscreen(false)
            .resizable(false)
            .decorations(false)
            .visible(visible)
            .center();

    #[cfg(desktop)]
    #[cfg(not(target_os = "macos"))]
    let window_builder = window_builder.transparent(true);

    #[cfg(mobile)]
    let window_builder =
        WebviewWindowBuilder::new(app, "ask", WebviewUrl::App("index.html".into()));

    match window_builder.build() {
        Ok(window) => {
            let dt = t_build_total.elapsed().as_millis();
            info!(elapsed_ms=%dt, visible=%visible, "Ask window built");
            #[cfg(desktop)]
            {
                let window_clone = window.clone();
                let app_handle = app.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        window_clone.hide().unwrap();
                        // 发送窗口隐藏事件，让前端重置状态
                        let _ = app_handle.emit_to("ask", "ask-window-hidden", ());
                    }
                });
            }
        }
        Err(e) => error!(error=%e, "Failed to build window"),
    }
}

pub fn create_config_window(app: &AppHandle) {
    if let Err(error) = create_config_window_with_visibility(app, true) {
        error!(%error, "Failed to build config window");
    }
}

pub fn create_config_window_hidden(app: &AppHandle) {
    if let Err(error) = create_config_window_with_visibility(app, false) {
        error!(%error, "Failed to build hidden config window");
    }
}

fn create_config_window_with_visibility(app: &AppHandle, visible: bool) -> tauri::Result<()> {
    #[cfg(desktop)]
    {
        let (window_size, window_position) =
            get_window_size_and_position(app, 1300.0, 1000.0, &["ask", "chat_ui"]);

        let mut window_builder =
            WebviewWindowBuilder::new(app, "config", WebviewUrl::App("index.html".into()))
                .title("Aipp")
                .inner_size(window_size.width, window_size.height)
                .fullscreen(false)
                .resizable(true)
                .visible(visible)
                .decorations(true);

        // macOS 若仍有偏差可考虑额外使用 parent(&window) 方案

        if let Some(position) = window_position {
            window_builder = window_builder.position(position.x, position.y);
        } else {
            window_builder = window_builder.center();
        }

        #[cfg(not(target_os = "macos"))]
        let window_builder = window_builder.transparent(false);

        #[cfg(target_os = "macos")]
        let window_builder = with_macos_overlay_titlebar(window_builder);

        #[cfg(target_os = "windows")]
        let window_builder = with_windows_custom_titlebar(window_builder);

        window_builder.build()?;
        info!(visible=%visible, "Config window built");
    }
    #[cfg(mobile)]
    {
        let window_builder =
            WebviewWindowBuilder::new(app, "config", WebviewUrl::App("index.html".into()));
        window_builder.build()?;
    }
    Ok(())
}

pub fn create_chat_ui_window(app: &AppHandle) {
    create_chat_ui_window_with_visibility(app, true);
}

pub fn create_chat_ui_window_hidden(app: &AppHandle) {
    create_chat_ui_window_with_visibility(app, false);
}

fn create_chat_ui_window_with_visibility(app: &AppHandle, visible: bool) {
    #[cfg(desktop)]
    {
        let (window_size, window_position) =
            get_window_size_and_position(app, 1000.0, 800.0, &["ask"]);

        let mut window_builder =
            WebviewWindowBuilder::new(app, "chat_ui", WebviewUrl::App("index.html".into()))
                .title("Aipp")
                .inner_size(window_size.width, window_size.height)
                .fullscreen(false)
                .resizable(true)
                .visible(visible)
                .decorations(true)
                .on_download(|webview, event| {
                    let download_path =
                        webview.app_handle().path().download_dir().unwrap_or_default();

                    match event {
                        DownloadEvent::Requested { url, destination } => {
                            debug!(
                                "downloading {} to {}",
                                url,
                                download_path.clone().to_string_lossy()
                            );
                            *destination = download_path.join(&mut *destination);
                        }
                        DownloadEvent::Finished { url, path, success } => {
                            debug!("downloaded {} to {:?}, success: {}", url, path, success);
                            if success {
                                let title = "下载完成";
                                let body = format!("文件已保存到：{:?}", download_path);
                                if let Err(e) = webview
                                    .app_handle()
                                    .notification()
                                    .builder()
                                    .title(title)
                                    .body(&body)
                                    .show()
                                {
                                    warn!(error = %e, "failed to show download notification");
                                }
                            }
                        }
                        _ => {}
                    }
                    true
                });

        // macOS 若仍有偏差可考虑额外使用 parent(&window) 方案

        if let Some(position) = window_position {
            window_builder = window_builder.position(position.x, position.y);
        } else {
            window_builder = window_builder.center();
        }

        #[cfg(not(target_os = "macos"))]
        let window_builder = window_builder.transparent(false);

        #[cfg(target_os = "macos")]
        let window_builder = with_macos_overlay_titlebar(window_builder);

        #[cfg(target_os = "windows")]
        let window_builder = with_windows_custom_titlebar(window_builder);

        match window_builder.build() {
            Ok(window) => {
                info!(visible=%visible, "Chat UI window built");
                let window_clone = window.clone();
                let app_handle = app.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        window_clone.hide().unwrap();
                        // 发送窗口隐藏事件，让前端重置状态
                        let _ = app_handle.emit_to("chat_ui", "chat-ui-window-hidden", ());
                    }
                });
                // 只有在可见时才最大化
                if visible {
                    let _ = window.maximize();
                }
            }
            Err(e) => error!(error=%e, "Failed to build window"),
        }
    }
    #[cfg(mobile)]
    {
        let window_builder =
            WebviewWindowBuilder::new(app, "chat_ui", WebviewUrl::App("index.html".into()));
        if let Err(e) = window_builder.build() {
            error!(error=%e, "Failed to build window");
        }
    }
}

pub fn create_butler_experiment_window(app: &AppHandle) {
    create_butler_experiment_window_with_visibility(app, true);
}

pub fn create_butler_experiment_window_hidden(app: &AppHandle) {
    create_butler_experiment_window_with_visibility(app, false);
}

fn create_butler_experiment_window_with_visibility(app: &AppHandle, visible: bool) {
    #[cfg(desktop)]
    {
        let (window_size, window_position) =
            get_window_size_and_position(app, 1450.0, 920.0, &["ask", "chat_ui"]);

        let mut window_builder = WebviewWindowBuilder::new(
            app,
            "butler_experiment",
            WebviewUrl::App("index.html".into()),
        )
        .title("总管家 - Aipp")
        .inner_size(window_size.width, window_size.height)
        .fullscreen(false)
        .resizable(true)
        .visible(visible)
        .decorations(true);

        if let Some(position) = window_position {
            window_builder = window_builder.position(position.x, position.y);
        } else {
            window_builder = window_builder.center();
        }

        #[cfg(not(target_os = "macos"))]
        let window_builder = window_builder.transparent(false);

        #[cfg(target_os = "macos")]
        let window_builder = with_macos_overlay_titlebar(window_builder);

        #[cfg(target_os = "windows")]
        let window_builder = with_windows_custom_titlebar(window_builder);

        match window_builder.build() {
            Ok(window) => {
                info!(visible=%visible, "Butler window built");
                let window_clone = window.clone();
                let app_handle = app.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        window_clone.hide().unwrap();
                        let _ = app_handle.emit_to("butler_experiment", "butler-window-hidden", ());
                    }
                });
                if visible {
                    let _ = window.maximize();
                }
            }
            Err(e) => error!(error=%e, "Failed to build Butler window"),
        }
    }
    #[cfg(mobile)]
    {
        let window_builder = WebviewWindowBuilder::new(
            app,
            "butler_experiment",
            WebviewUrl::App("index.html".into()),
        );
        if let Err(e) = window_builder.build() {
            error!(error=%e, "Failed to build Butler window");
        }
    }
}

pub fn create_plugin_window(app: &AppHandle) {
    #[cfg(desktop)]
    {
        let window_builder =
            WebviewWindowBuilder::new(app, "plugin", WebviewUrl::App("index.html".into()))
                .title("Aipp")
                .inner_size(1000.0, 800.0)
                .fullscreen(false)
                .resizable(true)
                .decorations(true)
                .center();

        #[cfg(not(target_os = "macos"))]
        let window_builder = window_builder.transparent(false);

        match window_builder.build() {
            Ok(window) => {
                let window_clone = window.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { .. } = event {
                        window_clone.hide().unwrap();
                    }
                });
            }
            Err(e) => error!(error=%e, "Failed to build window"),
        }
    }
    #[cfg(mobile)]
    {
        let window_builder =
            WebviewWindowBuilder::new(app, "plugin", WebviewUrl::App("index.html".into()));
        if let Err(e) = window_builder.build() {
            error!(error=%e, "Failed to build window");
        }
    }
}

pub fn create_artifact_preview_window(app: &AppHandle) {
    #[cfg(desktop)]
    {
        let (window_size, window_position) =
            get_window_size_and_position(app, 1000.0, 800.0, &["ask", "chat_ui"]);

        let mut window_builder = WebviewWindowBuilder::new(
            app,
            "artifact_preview",
            WebviewUrl::App("index.html".into()),
        )
        .on_download(|webview, event| {
            let download_path = webview.app_handle().path().download_dir().unwrap_or_default();

            match event {
                DownloadEvent::Requested { url, destination } => {
                    debug!("downloading {} to {}", url, download_path.clone().to_string_lossy());
                    *destination = download_path.join(&mut *destination);
                }
                DownloadEvent::Finished { url, path, success } => {
                    debug!("downloaded {} to {:?}, success: {}", url, path, success);
                    if success {
                        let title = "下载完成";
                        let body = format!("文件已保存到：{:?}", download_path);
                        if let Err(e) = webview
                            .app_handle()
                            .notification()
                            .builder()
                            .title(title)
                            .body(&body)
                            .show()
                        {
                            warn!(error = %e, "failed to show download notification");
                        }
                    }
                }
                _ => {}
            }
            true
        })
        .title("Artifact Preview - Aipp")
        .inner_size(window_size.width, window_size.height)
        .fullscreen(false)
        .resizable(true);

        if let Some(position) = window_position {
            window_builder = window_builder.position(position.x, position.y);
        } else {
            window_builder = window_builder.center();
        }

        // 与主窗口统一的紧凑标题栏：前端 ArtifactViewer 工具栏兼任拖动与窗口控制按钮
        #[cfg(target_os = "macos")]
        let window_builder = with_macos_compact_overlay_titlebar(window_builder);
        #[cfg(target_os = "windows")]
        let window_builder = with_windows_custom_titlebar(window_builder);
        #[cfg(not(target_os = "macos"))]
        let window_builder = window_builder.transparent(false);

        match window_builder.build() {
            Ok(window) => {
                let window_clone = window.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { .. } = event {
                        window_clone.hide().unwrap();
                    }
                });
            }
            Err(e) => error!(error=%e, "Failed to build window"),
        }
    }
    #[cfg(mobile)]
    {
        let window_builder = WebviewWindowBuilder::new(
            app,
            "artifact_preview",
            WebviewUrl::App("index.html".into()),
        );
        if let Err(e) = window_builder.build() {
            error!(error=%e, "Failed to build window");
        }
    }
}

/// Show the artifact preview window (without monitor repositioning).
/// Used by Rust-side callers that don't have a source window context.
pub async fn open_artifact_preview_window_inner(app_handle: AppHandle) {
    if app_handle.get_webview_window("artifact_preview").is_none() {
        debug!("Creating artifact preview window");
        create_artifact_preview_window(&app_handle);
    } else if let Some(window) = app_handle.get_webview_window("artifact_preview") {
        debug!("Showing artifact preview window");
        #[cfg(desktop)]
        {
            if window.is_minimized().unwrap_or(false) {
                let _ = window.unminimize();
            }
            let _ = window.show();
            let _ = window.set_focus();
        }
    }
}

#[tauri::command]
// 移动端在函数开头直接返回 MOBILE_UNSUPPORTED，余下桌面逻辑里的变量只在 cfg(desktop) 块中使用
#[cfg_attr(mobile, allow(unused_variables))]
pub async fn open_artifact_preview_window(
    app_handle: AppHandle,
    source_window: tauri::WebviewWindow,
) -> Result<(), String> {
    if cfg!(mobile) {
        return Err(mobile_unsupported_error("Artifact 预览窗口"));
    }
    if app_handle.get_webview_window("artifact_preview").is_none() {
        debug!("Creating artifact preview window");

        create_artifact_preview_window(&app_handle);
    } else if let Some(window) = app_handle.get_webview_window("artifact_preview") {
        debug!("Showing artifact preview window");
        #[cfg(desktop)]
        {
            reposition_to_source_monitor(&app_handle, &window, &source_window);
            if window.is_minimized().unwrap_or(false) {
                window.unminimize().unwrap();
            }
            window.show().unwrap();
            window.set_focus().unwrap();
        }
    }
    Ok(())
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigNavigation {
    menu: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    sub_nav: Option<String>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    show_request_id: Option<String>,
}

#[derive(Default)]
pub struct PendingConfigNavigation(std::sync::Mutex<ConfigNavigationState>);

#[derive(Default)]
struct ConfigNavigationState {
    destination: Option<ConfigNavigation>,
    ready: Option<(String, tokio::sync::oneshot::Sender<()>)>,
}

impl ConfigNavigationState {
    fn replace(&mut self, target: Option<ConfigNavigation>) -> Option<tokio::sync::oneshot::Receiver<()>> {
        // 新的打开请求或关闭窗口会取消上一次等待。旧表单迟到的通知不能重新打开窗口。
        self.ready = None;
        self.destination = target;
        let destination = self.destination.as_mut()?;
        if !cfg!(desktop) || destination.menu != "butler-config" {
            return None;
        }
        let id = uuid::Uuid::new_v4().to_string();
        destination.show_request_id = Some(id.clone());
        let (sender, receiver) = tokio::sync::oneshot::channel();
        self.ready = Some((id, sender));
        Some(receiver)
    }

    fn confirm(&mut self, request_id: &str) {
        if self.ready.as_ref().is_some_and(|(id, _)| id == request_id) {
            if let Some((_, sender)) = self.ready.take() {
                let _ = sender.send(());
            }
        }
    }
}

#[cfg(desktop)]
#[tauri::command]
pub fn hide_config_window(window: tauri::WebviewWindow, pending: tauri::State<'_, PendingConfigNavigation>) -> Result<(), String> {
    if window.label() != "config" {
        return Err("只有设置窗口可以执行此操作".into());
    }
    window.hide().map_err(|e| format!("隐藏设置窗口失败：{e}"))?;
    pending.0.lock().unwrap().replace(None);
    Ok(())
}

#[tauri::command]
pub fn take_config_navigation(
    window: tauri::WebviewWindow,
    pending: tauri::State<'_, PendingConfigNavigation>,
) -> Result<Option<ConfigNavigation>, String> {
    if window.label() != "config" {
        return Err("只有设置窗口可以读取待处理的设置导航".into());
    }
    Ok(pending.0.lock().unwrap().destination.take())
}

#[tauri::command]
pub fn config_navigation_ready(
    window: tauri::WebviewWindow,
    pending: tauri::State<'_, PendingConfigNavigation>,
    request_id: String,
) -> Result<(), String> {
    if window.label() != "config" {
        return Err("只有设置窗口可以确认设置导航".into());
    }
    pending.0.lock().unwrap().confirm(&request_id);
    Ok(())
}

#[tauri::command]
pub async fn open_config_window(
    app_handle: AppHandle,
    source_window: tauri::WebviewWindow,
    navigation: Option<ConfigNavigation>,
) -> Result<(), String> {
    if app_handle.get_webview_window("config").is_none() {
        create_config_window_with_visibility(&app_handle, false).map_err(|e| format!("创建设置窗口失败：{e}"))?;
    }
    #[cfg(desktop)]
    let window = app_handle.get_webview_window("config").ok_or("找不到设置窗口")?;
    #[cfg(desktop)]
    reposition_to_source_monitor(&app_handle, &window, &source_window);

    let pending = app_handle.state::<PendingConfigNavigation>();
    let ready = {
        let mut state = pending.0.lock().unwrap();
        let ready = state.replace(navigation);
        if state.destination.is_some() {
            if let Err(error) = app_handle.emit_to("config", "config-navigation-pending", ()) {
                state.replace(None);
                return Err(format!("通知设置窗口读取导航失败：{error}"));
            }
        }
        ready
    };
    // 设置窗口通常已在后台显示提供商页。等总管家表单提交到 DOM 后再还原或显示窗口。
    if let Some(ready) = ready {
        match tokio::time::timeout(std::time::Duration::from_secs(10), ready).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => return Ok(()),
            Err(_) => {
                let mut state = pending.0.lock().unwrap();
                if state.ready.as_ref().is_some_and(|(_, sender)| sender.is_closed()) {
                    state.replace(None);
                }
                return Err("等待总管家设置页面加载超时".into());
            }
        }
    }
    #[cfg(desktop)]
    {
        if window.is_minimized().unwrap_or(false) {
            window.unminimize().map_err(|e| format!("还原设置窗口失败：{e}"))?;
        }
        window.show().map_err(|e| format!("显示设置窗口失败：{e}"))?;
        window.set_focus().map_err(|e| format!("聚焦设置窗口失败：{e}"))?;
    }
    Ok(())
}

#[cfg(all(test, desktop))]
mod config_navigation_tests {
    use super::*;
    use tokio::sync::oneshot::error::TryRecvError;

    fn target(menu: &str) -> ConfigNavigation {
        ConfigNavigation { menu: menu.into(), sub_nav: None, show_request_id: None }
    }

    #[test]
    fn butler_waits_for_matching_form_while_normal_opens_do_not_wait() {
        let mut state = ConfigNavigationState::default();
        assert!(state.replace(None).is_none());
        assert!(state.replace(Some(target("assistant-config"))).is_none());
        let mut first = state.replace(Some(target("butler-config"))).unwrap();
        let old = state.destination.take().unwrap().show_request_id.unwrap();
        assert_eq!(first.try_recv(), Err(TryRecvError::Empty));
        let mut second = state.replace(Some(target("butler-config"))).unwrap();
        let current = state.destination.take().unwrap().show_request_id.unwrap();
        assert_eq!(first.try_recv(), Err(TryRecvError::Closed));
        state.confirm(&old);
        assert_eq!(second.try_recv(), Err(TryRecvError::Empty));
        state.confirm(&current);
        assert_eq!(second.try_recv(), Ok(()));
        let mut closing = state.replace(Some(target("butler-config"))).unwrap();
        state.replace(None);
        assert_eq!(closing.try_recv(), Err(TryRecvError::Closed));
    }
}

#[tauri::command]
pub async fn open_chat_ui_window(
    app_handle: AppHandle,
    source_window: tauri::WebviewWindow,
) -> Result<(), String> {
    if let Some(window) = app_handle.get_webview_window("chat_ui") {
        debug!("Showing chat_ui window");
        #[cfg(desktop)]
        {
            reposition_to_source_monitor(&app_handle, &window, &source_window);
            if window.is_minimized().unwrap_or(false) {
                window.unminimize().unwrap();
            }
            // 首次显示时最大化
            if !window.is_visible().unwrap_or(false) {
                let _ = window.maximize();
            }
            window.show().unwrap();
            window.set_focus().unwrap();
            if let Some(ask_window) = app_handle.get_webview_window("ask") {
                let _ = ask_window.hide();
            }
        }
    } else {
        // 窗口不存在时创建（正常情况下不应该发生，因为启动时已预创建）
        debug!("Creating chat_ui window (fallback)");
        create_chat_ui_window(&app_handle);
        #[cfg(desktop)]
        if let Some(ask_window) = app_handle.get_webview_window("ask") {
            let _ = ask_window.hide();
        }
    }
    Ok(())
}

#[tauri::command]
// 移动端在函数开头直接返回 MOBILE_UNSUPPORTED，余下桌面逻辑里的变量只在 cfg(desktop) 块中使用
#[cfg_attr(mobile, allow(unused_variables))]
pub async fn open_butler_experiment_window(
    app_handle: AppHandle,
    source_window: tauri::WebviewWindow,
) -> Result<(), String> {
    if cfg!(mobile) {
        return Err(mobile_unsupported_error("Butler 窗口"));
    }
    if let Some(window) = app_handle.get_webview_window("butler_experiment") {
        debug!("Showing butler_experiment window");
        #[cfg(desktop)]
        {
            reposition_to_source_monitor(&app_handle, &window, &source_window);
            if window.is_minimized().unwrap_or(false) {
                window.unminimize().unwrap();
            }
            if !window.is_visible().unwrap_or(false) {
                let _ = window.maximize();
            }
            window.show().unwrap();
            window.set_focus().unwrap();
            if let Some(ask_window) = app_handle.get_webview_window("ask") {
                let _ = ask_window.hide();
            }
        }
    } else {
        debug!("Creating butler_experiment window (fallback)");
        create_butler_experiment_window(&app_handle);
        #[cfg(desktop)]
        if let Some(ask_window) = app_handle.get_webview_window("ask") {
            let _ = ask_window.hide();
        }
    }
    Ok(())
}

#[tauri::command]
// 移动端在函数开头直接返回 MOBILE_UNSUPPORTED，余下桌面逻辑里的变量只在 cfg(desktop) 块中使用
#[cfg_attr(mobile, allow(unused_variables))]
pub async fn open_plugin_window(
    app_handle: AppHandle,
    source_window: tauri::WebviewWindow,
) -> Result<(), String> {
    if cfg!(mobile) {
        return Err(mobile_unsupported_error("插件窗口"));
    }
    if app_handle.get_webview_window("plugin").is_none() {
        debug!("Creating window");

        create_plugin_window(&app_handle);
    } else if let Some(window) = app_handle.get_webview_window("plugin") {
        debug!("Showing window");
        #[cfg(desktop)]
        {
            reposition_to_source_monitor(&app_handle, &window, &source_window);
            if window.is_minimized().unwrap_or(false) {
                window.unminimize().unwrap();
            }
            window.show().unwrap();
            window.set_focus().unwrap();
        }
    }
    Ok(())
}

pub fn handle_open_ask_window(app_handle: &AppHandle) {
    use chrono::Local;
    let t_handle = std::time::Instant::now();

    if let Some(window) = app_handle.get_webview_window("ask") {
        debug!(ts=%Local::now().to_string(), "Showing ask window");
        #[cfg(desktop)]
        {
            let t_focus = std::time::Instant::now();
            if window.is_minimized().unwrap_or(false) {
                let t_unmin = std::time::Instant::now();
                window.unminimize().unwrap();
                info!(elapsed_ms=%t_unmin.elapsed().as_millis(), "ask window unminimize");
            }
            let t_show = std::time::Instant::now();
            window.show().unwrap();
            let show_ms = t_show.elapsed().as_millis();
            let t_setf = std::time::Instant::now();
            window.set_focus().unwrap();
            let focus_ms = t_setf.elapsed().as_millis();
            info!(show_ms=%show_ms, focus_ms=%focus_ms, total_ms=%t_focus.elapsed().as_millis(), "ask window show+focus timings");
        }
    } else {
        // 窗口不存在时创建（正常情况下不应该发生，因为启动时已预创建）
        info!(ts=%Local::now().to_string(), "Creating ask window (fallback)");
        let t_create = std::time::Instant::now();
        create_ask_window(app_handle);
        let dt = t_create.elapsed().as_millis();
        info!(elapsed_ms=%dt, "create_ask_window returned");
    }
    info!(elapsed_ms=%t_handle.elapsed().as_millis(), "handle_open_ask_window done");
}

// 目前仅被 macOS 的 RunEvent::Reopen 分支调用
#[allow(dead_code)]
pub fn awaken_aipp(app_handle: &AppHandle) {
    use chrono::Local;

    let butler_window = app_handle.get_webview_window("butler_experiment");
    let chat_ui_window = app_handle.get_webview_window("chat_ui");
    let ask_window = app_handle.get_webview_window("ask");

    if let Some(window) = &butler_window {
        #[cfg(desktop)]
        if window.is_visible().unwrap_or(false) {
            debug!(ts=%Local::now().to_string(), "Focusing visible butler_experiment window");
            if window.is_minimized().unwrap_or(false) {
                window.unminimize().unwrap();
            }
            window.set_focus().unwrap();
            return;
        }
    }

    // 优先检查 chat_ui 窗口是否可见
    if let Some(window) = &chat_ui_window {
        #[cfg(desktop)]
        if window.is_visible().unwrap_or(false) {
            debug!(ts=%Local::now().to_string(), "Focusing visible chat_ui window");
            if window.is_minimized().unwrap_or(false) {
                window.unminimize().unwrap();
            }
            window.set_focus().unwrap();
            return;
        }
    }

    // 其次检查 ask 窗口是否可见
    if let Some(window) = &ask_window {
        #[cfg(desktop)]
        if window.is_visible().unwrap_or(false) {
            debug!(ts=%Local::now().to_string(), "Focusing visible ask window");
            if window.is_minimized().unwrap_or(false) {
                window.unminimize().unwrap();
            }
            window.set_focus().unwrap();
            return;
        }
    }

    // 都不可见时，若仍需首次引导则优先唤起引导窗口，否则显示默认主页窗口
    #[cfg(desktop)]
    if crate::onboarding::intercept_home(app_handle) {
        return;
    }
    debug!(ts=%Local::now().to_string(), "No visible primary window, opening preferred home");
    open_default_home_window(app_handle);
}

/// 内部函数：显示配置窗口（用于托盘菜单）
pub fn open_config_window_inner(_app: &AppHandle, window: &tauri::WebviewWindow) {
    #[cfg(desktop)]
    {
        if window.is_minimized().unwrap_or(false) {
            let _ = window.unminimize();
        }
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// 内部函数：显示聊天窗口（用于托盘菜单）
pub fn open_chat_ui_window_inner(app: &AppHandle, window: &tauri::WebviewWindow) {
    #[cfg(desktop)]
    {
        if window.is_minimized().unwrap_or(false) {
            let _ = window.unminimize();
        }
        // 首次显示时最大化
        if !window.is_visible().unwrap_or(false) {
            let _ = window.maximize();
        }
        let _ = window.show();
        let _ = window.set_focus();
        // 显示聊天窗口时隐藏 Ask 窗口
        if let Some(ask_window) = app.get_webview_window("ask") {
            let _ = ask_window.hide();
        }
    }
}

pub fn open_butler_experiment_window_inner(app: &AppHandle, window: &tauri::WebviewWindow) {
    #[cfg(desktop)]
    {
        if window.is_minimized().unwrap_or(false) {
            let _ = window.unminimize();
        }
        if !window.is_visible().unwrap_or(false) {
            let _ = window.maximize();
        }
        let _ = window.show();
        let _ = window.set_focus();
        if let Some(ask_window) = app.get_webview_window("ask") {
            let _ = ask_window.hide();
        }
    }
}

// Create artifact collections window to manage saved artifacts
/// Artifact 管理窗口与单个 Artifact 窗口：关闭时隐藏而不是销毁，再次打开直接复用（与设置、定时任务窗口一致）。
/// 窗口隐藏时通知前端，单个 Artifact 窗口据此结束预览服务并清空内容。
#[cfg(desktop)]
fn hide_on_close(window: &tauri::WebviewWindow, hidden_event: &'static str) {
    use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
    use tauri::Listener;
    // 收藏窗口关闭即隐藏，不能注册会销毁此窗口的前端 onCloseRequested。
    let dirty = Arc::new(AtomicBool::new(false));
    if window.label() == "artifact" {
        let editing = dirty.clone();
        window.listen("artifact-drawio-dirty", move |event| {
            editing.store(event.payload() == "true", Ordering::Release);
        });
    }
    let window_clone = window.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            if dirty.load(Ordering::Acquire) {
                let _ = window_clone.emit_to(window_clone.label(), "artifact-drawio-close", ());
                return;
            }
            if let Err(e) = window_clone.hide() {
                warn!(label = %window_clone.label(), error = %e, "Failed to hide window on close");
            }
            let _ = window_clone.emit_to(window_clone.label(), hidden_event, ());
        }
    });
}

fn create_artifact_collections_window(app_handle: &AppHandle, visible: bool) {
    #[cfg(desktop)]
    {
        let (window_size, window_position) =
            get_window_size_and_position(app_handle, 1200.0, 800.0, &["chat_ui", "ask", "config"]);

        let builder = WebviewWindowBuilder::new(
            app_handle,
            "artifact_collections",
            WebviewUrl::App("artifacts_collections.html".into()),
        )
        .title("Artifact 合集管理")
        .inner_size(window_size.width, window_size.height)
        .resizable(true)
        .minimizable(true)
        .maximizable(true)
        .visible(visible);

        let builder = if let Some(position) = window_position {
            builder.position(position.x, position.y)
        } else {
            builder.center()
        };

        // 与主窗口统一的标题栏：前端 `WindowTopBar` 承担标题、拖动与窗口按钮
        #[cfg(target_os = "macos")]
        let builder = with_macos_overlay_titlebar(builder);
        #[cfg(target_os = "windows")]
        let builder = with_windows_custom_titlebar(builder);

        match builder.build() {
            Ok(window) => {
                info!(visible = %visible, "Artifact collections window created successfully");
                hide_on_close(&window, "artifact-collections-window-hidden");
            }
            Err(e) => {
                error!(error=%e, "Failed to create artifact collections window");
            }
        }
    }
    #[cfg(mobile)]
    {
        let _ = visible;
        let builder = WebviewWindowBuilder::new(
            app_handle,
            "artifact_collections",
            WebviewUrl::App("artifacts_collections.html".into()),
        );
        if let Err(e) = builder.build() {
            error!(error=%e, "Failed to create artifact collections window");
        }
    }
}

// Create artifact window to display a single artifact
fn create_artifact_window(app_handle: &AppHandle, title: &str, visible: bool) {
    let window_label = "artifact";

    #[cfg(desktop)]
    {
        let (window_size, window_position) = get_window_size_and_position(
            app_handle,
            1000.0,
            700.0,
            &["artifact_collections", "ask", "chat_ui"],
        );

        let builder = WebviewWindowBuilder::new(
            app_handle,
            window_label,
            WebviewUrl::App("index.html".into()),
        )
        .title(title)
        .inner_size(window_size.width, window_size.height)
        .resizable(true)
        .minimizable(true)
        .maximizable(true)
        .visible(visible);

        let builder = if let Some(position) = window_position {
            builder.position(position.x, position.y)
        } else {
            builder.center()
        };

        // 与预览窗口统一的紧凑标题栏：前端 ArtifactViewer 工具栏兼任拖动与窗口控制按钮
        #[cfg(target_os = "macos")]
        let builder = with_macos_compact_overlay_titlebar(builder);
        #[cfg(target_os = "windows")]
        let builder = with_windows_custom_titlebar(builder);

        match builder.build() {
            Ok(window) => {
                info!(label=%window_label, visible = %visible, "Artifact window created successfully");
                hide_on_close(&window, "artifact-window-hidden");
            }
            Err(e) => {
                error!(error=%e, "Failed to create artifact window");
            }
        }
    }
    #[cfg(mobile)]
    {
        let _ = (title, visible);
        let builder = WebviewWindowBuilder::new(
            app_handle,
            window_label,
            WebviewUrl::App("index.html".into()),
        );
        if let Err(e) = builder.build() {
            error!(error=%e, "Failed to create artifact window");
        }
    }
}

/// 预热 Artifact 窗口：打开 Artifact 浮层时调用，在后台创建隐藏的单个 Artifact 窗口与管理窗口。
/// 用户点开时页面已加载完毕，只需显示并推送内容；已存在的窗口不受影响。
/// 必须是 async 命令：同步命令跑在主线程上，Windows 上在主线程里创建窗口会死锁，整个应用的 IPC 随之卡住。
#[tauri::command]
pub async fn prewarm_artifact_windows(app_handle: AppHandle) -> Result<(), String> {
    if cfg!(mobile) {
        return Ok(());
    }
    if app_handle.get_webview_window("artifact").is_none() {
        debug!("Prewarming artifact window");
        create_artifact_window(&app_handle, "Artifact", false);
    }
    if app_handle.get_webview_window("artifact_collections").is_none() {
        debug!("Prewarming artifact collections window");
        create_artifact_collections_window(&app_handle, false);
    }
    Ok(())
}

/// Open artifact collections management window
#[tauri::command]
// 移动端在函数开头直接返回 MOBILE_UNSUPPORTED，余下桌面逻辑里的变量只在 cfg(desktop) 块中使用
#[cfg_attr(mobile, allow(unused_variables))]
pub async fn open_artifact_collections_window(
    app_handle: AppHandle,
    source_window: tauri::WebviewWindow,
) -> Result<(), String> {
    if cfg!(mobile) {
        return Err(mobile_unsupported_error("Artifact 合集窗口"));
    }
    if app_handle.get_webview_window("artifact_collections").is_none() {
        debug!("Creating artifact collections window");
        create_artifact_collections_window(&app_handle, true);
    } else if let Some(window) = app_handle.get_webview_window("artifact_collections") {
        debug!("Showing artifact collections window");
        #[cfg(desktop)]
        {
            reposition_to_source_monitor(&app_handle, &window, &source_window);
            if window.is_minimized().unwrap_or(false) {
                window.unminimize().unwrap();
            }
            window.show().unwrap();
            window.set_focus().unwrap();
        }
    }
    Ok(())
}

/// Open artifact window to display a single artifact
// 移动端在函数开头直接返回 MOBILE_UNSUPPORTED，余下桌面逻辑里的变量只在 cfg(desktop) 块中使用
#[cfg_attr(mobile, allow(unused_variables))]
pub async fn open_artifact_window(
    app_handle: AppHandle,
    artifact: ArtifactCollection,
) -> Result<(), String> {
    if cfg!(mobile) {
        return Err(mobile_unsupported_error("Artifact 窗口"));
    }
    let window_label = "artifact";
    if app_handle.get_webview_window(&window_label).is_none() {
        debug!(label=%window_label, "Creating artifact window");
        create_artifact_window(&app_handle, &artifact.name, true);
    } else if let Some(window) = app_handle.get_webview_window(&window_label) {
        debug!(label=%window_label, "Showing artifact window");
        #[cfg(desktop)]
        {
            let _ = window.set_title(&artifact.name);
            if window.is_minimized().unwrap_or(false) {
                window.unminimize().unwrap();
            }
            window.show().unwrap();
            window.set_focus().unwrap();
        }
    }
    Ok(())
}

// Create schedule window with visibility control
pub fn create_schedule_window_hidden(app_handle: &AppHandle) {
    create_schedule_window_with_visibility(app_handle, false);
}

fn create_schedule_window_with_visibility(app_handle: &AppHandle, visible: bool) {
    #[cfg(desktop)]
    {
        let (window_size, window_position) =
            get_window_size_and_position(app_handle, 1200.0, 800.0, &["chat_ui", "ask", "config"]);

        let mut builder =
            WebviewWindowBuilder::new(app_handle, "schedule", WebviewUrl::App("index.html".into()))
                .title("定时任务")
                .inner_size(window_size.width, window_size.height)
                .resizable(true)
                .minimizable(true)
                .maximizable(true)
                .visible(visible)
                .decorations(true);

        if let Some(position) = window_position {
            builder = builder.position(position.x, position.y);
        } else {
            builder = builder.center();
        }

        // 与主窗口统一的标题栏：前端 `WindowTopBar` 承担标题、拖动与窗口按钮
        #[cfg(target_os = "macos")]
        let builder = with_macos_overlay_titlebar(builder);
        #[cfg(target_os = "windows")]
        let builder = with_windows_custom_titlebar(builder);

        match builder.build() {
            Ok(window) => {
                info!(visible=%visible, "Schedule window created successfully");
                let window_clone = window.clone();
                let app_handle_clone = app_handle.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        window_clone.hide().unwrap();
                        // 发送窗口隐藏事件，让前端重置状态
                        let _ = app_handle_clone.emit_to("schedule", "schedule-window-hidden", ());
                    }
                });
            }
            Err(e) => {
                error!(error=%e, "Failed to create schedule window");
            }
        }
    }
    #[cfg(mobile)]
    {
        let builder =
            WebviewWindowBuilder::new(app_handle, "schedule", WebviewUrl::App("index.html".into()));
        if let Err(e) = builder.build() {
            error!(error=%e, "Failed to create schedule window");
        }
    }
}

/// Open schedule window
#[tauri::command]
// 移动端在函数开头直接返回 MOBILE_UNSUPPORTED，余下桌面逻辑里的变量只在 cfg(desktop) 块中使用
#[cfg_attr(mobile, allow(unused_variables))]
pub async fn open_schedule_window(
    app_handle: AppHandle,
    source_window: tauri::WebviewWindow,
) -> Result<(), String> {
    if cfg!(mobile) {
        return Err(mobile_unsupported_error("定时任务窗口"));
    }
    if let Some(window) = app_handle.get_webview_window("schedule") {
        debug!("Showing schedule window");
        #[cfg(desktop)]
        {
            reposition_to_source_monitor(&app_handle, &window, &source_window);
            if window.is_minimized().unwrap_or(false) {
                window.unminimize().unwrap();
            }
            window.show().unwrap();
            window.set_focus().unwrap();
        }
    } else {
        debug!("Creating schedule window");
        create_schedule_window_with_visibility(&app_handle, true);
    }
    Ok(())
}

// Create sidebar window for chat sidebar in a separate window
fn create_sidebar_window(app_handle: &AppHandle) {
    #[cfg(desktop)]
    {
        let (window_size, window_position) =
            get_window_size_and_position(app_handle, 900.0, 700.0, &["chat_ui", "ask"]);

        let mut builder =
            WebviewWindowBuilder::new(app_handle, "sidebar", WebviewUrl::App("index.html".into()))
                .on_download(|webview, event| {
                    let download_path =
                        webview.app_handle().path().download_dir().unwrap_or_default();

                    match event {
                        DownloadEvent::Requested { url, destination } => {
                            debug!(
                                "downloading {} to {}",
                                url,
                                download_path.clone().to_string_lossy()
                            );
                            *destination = download_path.join(&mut *destination);
                        }
                        DownloadEvent::Finished { url, path, success } => {
                            debug!("downloaded {} to {:?}, success: {}", url, path, success);
                            if success {
                                let title = "下载完成";
                                let body = format!("文件已保存到：{:?}", download_path);
                                if let Err(e) = webview
                                    .app_handle()
                                    .notification()
                                    .builder()
                                    .title(title)
                                    .body(&body)
                                    .show()
                                {
                                    warn!(error = %e, "failed to show download notification");
                                }
                            }
                        }
                        _ => {}
                    }
                    true
                })
                .title("详情 - Aipp")
                .inner_size(window_size.width, window_size.height)
                .resizable(true)
                .minimizable(true)
                .maximizable(true)
                .decorations(true);

        if let Some(position) = window_position {
            builder = builder.position(position.x, position.y);
        } else {
            builder = builder.center();
        }

        #[cfg(not(target_os = "macos"))]
        let builder = builder.transparent(false);

        match builder.build() {
            Ok(window) => {
                info!("Sidebar window created successfully");
                let window_clone = window.clone();
                let app_handle_clone = app_handle.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        window_clone.hide().unwrap();
                        // 广播窗口关闭事件
                        let _ = app_handle_clone.emit("sidebar-window-closed", ());
                    }
                });
                // 广播窗口打开事件
                let _ = app_handle.emit("sidebar-window-opened", ());
            }
            Err(e) => {
                error!(error=%e, "Failed to create sidebar window");
            }
        }
    }
    #[cfg(mobile)]
    {
        let builder =
            WebviewWindowBuilder::new(app_handle, "sidebar", WebviewUrl::App("index.html".into()));
        if let Err(e) = builder.build() {
            error!(error=%e, "Failed to create sidebar window");
        }
    }
}

/// Open sidebar window
#[tauri::command]
// 移动端在函数开头直接返回 MOBILE_UNSUPPORTED，余下桌面逻辑里的变量只在 cfg(desktop) 块中使用
#[cfg_attr(mobile, allow(unused_variables))]
pub async fn open_sidebar_window(
    app_handle: AppHandle,
    source_window: tauri::WebviewWindow,
) -> Result<(), String> {
    if cfg!(mobile) {
        return Err(mobile_unsupported_error("Sidebar 窗口"));
    }
    if let Some(window) = app_handle.get_webview_window("sidebar") {
        debug!("Showing sidebar window");
        #[cfg(desktop)]
        {
            reposition_to_source_monitor(&app_handle, &window, &source_window);
            if window.is_minimized().unwrap_or(false) {
                window.unminimize().unwrap();
            }
            window.show().unwrap();
            window.set_focus().unwrap();
            // 广播窗口打开事件
            let _ = app_handle.emit("sidebar-window-opened", ());
        }
    } else {
        debug!("Creating sidebar window");
        create_sidebar_window(&app_handle);
    }
    Ok(())
}

/// Close sidebar window
#[tauri::command]
pub async fn close_sidebar_window(app_handle: AppHandle) -> Result<(), String> {
    if let Some(window) = app_handle.get_webview_window("sidebar") {
        debug!("Hiding sidebar window");
        #[cfg(desktop)]
        {
            window.hide().unwrap();
            // 广播窗口关闭事件
            let _ = app_handle.emit("sidebar-window-closed", ());
        }
    }
    Ok(())
}
