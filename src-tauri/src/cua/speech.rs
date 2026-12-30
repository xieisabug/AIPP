//! One microphone feeds either the selected transcription service or local Vosk.
//! Audio is held in memory only and is never played back.
use super::{
    diagnostics as diag,
    session::{Phase, Version},
    Runtime,
};
use crate::modelbest::audio::Audio;
use std::{path::PathBuf, process::Stdio, sync::Arc, time::Duration};
use tauri::{AppHandle, Emitter, EventTarget, Manager};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

const RECOGNIZER: &str = r#"
import json, os, sys
from vosk import Model, KaldiRecognizer, SetLogLevel
SetLogLevel(-1)
r = KaldiRecognizer(Model(os.environ['AIPP_CUA_VOSK_MODEL']), 16000)
print('ready', flush=True)
while True:
    # Feed Vosk at 40 ms intervals. Partial recognition stays inside this process.
    pcm = sys.stdin.buffer.read(1280)
    if len(pcm) != 1280:
        break
    if r.AcceptWaveform(pcm):
        print(r.Result().replace('\n',' '), flush=True)
    else:
        print(r.PartialResult().replace('\n',' '), flush=True)
"#;

// Local recognition may repeat or revise partial results. Dispatch the
// complete utterance once so the model sees both clauses of a request.
fn local_command(text: &str, complete: bool) -> Option<String> {
    if !complete || text.trim().is_empty() { return None; }
    Some(text.replace(' ', ""))
}

pub fn local_available() -> bool {
    std::env::var_os("AIPP_CUA_PYTHON")
        .map(PathBuf::from)
        .is_some_and(|p| p.is_absolute() && p.is_file())
        && std::env::var_os("AIPP_CUA_VOSK_MODEL")
            .map(PathBuf::from)
            .is_some_and(|p| p.is_absolute() && p.is_dir())
}

pub(super) fn auto_start(app: &AppHandle, initial: Version, cancel: tokio_util::sync::CancellationToken) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => return,
            result = Audio::open() => result,
        };
        let runtime = app.state::<Runtime>();
        let mut desktop = runtime.0.lock().await;
        if let Some(audio) = desktop.finish_auto_start(initial, result) {
            let current = desktop.session.version;
            launch(&app, current, desktop.live.as_mut().unwrap(), audio);
            diag::record(current, "voice", &[("enabled", 1)]);
        }
        if desktop.session.version.session_id == initial.session_id {
            desktop.publish(&app);
        }
    });
}

impl super::Desktop {
    // Typing or moving between selected screens can advance the turn while the device opens.
    pub(super) fn finish_auto_start(&mut self, initial: Version, result: Result<Audio, String>) -> Option<Arc<Audio>> {
        let current = self.session.version;
        if current.session_id != initial.session_id || self.session.phase != Phase::Active {
            return None;
        }
        let live = self.live.as_mut()?;
        if !std::mem::take(&mut live.voice_starting) {
            return None;
        }
        match result {
            Ok(audio) => {
                self.session.set_voice(current, true).ok()?;
                Some(Arc::new(audio))
            }
            Err(reason) => {
                live.voice_error = Some(format!("未能自动开麦：{reason}。可点击麦克风重试或用键盘输入"));
                self.session.seq += 1;
                None
            }
        }
    }
}

pub fn launch(app: &AppHandle, version: Version, live: &mut super::live::Live, audio: Arc<Audio>) {
    let app = app.clone();
    let weak = Arc::downgrade(&audio);
    let model = live.model.clone();
    live.audio = Some(audio);
    live.voice_error = None;
    tauri::async_runtime::spawn(async move {
        if let Some(model) = model {
            remote(&app, version, &weak, model).await;
            return;
        }
        let _ = recognize(&app, version, &weak).await;
        let runtime = app.state::<Runtime>();
        let mut d = runtime.0.lock().await;
        if !same_mic(&d, version, &weak) {
            return;
        }
        let live = d.live.as_mut().unwrap();
        live.audio = None;
        live.notice = "本机转写不可用，已关闭麦克风，请使用文字指令".into();
        let current = d.session.version;
        let _ = d.session.set_voice(current, false);
        d.publish(&app);
    });
}

pub(super) fn same_mic(d: &super::Desktop, version: Version, mic: &std::sync::Weak<Audio>) -> bool {
    d.session.version.session_id == version.session_id
        && d.session.voice
        && d.session.phase == Phase::Active
        && d.live
            .as_ref()
            .and_then(|l| l.audio.as_ref())
            .is_some_and(|a| std::sync::Weak::ptr_eq(&Arc::downgrade(a), mic))
}

// 16 kHz mono. Allow a breath between clauses without submitting the first half.
const FRAME_MS: usize = 20;
const FRAME_BYTES: usize = 640;
const MIN_SPEECH_FRAMES: usize = 120 / FRAME_MS;
const END_SILENCE_FRAMES: usize = 1100 / FRAME_MS;
const PRE_ROLL_FRAMES: usize = 160 / FRAME_MS;
const PCM_BYTES: usize = 16 * 1024 * 1024;
#[derive(Default)]
struct Segment {
    data: Vec<u8>,
    voiced: usize,
    quiet: usize,
    overflow: bool,
}

impl Segment {
    fn push(&mut self, frame: &[u8]) -> Option<Result<Vec<u8>, String>> {
        let power: f64 = frame
            .chunks_exact(2)
            .map(|b| f64::from(i16::from_le_bytes([b[0], b[1]])).powi(2))
            .sum();
        let speech = power > 320.0 * 300.0 * 300.0;
        if !self.overflow {
            if self.data.len() + frame.len() > PCM_BYTES || self.data.try_reserve(frame.len()).is_err() {
                self.data = Vec::new();
                self.overflow = true;
            } else {
                self.data.extend_from_slice(frame);
            }
        }
        if speech {
            self.voiced += 1;
            self.quiet = 0;
        } else {
            self.quiet += 1;
        }
        if self.voiced < MIN_SPEECH_FRAMES && self.quiet >= 4 {
            self.voiced = 0;
            self.quiet = 0;
            self.data.drain(..self.data.len().saturating_sub(PRE_ROLL_FRAMES * FRAME_BYTES));
        }
        if self.quiet < END_SILENCE_FRAMES {
            return None;
        }
        let utterance = std::mem::take(self);
        Some(if utterance.overflow {
            Err("语音缓冲内存不足，未执行，请分句说".into())
        } else {
            Ok(utterance.data)
        })
    }
}

// Read the same 16 kHz PCM as transcription. A second consumer could
// find the microphone ring empty just after the transcription cursor advances.
fn spectrum(pcm: &[u8]) -> [f32; 16] {
    let mut bands = [0.0; 16];
    let Some(frame) = pcm.last_chunk::<FRAME_BYTES>() else { return bands };
    let samples: [f32; 320] = std::array::from_fn(|i| {
        f32::from(i16::from_le_bytes([frame[2 * i], frame[2 * i + 1]])) / 32768.0
    });
    let power: f32 = samples.iter().map(|x| x * x).sum();
    if power < 320.0 * (300.0_f32 / 32768.0).powi(2) {
        return bands;
    }
    // Goertzel bins, 50 Hz apart. Group wider bands at higher frequencies.
    let mut start = 2;
    for (band, end) in bands.iter_mut().zip([3, 4, 5, 6, 8, 10, 13, 16, 20, 25, 32, 40, 50, 64, 84, 120]) {
        let mut energy = 0.0_f32;
        for bin in start..end {
            let coeff = 2.0 * (std::f32::consts::TAU * bin as f32 / 320.0).cos();
            let (mut prev, mut prev2) = (0.0, 0.0);
            for x in &samples {
                let next = x + coeff * prev - prev2;
                prev2 = prev;
                prev = next;
            }
            energy += prev * prev + prev2 * prev2 - coeff * prev * prev2;
        }
        *band = (energy.max(0.0).sqrt() / 16.0).sqrt().min(1.0);
        start = end;
    }
    bands
}

fn publish_spectrum(app: &AppHandle, version: Version, pcm: &[u8]) {
    let bands = spectrum(pcm);
    if bands.iter().all(|&level| level == 0.0) { return; }
    let payload = serde_json::json!({
        "sessionId": version.session_id.to_string(), "scopeEpoch": version.scope_epoch, "bands": bands,
    });
    let _ = app.emit_filter("cua:level", payload, |target| {
        matches!(target, EventTarget::WebviewWindow { label } if super::is_overlay_label(label))
    });
}

async fn remote(
    app: &AppHandle,
    version: Version,
    mic: &std::sync::Weak<Audio>,
    model: super::voice::VoiceModel,
) {
    let runtime = app.state::<Runtime>();
    let Some(mut cursor) = mic.upgrade().map(|a| a.speech_cursor()) else { return };
    let mut tick = tokio::time::interval(Duration::from_millis(40));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // Build only a local HTTP client, with no request or microphone data. An utterance
    // is sent only after the full silence interval.
    let prepared = if model.transcription {
        let app = app.clone();
        tokio::task::spawn_blocking(move || super::voice::prepare_http(&app)).await.ok().flatten()
    } else { None };
    let mut segment = Segment::default();
    let mut bytes = Vec::new();
    let mut origin = version;
    let mut pending: Option<
        std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>>,
    > = None;
    loop {
        tokio::select! {
            biased;
            _ = tick.tick() => {
                let mut d = runtime.0.lock().await;
                if !same_mic(&d, version, mic) { return; }
                let current = d.session.version;
                let live = d.live.as_mut().unwrap();
                let audio = live.audio.as_ref().unwrap();
                if current != origin || live.paused_notice.is_some() {
                    origin = current;
                    segment = Segment::default();
                    pending = None;
                    bytes.clear();
                    cursor = audio.speech_cursor();
                    audio.discard_input();
                    continue;
                }
                bytes.extend(audio.speech_samples(&mut cursor));
                let end = bytes.len() / FRAME_BYTES * FRAME_BYTES;
                for frame in bytes[..end].chunks_exact(FRAME_BYTES) {
                    let complete = segment.push(frame);
                    if segment.voiced == MIN_SPEECH_FRAMES && segment.quiet == 0 && pending.take().is_some() {
                        diag::record(current, "transcription_superseded", &[]);
                    }
                    if let Some(clip) = complete {
                        let (app, model, http) = (app.clone(), model.clone(), prepared.clone());
                        pending = Some(Box::pin(async move {
                            let pcm = clip?;
                            diag::record(current, "transcription_sent", &[
                                ("audio_ms", (pcm.len() / FRAME_BYTES * FRAME_MS) as u64),
                                ("silence_ms", (END_SILENCE_FRAMES * FRAME_MS) as u64),
                            ]);
                            let started = std::time::Instant::now();
                            let result = tokio::time::timeout(Duration::from_secs(12),
                                super::voice::transcribe(&app, &model, &pcm, http, current)).await;
                            let outcome = match &result {
                                Err(_) => "timeout",
                                Ok(Err(_)) => "failed",
                                Ok(Ok(text)) if text.trim().is_empty() => "empty",
                                Ok(Ok(text)) if text.len() > super::TEXT_BYTES => "too_long",
                                Ok(Ok(_)) => "recognized",
                            };
                            super::replay::save(current, "transcription", || serde_json::json!({
                                "status": outcome,
                                "text": result.as_ref().ok().and_then(|r| r.as_ref().ok()),
                            }));
                            diag::timed(current, "transcription_finished", outcome, started);
                            result.map_err(|_| "语音转写超时，请重试")?
                        }));
                    }
                }
                let last_frame = bytes[..end].last_chunk::<FRAME_BYTES>().copied();
                bytes.drain(..end);
                if segment.voiced >= MIN_SPEECH_FRAMES || pending.is_some() {
                    live.task.hold_until = Some(std::time::Instant::now() + Duration::from_millis(200));
                }
                if live.transcribing != pending.is_some() {
                    live.transcribing = pending.is_some();
                    d.session.seq += 1;
                    d.publish(app);
                }
                drop(d);
                if let Some(frame) = last_frame {
                    publish_spectrum(app, current, &frame);
                }
            }
            reply = async { pending.as_mut().unwrap().await }, if pending.is_some() => {
                pending = None;
                let mut d = runtime.0.lock().await;
                if !same_mic(&d, version, mic) { return; }
                if d.session.version != origin || d.live.as_ref().unwrap().paused_notice.is_some() { continue; }
                let live = d.live.as_mut().unwrap();
                live.transcribing = false;
                live.task.hold_until = None;
                match reply {
                    Ok(text) if !text.trim().is_empty() && text.len() <= super::TEXT_BYTES => {
                        live.transcript = text.trim().to_owned();
                        if let Err(reason) = d.submit(origin, text.trim()) {
                            d.live.as_mut().unwrap().notice = reason;
                        }
                        origin = d.session.version;
                    }
                    Ok(text) if text.trim().is_empty() => live.notice = "没有识别到完整指令，未执行".into(),
                    Ok(_) => live.notice = "语音指令过长，请分句说".into(),
                    Err(reason) => live.notice = reason,
                }
                d.session.seq += 1;
                d.publish(app);
            }
        }
    }
}

async fn recognize(
    app: &AppHandle,
    version: Version,
    audio: &std::sync::Weak<Audio>,
) -> Option<()> {
    let python = PathBuf::from(std::env::var_os("AIPP_CUA_PYTHON")?);
    let model = PathBuf::from(std::env::var_os("AIPP_CUA_VOSK_MODEL")?);
    if !python.is_absolute() || !model.is_absolute() || !model.is_dir() {
        return None;
    }
    let mut command = Command::new(python);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let mut child = command
        .args(["-I", "-u", "-c", RECOGNIZER])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut input = child.stdin.take()?;
    let mut lines = BufReader::new(child.stdout.take()?).lines();
    let mut cursor = 0;
    let mut tick = tokio::time::interval(Duration::from_millis(40));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut origin = None;
    let mut ready = false;
    let runtime = app.state::<Runtime>();
    loop {
        tokio::select! {
            _ = tick.tick() => {
                let current = audio.upgrade()?;
                if !ready { continue; }
                let samples = current.speech_samples(&mut cursor);
                drop(current);
                let scope = {
                    let d = runtime.0.lock().await;
                    if !same_mic(&d, version, audio) { return None; }
                    d.session.version
                };
                publish_spectrum(app, scope, &samples);
                tokio::time::timeout(Duration::from_millis(400), input.write_all(&samples)).await.ok()?.ok()?;
            }
            line = lines.next_line() => {
                let line = line.ok()??;
                let mut d = runtime.0.lock().await;
                let current = d.session.version;
                if current.session_id != version.session_id || d.session.phase != Phase::Active { return None; }
                let live = d.live.as_mut()?;
                let mic = live.audio.as_ref()?;
                if !std::sync::Weak::ptr_eq(&Arc::downgrade(mic), audio) { return None; }
                if line == "ready" {
                    ready = true;
                    cursor = mic.speech_cursor();
                    continue;
                }
                let result: serde_json::Value = serde_json::from_str(&line).ok()?;
                let complete = result["text"].is_string();
                let text = result[if complete { "text" } else { "partial" }].as_str()?;
                if !text.is_empty() { origin.get_or_insert(current); }
                let valid = origin == Some(current);
                if complete { origin = None; }
                let Some(command) = local_command(text, complete) else { continue };
                if !valid || live.paused_notice.is_some() { continue; }
                super::replay::save(current, "transcription", || serde_json::json!({
                    "status": "local", "text": command, "complete": complete,
                }));
                live.transcript = command.clone();
                if let Err(reason) = d.submit(current, &command) {
                    d.live.as_mut().unwrap().notice = reason;
                }
                d.session.seq += 1;
                d.publish(app);
            }
        }
    }
}

#[cfg(test)]
#[path = "speech_tests.rs"]
mod tests;
