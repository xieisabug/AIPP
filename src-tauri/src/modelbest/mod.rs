//! ModelBest has a standard HTTP catalog and a separate FC duplex transport.
#[cfg(desktop)]
pub(crate) mod audio;
#[cfg(desktop)]
pub(crate) mod protocol;
#[cfg(desktop)]
pub(crate) mod realtime;

use crate::db::llm_db::LLMDatabase;

pub const ENDPOINT: &str = "https://api.modelbest.cn/v1/";
pub const DUPLEX: &str = "fc_duplex";

// Only IDs with a supported FC tool + screen protocol qualify. Audio/video
// input modalities alone do not imply a duplex WebSocket session.
pub fn is_duplex(api_type: &str, code: &str) -> bool {
    api_type.eq_ignore_ascii_case("modelbest") && code.eq_ignore_ascii_case("MiniCPM-o-5.5")
}

#[derive(Clone, Debug, serde::Serialize, PartialEq)]
pub struct DuplexModel {
    pub name: String,
    pub code: String,
    pub llm_provider_id: i64,
}

impl DuplexModel {
    pub fn value(&self) -> String {
        format!("{}%%{}", self.code, self.llm_provider_id)
    }
}

pub fn available(db: &LLMDatabase) -> Result<Vec<DuplexModel>, String> {
    let mut stmt = db.conn.prepare(
        "SELECT p.name || ' / ' || m.name, m.code, p.id, p.api_type
         FROM llm_model m JOIN llm_provider p ON p.id = m.llm_provider_id
         WHERE p.is_enabled = 1 ORDER BY p.id, m.id"
    ).map_err(|e| e.to_string())?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(3)?, DuplexModel {
            name: row.get(0)?, code: row.get(1)?, llm_provider_id: row.get(2)?,
        }))
    }).map_err(|e| e.to_string())?;
    let mut models = Vec::new();
    for row in rows {
        let (api, model) = row.map_err(|e| e.to_string())?;
        if is_duplex(&api, &model.code) {
            models.push(model);
        }
    }
    Ok(models)
}

#[tauri::command]
pub fn get_duplex_models_for_select(app_handle: tauri::AppHandle) -> Result<Vec<DuplexModel>, String> {
    available(&LLMDatabase::new(&app_handle).map_err(|e| e.to_string())?)
}

#[cfg(desktop)]
pub fn configured(app: &tauri::AppHandle) -> Result<DuplexModel, String> {
    let settings = crate::db::system_db::SystemDatabase::new(app).map_err(|_| "无法读取管家设置")?;
    let value = settings.get_feature_config("experimental", "butler_duplex_model_id")
        .map_err(|_| "无法读取全双工模型设置")?
        .map(|entry| entry.value).unwrap_or_default();
    let db = LLMDatabase::new(app).map_err(|_| "无法读取提供商")?;
    resolve(&db, &value)
}

pub fn resolve(db: &LLMDatabase, value: &str) -> Result<DuplexModel, String> {
    if value.is_empty() {
        return Err("请先在总管家设置中选择全双工模型".into());
    }
    let model = available(db)?.into_iter().find(|m| m.value() == value)
        .ok_or("全双工模型已移除或提供商已停用，请重新选择")?;
    let rows = db.get_llm_provider_config(model.llm_provider_id).map_err(|_| "无法读取面壁配置")?;
    if !rows.iter().any(|r| r.name == "api_key" && !r.value.trim().is_empty()) {
        return Err("请在模型提供商中填写面壁 API Key".into());
    }
    Ok(model)
}
