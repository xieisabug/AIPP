//! Bind the conversation ID to the native notification, then resolve its current view on click.
pub(crate) mod approval;

#[derive(Clone, serde::Serialize)]
pub(super) struct NativeButton { key: String, label: String }

use serde::Serialize;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use tauri::AppHandle;

#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Destination {
    Chat { id: Option<i64> },
    Main { id: i64, title: String },
    Contact { id: i64, assistant: i64 },
    Group { id: i64 },
    History { id: i64, title: String },
    ProactiveRun { id: i64, title: String },
}

#[cfg(desktop)]
impl Destination {
    fn for_conversation(id: i64, kind: &str, title: String, assistant: Option<i64>, parent: Option<i64>) -> Self {
        use crate::db::butler_group::{GROUP_KIND, MEMBER_KIND};
        match (kind, assistant, parent) {
            (GROUP_KIND, _, _) => Self::Group { id },
            (MEMBER_KIND, _, Some(group)) => Self::Group { id: group },
            ("butler_main", _, _) => Self::Main { id, title },
            ("butler_contact", Some(assistant), _) => Self::Contact { id, assistant },
            _ if kind.starts_with("butler_") => Self::History { id, title },
            _ => Self::Chat { id: Some(id) },
        }
    }

    fn window(&self) -> &'static str {
        match self { Self::Chat { .. } => "chat_ui", _ => "butler_experiment" }
    }
}

// The window can still be loading. Keep its latest click until its listener is ready.
static PENDING: LazyLock<Mutex<HashMap<&'static str, Destination>>> = LazyLock::new(Mutex::default);

#[tauri::command]
pub(crate) fn take_notification_destination(window: tauri::Window) -> Option<Destination> {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).remove(window.label())
}

#[cfg(desktop)]
fn activate(app: &AppHandle, conversation: Option<i64>) {
    use crate::db::conversation_db::{ConversationDatabase, Repository};
    let destination = match conversation {
        Some(id) => {
            let read = || -> anyhow::Result<_> {
                Ok(ConversationDatabase::new(app)?.conversation_repo()?.read(id)?)
            };
            match read() {
                Ok(Some(c)) => Destination::for_conversation(id, &c.conversation_kind, c.name, c.assistant_id, c.parent_butler_conversation_id),
                Ok(None) => { tracing::info!(id, "notification conversation was deleted"); return; }
                Err(error) => { tracing::warn!(%error, id, "cannot read notification conversation"); return; }
            }
        }
        None => Destination::Chat { id: None },
    };
    if let Err(error) = open_destination(app, destination) {
        tracing::warn!(%error, "cannot open notification window");
    }
}

#[cfg(desktop)]
pub(crate) fn open_destination(app: &AppHandle, destination: Destination) -> tauri::Result<()> {
    use tauri::{Emitter, Manager};
    let label = destination.window();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        PENDING.lock().unwrap_or_else(|e| e.into_inner()).insert(label, destination);
        if handle.get_webview_window(label).is_none() {
            if label == "chat_ui" {
                crate::window::create_chat_ui_window(&handle);
            } else {
                crate::window::create_butler_experiment_window(&handle);
            }
        }
        if let Some(window) = handle.get_webview_window(label) {
            if label == "chat_ui" {
                crate::window::open_chat_ui_window_inner(&handle, &window);
            } else {
                crate::window::open_butler_experiment_window_inner(&handle, &window);
            }
            let _ = handle.emit_to(label, "notification-destination-ready", ());
        }
    })
}

pub(crate) fn show(app: &AppHandle, conversation: Option<i64>, title: String, body: String, reply_sound: bool) {
    show_buttons(app, conversation, title, body, reply_sound, Vec::new());
}

pub(crate) fn show_with_kind(
    app: &AppHandle,
    conversation: Option<i64>,
    title: String,
    body: String,
    reply_sound: bool,
    kind: &'static str,
) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "android")]
        {
            let _ = reply_sound;
            if let Err(error) = crate::mobile_native::show_android_conversation_notification(
                &app,
                conversation,
                &title,
                &body,
                kind,
            ) {
                tracing::warn!(?conversation, kind, %error, "cannot show android conversation notification");
            }
            return;
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = kind;
            if let Err(error) = show_native(&app, conversation, &title, &body, reply_sound, &[]) {
                tracing::warn!(?conversation, %error, "cannot show conversation notification");
            }
        }
    });
}

fn show_buttons(app: &AppHandle, conversation: Option<i64>, title: String, body: String, reply_sound: bool, buttons: Vec<NativeButton>) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(error) = show_native(&app, conversation, &title, &body, reply_sound, &buttons) {
            tracing::warn!(?conversation, %error, "cannot show conversation notification");
        }
    });
}

#[cfg(target_os = "windows")]
fn show_native(app: &AppHandle, conversation: Option<i64>, title: &str, body: &str, reply_sound: bool, buttons: &[NativeButton]) -> anyhow::Result<()> {
    use tauri_winrt_notification::{Sound, Toast};
    // Match the Tauri notification plugin's identity for unpackaged development builds.
    let exe = tauri::utils::platform::current_exe()?;
    let development = exe.parent().is_some_and(|p| p.ends_with("target/debug") || p.ends_with("target/release"));
    let app_id = if development { Toast::POWERSHELL_APP_ID } else { &app.config().identifier };
    let handle = app.clone();
    let mut toast = Toast::new(app_id).title(title).text1(body).sound(reply_sound.then_some(Sound::Default));
    for button in buttons {
        // The WinRT crate escapes text nodes but interpolates button labels into XML attributes.
        let label = button.label.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
            .replace('\'', "&apos;").replace('"', "&quot;");
        toast = toast.add_button(&label, &button.key);
    }
    toast.on_activated(move |action| {
        match action { Some(key) => approval::clicked(&handle, conversation, &key), None => activate(&handle, conversation) }
        Ok(())
    })
        .show().map_err(|e| anyhow::anyhow!("{e}"))
}

#[cfg(target_os = "linux")]
fn show_native(app: &AppHandle, conversation: Option<i64>, title: &str, body: &str, reply_sound: bool, buttons: &[NativeButton]) -> anyhow::Result<()> {
    let mut notification = notify_rust::Notification::new();
    notification.summary(title).body(body).auto_icon().action("default", "打开会话");
    for button in buttons { notification.action(&button.key, &button.label); }
    if reply_sound { notification.sound_name("message-new-instant"); }
    notification.show()?.wait_for_action(|action| {
        if action == "default" { activate(app, conversation); } else { approval::clicked(app, conversation, action); }
    });
    Ok(())
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos::show_native;
#[cfg(target_os = "macos")]
pub(crate) use macos::initialize_macos;

#[cfg(mobile)]
fn show_native(app: &AppHandle, conversation: Option<i64>, title: &str, body: &str, _reply_sound: bool, _buttons: &[NativeButton]) -> anyhow::Result<()> {
    #[cfg(target_os = "android")]
    {
        crate::mobile_native::show_android_conversation_notification(
            app,
            conversation,
            title,
            body,
            "completion",
        )
        .map_err(|e| anyhow::anyhow!("{e}"))?;
        return Ok(());
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = conversation;
        use tauri_plugin_notification::NotificationExt;
        app.notification().builder().title(title).body(body).show()?;
        Ok(())
    }
}

#[cfg(all(test, desktop))]
#[path = "conversation_notification_tests.rs"]
mod tests;
