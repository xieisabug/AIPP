//! Transport for sealed envelopes. Chunks carry opaque bytes only. Publication
//! and the apply cursor still belong to the existing push/pull transactions.
use super::*;
use reqwest::RequestBuilder;

pub(super) const PART: usize = 4 * 1024 * 1024;

pub(super) fn pull_url(base: &str, cursor: i64, enabled: bool) -> String {
    let mut url = format!("{base}/v1/sync/pull?cursor={cursor}&limit=500");
    if enabled {
        url.push_str(&format!("&max_bytes={PART}"));
    }
    url
}
const MAX_BOX: usize = 128 * 1024 * 1024;
const INVALID: &str = "同步分块长度或摘要不匹配，已停止应用";

fn digest(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

// Pin the format before marking a dispatch. Events sent by an older client
// must continue to serialize byte-for-byte identically after an upgrade.
pub(super) fn pin(
    conn: &Connection,
    events: &[(i64, PushEvent)],
    enabled: bool,
) -> Result<HashSet<String>, String> {
    let mut ids = HashSet::new();
    if !enabled {
        return Ok(ids);
    }
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    for (id, event) in events {
        tx.execute(
            "UPDATE sync_outbox SET use_compression=1 WHERE id=?1 AND event_id=?2 AND sent_once=0",
            params![id, event.event_id],
        )
        .map_err(|e| e.to_string())?;
        let selected: bool = tx
            .query_row(
                "SELECT use_compression FROM sync_outbox WHERE id=?1 AND event_id=?2",
                params![id, event.event_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .unwrap_or(false);
        if selected {
            ids.insert(event.event_id.clone());
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(ids)
}

pub(super) fn needs_parts(event: &PushEvent) -> bool {
    event
        .payload
        .as_ref()
        .and_then(|p| p["fields"]["box"].as_str())
        .is_some_and(|s| s.len() + 2048 > PART)
}

pub(super) struct Link<'a> {
    pub app: Option<&'a AppHandle>,
    pub base: &'a str,
    pub token: &'a str,
    pub device: &'a str,
    pub generation: &'a str,
    pub cancel: &'a CancellationToken,
    #[cfg(test)]
    pub observe: Option<fn(JsonValue)>,
    #[cfg(test)]
    pub interrupt: bool,
}

impl<'a> Link<'a> {
    pub fn new(
        base: &'a str,
        token: &'a str,
        device: &'a str,
        generation: &'a str,
        cancel: &'a CancellationToken,
    ) -> Self {
        Self {
            app: None,
            base,
            token,
            device,
            generation,
            cancel,
            #[cfg(test)]
            observe: None,
            #[cfg(test)]
            interrupt: false,
        }
    }

    async fn send(&self, stage: &str, req: RequestBuilder, sent: usize, offset: usize) -> Result<Vec<u8>, String> {
        let req = req
            .bearer_auth(self.token)
            .header("X-AIPP-Space", self.generation)
            .header("X-AIPP-Device-ID", self.device);
        for attempt in 1..=3 {
            ensure_not_cancelled(self.cancel)?;
            let request = req.try_clone().ok_or("无法重试同步分块")?;
            if stage != "chunk_status" {
                if let Some(app) = self.app {
                    progress::part_attempt(app, offset, attempt);
                }
            }
            let started = std::time::Instant::now();
            let mut code = 0;
            let mut edge = false;
            let outcome = async {
                let mut response = await_or_cancel(self.cancel, request.send()).await?;
                code = response.status().as_u16();
                edge = response.headers().contains_key("cf-ray");
                if !response.status().is_success() {
                    return Err(format!("同步分块请求失败 HTTP {code}"));
                }
                let mut data = Vec::new();
                while let Some(bytes) = await_or_cancel(self.cancel, response.chunk()).await? {
                    if data.len() + bytes.len() > PART {
                        return Err(INVALID.to_owned());
                    }
                    data.extend_from_slice(&bytes);
                    if stage == "chunk_pull" {
                        if let Some(app) = self.app {
                            progress::advance(app, offset + data.len());
                        }
                    }
                }
                if stage == "chunk_pull" {
                    let header =
                        response.headers().get("X-AIPP-Part").and_then(|h| h.to_str().ok());
                    if header != Some(digest(&data).as_str()) {
                        return Err(INVALID.to_owned());
                    }
                }
                Ok(data)
            }
            .await;
            let ms = started.elapsed().as_millis();
            tracing::debug!(stage, attempt, ms, code, sent, edge, "同步密文分块");
            #[cfg(test)]
            if let Some(observer) = self.observe {
                let mut event = json!({"stage":stage,"attempt":attempt,"ms":ms,"status":code,"cf_ray":edge,
                    "request_bytes":sent,"response_bytes":outcome.as_ref().map_or(0,Vec::len)});
                if outcome.is_err() && code < 400 {
                    event["error"] = json!("part_transfer");
                }
                observer(event);
                if code != 0 && self.base.starts_with("https://") && !edge {
                    return Err("missing Cloudflare response header".into());
                }
            }
            if outcome.is_ok() || attempt == 3 || !matches!(code,0|200|502..=504|520..=524) {
                return outcome;
            }
            tokio::select! {
                _ = self.cancel.cancelled()=>return Err(SYNC_STOPPED_MSG.into()),
                _ = tokio::time::sleep(Duration::from_secs(1<<attempt))=>{}
            }
        }
        unreachable!()
    }

    pub async fn stage(&self, event: &mut PushEvent) -> Result<(), String> {
        let fields =
            event.payload.as_mut().and_then(|v| v["fields"].as_object_mut()).ok_or(INVALID)?;
        let raw = BASE64.decode(fields["box"].as_str().ok_or(INVALID)?).map_err(|_| INVALID)?;
        if raw.len() > MAX_BOX {
            return Err("单条密文超过 128 MiB 分块上限".into());
        }
        let hash = digest(&raw);
        let url = format!("{}/v1/sync/chunks/upload/{hash}?total={}", self.base, raw.len());
        let client = sync_http_client()?;
        let progress = self.send("chunk_status", client.get(&url), 0, 0).await?;
        let mut pos = offset(&progress)?;
        if pos > raw.len() || (pos != raw.len() && pos % PART != 0) {
            return Err(INVALID.into());
        }
        if let Some(app) = self.app {
            progress::begin(app, progress::Phase::UploadParts, pos, Some(raw.len()));
        }
        #[cfg(test)]
        if let Some(f) = self.observe {
            f(json!({"stage":"upload_start","offset":pos,"bytes":raw.len()}));
        }
        while pos < raw.len() {
            let end = raw.len().min(pos + PART);
            let req = client
                .put(format!("{url}&offset={pos}"))
                .timeout(push_timeout(end - pos))
                .header("Content-Type", "application/octet-stream")
                .body(raw[pos..end].to_vec());
            let ack = self.send("chunk_push", req, end - pos, pos).await?;
            if offset(&ack)? != end {
                return Err(INVALID.into());
            }
            pos = end;
            if let Some(app) = self.app {
                progress::advance(app, pos);
            }
            #[cfg(test)]
            if self.interrupt && pos == PART && pos < raw.len() {
                return Err("test interrupt".into());
            }
        }
        fields.remove("box");
        fields.insert("upload".into(), json!(hash));
        Ok(())
    }

    pub async fn hydrate(
        &self,
        db: &mut Connection,
        changes: &mut [PullChange],
    ) -> Result<(), String> {
        for row in changes {
            let Some(fields) = row
                .payload
                .as_mut()
                .and_then(|p| p.get_mut("fields"))
                .and_then(JsonValue::as_object_mut)
            else {
                continue;
            };
            let Some(meta) = fields.get("download") else { continue };
            if row.object_type != "sealed.v1" || fields.contains_key("box") {
                return Err(INVALID.into());
            }
            let info: Descriptor = serde_json::from_value(meta.clone()).map_err(|_| INVALID)?;
            if !(29..=MAX_BOX).contains(&info.bytes)
                || info.sha256.len() != 64
                || !info.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(INVALID.into());
            }
            let raw = self.download(db, row.seq, &info).await?;
            fields.remove("download");
            fields.insert("box".into(), json!(BASE64.encode(raw)));
        }
        Ok(())
    }

    async fn download(
        &self,
        db: &mut Connection,
        seq: i64,
        info: &Descriptor,
    ) -> Result<Vec<u8>, String> {
        let tag = format!("{}:{}", self.generation, info.sha256);
        let mut data = resume(db, &tag, info.bytes)?;
        if let Some(app) = self.app {
            progress::begin(app, progress::Phase::DownloadParts, data.len(), Some(info.bytes));
        }
        #[cfg(test)]
        if let Some(f) = self.observe {
            f(json!({"stage":"download_start","offset":data.len(),"bytes":info.bytes}));
        }
        let client = sync_pull_http_client()?;
        while data.len() < info.bytes {
            let pos = data.len();
            let url = format!("{}/v1/sync/chunks/download/{seq}?offset={pos}", self.base);
            let bytes = self.send("chunk_pull", client.get(url), 0, pos).await?;
            if bytes.len() != (info.bytes - pos).min(PART) {
                return Err(INVALID.into());
            }
            db.execute(
                "INSERT OR REPLACE INTO sync_download_part(tag,offset,data) VALUES(?1,?2,?3)",
                params![tag, pos, bytes],
            )
            .map_err(|e| e.to_string())?;
            data.extend_from_slice(&bytes);
            #[cfg(test)]
            if self.interrupt && data.len() == PART && data.len() < info.bytes {
                return Err("test interrupt".into());
            }
        }
        db.execute("DELETE FROM sync_download_part WHERE tag=?1", [&tag])
            .map_err(|e| e.to_string())?;
        if digest(&data) != info.sha256 {
            return Err(INVALID.into());
        }
        Ok(data)
    }
}

#[derive(Deserialize)]
struct Descriptor {
    bytes: usize,
    sha256: String,
}

fn offset(bytes: &[u8]) -> Result<usize, String> {
    #[derive(Deserialize)]
    struct Ack {
        offset: usize,
    }
    serde_json::from_slice::<Ack>(bytes).map(|a| a.offset).map_err(|_| INVALID.to_string())
}

fn resume(db: &Connection, tag: &str, total: usize) -> Result<Vec<u8>, String> {
    // One active transfer per local sync worker. Never reuse across generations.
    db.execute("DELETE FROM sync_download_part WHERE tag<>?1", [tag]).map_err(|e| e.to_string())?;
    let mut data = Vec::new();
    let mut stmt = db
        .prepare("SELECT offset,data FROM sync_download_part WHERE tag=?1 ORDER BY offset")
        .map_err(|e| e.to_string())?;
    let entries = stmt
        .query_map([tag], |row| Ok((row.get::<_, usize>(0)?, row.get::<_, Vec<u8>>(1)?)))
        .map_err(|e| e.to_string())?;
    for entry in entries {
        let (offset, bytes) = entry.map_err(|e| e.to_string())?;
        if offset != data.len() || offset >= total || bytes.len() != (total - offset).min(PART) {
            break;
        }
        data.extend_from_slice(&bytes);
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_transfer_cache_resumes_only_contiguous_bytes_of_same_space() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SYNC_SCHEMA_SQL).unwrap();
        db.execute("INSERT INTO sync_download_part VALUES('A',0,zeroblob(?1))", [PART]).unwrap();
        db.execute("INSERT INTO sync_download_part VALUES('A',?1,zeroblob(1))", [PART * 2])
            .unwrap();
        assert_eq!(resume(&db, "A", 2 * PART + 1).unwrap().len(), PART);
        assert!(resume(&db, "B", 2 * PART + 1).unwrap().is_empty());
        assert!(resume(&db, "A", 2 * PART + 1).unwrap().is_empty());
    }
}
