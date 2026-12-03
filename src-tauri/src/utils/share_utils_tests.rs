use super::*;

#[test]
fn test_assistant_compression() {
    let assistant = SharedAssistant {
        version: "1.0".to_string(),
        data_type: "assistant".to_string(),
        data: AssistantShareData {
            name: "Test Assistant".to_string(),
            description: Some("Test Description".to_string()),
            assistant_type: 0,
            prompt: "Test prompt".to_string(),
            model_configs: vec![ModelConfigShare {
                name: "temperature".to_string(),
                value: "0.7".to_string(),
                value_type: "float".to_string(),
            }],
        },
    };

    let compressed = compress_assistant_data(&assistant).unwrap();
    let decompressed = decompress_assistant_data(&compressed).unwrap();

    assert_eq!(assistant.data.name, decompressed.data.name);
    assert_eq!(assistant.data.prompt, decompressed.data.prompt);
}

#[test]
fn test_provider_encryption() {
    let provider = ProviderShareData {
        name: "Test Provider".to_string(),
        api_type: "openai_api".to_string(),
        endpoint: Some("https://api.openai.com".to_string()),
        api_key: "test-key-123".to_string(),
    };

    let password = "test_password_123";
    let encrypted_share_code = encrypt_provider_data(&provider, password).unwrap();

    let unpack = |code: &str| -> SharedProvider {
        serde_json::from_slice(&general_purpose::STANDARD.decode(code).unwrap()).unwrap()
    };
    let first = unpack(&encrypted_share_code);
    let second = unpack(&encrypt_provider_data(&provider, password).unwrap());
    assert_eq!(first.version, PROVIDER_V2);
    assert_eq!(general_purpose::STANDARD.decode(first.salt.as_ref().unwrap()).unwrap().len(), 16);
    assert_ne!(first.salt, second.salt);
    assert_ne!(first.nonce, second.nonce);
    assert!(decrypt_provider_data(&encrypted_share_code, "incorrect").is_err());

    let decrypted = decrypt_provider_data(&encrypted_share_code, password).unwrap();

    assert_eq!(provider.name, decrypted.name);
    assert_eq!(provider.api_key, decrypted.api_key);
    assert_eq!(provider.api_type, decrypted.api_type);
    assert_eq!(provider.endpoint, decrypted.endpoint);

    let mut corrupt = first;
    let mut ct = general_purpose::STANDARD.decode(&corrupt.encrypted_data).unwrap();
    ct[0] ^= 1;
    corrupt.encrypted_data = general_purpose::STANDARD.encode(ct);
    let corrupt_code = general_purpose::STANDARD.encode(serde_json::to_vec(&corrupt).unwrap());
    assert!(decrypt_provider_data(&corrupt_code, password).is_err());
}

#[test]
fn test_provider_import_legacy_fixture_and_rejects_unknown_format() {
    // Fixed v1 fixture with the old six-character password and a synthetic API key.
    let code = concat!(
        "eyJ2ZXJzaW9uIjoiMS4wIiwidHlwZSI6InByb3ZpZGVyIiwiZW5jcnlwdGVkX2RhdGEiOiJjZy9I",
        "bWo2SUxVOENseEVhR1IyeU9yYTk0UmhQTHRnbjM3UmI5di9UejdISjhJS21WdXhsK29Lb1ljazlv",
        "c1ZVVWx3cGFFZFBNS1NkV2doTVMwZ2Y2SmdlSUxVbHFSc3pNMlVuRXFBdHBRc0hTTnR2anVraXZY",
        "Y2NFbng2R3o3ejdrWT0iLCJub25jZSI6IkJ3Y0hCd2NIQndjSEJ3Y0gifQ=="
    );
    let provider = decrypt_provider_data(code, "abc123").unwrap();
    assert_eq!(provider.name, "Legacy");
    assert_eq!(provider.api_key, "fixture-only");
    assert!(decrypt_provider_data(code, "wrong").is_err());

    let mut envelope: SharedProvider =
        serde_json::from_slice(&general_purpose::STANDARD.decode(code).unwrap()).unwrap();
    for version in [PROVIDER_V2, "3.0"] {
        envelope.version = version.into();
        let modified = general_purpose::STANDARD.encode(serde_json::to_vec(&envelope).unwrap());
        assert!(decrypt_provider_data(&modified, "abc123").is_err());
    }
}
