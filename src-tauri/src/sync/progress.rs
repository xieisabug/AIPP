//! Ephemeral counters only. A byte leaving a request buffer is not a receipt.
//! Count uploads after acknowledgement and downloads as the HTTP body is read.
use super::*;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    Preparing,
    Upload,
    UploadParts,
    Download,
    DownloadParts,
    Applying,
    Confirming,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Snapshot {
    phase: Phase,
    done: usize,
    total: Option<usize>,
    resumed: usize,
    rows: usize,
    batch_bytes: usize,
    elapsed_ms: u64,
    idle_ms: u64,
    attempt: u8,
}

pub(super) struct Meter {
    value: Snapshot,
    start: Instant,
    changed: Instant,
    emitted: Instant,
}

impl Meter {
    fn new(phase: Phase, offset: usize, total: Option<usize>, now: Instant) -> Self {
        Self {
            value: Snapshot {
                phase, done: offset, total, resumed: offset, rows: 0, batch_bytes: 0,
                elapsed_ms: 0, idle_ms: 0, attempt: 1,
            },
            start: now,
            changed: now,
            emitted: now,
        }
    }

    fn snapshot(&self, now: Instant) -> Snapshot {
        Snapshot {
            elapsed_ms: now.duration_since(self.start).as_millis() as u64,
            idle_ms: now.duration_since(self.changed).as_millis() as u64,
            ..self.value
        }
    }

    fn advance(&mut self, done: usize, now: Instant) -> bool {
        if done != self.value.done {
            self.changed = now;
            self.value.done = done;
        }
        self.value.phase == Phase::UploadParts
            || self.value.total == Some(done)
            || now.duration_since(self.emitted) >= Duration::from_millis(250)
    }

    fn part_attempt(&mut self, offset: usize, attempt: u8, now: Instant) -> bool {
        // On retry discard only the unverified bytes of the current part.
        let changed = self.value.attempt != attempt || self.value.done != offset;
        self.value.attempt = attempt;
        if changed {
            self.advance(offset, now);
            self.changed = now;
        }
        changed
    }

    fn next_batch(&mut self, bytes: usize, now: Instant) {
        // Keep consecutive ordinary uploads on the same clock, including receipt latency.
        if self.value.phase != Phase::Upload {
            *self = Self::new(Phase::Upload, 0, None, now);
        }
        self.value.batch_bytes = bytes;
        self.changed = now;
    }

    fn acknowledge(&mut self, rows: usize, now: Instant) {
        self.value.rows += rows;
        self.value.done += self.value.batch_bytes;
        self.value.batch_bytes = 0;
        self.changed = now;
    }
}

#[derive(Default)]
pub(super) struct Progress(std::sync::Mutex<Option<Meter>>);

impl Progress {
    pub fn clear(&self) {
        *self.0.lock().unwrap() = None;
    }

    pub fn snapshot(&self) -> Option<Snapshot> {
        self.0.lock().unwrap().as_ref().map(|m| m.snapshot(Instant::now()))
    }
}

// Frequent body reads must never trigger sync_status, database scans or keychain reads.
fn update(app: &AppHandle, change: impl FnOnce(&mut Meter, Instant) -> bool) {
    let Some(state) = app.try_state::<SyncState>() else { return };
    let snapshot = {
        let mut guard = state.progress.0.lock().unwrap();
        let now = Instant::now();
        let meter = guard.get_or_insert_with(|| Meter::new(Phase::Preparing, 0, None, now));
        if !change(meter, now) {
            return;
        }
        meter.emitted = now;
        meter.snapshot(now)
    };
    let _ = app.emit("sync_transfer_progress", snapshot);
}

pub(super) fn begin(app: &AppHandle, phase: Phase, offset: usize, total: Option<usize>) {
    update(app, |meter, now| {
        *meter = Meter::new(phase, offset, total, now);
        true
    });
}

pub(super) fn batch(app: &AppHandle, bytes: usize) {
    update(app, |meter, now| {
        meter.next_batch(bytes, now);
        true
    });
}

pub(super) fn acknowledged(app: &AppHandle, rows: usize) {
    update(app, |meter, now| {
        meter.acknowledge(rows, now);
        true
    });
}

pub(super) fn advance(app: &AppHandle, done: usize) {
    update(app, |meter, now| meter.advance(done, now));
}

pub(super) fn part_attempt(app: &AppHandle, offset: usize, attempt: u8) {
    update(app, |meter, now| meter.part_attempt(offset, attempt, now));
}

pub(super) async fn read_page(
    app: &AppHandle,
    cancel: &CancellationToken,
    mut response: reqwest::Response,
) -> Result<PullResponse, String> {
    let total = response.content_length().and_then(|n| usize::try_from(n).ok()).filter(|&n| n > 0);
    update(app, |meter, _| {
        meter.value.total = total;
        true
    });
    let mut body = Vec::new();
    while let Some(bytes) = await_or_cancel(cancel, response.chunk()).await? {
        body.extend_from_slice(&bytes);
        advance(app, body.len());
    }
    serde_json::from_slice(&body).map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "progress_tests.rs"]
mod tests;
