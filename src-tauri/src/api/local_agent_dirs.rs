//! Local provider settings. Only these directory overrides are forwarded to a child.
//! agent_dir_* keys are outside both the public and encrypted sync allowlists.
use crate::db::llm_db::{LLMDatabase, LLMProviderConfig};
use crate::errors::AppError;
use std::{collections::HashMap, path::PathBuf};

pub const XDG: &[&str] = &["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"];
pub const NATIVE: &[&str] = &[
    "PI_CODING_AGENT_DIR", "KIRO_HOME", "GEMINI_HOME",
    "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME",
];

pub fn variable(driver: &str) -> Option<&'static str> {
    match driver {
        "codex_app_server" => Some("CODEX_HOME"),
        "claude_sdk" | "claude-code-acp" => Some("CLAUDE_CONFIG_DIR"),
        "pi" => Some("PI_CODING_AGENT_DIR"),
        "kiro" => Some("KIRO_HOME"),
        "opencode" => Some("XDG_CONFIG_HOME"),
        "antigravity" => Some("GEMINI_HOME"),
        "kimi" => Some("KIMI_CODE_HOME"),
        "dsh-acp-server" => Some("DSH_HOME"),
        _ => None,
    }
}

pub fn directory(key: &str, value: &str) -> Result<PathBuf, String> {
    let path = shellexpand::path::tilde_with_context(std::path::Path::new(value.trim()), dirs::home_dir).into_owned();
    if !path.is_absolute() {
        return Err(format!("{key} 需要绝对路径或以 ~/ 开头的路径"));
    }
    if !path.is_dir() {
        return Err(format!("{key} 目录不存在或无法访问：{}", path.display()));
    }
    if key == "KIRO_HOME" {
        let canonical = path.canonicalize().map_err(|e| format!("无法读取 KIRO_HOME：{e}"))?;
        let home = dirs::home_dir().and_then(|p| p.canonicalize().ok());
        if canonical.parent().is_none() || home.is_some_and(|home| home.starts_with(&canonical)) {
            return Err("Kiro 会忽略根目录、用户主目录及其上级目录，请选择其他目录".into());
        }
    }
    Ok(path)
}

pub fn apply(env: &mut HashMap<String, String>, configs: &[LLMProviderConfig], variables: &[&str]) -> Result<(), AppError> {
    for &var in variables {
        let key = format!("agent_dir_{var}");
        let Some(item) = configs.iter().find(|c| c.name == key && !c.value.trim().is_empty()) else { continue };
        let dir = directory(var, &item.value).map_err(AppError::ProviderError)?;
        // One explicit directory wins over a legacy env entry, including case variants on Windows.
        if cfg!(windows) {
            env.retain(|name, _| !name.eq_ignore_ascii_case(var));
        }
        env.insert(var.into(), dir.display().to_string());
    }
    Ok(())
}

/// Blank overrides retain the pre-directory session namespace. Use the resolved
/// paths captured at launch, never a later read of potentially edited settings.
pub fn session_scope(configs: &[LLMProviderConfig], env: &HashMap<String, String>, keys: &[&str]) -> String {
    let mut paths = std::collections::BTreeMap::new();
    for &key in keys {
        let name = format!("agent_dir_{key}");
        if configs.iter().any(|c| c.name == name && !c.value.trim().is_empty()) {
            if let Some(path) = env.get(key) {
                paths.insert(key, path.as_str());
            }
        }
    }
    directory_digest(&paths)
}

fn directory_digest(paths: &std::collections::BTreeMap<&str, &str>) -> String {
    use sha2::{Digest, Sha256};
    if paths.is_empty() { return String::new(); }
    hex::encode(Sha256::digest(serde_json::json!(paths).to_string()))
}

pub fn save_opencode(db: &LLMDatabase, id: i64, values: &HashMap<String, String>) -> Result<(), String> {
    if values.len() != XDG.len() { return Err("请一起提交 OpenCode 的四个目录".into()); }
    let mut entries = Vec::new();
    for &key in XDG {
        let name = format!("agent_dir_{key}");
        let value = values.get(&name).ok_or_else(|| format!("缺少 {key}"))?.trim();
        if !value.is_empty() { directory(key, value)?; }
        entries.push((name, value));
    }
    let tx = db.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    if db.get_llm_provider(id).map_err(|e| e.to_string())?.api_type != "opencode" {
        return Err("此提供商不是 OpenCode".into());
    }
    for (name, value) in entries {
        db.update_llm_provider_config(id, &name, value).map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

pub const AGY_PENDING: &str = "antigravity_reconfigure";
pub const AGY_NOTICE: &str = "旧版 Antigravity 凭据不再自动使用。请在 agy 中配置凭据，再到提供商设置确认使用外部配置。";

// Previous managed personal logins ignored Google environment credentials.
// Preserve the directory, but do not silently switch the authentication method
// when the external CLI inherits such a credential on the first upgrade.
fn agy_external_auth(overrides: &HashMap<String, String>) -> bool {
    let value = |key: &str| overrides.get(key).cloned().or_else(|| std::env::var(key).ok());
    ["GEMINI_API_KEY", "GOOGLE_API_KEY"].iter().any(|k| value(k).is_some_and(|v| !v.is_empty()))
        || value("GOOGLE_GENAI_USE_VERTEXAI").as_deref() == Some("true")
}

/// Adopt only existing legacy profiles. The marker also remembers a deliberate
/// return to the default directory. Never open the old key or touch profile files.
pub fn migrate_antigravity(
    db: &LLMDatabase, conversations: &rusqlite::Connection, root: &std::path::Path,
) -> rusqlite::Result<()> {
    let tx = db.conn.unchecked_transaction()?;
    let mut stmt = tx.prepare(
        "SELECT p.id,
           EXISTS(SELECT 1 FROM llm_provider_config c WHERE c.llm_provider_id=p.id
                AND c.name='antigravity_auth_method' AND c.value='gemini-api-key'),
           EXISTS(SELECT 1 FROM llm_provider_config c WHERE c.llm_provider_id=p.id
                AND c.name='antigravity_auth_method' AND c.value='oauth-personal'),
           EXISTS(SELECT 1 FROM llm_provider_config c WHERE c.llm_provider_id=p.id
                AND c.name='agent_dir_GEMINI_HOME'),
           EXISTS(SELECT 1 FROM llm_provider_config c WHERE c.llm_provider_id=p.id
                AND c.name='antigravity_api_key' AND length(trim(c.value))>0)
         FROM llm_provider p WHERE p.api_type='antigravity'
           AND NOT EXISTS(SELECT 1 FROM llm_provider_config c WHERE c.llm_provider_id=p.id AND c.name=?1)")?;
    let rows = stmt.query_map([AGY_PENDING], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?,
        r.get::<_, bool>(2)?, r.get::<_, bool>(3)?, r.get::<_, bool>(4)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    for (id, key_mode, personal, configured, has_key) in rows {
        // Some early rows only recorded the key. An explicit personal login
        // still takes precedence over a leftover key from an older selection.
        let key = key_mode || (!personal && has_key);
        let path = root.join(id.to_string());
        let exists = path.is_dir();
        let mut external_auth = false;
        if !configured && exists && !key {
            let mut env = HashMap::new();
            let mut vars = tx.prepare("SELECT value FROM llm_provider_config
                WHERE llm_provider_id=? AND name='acp_env_vars'")?;
            for raw in vars.query_map([id], |row| row.get::<_, String>(0))? {
                super::ai::acp::merge_acp_env_blob(&mut env, &raw?);
            }
            external_auth = agy_external_auth(&env);
            let path = path.to_string_lossy();
            db.update_llm_provider_config(id, "agent_dir_GEMINI_HOME", &path)?;
            // Only previously owned sessions that are staying in the same home
            // qualify. An interrupted upgrade can safely repeat this update.
            let scope = directory_digest(&std::collections::BTreeMap::from([("GEMINI_HOME", path.as_ref())]));
            conversations.execute("UPDATE acp_session SET directory_scope=?1
                WHERE agent_kind='antigravity' AND provider_instance_id=?2 AND directory_scope=''",
                rusqlite::params![scope, id])?;
        }
        let reason = if key {
            "key"
        } else if external_auth {
            "environment"
        } else if personal && !configured && !exists {
            "missing"
        } else {
            ""
        };
        if !reason.is_empty() {
            // Old account handles must not be resumed under new credentials,
            // including when the user confirms the default (blank) home.
            conversations.execute("UPDATE acp_session SET directory_scope='retired'
                WHERE agent_kind='antigravity' AND provider_instance_id=?1", [id])?;
        }
        db.update_llm_provider_config(id, AGY_PENDING, reason)?;
    }
    tx.commit()
}

#[cfg(test)]
#[path = "local_agent_dirs_tests.rs"]
mod tests;
