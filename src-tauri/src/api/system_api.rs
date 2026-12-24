use base64::Engine;
use serde::Serialize;
use std::cmp::Ord;
use std::collections::HashMap;
use tauri::{Emitter, Manager, State};

use crate::scheduler::SchedulerState;
use crate::template_engine::{build_template_engine, BangType};
use crate::AppState;
use crate::FeatureConfigState;

use crate::db::system_db::{FeatureConfig, SystemDatabase};

/// 移动端不支持功能的统一错误前缀，前端可据此识别并给出一致提示
// 注意：仅在 cfg(mobile) / 非桌面端的代码路径中使用，桌面端编译会报 dead_code，故保留并豁免。
#[allow(dead_code)]
pub const MOBILE_UNSUPPORTED_PREFIX: &str = "MOBILE_UNSUPPORTED";

/// 生成统一的"移动端不支持"错误信息
#[allow(dead_code)]
pub fn mobile_unsupported_error(feature: &str) -> String {
    format!("{MOBILE_UNSUPPORTED_PREFIX}: {feature} 不支持移动平台")
}

#[derive(Serialize)]
pub struct ExperimentalSummaryTaskStatus {
    pub mcp_progress: Option<crate::mcp::summarizer::MCPSummaryProgressPayload>,
    pub mcp_running: bool,
    pub conversation_running: bool,
    pub conversation_running_count: usize,
}

#[derive(Serialize)]
pub struct SummaryTriggerResult {
    pub started: bool,
    pub already_running: bool,
    pub message: String,
}

#[tauri::command]
pub async fn get_all_feature_config(
    app_handle: tauri::AppHandle,
    state: State<'_, FeatureConfigState>,
) -> Result<Vec<FeatureConfig>, String> {
    let mut configs = state.configs.lock().await.clone();
    let path = crate::db::get_db_path(&app_handle, "assistant.db")?;
    let db = rusqlite::Connection::open(path).map_err(|e| e.to_string())?;
    let mut foreign_keys = db
        .prepare("SELECT key FROM assistant_appearance_foreign_legacy")
        .map_err(|e| e.to_string())?;
    let foreign = foreign_keys
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<std::collections::HashSet<_>>>()
        .map_err(|e| e.to_string())?;
    configs.retain(|c| c.feature_code != "butler_appearance" || !foreign.contains(&c.key));
    let mut query = db.prepare("SELECT a.id,a.created_time,p.value FROM assistant a LEFT JOIN assistant_appearance p ON p.assistant_id=a.id")
        .map_err(|e| format!("读取助手形象失败: {e}"))?;
    let mut rows = query.query([]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let id: i64 = row.get(0).map_err(|e| e.to_string())?;
        let created: Option<String> = row.get(1).map_err(|e| e.to_string())?;
        let value: Option<String> = row.get(2).map_err(|e| e.to_string())?;
        let key = format!("butler_appearance_{id}");
        if let Some(value) = value {
            configs.retain(|c| c.feature_code != "butler_appearance" || c.key != key);
            configs.push(FeatureConfig {
                id: None,
                feature_code: "butler_appearance".into(),
                key,
                value,
                data_type: "string".into(),
                description: None,
            });
        }
        let seed = created
            .unwrap_or_default()
            .bytes()
            .fold(0u32, |hash, byte| {
                hash.wrapping_mul(31).wrapping_add(byte as u32)
            });
        configs.push(FeatureConfig {
            id: None,
            feature_code: "butler_appearance".into(),
            key: format!("palette_{id}"),
            value: seed.to_string(),
            data_type: "string".into(),
            description: None,
        });
    }
    Ok(configs)
}

// Several settings pages own different keys in the same group. A save from
// one page must leave the other pages' values and sync identities intact.
pub(crate) fn persist_feature_settings(
    db: &mut SystemDatabase,
    feature_code: &str,
    changes: HashMap<String, String>,
    partial: bool,
) -> Result<HashMap<String, String>, String> {
    persist_feature_settings_and_reset(db, feature_code, changes, partial, None)
}

fn persist_feature_settings_and_reset(
    db: &mut SystemDatabase,
    feature_code: &str,
    mut changes: HashMap<String, String>,
    partial: bool,
    reset_from: Option<i64>,
) -> Result<HashMap<String, String>, String> {
    let tx = db.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    if feature_code == "experimental" {
        if let Some(expected) = changes.remove("expected_feishu_app_id") {
            use rusqlite::OptionalExtension;
            let current = tx.query_row("SELECT value FROM feature_config WHERE feature_code=?1 AND key='butler_feishu_app_id'",
                [feature_code], |row| row.get::<_, String>(0)).optional().map_err(|e| e.to_string())?.unwrap_or_default();
            if current != expected { return Err("飞书应用已更换，请核对新应用的接入范围后再保存。".into()); }
        }
    }
    let workspace_keys = [
        "butler_experiment_enabled", "butler_main_workspace_path",
        "butler_main_workspace_description", "butler_trusted_workspaces",
    ];
    let edits_workspace = workspace_keys.iter().any(|key| changes.contains_key(*key));
    if feature_code == "experimental" && (!partial || edits_workspace) {
        use rusqlite::OptionalExtension;
        if partial {
            for key in workspace_keys {
                if changes.contains_key(key) { continue; }
                if let Some(value) = tx.query_row(
                    "SELECT value FROM feature_config WHERE feature_code = ?1 AND key = ?2",
                    (feature_code, key), |row| row.get::<_, String>(0),
                ).optional().map_err(|e| e.to_string())? {
                    changes.insert(key.to_string(), value);
                }
            }
        }
        changes = crate::api::butler_api::normalize_butler_experimental_config(&changes)?;
    }
    if !partial {
        tx.execute("DELETE FROM feature_config WHERE feature_code = ?1", [feature_code])
            .map_err(|e| e.to_string())?;
    }
    for (key, value) in &changes {
        tx.execute(
            "INSERT INTO feature_config (feature_code, key, value, data_type, description)
             VALUES (?1, ?2, ?3, 'string', '')
             ON CONFLICT(feature_code, key) DO UPDATE SET value = excluded.value",
            (feature_code, key, value),
        ).map_err(|e| e.to_string())?;
    }
    if let Some(id) = reset_from {
        tx.execute("INSERT INTO system_config(key,value) VALUES('butler_channel_reset_from',?1)
            ON CONFLICT(key) DO UPDATE SET value=excluded.value", [id.to_string()]).map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(changes)
}

#[tauri::command]
pub async fn save_feature_config(
    app_handle: tauri::AppHandle,
    state: State<'_, FeatureConfigState>,
    feature_code: String,
    config: HashMap<String, String>,
    partial: Option<bool>,
) -> Result<(), String> {
    if feature_code == "butler_appearance" {
        let system = SystemDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        {
            let path = crate::db::get_db_path(&app_handle, "assistant.db")?;
            let db = rusqlite::Connection::open(path).map_err(|e| e.to_string())?;
            let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
            for (key, value) in &config {
                if key == "butler_appearance_chief" {
                    system.conn.execute("INSERT INTO feature_config(feature_code,key,value,data_type,description) VALUES('butler_appearance',?1,?2,'string','')
                        ON CONFLICT(feature_code,key) DO UPDATE SET value=excluded.value", rusqlite::params![key,value]).map_err(|e|e.to_string())?;
                } else {
                    let id = key
                        .strip_prefix("butler_appearance_")
                        .and_then(|v| v.parse::<i64>().ok())
                        .ok_or("助手形象缺少有效的助手编号")?;
                    let changed = tx.execute("INSERT INTO assistant_appearance(assistant_id,value) SELECT id,?2 FROM assistant WHERE id=?1
                        ON CONFLICT(assistant_id) DO UPDATE SET value=excluded.value", rusqlite::params![id,value]).map_err(|e|e.to_string())?;
                    if changed == 0 {
                        return Err(format!("助手 {id} 已不存在"));
                    }
                }
            }
            tx.commit().map_err(|e| e.to_string())?;
        }
        if config.contains_key("butler_appearance_chief") {
            let mut configs = state.configs.lock().await;
            configs.retain(|c| {
                !(c.feature_code == feature_code && c.key == "butler_appearance_chief")
            });
            let chief = system
                .get_feature_config(&feature_code, "butler_appearance_chief")
                .map_err(|e| e.to_string())?
                .ok_or("总管家形象保存后缺失")?;
            state
                .config_feature_map
                .lock()
                .await
                .entry(feature_code)
                .or_default()
                .insert(chief.key.clone(), chief.clone());
            configs.push(chief);
        }
        app_handle
            .emit("feature_config_changed", ())
            .map_err(|e| e.to_string())?;
        crate::sync::schedule_sync_after_local_change(&app_handle);
        return Ok(());
    }
    let mut configs = state.configs.lock().await;
    let mut config_feature_map = state.config_feature_map.lock().await;
    let partial = partial.unwrap_or(false);
    let mut db = SystemDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let mut reset_from = None;
    if let Some(next) = config.get("butler_model_id").filter(|_| feature_code == "experimental") {
        let previous = config_feature_map.get("experimental").and_then(|g| g.get("butler_model_id"))
            .map(|v| v.value.as_str()).unwrap_or("");
        if !previous.is_empty() && previous != next {
            let llm = crate::db::llm_db::LLMDatabase::new(&app_handle).map_err(|e| e.to_string())?;
            if crate::api::butler_api::butler_channel_changed(&llm, previous, next)? {
                reset_from = crate::api::butler_api::active_butler_main_conversation_id(&app_handle)?;
            }
        }
    }
    let config = persist_feature_settings_and_reset(&mut db, &feature_code, config, partial, reset_from)?;

    let model_key = "mcp_summarizer_model_id";
    let explicit_summary_model_changed = feature_code == "experimental"
        && config.get(model_key).is_some_and(|model| {
            !model.trim().is_empty()
                && config_feature_map
                    .get(&feature_code)
                    .and_then(|old| old.get(model_key))
                    .is_none_or(|old| old.value != *model)
        });
    let default_light_changed = feature_code == "conversation_summary"
        && config
            .get(crate::api::ai::config::DEFAULT_LIGHT_MODEL_KEY)
            .is_some_and(|model| {
                !model.trim().is_empty()
                    && config_feature_map
                        .get(&feature_code)
                        .and_then(|old| old.get(crate::api::ai::config::DEFAULT_LIGHT_MODEL_KEY))
                        .is_none_or(|old| old.value != *model)
            })
        && config_feature_map
            .get("experimental")
            .and_then(|exp| exp.get(model_key))
            .is_none_or(|v| v.value.trim().is_empty());
    let summary_model_changed = explicit_summary_model_changed || default_light_changed;

    // 删除旧的配置
    configs.retain(|c| c.feature_code != feature_code || (partial && !config.contains_key(&c.key)));
    if !partial {
        config_feature_map.remove(&feature_code);
    }

    // 添加新的配置
    for (key, value) in config.iter() {
        let new_config = FeatureConfig {
            id: None,
            feature_code: feature_code.clone(),
            key: key.clone(),
            value: value.clone(),
            data_type: "string".to_string(),
            description: Some("".to_string()),
        };
        configs.push(new_config.clone());
        config_feature_map
            .entry(feature_code.clone())
            .or_insert(HashMap::new())
            .insert(key.clone(), new_config);
    }
    let butler_enabled = feature_code == "experimental" && config_feature_map.get("experimental")
        .and_then(|g| g.get("butler_experiment_enabled")).is_some_and(|v| matches!(v.value.as_str(),"1" | "true"));
    drop(config_feature_map);
    drop(configs);
    if butler_enabled {
        crate::api::butler_api::finish_pending_channel_change(&app_handle).await?;
    }
    if summary_model_changed {
        crate::mcp::summarizer::trigger_pending_mcp_catalog_summary_generation(app_handle.clone());
    }
    // 如果更新的是快捷键配置，则尝试重新注册全局快捷键（异步，避免阻塞 runtime）
    #[cfg(desktop)]
    if feature_code == "shortcuts" {
        let app = app_handle.clone();
        tauri::async_runtime::spawn(async move {
            crate::reconfigure_global_shortcuts_async(&app).await;
        });
    }

    // 发出配置变更事件，通知所有窗口重新加载配置
    let _ = app_handle.emit("feature_config_changed", ());

    if feature_code == "experimental" {
        crate::sync::webhooks::configuration_changed(&app_handle, butler_enabled);
        crate::feishu::refresh_runtime_async(&app_handle);
    }

    crate::sync::schedule_sync_after_local_change(&app_handle);

    Ok(())
}

#[tauri::command]
pub async fn save_butler_feishu_secret(
    app_handle: tauri::AppHandle,
    app_secret: String,
) -> Result<(), String> {
    crate::feishu::save_feishu_secret(&app_handle, &app_secret)?;
    crate::feishu::refresh_runtime_async(&app_handle);
    Ok(())
}

#[tauri::command]
pub async fn clear_butler_feishu_secret(app_handle: tauri::AppHandle) -> Result<(), String> {
    crate::feishu::clear_feishu_secret(&app_handle)?;
    crate::feishu::refresh_runtime_async(&app_handle);
    Ok(())
}

#[tauri::command]
pub async fn get_butler_feishu_runtime_status(
    app_handle: tauri::AppHandle,
) -> Result<crate::feishu::FeishuRuntimeStatus, String> {
    crate::feishu::get_runtime_status(&app_handle).await
}

#[tauri::command]
pub async fn refresh_butler_feishu_runtime_command(
    app_handle: tauri::AppHandle,
) -> Result<crate::feishu::FeishuRuntimeStatus, String> {
    crate::feishu::refresh_runtime(&app_handle).await
}

#[tauri::command]
pub async fn get_experimental_summary_task_status(
    app_handle: tauri::AppHandle,
    scheduler_state: State<'_, SchedulerState>,
) -> Result<ExperimentalSummaryTaskStatus, String> {
    let conversation_running_count =
        crate::scheduler::get_conversation_summary_running_count(&scheduler_state).await;
    Ok(ExperimentalSummaryTaskStatus {
        mcp_progress: crate::mcp::summarizer::last_progress(&app_handle)?,
        mcp_running: crate::mcp::summarizer::is_mcp_summary_running(),
        conversation_running: conversation_running_count > 0,
        conversation_running_count,
    })
}

#[tauri::command]
pub async fn trigger_mcp_summary_generation(
    app_handle: tauri::AppHandle,
    model: Option<String>,
) -> Result<SummaryTriggerResult, String> {
    let started = crate::mcp::summarizer::start_mcp_summary_generation(app_handle, model).await?;
    Ok(if started {
        SummaryTriggerResult {
            started: true,
            already_running: false,
            message: "MCP 总结任务已在后台启动".to_string(),
        }
    } else {
        SummaryTriggerResult {
            started: false,
            already_running: true,
            message: "MCP 总结任务正在进行中".to_string(),
        }
    })
}

#[tauri::command]
pub async fn trigger_conversation_summary_generation(
    app_handle: tauri::AppHandle,
    scheduler_state: State<'_, SchedulerState>,
) -> Result<SummaryTriggerResult, String> {
    let running_count =
        crate::scheduler::get_conversation_summary_running_count(&scheduler_state).await;
    if running_count > 0 {
        return Ok(SummaryTriggerResult {
            started: false,
            already_running: true,
            message: format!("已有 {} 个对话总结任务正在进行中", running_count),
        });
    }

    crate::scheduler::run_conversation_summary_now(&app_handle, &scheduler_state)
        .await
        .map_err(|e| e.to_string())?;

    let started_count =
        crate::scheduler::get_conversation_summary_running_count(&scheduler_state).await;
    Ok(if started_count > 0 {
        SummaryTriggerResult {
            started: true,
            already_running: false,
            message: format!("已在后台启动 {} 个对话总结任务", started_count),
        }
    } else {
        SummaryTriggerResult {
            started: false,
            already_running: false,
            message: "当前没有需要立即处理的对话总结任务".to_string(),
        }
    })
}

#[tauri::command]
pub async fn debug_resend_message_to_feishu(
    app_handle: tauri::AppHandle,
    message_id: i64,
) -> Result<crate::feishu::FeishuDebugSendResult, String> {
    crate::feishu::resend_message_to_feishu_for_debug(&app_handle, message_id).await
}

#[tauri::command]
pub async fn conversation_has_feishu_target(
    app_handle: tauri::AppHandle,
    conversation_id: i64,
) -> Result<bool, String> {
    crate::feishu::conversation_has_feishu_target(&app_handle, conversation_id)
}

#[tauri::command]
pub async fn open_data_folder(app: tauri::AppHandle) -> Result<(), String> {
    // 移动端没有系统文件管理器可调起（open::that 会尝试 exec 进程并 EACCES）
    if cfg!(mobile) {
        let _ = &app;
        return Err(mobile_unsupported_error("打开数据文件夹"));
    }
    let app_dir = app.path().app_data_dir().unwrap();
    let db_path = crate::sync::profiles::directory(&app_dir)?;
    if let Err(e) = open::that(db_path) {
        return Err(format!("无法打开数据文件夹: {}", e));
    }
    Ok(())
}

#[tauri::command]
pub async fn get_bang_list(
    app_handle: tauri::AppHandle,
) -> Result<Vec<(String, String, String, BangType)>, String> {
    let engine = build_template_engine(&app_handle)?;
    let mut list = vec![];
    for bang in engine.get_commands().iter() {
        list.push((
            bang.name.clone(),
            bang.complete.clone(),
            bang.description.clone(),
            bang.bang_type.clone(),
        ));
    }
    list.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(list)
}
#[tauri::command]
pub async fn get_selected_text_api(state: tauri::State<'_, AppState>) -> Result<String, String> {
    let selected_text = state.selected_text.lock().await;
    Ok(selected_text.clone())
}

#[tauri::command]
pub async fn set_shortcut_recording(
    state: tauri::State<'_, AppState>,
    active: bool,
) -> Result<(), String> {
    let mut flag = state.recording_shortcut.lock().await;
    *flag = active;
    Ok(())
}

#[tauri::command]
pub async fn suspend_global_shortcut(app: tauri::AppHandle) -> Result<(), String> {
    #[cfg(desktop)]
    {
        use tauri_plugin_global_shortcut::GlobalShortcutExt;
        if let Err(e) = app.global_shortcut().unregister_all() {
            return Err(format!("无法暂停全局快捷键: {}", e));
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn resume_global_shortcut(app: tauri::AppHandle) -> Result<(), String> {
    #[cfg(desktop)]
    {
        crate::reconfigure_global_shortcuts_async(&app).await;
    }
    Ok(())
}

/// 复制图片到剪贴板
/// image_data: base64 编码的图片数据（可以包含或不包含 data:image/xxx;base64, 前缀）
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
pub async fn copy_image_to_clipboard(
    window: tauri::WebviewWindow,
    image_data: String,
) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let owner_hwnd = window.hwnd().ok().map(|hwnd| hwnd.0 as isize).unwrap_or(0);
    #[cfg(not(target_os = "windows"))]
    let _ = &window;

    tokio::task::spawn_blocking(move || {
        // 移除 data URL 前缀（如果存在）
        let base64_data = if image_data.contains(',') {
            image_data.rsplit(',').next().unwrap_or(&image_data)
        } else {
            &image_data
        };

        // 解码 base64
        let image_bytes = base64::engine::general_purpose::STANDARD
            .decode(base64_data)
            .map_err(|e| format!("Failed to decode base64: {}", e))?;

        // 使用 image crate 解码图片
        let img = image::load_from_memory(&image_bytes)
            .map_err(|e| format!("Failed to load image: {}", e))?;

        let rgba = img.to_rgba8();
        let (width, height) = rgba.dimensions();
        let rgba_raw = rgba.into_raw();

        #[cfg(target_os = "windows")]
        {
            copy_image_to_clipboard_windows(owner_hwnd, &image_bytes, width, height, &rgba_raw)
        }

        #[cfg(not(target_os = "windows"))]
        {
            copy_image_to_clipboard_arboard(width, height, rgba_raw)
        }
    })
    .await
    .map_err(|e| format!("Clipboard task failed: {}", e))?
}

#[cfg(all(not(any(target_os = "android", target_os = "ios")), not(target_os = "windows")))]
fn copy_image_to_clipboard_arboard(
    width: u32,
    height: u32,
    rgba_raw: Vec<u8>,
) -> Result<(), String> {
    let mut last_error = String::new();
    for attempt in 0..5 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(25 * attempt));
        }
        match arboard::Clipboard::new().and_then(|mut clipboard| {
            clipboard.set_image(arboard::ImageData {
                width: width as usize,
                height: height as usize,
                bytes: std::borrow::Cow::Borrowed(&rgba_raw),
            })
        }) {
            Ok(()) => return Ok(()),
            Err(e) => last_error = format!("Failed to copy image to clipboard: {}", e),
        }
    }
    Err(last_error)
}

#[cfg(target_os = "windows")]
fn build_cf_dib_bytes(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    const BITMAPINFOHEADER_SIZE: usize = 40;
    let pixel_bytes = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "Image dimensions overflow DIB buffer".to_string())?;
    if rgba.len() < pixel_bytes {
        return Err("Invalid RGBA image buffer length".to_string());
    }

    let mut dib = Vec::with_capacity(BITMAPINFOHEADER_SIZE + pixel_bytes);
    dib.extend_from_slice(&(BITMAPINFOHEADER_SIZE as u32).to_le_bytes()); // biSize
    dib.extend_from_slice(&(width as i32).to_le_bytes()); // biWidth
    dib.extend_from_slice(&(height as i32).to_le_bytes()); // biHeight (positive = bottom-up)
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    dib.extend_from_slice(&(pixel_bytes as u32).to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    dib.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    let row_stride = (width as usize) * 4;
    for y in (0..height as usize).rev() {
        let row = &rgba[y * row_stride..(y + 1) * row_stride];
        for px in row.chunks_exact(4) {
            dib.push(px[2]); // B
            dib.push(px[1]); // G
            dib.push(px[0]); // R
            dib.push(px[3]); // A
        }
    }

    Ok(dib)
}

#[cfg(target_os = "windows")]
fn copy_image_to_clipboard_windows(
    owner_hwnd: isize,
    png_bytes: &[u8],
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<(), String> {
    use std::ffi::c_void;

    const GMEM_MOVEABLE: u32 = 0x0002;
    const CF_DIB: u32 = 8;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenClipboard(h_wnd_new_owner: *mut c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(u_format: u32, h_mem: *mut c_void) -> *mut c_void;
        fn RegisterClipboardFormatW(lpsz_format: *const u16) -> u32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> *mut c_void;
        fn GlobalLock(h_mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(h_mem: *mut c_void) -> i32;
        fn GlobalFree(h_mem: *mut c_void) -> *mut c_void;
    }

    struct ClipboardGuard;
    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    unsafe fn set_global_clipboard_format(format: u32, data: &[u8]) -> Result<(), std::io::Error> {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, data.len());
        if hmem.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let err = std::io::Error::last_os_error();
            GlobalFree(hmem);
            return Err(err);
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
        GlobalUnlock(hmem);

        let result = SetClipboardData(format, hmem);
        if result.is_null() {
            let err = std::io::Error::last_os_error();
            GlobalFree(hmem);
            return Err(err);
        }
        // On success, Windows owns `hmem` and must not be freed by us.
        Ok(())
    }

    let dib_bytes = build_cf_dib_bytes(width, height, rgba)?;
    let is_png = png_bytes.starts_with(b"\x89PNG\r\n\x1a\n");
    let png_format_name: [u16; 4] = [b'P' as u16, b'N' as u16, b'G' as u16, 0];
    let cf_png = unsafe { RegisterClipboardFormatW(png_format_name.as_ptr()) };
    let hwnd_ptr = owner_hwnd as *mut c_void;

    let mut last_error = String::new();
    for attempt in 0..8 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(25 * attempt));
        }

        // Wait briefly if another application (e.g. foreground paste) momentarily holds the clipboard.
        let mut opened = false;
        for _ in 0..12 {
            if unsafe { OpenClipboard(hwnd_ptr) } != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if !opened {
            last_error = format!(
                "Failed to open clipboard: {}",
                std::io::Error::last_os_error()
            );
            continue;
        }

        let _guard = ClipboardGuard;

        if unsafe { EmptyClipboard() } == 0 {
            last_error = format!(
                "Failed to empty clipboard: {}",
                std::io::Error::last_os_error()
            );
            continue;
        }

        if let Err(err) = unsafe { set_global_clipboard_format(CF_DIB, &dib_bytes) } {
            last_error = format!("Failed to set CF_DIB clipboard data: {}", err);
            continue;
        }

        // Also offer lossless PNG format when source bytes are PNG (best-effort; CF_DIB is already set).
        if is_png && cf_png != 0 {
            let _ = unsafe { set_global_clipboard_format(cf_png, png_bytes) };
        }

        return Ok(());
    }

    Err(format!("Failed to copy image to clipboard: {}", last_error))
}

/// 复制图片到剪贴板 - 移动端不支持
#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
pub async fn copy_image_to_clipboard(_image_data: String) -> Result<(), String> {
    Err(mobile_unsupported_error("剪贴板图片复制"))
}

/// 获取当前运行平台
///
/// 返回 "windows" / "macos" / "linux" / "android" / "ios"，
/// 用于前端区分"移动平台"与"窄屏布局"（窄屏判断见前端 useIsMobile）。
#[tauri::command]
pub async fn get_platform() -> Result<String, String> {
    // 桌面调试用：允许用环境变量强制平台，便于验证移动能力门禁与单 WebView 壳（不改变编译期 cfg）。
    // 仅 debug 构建生效，release 包不受环境变量影响
    if cfg!(debug_assertions) {
        if let Ok(forced) = std::env::var("AIPP_FORCE_PLATFORM") {
            let forced = forced.trim().to_ascii_lowercase();
            if matches!(
                forced.as_str(),
                "android" | "ios" | "windows" | "macos" | "linux" | "unknown"
            ) {
                return Ok(forced);
            }
        }
    }

    let platform = if cfg!(target_os = "android") {
        "android"
    } else if cfg!(target_os = "ios") {
        "ios"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "unknown"
    };
    Ok(platform.to_string())
}

/// 获取开机自启动状态
#[tauri::command]
pub async fn get_autostart_state(app: tauri::AppHandle) -> Result<bool, String> {
    #[cfg(desktop)]
    {
        use tauri_plugin_autostart::ManagerExt;
        let autostart_manager = app.autolaunch();
        let enabled = autostart_manager.is_enabled().map_err(|e| e.to_string())?;
        tracing::info!("get_autostart_state: enabled={}, bundle_id=com.aipp.app", enabled);
        Ok(enabled)
    }
    #[cfg(mobile)]
    {
        Ok(false)
    }
}

/// 设置开机自启动
#[tauri::command]
pub async fn set_autostart(app: tauri::AppHandle, enabled: bool) -> Result<(), String> {
    #[cfg(desktop)]
    {
        use tauri_plugin_autostart::ManagerExt;
        let autostart_manager = app.autolaunch();
        tracing::info!(
            "set_autostart: enabled={}, bundle_id=com.aipp.app, action={}",
            enabled,
            if enabled { "enable" } else { "disable" }
        );
        if enabled {
            autostart_manager.enable().map_err(|e| {
                tracing::error!("set_autostart: enable failed, error={}", e);
                e.to_string()
            })?;
            tracing::info!("set_autostart: enable succeeded");
        } else {
            autostart_manager.disable().map_err(|e| {
                tracing::error!("set_autostart: disable failed, error={}", e);
                e.to_string()
            })?;
            tracing::info!("set_autostart: disable succeeded");
        }
        Ok(())
    }
    #[cfg(mobile)]
    {
        Err(mobile_unsupported_error("开机自启动"))
    }
}

/// 打开图片（支持 base64 和 URL）
/// 对于 base64 图片，会保存到临时文件后用系统默认应用打开
/// 对于 URL，直接用系统默认应用打开
/// conversation_id 和 message_id 用于生成固定的文件名，避免重复创建临时文件
#[tauri::command]
pub async fn open_image(
    image_data: String,
    conversation_id: Option<String>,
    message_id: Option<String>,
) -> Result<(), String> {
    // 如果是 base64 图片，保存到临时文件
    if image_data.starts_with("data:") {
        // 解析 MIME 类型
        let mime_type = image_data
            .strip_prefix("data:")
            .and_then(|s| s.split(';').next())
            .unwrap_or("image/png");

        // 确定文件扩展名
        let ext = match mime_type {
            "image/png" => "png",
            "image/jpeg" | "image/jpg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            "image/svg+xml" => "svg",
            "image/bmp" => "bmp",
            _ => "png",
        };

        // 移除 data URL 前缀
        let base64_data = image_data.split(',').last().ok_or("Invalid data URL format")?;

        // 解码 base64
        let image_bytes = base64::engine::general_purpose::STANDARD
            .decode(base64_data)
            .map_err(|e| format!("Failed to decode base64: {}", e))?;

        // 创建临时文件，使用 conversationId 和 messageId 生成固定文件名
        let temp_dir = std::env::temp_dir();
        let filename = match (&conversation_id, &message_id) {
            (Some(conv_id), Some(msg_id)) if !conv_id.is_empty() && !msg_id.is_empty() => {
                format!("aipp_image_{}_{}.{}", conv_id, msg_id, ext)
            }
            _ => {
                // 如果没有 id，使用图片内容的哈希值作为文件名
                use sha2::{Digest, Sha256};
                let mut hasher = Sha256::new();
                hasher.update(&image_bytes);
                let hash = hex::encode(&hasher.finalize()[..8]);
                format!("aipp_image_{}.{}", hash, ext)
            }
        };
        let temp_path = temp_dir.join(filename);

        // 写入文件
        std::fs::write(&temp_path, &image_bytes)
            .map_err(|e| format!("Failed to write temp file: {}", e))?;

        // 用系统默认应用打开
        open::that(&temp_path).map_err(|e| format!("Failed to open image: {}", e))?;
    } else {
        // 直接打开 URL
        open::that(&image_data).map_err(|e| format!("Failed to open URL: {}", e))?;
    }

    Ok(())
}

#[cfg(test)]
#[path = "system_api_tests.rs"]
mod system_api_tests;

#[cfg(test)]
mod mobile_unsupported_tests {
    #[test]
    fn mobile_unsupported_error_has_stable_prefix_and_feature() {
        let msg = super::mobile_unsupported_error("打开数据文件夹");
        assert!(msg.starts_with("MOBILE_UNSUPPORTED: "));
        assert!(msg.contains("打开数据文件夹"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn build_cf_dib_bytes_encodes_bottom_up_bgra_bitmap_header() {
        // 2x2 RGBA: top row = [red, green], bottom row = [blue, white]
        let rgba = vec![
            255, 0, 0, 255, 0, 255, 0, 255, // top row (y=0)
            0, 0, 255, 255, 255, 255, 255, 255, // bottom row (y=1)
        ];
        let dib = super::build_cf_dib_bytes(2, 2, &rgba).expect("dib should build");
        assert_eq!(dib.len(), 40 + 16);
        assert_eq!(u32::from_le_bytes(dib[0..4].try_into().unwrap()), 40);
        assert_eq!(i32::from_le_bytes(dib[4..8].try_into().unwrap()), 2);
        assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(dib[14..16].try_into().unwrap()), 32);
        // Bottom row comes first in bottom-up DIB, in BGRA order: blue = (255, 0, 0, 255)
        assert_eq!(&dib[40..44], &[255, 0, 0, 255]);
        assert_eq!(&dib[44..48], &[255, 255, 255, 255]);
        // Top row comes second, in BGRA order: red = (0, 0, 255, 255), green = (0, 255, 0, 255)
        assert_eq!(&dib[48..52], &[0, 0, 255, 255]);
        assert_eq!(&dib[52..56], &[0, 255, 0, 255]);
    }
}
