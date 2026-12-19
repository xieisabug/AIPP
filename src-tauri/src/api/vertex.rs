//! Map AIPP's stored settings and approved vault references to rust-genai credentials.
use crate::db::llm_db::LLMProviderConfig;
use crate::vault::config_ref;
use genai::adapter::vertex::VertexAuth;
pub(super) use genai::adapter::vertex::{VertexAuthMode as Auth, EXPRESS};
use serde::Deserialize;

pub(super) mod catalog;

#[cfg(test)]
#[path = "vertex_tests.rs"]
mod tests;

pub(super) fn auth_mode(configs: &[LLMProviderConfig]) -> Result<Auth, String> {
    let Some(mode) = configs.iter().find(|c| c.name == "vertex_auth") else {
        return Ok(Auth::Oauth); // Existing connections predate the mode setting.
    };
    Auth::deserialize(serde::de::value::StrDeserializer::<serde::de::value::Error>::new(&mode.value))
        .map_err(|_| "无法识别 Vertex AI 认证方式，请重新选择".into())
}

#[derive(Deserialize)]
pub(super) struct Connection {
    pub auth: Auth,
    pub endpoint: String,
    pub api_key: String,
}

impl Connection {
    pub fn validate(&self) -> Result<(), String> {
        self.auth.endpoint(&self.endpoint)?;
        if self.auth == Auth::ServiceAccount {
            config_ref::service_account_reference(&self.api_key)?;
        } else if !config_ref::contains(&self.api_key) {
            VertexAuth::new(self.auth, &self.endpoint, &self.api_key, None)?;
        }
        Ok(())
    }
}

pub(super) struct ConfiguredAuth {
    pub credentials: VertexAuth,
    pub mode: Auth,
}

/// Vertex decisions are project resources. Never fall back to the Gemini Developer API
/// or change the location that was approved for the credential.
pub(super) fn decision_base(configs: &[LLMProviderConfig], model: &str) -> Result<String, String> {
    if model != crate::decision::GEMINI_DECISION_2 {
        return Err("Vertex AI 决策模型请使用 gemini-decision-2".into());
    }
    let mode = auth_mode(configs)?;
    if mode == Auth::ApiKey {
        return Err("Vertex AI 决策模型需要 OAuth 或服务账号，请切换认证方式".into());
    }
    let endpoint = configs.iter().find(|c| c.name == "endpoint").map(|c| c.value.as_str()).unwrap_or_default();
    let base = mode.endpoint(endpoint)?;
    if !base.ends_with("/locations/global/") {
        return Err("AIPP 暂仅支持 global 区域的 Vertex AI 决策模型，请使用 global 连接".into());
    }
    Ok(base)
}

pub(crate) async fn decision_target(
    configs: &[LLMProviderConfig], model: &str, proxy: Option<&str>,
) -> Result<(String, String, Option<String>), String> {
    let base = decision_base(configs, model)?;
    let auth = configured_auth(configs, model, proxy)?;
    let target = auth.credentials.target(model.to_owned()).await?;
    let token = target.auth.single_key_value().map_err(|_| "无法读取 Vertex AI 访问令牌")?;
    // User credentials require a quota project. Service accounts use their own default.
    let quota_project = if auth.mode == Auth::Oauth {
        let project = base.split_once("/projects/").and_then(|(_, path)| path.split('/').next())
            .ok_or("无法读取 Vertex AI 项目 ID")?;
        Some(project.to_owned())
    } else {
        None
    };
    Ok((format!("{base}decisions"), token, quota_project))
}

pub(super) fn configured_auth(
    configs: &[LLMProviderConfig], model: &str, proxy: Option<&str>,
) -> Result<ConfiguredAuth, String> {
    let mode = auth_mode(configs)?;
    let setting = |key: &str| configs.iter().find(|c| c.name == key).map(|c| c.value.as_str()).unwrap_or_default();
    let endpoint = mode.endpoint(setting("endpoint"))?;
    if !model.is_empty() {
        mode.check_model(model)?;
    }
    let document;
    let credential = if mode == Auth::ServiceAccount {
        document = config_ref::vertex_signer_json(configs, &endpoint)?;
        document.as_str()
    } else {
        let key = setting("api_key");
        config_ref::check_provider_destination(configs, key, &endpoint)?;
        key
    };
    let credentials = VertexAuth::new(mode, &endpoint, credential, proxy)?;
    Ok(ConfiguredAuth { credentials, mode })
}
