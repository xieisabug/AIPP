//! Decoupled Full-Duplex CUA runtime:
//! - System 1 (Voice): MiniCPM-o 5.5 in pure `Mode::Audio` full-duplex (zero video tokens, zero visual hallucination)
//! - System 2 (Vision & Action): User-selected vision-capable LLM receiving 720p HD WGC captures + local UIA tree
use super::{
    capture::{self, CaptureUpdate, Frame},
    diagnostics as diag, input,
    session::{Phase, Version},
    source::{Bounds, Source},
    tools::{self, VoiceTool},
    vision::{self, VisionModel},
    windows, Desktop, Runtime, BAR,
};
use crate::modelbest::{
    audio::Audio,
    protocol::{self, Mode},
    realtime::{connect, ping, receive, send},
    DuplexModel,
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::{
    sync::{mpsc, Notify},
    time::{interval, timeout, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

const MAX_TRACKED_CALLS: usize = 128;
const ACTION_PULSE_TTL: Duration = Duration::from_millis(3500);

pub struct Live {
    pub source: Source,
    pub model: DuplexModel,
    pub vision: VisionModel,
    pub cancel: CancellationToken,
    pub epoch: Arc<AtomicU64>,
    pub audio: Option<Arc<Audio>>,
    pub current: Option<Arc<Frame>>,
    pub scale: f64,
    pub ink: Option<Value>,
    pub ink_updated: Option<Instant>,
    pub pending_events: VecDeque<(String, String)>,
    pub wake: Arc<Notify>,
    pub message: String,
    pub notice: String,
    pub paused_notice: Option<String>,
    pub has_instruction: bool,
    pub sequence: tools::Sequence,
    previous_focus: Option<(isize, u32, u64)>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Live {
    fn new(source: Source, model: DuplexModel, vision: VisionModel) -> Self {
        Self {
            source,
            model,
            vision,
            cancel: CancellationToken::new(),
            epoch: Arc::default(),
            audio: None,
            current: None,
            scale: 1.,
            ink: None,
            ink_updated: None,
            pending_events: VecDeque::new(),
            wake: Arc::new(Notify::new()),
            message: String::new(),
            notice: String::new(),
            paused_notice: None,
            has_instruction: false,
            sequence: tools::Sequence::default(),
            previous_focus: None,
        }
    }

    pub fn fresh(&self) -> Self {
        Self::new(self.source.clone(), self.model.clone(), self.vision.clone())
    }

    pub fn restore_focus(&self) {
        if self.source.window.is_some() {
            let _ = self.source.focus();
        } else if let Some(target) = self.previous_focus {
            let hwnd = ::windows::Win32::Foundation::HWND(target.0 as _);
            if self.source.focus_target(target.0) == Some(target) {
                unsafe {
                    let _ = ::windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd);
                }
            }
        }
    }

    /// Explicit user stop/reset: cancels in-flight actions, clears ink, stops playback.
    pub fn interrupt(&mut self) {
        self.ink = None;
        self.ink_updated = None;
        self.has_instruction = false;
        self.sequence = tools::Sequence::default();
        self.epoch.fetch_add(1, Ordering::SeqCst);
        if let Some(audio) = &self.audio {
            audio.stop_playing();
        }
        self.pending_events.clear();
        self.message.clear();
        self.notice.clear();
    }

    /// Soft voice barge-in: silences AI playback immediately and cancels any running
    /// multi-step operation so the user can redirect immediately.
    pub fn barge_in_playback(&mut self) {
        if let Some(audio) = &self.audio {
            audio.stop_playing();
        }
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.message.clear();
    }
}

pub fn select(
    desktop: &Desktop,
    app: &AppHandle,
    id: &str,
    others: &[String],
    expected_model: Option<&str>,
    expected_vision: Option<&str>,
) -> Result<Live, String> {
    let source = Source::choose(&desktop.candidates, id, others)?;
    source.bounds()?;
    let model = crate::modelbest::configured(app)?;
    if expected_model != Some(model.value().as_str()) {
        return Err("全双工语音模型已变化，请刷新后重新选择共享范围".into());
    }
    let vision = vision::configured(app)?;
    if let Some(expected) = expected_vision {
        if expected != vision.value() {
            return Err("实时协助视觉模型已变化，请刷新后重新选择共享范围".into());
        }
    }
    Ok(Live::new(source, model, vision))
}

pub fn launch(app: &AppHandle, desktop: &mut Desktop, version: Version) {
    let live = desktop.live.as_ref().unwrap();
    diag::record(
        version,
        "launch",
        &[
            ("window", live.source.window.is_some() as u64),
            ("monitors", live.source.regions().count() as u64),
        ],
    );
    let cancel = live.cancel.clone();
    let epoch = live.epoch.clone();
    let source = live.source.clone();
    let model = live.model.clone();
    let vision = live.vision.clone();
    let conversation_id = desktop.session.owner;
    let wake = live.wake.clone();
    let app = app.clone();
    if source.window.is_some() {
        let _ = source.focus();
    }
    tauri::async_runtime::spawn(async move {
        let result = run(&app, version, conversation_id, source, model, vision, epoch, wake, cancel.clone()).await;
        diag::record(
            version,
            "stream_end",
            &[("failed", result.is_err() as u64), ("cancelled", cancel.is_cancelled() as u64)],
        );
        if cancel.is_cancelled() && result.is_ok() {
            return;
        }
        cancel.cancel();
        let runtime = app.state::<Runtime>();
        let mut d = runtime.0.lock().await;
        if d.session.version.session_id != version.session_id {
            return;
        }
        if let Some(live) = d.live.as_mut() {
            live.audio = None;
            live.current = None;
            live.interrupt();
            live.notice = result.err().unwrap_or_else(|| "连接已断开".into());
            d.session.voice = false;
            d.session.phase = Phase::Disconnected;
            d.session.seq += 1;
            d.publish(&app);
        }
    });
}

fn control_handles(app: &AppHandle) -> Vec<isize> {
    app.webview_windows()
        .into_iter()
        .filter(|(label, _)| super::is_cua_window(label))
        .filter_map(|(_, win)| win.hwnd().ok().map(|h| h.0 as isize))
        .collect()
}

#[cfg(test)]
struct Sent {
    version: Version,
    frame: Arc<Frame>,
}

#[cfg(test)]
fn tool_frame(
    origin: Option<Option<(Version, Arc<Frame>)>>,
    fallback: Option<Arc<Frame>>,
    session_id: u64,
    scope_epoch: u64,
) -> Option<Arc<Frame>> {
    match origin {
        Some(Some((ver, frame))) if ver.session_id == session_id && ver.scope_epoch == scope_epoch => {
            Some(frame)
        }
        None | Some(None) => fallback,
        _ => None,
    }
}

async fn report_failure(app: &AppHandle, version: Version, reason: &'static str) {
    diag::status(version, "rejected", reason);
    tracing::warn!(turn = version.turn_rev, reason, "CUA operation declined");
    let runtime = app.state::<Runtime>();
    let mut desktop = runtime.0.lock().await;
    if desktop.session.version.session_id == version.session_id && desktop.session.phase == Phase::Active {
        if let Some(live) = desktop.live.as_mut() {
            live.notice = reason.to_owned();
            desktop.session.seq += 1;
            desktop.publish(app);
        }
    }
}

#[cfg(test)]
#[derive(Default)]
struct History {
    sent: HashMap<String, Sent>,
    order: VecDeque<String>,
    consumed: Option<Sent>,
    last_index: Option<u64>,
}

#[cfg(test)]
impl History {
    fn record_sent(&mut self, key: String, sent: Sent) {
        self.sent.insert(key.clone(), sent);
        self.order.push_back(key);
        while self.order.len() > 16 {
            if let Some(oldest) = self.order.pop_front() {
                self.sent.remove(&oldest);
            }
        }
    }

    fn consume(&mut self, event: &Value) {
        let Some(index) = event["unit_index"].as_u64() else { return };
        if self.last_index.is_some_and(|n| index <= n) {
            return;
        }
        self.last_index = Some(index);
        if let Some(sent) = event["input_id"].as_str().and_then(|id| self.sent.remove(id)) {
            self.consumed = Some(sent);
        }
    }

    fn latest_frame(&self, session_id: u64, scope_epoch: u64) -> Option<Arc<Frame>> {
        self.consumed
            .as_ref()
            .filter(|s| s.version.session_id == session_id && s.version.scope_epoch == scope_epoch)
            .map(|s| s.frame.clone())
    }
}

struct BoundedCalls<V> {
    map: HashMap<String, V>,
    order: VecDeque<String>,
    cap: usize,
}

impl<V> BoundedCalls<V> {
    fn new(cap: usize) -> Self {
        Self { map: HashMap::new(), order: VecDeque::new(), cap }
    }

    fn insert(&mut self, key: String, val: V) {
        if !self.map.contains_key(&key) {
            self.order.push_back(key.clone());
        }
        self.map.insert(key, val);
        while self.order.len() > self.cap {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
    }

    fn get(&self, key: &str) -> Option<&V> {
        self.map.get(key)
    }

    fn contains(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }
}

// Sampled every 40 ms. Detects sustained near-end user speech during playback
// for instant local playback silence (barge-in) without hijacking model turns.
#[derive(Default)]
struct SpeechDetector {
    consecutive: u8,
    cooldown: u8,
}

impl SpeechDetector {
    fn update(&mut self, level: f32, playing_or_tail: bool) -> bool {
        if self.cooldown > 0 {
            self.cooldown -= 1;
        }
        let (threshold, ticks) = if playing_or_tail { (0.30, 5) } else { (0.08, 2) };
        if level < threshold {
            self.consecutive = 0;
            return false;
        }
        self.consecutive = self.consecutive.saturating_add(1);
        if self.consecutive < ticks || self.cooldown > 0 {
            return false;
        }
        self.consecutive = 0;
        self.cooldown = 12;
        true
    }
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;

#[cfg(debug_assertions)]
#[path = "probe.rs"]
pub(crate) mod probe;

// Runs Win32 foreground checks and audio DSP completely OUTSIDE the Desktop mutex.
async fn monitor_controls(app: &AppHandle, initial: Version) -> Result<(), String> {
    let runtime = app.state::<Runtime>();
    let mut monitor = interval(Duration::from_millis(40));
    monitor.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut detector = SpeechDetector::default();
    loop {
        monitor.tick().await;
        let (active, version, audio, source, prev_fg) = {
            let d = runtime.0.lock().await;
            if d.session.version.session_id != initial.session_id {
                return Ok(());
            }
            if d.session.phase != Phase::Active {
                continue;
            }
            let Some(live) = d.live.as_ref() else { return Ok(()) };
            (
                true,
                d.session.version,
                live.audio.clone(),
                live.source.clone(),
                live.previous_focus.map(|e| e.0),
            )
        };
        if !active {
            continue;
        }

        let fg = input::foreground();
        let controls = control_handles(app);
        let outside = !controls.contains(&fg);
        let new_focus = if outside && prev_fg != Some(fg) {
            source.focus_target(fg)
        } else {
            None
        };

        let mut device_lost = false;
        let mut level = 0.0f32;
        let mut should_barge_in = false;
        let mut was_playing = false;
        if let Some(audio) = &audio {
            if audio.try_failed().await {
                device_lost = true;
            } else {
                level = audio.level();
                was_playing = audio.playing();
                let speech = detector.update(level, audio.playing_or_tail());
                should_barge_in = speech && was_playing;
            }
        } else {
            detector = SpeechDetector::default();
        }

        if audio.is_some() && !device_lost {
            let _ = app.emit_to(
                BAR,
                "cua:level",
                json!({"sessionId": initial.session_id.to_string(), "level": level}),
            );
        }

        let expire_pulse = {
            let d = runtime.0.lock().await;
            d.live.as_ref().is_some_and(|l| {
                l.ink.as_ref().is_some_and(|ink| ink["actionPulse"].as_bool() == Some(true))
                    && l.ink_updated.is_some_and(|at| at.elapsed() > ACTION_PULSE_TTL)
            })
        };
        if new_focus.is_none() && !device_lost && !should_barge_in && !expire_pulse {
            continue;
        }
        let mut d = runtime.0.lock().await;
        if d.session.version.session_id != initial.session_id || d.session.phase != Phase::Active {
            continue;
        }
        let current_ver = d.session.version;
        let mut dirty = false;
        let mut lost_voice = false;
        if let Some(live) = d.live.as_mut() {
            if let Some(target) = new_focus {
                live.previous_focus = Some(target);
            }
            if device_lost {
                live.audio = None;
                diag::record(version, "audio_device_lost", &[]);
                live.notice = "音频设备中断".into();
                lost_voice = true;
                dirty = true;
            } else if should_barge_in {
                diag::record(version, "speech_detected", &[("interrupted_playback", was_playing as u64)]);
                live.barge_in_playback();
                dirty = true;
            }
            if expire_pulse
                && live.ink.as_ref().is_some_and(|ink| ink["actionPulse"].as_bool() == Some(true))
                && live.ink_updated.is_some_and(|at| at.elapsed() > ACTION_PULSE_TTL)
            {
                live.ink = None;
                live.ink_updated = None;
                dirty = true;
            }
        } else {
            return Ok(());
        }
        if lost_voice {
            let _ = d.session.set_voice(current_ver, false);
            if let Some(live) = d.live.as_ref() {
                live.epoch.store(d.session.version.turn_rev, Ordering::SeqCst);
            }
        }
        if dirty {
            d.session.seq += 1;
            d.publish(app);
        }
    }
}

async fn run(
    app: &AppHandle,
    initial: Version,
    conversation_id: Option<i64>,
    source: Source,
    model: DuplexModel,
    vision: VisionModel,
    epoch: Arc<AtomicU64>,
    wake: Arc<Notify>,
    cancel: CancellationToken,
) -> Result<(), String> {
    let runtime = app.state::<Runtime>();
    let handshake = timeout(Duration::from_secs(45), async {
        // Connect MiniCPM-o 5.5 in pure Audio full-duplex mode (System 1 voice only).
        let mut socket = connect(app, &model, Mode::Audio).await?;
        diag::record(initial, "connected", &[]);
        send(&mut socket, tools::audio_init()).await?;
        loop {
            let reply = receive(&mut socket).await?;
            if reply["type"] == "session.created" {
                Mode::Audio.validate(&reply)?;
                diag::record(initial, "handshake_ready", &[]);
                break;
            }
        }
        loop {
            let d = runtime.0.lock().await;
            d.session.check(initial, Phase::Connecting)?;
            if d.overlay_ready && d.bar_ready {
                break;
            }
            drop(d);
            tokio::time::sleep(Duration::from_millis(35)).await;
        }
        Ok::<_, String>(socket)
    });
    let mut socket = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Ok(()),
        connected = handshake => connected.map_err(|_| "面壁语音连接或悬浮条初始化超时")??,
    };
    let controls = monitor_controls(app, initial);
    let stream = async {
        let worker = Arc::new(input::Worker::new(source.clone())?);
        let mut frames = capture::start(source.clone(), cancel.clone())?;
        let mut last_regions: Option<Vec<Bounds>> = None;
        let mut pending = BoundedCalls::<Option<String>>::new(MAX_TRACKED_CALLS);
        let (results, mut replies) = mpsc::channel::<(String, String)>(8);
        let mut index = 0u64;
        let mut unit = interval(Duration::from_secs(1));
        unit.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut keepalive = interval(Duration::from_secs(15));
        keepalive.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut monitor = interval(Duration::from_millis(500));
        monitor.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut last_reply = Instant::now();
        let mut last_picture = Instant::now();
        let mut capture_paused = false;
        let mut busy = false;
        let mut last_unit = Instant::now();
        let mut last_audio = Instant::now();
        let mut call_seq = 0u64;
        loop {
            tokio::select! {
                _ = wake.notified() => {
                    let events: Vec<(String, String)> = {
                        let mut d = runtime.0.lock().await;
                        if d.session.version.session_id != initial.session_id { return Ok(()); }
                        d.live.as_mut().map(|l| l.pending_events.drain(..).collect()).unwrap_or_default()
                    };
                    for (event_id, text) in events {
                        send(&mut socket, json!({
                            "type": "input.standalone_event",
                            "event_id": event_id,
                            "content": format!("本机输入：{text}")
                        })).await?;
                    }
                }
                changed = frames.changed() => {
                    changed.map_err(|_| "采集线程已停止")?;
                    let update = frames.borrow_and_update().clone()?;
                    match update {
                        CaptureUpdate::Waiting => continue,
                        CaptureUpdate::Paused(reason) => {
                            capture_paused = true;
                            last_picture = Instant::now();
                            let mut d = runtime.0.lock().await;
                            if d.session.version.session_id != initial.session_id { return Ok(()); }
                            if let Some(live) = d.live.as_mut() {
                                live.paused_notice = Some(reason.to_owned());
                                d.session.seq += 1;
                                d.publish(app);
                            }
                            continue;
                        }
                        CaptureUpdate::Frame(frame) => {
                            capture_paused = false;
                            last_picture = Instant::now();
                            let regions = source.overlay_regions().unwrap_or_else(|_| vec![frame.transform.bounds]);
                            let need_align = last_regions.as_ref() != Some(&regions);
                            let aligned = if need_align {
                                let gen = runtime.0.lock().await.window_generation;
                                Some(windows::align_live_regions(app, gen, &regions)?)
                            } else {
                                None
                            };
                            let mut d = runtime.0.lock().await;
                            if d.session.version.session_id != initial.session_id { return Ok(()); }
                            let Some(live) = d.live.as_mut() else { return Ok(()) };
                            let was_paused = live.paused_notice.take().is_some();
                            live.current = Some(frame);
                            if let Some(aligned) = aligned {
                                live.scale = aligned.first().map(|(_, _, s)| *s).unwrap_or(1.0);
                                d.overlay_regions = aligned;
                                windows::bar_width(app, d.bar_width, Some(&source))?;
                                last_regions = Some(regions);
                                if d.session.phase == Phase::Connecting {
                                    d.session.ready(initial)?;
                                }
                                d.session.seq += 1;
                                d.publish(app);
                            } else if was_paused {
                                d.session.seq += 1;
                                d.publish(app);
                            }
                        }
                    }
                }
                _ = keepalive.tick() => {
                    if last_reply.elapsed() > Duration::from_secs(12) {
                        ping(&mut socket).await?;
                    }
                }
                _ = monitor.tick() => {
                    if !capture_paused && last_picture.elapsed() > Duration::from_secs(12) {
                        return Err("未取得有效画面，请重新连接".into());
                    }
                    if last_reply.elapsed() > Duration::from_secs(60) {
                        return Err("面壁长时间没有响应".into());
                    }
                }
                _ = unit.tick() => {
                    let (pending_events, audio_opt) = {
                        let mut d = runtime.0.lock().await;
                        let version = d.session.version;
                        if version.session_id != initial.session_id { return Ok(()); }
                        if d.session.phase != Phase::Active { continue; }
                        let Some(live) = d.live.as_mut() else { return Ok(()) };
                        let events: Vec<(String, String)> = live.pending_events.drain(..).collect();
                        (events, Some((version, live.audio.clone())))
                    };
                    for (event_id, text) in pending_events {
                        send(&mut socket, json!({
                            "type": "input.standalone_event",
                            "event_id": event_id,
                            "content": format!("本机输入：{text}")
                        })).await?;
                    }
                    if let Some((version, audio)) = audio_opt {
                        // Pure audio unit: zero video frames sent to the full-duplex voice model.
                        let pcm = audio.as_ref().map(|a| a.take_unit()).unwrap_or_else(|| vec![0.; 16000]);
                        let packet = protocol::append(index, &pcm, None);
                        index += 1;
                        if !cancel.is_cancelled() {
                            let start = Instant::now();
                            send(&mut socket, packet).await?;
                            diag::record(
                                version,
                                "unit_sent",
                                &[
                                    ("unit", index - 1),
                                    ("gap_ms", last_unit.elapsed().as_millis() as u64),
                                    ("send_ms", start.elapsed().as_millis() as u64),
                                ],
                            );
                            last_unit = Instant::now();
                        }
                    }
                }
                Some((id, result)) = replies.recv() => {
                    busy = false;
                    pending.insert(id.clone(), Some(result.clone()));
                    send(&mut socket, json!({"type": "input.tool_result", "tool_call_id": id, "content": result})).await?;
                }
                received = receive(&mut socket) => {
                    let event = received?;
                    last_reply = Instant::now();
                    let kind = event["type"].as_str().unwrap_or("");
                    if kind == "response.unit.started" {
                        diag::received(initial, &event);
                        continue;
                    }
                    let mut d = runtime.0.lock().await;
                    let version = d.session.version;
                    if version.session_id != initial.session_id { return Ok(()); }
                    let voice_open = d.session.voice;
                    let Some(live) = d.live.as_mut() else { return Ok(()) };
                    diag::received(version, &event);
                    let instruction_active = voice_open || live.has_instruction;
                    match kind {
                        "response.spoken.end" => {
                            if event["reason"].as_str() == Some("listen") {
                                if let Some(audio) = &live.audio {
                                    audio.stop_playing();
                                }
                            }
                        }
                        "response.spoken.delta" => {
                            let (text, pcm) = protocol::spoken(&event)?;
                            if let Some(audio) = &live.audio {
                                if !pcm.is_empty() {
                                    diag::record(
                                        version,
                                        "audio",
                                        &[
                                            ("samples", pcm.len() as u64),
                                            ("gap_ms", last_audio.elapsed().as_millis() as u64),
                                            ("queue_ms", audio.queued_ms()),
                                        ],
                                    );
                                    last_audio = Instant::now();
                                }
                                audio.play(pcm);
                            }
                            if !text.is_empty() {
                                live.message.push_str(&text);
                                live.message = live
                                    .message
                                    .chars()
                                    .rev()
                                    .take(110)
                                    .collect::<Vec<_>>()
                                    .into_iter()
                                    .rev()
                                    .collect();
                                d.session.seq += 1;
                                d.publish(app);
                            }
                        }
                        "response.tool_call.done" => {
                            let id = event["tool_call_id"]
                                .as_str()
                                .filter(|id| !id.trim().is_empty() && id.len() <= 128)
                                .ok_or("工具调用缺少有效编号")?
                                .to_owned();
                            let current_frame = if live.paused_notice.is_some() {
                                None
                            } else {
                                live.current.clone()
                            };
                            let parsed = tools::parse_voice_tool(&event);
                            call_seq += 1;
                            diag::record(
                                version,
                                "tool_dispatch",
                                &[
                                    ("call", call_seq),
                                    ("busy", busy as u64),
                                    ("has_input", instruction_active as u64),
                                    ("parsed", parsed.is_some() as u64),
                                    ("has_frame", current_frame.is_some() as u64),
                                    ("duplicate", pending.contains(&id) as u64),
                                ],
                            );
                            drop(d);
                            if let Some(previous) = pending.get(&id) {
                                let Some(result) = previous else { continue };
                                let reply = result.clone();
                                send(&mut socket, json!({"type": "input.tool_result", "tool_call_id": id, "content": reply})).await?;
                                continue;
                            }
                            match parsed {
                                Some(VoiceTool::Clear) => {
                                    let outcome = tools::apply_overlay(app, version, tools::Tool::Clear)
                                        .await
                                        .unwrap_or_else(|e| e.to_owned());
                                    pending.insert(id.clone(), Some(outcome.clone()));
                                    send(&mut socket, json!({"type": "input.tool_result", "tool_call_id": id, "content": outcome})).await?;
                                }
                                Some(tool @ (VoiceTool::See(_) | VoiceTool::Point(_) | VoiceTool::Operate(_)))
                                    if !busy && instruction_active =>
                                {
                                    let Some(frame) = current_frame else {
                                        let msg = "当前共享画面已暂停或未就绪，请先恢复目标窗口";
                                        report_failure(app, version, msg).await;
                                        pending.insert(id.clone(), Some(msg.to_owned()));
                                        send(&mut socket, json!({"type": "input.tool_result", "tool_call_id": id, "content": msg})).await?;
                                        continue;
                                    };
                                    pending.insert(id.clone(), None);
                                    busy = true;
                                    let (app, worker, tx) = (app.clone(), worker.clone(), results.clone());
                                    let (source, vision, cancel, epoch) =
                                        (source.clone(), vision.clone(), cancel.clone(), epoch.clone());
                                    tauri::async_runtime::spawn(async move {
                                        let start = Instant::now();
                                        let outcome = match tool {
                                            VoiceTool::See(q) => {
                                                vision::see_screen(&app, version, &vision, conversation_id, source, frame, &q)
                                                    .await
                                            }
                                            VoiceTool::Point(inst) => {
                                                vision::point_screen(&app, version, &vision, conversation_id, source, frame, &inst)
                                                    .await
                                            }
                                            VoiceTool::Operate(inst) => {
                                                vision::operate_screen(
                                                    app.clone(),
                                                    worker,
                                                    version,
                                                    vision,
                                                    conversation_id,
                                                    source,
                                                    cancel,
                                                    epoch,
                                                    inst,
                                                )
                                                .await
                                            }
                                            VoiceTool::Clear => Ok("已清除".into()),
                                        };
                                        let text = match outcome {
                                            Ok(ok) => ok,
                                            Err(err) => {
                                                tracing::warn!(%err, "CUA vision tool failed");
                                                let runtime = app.state::<Runtime>();
                                                let mut d = runtime.0.lock().await;
                                                if d.session.version.session_id == version.session_id {
                                                    if let Some(live) = d.live.as_mut() {
                                                        live.notice = err.clone();
                                                        d.session.seq += 1;
                                                        d.publish(&app);
                                                    }
                                                }
                                                format!("执行失败：{err}")
                                            }
                                        };
                                        diag::record(
                                            version,
                                            "tool_finished",
                                            &[("call", call_seq), ("elapsed_ms", start.elapsed().as_millis() as u64)],
                                        );
                                        let _ = tx.send((id, text)).await;
                                    });
                                }
                                _ => {
                                    let reason = if busy {
                                        "上一步视觉操作仍在处理中，请稍候"
                                    } else if !instruction_active {
                                        "未执行，当前未开启语音"
                                    } else {
                                        "未执行，工具参数无效"
                                    };
                                    report_failure(app, version, reason).await;
                                    let failed = reason.to_string();
                                    pending.insert(id.clone(), Some(failed.clone()));
                                    send(&mut socket, json!({"type": "input.tool_result", "tool_call_id": id, "content": failed})).await?;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    };
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Ok(()),
        stopped = controls => stopped,
        finished = stream => finished,
    };
    if result.is_err() {
        return result;
    }
    let _ = timeout(Duration::from_millis(300), send(&mut socket, json!({"type": "session.close"}))).await;
    result
}
