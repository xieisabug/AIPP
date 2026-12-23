//! Browser login and local-only space enrollment. Authorization codes never
//! contain space secrets. A browser callback only completes its own PKCE flow.
use super::*;
use crate::utils::consent::{approved, Consent};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use space::Cipher;
use tauri_plugin_opener::OpenerExt;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const BINDING: &str = "encrypted_binding_v1";
pub mod transition;

pub(super) fn backup(app: &AppHandle) -> Result<(), String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("sync-backups")
        .join(Uuid::new_v4().to_string());
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建本机备份目录失败: {e}"))?;
    let mut files = specs().iter().map(|s| s.db_name).collect::<HashSet<_>>();
    files.insert("sync.db");
    for file in files {
        let source = get_db_path(app, file)?;
        if !source.is_file() {
            continue;
        }
        let target = dir.join(file);
        let db = open_data_db(&source)?;
        db.execute("VACUUM INTO ?1", [target.to_string_lossy().as_ref()])
            .map_err(|e| format!("备份 {file} 失败，未切换连接: {e}"))?;
        let copy = Connection::open_with_flags(target, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| e.to_string())?;
        let check: String =
            copy.query_row("PRAGMA quick_check", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        if check != "ok" {
            return Err(format!("{file} 备份校验失败"));
        }
    }
    Ok(())
}
static PENDING: Mutex<Option<Pending>> = Mutex::const_new(None);
static LOGIN: Mutex<Option<LoginRequest>> = Mutex::const_new(None);

struct LoginRequest {
    id: String,
    link: String,
    cancel: CancellationToken,
}

#[tauri::command]
pub async fn control_member_login(
    window: tauri::WebviewWindow,
    app_handle: AppHandle,
    id: String,
    reopen: bool,
) -> Result<(), String> {
    if window.label() != "config" {
        return Err("仅可在设置窗口管理登录".into());
    }
    let pending = LOGIN.lock().await;
    if let Some(request) = pending.as_ref().filter(|p| p.id == id) {
        if reopen {
            app_handle
                .opener()
                .open_url(request.link.as_str(), None::<&str>)
                .map_err(|_| "无法打开浏览器")?;
        } else {
            request.cancel.cancel();
        }
    }
    Ok(())
}
static REFRESH: Mutex<()> = Mutex::const_new(());

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct Binding {
    pub url: String,
    pub account: String,
    pub generation: String,
    pub email: Option<String>,
    pub slot: String,
}

#[derive(Deserialize, Serialize)]
struct Session {
    account_id: String,
    email: String,
    access: String,
    refresh: String,
    expires: i64,
}

#[derive(Deserialize, Serialize)]
pub struct Info {
    #[serde(default)]
    predecessors: Vec<String>,
    account_id: String,
    generation: Option<String>,
    proof: Option<String>,
    legacy: bool,
    used: i64,
    capacity: Option<i64>,
    email: Option<String>,
    expires: Option<i64>,
}

struct Pending {
    original_slot: Option<String>,
    existing: bool,
    estimated_bytes: Option<i64>,
    id: String,
    token: String,
    session: Option<Session>,
    binding: Binding,
    proof: Option<String>,
    generated: Option<Cipher>,
    start: std::time::Instant,
}

#[derive(Serialize)]
pub struct Setup {
    estimated_bytes: Option<i64>,
    id: String,
    info: Info,
    generated: Option<String>,
    known: bool,
    existing: bool,
    conversations: i64,
    messages: i64,
}

// The wire payload is a JSON tuple plus a 12-byte nonce and a 16-byte tag.
// Count its UTF-8 bytes, not the larger base64 transfer representation.
fn sealed_bytes(row: &LocalObjectSnapshot) -> Result<i64, String> {
    let identity =
        serde_json::to_vec(&(&row.object_type, &row.object_id)).map_err(|e| e.to_string())?;
    Ok((identity.len() + 1 + row.payload_json.len() + 28) as i64)
}

// Use scratch identity mappings so a preview cannot advance the real scan,
// consume local edits, or record a new account's receipts.
fn estimate_import(app: &AppHandle) -> Result<i64, String> {
    let scratch = Connection::open_in_memory().map_err(|e| e.to_string())?;
    scratch.execute_batch(SYNC_SCHEMA_SQL).map_err(|e| e.to_string())?;
    let mut dangling = DanglingFkScanReport::default();
    let mut deps = HashMap::new();
    let estimate_key = secrets::random_local_key();
    let mut bytes = 0;
    for spec in specs() {
        let path = get_db_path(app, spec.db_name)?;
        if !path.is_file() {
            continue;
        }
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| e.to_string())?;
        if existing_columns(&db, spec.table, &["id"])?.is_empty() {
            continue;
        }
        let sql = format!("SELECT id FROM {} ORDER BY id", spec.table);
        let ids = db
            .prepare(&sql)
            .map_err(|e| e.to_string())?
            .query_map([], |row| row.get::<_, i64>(0))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        for batch in ids.chunks(64) {
            let (mut rows, _) = read_snapshot_rows(
                &db,
                &spec,
                &scratch,
                &mut dangling,
                Some(batch),
                |_, _| {},
                |kind, id| dependency_row_exists(app, kind, id, &mut deps),
            )?;
            // Vault values already have a local envelope of comparable length.
            // Provider keys acquire their inner envelope only during sync.
            if spec.object_type == secrets::OBJECT_TYPE {
                rows = secrets::seal_snapshots(&scratch, &estimate_key, rows)?;
            }
            for row in &rows {
                bytes += sealed_bytes(row)?;
            }
        }
    }
    Ok(bytes)
}

fn check_capacity(estimate: Option<i64>, info: &Info) -> Result<(), String> {
    if let (Some(bytes), Some(limit)) = (estimate, info.capacity) {
        if bytes > limit.saturating_sub(info.used) {
            return Err(
                "预计导入量超过剩余容量，原连接已保留。请调整额度或新建空资料后再试。".into()
            );
        }
    }
    Ok(())
}

pub(crate) fn binding(app: &AppHandle) -> Result<Option<Binding>, String> {
    ensure_sync_db(app)?;
    get_sync_meta(&open_sync_db(app)?, BINDING)?
        .filter(|s| !s.is_empty())
        .map(|v| serde_json::from_str(&v).map_err(|_| "加密空间绑定损坏，请重新连接".into()))
        .transpose()
}

pub(super) fn save_binding(conn: &Connection, target: &Binding) -> Result<(), String> {
    set_sync_meta(conn, BINDING, &serde_json::to_string(target).map_err(|e| e.to_string())?)
}

impl Binding {
    fn entry(&self, kind: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(KEYRING_SERVICE, &format!("aipp-{kind}-{}", self.slot))
            .map_err(|_| "系统钥匙串不可用".into())
    }

    fn cipher(&self) -> Result<Cipher, String> {
        let raw = self.entry("space")?.get_password().map_err(|_| "请重新导入空间密钥")?;
        Cipher::import(&self.generation, &raw)
    }

    fn store(&self, kind: &str, value: &str) -> Result<(), String> {
        let entry = self.entry(kind)?;
        entry.set_password(value).map_err(|_| "无法保存到系统钥匙串")?;
        if entry.get_password().ok().as_deref() != Some(value) {
            return Err("无法验证系统钥匙串中的密钥".into());
        }
        Ok(())
    }
}

async fn response<T: serde::de::DeserializeOwned>(
    request: reqwest::RequestBuilder,
) -> Result<T, String> {
    let r = request.send().await.map_err(|e| sync_http_error(e.without_url()))?;
    let status = r.status();
    if !status.is_success() {
        let detail = r.json::<JsonValue>().await.ok();
        let message = detail
            .as_ref()
            .and_then(|v| v["detail"].as_str())
            .unwrap_or("服务不可用，请检查地址或重新登录");
        return Err(format!("{message} (HTTP {status})"));
    }
    r.json().await.map_err(|_| "同步服务返回了不兼容的数据".into())
}

fn validate_url(url: &str, official: bool) -> Result<String, String> {
    let parsed = reqwest::Url::parse(url.trim()).map_err(|_| "请填写有效服务地址")?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
    {
        return Err("服务地址不应包含凭据、查询参数或片段".into());
    }
    if official && parsed.scheme() != "https" && parsed.host_str() != Some("127.0.0.1") {
        return Err("会员登录需要 HTTPS 或本机回环地址".into());
    }
    Ok(parsed.as_str().trim_end_matches('/').into())
}

fn callback(line: &str, state: &str) -> Option<String> {
    let path = line.strip_prefix("GET /aipp?")?.split_once(' ')?.0;
    let params: HashMap<_, _> = reqwest::Url::parse(&format!("http://127.0.0.1/?{path}"))
        .ok()?
        .query_pairs()
        .into_owned()
        .collect();
    let code = params.get("code")?;
    (params.get("state")? == state && code.len() == 43).then(|| code.clone())
}

async fn login(app: &AppHandle, url: &str, device: &str, id: &str) -> Result<Session, String> {
    let random = || URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
    let state = random();
    let verifier = random();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let listener =
        tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(|_| "无法启动登录回调")?;
    let port = listener.local_addr().map_err(|_| "无法获取登录端口")?.port();
    let mut link = reqwest::Url::parse(&format!("{url}/member")).map_err(|_| "登录地址无效")?;
    link.query_pairs_mut()
        .append_pair("port", &port.to_string())
        .append_pair("challenge", &challenge)
        .append_pair("device", device)
        .append_pair("state", &state)
        .append_pair("name", &device_name());
    let cancel = CancellationToken::new();
    {
        let mut login = LOGIN.lock().await;
        app.opener().open_url(link.as_str(), None::<&str>).map_err(|_| "无法打开浏览器")?;
        let request =
            LoginRequest { id: id.to_owned(), link: link.to_string(), cancel: cancel.clone() };
        if let Some(old) = login.replace(request) {
            old.cancel.cancel();
        }
    }
    let callback_task = tokio::time::timeout(Duration::from_secs(240), async {
        loop {
            let (mut socket, _) = listener.accept().await.map_err(|_| "接收登录回调失败")?;
            let mut line = String::new();
            let mut reader = BufReader::new((&mut socket).take(8192));
            if !matches!(
                tokio::time::timeout(Duration::from_secs(3), reader.read_line(&mut line)).await,
                Ok(Ok(_))
            ) {
                continue;
            }
            let Some(code) = callback(&line, &state) else { continue };
            let _ = socket.write_all("HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n已收到授权，请返回 AIPP 查看登录结果。".as_bytes()).await;
            let _ = socket.shutdown().await;
            return Ok::<_, String>(code);
        }
    });
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err("已取消登录".to_string()),
        code = callback_task => code.unwrap_or_else(|_| Err("浏览器授权已超时，请重新登录".to_string())),
    };
    let mut login = LOGIN.lock().await;
    if login.as_ref().is_some_and(|request| request.id == id) {
        *login = None;
    }
    drop(login);
    let code = result?;
    response(
        sync_http_client()?
            .post(format!("{url}/member/exchange"))
            .json(&json!({"code":code,"verifier":verifier})),
    )
    .await
}

async fn describe(url: &str, token: &str) -> Result<Info, String> {
    response(sync_http_client()?.get(format!("{url}/v1/space")).bearer_auth(token)).await
}

pub(in crate::sync) async fn refresh(
    app: &AppHandle,
    settings: &mut SyncSettings,
) -> Result<(), String> {
    let _guard = REFRESH.lock().await;
    let Some(profile) = binding(app)? else { return Ok(()) };
    if settings.server_url != profile.url {
        return Err("同步地址与本机加密空间不符，请重新连接".into());
    }
    settings.cipher = Some(profile.cipher()?);
    if profile.email.is_none() {
        return Ok(());
    }
    let raw = profile.entry("session")?.get_password().map_err(|_| "请重新登录 AIPP 会员")?;
    let mut session: Session = serde_json::from_str(&raw).map_err(|_| "请重新登录 AIPP 会员")?;
    if session.account_id != profile.account {
        return Err("账号不匹配，已停止同步".into());
    }
    if session.expires <= Utc::now().timestamp() + 180 {
        session = response(
            sync_http_client()?
                .post(format!("{}/member/refresh", profile.url))
                .json(&json!({"refresh":session.refresh})),
        )
        .await?;
        if session.account_id != profile.account {
            return Err("登录身份发生变化".into());
        }
        profile
            .store("session", &serde_json::to_string(&session).map_err(|_| "无法保存登录状态")?)?;
        save_sync_token(app, &session.access)?;
    }
    settings.token = Some(session.access);
    Ok(())
}

// A second legacy device has a sync baseline but no encrypted binding yet.
// Reusing its confirmed cursor also preserves unsent edits and branch routes.
fn migrated_self_host(conn: &Connection, url: &str, info: &Info) -> Result<bool, String> {
    if info.email.is_some() || info.generation.is_none() || info.proof.is_none() {
        return Ok(false);
    }
    let saved = get_sync_meta(conn, "remote_account_scope")?;
    Ok(saved.as_deref() == Some(remote_scope(url, &info.account_id).as_str()))
}

#[tauri::command]
pub async fn inspect_encrypted_space(
    window: tauri::WebviewWindow,
    app_handle: AppHandle,
    server_url: String,
    token: Option<String>,
    request_id: String,
) -> Result<Setup, String> {
    if window.label() != "config" {
        return Err("仅可在设置窗口连接空间".into());
    }
    let url = validate_url(&server_url, token.is_none())?;
    let previous = binding(&app_handle)?;
    let device = ensure_device_id(&open_sync_db(&app_handle)?)?;
    let session = if token.is_none() {
        Some(login(&app_handle, &url, &device, &request_id).await?)
    } else {
        None
    };
    let token = session.as_ref().map(|s| s.access.clone()).or(token).ok_or("缺少访问令牌")?;
    let info = describe(&url, &token).await?;
    if info.legacy {
        return Err("目标已有旧版数据，请先完成自建同步，再选择「迁移到全量加密」。".into());
    }
    if session.as_ref().map(|s| &s.email) != info.email.as_ref()
        || session.as_ref().is_some_and(|s| s.account_id != info.account_id)
    {
        return Err("登录身份与同步空间不一致".into());
    }
    let generation = info.generation.clone().unwrap_or_else(|| Uuid::new_v4().to_string());
    let same_account = previous.as_ref().filter(|p| p.url == url && p.account == info.account_id);
    let rotated = same_account.is_some_and(|p| info.predecessors.contains(&p.generation));
    let old = previous
        .as_ref()
        .filter(|p| p.url == url && p.account == info.account_id && p.generation == generation);
    if previous.is_some() && old.is_none() && !rotated {
        return Err(
            "本机资料已绑定另一个加密空间。请切换到独立的本地资料后再登录，当前数据没有上传。"
                .into(),
        );
    }
    let generated = info.proof.is_none().then(|| Cipher::generate(&generation));
    let known = old.and_then(|p| p.cipher().ok()).is_some_and(|k| Some(k.proof()) == info.proof);
    let id = Uuid::new_v4().to_string();
    let counts = open_data_db(&get_db_path(&app_handle, "conversation.db")?)?
        .query_row(
            "SELECT (SELECT count(*) FROM conversation),(SELECT count(*) FROM message)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| format!("无法读取本机资料数量: {e}"))?;
    let estimated_bytes = if generated.is_some() && info.capacity.is_some() {
        let app = app_handle.clone();
        Some(
            tauri::async_runtime::spawn_blocking(move || estimate_import(&app))
                .await
                .map_err(|e| e.to_string())??,
        )
    } else {
        None
    };
    let existing = old.is_some()
        || rotated
        || migrated_self_host(&open_sync_db(&app_handle)?, &url, &info)?;
    let result = Setup {
        estimated_bytes,
        id: id.clone(),
        known,
        existing,
        generated: generated.as_ref().map(Cipher::export),
        conversations: counts.0,
        messages: counts.1,
        info,
    };
    let binding = Binding {
        url,
        generation,
        email: result.info.email.clone(),
        account: result.info.account_id.clone(),
        slot: old.map(|p| p.slot.clone()).unwrap_or_else(|| Uuid::new_v4().to_string()),
    };
    *PENDING.lock().await = Some(Pending {
        original_slot: previous.map(|p| p.slot),
        existing,
        estimated_bytes,
        id,
        token,
        session,
        binding,
        proof: result.info.proof.clone(),
        generated,
        start: std::time::Instant::now(),
    });
    Ok(result)
}

#[tauri::command]
pub async fn cancel_encrypted_space(id: String) {
    let mut guard = PENDING.lock().await;
    if guard.as_ref().is_some_and(|p| p.id == id) {
        *guard = None;
    }
}

#[tauri::command]
pub async fn connect_encrypted_space(
    window: tauri::WebviewWindow,
    app_handle: AppHandle,
    feature_state: State<'_, crate::FeatureConfigState>,
    id: String,
    key: Option<String>,
    confirmed: bool,
) -> Result<SyncStatusDto, String> {
    if window.label() != "config" {
        return Err("仅可在设置窗口连接空间".into());
    }
    if !confirmed {
        return Err("请确认密钥和资料范围".into());
    }
    let mut guard = PENDING.lock().await;
    let item = guard
        .as_ref()
        .filter(|p| p.id == id && p.start.elapsed() < Duration::from_secs(900))
        .ok_or("连接已过期，请重新登录")?;
    let profile = &item.binding;
    if item.estimated_bytes.is_some() {
        let latest = describe(&profile.url, &item.token).await?;
        check_capacity(item.estimated_bytes, &latest)?;
    }
    let cipher = match (&item.generated, key) {
        (Some(c), _) => c.clone(),
        (None, Some(value)) => Cipher::import(&profile.generation, &value)?,
        (None, None) => profile.cipher()?,
    };
    if item.proof.as_ref().is_some_and(|s| *s != cipher.proof()) {
        return Err("空间密钥不正确，本机资料未改动".into());
    }
    let old = binding(&app_handle)?;
    if old.as_ref().map(|p| &p.slot) != item.original_slot.as_ref() {
        return Err("资料绑定已变，请重新检查".into());
    }
    let copy = cipher.clone();
    let vault_key = tauri::async_runtime::spawn_blocking(move || copy.vault_key())
        .await
        .map_err(|e| e.to_string())??;
    let _: JsonValue = response(
        sync_http_client()?
            .post(format!("{}/v1/space", profile.url))
            .bearer_auth(&item.token)
            .json(&json!({"generation":profile.generation,"proof":cipher.proof()})),
    )
    .await?;
    profile.store("space", &cipher.export())?;
    if let Some(session) = &item.session {
        profile.store("session", &serde_json::to_string(session).map_err(|_| "保存会话失败")?)?;
    }
    let switch = begin_sync_server_switch(app_handle.clone()).await?;
    let candidate = Candidate {
        url: profile.url.clone(),
        token: item.token.clone(),
        account: profile.account.clone(),
        mode: if item.existing { "rejoin" } else { "new" }.into(),
        remote_key: None,
        key_known: true,
        credentials_only: false,
        encrypted: Some((profile.clone(), vault_key)),
    };
    {
        let state = app_handle.state::<SyncState>();
        let mut slot = state.switch_session.lock().await;
        slot.as_mut().filter(|s| s.id == switch.id).ok_or("切换已取消")?.candidate =
            Some(candidate);
    }
    let result =
        commit_sync_server_switch(app_handle.clone(), feature_state, switch.id.clone(), None).await;
    if result.is_err() {
        let _ = cancel_sync_server_switch(app_handle, switch.id).await;
    } else {
        *guard = None;
    }
    result
}

#[tauri::command]
pub async fn encrypted_space_info(app_handle: AppHandle) -> Result<Option<Info>, String> {
    let Some(profile) = binding(&app_handle)? else { return Ok(None) };
    let mut settings = load_settings(&app_handle)?;
    if settings.mode == SyncMode::Local {
        return Ok(None);
    }
    refresh(&app_handle, &mut settings).await?;
    let info = describe(&profile.url, settings.token.as_deref().ok_or("请重新登录")?).await?;
    if info.generation.as_ref() != Some(&profile.generation) {
        return Err("空间已重置，旧队列已暂停".into());
    }
    Ok(Some(info))
}

#[tauri::command]
pub async fn disconnect_encrypted_space(
    app_handle: AppHandle,
    feature_state: State<'_, crate::FeatureConfigState>,
    remove_key: bool,
) -> Result<SyncStatusDto, String> {
    let profile = binding(&app_handle)?.ok_or("未绑定空间")?;
    let mut settings = load_settings(&app_handle)?;
    if profile.email.is_some() {
        refresh(&app_handle, &mut settings).await?;
        let _: JsonValue = response(
            sync_http_client()?
                .post(format!("{}/member/disconnect", profile.url))
                .bearer_auth(settings.token.ok_or("请重新登录")?)
                .json(&json!({})),
        )
        .await?;
    }
    let request = SaveSyncSettingsRequest {
        mode: SyncMode::Local,
        server_url: Some(profile.url.clone()),
        token: None,
    };
    save_sync_settings(app_handle.clone(), feature_state, request).await?;
    SystemDatabase::new(&app_handle)
        .map_err(|e| e.to_string())?
        .conn
        .execute("DELETE FROM secure_config WHERE scope='data_sync' AND key='token'", [])
        .map_err(|e| e.to_string())?;
    if profile.email.is_some() {
        match profile.entry("session")?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => (),
            Err(_) => return Err("已退出同步，但未能从系统钥匙串移除会话".into()),
        }
    }
    if remove_key {
        profile.entry("space")?.delete_credential().map_err(|_| "无法从系统钥匙串移除密钥")?;
    }
    sync_status(&app_handle).await
}

#[tauri::command]
pub async fn copy_space_key(
    window: tauri::WebviewWindow,
    app_handle: AppHandle,
    confirmed_prompt: Option<String>,
) -> Result<Consent<()>, String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    if window.label() != "config" {
        return Err("仅可在设置窗口复制空间密钥".into());
    }
    let profile = binding(&app_handle)?.ok_or("没有已绑定的空间")?;
    let owner = profile.email.as_deref().unwrap_or(&profile.url);
    let prompt = format!(
        "将复制「{owner}」的空间密钥。它可解锁你的同步数据，请妥善保管，不要粘贴到网页或聊天中。"
    );
    if !approved(&prompt, confirmed_prompt.as_deref()) {
        return Ok(Consent::Confirm { prompt });
    }
    app_handle.clipboard().write_text(profile.cipher()?.export()).map_err(|_| "复制失败")?;
    Ok(Consent::Done { value: () })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_device_continues_only_the_same_migrated_space() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE sync_meta(key TEXT PRIMARY KEY,value TEXT);
            CREATE TABLE sync_cursor(server_cursor INTEGER);
            CREATE TABLE sync_shadow(server_seq INTEGER);
            INSERT INTO sync_cursor VALUES(40);
            INSERT INTO sync_shadow VALUES(39);").unwrap();
        let url = "https://sync.test";
        let mut info = Info {
            predecessors: vec![], account_id: "a".into(), generation: Some("next".into()),
            proof: Some("check".into()), legacy: false, used: 20, capacity: None,
            email: None, expires: None,
        };
        assert!(!migrated_self_host(&db, url, &info).unwrap());
        set_sync_meta(&db, "remote_account_scope", &remote_scope(url, "a")).unwrap();
        assert!(migrated_self_host(&db, url, &info).unwrap());
        assert!(!migrated_self_host(&db, "https://other.test", &info).unwrap());
        assert!(ensure_remote_history_is_compatible(&db, 39).is_err());
        assert!(ensure_remote_history_is_compatible(&db, 40).is_ok());
        info.account_id = "b".into();
        assert!(!migrated_self_host(&db, url, &info).unwrap());
        info.account_id = "a".into();
        info.proof = None;
        assert!(!migrated_self_host(&db, url, &info).unwrap());
    }

    #[test]
    fn import_size_counts_utf8_and_respects_archived_bytes() {
        let row = LocalObjectSnapshot {
            object_type: "conversation.message".into(),
            object_id: "m1".into(),
            payload_json: r#"{"fields":{"text":"你好"}}"#.to_owned(),
            payload_hash: String::new(),
        };
        let bytes = sealed_bytes(&row).unwrap();
        assert_eq!(
            bytes,
            r#"["conversation.message","m1",{"fields":{"text":"你好"}}]"#.len() as i64 + 28
        );
        let mut info = Info {
            predecessors: vec![],
            account_id: "a".into(),
            used: 9,
            capacity: Some(bytes + 9),
            email: None,
            proof: None,
            generation: None,
            legacy: false,
            expires: None,
        };
        assert!(check_capacity(Some(bytes), &info).is_ok());
        info.used += 1;
        assert!(check_capacity(Some(bytes), &info).is_err());
    }
    #[test]
    fn test_desktop_callback_is_local_and_state_bound() {
        let code = "x".repeat(43);
        let line = format!("GET /aipp?code={code}&state=abc HTTP/1.1");
        assert_eq!(callback(&line, "abc"), Some(code));
        assert!(callback(&line, "other").is_none());
        assert!(callback(&line.replace("/aipp", "/other"), "abc").is_none());
        assert!(validate_url("http://bad.example.com", true).is_err());
        assert!(validate_url("https://bad.example.com/?token=x", true).is_err());
    }
}
