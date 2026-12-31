//! Local, bounded diagnostics. Only fixed labels and numbers cross the writer
//! boundary. Never pass instructions, window names, tool arguments or media.
use super::session::Version;
use serde_json::{json, Value};

#[cfg(target_os = "macos")]
static LOG: std::sync::OnceLock<std::sync::mpsc::SyncSender<Value>> = std::sync::OnceLock::new();

#[cfg(target_os = "macos")]
pub(super) fn init(app: &tauri::AppHandle) {
    use tauri::Manager;
    if LOG.get().is_some() { return; }
    let Ok(dir) = app.path().app_local_data_dir() else { return };
    let (sender, receiver) = std::sync::mpsc::sync_channel(256);
    let started = std::thread::Builder::new().name("cua-diagnostics".into()).spawn(move || {
        let mut log = crate::diagnostic_files::LogFiles::with_prefix(dir.join("diagnostics"), "cua-");
        for entry in receiver {
            if let Err(error) = log.write(&entry) {
                tracing::warn!(kind = ?error.kind(), "CUA diagnostics unavailable");
            }
        }
    });
    if started.is_ok() { let _ = LOG.set(sender); }
}

fn event(version: Version, stage: &'static str, reason: Option<&'static str>, metrics: &[(&'static str, u64)]) -> Value {
    let mut row = json!({
        "event":"cua", "session":version.session_id, "scope":version.scope_epoch,
        "turn":version.turn_rev, "stage":stage,
    });
    if let Some(reason) = reason {
        row["reason"] = json!(reason);
    }
    for &(key, value) in metrics {
        row[key] = json!(value);
    }
    row
}

fn emit(version: Version, stage: &'static str, row: Value) {
    // The encrypted archive can mirror public metrics, never the other way around.
    if !matches!(stage, "context_error" | "speech_detected") {
        super::replay::save(version, stage, || row.clone());
    }
    #[cfg(windows)]
    crate::memory_diagnostics::record(row);
    #[cfg(target_os = "macos")]
    {
        let mut row = row;
        row["time"] = json!(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
        if let Some(fields) = row.as_object_mut() {
            for key in ["px", "py", "to_x", "to_y"] { fields.remove(key); }
        }
        if let Some(sender) = LOG.get() { let _ = sender.try_send(row.clone()); }
        tracing::debug!(target: "cua", %row, "实时协助");
        if matches!(stage, "capture_paused" | "locate_failed" | "action_failed" | "applied"
            | "target_unresolved" | "mac_target" | "mac_ax_press" | "mac_activated" | "mac_pointer"
            | "mac_mouse_down" | "mac_ax_type" | "mac_keyboard")
        {
            unsafe extern "C" {
                fn aipp_cua_diagnostic(event: *const std::ffi::c_char);
            }
            if let Ok(event) = std::ffi::CString::new(row.to_string()) {
                unsafe { aipp_cua_diagnostic(event.as_ptr()) };
            }
        }
    }
}

pub(crate) fn record(version: Version, stage: &'static str, metrics: &[(&'static str, u64)]) {
    emit(version, stage, event(version, stage, None, metrics));
}

pub(super) fn status(version: Version, stage: &'static str, reason: &'static str) {
    emit(version, stage, event(version, stage, Some(reason), &[]));
}

pub(super) fn timed(version: Version, stage: &'static str, reason: &'static str, start: std::time::Instant) {
    emit(version, stage, event(version, stage, Some(reason), &[
        ("elapsed_ms", start.elapsed().as_millis() as u64),
    ]));
}

// Extract structured fields before genai formats its error with URLs, bodies or request payloads.
#[derive(Clone, Copy)]
pub(super) struct ModelFailure {
    pub kind: &'static str,
    pub status: Option<u16>,
}

impl ModelFailure {
    pub fn from_api(error: &genai::Error) -> Self {
        use genai::{webc, Error};
        if let Error::StreamResponseNotSse { status, .. } = error {
            return Self { kind: "not_sse", status: Some(status.as_u16()) };
        }
        if let Some(status) = error.status() {
            return Self { kind: "http", status: Some(status.as_u16()) };
        }
        let kind = match error {
            Error::WebModelCall { webc_error, .. } | Error::WebAdapterCall { webc_error, .. } => {
                match webc_error {
                    webc::Error::Reqwest(e) if e.is_timeout() => "transport_timeout",
                    webc::Error::Reqwest(e) if e.is_connect() => "connect",
                    webc::Error::Reqwest(_) => "transport",
                    _ => "response_format",
                }
            }
            Error::WebStream { .. } => "stream_interrupted",
            Error::StreamParse { .. } | Error::ChatResponseGeneration { .. } => "response_format",
            Error::ChatResponse { .. } => "provider_event",
            _ => "model_request",
        };
        Self { kind, status: None }
    }

    fn row(&self, version: Version, stage: &'static str, metrics: &[(&'static str, u64)]) -> Value {
        let mut row = event(version, stage, Some(self.kind), metrics);
        if let Some(status) = self.status {
            row["http_status"] = json!(status);
        }
        row
    }

    pub fn record(&self, version: Version, stage: &'static str, metrics: &[(&'static str, u64)]) {
        emit(version, stage, self.row(version, stage, metrics));
    }

    pub fn message(&self, model: &str) -> String {
        if self.kind == "not_sse" {
            return format!("{model}返回的不是事件流（HTTP {}），请检查接口的流式响应设置", self.status.unwrap_or_default());
        }
        if let Some(code) = self.status {
            let hint = match code {
                401 | 403 => "请检查账号认证和模型权限",
                413 => "请求过大，请缩小共享范围或缩短语音",
                429 => "请检查限流和剩余额度",
                408 | 504 => "服务端等待超时，请稍后重试",
                500..=599 => "服务端暂时不可用，请稍后重试",
                _ => "请检查模型和接口设置",
            };
            return format!("{model}请求失败（HTTP {code}），{hint}");
        }
        let cause = match self.kind {
            "connect" => "连接失败，请检查网络和接口地址",
            "transport_timeout" => "网络请求超时",
            "transport" => "网络传输失败",
            "stream_interrupted" => "响应流中断，请核对已执行的操作",
            "response_format" => "响应格式无法解析",
            "provider_event" => "在响应流中返回了错误",
            _ => "请求失败，未收到 HTTP 状态码",
        };
        format!("{model}{cause}")
    }
}

#[cfg(all(windows, debug_assertions))]
pub(super) fn received(version: Version, packet: &Value) {
    if let Some(row) = packet_event(version, packet) {
        crate::memory_diagnostics::record(row);
    }
}

#[cfg(any(test, all(windows, debug_assertions)))]
fn packet_event(version: Version, packet: &Value) -> Option<Value> {
    let stage = match packet["type"].as_str() {
        Some("response.tool_call.begin") => "tool_begin",
        Some("response.tool_call.done") => "tool_done",
        Some("response.spoken.end") => "speech_end",
        Some("response.unit.started") => "unit_started",
        Some("response.unit.committed") => "unit_committed",
        _ => return None,
    };
    let reason = match packet["call"]["name"].as_str() {
        Some("act") => match packet["call"]["arguments"]["kind"].as_str() {
            Some("click") => "click",
            Some("type") => "type",
            Some("key") => "key",
            _ => "act",
        },
        Some("annotate") => "annotate",
        Some("clear_annotations") => "clear_annotations",
        Some("inspect_ui") => "inspect_ui",
        Some("see_screen") => "see_screen",
        Some("point_screen") => "point_screen",
        Some("operate_screen") => "operate_screen",
        _ => match packet["reason"].as_str() {
            Some("listen") => "listen",
            Some("turn_eos") => "turn_eos",
            Some("slot_eos") => "slot_eos",
            Some("slot_end") => "slot_end",
            _ => "other",
        },
    };
    let mut row = event(version, stage, Some(reason), &[]);
    if let Some(unit) = packet["unit_index"].as_u64() {
        row["unit"] = json!(unit);
    }
    row["parse_error"] = json!(!packet["error"].is_null());
    if stage == "tool_done" {
        let args = match &packet["call"]["arguments"] {
            Value::String(s) => serde_json::from_str::<Value>(s).ok(),
            other => Some(other.clone()),
        };
        if let Some(args) = args {
            let pt = args["point"].as_array().or_else(|| args["primary"].as_array());
            if let Some(arr) = pt {
                if let (Some(x), Some(y)) = (arr.first().and_then(Value::as_f64), arr.get(1).and_then(Value::as_f64)) {
                    row["raw_x"] = json!(x.round() as i64);
                    row["raw_y"] = json!(y.round() as i64);
                }
            }
            if let Some(arr) = args["to"].as_array() {
                if let (Some(x), Some(y)) = (arr.first().and_then(Value::as_f64), arr.get(1).and_then(Value::as_f64)) {
                    row["raw_to_x"] = json!(x.round() as i64);
                    row["raw_to_y"] = json!(y.round() as i64);
                }
            }
        }
    }
    Some(row)
}

#[cfg(test)]
#[path = "diagnostics_tests.rs"]
mod tests;
