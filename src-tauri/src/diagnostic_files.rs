use serde_json::Value;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

pub(crate) const SEGMENT: u64 = 2 * 1024 * 1024;
const LIMIT: u64 = 50 * 1024 * 1024;
pub(crate) const KEEP: Duration = Duration::from_secs(7 * 86400);

pub(crate) struct LogFiles {
    prefix: &'static str,
    dir: PathBuf,
    current: Option<File>,
    pub(crate) bytes: u64,
    day: chrono::NaiveDate,
}

impl LogFiles {
    #[cfg(windows)]
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self::with_prefix(dir, "memory-")
    }

    pub(crate) fn with_prefix(dir: PathBuf, prefix: &'static str) -> Self {
        Self { dir, prefix, current: None, bytes: 0, day: chrono::Utc::now().date_naive() }
    }

    pub(crate) fn write(&mut self, event: &Value) -> io::Result<()> {
        let mut line = serde_json::to_vec(event)?;
        line.push(b'\n');
        let now = chrono::Utc::now();
        if self.current.is_none() || self.day != now.date_naive() || self.bytes + line.len() as u64 > SEGMENT {
            self.current = None;
            fs::create_dir_all(&self.dir)?;
            prune(&self.dir, self.prefix)?;
            let path = self.dir.join(format!("{}{}-{}.jsonl", self.prefix, now.timestamp_millis(), std::process::id()));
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
fn prune(dir: &Path, prefix: &str) -> io::Result<()> {
    let mut files = Vec::new();
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name();
        let name = name.to_string_lossy();
        let Some(stem) = name.strip_prefix(prefix).and_then(|s| s.strip_suffix(".jsonl")) else { continue };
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
