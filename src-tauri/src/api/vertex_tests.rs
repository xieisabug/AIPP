use super::*;

#[test]
fn test_vertex_connection_requires_vault_for_service_account() {
    let mut connection = Connection {
        auth: Auth::ServiceAccount,
        endpoint: "https://aiplatform.googleapis.com/v1/projects/demo/locations/global/".into(),
        api_key: r#"{"private_key":"never-store"}"#.into(),
    };
    assert!(connection.validate().is_err());
    connection.api_key = "vault://00000000-0000-0000-0000-000000000001".into();
    connection.validate().unwrap();
    connection.endpoint = EXPRESS.into();
    assert!(connection.validate().is_err());
    connection.auth = Auth::ApiKey;
    connection.validate().unwrap();
    connection.api_key = r#"{"private_key":"never-store"}"#.into();
    assert!(connection.validate().is_err());
    connection.auth = Auth::Oauth;
    assert!(connection.validate().is_err());
}

#[test]
fn test_vertex_service_account_requires_an_approved_vault_binding() {
    let row = |name: &str, value: &str| LLMProviderConfig {
        id: 0, name: name.into(), value: value.into(), llm_provider_id: 7,
        append_location: String::new(), is_addition: false,
    };
    let mut configs = vec![
        row("vertex_auth", "service_account"),
        row("endpoint", "https://aiplatform.googleapis.com/v1/projects/demo/locations/global/"),
        row("api_key", "vault://00000000-0000-0000-0000-000000000001"),
    ];
    let error = |configs: &[LLMProviderConfig]| configured_auth(configs, "gemini-test", None).err().unwrap();
    assert!(error(&configs).contains("保险箱"));
    configs.push(row(config_ref::PROVIDER_GUARD,
        r#"{"sites":[],"credentials":["test"],"context":"fixture","secrets":["fixture-private-document"]}"#));
    assert!(error(&configs).contains("没有被确认"));
    configs[3].value = configs[3].value.replace("[]", r#"["https://aiplatform.googleapis.com"]"#);
    let detail = error(&configs);
    assert!(detail.contains("service account"));
    assert!(!detail.contains("fixture-private-document"));
}
