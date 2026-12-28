//! Opt-in execution records for a local Windows user. Never use the ordinary
//! diagnostics sink for message content, screenshots or submitted audio.
use super::session::Version;
use serde_json::{json, Value};

#[cfg(windows)]
pub(crate) use local::init;

pub(super) fn begin(version: Version) {
    #[cfg(windows)]
    local::begin(version);
}

pub(crate) fn save(version: Version, stage: &'static str, data: impl FnOnce() -> Value) {
    #[cfg(windows)]
    local::save(version, stage, data);
}

pub(super) fn messages(messages: &[genai::chat::ChatMessage]) -> Value {
    let mut media: Vec<Value> = Vec::new();
    let mut history = Vec::new();
    for message in messages {
        let mut parts = Vec::new();
        for part in message.content.parts() {
            if let Some(text) = part.as_text() {
                parts.push(json!({"text": text}));
            } else if let Some(binary) = part.as_binary() {
                parts.push(json!({"media": media.len(), "type": binary.content_type}));
                media.push(Value::String(binary.clone().into_url()));
            }
        }
        history.push(json!({"role": message.role, "parts": parts}));
    }
    let mut data = json!({});
    data["messages"] = Value::Array(history);
    data["media"] = Value::Array(media);
    data
}

// An interrupted stream can already have triggered actions. Keep its visible
// text even when the outer select drops the future before a final reply exists.
pub(super) struct Response {
    version: Version,
    call: u64,
    partial: Option<String>,
}

impl Response {
    pub fn new(version: Version, call: u64) -> Self {
        #[cfg(windows)]
        let partial = local::active(version).then(String::new);
        #[cfg(not(windows))]
        let partial = None;
        Self { version, call, partial }
    }

    pub fn push(&mut self, chunk: &str) {
        if let Some(text) = &mut self.partial {
            text.push_str(chunk);
        }
    }

    pub fn finish(&mut self, text: &str, stop: &impl std::fmt::Debug) {
        self.partial = None;
        save(self.version, "vision_response", || {
            json!({
                "call": self.call, "text": text, "stop": format!("{stop:?}"), "partial": false,
            })
        });
    }
}

impl Drop for Response {
    fn drop(&mut self) {
        if let Some(text) = self.partial.take() {
            save(self.version, "vision_response", || {
                json!({
                    "call": self.call, "text": text, "partial": true,
                })
            });
        }
    }
}

#[cfg(windows)]
mod local {
    use super::*;
    use flate2::{write::GzEncoder, Compression};
    use std::{
        collections::VecDeque,
        fs::{self, OpenOptions},
        io::{self, Write},
        path::PathBuf,
        sync::{
            atomic::{AtomicU64, Ordering},
            mpsc, OnceLock,
        },
        time::{Duration, SystemTime},
    };
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB},
    };

    const LIMIT: u64 = 512 * 1024 * 1024;
    const KEEP: Duration = Duration::from_secs(7 * 86400);
    static WRITER: OnceLock<Writer> = OnceLock::new();

    struct Writer {
        marker: PathBuf,
        session: AtomicU64,
        tx: mpsc::SyncSender<Record>,
    }

    struct Record {
        version: Version,
        stage: &'static str,
        time: chrono::DateTime<chrono::Utc>,
        data: Value,
    }

    pub(crate) fn init(dir: PathBuf) {
        let marker = dir.join("cua-context.enabled");
        let folder = dir.join("cua-context");
        let (tx, rx) = mpsc::sync_channel::<Record>(64);
        let started = std::thread::Builder::new().name("cua-context".into()).spawn(move || {
            let mut archive = Archive::open(folder);
            let mut seq = 0_u64;
            loop {
                match rx.recv_timeout(Duration::from_secs(3600)) {
                    Ok(record) => {
                        seq += 1;
                        let version = record.version;
                        if let Err(error) = archive.write(seq, record) {
                            tracing::warn!(kind = ?error.kind(), "CUA encrypted record unavailable");
                            super::super::diagnostics::status(version, "context_error", "write");
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => archive.prune(),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
        if started.is_ok() {
            let _ = WRITER.set(Writer { marker, session: AtomicU64::new(0), tx });
        }
    }

    pub(super) fn begin(version: Version) {
        let Some(writer) = WRITER.get() else { return };
        let enabled = writer.marker.is_file();
        writer.session.store(if enabled { version.session_id } else { 0 }, Ordering::Release);
        super::super::diagnostics::record(
            version,
            "context_recording",
            &[("enabled", enabled as u64)],
        );
    }

    pub(super) fn active(version: Version) -> bool {
        version.session_id != 0
            && WRITER.get().is_some_and(|w| w.session.load(Ordering::Acquire) == version.session_id)
    }

    pub(super) fn save(version: Version, stage: &'static str, data: impl FnOnce() -> Value) {
        let Some(writer) = WRITER.get() else { return };
        if !active(version) {
            return;
        }
        let entry = Record { version, stage, time: chrono::Utc::now(), data: data() };
        if writer.tx.try_send(entry).is_err() {
            super::super::diagnostics::status(version, "context_error", "queue");
        }
    }

    // Current-user DPAPI only. No plaintext fallback, including temporary files.
    fn protect(input: &mut [u8]) -> io::Result<Vec<u8>> {
        let size = u32::try_from(input.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        let data = CRYPT_INTEGER_BLOB { cbData: size, pbData: input.as_mut_ptr() };
        let mut result = CRYPT_INTEGER_BLOB::default();
        // SAFETY: input lives through this synchronous call, DPAPI allocates the
        // output on success and specifies LocalFree as the matching deallocator.
        unsafe {
            if CryptProtectData(
                &data,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut result,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let bytes = std::slice::from_raw_parts(result.pbData, result.cbData as usize).to_vec();
            LocalFree(result.pbData.cast());
            Ok(bytes)
        }
    }

    struct Archive {
        root: PathBuf,
        run: String,
        files: VecDeque<(SystemTime, PathBuf, u64)>,
        bytes: u64,
    }

    impl Archive {
        fn open(root: PathBuf) -> Self {
            let run = format!("{}-{}", chrono::Utc::now().timestamp_millis(), std::process::id());
            let mut files = Vec::new();
            let mut bytes = 0;
            if let Ok(entries) = fs::read_dir(&root) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    let Some(name) = path.file_name().and_then(|s| s.to_str()) else { continue };
                    if !name.starts_with("trace-") || !name.ends_with(".cua") {
                        continue;
                    }
                    let Ok(meta) = entry.metadata() else { continue };
                    if !meta.is_file() {
                        continue;
                    }
                    let Ok(modified) = meta.modified() else { continue };
                    files.push((modified, path, meta.len()));
                    bytes += meta.len();
                }
            }
            files.sort_unstable();
            let mut archive = Self { root, run, files: files.into(), bytes };
            archive.prune();
            archive
        }

        fn prune(&mut self) {
            while let Some((time, path, len)) = self.files.front() {
                if self.bytes <= LIMIT && time.elapsed().unwrap_or_default() < KEEP {
                    break;
                }
                if let Err(e) = fs::remove_file(path) {
                    if e.kind() != io::ErrorKind::NotFound {
                        tracing::warn!(kind = ?e.kind(), "CUA context cleanup failed");
                        break;
                    }
                }
                self.bytes -= len;
                self.files.pop_front();
            }
        }

        fn write(&mut self, seq: u64, record: Record) -> io::Result<()> {
            let v = record.version;
            let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
            let mut row = json!({
                "time": record.time.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                "session": v.session_id, "scope": v.scope_epoch, "turn": v.turn_rev,
                "seq": seq, "stage": record.stage,
            });
            row["data"] = record.data;
            serde_json::to_writer(&mut encoder, &row)?;
            drop(row);
            let encrypted = protect(&mut encoder.finish()?)?;
            fs::create_dir_all(&self.root)?;
            let file = self.root.join(format!(
                "trace-{}-{}.{seq:010}.{}.cua",
                self.run, v.session_id, record.stage
            ));
            let mut out = OpenOptions::new().write(true).create_new(true).open(&file)?;
            if let Err(error) = out.write_all(&encrypted) {
                drop(out);
                let _ = fs::remove_file(file);
                return Err(error);
            }
            drop(out);
            let size = encrypted.len() as u64;
            self.files.push_back((SystemTime::now(), file, size));
            self.bytes += size;
            self.prune();
            Ok(())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        include!("replay_tests.rs");
    }
}
