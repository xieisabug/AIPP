use futures::FutureExt;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc;
use tokio::time::sleep;
use tracing::{debug, warn};

use super::config::load_runtime_config;
use super::events::handle_payload;
use super::types::*;

pub(super) fn build_status(config: &FeishuRuntimeConfig) -> FeishuRuntimeStatus {
    FeishuRuntimeStatus {
        bot_name: None,
        messaging_verified: false,
        verified_user: None,
        group_user_configured: !config.allowed_open_ids.is_empty(),
        pairing_only: config.pairing_only,
        trial_anchor: None,
        butler_enabled: config.butler_enabled,
        enabled: config.enabled || config.pairing_only,
        configured: !config.app_id.trim().is_empty() && !config.app_secret.trim().is_empty(),
        secret_configured: !config.app_secret.trim().is_empty(),
        running: false,
        connected: false,
        app_id: (!config.app_id.trim().is_empty()).then(|| config.app_id.clone()),
        base_url: Some(config.base_url.clone()),
        allow_p2p: config.allow_p2p,
        allow_group: config.allow_group,
        group_require_mention: true,
        last_error: None,
        last_event_at: None,
        last_status_at: Some(now_string()),
        status_detail: None,
        status_text: "飞书机器人未启动".to_string(),
    }
}

pub(super) async fn replace_status(app_handle: &AppHandle, status: FeishuRuntimeStatus) {
    let state = app_handle.state::<FeishuButlerState>();
    let mut snapshot = status;
    snapshot.last_status_at = Some(now_string());
    *state.status.lock().await = snapshot.clone();
    let _ = app_handle.emit("butler_feishu_status_changed", snapshot);
}

pub(super) async fn mutate_status<F>(app_handle: &AppHandle, apply: F)
where
    F: FnOnce(&mut FeishuRuntimeStatus),
{
    let state = app_handle.state::<FeishuButlerState>();
    let mut status = state.status.lock().await;
    apply(&mut status);
    status.last_status_at = Some(now_string());
    let snapshot = status.clone();
    drop(status);
    let _ = app_handle.emit("butler_feishu_status_changed", snapshot);
}

pub(super) fn format_panic_payload(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "unknown panic payload".to_string()
    }
}

pub(super) fn merge_runtime_errors(current: Option<String>, journal: Option<String>) -> Option<String> {
    match (current, journal) {
        (Some(current), Some(journal)) if current == journal || current.contains(&journal) => Some(current),
        (Some(current), Some(journal)) if journal.contains(&current) => Some(journal),
        (Some(current), Some(journal)) => Some(format!("{current}\n{journal}")),
        (Some(current), None) => Some(current),
        (None, Some(journal)) => Some(journal),
        (None, None) => None,
    }
}

pub(crate) async fn get_runtime_status(
    app_handle: &AppHandle,
) -> Result<FeishuRuntimeStatus, String> {
    let config = load_runtime_config(app_handle).await?;
    let state = app_handle.state::<FeishuButlerState>();
    let mut status = state.status.lock().await.clone();
    if status.app_id.as_deref().unwrap_or("") != config.app_id || status.base_url.as_deref() != Some(&config.base_url) {
        status = build_status(&config);
    }
    read_bot_status(app_handle, &config, &mut status)?;
    status.butler_enabled = config.butler_enabled;
    status.enabled = config.enabled || config.pairing_only;
    status.configured = !config.app_id.trim().is_empty() && !config.app_secret.trim().is_empty();
    status.secret_configured = !config.app_secret.trim().is_empty();
    status.app_id = (!config.app_id.trim().is_empty()).then(|| config.app_id);
    status.base_url = Some(config.base_url);
    status.allow_p2p = config.allow_p2p;
    status.allow_group = config.allow_group;
    status.group_require_mention = true;
    status.last_error = merge_runtime_errors(status.last_error, super::journal::latest_problem(app_handle)?);
    Ok(status)
}

pub(crate) fn refresh_runtime_async(app_handle: &AppHandle) {
    let app_handle = app_handle.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = refresh_runtime(&app_handle).await {
            warn!(error = %error, "failed to refresh feishu runtime");
        }
    });
}

pub(crate) async fn refresh_runtime(app_handle: &AppHandle) -> Result<FeishuRuntimeStatus, String> {
    crate::ensure_rustls_crypto_provider();
    let state = app_handle.state::<FeishuButlerState>();
    let _control = state.runtime_control.lock().await;
    let config = match load_runtime_config(app_handle).await {
        Ok(config) => config,
        Err(error) => {
            let detail = format!("读取飞书连接配置失败：{error}");
            // Configuration is read before stopping any existing connection.
            mutate_status(app_handle, |status| {
                status.last_error = Some(detail.clone());
            }).await;
            return Err(detail);
        }
    };
    *state.relay_enabled.write().await = false;

    let previous_handle = {
        let mut runtime_task = state.runtime_task.lock().await;
        runtime_task.take()
    };
    if let Some(handle) = previous_handle {
        handle.abort();
        let _ = handle.await;
    }
    let mut status = build_status(&config);
    read_bot_status(app_handle, &config, &mut status)?;
    if let Err(error) = super::journal::recover_interrupted(app_handle) {
        let detail = format!("恢复飞书事件记录失败：{error}");
        status.status_text = "飞书连接启动失败".into();
        status.last_error = Some(detail.clone());
        replace_status(app_handle, status).await;
        return Err(detail);
    }
    if !config.butler_enabled {
        status.status_text = "总管家模式未启用，飞书机器人不会启动".to_string();
        replace_status(app_handle, status.clone()).await;
        return Ok(status);
    }
    if !config.enabled && !config.pairing_only {
        status.status_text = "飞书机器人未启用".to_string();
        replace_status(app_handle, status.clone()).await;
        return Ok(status);
    }
    if config.app_id.trim().is_empty() || config.app_secret.trim().is_empty() {
        status.status_text = "请先配置飞书 App ID 和 App Secret".to_string();
        status.status_detail = Some("缺少飞书应用凭据，无法启动连接".to_string());
        replace_status(app_handle, status.clone()).await;
        return Ok(status);
    }

    *state.relay_enabled.write().await = !config.pairing_only;

    status.running = true;
    status.status_text = "正在连接飞书长连接".to_string();
    status.status_detail = Some("已创建后台任务，准备初始化飞书 WebSocket 客户端".to_string());
    replace_status(app_handle, status.clone()).await;

    let app_handle_clone = app_handle.clone();
    let config_clone = config.clone();
    let task = tauri::async_runtime::spawn(async move {
        let panic_guard =
            std::panic::AssertUnwindSafe(run_runtime_loop(app_handle_clone.clone(), config_clone))
                .catch_unwind()
                .await;
        if let Err(payload) = panic_guard {
            let panic_message = format_panic_payload(payload);
            mutate_status(&app_handle_clone, |status| {
                status.running = false;
                status.connected = false;
                status.last_error = Some(format!("飞书运行时 panic: {}", panic_message));
                status.status_text = "飞书运行时异常退出".to_string();
                status.status_detail =
                    Some("后台运行任务发生未捕获异常，请检查配置和连接环境".to_string());
            })
            .await;
            warn!(error = %panic_message, "feishu runtime loop panicked");
        }
    });
    {
        let mut runtime_task = state.runtime_task.lock().await;
        *runtime_task = Some(task);
    }
    Ok(status)
}

fn read_bot_status(app: &AppHandle, config: &FeishuRuntimeConfig, status: &mut FeishuRuntimeStatus) -> Result<(),String> {
    let db = crate::db::system_db::SystemDatabase::new(app).map_err(|e| e.to_string())?;
    let raw = db.get_config("feishu_registered_bot").map_err(|e| e.to_string())?;
    let metadata = serde_json::from_str::<serde_json::Value>(&raw).ok();
    if let Some(bot) = metadata.filter(|b| b["app_id"].as_str() == Some(&config.app_id)) {
        status.bot_name = bot["name"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
    }
    status.messaging_verified = !config.app_id.is_empty() && db.get_config("feishu_verified_app")
        .map_err(|e| e.to_string())? == config.app_id;
    status.group_user_configured = !config.allowed_open_ids.is_empty();
    status.pairing_only = config.pairing_only;
    status.verified_user = if status.messaging_verified && !status.group_user_configured {
        let history = crate::db::conversation_db::ConversationDatabase::new(app).map_err(|e| e.to_string())?;
        match super::verified_user::candidate(&history, &db, &config.app_id) {
            Ok(user) => user,
            Err(error) => {
                warn!(%error, "unable to recover Feishu verification account");
                None
            }
        }
    } else { None };
    Ok(())
}

pub(super) async fn verify_reply(app: &AppHandle, app_id: &str, anchor: &str, open_id: &str) -> Result<(), String> {
    let state = app.state::<FeishuButlerState>();
    let mut status = state.status.lock().await;
    if status.app_id.as_deref() != Some(app_id) || status.trial_anchor.as_deref() != Some(anchor) {
        return Ok(());
    }
    let db = crate::db::system_db::SystemDatabase::new(app).map_err(|e| e.to_string())?;
    if super::verified_user::record(&db, app_id, open_id).map_err(|e| e.to_string())? {
        if !status.group_user_configured {
            let history = crate::db::conversation_db::ConversationDatabase::new(app).map_err(|e| e.to_string())?;
            status.verified_user = super::verified_user::candidate(&history, &db, app_id)?;
        }
        status.messaging_verified = true;
        status.trial_anchor = None;
        status.last_status_at = Some(now_string());
        let _ = app.emit("butler_feishu_status_changed", &*status);
    }
    Ok(())
}

pub(crate) async fn stop_runtime(app_handle: &AppHandle) -> Result<FeishuRuntimeStatus, String> {
    let state = app_handle.state::<FeishuButlerState>();
    let _control = state.runtime_control.lock().await;
    *state.relay_enabled.write().await = false;
    if let Some(handle) = state.runtime_task.lock().await.take() {
        handle.abort();
        let _ = handle.await;
    }
    super::journal::recover_interrupted(app_handle)?;
    mutate_status(app_handle, |status| {
        status.running = false;
        status.connected = false;
        status.status_text = "本机飞书连接已停止".to_string();
        status.status_detail = Some("仅停止当前进程连接，未修改同步配置；重新启动应用或重载配置后按配置连接".to_string());
    }).await;
    get_runtime_status(app_handle).await
}

async fn run_runtime_loop(app_handle: AppHandle, config: FeishuRuntimeConfig) {
    let ws_config = match openlark_client::Config::builder()
        .app_id(config.app_id.clone())
        .app_secret(config.app_secret.clone())
        .base_url(config.base_url.clone())
        .timeout(FEISHU_HTTP_TIMEOUT)
        .build()
    {
        Ok(config_value) => config_value,
        Err(error) => {
            mutate_status(&app_handle, |status| {
                status.running = false;
                status.connected = false;
                status.last_error = Some(error.to_string());
                status.status_text = "飞书配置无效".to_string();
                status.status_detail =
                    Some("连接配置构建失败，请检查 App ID、Secret 和域名".to_string());
            })
            .await;
            return;
        }
    };
    let client = super::api::feishu_http_client(&app_handle);
    loop {
        mutate_status(&app_handle, |status| {
            status.running = true;
            status.connected = false;
            status.status_text = "正在连接飞书长连接".into();
            status.status_detail = Some("正在获取飞书长连接地址并建立 WebSocket 连接".into());
        }).await;

        let (sender, receiver) = mpsc::unbounded_channel();
        let mut pending = PendingPayloads { app: app_handle.clone(), receiver };
        let connected_app = app_handle.clone();
        let connected = async move {
            mutate_status(&connected_app, mark_connected).await;
            // 断开期间管家群里的新消息在重新连上后补发到对接的飞书群。
            if !config.pairing_only { super::group::flush_all(&connected_app); }
        };
        let result = tokio::select! {
            result = super::websocket::listen(&client, &ws_config, sender, connected) => result,
            _ = super::group::maintain_menus(&app_handle, &config), if cfg!(desktop) && !config.pairing_only => unreachable!(),
            _ = process_payload_loop(app_handle.clone(), &config.app_id, &mut pending.receiver) => {
                Err("飞书事件处理通道已结束".into())
            }
        };
        mutate_status(&app_handle, |status| {
            status.status_text = if status.connected { "飞书长连接已断开，准备重连" } else { "飞书连接失败，准备重连" }.into();
            status.connected = false;
            status.last_error = result.err();
            status.status_detail = Some("将在 5 秒后重新连接".into());
        }).await;
        sleep(FEISHU_RUNTIME_RETRY_INTERVAL).await;
    }
}

fn mark_connected(status: &mut FeishuRuntimeStatus) {
    status.connected = true;
    status.running = true;
    status.last_error = None;
    status.status_text = "飞书机器人已连接，等待消息".into();
    status.status_detail = Some("WebSocket 握手成功，正在监听飞书事件".into());
}

struct PendingPayloads {
    app: AppHandle,
    receiver: mpsc::UnboundedReceiver<Vec<u8>>,
}

impl Drop for PendingPayloads {
    fn drop(&mut self) {
        self.receiver.close();
        while let Ok(payload) = self.receiver.try_recv() {
            match super::journal::start(&self.app, &payload) {
                Ok(Some(guard)) => drop(guard),
                Ok(None) => {},
                Err(error) => tracing::error!(error = %error, "failed to persist queued Feishu event on shutdown"),
            }
        }
    }
}

async fn process_payload_loop(
    app_handle: AppHandle,
    connected_app_id: &str,
    payload_rx: &mut mpsc::UnboundedReceiver<Vec<u8>>,
) {
    while let Some(payload) = payload_rx.recv().await {
        let mut event_guard = match super::journal::start(&app_handle, &payload) {
            Ok(Some(guard)) => guard,
            Ok(None) => continue,
            Err(error) => {
                mutate_status(&app_handle, |status| {
                    status.last_error = Some(format!("飞书事件 stage=journal_start: {error}"));
                    status.status_text = "飞书事件记录失败，未执行".to_string();
                }).await;
                continue;
            }
        };
        mutate_status(&app_handle, |status| {
            status.status_text = "飞书机器人已连接，等待消息".into();
            status.last_event_at = Some(now_string());
        })
        .await;

        let config = match load_runtime_config(&app_handle).await {
            Ok(config) => config,
            Err(error) => {
                warn!(error = %error, "failed to reload Feishu runtime config before handling payload");
                let diagnostic = format!("stage=load_config: {error}");
                let _ = event_guard.complete(Err(diagnostic.clone()));
                mutate_status(&app_handle, |status| {
                    status.last_error = Some(diagnostic);
                    status.status_text = "飞书事件到达，但配置读取失败".to_string();
                })
                .await;
                continue;
            }
        };

        if !config.butler_enabled || (!config.enabled && !config.pairing_only) || config.app_id != connected_app_id {
            debug!("ignore Feishu payload because runtime is disabled by latest config");
            let _ = event_guard.complete(Err("stage=configuration: 飞书已停用，事件未处理".to_string()));
            continue;
        }

        let result = handle_payload(&app_handle, &config, &payload).await;
        if let Err(error) = event_guard.complete(result) {
            warn!(error = %error, "failed to handle feishu payload");
            let current = format!("飞书事件 stage=handle_payload: {error}");
            let journal = match super::journal::latest_problem(&app_handle) {
                Ok(problem) => problem,
                Err(read_error) => Some(format!("飞书事件 stage=journal_read: {read_error}")),
            };
            let diagnostic = merge_runtime_errors(Some(current), journal)
                .expect("current error is always present");
            mutate_status(&app_handle, |status| {
                status.last_error = Some(diagnostic);
                status.status_text = "处理飞书事件失败".to_string();
            }).await;
        }
    }
}
