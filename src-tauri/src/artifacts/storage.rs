use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use uuid::Uuid;

use super::artifact_data_db::ArtifactDataDatabase;
use super::artifacts_db::ArtifactsDatabase;
use super::versions::{ArtifactVersionRef, READ_ONLY_MESSAGE};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StorageTarget {
    Version(ArtifactVersionRef),
    Collection { id: i64 },
    Preview { key: String },
}

#[derive(Default, Serialize)]
pub struct Binding {
    pub db_id: Option<String>,
    pub private_id: Option<String>,
    pub title: Option<String>,
    pub read_only: bool,
}

fn metadata(app: &AppHandle) -> Result<Connection, String> {
    ArtifactsDatabase::new(app).map(|db| db.conn).map_err(|e| e.to_string())
}

fn source_owner(conversation_id: i64, key: &str) -> String {
    format!("source:{conversation_id}:{key}")
}

fn binding(conn: &Connection, owner: &str) -> rusqlite::Result<Option<Binding>> {
    conn.query_row("SELECT s.private_id, s.selected_id, p.title FROM artifact_storage s LEFT JOIN artifact_storage p ON p.private_id=s.selected_id WHERE s.owner=?1", [owner],
        |row| Ok(Binding { private_id: row.get(0)?, db_id: row.get(1)?, title: row.get(2)?, read_only: false })).optional()
}

fn ensure(
    conn: &Connection,
    owner: &str,
    title: &str,
    initial: Option<&str>,
    enable: bool,
) -> rusqlite::Result<Binding> {
    let private = format!("artifact-{}", Uuid::new_v4().simple());
    conn.execute("INSERT INTO artifact_storage(owner,private_id,selected_id,title) VALUES(?1,?2,?3,?4)
        ON CONFLICT(owner) DO UPDATE SET title=excluded.title,
        selected_id=coalesce(artifact_storage.selected_id,?5,CASE WHEN ?6 THEN artifact_storage.private_id END)",
        params![owner, private, initial.or(enable.then_some(private.as_str())), title, initial, enable])?;
    binding(conn, owner)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
}

pub fn published_binding(
    app: &AppHandle,
    cid: i64,
    key: &str,
    title: &str,
    enable: bool,
    legacy: Option<&str>,
) -> Result<Option<String>, String> {
    let mut metadata = metadata(app)?;
    let conn = metadata
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let owner = source_owner(cid, key);
    if let Some(id) = legacy {
        ArtifactDataDatabase::validate_db_id(id)?;
    }
    if let Some(state) = binding(&conn, &owner).map_err(|e| e.to_string())? {
        if state.db_id.is_some() {
            return Ok(state.db_id);
        }
    }
    if !enable && legacy.is_none() {
        return Ok(None);
    }
    // Old manifests keep their original database. A new publication cannot opt into another tool's data by name.
    if let Some(id) = legacy {
        let registered = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM artifact_storage WHERE selected_id=?1 OR private_id=?1
                UNION ALL SELECT 1 FROM artifacts_collection WHERE db_id=?1)",
                [id],
                |r| r.get::<_, bool>(0),
            )
            .map_err(|e| e.to_string())?;
        if registered || ArtifactDataDatabase::exists(app, id)? {
            return Err("连接已有数据库请在 Artifact 的运行时绑定中选择".into());
        }
    }
    let state = ensure(&conn, &owner, title, legacy, enable).map_err(|e| e.to_string())?;
    conn.commit().map_err(|e| e.to_string())?;
    Ok(state.db_id)
}

pub fn migrate_legacy_bindings(
    conn: &Connection,
    workspace_root: &std::path::Path,
) -> Result<(), String> {
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if version >= 1 {
        return Ok(());
    }
    let entries = super::workspace::legacy_storage_entries(workspace_root)?;
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    for (cid, key, title, id) in entries {
        ensure(&tx, &source_owner(cid, &key), &title, Some(&id), false)
            .map_err(|e| e.to_string())?;
    }
    tx.pragma_update(None, "user_version", 1).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

pub fn register_preview(
    app: &AppHandle,
    key: String,
    title: &str,
) -> Result<StorageTarget, String> {
    let conn = metadata(app)?;
    ensure(&conn, &key, title, None, false).map_err(|e| e.to_string())?;
    Ok(StorageTarget::Preview { key })
}

struct Resource {
    owner: String,
    title: String,
    initial: Option<String>,
    read_only: bool,
}

impl StorageTarget {
    fn resource(&self, app: &AppHandle, conn: &Connection) -> Result<Resource, String> {
        match self {
            Self::Version(v) => {
                let (read_only, initial) = v.access(app)?;
                Ok(Resource { owner: source_owner(v.conversation_id, &v.artifact_key), title: v.artifact_key.clone(), initial, read_only })
            }
            Self::Collection { id } => conn.query_row(
                "SELECT m.owner,c.name,c.db_id FROM artifacts_collection c LEFT JOIN artifact_storage_collection m ON m.collection_id=c.id WHERE c.id=?1",
                [id], |r| Ok(Resource { owner: r.get::<_,Option<String>>(0)?.unwrap_or_else(|| format!("collection:{id}")),
                    title:r.get(1)?, initial:r.get(2)?, read_only:false })).map_err(|e| e.to_string()),
            Self::Preview { key } => {
                // A pre-version window must reopen after its first version has been published.
                if let Some((cid, artifact_key)) = key.strip_prefix("source:").and_then(|s| s.split_once(':')) {
                    let cid = cid.parse().map_err(|_| "无效的 Artifact 会话")?;
                    if super::versions::latest_versions(app, cid).map_err(|e| e.to_string())?.contains_key(artifact_key) {
                        return Err("此 Artifact 已发布新版本，请重新打开".into());
                    }
                }
                conn.query_row("SELECT title,selected_id FROM artifact_storage WHERE owner=?1", [key],
                    |row| Ok(Resource { owner:key.clone(), title:row.get(0)?, initial:row.get(1)?, read_only:false })).map_err(|e| e.to_string())
            }
        }
    }
}

impl Resource {
    fn resolve(&self, conn: &Connection) -> Result<Binding, String> {
        if !self.read_only {
            if let Some(state) = binding(conn, &self.owner).map_err(|e| e.to_string())? {
                return Ok(state);
            }
        }
        Ok(Binding {
            db_id: self.initial.clone().filter(|id| !id.is_empty()),
            read_only: self.read_only,
            private_id: None,
            title: None,
        })
    }
}

#[tauri::command]
pub fn artifact_storage_binding(app: AppHandle, target: StorageTarget) -> Result<Binding, String> {
    let conn = metadata(&app)?;
    target.resource(&app, &conn)?.resolve(&conn)
}

pub fn database(
    app: &AppHandle,
    target: &StorageTarget,
    expected: &str,
    write: bool,
) -> Result<ArtifactDataDatabase, String> {
    let state = artifact_storage_binding(app.clone(), target.clone())?;
    if write && state.read_only {
        return Err(READ_ONLY_MESSAGE.into());
    }
    let id = state.db_id.ok_or("此 Artifact 未绑定数据库")?;
    if expected != id {
        return Err("数据库绑定已变化，请重新打开此 Artifact".into());
    }
    if state.read_only {
        ArtifactDataDatabase::open_read_only(app, &id)
    } else {
        ArtifactDataDatabase::new(app, &id)
    }
}

#[derive(Serialize)]
pub struct DatabaseChoice {
    id: String,
    title: String,
}

#[tauri::command]
pub fn artifact_storage_choices(app: AppHandle) -> Result<Vec<DatabaseChoice>, String> {
    let conn = metadata(&app)?;
    let mut choices = std::collections::BTreeMap::new();
    for id in ArtifactDataDatabase::list_databases(&app)? {
        choices.insert(id.clone(), id);
    }
    let mut stmt = conn.prepare("SELECT private_id,title FROM artifact_storage WHERE selected_id=private_id
        UNION ALL SELECT selected_id,selected_id FROM artifact_storage WHERE selected_id IS NOT NULL AND selected_id<>private_id
        UNION ALL SELECT db_id,db_id FROM artifacts_collection WHERE db_id IS NOT NULL AND db_id<>''").map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (id, title) = row.map_err(|e| e.to_string())?;
        if id != title || !choices.contains_key(&id) {
            choices.insert(id, title);
        }
    }
    Ok(choices.into_iter().map(|(id, title)| DatabaseChoice { id, title }).collect())
}

#[tauri::command]
pub fn set_artifact_storage(
    app: AppHandle,
    target: StorageTarget,
    existing_id: Option<String>,
    expected_id: Option<String>,
) -> Result<Binding, String> {
    if let Some(id) = &existing_id {
        ArtifactDataDatabase::validate_db_id(id)?;
        if !artifact_storage_choices(app.clone())?.iter().any(|choice| &choice.id == id) {
            return Err("所选数据库已不存在".into());
        }
    }
    let mut conn = metadata(&app)?;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let res = target.resource(&app, &tx)?;
    let collection_id = match target {
        StorageTarget::Collection { id } => Some(id),
        _ => None,
    };
    let after = apply_binding(&tx, &res, collection_id, existing_id, expected_id)?;
    tx.commit().map_err(|e| e.to_string())?;
    let _ = app.emit("artifact-storage-changed", ());
    crate::sync::schedule_sync_after_local_change(&app);
    Ok(after)
}

fn apply_binding(
    tx: &rusqlite::Transaction,
    res: &Resource,
    collection_id: Option<i64>,
    existing_id: Option<String>,
    expected_id: Option<String>,
) -> Result<Binding, String> {
    if res.read_only {
        return Err(READ_ONLY_MESSAGE.into());
    }
    let before = res.resolve(tx)?;
    if before.db_id != expected_id {
        return Err("数据库绑定已变化，请重新选择".into());
    }
    let state = match before.private_id {
        Some(_) => before,
        None => ensure(tx, &res.owner, &res.title, res.initial.as_deref(), false)
            .map_err(|e| e.to_string())?,
    };
    let next = existing_id.or(state.private_id);
    tx.execute(
        "UPDATE artifact_storage SET selected_id=?2 WHERE owner=?1",
        params![res.owner, next],
    )
    .map_err(|e| e.to_string())?;
    if let Some(id) = collection_id {
        tx.execute(
            "INSERT OR REPLACE INTO artifact_storage_collection(collection_id,owner) VALUES(?1,?2)",
            params![id, res.owner],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.execute("UPDATE artifacts_collection SET db_id=?2 WHERE id IN (SELECT collection_id FROM artifact_storage_collection WHERE owner=?1)",
        params![res.owner,next]).map_err(|e|e.to_string())?;
    res.resolve(tx)
}

/// A collected current tool follows subsequent binding changes. Collecting a historical version keeps its published database.
pub fn collection_binding(
    app: &AppHandle,
    conn: &Connection,
    target: &StorageTarget,
) -> Result<(Option<String>, Option<String>), String> {
    let res = target.resource(app, conn)?;
    Ok((res.resolve(conn)?.db_id, (!res.read_only).then_some(res.owner)))
}

#[cfg(test)]
#[path = "storage_tests.rs"]
mod tests;
