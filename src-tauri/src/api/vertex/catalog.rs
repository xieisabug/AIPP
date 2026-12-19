//! The same public directory is used for all projects. Never send provider
//! credentials, endpoints or project identifiers to the helper.
use serde::Deserialize;
use std::time::Duration;

const URL: &str = "https://aipp-helper.xiejingyang.com/api/models/vertex";
const MAX_BYTES: usize = 512 * 1024;

#[derive(Deserialize)]
struct Catalog {
    schema_version: u32,
    provider: String,
    models: Vec<Model>,
}

#[derive(Deserialize)]
pub(crate) struct Model {
    pub code: String,
    pub name: String,
    pub express: bool,
    pub vision_support: bool,
    pub audio_support: bool,
    pub video_support: bool,
}

pub(crate) async fn fetch(proxy: Option<&str>) -> Result<Vec<Model>, String> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15));
    if let Some(url) = proxy {
        builder = builder.proxy(reqwest::Proxy::all(url).map_err(|_| "Vertex AI 目录代理地址无效")?);
    }
    let http = builder.build().map_err(|e| format!("创建模型目录客户端失败：{e}"))?;
    download(http.get(URL)).await
}

async fn download(request: reqwest::RequestBuilder) -> Result<Vec<Model>, String> {
    let mut response = request.send().await
        .map_err(|e| format!("请求 AIPP-helper 的 Vertex AI 目录失败：{}", e.without_url()))?;
    if !response.status().is_success() {
        return Err(format!("AIPP-helper 的 Vertex AI 目录请求失败（HTTP {}）", response.status()));
    }
    let mut data = Vec::new();
    while let Some(bytes) = response.chunk().await.map_err(|_| "Vertex AI 目录响应中断")? {
        if data.len() + bytes.len() > MAX_BYTES { return Err("Vertex AI 目录响应过大".into()); }
        data.extend_from_slice(&bytes);
    }
    let catalog: Catalog = serde_json::from_slice(&data).map_err(|_| "AIPP-helper 返回的 Vertex AI 目录格式无效")?;
    if catalog.schema_version != 1 || catalog.provider != "vertex" || catalog.models.is_empty() {
        return Err("Vertex AI 目录为空或版本不兼容".into());
    }
    for model in &catalog.models {
        if model.name.trim().is_empty() || model.name.len() > 256 || model.name.chars().any(char::is_control)
            || model.code.len() > 128 || super::Auth::Oauth.check_model(&model.code).is_err()
            || (model.express && !model.code.starts_with("gemini-"))
        {
            return Err("Vertex AI 目录包含无效的模型信息".into());
        }
    }
    Ok(catalog.models)
}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
