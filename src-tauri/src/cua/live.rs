//! Screen sharing and local task dispatch run independently of optional microphone input.
use super::{
    capture::{self, CaptureUpdate, Frame},
    diagnostics as diag, dispatch, input,
    session::{Phase, Version},
    source::{Bounds, Source},
    tools::{self, VoiceTool},
    vision::{self, VisionModel},
    windows, Desktop, Runtime, BAR,
};
use crate::modelbest::audio::Audio;
use super::voice::VoiceModel;
#[cfg(all(windows, debug_assertions))]
use std::collections::HashMap;
#[cfg(all(windows, debug_assertions))]
use crate::modelbest::{protocol::{self, Mode}, realtime::{connect, receive, send}};
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::AtomicU64,
        Arc,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::{
    sync::Notify,
    time::{interval, timeout, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

const ACTION_PULSE_TTL: Duration = Duration::from_millis(3500);

pub struct Live {
    pub task: super::task::Task,
    pub observe: super::observe::Observer,
    pub vision_calls: u64,
    pub resume_on_frame: bool,
    pub transcript: String,
    pub source: Source,
    pub model: Option<VoiceModel>,
    pub vision: VisionModel,
    pub cancel: CancellationToken,
    pub epoch: Arc<AtomicU64>,
    pub audio: Option<Arc<Audio>>,
    pub current: Option<Arc<Frame>>,
    pub scale: f64,
    pub ink: Option<Value>,
    pub ink_updated: Option<Instant>,
    pub query: Option<VoiceTool>,
    pub wake: Arc<Notify>,
    pub message: String,
    pub notice: String,
    pub paused_notice: Option<String>,
    pub sequence: tools::Sequence,
    pub(super) previous_focus: Option<(isize, u32, u64)>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Live {
    fn new(source: Source, model: Option<VoiceModel>, vision: VisionModel) -> Self {
        #[cfg(windows)]
        let control = true;
        #[cfg(not(windows))]
        let control = !super::portable::wayland();
        Self {
            task: super::task::Task { foreground: Arc::new(control.into()), ..Default::default() },
            observe: Default::default(),
            vision_calls: 0,
            resume_on_frame: false,
            transcript: String::new(),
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
            query: None,
            wake: Arc::new(Notify::new()),
            message: String::new(),
            notice: String::new(),
            paused_notice: None,
            sequence: tools::Sequence::default(),
            previous_focus: None,
        }
    }

    pub fn fresh(&self) -> Self {
        #[cfg(windows)]
        let source = self.source.clone();
        #[cfg(not(windows))]
        let source = self.source.fresh();
        let mut next = Self::new(source, self.model.clone(), self.vision.clone());
        next.task.foreground = Arc::new(self.task.foreground.load(std::sync::atomic::Ordering::SeqCst).into());
        next.task.goal = self.task.goal.clone();
        next.task.paused = next.task.goal.is_some();
        next.task.progress = self.task.progress.clone();
        next.task.ledger = self.task.ledger.clone();
        next.sequence.steps = self.sequence.steps;
        next.vision_calls = self.vision_calls;
        if next.task.paused { next.notice = "连接已恢复，继续前将核对上次结果".into(); }
        next
    }

    // Energy alone can silence playback but cannot revoke an instruction.
    pub fn barge_in_playback(&mut self) {
        if let Some(audio) = &self.audio {
            audio.stop_playing();
        }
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
    let model = super::voice::configured(app).ok().flatten();
    if model.as_ref().map(VoiceModel::value).as_deref() != expected_model {
        return Err("语音模型已变化，请刷新后重新选择共享范围".into());
    }
    let vision = vision::configured(app)?;
    if expected_vision != Some(vision.value().as_str()) {
        return Err("实时协助视觉模型已变化，请刷新后重新选择共享范围".into());
    }
    let live = Live::new(source, model, vision);
    if desktop.live.as_ref().is_some_and(|prior| !prior.task.foreground.load(std::sync::atomic::Ordering::SeqCst)) {
        live.task.foreground.store(false, std::sync::atomic::Ordering::SeqCst);
    }
    Ok(live)
}

pub fn launch(app: &AppHandle, desktop: &mut Desktop, version: Version) {
    let live = desktop.live.as_mut().unwrap();
    live.task.token = live.cancel.child_token();
    diag::record(
        version,
        "launch",
        &[
            ("window", live.source.window.is_some() as u64),
            ("monitors", live.source.regions().count() as u64),
        ],
    );
    let cancel = live.cancel.clone();
    let source = live.source.clone();
    let conversation_id = desktop.session.owner;
    let wake = live.wake.clone();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let result = run(&app, version, conversation_id, source, wake, cancel.clone()).await;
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
            live.task.token.cancel();
            live.barge_in_playback();
            live.task.running = false;
            live.task.queued = None;
            live.notice = result.err().unwrap_or_else(|| "连接已断开".into());
            d.session.voice = false;
            d.session.phase = Phase::Disconnected;
            d.session.seq += 1;
            d.publish(&app);
        }
    });
}

#[cfg(not(windows))]
fn control_handles(_: &AppHandle) -> Vec<isize> { Vec::new() }

#[cfg(windows)]
fn control_handles(app: &AppHandle) -> Vec<isize> {
    app.webview_windows()
        .into_iter()
        .filter(|(label, _)| super::is_cua_window(label))
        .filter_map(|(_, win)| win.hwnd().ok().map(|h| h.0 as isize))
        .collect()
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

#[cfg(all(test, windows))]
#[path = "live_tests.rs"]
mod tests;

#[cfg(all(windows, debug_assertions))]
#[path = "probe.rs"]
pub(crate) mod probe;

// Runs Win32 foreground checks, Skydive-style human takeover (double-Esc emergency stop
// & physical mouse takeover), and audio DSP completely OUTSIDE the Desktop mutex.
async fn monitor_controls(app: &AppHandle, initial: Version) -> Result<(), String> {
    let runtime = app.state::<Runtime>();
    let mut monitor = interval(Duration::from_millis(40));
    monitor.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut detector = SpeechDetector::default();
    let mut prev_esc = false;
    let mut last_esc_at: Option<Instant> = None;
    loop {
        monitor.tick().await;
        let (active, version, audio, source, prev_fg, task_running, awaiting_confirm, ai_cursor) = {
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
                live.task.running,
                live.task.confirm.is_some(),
                live.task.ai_cursor,
            )
        };
        if !active {
            continue;
        }

        // Double-Esc within 700ms instantly stops the active task without tearing down sharing.
        let esc_now = super::native::escape_pressed();
        let mut double_esc_stop = false;
        if esc_now && !prev_esc && (task_running || awaiting_confirm) {
            if last_esc_at.is_some_and(|at| at.elapsed() <= Duration::from_millis(700)) {
                double_esc_stop = true;
                last_esc_at = None;
            } else {
                last_esc_at = Some(Instant::now());
            }
        }
        prev_esc = esc_now;

        // Skydive-style human priority: if the user physically yanks the mouse > 90px away
        // from where the AI placed it during an active task, immediately pause and yield control.
        let mouse_takeover = !double_esc_stop
            && task_running
            && !awaiting_confirm
            && ai_cursor.is_some_and(|(at, expected_pt)| {
                let elapsed = at.elapsed();
                elapsed >= Duration::from_millis(90)
                    && elapsed <= Duration::from_secs(6)
                    && super::native::cursor_pos().is_some_and(|actual| {
                        actual[0].abs_diff(expected_pt[0]) > 90
                            || actual[1].abs_diff(expected_pt[1]) > 90
                    })
            });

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
                should_barge_in = speech;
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
        if !double_esc_stop && !mouse_takeover && new_focus.is_none() && !device_lost && !should_barge_in && !expire_pulse {
            continue;
        }
        let mut d = runtime.0.lock().await;
        if d.session.version.session_id != initial.session_id || d.session.phase != Phase::Active {
            continue;
        }
        let current_ver = d.session.version;
        let mut dirty = false;
        let mut lost_voice = false;
        if double_esc_stop {
            if d.control_task(current_ver, super::commands::Control::Stop).is_ok() {
                if let Some(live) = d.live.as_mut() {
                    live.notice = "已通过连按两次 Esc 停止任务".into();
                }
                diag::record(current_ver, "double_esc_stop", &[]);
                dirty = true;
            }
        } else if mouse_takeover {
            if d.control_task(current_ver, super::commands::Control::Pause).is_ok() {
                if let Some(live) = d.live.as_mut() {
                    live.notice = "检测到你接管了鼠标，已暂停".into();
                    live.task.progress = "已让出控制权 · 暂停".into();
                }
                diag::record(current_ver, "mouse_takeover_pause", &[]);
                dirty = true;
            }
        }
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
                live.task.hold_until = Some(Instant::now() + Duration::from_millis(800));
                live.observe.activity = Some(Instant::now());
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
            if let Some(live) = d.live.as_mut() {
                live.transcript.clear();
                live.notice = "音频设备中断，仍可用文字输入".into();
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
    wake: Arc<Notify>,
    cancel: CancellationToken,
) -> Result<(), String> {
    let runtime = app.state::<Runtime>();
    let handshake = timeout(Duration::from_secs(45), async {
        loop {
            let d = runtime.0.lock().await;
            d.session.check(initial, Phase::Connecting)?;
            if d.overlay_ready && d.bar_ready {
                break;
            }
            drop(d);
            tokio::time::sleep(Duration::from_millis(35)).await;
        }
        Ok::<_, String>(())
    });
    tokio::select! {
        biased;
        _ = cancel.cancelled() => return Ok(()),
        connected = handshake => connected.map_err(|_| "悬浮条初始化超时")??,
    };
    let controls = monitor_controls(app, initial);
    let stream = async {
        let worker = Arc::new(input::Worker::new(source.clone())?);
        let mut frames = capture::start(source.clone(), cancel.clone())?;
        let mut last_regions: Option<Vec<Bounds>> = None;
        let mut monitor = interval(Duration::from_millis(500));
        monitor.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut waiting_since = Some(Instant::now());
        let mut capture_paused = false;
        loop {
            tokio::select! {
                _ = wake.notified() => {
                    let mut d = runtime.0.lock().await;
                    if d.session.version.session_id != initial.session_id { return Ok(()); }
                    let Some(live) = d.live.as_mut() else { return Ok(()) };
                    let work = live.task.queued.take().map(VoiceTool::Operate);
                    let question = live.query.take();
                    for tool in [work, question].into_iter().flatten() {
                        if let Err(reason) = dispatch::start(app, &mut d, worker.clone(), tool) {
                            if let Some(live) = d.live.as_mut() { live.notice = reason; }
                            d.session.seq += 1;
                            d.publish(app);
                        }
                    }
                }
                changed = frames.changed() => {
                    changed.map_err(|_| "采集线程已停止")?;
                    let update = frames.borrow_and_update().clone()?;
                    match update {
                        CaptureUpdate::Waiting => continue,
                        CaptureUpdate::Paused(reason) => {
                            if capture_paused { continue; }
                            capture_paused = true;
                            waiting_since = None;
                            let mut d = runtime.0.lock().await;
                            if d.session.version.session_id != initial.session_id { return Ok(()); }
                            if let Some(live) = d.live.as_mut() {
                                let resume_after_pause = !live.task.paused;
                                live.current = None;
                                live.observe.reset();
                                live.paused_notice = Some(reason.to_owned());
                                let current = d.session.version;
                                if d.session.phase == Phase::Active {
                                    let _ = d.control_task(current, super::commands::Control::Pause);
                                    d.live.as_mut().unwrap().resume_on_frame = resume_after_pause;
                                }
                                d.session.seq += 1;
                                d.publish(app);
                            }
                            continue;
                        }
                        CaptureUpdate::Frame(frame) => {
                            capture_paused = false;
                            waiting_since = None;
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
                            live.observe.accept(live.current.as_deref(), &frame);
                            live.current = Some(frame);
                            let resume = std::mem::take(&mut live.resume_on_frame) && live.task.paused;
                            if resume {
                                let current = d.session.version;
                                let _ = d.control_task(current, super::commands::Control::Resume);
                            }
                            if let Some(aligned) = aligned {
                                d.live.as_mut().unwrap().scale = aligned.first().map(|(_, _, s)| *s).unwrap_or(1.0);
                                d.overlay_regions = aligned;
                                windows::bar_width(app, d.bar_width, Some(&source))?;
                                last_regions = Some(regions);
                                if d.session.phase == Phase::Connecting {
                                    d.session.ready(initial)?;
                                }
                                d.session.seq += 1;
                                d.publish(app);
                            } else if was_paused || resume {
                                d.session.seq += 1;
                                d.publish(app);
                            }
                        }
                    }
                }
                _ = monitor.tick() => {
                    {
                        let mut d = runtime.0.lock().await;
                        let version = d.session.version;
                        if version.session_id != initial.session_id { return Ok(()); }
                        if d.session.phase == Phase::Active {
                            if let Some(live) = d.live.as_mut() {
                                super::observe::schedule(app, version, conversation_id, live);
                            }
                        }
                    }
                    if !capture_paused && waiting_since.is_some_and(|at| at.elapsed() > Duration::from_secs(if cfg!(windows) { 12 } else { 90 })) {
                        return Err("未取得有效画面，请重新连接".into());
                    }
                }
            }
        }
    };
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Ok(()),
        stopped = controls => stopped,
        finished = stream => finished,
    }
}
