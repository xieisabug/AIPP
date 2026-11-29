use std::ffi::{c_char, CString};
use std::sync::OnceLock;
use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

static APP: OnceLock<AppHandle> = OnceLock::new();
static BUNDLED: OnceLock<bool> = OnceLock::new();

extern "C" {
    fn aipp_install_notification_delegate() -> bool;
    fn aipp_send_conversation_notification(id: i64, title: *const c_char, body: *const c_char, sound: bool);
}

pub(crate) fn initialize_macos(app: &AppHandle) {
    let _ = APP.set(app.clone());
    // Install at launch so Notification Center can deliver responses to earlier notifications.
    let _ = BUNDLED.set(unsafe { aipp_install_notification_delegate() });
}

#[no_mangle]
extern "C" fn aipp_open_notification_conversation(id: i64) {
    if let Some(app) = APP.get() {
        super::activate(app, (id > 0).then_some(id));
    }
}

pub(super) fn show_native(app: &AppHandle, id: Option<i64>, title: &str, body: &str, sound: bool) -> anyhow::Result<()> {
    // A bare cargo-run executable has no application identity in UserNotifications.
    if BUNDLED.get() != Some(&true) {
        let notification = app.notification().builder().title(title).body(body);
        let notification = if sound { notification.sound("Ping") } else { notification };
        notification.show()?;
        return Ok(());
    }
    let title = CString::new(title.replace('\0', " "))?;
    let body = CString::new(body.replace('\0', " "))?;
    // The native function copies both strings before returning.
    unsafe { aipp_send_conversation_notification(id.unwrap_or(0), title.as_ptr(), body.as_ptr(), sound) };
    Ok(())
}
