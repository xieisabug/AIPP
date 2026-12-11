use super::get_db_path;
use crate::utils::path_utils::is_path_under_trusted;
use rusqlite::{params, Connection, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use tracing::{debug, error, instrument};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Assistant {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub assistant_type: Option<i64>, // 0: 普通对话助手, 1: 多模型对比助手，2: 工作流助手，3: 展示助手，4: ACP 助手
    pub is_addition: bool,
    pub created_time: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AssistantModel {
    pub id: i64,
    pub assistant_id: i64,
    pub provider_id: i64,
    pub model_code: String,
    pub alias: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AssistantPrompt {
    pub id: i64,
    pub assistant_id: i64,
    pub prompt: String,
    pub created_time: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AssistantModelConfig {
    pub id: i64,
    pub assistant_id: i64,
    pub assistant_model_id: i64,
    pub name: String,
    pub value: Option<String>,
    pub value_type: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AssistantPromptParam {
    pub id: i64,
    pub assistant_id: i64,
    pub assistant_prompt_id: i64,
    pub param_name: String,
    pub param_type: Option<String>,
    pub param_value: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AssistantMCPConfig {
    pub id: i64,
    pub assistant_id: i64,
    pub mcp_server_id: i64,
    pub is_enabled: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AssistantMCPToolConfig {
    pub id: i64,
    pub assistant_id: i64,
    pub mcp_tool_id: i64,
    pub is_enabled: bool,
    pub is_auto_run: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AssistantWorkspace {
    pub id: i64,
    pub assistant_id: i64,
    pub path: String,
    pub created_time: Option<String>,
    #[serde(default)]
    pub sort_order: i64,
    #[serde(default)]
    pub is_primary: bool,
}

/// Seed values written by `init_assistant` for the quick assistant (id 1).
/// Sync uses them to recognise a device that only has defaults.
// The original seed doubles as a stable "follow default" value, including on older sync peers.
pub const QUICK_ASSISTANT_PROMPT_SEED: &str = "You are a helpful assistant.";
pub fn default_quick_assistant_prompt() -> &'static str {
    include_str!("../../../src/data/quick-assistant-prompt.txt").trim_end()
}
pub const DEFAULT_QUICK_ASSISTANT_MODEL_CONFIGS: [(&str, &str, &str); 4] = [
    ("max_tokens", "1000", "number"),
    ("temperature", "0.75", "float"),
    ("top_p", "1.0", "float"),
    ("stream", "false", "boolean"),
];

pub struct AssistantDatabase {
    pub conn: Connection,
    pub mcp_conn: Connection,
}

impl AssistantDatabase {
    pub fn new(app_handle: &tauri::AppHandle) -> rusqlite::Result<Self> {
        let db_path = get_db_path(app_handle, "assistant.db");
        let conn = Connection::open(db_path.unwrap())?;

        let mcp_db_path = get_db_path(app_handle, "mcp.db");
        let mcp_conn = Connection::open(mcp_db_path.unwrap())?;

        Ok(AssistantDatabase { conn, mcp_conn })
    }

    #[instrument(level = "debug", skip(self), err)]
    pub fn create_tables(&self) -> rusqlite::Result<()> {
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS assistant (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                description TEXT,
                assistant_type INTEGER NOT NULL DEFAULT 0,
                is_addition BOOLEAN NOT NULL DEFAULT 0,
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP
            );",
            [],
        )?;
        self.conn.execute_batch("CREATE TABLE IF NOT EXISTS assistant_appearance_foreign_legacy (key TEXT PRIMARY KEY);
            CREATE TABLE IF NOT EXISTS assistant_appearance (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            assistant_id INTEGER NOT NULL UNIQUE REFERENCES assistant(id) ON DELETE CASCADE,
            value TEXT NOT NULL);
            CREATE TRIGGER IF NOT EXISTS assistant_appearance_cleanup AFTER DELETE ON assistant BEGIN
                DELETE FROM assistant_appearance WHERE assistant_id=OLD.id; END;")?;
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS assistant_model (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                assistant_id INTEGER NOT NULL,
                provider_id INTEGER NOT NULL,
                model_code TEXT NOT NULL,
                alias TEXT
            );",
            [],
        )?;
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS assistant_prompt (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                assistant_id INTEGER,
                prompt TEXT NOT NULL,
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (assistant_id) REFERENCES assistant(id)
            );",
            [],
        )?;
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS assistant_model_config (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                assistant_id INTEGER,
                assistant_model_id INTEGER,
                name TEXT NOT NULL,
                value TEXT,
                value_type TEXT default 'float' not null,
                FOREIGN KEY (assistant_id) REFERENCES assistant(id)
            );",
            [],
        )?;
        // 在创建唯一索引之前清理历史重复数据，保留 (assistant_id, name) 下最小 id 的记录
        let _ = self.conn.execute(
            "DELETE FROM assistant_model_config
             WHERE id NOT IN (
               SELECT MIN(id) FROM assistant_model_config GROUP BY assistant_id, name
             );",
            [],
        );
        // 为常见查询语义增加唯一索引，防止同一助手下同名配置被重复插入
        self.conn.execute(
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_assistant_model_config_unique ON assistant_model_config(assistant_id, name);",
            [],
        )?;
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS assistant_prompt_param (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                assistant_id INTEGER,
                assistant_prompt_id INTEGER,
                param_name TEXT NOT NULL,
                param_type TEXT,
                param_value TEXT,
                FOREIGN KEY (assistant_id) REFERENCES assistant(id),
                FOREIGN KEY (assistant_prompt_id) REFERENCES assistant_prompt(id)
            );",
            [],
        )?;

        super::conversation_db::ensure_column_exists(&self.conn, "assistant", "type_revision", "INTEGER NOT NULL DEFAULT 0")?;
        super::conversation_db::ensure_column_exists(&self.conn, "assistant", "local_type_revision", "INTEGER NOT NULL DEFAULT 0")?;
        self.conn.execute_batch("CREATE TABLE IF NOT EXISTS assistant_type_profile (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            assistant_id INTEGER NOT NULL REFERENCES assistant(id) ON DELETE CASCADE,
            assistant_type INTEGER NOT NULL, provider_id INTEGER, model_code TEXT NOT NULL,
            prompt TEXT, settings TEXT NOT NULL, UNIQUE(assistant_id,assistant_type));
            CREATE TRIGGER IF NOT EXISTS assistant_type_profile_cleanup AFTER DELETE ON assistant BEGIN
                DELETE FROM assistant_type_profile WHERE assistant_id=OLD.id; END;")?;

        // Create assistant MCP configuration table
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS assistant_mcp_config (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                assistant_id INTEGER NOT NULL,
                mcp_server_id INTEGER NOT NULL,
                is_enabled BOOLEAN NOT NULL DEFAULT 1,
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (assistant_id) REFERENCES assistant(id) ON DELETE CASCADE,
                UNIQUE(assistant_id, mcp_server_id)
            );",
            [],
        )?;

        // Create assistant MCP tool configuration table
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS assistant_mcp_tool_config (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                assistant_id INTEGER NOT NULL,
                mcp_tool_id INTEGER NOT NULL,
                is_enabled BOOLEAN NOT NULL DEFAULT 1,
                is_auto_run BOOLEAN NOT NULL DEFAULT 0,
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (assistant_id) REFERENCES assistant(id) ON DELETE CASCADE,
                UNIQUE(assistant_id, mcp_tool_id)
            );",
            [],
        )?;

        // Create assistant workspace table for trusted paths
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS assistant_workspace (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                assistant_id INTEGER NOT NULL,
                path TEXT NOT NULL,
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                sort_order INTEGER NOT NULL DEFAULT 0,
                is_primary INTEGER NOT NULL DEFAULT 0,
                FOREIGN KEY (assistant_id) REFERENCES assistant(id) ON DELETE CASCADE,
                UNIQUE(assistant_id, path)
            );",
            [],
        )?;
        self.ensure_assistant_workspace_columns()?;
        if let Err(err) = self.init_assistant() {
            error!(error = ?err, "init_assistant failed during create_tables");
        } else {
            debug!("assistant default initialization succeeded");
        }
        Ok(())
    }

    #[instrument(level = "debug", skip(self), fields(name = name, assistant_type = assistant_type))]
    pub fn add_assistant(
        &self,
        name: &str,
        description: &str,
        assistant_type: Option<i64>,
        is_addition: bool,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO assistant (name, description, assistant_type, is_addition) VALUES (?, ?, ?, ?)",
            params![name, description, assistant_type, is_addition],
        )?;
        let id = self.conn.last_insert_rowid();
        debug!(assistant_id = id, "assistant inserted");
        Ok(id)
    }
    #[instrument(level = "debug", skip(self), fields(id = id, name = name))]
    pub fn update_assistant(&self, id: i64, name: &str, description: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE assistant SET name = ?, description = ? WHERE id = ?",
            params![name, description, id],
        )?;
        debug!("assistant updated");
        Ok(())
    }

    #[instrument(level = "debug", skip(self), fields(id = id))]
    pub fn delete_assistant(&self, id: i64) -> Result<()> {
        super::cascade_delete::delete(&self.conn, "assistant", id)?;
        debug!("assistant deleted");
        Ok(())
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id))]
    pub fn add_assistant_prompt(&self, assistant_id: i64, prompt: &str) -> Result<i64> {
        let prompt = if assistant_id == 1 && prompt == default_quick_assistant_prompt() {
            QUICK_ASSISTANT_PROMPT_SEED
        } else {
            prompt
        };
        self.conn.execute(
            "INSERT INTO assistant_prompt (assistant_id, prompt) VALUES (?, ?)",
            params![assistant_id, prompt],
        )?;
        let id = self.conn.last_insert_rowid();
        debug!(assistant_prompt_id = id, "assistant prompt inserted");
        Ok(id)
    }

    #[instrument(level = "debug", skip(self), fields(id = id))]
    pub fn update_assistant_prompt(&self, id: i64, prompt: &str) -> Result<()> {
        if prompt == default_quick_assistant_prompt() {
            // Reset every quick-assistant row together, including custom rows from other
            // devices. Keep their identities so the reset can be replayed through sync.
            // Saving an already-default row must not overwrite a new custom row synced
            // since the settings form was opened.
            self.conn.execute(
                "UPDATE assistant_prompt SET prompt = CASE WHEN assistant_id = 1 THEN ?1 ELSE ?3 END
                 WHERE id IN (SELECT ?2 UNION ALL
                     SELECT id FROM assistant_prompt WHERE assistant_id = 1 AND EXISTS (
                         SELECT 1 FROM assistant_prompt WHERE id = ?2 AND assistant_id = 1 AND prompt != ?1
                     ))",
                params![QUICK_ASSISTANT_PROMPT_SEED, id, prompt],
            )?;
            return Ok(());
        }
        self.conn
            .execute("UPDATE assistant_prompt SET prompt = ? WHERE id = ?", params![prompt, id])?;
        debug!("assistant prompt updated");
        Ok(())
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id))]
    pub fn delete_assistant_prompt_by_assistant_id(&self, assistant_id: i64) -> Result<()> {
        super::cascade_delete::delete_by_owner(&self.conn, "assistant_prompt", "assistant_id", assistant_id)?;
        debug!("assistant prompts deleted by assistant_id");
        Ok(())
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id, provider_id = provider_id, model_code = model_code))]
    pub fn add_assistant_model(
        &self,
        assistant_id: i64,
        provider_id: i64,
        model_code: &str,
        alias: &str,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO assistant_model (assistant_id, provider_id, model_code, alias) VALUES (?, ?, ?, ?)",
            params![assistant_id, provider_id, model_code, alias],
        )?;
        let id = self.conn.last_insert_rowid();
        debug!(assistant_model_id = id, "assistant model inserted");
        Ok(id)
    }

    #[instrument(level = "debug", skip(self), fields(id = id, provider_id = provider_id, model_code = model_code))]
    pub fn update_assistant_model(
        &self,
        id: i64,
        provider_id: i64,
        model_code: &str,
        alias: &str,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE assistant_model SET model_code = ?, provider_id = ?, alias = ? WHERE id = ?",
            params![model_code, provider_id, alias, id],
        )?;
        debug!("assistant model updated");
        Ok(())
    }

    /// Clear model bindings that point at a provider being deleted.
    pub fn clear_provider_references(&self, provider_id: i64) -> Result<()> {
        self.conn.execute("UPDATE assistant_type_profile SET provider_id=NULL WHERE provider_id=?1",[provider_id])?;
        self.conn.execute(
            "UPDATE assistant_model SET provider_id = 0, model_code = '', alias = '' WHERE provider_id = ?",
            params![provider_id],
        )?;
        Ok(())
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id, assistant_model_id = assistant_model_id, name = name))]
    pub fn add_assistant_model_config(
        &self,
        assistant_id: i64,
        assistant_model_id: i64,
        name: &str,
        value: &str,
        value_type: &str,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT OR REPLACE INTO assistant_model_config (assistant_id, assistant_model_id, name, value, value_type) VALUES (?, ?, ?, ?, ?)",
            params![assistant_id, assistant_model_id, name, value, value_type],
        )?;
        let id = self.conn.last_insert_rowid();
        debug!(assistant_model_config_id = id, "assistant model config inserted");
        Ok(id)
    }

    #[instrument(level = "debug", skip(self), fields(id = id, name = name))]
    pub fn update_assistant_model_config(&self, id: i64, name: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE assistant_model_config SET name = ?, value = ? WHERE id = ?",
            params![name, value, id],
        )?;
        debug!("assistant model config updated");
        Ok(())
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id))]
    pub fn delete_assistant_model_config_by_assistant_id(&self, assistant_id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM assistant_model_config WHERE assistant_id = ?",
            params![assistant_id],
        )?;
        debug!("assistant model configs deleted by assistant_id");
        Ok(())
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id))]
    pub fn delete_assistant_model_by_assistant_id(&self, assistant_id: i64) -> Result<()> {
        super::cascade_delete::delete_by_owner(&self.conn, "assistant_model", "assistant_id", assistant_id)?;
        debug!("assistant models deleted by assistant_id");
        Ok(())
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id, assistant_prompt_id = assistant_prompt_id, param_name = param_name))]
    pub fn add_assistant_prompt_param(
        &self,
        assistant_id: i64,
        assistant_prompt_id: i64,
        param_name: &str,
        param_type: &str,
        param_value: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO assistant_prompt_param (assistant_id, assistant_prompt_id, param_name, param_type, param_value) VALUES (?, ?, ?, ?, ?)",
            params![assistant_id, assistant_prompt_id, param_name, param_type, param_value],
        )?;
        debug!("assistant prompt param inserted");
        Ok(())
    }

    #[instrument(level = "debug", skip(self), fields(id = id, param_name = param_name))]
    pub fn update_assistant_prompt_param(
        &self,
        id: i64,
        param_name: &str,
        param_type: &str,
        param_value: &str,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE assistant_prompt_param SET param_name = ?, param_type = ?, param_value = ? WHERE id = ?",
            params![param_name, param_type, param_value, id],
        )?;
        debug!("assistant prompt param updated");
        Ok(())
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id))]
    pub fn delete_assistant_prompt_param_by_assistant_id(&self, assistant_id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM assistant_prompt_param WHERE assistant_id = ?",
            params![assistant_id],
        )?;
        debug!("assistant prompt params deleted by assistant_id");
        Ok(())
    }

    #[instrument(level = "debug", skip(self))]
    pub fn get_assistants(&self) -> Result<Vec<Assistant>> {
        let mut stmt = self.conn.prepare("SELECT id, name, description, assistant_type, is_addition, created_time FROM assistant")?;
        let assistant_iter = stmt.query_map(params![], |row| {
            Ok(Assistant {
                id: row.get(0)?,
                name: row.get(1)?,
                description: row.get(2)?,
                assistant_type: row.get(3)?,
                is_addition: row.get(4)?,
                created_time: row.get(5)?,
            })
        })?;

        let mut assistants = Vec::new();
        for assistant in assistant_iter {
            assistants.push(assistant?);
        }
        Ok(assistants)
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id))]
    pub fn get_assistant(&self, assistant_id: i64) -> Result<Assistant> {
        let mut stmt = self.conn.prepare("SELECT id, name, description, assistant_type, is_addition, created_time FROM assistant WHERE id = ?")?;
        let mut assistant_iter = stmt.query_map(params![assistant_id], |row| {
            Ok(Assistant {
                id: row.get(0)?,
                name: row.get(1)?,
                description: row.get(2)?,
                assistant_type: row.get(3)?,
                is_addition: row.get(4)?,
                created_time: row.get(5)?,
            })
        })?;

        if let Some(assistant) = assistant_iter.next() {
            return Ok(assistant?);
        }

        Err(rusqlite::Error::QueryReturnedNoRows)
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id))]
    pub fn get_assistant_model(&self, assistant_id: i64) -> Result<Vec<AssistantModel>> {
        let mut stmt = self.conn.prepare("SELECT id, assistant_id, provider_id, model_code, alias FROM assistant_model WHERE assistant_id = ? ORDER BY id")?;
        let assistant_model_iter = stmt.query_map(params![assistant_id], |row| {
            Ok(AssistantModel {
                id: row.get(0)?,
                assistant_id: row.get(1)?,
                provider_id: row.get::<_, i64>(2)?,
                model_code: row.get(3)?,
                alias: row.get(4)?,
            })
        })?;

        let mut assistant_models = Vec::new();
        for assistant_model in assistant_model_iter {
            assistant_models.push(assistant_model?);
        }
        // Every new client seeds quick assistant 1 with an empty selection.
        // A synced explicit binding has a different natural key and coexists
        // with that row. Do not expose the initialization row as model[0].
        // Keep stored rows/identities intact, and keep all explicit bindings,
        // including invalid ones: model validation must report those errors.
        if assistant_id == 1
            && assistant_models.iter().any(|m| m.provider_id != 0 || !m.model_code.is_empty())
        {
            assistant_models.retain(|m| {
                m.provider_id != 0 || !m.model_code.is_empty() || !m.alias.is_empty()
            });
        }
        Ok(assistant_models)
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id))]
    pub fn get_assistant_prompt(&self, assistant_id: i64) -> Result<Vec<AssistantPrompt>> {
        let mut stmt = self.conn.prepare("SELECT id, assistant_id, prompt, created_time FROM assistant_prompt WHERE assistant_id = ? ORDER BY id")?;
        let assistant_prompt_iter = stmt.query_map(params![assistant_id], |row| {
            Ok(AssistantPrompt {
                id: row.get(0)?,
                assistant_id: row.get(1)?,
                prompt: row.get(2)?,
                created_time: row.get(3)?,
            })
        })?;

        let mut assistant_prompts = Vec::new();
        for assistant_prompt in assistant_prompt_iter {
            assistant_prompts.push(assistant_prompt?);
        }
        // Other devices' initialization prompts have independent sync UUIDs.
        // Keep those rows for replay/deletion, but do not let a seed mask the
        // user's prompt in callers that use prompts[0]. Preserve custom order.
        if assistant_id == 1 {
            if assistant_prompts.iter().any(|p| p.prompt != QUICK_ASSISTANT_PROMPT_SEED) {
                assistant_prompts.retain(|p| p.prompt != QUICK_ASSISTANT_PROMPT_SEED);
            } else if !assistant_prompts.is_empty() {
                assistant_prompts.truncate(1);
                assistant_prompts[0].prompt = default_quick_assistant_prompt().to_owned();
            }
        }
        Ok(assistant_prompts)
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id))]
    pub fn get_assistant_model_configs(
        &self,
        assistant_id: i64,
    ) -> Result<Vec<AssistantModelConfig>> {
        let mut stmt = self.conn.prepare("SELECT id, assistant_id, assistant_model_id, name, value, value_type FROM assistant_model_config WHERE assistant_id = ?")?;
        let assistant_model_config_iter = stmt.query_map(params![assistant_id], |row| {
            Ok(AssistantModelConfig {
                id: row.get(0)?,
                assistant_id: row.get(1)?,
                assistant_model_id: row.get::<_, Option<i64>>(2)?.unwrap_or(-1),
                name: row.get(3)?,
                value: row.get(4)?,
                value_type: row.get(5)?,
            })
        })?;

        let mut assistant_model_configs = Vec::new();
        for assistant_model_config in assistant_model_config_iter {
            assistant_model_configs.push(assistant_model_config?);
        }
        Ok(assistant_model_configs)
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id, assistant_model_id = assistant_model_id))]
    pub fn get_assistant_model_configs_with_model_id(
        &self,
        assistant_id: i64,
        assistant_model_id: i64,
    ) -> Result<Vec<AssistantModelConfig>> {
        let mut stmt = self.conn.prepare("SELECT id, assistant_id, assistant_model_id, name, value, value_type FROM assistant_model_config WHERE assistant_id = ? AND COALESCE(assistant_model_id, -1) = ?")?;
        let assistant_model_config_iter =
            stmt.query_map(params![assistant_id, assistant_model_id], |row| {
                Ok(AssistantModelConfig {
                    id: row.get(0)?,
                    assistant_id: row.get(1)?,
                    assistant_model_id: row.get::<_, Option<i64>>(2)?.unwrap_or(-1),
                    name: row.get(3)?,
                    value: row.get(4)?,
                    value_type: row.get(5)?,
                })
            })?;

        let mut assistant_model_configs = Vec::new();
        for assistant_model_config in assistant_model_config_iter {
            assistant_model_configs.push(assistant_model_config?);
        }
        Ok(assistant_model_configs)
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id))]
    pub fn get_assistant_prompt_params(
        &self,
        assistant_id: i64,
    ) -> Result<Vec<AssistantPromptParam>> {
        let mut stmt = self.conn.prepare("SELECT id, assistant_id, assistant_prompt_id, param_name, param_type, param_value FROM assistant_prompt_param WHERE assistant_id = ?")?;
        let assistant_prompt_param_iter = stmt.query_map(params![assistant_id], |row| {
            Ok(AssistantPromptParam {
                id: row.get(0)?,
                assistant_id: row.get(1)?,
                assistant_prompt_id: row.get(2)?,
                param_name: row.get(3)?,
                param_type: row.get(4)?,
                param_value: row.get(5)?,
            })
        })?;

        let mut assistant_prompt_params = Vec::new();
        for assistant_prompt_param in assistant_prompt_param_iter {
            assistant_prompt_params.push(assistant_prompt_param?);
        }
        Ok(assistant_prompt_params)
    }

    #[instrument(level = "debug", skip(self), err)]
    pub fn init_assistant(&self) -> Result<()> {
        // 1) 初始化默认助手（幂等）
        self.conn.execute(
            "INSERT OR IGNORE INTO assistant (id, name, description, is_addition) VALUES (1, '快速使用助手', '快捷键呼出的快速使用助手', 0)",
            [],
        )?;

        // 2) 默认 prompt：仅当该助手没有任何 prompt 时再插入
        let prompts = self.get_assistant_prompt(1)?;
        if prompts.is_empty() {
            self.add_assistant_prompt(1, QUICK_ASSISTANT_PROMPT_SEED)?;
        }

        // 3) 确保存在一个默认 model
        let mut models = self.get_assistant_model(1)?;
        if models.is_empty() {
            let model_id = self.add_assistant_model(1, 0, "", "")?;
            // 重新读取，供下面使用
            models = vec![AssistantModel {
                id: model_id,
                assistant_id: 1,
                provider_id: 0,
                model_code: "".to_string(),
                alias: "".to_string(),
            }];
        }
        let model_id = models[0].id;

        // Sampling defaults belong to the quick assistant's API profile only.
        if self.get_assistant(1)?.assistant_type == Some(4) {
            return Ok(());
        }
        // 4) 默认配置：仅当同名配置不存在时插入（按助手维度去重）
        let existing_configs = self.get_assistant_model_configs(1)?;
        let mut existing_names: std::collections::HashSet<String> =
            existing_configs.into_iter().map(|c| c.name).collect();

        for (name, value, value_type) in DEFAULT_QUICK_ASSISTANT_MODEL_CONFIGS {
            if !existing_names.contains(name) {
                let _ = self.add_assistant_model_config(1, model_id, name, value, value_type)?;
                existing_names.insert(name.to_string());
            }
        }

        Ok(())
    }

    // MCP Configuration Methods
    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id))]
    pub fn get_assistant_mcp_configs(&self, assistant_id: i64) -> Result<Vec<AssistantMCPConfig>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, assistant_id, mcp_server_id, is_enabled FROM assistant_mcp_config WHERE assistant_id = ?"
        )?;
        let mcp_config_iter = stmt.query_map(params![assistant_id], |row| {
            Ok(AssistantMCPConfig {
                id: row.get(0)?,
                assistant_id: row.get(1)?,
                mcp_server_id: row.get(2)?,
                is_enabled: row.get(3)?,
            })
        })?;

        let mut mcp_configs = Vec::new();
        for mcp_config in mcp_config_iter {
            mcp_configs.push(mcp_config?);
        }
        Ok(mcp_configs)
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id, mcp_server_id = mcp_server_id, is_enabled = is_enabled))]
    pub fn upsert_assistant_mcp_config(
        &self,
        assistant_id: i64,
        mcp_server_id: i64,
        is_enabled: bool,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO assistant_mcp_config (assistant_id, mcp_server_id, is_enabled) VALUES (?, ?, ?)",
            params![assistant_id, mcp_server_id, is_enabled],
        )?;
        debug!("assistant mcp config upserted");
        Ok(())
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id))]
    pub fn get_assistant_mcp_tool_configs(
        &self,
        assistant_id: i64,
    ) -> Result<Vec<AssistantMCPToolConfig>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, assistant_id, mcp_tool_id, is_enabled, is_auto_run FROM assistant_mcp_tool_config WHERE assistant_id = ?"
        )?;
        let mcp_tool_config_iter = stmt.query_map(params![assistant_id], |row| {
            Ok(AssistantMCPToolConfig {
                id: row.get(0)?,
                assistant_id: row.get(1)?,
                mcp_tool_id: row.get(2)?,
                is_enabled: row.get(3)?,
                is_auto_run: row.get(4)?,
            })
        })?;

        let mut mcp_tool_configs = Vec::new();
        for mcp_tool_config in mcp_tool_config_iter {
            mcp_tool_configs.push(mcp_tool_config?);
        }
        Ok(mcp_tool_configs)
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id, mcp_tool_id = mcp_tool_id, is_enabled = is_enabled, is_auto_run = is_auto_run))]
    pub fn upsert_assistant_mcp_tool_config(
        &self,
        assistant_id: i64,
        mcp_tool_id: i64,
        is_enabled: bool,
        is_auto_run: bool,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO assistant_mcp_tool_config (assistant_id, mcp_tool_id, is_enabled, is_auto_run) VALUES (?, ?, ?, ?)",
            params![assistant_id, mcp_tool_id, is_enabled, is_auto_run],
        )?;
        debug!("assistant mcp tool config upserted");
        Ok(())
    }

    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id))]
    pub fn get_assistant_mcp_servers_with_tools(
        &self,
        assistant_id: i64,
    ) -> Result<
        Vec<(i64, String, Option<String>, bool, Vec<(i64, String, String, bool, bool, String)>)>,
    > {
        // 使用一条 SQL 语句获取所有需要的数据，避免 N+1 查询问题
        // 注意：由于涉及两个数据库（assistant.db 和 mcp.db），我们需要分两步查询，但可以优化为批量查询

        // 1. 获取所有启用的服务器及其配置状态
        let mut server_stmt = self.mcp_conn.prepare(
            "
            SELECT s.id, s.name, s.command
            FROM mcp_server s
            WHERE s.is_enabled = 1
            ORDER BY s.name
        ",
        )?;
        let servers: Vec<(i64, String, Option<String>)> = server_stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        if servers.is_empty() {
            return Ok(Vec::new());
        }

        // 2. 批量获取所有服务器的配置状态
        let server_ids: Vec<String> = servers.iter().map(|(id, _, _)| id.to_string()).collect();
        let server_ids_placeholder = vec!["?"; server_ids.len()].join(",");
        let server_config_sql = format!(
            "SELECT mcp_server_id, is_enabled FROM assistant_mcp_config 
             WHERE assistant_id = ? AND mcp_server_id IN ({})",
            server_ids_placeholder
        );

        let mut server_config_stmt = self.conn.prepare(&server_config_sql)?;
        let mut server_config_params = vec![assistant_id];
        server_config_params.extend(servers.iter().map(|(id, _, _)| *id));

        let server_configs: std::collections::HashMap<i64, bool> = server_config_stmt
            .query_map(rusqlite::params_from_iter(server_config_params), |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?))
            })?
            .collect::<Result<std::collections::HashMap<_, _>, _>>()?;

        // 3. 获取所有工具信息（一次性获取所有服务器的工具）
        let tools_sql = format!(
            "SELECT t.id, t.server_id, t.tool_name, t.tool_description, t.parameters
             FROM mcp_server_tool t
             WHERE t.server_id IN ({}) AND t.is_enabled = 1
             ORDER BY t.server_id, t.tool_name",
            server_ids_placeholder
        );

        let mut tools_stmt = self.mcp_conn.prepare(&tools_sql)?;
        let all_tools: Vec<(i64, i64, String, String, String)> = tools_stmt
            .query_map(rusqlite::params_from_iter(servers.iter().map(|(id, _, _)| *id)), |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        // 4. 批量获取工具配置状态
        let mut tool_configs: std::collections::HashMap<i64, (bool, bool)> =
            std::collections::HashMap::new();
        if !all_tools.is_empty() {
            let tool_ids: Vec<String> =
                all_tools.iter().map(|(id, _, _, _, _)| id.to_string()).collect();
            let tool_ids_placeholder = vec!["?"; tool_ids.len()].join(",");
            let tool_config_sql = format!(
                "SELECT mcp_tool_id, is_enabled, is_auto_run FROM assistant_mcp_tool_config 
                 WHERE assistant_id = ? AND mcp_tool_id IN ({})",
                tool_ids_placeholder
            );

            let mut tool_config_stmt = self.conn.prepare(&tool_config_sql)?;
            let mut tool_config_params = vec![assistant_id];
            tool_config_params.extend(all_tools.iter().map(|(id, _, _, _, _)| *id));

            tool_configs = tool_config_stmt
                .query_map(rusqlite::params_from_iter(tool_config_params), |row| {
                    Ok((row.get::<_, i64>(0)?, (row.get::<_, bool>(1)?, row.get::<_, bool>(2)?)))
                })?
                .collect::<Result<std::collections::HashMap<_, _>, _>>()?;
        }

        // 5. 组织数据结构
        let mut result = Vec::new();
        for (server_id, server_name, server_command) in servers {
            let server_is_enabled = server_configs.get(&server_id).copied().unwrap_or(false);

            // 获取该服务器的所有工具
            let server_tools: Vec<(i64, String, String, bool, bool, String)> = all_tools
                .iter()
                .filter(|(_, sid, _, _, _)| *sid == server_id)
                .map(|(tool_id, _, tool_name, tool_description, tool_parameters)| {
                    let (tool_is_enabled, tool_is_auto_run) =
                        tool_configs.get(tool_id).copied().unwrap_or((true, false)); // Default: enabled but not auto-run

                    (
                        *tool_id,
                        tool_name.clone(),
                        tool_description.clone(),
                        tool_is_enabled,
                        tool_is_auto_run,
                        tool_parameters.clone(),
                    )
                })
                .collect();

            result.push((server_id, server_name, server_command, server_is_enabled, server_tools));
        }

        debug!(server_count = result.len(), "fetched assistant mcp servers with tools");
        Ok(result)
    }

    // Assistant Workspace Methods

    fn ensure_assistant_workspace_columns(&self) -> Result<()> {
        let mut stmt = self.conn.prepare("PRAGMA table_info(assistant_workspace)")?;
        let columns: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>>>()?;
        if !columns.iter().any(|c| c == "sort_order") {
            self.conn.execute(
                "ALTER TABLE assistant_workspace ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !columns.iter().any(|c| c == "is_primary") {
            self.conn.execute(
                "ALTER TABLE assistant_workspace ADD COLUMN is_primary INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        Ok(())
    }

    /// Get all workspace paths for an assistant
    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id))]
    pub fn get_assistant_workspaces(&self, assistant_id: i64) -> Result<Vec<AssistantWorkspace>> {
        let _ = self.ensure_assistant_workspace_columns();
        let mut stmt = self.conn.prepare(
            "SELECT id, assistant_id, path, created_time, sort_order, is_primary
             FROM assistant_workspace
             WHERE assistant_id = ?
             ORDER BY is_primary DESC, sort_order ASC, id ASC"
        )?;
        let workspace_iter = stmt.query_map(params![assistant_id], |row| {
            Ok(AssistantWorkspace {
                id: row.get(0)?,
                assistant_id: row.get(1)?,
                path: row.get(2)?,
                created_time: row.get(3)?,
                sort_order: row.get(4)?,
                is_primary: row.get::<_, i64>(5)? != 0,
            })
        })?;

        let mut workspaces = Vec::new();
        for workspace in workspace_iter {
            workspaces.push(workspace?);
        }
        debug!(workspace_count = workspaces.len(), "assistant workspaces loaded");
        Ok(workspaces)
    }

    /// Add a workspace path for an assistant
    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id, path = path))]
    pub fn add_assistant_workspace(&self, assistant_id: i64, path: &str) -> Result<i64> {
        let _ = self.ensure_assistant_workspace_columns();
        let next_order: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM assistant_workspace WHERE assistant_id = ?1",
            params![assistant_id],
            |row| row.get(0),
        )?;
        self.conn.execute(
            "INSERT OR IGNORE INTO assistant_workspace (assistant_id, path, sort_order) VALUES (?1, ?2, ?3)",
            params![assistant_id, path, next_order],
        )?;
        let id = self.conn.last_insert_rowid();
        debug!(workspace_id = id, "assistant workspace inserted");
        Ok(id)
    }

    /// A previous "set primary" stores a workspace flag as well as the Agent cwd.
    /// Release that flag when the user edits the cwd so it cannot shadow the new value.
    pub fn save_agent_working_directory(&self, assistant_id: i64, model_id: i64, value: &str) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE assistant_workspace SET is_primary = 0 WHERE assistant_id = ?1 AND is_primary = 1
             AND COALESCE((SELECT value FROM assistant_model_config
                 WHERE assistant_id = ?1 AND name = 'acp_working_directory'), '') <> ?2",
            params![assistant_id, value],
        )?;
        tx.execute(
            "INSERT INTO assistant_model_config (assistant_id, assistant_model_id, name, value, value_type)
             VALUES (?1, ?2, 'acp_working_directory', ?3, 'string')
             ON CONFLICT(assistant_id, name) DO UPDATE SET value = excluded.value",
            params![assistant_id, model_id, value],
        )?;
        tx.commit()
    }

    /// Mark an existing workspace row as the assistant's primary workspace.
    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id, workspace_id = workspace_id))]
    pub fn set_primary_assistant_workspace(&self, assistant_id: i64, workspace_id: i64) -> Result<()> {
        let _ = self.ensure_assistant_workspace_columns();
        self.conn.execute(
            "UPDATE assistant_workspace SET is_primary = 0 WHERE assistant_id = ?1",
            params![assistant_id],
        )?;
        self.conn.execute(
            "UPDATE assistant_workspace SET is_primary = 1, sort_order = 0 WHERE assistant_id = ?1 AND id = ?2",
            params![assistant_id, workspace_id],
        )?;
        Ok(())
    }

    /// Remove a workspace path by ID
    #[instrument(level = "debug", skip(self), fields(id = id))]
    pub fn remove_assistant_workspace(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM assistant_workspace WHERE id = ?", params![id])?;
        debug!("assistant workspace deleted");
        Ok(())
    }
    /// Check if a path is in the assistant's workspace (prefix match)
    #[instrument(level = "debug", skip(self), fields(assistant_id = assistant_id))]
    pub fn is_path_in_assistant_workspace(&self, assistant_id: i64, path: &str) -> Result<bool> {
        let workspaces = self.get_assistant_workspaces(assistant_id)?;
        let target_path = Path::new(path);

        for workspace in workspaces {
            let workspace_path = Path::new(&workspace.path);
            // 使用规范化路径比较（Windows 兼容）
            if is_path_under_trusted(target_path, workspace_path) {
                debug!(path = %path, workspace = %workspace.path, "Path matches assistant workspace");
                return Ok(true);
            }
        }

        Ok(false)
    }
}
