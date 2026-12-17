use super::*;
use aws_lc_rs::{
    encoding::{AsDer, Pkcs8V1Der},
    rsa::KeySize,
    signature::{KeyPair, UnparsedPublicKey, RSA_PKCS1_2048_8192_SHA256},
};
use tokio::io::AsyncWriteExt;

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

#[tokio::test]
async fn test_vertex_service_account_guard_signature_and_token_refresh() {
    let key = RsaKeyPair::generate(KeySize::Rsa2048).unwrap();
    let der: Pkcs8V1Der<'_> = key.as_der().unwrap();
    let mut json = serde_json::json!({
        "type":"service_account", "client_email":"fixture@project.iam.gserviceaccount.com",
        "private_key_id":"fixture", "token_uri":TOKEN_URL,
        "private_key":format!("-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n", STANDARD.encode(der.as_ref()))
    });
    let row = |name: &str, value: &str| LLMProviderConfig {
        id: 0, name: name.into(), value: value.into(), llm_provider_id: -101,
        append_location: String::new(), is_addition: false,
    };
    let mut configs = vec![
        row("vertex_auth", "service_account"),
        row("endpoint", "https://aiplatform.googleapis.com/v1/projects/demo/locations/global/"),
        row("api_key", "vault://00000000-0000-0000-0000-000000000001"),
    ];
    assert!(ServiceAccount::from_configs(&configs, None).is_err());
    let guard = |sites: Vec<&str>, json: &serde_json::Value| serde_json::json!({
        "sites": sites, "credentials": ["test"], "context": "fixture", "secrets": [json.to_string()]
    }).to_string();
    configs.push(row(config_ref::PROVIDER_GUARD, &guard(vec![], &json)));
    assert!(ServiceAccount::from_configs(&configs, None).is_err());
    let site = "https://aiplatform.googleapis.com";
    configs[3].value = guard(vec![site], &json);
    let account = ServiceAccount::from_configs(&configs, None).unwrap();
    let client = crate::api::genai_client::create_client_with_config(
        None, &configs, "", "vertex", None, None, false, None, false, &HashMap::new(),
    ).unwrap();
    assert!(!client.all_models(genai::adapter::AdapterKind::Vertex, ()).await.unwrap().is_empty());
    json["token_uri"] = "https://example.org/token".into();
    configs[3].value = guard(vec![site], &json);
    assert!(ServiceAccount::from_configs(&configs, None).is_err());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/token", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        for (status, body) in [
            ("200 OK", r#"{"access_token":"first","token_type":"Bearer","expires_in":3600}"#),
            ("200 OK", r#"{"access_token":"second","token_type":"Bearer","expires_in":30}"#),
            ("400 Bad Request", r#"{"error":"invalid_grant","error_description":"do-not-echo"}"#),
        ] {
            let (mut socket, _) = listener.accept().await.unwrap();
            let (_, bytes) = crate::utils::test_http::read_request(&mut socket).await;
            let request = String::from_utf8(bytes).unwrap();
            let (grant, jwt) = request.split_once("&assertion=").unwrap();
            assert!(grant.ends_with("jwt-bearer"));
            let (input, signature) = jwt.rsplit_once('.').unwrap();
            UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, key.public_key().as_ref())
                .verify(input.as_bytes(), &URL_SAFE_NO_PAD.decode(signature).unwrap()).unwrap();
            let (header, claims) = input.split_once('.').unwrap();
            let decode = |part: &str| serde_json::from_slice::<serde_json::Value>(&URL_SAFE_NO_PAD.decode(part).unwrap()).unwrap();
            assert_eq!(decode(header)["alg"], "RS256");
            let claims = decode(claims);
            assert_eq!(claims["iss"], "fixture@project.iam.gserviceaccount.com");
            assert_eq!(claims["aud"], TOKEN_URL);
            assert_eq!(claims["scope"], SCOPE);
            assert_eq!(claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap(), 3600);
            socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        }
    });
    let (a, b) = tokio::join!(account.exchange(&url), account.exchange(&url));
    assert_eq!(a.unwrap(), "first");
    assert_eq!(b.unwrap(), "first");
    account.slot.lock().await.as_mut().unwrap().refresh_at = Instant::now();
    assert_eq!(account.exchange(&url).await.unwrap(), "second");
    let error = account.exchange(&url).await.unwrap_err();
    assert!(error.contains("invalid_grant") && !error.contains("do-not-echo"));
    server.await.unwrap();
}
