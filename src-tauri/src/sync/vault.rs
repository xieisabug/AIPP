//! Local encrypted credentials. The OS store holds only the active encryption key.
use super::*;
use std::sync::{LazyLock, Mutex as StdMutex};

pub(crate) static LOCK: LazyLock<StdMutex<()>> = LazyLock::new(|| StdMutex::new(()));
pub(super) const OBJECT_TYPE: &str = "mcp.vault_secret";
pub(super) const CONNECTION_TYPE: &str = "mcp.app_connection";
const SERVICE: &str = "com.aipp.vault.keys";

pub(crate) fn init(db: &Connection) -> Result<(), String> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS credential_vault (
        id INTEGER PRIMARY KEY, reference TEXT NOT NULL UNIQUE, server_id INTEGER NOT NULL,
        value TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS credential_vault_key (
        id INTEGER PRIMARY KEY CHECK(id=1), slot TEXT NOT NULL, record TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS credential_vault_retired_key(slot TEXT PRIMARY KEY, retain INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS credential_vault_legacy_cleanup(reference TEXT PRIMARY KEY);")
        .map_err(|e| format!("初始化凭据库失败: {e}"))
}

pub(super) trait KeyStore {
    fn read(&self, slot: &str) -> Result<Option<String>, String>;
    fn write(&self, slot: &str, value: &str) -> Result<(), String>;
    fn remove(&self, slot: &str) -> Result<(), String>;
}
#[derive(Default)]
struct KeyCache {
    entries: HashMap<String, String>,
    blocked_error: Option<String>,
}
static KEY_CACHE: LazyLock<StdMutex<KeyCache>> = LazyLock::new(|| StdMutex::new(KeyCache::default()));

/// Clear a cached OS key-store denial/lock error so the next user-initiated action may retry.
pub(crate) fn clear_blocked() {
    if let Ok(mut cache) = KEY_CACHE.try_lock() {
        cache.blocked_error = None;
    }
}

struct CachedKeyStore<'a, S: KeyStore> {
    inner: &'a S,
    cache: &'a StdMutex<KeyCache>,
}
impl<S: KeyStore> KeyStore for CachedKeyStore<'_, S> {
    fn read(&self, slot: &str) -> Result<Option<String>, String> {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(value) = cache.entries.get(slot) {
            return Ok(Some(value.clone()));
        }
        if let Some(error) = &cache.blocked_error {
            return Err(error.clone());
        }
        match self.inner.read(slot) {
            Ok(Some(value)) => {
                cache.entries.insert(slot.to_owned(), value.clone());
                Ok(Some(value))
            }
            Ok(None) => Ok(None),
            Err(error) => {
                cache.blocked_error = Some(error.clone());
                Err(error)
            }
        }
    }
    fn write(&self, slot: &str, value: &str) -> Result<(), String> {
        self.inner.write(slot, value)?;
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.entries.insert(slot.to_owned(), value.to_owned());
        cache.blocked_error = None;
        Ok(())
    }
    fn remove(&self, slot: &str) -> Result<(), String> {
        self.inner.remove(slot)?;
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.entries.remove(slot);
        Ok(())
    }
}

struct RawSystemKeys;
struct PreparedKey<'a, S: KeyStore> { store: &'a S, slot: String, committed: bool }
impl<S: KeyStore> Drop for PreparedKey<'_, S> {
    fn drop(&mut self) {
        if !self.committed {
            if let Err(error) = self.store.remove(&self.slot) { warn!(%error,"Failed to clean unused prepared Vault key"); }
        }
    }
}
impl KeyStore for RawSystemKeys {
    fn read(&self, slot: &str) -> Result<Option<String>, String> {
        match keyring::Entry::new(SERVICE, slot).map_err(|e| format!("打开凭据库密钥失败: {e}"))?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(format!("读取凭据库密钥失败，请解锁系统安全存储: {e}")),
        }
    }
    fn write(&self, slot: &str, value: &str) -> Result<(), String> {
        keyring::Entry::new(SERVICE, slot).map_err(|e| format!("打开凭据库密钥失败: {e}"))?
            .set_password(value).map_err(|e| format!("保存凭据库密钥失败: {e}"))?;
        if self.read(slot)?.as_deref() != Some(value) { return Err("凭据库密钥写入校验失败".into()); }
        Ok(())
    }
    fn remove(&self, slot: &str) -> Result<(),String> {
        match keyring::Entry::new(SERVICE,slot).map_err(|e| e.to_string())?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(format!("清理旧凭据库密钥失败: {e}")),
        }
    }
}
fn system_keys() -> CachedKeyStore<'static, RawSystemKeys> {
    static RAW: RawSystemKeys = RawSystemKeys;
    CachedKeyStore { inner: &RAW, cache: &KEY_CACHE }
}

fn cleanup_keys(db: &Connection, store: &impl KeyStore) -> Result<(),String> {
    let slots = db.prepare("SELECT slot FROM credential_vault_retired_key WHERE retain=0 AND slot NOT IN (SELECT slot FROM credential_vault_key)")
        .map_err(|e| e.to_string())?.query_map([],|r|r.get::<_,String>(0)).map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>().map_err(|e| e.to_string())?;
    for slot in slots {
        match store.remove(&slot) {
            Ok(()) => { db.execute("DELETE FROM credential_vault_retired_key WHERE slot=?1",[slot]).map_err(|e| e.to_string())?; }
            Err(error) => warn!(%error,"Vault retired key cleanup deferred"),
        }
    }
    Ok(())
}

pub(super) fn active(db: &Connection, store: &impl KeyStore) -> Result<Option<secrets::SecretKey>, String> {
    init(db)?;
    let entry: Option<(String, String)> = db.query_row("SELECT slot,record FROM credential_vault_key WHERE id=1", [],
        |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(|e| e.to_string())?;
    let Some((slot, record)) = entry else { return Ok(None) };
    let raw = store.read(&slot)?.ok_or("凭据库加密密钥缺失；不会生成新密钥覆盖已有凭据")?;
    let key = secrets::decode_key(&raw)?;
    if serde_json::to_string(&key.record).map_err(|e| e.to_string())? != record {
        return Err("凭据库密钥与数据库版本不匹配".into());
    }
    Ok(Some(key))
}

/// Publish a prepared key only in the transaction that re-encrypts all records.
/// Old keys are retired in the same transaction and removed only after commit.
pub(super) fn switch(db: &Connection, store: &impl KeyStore, old: Option<&secrets::SecretKey>, new: &secrets::SecretKey) -> Result<(), String> {
    switch_key(db, store, old, new, true)
}

fn switch_key(db: &Connection, store: &impl KeyStore, old: Option<&secrets::SecretKey>, new: &secrets::SecretKey, publish_record: bool) -> Result<(), String> {
    switch_key_with(db, store, old, new, publish_record, |apply| {
        let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate).map_err(|e|e.to_string())?;
        apply()?;
        tx.commit().map_err(|e|e.to_string())
    })
}

// The caller owns the transaction boundary, including a recoverable sync commit.
fn switch_key_with(
    db: &Connection, store: &impl KeyStore, old: Option<&secrets::SecretKey>,
    new: &secrets::SecretKey, publish_record: bool,
    transact: impl FnOnce(&dyn Fn() -> Result<(), String>) -> Result<(), String>,
) -> Result<(), String> {
    init(db)?;
    let slot = Uuid::new_v4().to_string();
    let mut prepared = PreparedKey { store, slot: slot.clone(), committed: false };
    store.write(&slot, &secrets::encode_key(new)?)?;
    let result = transact(&|| {
        let current = active(db, store)?;
        if current.as_ref().map(|key| &key.record) != old.map(|key| &key.record) {
            return Err("另一进程已更换凭据库密钥，请重试".into());
        }
        let rows = db.prepare("SELECT reference,server_id,value FROM credential_vault ORDER BY id").map_err(|e| e.to_string())?
            .query_map([], |r| Ok((r.get::<_,String>(0)?, r.get::<_,i64>(1)?, r.get::<_,String>(2)?)))
            .map_err(|e| e.to_string())?.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| e.to_string())?;
        for (reference, server_id, value) in rows {
            let old = old.ok_or("已有凭据缺少原加密密钥，无法迁移")?;
            let plain = decrypt(old, &reference, server_id, &value)?;
            let value = encrypt(new, &reference, server_id, &plain)?;
            db.execute("UPDATE credential_vault SET value=?2 WHERE reference=?1", params![reference, value]).map_err(|e| e.to_string())?;
        }
        personal_vault::reencrypt(db, old, new)?;
        let retain = old.is_some_and(|key| key.record.kdf != "local-random" && key.record != new.record);
        db.execute("INSERT OR IGNORE INTO credential_vault_retired_key(slot,retain) SELECT slot,?1 FROM credential_vault_key",[retain]).map_err(|e| e.to_string())?;
        db.execute("INSERT INTO credential_vault_key(id,slot,record) VALUES(1,?1,?2)
            ON CONFLICT(id) DO UPDATE SET slot=excluded.slot,record=excluded.record",
            params![slot, serde_json::to_string(&new.record).map_err(|e| e.to_string())?]).map_err(|e| e.to_string())?;
        db.execute("DELETE FROM credential_vault_retired_key WHERE slot=?1",[&slot]).map_err(|e|e.to_string())?;
        if publish_record && new.record.kdf != "local-random" { secrets::write_record(db, &new.record)?; }
        db.execute("DELETE FROM secure_config WHERE scope='data_sync' AND key='secret_key'", []).map_err(|e| e.to_string())?;
        Ok(())
    });
    // A coordinated commit can report an error after the business DB committed.
    // Never delete its active OS key, even if metadata recovery is still pending.
    prepared.committed = db.query_row("SELECT EXISTS(SELECT 1 FROM credential_vault_key WHERE slot=?1)", [&slot], |r| r.get(0)).unwrap_or(true);
    if result.is_ok() {
        if let Err(error) = cleanup_keys(db,store) { warn!(%error,"Vault key cleanup deferred"); }
    }
    result
}

pub(super) fn switch_server(
    app: &AppHandle, sync: &Connection, db: &Connection, new: &secrets::SecretKey,
    apply: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let _lock = LOCK.lock().map_err(|_| "凭据库锁已损坏")?;
    let keys = system_keys();
    let old = key(app, db)?;
    switch_key_with(db, &keys, Some(&old), new, true, |write_key| {
        persistence::coordinated(sync, db, || { write_key()?; apply() })
    })
}

fn has_legacy_key(db: &Connection) -> Result<bool, String> {
    db.query_row("SELECT EXISTS(SELECT 1 FROM secure_config WHERE scope='data_sync' AND key='secret_key')", [], |row| row.get(0)).map_err(|e| e.to_string())
}

fn ensure_empty_vault(db: &Connection) -> Result<(), String> {
    let has_credentials: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM credential_vault)", [], |row| row.get(0)).map_err(|e| e.to_string())?;
    if has_credentials || personal_vault::has_items(db)? { return Err("已有凭据缺少原加密密钥，不会生成新密钥覆盖已有凭据".into()); }
    Ok(())
}

fn existing_key(
    db: &Connection,
    store: &impl KeyStore,
    load_legacy: impl FnOnce() -> Result<Option<secrets::SecretKey>, String>,
) -> Result<Option<secrets::SecretKey>, String> {
    if let Some(key) = active(db, store)? { return Ok(Some(key)); }
    if !has_legacy_key(db)? {
        ensure_empty_vault(db)?;
        return Ok(None);
    }
    let key = load_legacy()?.ok_or("无法解密旧同步密钥，保留旧数据，请恢复原密钥后重试")?;
    // Migrating a cached key must not roll back a newer key-check record
    // received from another device. Keep that mismatch visible until unlocked.
    switch_key(db, store, None, &key, false)?;
    Ok(Some(key))
}

fn legacy_key(app: &AppHandle, db: &Connection) -> Result<Option<secrets::SecretKey>, String> {
    let master = get_or_create_master_key(app)?;
    secrets::load_local_key(db, &master)
}

pub(super) fn key(app: &AppHandle, db: &Connection) -> Result<secrets::SecretKey, String> {
    let keys = system_keys();
    if let Some(key) = existing_key(db, &keys, || legacy_key(app, db))? {
        if let Err(error) = cleanup_keys(db, &keys) { warn!(%error,"Vault key cleanup deferred"); }
        return Ok(key);
    }
    let key = secrets::random_local_key();
    switch_key(db, &keys, None, &key, false)?;
    Ok(key)
}

pub(super) fn state(app: &AppHandle) -> Result<secrets::SecretState, String> {
    let _lock = LOCK.lock().map_err(|_| "凭据库锁已损坏")?;
    let db = SystemDatabase::new(app).map_err(|e| e.to_string())?;
    state_with(&db.conn, &system_keys(), || legacy_key(app, &db.conn))
}

pub(super) fn display_state(app: &AppHandle) -> Result<secrets::SecretState, String> {
    let db = SystemDatabase::new(app).map_err(|e| e.to_string())?;
    display_state_with(&db.conn, &KEY_CACHE)
}

fn retained_slots(db: &Connection) -> Result<Vec<String>, String> {
    let mut stmt = db.prepare("SELECT slot FROM credential_vault_retired_key WHERE retain=1")
        .map_err(|e| e.to_string())?;
    let rows = stmt.query_map([], |row| row.get(0)).map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| e.to_string())
}

fn display_state_with(db: &Connection, cache: &StdMutex<KeyCache>) -> Result<secrets::SecretState, String> {
    use secrets::SecretState;
    init(db)?;
    let record = secrets::read_record(db)?;
    let unconfigured = if record.is_some() { SecretState::NeedsPassphrase } else { SecretState::NotConfigured };
    let local: Option<(String, String)> = db.query_row(
        "SELECT slot,record FROM credential_vault_key WHERE id=1", [], |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional().map_err(|e| e.to_string())?;
    let Some((slot, raw)) = local else {
        if has_legacy_key(db)? { return Ok(SecretState::PendingUnlock); }
        ensure_empty_vault(db)?;
        return Ok(unconfigured);
    };
    let local: secrets::KeyCheckRecord = serde_json::from_str(&raw).map_err(|_| "凭据库密钥记录损坏")?;
    let retained = retained_slots(db)?;
    if local.kdf == "local-random" && retained.is_empty() { return Ok(unconfigured); }
    if local.kdf != "local-random" && record.is_some_and(|remote| remote != local) { return Ok(SecretState::Mismatch); }
    let Ok(cache) = cache.try_lock() else { return Ok(SecretState::PendingUnlock) };
    if let Some(error) = &cache.blocked_error { return Err(error.clone()); }
    let Some(value) = cache.entries.get(&slot) else { return Ok(SecretState::PendingUnlock) };
    let mut key = secrets::decode_key(value)?;
    if serde_json::to_string(&key.record).map_err(|e| e.to_string())? != raw {
        return Err("凭据库密钥与数据库版本不匹配".into());
    }
    for slot in retained {
        let Some(value) = cache.entries.get(&slot) else { return Ok(SecretState::PendingUnlock) };
        key.previous.push(secrets::decode_key(value)?);
    }
    if local.kdf == "local-random" { return Ok(unconfigured); }
    Ok(SecretState::Ready(key))
}

fn state_with(
    db: &Connection,
    store: &impl KeyStore,
    load_legacy: impl FnOnce() -> Result<Option<secrets::SecretKey>, String>,
) -> Result<secrets::SecretState, String> {
    init(db)?;
    let record = secrets::read_record(db)?;
    // A device-local random key never participates in encrypted sync. Answer status queries
    // from SQLite metadata without touching the OS keychain (avoids macOS prompts when
    // encrypted sync is not configured or all local credentials were deleted).
    if let Some(local_record_json) = db
        .query_row("SELECT record FROM credential_vault_key WHERE id=1", [], |r| r.get::<_, String>(0))
        .optional()
        .map_err(|e| e.to_string())?
    {
        let has_retained: bool = db
            .query_row("SELECT EXISTS(SELECT 1 FROM credential_vault_retired_key WHERE retain=1)", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if !has_retained
            && serde_json::from_str::<secrets::KeyCheckRecord>(&local_record_json)
                .is_ok_and(|local| local.kdf == "local-random")
        {
            return Ok(if record.is_some() {
                secrets::SecretState::NeedsPassphrase
            } else {
                secrets::SecretState::NotConfigured
            });
        }
    }
    let key = existing_key(db, store, load_legacy)?;
    let Some(mut key) = key else {
        return Ok(if record.is_some() { secrets::SecretState::NeedsPassphrase } else { secrets::SecretState::NotConfigured });
    };
    for slot in retained_slots(db)? {
        let raw = store.read(&slot)?.ok_or("换钥期间的旧密钥缺失，暂不能处理旧版本远端凭据")?;
        key.previous.push(secrets::decode_key(&raw)?);
    }
    Ok(match record {
        None if key.record.kdf == "local-random" => secrets::SecretState::NotConfigured,
        Some(_) if key.record.kdf == "local-random" => secrets::SecretState::NeedsPassphrase,
        Some(record) if record != key.record => secrets::SecretState::Mismatch,
        _ => secrets::SecretState::Ready(key),
    })
}

pub(super) fn set_passphrase(app: &AppHandle, passphrase: &str, replace: bool) -> Result<(), String> {
    clear_blocked();
    let _lock = LOCK.lock().map_err(|_| "凭据库锁已损坏")?;
    let db = SystemDatabase::new(app).map_err(|e| e.to_string())?;
    let keys = system_keys();
    let old = key(app, &db.conn)?;
    let new = secrets::prepare_passphrase(&db.conn, passphrase, replace)?;
    switch(&db.conn, &keys, Some(&old), &new)
}

pub(super) fn encrypt(key: &secrets::SecretKey, reference: &str, server_id: i64, plain: &str) -> Result<String, String> {
    serde_json::to_string(&secrets::seal(key, &format!("vault:{reference}"), &format!("credential:{server_id}"), plain)?)
        .map_err(|e| e.to_string())
}
pub(super) fn decrypt(key: &secrets::SecretKey, reference: &str, server_id: i64, value: &str) -> Result<String, String> {
    let envelope = serde_json::from_str(value).map_err(|_| "凭据库密文格式无效")?;
    secrets::open(key, &format!("vault:{reference}"), &format!("credential:{server_id}"), &envelope)
        .map_err(|_| format!("凭据 {reference} 解密或归属校验失败，已保留原密文"))
}

/// References stored in this device's vault. Presence only, no key or decryption needed: lets the UI tell
/// "this device has no copy of the credential" apart from an authentication failure.
pub(crate) fn stored_references(app: &AppHandle) -> Result<std::collections::HashSet<String>, String> {
    let _lock = LOCK.lock().map_err(|_| "凭据库锁已损坏")?;
    let db = SystemDatabase::new(app).map_err(|e| e.to_string())?;
    init(&db.conn)?;
    stored_references_with(&db.conn)
}
pub(crate) fn stored_references_with(db: &Connection) -> Result<std::collections::HashSet<String>, String> {
    let mut statement = db.prepare("SELECT reference FROM credential_vault").map_err(|e| e.to_string())?;
    let rows = statement.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

pub(crate) fn read(app: &AppHandle, reference: &str) -> Result<Option<crate::mcp::apps::credentials::Credential>, String> {
    let _lock = LOCK.lock().map_err(|_| "凭据库锁已损坏")?;
    let db = SystemDatabase::new(app).map_err(|e| e.to_string())?;
    read_from_store(&db.conn, &system_keys(), reference, || legacy_key(app, &db.conn))
}
fn read_from_store(
    db: &Connection,
    store: &impl KeyStore,
    reference: &str,
    load_legacy: impl FnOnce() -> Result<Option<secrets::SecretKey>, String>,
) -> Result<Option<crate::mcp::apps::credentials::Credential>, String> {
    init(db)?;
    let row: Option<(i64, String)> = db
        .query_row("SELECT server_id,value FROM credential_vault WHERE reference=?1", [reference], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(|e| e.to_string())?;
    let Some((id, value)) = row else { return Ok(None) };
    let key = existing_key(db, store, load_legacy)?.ok_or("已有凭据缺少原加密密钥，不会生成新密钥覆盖已有凭据")?;
    let credential = serde_json::from_str(&decrypt(&key, reference, id, &value)?)
        .map_err(|_| "凭据库内容格式无效")?;
    Ok(Some(credential))
}
pub(super) fn read_with(db: &Connection, key: &secrets::SecretKey, reference: &str) -> Result<Option<crate::mcp::apps::credentials::Credential>, String> {
    let row: Option<(i64,String)> = db.query_row("SELECT server_id,value FROM credential_vault WHERE reference=?1", [reference], |r| Ok((r.get(0)?,r.get(1)?))).optional().map_err(|e| e.to_string())?;
    row.map(|(id, value)| serde_json::from_str(&decrypt(key, reference, id, &value)?).map_err(|_| "凭据库内容格式无效".into())).transpose()
}
pub(crate) fn write(app: &AppHandle, reference: &str, credential: &crate::mcp::apps::credentials::Credential) -> Result<(), String> {
    clear_blocked();
    compare_write(app,reference,None,credential)
}
pub(crate) fn compare_write(app: &AppHandle, reference: &str, expected: Option<&crate::mcp::apps::credentials::Credential>, credential: &crate::mcp::apps::credentials::Credential) -> Result<(), String> {
    let _lock = LOCK.lock().map_err(|_| "凭据库锁已损坏")?;
    let db = SystemDatabase::new(app).map_err(|e| e.to_string())?;
    let keys = system_keys();
    key(app, &db.conn)?;
    let tx = rusqlite::Transaction::new_unchecked(&db.conn,rusqlite::TransactionBehavior::Immediate).map_err(|e|e.to_string())?;
    let key = active(&tx, &keys)?.ok_or("凭据库密钥状态缺失")?;
    if let Some(expected) = expected {
        let current = read_with(&tx,&key,reference)?.ok_or("连接凭据已删除，丢弃迟到刷新结果")?;
        if serde_json::to_value(&current).map_err(|e|e.to_string())? != serde_json::to_value(expected).map_err(|e|e.to_string())? {
            return Err("连接凭据已被更新，丢弃迟到刷新结果，请重试".into());
        }
    }
    write_with(&tx, &key, reference, credential)?;
    tx.commit().map_err(|e|e.to_string())?;
    schedule_sync_after_local_change(app);
    Ok(())
}
pub(super) fn write_with(db: &Connection, key: &secrets::SecretKey, reference: &str, credential: &crate::mcp::apps::credentials::Credential) -> Result<(), String> {
    Uuid::parse_str(reference).map_err(|_| "凭据引用无效")?;
    let record: Option<String> = db.query_row("SELECT record FROM credential_vault_key WHERE id=1",[],|r|r.get(0)).optional().map_err(|e|e.to_string())?;
    if record.is_some_and(|record| serde_json::to_string(&key.record).ok().as_ref() != Some(&record)) {
        return Err("凭据写入期间密钥已更换，请重试".into());
    }
    let raw = serde_json::to_string(credential).map_err(|_| "凭据编码失败")?;
    let value = encrypt(key, reference, credential.server_id, &raw)?;
    db.execute("INSERT INTO credential_vault(reference,server_id,value) VALUES(?1,?2,?3)
        ON CONFLICT(reference) DO UPDATE SET server_id=excluded.server_id,value=excluded.value",
        params![reference,credential.server_id,value]).map_err(|e| format!("保存凭据库失败: {e}"))?;
    Ok(())
}
pub(crate) fn remove(app: &AppHandle, reference: &str) -> Result<(), String> {
    let _lock = LOCK.lock().map_err(|_| "凭据库锁已损坏")?;
    let db = SystemDatabase::new(app).map_err(|e| e.to_string())?;
    init(&db.conn)?;
    db.conn.execute("DELETE FROM credential_vault WHERE reference=?1", [reference]).map_err(|e| e.to_string())?;
    schedule_sync_after_local_change(app);
    Ok(())
}

/// Release old sync keys only once every observed remote credential has moved
/// to the new epoch. Until then they can decrypt a concurrent old-epoch write.
pub(super) fn finish_rotation(app: &AppHandle) -> Result<(),String> {
    let sync = open_sync_db(app)?;
    let pending: bool = sync.query_row("SELECT EXISTS(SELECT 1 FROM sync_outbox WHERE object_type IN ('mcp.vault_secret','llm.provider_secret','vault.entry','system.feature_config')) OR EXISTS(SELECT 1 FROM sync_secret_pending)",[],|r|r.get(0)).map_err(|e|e.to_string())?;
    if pending { return Ok(()); }
    let _lock = LOCK.lock().map_err(|_|"凭据库锁已损坏")?;
    let system = SystemDatabase::new(app).map_err(|e|e.to_string())?;
    finish_rotation_with(&sync, &system.conn, &system_keys())
}
fn finish_rotation_with(sync: &Connection, system: &Connection, store: &impl KeyStore) -> Result<(), String> {
    init(system)?;
    let has_retired: bool = system
        .query_row("SELECT EXISTS(SELECT 1 FROM credential_vault_retired_key)", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if !has_retired {
        return Ok(());
    }
    let Some(key) = active(system, store)? else { return Ok(()) };
    if secrets::read_record(system)?.as_ref() != Some(&key.record) { return Ok(()); }
    let copies = sync.prepare("SELECT change_json FROM sync_secret_server").map_err(|e|e.to_string())?
        .query_map([],|r|r.get::<_,String>(0)).map_err(|e|e.to_string())?.collect::<rusqlite::Result<Vec<_>>>().map_err(|e|e.to_string())?;
    for raw in copies {
        let change: PullChange = serde_json::from_str(&raw).map_err(|_|"远端凭据版本记录损坏，保留旧密钥")?;
        if change.operation != "delete" && change.payload.as_ref().and_then(|p|p["fields"]["value"]["kid"].as_str()) != Some(key.kid().as_str()) { return Ok(()); }
    }
    system.execute("UPDATE credential_vault_retired_key SET retain=0",[]).map_err(|e|e.to_string())?;
    cleanup_keys(system, store)
}

#[cfg(test)]
#[path = "vault_tests.rs"]
mod tests;
