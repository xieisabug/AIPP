//! Window-scoped commands for local desktop sharing.
use crate::cua::{
    commands::Control, is_overlay_label, live,
    session::{Mark, Phase},
    source, windows, Expected, Layout, Runtime, BAR, HOST, OVERLAY, SOURCE, TEST,
};
use crate::db::conversation_db::{ConversationDatabase, Repository};
use serde_json::{json, Value};
use std::sync::Arc;
use tauri::{Manager, WebviewWindow};

fn allow(window: &WebviewWindow, labels: &[&str]) -> Result<(), String> {
    if labels.contains(&window.label()) {
        Ok(())
    } else {
        Err("此窗口不能操作实时协助".into())
    }
}

fn validate_owner(app: &tauri::AppHandle, conversation_id: i64) -> Result<(), String> {
    let conversation = ConversationDatabase::new(app)
        .map_err(|e| format!("打开会话数据库失败：{e}"))?
        .conversation_repo()
        .map_err(|e| format!("打开会话仓库失败：{e}"))?
        .read(conversation_id)
        .map_err(|e| format!("读取协助发起会话失败：{e}"))?
        .ok_or("协助发起会话不存在")?;
    if conversation.conversation_kind == "butler_contact"
        || super::butler_api::is_current_butler_main_conversation(app, &conversation)?
    {
        return Ok(());
    }
    Err("只能从当前的总管家或联系人私聊发起实时协助".into())
}

#[tauri::command]
pub async fn cua_snapshot(window: WebviewWindow) -> Result<Value, String> {
    let label = window.label();
    if !matches!(label, HOST | BAR | TEST) && !is_overlay_label(label) {
        return Err("此窗口不能操作实时协助".into());
    }
    let runtime = window.state::<Runtime>();
    let mut desktop = runtime.0.lock().await;
    if desktop.session.owner.is_some() {
        if is_overlay_label(label) {
            desktop.ready_overlays.insert(label.to_owned());
            if label == OVERLAY {
                desktop.overlay_ready = true;
                if desktop.live.is_none() {
                    desktop.visible = windows::align(window.app_handle())?;
                }
            }
        } else if label == BAR {
            // Let capture start, but keep the empty window hidden until its content is measured.
            desktop.bar_ready = true;
        }
    }
    if is_overlay_label(label) {
        Ok(desktop.annotation_for(window.app_handle(), label))
    } else {
        Ok(desktop.state())
    }
}

#[tauri::command]
pub async fn cua_list_sources(window: WebviewWindow) -> Result<Value, String> {
    allow(&window, &[HOST])?;
    let app = window.app_handle();
    crate::onboarding::preset::refresh_inputs(app);
    let (model, voice_error) = match crate::cua::voice::configured(app) {
        Ok(model) => (model, None),
        Err(reason) => (None, Some(reason)),
    };
    let (vision_model, vision_err) = match crate::cua::vision::configured(app) {
        Ok(v) => (Some(v), None),
        Err(reason) => (None, Some(reason)),
    };
    let model_error = vision_err;
    #[cfg(not(any(windows, target_os = "macos")))]
    let aipp_windows: Vec<isize> = vec![];
    #[cfg(windows)]
    let aipp_windows = windows::workspace_handles(app);
    #[cfg(not(target_os = "macos"))]
    let fetch = move || source::enumerate(&aipp_windows);
    #[cfg(target_os = "macos")]
    let fetch = {
        let handle = app.clone();
        move || source::enumerate_desktop(&handle)
    };
    let list = tokio::task::spawn_blocking(fetch).await.map_err(|_| "读取共享范围失败")??;
    let mut choices: Vec<_> = list
        .iter()
        .map(|item| {
            json!({
                "id": item.id, "name": item.name, "screen": item.window.is_none()
            })
        })
        .collect();
    if cfg!(debug_assertions) {
        choices.push(json!({"id": SOURCE, "name": "本地测试窗口"}));
    }
    app.state::<Runtime>().0.lock().await.candidates = list;
    Ok(json!({"sources": choices, "model": model, "visionModel": vision_model, "modelError": model_error, "voiceError": voice_error, "localSpeech": crate::cua::speech::local_available()}))
}

#[tauri::command]
pub async fn cua_start(
    window: WebviewWindow,
    source_id: String,
    additional_source_ids: Option<Vec<String>>,
    conversation_id: i64,
    duplex_model: Option<String>,
    vision_model: Option<String>,
) -> Result<Value, String> {
    allow(&window, &[HOST])?;
    let app = window.app_handle();
    let runtime = app.state::<Runtime>();
    let mut desktop = runtime.0.lock().await;
    validate_owner(app, conversation_id)?;
    let fixture = cfg!(debug_assertions) && source_id == SOURCE;
    if fixture && additional_source_ids.as_ref().is_some_and(|ids| !ids.is_empty()) {
        return Err("测试窗口不能与显示器组合".into());
    }
    let selection = if fixture {
        None
    } else {
        Some(live::select(
            &desktop,
            app,
            &source_id,
            additional_source_ids.as_deref().unwrap_or_default(),
            duplex_model.as_deref(),
            vision_model.as_deref(),
        )?)
    };
    let overlay_count = selection
        .as_ref()
        .map(|s| s.source.tiles().count().max(1))
        .unwrap_or(1);
    let version = desktop.start(conversation_id, selection)?;
    desktop.candidates.clear();
    desktop.window_generation = version.session_id;
    desktop.ready_overlays.clear();
    desktop.overlay_regions.clear();
    desktop.publish(app);
    desktop.bar_width = None;
    if let Err(error) = windows::open(app, version.session_id, fixture, overlay_count) {
        desktop.end(app);
        return Err(error);
    }
    if fixture {
        desktop.session.ready(version)?;
        desktop.session.annotate(version, 1, Some(Mark::Three));
    } else {
        live::launch(app, &mut desktop, version);
    }
    Ok(desktop.publish(app))
}

#[tauri::command]
pub async fn cua_test_layout(window: WebviewWindow, layout: Layout) -> Result<(), String> {
    allow(&window, &[TEST])?;
    let runtime = window.state::<Runtime>();
    let mut desktop = runtime.0.lock().await;
    if desktop.session.owner.is_none() {
        return Err("实时协助已结束".into());
    }
    desktop.layout = Some(layout);
    desktop.session.seq += 1;
    desktop.publish(window.app_handle());
    Ok(())
}

#[tauri::command]
pub async fn cua_bar_width(window: WebviewWindow, width: f64) -> Result<(), String> {
    allow(&window, &[BAR])?;
    let runtime = window.state::<Runtime>();
    let mut desktop = runtime.0.lock().await;
    windows::bar_width(window.app_handle(), width, desktop.live.as_ref().map(|l| &l.source))?;
    desktop.bar_width = Some(width);
    Ok(())
}

#[tauri::command]
pub async fn cua_set_voice(
    window: WebviewWindow,
    expected: Expected,
    enabled: bool,
) -> Result<Value, String> {
    allow(&window, &[BAR, TEST])?;
    let runtime = window.state::<Runtime>();
    let mut desktop = runtime.0.lock().await;
    let version = expected.version()?;
    desktop.session.check(version, Phase::Active)?;
    if desktop.live.is_some() {
        allow(&window, &[BAR])?;
        if enabled && !desktop.session.voice {
            let live = desktop.live.as_ref().unwrap();
            if live.voice_starting {
                return Ok(desktop.state());
            }
            if live.model.is_none() && !crate::cua::speech::local_available() {
                return Err("请先在总管家设置中选择语音模型".into());
            }
            drop(desktop);
            let audio = Arc::new(crate::modelbest::audio::Audio::open().await?);
            desktop = runtime.0.lock().await;
            desktop.session.check(version, Phase::Active)?;
            let connection = desktop.live.as_mut().ok_or("协助已结束")?;
            crate::cua::speech::launch(window.app_handle(), version, connection, audio);
        } else if !enabled {
            if let Some(connection) = desktop.live.as_mut() {
                connection.voice_starting = false;
                connection.audio = None;
                connection.transcribing = false;
                connection.transcript.clear();
            }
        }
    }
    desktop.session.set_voice(version, enabled)?;
    crate::cua::diagnostics::record(desktop.session.version, "voice", &[("enabled", enabled as u64)]);
    Ok(desktop.publish(window.app_handle()))
}

#[tauri::command]
pub async fn cua_submit_text(
    window: WebviewWindow,
    expected: Expected,
    text: String,
) -> Result<Value, String> {
    allow(&window, &[BAR])?;
    let text = text.trim();
    if text.is_empty() {
        return Err("请输入协助指令".into());
    }
    let runtime = window.state::<Runtime>();
    let mut desktop = runtime.0.lock().await;
    if desktop.live.is_some() {
        let req = expected.version()?;
        let current = desktop.session.version;
        if req.session_id != current.session_id || req.scope_epoch != current.scope_epoch {
            return Err("共享范围已变化".into());
        }
        crate::cua::replay::save(current, "typed", || serde_json::json!({"text": text}));
        desktop.submit(current, text)?;
        crate::cua::diagnostics::record(desktop.session.version, "text_submitted", &[]);
        return Ok(desktop.publish(window.app_handle()));
    }
    let version = desktop.session.interrupt(expected.version()?)?;
    // Exact fixture commands only. Never forward this text to ordinary chat, logs or storage.
    let mark = match text {
        "圈出收件人和附件" => Some(Mark::TwoCircles),
        "搜索" => Some(Mark::Search),
        "帮助" => Some(Mark::Help),
        "清除" => None,
        _ => Some(Mark::Three),
    };
    desktop.session.annotate(version, 1, mark);
    Ok(desktop.publish(window.app_handle()))
}

#[tauri::command]
pub async fn cua_stop_action(window: WebviewWindow, expected: Expected) -> Result<Value, String> {
    allow(&window, &[HOST, BAR, TEST])?;
    let runtime = window.state::<Runtime>();
    let mut desktop = runtime.0.lock().await;
    let expected = expected.version()?;
    if desktop.live.is_some() {
        let current = desktop.session.version;
        if expected.session_id != current.session_id || expected.scope_epoch != current.scope_epoch {
            return Err("共享范围已变化".into());
        }
        desktop.control_task(current, Control::Stop)?;
    } else {
        desktop.session.interrupt(expected)?;
    }
    Ok(desktop.publish(window.app_handle()))
}

#[tauri::command]
pub async fn cua_control(window: WebviewWindow, expected: Expected, action: String) -> Result<Value, String> {
    allow(&window, &[BAR, HOST])?;
    let runtime = window.state::<Runtime>();
    let mut desktop = runtime.0.lock().await;
    let req = expected.version()?;
    let current = desktop.session.version;
    if req.session_id != current.session_id || req.scope_epoch != current.scope_epoch || desktop.session.phase != Phase::Active {
        return Err("协助状态已变化，请重新查看当前操作".into());
    }
    crate::cua::replay::save(current, "toolbar", || serde_json::json!({"action": action}));
    match action.as_str() {
        "next_screen" | "move_screen" => {
            allow(&window, &[BAR])?;
            let live = desktop.live.as_ref().ok_or("共享已结束")?;
            let index = live.screen_index().ok_or("当前共享范围只有一屏")?;
            let to = if action == "move_screen" {
                #[cfg(target_os = "macos")]
                let point = crate::cua::portable::cursor_point()?;
                #[cfg(not(target_os = "macos"))]
                let point = {
                    let cursor = window.cursor_position().map_err(|e| e.to_string())?;
                    [cursor.x as i32, cursor.y as i32]
                };
                live.screen_at(point).ok_or("目标显示器未在本次共享范围内")?
            } else {
                (index + 1) % live.screens.len()
            };
            let resume = live.task.running || live.task.queued.is_some();
            if to != index {
                desktop.switch_screen(current, to, resume, false)?;
            }
        }
        "clear_annotations" => {
            let notice = desktop.control_task(current, Control::Clear)?;
            if let Some(live) = desktop.live.as_mut() {
                live.notice = notice;
            }
        }
        "pause" => { desktop.control_task(current, Control::Pause)?; }
        "resume" => { desktop.control_task(current, Control::Resume)?; }
        "confirm_action" | "skip_action" => {
            let live = desktop.live.as_mut().ok_or("请先开始共享")?;
            let approved = action == "confirm_action";
            if let Some(confirm) = live.task.confirm.take() {
                let _ = confirm.responder.send(approved);
                live.notice = if approved { "已确认，继续执行" } else { "已跳过敏感操作" }.into();
                desktop.session.seq += 1;
            }
        }
        "allow_foreground" | "revoke_foreground" => {
            let live = desktop.live.as_mut().ok_or("请先开始共享")?;
            let allow = action == "allow_foreground";
            #[cfg(not(windows))]
            if allow && crate::cua::portable::wayland() {
                return Err("当前共享仅支持看屏，无法启用前台输入".into());
            }
            live.task.foreground.store(allow, std::sync::atomic::Ordering::SeqCst);
            if allow && live.task.needs_foreground {
                live.task.needs_foreground = false;
                live.notice.clear();
                if live.task.paused {
                    desktop.control_task(current, Control::Resume)?;
                }
            }
            desktop.session.seq += 1;
        }
        _ => return Err("无效的协助操作".into()),
    }
    Ok(desktop.publish(window.app_handle()))
}

#[tauri::command]
pub async fn cua_test_disconnect(window: WebviewWindow, expected: Expected) -> Result<Value, String> {
    allow(&window, &[TEST])?;
    let runtime = window.state::<Runtime>();
    let mut desktop = runtime.0.lock().await;
    if desktop.live.is_some() {
        return Err("真实会话不支持模拟断线".into());
    }
    desktop.session.disconnect(expected.version()?)?;
    Ok(desktop.publish(window.app_handle()))
}

#[tauri::command]
pub async fn cua_reconnect(window: WebviewWindow, expected: Expected) -> Result<Value, String> {
    allow(&window, &[HOST, BAR])?;
    let app = window.app_handle();
    let runtime = app.state::<Runtime>();
    let mut desktop = runtime.0.lock().await;
    validate_owner(app, desktop.session.owner.ok_or("实时协助已结束")?)?;
    let previous = expected.version()?;
    desktop.session.check(previous, Phase::Disconnected)?;
    if let Some(live) = desktop.live.as_ref() {
        live.source.bounds()?;
        let next = live.fresh();
        let version = desktop.session.reconnect(previous)?;
        desktop.live = Some(next);
        live::launch(app, &mut desktop, version);
        return Ok(desktop.publish(app));
    }
    windows::show_target(app)?;
    let version = desktop.session.reconnect(previous)?;
    desktop.publish(app);
    desktop.session.ready(version)?;
    Ok(desktop.publish(app))
}

#[tauri::command]
pub async fn cua_return(window: WebviewWindow, expected: Expected) -> Result<(), String> {
    allow(&window, &[HOST])?;
    let runtime = window.state::<Runtime>();
    let desktop = runtime.0.lock().await;
    let version = expected.version()?;
    if !matches!(desktop.session.phase, Phase::Active | Phase::Disconnected) {
        return Err("实时协助尚未就绪".into());
    }
    desktop.session.check(version, desktop.session.phase)?;
    if let Some(live) = &desktop.live {
        #[cfg(target_os = "macos")]
        windows::macos::show_live(window.app_handle(), live.source.bounds()?, desktop.bar_width)?;
        return live.source.focus();
    }
    windows::show_target(window.app_handle())
}

#[tauri::command]
pub async fn cua_end(window: WebviewWindow, expected: Expected) -> Result<Value, String> {
    allow(&window, &[HOST, BAR, TEST])?;
    let runtime = window.state::<Runtime>();
    let mut desktop = runtime.0.lock().await;
    if expected.version()?.session_id != desktop.session.version.session_id {
        return Err("原协助会话已结束".into());
    }
    Ok(desktop.end(window.app_handle()))
}

#[tauri::command]
pub async fn cua_change_source(
    window: WebviewWindow,
    expected: Expected,
    source_id: String,
    additional_source_ids: Option<Vec<String>>,
    duplex_model: Option<String>,
    vision_model: Option<String>,
    conversation_id: i64,
) -> Result<Value, String> {
    allow(&window, &[HOST])?;
    let app = window.app_handle();
    let runtime = app.state::<Runtime>();
    let mut desktop = runtime.0.lock().await;
    if desktop.session.owner != Some(conversation_id) || desktop.live.is_none() {
        return Err("请在原私聊切换共享范围".into());
    }
    validate_owner(app, conversation_id)?;
    let next = live::select(
        &desktop,
        app,
        &source_id,
        additional_source_ids.as_deref().unwrap_or_default(),
        duplex_model.as_deref(),
        vision_model.as_deref(),
    )?;
    let previous = expected.version()?;
    let version = desktop.session.change_source(previous)?;
    desktop.live = Some(next);
    desktop.candidates.clear();
    desktop.overlay_regions.clear();
    live::launch(app, &mut desktop, version);
    Ok(desktop.publish(app))
}

/// Only the local overlay may answer one outstanding preview request. This IPC
/// carries its own transparent drawing, never screen capture or input rights.
#[tauri::command]
pub async fn cua_drawing_preview(window: WebviewWindow, id: String, png: String) -> Result<(), String> {
    allow(&window, &[OVERLAY])?;
    if png.len() > 8 * 1024 * 1024 { return Err("标注图像过大".into()); }
    let runtime = window.state::<Runtime>();
    let mut desktop = runtime.0.lock().await;
    if let Some(live) = desktop.live.as_mut() {
        if live.task.preview.as_ref().is_some_and(|(expected, _)| expected == &id) {
            if let Some((_, sender)) = live.task.preview.take() {
                let _ = sender.send(png);
            }
        }
    }
    Ok(())
}
