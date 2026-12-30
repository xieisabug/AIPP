//! Machine-local account models. A generation ties observations to the account that opened a process.
use super::{NativeConfig, probe_models};
use crate::db::llm_db::LLMDatabase;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::{Arc, LazyLock, Mutex}};
use tokio::sync::Mutex as AsyncMutex;
use tauri::Manager;

type Models = Vec<(String, String)>;
#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct EffortLevel {
    value: String,
    label: String,
}

static GATES: LazyLock<Mutex<HashMap<i64, Arc<AsyncMutex<()>>>>> = LazyLock::new(Default::default);

pub(super) fn gate(provider_id: i64) -> Arc<AsyncMutex<()>> {
    GATES.lock().unwrap().entry(provider_id).or_default().clone()
}

pub(super) struct Catalog {
    provider_id: i64,
    pub(super) generation: String,
}

impl Catalog {
    pub(super) fn open(app: &tauri::AppHandle, id: i64, config: &NativeConfig) -> Result<Self, String> {
        let wire = &config.wire;
        // Match the credentials inherited by the bridge even when no form override is set.
        // Do not invalidate a catalog for unrelated changes such as Node's PATH.
        let effective = |name: &str| config.env.get(name).cloned().or_else(|| std::env::var(name).ok());
        let env = ["GEMINI_HOME", "GEMINI_API_KEY", "GOOGLE_API_KEY", "GOOGLE_GENAI_USE_VERTEXAI",
            "GOOGLE_APPLICATION_CREDENTIALS", "GOOGLE_CLOUD_PROJECT", "GOOGLE_CLOUD_LOCATION"].map(effective);
        let scope = serde_json::json!([env, wire["runtime"].as_str().unwrap_or("cli"),
            wire["command"], wire["harness"]]);
        let hash = hex::encode(Sha256::digest(scope.to_string()));
        Self::bind(&LLMDatabase::new(app).map_err(|e|e.to_string())?.conn, id, &hash)
            .map_err(|e|e.to_string())
    }

    fn bind(conn: &Connection, id: i64, scope: &str) -> rusqlite::Result<Self> {
        conn.execute("INSERT INTO antigravity_model_catalog(provider_id, scope, generation)
            VALUES (?1, ?2, lower(hex(randomblob(16))))
            ON CONFLICT(provider_id) DO UPDATE SET scope=excluded.scope,
                generation=excluded.generation, models=NULL, efforts_by_model='{}' WHERE scope<>excluded.scope", params![id, scope])?;
        let generation = conn.query_row("SELECT generation FROM antigravity_model_catalog WHERE provider_id=? AND scope=?",
            params![id, scope], |row|row.get(0))?;
        Ok(Self { provider_id: id, generation })
    }

    fn read(&self, conn: &Connection) -> Result<Option<Models>, String> {
        let raw: Option<String> = conn.query_row("SELECT models FROM antigravity_model_catalog WHERE provider_id=? AND generation=?",
            params![self.provider_id, self.generation], |row|row.get(0)).map_err(|e|e.to_string())?;
        raw.map(|s|serde_json::from_str(&s)).transpose().map_err(|e|format!("读取 Antigravity 模型缓存失败：{e}"))
    }

    fn save(&self, conn: &Connection, models: &Models, refresh: bool) -> Result<(), String> {
        if models.is_empty() { return Err("Antigravity 未返回可用模型".into()); }
        let raw = serde_json::to_string(models).map_err(|e|e.to_string())?;
        let updated = conn.execute("UPDATE antigravity_model_catalog SET models=?1,
            generation=CASE WHEN ?4 THEN lower(hex(randomblob(16))) ELSE generation END,
            efforts_by_model=CASE WHEN ?4 THEN '{}' ELSE efforts_by_model END WHERE provider_id=?2 AND generation=?3",
            params![raw, self.provider_id, self.generation, refresh]).map_err(|e|e.to_string())?;
        if updated == 0 { return Err("Antigravity 账号或配置已更改".into()); }
        Ok(())
    }

    pub(super) fn save_models(&self, app: &tauri::AppHandle, models: &Models) -> Result<(), String> {
        self.save(&LLMDatabase::new(app).map_err(|e|e.to_string())?.conn, models, false)
    }

    async fn effort_options(&self, conn: &mut Connection, model: &str,
        probe: impl std::future::Future<Output = Result<Value, String>>,
    ) -> Result<Vec<EffortLevel>, String> {
        let cached: Option<String> = conn.query_row(
            "SELECT entry.value FROM antigravity_model_catalog, json_each(efforts_by_model) AS entry
             WHERE provider_id=?1 AND generation=?2 AND entry.key=?3",
            params![self.provider_id, self.generation, model], |row| row.get(0),
        ).optional().map_err(|e| e.to_string())?;
        if let Some(raw) = cached {
            return serde_json::from_str(&raw).map_err(|e| format!("读取 Antigravity 思考强度缓存失败：{e}"));
        }

        let levels: Vec<EffortLevel> = serde_json::from_value(probe.await?)
            .map_err(|e| format!("Antigravity 返回的思考强度列表格式无效：{e}"))?;
        let raw = serde_json::to_string(&levels).map_err(|e| e.to_string())?;
        let updated = conn.execute(
            "UPDATE antigravity_model_catalog
             SET efforts_by_model=json_patch(efforts_by_model, json_object(?3, json(?4)))
             WHERE provider_id=?1 AND generation=?2",
            params![self.provider_id, self.generation, model, raw],
        ).map_err(|e| e.to_string())?;
        if updated == 0 { return Err("Antigravity 账号或配置已更改".into()); }
        Ok(levels)
    }

    pub(super) fn observe(&self, app: &tauri::AppHandle, options: &[Value]) {
        let Some(choices) = options.iter().find(|o| o["category"] == "model" || o["id"] == "model")
            .and_then(|o|o["options"].as_array()) else { return };
        let models = choices.iter().filter_map(|c| {
            let code = c["value"].as_str()?.trim();
            (!code.is_empty()).then(|| (code.into(), c["name"].as_str().unwrap_or(code).into()))
        }).collect();
        if let Err(error) = self.save_models(app, &models) {
            tracing::warn!(provider_id=self.provider_id, %error, "Antigravity session catalog update skipped");
        }
    }
}

pub(crate) async fn models(app: &tauri::AppHandle, id: i64, config: NativeConfig, refresh: bool) -> Result<Models, String> {
    let lock = gate(id);
    let _guard = lock.lock().await;
    let ticket = Catalog::open(app, id, &config)?;
    if !refresh {
        if let Some(models) = ticket.read(&LLMDatabase::new(app).map_err(|e|e.to_string())?.conn)? {
            return Ok(models);
        }
    }
    let models = probe_models("antigravity", config).await?;
    ticket.save(&LLMDatabase::new(app).map_err(|e|e.to_string())?.conn, &models, refresh)?;
    Ok(models)
}

#[cfg(test)]
#[path = "antigravity_catalog_tests.rs"]
mod tests;

/// Serialize cache misses with account changes and other probes for this provider.
#[tauri::command]
pub(crate) async fn get_antigravity_effort_options(app: tauri::AppHandle, assistant_id: i64,
    provider_id: i64, model_code: String) -> Result<Vec<EffortLevel>, String> {
    let lock = gate(provider_id);
    let _guard = lock.lock().await;
    let assistant = crate::api::assistant_api::get_assistant(app.clone(), assistant_id)?;
    let mut db = LLMDatabase::new(&app).map_err(|e| e.to_string())?;
    let provider = db.get_llm_provider(provider_id).map_err(|e| e.to_string())?;
    if assistant.assistant.assistant_type != Some(4) || provider.api_type != "antigravity" {
        return Err("请选择 Antigravity 智能体提供商".into());
    }
    let settings = db.get_llm_provider_config(provider_id).map_err(|e| e.to_string())?;
    let model = Some(model_code.as_str()).filter(|code| !code.is_empty() && *code != super::DEFAULT_MODEL);
    let mut config = super::configuration(&assistant.model_configs, &settings, model.map(str::to_owned)).map_err(|e| e.to_string())?;
    super::configure_instance(&app, provider_id, "antigravity", &mut config).map_err(|e| e.to_string())?;
    let ticket = Catalog::open(&app, provider_id, &config)?;
    ticket.effort_options(&mut db.conn, model.unwrap_or(super::DEFAULT_MODEL), async {
        let state = app.state::<crate::FeatureConfigState>();
        let proxy = crate::api::ai::config::agent_network_proxy(&settings, &*state.config_feature_map.lock().await);
        config.apply_proxy("antigravity", proxy.as_deref());
        let node = super::env::prepare_bridge_launch("antigravity", &mut config).await?;
        super::env::bridge_call(&node, &config.cwd, &config.env,
            serde_json::json!({"type":"antigravity_efforts","id":"efforts","config":config.wire}),
            std::time::Duration::from_secs(60), |_| {}).await
    }).await
}
