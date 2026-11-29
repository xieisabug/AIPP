use std::ffi::{c_char, CStr, CString};
use super::NativeButton;
use std::sync::OnceLock;
use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

static APP: OnceLock<AppHandle> = OnceLock::new();
static BUNDLED: OnceLock<bool> = OnceLock::new();

extern "C" {
    fn aipp_install_notification_delegate() -> bool;
    fn aipp_send_conversation_notification(id: i64, title: *const c_char, body: *const c_char, sound: bool, buttons: *const c_char);
    fn aipp_forget_approval_category(ticket: *const c_char);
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

#[no_mangle]
extern "C" fn aipp_approval_ticket_live(id: *const c_char) -> bool {
    if id.is_null() { return false; }
    let id = unsafe { CStr::from_ptr(id) }.to_str().ok().and_then(|s| uuid::Uuid::parse_str(s).ok());
    id.is_some_and(super::approval::is_live)
}

#[no_mangle]
extern "C" fn aipp_click_approval_button(id: i64, key: *const c_char) {
    if key.is_null() { return; }
    if let (Some(app), Ok(key)) = (APP.get(), unsafe { CStr::from_ptr(key) }.to_str()) {
        super::approval::clicked(app, (id > 0).then_some(id), key);
    }
}

pub(super) fn forget_category(ticket: uuid::Uuid) {
    if BUNDLED.get() == Some(&true) {
        let ticket = CString::new(ticket.to_string()).expect("UUID is ASCII");
        unsafe { aipp_forget_approval_category(ticket.as_ptr()) };
    }
}

pub(super) fn show_native(app: &AppHandle, id: Option<i64>, title: &str, body: &str, sound: bool, buttons: &[NativeButton]) -> anyhow::Result<()> {
    // A bare cargo-run executable has no application identity in UserNotifications.
    if BUNDLED.get() != Some(&true) {
        let notification = app.notification().builder().title(title).body(body);
        let notification = if sound { notification.sound("Ping") } else { notification };
        notification.show()?;
        return Ok(());
    }
    let title = CString::new(title.replace('\0', " "))?;
    let body = CString::new(body.replace('\0', " "))?;
    let buttons = CString::new(serde_json::to_string(buttons)?)?;
    // The native function copies all strings before returning.
    unsafe { aipp_send_conversation_notification(id.unwrap_or(0), title.as_ptr(), body.as_ptr(), sound, buttons.as_ptr()) };
    Ok(())
}
