//! Window-scoped commands for local desktop sharing.
use crate::cua::{
    is_overlay_label, live,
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
            windows::bar_width(
                window.app_handle(),
                desktop.bar_width,
                desktop.live.as_ref().map(|l| &l.source),
            )?;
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
    let (model, duplex_err) = match crate::modelbest::configured(app) {
        Ok(model) => (Some(model), None),
        Err(reason) => (None, Some(reason)),
    };
    let (vision_model, vision_err) = match crate::cua::vision::configured(app) {
        Ok(v) => (Some(v), None),
        Err(reason) => (None, Some(reason)),
    };
    let model_error = match (duplex_err, vision_err) {
        (Some(a), Some(b)) => Some(format!("{a}；{b}")),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    let artifacts = ["artifact", "artifact_preview"]
        .iter()
        .filter_map(|label| app.get_webview_window(label)?.hwnd().ok().map(|hwnd| hwnd.0 as isize))
        .collect::<Vec<_>>();
    let list = source::enumerate(&artifacts)?;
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
    Ok(json!({"sources": choices, "model": model, "visionModel": vision_model, "modelError": model_error}))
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
    let version = desktop.session.start(conversation_id)?;
    desktop.live = selection;
    desktop.candidates.clear();
    desktop.window_generation = version.session_id;
    desktop.ready_overlays.clear();
    desktop.overlay_regions.clear();
    desktop.publish(app);
    desktop.bar_width = 56.;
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
    desktop.bar_width = width;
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
            drop(desktop);
            let audio = Arc::new(crate::modelbest::audio::Audio::open().await?);
            desktop = runtime.0.lock().await;
            desktop.session.check(version, Phase::Active)?;
            let connection = desktop.live.as_mut().ok_or("协助已结束")?;
            connection.restore_focus();
            connection.audio = Some(audio);
            connection.has_instruction = true;
        } else if !enabled && desktop.session.voice {
            if let Some(connection) = desktop.live.as_mut() {
                connection.audio = None;
                connection.interrupt();
            }
        }
    }
    desktop.session.set_voice(version, enabled)?;
    if let Some(connection) = desktop.live.as_ref() {
        connection.epoch.store(desktop.session.version.turn_rev, std::sync::atomic::Ordering::SeqCst);
    }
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
    if text.is_empty() || text.chars().count() > 120 {
        return Err("请输入 1 至 120 个字符".into());
    }
    let runtime = window.state::<Runtime>();
    let mut desktop = runtime.0.lock().await;
    let version = desktop.session.interrupt(expected.version()?)?;
    if let Some(connection) = desktop.live.as_mut() {
        connection.barge_in_playback();
        connection.restore_focus();
        if let Some(audio) = &connection.audio {
            audio.discard_input();
        }
        connection.epoch.store(version.turn_rev, std::sync::atomic::Ordering::SeqCst);
        connection.pending_events.push_back((uuid::Uuid::new_v4().to_string(), text.to_owned()));
        connection.has_instruction = true;
        connection.notice.clear();
        let wake = connection.wake.clone();
        crate::cua::diagnostics::record(version, "text_submitted", &[]);
        let state = desktop.publish(window.app_handle());
        drop(desktop);
        wake.notify_one();
        return Ok(state);
    }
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
    let version = desktop.session.interrupt(expected.version()?)?;
    if let Some(connection) = desktop.live.as_mut() {
        connection.interrupt();
        connection.epoch.store(version.turn_rev, std::sync::atomic::Ordering::SeqCst);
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
    duplex_model: String,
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
        Some(&duplex_model),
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
