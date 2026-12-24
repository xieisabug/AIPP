//! Rewrite current remote objects on a trusted desktop. No plaintext or key is
//! sent to the staging API. A verified page advances only its own job.
use super::*;

static RUNNING: Mutex<Option<CancellationToken>> = Mutex::const_new(None);
static PREVIEW: Mutex<Option<(String, String, Cipher)>> = Mutex::const_new(None);

#[derive(Serialize)]
pub struct Preview {
    account: String,
    key: String,
    count: i64,
    devices: i64,
    resume: bool,
}

fn config(window: &tauri::WebviewWindow) -> Result<(), String> {
    if window.label() != "config" {
        return Err("请在设置窗口管理空间密钥".into());
    }
    Ok(())
}

async fn current(app: &AppHandle) -> Result<(SyncSettings, Info), String> {
    let mut s = load_settings(app)?;
    if s.mode != SyncMode::SelfHosted {
        return Err("请先连接同步服务".into());
    }
    refresh(app, &mut s).await?;
    let info = describe(&s.server_url, s.token.as_deref().ok_or("请重新登录")?).await?;
    let scope = remote_scope(&s.server_url, &info.account_id);
    if get_sync_meta(&open_sync_db(app)?, "remote_account_scope")?.as_deref()
        != Some(scope.as_str())
    {
        return Err("请先完成一次同步，核对目标账号".into());
    }
    if s.cipher.as_ref().map(Cipher::generation) != info.generation.as_deref()
        || s.cipher.as_ref().map(Cipher::proof) != info.proof
    {
        return Err("空间已经变更，请通过连接入口导入最新密钥".into());
    }
    Ok((s, info))
}

#[tauri::command]
pub async fn prepare_space_transition(
    window: tauri::WebviewWindow,
    app_handle: AppHandle,
) -> Result<Preview, String> {
    config(&window)?;
    let (s, info) = current(&app_handle).await?;
    let stats: JsonValue = response(
        sync_http_client()?
            .get(format!("{}/v1/space/transition", s.server_url))
            .bearer_auth(s.token.as_deref().ok_or("缺少登录凭据")?),
    )
    .await?;
    let resume = stats["generation"].as_str();
    let key = if let Some(generation) = resume {
        let draft = target(&s, &info, generation);
        draft.cipher().map_err(|_| "空间正在其他设备上处理，请从原设备继续或等待 15 分钟后再试")?
    } else {
        Cipher::generate(&Uuid::new_v4().to_string())
    };
    let preview = Preview {
        account: info.email.clone().unwrap_or_else(|| info.account_id.clone()),
        key: key.export(),
        count: stats["objects"].as_i64().ok_or("服务端版本不兼容")?,
        devices: stats["devices"].as_i64().unwrap_or(0),
        resume: resume.is_some(),
    };
    *PREVIEW.lock().await = Some((s.server_url, info.account_id, key));
    Ok(preview)
}

fn target(s: &SyncSettings, info: &Info, generation: &str) -> Binding {
    Binding {
        url: s.server_url.clone(),
        account: info.account_id.clone(),
        generation: generation.into(),
        email: info.email.clone(),
        slot: format!(
            "migration-{}",
            hex::encode(Sha256::digest(
                format!("{}\n{}\n{}", s.server_url, info.account_id, generation).as_bytes()
            ))
        ),
    }
}

fn rewrap(
    change: &mut PullChange,
    old: Option<&secrets::SecretKey>,
    new: &secrets::SecretKey,
) -> Result<(), String> {
    if change.operation == "delete" {
        return Ok(());
    }
    let payload = change.payload.as_mut().ok_or("快照缺少内容")?;
    let fields = &mut payload["fields"];
    if change.object_type == "system.feature_config"
        && fields["feature_code"] == secrets::KEY_CHECK_FEATURE
        && fields["key"] == secrets::KEY_CHECK_KEY
    {
        let record: secrets::KeyCheckRecord =
            serde_json::from_str(fields["value"].as_str().ok_or("旧口令校验记录缺失")?)
                .map_err(|_| "旧口令校验记录无效")?;
        if !old.is_some_and(|key| key.record == record) {
            return Err("请先解锁原同步口令并完成同步".into());
        }
        fields["value"] = json!(serde_json::to_string(&new.record).map_err(|e| e.to_string())?);
        return Ok(());
    }
    let (id, name) = match change.object_type.as_str() {
        secrets::OBJECT_TYPE => {
            (change.object_id.clone(), fields["name"].as_str().ok_or("缺少凭据名称")?.to_owned())
        }
        vault::OBJECT_TYPE => (
            change.object_id.clone(),
            format!("vault:{}", fields["reference"].as_str().ok_or("缺少连接引用")?),
        ),
        personal_vault::OBJECT_TYPE => (
            format!("pvault:{}", fields["uuid"].as_str().ok_or("缺少保险箱标识")?),
            "secret".into(),
        ),
        _ => return Ok(()),
    };
    let raw = secrets::open(old.ok_or("请先解锁旧凭据")?, &id, &name, &fields["value"])
        .map_err(|_| "存在无法用原密钥解锁的凭据，未切换空间")?;
    fields["value"] = secrets::seal(new, &id, &name, &raw)?;
    Ok(())
}

fn convert(
    changes: &mut [PullChange],
    old: Option<&Cipher>,
    next: &Cipher,
    before: Option<&secrets::SecretKey>,
    after: &secrets::SecretKey,
) -> Result<Vec<JsonValue>, String> {
    let compressed: HashSet<_> = changes.iter().filter(|row| {
        old.is_some() && row.payload.as_ref().is_some_and(|p| p["fields"]["codec"] == "zlib1")
    }).map(|row| row.seq).collect();
    if let Some(cipher) = old {
        cipher.restore_pull(changes)?;
    }
    let mut rows = Vec::new();
    for row in changes {
        if row.version < 1 || (row.operation == "delete") != row.deleted_at.is_some() {
            return Err("源数据的版本或删除状态无效".into());
        }
        rewrap(row, before, after)?;
        row.event_id = Uuid::new_v4().to_string();
        let event = PushEvent {
            event_id: row.event_id.clone(),
            object_type: row.object_type.clone(),
            object_id: row.object_id.clone(),
            operation: row.operation.clone(),
            base_version: Some(row.version - 1),
            local_version: row.version,
            payload: row.payload.clone(),
            created_at: row.created_at.clone(),
            client_schema_version: 2,
            object_schema_version: 1,
        };
        let wire = next.seal_with_codec(&event, compressed.contains(&row.seq))?;
        rows.push(json!({"seq":row.seq,"event":wire}));
    }
    Ok(rows)
}

fn verify(
    expected: &[PullChange],
    mut saved: Vec<PullChange>,
    cipher: &Cipher,
) -> Result<(), String> {
    cipher.restore_pull(&mut saved)?;
    if expected.len() != saved.len()
        || expected.iter().zip(&saved).any(|(a, b)| {
            a.seq != b.seq
                || a.event_id != b.event_id
                || a.version != b.version
                || a.object_id != b.object_id
                || a.object_type != b.object_type
                || a.operation != b.operation
                || a.payload != b.payload
                || a.deleted_at != b.deleted_at
        })
    {
        return Err("回读核对未通过，未切换空间".into());
    }
    Ok(())
}

async fn send(
    app: &AppHandle,
    s: &mut SyncSettings,
    job: &JsonValue,
    op: &str,
    extra: JsonValue,
) -> Result<JsonValue, String> {
    refresh(app, s).await?;
    let mut body = job.clone();
    body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    response(
        sync_http_client()?
            .post(format!("{}/v1/space/transition/{op}", s.server_url))
            .timeout(Duration::from_secs(180))
            .bearer_auth(s.token.as_deref().ok_or("需要登录")?)
            .json(&body),
    )
    .await
}

#[tauri::command]
pub async fn cancel_space_transition(window: tauri::WebviewWindow) -> Result<(), String> {
    config(&window)?;
    if let Some(cancel) = RUNNING.lock().await.as_ref() {
        cancel.cancel();
    }
    Ok(())
}

#[tauri::command]
pub async fn perform_space_transition(
    window: tauri::WebviewWindow,
    app_handle: AppHandle,
    feature_state: State<'_, crate::FeatureConfigState>,
    code: String,
    confirmed: bool,
) -> Result<(), String> {
    config(&window)?;
    if !confirmed {
        return Err("请先保存并确认新密钥".into());
    }
    let cancel = CancellationToken::new();
    {
        let mut active = RUNNING.lock().await;
        if active.is_some() {
            return Err("已有任务进行中".into());
        }
        *active = Some(cancel.clone());
    }
    let result = execute(&app_handle, feature_state, code, cancel).await;
    *RUNNING.lock().await = None;
    result
}

async fn execute(
    app: &AppHandle,
    feature: State<'_, crate::FeatureConfigState>,
    code: String,
    cancel: CancellationToken,
) -> Result<(), String> {
    let (url, account, cipher) = PREVIEW.lock().await.clone().ok_or("请重新准备密钥")?;
    let (mut settings, info) = current(app).await?;
    if account != info.account_id || url != settings.server_url {
        return Err("目标已变化，请重新准备".into());
    }
    let next = target(&settings, &info, cipher.generation());
    let job = json!({"account":account,"source":info.generation,"generation":cipher.generation(),"proof":cipher.proof()});
    let copy = cipher.clone();
    let new_key = tauri::async_runtime::spawn_blocking(move || copy.vault_key())
        .await
        .map_err(|e| e.to_string())??;
    let switch = begin_sync_server_switch(app.clone()).await?;
    let mut started = false;
    let result: Result<(), String> = async {
        let status = sync_status(app).await?;
        if status.pending_outbox_count
            + status.pushing_outbox_count
            + status.failed_outbox_count
            + status.dead_letter_count
            + status.secret_pending_count
            != 0
            || status.needs_reset
        {
            return Err("本机还有未处理的变更，请先完成同步".into());
        }
        let old = load_secret_state(app)?;
        if !matches!(old, secrets::SecretState::Ready(_) | secrets::SecretState::NotConfigured) {
            return Err("请先解锁旧凭据".into());
        }
        let _ = app.emit("sync-transition-progress", json!({"phase":"正在备份本机数据库"}));
        let local = app.clone();
        tauri::async_runtime::spawn_blocking(move || backup(&local))
            .await
            .map_err(|e| e.to_string())??;
        next.store("space", &cipher.export())?;
        let first = send(
            app,
            &mut settings,
            &job,
            "start",
            json!({"code":code,"cursor":status.server_cursor}),
        )
        .await?;
        started = true;
        let total = first["total"].as_i64().ok_or("服务端未返回快照数")?;
        let mut done = first["done"].as_i64().ok_or("服务端未返回进度")?;
        while done < total {
            if cancel.is_cancelled() {
                return Err("已取消，原空间可继续使用".into());
            }
            let _ = app.emit(
                "sync-transition-progress",
                json!({"phase":"本机加密并回读校验","done":done,"total":total}),
            );
            let mut page = send(app, &mut settings, &job, "page", json!({})).await?;
            let mut changes: Vec<PullChange> =
                serde_json::from_value(page["changes"].take()).map_err(|_| "源快照格式无效")?;
            if changes.is_empty() {
                return Err("源快照数量不一致".into());
            }
            let rows = convert(
                &mut changes,
                settings.cipher.as_ref(),
                &cipher,
                old.ready_key(),
                &new_key,
            )?;
            let mut staged = send(app, &mut settings, &job, "stage", json!({"rows":rows})).await?;
            let saved =
                serde_json::from_value(staged["changes"].take()).map_err(|_| "回读密文失败")?;
            verify(&changes, saved, &cipher)?;
            let verified =
                send(app, &mut settings, &job, "verify", json!({"receipt":staged["receipt"]}))
                    .await?;
            let count = verified["done"].as_i64().ok_or("校验进度无效")?;
            if count != done + changes.len() as i64 {
                return Err("校验进度不一致".into());
            }
            done = count;
        }
        if cancel.is_cancelled() {
            return Err("已取消，未切换空间".into());
        }
        let _ =
            app.emit("sync-transition-progress", json!({"phase":"正在切换密钥，请勿关闭 AIPP"}));
        if let Some(old) = binding(app)? {
            if old.email.is_some() {
                let session = old.entry("session")?.get_password().map_err(|_| "请重新登录")?;
                next.store("session", &session)?;
            }
        }
        send(app, &mut settings, &job, "commit", json!({})).await?;
        let candidate = Candidate {
            url,
            account,
            token: settings.token.clone().ok_or("请重新登录")?,
            mode: "migration".into(),
            remote_key: None,
            key_known: true,
            credentials_only: false,
            encrypted: Some((next, new_key)),
        };
        {
            let state = app.state::<SyncState>();
            let mut slot = state.switch_session.lock().await;
            slot.as_mut()
                .filter(|s| s.id == switch.id)
                .ok_or("请重新连接并导入新密钥")?
                .candidate = Some(candidate);
        }
        commit_sync_server_switch(app.clone(), feature, switch.id.clone(), None)
            .await
            .map_err(|e| format!("服务端已切换，请重新连接并导入刚保存的新密钥。{e}"))?;
        *PREVIEW.lock().await = None;
        Ok(())
    }
    .await;
    if result.is_err() {
        if started && cancel.is_cancelled() {
            let _ = send(app, &mut settings, &job, "abort", json!({})).await;
        }
        let _ = cancel_sync_server_switch(app.clone(), switch.id).await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_credentials_rekey_and_readback() {
        let key = Cipher::generate("next");
        let old = secrets::random_local_key();
        let new = secrets::random_local_key();
        for (kind, id, name, mut fields) in [
            (secrets::OBJECT_TYPE, "item", "api_key", json!({"name":"api_key"})),
            (vault::OBJECT_TYPE, "item", "vault:abc", json!({"reference":"abc"})),
            (personal_vault::OBJECT_TYPE, "pvault:abc", "secret", json!({"uuid":"abc"})),
        ] {
            fields["value"] = secrets::seal(&old, id, name, "fixture").unwrap();
            let mut rows = vec![PullChange {
                seq: 78,
                event_id: "source".into(),
                device_id: "d".into(),
                object_type: kind.into(),
                object_id: "item".into(),
                operation: "upsert".into(),
                version: 5,
                payload: Some(json!({"fields":fields,"refs":{}})),
                deleted_at: None,
                created_at: "2026-01-01T00:00:00Z".into(),
            }];
            let wire = convert(&mut rows, None, &key, Some(&old), &new).unwrap();
            let envelope = &rows[0].payload.as_ref().unwrap()["fields"]["value"];
            assert_eq!(secrets::open(&new, id, name, envelope).unwrap(), "fixture");
            assert!(secrets::open(&old, id, name, envelope).is_err());
            let mut saved = rows.clone();
            saved[0].object_type = "sealed.v1".into();
            saved[0].object_id = wire[0]["event"]["object_id"].as_str().unwrap().into();
            saved[0].payload = Some(wire[0]["event"]["payload"].clone());
            verify(&rows, saved.clone(), &key).unwrap();
            saved[0].seq += 1;
            assert!(verify(&rows, saved, &key).is_err());
        }
    }
}
