//! Apply input modalities at read time. Provider discovery remains independent of
//! the daily catalog and of explicit, per-account choices.
use super::llm_db::{is_local_agent_api_type, LLMDatabase, LLMModel};
use rusqlite::OptionalExtension;
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, RwLock},
};

type Inputs = [bool; 3]; // image, audio, video
type Catalog = HashMap<String, HashMap<String, Inputs>>;

fn endpoint_key(raw: &str) -> Option<String> {
    let url = reqwest::Url::parse(raw.trim()).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    Some(url.as_str().trim_end_matches('/').to_owned())
}

fn parse(providers: &Value) -> Catalog {
    let mut catalog = Catalog::new();
    for (_, provider) in providers.as_object().into_iter().flatten() {
        let endpoints: Vec<_> = provider["endpoints"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| endpoint_key(v.as_str()?))
            .collect();
        for (code, offer) in provider["models"].as_object().into_iter().flatten() {
            let Some(inputs) = offer["inputs"].as_array() else { continue };
            if inputs.is_empty() || code.is_empty() {
                continue;
            }
            let flags = ["image", "audio", "video"].map(|kind| inputs.iter().any(|v| v == kind));
            let specific;
            let targets = if let Some(raw) = offer["endpoint"].as_str() {
                let Some(key) = endpoint_key(raw) else { continue };
                specific = [key];
                specific.as_slice()
            } else {
                endpoints.as_slice()
            };
            for key in targets {
                // Multiple offers on one URL and ID must agree before adding a capability.
                catalog
                    .entry(key.clone())
                    .or_default()
                    .entry(code.clone())
                    .and_modify(|bits| {
                        for i in 0..3 {
                            bits[i] &= flags[i];
                        }
                    })
                    .or_insert(flags);
            }
        }
    }
    catalog
}

static CATALOG: LazyLock<RwLock<Arc<Catalog>>> = LazyLock::new(|| {
    let bundled: Value = serde_json::from_str(include_str!("../onboarding/model-inputs.json"))
        .expect("bundled input catalog");
    RwLock::new(Arc::new(parse(&bundled["providers"])))
});

pub(crate) fn install(app: &tauri::AppHandle, preset: &Value) {
    use tauri::Emitter;
    let next = parse(&preset["recommendation_catalog"]["providers"]);
    if next.is_empty() {
        return;
    } // Older helper responses only include pricing.
    let mut catalog = CATALOG.write().unwrap_or_else(|e| e.into_inner());
    if **catalog != next {
        *catalog = Arc::new(next);
        drop(catalog);
        let _ = app.emit("llm_provider_changed", ());
    }
}

pub(crate) struct ProviderInputs {
    moss: bool,
    catalog: Arc<Catalog>,
    endpoint: Option<String>,
    overrides: HashMap<String, [Option<bool>; 2]>,
}

impl ProviderInputs {
    pub(crate) fn load(db: &LLMDatabase, id: i64, api: &str) -> rusqlite::Result<Self> {
        let configured: Option<String> = db.conn.query_row(
            "SELECT value FROM llm_provider_config WHERE llm_provider_id=? AND name='endpoint' ORDER BY id DESC LIMIT 1",
            [id], |r| r.get(0)).optional()?.flatten();
        let known_default = matches!(
            api,
            "openai" | "openai_api" | "deepseek" | "anthropic" | "gemini" | "groq" | "xai"
        );
        let has_url = configured.as_deref().is_some_and(|s| !s.trim().is_empty());
        let endpoint = if !is_local_agent_api_type(api) && (known_default || has_url) {
            crate::api::genai_client::provider_destination(api, configured.as_deref())
                .ok()
                .and_then(|url| endpoint_key(&url))
        } else {
            None
        };
        let mut stmt = db
            .conn
            .prepare("SELECT code,vision,audio FROM model_input_override WHERE provider_id=?")?;
        let overrides = stmt
            .query_map([id], |r| Ok((r.get(0)?, [r.get(1)?, r.get(2)?])))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Self {
            moss: api.eq_ignore_ascii_case("moss"),
            catalog: CATALOG.read().unwrap_or_else(|e| e.into_inner()).clone(),
            endpoint,
            overrides,
        })
    }

    pub(crate) fn resolve(&self, code: &str, raw: Inputs) -> Inputs {
        if self.moss {
            use crate::api::moss;
            return match moss::mode(code) {
                super::llm_db::DEFAULT_MODEL_REQUEST_MODE => {
                    let [vision, audio] = self.overrides.get(code).copied().unwrap_or_default();
                    [vision.unwrap_or(true), audio.unwrap_or(false), true]
                }
                moss::TRANSCRIPTION => [false, true, false],
                _ => [false; 3],
            };
        }
        let suggested = self
            .endpoint
            .as_ref()
            .and_then(|key| self.catalog.get(key))
            .and_then(|models| models.get(code))
            .copied()
            .unwrap_or_default();
        let [vision, audio] = self.overrides.get(code).copied().unwrap_or_default();
        [
            vision.unwrap_or(raw[0] || suggested[0]),
            audio.unwrap_or(raw[1] || suggested[1]),
            raw[2] || suggested[2],
        ]
    }
}

pub(super) fn apply_detail(
    db: &LLMDatabase,
    api: &str,
    model: &mut LLMModel,
) -> rusqlite::Result<()> {
    let rules = ProviderInputs::load(db, model.llm_provider_id, api)?;
    [model.vision_support, model.audio_support, model.video_support] = rules
        .resolve(&model.code, [model.vision_support, model.audio_support, model.video_support]);
    Ok(())
}

#[cfg(test)]
#[path = "model_inputs_tests.rs"]
mod tests;
