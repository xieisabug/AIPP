//! Vertex AI credential selection. JSON keys are local signers, never HTTP header values.
use crate::db::llm_db::LLMProviderConfig;
use crate::vault::config_ref;
use aws_lc_rs::{rand::SystemRandom, signature::{RsaKeyPair, RSA_PKCS1_SHA256}};
use base64::{engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}, Engine};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::{Arc, LazyLock}, time::{Duration, Instant}};
use tokio::sync::Mutex;

#[cfg(test)]
#[path = "vertex_tests.rs"]
mod tests;

pub const EXPRESS: &str = "https://aiplatform.googleapis.com/v1/publishers/google/";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Auth { Oauth, ApiKey, ServiceAccount }

impl Auth {
    pub fn name(self) -> &'static str {
        match self {
            Self::Oauth => "oauth",
            Self::ApiKey => "api_key",
            Self::ServiceAccount => "service_account",
        }
    }

    pub fn from_configs(configs: &[LLMProviderConfig]) -> Result<Self, String> {
        match configs.iter().find(|c| c.name == "vertex_auth").map(|c| c.value.as_str()) {
            None | Some("oauth") => Ok(Self::Oauth),
            Some("api_key") => Ok(Self::ApiKey),
            Some("service_account") => Ok(Self::ServiceAccount),
            _ => Err("无法识别 Vertex AI 认证方式，请重新选择".into()),
        }
    }

    pub fn check_endpoint(self, endpoint: &str) -> Result<(), String> {
        if (self == Self::ApiKey) != (endpoint == EXPRESS) {
            return Err("Vertex AI 认证方式与接口地址不匹配，请重新保存连接".into());
        }
        Ok(())
    }

    pub fn check_model(self, code: &str) -> Result<(), String> {
        super::genai_client::validate_vertex_model(code)?;
        if self == Self::ApiKey && !code.starts_with("gemini-") {
            return Err("Vertex AI API Key 仅支持 Gemini。使用 Claude 请切换到 OAuth 或服务账号 JSON。".into());
        }
        Ok(())
    }
}

#[derive(Deserialize)]
pub struct Connection {
    pub auth: Auth,
    pub endpoint: String,
    pub api_key: String,
}

impl Connection {
    pub fn validate(&self) -> Result<(), String> {
        let endpoint = super::genai_client::provider_destination("vertex", Some(&self.endpoint))?;
        self.auth.check_endpoint(&endpoint)?;
        if self.auth == Auth::ServiceAccount {
            config_ref::service_account_reference(&self.api_key)?;
        } else if self.api_key.is_empty() || self.api_key.starts_with('{')
            || !self.api_key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("请检查 Vertex AI 凭据，不能包含空白、Bearer 前缀或 JSON".into());
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Credentials {
    #[serde(rename = "type")]
    kind: String,
    client_email: String,
    private_key: String,
    private_key_id: Option<String>,
    token_uri: Option<String>,
}

struct Token {
    fingerprint: [u8; 32],
    value: String,
    refresh_at: Instant,
}

type Slot = Arc<Mutex<Option<Token>>>;
// Concurrent turns with the same provider share one refresh. Never cache a private key here.
static TOKENS: LazyLock<std::sync::Mutex<HashMap<i64, Slot>>> = LazyLock::new(Default::default);

pub struct ServiceAccount {
    email: String,
    kid: Option<String>,
    key: RsaKeyPair,
    fingerprint: [u8; 32],
    slot: Slot,
    proxy: Option<String>,
    pub endpoint: String,
}

impl ServiceAccount {
    pub fn from_configs(configs: &[LLMProviderConfig], proxy: Option<&str>) -> Result<Self, String> {
        let credential = configs.iter().find(|c| c.name == "api_key").ok_or("请导入服务账号 JSON")?;
        let endpoint = super::genai_client::provider_destination("vertex",
            configs.iter().find(|c| c.name == "endpoint").map(|c| c.value.as_str()))?;
        Auth::ServiceAccount.check_endpoint(&endpoint)?;
        let json = config_ref::vertex_signer_json(configs, &endpoint)?;
        let credentials: Credentials = serde_json::from_str(&json)
            .map_err(|_| "无法读取服务账号 JSON，请检查 type、client_email 和 private_key 字段")?;
        if credentials.kind != "service_account" || !credentials.client_email.ends_with(".gserviceaccount.com") {
            return Err("请使用 Google Cloud 下载的服务账号密钥 JSON".into());
        }
        if credentials.token_uri.as_deref().is_some_and(|url| url != TOKEN_URL) {
            return Err("服务账号的 token_uri 不是 Google OAuth 令牌地址，已停止请求".into());
        }
        let pem = credentials.private_key.trim().strip_prefix("-----BEGIN PRIVATE KEY-----")
            .and_then(|v| v.strip_suffix("-----END PRIVATE KEY-----"))
            .ok_or("服务账号需要 PKCS#8 格式的 PEM 私钥")?;
        let der = STANDARD.decode(pem.split_ascii_whitespace().collect::<String>())
            .map_err(|_| "服务账号私钥 Base64 无效")?;
        let key = RsaKeyPair::from_pkcs8(&der).map_err(|_| "服务账号 RSA 私钥无效，请重新导入密钥文件")?;
        let fingerprint = Sha256::new().chain_update(json).chain_update([0]).chain_update(&endpoint).finalize().into();
        let slot = TOKENS.lock().map_err(|_| "读取服务账号令牌缓存失败")?
            .entry(credential.llm_provider_id).or_default().clone();
        Ok(Self { email: credentials.client_email, kid: credentials.private_key_id, key,
            fingerprint, slot, proxy: proxy.map(str::to_owned), endpoint })
    }

    fn assertion(&self, now: i64) -> Result<String, String> {
        let mut header = serde_json::json!({"alg":"RS256","typ":"JWT"});
        if let Some(kid) = &self.kid { header["kid"] = kid.clone().into(); }
        let claims = serde_json::json!({"iss":self.email,"scope":SCOPE,"aud":TOKEN_URL,"iat":now,"exp":now+3600});
        let input = format!("{}.{}", URL_SAFE_NO_PAD.encode(header.to_string()), URL_SAFE_NO_PAD.encode(claims.to_string()));
        let mut signature = vec![0; self.key.public_modulus_len()];
        self.key.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), input.as_bytes(), &mut signature)
            .map_err(|_| "服务账号 JWT 签名失败")?;
        Ok(format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature)))
    }

    pub async fn token(&self) -> Result<String, String> {
        self.exchange(TOKEN_URL).await
    }

    async fn exchange(&self, url: &str) -> Result<String, String> {
        let mut cached = self.slot.lock().await;
        let now = Instant::now();
        if let Some(token) = cached.as_ref() {
            if token.fingerprint == self.fingerprint && now < token.refresh_at {
                return Ok(token.value.clone());
            }
        }
        let assertion = self.assertion(chrono::Utc::now().timestamp())?;
        let mut builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15));
        if let Some(proxy) = self.proxy.as_deref().filter(|s| !s.trim().is_empty()) {
            builder = builder.proxy(reqwest::Proxy::all(proxy).map_err(|_| "服务账号令牌请求的代理地址无效")?);
        }
        let client = builder.build().map_err(|_| "无法创建 Google OAuth 客户端")?;
        // Base64url JWT only contains unreserved form characters. Never relay a server's raw
        // error body: it could include the signed assertion, a bearer token or account details.
        let response = client.post(url).header("Content-Type", "application/x-www-form-urlencoded")
            .body(format!("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion={assertion}"))
            .send().await.map_err(|e| format!("服务账号获取 Google OAuth 令牌失败: {}", e.without_url()))?;
        let status = response.status();
        if !status.is_success() {
            let error = response.json::<serde_json::Value>().await.ok();
            let reason = match error.as_ref().and_then(|e| e["error"].as_str()) {
                Some("invalid_grant") => "invalid_grant，请检查本机时间、服务账号和密钥状态",
                Some("invalid_client") => "invalid_client，请检查服务账号是否已停用",
                Some("invalid_scope") => "invalid_scope，Google 拒绝了 cloud-platform 授权范围",
                _ => "Google 未提供可安全显示的错误原因",
            };
            return Err(format!("服务账号换取访问令牌失败（HTTP {status}）：{reason}"));
        }
        #[derive(Deserialize)]
        struct Reply { access_token: String, expires_in: u64, token_type: String }
        let reply: Reply = response.json().await.map_err(|_| "Google OAuth 返回的令牌响应格式无效")?;
        if !reply.token_type.eq_ignore_ascii_case("bearer") || reply.expires_in == 0
            || reply.access_token.is_empty() || !reply.access_token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("Google OAuth 未返回有效的 Bearer 访问令牌".into());
        }
        *cached = Some(Token { fingerprint: self.fingerprint, value: reply.access_token.clone(),
            refresh_at: now + Duration::from_secs(reply.expires_in.min(3600).saturating_sub(60)) });
        Ok(reply.access_token)
    }
}
