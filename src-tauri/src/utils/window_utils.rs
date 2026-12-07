use crate::api::ai::events::{
    ConversationEvent, ConversationListActivityEvent, ErrorNotificationPayload,
    CONVERSATION_LIST_ACTIVITY_EVENT, ERROR_NOTIFICATION_EVENT,
};
use tauri::{Emitter, Manager, Window};

/// 检查主要聊天相关窗口是否有任何一个聚焦
/// 如果有任何一个窗口聚焦，返回true；否则返回false
pub fn is_chat_or_ask_window_focused(app_handle: &tauri::AppHandle) -> bool {
    #[cfg(target_os = "android")]
    {
        if let Some(foreground) = crate::mobile_native::is_android_app_in_foreground(app_handle) {
            return foreground;
        }
    }

    for label in ["ask", "chat_ui", "butler_experiment"] {
        if let Some(window) = app_handle.get_webview_window(label) {
            if let Ok(is_visible) = window.is_visible() {
                if is_visible {
                    if let Ok(is_focused) = window.is_focused() {
                        if is_focused {
                            return true;
                        }
                    }
                }
            }
        }
    }

    false
}

/// 指定窗口是否可见且聚焦。
pub fn is_window_focused(app_handle: &tauri::AppHandle, label: &str) -> bool {
    app_handle.get_webview_window(label).is_some_and(|window| {
        window.is_visible().unwrap_or(false) && window.is_focused().unwrap_or(false)
    })
}

/// 智能发送错误到合适的窗口
/// Butler 请求的错误直接返回 Butler 窗口，避免被预创建的隐藏 ChatUI 截走
/// 如果 ChatUI 窗口存在（不管是否可见），只发送给 ChatUI（不发送给 Ask 窗口）
/// 否则发送给 Ask 窗口，并附带 conversation_id 以便前端过滤
pub fn send_error_to_appropriate_window(
    window: &Window,
    error_message: &str,
    conversation_id: Option<i64>,
) {
    let payload =
        ErrorNotificationPayload { conversation_id, error_message: error_message.to_string() };

    if window.label() == "butler_experiment" {
        let _ = window.emit(ERROR_NOTIFICATION_EVENT, &payload);
        return;
    }

    // 获取 ChatUI 窗口
    if let Some(chat_ui_window) = window.app_handle().get_webview_window("chat_ui") {
        // ChatUI 窗口存在，只发送错误给 ChatUI，不发送给 Ask 窗口
        // 不再检查 is_visible，因为用户说只要 chat 窗口打开了就不在 ask 显示
        let _ = chat_ui_window.emit(ERROR_NOTIFICATION_EVENT, &payload);
        return;
    }

    // ChatUI 窗口不存在，发送给 Ask 窗口
    if let Some(ask_window) = window.app_handle().get_webview_window("ask") {
        let _ = ask_window.emit(ERROR_NOTIFICATION_EVENT, &payload);
    } else {
        // 回退到全局广播（保险起见）
        let _ = window.emit(ERROR_NOTIFICATION_EVENT, &payload);
    }
}

/// 向对话相关窗口发送对话事件
/// 同时向 ask、chat_ui 和 butler_experiment 窗口发送对话事件，确保所有相关界面都能收到通知
pub fn send_conversation_event_to_chat_windows<R: tauri::Runtime>(
    app_handle: &tauri::AppHandle<R>,
    conversation_id: i64,
    event: ConversationEvent,
) {
    crate::api::butler_progress::observe(conversation_id, &event, None);
    #[cfg(desktop)]
    crate::host_bridge::chat::changed(conversation_id);
    let event_name = format!("conversation_event_{}", conversation_id);

    for label in ["ask", "chat_ui", "butler_experiment"] {
        if let Some(window) = app_handle.get_webview_window(label) {
            let _ = window.emit(&event_name, &event);
        }
    }
}

/// 向 ChatUI 侧边栏对话列表发送活动状态更新
pub fn emit_conversation_list_activity(
    app_handle: &tauri::AppHandle,
    event: ConversationListActivityEvent,
) {
    if let Some(window) = app_handle.get_webview_window("chat_ui") {
        let _ = window.emit(CONVERSATION_LIST_ACTIVITY_EVENT, &event);
    }
}
