//! Windows only. The writer lives outside the renderer. Never enqueue a message,
//! event payload, URL, command line or error text: only counters and fixed labels.
use crate::db::conversation_db::MessageDetail;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{mpsc::{self, SyncSender}, OnceLock},
    time::{Duration, Instant, SystemTime},
};
use tauri::{Manager, Runtime};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, ProcessFailedEventHandler};
use windows_core::Interface;
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::{ProcessStatus::*, Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION}},
};

const SAMPLE: Duration = Duration::from_secs(30);
const SEGMENT: u64 = 2 * 1024 * 1024;
const LIMIT: u64 = 50 * 1024 * 1024;
const KEEP: Duration = Duration::from_secs(7 * 86400);
static LOG: OnceLock<SyncSender<Value>> = OnceLock::new();

fn record(mut event: Value) {
    if let Some(tx) = LOG.get() {
        event["time"] = json!(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
        // Never stall the UI or hold up a response if disk I/O falls behind.
        let _ = tx.try_send(event);
    }
}

fn window_kind(label: &str) -> &'static str {
    match label {
        "chat_ui" => "chat_ui",
        "butler_experiment" => "butler_experiment",
        "ask" => "ask",
        "config" => "config",
        "main" => "main",
        _ => "other",
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SnapshotAction {
    Heap, Open, Refresh, Prefetch, SkipOversized, Hit, Store, Oversized, Evict,
    Invalidate, Clear, Failed, Received,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SnapshotEvent {
    action: SnapshotAction,
    conversation_id: Option<i64>,
    entries: u32,
    cache_chars: u64,
    snapshot_chars: Option<u64>,
    elapsed_ms: Option<u64>,
    heap_used: Option<u64>,
    heap_limit: Option<u64>,
}

#[tauri::command]
pub(crate) fn record_snapshot_event(webview: tauri::Webview, event: SnapshotEvent) {
    record(json!({"event":"cache", "window":window_kind(webview.label()), "data":event}));
}

#[derive(Default, Serialize)]
struct SnapshotSize {
    messages: usize,
    attachments: usize,
    content_bytes: usize,
    metadata_bytes: usize,
    attachment_bytes: usize,
    tool_bytes: usize,
}

impl SnapshotSize {
    fn add(&mut self, messages: &[MessageDetail]) {
        for m in messages {
            self.messages += 1;
            self.content_bytes += m.content.len();
            self.metadata_bytes += m.metadata_json.as_ref().map_or(0, String::len);
            self.tool_bytes += m.tool_calls_json.as_ref().map_or(0, String::len);
            self.attachments += m.attachment_list.len();
            for a in &m.attachment_list {
                self.attachment_bytes += a.attachment_content.as_ref().map_or(0, String::len)
                    + a.attachment_url.as_ref().map_or(0, String::len);
            }
            self.add(&m.regenerate);
        }
    }
}

pub(crate) fn snapshot_ready(id: i64, messages: &[MessageDetail], elapsed: Duration) {
    let mut size = SnapshotSize::default();
    size.add(messages);
    // Count the projected fields before IPC, without serializing the conversation a second time.
    record(json!({"event":"snapshot", "conversationId":id, "ms":elapsed.as_millis(), "size":size}));
}

pub(crate) fn init<R: Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::new("memory-diagnostics")
        .setup(|app, _| {
            if let Ok(dir) = app.path().app_local_data_dir() {
                let (tx, rx) = mpsc::sync_channel(256);
                let handle = app.clone();
                let started = std::thread::Builder::new().name("memory-diagnostics".into())
                    .spawn(move || run(handle, dir.join("diagnostics"), rx));
                if started.is_ok() {
                    let _ = LOG.set(tx);
                    record(json!({"event":"start", "version":app.package_info().version.to_string(),
                        "pid":std::process::id()}));
                }
            }
            Ok(())
        })
        .on_webview_ready(|webview| {
            let window = window_kind(webview.label());
            // WebView2 callbacks must be installed on the WebView's own thread.
            let result = webview.with_webview(move |platform| unsafe {
                let callback = ProcessFailedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND(-1);
                        let _ = args.ProcessFailedKind(&mut kind);
                        let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON(-1);
                        let mut exit = 0;
                        let mut exit_code = None;
                        if let Ok(extra) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
                            let _ = extra.Reason(&mut reason);
                            if extra.ExitCode(&mut exit).is_ok() {
                                exit_code = Some(exit as u32);
                            }
                        }
                        record(json!({"event":"process_failed","window":window,"kind":kind.0,
                            "reason":reason.0, "exitCode":exit_code,
                            "oom":reason == COREWEBVIEW2_PROCESS_FAILED_REASON_OUT_OF_MEMORY
                                || exit_code == Some(0xe0000008)}));
                    }
                    Ok(())
                }));
                // The registration lives exactly as long as this core. No reference to it is captured.
                let mut token = 0;
                let registered = platform.controller().CoreWebView2()
                    .and_then(|core| core.add_ProcessFailed(&callback, &mut token));
                record(json!({"event":"webview_ready", "window":window, "watching":registered.is_ok()}));
            });
            if result.is_err() {
                record(json!({"event":"watch_failed","window":window}));
            }
        })
        .build()
}

// Renderers may be shared across windows. Enumerate the application's WebView2 environment,
// never attribute an individual renderer to a window by guessing from the process order.
fn sample<R: Runtime>(app: &tauri::AppHandle<R>) {
    let view = app.get_webview_window("chat_ui").or_else(|| app.webview_windows().into_values().next());
    let Some(view) = view else { return };
    let result = view.with_webview(|platform| {
        // Only COM enumeration needs the UI thread. Query memory counters on the worker.
        record(json!({"event":"memory", "pids":renderer_ids(&platform.environment()).ok()}));
    });
    if result.is_err() {
        record(json!({"event":"sample_failed"}));
    }
}

fn renderer_ids(env: &ICoreWebView2Environment) -> windows_core::Result<Vec<u32>> {
    // SAFETY: called on the WebView thread, with valid output pointers.
    unsafe {
        let infos = env.cast::<ICoreWebView2Environment8>()?.GetProcessInfos()?;
        let mut count = 0;
        infos.Count(&mut count)?;
        let mut ids = Vec::new();
        for index in 0..count {
            let info = infos.GetValueAtIndex(index)?;
            let mut kind = COREWEBVIEW2_PROCESS_KIND(-1);
            info.Kind(&mut kind)?;
            if kind == COREWEBVIEW2_PROCESS_KIND_RENDERER {
                let mut pid = 0;
                info.ProcessId(&mut pid)?;
                if pid > 0 { ids.push(pid as u32); }
            }
        }
        Ok(ids)
    }
}

fn process_memory(pid: u32) -> Value {
    // SAFETY: PROCESS_MEMORY_COUNTERS_EX starts with the base structure; cb identifies
    // the extended layout. Query rights only. The process may have exited since enumeration.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !handle.is_null() {
            let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
            let mut m = PROCESS_MEMORY_COUNTERS_EX { cb:size, ..Default::default() };
            let ok = GetProcessMemoryInfo(handle, (&raw mut m).cast(), size);
            CloseHandle(handle);
            if ok != 0 {
                return json!({"pid":pid, "private":m.PrivateUsage, "workingSet":m.WorkingSetSize,
                    "peakWorkingSet":m.PeakWorkingSetSize, "peakCommit":m.PeakPagefileUsage});
            }
        }
    }
    json!({"pid":pid,"unavailable":true})
}

fn system_memory() -> Option<Value> {
    let size = std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32;
    let mut m = PERFORMANCE_INFORMATION { cb:size, ..Default::default() };
    // SAFETY: m is a writable buffer of exactly size bytes.
    if unsafe { GetPerformanceInfo(&mut m, size) } == 0 { return None; }
    Some(json!({"available":m.PhysicalAvailable * m.PageSize, "commit":m.CommitTotal * m.PageSize,
        "commitLimit":m.CommitLimit * m.PageSize}))
}

fn run<R: Runtime>(app: tauri::AppHandle<R>, dir: PathBuf, rx: mpsc::Receiver<Value>) {
    let mut sink = LogFiles::new(dir);
    let mut next = Instant::now() + Duration::from_secs(3);
    let mut last = Instant::now();
    loop {
        let mut sample_now = false;
        match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(mut event) => {
                if event["event"] == "memory" {
                    let processes = event["pids"].as_array().map(|ids| {
                        ids.iter().filter_map(Value::as_u64).map(|id| process_memory(id as u32)).collect::<Vec<_>>()
                    });
                    event["renderers"] = json!(processes);
                    event["system"] = json!(system_memory());
                }
                sample_now = event["event"] == "process_failed"
                    || (event["event"] == "snapshot" && last.elapsed() >= Duration::from_secs(1));
                if let Err(error) = sink.write(&event) {
                    tracing::warn!(kind = ?error.kind(), "memory diagnostics unavailable");
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if sample_now || Instant::now() >= next {
            sample(&app);
            last = Instant::now();
            next = last + SAMPLE;
        }
    }
}

struct LogFiles {
    dir: PathBuf,
    current: Option<File>,
    bytes: u64,
    day: chrono::NaiveDate,
}

impl LogFiles {
    fn new(dir: PathBuf) -> Self {
        Self { dir, current: None, bytes: 0, day: chrono::Utc::now().date_naive() }
    }

    fn write(&mut self, event: &Value) -> io::Result<()> {
        let mut line = serde_json::to_vec(event)?;
        line.push(b'\n');
        let now = chrono::Utc::now();
        if self.current.is_none() || self.day != now.date_naive() || self.bytes + line.len() as u64 > SEGMENT {
            self.current = None;
            fs::create_dir_all(&self.dir)?;
            prune(&self.dir)?;
            let path = self.dir.join(format!("memory-{}-{}.jsonl", now.timestamp_millis(), std::process::id()));
            self.current = Some(OpenOptions::new().create_new(true).write(true).open(path)?);
            self.bytes = 0;
            self.day = now.date_naive();
        }
        if let Some(file) = &mut self.current {
            file.write_all(&line)?;
            self.bytes += line.len() as u64;
        }
        Ok(())
    }
}

// Reserve a full segment on rotation, so no directory scan is needed on the hot path.
fn prune(dir: &Path) -> io::Result<()> {
    let mut files = Vec::new();
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name();
        let name = name.to_string_lossy();
        let Some(stem) = name.strip_prefix("memory-").and_then(|s| s.strip_suffix(".jsonl")) else { continue };
        let Some((ts, pid)) = stem.split_once('-') else { continue };
        if ts.parse::<u64>().is_err() || pid.parse::<u32>().is_err() || !item.file_type()?.is_file() {
            continue;
        }
        let meta = item.metadata()?;
        files.push((meta.modified()?, meta.len(), item.path()));
    }
    files.sort_by_key(|(modified, _, _)| std::cmp::Reverse(*modified));
    let mut bytes = SEGMENT;
    let now = SystemTime::now();
    for (modified, len, path) in files {
        if now.duration_since(modified).unwrap_or_default() >= KEEP || bytes.saturating_add(len) > LIMIT {
            fs::remove_file(path)?;
        } else {
            bytes += len;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "memory_diagnostics_tests.rs"]
mod tests;
