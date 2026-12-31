//! Stage HTTP reconfiguration without changing the working connection during login/discovery.
use super::*;
use crate::db::mcp_db::MCPServer;
use crate::mcp::registry_api;

struct Pending {
    generation: String,
    login: Option<LoginJob>,
    failure: Option<String>,
}

static PENDING: LazyLock<Mutex<HashMap<i64, Pending>>> = LazyLock::new(Default::default);

pub(super) async fn pending() -> HashMap<i64, String> {
    PENDING
        .lock()
        .await
        .iter()
        .filter_map(|(&id, p)| {
            if p.login.is_some() {
                Some((id, "pending".into()))
            } else {
                p.failure.clone().map(|message| (id, message))
            }
        })
        .collect()
}

pub(super) async fn url(id: i64) -> Option<String> {
    PENDING.lock().await.get(&id)?.login.as_ref().map(|j| j.url.clone())
}

pub(super) async fn cancel(id: i64) {
    if let Some(job) = PENDING.lock().await.remove(&id).and_then(|p| p.login) {
        job.abort.abort();
    }
}

#[derive(PartialEq)]
struct Snapshot {
    request: String,
    status: String,
    reference: Option<String>,
    config: String,
    definition: String,
    label: String,
}

fn snapshot(conn: &Connection, id: i64) -> Result<Snapshot, String> {
    conn.query_row(
        "SELECT request_id,status,credential_ref,config,definition,label FROM app_connection WHERE server_id=?1",
        [id],
        |r| {
            Ok(Snapshot {
                request: r.get(0)?,
                status: r.get(1)?,
                reference: r.get(2)?,
                config: r.get(3)?,
                definition: r.get(4)?,
                label: r.get(5)?,
            })
        },
    )
    .map_err(|_| "原连接已不存在".into())
}

struct Candidate {
    server: MCPServer,
    command: Option<String>,
    before: Snapshot,
    request: ConnectRequest,
    app: AppDefinition,
    config: HashMap<String, String>,
    credential: credentials::Credential,
    reference: Option<String>,
}

pub(super) async fn local(
    handle: tauri::AppHandle,
    request: ConnectRequest,
    app: AppDefinition,
    config: HashMap<String, String>,
    credential: credentials::Credential,
    needs_credentials: bool,
    command: String,
    tools: registry_api::Discovery,
) -> Result<ConnectResult, String> {
    let id = credential.server_id;
    let server = db(&handle)?.get_mcp_server(id).map_err(|e| e.to_string())?;
    let before = snapshot(&db(&handle)?.conn, id)?;
    let candidate = Candidate {
        server,
        before,
        request,
        app,
        config,
        credential,
        command: Some(command),
        reference: needs_credentials.then(|| uuid::Uuid::new_v4().to_string()),
    };
    candidate.save(&handle, tools).await?;
    let _ = handle.emit("mcp_state_changed", ());
    Ok(ConnectResult { server_id: id, authorization_url: None })
}

pub(super) async fn start(
    handle: tauri::AppHandle,
    request: ConnectRequest,
    app: AppDefinition,
    config: HashMap<String, String>,
    credential: credentials::Credential,
    needs_credentials: bool,
    guard: tokio::sync::MutexGuard<'_, ()>,
) -> Result<ConnectResult, String> {
    let id = credential.server_id;
    let server = db(&handle)?.get_mcp_server(id).map_err(|e| e.to_string())?;
    let before = snapshot(&db(&handle)?.conn, id)?;
    if request.previous_request_id.as_ref().is_some_and(|r| r != &before.request) {
        return Err("连接已发生变化，请重新打开详情".into());
    }
    // A previous app session may have exited while the browser was open.
    if server.transport_type != "http"
        || (before.status == "connecting" && LOGIN_JOBS.lock().await.contains_key(&id))
    {
        return Err("原连接正在授权或连接方式已变化，请重新打开详情".into());
    }
    let generation = request.request_id.clone();
    if let Some(p) = PENDING.lock().await.get(&id) {
        if p.generation == generation && p.failure.is_none() {
            let login = p.login.as_ref().ok_or("正在验证此连接，请稍候")?;
            return Ok(ConnectResult { server_id: id, authorization_url: Some(login.url.clone()) });
        }
    }
    cancel(id).await;
    PENDING.lock().await.insert(id, Pending { generation: generation.clone(), login: None, failure: None });
    drop(guard);
    let mut candidate = Candidate {
        command: None,
        server,
        before,
        request,
        app,
        config,
        credential,
        reference: needs_credentials.then(|| uuid::Uuid::new_v4().to_string()),
    };
    let result = async {
        let recipe = &candidate.app.connection;
        if recipe.auth != "oauth" {
            candidate.verify(&handle).await?;
            return Ok(None);
        }
        let http = credentials::oauth_http_for(&handle, id).await?;
        let secret = candidate.request.values.get(catalog::OAUTH_CLIENT_SECRET_FIELD).filter(|_| {
            candidate
                .app
                .fields
                .iter()
                .any(|f| f.key == catalog::OAUTH_CLIENT_SECRET_FIELD && f.secret && f.visible_when.is_none())
        });
        let login = oauth::begin_options(
            &http,
            &recipe.url,
            recipe.client_id.as_ref().or_else(|| candidate.config.get("oauth_client_id")).map(String::as_str),
            &recipe.scopes,
            recipe.oauth_resource.as_deref(),
            recipe.oauth_client_auth.as_deref().unwrap_or("none"),
            secret.map(String::as_str),
            recipe.oauth_redirect_uri.as_deref(),
        )
        .await?;
        let mut jobs = PENDING.lock().await;
        let slot = jobs.get_mut(&id).filter(|p| p.generation == generation).ok_or("重配已取消")?;
        let url = login.url.clone();
        let app_handle = handle.clone();
        let token = generation.clone();
        let job = tokio::spawn(async move {
            let result = async {
                let finished = oauth::finish_with(&http, login).await?;
                candidate.credential.oauth = finished.oauth;
                candidate.verify(&app_handle).await
            }
            .await;
            let mut jobs = PENDING.lock().await;
            if let Some(slot) = jobs.get_mut(&id).filter(|p| p.generation == token) {
                slot.login = None;
                if let Err(reason) = result {
                    slot.failure = Some(reason);
                } else {
                    jobs.remove(&id);
                }
            }
            let _ = app_handle.emit("mcp_state_changed", ());
        });
        slot.login = Some(LoginJob { reference: generation.clone(), url: url.clone(), abort: job.abort_handle() });
        Ok::<_, String>(Some(url))
    }
    .await;
    if !matches!(result, Ok(Some(_))) {
        let mut jobs = PENDING.lock().await;
        if jobs.get(&id).is_some_and(|p| p.generation == generation) {
            jobs.remove(&id);
        }
    }
    let _ = handle.emit("mcp_state_changed", ());
    Ok(ConnectResult { server_id: id, authorization_url: result? })
}

impl Candidate {
    async fn verify(self, handle: &tauri::AppHandle) -> Result<(), String> {
        let mut probe = self.server.clone();
        // Never let an HTTP 401 on the candidate mark the original as auth_required.
        probe.id = -1;
        probe.headers = None;
        probe.url = Some(self.app.connection.url.clone());
        let mut bindings = credentials::HttpBindings {
            headers: self.credential.headers.clone(),
            query: self.credential.query.clone(),
        };
        if self.app.connection.auth == "oauth" {
            let oauth = self.credential.oauth.as_ref().ok_or("授权没有返回凭据")?;
            bindings.headers.insert("authorization".into(), format!("Bearer {}", oauth.access_token));
        }
        let discovery = registry_api::get_http_capabilities(
            handle.clone(),
            probe,
            Some((bindings, self.app.secret_headers())),
        )
        .await?;
        let _change = CHANGE_LOCK.lock().await;
        let id = self.server.id;
        if !PENDING.lock().await.get(&id).is_some_and(|p| p.generation == self.request.request_id) {
            return Err("重配已取消或已被替换".into());
        }
        self.save(handle, discovery).await
    }

    async fn save(self, handle: &tauri::AppHandle, discovery: registry_api::Discovery) -> Result<(), String> {
        let id = self.server.id;
        let _credentials = credentials::CREDENTIAL_LOCK.lock().await;
        let owner = handle.clone();
        tokio::task::spawn_blocking(move || self.commit(&owner, discovery))
            .await
            .map_err(|_| "保存重配结果失败")??;
        crate::sync::schedule_sync_after_local_change(handle);
        crate::mcp::summarizer::trigger_mcp_catalog_summary_generation(handle.clone(), id);
        Ok(())
    }

    fn commit(&self, handle: &tauri::AppHandle, discovery: registry_api::Discovery) -> Result<(), String> {
        let db = db(handle)?;
        let old = self.before.reference.as_deref();
        let previous: AppDefinition =
            serde_json::from_str(&self.before.definition).map_err(|_| "已保存的应用描述损坏")?;
        let changed = self.server.url.as_ref() != Some(&self.app.connection.url)
            || previous.connection.auth != self.app.connection.auth
            || previous.connection.local_mcp.as_ref().map(|m| &m.package)
                != self.app.connection.local_mcp.as_ref().map(|m| &m.package)
            || previous.form.as_ref().map(|f| f.method.as_str()).unwrap_or_default()
                != self.app.form.as_ref().map(|f| f.method.as_str()).unwrap_or_default()
            || serde_json::from_str::<HashMap<String, String>>(&self.before.config).ok().as_ref()
                != Some(&self.config)
            || match (old, &self.reference) {
                (None, None) => false,
                (Some(key), Some(_)) if self.credential.oauth.is_none() => {
                    credentials::load(handle, key).map_or(true, |c| {
                        c.oauth.is_some()
                            || c.headers != self.credential.headers
                            || c.query != self.credential.query
                    })
                }
                _ => true,
            };
        if let Some(key) = &self.reference {
            credentials::save(handle, key, &self.credential)?;
        }
        let saved = registry_api::persist_candidate(
            &db,
            &self.server,
            &self.server.transport_type,
            discovery,
            None,
            |conn| self.replace(conn, changed),
        );
        if let Err(e) = saved {
            if let Some(key) = &self.reference {
                let _ = credentials::clear(handle, key);
            }
            return Err(e);
        }
        if let Some(key) = old {
            if credentials::clear(handle, key).is_ok() {
                let _ = db.conn.execute("DELETE FROM app_credential_cleanup WHERE reference=?1", [key]);
            }
        }
        if let Err(e) = db.rebuild_dynamic_mcp_catalog_force() {
            tracing::warn!("刷新应用工具索引失败：{e}");
        }
        Ok(())
    }

    fn replace(&self, conn: &Connection, changed: bool) -> Result<(), String> {
        let id = self.server.id;
        if snapshot(conn, id)? != self.before {
            return Err("连接在验证期间已变化，请重新打开详情".into());
        }
        let headers = self
            .reference
            .as_ref()
            .map(|r| serde_json::json!({credentials::REFERENCE_HEADER:r}).to_string())
            .unwrap_or_else(|| "{}".into());
        let enabled = self.server.is_enabled
            || matches!(self.before.status.as_str(), "auth_required" | "disconnected" | "connecting");
        let label = self.request.label.trim();
        let name = format!("{label} · {}", &self.request.request_id[..8]);
        if changed {
            reset_permissions(conn, id)?;
        }
        conn.execute("UPDATE mcp_server SET headers=?2,is_enabled=?3,name=?4,url=?5,command=COALESCE(?6,command) WHERE id=?1",
            params![id,headers,enabled,name,self.app.connection.url,self.command]).map_err(|e|e.to_string())?;
        conn.execute(
            "UPDATE app_connection SET request_id=?2,definition=?3,label=?4,config=?5,credential_ref=?6,
            status='available',error=NULL,verified_session=?7 WHERE server_id=?1",
            params![
                id,
                self.request.request_id,
                serde_json::to_string(&self.app).map_err(|e| e.to_string())?,
                label,
                serde_json::to_string(&self.config).map_err(|e| e.to_string())?,
                self.reference,
                SESSION.as_str()
            ],
        )
        .map_err(|e| e.to_string())?;
        if let Some(old) = &self.before.reference {
            conn.execute(
                "INSERT OR IGNORE INTO app_credential_cleanup(reference,server_id) VALUES(?1,?2)",
                params![old, id],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// Called only inside the cross-database capability transaction, which attaches assistant.db.
fn reset_permissions(conn: &Connection, id: i64) -> Result<(), String> {
    for sql in [
        "DELETE FROM tool_grant WHERE server=?1",
        "UPDATE mcp_server_tool SET is_auto_run=0 WHERE server_id=?1",
        "UPDATE assistant_mcp_config SET is_enabled=0 WHERE mcp_server_id=?1",
        "UPDATE assistant_mcp_tool_config SET is_auto_run=0 WHERE mcp_tool_id IN (SELECT id FROM mcp_server_tool WHERE server_id=?1)",
    ] {
        conn.execute(sql,[id]).map_err(|e|format!("重置旧连接授权失败：{e}"))?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "replacement_tests.rs"]
mod tests;
