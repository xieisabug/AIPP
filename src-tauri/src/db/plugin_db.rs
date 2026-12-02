use super::get_db_path;
use chrono::prelude::*;
use rusqlite::{params, Connection, OptionalExtension, Result};
use serde::{Deserialize, Serialize};
use tracing::{debug, instrument};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Plugin {
    pub plugin_id: i64,
    pub name: String,
    pub version: String,
    pub folder_name: String,
    pub description: Option<String>,
    pub author: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct PluginStatus {
    pub status_id: i64,
    pub plugin_id: i64,
    pub is_active: bool,
    pub last_run: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct PluginConfiguration {
    pub config_id: i64,
    pub plugin_id: i64,
    pub config_key: String,
    pub config_value: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct PluginAssistantConfiguration {
    pub config_id: i64,
    pub plugin_id: i64,
    pub assistant_id: i64,
    pub config_key: String,
    pub config_value: Option<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct PluginData {
    pub data_id: i64,
    pub plugin_id: i64,
    pub session_id: String,
    pub data_key: String,
    pub data_value: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct PluginRuntime {
    pub plugin_id: i64,
    pub runtime_type: String,
    pub entry: String,
    pub protocol: Option<String>,
    pub checksum: Option<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct PluginHookRegistration {
    pub id: i64,
    pub plugin_id: i64,
    pub hook_name: String,
    pub hook_kind: String,
    pub priority: i64,
    pub timeout_ms: i64,
    pub failure_policy: String,
    pub is_active: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct NewPluginHookRegistration {
    pub hook_name: String,
    pub hook_kind: String,
    pub priority: i64,
    pub timeout_ms: i64,
    pub failure_policy: String,
    pub is_active: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct NewPluginHookAuditLog {
    pub plugin_id: i64,
    pub hook_name: String,
    pub conversation_id: Option<i64>,
    pub message_id: Option<i64>,
    pub status: String,
    pub action: Option<String>,
    pub duration_ms: Option<i64>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct PluginHookAuditLog {
    pub id: i64,
    pub plugin_id: i64,
    pub hook_name: String,
    pub conversation_id: Option<i64>,
    pub message_id: Option<i64>,
    pub status: String,
    pub action: Option<String>,
    pub duration_ms: Option<i64>,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
}

pub struct PluginDatabase {
    pub conn: Connection,
}

/// 插件是从哪里装进来的。kind: official / github / zip / localZip。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PluginInstallSource {
    pub folder_name: String,
    pub kind: String,
    pub official_id: Option<String>,
    pub source_label: String,
    pub archive_sha256: Option<String>,
    pub installed_at: DateTime<Utc>,
}

impl PluginDatabase {
    #[instrument(level = "debug", skip(app_handle), fields(db = "plugin.db"))]
    pub fn new(app_handle: &tauri::AppHandle) -> rusqlite::Result<Self> {
        let db_path = get_db_path(app_handle, "plugin.db");
        let conn = Connection::open(db_path.unwrap())?;
        debug!("Opened plugin database");
        Ok(PluginDatabase { conn })
    }

    #[instrument(level = "debug", skip(self))]
    pub fn create_tables(&self) -> rusqlite::Result<()> {
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS Plugins (
                plugin_id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                version TEXT NOT NULL,
                folder_name TEXT NOT NULL,
                description TEXT,
                author TEXT,
                created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
                updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
            )",
            [],
        )?;

        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS PluginStatus (
                status_id INTEGER PRIMARY KEY AUTOINCREMENT,
                plugin_id INTEGER,
                is_active INTEGER DEFAULT 1,
                last_run TIMESTAMP,
                FOREIGN KEY (plugin_id) REFERENCES Plugins(plugin_id)
            )",
            [],
        )?;

        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS PluginConfigurations (
                config_id INTEGER PRIMARY KEY AUTOINCREMENT,
                plugin_id INTEGER,
                config_key TEXT NOT NULL,
                config_value TEXT,
                FOREIGN KEY (plugin_id) REFERENCES Plugins(plugin_id)
            )",
            [],
        )?;

        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS PluginAssistantConfigurations (
                config_id INTEGER PRIMARY KEY AUTOINCREMENT,
                plugin_id INTEGER NOT NULL,
                assistant_id INTEGER NOT NULL,
                config_key TEXT NOT NULL,
                config_value TEXT,
                updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (plugin_id) REFERENCES Plugins(plugin_id),
                UNIQUE(plugin_id, assistant_id, config_key)
            )",
            [],
        )?;

        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS PluginData (
                data_id INTEGER PRIMARY KEY AUTOINCREMENT,
                plugin_id INTEGER,
                session_id TEXT NOT NULL,
                data_key TEXT NOT NULL,
                data_value TEXT,
                created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
                updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (plugin_id) REFERENCES Plugins(plugin_id)
            )",
            [],
        )?;

        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS PluginRuntime (
                plugin_id INTEGER PRIMARY KEY,
                runtime_type TEXT NOT NULL,
                entry TEXT NOT NULL,
                protocol TEXT,
                checksum TEXT,
                updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (plugin_id) REFERENCES Plugins(plugin_id)
            )",
            [],
        )?;

        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS PluginHookRegistration (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                plugin_id INTEGER NOT NULL,
                hook_name TEXT NOT NULL,
                hook_kind TEXT NOT NULL,
                priority INTEGER NOT NULL DEFAULT 100,
                timeout_ms INTEGER NOT NULL DEFAULT 3000,
                failure_policy TEXT NOT NULL DEFAULT 'log',
                is_active INTEGER NOT NULL DEFAULT 1,
                FOREIGN KEY (plugin_id) REFERENCES Plugins(plugin_id)
            )",
            [],
        )?;

        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS PluginHookAuditLog (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                plugin_id INTEGER NOT NULL,
                hook_name TEXT NOT NULL,
                conversation_id INTEGER,
                message_id INTEGER,
                status TEXT NOT NULL,
                action TEXT,
                duration_ms INTEGER,
                error TEXT,
                created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (plugin_id) REFERENCES Plugins(plugin_id)
            )",
            [],
        )?;

        // 按插件目录名记录安装来源；只有后端核对过官方目录的安装才会写 kind = 'official'。
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS PluginInstallSource (
                folder_name TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                official_id TEXT,
                source_label TEXT NOT NULL,
                archive_sha256 TEXT,
                installed_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
            )",
            [],
        )?;
        self.create_lifecycle_tables()?;
        debug!("Plugin database tables ensured");
        Ok(())
    }

    pub(crate) fn create_lifecycle_tables(&self) -> Result<()> {
        self.conn.execute_batch("CREATE TABLE IF NOT EXISTS PluginLifecycle (
            plugin_id INTEGER PRIMARY KEY REFERENCES Plugins(plugin_id), isolated INTEGER NOT NULL,
            permissions TEXT, retained_source TEXT
        );
        CREATE TABLE IF NOT EXISTS PluginFileCommit (name TEXT PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS PluginLegacyStorageOwner (code TEXT PRIMARY KEY, plugin_id INTEGER NOT NULL);")
    }

    pub(crate) fn grant(&self, id: i64) -> Result<Option<(bool, Option<String>)>> {
        self.conn.query_row("SELECT isolated, permissions FROM PluginLifecycle WHERE plugin_id=?",
            [id], |row| Ok((row.get(0)?, row.get(1)?))).optional()
    }

    pub(crate) fn set_grant(&self, id: i64, isolated: bool, permissions: Option<&str>) -> Result<()> {
        self.conn.execute("INSERT INTO PluginLifecycle(plugin_id,isolated,permissions) VALUES (?1,?2,?3)
            ON CONFLICT(plugin_id) DO UPDATE SET isolated=excluded.isolated,permissions=excluded.permissions",
            params![id, isolated, permissions])?;
        Ok(())
    }

    pub(crate) fn restore_retained(&self, code: &str, source: &str) -> Result<Option<i64>> {
        self.conn.query_row("UPDATE PluginLifecycle SET retained_source=NULL
            WHERE retained_source=?2 AND plugin_id IN (SELECT plugin_id FROM Plugins WHERE folder_name=?1)
            RETURNING plugin_id", params![code,source], |r| r.get(0)).optional()
    }

    pub(crate) fn uses_legacy_storage(&self, code: &str, id: i64) -> Result<bool> {
        self.conn.execute("INSERT OR IGNORE INTO PluginLegacyStorageOwner VALUES (?1,?2)", params![code,id])?;
        self.conn.query_row("SELECT plugin_id=?2 FROM PluginLegacyStorageOwner WHERE code=?1",
            params![code,id], |row| row.get(0))
    }

    pub fn upsert_plugin_install_source(&self, record: &PluginInstallSource) -> Result<()> {
        self.conn.execute(
            "INSERT INTO PluginInstallSource (folder_name, kind, official_id, source_label, archive_sha256, installed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(folder_name) DO UPDATE SET
                kind = excluded.kind,
                official_id = excluded.official_id,
                source_label = excluded.source_label,
                archive_sha256 = excluded.archive_sha256,
                installed_at = excluded.installed_at",
            params![
                record.folder_name,
                record.kind,
                record.official_id,
                record.source_label,
                record.archive_sha256,
                record.installed_at
            ],
        )?;
        Ok(())
    }

    pub fn get_plugin_install_sources(&self) -> Result<Vec<PluginInstallSource>> {
        let mut stmt = self.conn.prepare(
            "SELECT folder_name, kind, official_id, source_label, archive_sha256, installed_at FROM PluginInstallSource",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(PluginInstallSource {
                folder_name: row.get(0)?,
                kind: row.get(1)?,
                official_id: row.get(2)?,
                source_label: row.get(3)?,
                archive_sha256: row.get(4)?,
                installed_at: row.get(5)?,
            })
        })?;
        rows.collect()
    }

    pub fn delete_plugin_install_source(&self, folder_name: &str) -> Result<()> {
        self.conn.execute("DELETE FROM PluginInstallSource WHERE folder_name = ?1", [folder_name])?;
        Ok(())
    }

    // Plugin CRUD
    #[instrument(
        level = "debug",
        skip(self, description, author),
        fields(name, version, folder_name)
    )]
    pub fn add_plugin(
        &self,
        name: &str,
        version: &str,
        folder_name: &str,
        description: Option<&str>,
        author: Option<&str>,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO Plugins (name, version, folder_name, description, author) VALUES (?, ?, ?, ?, ?)",
            params![name, version, folder_name, description, author],
        )?;
        let id = self.conn.last_insert_rowid();
        debug!(plugin_id = id, "Inserted plugin");
        Ok(id)
    }

    #[instrument(level = "debug", skip(self))]
    pub fn get_plugins(&self) -> Result<Vec<Plugin>> {
        let mut stmt = self.conn.prepare(
            "SELECT plugin_id, name, version, folder_name, description, author, created_at, updated_at FROM Plugins WHERE plugin_id NOT IN (SELECT plugin_id FROM PluginLifecycle WHERE retained_source IS NOT NULL) ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Plugin {
                plugin_id: row.get(0)?,
                name: row.get(1)?,
                version: row.get(2)?,
                folder_name: row.get(3)?,
                description: row.get(4)?,
                author: row.get(5)?,
                created_at: row.get(6)?,
                updated_at: row.get(7)?,
            })
        })?;
        let plugins: Vec<Plugin> = rows.collect::<Result<Vec<_>>>()?;
        debug!(count = plugins.len(), "Fetched plugins");
        Ok(plugins)
    }

    #[instrument(level = "debug", skip(self), fields(plugin_id))]
    pub fn get_plugin(&self, plugin_id: i64) -> Result<Option<Plugin>> {
        let plugin = self.conn
            .query_row(
                "SELECT plugin_id, name, version, folder_name, description, author, created_at, updated_at FROM Plugins WHERE plugin_id = ? AND plugin_id NOT IN (SELECT plugin_id FROM PluginLifecycle WHERE retained_source IS NOT NULL)",
                [plugin_id],
                |row| {
                    Ok(Plugin {
                        plugin_id: row.get(0)?,
                        name: row.get(1)?,
                        version: row.get(2)?,
                        folder_name: row.get(3)?,
                        description: row.get(4)?,
                        author: row.get(5)?,
                        created_at: row.get(6)?,
                        updated_at: row.get(7)?,
                    })
                },
            )
            .optional()?;
        debug!(found = plugin.is_some(), "Fetched plugin by id");
        Ok(plugin)
    }

    #[instrument(level = "debug", skip(self, plugin), fields(plugin_id = plugin.plugin_id))]
    pub fn update_plugin(&self, plugin: &Plugin) -> Result<()> {
        let affected = self.conn.execute(
            "UPDATE Plugins SET name = ?, version = ?, folder_name = ?, description = ?, author = ?, updated_at = ? WHERE plugin_id = ?",
            params![
                plugin.name,
                plugin.version,
                plugin.folder_name,
                plugin.description,
                plugin.author,
                plugin.updated_at,
                plugin.plugin_id
            ],
        )?;
        debug!(affected, "Updated plugin");
        Ok(())
    }

    #[instrument(level = "debug", skip(self), fields(plugin_id))]
    pub fn delete_plugin(&self, plugin_id: i64) -> Result<()> {
        super::cascade_delete::delete(&self.conn, "Plugins", plugin_id)?;
        debug!(plugin_id, "Deleted plugin and owned records");
        Ok(())
    }

    // PluginStatus helpers
    #[instrument(level = "debug", skip(self), fields(plugin_id))]
    pub fn get_plugin_status(&self, plugin_id: i64) -> Result<Option<PluginStatus>> {
        let status = self.conn
            .query_row(
                "SELECT status_id, plugin_id, is_active, last_run FROM PluginStatus WHERE plugin_id = ?",
                [plugin_id],
                |row| {
                    Ok(PluginStatus {
                        status_id: row.get(0)?,
                        plugin_id: row.get(1)?,
                        is_active: row.get::<_, i64>(2)? != 0,
                        last_run: row.get(3)?,
                    })
                },
            )
            .optional()?;
        debug!(found = status.is_some(), "Fetched plugin status");
        Ok(status)
    }

    #[instrument(level = "debug", skip(self, last_run), fields(plugin_id, is_active))]
    pub fn upsert_plugin_status(
        &self,
        plugin_id: i64,
        is_active: bool,
        last_run: Option<DateTime<Utc>>,
    ) -> Result<i64> {
        if let Some(existing) = self.get_plugin_status(plugin_id)? {
            let affected = self.conn.execute(
                "UPDATE PluginStatus SET is_active = ?, last_run = ? WHERE status_id = ?",
                params![is_active as i64, last_run, existing.status_id],
            )?;
            debug!(affected, status_id = existing.status_id, "Updated plugin status");
            Ok(existing.status_id)
        } else {
            self.conn.execute(
                "INSERT INTO PluginStatus (plugin_id, is_active, last_run) VALUES (?, ?, ?)",
                params![plugin_id, is_active as i64, last_run],
            )?;
            let id = self.conn.last_insert_rowid();
            debug!(status_id = id, "Inserted plugin status");
            Ok(id)
        }
    }
    // Configurations
    #[instrument(level = "debug", skip(self), fields(plugin_id))]
    pub fn get_plugin_configurations(&self, plugin_id: i64) -> Result<Vec<PluginConfiguration>> {
        let mut stmt = self.conn.prepare(
            "SELECT config_id, plugin_id, config_key, config_value FROM PluginConfigurations WHERE plugin_id = ?",
        )?;
        let rows = stmt.query_map([plugin_id], |row| {
            Ok(PluginConfiguration {
                config_id: row.get(0)?,
                plugin_id: row.get(1)?,
                config_key: row.get(2)?,
                config_value: row.get(3)?,
            })
        })?;
        let configs: Vec<PluginConfiguration> = rows.collect::<Result<Vec<_>>>()?;
        debug!(count = configs.len(), "Fetched plugin configs");
        Ok(configs)
    }

    #[instrument(level = "debug", skip(self, config_value), fields(plugin_id, config_key))]
    pub fn set_plugin_configuration(
        &self,
        plugin_id: i64,
        config_key: &str,
        config_value: Option<&str>,
    ) -> Result<i64> {
        // try update first
        let existing_id: Option<i64> = self
            .conn
            .prepare(
                "SELECT config_id FROM PluginConfigurations WHERE plugin_id = ? AND config_key = ?",
            )?
            .query_row(params![plugin_id, config_key], |row| row.get(0))
            .optional()?;

        match existing_id {
            Some(id) => {
                let affected = self.conn.execute(
                    "UPDATE PluginConfigurations SET config_value = ? WHERE config_id = ?",
                    params![config_value, id],
                )?;
                debug!(affected, config_id = id, "Updated plugin config");
                Ok(id)
            }
            None => {
                self.conn.execute(
                    "INSERT INTO PluginConfigurations (plugin_id, config_key, config_value) VALUES (?, ?, ?)",
                    params![plugin_id, config_key, config_value],
                )?;
                let id = self.conn.last_insert_rowid();
                debug!(config_id = id, "Inserted plugin config");
                Ok(id)
            }
        }
    }
    #[instrument(level = "debug", skip(self), fields(plugin_id, assistant_id))]
    pub fn get_plugin_assistant_configurations(
        &self,
        plugin_id: i64,
        assistant_id: i64,
    ) -> Result<Vec<PluginAssistantConfiguration>> {
        let mut stmt = self.conn.prepare(
            "SELECT config_id, plugin_id, assistant_id, config_key, config_value, updated_at
             FROM PluginAssistantConfigurations
             WHERE plugin_id = ? AND assistant_id = ?
             ORDER BY config_key ASC",
        )?;
        let rows = stmt.query_map(params![plugin_id, assistant_id], |row| {
            Ok(PluginAssistantConfiguration {
                config_id: row.get(0)?,
                plugin_id: row.get(1)?,
                assistant_id: row.get(2)?,
                config_key: row.get(3)?,
                config_value: row.get(4)?,
                updated_at: row.get(5)?,
            })
        })?;
        rows.collect::<Result<Vec<_>>>()
    }

    #[instrument(level = "debug", skip(self, config_value), fields(plugin_id, assistant_id, config_key))]
    pub fn set_plugin_assistant_configuration(
        &self,
        plugin_id: i64,
        assistant_id: i64,
        config_key: &str,
        config_value: Option<&str>,
    ) -> Result<i64> {
        let updated_at = Utc::now();
        self.conn.execute(
            "INSERT INTO PluginAssistantConfigurations
             (plugin_id, assistant_id, config_key, config_value, updated_at)
             VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(plugin_id, assistant_id, config_key) DO UPDATE SET
                config_value = excluded.config_value,
                updated_at = excluded.updated_at",
            params![plugin_id, assistant_id, config_key, config_value, updated_at],
        )?;

        self.conn.query_row(
            "SELECT config_id FROM PluginAssistantConfigurations
             WHERE plugin_id = ? AND assistant_id = ? AND config_key = ?",
            params![plugin_id, assistant_id, config_key],
            |row| row.get(0),
        )
    }

    #[instrument(level = "debug", skip(self), fields(plugin_id, assistant_id))]
    #[allow(dead_code)]
    pub fn delete_plugin_assistant_configurations(
        &self,
        plugin_id: i64,
        assistant_id: i64,
    ) -> Result<()> {
        self.conn.execute(
            "DELETE FROM PluginAssistantConfigurations WHERE plugin_id = ? AND assistant_id = ?",
            params![plugin_id, assistant_id],
        )?;
        Ok(())
    }

    // Data
    #[instrument(level = "debug", skip(self), fields(plugin_id, session_id))]
    pub fn get_plugin_data_by_session(
        &self,
        plugin_id: i64,
        session_id: &str,
    ) -> Result<Vec<PluginData>> {
        let mut stmt = self.conn.prepare(
            "SELECT data_id, plugin_id, session_id, data_key, data_value, created_at, updated_at FROM PluginData WHERE plugin_id = ?1 AND session_id = ?2",
        )?;
        let rows = stmt.query_map(params![plugin_id, session_id], |row| {
            Ok(PluginData {
                data_id: row.get(0)?,
                plugin_id: row.get(1)?,
                session_id: row.get(2)?,
                data_key: row.get(3)?,
                data_value: row.get(4)?,
                created_at: row.get(5)?,
                updated_at: row.get(6)?,
            })
        })?;
        let data: Vec<PluginData> = rows.collect::<Result<Vec<_>>>()?;
        debug!(count = data.len(), "Fetched plugin data by session");
        Ok(data)
    }

    #[instrument(level = "debug", skip(self, data), fields(plugin_id = data.plugin_id, session_id = %data.session_id, data_key = %data.data_key))]
    pub fn add_plugin_data(&self, data: &PluginData) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO PluginData (plugin_id, session_id, data_key, data_value, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
            params![
                data.plugin_id,
                data.session_id,
                data.data_key,
                data.data_value,
                data.created_at,
                data.updated_at
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        debug!(data_id = id, "Inserted plugin data");
        Ok(id)
    }

    #[instrument(level = "debug", skip(self, data_value), fields(data_id))]
    pub fn update_plugin_data(
        &self,
        data_id: i64,
        data_value: Option<&str>,
        updated_at: DateTime<Utc>,
    ) -> Result<()> {
        let affected = self.conn.execute(
            "UPDATE PluginData SET data_value = ?, updated_at = ? WHERE data_id = ?",
            params![data_value, updated_at, data_id],
        )?;
        debug!(affected, "Updated plugin data");
        Ok(())
    }

    #[instrument(level = "debug", skip(self), fields(data_id))]
    #[allow(dead_code)]
    pub fn delete_plugin_data(&self, data_id: i64) -> Result<()> {
        let affected = self.conn.execute("DELETE FROM PluginData WHERE data_id = ?", [data_id])?;
        debug!(affected, "Deleted plugin data");
        Ok(())
    }

    #[instrument(
        level = "debug",
        skip(self, protocol, checksum),
        fields(plugin_id, runtime_type, entry)
    )]
    pub fn upsert_plugin_runtime(
        &self,
        plugin_id: i64,
        runtime_type: &str,
        entry: &str,
        protocol: Option<&str>,
        checksum: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO PluginRuntime (plugin_id, runtime_type, entry, protocol, checksum, updated_at)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(plugin_id) DO UPDATE SET
                runtime_type = excluded.runtime_type,
                entry = excluded.entry,
                protocol = excluded.protocol,
                checksum = excluded.checksum,
                updated_at = excluded.updated_at",
            params![plugin_id, runtime_type, entry, protocol, checksum, Utc::now()],
        )?;
        debug!("Upserted plugin runtime");
        Ok(())
    }

    #[instrument(level = "debug", skip(self), fields(plugin_id))]
    #[allow(dead_code)]
    pub fn get_plugin_runtime(&self, plugin_id: i64) -> Result<Option<PluginRuntime>> {
        self.conn
            .query_row(
                "SELECT plugin_id, runtime_type, entry, protocol, checksum, updated_at
                 FROM PluginRuntime WHERE plugin_id = ?",
                [plugin_id],
                |row| {
                    Ok(PluginRuntime {
                        plugin_id: row.get(0)?,
                        runtime_type: row.get(1)?,
                        entry: row.get(2)?,
                        protocol: row.get(3)?,
                        checksum: row.get(4)?,
                        updated_at: row.get(5)?,
                    })
                },
            )
            .optional()
    }

    #[instrument(level = "debug", skip(self, registrations), fields(plugin_id))]
    pub fn replace_plugin_hook_registrations(
        &self,
        plugin_id: i64,
        registrations: &[NewPluginHookRegistration],
    ) -> Result<()> {
        self.conn.execute(
            "DELETE FROM PluginHookRegistration WHERE plugin_id = ?",
            [plugin_id],
        )?;

        for registration in registrations {
            self.conn.execute(
                "INSERT INTO PluginHookRegistration
                 (plugin_id, hook_name, hook_kind, priority, timeout_ms, failure_policy, is_active)
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
                params![
                    plugin_id,
                    registration.hook_name,
                    registration.hook_kind,
                    registration.priority,
                    registration.timeout_ms,
                    registration.failure_policy,
                    registration.is_active as i64
                ],
            )?;
        }

        debug!(count = registrations.len(), "Replaced plugin hook registrations");
        Ok(())
    }

    #[instrument(level = "debug", skip(self), fields(plugin_id))]
    pub fn get_plugin_hook_registrations(
        &self,
        plugin_id: i64,
    ) -> Result<Vec<PluginHookRegistration>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, plugin_id, hook_name, hook_kind, priority, timeout_ms, failure_policy, is_active
             FROM PluginHookRegistration
             WHERE plugin_id = ?
             ORDER BY priority ASC, hook_name ASC",
        )?;
        let rows = stmt.query_map([plugin_id], |row| {
            Ok(PluginHookRegistration {
                id: row.get(0)?,
                plugin_id: row.get(1)?,
                hook_name: row.get(2)?,
                hook_kind: row.get(3)?,
                priority: row.get(4)?,
                timeout_ms: row.get(5)?,
                failure_policy: row.get(6)?,
                is_active: row.get::<_, i64>(7)? != 0,
            })
        })?;
        rows.collect::<Result<Vec<_>>>()
    }

    #[instrument(level = "debug", skip(self, audit), fields(plugin_id = audit.plugin_id, hook_name = %audit.hook_name))]
    pub fn add_plugin_hook_audit_log(&self, audit: &NewPluginHookAuditLog) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO PluginHookAuditLog
             (plugin_id, hook_name, conversation_id, message_id, status, action, duration_ms, error, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                audit.plugin_id,
                audit.hook_name,
                audit.conversation_id,
                audit.message_id,
                audit.status,
                audit.action,
                audit.duration_ms,
                audit.error,
                Utc::now()
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    #[instrument(level = "debug", skip(self), fields(limit))]
    pub fn list_plugin_hook_audit_logs(&self, limit: i64) -> Result<Vec<PluginHookAuditLog>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, plugin_id, hook_name, conversation_id, message_id, status, action,
                    duration_ms, error, created_at
             FROM PluginHookAuditLog
             ORDER BY id DESC
             LIMIT ?",
        )?;
        let rows = stmt.query_map([limit], |row| {
            Ok(PluginHookAuditLog {
                id: row.get(0)?,
                plugin_id: row.get(1)?,
                hook_name: row.get(2)?,
                conversation_id: row.get(3)?,
                message_id: row.get(4)?,
                status: row.get(5)?,
                action: row.get(6)?,
                duration_ms: row.get(7)?,
                error: row.get(8)?,
                created_at: row.get(9)?,
            })
        })?;
        rows.collect::<Result<Vec<_>>>()
    }
}
