//! The desktop has one inbound stream even if background data sync is paused.
use super::*;
use futures::StreamExt;
use tokio::sync::Notify;

static CHANGED: Notify = Notify::const_new();

pub(super) fn subscriptions_changed() {
    CHANGED.notify_one();
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Topics {
    sync: bool,
    webhooks: bool,
}

impl Topics {
    fn active(self) -> bool {
        self.sync || self.webhooks
    }

    fn parse(self, frame: &str) -> Option<Hint> {
        let name = frame.lines().find_map(|s| s.strip_prefix("event:")).map(str::trim)?;
        match name {
            "ready" => {
                let heartbeat = frame.lines().find_map(|s| s.strip_prefix("data:"))?;
                Some(Hint::Ready(heartbeat.trim().parse::<u64>().ok()?.clamp(5, 300)))
            }
            "webhook_ready" if self.webhooks => Some(Hint::Webhook),
            "sync" if self.sync => parse_sse_sync_cursor(frame).map(Hint::Sync),
            _ => None,
        }
    }
}

#[derive(Debug, PartialEq)]
enum Hint {
    Ready(u64),
    Sync(i64),
    Webhook,
}

fn retry_delay(failures: u32) -> Duration {
    let ceiling = (2_u64 << failures.min(5)).min(60);
    Duration::from_millis(fastrand::u64(ceiling * 500..=ceiling * 1000))
}

pub(super) async fn run(app: AppHandle) {
    let mut failures = 0;
    loop {
        let started = tokio::time::Instant::now();
        match connect(&app).await {
            Ok(false) => {
                failures = 0;
                continue;
            }
            Ok(true) => debug!("Sync notification stream closed"),
            Err(error) => debug!(%error, "Sync notification stream unavailable"),
        }
        if started.elapsed() >= Duration::from_secs(60) {
            failures = 0;
        }
        tokio::select! {
            _ = CHANGED.notified() => failures = 0,
            _ = tokio::time::sleep(retry_delay(failures)) => failures = failures.saturating_add(1),
        }
    }
}

// False means a local setting changed, so reconnect immediately with fresh credentials.
async fn connect(app: &AppHandle) -> Result<bool, String> {
    let state = app.state::<SyncState>();
    if load_settings_metadata(app)?.mode != SyncMode::SelfHosted
        || state.switching.load(std::sync::atomic::Ordering::SeqCst)
    {
        CHANGED.notified().await;
        return Ok(false);
    }
    let device = ensure_device_id(&open_sync_db(app)?)?;
    let topics = Topics {
        sync: load_auto_sync_enabled(app) && !state.status.lock().await.paused,
        webhooks: webhooks::subscribed(app, &device)?,
    };
    if !topics.active() {
        CHANGED.notified().await;
        return Ok(false);
    }
    // Never interrupt token rotation halfway through saving a new refresh credential.
    let mut settings = load_settings(app)?;
    if settings.mode != SyncMode::SelfHosted { return Ok(false); }
    member::refresh_session(app, &mut settings).await?;
    let cursor = if topics.sync { get_cursor(app)? } else { 0 };
    let token = settings.token.as_deref().filter(|t| !t.is_empty()).ok_or("missing sync token")?;
    let url = format!(
        "{}/v1/sync/notify?continuous=true&sync={}&webhooks={}&cursor={cursor}",
        settings.server_url.trim_end_matches('/'),
        topics.sync,
        topics.webhooks
    );
    let request = sync_notify_http_client()?
        .get(url)
        .bearer_auth(token)
        .header("X-AIPP-Device-ID", device)
        .header("Accept", "text/event-stream");
    tokio::select! {
        biased;
        _ = CHANGED.notified() => Ok(false),
        result = listen(app, request, topics) => result.map(|_| true),
    }
}

async fn listen(
    app: &AppHandle,
    request: reqwest::RequestBuilder,
    topics: Topics,
) -> Result<(), String> {
    let response = tokio::time::timeout(Duration::from_secs(30), request.send())
        .await
        .map_err(|_| "notify connection timed out")?
        .map_err(sync_http_error)?;
    if !response.status().is_success() {
        return Err(format!("notify HTTP {}", response.status()));
    }
    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let mut watchdog = Duration::from_secs(150);
    while let Some(chunk) = tokio::time::timeout(watchdog, stream.next())
        .await
        .map_err(|_| "notify heartbeat timed out")?
    {
        buffer.push_str(&String::from_utf8_lossy(&chunk.map_err(sync_http_error)?));
        if buffer.len() > 65536 {
            return Err("notify frame too large".into());
        }
        while let Some(frame) = take_frame(&mut buffer) {
            match topics.parse(&frame) {
                Some(Hint::Ready(seconds)) => watchdog = Duration::from_secs(seconds * 2 + 10),
                Some(Hint::Sync(_)) => app.state::<SyncState>().wake.notify_one(),
                Some(Hint::Webhook) => webhooks::ready(),
                None => {}
            }
        }
    }
    Ok(())
}

fn take_frame(buffer: &mut String) -> Option<String> {
    let lf = buffer.find("\n\n").map(|i| (i, 2));
    let crlf = buffer.find("\r\n\r\n").map(|i| (i, 4));
    let (end, size) = lf.into_iter().chain(crlf).min()?;
    let mut frame: String = buffer.drain(..end + size).collect();
    frame.truncate(end);
    Some(frame)
}

#[cfg(test)]
#[path = "notifications_tests.rs"]
mod tests;
