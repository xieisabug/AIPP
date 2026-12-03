use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, Key, KeyInit, Nonce};
use anyhow::{anyhow, Result};
use base64::{engine::general_purpose, Engine as _};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::prelude::*;

#[derive(Serialize, Deserialize)]
pub struct SharedAssistant {
    pub version: String,
    #[serde(rename = "type")]
    pub data_type: String,
    pub data: AssistantShareData,
}

#[derive(Serialize, Deserialize)]
pub struct AssistantShareData {
    pub name: String,
    pub description: Option<String>,
    pub assistant_type: i64,
    pub prompt: String,
    pub model_configs: Vec<ModelConfigShare>,
}

#[derive(Serialize, Deserialize)]
pub struct ModelConfigShare {
    pub name: String,
    pub value: String,
    pub value_type: String,
}

#[derive(Serialize, Deserialize)]
struct SharedProvider {
    pub version: String,
    #[serde(rename = "type")]
    pub data_type: String,
    pub encrypted_data: String,
    pub nonce: String,
    pub salt: Option<String>,
}

// The version fixes the KDF and its cost; an imported envelope cannot choose the work factor.
const PROVIDER_V2: &str = "2.0";
const PROVIDER_V2_AAD: &[u8] = b"aipp:provider-share:2.0";

fn provider_v2_key(password: &str, salt: &[u8; 16]) -> Key<Aes256Gcm> {
    let mut key = Key::<Aes256Gcm>::default();
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, 600_000, &mut key);
    key
}

#[derive(Serialize, Deserialize)]
pub struct ProviderShareData {
    pub name: String,
    pub api_type: String,
    pub endpoint: Option<String>,
    pub api_key: String,
}

/// 压缩并Base64编码助手数据
pub fn compress_assistant_data(assistant: &SharedAssistant) -> Result<String> {
    // 序列化为JSON
    let json_data = serde_json::to_string(assistant)?;

    // 使用gzip压缩
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(json_data.as_bytes())?;
    let compressed = encoder.finish()?;

    // Base64编码
    Ok(general_purpose::STANDARD.encode(compressed))
}

/// 解压缩助手数据
pub fn decompress_assistant_data(compressed_data: &str) -> Result<SharedAssistant> {
    // Base64解码
    let compressed = general_purpose::STANDARD.decode(compressed_data)?;

    // 解压缩
    let mut decoder = GzDecoder::new(&compressed[..]);
    let mut decompressed = String::new();
    decoder.read_to_string(&mut decompressed)?;

    // 反序列化
    let assistant: SharedAssistant = serde_json::from_str(&decompressed)?;
    Ok(assistant)
}

/// 使用密码加密Provider数据
pub fn encrypt_provider_data(provider: &ProviderShareData, password: &str) -> Result<String> {
    let salt: [u8; 16] = rand::random();
    let cipher = Aes256Gcm::new(&provider_v2_key(password, &salt));

    // 生成随机nonce
    let nonce_bytes: [u8; 12] = rand::random();
    let nonce = Nonce::from_slice(&nonce_bytes);

    // 序列化并加密数据
    let json_data = serde_json::to_string(provider)?;
    let encrypted = cipher
        .encrypt(nonce, Payload { msg: json_data.as_bytes(), aad: PROVIDER_V2_AAD })
        .map_err(|e| anyhow!("Encryption failed: {}", e))?;

    let shared_provider = SharedProvider {
        version: PROVIDER_V2.to_string(),
        data_type: "provider".to_string(),
        encrypted_data: general_purpose::STANDARD.encode(encrypted),
        nonce: general_purpose::STANDARD.encode(nonce_bytes),
        salt: Some(general_purpose::STANDARD.encode(salt)),
    };

    // 序列化为JSON并进行base64编码
    let json_string = serde_json::to_string(&shared_provider)?;
    Ok(general_purpose::STANDARD.encode(json_string))
}

/// 使用密码解密Provider数据
pub fn decrypt_provider_data(share_code: &str, password: &str) -> Result<ProviderShareData> {
    // 先进行base64解码
    let json_string = String::from_utf8(general_purpose::STANDARD.decode(share_code)?)?;

    // 反序列化为SharedProvider
    let shared_provider: SharedProvider = serde_json::from_str(&json_string)?;

    // 解码nonce和加密数据
    let nonce_bytes = general_purpose::STANDARD.decode(&shared_provider.nonce)?;
    if shared_provider.data_type != "provider" || nonce_bytes.len() != 12 {
        return Err(anyhow!("提供商分享码不完整或类型不匹配"));
    }
    let nonce = Nonce::from_slice(&nonce_bytes);
    let encrypted_data = general_purpose::STANDARD.decode(&shared_provider.encrypted_data)?;
    let (key, aad): (Key<Aes256Gcm>, &[u8]) = match shared_provider.version.as_str() {
        "1.0" if shared_provider.salt.is_none() => (Sha256::digest(password.as_bytes()), &[]),
        PROVIDER_V2 => {
            let salt = shared_provider.salt.ok_or_else(|| anyhow!("分享码缺少密码盐"))?;
            let salt: [u8; 16] = general_purpose::STANDARD.decode(salt)?
                .try_into().map_err(|_| anyhow!("分享码密码盐长度无效"))?;
            (provider_v2_key(password, &salt), PROVIDER_V2_AAD)
        }
        _ => return Err(anyhow!("无法识别提供商分享码版本，请核对分享码或升级 AIPP")),
    };
    let decrypted = Aes256Gcm::new(&key)
        .decrypt(nonce, Payload { msg: &encrypted_data, aad })
        .map_err(|_| anyhow!("分享码密码不对或内容已损坏"))?;

    // 反序列化
    let json_data = String::from_utf8(decrypted)?;
    let provider: ProviderShareData = serde_json::from_str(&json_data)?;
    Ok(provider)
}

#[cfg(test)]
#[path = "share_utils_tests.rs"]
mod tests;
