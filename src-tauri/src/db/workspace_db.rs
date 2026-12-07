//! Persistent storage for Git worktrees and per-conversation multi-workspace bindings (394 + 379).
use rusqlite::{params, Connection, OptionalExtension, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitWorktreeRecord {
    pub id: i64,
    pub repo_root: String,
    pub path: String,
    pub branch: String,
    pub base_ref: Option<String>,
    pub created_branch: bool,
    pub created_in: String,
    pub created_in_id: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversationWorkspaceRecord {
    pub id: i64,
    pub conversation_id: i64,
    pub slot_key: String,
    pub path: String,
    pub worktree_id: Option<i64>,
    pub is_primary: bool,
    pub sort_order: i64,
    /// `"override"` (replaces an inherited slot), `"added"` (appended to conversation), or `"removed"` (tombstone hiding an inherited slot).
    pub origin: String,
    pub trusted: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversationWorkspaceInput {
    pub slot_key: Option<String>,
    pub path: String,
    #[serde(default)]
    pub worktree_id: Option<i64>,
    #[serde(default)]
    pub is_primary: bool,
    #[serde(default)]
    pub sort_order: i64,
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub trusted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversationWorkspaceApplied {
    pub conversation_id: i64,
    pub primary_cwd: String,
    pub additional_dirs: Vec<String>,
    pub applied_at: String,
}

pub fn schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS git_worktree (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            repo_root TEXT NOT NULL,
            path TEXT NOT NULL UNIQUE,
            branch TEXT NOT NULL,
            base_ref TEXT,
            created_branch INTEGER NOT NULL DEFAULT 0,
            created_in TEXT NOT NULL DEFAULT 'conversation',
            created_in_id INTEGER NOT NULL DEFAULT 0,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP
        );
        CREATE INDEX IF NOT EXISTS idx_git_worktree_repo_root ON git_worktree(repo_root);

        CREATE TABLE IF NOT EXISTS conversation_workspace (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            conversation_id INTEGER NOT NULL,
            slot_key TEXT NOT NULL,
            path TEXT NOT NULL,
            worktree_id INTEGER,
            is_primary INTEGER NOT NULL DEFAULT 0,
            sort_order INTEGER NOT NULL DEFAULT 0,
            origin TEXT NOT NULL DEFAULT 'override',
            trusted INTEGER NOT NULL DEFAULT 0,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (conversation_id) REFERENCES conversation(id) ON DELETE CASCADE,
            FOREIGN KEY (worktree_id) REFERENCES git_worktree(id) ON DELETE SET NULL,
            UNIQUE(conversation_id, slot_key)
        );
        CREATE INDEX IF NOT EXISTS idx_conversation_workspace_conv
            ON conversation_workspace(conversation_id, is_primary DESC, sort_order ASC, id ASC);
        CREATE INDEX IF NOT EXISTS idx_conversation_workspace_wt
            ON conversation_workspace(worktree_id);

        CREATE TABLE IF NOT EXISTS conversation_workspace_applied (
            conversation_id INTEGER PRIMARY KEY,
            primary_cwd TEXT NOT NULL,
            additional_dirs_json TEXT NOT NULL DEFAULT '[]',
            applied_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (conversation_id) REFERENCES conversation(id) ON DELETE CASCADE
        );",
    )
}

/// Normalize a path string into a stable cross-platform slot key.
pub fn normalize_slot_key(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let normalized = crate::utils::path_utils::normalize_path_for_comparison(Path::new(trimmed))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| trimmed.to_string());
    let cleaned = normalized.replace('\\', "/");
    let cleaned = cleaned.trim_end_matches('/');
    if cfg!(windows) {
        cleaned.to_lowercase()
    } else {
        cleaned.to_string()
    }
}

pub fn insert_worktree(
    conn: &Connection,
    repo_root: &str,
    path: &str,
    branch: &str,
    base_ref: Option<&str>,
    created_branch: bool,
    created_in: &str,
    created_in_id: i64,
) -> Result<GitWorktreeRecord> {
    conn.execute(
        "INSERT INTO git_worktree (repo_root, path, branch, base_ref, created_branch, created_in, created_in_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            repo_root,
            path,
            branch,
            base_ref,
            if created_branch { 1 } else { 0 },
            created_in,
            created_in_id
        ],
    )?;
    let id = conn.last_insert_rowid();
    get_worktree(conn, id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
}

pub fn get_worktree(conn: &Connection, id: i64) -> Result<Option<GitWorktreeRecord>> {
    conn.query_row(
        "SELECT id, repo_root, path, branch, base_ref, created_branch, created_in, created_in_id, COALESCE(created_at, '')
         FROM git_worktree WHERE id = ?1",
        params![id],
        row_to_worktree,
    )
    .optional()
}

pub fn find_worktree_by_path(conn: &Connection, path: &str) -> Result<Option<GitWorktreeRecord>> {
    let target = normalize_slot_key(path);
    let mut stmt = conn.prepare(
        "SELECT id, repo_root, path, branch, base_ref, created_branch, created_in, created_in_id, COALESCE(created_at, '')
         FROM git_worktree ORDER BY id DESC",
    )?;
    let rows = stmt.query_map([], row_to_worktree)?;
    for row in rows {
        let rec = row?;
        if normalize_slot_key(&rec.path) == target {
            return Ok(Some(rec));
        }
    }
    Ok(None)
}

pub fn list_worktrees_for_repo(conn: &Connection, repo_root: &str) -> Result<Vec<GitWorktreeRecord>> {
    let target = normalize_slot_key(repo_root);
    let mut stmt = conn.prepare(
        "SELECT id, repo_root, path, branch, base_ref, created_branch, created_in, created_in_id, COALESCE(created_at, '')
         FROM git_worktree ORDER BY id ASC",
    )?;
    let rows = stmt.query_map([], row_to_worktree)?;
    let mut out = Vec::new();
    for row in rows {
        let rec = row?;
        if normalize_slot_key(&rec.repo_root) == target {
            out.push(rec);
        }
    }
    Ok(out)
}

pub fn delete_worktree_record(conn: &Connection, id: i64) -> Result<()> {
    // Revert any conversation slot pointing at this worktree:
    // - override slots revert to inherited default (delete row)
    // - added slots are removed cleanly
    conn.execute(
        "DELETE FROM conversation_workspace WHERE worktree_id = ?1",
        params![id],
    )?;
    conn.execute("DELETE FROM git_worktree WHERE id = ?1", params![id])?;
    Ok(())
}

pub fn list_conversation_workspaces(
    conn: &Connection,
    conversation_id: i64,
) -> Result<Vec<ConversationWorkspaceRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id, conversation_id, slot_key, path, worktree_id, is_primary, sort_order, origin, trusted, COALESCE(updated_at, '')
         FROM conversation_workspace
         WHERE conversation_id = ?1
         ORDER BY is_primary DESC, sort_order ASC, id ASC",
    )?;
    let rows = stmt.query_map(params![conversation_id], row_to_conversation_workspace)?;
    rows.collect()
}

pub fn list_conversations_using_path(conn: &Connection, path: &str) -> Result<Vec<i64>> {
    let target = normalize_slot_key(path);
    let mut stmt = conn.prepare(
        "SELECT DISTINCT conversation_id, path FROM conversation_workspace WHERE origin != 'removed'",
    )?;
    let rows = stmt.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (cid, p) = row?;
        if normalize_slot_key(&p) == target {
            out.push(cid);
        }
    }
    Ok(out)
}

pub fn upsert_conversation_workspace(
    conn: &Connection,
    conversation_id: i64,
    slot_key: &str,
    path: &str,
    worktree_id: Option<i64>,
    is_primary: bool,
    sort_order: i64,
    origin: &str,
    trusted: bool,
) -> Result<()> {
    if is_primary {
        conn.execute(
            "UPDATE conversation_workspace SET is_primary = 0 WHERE conversation_id = ?1",
            params![conversation_id],
        )?;
    }
    conn.execute(
        "INSERT INTO conversation_workspace (conversation_id, slot_key, path, worktree_id, is_primary, sort_order, origin, trusted, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, CURRENT_TIMESTAMP)
         ON CONFLICT(conversation_id, slot_key) DO UPDATE SET
             path = excluded.path,
             worktree_id = excluded.worktree_id,
             is_primary = excluded.is_primary,
             sort_order = excluded.sort_order,
             origin = excluded.origin,
             trusted = excluded.trusted,
             updated_at = CURRENT_TIMESTAMP",
        params![
            conversation_id,
            slot_key,
            path,
            worktree_id,
            if is_primary { 1 } else { 0 },
            sort_order,
            origin,
            if trusted { 1 } else { 0 },
        ],
    )?;
    Ok(())
}

pub fn delete_conversation_workspace_slot(
    conn: &Connection,
    conversation_id: i64,
    slot_key: &str,
) -> Result<()> {
    conn.execute(
        "DELETE FROM conversation_workspace WHERE conversation_id = ?1 AND slot_key = ?2",
        params![conversation_id, slot_key],
    )?;
    Ok(())
}

pub fn clear_conversation_workspaces(conn: &Connection, conversation_id: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM conversation_workspace WHERE conversation_id = ?1",
        params![conversation_id],
    )?;
    Ok(())
}

/// Replace the visible selection. Keep hidden inherited slots until the user adds them back.
pub fn replace_conversation_workspaces(
    conn: &Connection,
    conversation_id: i64,
    entries: &[ConversationWorkspaceInput],
) -> Result<()> {
    conn.execute(
        "DELETE FROM conversation_workspace WHERE conversation_id = ?1 AND origin != 'removed'",
        params![conversation_id],
    )?;
    let is_visible = |e: &ConversationWorkspaceInput| !e.path.trim().is_empty() && e.origin.as_deref() != Some("removed");
    let primary_index = entries.iter().position(|e| is_visible(e) && e.is_primary)
        .or_else(|| entries.iter().position(is_visible));
    for (idx, item) in entries.iter().enumerate() {
        let trimmed = item.path.trim();
        if trimmed.is_empty() {
            continue;
        }
        let slot_key = item
            .slot_key
            .as_deref()
            .map(normalize_slot_key)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| normalize_slot_key(trimmed));
        let is_primary = primary_index == Some(idx);
        let origin = item.origin.as_deref().unwrap_or("override");
        let sort_order = if item.sort_order > 0 { item.sort_order } else { idx as i64 };
        conn.execute(
            "INSERT INTO conversation_workspace (conversation_id, slot_key, path, worktree_id, is_primary, sort_order, origin, trusted, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, CURRENT_TIMESTAMP)
             ON CONFLICT(conversation_id, slot_key) DO UPDATE SET
                 path = excluded.path,
                 worktree_id = excluded.worktree_id,
                 is_primary = excluded.is_primary,
                 sort_order = excluded.sort_order,
                 origin = excluded.origin,
                 trusted = excluded.trusted,
                 updated_at = CURRENT_TIMESTAMP",
            params![
                conversation_id,
                slot_key,
                trimmed,
                item.worktree_id,
                if is_primary { 1 } else { 0 },
                sort_order,
                origin,
                if item.trusted { 1 } else { 0 },
            ],
        )?;
    }
    Ok(())
}

pub fn get_applied_workspace(
    conn: &Connection,
    conversation_id: i64,
) -> Result<Option<ConversationWorkspaceApplied>> {
    conn.query_row(
        "SELECT conversation_id, primary_cwd, additional_dirs_json, COALESCE(applied_at, '')
         FROM conversation_workspace_applied WHERE conversation_id = ?1",
        params![conversation_id],
        |row| {
            let raw_json: String = row.get(2)?;
            let additional_dirs: Vec<String> =
                serde_json::from_str(&raw_json).unwrap_or_default();
            Ok(ConversationWorkspaceApplied {
                conversation_id: row.get(0)?,
                primary_cwd: row.get(1)?,
                additional_dirs,
                applied_at: row.get(3)?,
            })
        },
    )
    .optional()
}

pub fn set_applied_workspace(
    conn: &Connection,
    conversation_id: i64,
    primary_cwd: &str,
    additional_dirs: &[String],
) -> Result<()> {
    let json = serde_json::to_string(additional_dirs).unwrap_or_else(|_| "[]".to_string());
    conn.execute(
        "INSERT INTO conversation_workspace_applied (conversation_id, primary_cwd, additional_dirs_json, applied_at)
         VALUES (?1, ?2, ?3, CURRENT_TIMESTAMP)
         ON CONFLICT(conversation_id) DO UPDATE SET
             primary_cwd = excluded.primary_cwd,
             additional_dirs_json = excluded.additional_dirs_json,
             applied_at = CURRENT_TIMESTAMP",
        params![conversation_id, primary_cwd, json],
    )?;
    Ok(())
}

pub fn is_path_trusted_by_conversation_workspace(
    conn: &Connection,
    conversation_id: i64,
    target_path: &Path,
) -> Result<bool> {
    let records = list_conversation_workspaces(conn, conversation_id)?;
    for rec in records {
        if rec.trusted && rec.origin != "removed" {
            if crate::utils::path_utils::is_path_under_trusted(target_path, Path::new(&rec.path)) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn row_to_worktree(row: &rusqlite::Row<'_>) -> Result<GitWorktreeRecord> {
    Ok(GitWorktreeRecord {
        id: row.get(0)?,
        repo_root: row.get(1)?,
        path: row.get(2)?,
        branch: row.get(3)?,
        base_ref: row.get(4)?,
        created_branch: row.get::<_, i64>(5)? != 0,
        created_in: row.get(6)?,
        created_in_id: row.get(7)?,
        created_at: row.get(8)?,
    })
}

fn row_to_conversation_workspace(row: &rusqlite::Row<'_>) -> Result<ConversationWorkspaceRecord> {
    Ok(ConversationWorkspaceRecord {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        slot_key: row.get(2)?,
        path: row.get(3)?,
        worktree_id: row.get(4)?,
        is_primary: row.get::<_, i64>(5)? != 0,
        sort_order: row.get(6)?,
        origin: row.get(7)?,
        trusted: row.get::<_, i64>(8)? != 0,
        updated_at: row.get(9)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE conversation (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT);",
        )
        .unwrap();
        schema(&conn).unwrap();
        conn
    }

    #[test]
    fn hidden_workspace_stays_removed_until_readded() {
        let conn = test_conn();
        conn.execute("INSERT INTO conversation (id) VALUES (1)", []).unwrap();
        let mut workspace: ConversationWorkspaceInput = serde_json::from_value(serde_json::json!({
            "path": "/repo/lib", "origin": "removed"
        })).unwrap();
        replace_conversation_workspaces(&conn, 1, std::slice::from_ref(&workspace)).unwrap();
        replace_conversation_workspaces(&conn, 1, &[]).unwrap();
        let rows = list_conversation_workspaces(&conn, 1).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].origin, "removed");
        assert!(!rows[0].is_primary);

        workspace.origin = Some("added".into());
        workspace.trusted = true;
        replace_conversation_workspaces(&conn, 1, &[workspace]).unwrap();
        let rows = list_conversation_workspaces(&conn, 1).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].origin, "added");
        assert!(rows[0].trusted);
    }

    #[test]
    fn schema_is_idempotent_and_roundtrips_worktree_and_workspaces() {
        let conn = test_conn();
        schema(&conn).unwrap();
        conn.execute("INSERT INTO conversation (id, name) VALUES (10, 'c10')", []).unwrap();

        let wt = insert_worktree(
            &conn,
            "/repo/aipp",
            "/repo/aipp.worktrees/aipp-feat",
            "aipp/feat",
            Some("origin/main"),
            true,
            "group",
            42,
        )
        .unwrap();
        assert_eq!(wt.branch, "aipp/feat");
        assert!(wt.created_branch);

        let found = find_worktree_by_path(&conn, "/repo/aipp.worktrees/aipp-feat").unwrap();
        assert_eq!(found.as_ref().map(|w| w.id), Some(wt.id));

        upsert_conversation_workspace(
            &conn,
            10,
            &normalize_slot_key("/repo/aipp"),
            &wt.path,
            Some(wt.id),
            true,
            0,
            "override",
            true,
        )
        .unwrap();
        upsert_conversation_workspace(
            &conn,
            10,
            &normalize_slot_key("/repo/helper"),
            "/repo/helper",
            None,
            false,
            1,
            "added",
            false,
        )
        .unwrap();

        let list = list_conversation_workspaces(&conn, 10).unwrap();
        assert_eq!(list.len(), 2);
        assert!(list[0].is_primary);
        assert_eq!(list[0].worktree_id, Some(wt.id));
        assert!(list[0].trusted);
        assert!(!list[1].is_primary);

        set_applied_workspace(&conn, 10, &wt.path, &["/repo/helper".to_string()]).unwrap();
        let applied = get_applied_workspace(&conn, 10).unwrap().unwrap();
        assert_eq!(applied.primary_cwd, wt.path);
        assert_eq!(applied.additional_dirs, vec!["/repo/helper".to_string()]);

        // Deleting worktree reverts slots referencing it, preserving unrelated slots.
        delete_worktree_record(&conn, wt.id).unwrap();
        assert!(get_worktree(&conn, wt.id).unwrap().is_none());
        let after = list_conversation_workspaces(&conn, 10).unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].path, "/repo/helper");
    }
}
