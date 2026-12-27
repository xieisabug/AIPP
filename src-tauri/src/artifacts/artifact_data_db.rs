use rusqlite::{fallible_iterator::FallibleIterator, Connection, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::Manager;

/// 管理 Artifact 独立数据库
/// 每个 db_id 对应一个独立的 SQLite 数据库文件
pub struct ArtifactDataDatabase {
    pub conn: Connection,
    managed_transaction: Arc<AtomicBool>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<JsonValue>>,
    pub row_count: usize,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ExecuteResult {
    pub rows_affected: usize,
    pub last_insert_rowid: i64,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Statement {
    pub sql: String,
    #[serde(default)]
    pub params: Vec<JsonValue>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct TableInfo {
    pub name: String,
    pub sql: String,
}

impl ArtifactDataDatabase {
    /// 获取 artifact 数据目录
    fn get_artifact_data_dir(app_handle: &tauri::AppHandle) -> Result<PathBuf, String> {
        let app_dir = app_handle.path().app_data_dir().map_err(|e| e.to_string())?;
        let data_path = app_dir.join("artifact_data");
        std::fs::create_dir_all(&data_path).map_err(|e| e.to_string())?;
        Ok(data_path)
    }

    /// 验证 db_id 是否合法（防止路径注入）
    pub(super) fn validate_db_id(db_id: &str) -> Result<(), String> {
        if db_id.is_empty() {
            return Err("db_id cannot be empty".to_string());
        }
        if db_id.len() > 64 {
            return Err("db_id too long (max 64 characters)".to_string());
        }
        // 只允许字母、数字、下划线、连字符
        if !db_id.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-') {
            return Err("db_id can only contain alphanumeric characters, underscores, and hyphens"
                .to_string());
        }
        Ok(())
    }

    /// 打开或创建指定 db_id 的数据库
    pub fn new(app_handle: &tauri::AppHandle, db_id: &str) -> Result<Self, String> {
        Self::validate_db_id(db_id)?;

        let data_dir = Self::get_artifact_data_dir(app_handle)?;
        let db_path = data_dir.join(format!("{}.db", db_id));

        let conn =
            Connection::open(&db_path).map_err(|e| format!("Failed to open database: {}", e))?;

        // 启用 WAL 模式以提高并发性能
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000;")
            .map_err(|e| format!("Failed to set pragmas: {}", e))?;

        Self::with_write_authorizer(conn)
    }

    pub(super) fn open_read_only(app_handle: &tauri::AppHandle, db_id: &str) -> Result<Self, String> {
        Self::validate_db_id(db_id)?;
        let path = Self::get_artifact_data_dir(app_handle)?.join(format!("{db_id}.db"));
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("无法以只读方式打开此版本的数据库：{e}"))?;
        Self::with_read_only_authorizer(conn)
    }

    fn with_read_only_authorizer(mut conn: Connection) -> Result<Self, String> {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        conn.authorizer(Some(|context: AuthContext<'_>| match context.action {
            AuthAction::Select | AuthAction::Read { .. } | AuthAction::Recursive | AuthAction::Function { .. } => Authorization::Allow,
            AuthAction::Pragma { pragma_name, pragma_value } if
                matches!(pragma_name.to_ascii_lowercase().as_str(), "table_info" | "table_xinfo" | "table_list" | "index_list" | "index_info" | "index_xinfo" | "foreign_key_list")
                || (pragma_name.eq_ignore_ascii_case("user_version") && pragma_value.is_none()) => Authorization::Allow,
            _ => Authorization::Deny,
        })).map_err(|e| format!("无法设置制品数据库的只读权限：{e}"))?;
        Ok(Self { conn, managed_transaction: Arc::default() })
    }

    fn with_write_authorizer(mut conn: Connection) -> Result<Self, String> {
        use rusqlite::hooks::{AuthAction::*, AuthContext, Authorization};
        // rusqlite 需要独占连接才能安装授权回调。事务期间沿用同一回调。
        let managed_transaction = Arc::new(AtomicBool::new(false));
        let managed = Arc::clone(&managed_transaction);
        conn.authorizer(Some(move |context: AuthContext<'_>| {
            let allowed = match context.action {
                Attach { .. } | Detach { .. } | Unknown { .. } => false,
                CreateVtable { module_name, .. } | DropVtable { module_name, .. } =>
                    matches!(module_name.to_ascii_lowercase().as_str(), "fts3" | "fts4" | "fts5" | "rtree" | "rtree_i32"),
                Transaction { .. } | Savepoint { .. } => !managed.load(Ordering::Relaxed),
                Function { function_name } => !matches!(function_name.to_ascii_lowercase().as_str(), "load_extension" | "readfile" | "writefile"),
                Pragma { pragma_name, .. } => matches!(pragma_name.to_ascii_lowercase().as_str(),
                    "table_info" | "table_xinfo" | "table_list" | "index_list" | "index_info" |
                    "index_xinfo" | "foreign_key_list" | "foreign_keys" | "foreign_key_check" | "user_version"),
                _ => true,
            };
            if allowed { Authorization::Allow } else { Authorization::Deny }
        })).map_err(|e| format!("无法设置制品数据库的写入权限：{e}"))?;
        Ok(Self { conn, managed_transaction })
    }

    /// 所有参数化操作共用一个事务。调用方不能提前提交或回滚。
    pub fn transaction(&mut self, statements: &[Statement]) -> Result<Vec<ExecuteResult>, String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        // 仅在执行调用方 SQL 时禁止事务控制，出错时先恢复权限再由 tx 自动回滚。
        struct Reset<'a>(&'a AtomicBool);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Relaxed);
            }
        }
        let results = {
            self.managed_transaction.store(true, Ordering::Relaxed);
            let _reset = Reset(&self.managed_transaction);
            statements.iter()
                .map(|s| Self::execute_on(&tx, &s.sql, &s.params))
                .collect::<Result<Vec<_>, String>>()?
        };
        tx.commit().map_err(|e| e.to_string())?;
        Ok(results)
    }

    /// 执行查询语句 (SELECT)
    pub fn query(&self, sql: &str, params: Vec<JsonValue>) -> Result<QueryResult, String> {
        let mut stmt =
            self.conn.prepare(sql).map_err(|e| format!("Failed to prepare statement: {}", e))?;

        if !stmt.readonly() { return Err("查询只能读取数据".into()); }
        // 获取列名
        let columns: Vec<String> = stmt.column_names().map(str::to_owned).collect();

        // 转换参数
        let params_vec: Vec<Box<dyn rusqlite::ToSql>> =
            params.iter().map(|v| json_to_sql_param(v)).collect();

        let param_refs: Vec<&dyn rusqlite::ToSql> = params_vec.iter().map(|b| b.as_ref()).collect();

        // 执行查询
        let mut rows_data: Vec<Vec<JsonValue>> = Vec::new();
        let mut rows = stmt
            .query(param_refs.as_slice())
            .map_err(|e| format!("Failed to execute query: {}", e))?;

        while let Some(row) = rows.next().map_err(|e| format!("Failed to fetch row: {}", e))? {
            let mut row_data = Vec::new();
            for i in 0..columns.len() {
                let value = row_value_to_json(row, i)?;
                row_data.push(value);
            }
            rows_data.push(row_data);
        }

        let row_count = rows_data.len();
        Ok(QueryResult { columns, rows: rows_data, row_count })
    }

    /// 执行修改语句 (INSERT/UPDATE/DELETE/CREATE/DROP)
    pub fn execute(&self, sql: &str, params: Vec<JsonValue>) -> Result<ExecuteResult, String> {
        Self::execute_on(&self.conn, sql, &params)
    }

    fn execute_on(conn: &Connection, sql: &str, params: &[JsonValue]) -> Result<ExecuteResult, String> {
        let params_vec: Vec<_> = params.iter().map(json_to_sql_param).collect();
        let param_refs: Vec<&dyn rusqlite::ToSql> = params_vec.iter().map(|b| b.as_ref()).collect();
        let mut batch = rusqlite::Batch::new(conn, sql);
        let mut statement = batch.next().map_err(|e| e.to_string())?.ok_or("缺少 SQL 语句")?;
        if batch.next().map_err(|e| e.to_string())?.is_some() {
            return Err("每项写操作只接受一条 SQL 语句".into());
        }
        let rows_affected = statement
            .execute(param_refs.as_slice())
            .map_err(|e| format!("Failed to execute statement: {}", e))?;

        let last_insert_rowid = conn.last_insert_rowid();

        Ok(ExecuteResult { rows_affected, last_insert_rowid })
    }

    /// 批量执行语句（用于初始化表结构等）
    pub fn execute_batch(&self, sql: &str) -> Result<(), String> {
        self.conn.execute_batch(sql).map_err(|e| format!("Failed to execute batch: {}", e))
    }

    /// 获取数据库中所有表的信息
    pub fn get_tables(&self) -> Result<Vec<TableInfo>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT name, sql FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .map_err(|e| format!("Failed to prepare statement: {}", e))?;

        let tables = stmt
            .query_map([], |row| {
                Ok(TableInfo {
                    name: row.get(0)?,
                    sql: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                })
            })
            .map_err(|e| format!("Failed to query tables: {}", e))?
            .filter_map(|r| r.ok())
            .collect();

        Ok(tables)
    }

    /// 获取指定表的列信息
    pub fn get_table_columns(&self, table_name: &str) -> Result<Vec<String>, String> {
        let sql = format!("PRAGMA table_info(\"{}\")", table_name.replace('"', "\"\""));
        let mut stmt =
            self.conn.prepare(&sql).map_err(|e| format!("Failed to prepare statement: {}", e))?;

        let columns = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| format!("Failed to query columns: {}", e))?
            .filter_map(|r| r.ok())
            .collect();

        Ok(columns)
    }

    /// 检查数据库是否存在
    pub fn exists(app_handle: &tauri::AppHandle, db_id: &str) -> Result<bool, String> {
        Self::validate_db_id(db_id)?;
        let data_dir = Self::get_artifact_data_dir(app_handle)?;
        let db_path = data_dir.join(format!("{}.db", db_id));
        Ok(db_path.exists())
    }

    /// 删除数据库
    pub fn delete(app_handle: &tauri::AppHandle, db_id: &str) -> Result<(), String> {
        Self::validate_db_id(db_id)?;
        let data_dir = Self::get_artifact_data_dir(app_handle)?;
        let db_path = data_dir.join(format!("{}.db", db_id));

        if db_path.exists() {
            std::fs::remove_file(&db_path)
                .map_err(|e| format!("Failed to delete database: {}", e))?;
            // 也删除 WAL 和 SHM 文件
            let wal_path = data_dir.join(format!("{}.db-wal", db_id));
            let shm_path = data_dir.join(format!("{}.db-shm", db_id));
            let _ = std::fs::remove_file(wal_path);
            let _ = std::fs::remove_file(shm_path);
        }
        Ok(())
    }

    /// 列出所有 artifact 数据库
    pub fn list_databases(app_handle: &tauri::AppHandle) -> Result<Vec<String>, String> {
        let data_dir = Self::get_artifact_data_dir(app_handle)?;

        let entries =
            std::fs::read_dir(&data_dir).map_err(|e| format!("Failed to read directory: {}", e))?;

        let mut db_ids = Vec::new();
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                if name.ends_with(".db") && !name.ends_with("-wal") && !name.ends_with("-shm") {
                    db_ids.push(name.trim_end_matches(".db").to_string());
                }
            }
        }

        Ok(db_ids)
    }
}

/// 将 JSON 值转换为 SQL 参数
fn json_to_sql_param(value: &JsonValue) -> Box<dyn rusqlite::ToSql> {
    match value {
        JsonValue::Null => Box::new(rusqlite::types::Null),
        JsonValue::Bool(b) => Box::new(*b),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                Box::new(i)
            } else if let Some(f) = n.as_f64() {
                Box::new(f)
            } else {
                Box::new(n.to_string())
            }
        }
        JsonValue::String(s) => Box::new(s.clone()),
        JsonValue::Array(_) | JsonValue::Object(_) => Box::new(value.to_string()),
    }
}

/// 将 SQLite 行值转换为 JSON
fn row_value_to_json(row: &rusqlite::Row, idx: usize) -> Result<JsonValue, String> {
    use rusqlite::types::ValueRef;

    let value = row.get_ref(idx).map_err(|e| format!("Failed to get column value: {}", e))?;

    Ok(match value {
        ValueRef::Null => JsonValue::Null,
        ValueRef::Integer(i) => JsonValue::Number(i.into()),
        ValueRef::Real(f) => {
            serde_json::Number::from_f64(f).map(JsonValue::Number).unwrap_or(JsonValue::Null)
        }
        ValueRef::Text(s) => {
            let text = std::str::from_utf8(s).map_err(|e| format!("Invalid UTF-8: {}", e))?;
            JsonValue::String(text.to_string())
        }
        ValueRef::Blob(b) => {
            // 将 blob 转为 base64 字符串
            use base64::Engine;
            let encoded = base64::engine::general_purpose::STANDARD.encode(b);
            JsonValue::String(format!("base64:{}", encoded))
        }
    })
}

#[cfg(test)]
#[path = "artifact_data_db_tests.rs"]
mod tests;
