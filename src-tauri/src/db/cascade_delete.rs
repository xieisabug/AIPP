//! Explicit ownership cleanup shared by repositories and remote tombstones.
//! Existing profiles need no table rebuild and work with foreign_keys ON or OFF.
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;

use rusqlite::{Connection, Result};

fn diagnostic(message: impl Into<String>) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::other(message.into())))
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Only attach existing siblings of a recognized business DB. In-memory tests
/// can attach in-memory peers explicitly; offline recovery only sees its copies.
fn attach_related(conn: &Connection, table: &str) -> Result<()> {
    let databases: Vec<(String, String)> = conn.prepare("PRAGMA database_list")?
        .query_map([], |r| Ok((r.get(1)?, r.get(2)?)))?
        .collect::<Result<_>>()?;
    let Some((_, main)) = databases.iter().find(|(name, _)| name == "main") else { return Ok(()); };
    let main = Path::new(main);
    let known = ["assistant.db", "conversation.db", "mcp.db", "llm.db", "plugin.db", "artifacts.db"];
    if !main.file_name().and_then(|s| s.to_str()).is_some_and(|s| known.contains(&s)) {
        return Ok(());
    }
    let peers: &[&str] = match table {
        "assistant" => &["conversation", "plugin", "artifacts"],
        // 删除管家定时任务会连带它隐藏保留的运行会话。
        "conversation" | "message" | "scheduled_task" => &["mcp", "plugin"],
        "mcp_server" | "mcp_server_tool" => &["assistant"],
        "llm_provider" => &["assistant", "conversation"],
        "llm_model" => &["conversation"],
        _ => &[],
    };
    let parent = main.parent().expect("business DB has a parent");
    for peer in peers {
        let path = parent.join(format!("{peer}.db"));
        let alias = format!("aipp_delete_{peer}");
        if databases.iter().any(|(_, file)| Path::new(file) == path) || !path.exists() {
            continue;
        }
        // Never create a missing DB as a side effect of deleting a record.
        conn.execute(&format!("ATTACH DATABASE ?1 AS {}", quote(&alias)), [path.to_string_lossy().as_ref()])?;
    }
    Ok(())
}

/// SQLite's super-journal provides crash atomicity only for durable rollback
/// journals. Prepare before an outer importer transaction starts; never silently
/// continue in WAL when another connection prevents the transition.
pub(crate) struct JournalGuard<'a> {
    conn: &'a Connection,
    restore: Vec<(String, String, i64)>,
}
impl Drop for JournalGuard<'_> {
    fn drop(&mut self) {
        for (schema, mode, synchronous) in self.restore.iter().rev() {
            let result = (|| -> Result<()> {
                let actual: String = self.conn.query_row(&format!("PRAGMA {}.journal_mode={mode}", quote(schema)), [], |r| r.get(0))?;
                if actual != *mode {
                    return Err(diagnostic(format!("requested journal_mode={mode}, got {actual}")));
                }
                self.conn.execute_batch(&format!("PRAGMA {}.synchronous={synchronous}", quote(schema)))
            })();
            if let Err(error) = result {
                // Keeping DELETE/EXTRA is safe; only the concurrency preference
                // failed to restore. Do not claim the committed delete failed.
                tracing::warn!(%schema, %error, "Could not restore database journal preference after cascade");
            }
        }
    }
}

fn persistent_schemas(conn: &Connection) -> Result<Vec<String>> {
    conn.prepare("PRAGMA database_list")?.query_map([], |row| {
        Ok((row.get::<_, String>(1)?, row.get::<_, String>(2)?))
    })?.filter_map(|row| match row {
        Ok((schema, file)) if !file.is_empty() && schema != "temp" => Some(Ok(schema)),
        Ok(_) => None,
        Err(error) => Some(Err(error)),
    }).collect()
}

pub(crate) fn prepare_transaction<'a>(conn: &'a Connection, table: &str) -> Result<JournalGuard<'a>> {
    attach_related(conn, table)?;
    let schemas = persistent_schemas(conn)?;
    prepare_schemas(conn, schemas)
}

fn prepare_schemas(conn: &Connection, schemas: Vec<String>) -> Result<JournalGuard<'_>> {
    let mut guard = JournalGuard { conn, restore: Vec::new() };
    if schemas.is_empty() { return Ok(guard); }
    if !schemas.iter().any(|s| s == "main") {
        return Err(diagnostic("跨库删除需要持久化 main 数据库，无法保证崩溃原子性"));
    }
    if schemas.len() < 2 || !conn.is_autocommit() { return Ok(guard); }
    for schema in schemas {
        let mode: String = conn.query_row(&format!("PRAGMA {}.journal_mode", quote(&schema)), [], |r| r.get(0))?;
        let synchronous: i64 = conn.query_row(&format!("PRAGMA {}.synchronous", quote(&schema)), [], |r| r.get(0))?;
        let actual = match conn.query_row(&format!("PRAGMA {}.journal_mode=DELETE", quote(&schema)), [], |r| r.get::<_, String>(0)) {
            Ok(actual) => actual,
            // Leaving WAL needs exclusive access; the running app always keeps
            // other connections open, so this fails immediately. WAL stays
            // durable per database and the savepoint still rolls back runtime
            // errors; only a crash mid-commit may leave databases out of step.
            Err(error) if mode == "wal" && is_busy(&error) => {
                tracing::warn!(%schema, %error, "Cascade delete continues in WAL; cross-database crash atomicity is not guaranteed");
                continue;
            }
            Err(e) => return Err(diagnostic(format!("跨库删除准备失败：{schema} 切换回滚日志失败，尚未删除数据：{e}"))),
        };
        guard.restore.push((schema.clone(), mode, synchronous));
        if actual == "wal" {
            continue;
        }
        if actual != "delete" {
            return Err(diagnostic(format!("跨库删除准备失败：{schema} journal_mode={actual}，需要 DELETE；尚未删除数据")));
        }
        conn.execute_batch(&format!("PRAGMA {}.synchronous=EXTRA", quote(&schema)))?;
    }
    Ok(guard)
}

fn is_busy(error: &rusqlite::Error) -> bool {
    matches!(error, rusqlite::Error::SqliteFailure(e, _)
        if matches!(e.code, rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked))
}

fn lock_and_verify_journals(conn: &Connection) -> Result<()> {
    let schemas = persistent_schemas(conn)?;
    verify_schemas(conn, &schemas)
}

fn verify_schemas(conn: &Connection, schemas: &[String]) -> Result<()> {
    if !schemas.is_empty() && !schemas.iter().any(|s| s == "main") {
        return Err(diagnostic("跨库删除需要持久化 main 数据库"));
    }
    if schemas.len() < 2 { return Ok(()); }
    for schema in schemas {
        // Take each database's write lock before checking its mode. This closes
        // the race with another connection switching the mode after preparation.
        let version: i64 = conn.query_row(&format!("PRAGMA {}.user_version", quote(schema)), [], |r| r.get(0))?;
        conn.execute_batch(&format!("PRAGMA {}.user_version={version}", quote(schema)))?;
        let mode: String = conn.query_row(&format!("PRAGMA {}.journal_mode", quote(schema)), [], |r| r.get(0))?;
        let sync: i64 = conn.query_row(&format!("PRAGMA {}.synchronous", quote(schema)), [], |r| r.get(0))?;
        // WAL is the busy fallback from preparation: durable per database.
        let durable = mode == "wal" || (mode == "delete" && sync >= 3);
        if !schemas.iter().any(|s| s == "main") || !durable {
            return Err(diagnostic(format!("跨库删除事务未安全准备：{schema} journal_mode={mode}, synchronous={sync}；请在外层事务开始前准备 DELETE/EXTRA")));
        }
    }
    Ok(())
}

struct RollbackOnDrop<'a> {
    conn: &'a Connection,
    committed: bool,
}
impl Drop for RollbackOnDrop<'_> {
    fn drop(&mut self) {
        if !self.committed {
            if let Err(error) = self.conn.execute_batch("ROLLBACK TO aipp_cascade_delete; RELEASE aipp_cascade_delete;") {
                tracing::error!(%error, "Failed to roll back cascade deletion");
            }
        }
    }
}

/// Savepoints also work when an importer already owns the outer transaction.
fn atomic<T>(conn: &Connection, f: impl FnOnce() -> Result<T>) -> Result<T> {
    conn.execute_batch("SAVEPOINT aipp_cascade_delete")?;
    let mut guard = RollbackOnDrop { conn, committed: false };
    match lock_and_verify_journals(conn).and_then(|_| f()) {
        Ok(value) => {
            conn.execute_batch("RELEASE aipp_cascade_delete")?;
            guard.committed = true;
            Ok(value)
        }
        Err(error) => {
            conn.execute_batch("ROLLBACK TO aipp_cascade_delete; RELEASE aipp_cascade_delete;")
                .map_err(|rollback| diagnostic(format!("{error}; rollback failed: {rollback}")))?;
            guard.committed = true;
            Err(error)
        }
    }
}

#[derive(Debug)]
pub(crate) struct DeletedRow {
    pub table: String,
    pub id: i64,
}

struct Tables<'a> {
    conn: &'a Connection,
    names: HashMap<String, String>,
    columns: HashMap<String, Vec<String>>,
    deleted: RefCell<Vec<DeletedRow>>,
}
impl<'a> Tables<'a> {
    fn new(conn: &'a Connection) -> Result<Self> {
        let schemas: Vec<String> = conn.prepare("PRAGMA database_list")?
            .query_map([], |r| r.get(1))?.collect::<Result<_>>()?;
        let mut result = Self { conn, names: HashMap::new(), columns: HashMap::new(), deleted: RefCell::new(Vec::new()) };
        for schema in schemas.into_iter().filter(|s| s == "main" || s.starts_with("aipp_delete_")) {
            let tables: Vec<String> = conn.prepare(&format!("SELECT name FROM {}.sqlite_master WHERE type='table'", quote(&schema)))?
                .query_map([], |r| r.get(0))?.collect::<Result<_>>()?;
            for table in tables {
                let columns = conn.prepare(&format!("PRAGMA {}.table_xinfo({})", quote(&schema), quote(&table)))?
                    .query_map([], |r| r.get(1))?.collect::<Result<Vec<String>>>()?;
                result.columns.entry(table.clone()).or_insert(columns);
                result.names.entry(table.clone()).or_insert_with(|| format!("{}.{}", quote(&schema), quote(&table)));
            }
        }
        Ok(result)
    }

    fn has(&self, table: &str, column: &str) -> bool {
        self.columns.get(table).is_some_and(|cols| cols.iter().any(|c| c == column))
    }

    fn remove(&self, table: &str, predicate: &str, id: i64) -> Result<()> {
        if let Some(name) = self.names.get(table) {
            if self.has(table, "id") {
                for row_id in self.ids(table, predicate, id)? {
                    self.deleted.borrow_mut().push(DeletedRow { table: table.into(), id: row_id });
                }
            }
            self.conn.execute(&format!("DELETE FROM {name} WHERE {predicate}"), [id])
                .map_err(|e| diagnostic(format!("delete {table}: {e}")))?;
        }
        Ok(())
    }

    fn update(&self, table: &str, column: &str, value: &str, predicate: &str, id: i64) -> Result<()> {
        if self.has(table, column) {
            let name = &self.names[table];
            self.conn.execute(&format!("UPDATE {name} SET {}={value} WHERE {predicate}", quote(column)), [id])
                .map_err(|e| diagnostic(format!("clear {table}.{column}: {e}")))?;
        }
        Ok(())
    }

    fn ids(&self, table: &str, predicate: &str, id: i64) -> Result<Vec<i64>> {
        let Some(name) = self.names.get(table) else { return Ok(Vec::new()); };
        self.conn.prepare(&format!("SELECT id FROM {name} WHERE {predicate}"))?
            .query_map([id], |r| r.get(0))?.collect()
    }

    fn calls(&self, predicate: &str, id: i64) -> Result<()> {
        if let Some(calls) = self.names.get("mcp_tool_call") {
            self.remove("app_tool_call_binding", &format!("call_id IN (SELECT id FROM {calls} WHERE {predicate})"), id)?;
            self.remove("tool_review_log", &format!("mcp_tool_call_id IN (SELECT id FROM {calls} WHERE {predicate})"), id)?;
            self.remove("mcp_tool_call", predicate, id)?;
        }
        Ok(())
    }

    fn messages(&self, predicate: &str, id: i64) -> Result<()> {
        let Some(messages) = self.names.get("message") else { return Ok(()); };
        let ids = format!("SELECT id FROM {messages} WHERE {predicate}");
        for (table, column) in [("message_attachment", "message_id"),
            ("external_channel_message_link", "local_message_id"),
            ("external_channel_message_delivery", "local_message_id"), ("PluginHookAuditLog", "message_id")] {
            self.remove(table, &format!("{column} IN ({ids})"), id)?;
        }
        if self.names.contains_key("mcp_tool_call") {
            let mut references = Vec::new();
            for column in ["message_id", "assistant_message_id"] {
                if self.has("mcp_tool_call", column) { references.push(format!("{column} IN ({ids})")); }
            }
            if !references.is_empty() { self.calls(&references.join(" OR "), id)?; }
        }
        self.update("message", "parent_id", "NULL", &format!("parent_id IN ({ids})"), id)?;
        for column in ["handoff_message_id", "final_message_id"] {
            self.update("butler_task_result", column, "NULL", &format!("{column} IN ({ids})"), id)?;
        }
        self.update("scheduled_task_run", "final_message_id", "NULL", &format!("final_message_id IN ({ids})"), id)?;
        // Relay cursors are watermarks, not ownership references. Retain them
        // when an individual message disappears to avoid replaying old replies.
        self.remove("message", predicate, id)
    }

    fn conversation(&self, id: i64) -> Result<()> {
        self.messages("conversation_id=?1", id)?;
        self.calls("conversation_id=?1", id)?;
        for table in ["tool_review_log", "conversation_mcp_loaded_tool", "PluginHookAuditLog",
            "external_channel_message_delivery", "external_channel_relay_scope", "external_channel_message_link",
            "acp_session", "queued_conversation_message", "conversation_summary", "conversation_todo",
            "model_usage_record", "butler_goal", "butler_goal_turn", "butler_goal_question"] {
            self.remove(table, "conversation_id=?1", id)?;
        }
        self.remove("butler_task_result", "task_conversation_id=?1", id)?;
        self.remove("butler_task_definition", "task_conversation_id=?1 OR butler_conversation_id=?1", id)?;
        self.remove("butler_main_state", "butler_conversation_id=?1", id)?;
        // 删除普通聊天保留已保存的记忆（来源显示为已删除）；删除群聊则群记忆失去归属，一并删除。
        self.remove("butler_memory", "scope_type='group' AND scope_id=?1", id)?;
        // Main conversations have no user-facing delete. A remote tombstone
        // detaches surviving children instead of recursively erasing history.
        self.update("conversation", "parent_butler_conversation_id", "NULL", "parent_butler_conversation_id=?1", id)?;
        self.update("scheduled_task", "butler_conversation_id", "NULL", "butler_conversation_id=?1", id)?;
        // 投递会话被删除：任务暂停并写明原因，用户换一个投递位置后再恢复。
        if self.has("scheduled_task", "deliver_conversation_id") && self.has("scheduled_task", "paused_reason") {
            let name = &self.names["scheduled_task"];
            self.conn.execute(
                &format!("UPDATE {name} SET is_enabled=0, paused_reason='投递会话已删除，请改到其他位置后恢复', deliver_conversation_id=NULL WHERE deliver_conversation_id=?1"),
                [id],
            ).map_err(|e| diagnostic(format!("pause scheduled tasks delivering to conversation {id}: {e}")))?;
        }
        self.remove("conversation", "id=?1", id)
    }

    fn assistant(&self, id: i64) -> Result<()> {
        if let Some(tasks) = self.names.get("scheduled_task") {
            let tasks: Vec<String> = self.conn.prepare(&format!("SELECT id, name FROM {tasks} WHERE assistant_id=?1 ORDER BY id"))?
                .query_map([id], |r| Ok(format!("{} (ID: {})", r.get::<_, String>(1)?, r.get::<_, i64>(0)?)))?
                .collect::<Result<_>>()?;
            if !tasks.is_empty() {
                return Err(diagnostic(format!("无法删除助手 {id}：以下定时任务仍在使用，请先更换助手或删除任务：{}", tasks.join("、"))));
            }
        }
        if let Some(queue) = self.names.get("queued_conversation_message") {
            let pending: Vec<String> = self.conn.prepare(&format!("SELECT id, conversation_id FROM {queue} WHERE assistant_id=?1 ORDER BY id"))?
                .query_map([id], |r| Ok(format!("消息 {}（对话 {}）", r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
                .collect::<Result<_>>()?;
            if !pending.is_empty() {
                return Err(diagnostic(format!("无法删除助手 {id}：仍有排队或派发中的请求，请先处理：{}", pending.join("、"))));
            }
        }
        // Some legacy profiles do not have quick assistant 1 yet.
        let quick_exists = self.conn.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {} WHERE id=1 AND id!=?1)", self.names["assistant"]), [id], |r| r.get::<_, bool>(0))?;
        // 私有记忆随助手删除，不转给接手会话的默认助手；全局与群记忆保留。
        self.remove("butler_memory", "scope_type='assistant' AND scope_id=?1", id)?;
        // 转移历史前先退出当前私聊，避免替代快速使用助手的会话或接收后续投递。
        if self.has("conversation", "conversation_kind") {
            let contact = "assistant_id=?1 AND conversation_kind='butler_contact'";
            self.update("conversation", "recovered_contact", "1", contact, id)?;
            self.update("conversation", "conversation_kind", "'butler_contact_archive'", contact, id)?;
        }
        self.update("conversation", "assistant_id", if quick_exists { "1" } else { "NULL" }, "assistant_id=?1", id)?;
        self.update("artifacts_collection", "assistant_id", "NULL", "assistant_id=?1", id)?;
        self.remove("PluginAssistantConfigurations", "assistant_id=?1", id)?;
        for table in ["assistant_prompt_param", "assistant_type_profile", "assistant_model_config", "assistant_model", "assistant_prompt",
            "assistant_mcp_tool_config", "assistant_mcp_config", "assistant_skill_config", "assistant_workspace", "assistant_summary"] {
            self.remove(table, "assistant_id=?1", id)?;
        }
        self.remove("assistant", "id=?1", id)
    }

    fn tool(&self, id: i64, preserve_loaded: bool) -> Result<()> {
        self.remove("assistant_mcp_tool_config", "mcp_tool_id=?1", id)?;
        self.remove("mcp_tool_catalog", "tool_id=?1", id)?;
        if preserve_loaded {
            self.update("conversation_mcp_loaded_tool", "status", "'invalid_deleted'", "tool_id=?1", id)?;
            self.update("conversation_mcp_loaded_tool", "invalid_reason", "'Tool no longer exists'", "tool_id=?1", id)?;
        } else {
            self.remove("conversation_mcp_loaded_tool", "tool_id=?1", id)?;
        }
        self.remove("mcp_server_tool", "id=?1", id)
    }

    fn provider(&self, id: i64) -> Result<()> {
        // Preserve assistant model slots/configuration, with the existing
        // explicit unbound state. Never select a replacement provider/model.
        self.update("assistant_type_profile", "provider_id", "NULL", "provider_id=?1", id)?;
        if let Some(models) = self.names.get("assistant_model") {
            self.conn.execute(&format!("UPDATE {models} SET provider_id=0, model_code='', alias='' WHERE provider_id=?1"), [id])?;
        }
        for model in self.ids("llm_model", "llm_provider_id=?1", id)? { self.model(model)?; }
        self.remove("llm_provider_config", "llm_provider_id=?1", id)?;
        self.remove("llm_model_request_mode_preference", "llm_provider_id=?1", id)?;
        self.remove("llm_provider", "id=?1", id)
    }

    fn model(&self, id: i64) -> Result<()> {
        if self.names.contains_key("llm_model_request_mode_preference") {
            let models = &self.names["llm_model"];
            self.remove("llm_model_request_mode_preference", &format!("(llm_provider_id, model_code) IN (SELECT llm_provider_id, code FROM {models} WHERE id=?1)"), id)?;
        }
        self.update("message", "llm_model_id", "NULL", "llm_model_id=?1", id)?;
        self.update("model_usage_record", "llm_model_id", "NULL", "llm_model_id=?1", id)?;
        self.remove("llm_model", "id=?1", id)
    }

    fn delete(&self, table: &str, id: i64) -> Result<()> {
        match table {
            "assistant" => self.assistant(id),
            "conversation" => self.conversation(id),
            "message" => self.messages("id=?1", id),
            "assistant_prompt" => {
                self.remove("assistant_prompt_param", "assistant_prompt_id=?1", id)?;
                self.remove(table, "id=?1", id)
            }
            "assistant_model" => {
                self.remove("assistant_model_config", "assistant_model_id=?1", id)?;
                self.remove(table, "id=?1", id)
            }
            "llm_provider" => self.provider(id),
            "llm_model" => self.model(id),
            "mcp_server_tool" => self.tool(id, false),
            "mcp_server" => {
                // Refresh can retain snapshots for tools whose definitions are
                // already gone. Their captured server name still identifies
                // the deleted service (server names are unique).
                if self.has("conversation_mcp_loaded_tool", "loaded_server_name") && self.has("mcp_server", "name") {
                    self.remove("conversation_mcp_loaded_tool", &format!("loaded_server_name IN (SELECT name FROM {} WHERE id=?1)", self.names["mcp_server"]), id)?;
                }
                for tool in self.ids("mcp_server_tool", "server_id=?1", id)? { self.tool(tool, false)?; }
                self.calls("server_id=?1", id)?;
                self.remove("assistant_mcp_config", "mcp_server_id=?1", id)?;
                for child in ["mcp_server_resource", "mcp_server_prompt", "mcp_server_capability_epoch_catalog", "mcp_tool_catalog", "app_connection"] {
                    self.remove(child, "server_id=?1", id)?;
                }
                self.remove(table, "id=?1", id)
            }
            "Plugins" => {
                for child in ["PluginData", "PluginConfigurations", "PluginStatus", "PluginHookRegistration",
                    "PluginHookAuditLog", "PluginAssistantConfigurations", "PluginRuntime"] {
                    self.remove(child, "plugin_id=?1", id)?;
                }
                self.remove(table, "plugin_id=?1", id)
            }
            "scheduled_task" => {
                // 管家定时任务隐藏保留的运行会话只为引用展示存在，随任务删除；用户可见的运行会话保留。
                if self.has("scheduled_task_run", "conversation_id") && self.has("conversation", "conversation_kind") {
                    let hidden: Vec<i64> = self.conn.prepare(&format!(
                        "SELECT c.id FROM {} c JOIN {} r ON r.conversation_id=c.id
                          WHERE r.task_id=?1 AND c.conversation_kind='scheduled_run'",
                        self.names["conversation"], self.names["scheduled_task_run"],
                    ))?.query_map([id], |r| r.get(0))?.collect::<Result<_>>()?;
                    for conversation in hidden {
                        self.conversation(conversation)?;
                    }
                }
                self.remove("scheduled_task_log", "task_id=?1", id)?;
                self.remove("scheduled_task_run", "task_id=?1", id)?;
                self.remove(table, "id=?1", id)
            }
            _ => self.remove(table, "id=?1", id),
        }
    }
}

/// Called inside the prepared message transaction. Reuse one schema scan for
/// all reasoning, reply, tool-result and checkpoint rows in this deletion.
pub(super) fn delete_chat_rows(conn: &Connection, conversation: i64, ids: &std::collections::HashSet<i64>) -> Result<()> {
    let tables = Tables::new(conn)?;
    if let Some(calls) = tables.names.get("mcp_tool_call") {
        let busy: bool = conn.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {calls}
            WHERE conversation_id=?1 AND status IN ('pending','executing'))"), [conversation], |r| r.get(0))?;
        if busy { return Err(diagnostic("工具正在执行或等待确认，请结束后再删除消息")); }
    }
    for &id in ids {
        tables.messages("id=?1", id)?;
    }
    Ok(())
}

pub(crate) fn delete(conn: &Connection, table: &str, id: i64) -> Result<()> {
    delete_tracked(conn, table, id).map(|_| ())
}

/// Return deleted identities for the coordinated sync metadata transaction.
pub(crate) fn delete_tracked(conn: &Connection, table: &str, id: i64) -> Result<Vec<DeletedRow>> {
    let _journals = prepare_transaction(conn, table).map_err(|e| diagnostic(format!("delete {table} id={id}: prepare databases: {e}")))?;
    atomic(conn, || {
        let tables = Tables::new(conn)?;
        if !tables.names.contains_key(table) { return Err(diagnostic(format!("missing table {table}"))); }
        tables.delete(table, id)?;
        Ok(tables.deleted.into_inner())
    }).map_err(|e| diagnostic(format!("delete {table} id={id}: {e}")))
}

/// Used for prompt/model replacement too: children must disappear before parents.
pub(crate) fn delete_by_owner(conn: &Connection, table: &str, column: &str, owner: i64) -> Result<()> {
    let _journals = prepare_transaction(conn, table)?;
    atomic(conn, || {
        let tables = Tables::new(conn)?;
        for id in tables.ids(table, &format!("{}=?1", quote(column)), owner)? { tables.delete(table, id)?; }
        Ok(())
    })
}

/// A refresh retains invalid loaded-tool snapshots so the UI can explain why
/// the capability disappeared. Explicit service/tool deletion removes them.
pub(crate) fn remove_missing_tools(conn: &Connection, server: i64, keep: &[String]) -> Result<usize> {
    let _journals = prepare_transaction(conn, "mcp_server_tool")?;
    atomic(conn, || {
        let tables = Tables::new(conn)?;
        let name = &tables.names["mcp_server_tool"];
        let rows: Vec<(i64, String)> = conn.prepare(&format!("SELECT id, tool_name FROM {name} WHERE server_id=?1"))?
            .query_map([server], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_>>()?;
        let mut removed = 0;
        for (id, name) in rows {
            if !keep.contains(&name) { tables.tool(id, true)?; removed += 1; }
        }
        Ok(removed)
    })
}

/// Older profiles may predate the request-mode preference table.
pub(crate) fn delete_model_preferences(conn: &Connection, provider: i64, code: Option<&str>) -> Result<()> {
    let tables = Tables::new(conn)?;
    if let Some(preferences) = tables.names.get("llm_model_request_mode_preference") {
        match code {
            Some(code) => conn.execute(&format!("DELETE FROM {preferences} WHERE llm_provider_id=?1 AND model_code=?2"), rusqlite::params![provider, code])?,
            None => conn.execute(&format!("DELETE FROM {preferences} WHERE llm_provider_id=?1"), [provider])?,
        };
    }
    Ok(())
}

/// Attach before taking the write locks used to check for historical references.
pub(crate) fn attach_model_history(conn: &Connection) -> Result<()> {
    attach_related(conn, "llm_model")
}

pub(crate) fn model_history_needs_cleanup(conn: &Connection, removed: &[i64]) -> Result<bool> {
    let tables = Tables::new(conn)?;
    if !tables.has("message", "llm_model_id") { return Ok(false); }
    // Historical messages can number in the thousands. Scan the table once
    // even when the user deselects many models in one operation.
    let ids = serde_json::to_string(removed).map_err(|e| diagnostic(e.to_string()))?;
    conn.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {} WHERE llm_model_id IN
        (SELECT value FROM json_each(?1)))", tables.names["message"]), [ids], |row| row.get(0))
}

/// A model-list replacement must retain preferences for the surviving codes.
pub(crate) fn prune_model_preferences(conn: &Connection, provider: i64) -> Result<()> {
    conn.execute("DELETE FROM llm_model_request_mode_preference WHERE llm_provider_id=?1 AND NOT EXISTS
        (SELECT 1 FROM llm_model WHERE llm_model.llm_provider_id=llm_model_request_mode_preference.llm_provider_id
         AND llm_model.code=llm_model_request_mode_preference.model_code)", [provider])?;
    Ok(())
}

/// Attach before opening the transaction, including model list replacements.
pub(crate) fn with_transaction<T>(conn: &Connection, table: &str, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let _journals = prepare_transaction(conn, table)?;
    atomic(conn, f)
}

#[cfg(test)]
#[path = "tests/cascade_journal_tests.rs"]
mod journal_tests;
