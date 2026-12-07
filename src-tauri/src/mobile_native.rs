//! Android native integration bridge (#251, #253, #257):
//! - Foreground-scoped WakeLock / keep-screen-on during active AI reply
//! - Native conversation notifications with conversation_id PendingIntent
//! - Android 13+ notification runtime permission & system settings entry
//! - Unified incoming intent queue (notification tap, system share, app shortcuts)
//! - Predictive back intercept sync, SplashScreen ready signal, and haptic feedback

use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(target_os = "android")]
use serde_json::json;
#[cfg(not(target_os = "android"))]
use tauri::Runtime;

#[cfg(target_os = "android")]
struct MobileNativePluginHandle(tauri::plugin::PluginHandle<tauri::Wry>);

#[cfg(target_os = "android")]
static LAST_KEEP_ALIVE_STATE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileNotificationPermissionStatus {
    pub status: String,
    pub notifications_enabled: bool,
    pub api_level: i32,
}

#[cfg(not(target_os = "android"))]
pub fn init<R: Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::new("mobile-native")
        .setup(|app, api| {
            let _ = (app, api);
            Ok(())
        })
        .build()
}

#[cfg(target_os = "android")]
pub fn init() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("mobile-native")
        .setup(|app, api| {
            use tauri::Manager;
            let handle = api.register_android_plugin("com.xieisabug.aipp", "MobileNativePlugin")?;
            app.manage(MobileNativePluginHandle(handle));
            Ok(())
        })
        .build()
}

/// Synchronize Android short foreground WakeLock & screen-on state with active AI reply count.
pub fn sync_reply_keep_alive(app: &tauri::AppHandle, active: bool) {
    #[cfg(target_os = "android")]
    {
        use std::sync::atomic::Ordering;
        use tauri::Manager;
        let previous = LAST_KEEP_ALIVE_STATE.swap(active, Ordering::SeqCst);
        if previous == active {
            return;
        }
        let Some(state) = app.try_state::<MobileNativePluginHandle>() else {
            return;
        };
        let plugin = state.0.clone();
        tauri::async_runtime::spawn_blocking(move || {
            if let Err(err) = plugin.run_mobile_plugin::<Value>(
                "setReplyKeepAlive",
                json!({ "active": active }),
            ) {
                tracing::warn!(active, %err, "MOBILE_NATIVE setReplyKeepAlive failed");
            }
        });
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, active);
    }
}

/// Query real Android Activity foreground state so background notifications are not suppressed.
#[cfg(target_os = "android")]
pub fn is_android_app_in_foreground(app: &tauri::AppHandle) -> Option<bool> {
    use tauri::Manager;
    let plugin = app.try_state::<MobileNativePluginHandle>()?.0.clone();
    plugin
        .run_mobile_plugin::<Value>("isAppInForeground", json!({}))
        .ok()
        .and_then(|v| v.get("foreground").and_then(Value::as_bool))
}

#[cfg(target_os = "android")]
pub fn show_android_conversation_notification(
    app: &tauri::AppHandle,
    conversation_id: Option<i64>,
    title: &str,
    body: &str,
    kind: &str,
) -> Result<(), String> {
    use tauri::Manager;
    let plugin = app
        .try_state::<MobileNativePluginHandle>()
        .ok_or_else(|| "MOBILE_NATIVE: plugin not registered".to_string())?
        .0
        .clone();
    let cid = conversation_id.unwrap_or(-1);
    let notification_id = if cid > 0 {
        let salt = if kind == "interrupted" { 100_000 } else { 0 };
        ((cid % 90_000) as i32) + salt + 1
    } else {
        1
    };
    let result = plugin
        .run_mobile_plugin::<Value>(
            "showConversationNotification",
            json!({
                "conversationId": cid,
                "title": title,
                "body": body,
                "kind": kind,
                "notificationId": notification_id,
            }),
        )
        .map_err(|e| format!("MOBILE_NATIVE showConversationNotification: {e}"))?;
    if result.get("shown").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err(format!("Android notification not posted: {}", result["reason"].as_str().unwrap_or("unknown")))
    }
}

#[tauri::command]
pub async fn mobile_get_notification_permission_status(
    app: tauri::AppHandle,
) -> Result<MobileNotificationPermissionStatus, String> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let plugin = app
            .try_state::<MobileNativePluginHandle>()
            .ok_or_else(|| "MOBILE_NATIVE: plugin not registered".to_string())?
            .0
            .clone();
        tauri::async_runtime::spawn_blocking(move || {
            plugin
                .run_mobile_plugin::<MobileNotificationPermissionStatus>(
                    "getNotificationPermissionStatus",
                    json!({}),
                )
                .map_err(|e| format!("MOBILE_NATIVE getNotificationPermissionStatus: {e}"))
        })
        .await
        .map_err(|e| format!("MOBILE_NATIVE worker: {e}"))?
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(MobileNotificationPermissionStatus {
            status: "granted".to_string(),
            notifications_enabled: true,
            api_level: 0,
        })
    }
}

#[tauri::command]
pub async fn mobile_request_notification_permission(
    app: tauri::AppHandle,
) -> Result<MobileNotificationPermissionStatus, String> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let plugin = app
            .try_state::<MobileNativePluginHandle>()
            .ok_or_else(|| "MOBILE_NATIVE: plugin not registered".to_string())?
            .0
            .clone();
        tauri::async_runtime::spawn_blocking(move || {
            plugin
                .run_mobile_plugin::<MobileNotificationPermissionStatus>(
                    "requestNotificationPermission",
                    json!({}),
                )
                .map_err(|e| format!("MOBILE_NATIVE requestNotificationPermission: {e}"))
        })
        .await
        .map_err(|e| format!("MOBILE_NATIVE worker: {e}"))?
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(MobileNotificationPermissionStatus {
            status: "granted".to_string(),
            notifications_enabled: true,
            api_level: 0,
        })
    }
}

#[tauri::command]
pub async fn mobile_open_notification_settings(app: tauri::AppHandle) -> Result<bool, String> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let plugin = app
            .try_state::<MobileNativePluginHandle>()
            .ok_or_else(|| "MOBILE_NATIVE: plugin not registered".to_string())?
            .0
            .clone();
        tauri::async_runtime::spawn_blocking(move || {
            plugin
                .run_mobile_plugin::<Value>("openNotificationSettings", json!({}))
                .map_err(|e| format!("MOBILE_NATIVE openNotificationSettings: {e}"))
                .map(|v| v.get("opened").and_then(Value::as_bool).unwrap_or(false))
        })
        .await
        .map_err(|e| format!("MOBILE_NATIVE worker: {e}"))?
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(false)
    }
}

#[tauri::command]
pub async fn mobile_take_pending_intents(app: tauri::AppHandle) -> Result<Value, String> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let plugin = app
            .try_state::<MobileNativePluginHandle>()
            .ok_or_else(|| "MOBILE_NATIVE: plugin not registered".to_string())?
            .0
            .clone();
        tauri::async_runtime::spawn_blocking(move || {
            plugin
                .run_mobile_plugin::<Value>("takePendingIntents", json!({}))
                .map_err(|e| format!("MOBILE_NATIVE takePendingIntents: {e}"))
        })
        .await
        .map_err(|e| format!("MOBILE_NATIVE worker: {e}"))?
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(serde_json::json!({ "intents": [] }))
    }
}

#[tauri::command]
pub async fn mobile_cleanup_imported_file(
    app: tauri::AppHandle,
    path: String,
) -> Result<bool, String> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let plugin = app
            .try_state::<MobileNativePluginHandle>()
            .ok_or_else(|| "MOBILE_NATIVE: plugin not registered".to_string())?
            .0
            .clone();
        tauri::async_runtime::spawn_blocking(move || {
            plugin
                .run_mobile_plugin::<Value>("cleanupImportedFile", json!({ "path": path }))
                .map_err(|e| format!("MOBILE_NATIVE cleanupImportedFile: {e}"))
                .map(|v| v.get("deleted").and_then(Value::as_bool).unwrap_or(false))
        })
        .await
        .map_err(|e| format!("MOBILE_NATIVE worker: {e}"))?
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, path);
        Ok(false)
    }
}

#[tauri::command]
pub async fn mobile_set_back_gesture_intercept_enabled(
    app: tauri::AppHandle,
    enabled: bool,
) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let plugin = app
            .try_state::<MobileNativePluginHandle>()
            .ok_or_else(|| "MOBILE_NATIVE: plugin not registered".to_string())?
            .0
            .clone();
        tauri::async_runtime::spawn_blocking(move || {
            plugin
                .run_mobile_plugin::<Value>(
                    "setBackGestureInterceptEnabled",
                    json!({ "enabled": enabled }),
                )
                .map_err(|e| format!("MOBILE_NATIVE setBackGestureInterceptEnabled: {e}"))
                .map(|_| ())
        })
        .await
        .map_err(|e| format!("MOBILE_NATIVE worker: {e}"))?
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, enabled);
        Ok(())
    }
}

#[tauri::command]
pub async fn mobile_mark_webview_ready(app: tauri::AppHandle) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let plugin = app
            .try_state::<MobileNativePluginHandle>()
            .ok_or_else(|| "MOBILE_NATIVE: plugin not registered".to_string())?
            .0
            .clone();
        tauri::async_runtime::spawn_blocking(move || {
            plugin
                .run_mobile_plugin::<Value>("markWebViewReady", json!({}))
                .map_err(|e| format!("MOBILE_NATIVE markWebViewReady: {e}"))
                .map(|_| ())
        })
        .await
        .map_err(|e| format!("MOBILE_NATIVE worker: {e}"))?
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(())
    }
}

#[tauri::command]
pub async fn mobile_trigger_haptic(app: tauri::AppHandle, style: String) -> Result<bool, String> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let plugin = app
            .try_state::<MobileNativePluginHandle>()
            .ok_or_else(|| "MOBILE_NATIVE: plugin not registered".to_string())?
            .0
            .clone();
        tauri::async_runtime::spawn_blocking(move || {
            plugin
                .run_mobile_plugin::<Value>("triggerHaptic", json!({ "style": style }))
                .map_err(|e| format!("MOBILE_NATIVE triggerHaptic: {e}"))
                .map(|v| v.get("performed").and_then(Value::as_bool).unwrap_or(false))
        })
        .await
        .map_err(|e| format!("MOBILE_NATIVE worker: {e}"))?
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, style);
        Ok(false)
    }
}
