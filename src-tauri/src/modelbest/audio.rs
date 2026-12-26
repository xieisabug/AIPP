//! WASAPI streams stay on their owning thread using wait-free ring buffers.
//! Neither direction locks a mutex in real-time audio callbacks or waits on the network.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, SampleFormat, Stream, StreamConfig};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::Instant,
};
use tokio::sync::oneshot;

pub(super) const UNIT: usize = 16000;
const OUTPUT_RATE: usize = 24000;
// Power-of-two capacities for wait-free single-producer / single-consumer ring buffers.
const INPUT_CAP: usize = 65536; // ~4.1 s at 16 kHz
const OUTPUT_CAP: usize = 262144; // ~10.9 s at 24 kHz
const RENDERED_CAP: usize = 32768; // ~2.0 s at 16 kHz
const TAIL_HOLD_MS: u64 = 260;

/// Wait-free SPSC ring buffer storing f32 samples as atomic bit patterns.
pub(crate) struct SpscRing {
    buf: Box<[AtomicU32]>,
    mask: usize,
    head: AtomicUsize,
    tail: AtomicUsize,
    clear_req: AtomicBool,
}

impl SpscRing {
    pub(crate) fn new(cap: usize) -> Self {
        debug_assert!(cap.is_power_of_two() && cap >= 2);
        let buf = (0..cap).map(|_| AtomicU32::new(0)).collect::<Vec<_>>().into_boxed_slice();
        Self {
            buf,
            mask: cap - 1,
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
            clear_req: AtomicBool::new(false),
        }
    }

    pub(crate) fn len(&self) -> usize {
        if self.clear_req.load(Ordering::Acquire) {
            return 0;
        }
        let head = self.head.load(Ordering::Acquire);
        let tail = self.tail.load(Ordering::Acquire);
        head.wrapping_sub(tail)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Producer side: push a single sample; drops newest if full rather than blocking.
    pub(crate) fn push(&self, sample: f32) -> bool {
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        if head.wrapping_sub(tail) >= self.buf.len() {
            return false;
        }
        self.buf[head & self.mask].store(sample.to_bits(), Ordering::Relaxed);
        self.head.store(head.wrapping_add(1), Ordering::Release);
        true
    }

    /// Producer side: push a slice up to available space.
    pub(crate) fn extend(&self, samples: impl IntoIterator<Item = f32>) {
        // Clear flag is observed by consumer; if a clear was pending, wait only if needed
        // or push after noting head/tail. Since stop_playing and play run on the same
        // control thread, handle pending clear cleanly via generation or inline sync.
        let mut head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        let cap = self.buf.len();
        for sample in samples {
            if head.wrapping_sub(tail) >= cap {
                break;
            }
            self.buf[head & self.mask].store(sample.to_bits(), Ordering::Relaxed);
            head = head.wrapping_add(1);
        }
        self.head.store(head, Ordering::Release);
    }

    /// Request an immediate logical clear (safe from producer or control thread).
    pub(crate) fn request_clear(&self) {
        self.clear_req.store(true, Ordering::Release);
    }

    /// Consumer side: apply any pending clear and return whether queue is empty.
    fn sync_clear(&self) {
        if self.clear_req.swap(false, Ordering::AcqRel) {
            let head = self.head.load(Ordering::Acquire);
            self.tail.store(head, Ordering::Release);
        }
    }

    /// Consumer side: peek at index `offset` from tail (0 = front).
    pub(crate) fn get(&self, offset: usize) -> Option<f32> {
        self.sync_clear();
        let head = self.head.load(Ordering::Acquire);
        let tail = self.tail.load(Ordering::Relaxed);
        if offset >= head.wrapping_sub(tail) {
            return None;
        }
        Some(f32::from_bits(self.buf[tail.wrapping_add(offset) & self.mask].load(Ordering::Relaxed)))
    }

    #[cfg(test)]
    pub(crate) fn front(&self) -> Option<f32> {
        self.get(0)
    }

    /// Consumer side: pop front sample.
    pub(crate) fn pop(&self) -> Option<f32> {
        self.sync_clear();
        let head = self.head.load(Ordering::Acquire);
        let tail = self.tail.load(Ordering::Relaxed);
        if head == tail {
            return None;
        }
        let sample = f32::from_bits(self.buf[tail & self.mask].load(Ordering::Relaxed));
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        Some(sample)
    }

    /// Consumer side: discard all currently queued samples.
    pub(crate) fn drain_all(&self) {
        self.clear_req.store(false, Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        self.tail.store(head, Ordering::Release);
    }

    /// Consumer side: copy the most recent `count` queued samples without consuming them.
    pub(crate) fn peek_recent(&self, count: usize) -> Vec<f32> {
        self.sync_clear();
        let head = self.head.load(Ordering::Acquire);
        let tail = self.tail.load(Ordering::Relaxed);
        let available = head.wrapping_sub(tail);
        let take = available.min(count);
        let start = head.wrapping_sub(take);
        let mut out = Vec::with_capacity(take);
        for i in 0..take {
            out.push(f32::from_bits(self.buf[start.wrapping_add(i) & self.mask].load(Ordering::Relaxed)));
        }
        out
    }

    /// Consumer side: drain up to `max` samples; if backlog exceeds `max_backlog`, drop oldest first.
    pub(crate) fn drain_fresh(&self, count: usize, max_backlog: usize) -> Vec<f32> {
        self.sync_clear();
        let head = self.head.load(Ordering::Acquire);
        let mut tail = self.tail.load(Ordering::Relaxed);
        let available = head.wrapping_sub(tail);
        if available > max_backlog {
            tail = head.wrapping_sub(max_backlog);
        }
        let take = head.wrapping_sub(tail).min(count);
        let mut out = Vec::with_capacity(take);
        for i in 0..take {
            out.push(f32::from_bits(self.buf[tail.wrapping_add(i) & self.mask].load(Ordering::Relaxed)));
        }
        self.tail.store(tail.wrapping_add(take), Ordering::Release);
        out
    }
}

/// Wait-free single-writer circular history buffer for rendered speaker reference audio.
pub(crate) struct HistoryRing {
    buf: Box<[AtomicU32]>,
    mask: usize,
    written: AtomicUsize,
}

impl HistoryRing {
    pub(crate) fn new(cap: usize) -> Self {
        debug_assert!(cap.is_power_of_two() && cap >= 2);
        let buf = (0..cap).map(|_| AtomicU32::new(0)).collect::<Vec<_>>().into_boxed_slice();
        Self { buf, mask: cap - 1, written: AtomicUsize::new(0) }
    }

    pub(crate) fn push(&self, sample: f32) {
        let pos = self.written.load(Ordering::Relaxed);
        self.buf[pos & self.mask].store(sample.to_bits(), Ordering::Relaxed);
        self.written.store(pos.wrapping_add(1), Ordering::Release);
    }

    pub(crate) fn snapshot_recent(&self, count: usize) -> Vec<f32> {
        let pos = self.written.load(Ordering::Acquire);
        let take = pos.min(self.buf.len()).min(count);
        let start = pos.wrapping_sub(take);
        let mut out = Vec::with_capacity(take);
        for i in 0..take {
            out.push(f32::from_bits(self.buf[start.wrapping_add(i) & self.mask].load(Ordering::Relaxed)));
        }
        out
    }
}

// Start each burst slightly behind the network so adjacent units can join
// without a gap. Count device frames, including for a very short final word.
#[derive(Default)]
struct Playout {
    primed: bool,
    delay: usize,
}

impl Playout {
    fn ready(&mut self, empty: bool, rate: u32) -> bool {
        if empty {
            self.primed = false;
            return false;
        }
        if !self.primed {
            self.primed = true;
            self.delay = rate as usize / 6; // ~167 ms jitter buffer
        }
        if self.delay == 0 {
            return true;
        }
        self.delay -= 1;
        false
    }

    fn reset(&mut self) {
        self.primed = false;
        self.delay = 0;
    }
}

pub(crate) struct Audio {
    input: Arc<SpscRing>,
    output: Arc<SpscRing>,
    rendered: Arc<HistoryRing>,
    origin: Instant,
    last_sound_ms: Arc<AtomicU64>,
    pub failed: tokio::sync::Mutex<tokio::sync::mpsc::Receiver<()>>,
    _stop: std::sync::mpsc::Sender<()>,
}

impl Audio {
    pub fn level(&self) -> f32 {
        let mut recent = self.input.peek_recent(800);
        let n = recent.len();
        if n == 0 {
            return 0.;
        }
        suppress_echo(&mut recent, &self.rendered);
        let power: f32 = recent.iter().map(|s| s * s).sum();
        ((power / n as f32).sqrt() * 8.).min(1.)
    }

    /// The transcription reader is the sole microphone consumer during screen sharing.
    pub fn speech_cursor(&self) -> usize {
        self.input.head.load(Ordering::Acquire)
    }

    pub fn speech_samples(&self, cursor: &mut usize) -> Vec<u8> {
        let head = self.speech_cursor();
        let count = head.wrapping_sub(*cursor).min(UNIT);
        *cursor = head;
        let pcm: Vec<_> = (0..count).map(|i| {
            let pos = head.wrapping_sub(count).wrapping_add(i) & self.input.mask;
            f32::from_bits(self.input.buf[pos].load(Ordering::Relaxed))
        }).collect();
        self.input.tail.store(head, Ordering::Release);
        pcm.into_iter().flat_map(|v| ((v.clamp(-1., 1.) * 32767.) as i16).to_le_bytes()).collect()
    }

    pub fn discard_input(&self) {
        self.input.drain_all();
    }

    #[cfg(test)]
    pub fn fixture() -> (Self, tokio::sync::mpsc::Sender<()>, Arc<SpscRing>) {
        let (send, failed) = tokio::sync::mpsc::channel(1);
        let output = Arc::new(SpscRing::new(OUTPUT_CAP));
        let audio = Self {
            input: Arc::new(SpscRing::new(INPUT_CAP)),
            rendered: Arc::new(HistoryRing::new(RENDERED_CAP)),
            output: output.clone(),
            origin: Instant::now(),
            last_sound_ms: Arc::new(AtomicU64::new(0)),
            failed: tokio::sync::Mutex::new(failed),
            _stop: std::sync::mpsc::channel().0,
        };
        (audio, send, output)
    }

    pub async fn open() -> Result<Self, String> {
        let input = Arc::new(SpscRing::new(INPUT_CAP));
        let output = Arc::new(SpscRing::new(OUTPUT_CAP));
        let rendered = Arc::new(HistoryRing::new(RENDERED_CAP));
        let origin = Instant::now();
        let last_sound_ms = Arc::new(AtomicU64::new(0));
        let (send, failed) = tokio::sync::mpsc::channel(1);
        let (stop, wait) = std::sync::mpsc::channel();
        let (tx, rx) = oneshot::channel();
        let audio = Self {
            rendered: rendered.clone(),
            input: input.clone(),
            output: output.clone(),
            origin,
            last_sound_ms: last_sound_ms.clone(),
            failed: tokio::sync::Mutex::new(failed),
            _stop: stop,
        };
        thread::Builder::new()
            .name("modelbest-audio".into())
            .spawn(move || match microphone(input, send) {
                Ok(_streams) => {
                    if tx.send(Ok(())).is_ok() {
                        let _ = wait.recv();
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                }
            })
            .map_err(|_| "无法启动语音线程")?;
        rx.await.map_err(|_| "音频设备启动失败")??;
        Ok(audio)
    }

    pub fn take_unit(&self) -> Vec<f32> {
        // Keep backlog bounded to ~1.5 s so latency never drifts while still carrying fractional spill.
        let mut unit = self.input.drain_fresh(UNIT, UNIT + UNIT / 2);
        suppress_echo(&mut unit, &self.rendered);
        let actual = unit.len();
        if actual < UNIT {
            // Smoothly taper the last sample over 16 samples to avoid hard zero-click glitches.
            let last = unit.last().copied().unwrap_or(0.);
            let ramp = (UNIT - actual).min(16);
            for i in 0..ramp {
                let factor = 1. - (i + 1) as f32 / (ramp + 1) as f32;
                unit.push(last * factor);
            }
            unit.resize(UNIT, 0.);
        }
        unit
    }

    pub fn play(&self, samples: Vec<f32>) {
        if samples.is_empty() {
            return;
        }
        // If a stop_playing() was just issued before new speech arrived, sync_clear on consumer
        // would drop these new samples unless we advance tail first when clear_req is still pending.
        if self.output.clear_req.load(Ordering::Acquire) {
            self.output.sync_clear();
        }
        let space = (OUTPUT_RATE * 8).saturating_sub(self.output.len());
        self.output.extend(samples.into_iter().take(space));
    }

    pub fn queued_ms(&self) -> u64 {
        (self.output.len() * 1000 / OUTPUT_RATE) as u64
    }

    pub fn playing(&self) -> bool {
        !self.output.is_empty()
    }

    /// True while audio is queued OR within TAIL_HOLD_MS after speaker output stopped,
    /// protecting against room/hardware tail echo triggering false barge-in.
    pub fn playing_or_tail(&self) -> bool {
        if self.playing() {
            return true;
        }
        let last = self.last_sound_ms.load(Ordering::Relaxed);
        if last == 0 {
            return false;
        }
        let now = self.origin.elapsed().as_millis() as u64;
        now.saturating_sub(last) < TAIL_HOLD_MS
    }

    pub fn stop_playing(&self) {
        self.output.request_clear();
        // Keep tail hold briefly active if speaker was just emitting sound.
        if self.last_sound_ms.load(Ordering::Relaxed) > 0 {
            self.last_sound_ms.store(self.origin.elapsed().as_millis() as u64, Ordering::Relaxed);
        }
    }

    pub async fn try_failed(&self) -> bool {
        self.failed.lock().await.try_recv().is_ok()
    }
}

fn device_config(device: &Device, input: bool) -> Result<(StreamConfig, SampleFormat), &'static str> {
    let format = if input { device.default_input_config() } else { device.default_output_config() }
        .map_err(|_| "无法读取默认音频设备格式")?;
    let sample_format = format.sample_format();
    if !matches!(sample_format, SampleFormat::F32 | SampleFormat::I16 | SampleFormat::U16)
        || format.channels() == 0
        || format.sample_rate().0 == 0
    {
        return Err("默认音频设备格式不受支持，请切换 Windows 默认音频设备");
    }
    Ok((format.config(), sample_format))
}

#[inline]
fn i16_to_f32(v: i16) -> f32 {
    v as f32 / 32768.0
}

#[inline]
fn u16_to_f32(v: u16) -> f32 {
    (v as f32 - 32768.0) / 32768.0
}

#[inline]
fn f32_to_i16(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

#[inline]
fn f32_to_u16(v: f32) -> u16 {
    ((v.clamp(-1.0, 1.0) * 32767.0) + 32768.0).round().clamp(0.0, 65535.0) as u16
}

fn build_input_stream(
    mic: &Device,
    capture: &StreamConfig,
    fmt: SampleFormat,
    input: Arc<SpscRing>,
    report: tokio::sync::mpsc::Sender<()>,
) -> Result<Stream, &'static str> {
    let channels = capture.channels as usize;
    let input_rate = capture.sample_rate.0;
    let mut resampler = Downsample::default();
    let err_cb = move |_| {
        let _ = report.try_send(());
    };
    let stream = match fmt {
        SampleFormat::F32 => mic.build_input_stream(
            capture,
            move |data: &[f32], _| {
                for frame in data.chunks_exact(channels) {
                    let mono = frame.iter().sum::<f32>() / channels as f32;
                    resampler.push_ring(mono, input_rate, &input);
                }
            },
            err_cb,
            None,
        ),
        SampleFormat::I16 => mic.build_input_stream(
            capture,
            move |data: &[i16], _| {
                for frame in data.chunks_exact(channels) {
                    let mono = frame.iter().map(|&v| i16_to_f32(v)).sum::<f32>() / channels as f32;
                    resampler.push_ring(mono, input_rate, &input);
                }
            },
            err_cb,
            None,
        ),
        SampleFormat::U16 => mic.build_input_stream(
            capture,
            move |data: &[u16], _| {
                for frame in data.chunks_exact(channels) {
                    let mono = frame.iter().map(|&v| u16_to_f32(v)).sum::<f32>() / channels as f32;
                    resampler.push_ring(mono, input_rate, &input);
                }
            },
            err_cb,
            None,
        ),
        _ => return Err("麦克风采样格式不受支持"),
    };
    stream.map_err(|_| "无法打开麦克风，请检查系统权限")
}

fn render_next_sample(
    output: &SpscRing,
    rendered: &HistoryRing,
    playout: &mut Playout,
    phase: &mut u32,
    reference: &mut Downsample,
    output_rate: u32,
    origin: Instant,
    last_sound_ms: &AtomicU64,
) -> f32 {
    if output.clear_req.swap(false, Ordering::AcqRel) {
        let head = output.head.load(Ordering::Acquire);
        output.tail.store(head, Ordering::Release);
        playout.reset();
        *phase = 0;
    }
    if !playout.ready(output.is_empty(), output_rate) {
        *phase = 0;
        reference.push_history(0., output_rate, rendered);
        return 0.;
    }
    let a = output.get(0).unwrap_or_default();
    let b = output.get(1).unwrap_or(a);
    let sample = a + (b - a) * (*phase as f32) / (output_rate as f32);
    reference.push_history(sample, output_rate, rendered);
    if sample.abs() > 0.002 {
        last_sound_ms.store(origin.elapsed().as_millis().max(1) as u64, Ordering::Relaxed);
    }
    *phase += OUTPUT_RATE as u32;
    while *phase >= output_rate {
        let _ = output.pop();
        *phase -= output_rate;
    }
    sample
}

fn build_output_stream(
    speaker: &Device,
    playback: &StreamConfig,
    fmt: SampleFormat,
    output: Arc<SpscRing>,
    rendered: Arc<HistoryRing>,
    origin: Instant,
    last_sound_ms: Arc<AtomicU64>,
    failed: tokio::sync::mpsc::Sender<()>,
) -> Result<Stream, &'static str> {
    let output_channels = playback.channels as usize;
    let output_rate = playback.sample_rate.0;
    let mut phase = 0u32;
    let mut playout = Playout::default();
    let mut reference = Downsample::default();
    let err_cb = move |_| {
        let _ = failed.try_send(());
    };
    let stream = match fmt {
        SampleFormat::F32 => speaker.build_output_stream(
            playback,
            move |data: &mut [f32], _| {
                for frame in data.chunks_exact_mut(output_channels) {
                    let s = render_next_sample(
                        &output, &rendered, &mut playout, &mut phase, &mut reference,
                        output_rate, origin, &last_sound_ms,
                    );
                    frame.fill(s);
                }
            },
            err_cb,
            None,
        ),
        SampleFormat::I16 => speaker.build_output_stream(
            playback,
            move |data: &mut [i16], _| {
                for frame in data.chunks_exact_mut(output_channels) {
                    let s = render_next_sample(
                        &output, &rendered, &mut playout, &mut phase, &mut reference,
                        output_rate, origin, &last_sound_ms,
                    );
                    frame.fill(f32_to_i16(s));
                }
            },
            err_cb,
            None,
        ),
        SampleFormat::U16 => speaker.build_output_stream(
            playback,
            move |data: &mut [u16], _| {
                for frame in data.chunks_exact_mut(output_channels) {
                    let s = render_next_sample(
                        &output, &rendered, &mut playout, &mut phase, &mut reference,
                        output_rate, origin, &last_sound_ms,
                    );
                    frame.fill(f32_to_u16(s));
                }
            },
            err_cb,
            None,
        ),
        _ => return Err("播放设备采样格式不受支持"),
    };
    stream.map_err(|_| "无法打开播放设备")
}

fn microphone(input: Arc<SpscRing>, failed: tokio::sync::mpsc::Sender<()>) -> Result<Stream, &'static str> {
    let mic = cpal::default_host().default_input_device().ok_or("找不到默认麦克风")?;
    let (capture, format) = device_config(&mic, true)?;
    let recorder = build_input_stream(&mic, &capture, format, input, failed)?;
    recorder.play().map_err(|_| "启动收音失败，请检查麦克风权限")?;
    Ok(recorder)
}

// Estimate the direct speaker-to-mic path from rendered audio using coarse stride-4
// search plus ±4 sample local refinement (covering up to 300 ms lag).
fn suppress_echo(mic: &mut [f32], rendered: &HistoryRing) {
    const WINDOW: usize = UNIT / 25;
    const MAX_LAG: usize = UNIT * 3 / 10; // 300 ms
    if mic.len() < WINDOW {
        return;
    }
    let reference = rendered.snapshot_recent(mic.len() + MAX_LAG);
    if reference.len() < mic.len() || !reference.iter().any(|x| x.abs() > 0.005) {
        return;
    }
    let mut loudest = 0.;
    let mut offset = 0;
    for (index, chunk) in mic.chunks_exact(WINDOW).enumerate() {
        let power = chunk.iter().map(|x| x * x).sum::<f32>();
        if power > loudest {
            offset = index * WINDOW;
            loudest = power;
        }
    }
    if loudest < 0.001 {
        return;
    }

    let max_start = reference.len() - mic.len();
    let probe = &mic[offset..offset + WINDOW];
    let mut best_score = 0.;
    let mut best = 0;
    for start in (0..=max_start).step_by(4) {
        let mut dot = 0.;
        let mut power = 0.;
        let samples = &reference[start + offset..start + offset + WINDOW];
        for i in (0..WINDOW).step_by(4) {
            dot += probe[i] * samples[i];
            power += samples[i] * samples[i];
        }
        let score = dot * dot / (power + 1e-6);
        if score > best_score {
            best_score = score;
            best = start;
        }
    }
    // Refine lag around coarse peak at single-sample resolution.
    let refine_lo = best.saturating_sub(4);
    let refine_hi = (best + 4).min(max_start);
    let mut refined = best;
    let mut refined_score = 0.;
    for start in refine_lo..=refine_hi {
        let mut dot = 0.;
        let mut power = 0.;
        let samples = &reference[start + offset..start + offset + WINDOW];
        for i in (0..WINDOW).step_by(2) {
            dot += probe[i] * samples[i];
            power += samples[i] * samples[i];
        }
        let score = dot * dot / (power + 1e-6);
        if score > refined_score {
            refined_score = score;
            refined = start;
        }
    }

    let aligned = &reference[refined..refined + mic.len()];
    let mut dot = 0.;
    let mut power = 0.;
    for (x, y) in probe.iter().zip(&aligned[offset..]) {
        dot += x * y;
        power += y * y;
    }
    if power < 0.001 || dot * dot < 0.45 * loudest * power {
        return;
    }
    let gain = (dot / power).clamp(-1.2, 1.2);
    for (sample, echo) in mic.iter_mut().zip(aligned) {
        *sample = (*sample - gain * echo).clamp(-1., 1.);
    }
}

// Integrate the overlap with each 16 kHz sample, retaining the fractional part across callbacks.
#[derive(Default)]
struct Downsample {
    phase: u32,
    sum: f32,
}

impl Downsample {
    #[cfg(test)]
    fn push(&mut self, sample: f32, rate: u32, queue: &mut std::collections::VecDeque<f32>) {
        self.push_with(sample, rate, |out| {
            if queue.len() == UNIT {
                queue.pop_front();
            }
            queue.push_back(out);
        });
    }

    fn push_ring(&mut self, sample: f32, rate: u32, ring: &SpscRing) {
        self.push_with(sample, rate, |out| {
            let _ = ring.push(out);
        });
    }

    fn push_history(&mut self, sample: f32, rate: u32, ring: &HistoryRing) {
        self.push_with(sample, rate, |out| ring.push(out));
    }

    #[inline]
    fn push_with(&mut self, sample: f32, rate: u32, mut emit: impl FnMut(f32)) {
        let mut remaining = UNIT as u32;
        while remaining > 0 {
            let span = remaining.min(rate - self.phase);
            self.sum += sample * span as f32;
            self.phase += span;
            remaining -= span;
            if self.phase == rate {
                emit((self.sum / rate as f32).clamp(-1., 1.));
                self.phase = 0;
                self.sum = 0.;
            }
        }
    }
}

#[cfg(test)]
#[path = "audio_tests.rs"]
mod tests;
