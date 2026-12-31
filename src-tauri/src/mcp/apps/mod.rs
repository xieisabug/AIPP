pub mod catalog;
pub mod form;
mod replacement;
pub mod declarative;
pub mod directory;
pub mod managed_cli;
pub mod local_mcp;
mod startup;
pub use startup::recheck_available_connections;
pub mod credentials;
pub mod oauth;
pub mod access;
pub mod bundles;
pub mod capability;
pub mod companion;

use crate::db::connection::{params, Connection, OptionalExtension};
use crate::db::mcp_db::MCPDatabase;
use catalog::{AppCatalog, AppDefinition};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::LazyLock;
use tauri::Emitter;
use tokio::sync::Mutex;

pub(super) static CHANGE_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));
struct LoginJob { reference: String, url: String, abort: tokio::task::AbortHandle }
static LOGIN_JOBS: LazyLock<Mutex<HashMap<i64, LoginJob>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
pub(super) static SESSION: LazyLock<String> = LazyLock::new(|| uuid::Uuid::new_v4().to_string());

fn migrate_connection_sync_id(conn: &Connection) -> rusqlite::Result<()> {
    let column_kind = || conn.query_row(
        "SELECT hidden FROM pragma_table_xinfo('app_connection') WHERE name='id'",
        [], |row| row.get::<_, i64>(0),
    ).optional();
    if column_kind()? == Some(2) { return Ok(()); }

    conn.execute_batch("SAVEPOINT migrate_app_connection_id")?;
    let migration = (|| -> rusqlite::Result<()> {
        // Obtain the schema write lock before rechecking in case another connection migrated first.
        conn.execute_batch("DROP TRIGGER IF EXISTS app_connection_sync_id")?;
        match column_kind()? {
            Some(2) => return Ok(()),
            Some(_) => {
                // Keep the installed capture triggers and their epoch/dirty queue intact across
                // the column replacement, including when sync has already started on this device.
                let mut query = conn.prepare("SELECT name, sql FROM sqlite_schema WHERE type='trigger'
                    AND tbl_name='app_connection' AND name IN ('aipp_dirty_mcp_app_connection_insert',
                    'aipp_dirty_mcp_app_connection_update','aipp_dirty_mcp_app_connection_delete')")?;
                let triggers = query.query_map([], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                drop(query);
                for (name, _) in &triggers { conn.execute_batch(&format!("DROP TRIGGER {name}"))?; }
                conn.execute_batch("ALTER TABLE app_connection DROP COLUMN id;
                    ALTER TABLE app_connection ADD COLUMN id INTEGER GENERATED ALWAYS AS (server_id) VIRTUAL")?;
                for (_, sql) in triggers { conn.execute_batch(&sql)?; }
            }
            None => conn.execute_batch("ALTER TABLE app_connection ADD COLUMN id INTEGER GENERATED ALWAYS AS (server_id) VIRTUAL")?,
        }
        Ok(())
    })();
    if let Err(err) = migration {
        conn.execute_batch("ROLLBACK TO migrate_app_connection_id; RELEASE migrate_app_connection_id")?;
        return Err(err);
    }
    conn.execute_batch("RELEASE migrate_app_connection_id")
}

pub fn init(conn: &Connection) -> Result<(), String> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS app_catalog_cache (
        id INTEGER PRIMARY KEY CHECK(id=1), payload TEXT NOT NULL, fetched_at TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS app_directory_detail (id TEXT PRIMARY KEY, payload TEXT NOT NULL, version TEXT NOT NULL, etag TEXT NOT NULL, checked INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS agent_plugin_catalog_cache (
        repo TEXT NOT NULL, git_ref TEXT NOT NULL, payload TEXT NOT NULL, fetched_at TEXT NOT NULL, PRIMARY KEY(repo,git_ref));
        CREATE TABLE IF NOT EXISTS app_connection (
        server_id INTEGER PRIMARY KEY REFERENCES mcp_server(id) ON DELETE CASCADE,
        request_id TEXT NOT NULL UNIQUE, app_id TEXT NOT NULL, definition TEXT NOT NULL,
        label TEXT NOT NULL, config TEXT NOT NULL, credential_ref TEXT,
        status TEXT NOT NULL, error TEXT, verified_session TEXT,
        id INTEGER GENERATED ALWAYS AS (server_id) VIRTUAL);
        CREATE TABLE IF NOT EXISTS app_credential_cleanup (
        reference TEXT PRIMARY KEY, server_id INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS app_tool_call_binding (
        call_id INTEGER PRIMARY KEY REFERENCES mcp_tool_call(id) ON DELETE CASCADE,
        request_id TEXT NOT NULL);")
        .map_err(|e| format!("应用连接数据库初始化失败：{e}"))?;
    migrate_connection_sync_id(conn).map_err(|e| format!("应用连接同步标识迁移失败：{e}"))?;
    // Grants are local, including on devices receiving a replacement via sync.
    if conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='tool_grant')",[],|r|r.get::<_,bool>(0)).map_err(|e|e.to_string())? {
        conn.execute_batch("CREATE TRIGGER IF NOT EXISTS expire_replaced_app_grants
            AFTER UPDATE ON app_connection WHEN OLD.request_id IS NOT NEW.request_id AND
            (OLD.credential_ref IS NOT NEW.credential_ref OR OLD.config IS NOT NEW.config OR OLD.definition IS NOT NEW.definition)
            BEGIN DELETE FROM tool_grant WHERE server=NEW.server_id; END;").map_err(|e|e.to_string())?;
    }
    // Sync can initialize connection metadata before all transport columns have migrated.
    let full_server:bool=conn.query_row("SELECT COUNT(*)=8 FROM pragma_table_info('mcp_server')
        WHERE name IN ('is_enabled','url','headers','command','environment_variables','timeout','transport_type','proxy_enabled')",[],|r|r.get(0)).map_err(|e|e.to_string())?;
    if full_server {
        conn.execute_batch("CREATE TRIGGER IF NOT EXISTS invalidate_app_check_on_server_edit
        AFTER UPDATE ON mcp_server WHEN OLD.is_enabled IS NOT NEW.is_enabled OR OLD.url IS NOT NEW.url
            OR OLD.headers IS NOT NEW.headers OR OLD.command IS NOT NEW.command OR OLD.environment_variables IS NOT NEW.environment_variables
            OR OLD.timeout IS NOT NEW.timeout OR OLD.transport_type IS NOT NEW.transport_type OR OLD.proxy_enabled IS NOT NEW.proxy_enabled
        BEGIN
            UPDATE app_connection SET status='unchecked',error=NULL,verified_session=NULL
            WHERE server_id=NEW.id AND status IN ('available','error');
        END;").map_err(|e|e.to_string())?;
    }
    Ok(())
}

fn db(app: &tauri::AppHandle) -> Result<MCPDatabase, String> {
    let db = MCPDatabase::new(app).map_err(|e| e.to_string())?;
    init(&db.conn)?;
    Ok(db)
}

#[derive(Serialize)]
pub struct CatalogResponse { pub catalog: Option<AppCatalog>, pub fetched_at: Option<String>, pub warning: Option<String>, pub skipped: Vec<String> }

#[derive(Serialize, Deserialize)]
struct CachedCatalogPayload {
    #[serde(flatten)]
    catalog: AppCatalog,
    #[serde(default)]
    skipped: Vec<String>,
}

fn read_catalog_cache(conn: &Connection) -> Result<Option<CatalogResponse>, String> {
    let row: Option<(String, String)> = conn.query_row(
        "SELECT payload,fetched_at FROM app_catalog_cache WHERE id=1", [], |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional().map_err(|e| e.to_string())?;
    row.map(|(raw, time)| {
        let saved: CachedCatalogPayload = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        saved.catalog.validate()?;
        Ok(CatalogResponse { catalog: Some(saved.catalog), fetched_at: Some(time), warning: None, skipped: saved.skipped })
    }).transpose()
}

#[tauri::command]
pub async fn get_cached_app_catalog(app_handle: tauri::AppHandle) -> Result<Option<CatalogResponse>, String> {
    read_catalog_cache(&db(&app_handle)?.conn)
}

#[tauri::command]
pub async fn fetch_app_catalog(app_handle: tauri::AppHandle) -> Result<CatalogResponse, String> {
    let result = async {
        let response = oauth::http()?.get(catalog::CATALOG_URL).send().await
            .map_err(|e| format!("获取应用目录失败：{}", e.without_url()))?;
        AppCatalog::parse_lenient(oauth::json(response, "应用目录").await?)
    }.await;
    let db = db(&app_handle)?;
    match result {
        Ok((catalog, skipped)) => {
            let fetched_at = chrono::Utc::now().to_rfc3339();
            let previous_version: Option<String> = db.conn.query_row(
                "SELECT json_extract(payload, '$.version') FROM app_catalog_cache WHERE id=1 AND json_valid(payload)",
                [], |row| row.get(0)).optional().map_err(|e| e.to_string())?;
            let catalog_changed = previous_version.as_deref() != Some(catalog.version.as_str());
            let saved = CachedCatalogPayload { catalog, skipped };
            db.conn.execute("INSERT INTO app_catalog_cache VALUES(1,?1,?2) ON CONFLICT(id) DO UPDATE SET payload=excluded.payload,fetched_at=excluded.fetched_at",
                params![serde_json::to_string(&saved).map_err(|e| e.to_string())?, fetched_at]).map_err(|e| e.to_string())?;
            if catalog_changed {
                db.rebuild_dynamic_mcp_catalog_force().map_err(|e| e.to_string())?;
                super::summarizer::trigger_pending_app_summaries(&app_handle);
            }
            Ok(CatalogResponse { catalog: Some(saved.catalog), fetched_at: Some(fetched_at), warning: None, skipped: saved.skipped })
        }
        Err(error) => {
            let warning = match read_catalog_cache(&db.conn) {
                Ok(Some(cached)) => return Ok(CatalogResponse { warning: Some(error), ..cached }),
                Ok(None) => error,
                Err(cache) => format!("{error}；本地目录缓存也无法使用：{cache}"),
            };
            Ok(CatalogResponse { catalog: None, fetched_at: None, warning: Some(warning), skipped: vec![] })
        }
    }
}

#[derive(Serialize)]
pub struct AppConnection {
    pub server_id: i64,
    pub app_id: String,
    pub definition: AppDefinition,
    pub request_id: String,
    pub replacement: Option<String>,
    pub label: String,
    pub config: HashMap<String, String>,
    pub status: String,
    pub error: Option<String>,
    pub credential_status: Option<String>,
    /// Computed per device, never synced: `None` when the connection holds no credential reference.
    pub credential_on_device: Option<bool>,
    /// Stable code for the credential sync state of this device (see sync::credential_sync_state).
    pub credential_sync: String,
}

#[tauri::command]
pub async fn list_app_connections(app_handle: tauri::AppHandle) -> Result<Vec<AppConnection>, String> {
    let vault_app = app_handle.clone();
    let ((credential_status, credential_sync), stored) = tokio::task::spawn_blocking(move || {
        Ok::<_, String>((crate::sync::credential_sync_state(&vault_app), crate::sync::vault::stored_references(&vault_app)?))
    }).await.map_err(|e| format!("读取凭据状态失败: {e}"))??;
    let pending = replacement::pending().await;
    let db = db(&app_handle)?;
    let mut statement = db.conn.prepare("SELECT c.server_id,c.app_id,c.definition,c.label,c.config,c.status,c.error,c.verified_session,c.credential_ref,c.request_id FROM app_connection c JOIN mcp_server s ON s.id=c.server_id").map_err(|e| e.to_string())?;
    let rows = statement.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?, r.get::<_, Option<String>>(6)?, r.get::<_, Option<String>>(7)?, r.get::<_, Option<String>>(8)?, r.get::<_, String>(9)?))).map_err(|e| e.to_string())?;
    let mut result = Vec::new();
    for row in rows {
        let (server_id, app_id, raw, label, config, mut status, mut error, session, reference, request_id) = row.map_err(|e| e.to_string())?;
        if status == "connecting" && session.as_deref() != Some(SESSION.as_str()) {
            status = "auth_required".into();
            error = Some("上次连接未完成，请重新连接".into());
        }
        if status == "available" && session.as_deref() != Some(SESSION.as_str()) { status = "unchecked".into(); }
        // A newer recipe on another device must not make the whole local list unreadable.
        let mut definition=match serde_json::from_str::<AppDefinition>(&raw) {
            Ok(app)=>app,
            Err(_) => {
                let mut value:serde_json::Value=serde_json::from_str(&raw).map_err(|_|"连接描述损坏")?;
                if !value.is_object() { return Err(format!("连接 {server_id} 的应用描述损坏")); }
                value["form"]=serde_json::Value::Null;
                value["fields"]=serde_json::json!([]);
                value["connection"]=serde_json::json!({"transport":"http","auth":"none","url":""});
                status="error".into();
                error=Some("无法读取此连接表单，请升级 AIPP".into());
                serde_json::from_value(value).map_err(|_|format!("连接 {server_id} 的应用描述损坏"))?
            }
        };
        definition.tool_summaries.clear();
        if definition.form.is_some() && catalog::validate_app(&definition).is_err() {
            status="error".into();
            error=Some("此连接需要新版 AIPP，请升级后使用".into());
        }
        let replacement = pending.get(&server_id).cloned();
        let label = connection_label(&app_id, &definition.name, &request_id, label);
        result.push(AppConnection { server_id, app_id, definition, label, request_id, replacement,
            config: serde_json::from_str(&config).map_err(|e| format!("连接 {server_id} 的配置损坏：{e}"))?, status, error, credential_status: Some(credential_status.clone()),
            credential_on_device: reference.map(|r| stored.contains(&r)), credential_sync: credential_sync.to_string() });
    }
    Ok(result)
}

// Older stdio packs copied the internal server name into the user label.
// Match the complete generated value so a user label ending in hex is left intact.
fn connection_label(app_id: &str, app_name: &str, request_id: &str, label: String) -> String {
    if let Some((_, endpoint)) = app_id.strip_prefix("agent-plugin:").and_then(|s| s.split_once(':')) {
        if uuid::Uuid::parse_str(request_id).is_ok()
            && label == format!("{app_name} · {endpoint} · {}", &request_id[..8])
        {
            return app_name.to_owned();
        }
    }
    label
}

fn save_connection_label(conn: &Connection, server_id: i64, app_id: &str, label: &str) -> Result<(), String> {
    let label = label.trim();
    if label.is_empty() || label.chars().count() > 80 || label.chars().any(char::is_control) {
        return Err("请填写不超过 80 个字符的单行连接名称".into());
    }
    // Keep the internal MCP name, authorization generation and tool bindings unchanged.
    let changed = conn.execute(
        "UPDATE app_connection SET label=?1 WHERE server_id=?2 AND app_id=?3",
        params![label, server_id, app_id],
    ).map_err(|e| e.to_string())?;
    if changed == 0 { return Err("找不到此应用连接，请刷新后重试".into()); }
    Ok(())
}

#[tauri::command]
pub async fn rename_app_connection(
    app_handle: tauri::AppHandle, server_id: i64, app_id: String, label: String,
) -> Result<(), String> {
    let _change = CHANGE_LOCK.lock().await;
    save_connection_label(&db(&app_handle)?.conn, server_id, &app_id, &label)?;
    let _ = app_handle.emit("mcp_state_changed", ());
    crate::sync::schedule_sync_after_local_change(&app_handle);
    Ok(())
}

pub fn set_status(app: &tauri::AppHandle, id: i64, status: &str, error: Option<&str>) -> Result<(), String> {
    db(app)?.conn.execute("UPDATE app_connection SET status=?2,error=?3,verified_session=?4 WHERE server_id=?1", params![id, status, error, SESSION.as_str()]).map_err(|e| e.to_string())?;
    let _ = app.emit("mcp_state_changed", ());
    Ok(())
}

fn set_current_status(app: &tauri::AppHandle, id: i64, reference: &str, status: &str, error: Option<&str>) -> Result<(), String> {
    let changed = db(app)?.conn.execute("UPDATE app_connection SET status=?2,error=?3,verified_session=?4 WHERE server_id=?1 AND credential_ref=?5", params![id,status,error,SESSION.as_str(),reference]).map_err(|e| e.to_string())?;
    if changed > 0 { let _ = app.emit("mcp_state_changed", ()); }
    Ok(())
}

#[tauri::command]
pub async fn get_app_authorization_url(server_id: i64) -> Result<Option<String>, String> {
    if let Some(url) = replacement::url(server_id).await { return Ok(Some(url)); }
    Ok(LOGIN_JOBS.lock().await.get(&server_id).map(|job| job.url.clone()))
}

/// Credential-stage errors (vault read, token refresh) are produced by AIPP itself: `oauth::json` maps the
/// provider's `error` code to fixed text and never echoes `error_description`. Only these may be matched by
/// text; tool-stage errors carry remote content and are classified through the transport's 401 signal.
pub fn is_credential_auth_failure(error: &str) -> bool {
    // A credential missing on this device is deliberately absent: see credentials::MISSING_ON_DEVICE.
    ["invalid_grant", "invalid_client", "HTTP 401", "登录已过期"].iter().any(|pattern| error.contains(pattern))
}

pub fn record_credential_error(app: &tauri::AppHandle, server: &crate::db::mcp_db::MCPServer, error: &str) {
    if is_credential_auth_failure(error) { record_auth_failure(app, server, error); }
}

/// Disable a managed connection that the provider or server no longer accepts. `server` is the snapshot
/// the failing request used; a connection reconfigured meanwhile is left alone.
pub fn record_auth_failure(app: &tauri::AppHandle, server: &crate::db::mcp_db::MCPServer, error: &str) {
    let result = (|| {
        let db = db(app)?;
        let transaction = db.conn.unchecked_transaction().map_err(|e| e.to_string())?;
        let current = db.get_mcp_server(server.id).map_err(|e| e.to_string())?;
        if !current.is_enabled || current.headers != server.headers || current.url != server.url || !access::is_managed(&db.conn, server.id)? { return Ok::<(),String>(()); }
        db.toggle_mcp_server(server.id, false).map_err(|e| e.to_string())?;
        db.conn.execute("UPDATE app_connection SET status='auth_required',error=?2,verified_session=?3 WHERE server_id=?1", params![server.id,error,SESSION.as_str()]).map_err(|e| e.to_string())?;
        transaction.commit().map_err(|e| e.to_string())?;
        let _ = app.emit("mcp_state_changed", ());
        Ok(())
    })();
    if let Err(error) = result { tracing::warn!(server_id=server.id, error=%error, "Failed to persist app authentication failure"); }
}

/// Lower-cased names of headers that carry secrets for this connection, from its definition snapshot.
/// `None` when unknown, in which case callers must treat every credential header as secret.
pub fn secret_header_names(app: &tauri::AppHandle, server_id: i64) -> Option<std::collections::HashSet<String>> {
    let raw: String = db(app).ok()?.conn.query_row("SELECT definition FROM app_connection WHERE server_id=?1", [server_id], |r| r.get(0)).ok()?;
    serde_json::from_str::<AppDefinition>(&raw).ok().map(|definition| definition.secret_headers())
}

#[derive(Deserialize)]
pub struct ConnectRequest {
    pub app_id: String,
    pub request_id: String,
    pub label: String,
    #[serde(default)]
    pub values: HashMap<String, String>,
    pub server_id: Option<i64>,
    pub previous_request_id: Option<String>,
    pub expected: Option<serde_json::Value>,
    pub method: Option<String>,
    pub http_definition_version: Option<String>,
    pub http_destination: Option<String>,
    #[serde(default)]
    pub update_http_definition: bool,
}

#[derive(Serialize)]
pub struct ConnectResult { pub server_id: i64, pub authorization_url: Option<String> }

fn definition(conn: &Connection, request: &ConnectRequest) -> Result<AppDefinition, String> {
    if let Some(id) = request.server_id {
        let raw: String = conn.query_row("SELECT definition FROM app_connection WHERE server_id=?1 AND app_id=?2", params![id, request.app_id], |r| r.get(0)).map_err(|_| "找不到对应的应用连接")?;
        let saved: AppDefinition = serde_json::from_str(&raw).map_err(|_| "已保存的应用描述损坏")?;
        if !request.update_http_definition { return Ok(saved); }
        if saved.connection.transport=="http" && !saved.id.starts_with("agent-plugin:") {
            let raw:String=conn.query_row("SELECT payload FROM app_directory_detail WHERE id=?1",[&request.app_id],|r|r.get(0))
                .map_err(|_|"请先读取最新连接表单")?;
            let latest:AppDefinition=serde_json::from_str(&raw).map_err(|_|"连接表单无效")?;
            if latest.connection.transport!="http" || latest.form.is_none() || request.expected.is_none() || latest.id!=saved.id {
                return Err("连接方式已变化，无法套用新表单".into());
            }
            return Ok(latest);
        }
        if saved.connection.transport != "http_api" { return Err("此连接不支持更新接口定义".into()); }
    }
    if request.app_id.starts_with("agent-plugin:") {
        let raw: String = conn.query_row("SELECT payload FROM agent_plugin_connection_definition WHERE app_id=?1", [&request.app_id], |r| r.get(0)).map_err(|e| format!("读取插件连接定义失败：{e}"))?;
        let definition: AppDefinition = serde_json::from_str(&raw).map_err(|e| format!("插件连接定义无效：{e}"))?;
        AppCatalog { schema_version: 1, version: "1".into(), apps: vec![definition.clone()] }.validate()?;
        return Ok(definition);
    }
    if let Some(raw) = conn.query_row("SELECT payload FROM app_directory_detail WHERE id=?1", [&request.app_id],
        |r| r.get::<_,String>(0)).optional().map_err(|e|e.to_string())? {
        return serde_json::from_str(&raw).map_err(|e|format!("应用详情缓存无效：{e}"));
    }
    let raw: String = conn.query_row("SELECT payload FROM app_catalog_cache WHERE id=1", [], |r| r.get(0)).map_err(|_| "请先加载应用目录")?;
    let catalog: AppCatalog = serde_json::from_str(&raw).map_err(|_| "应用目录缓存无效")?;
    catalog.validate()?;
    catalog.apps.into_iter().find(|a| a.id == request.app_id).ok_or("应用不在已验证的目录中".into())
}

#[tauri::command]
pub async fn connect_catalog_app(app_handle: tauri::AppHandle, mut request: ConnectRequest) -> Result<ConnectResult, String> {
    let _change = CHANGE_LOCK.lock().await;
    uuid::Uuid::parse_str(&request.request_id).map_err(|_| "连接请求标识无效")?;
    if request.label.trim().is_empty() || request.label.chars().count() > 80 { return Err("请填写不超过 80 个字符的连接名称".into()); }
    let (mut app, existing) = {
        let db = db(&app_handle)?;
        let app = definition(&db.conn, &request)?;
        let existing: Option<(i64, String, String)> = db.conn.query_row("SELECT server_id,status,app_id FROM app_connection WHERE request_id=?1", [&request.request_id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(|e| e.to_string())?;
        (app, existing)
    };
    if let Some((id, status, app_id)) = existing {
        if app_id != request.app_id { return Err("重复请求的应用身份不匹配".into()); }
        if status == "connecting" {
            if let Some(job) = LOGIN_JOBS.lock().await.get(&id) { return Ok(ConnectResult { server_id: id, authorization_url: Some(job.url.clone()) }); }
        } else if app.connection.transport != "managed_cli" && ["available", "unchecked"].contains(&status.as_str()) { return Ok(ConnectResult { server_id: id, authorization_url: None }); }
        request.server_id = Some(id);
    }
    if let (Some(id),Some(previous)) = (request.server_id,&request.previous_request_id) {
        let current: String = db(&app_handle)?.conn.query_row("SELECT request_id FROM app_connection WHERE server_id=?1",[id],|r|r.get(0)).map_err(|e|e.to_string())?;
        if &current != previous { return Err("此连接已重新配置，请重新打开详情".into()); }
    }
    let created_new = request.server_id.is_none();
    let old_reference: Option<String> = if let Some(id) = request.server_id {
        db(&app_handle)?.conn.query_row("SELECT credential_ref FROM app_connection WHERE server_id=?1", [id], |r| r.get(0)).optional().map_err(|e| e.to_string())?.flatten()
    } else { None };
    let platform = if cfg!(target_os="windows") { "windows" } else if cfg!(target_os="macos") { "macos" } else if cfg!(target_os="android") { "android" } else { "linux" };
    if !app.platforms.iter().any(|p| p == platform) { return Err("应用尚不支持当前平台".into()); }
    if app.connection.transport == "http_api" || (request.update_http_definition && app.connection.transport!="http") {
        catalog::validate_app(&app)?;
        if app.connection.transport != "http_api" || request.http_definition_version.as_ref() != Some(&app.version)
            || request.http_destination.as_ref() != Some(&app.connection.url) {
            return Err("HTTP 应用定义已变化，请重新打开详情并确认凭据目标".into());
        }
    }
    if app.connection.transport == "managed_cli" {
        let latest = directory::detail(&app_handle, &app.id, None).await?;
        if latest.connection.transport != "managed_cli" {
            return Err("应用连接方式已变化，请重新打开应用目录".into());
        }
        app = latest;
    }
    let (_change, local_binding,local_tools) = if app.connection.transport == "local_mcp" {
        // Download and probe without blocking unrelated connections. A disconnect or
        // reconfiguration during setup must win over this pending installation.
        let snapshot = || -> Result<_, String> {
            let database = db(&app_handle)?;
            database.conn.query_row(
                "SELECT c.server_id,c.request_id,c.status,s.command,s.is_enabled FROM app_connection c
                 JOIN mcp_server s ON c.server_id=s.id WHERE c.server_id=?1 OR c.request_id=?2",
                params![request.server_id, request.request_id],
                |r| Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,bool>(4)?))
            ).optional().map_err(|e| e.to_string())
        };
        let before = snapshot()?;
        drop(_change);
        app = directory::detail(&app_handle, &request.app_id, None).await?;
        if app.id != request.app_id { return Err("本机应用身份已变化，请重新检测".into()); }
        // An older install of the same fieldless package has no v2 form. Its receipt still pins the manifest.
        if request.expected.is_some() || !app.fields.is_empty() { form::confirm(&mut app, &request)?; }
        let (binding,tools) = local_mcp::install(&app_handle, &app, &request.values).await?;
        let guard = CHANGE_LOCK.lock().await;
        if snapshot()? != before { return Err("连接状态已变化，请重新检测".into()); }
        (guard, Some(binding),Some(tools))
    } else { (_change, None,None) };
    if app.fields.iter().any(|field| field.query_param.is_some()) {
        catalog::validate_app(&app)?;
    }
    if app.connection.transport != "local_mcp" { form::confirm(&mut app, &request)?; }
    if app.form.is_none() { app.bind_instance(&request.values)?; }
    let (mut config, credentials::HttpBindings { headers, query }) = app.configuration(&request.values)?;
    if app.connection.transport == "managed_cli" {
        let expected = if request.values.get("mode").is_some_and(|mode| mode == "local") {
            config.insert("mode".into(), "local".into());
            None
        } else {
            let account = request.values.get("account_id").ok_or("请先确认当前账号")?;
            config.insert("account_id".into(),account.clone());
            Some(account.as_str())
        };
        if let Some(digest) = managed_cli::confirm(&app_handle, &app, &request.request_id, expected).await? {
            config.insert("toolset".into(), digest);
        }
    }
    let reference = uuid::Uuid::new_v4().to_string();
    let needs_credentials = app.connection.auth != "none" || !headers.is_empty() || !query.is_empty();
    if let (Some(id),Some(command),Some(tools))=(request.server_id,local_binding.as_ref(),local_tools) {
        let credential=credentials::Credential { server_id:id,endpoint:app.connection.url.clone(),headers,query,oauth:None };
        return replacement::local(app_handle,request,app,config,credential,needs_credentials,command.clone(),tools).await;
    }
    if let Some(id) = request.server_id.filter(|_| app.connection.transport=="http") {
        let credential = credentials::Credential { server_id:id,endpoint:app.connection.url.clone(),headers,query,oauth:None };
        return replacement::start(app_handle,request,app,config,credential,needs_credentials,_change).await;
    }
    if needs_credentials {
        let key = reference.clone();
        let initial = credentials::Credential { server_id: 0, endpoint: app.connection.url.clone(), headers: headers.clone(), query: query.clone(), oauth: None };
        let vault_app = app_handle.clone();
        tokio::task::spawn_blocking(move || credentials::save(&vault_app, &key, &initial)).await.map_err(|_| "安全存储任务失败")??;
    }
    // Secrets have been safely written before altering a previously usable connection.
    let id_result = (|| {
        let db = db(&app_handle)?;
        let conn = &db.conn;
        let transaction = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        let header_json = if needs_credentials { serde_json::json!({credentials::REFERENCE_HEADER: reference}).to_string() } else { "{}".into() };
        let name = format!("{} · {}", request.label.trim(), &request.request_id[..8]);
        let enable_after_save = match request.server_id {
            Some(id) if request.update_http_definition => transaction.query_row(
                "SELECT is_enabled FROM mcp_server WHERE id=?1", [id], |row| row.get::<_, bool>(0),
            ).map_err(|e| e.to_string())?,
            _ => true,
        };
        let id = if let Some(id) = request.server_id {
            transaction.execute("UPDATE mcp_server SET headers=?2,is_enabled=0,name=?3,url=?4,transport_type=?5 WHERE id=?1", params![id, header_json, name, app.connection.url, app.connection.transport]).map_err(|e| e.to_string())?;
            id
        } else {
            transaction.execute("INSERT INTO mcp_server(name,description,transport_type,url,headers,timeout,is_long_running,is_enabled,is_builtin,is_deletable,proxy_enabled) VALUES(?1,?2,?5,?3,?4,30000,0,0,0,1,0)",
                params![name, app.description, app.connection.url, header_json, app.connection.transport]).map_err(|e| e.to_string())?;
            transaction.last_insert_rowid()
        };
        if let Some(binding) = &local_binding {
            transaction.execute("UPDATE mcp_server SET command=?2,transport_type='stdio' WHERE id=?1", params![id,binding]).map_err(|e|e.to_string())?;
        }
        if app.connection.transport == "managed_cli" {
            transaction.execute("UPDATE mcp_server SET command=?2 WHERE id=?1", params![id,request.request_id]).map_err(|e|e.to_string())?;
        }
        transaction.execute("INSERT INTO app_connection(server_id,request_id,app_id,definition,label,config,credential_ref,status,verified_session) VALUES(?1,?2,?3,?4,?5,?6,?7,'connecting',?8) ON CONFLICT(server_id) DO UPDATE SET request_id=excluded.request_id,definition=excluded.definition,label=excluded.label,config=excluded.config,credential_ref=excluded.credential_ref,status='connecting',error=NULL,verified_session=excluded.verified_session",
            params![id, request.request_id, app.id, serde_json::to_string(&app).map_err(|e| e.to_string())?, request.label.trim(), serde_json::to_string(&config).map_err(|e| e.to_string())?, needs_credentials.then_some(&reference), SESSION.as_str()]).map_err(|e| e.to_string())?;
        if let Some(old) = &old_reference {
            transaction.execute("INSERT OR IGNORE INTO app_credential_cleanup(reference,server_id) VALUES(?1,?2)", params![old,id]).map_err(|e| e.to_string())?;
        }
        transaction.commit().map_err(|e| e.to_string())?;
        Ok::<_,String>((id, enable_after_save))
    })();
    let (id, enable_after_save) = match id_result {
        Ok(id) => id,
        Err(e) => { if needs_credentials { let key = reference.clone(); let vault_app = app_handle.clone(); let _ = tokio::task::spawn_blocking(move || credentials::clear(&vault_app, &key)).await; } return Err(e); }
    };
    if let Some(job) = LOGIN_JOBS.lock().await.remove(&id) { job.abort.abort(); }
    if let Some(old) = old_reference {
        let _credential_guard = credentials::CREDENTIAL_LOCK.lock().await;
        let key = old.clone();
        let vault_app = app_handle.clone();
        let cleared = tokio::task::spawn_blocking(move || credentials::clear(&vault_app, &key)).await.map_err(|_| "清理旧凭据任务失败".to_string()).and_then(|r| r);
        if let Err(e) = cleared { set_status(&app_handle, id, "auth_required", Some(&e))?; return Err(e); }
        db(&app_handle)?.conn.execute("DELETE FROM app_credential_cleanup WHERE reference=?1", [old]).map_err(|e| e.to_string())?;
    }
    // A brand-new connection that never became usable is removed instead of lingering as a stray
    // "需要重新登录" entry; retrying with the same request id then starts clean.
    let fail_new = {
        let (app, request_id, reference) = (app_handle.clone(), request.request_id.clone(), reference.clone());
        move |error: String| {
        let (app, request_id, reference) = (app.clone(), request_id.clone(), reference.clone());
        async move {
            if !created_new { return error; }
            let discarded = db(&app).and_then(|db| discard_created(&db.conn, id, &request_id));
            let key = reference.clone(); let vault_app = app.clone();
            let _ = tokio::task::spawn_blocking(move || credentials::clear(&vault_app, &key)).await;
            let _ = app.emit("mcp_state_changed", ());
            match discarded { Ok(()) => error, Err(cleanup) => format!("{error}（清理未完成的连接 {id} 失败：{cleanup}）") }
        }
    }};
    if app.connection.auth == "oauth" {
        let http = match credentials::oauth_http_for(&app_handle, id).await {
            Ok(http) => http,
            Err(e) => return Err(if created_new { fail_new(e).await } else { e }),
        };
        let pending = match oauth::begin_options(&http,&app.connection.url, app.connection.client_id.as_deref().or_else(|| config.get("oauth_client_id").map(String::as_str)), &app.connection.scopes, app.connection.oauth_resource.as_deref(),app.connection.oauth_client_auth.as_deref().unwrap_or("none"),request.values.get("oauth_client_secret").filter(|_| app.fields.iter().any(|f| f.key==catalog::OAUTH_CLIENT_SECRET_FIELD && f.secret && f.visible_when.is_none())).map(String::as_str),app.connection.oauth_redirect_uri.as_deref()).await {
            Ok(pending) => pending,
            Err(e) => {
                if created_new { return Err(fail_new(e).await); }
                set_status(&app_handle, id, "auth_required", Some(&e))?; return Err(format!("连接 {id}：{e}"));
            }
        };
        let url = pending.url.clone();
        let handle = app_handle.clone();
        let generation = reference.clone();
        let login_reference = reference.clone();
        let job = tokio::spawn(async move {
            let result = async {
                let mut credential = oauth::finish_with(&http, pending).await?;
                credential.server_id = id;
                credential.headers = headers;
                let _change = CHANGE_LOCK.lock().await;
                let current: Option<String> = db(&handle)?.conn.query_row("SELECT credential_ref FROM app_connection WHERE server_id=?1", [id], |r| r.get(0)).optional().map_err(|e| e.to_string())?.flatten();
                if current.as_deref() != Some(reference.as_str()) { return Err("连接已取消或替换，丢弃迟到授权结果".into()); }
                let key = reference.clone();
                let vault_app = handle.clone();
                tokio::task::spawn_blocking(move || credentials::save(&vault_app, &key, &credential)).await.map_err(|_| "保存 OAuth 凭据任务失败")??;
                set_current_status(&handle, id, &reference, "unchecked", None)?;
                db(&handle)?.toggle_mcp_server(id, true).map_err(|e| e.to_string())?;
                Ok::<(),String>(())
            }.await;
            if let Err(e) = result { let _ = set_current_status(&handle, id, &generation, "auth_required", Some(&e)); }
            else { let _ = verify_app_connection(handle.clone(), id).await; }
            let mut jobs = LOGIN_JOBS.lock().await;
            if jobs.get(&id).is_some_and(|job| job.reference == generation) { jobs.remove(&id); }
        });
        LOGIN_JOBS.lock().await.insert(id, LoginJob { reference: login_reference, url: url.clone(), abort: job.abort_handle() });
        let _ = app_handle.emit("mcp_state_changed", ());
        Ok(ConnectResult { server_id: id, authorization_url: Some(url) })
    } else {
        if needs_credentials {
            let credential = credentials::Credential { server_id: id, endpoint: app.connection.url, headers, query, oauth: None };
            let vault_app = app_handle.clone();
            let saved = tokio::task::spawn_blocking(move || credentials::save(&vault_app, &reference, &credential)).await.map_err(|_| "保存连接凭据任务失败".to_string()).and_then(|r| r);
            if let Err(e) = saved {
                if created_new { return Err(fail_new(e).await); }
                set_status(&app_handle, id, "auth_required", Some(&e))?; return Err(e);
            }
        }
        set_status(&app_handle, id, "unchecked", None)?;
        if !enable_after_save {
            return Ok(ConnectResult { server_id: id, authorization_url: None });
        }
        db(&app_handle)?.toggle_mcp_server(id, true).map_err(|e| e.to_string())?;
        drop(_change);
        let verified = verify_app_connection(app_handle, id).await;
        if local_binding.is_some() || app.connection.transport == "managed_cli" { verified?; }
        Ok(ConnectResult { server_id: id, authorization_url: None })
    }
}

#[tauri::command]
pub async fn verify_app_connection(app_handle: tauri::AppHandle, server_id: i64) -> Result<(), String> {
    guard_form(&db(&app_handle)?.conn,server_id)?;
    let server = db(&app_handle)?.get_mcp_server(server_id).map_err(|e| e.to_string())?;
    let status_of = |app: &tauri::AppHandle| -> Result<Option<String>, String> {
        db(app)?.conn.query_row("SELECT status FROM app_connection WHERE server_id=?1", [server_id], |r| r.get(0)).optional().map_err(|e| e.to_string())
    };
    if !server.is_enabled {
        return Err(match status_of(&app_handle)?.as_deref() {
            Some("auth_required") => "连接需要重新登录，请先重新授权".into(),
            Some("disconnected") => "连接已断开，请重新连接".into(),
            Some("connecting") => "连接尚未完成授权".into(),
            _ => "连接已停用，请先启用".into(),
        });
    }
    // Writing "error" here would sync to the device that does hold the credential and mislabel it.
    let reference: Option<String> = db(&app_handle)?.conn.query_row("SELECT credential_ref FROM app_connection WHERE server_id=?1", [server_id], |r| r.get(0)).optional().map_err(|e| e.to_string())?.flatten();
    if let Some(reference) = reference {
        let vault_app = app_handle.clone();
        let stored = tokio::task::spawn_blocking(move || crate::sync::vault::stored_references(&vault_app)).await.map_err(|e| format!("读取凭据状态失败: {e}"))??;
        if !stored.contains(&reference) { return Err(format!("连接 {server_id}：{}", credentials::MISSING_ON_DEVICE)); }
    }
    let result = super::registry_api::refresh_mcp_server_capabilities(app_handle.clone(), server_id).await;
    let _change = CHANGE_LOCK.lock().await;
    // Credential/401 failures were already recorded as auth_required with their cause; keep that state.
    if let Err(e) = &result {
        if status_of(&app_handle)?.as_deref() == Some("auth_required") { return Err(format!("连接 {server_id}：{e}")); }
    }
    let current = db(&app_handle)?.get_mcp_server(server_id).map_err(|e| e.to_string())?;
    if !current.is_enabled || current.headers != server.headers || current.url != server.url || current.command != server.command {
        return Err("连接在验证期间被停用、断开或修改，已丢弃过期验证结果".into());
    }
    match result {
        Ok(_) => { set_status(&app_handle, server_id, "available", None)?; Ok(()) }
        Err(e) => { set_status(&app_handle, server_id, "error", Some(&e))?; Err(format!("连接 {server_id}：{e}")) }
    }
}

#[tauri::command]
pub async fn cancel_app_replacement(app_handle:tauri::AppHandle, server_id:i64) {
    let _change = CHANGE_LOCK.lock().await;
    replacement::cancel(server_id).await;
    let _ = app_handle.emit("mcp_state_changed", ());
}

#[tauri::command]
pub async fn disconnect_app_connection(app_handle: tauri::AppHandle, server_id: i64, revoke_remote: Option<bool>) -> Result<String, String> {
    let _change = CHANGE_LOCK.lock().await;
    disconnect_locked(app_handle,server_id,revoke_remote).await
}

pub(super) async fn disconnect_locked(app_handle:tauri::AppHandle,server_id:i64,revoke_remote:Option<bool>) -> Result<String,String> {
    replacement::cancel(server_id).await;
    if let Some(job) = LOGIN_JOBS.lock().await.remove(&server_id) { job.abort.abort(); }
    let reference: Option<String> = {
        let db = db(&app_handle)?;
        let reference: Option<Option<String>> = db.conn.query_row("SELECT credential_ref FROM app_connection WHERE server_id=?1", [server_id], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
        if reference.is_none() { return Ok("此服务器不是目录应用连接".into()); }
        db.toggle_mcp_server(server_id, false).map_err(|e| e.to_string())?;
        reference.flatten()
    };
    set_status(&app_handle, server_id, "disconnected", None)?;
    let server = db(&app_handle)?.get_mcp_server(server_id).map_err(|e|e.to_string())?;
    if server.command.as_deref().is_some_and(|cmd| cmd.starts_with(local_mcp::PREFIX)) {
        if reference.is_some() { clear_disconnected(&app_handle,server_id,reference,false).await?; }
        return Ok("已断开本机工具连接，保留已安装的技能和本地文件".into());
    }
    if server.transport_type == "managed_cli" {
        return Ok("已断开 AIPP 工具连接，CLI 的本机登录状态已保留".into());
    }
    let result = clear_disconnected(&app_handle, server_id, reference, revoke_remote.unwrap_or(true)).await;
    if let Err(error) = &result { set_status(&app_handle, server_id, "disconnected", Some(error))?; }
    result
}

async fn clear_disconnected(app_handle:&tauri::AppHandle, server_id:i64, reference:Option<String>, revoke_remote:bool) -> Result<String,String> {
    let _guard = credentials::CREDENTIAL_LOCK.lock().await;
    let mut references = {
        let db = db(app_handle)?;
        let mut stmt = db.conn.prepare("SELECT reference FROM app_credential_cleanup WHERE server_id=?1").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([server_id], |r| r.get::<_,String>(0)).map_err(|e| e.to_string())?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| e.to_string())?
    };
    if let Some(key) = reference { references.push(key); }
    let mut revoked = false;
    let http = if revoke_remote && !references.is_empty() { Some(credentials::oauth_http_for(app_handle, server_id).await?) } else { None };
    for reference in references {
        if revoke_remote {
            let key = reference.clone();
            let vault_app = app_handle.clone();
            let credential = tokio::task::spawn_blocking(move || credentials::load_optional(&vault_app, &key)).await.map_err(|_| "读取待撤销凭据任务失败")??;
            if let Some(credential) = credential {
                match oauth::revoke(http.as_ref().expect("built when revoking"), &credential).await {
                    Ok(value) => revoked |= value,
                    Err(error) => {
                        let error = format!("连接已停用，但服务商撤销未完成：{error}。可重试断开，或选择删除凭据但不撤销服务商授权；启用同步时删除会传播。");
                        return Err(error);
                    }
                }
            }
        }
        let key = reference.clone();
        let vault_app = app_handle.clone();
        let cleared = tokio::task::spawn_blocking(move || credentials::clear(&vault_app, &key)).await.map_err(|_| "删除凭据任务失败".to_string()).and_then(|r| r);
        cleared?;
        db(app_handle)?.conn.execute("DELETE FROM app_credential_cleanup WHERE reference=?1", [reference]).map_err(|e| e.to_string())?;
    }
    db(app_handle)?.conn.execute("UPDATE app_connection SET credential_ref=NULL WHERE server_id=?1", [server_id]).map_err(|e| e.to_string())?;
    Ok(if revoked { "已断开连接、撤销服务商令牌并删除凭据；启用同步时会同步删除" } else { "已断开并删除凭据；启用同步时会同步删除，服务商侧授权尚未撤销" }.into())
}

/// Delete the rows a failed create inserted, unless another request already took over the instance.
pub(crate) fn discard_created(conn: &Connection, id: i64, request_id: &str) -> Result<(), String> {
    let transaction = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let owned: bool = transaction.query_row("SELECT EXISTS(SELECT 1 FROM app_connection WHERE server_id=?1 AND request_id=?2)", params![id, request_id], |r| r.get(0)).map_err(|e| e.to_string())?;
    if !owned { return Ok(()); }
    transaction.execute("DELETE FROM app_connection WHERE server_id=?1", [id]).map_err(|e| e.to_string())?;
    transaction.execute("DELETE FROM mcp_server WHERE id=?1", [id]).map_err(|e| e.to_string())?;
    transaction.commit().map_err(|e| e.to_string())
}

pub fn guard_update(app: &tauri::AppHandle, id: i64, request: &super::registry_api::MCPServerRequest) -> Result<(), String> {
    let db = db(app)?;
    let managed: bool = db.conn.query_row("SELECT EXISTS(SELECT 1 FROM app_connection WHERE server_id=?1)", [id], |r| r.get(0)).map_err(|e| e.to_string())?;
    if managed {
        let old = db.get_mcp_server(id).map_err(|e| e.to_string())?;
        if old.url != request.url || old.headers != request.headers || request.transport_type != old.transport_type || request.command != old.command || request.environment_variables != old.environment_variables || request.is_builtin == Some(true) {
            return Err("目录应用的认证和服务地址由连接管理维护，请从应用详情重新配置".into());
        }
        if request.is_enabled { guard_enable(app, id)?; }
    }
    Ok(())
}

pub(super) fn guard_form(conn:&Connection, id:i64) -> Result<(),String> {
    let raw:Option<String>=conn.query_row("SELECT definition FROM app_connection WHERE server_id=?1",[id],|r|r.get(0)).optional().map_err(|e|e.to_string())?;
    if let Some(raw)=raw {
        let value:serde_json::Value=serde_json::from_str(&raw).map_err(|_|"应用连接描述损坏")?;
        if !value["form"].is_null() {
            let app:AppDefinition=serde_json::from_str(&raw).map_err(|_|"连接表单不受支持，请升级 AIPP")?;
            catalog::validate_app(&app)?;
        }
    }
    Ok(())
}

pub fn guard_enable(app: &tauri::AppHandle, id: i64) -> Result<(), String> {
    guard_form(&db(app)?.conn,id)?;
    let status: Option<String> = db(app)?.conn.query_row("SELECT status FROM app_connection WHERE server_id=?1", [id], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
    if status.as_deref().is_some_and(|s| ["disconnected", "auth_required", "connecting"].contains(&s)) {
        return Err("连接尚未完成授权或已断开，请从应用详情重新连接".into());
    }
    Ok(())
}

#[derive(Serialize)]
pub struct AssistantAccess { pub id: i64, pub name: String, pub enabled: bool }

#[tauri::command]
pub fn get_app_assistant_access(app_handle: tauri::AppHandle, server_id: i64) -> Result<Vec<AssistantAccess>, String> {
    db(&app_handle)?.get_mcp_server(server_id).map_err(|e| e.to_string())?;
    let assistants = crate::db::assistant_db::AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let mut stmt = assistants.conn.prepare("SELECT a.id,a.name,COALESCE(c.is_enabled,0) FROM assistant a LEFT JOIN assistant_mcp_config c ON c.assistant_id=a.id AND c.mcp_server_id=?1").map_err(|e| e.to_string())?;
    let rows = stmt.query_map([server_id], |r| Ok(AssistantAccess { id: r.get(0)?, name: r.get(1)?, enabled: r.get(2)? })).map_err(|e| e.to_string())?;
    let mut access = rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| e.to_string())?;
    crate::sync::butler_order::order_assistants(&app_handle, &mut access, |a| a.id);
    Ok(access)
}

#[cfg(test)]
mod apps_tests;
