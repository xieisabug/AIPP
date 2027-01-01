use crate::db::connection::{
    params, params_from_iter, Connection, DbError, OptionalExtension, Result, Row, Value,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tracing::{instrument, warn};

use crate::db::get_db_path;

pub const UNSTARTED_TOOL_CALL_SKIP_REASON: &str = "未执行：用户发送了后续消息，已跳过工具调用";
/// 提示词模式下模型写出的工具调用格式错误、无法解析时，失败原因以此开头。
/// 这类调用从未执行，所在轮次视为已结束，错误交回模型重新调用。
pub const MALFORMED_TOOL_CALL_REASON_PREFIX: &str = "工具调用格式错误";

pub fn is_malformed_tool_call_error(error: Option<&str>) -> bool {
    error.is_some_and(|error| error.starts_with(MALFORMED_TOOL_CALL_REASON_PREFIX))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolReviewLog {
    pub id: i64,
    pub conversation_id: i64,
    pub mcp_tool_call_id: i64,
    pub server_name: String,
    pub tool_name: String,
    pub parameters: String,
    pub model_code: String,
    pub provider_id: Option<i64>,
    pub verdict: String,
    pub reason: String,
    pub duration_ms: i64,
    pub error_detail: Option<String>,
    pub user_decision: Option<String>,
    pub created_at: String,
}

pub struct NewToolReviewLog {
    pub conversation_id: i64,
    pub mcp_tool_call_id: i64,
    pub server_name: String,
    pub tool_name: String,
    pub parameters: String,
    pub model_code: String,
    pub provider_id: Option<i64>,
    pub verdict: String,
    pub reason: String,
    pub duration_ms: i64,
    pub error_detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MCPServer {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub transport_type: String, // stdio, sse, http, builtin
    pub command: Option<String>,
    pub environment_variables: Option<String>,
    pub headers: Option<String>, // JSON map string for custom request headers
    pub url: Option<String>,
    pub timeout: Option<i32>,
    pub is_long_running: bool,
    pub is_enabled: bool,
    pub is_builtin: bool,    // 标识是否为内置服务器
    pub is_deletable: bool,  // 标识是否可删除（系统初始化的内置工具集不可删除）
    pub proxy_enabled: bool, // 是否使用全局网络代理
    pub created_time: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MCPServerTool {
    pub id: i64,
    pub server_id: i64,
    pub tool_name: String,
    pub tool_description: Option<String>,
    pub is_enabled: bool,
    pub is_auto_run: bool,
    pub parameters: Option<String>, // JSON string of tool parameters
}

#[derive(Debug, Serialize, Deserialize)]
pub struct MCPServerResource {
    pub id: i64,
    pub server_id: i64,
    pub resource_uri: String,
    pub resource_name: String,
    pub resource_type: String,
    pub resource_description: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct MCPServerPrompt {
    pub id: i64,
    pub server_id: i64,
    pub prompt_name: String,
    pub prompt_description: Option<String>,
    pub is_enabled: bool,
    pub arguments: Option<String>, // JSON string of prompt arguments
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MCPToolCall {
    pub id: i64,
    pub conversation_id: i64,
    pub message_id: Option<i64>,
    pub subtask_id: Option<i64>, // 新增：关联的子任务执行 ID
    pub server_id: i64,
    pub server_name: String,
    pub tool_name: String,
    pub parameters: String,     // JSON string of parameters
    pub status: String,         // pending, executing, success, failed
    pub result: Option<String>, // JSON string of result
    pub error: Option<String>,
    pub created_time: String,
    pub started_time: Option<String>,
    pub finished_time: Option<String>,
    pub llm_call_id: Option<String>,       // LLM 原生 tool_call_id
    pub assistant_message_id: Option<i64>, // 关联的 assistant 消息ID
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MCPServerCapabilityEpochCatalog {
    pub server_id: i64,
    pub server_name: String,
    pub epoch: i64,
    pub last_refresh_at: String,
    pub summary: String,
    pub summary_generated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MCPToolCatalogEntry {
    pub tool_id: i64,
    pub server_id: i64,
    pub server_name: String,
    pub tool_name: String,
    pub summary: String,
    pub keywords_json: String,
    pub schema_hash: String,
    pub capability_epoch: i64,
    pub updated_at: String,
    pub summary_generated_at: Option<String>,
    pub summary_source: Option<String>,
    pub server_enabled: bool,
    pub tool_enabled: bool,
}

impl MCPToolCatalogEntry {
    /// Returns true if the catalog summary was produced by AI or official helper catalog
    /// (rather than falling back to the raw service description).
    pub fn has_generated_summary(&self) -> bool {
        self.summary_generated_at.is_some()
            && self.summary_source.as_deref() != Some("service")
            && !self.summary.trim().is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversationLoadedMCPTool {
    pub id: i64,
    pub conversation_id: i64,
    pub tool_id: i64,
    pub loaded_server_name: String,
    pub loaded_tool_name: String,
    pub loaded_schema_hash: String,
    pub loaded_epoch: i64,
    pub status: String,
    pub invalid_reason: Option<String>,
    pub source: Option<String>,
    pub loaded_at: String,
    pub updated_at: String,
    pub tool_description: Option<String>,
    pub parameters: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct ConversationLoadedMCPToolResolved {
    pub id: i64,
    pub conversation_id: i64,
    pub tool_id: i64,
    pub server_id: i64,
    pub server_name: String,
    pub tool_name: String,
    pub tool_description: String,
    pub parameters: String,
}

pub struct ServerConfig<'a> {
    pub name: &'a str,
    pub description: Option<&'a str>,
    pub transport_type: &'a str,
    pub command: Option<&'a str>,
    pub environment_variables: Option<&'a str>,
    pub headers: Option<&'a str>,
    pub url: Option<&'a str>,
    pub timeout: Option<i32>,
    pub is_long_running: bool,
    pub is_enabled: bool,
    pub is_builtin: bool,
    pub proxy_enabled: bool,
}

pub struct MCPDatabase {
    pub conn: Connection,
}

const SQLITE_BUSY_RETRY_LIMIT: usize = 4;
const SQLITE_BUSY_RETRY_BASE_DELAY_MS: u64 = 40;
const CATALOG_REBUILD_MIN_INTERVAL_MS: u64 = 300;

static CATALOG_REBUILD_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static CATALOG_LAST_REBUILD_AT_MS: AtomicU64 = AtomicU64::new(0);

impl MCPDatabase {
    pub fn db_path(app_handle: &tauri::AppHandle) -> std::result::Result<PathBuf, String> {
        get_db_path(app_handle, "mcp.db")
    }

    fn is_corruption_error(err: &DbError) -> bool {
        match err {
            DbError::SqliteFailure(code, _) => matches!(
                code.code,
                rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase
            ),
            _ => false,
        }
    }

    fn backup_corrupted_db_file(path: &Path) -> std::io::Result<PathBuf> {
        let timestamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
        let backup_path = path.with_file_name(format!(
            "{}.corrupt-{}.bak",
            path.file_name().and_then(|name| name.to_str()).unwrap_or("mcp.db"),
            timestamp
        ));
        std::fs::copy(path, &backup_path)?;

        for suffix in ["-wal", "-shm"] {
            let sidecar = PathBuf::from(format!("{}{}", path.display(), suffix));
            if sidecar.exists() {
                let sidecar_backup =
                    PathBuf::from(format!("{}.corrupt-{}.bak", sidecar.display(), timestamp));
                std::fs::rename(&sidecar, sidecar_backup)?;
            }
        }

        Ok(backup_path)
    }

    pub fn recover_if_corrupted(
        app_handle: &tauri::AppHandle,
    ) -> std::result::Result<bool, String> {
        let db_path = Self::db_path(app_handle)?;
        let conn = Connection::open(&db_path).map_err(|e| e.to_string())?;
        match conn.execute_batch(
            "PRAGMA journal_mode=WAL;\nPRAGMA synchronous=NORMAL;\nPRAGMA foreign_keys=ON;\nPRAGMA busy_timeout=5000;",
        ) {
            Ok(_) => Ok(false),
            Err(err) if Self::is_corruption_error(&err) => {
                let backup_path = Self::backup_corrupted_db_file(&db_path).map_err(|e| e.to_string())?;
                warn!(
                    db_path = %db_path.display(),
                    backup_path = %backup_path.display(),
                    error = %err,
                    "Detected corrupted MCP database; backed it up and recreating an empty database"
                );
                drop(conn);
                std::fs::remove_file(&db_path).map_err(|e| e.to_string())?;
                let recreated = Connection::open(&db_path).map_err(|e| e.to_string())?;
                recreated.execute_batch(
                    "PRAGMA journal_mode=WAL;\nPRAGMA synchronous=NORMAL;\nPRAGMA foreign_keys=ON;\nPRAGMA busy_timeout=5000;",
                )
                .map_err(|e| e.to_string())?;
                Ok(true)
            }
            Err(err) => Err(err.to_string()),
        }
    }

    #[instrument(level = "trace", skip(app_handle))]
    pub fn new(app_handle: &tauri::AppHandle) -> Result<Self> {
        let db_path = Self::db_path(app_handle).map_err(DbError::InvalidParameterName)?;
        let conn = Connection::open(&db_path)?;
        super::ensure_wal_once(&conn, &db_path)?;
        conn.execute_batch(
            "PRAGMA synchronous=NORMAL;\nPRAGMA foreign_keys=ON;\nPRAGMA busy_timeout=5000;",
        )?;
        Ok(MCPDatabase { conn })
    }

    /// Deterministic SHA-256 hash covering both tool description and parameter schema
    /// so description-only updates also invalidate stale summaries and hashes stay stable across Rust versions.
    fn tool_definition_hash(description: Option<&str>, parameters: Option<&str>) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(description.unwrap_or("").trim().as_bytes());
        hasher.update(b"\x1f");
        hasher.update(parameters.unwrap_or("{}").trim().as_bytes());
        let digest = hasher.finalize();
        let mut out = String::with_capacity(32);
        for byte in &digest[..16] {
            use std::fmt::Write;
            let _ = write!(&mut out, "{byte:02x}");
        }
        out
    }

    fn now_string() -> String {
        chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()
    }

    fn now_millis() -> u64 {
        chrono::Utc::now().timestamp_millis().max(0) as u64
    }

    fn catalog_rebuild_lock() -> &'static Mutex<()> {
        CATALOG_REBUILD_LOCK.get_or_init(|| Mutex::new(()))
    }

    fn is_sqlite_busy(err: &DbError) -> bool {
        match err {
            DbError::SqliteFailure(code, _)
                if code.code == rusqlite::ErrorCode::DatabaseBusy
                    || code.code == rusqlite::ErrorCode::DatabaseLocked =>
            {
                true
            }
            _ => false,
        }
    }

    fn retry_if_busy<T, F>(&self, mut operation: F) -> Result<T>
    where
        F: FnMut() -> Result<T>,
    {
        let mut attempt = 0usize;
        loop {
            match operation() {
                Ok(value) => return Ok(value),
                Err(err) if attempt < SQLITE_BUSY_RETRY_LIMIT && Self::is_sqlite_busy(&err) => {
                    let backoff_ms = SQLITE_BUSY_RETRY_BASE_DELAY_MS * (1u64 << attempt);
                    attempt += 1;
                    std::thread::sleep(Duration::from_millis(backoff_ms));
                }
                Err(err) => return Err(err),
            }
        }
    }

    pub fn create_tables(&self) -> Result<()> {
        // Create MCP servers table
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS mcp_server (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL UNIQUE,
                description TEXT,
                transport_type TEXT NOT NULL,
                command TEXT,
                environment_variables TEXT,
                headers TEXT,
                url TEXT,
                timeout INTEGER DEFAULT 30000,
                is_long_running BOOLEAN NOT NULL DEFAULT 0,
                is_enabled BOOLEAN NOT NULL DEFAULT 1,
                is_builtin BOOLEAN NOT NULL DEFAULT 0,
                is_deletable BOOLEAN NOT NULL DEFAULT 1,
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP
            );",
            (),
        )?;

        self.conn.execute_batch("CREATE TABLE IF NOT EXISTS connection_check (
            server_id INTEGER PRIMARY KEY REFERENCES mcp_server(id) ON DELETE CASCADE,
            session TEXT NOT NULL, error TEXT
        );
        CREATE TRIGGER IF NOT EXISTS clear_connection_check_after_edit AFTER UPDATE OF headers,url,command,environment_variables,transport_type,is_enabled,proxy_enabled,timeout ON mcp_server
        BEGIN DELETE FROM connection_check WHERE server_id=NEW.id; END;
        CREATE TABLE IF NOT EXISTS connection_tool_signature (
            tool_id INTEGER PRIMARY KEY REFERENCES mcp_server_tool(id) ON DELETE CASCADE,
            signature TEXT NOT NULL
        );")?;

        // Create MCP server tools table
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS mcp_server_tool (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                server_id INTEGER NOT NULL,
                tool_name TEXT NOT NULL,
                tool_description TEXT,
                is_enabled BOOLEAN NOT NULL DEFAULT 1,
                is_auto_run BOOLEAN NOT NULL DEFAULT 0,
                parameters TEXT,
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (server_id) REFERENCES mcp_server(id) ON DELETE CASCADE,
                UNIQUE(server_id, tool_name)
            );",
            (),
        )?;

        // Create MCP server resources table
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS mcp_server_resource (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                server_id INTEGER NOT NULL,
                resource_uri TEXT NOT NULL,
                resource_name TEXT NOT NULL,
                resource_type TEXT NOT NULL,
                resource_description TEXT,
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (server_id) REFERENCES mcp_server(id) ON DELETE CASCADE,
                UNIQUE(server_id, resource_uri)
            );",
            (),
        )?;

        // Create MCP server prompts table
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS mcp_server_prompt (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                server_id INTEGER NOT NULL,
                prompt_name TEXT NOT NULL,
                prompt_description TEXT,
                is_enabled BOOLEAN NOT NULL DEFAULT 1,
                arguments TEXT,
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (server_id) REFERENCES mcp_server(id) ON DELETE CASCADE,
                UNIQUE(server_id, prompt_name)
            );",
            (),
        )?;

        // Create MCP tool calls history table
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS mcp_tool_call (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                conversation_id INTEGER NOT NULL,
                message_id INTEGER,
                server_id INTEGER NOT NULL,
                server_name TEXT NOT NULL,
                tool_name TEXT NOT NULL,
                parameters TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'executing', 'success', 'failed')),
                result TEXT,
                error TEXT,
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                started_time DATETIME,
                finished_time DATETIME,
                llm_call_id TEXT,
                assistant_message_id INTEGER,
                FOREIGN KEY (server_id) REFERENCES mcp_server(id) ON DELETE CASCADE
            );",
            (),
        )?;

        self.migrate_mcp_tool_call_table()?;
        self.migrate_mcp_server_table()?; // ensure headers column exists
        self.conn.execute_batch("CREATE TABLE IF NOT EXISTS mcp_summary_progress (
            id INTEGER PRIMARY KEY CHECK(id=1), payload TEXT NOT NULL)")?;
        self.create_dynamic_loading_tables()?;
        self.create_tool_review_log_table()?;
        crate::mcp::tool_grants::init(&self.conn)?;
        crate::mcp::chat_review::init(&self.conn)?;
        let _ = self.rebuild_dynamic_mcp_catalog();

        Ok(())
    }

    fn create_dynamic_loading_tables(&self) -> Result<()> {
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS mcp_server_capability_epoch_catalog (
                server_id INTEGER PRIMARY KEY,
                epoch INTEGER NOT NULL DEFAULT 1,
                last_refresh_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
                summary TEXT NOT NULL DEFAULT '',
                summary_generated_at DATETIME
            )",
            (),
        )?;
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS mcp_tool_catalog (
                tool_id INTEGER PRIMARY KEY,
                server_id INTEGER NOT NULL,
                tool_name TEXT NOT NULL,
                summary TEXT NOT NULL DEFAULT '',
                keywords_json TEXT NOT NULL DEFAULT '[]',
                schema_hash TEXT NOT NULL,
                capability_epoch INTEGER NOT NULL DEFAULT 1,
                updated_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
                summary_generated_at DATETIME
            )",
            (),
        )?;
        let has_source: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('mcp_tool_catalog') WHERE name='summary_source')",
            [], |row| row.get(0))?;
        if !has_source {
            self.conn.execute("ALTER TABLE mcp_tool_catalog ADD COLUMN summary_source TEXT", [])?;
        }
        self.conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_mcp_tool_call_conversation_created ON mcp_tool_call(conversation_id, created_time DESC)",
            (),
        )?;
        self.conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_mcp_tool_catalog_server_tool_name ON mcp_tool_catalog(server_id, tool_name)",
            (),
        )?;
        self.conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_mcp_tool_catalog_schema_hash ON mcp_tool_catalog(schema_hash)",
            (),
        )?;
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS conversation_mcp_loaded_tool (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                conversation_id INTEGER NOT NULL,
                tool_id INTEGER NOT NULL,
                loaded_server_name TEXT NOT NULL DEFAULT '',
                loaded_tool_name TEXT NOT NULL DEFAULT '',
                loaded_schema_hash TEXT NOT NULL,
                loaded_epoch INTEGER NOT NULL,
                status TEXT NOT NULL,
                invalid_reason TEXT,
                source TEXT,
                loaded_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
                UNIQUE(conversation_id, tool_id)
            )",
            (),
        )?;
        self.conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_conversation_mcp_loaded_tool_conversation ON conversation_mcp_loaded_tool(conversation_id)",
            (),
        )?;
        Ok(())
    }

    fn create_tool_review_log_table(&self) -> Result<()> {
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS tool_review_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                conversation_id INTEGER NOT NULL,
                mcp_tool_call_id INTEGER NOT NULL,
                server_name TEXT NOT NULL,
                tool_name TEXT NOT NULL,
                parameters TEXT NOT NULL,
                model_code TEXT NOT NULL DEFAULT '',
                provider_id INTEGER,
                verdict TEXT NOT NULL,
                reason TEXT NOT NULL DEFAULT '',
                duration_ms INTEGER NOT NULL DEFAULT 0,
                error_detail TEXT,
                user_decision TEXT,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            )",
            (),
        )?;
        self.conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_tool_review_log_conversation ON tool_review_log(conversation_id)",
            (),
        )?;
        self.conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_tool_review_log_call ON tool_review_log(mcp_tool_call_id)",
            (),
        )?;
        Ok(())
    }

    /// Migrate existing mcp_tool_call table to add new columns
    fn migrate_mcp_tool_call_table(&self) -> Result<()> {
        // Check if columns exist
        let columns_result = self.conn.prepare("PRAGMA table_info(mcp_tool_call)");

        match columns_result {
            Ok(mut stmt) => {
                let column_info = stmt.query_map((), |row| {
                    Ok(row.get::<_, String>(1)?) // column name is at index 1
                })?;

                let mut has_llm_call_id = false;
                let mut has_assistant_message_id = false;
                let mut has_subtask_id = false;

                for column in column_info {
                    match column {
                        Ok(name) => {
                            if name == "llm_call_id" {
                                has_llm_call_id = true;
                            } else if name == "assistant_message_id" {
                                has_assistant_message_id = true;
                            } else if name == "subtask_id" {
                                has_subtask_id = true;
                            }
                        }
                        Err(_) => continue,
                    }
                }

                // Add missing columns
                if !has_llm_call_id {
                    self.conn
                        .execute("ALTER TABLE mcp_tool_call ADD COLUMN llm_call_id TEXT", ())?;
                }
                if !has_assistant_message_id {
                    self.conn.execute(
                        "ALTER TABLE mcp_tool_call ADD COLUMN assistant_message_id INTEGER",
                        (),
                    )?;
                }
                if !has_subtask_id {
                    self.conn
                        .execute("ALTER TABLE mcp_tool_call ADD COLUMN subtask_id INTEGER", ())?;
                }
            }
            Err(_) => {
                // Table might not exist yet, which is fine
            }
        }

        Ok(())
    }

    fn migrate_mcp_server_table(&self) -> Result<()> {
        if let Ok(mut stmt) = self.conn.prepare("PRAGMA table_info(mcp_server)") {
            let mut has_headers = false;
            let mut has_is_deletable = false;
            let mut has_proxy_enabled = false;
            let cols = stmt.query_map((), |row| Ok(row.get::<_, String>(1)?))?;
            for c in cols {
                if let Ok(name) = c {
                    if name == "headers" {
                        has_headers = true;
                    }
                    if name == "is_deletable" {
                        has_is_deletable = true;
                    }
                    if name == "proxy_enabled" {
                        has_proxy_enabled = true;
                    }
                }
            }
            if !has_headers {
                let _ = self.conn.execute("ALTER TABLE mcp_server ADD COLUMN headers TEXT", ());
            }
            if !has_is_deletable {
                // 添加 is_deletable 字段，默认为 1（可删除）
                let _ = self.conn.execute(
                    "ALTER TABLE mcp_server ADD COLUMN is_deletable BOOLEAN NOT NULL DEFAULT 1",
                    (),
                );
            }
            if !has_proxy_enabled {
                // 添加 proxy_enabled 字段，默认为 0（不使用代理）
                let _ = self.conn.execute(
                    "ALTER TABLE mcp_server ADD COLUMN proxy_enabled BOOLEAN NOT NULL DEFAULT 0",
                    (),
                );
            }
        }
        Ok(())
    }

    #[instrument(level = "trace", skip(self))]
    pub fn get_mcp_servers(&self) -> Result<Vec<MCPServer>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, description, transport_type, command, environment_variables, headers, url, timeout, is_long_running, is_enabled, COALESCE(is_builtin, 0), COALESCE(is_deletable, 1), COALESCE(proxy_enabled, 0), created_time \
             FROM mcp_server ORDER BY created_time DESC"
        )?;

        let servers = stmt.query_map((), |row| {
            Ok(MCPServer {
                id: row.get(0)?,
                name: row.get(1)?,
                description: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                transport_type: row.get(3)?,
                command: row.get(4)?,
                environment_variables: row.get(5)?,
                headers: row.get(6)?,
                url: row.get(7)?,
                timeout: row.get(8)?,
                is_long_running: row.get(9)?,
                is_enabled: row.get(10)?,
                is_builtin: row.get(11)?,
                is_deletable: row.get(12)?,
                proxy_enabled: row.get(13)?,
                created_time: row.get(14)?,
            })
        })?;

        let mut result = Vec::new();
        for server in servers {
            result.push(server?);
        }
        Ok(result)
    }

    #[instrument(level = "trace", skip(self), fields(id))]
    pub fn get_mcp_server(&self, id: i64) -> Result<MCPServer> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, description, transport_type, command, environment_variables, headers, url, timeout, is_long_running, is_enabled, COALESCE(is_builtin, 0), COALESCE(is_deletable, 1), COALESCE(proxy_enabled, 0), created_time \
             FROM mcp_server WHERE id = ?"
        )?;

        let server = stmt
            .query_map([id], |row| {
                Ok(MCPServer {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    description: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    transport_type: row.get(3)?,
                    command: row.get(4)?,
                    environment_variables: row.get(5)?,
                    headers: row.get(6)?,
                    url: row.get(7)?,
                    timeout: row.get(8)?,
                    is_long_running: row.get(9)?,
                    is_enabled: row.get(10)?,
                    is_builtin: row.get(11)?,
                    is_deletable: row.get(12)?,
                    proxy_enabled: row.get(13)?,
                    created_time: row.get(14)?,
                })
            })?
            .next()
            .transpose()?;

        match server {
            Some(server) => Ok(server),
            None => Err(DbError::QueryReturnedNoRows),
        }
    }

    /// 批量获取指定 ID 的服务器及其所有工具（不做启用过滤，调用方自行处理）
    pub fn get_mcp_servers_with_tools_by_ids(
        &self,
        server_ids: &[i64],
    ) -> Result<Vec<(MCPServer, Vec<MCPServerTool>)>> {
        if server_ids.is_empty() {
            return Ok(Vec::new());
        }

        // 构造占位符
        let placeholders = vec!["?"; server_ids.len()].join(",");
        let sql = format!(
            "SELECT id, name, description, transport_type, command, environment_variables, headers, url, timeout, is_long_running, is_enabled, COALESCE(is_builtin, 0), COALESCE(is_deletable, 1), COALESCE(proxy_enabled, 0), created_time \
             FROM mcp_server WHERE id IN ({})",
            placeholders
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let servers_iter = stmt.query_map(params_from_iter(server_ids.iter().copied()), |row| {
            Ok(MCPServer {
                id: row.get(0)?,
                name: row.get(1)?,
                description: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                transport_type: row.get(3)?,
                command: row.get(4)?,
                environment_variables: row.get(5)?,
                headers: row.get(6)?,
                url: row.get(7)?,
                timeout: row.get(8)?,
                is_long_running: row.get(9)?,
                is_enabled: row.get(10)?,
                is_builtin: row.get(11)?,
                is_deletable: row.get(12)?,
                proxy_enabled: row.get(13)?,
                created_time: row.get(14)?,
            })
        })?;

        let mut servers: Vec<MCPServer> = Vec::new();
        for s in servers_iter {
            servers.push(s?);
        }
        if servers.is_empty() {
            return Ok(Vec::new());
        }

        // 取所有 tool
        let placeholders_tools = vec!["?"; servers.len()].join(",");
        let tools_sql = format!(
            "SELECT id, server_id, tool_name, tool_description, is_enabled, is_auto_run, parameters \
             FROM mcp_server_tool WHERE server_id IN ({}) ORDER BY server_id, tool_name",
            placeholders_tools
        );
        let mut tool_stmt = self.conn.prepare(&tools_sql)?;
        let tools_iter =
            tool_stmt.query_map(params_from_iter(servers.iter().map(|s| s.id)), |row| {
                Ok(MCPServerTool {
                    id: row.get(0)?,
                    server_id: row.get(1)?,
                    tool_name: row.get(2)?,
                    tool_description: row.get(3)?,
                    is_enabled: row.get(4)?,
                    is_auto_run: row.get(5)?,
                    parameters: row.get(6)?,
                })
            })?;

        use std::collections::HashMap;
        let mut tool_map: HashMap<i64, Vec<MCPServerTool>> = HashMap::new();
        for t in tools_iter {
            let tool = t?;
            tool_map.entry(tool.server_id).or_default().push(tool);
        }

        let mut result = Vec::new();
        for srv in servers {
            let tools = tool_map.remove(&srv.id).unwrap_or_default();
            result.push((srv, tools));
        }
        Ok(result)
    }

    pub fn update_server(&self, id: i64, config: ServerConfig<'_>) -> Result<()> {
        let ServerConfig {
            name, description, transport_type, command, environment_variables, headers,
            url, timeout, is_long_running, is_enabled, is_builtin, proxy_enabled,
        } = config;
        self.guard_app_connection_config(id, transport_type, command, headers, url, is_builtin)?;
        if is_enabled { self.guard_app_connection_enable(id)?; }
        self.conn.execute(
            "UPDATE mcp_server SET name = ?, description = ?, transport_type = ?, command = ?, environment_variables = ?, headers = ?, url = ?, timeout = ?, is_long_running = ?, is_enabled = ?, is_builtin = ?, proxy_enabled = ? WHERE id = ?",
            params![name, description, transport_type, command, environment_variables, headers, url, timeout, is_long_running, is_enabled, is_builtin, proxy_enabled, id],
        )?;
        Ok(())
    }

    pub fn replace_mcp_credential_if_unchanged(
        &mut self,
        expected: &MCPServer,
        replacement: &MCPServer,
        update_headers: bool,
    ) -> Result<bool> {
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let has_app_connections: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='app_connection')",
            [],
            |row| row.get(0),
        )?;
        let is_app_connection = if has_app_connections {
            tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM app_connection WHERE server_id=?1)",
                [expected.id],
                |row| row.get(0),
            )?
        } else {
            false
        };
        if is_app_connection {
            return Err(DbError::InvalidParameterName("应用连接的凭据只能从连接管理修改".into()));
        }

        let (column_sql, replacement_value) = if update_headers {
            ("headers", replacement.headers.as_deref())
        } else {
            ("environment_variables", replacement.environment_variables.as_deref())
        };
        let sql = format!(
            "UPDATE mcp_server SET {column_sql}=?1
             WHERE id=?2 AND headers IS ?3 AND environment_variables IS ?4
             AND command IS ?5 AND url IS ?6 AND transport_type=?7 AND is_builtin=?8"
        );
        let changed = tx.execute(
            &sql,
            params![
                replacement_value,
                expected.id,
                expected.headers.as_deref(),
                expected.environment_variables.as_deref(),
                expected.command.as_deref(),
                expected.url.as_deref(),
                expected.transport_type,
                expected.is_builtin,
            ],
        )?;
        tx.commit()?;
        Ok(changed == 1)
    }

    pub fn pending_app_summary_server_ids(&self) -> Result<std::collections::HashSet<i64>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT c.server_id FROM mcp_tool_catalog c
             JOIN mcp_server_tool t ON t.id=c.tool_id AND t.is_enabled=1
             JOIN mcp_server s ON s.id=c.server_id AND s.is_enabled=1
             WHERE c.summary_source='service'")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect()
    }

    pub fn pending_app_tool_summaries(&self, server_id: i64) -> Result<std::collections::HashMap<i64, String>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.tool_id,c.schema_hash FROM mcp_tool_catalog c
             JOIN mcp_server_tool t ON t.id=c.tool_id AND t.is_enabled=1
             JOIN mcp_server s ON s.id=c.server_id AND s.is_enabled=1
             WHERE c.server_id=?1 AND c.summary_source='service'")?;
        let rows = stmt.query_map([server_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    pub fn save_missing_app_tool_summary(&self, tool_id: i64, schema_hash: &str, summary: &str) -> Result<usize> {
        // A late model response must yield to a newer schema or a freshly published helper summary.
        self.conn.execute("UPDATE mcp_tool_catalog SET summary=?3, summary_source='model',
            summary_generated_at=CURRENT_TIMESTAMP, updated_at=CURRENT_TIMESTAMP
            WHERE tool_id=?1 AND schema_hash=?2 AND summary_source='service'
            AND EXISTS(SELECT 1 FROM mcp_server_tool t JOIN mcp_server s ON s.id=t.server_id
                       WHERE t.id=?1 AND t.is_enabled=1 AND s.is_enabled=1)", params![tool_id,schema_hash,summary])
    }

    pub fn enabled_summary_servers(&self) -> Result<Vec<MCPServer>> {
        let pending = self.pending_app_summary_server_ids()?;
        let mut eligible = Vec::new();
        for server in self.get_mcp_servers()? {
            if server.is_enabled && !server.is_builtin && (self.app_connection_status(server.id)?.is_none()
                || pending.contains(&server.id)) {
                eligible.push(server);
            }
        }
        Ok(eligible)
    }

    pub(crate) fn app_connection_status(&self, id: i64) -> Result<Option<String>> {
        let exists: bool = self.conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='app_connection')", [], |r| r.get(0))?;
        if !exists { return Ok(None); }
        self.conn.query_row("SELECT status FROM app_connection WHERE server_id=?1", [id], |r| r.get(0)).optional()
    }

    fn guard_app_connection_config(&self, id: i64, transport: &str, command: Option<&str>, headers: Option<&str>, url: Option<&str>, builtin: bool) -> Result<()> {
        if self.app_connection_status(id)?.is_some() {
            let old = self.get_mcp_server(id)?;
            if !matches!(transport, "http" | "http_api") || transport != old.transport_type || command.is_some() || builtin || old.url.as_deref() != url || old.headers.as_deref() != headers {
                return Err(DbError::InvalidParameterName("应用连接的服务地址和认证只能从连接管理修改".into()));
            }
        }
        Ok(())
    }

    pub fn delete_mcp_server(&self, id: i64) -> Result<()> {
        super::cascade_delete::delete(&self.conn, "mcp_server", id)?;
        Ok(())
    }

    pub fn toggle_mcp_server(&self, id: i64, is_enabled: bool) -> Result<()> {
        if is_enabled { self.guard_app_connection_enable(id)?; }
        self.conn.execute(
            "UPDATE mcp_server SET is_enabled = ? WHERE id = ?",
            params![is_enabled, id],
        )?;
        Ok(())
    }

    fn guard_app_connection_enable(&self, id: i64) -> Result<()> {
        if let Some(status) = self.app_connection_status(id)? {
            if ["disconnected", "auth_required", "connecting"].contains(&status.as_str()) {
                return Err(DbError::InvalidParameterName("连接尚未授权或已断开，请从应用详情重新连接".into()));
            }
        }
        Ok(())
    }

    pub fn upsert_server(&self, config: ServerConfig<'_>, is_deletable: bool) -> Result<i64> {
        let existing_id = self.conn.query_row(
            "SELECT id FROM mcp_server WHERE name = ?", [config.name], |row| row.get::<_, i64>(0),
        ).optional()?;
        if let Some(id) = existing_id {
            // Updating a server never changes its original deletability.
            self.update_server(id, config)?;
            return Ok(id);
        }
        let ServerConfig {
            name, description, transport_type, command, environment_variables, headers,
            url, timeout, is_long_running, is_enabled, is_builtin, proxy_enabled,
        } = config;
        self.conn.execute(
            "INSERT INTO mcp_server (name, description, transport_type, command, environment_variables,
             headers, url, timeout, is_long_running, is_enabled, is_builtin, is_deletable, proxy_enabled)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![name, description, transport_type, command, environment_variables, headers, url,
                timeout, is_long_running, is_enabled, is_builtin, is_deletable, proxy_enabled],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    #[cfg(test)]
    pub fn update_mcp_server_with_builtin(
        &self,
        id: i64,
        name: &str,
        description: Option<&str>,
        transport_type: &str,
        command: Option<&str>,
        environment_variables: Option<&str>,
        headers: Option<&str>,
        url: Option<&str>,
        timeout: Option<i32>,
        is_long_running: bool,
        is_enabled: bool,
        is_builtin: bool,
        proxy_enabled: bool,
    ) -> Result<()> {
        self.update_server(id, ServerConfig {
            name, description, transport_type, command, environment_variables, headers,
            url, timeout, is_long_running, is_enabled, is_builtin, proxy_enabled,
        })
    }

    #[cfg(test)]
    pub fn upsert_mcp_server_with_builtin(
        &self,
        name: &str,
        description: Option<&str>,
        transport_type: &str,
        command: Option<&str>,
        environment_variables: Option<&str>,
        headers: Option<&str>,
        url: Option<&str>,
        timeout: Option<i32>,
        is_long_running: bool,
        is_enabled: bool,
        is_builtin: bool,
        is_deletable: bool,
        proxy_enabled: bool,
    ) -> Result<i64> {
        self.upsert_server(ServerConfig {
            name, description, transport_type, command, environment_variables, headers,
            url, timeout, is_long_running, is_enabled, is_builtin, proxy_enabled,
        }, is_deletable)
    }

    pub fn get_mcp_server_tools(&self, server_id: i64) -> Result<Vec<MCPServerTool>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, server_id, tool_name, tool_description, is_enabled, is_auto_run, parameters 
             FROM mcp_server_tool WHERE server_id = ? ORDER BY tool_name"
        )?;

        let tools = stmt.query_map([server_id], |row| {
            Ok(MCPServerTool {
                id: row.get(0)?,
                server_id: row.get(1)?,
                tool_name: row.get(2)?,
                tool_description: row.get(3)?,
                is_enabled: row.get(4)?,
                is_auto_run: row.get(5)?,
                parameters: row.get(6)?,
            })
        })?;

        let mut result = Vec::new();
        for tool in tools {
            result.push(tool?);
        }
        Ok(result)
    }

    /// 删除指定服务器下所有、或指定名称集合之外的工具
    pub fn delete_mcp_server_tools_not_in(
        &self,
        server_id: i64,
        keep_names: &[String],
    ) -> Result<usize> {
        super::cascade_delete::remove_missing_tools(&self.conn, server_id, keep_names)
    }

    pub fn update_mcp_server_tool(
        &self,
        id: i64,
        is_enabled: bool,
        is_auto_run: bool,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE mcp_server_tool SET is_enabled = ?, is_auto_run = ? WHERE id = ?",
            params![is_enabled, is_auto_run, id],
        )?;
        Ok(())
    }

    #[instrument(
        level = "trace",
        skip(self, tool_description, parameters),
        fields(server_id, tool_name)
    )]
    pub fn upsert_mcp_server_tool(
        &self,
        server_id: i64,
        tool_name: &str,
        tool_description: Option<&str>,
        parameters: Option<&str>,
    ) -> Result<i64> {
        // First try to get existing tool by server_id and tool_name
        let existing_tool = self.conn.prepare(
            "SELECT id, is_enabled, is_auto_run FROM mcp_server_tool WHERE server_id = ? AND tool_name = ?"
        )?.query_row(params![server_id, tool_name], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?, row.get::<_, bool>(2)?))
        }).optional()?;

        match existing_tool {
            Some((id, _, _)) => {
                // Update existing tool, preserve user settings
                self.conn.execute(
                    "UPDATE mcp_server_tool SET tool_description = ?, parameters = ? WHERE id = ?",
                    params![tool_description, parameters, id],
                )?;
                Ok(id)
            }
            None => {
                // Insert new tool with default settings
                let mut stmt = self.conn.prepare(
                    "INSERT INTO mcp_server_tool (server_id, tool_name, tool_description, is_enabled, is_auto_run, parameters) 
                     VALUES (?, ?, ?, ?, ?, ?)"
                )?;

                stmt.execute(params![
                    server_id,
                    tool_name,
                    tool_description,
                    true,  // Default enabled
                    false, // Default not auto-run
                    parameters
                ])?;

                Ok(self.conn.last_insert_rowid())
            }
        }
    }

    pub fn get_mcp_server_resources(&self, server_id: i64) -> Result<Vec<MCPServerResource>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, server_id, resource_uri, resource_name, resource_type, resource_description 
             FROM mcp_server_resource WHERE server_id = ? ORDER BY resource_name"
        )?;

        let resources = stmt.query_map([server_id], |row| {
            Ok(MCPServerResource {
                id: row.get(0)?,
                server_id: row.get(1)?,
                resource_uri: row.get(2)?,
                resource_name: row.get(3)?,
                resource_type: row.get(4)?,
                resource_description: row.get(5)?,
            })
        })?;

        let mut result = Vec::new();
        for resource in resources {
            result.push(resource?);
        }
        Ok(result)
    }

    /// 删除指定服务器下所有、或指定 URI 集合之外的资源
    pub fn delete_mcp_server_resources_not_in(
        &self,
        server_id: i64,
        keep_uris: &[String],
    ) -> Result<usize> {
        if keep_uris.is_empty() {
            let rows = self.conn.execute(
                "DELETE FROM mcp_server_resource WHERE server_id = ?",
                params![server_id],
            )?;
            return Ok(rows as usize);
        }

        let mut sql = String::from(
            "DELETE FROM mcp_server_resource WHERE server_id = ? AND resource_uri NOT IN (",
        );
        for (i, _) in keep_uris.iter().enumerate() {
            if i > 0 {
                sql.push_str(", ");
            }
            sql.push('?');
        }
        sql.push(')');

        let mut params_vec: Vec<Value> = Vec::with_capacity(1 + keep_uris.len());
        params_vec.push(Value::from(server_id));
        for uri in keep_uris {
            params_vec.push(Value::from(uri.as_str().to_string()));
        }

        let rows = self.conn.execute(&sql, params_from_iter(params_vec))?;
        Ok(rows as usize)
    }

    pub fn upsert_mcp_server_resource(
        &self,
        server_id: i64,
        resource_uri: &str,
        resource_name: &str,
        resource_type: &str,
        resource_description: Option<&str>,
    ) -> Result<i64> {
        // First try to get existing resource by server_id and resource_uri
        let existing_id = self
            .conn
            .prepare("SELECT id FROM mcp_server_resource WHERE server_id = ? AND resource_uri = ?")?
            .query_row(params![server_id, resource_uri], |row| row.get::<_, i64>(0))
            .optional()?;

        match existing_id {
            Some(id) => {
                // Update existing resource
                self.conn.execute(
                    "UPDATE mcp_server_resource SET resource_name = ?, resource_type = ?, resource_description = ? WHERE id = ?",
                    params![resource_name, resource_type, resource_description, id],
                )?;
                Ok(id)
            }
            None => {
                // Insert new resource
                let mut stmt = self.conn.prepare(
                    "INSERT INTO mcp_server_resource (server_id, resource_uri, resource_name, resource_type, resource_description) 
                     VALUES (?, ?, ?, ?, ?)"
                )?;

                stmt.execute(params![
                    server_id,
                    resource_uri,
                    resource_name,
                    resource_type,
                    resource_description
                ])?;

                Ok(self.conn.last_insert_rowid())
            }
        }
    }

    pub fn get_mcp_server_prompts(&self, server_id: i64) -> Result<Vec<MCPServerPrompt>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, server_id, prompt_name, prompt_description, is_enabled, arguments 
             FROM mcp_server_prompt WHERE server_id = ? ORDER BY prompt_name",
        )?;

        let prompts = stmt.query_map([server_id], |row| {
            Ok(MCPServerPrompt {
                id: row.get(0)?,
                server_id: row.get(1)?,
                prompt_name: row.get(2)?,
                prompt_description: row.get(3)?,
                is_enabled: row.get(4)?,
                arguments: row.get(5)?,
            })
        })?;

        let mut result = Vec::new();
        for prompt in prompts {
            result.push(prompt?);
        }
        Ok(result)
    }

    /// 删除指定服务器下所有、或指定名称集合之外的提示
    pub fn delete_mcp_server_prompts_not_in(
        &self,
        server_id: i64,
        keep_names: &[String],
    ) -> Result<usize> {
        if keep_names.is_empty() {
            let rows = self
                .conn
                .execute("DELETE FROM mcp_server_prompt WHERE server_id = ?", params![server_id])?;
            return Ok(rows as usize);
        }

        let mut sql = String::from(
            "DELETE FROM mcp_server_prompt WHERE server_id = ? AND prompt_name NOT IN (",
        );
        for (i, _) in keep_names.iter().enumerate() {
            if i > 0 {
                sql.push_str(", ");
            }
            sql.push('?');
        }
        sql.push(')');

        let mut params_vec: Vec<Value> = Vec::with_capacity(1 + keep_names.len());
        params_vec.push(Value::from(server_id));
        for name in keep_names {
            params_vec.push(Value::from(name.as_str().to_string()));
        }

        let rows = self.conn.execute(&sql, params_from_iter(params_vec))?;
        Ok(rows as usize)
    }

    pub fn update_mcp_server_prompt(&self, id: i64, is_enabled: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE mcp_server_prompt SET is_enabled = ? WHERE id = ?",
            params![is_enabled, id],
        )?;
        Ok(())
    }

    pub fn upsert_mcp_server_prompt(
        &self,
        server_id: i64,
        prompt_name: &str,
        prompt_description: Option<&str>,
        arguments: Option<&str>,
    ) -> Result<i64> {
        // First try to get existing prompt by server_id and prompt_name
        let existing_prompt = self.conn.prepare(
            "SELECT id, is_enabled FROM mcp_server_prompt WHERE server_id = ? AND prompt_name = ?"
        )?.query_row(params![server_id, prompt_name], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?))
        }).optional()?;

        match existing_prompt {
            Some((id, _is_enabled)) => {
                // Update existing prompt, preserve user settings
                self.conn.execute(
                    "UPDATE mcp_server_prompt SET prompt_description = ?, arguments = ? WHERE id = ?",
                    params![prompt_description, arguments, id],
                )?;
                Ok(id)
            }
            None => {
                // Insert new prompt with default settings
                let mut stmt = self.conn.prepare(
                    "INSERT INTO mcp_server_prompt (server_id, prompt_name, prompt_description, is_enabled, arguments) 
                     VALUES (?, ?, ?, ?, ?)"
                )?;

                stmt.execute(params![
                    server_id,
                    prompt_name,
                    prompt_description,
                    true, // Default enabled
                    arguments
                ])?;

                Ok(self.conn.last_insert_rowid())
            }
        }
    }

    // MCP Tool Call methods
    #[instrument(
        level = "trace",
        skip(self, parameters),
        fields(conversation_id, server_id, tool_name)
    )]
    pub fn create_mcp_tool_call(
        &self,
        conversation_id: i64,
        message_id: Option<i64>,
        server_id: i64,
        server_name: &str,
        tool_name: &str,
        parameters: &str,
    ) -> Result<MCPToolCall> {
        self.create_mcp_tool_call_with_server_id_and_llm_id(
            conversation_id,
            message_id,
            server_id,
            server_name,
            tool_name,
            parameters,
            None,
            None,
        )
    }

    #[instrument(
        level = "trace",
        skip(self, parameters, llm_call_id),
        fields(conversation_id, server_id, tool_name)
    )]
    pub fn create_mcp_tool_call_with_llm_id(
        &self,
        conversation_id: i64,
        message_id: Option<i64>,
        server_id: i64,
        server_name: &str,
        tool_name: &str,
        parameters: &str,
        llm_call_id: Option<&str>,
        assistant_message_id: Option<i64>,
    ) -> Result<MCPToolCall> {
        self.create_mcp_tool_call_with_server_id_and_llm_id(
            conversation_id,
            message_id,
            server_id,
            server_name,
            tool_name,
            parameters,
            llm_call_id,
            assistant_message_id,
        )
    }

    #[instrument(
        level = "trace",
        skip(self, parameters, llm_call_id),
        fields(conversation_id, server_id, tool_name)
    )]
    pub fn create_mcp_tool_call_with_server_id_and_llm_id(
        &self,
        conversation_id: i64,
        message_id: Option<i64>,
        server_id: i64,
        server_name: &str,
        tool_name: &str,
        parameters: &str,
        llm_call_id: Option<&str>,
        assistant_message_id: Option<i64>,
    ) -> Result<MCPToolCall> {
        crate::mcp::apps::init(&self.conn).map_err(DbError::InvalidParameterName)?;
        let transaction = self.conn.unchecked_transaction()?;
        let mut stmt = self.conn.prepare(
            "INSERT INTO mcp_tool_call (conversation_id, message_id, server_id, server_name, tool_name, parameters, llm_call_id, assistant_message_id, subtask_id)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)"
        )?;

        stmt.execute(params![
            conversation_id,
            message_id,
            server_id,
            server_name,
            tool_name,
            parameters,
            llm_call_id,
            assistant_message_id,
            None::<i64> // Default subtask_id to None
        ])?;

        let id = self.conn.last_insert_rowid();
        self.conn.execute("INSERT INTO app_tool_call_binding(call_id,request_id) SELECT ?1,request_id FROM app_connection WHERE server_id=?2", params![id,server_id])?;
        transaction.commit()?;
        self.get_mcp_tool_call(id)
    }

    pub fn get_mcp_tool_call(&self, id: i64) -> Result<MCPToolCall> {
        let mut stmt = self.conn.prepare(
            "SELECT id, conversation_id, message_id, server_id, server_name, tool_name, 
             parameters, status, result, error, created_time, started_time, finished_time, llm_call_id, assistant_message_id, subtask_id
             FROM mcp_tool_call WHERE id = ?"
        )?;

        stmt.query_row([id], |row| {
            Ok(MCPToolCall {
                id: row.get(0)?,
                conversation_id: row.get(1)?,
                message_id: row.get(2)?,
                subtask_id: row.get(15)?, // New field
                server_id: row.get(3)?,
                server_name: row.get(4)?,
                tool_name: row.get(5)?,
                parameters: row.get(6)?,
                status: row.get(7)?,
                result: row.get(8)?,
                error: row.get(9)?,
                created_time: row.get(10)?,
                started_time: row.get(11)?,
                finished_time: row.get(12)?,
                llm_call_id: row.get(13)?,
                assistant_message_id: row.get(14)?,
            })
        })
    }

    fn map_tool_review_log(row: &Row<'_>) -> std::result::Result<ToolReviewLog, rusqlite::Error> {
        Ok(ToolReviewLog {
            id: row.get(0)?,
            conversation_id: row.get(1)?,
            mcp_tool_call_id: row.get(2)?,
            server_name: row.get(3)?,
            tool_name: row.get(4)?,
            parameters: row.get(5)?,
            model_code: row.get(6)?,
            provider_id: row.get(7)?,
            verdict: row.get(8)?,
            reason: row.get(9)?,
            duration_ms: row.get(10)?,
            error_detail: row.get(11)?,
            user_decision: row.get(12)?,
            created_at: row.get(13)?,
        })
    }

    pub fn insert_tool_review_log(&self, review: &NewToolReviewLog) -> Result<ToolReviewLog> {
        self.conn.execute(
            "INSERT INTO tool_review_log (
                conversation_id, mcp_tool_call_id, server_name, tool_name, parameters,
                model_code, provider_id, verdict, reason, duration_ms, error_detail
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                review.conversation_id,
                review.mcp_tool_call_id,
                review.server_name,
                review.tool_name,
                review.parameters,
                review.model_code,
                review.provider_id,
                review.verdict,
                review.reason,
                review.duration_ms,
                review.error_detail,
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.get_tool_review_log(id)
    }

    pub fn get_tool_review_log(&self, id: i64) -> Result<ToolReviewLog> {
        let mut stmt = self.conn.prepare(
            "SELECT id, conversation_id, mcp_tool_call_id, server_name, tool_name, parameters,
                    model_code, provider_id, verdict, reason, duration_ms, error_detail,
                    user_decision, created_at
             FROM tool_review_log WHERE id = ?",
        )?;
        stmt.query_row([id], Self::map_tool_review_log)
    }

    pub fn get_tool_review_by_call_id(&self, call_id: i64) -> Result<Option<ToolReviewLog>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, conversation_id, mcp_tool_call_id, server_name, tool_name, parameters,
                    model_code, provider_id, verdict, reason, duration_ms, error_detail,
                    user_decision, created_at
             FROM tool_review_log WHERE mcp_tool_call_id = ? ORDER BY id DESC LIMIT 1",
        )?;
        stmt.query_row([call_id], Self::map_tool_review_log).optional()
    }

    pub fn list_tool_reviews_by_conversation(&self, conversation_id: i64) -> Result<Vec<ToolReviewLog>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, conversation_id, mcp_tool_call_id, server_name, tool_name, parameters,
                    model_code, provider_id, verdict, reason, duration_ms, error_detail,
                    user_decision, created_at
             FROM tool_review_log WHERE conversation_id = ? ORDER BY id DESC",
        )?;
        let rows = stmt.query_map([conversation_id], Self::map_tool_review_log)?;
        let mut result = Vec::new();
        for row in rows {
            result.push(row?);
        }
        Ok(result)
    }

    pub fn set_tool_review_user_decision(&self, call_id: i64, decision: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE tool_review_log SET user_decision = ?1
             WHERE id = (
                SELECT id FROM tool_review_log WHERE mcp_tool_call_id = ?2 ORDER BY id DESC LIMIT 1
             )",
            params![decision, call_id],
        )?;
        Ok(())
    }

    #[instrument(level = "trace", skip(self, result, error), fields(id, status))]
    pub fn update_mcp_tool_call_status(
        &self,
        id: i64,
        status: &str,
        result: Option<&str>,
        error: Option<&str>,
    ) -> Result<()> {
        let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string();

        match status {
            "executing" => {
                self.retry_if_busy(|| {
                    self.conn.execute(
                        "UPDATE mcp_tool_call SET status = ?, started_time = ? WHERE id = ?",
                        params![status, now.clone(), id],
                    )?;
                    Ok(())
                })?;
            }
            "success" | "failed" => {
                self.retry_if_busy(|| {
                    self.conn.execute(
                        "UPDATE mcp_tool_call SET status = ?, result = ?, error = ?, finished_time = ? WHERE id = ?",
                        params![status, result, error, now.clone(), id],
                    )?;
                    Ok(())
                })?;
            }
            _ => {
                self.retry_if_busy(|| {
                    self.conn.execute(
                        "UPDATE mcp_tool_call SET status = ? WHERE id = ?",
                        params![status, id],
                    )?;
                    Ok(())
                })?;
            }
        }
        Ok(())
    }

    #[instrument(level = "trace", skip(self, parameters), fields(id))]
    pub fn update_mcp_tool_call_metadata(
        &self,
        id: i64,
        server_name: &str,
        tool_name: &str,
        parameters: &str,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE mcp_tool_call SET server_name = ?, tool_name = ?, parameters = ? WHERE id = ?",
            params![server_name, tool_name, parameters, id],
        )?;
        Ok(())
    }

    /// Try to transition a tool call to executing state only if it is currently pending/failed and not yet started.
    /// Returns true if the transition happened, false if another executor already took it.
    #[instrument(level = "trace", skip(self), fields(id))]
    pub fn mark_mcp_tool_call_executing_if_pending(&self, id: i64) -> Result<bool> {
        self.claim_mcp_tool_call_execution(id, true)
    }

    pub fn claim_mcp_tool_call_execution(&self, id: i64, allow_retry: bool) -> Result<bool> {
        let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string();
        // A skipped call has already produced a terminal tool result and must not run later.
        let rows = self.retry_if_busy(|| {
            self.conn.execute(
                "UPDATE mcp_tool_call SET status = 'executing', started_time = ? \
                 WHERE id = ? AND (status = 'pending' OR (? AND status = 'failed')) \
                 AND (error IS NULL OR error != ?)",
                params![now.clone(), id, allow_retry, UNSTARTED_TOOL_CALL_SKIP_REASON],
            )
        })?;
        Ok(rows > 0)
    }

    pub fn fail_pending_mcp_tool_call(&self, id: i64, reason: &str) -> Result<bool> {
        let rows = self.retry_if_busy(|| self.conn.execute(
            "UPDATE mcp_tool_call SET status='failed', error=?1, finished_time=strftime('%Y-%m-%d %H:%M:%f','now') WHERE id=?2 AND status='pending'",
            params![reason, id],
        ))?;
        Ok(rows > 0)
    }

    /// Resolve an unstarted call when the user has moved on to a new prompt.
    pub fn skip_unstarted_mcp_tool_call(&self, id: i64, reason: &str) -> Result<bool> {
        let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string();
        let rows = self.retry_if_busy(|| {
            self.conn.execute(
                "UPDATE mcp_tool_call SET status = 'failed', error = ?, finished_time = ? \
                 WHERE id = ? AND status = 'pending' AND started_time IS NULL",
                params![reason, now.clone(), id],
            )
        })?;
        Ok(rows > 0)
    }

    /// 同一会话中当前调用之前已成功的 `write_file` 参数（新到旧），供审核前核对脚本版本。
    pub fn recent_successful_write_files(
        &self,
        conversation_id: i64,
        before_call_id: i64,
        limit: usize,
    ) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT parameters FROM mcp_tool_call \
             WHERE conversation_id = ?1 AND id < ?2 AND tool_name = 'write_file' AND status = 'success' \
             ORDER BY id DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(
            params![conversation_id, before_call_id, limit as i64],
            |row| row.get::<_, String>(0),
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_mcp_tool_calls_by_conversation(
        &self,
        conversation_id: i64,
    ) -> Result<Vec<MCPToolCall>> {
        self.get_mcp_tool_calls_for_page(conversation_id, None)
    }

    pub(crate) fn get_mcp_tool_calls_for_page(
        &self, conversation_id: i64, ids: Option<&[i64]>,
    ) -> Result<Vec<MCPToolCall>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, conversation_id, message_id, server_id, server_name, tool_name, 
             parameters, status, result, error, created_time, started_time, finished_time, llm_call_id, assistant_message_id, subtask_id
             FROM mcp_tool_call WHERE conversation_id = ?1
             AND (?2 IS NULL OR coalesce(assistant_message_id,message_id) IN (SELECT value FROM json_each(?2))) ORDER BY created_time DESC"
        )?;

        let calls = stmt.query_map(rusqlite::params![conversation_id, ids.map(|ids| serde_json::json!(ids).to_string())], |row| {
            Ok(MCPToolCall {
                id: row.get(0)?,
                conversation_id: row.get(1)?,
                message_id: row.get(2)?,
                subtask_id: row.get(15)?, // New field
                server_id: row.get(3)?,
                server_name: row.get(4)?,
                tool_name: row.get(5)?,
                parameters: row.get(6)?,
                status: row.get(7)?,
                result: row.get(8)?,
                error: row.get(9)?,
                created_time: row.get(10)?,
                started_time: row.get(11)?,
                finished_time: row.get(12)?,
                llm_call_id: row.get(13)?,
                assistant_message_id: row.get(14)?,
            })
        })?;

        let mut result = Vec::new();
        for call in calls {
            result.push(call?);
        }
        Ok(result)
    }

    /// Fetch MCP tool calls linked to a specific message
    #[instrument(level = "trace", skip(self), fields(message_id))]
    pub fn get_mcp_tool_calls_by_message(&self, message_id: i64) -> Result<Vec<MCPToolCall>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, conversation_id, message_id, server_id, server_name, tool_name,
             parameters, status, result, error, created_time, started_time, finished_time,
             llm_call_id, assistant_message_id, subtask_id
             FROM mcp_tool_call WHERE message_id = ? ORDER BY id ASC",
        )?;

        let calls = stmt.query_map([message_id], |row| {
            Ok(MCPToolCall {
                id: row.get(0)?,
                conversation_id: row.get(1)?,
                message_id: row.get(2)?,
                subtask_id: row.get(15)?,
                server_id: row.get(3)?,
                server_name: row.get(4)?,
                tool_name: row.get(5)?,
                parameters: row.get(6)?,
                status: row.get(7)?,
                result: row.get(8)?,
                error: row.get(9)?,
                created_time: row.get(10)?,
                started_time: row.get(11)?,
                finished_time: row.get(12)?,
                llm_call_id: row.get(13)?,
                assistant_message_id: row.get(14)?,
            })
        })?;

        let mut result = Vec::new();
        for call in calls {
            result.push(call?);
        }
        Ok(result)
    }

    pub fn rebuild_dynamic_mcp_catalog(&self) -> Result<()> {
        self.rebuild_catalog(false)
    }

    pub fn rebuild_dynamic_mcp_catalog_force(&self) -> Result<()> {
        self.rebuild_catalog(true)
    }

    fn rebuild_catalog(&self, force: bool) -> Result<()> {
        let now_ms = Self::now_millis();
        if !force && now_ms.saturating_sub(CATALOG_LAST_REBUILD_AT_MS.load(Ordering::Relaxed))
            < CATALOG_REBUILD_MIN_INTERVAL_MS
        {
            return Ok(());
        }

        let _rebuild_guard = match Self::catalog_rebuild_lock().lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let now_ms = Self::now_millis();
        if !force && now_ms.saturating_sub(CATALOG_LAST_REBUILD_AT_MS.load(Ordering::Relaxed))
            < CATALOG_REBUILD_MIN_INTERVAL_MS
        {
            return Ok(());
        }

        let now = Self::now_string();
        self.conn.execute(
            "DELETE FROM mcp_server_capability_epoch_catalog WHERE server_id NOT IN (SELECT id FROM mcp_server)",
            (),
        )?;
        self.conn.execute(
            "DELETE FROM mcp_tool_catalog
             WHERE server_id NOT IN (SELECT id FROM mcp_server)
                OR tool_id NOT IN (SELECT id FROM mcp_server_tool)",
            (),
        )?;
        let mut server_stmt = self.conn.prepare(
            "SELECT id, name, COALESCE(description, ''), COALESCE(is_builtin, 0)
             FROM mcp_server
             WHERE is_enabled = 1 OR command = 'aipp:dynamic_mcp'",
        )?;
        let servers: Vec<(i64, String, String, bool)> = server_stmt
            .query_map((), |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get(3)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        for (server_id, server_name, server_description, builtin) in servers {
            let managed = self.app_connection_status(server_id)?.is_some();
            let preset_at = (builtin || managed).then_some(now.as_str());
            let mut presets = std::collections::HashMap::<String, String>::new();
            if managed {
                // Prefer the refreshed catalog, including for connections created before summaries shipped.
                let raw: Option<String> = self.conn.query_row(
                    "SELECT COALESCE(CASE WHEN detail.id IS NOT NULL THEN COALESCE(json_extract(detail.payload, '$.tool_summaries'),'{}') END,
                                     json_extract(app.value, '$.tool_summaries'),
                                     json_extract(c.definition, '$.tool_summaries'))
                     FROM app_connection c LEFT JOIN app_directory_detail detail ON detail.id=c.app_id
                       AND json_extract(detail.payload, '$.connection.url')=json_extract(c.definition, '$.connection.url')
                     LEFT JOIN app_catalog_cache cache ON cache.id=1 AND detail.id IS NULL
                     LEFT JOIN json_each(cache.payload, '$.apps') app
                       ON json_extract(app.value, '$.id')=c.app_id
                      AND json_extract(app.value, '$.connection.url')=json_extract(c.definition, '$.connection.url')
                     WHERE c.server_id=?1", [server_id], |row| row.get(0))?;
                if let Some(raw) = raw {
                    presets = serde_json::from_str(&raw).map_err(|e| DbError::InvalidParameterName(e.to_string()))?;
                }
            }
            let existing_epoch = self
                .conn
                .prepare(
                    "SELECT epoch FROM mcp_server_capability_epoch_catalog WHERE server_id = ? LIMIT 1",
                )?
                .query_row(params![server_id], |row| row.get::<_, i64>(0))
                .optional()?
                .unwrap_or(1);

            let mut old_hash_stmt = self
                .conn
                .prepare("SELECT tool_id, schema_hash FROM mcp_tool_catalog WHERE server_id = ?")?;
            let old_hashes: std::collections::HashMap<i64, String> = old_hash_stmt
                .query_map(params![server_id], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<std::result::Result<std::collections::HashMap<_, _>, _>>()?;

            let mut tool_stmt = self.conn.prepare(
                "SELECT id, tool_name, COALESCE(tool_description, ''), parameters
                 FROM mcp_server_tool
                 WHERE server_id = ?",
            )?;
            let tools: Vec<(i64, String, String, Option<String>)> = tool_stmt
                .query_map(params![server_id], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;

            let mut changed = false;
            let mut current_tool_ids = std::collections::HashSet::new();

            for (tool_id, _tool_name, tool_description, parameters) in &tools {
                current_tool_ids.insert(*tool_id);
                let new_hash = Self::tool_definition_hash(Some(tool_description.as_str()), parameters.as_deref());
                if old_hashes.get(tool_id).map(|h| h != &new_hash).unwrap_or(true) {
                    changed = true;
                }
            }

            if !changed {
                for old_id in old_hashes.keys() {
                    if !current_tool_ids.contains(old_id) {
                        changed = true;
                        break;
                    }
                }
            }

            let next_epoch = if changed { existing_epoch + 1 } else { existing_epoch };
            let summary = if server_description.trim().is_empty() {
                server_name.clone()
            } else {
                server_description.clone()
            };

            self.conn.execute(
                "INSERT INTO mcp_server_capability_epoch_catalog (
                    server_id, epoch, last_refresh_at, summary, summary_generated_at
                 ) VALUES (?, ?, ?, ?, ?)
                 ON CONFLICT(server_id) DO UPDATE SET
                    epoch = excluded.epoch,
                    last_refresh_at = excluded.last_refresh_at,
                    summary = CASE
                        WHEN excluded.summary_generated_at IS NOT NULL OR excluded.epoch != mcp_server_capability_epoch_catalog.epoch THEN excluded.summary
                        WHEN mcp_server_capability_epoch_catalog.summary_generated_at IS NOT NULL
                             AND trim(mcp_server_capability_epoch_catalog.summary) != '' THEN mcp_server_capability_epoch_catalog.summary
                        ELSE excluded.summary
                    END,
                    summary_generated_at = CASE
                        WHEN excluded.summary_generated_at IS NOT NULL THEN excluded.summary_generated_at
                        WHEN excluded.epoch != mcp_server_capability_epoch_catalog.epoch THEN NULL
                        ELSE mcp_server_capability_epoch_catalog.summary_generated_at
                    END",
                params![server_id, next_epoch, now.clone(), summary, preset_at],
            )?;

            for (tool_id, tool_name, tool_summary, parameters) in tools.iter() {
                let schema_hash = Self::tool_definition_hash(Some(tool_summary.as_str()), parameters.as_deref());
                let preset = presets.get(tool_name).filter(|s| !s.trim().is_empty());
                let source = if managed { Some(if preset.is_some() { "helper" } else { "service" }) } else { None };
                let summary = if let Some(text) = preset {
                    text.clone()
                } else if tool_summary.trim().is_empty() {
                    tool_name.clone()
                } else {
                    tool_summary.clone()
                };
                let keywords = serde_json::json!([server_name, tool_name]).to_string();
                self.conn.execute(
                    "INSERT INTO mcp_tool_catalog (
                        tool_id, server_id, tool_name, summary, keywords_json, schema_hash, capability_epoch, updated_at, summary_generated_at, summary_source
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    ON CONFLICT(tool_id) DO UPDATE SET
                        server_id = excluded.server_id,
                        tool_name = excluded.tool_name,
                        summary_source = CASE WHEN excluded.summary_source='service' AND mcp_tool_catalog.summary_source='model' AND excluded.schema_hash=mcp_tool_catalog.schema_hash THEN 'model' ELSE excluded.summary_source END,
                        summary = CASE
                            WHEN excluded.summary_source='service' AND mcp_tool_catalog.summary_source='model' AND excluded.schema_hash=mcp_tool_catalog.schema_hash THEN mcp_tool_catalog.summary
                            WHEN excluded.summary_generated_at IS NOT NULL THEN excluded.summary
                            WHEN excluded.schema_hash = mcp_tool_catalog.schema_hash
                                 AND mcp_tool_catalog.summary_generated_at IS NOT NULL
                                 AND trim(mcp_tool_catalog.summary) != '' THEN mcp_tool_catalog.summary
                            ELSE excluded.summary
                        END,
                        keywords_json = excluded.keywords_json,
                        schema_hash = excluded.schema_hash,
                        capability_epoch = excluded.capability_epoch,
                        updated_at = excluded.updated_at,
                        summary_generated_at = CASE
                            WHEN excluded.summary_source='service' AND mcp_tool_catalog.summary_source='model' AND excluded.schema_hash=mcp_tool_catalog.schema_hash THEN mcp_tool_catalog.summary_generated_at
                            WHEN excluded.summary_generated_at IS NOT NULL THEN excluded.summary_generated_at
                            WHEN excluded.schema_hash = mcp_tool_catalog.schema_hash THEN mcp_tool_catalog.summary_generated_at
                            ELSE NULL
                        END",
                    params![
                        tool_id,
                        server_id,
                        tool_name.clone(),
                        summary,
                        keywords,
                        schema_hash,
                        next_epoch,
                        now.clone(),
                        preset_at,
                        source
                    ],
                )?;
            }

            self.conn.execute(
                "DELETE FROM mcp_tool_catalog WHERE server_id = ? AND tool_id NOT IN (
                    SELECT id FROM mcp_server_tool WHERE server_id = ?
                 )",
                params![server_id, server_id],
            )?;
        }

        CATALOG_LAST_REBUILD_AT_MS.store(Self::now_millis(), Ordering::Relaxed);
        Ok(())
    }

    pub fn list_server_capability_catalog(&self) -> Result<Vec<MCPServerCapabilityEpochCatalog>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.server_id, s.name, c.epoch, c.last_refresh_at, c.summary, c.summary_generated_at
             FROM mcp_server_capability_epoch_catalog c
             JOIN mcp_server s ON s.id = c.server_id
             WHERE s.is_enabled = 1 OR s.command = 'aipp:dynamic_mcp'
             ORDER BY s.name",
        )?;
        let rows = stmt.query_map((), |row| {
            Ok(MCPServerCapabilityEpochCatalog {
                server_id: row.get(0)?,
                server_name: row.get(1)?,
                epoch: row.get(2)?,
                last_refresh_at: row.get(3)?,
                summary: row.get(4)?,
                summary_generated_at: row.get(5)?,
            })
        })?;
        let mut result = Vec::new();
        for row in rows {
            result.push(row?);
        }
        Ok(result)
    }

    pub fn list_tool_catalog(&self, server_id: Option<i64>) -> Result<Vec<MCPToolCatalogEntry>> {
        let sql = if server_id.is_some() {
            "SELECT c.tool_id, c.server_id, s.name, c.tool_name, c.summary, c.keywords_json, c.schema_hash,
                    c.capability_epoch, c.updated_at, c.summary_generated_at, c.summary_source, s.is_enabled, t.is_enabled
             FROM mcp_tool_catalog c
             JOIN mcp_server s ON s.id = c.server_id
             JOIN mcp_server_tool t ON t.id = c.tool_id
             WHERE c.server_id = ?
             ORDER BY s.name, c.tool_name"
        } else {
            "SELECT c.tool_id, c.server_id, s.name, c.tool_name, c.summary, c.keywords_json, c.schema_hash,
                    c.capability_epoch, c.updated_at, c.summary_generated_at, c.summary_source, s.is_enabled, t.is_enabled
             FROM mcp_tool_catalog c
             JOIN mcp_server s ON s.id = c.server_id
             JOIN mcp_server_tool t ON t.id = c.tool_id
             ORDER BY s.name, c.tool_name"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let mapper = |row: &Row| {
            Ok(MCPToolCatalogEntry {
                tool_id: row.get(0)?,
                server_id: row.get(1)?,
                server_name: row.get(2)?,
                tool_name: row.get(3)?,
                summary: row.get(4)?,
                keywords_json: row.get(5)?,
                schema_hash: row.get(6)?,
                capability_epoch: row.get(7)?,
                updated_at: row.get(8)?,
                summary_generated_at: row.get(9)?,
                summary_source: row.get(10)?,
                server_enabled: row.get(11)?,
                tool_enabled: row.get(12)?,
            })
        };
        let rows = if let Some(sid) = server_id {
            stmt.query_map(params![sid], mapper)?
        } else {
            stmt.query_map((), mapper)?
        };
        let mut result = Vec::new();
        for row in rows {
            result.push(row?);
        }
        Ok(result)
    }

    pub fn update_server_catalog_summary(&self, server_id: i64, summary: &str) -> Result<()> {
        let now = Self::now_string();
        self.conn.execute(
            "UPDATE mcp_server_capability_epoch_catalog
             SET summary = ?, summary_generated_at = ?
             WHERE server_id = ?",
            params![summary, now, server_id],
        )?;
        Ok(())
    }

    pub fn update_tool_catalog_summary(&self, tool_id: i64, summary: &str) -> Result<()> {
        let now = Self::now_string();
        self.conn.execute(
            "UPDATE mcp_tool_catalog
             SET summary = ?, summary_generated_at = ?, updated_at = ?
             WHERE tool_id = ?",
            params![summary, now.clone(), now, tool_id],
        )?;
        Ok(())
    }

    pub fn upsert_conversation_loaded_tool(
        &self,
        conversation_id: i64,
        tool_id: i64,
        source: Option<&str>,
    ) -> Result<()> {
        let now = Self::now_string();
        let mut stmt = self.conn.prepare(
            "SELECT c.schema_hash, c.capability_epoch, s.name, t.tool_name
             FROM mcp_tool_catalog c
             JOIN mcp_server s ON s.id = c.server_id
             JOIN mcp_server_tool t ON t.id = c.tool_id
             WHERE c.tool_id = ?",
        )?;
        let row = stmt
            .query_row(params![tool_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
            .optional()?;

        let (schema_hash, capability_epoch, server_name, tool_name) = if let Some(v) = row {
            v
        } else {
            let mut fallback = self.conn.prepare(
                "SELECT s.name, t.tool_name, t.tool_description, t.parameters
                 FROM mcp_server_tool t
                 JOIN mcp_server s ON s.id = t.server_id
                 WHERE t.id = ?",
            )?;
            let (server_name, tool_name, tool_description, parameters): (String, String, Option<String>, Option<String>) =
                fallback.query_row(params![tool_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            (Self::tool_definition_hash(tool_description.as_deref(), parameters.as_deref()), 1, server_name, tool_name)
        };

        self.retry_if_busy(|| {
            self.conn.execute(
                "INSERT INTO conversation_mcp_loaded_tool (
                    conversation_id, tool_id, loaded_server_name, loaded_tool_name, loaded_schema_hash,
                    loaded_epoch, status, invalid_reason, source, loaded_at, updated_at
                 ) VALUES (?, ?, ?, ?, ?, ?, 'valid', NULL, ?, ?, ?)
                 ON CONFLICT(conversation_id, tool_id) DO UPDATE SET
                    loaded_server_name = excluded.loaded_server_name,
                    loaded_tool_name = excluded.loaded_tool_name,
                    loaded_schema_hash = excluded.loaded_schema_hash,
                    loaded_epoch = excluded.loaded_epoch,
                    status = 'valid',
                    invalid_reason = NULL,
                    source = CASE
                        WHEN conversation_mcp_loaded_tool.source = 'manual'
                             AND excluded.source = 'manual_compact'
                             AND conversation_mcp_loaded_tool.loaded_schema_hash = excluded.loaded_schema_hash
                        THEN 'manual'
                        ELSE excluded.source
                    END,
                    updated_at = excluded.updated_at",
                params![
                    conversation_id,
                    tool_id,
                    server_name.clone(),
                    tool_name.clone(),
                    schema_hash.clone(),
                    capability_epoch,
                    source,
                    now.clone(),
                    now.clone()
                ],
            )?;
            Ok(())
        })?;
        Ok(())
    }

    pub fn refresh_conversation_loaded_tool_statuses(&self, conversation_id: i64) -> Result<()> {
        let now = Self::now_string();
        let mut stmt = self.conn.prepare(
            "SELECT id, tool_id, loaded_schema_hash
             FROM conversation_mcp_loaded_tool
             WHERE conversation_id = ?",
        )?;
        let rows: Vec<(i64, i64, String)> = stmt
            .query_map(params![conversation_id], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, String>(2)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        for (id, tool_id, loaded_schema_hash) in rows {
            let tool_row = self
                .conn
                .prepare(
                    "SELECT s.name, t.tool_name, t.is_enabled, s.is_enabled, t.tool_description, t.parameters
                     FROM mcp_server_tool t
                     JOIN mcp_server s ON s.id = t.server_id
                     WHERE t.id = ?",
                )?
                .query_row(params![tool_id], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, bool>(2)?,
                        row.get::<_, bool>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                    ))
                })
                .optional()?;

            let (status, invalid_reason, server_name, tool_name) = match tool_row {
                None => (
                    "invalid_deleted".to_string(),
                    Some("Tool no longer exists".to_string()),
                    None,
                    None,
                ),
                Some((server_name, tool_name, tool_enabled, server_enabled, tool_description, parameters)) => {
                    let current_hash = Self::tool_definition_hash(tool_description.as_deref(), parameters.as_deref());
                    if !server_enabled {
                        (
                            "invalid_server_disabled".to_string(),
                            Some("Server is disabled".to_string()),
                            Some(server_name),
                            Some(tool_name),
                        )
                    } else if !tool_enabled {
                        (
                            "invalid_disabled".to_string(),
                            Some("Tool is disabled".to_string()),
                            Some(server_name),
                            Some(tool_name),
                        )
                    } else if current_hash != loaded_schema_hash {
                        (
                            "invalid_changed".to_string(),
                            Some("Tool schema has changed".to_string()),
                            Some(server_name),
                            Some(tool_name),
                        )
                    } else {
                        ("valid".to_string(), None, Some(server_name), Some(tool_name))
                    }
                }
            };

            self.conn.execute(
                "UPDATE conversation_mcp_loaded_tool
                 SET status = ?, invalid_reason = ?, updated_at = ?,
                     loaded_server_name = COALESCE(?, loaded_server_name),
                     loaded_tool_name = COALESCE(?, loaded_tool_name)
                 WHERE id = ?",
                params![status, invalid_reason, now.clone(), server_name, tool_name, id],
            )?;
        }

        Ok(())
    }

    pub fn is_tool_loaded_for_conversation(
        &self,
        conversation_id: i64,
        server_id: i64,
        tool_name: &str,
    ) -> Result<bool> {
        let found = self
            .conn
            .prepare(
                "SELECT 1
                 FROM conversation_mcp_loaded_tool c
                 JOIN mcp_server_tool t ON t.id = c.tool_id
                 WHERE c.conversation_id = ?
                   AND c.status = 'valid'
                   AND t.server_id = ?
                   AND t.tool_name = ?
                 LIMIT 1",
            )?
            .query_row(params![conversation_id, server_id, tool_name], |row| row.get::<_, i64>(0))
            .optional()?;
        Ok(found.is_some())
    }

    pub fn is_tool_loaded_compact_for_conversation(
        &self,
        conversation_id: i64,
        server_id: i64,
        tool_name: &str,
    ) -> Result<bool> {
        let found = self
            .conn
            .prepare(
                "SELECT 1
                 FROM conversation_mcp_loaded_tool c
                 JOIN mcp_server_tool t ON t.id = c.tool_id
                 WHERE c.conversation_id = ?
                   AND c.status = 'valid'
                   AND c.source = 'manual_compact'
                   AND t.server_id = ?
                   AND t.tool_name = ?
                 LIMIT 1",
            )?
            .query_row(params![conversation_id, server_id, tool_name], |row| row.get::<_, i64>(0))
            .optional()?;
        Ok(found.is_some())
    }

    #[allow(dead_code)]
    pub fn get_valid_loaded_tools_for_conversation(
        &self,
        conversation_id: i64,
    ) -> Result<Vec<ConversationLoadedMCPToolResolved>> {
        self.refresh_conversation_loaded_tool_statuses(conversation_id)?;
        let mut stmt = self.conn.prepare(
            "SELECT c.id, c.conversation_id, c.tool_id, t.server_id, s.name, t.tool_name,
                    COALESCE(t.tool_description, ''), COALESCE(t.parameters, '{}')
             FROM conversation_mcp_loaded_tool c
             JOIN mcp_server_tool t ON t.id = c.tool_id
             JOIN mcp_server s ON s.id = t.server_id
             WHERE c.conversation_id = ?
               AND c.status = 'valid'
               AND s.is_enabled = 1
               AND t.is_enabled = 1
             ORDER BY c.loaded_at ASC",
        )?;
        let rows = stmt.query_map(params![conversation_id], |row| {
            Ok(ConversationLoadedMCPToolResolved {
                id: row.get(0)?,
                conversation_id: row.get(1)?,
                tool_id: row.get(2)?,
                server_id: row.get(3)?,
                server_name: row.get(4)?,
                tool_name: row.get(5)?,
                tool_description: row.get(6)?,
                parameters: row.get(7)?,
            })
        })?;
        let mut result = Vec::new();
        for row in rows {
            result.push(row?);
        }
        Ok(result)
    }

    pub fn get_conversation_loaded_mcp_tools(
        &self,
        conversation_id: i64,
    ) -> Result<Vec<ConversationLoadedMCPTool>> {
        self.refresh_conversation_loaded_tool_statuses(conversation_id)?;
        let mut stmt = self.conn.prepare(
            "SELECT c.id, c.conversation_id, c.tool_id, c.loaded_server_name, c.loaded_tool_name,
                    c.loaded_schema_hash, c.loaded_epoch, c.status, c.invalid_reason, c.source,
                    c.loaded_at, c.updated_at, t.tool_description, t.parameters
             FROM conversation_mcp_loaded_tool c
             LEFT JOIN mcp_server_tool t ON t.id = c.tool_id
             WHERE c.conversation_id = ?
             ORDER BY c.loaded_at ASC",
        )?;
        let rows = stmt.query_map(params![conversation_id], |row| {
            Ok(ConversationLoadedMCPTool {
                id: row.get(0)?,
                conversation_id: row.get(1)?,
                tool_id: row.get(2)?,
                loaded_server_name: row.get(3)?,
                loaded_tool_name: row.get(4)?,
                loaded_schema_hash: row.get(5)?,
                loaded_epoch: row.get(6)?,
                status: row.get(7)?,
                invalid_reason: row.get(8)?,
                source: row.get(9)?,
                loaded_at: row.get(10)?,
                updated_at: row.get(11)?,
                tool_description: row.get(12)?,
                parameters: row.get(13)?,
            })
        })?;
        let mut result = Vec::new();
        for row in rows {
            result.push(row?);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod null_description_tests {
    use super::MCPDatabase;
    use rusqlite::Connection;

    #[test]
    fn get_mcp_servers_tolerates_null_description() {
        let db = MCPDatabase { conn: Connection::open_in_memory().unwrap() };
        db.create_tables().unwrap();
        db.conn
            .execute(
                "INSERT INTO mcp_server (name, description, transport_type, url, is_enabled) VALUES ('n', NULL, 'http', 'http://x/mcp', 1)",
                [],
            )
            .unwrap();
        let servers = db.get_mcp_servers().expect("NULL description must not break the list");
        let server = servers.iter().find(|s| s.name == "n").unwrap();
        assert_eq!(server.description, "");
    }
}

#[cfg(test)]
#[path = "mcp_db_summary_tests.rs"]
mod summary_tests;
