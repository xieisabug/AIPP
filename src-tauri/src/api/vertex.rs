//! Map AIPP's stored settings and approved vault references to rust-genai credentials.
use crate::db::llm_db::LLMProviderConfig;
use crate::vault::config_ref;
use genai::adapter::vertex::VertexAuth;
pub(super) use genai::adapter::vertex::{VertexAuthMode as Auth, EXPRESS};
use serde::Deserialize;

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
