use std::io::Write;
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use flate2::{write::GzEncoder, Compression};
use reqwest::{Client, Url};
use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

use super::config::{encrypt_secret, load_runtime_config};
use super::types::*;
use crate::db::system_db::{FeatureConfig, SecureConfigEntry, SystemDatabase};

const FEISHU: &str = "https://open.feishu.cn";
const LARK: &str = "https://open.larksuite.com";
const EXPIRED: &str = "二维码已过期，请重新获取。";
const CANCELLED: &str = "本次接入已取消或已由其他窗口重新开始。";

pub(super) struct Registration {
    id: String,
    deadline: Instant,
    device_code: String,
    interval: u64,
    platform: &'static str,
    candidate: Option<Candidate>,
    group_mentions: bool,
}

#[derive(Clone)]
struct Candidate {
    app_id: String,
    secret: String,
    owner: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Ticket {
    pub(super) url: String,
    pub(super) svg: String,
    interval: u64,
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum Progress {
    Waiting { interval: u64 },
    Ready { app_id: String, owner_known: bool },
}

fn active<'a>(
    slot: &'a mut Option<Registration>,
    id: &str,
) -> Result<&'a mut Registration, String> {
    let session = slot.as_mut().filter(|s| s.id == id).ok_or(CANCELLED)?;
    if Instant::now() >= session.deadline {
        return Err(EXPIRED.into());
    }
    Ok(session)
}

fn client() -> Result<Client, String> {
    crate::ensure_rustls_crypto_provider();
    Client::builder()
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "无法初始化飞书连接".into())
}

async fn request(client: &Client, platform: &str, form: &[(&str, &str)]) -> Result<Value, String> {
    let accounts = if platform == LARK { "accounts.larksuite.com" } else { "accounts.feishu.cn" };
    let body = form
        .iter()
        .map(|(k, v)| format!("{k}={}", urlencoding::encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let response = client
        .post(format!("https://{accounts}/oauth/v1/app/registration"))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .map_err(|_| "无法连接飞书注册服务，请检查网络。")?;
    if response.status().as_u16() == 429 {
        return Ok(json!({"error":"slow_down"}));
    }
    response.json().await.map_err(|_| "飞书注册服务返回了无效响应。".into())
}

// See larksuite/oapi-sdk-python, scene/registration: addons is gzip JSON in unpadded base64url.
fn verification_url(uri: &str, update: Option<(&str, &[&str])>) -> Result<Url, String> {
    let mut url = Url::parse(uri).map_err(|_| "飞书确认链接无效")?;
    let trusted = url.host_str().is_some_and(|h| {
        ["feishu.cn", "larksuite.com"]
            .iter()
            .any(|root| h == *root || h.ends_with(&format!(".{root}")))
    });
    if url.scheme() != "https" || !trusted || !url.username().is_empty() || url.password().is_some()
    {
        return Err("飞书确认链接的来源无效".into());
    }
    let addons = match update {
        Some((_, scopes)) => json!({"scopes":{"tenant":scopes}}),
        None => json!({
            "preset":false,
            "scopes":{"tenant":["im:message.p2p_msg:readonly","im:message:send_as_bot","im:message.group_at_msg:readonly"]},
            "events":{"items":{"tenant":["im.message.receive_v1","application.bot.menu_v6"]}},
            "callbacks":{"items":["card.action.trigger"]}
        }),
    };
    let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
    gzip.write_all(addons.to_string().as_bytes()).map_err(|e| e.to_string())?;
    let encoded = URL_SAFE_NO_PAD.encode(gzip.finish().map_err(|e| e.to_string())?);
    let mut presets = vec![
        ("from", "sdk"),
        ("tp", "sdk"),
        ("source", "aipp"),
        ("addons", encoded.as_str()),
    ];
    if let Some((app_id, _)) = update {
        presets.push(("clientID", app_id));
    } else {
        presets.extend([("createOnly", "true"), ("name", "AIPP 总管家"), ("desc", "通过飞书与 AIPP 总管家对话")]);
    }
    let original: Vec<_> = url
        .query_pairs()
        .filter(|(k, _)| k != "createOnly" && k != "clientID" && !presets.iter().any(|(p, _)| k == *p))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    url.query_pairs_mut().clear().extend_pairs(original).extend_pairs(presets);
    Ok(url)
}

async fn start(
    app: &AppHandle,
    id: &str,
    platform: &'static str,
    candidate: Option<Candidate>,
    group_mentions: bool,
) {
    let state = app.state::<FeishuButlerState>();
    *state.registration.lock().await = Some(Registration {
        id: id.to_owned(),
        platform,
        candidate,
        group_mentions,
        deadline: Instant::now() + Duration::from_secs(600),
        interval: 5,
        device_code: String::new(),
    });
    let (app, id) = (app.clone(), id.to_owned());
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(3900)).await;
        let state = app.state::<FeishuButlerState>();
        let mut slot = state.registration.lock().await;
        if slot.as_ref().is_some_and(|s| s.id == id) {
            *slot = None;
        }
    });
}

pub(super) async fn begin_device_flow(platform: &str) -> Result<Value, String> {
    let client = client()?;
    let init = request(&client, platform, &[("action", "init")]).await?;
    if !init["supported_auth_methods"]
        .as_array()
        .is_some_and(|v| v.iter().any(|x| x == "client_secret"))
    {
        return Err("飞书未提供可用的扫码注册方式，请重试或使用已有应用。".into());
    }
    request(
        &client,
        platform,
        &[
            ("action", "begin"),
            ("archetype", "PersonalAgent"),
            ("auth_method", "client_secret"),
            ("request_user_info", "open_id"),
        ],
    )
    .await
}

pub(super) fn make_ticket(data: &Value, update: Option<(&str, &[&str])>) -> Result<Ticket, String> {
    let url = verification_url(
        data["verification_uri_complete"].as_str().ok_or("飞书未返回确认链接")?,
        update,
    )?;
    let svg = qrcode::QrCode::new(url.as_str())
        .map_err(|_| "生成飞书二维码失败")?
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(320, 320)
        .build();
    Ok(Ticket { url: url.into(), svg, interval: data["interval"].as_u64().unwrap_or(5).clamp(1, 120) })
}

#[tauri::command]
pub(crate) async fn begin_feishu_registration(
    app: AppHandle,
    id: String,
    group_mentions: bool,
) -> Result<Ticket, String> {
    start(&app, &id, FEISHU, None, group_mentions).await;
    let data = begin_device_flow(FEISHU).await?;
    let ticket = make_ticket(&data, None)?;
    let state = app.state::<FeishuButlerState>();
    let mut slot = state.registration.lock().await;
    let s = active(&mut slot, &id)?;
    s.device_code =
        data["device_code"].as_str().filter(|v| !v.is_empty()).ok_or("飞书未返回注册编号")?.into();
    s.interval = data["interval"].as_u64().unwrap_or(5).clamp(1, 120);
    s.deadline =
        Instant::now() + Duration::from_secs(data["expires_in"].as_u64().unwrap_or(600).min(3600));
    Ok(ticket)
}

#[tauri::command]
pub(crate) async fn cancel_feishu_registration(app: AppHandle, id: String) {
    let state = app.state::<FeishuButlerState>();
    let mut slot = state.registration.lock().await;
    if slot.as_ref().is_some_and(|s| s.id == id) {
        *slot = None;
    }
}

#[tauri::command]
pub(crate) async fn poll_feishu_registration(
    app: AppHandle,
    id: String,
) -> Result<Progress, String> {
    let state = app.state::<FeishuButlerState>();
    let (platform, code) = {
        let mut slot = state.registration.lock().await;
        let s = active(&mut slot, &id)?;
        (s.platform, s.device_code.clone())
    };
    let data = request(&client()?, platform, &[("action", "poll"), ("device_code", &code)]).await;
    let mut slot = state.registration.lock().await;
    let s = active(&mut slot, &id)?;
    apply_poll_result(s, platform, data)
}

fn apply_poll_result(
    s: &mut Registration,
    platform: &str,
    data: Result<Value, String>,
) -> Result<Progress, String> {
    let Ok(data) = data else {
        return Ok(Progress::Waiting { interval: s.interval });
    };
    if data["user_info"]["tenant_brand"] == "lark" {
        s.platform = LARK;
    }
    if let (Some(app_id), Some(secret)) =
        (data["client_id"].as_str(), data["client_secret"].as_str())
    {
        if app_id.is_empty() || secret.is_empty() {
            return Err("飞书返回的应用凭证不完整".into());
        }
        let owner =
            data["user_info"]["open_id"].as_str().filter(|s| valid_owner(s)).map(str::to_owned);
        let owner_known = owner.is_some();
        s.candidate = Some(Candidate { app_id: app_id.into(), secret: secret.into(), owner });
        s.deadline = Instant::now() + Duration::from_secs(300);
        return Ok(Progress::Ready { app_id: app_id.into(), owner_known });
    }
    match data["error"].as_str() {
        Some("slow_down") => s.interval = (s.interval + 5).min(120),
        Some("access_denied") => return Err("飞书授权已拒绝。可重新扫码或使用已有应用。".into()),
        Some("expired_token") => return Err(EXPIRED.into()),
        Some("authorization_pending") => {}
        _ if platform != s.platform => {}
        _ => return Err("飞书未完成注册，请在官方授权页查看原因。".into()),
    }
    Ok(Progress::Waiting { interval: s.interval })
}

pub(super) fn valid_owner(id: &str) -> bool {
    id.strip_prefix("ou_")
        .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
}

#[tauri::command]
pub(crate) async fn prepare_existing_feishu_app(
    app: AppHandle,
    id: String,
    app_id: String,
    secret: String,
    international: bool,
    owner: String,
) -> Result<(), String> {
    if app_id.trim().is_empty() || secret.trim().is_empty() {
        return Err("请填写 App ID 和 App Secret".into());
    }
    if !owner.is_empty() && !valid_owner(owner.trim()) {
        return Err("请填写该应用下的用户 Open ID（ou_ 开头）".into());
    }
    let candidate = Candidate {
        app_id: app_id.trim().into(),
        secret: secret.trim().into(),
        owner: (!owner.trim().is_empty()).then(|| owner.trim().to_owned()),
    };
    start(&app, &id, if international { LARK } else { FEISHU }, Some(candidate), false).await;
    Ok(())
}

#[tauri::command]
pub(crate) async fn apply_feishu_registration(
    app: AppHandle,
    id: String,
    expected_app: String,
) -> Result<(), String> {
    let state = app.state::<FeishuButlerState>();
    let (platform, candidate, group_mentions, scanned) = {
        let mut slot = state.registration.lock().await;
        let s = active(&mut slot, &id)?;
        (
            s.platform,
            s.candidate.clone().ok_or("请先完成飞书授权")?,
            s.group_mentions,
            !s.device_code.is_empty(),
        )
    };
    let mut config = load_runtime_config(&app).await?;
    config.app_id = candidate.app_id.clone();
    config.app_secret = candidate.secret.clone();
    config.base_url = platform.into();
    let info = match super::api::fetch_tenant_access_token(&app, &config).await {
        Ok(token) => client()?
            .get(format!("{platform}/open-apis/bot/v3/info"))
            .bearer_auth(token)
            .send()
            .await
            .ok(),
        Err(_) if scanned && expected_app.is_empty() => None, // Official registration succeeded; the tenant may still require publication.
        Err(_) => return Err("飞书凭证验证失败，请检查网络、应用所属平台和凭证后重试。".into()),
    };
    let bot = match info {
        Some(r) => r.json::<Value>().await.ok(),
        None => None,
    };
    let name = bot
        .as_ref()
        .and_then(|b| b.pointer("/bot/app_name").or_else(|| b.pointer("/data/bot/app_name")))
        .and_then(Value::as_str)
        .unwrap_or("");
    let feature = app.state::<crate::FeatureConfigState>();
    let mut configs = feature.configs.lock().await;
    let mut map = feature.config_feature_map.lock().await;
    let mut slot = state.registration.lock().await;
    active(&mut slot, &id)?;
    let group = map.entry(EXPERIMENTAL_FEATURE_CODE.into()).or_default();
    let sealed = encrypt_secret(&app, &candidate.secret)?;
    let db = SystemDatabase::new(&app).map_err(|e| e.to_string())?;
    let fresh = persist_registration(
        &db,
        &candidate,
        platform,
        group_mentions,
        &expected_app,
        name,
        sealed,
    )?;
    configs.retain(|c| {
        c.feature_code != EXPERIMENTAL_FEATURE_CODE || !fresh.iter().any(|entry| entry.key == c.key)
    });
    for entry in fresh {
        group.insert(entry.key.clone(), entry.clone());
        configs.push(entry);
    }
    slot.take();
    drop(map);
    drop(configs);
    drop(slot);
    let _ = app.emit("feature_config_changed", ());
    crate::sync::schedule_sync_after_local_change(&app);
    super::runtime::refresh_runtime(&app).await?;
    Ok(())
}

fn persist_registration(
    db: &SystemDatabase,
    candidate: &Candidate,
    platform: &str,
    group_mentions: bool,
    expected_app: &str,
    name: &str,
    sealed: (String, String),
) -> Result<Vec<FeatureConfig>, String> {
    let tx = db.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let current = db
        .get_feature_config(EXPERIMENTAL_FEATURE_CODE, "butler_feishu_app_id")
        .map_err(|e| e.to_string())?
        .map(|c| c.value)
        .unwrap_or_default();
    if current != expected_app {
        return Err("飞书应用已在其他窗口更换，请重新打开接入页面。".into());
    }
    let current_platform = db
        .get_feature_config(EXPERIMENTAL_FEATURE_CODE, "butler_feishu_base_url")
        .map_err(|e| e.to_string())?
        .map(|c| c.value);
    let same =
        current == candidate.app_id && current_platform.as_deref().unwrap_or(FEISHU) == platform;
    let owner = candidate.owner.as_deref().unwrap_or("");
    let mut settings = vec![
        ("butler_feishu_app_id", candidate.app_id.as_str()),
        ("butler_feishu_base_url", platform),
        ("butler_feishu_enabled", "true"),
    ];
    if !same {
        settings.extend([
            ("butler_feishu_owner_required", if owner.is_empty() { "true" } else { "false" }),
            ("butler_feishu_allowed_open_ids", owner),
            ("butler_feishu_allowed_chat_ids", ""),
            ("butler_feishu_receive_group", if group_mentions { "true" } else { "false" }),
            ("butler_feishu_receive_p2p", "true"),
            ("butler_feishu_only_reply_feishu_originated", "true"),
        ]);
    }
    db.upsert_secure_config(&SecureConfigEntry {
        scope: FEISHU_SCOPE.into(),
        key: FEISHU_SECRET_KEY.into(),
        ciphertext: sealed.0,
        nonce: sealed.1,
        updated_time: None,
    })
    .map_err(|e| e.to_string())?;
    for &(key, value) in &settings {
        tx.execute("INSERT INTO feature_config(feature_code,key,value,data_type,description) VALUES('experimental',?1,?2,'string','')
                ON CONFLICT(feature_code,key) DO UPDATE SET value=excluded.value", [key,value]).map_err(|e| e.to_string())?;
    }
    let metadata = json!({"app_id":candidate.app_id, "name":name});
    tx.execute("INSERT INTO system_config(key,value) VALUES('feishu_registered_bot',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [metadata.to_string()]).map_err(|e| e.to_string())?;
    if !same {
        db.delete_system_config("feishu_verified_app").map_err(|e| e.to_string())?;
        db.delete_system_config("feishu_verified_sender").map_err(|e| e.to_string())?;
    }
    let fresh = settings
        .iter()
        .map(|(key, _)| db.get_feature_config(EXPERIMENTAL_FEATURE_CODE, key))
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(fresh.into_iter().flatten().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn delayed_authorization_selects_the_tenant_and_exposes_only_public_fields() {
        let mut session = Registration {
            id: "request".into(),
            deadline: Instant::now() + Duration::from_secs(60),
            device_code: "device".into(),
            interval: 5,
            platform: FEISHU,
            candidate: None,
            group_mentions: false,
        };
        let slow =
            apply_poll_result(&mut session, FEISHU, Ok(json!({"error":"slow_down"}))).unwrap();
        assert_eq!(serde_json::to_value(slow).unwrap(), json!({"state":"waiting","interval":10}));
        assert!(
            apply_poll_result(&mut session, FEISHU, Ok(json!({"error":"access_denied"}))).is_err()
        );
        let complete = apply_poll_result(&mut session,FEISHU,Ok(json!({
            "client_id":"cli_app","client_secret":"test-secret","user_info":{"tenant_brand":"lark","open_id":"ou_owner"}
        }))).unwrap();
        assert_eq!(session.platform, LARK);
        assert_eq!(
            serde_json::to_value(complete).unwrap(),
            json!({"state":"ready","app_id":"cli_app","owner_known":true})
        );
        let mut slot = Some(session);
        assert!(active(&mut slot, "replaced-request").is_err());
        slot.as_mut().unwrap().deadline = Instant::now();
        assert!(active(&mut slot, "request").is_err());
    }

    #[test]
    fn registration_keeps_credentials_and_access_rules_together() {
        let db = SystemDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
        db.create_tables().unwrap();
        let mut bot = Candidate {
            app_id: "cli_one".into(),
            secret: String::new(),
            owner: Some("ou_owner".into()),
        };
        let save = |candidate: &Candidate, expected: &str| {
            persist_registration(
                &db,
                candidate,
                FEISHU,
                false,
                expected,
                "管家",
                (candidate.app_id.clone(), "test_nonce".into()),
            )
        };
        let setting =
            |key| db.get_feature_config(EXPERIMENTAL_FEATURE_CODE, key).unwrap().unwrap().value;
        save(&bot, "").unwrap();
        assert_eq!(setting("butler_feishu_allowed_open_ids"), "ou_owner");
        assert_eq!(setting("butler_feishu_receive_group"), "false");
        assert_eq!(setting("butler_feishu_enabled"), "true");
        bot.owner = None;
        save(&bot, "cli_one").unwrap();
        assert_eq!(setting("butler_feishu_allowed_open_ids"), "ou_owner");
        bot.app_id = "cli_two".into();
        assert!(save(&bot, "").is_err());
        db.conn
            .execute_batch(
                "CREATE TRIGGER deny_scope BEFORE INSERT ON feature_config
            WHEN NEW.key='butler_feishu_allowed_open_ids' BEGIN SELECT RAISE(ABORT,'test'); END;",
            )
            .unwrap();
        assert!(save(&bot, "cli_one").is_err());
        assert_eq!(setting("butler_feishu_app_id"), "cli_one");
        assert_eq!(
            db.get_secure_config(FEISHU_SCOPE, FEISHU_SECRET_KEY).unwrap().unwrap().ciphertext,
            "cli_one"
        );
        db.conn.execute_batch("DROP TRIGGER deny_scope").unwrap();
        save(&bot, "cli_one").unwrap();
        assert_eq!(setting("butler_feishu_allowed_open_ids"), "");
        assert_eq!(setting("butler_feishu_enabled"), "true");
        assert_eq!(setting("butler_feishu_owner_required"), "true");
    }

    #[test]
    fn official_confirmation_contains_exact_permissions_events_and_callbacks() {
        for app_id in [None, Some("cli_existing")] {
            let extra: &[&str] = &["im:message.group_msg"];
            let url = verification_url("https://open.feishu.cn/setup?user_code=test&addons=stale&createOnly=true&clientID=stale", app_id.map(|id| (id, extra))).unwrap();
            let params: std::collections::HashMap<_, _> = url.query_pairs().collect();
            assert_eq!(params["user_code"], "test");
            assert_eq!(params.get("clientID").map(|v| v.as_ref()), app_id);
            assert_eq!(params.contains_key("createOnly"), app_id.is_none());
            let bytes = URL_SAFE_NO_PAD.decode(params["addons"].as_bytes()).unwrap();
            let mut raw = String::new();
            flate2::read::GzDecoder::new(&bytes[..]).read_to_string(&mut raw).unwrap();
            let data: Value = serde_json::from_str(&raw).unwrap();
            if app_id.is_some() {
                assert_eq!(data, json!({"scopes":{"tenant":extra}}));
                continue;
            }
            assert_eq!(
                data,
                json!({"preset":false,"scopes":{"tenant":["im:message.p2p_msg:readonly","im:message:send_as_bot","im:message.group_at_msg:readonly"]},
                "events":{"items":{"tenant":["im.message.receive_v1","application.bot.menu_v6"]}},
                "callbacks":{"items":["card.action.trigger"]}})
            );
        }
    }

    #[test]
    fn registration_accepts_only_official_https_confirmation_pages() {
        assert!(verification_url("https://open.larksuite.com/setup", None).is_ok());
        for url in
            ["http://open.feishu.cn/setup", "https://feishu.cn.example.org/setup", "file:///setup"]
        {
            assert!(verification_url(url, None).is_err());
        }
    }
}
