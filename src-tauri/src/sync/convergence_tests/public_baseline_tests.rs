//! P0. Started only by sync-server/scripts/sync_baseline.py. No access to app data or keyring.
use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::{Client, RequestBuilder};
use std::time::Instant;

const OFFICIAL: &str = "https://aipp.xiejingyang.com";
const PREFIX: &str = "AIPP_P0 ";
const MB: usize = 1_000_000;

#[derive(Deserialize)]
struct Run {
    url: String,
    email: String,
    invite: String,
    size_mb: usize,
    single: bool,
    one_conversation: bool,
    replay_ack: bool,
    interrupt_parts: bool,
}

fn check(ok: bool, reason: &str) -> Result<(), String> {
    if ok {
        Ok(())
    } else {
        Err(reason.into())
    }
}

fn report(value: JsonValue) {
    println!("{PREFIX}{value}");
}

fn sizes(mb: usize, single: bool, one_conversation: bool) -> (Vec<usize>, usize) {
    if single {
        return (vec![mb * MB], 1);
    }
    // Count conversation records against the same object budget as messages.
    // A single huge conversation stresses branch checks on every historical row.
    let budget = 42_745 * mb / 950 + 1;
    let conversations = if one_conversation { 1 } else { budget.div_ceil(501) };
    let count = budget - conversations;
    let mut result = vec![0; count];
    let mut remaining = mb * MB;
    if mb >= 100 {
        result[count * 3 / 4] = 48_680_673;
        remaining -= result[count * 3 / 4];
    }
    for i in (0..count).step_by(211) {
        if result[i] == 0 && remaining > 2 * MB {
            result[i] = 2 * MB;
            remaining -= 2 * MB;
        }
    }
    let mut left = result.iter().filter(|n| **n == 0).count();
    for n in result.iter_mut().filter(|n| **n == 0) {
        *n = remaining / left;
        remaining -= *n;
        left -= 1;
    }
    (result, conversations)
}

fn device(id: &'static str, conversations: usize) -> Device {
    let device = Device::new(id);
    if conversations > 1 {
        device
            .data
            .execute("CREATE INDEX idx_message_conversation_id ON message(conversation_id)", [])
            .unwrap();
    }
    device
}

fn seed(source: &Device, lengths: &[usize], conversations: usize) {
    // Reproducible mix of prose and binary-like strings. Never copy real conversations.
    use rand::{RngCore, SeedableRng};
    let mut rng = rand::rngs::StdRng::seed_from_u64(20261224);
    source.seed(lengths.len() as i64);
    let tx = source.data.unchecked_transaction().unwrap();
    for i in 1..conversations {
        tx.execute(
            "INSERT INTO conversation VALUES(?1, ?2, 1, NULL)",
            params![201 + i, format!("conversation {i}")],
        )
        .unwrap();
    }
    for (i, &len) in lengths.iter().enumerate() {
        let mut content = format!("Synthetic message {i:06} ");
        if len > MB || i % 4 == 0 {
            let mut bytes = vec![0; len * 3 / 4 + 3];
            rng.fill_bytes(&mut bytes);
            BASE64.encode_string(bytes, &mut content);
        } else {
            let line = "AIPP sync sample. The quick brown fox jumps over the lazy dog. ";
            content.push_str(&line.repeat(len / line.len() + 1));
        }
        content.truncate(len);
        // Keep each user/response pair together.
        let conversation = 201 + (i / 2) % conversations;
        tx.execute(
            "UPDATE message SET content=?1, conversation_id=?2 WHERE id=?3",
            params![content, conversation, i + 1],
        )
        .unwrap();
    }
    tx.commit().unwrap();
}

type Manifest = HashMap<(String, String), String>;

// Use the same snapshot conversion as Device::scan, bounded so a GB-sized fixture
// does not also need a GB-sized Vec of all the serialized snapshots.
fn scan(device: &Device) -> Result<Manifest, String> {
    quick_assistant::prepare(&device.sync, &device.data)?;
    let mut manifest = Manifest::new();
    let tables = specs();
    for spec in tables.iter().filter(|s| TEST_TYPES.contains(&s.object_type)) {
        let sql = format!("SELECT id FROM {} ORDER BY id", spec.table);
        let ids: Vec<i64> = device
            .data
            .prepare(&sql)
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for group in ids.chunks(100) {
            let (rows, _) = read_snapshot_rows(
                &device.data,
                spec,
                &device.sync,
                &mut DanglingFkScanReport::default(),
                Some(group),
                |_, _| {},
                |kind, id| {
                    let target = tables.iter().find(|s| s.object_type == kind).unwrap();
                    row_exists_by_id(&device.data, target, id)
                },
                SnapshotPurpose::Sync,
            )?;
            for row in rows {
                enqueue_snapshot_if_changed(&device.sync, &row, device.id)?;
                let key = (row.object_type, row.object_id);
                check(
                    manifest.insert(key, row.payload_hash).is_none(),
                    "duplicate local identity",
                )?;
            }
        }
    }
    Ok(manifest)
}

struct Network {
    client: Client,
    base: String,
    public: bool,
}

struct Reply {
    bytes: Vec<u8>,
    cookie: Option<String>,
}

impl Reply {
    fn parse<T: serde::de::DeserializeOwned>(&self) -> Result<T, String> {
        serde_json::from_slice(&self.bytes).map_err(|_| "invalid response".into())
    }
}

// Retain the distinction between the TLS close reported in the field and
// other transport failures, without printing the URL, headers or error chain.
fn failure_kind(error: reqwest::Error) -> &'static str {
    if error.is_timeout() {
        return "timeout";
    }
    let fallback = if error.is_connect() {
        "connect"
    } else if error.is_body() || error.is_decode() {
        "response_body"
    } else {
        "transport"
    };
    let details = sync_http_error(error);
    if details.contains("without sending TLS close_notify") {
        "tls_unexpected_eof"
    } else {
        fallback
    }
}

impl Network {
    fn new(url: &str) -> Result<Self, String> {
        let public = url == OFFICIAL;
        let local = url
            .strip_prefix("http://127.0.0.1:")
            .and_then(|p| p.parse::<u16>().ok())
            .is_some_and(|port| port >= 1024);
        check(public || local, "invalid target")?;
        Ok(Self { client: sync_http_client()?, base: url.to_string(), public })
    }

    async fn send(
        &self,
        stage: &str,
        builder: RequestBuilder,
        retry: bool,
    ) -> Result<Reply, String> {
        for attempt in 1..=3 {
            let request = builder.try_clone().ok_or("unrepeatable body")?;
            let started = Instant::now();
            let mut headers_ms = None;
            let result = async {
                let response = request.send().await?;
                headers_ms = Some(started.elapsed().as_millis());
                let status = response.status().as_u16();
                let cf = response.headers().contains_key("cf-ray");
                let cookie = response
                    .headers()
                    .get_all("set-cookie")
                    .iter()
                    .filter_map(|v| v.to_str().ok()?.split(';').next())
                    .find(|v| v.starts_with("aipp_session="))
                    .map(str::to_string);
                let bytes = response.bytes().await?.to_vec();
                Ok::<_, reqwest::Error>((status, cf, Reply { bytes, cookie }))
            }
            .await;
            let elapsed = started.elapsed().as_millis();
            let (reason, transient) = match result {
                Ok((status, cf, reply)) => {
                    report(json!({"stage":stage,"ms":elapsed,"headers_ms":headers_ms,
                                  "attempt":attempt,"status":status,
                                  "cf_ray":cf,"response_bytes":reply.bytes.len()}));
                    check(!self.public || cf, "missing Cloudflare response header")?;
                    if (200..300).contains(&status) {
                        return Ok(reply);
                    }
                    (format!("HTTP {status}"), matches!(status, 502..=504 | 520..=524))
                }
                Err(err) => {
                    let kind = failure_kind(err);
                    report(json!({"stage":stage,"ms":elapsed,"headers_ms":headers_ms,
                                  "attempt":attempt,"error":kind}));
                    (kind.into(), true)
                }
            };
            if !retry || !transient || attempt == 3 {
                return Err(format!("{stage}: {reason}"));
            }
            tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
        }
        unreachable!()
    }

    async fn browser(
        &self,
        route: &str,
        cookie: Option<&str>,
        body: JsonValue,
    ) -> Result<Reply, String> {
        let mut req = self
            .client
            .post(format!("{}/member/{route}", self.base))
            .header("Origin", &self.base)
            .json(&body);
        if let Some(value) = cookie {
            req = req.header("Cookie", value);
        }
        self.send(route, req, false).await
    }

    async fn authorize(&self, cookie: &str, id: &str) -> Result<Session, String> {
        let verifier = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let body = json!({"device":id,"name":"AIPP P0","challenge":challenge});
        let grant: JsonValue = self.browser("authorize", Some(cookie), body).await?.parse()?;
        self.browser("exchange", None, json!({"code":grant["code"],"verifier":verifier}))
            .await?
            .parse()
    }
}

#[derive(Deserialize)]
struct Session {
    access: String,
    refresh: String,
    expires: i64,
    account_id: String,
}

impl Session {
    async fn token(&mut self, net: &Network) -> Result<&str, String> {
        if self.expires <= Utc::now().timestamp() + 180 {
            let next: Session =
                net.browser("refresh", None, json!({"refresh":self.refresh})).await?.parse()?;
            check(next.account_id == self.account_id, "unexpected account change")?;
            *self = next;
        }
        Ok(&self.access)
    }
}

fn queued(device: &Device) -> i64 {
    device.sync.query_row("SELECT count(*) FROM sync_outbox", [], |r| r.get(0)).unwrap()
}

async fn upload(
    net: &Network,
    session: &mut Session,
    source: &Device,
    key: &space::Cipher,
    replay: bool,
    interrupt_parts: bool,
) -> Result<(usize, i64), String> {
    let mut total = 0;
    let mut latest = 0;
    let mut replayed = false;
    let mut interrupted = false;
    loop {
        let selected = Instant::now();
        let rows = load_pending_outbox_from_db(&source.sync, (PUSH_BATCH_MAX_EVENTS * 4) as i64)?;
        if rows.is_empty() {
            break;
        }
        report(json!({"stage":"select","rows":rows.len(),"ms":selected.elapsed().as_millis()}));
        let mut queue = build_push_batch_queue(&rows, PUSH_BATCH_MAX_EVENTS, PUSH_BATCH_MAX_BYTES);
        drop(rows);
        while let Some(batch) = queue.pop_front() {
            let compressed = transfer::pin(&source.sync, &batch, key.transfers)?;
            mark_events_pushing_in_db(&source.sync, &batch)?;
            let mut body = PushRequest {
                device_id: source.id.into(),
                device_name: "AIPP P0".into(),
                events: batch.iter().map(|(_, e)| e.clone()).collect(),
            };
            key.seal_request(&mut body, &compressed)?;
            if key.transfers && body.events.iter().any(transfer::needs_parts) {
                if body.events.len() > 1 {
                    requeue_split_batch_front(&mut queue, batch);
                    continue;
                }
                let cancel = CancellationToken::new();
                let mut link = transfer::Link::new(&net.base, session.token(net).await?, source.id, key.generation(), &cancel);
                link.observe = Some(report);
                link.interrupt = interrupt_parts && !interrupted;
                match link.stage(&mut body.events[0]).await {
                    Err(e) if e == "test interrupt" => {
                        interrupted = true;
                        queue.push_front(batch);
                        continue;
                    }
                    other => other?,
                }
            }
            let compressed_rows = body.events.iter().filter(|event| {
                event.payload.as_ref().is_some_and(|p| p["fields"]["codec"] == "zlib1")
            }).count();
            let bytes = serde_json::to_vec(&body).map_err(|_| "serialize")?;
            drop(body);
            let size = bytes.len();
            let req = net
                .client
                .post(format!("{}/v1/sync/push", net.base))
                .header("X-AIPP-Space", key.generation())
                .header("Content-Type", "application/json")
                .bearer_auth(session.token(net).await?)
                .timeout(push_timeout(size))
                .body(bytes);
            report(
                json!({"stage":"sending","request_bytes":size,"rows":batch.len(),
                       "compressed":compressed_rows,"confirmed":total}),
            );
            let reply = match net.send("push", req.try_clone().ok_or("body")?, true).await {
                Err(e)
                    if batch.len() > 1
                        && matches!(e.as_str(), "push: HTTP 413" | "push: HTTP 422") =>
                {
                    requeue_split_batch_front(&mut queue, batch);
                    continue;
                }
                result => result?,
            };
            let mut response: PushResponse = reply.parse()?;
            if replay && !replayed {
                // Simulate a lost acknowledgement before mutating the local outbox.
                let repeated: PushResponse = net.send("replay", req, true).await?.parse()?;
                let receipts = |r: &PushResponse| {
                    r.accepted
                        .iter()
                        .map(|a| (a.event_id.clone(), a.server_seq, a.server_version))
                        .collect::<Vec<_>>()
                };
                check(receipts(&response) == receipts(&repeated), "replay changed receipts")?;
                response = repeated;
                replayed = true;
            }
            key.restore_push(&batch, &mut response)?;
            validate_push_response(&batch, &response)?;
            check(
                response.conflicts.is_empty() && response.rejected.is_empty(),
                "rejected or conflicting event",
            )?;
            for (id, event) in batch {
                let ack = response
                    .accepted
                    .iter()
                    .find(|a| a.event_id == event.event_id)
                    .ok_or("missing ack")?;
                consume_accepted_event(&source.sync, id, &event, ack)?;
                latest = latest.max(ack.server_seq);
                total += 1;
            }
            report(json!({"stage":"confirmed","objects":total,"cursor":latest}));
        }
    }
    check(queued(source) == 0 && (!replay || replayed), "blocked outbox or replay not exercised")?;
    check(!interrupt_parts || interrupted, "upload interruption not exercised")?;
    Ok((total, latest))
}

async fn restore(
    net: &Network,
    session: &mut Session,
    receiver: &mut Device,
    key: &space::Cipher,
    latest: i64,
    interrupt_parts: bool,
) -> Result<usize, String> {
    let client = sync_pull_http_client()?;
    let mut cursor = 0;
    let mut received = 0;
    let mut interrupted = false;
    loop {
        let request = client
            .get(transfer::pull_url(&net.base, cursor, key.transfers))
            .header("X-AIPP-Space", key.generation())
            .header("X-AIPP-Device-ID", receiver.id)
            .bearer_auth(session.token(net).await?);
        let reply = net.send("pull", request, true).await?;
        check(!key.transfers || reply.bytes.len() <= transfer::PART, "page budget exceeded")?;
        let mut page: PullResponse = reply.parse()?;
        check(
            page.cursor > cursor
                && page.cursor <= latest
                && page.changes.last().map(|r| r.seq) == Some(page.cursor),
            "invalid pull cursor",
        )?;
        if key.transfers {
            let cancel = CancellationToken::new();
            let mut link = transfer::Link::new(&net.base, session.token(net).await?, receiver.id, key.generation(), &cancel);
            link.observe = Some(report);
            link.interrupt = interrupt_parts && !interrupted;
            match link.hydrate(&mut receiver.sync, &mut page.changes).await {
                Err(e) if e == "test interrupt" => {
                    interrupted = true;
                    continue;
                }
                other => other?,
            }
        }
        key.restore_pull(&mut page.changes)?;
        receiver.receive(&page.changes);
        cursor = page.cursor;
        received += page.changes.len();
        report(json!({"stage":"restored","objects":received,"cursor":cursor}));
        if !page.has_more {
            break;
        }
    }
    check(
        cursor == latest && receiver.replay().1 == 0,
        "missing changes or unresolved dependencies",
    )?;
    check(!interrupt_parts || interrupted, "download interruption not exercised")?;
    Ok(received)
}

async fn run(input: Run) -> Result<(), String> {
    let net = Network::new(&input.url)?;
    let tag = input
        .email
        .strip_prefix("sync-p0-")
        .and_then(|s| s.strip_suffix("@example.invalid"))
        .ok_or("expected a disposable P0 invitation")?;
    check(tag.len() == 32 && tag.bytes().all(|c| c.is_ascii_hexdigit()), "invalid fixture id")?;
    check(
        (1..=1000).contains(&input.size_mb) && (!input.single || input.size_mb <= 100),
        "invalid size",
    )?;
    let started = Instant::now();
    let (lengths, conversations) = sizes(input.size_mb, input.single, input.one_conversation);
    let source = device("p0-source", conversations);
    seed(&source, &lengths, conversations);
    let expected = scan(&source)?;
    check(
        expected.len() == lengths.len() + conversations + 8
            && queued(&source) == expected.len() as i64,
        "incomplete fixture",
    )?;
    report(json!({"stage":"prepared","objects":expected.len(),"conversations":conversations,
                  "message_bytes":lengths.iter().sum::<usize>(),
                  "max_message_bytes":lengths.iter().max(),"ms":started.elapsed().as_millis()}));

    // The harness only enrolls a brand-new invite; there is no existing-account login path.
    let login = json!({"action":"invite","email":input.email,"password":Uuid::new_v4().to_string(),"code":input.invite});
    let cookie = net.browser("login", None, login).await?.cookie.ok_or("missing web session")?;
    let mut a = net.authorize(&cookie, source.id).await?;
    let mut receiver = device("p0-target", conversations);
    let mut b = net.authorize(&cookie, receiver.id).await?;
    check(a.account_id == b.account_id, "devices registered to different accounts")?;
    let url = format!("{}/v1/space", net.base);
    let info: JsonValue =
        net.send("space", net.client.get(&url).bearer_auth(&a.access), true).await?.parse()?;
    check(
        info["email"] == input.email && info["used"] == 0 && info["proof"].is_null(),
        "expected empty disposable space",
    )?;
    let generation = info["generation"].as_str().ok_or("generation missing")?;
    let mut key = space::Cipher::generate(generation);
    let init = json!({"generation":generation,"proof":key.proof()});
    net.send("initialize", net.client.post(&url).bearer_auth(&a.access).json(&init), true).await?;
    let status: RemoteStatus = net.send("capabilities", net.client.get(format!("{}/v1/sync/status",net.base))
        .bearer_auth(&a.access), true).await?.parse()?;
    key.transfers = status.transfer_version >= 1;
    report(json!({"stage":"protocol", "transfers":key.transfers}));
    let uploading = Instant::now();
    let (count, latest) = upload(&net, &mut a, &source, &key, input.replay_ack, input.interrupt_parts).await?;
    let upload_ms = uploading.elapsed().as_millis();
    check(count == expected.len(), "incomplete upload")?;
    drop(source);
    let remote: JsonValue = net
        .send("quota", net.client.get(&url).bearer_auth(b.token(&net).await?), true)
        .await?
        .parse()?;
    let mut target_key = space::Cipher::import(generation, &key.export())?;
    target_key.transfers = key.transfers;
    check(
        remote["proof"] == target_key.proof() && remote["used"].as_u64().unwrap_or_default() > 0,
        "space mismatch",
    )?;
    let pulling = Instant::now();
    let restored = restore(&net, &mut b, &mut receiver, &target_key, latest, input.interrupt_parts).await?;
    let download_ms = pulling.elapsed().as_millis();
    check(
        restored == count && receiver.count("message") == lengths.len() as i64,
        "incorrect object or message count",
    )?;
    let actual = scan(&receiver)?;
    check(
        expected == actual && queued(&receiver) == 0,
        "restored snapshot mismatch or unexpected outbound edits",
    )?;
    let status: JsonValue = net
        .send(
            "status",
            net.client
                .get(format!("{}/v1/sync/status", net.base))
                .header("X-AIPP-Device-ID", receiver.id)
                .bearer_auth(b.token(&net).await?),
            true,
        )
        .await?
        .parse()?;
    check(
        status["latest_cursor"] == latest && status["object_count"] == count,
        "remote count or cursor mismatch",
    )?;
    report(json!({"stage":"verified","objects":count,"messages":lengths.len(),"cursor":latest,
        "upload_ms":upload_ms,"restore_ms":download_ms,"used_bytes":remote["used"],
        "total_ms":started.elapsed().as_millis(),"replay_ack":input.replay_ack}));
    Ok(())
}

#[test]
fn test_sync_baseline_fixture_distribution() {
    for mb in [1, 10, 50, 100, 950, 1000] {
        let (lengths, conversations) = sizes(mb, false, false);
        assert!(lengths.len() <= 500 * conversations);
        assert_eq!(lengths.len() + conversations, sizes(mb, false, true).0.len() + 1);
        assert_eq!(lengths.iter().sum::<usize>(), mb * MB);
        assert!(lengths.iter().all(|n| *n >= 32));
    }
    let (messages, conversations) = sizes(950, false, false);
    assert_eq!(messages.len() + conversations + 8, 42754);
    assert_eq!(sizes(50, true, false), (vec![50 * MB], 1));
    assert!(Network::new("http://example.org").is_err());
}

// Keep the HTTP connection driver running during synchronous encryption and
// SQLite work. A current-thread test misses idle closes until the next request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "explicit only: use sync-server/scripts/sync_baseline.py"]
async fn test_sync_baseline_roundtrip() {
    if std::env::var("AIPP_SYNC_BASELINE").as_deref() != Ok("1") {
        return;
    }
    let input: Run =
        serde_json::from_reader(std::io::stdin().lock()).expect("invalid baseline input");
    if let Err(reason) = run(input).await {
        report(json!({"stage":"failed","reason":reason}));
        panic!("sync baseline failed");
    }
}
