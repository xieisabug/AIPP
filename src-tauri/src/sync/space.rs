//! Authenticated wire format for encrypted spaces. The local outbox, conflict
//! resolver and apply journal always see the original stable business identities.
use super::*;
use aes_gcm::aead::Payload;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};

const TYPE: &str = "sealed.v1";
const INVALID: &str = "同步密文、身份或版本校验失败，已停止应用，保留本机数据";

#[derive(Clone)]
pub(super) struct Cipher {
    generation: String,
    root: [u8; 32],
}

impl std::fmt::Debug for Cipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cipher([redacted])")
    }
}

fn mac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut h = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("valid HMAC key");
    for part in parts {
        h.update(&(part.len() as u64).to_be_bytes());
        h.update(part);
    }
    h.finalize().into_bytes().into()
}

impl Cipher {
    pub(super) fn generate(generation: &str) -> Self {
        Self { generation: generation.into(), root: rand::random() }
    }

    pub(super) fn export(&self) -> String {
        format!("aipp1.{}.{}", self.generation, URL_SAFE_NO_PAD.encode(self.root))
    }

    pub(super) fn import(generation: &str, saved: &str) -> Result<Self, String> {
        let prefix = format!("aipp1.{generation}.");
        let raw = saved.trim().strip_prefix(&prefix).ok_or("密钥不属于当前空间")?;
        let root = URL_SAFE_NO_PAD
            .decode(raw)
            .map_err(|_| "密钥格式错误")?
            .try_into()
            .map_err(|_| "密钥长度错误")?;
        Ok(Self { generation: generation.into(), root })
    }

    pub(super) fn generation(&self) -> &str {
        &self.generation
    }

    fn subkey(&self, purpose: &[u8]) -> [u8; 32] {
        mac(&self.root, &[b"AIPP-space-v1", self.generation.as_bytes(), purpose])
    }

    pub(super) fn proof(&self) -> String {
        hex::encode(self.subkey(b"verify"))
    }

    pub(super) fn vault_key(&self) -> Result<secrets::SecretKey, String> {
        let salt = self.subkey(b"vault-salt");
        secrets::derive_key(&URL_SAFE_NO_PAD.encode(self.subkey(b"vault")), &salt[..16], 600_000)
    }

    pub(super) fn identity(&self, kind: &str, id: &str) -> String {
        hex::encode(mac(&self.subkey(b"identity"), &[kind.as_bytes(), id.as_bytes()]))
    }

    fn aad(&self, id: &str, event: &str, op: &str, version: i64) -> Vec<u8> {
        serde_json::to_vec(&(TYPE, &self.generation, id, event, op, version))
            .expect("serialize identity")
    }

    pub(super) fn seal(&self, item: &PushEvent) -> Result<PushEvent, String> {
        let mut wire = item.clone();
        wire.object_id = self.identity(&item.object_type, &item.object_id);
        wire.object_type = TYPE.to_string();
        let plain = serde_json::to_vec(&(&item.object_type, &item.object_id, &item.payload))
            .map_err(|_| "无法序列化同步内容")?;
        let version = item.base_version.unwrap_or_default().checked_add(1).ok_or(INVALID)?;
        let aad = self.aad(&wire.object_id, &item.event_id, &item.operation, version);
        // Idempotent retry of an unchanged event must reproduce identical bytes.
        // Bind the entire plaintext as well as AAD, using an independent nonce key.
        let digest = mac(&self.subkey(b"nonce"), &[&aad, &plain]);
        let nonce = &digest[..12];
        let aes = Aes256Gcm::new_from_slice(&self.subkey(b"payload")).map_err(|_| INVALID)?;
        let encrypted = aes
            .encrypt(Nonce::from_slice(nonce), Payload { msg: &plain, aad: &aad })
            .map_err(|_| "加密同步内容失败")?;
        wire.payload = Some(
            json!({"fields":{"event":item.event_id, "box":BASE64.encode([nonce, &encrypted].concat())},"refs":{}}),
        );
        Ok(wire)
    }

    pub(super) fn seal_request(&self, request: &mut PushRequest) -> Result<(), String> {
        for event in &mut request.events {
            *event = self.seal(event)?;
        }
        request.device_name = "AIPP".into();
        Ok(())
    }

    fn open(
        &self,
        kind: &str,
        id: &str,
        event: Option<&str>,
        operation: &str,
        version: i64,
        envelope: &Option<JsonValue>,
    ) -> Result<(String, String, Option<JsonValue>), String> {
        let fields = &envelope.as_ref().ok_or(INVALID)?["fields"];
        let source = fields["event"].as_str().ok_or(INVALID)?;
        if kind != TYPE || event.is_some_and(|v| source != v) {
            return Err(INVALID.into());
        }
        let bytes = BASE64.decode(fields["box"].as_str().ok_or(INVALID)?).map_err(|_| INVALID)?;
        if bytes.len() < 29 {
            return Err(INVALID.into());
        }
        let aad = self.aad(id, source, operation, version);
        let aes = Aes256Gcm::new_from_slice(&self.subkey(b"payload")).map_err(|_| INVALID)?;
        let plain = aes
            .decrypt(Nonce::from_slice(&bytes[..12]), Payload { msg: &bytes[12..], aad: &aad })
            .map_err(|_| INVALID)?;
        let result: (String, String, Option<JsonValue>) =
            serde_json::from_slice(&plain).map_err(|_| INVALID)?;
        if self.identity(&result.0, &result.1) != id {
            return Err(INVALID.into());
        }
        Ok(result)
    }

    pub(super) fn restore_pull(&self, changes: &mut [PullChange]) -> Result<(), String> {
        for row in changes {
            if row.deleted_at.is_some() != (row.operation == "delete") {
                return Err(INVALID.into());
            }
            (row.object_type, row.object_id, row.payload) = self.open(
                &row.object_type,
                &row.object_id,
                Some(&row.event_id),
                &row.operation,
                row.version,
                &row.payload,
            )?;
        }
        Ok(())
    }

    pub(super) fn restore_push(
        &self,
        events: &[(i64, PushEvent)],
        body: &mut PushResponse,
    ) -> Result<(), String> {
        for accepted in &mut body.accepted {
            let event =
                &events.iter().find(|(_, e)| e.event_id == accepted.event_id).ok_or(INVALID)?.1;
            if accepted.object_type != TYPE
                || accepted.object_id != self.identity(&event.object_type, &event.object_id)
                || accepted.server_version
                    != event.base_version.unwrap_or_default().checked_add(1).ok_or(INVALID)?
            {
                return Err(INVALID.into());
            }
            accepted.object_type.clone_from(&event.object_type);
            accepted.object_id.clone_from(&event.object_id);
        }
        for conflict in &mut body.conflicts {
            (conflict.object_type, conflict.object_id, conflict.server_payload) = self.open(
                &conflict.object_type,
                &conflict.object_id,
                None,
                &conflict.server_operation,
                conflict.server_version,
                &conflict.server_payload,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encrypted_space_binds_event_version_operation_and_identity() {
        let key = Cipher::generate("space-a");
        let other = Cipher::import("space-a", &key.export()).unwrap();
        assert!(Cipher::import("space-b", &key.export()).is_err());
        let mut item = PushEvent {
            event_id: "evt".into(),
            object_type: "conversation.message".into(),
            object_id: "private-id".into(),
            operation: "upsert".into(),
            base_version: Some(3),
            local_version: 1,
            payload: Some(json!({"fields":{"text":"private-text"}})),
            created_at: Utc::now().to_rfc3339(),
            client_schema_version: 2,
            object_schema_version: 1,
        };
        for op in ["upsert", "delete"] {
            item.operation = op.into();
            if op == "delete" {
                item.payload = None;
            }
            let wire = key.seal(&item).unwrap();
            assert!(!serde_json::to_string(&wire).unwrap().contains("private"));
            assert_eq!(wire.payload, other.seal(&item).unwrap().payload);
            let decode = |cipher: &Cipher, event: &str, action: &str, version: i64, id: &str| {
                cipher.open(TYPE, id, Some(event), action, version, &wire.payload)
            };
            let result = decode(&other, "evt", op, 4, &wire.object_id).unwrap();
            assert_eq!(
                result,
                (item.object_type.clone(), item.object_id.clone(), item.payload.clone())
            );
            assert!(decode(&other, "bad", op, 4, &wire.object_id).is_err());
            assert!(decode(&other, "evt", op, 5, &wire.object_id).is_err());
            assert!(decode(&other, "evt", "fake", 4, &wire.object_id).is_err());
            assert!(decode(&other, "evt", op, 4, "bad").is_err());
            assert!(decode(&Cipher::generate("space-a"), "evt", op, 4, &wire.object_id).is_err());
        }
    }
}
