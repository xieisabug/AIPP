use super::{
    effective_endpoint_url, get_default_endpoint, infer_adapter_kind_simple,
    resolve_provider_endpoint, unset_endpoint_hint, ProviderEndpointResolution,
};
use genai::adapter::AdapterKind;
use super::create_client_with_config;
use crate::db::llm_db::LLMProviderConfig;
use std::collections::HashMap;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn endpoint_config(endpoint: &str) -> Vec<LLMProviderConfig> {
    vec![LLMProviderConfig {
        id: 1, llm_provider_id: 1, name: "endpoint".into(), value: endpoint.into(),
        append_location: "header".into(), is_addition: false,
    }]
}

#[tokio::test]
async fn test_vertex_configuration_and_catalog() {
    let global = "https://aiplatform.googleapis.com/v1/projects/my-project/locations/global/";
    let regional = "https://us-central1-aiplatform.googleapis.com/v1/projects/my-project/locations/us-central1/";
    for endpoint in [global, regional] {
        assert_eq!(super::provider_destination("vertex", Some(endpoint.trim_end_matches('/'))).unwrap(), endpoint);
    }
    for invalid in ["", "https://api.openai.com/v1/", &global.replace("my-project", ""),
        &regional.replace("/us-central1/", "/global/"), &global.replace("global", "europe-west1")] {
        assert!(super::provider_destination("vertex", Some(invalid)).is_err());
    }
    let mut configs = endpoint_config(global);
    let build = |configs: &[LLMProviderConfig], code: &str| create_client_with_config(
        None, configs, code, "vertex", None, None, false, Some(3), false, &HashMap::new());
    assert!(build(&configs, "").is_err());
    configs.push(LLMProviderConfig { name: "api_key".into(), value: "fixture-token".into(), ..configs[0].clone() });
    let adapter = infer_adapter_kind_simple("vertex");
    assert_eq!(adapter, AdapterKind::Vertex);
    let models = build(&configs, "").unwrap().all_models(adapter, ()).await.unwrap();
    assert!(models.iter().any(|m| m.id.starts_with("gemini-")));
    assert!(models.iter().any(|m| m.id.starts_with("claude-")));
    for code in ["gpt-4", "gemini-test/../other", "claude-test?key=bad", "gemini-decision-2"] {
        assert!(build(&configs, code).is_err());
    }
    configs[1].value = "vault://00000000-0000-0000-0000-000000000001".into();
    assert!(build(&configs, "gemini-test").unwrap_err().to_string().contains("保险箱"));
    configs[0].value = crate::api::vertex::EXPRESS.into();
    configs[1].value = "fixture-key".into();
    assert!(build(&configs, "gemini-test").is_err());
    configs.push(LLMProviderConfig { name: "vertex_auth".into(), value: "api_key".into(), ..configs[0].clone() });
    assert!(build(&configs, "claude-test").is_err());
    let client = build(&configs, "gemini-test").unwrap();
    let models = client.all_models(AdapterKind::Vertex, ()).await.unwrap();
    assert!(!models.is_empty() && models.iter().all(|model| model.id.starts_with("gemini-")));
}

#[tokio::test]
async fn test_vertex_publisher_paths_and_bearer_auth() {
    for (code, mode, publisher, method, stream) in [
        ("gemini-3.8-flash", "google_gemini", "google", "generateContent", false),
        ("gemini-3.8-flash", "google_gemini", "google", "streamGenerateContent?alt=sse", true),
        ("claude-sonnet-4-6", "anthropic_messages", "anthropic", "rawPredict", false),
        ("claude-sonnet-4-6", "anthropic_messages", "anthropic", "streamRawPredict", true),
    ] {
        let adapter = super::infer_adapter_kind(code, "vertex", Some(mode));
        assert_eq!(adapter, AdapterKind::Vertex);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let prefix = "/v1/projects/demo/locations/global/";
        let endpoint = format!("http://{}{prefix}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let request = crate::utils::test_http::read_request(&mut socket).await;
            let mime = if stream { "text/event-stream" } else { "application/json" };
            let reply = match (publisher, stream) {
                ("google", false) => r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"OK"}]},"finishReason":"STOP"}]}"#,
                ("google", true) => concat!(
                    "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"OK\"}]}}]}\n\n",
                    "data: {\"candidates\":[{\"finishReason\":\"STOP\"}]}\n\n"),
                (_, false) => r#"{"id":"m","type":"message","role":"assistant","content":[{"type":"text","text":"OK"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#,
                (_, true) => concat!(
                    "event: message_start\ndata: {\"message\":{\"id\":\"m\",\"usage\":{\"input_tokens\":1}}}\n\n",
                    "event: content_block_start\ndata: {\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                    "event: content_block_delta\ndata: {\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"OK\"}}\n\n",
                    "event: content_block_stop\ndata: {\"index\":0}\n\n",
                    "event: message_delta\ndata: {\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
                    "event: message_stop\ndata: {}\n\n"),
            };
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nSet-Cookie: fixture=private\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).as_bytes()).await.unwrap();
            request
        });
        let client = super::Client::new(genai::Client::new().unwrap(), std::sync::Arc::new(
            crate::vault::config_ref::provider_redactor(&[]).unwrap(),
        ));
        let mut target = genai::adapter::vertex::VertexAuth::new(crate::api::vertex::Auth::Oauth,
            "https://aiplatform.googleapis.com/v1/projects/demo/locations/global/", "fixture-token", None)
            .unwrap().target(code).await.unwrap();
        target.endpoint = genai::resolver::Endpoint::from_owned(endpoint);
        let request = genai::chat::ChatRequest::from_user("hi");
        if stream {
            use futures::StreamExt;
            let mut events = client.exec_chat_stream(target, request, None).await.unwrap().stream;
            let mut text = String::new();
            while let Some(event) = events.next().await {
                match event.unwrap() {
                    genai::chat::ChatStreamEvent::Chunk(chunk) => text.push_str(&chunk.content),
                    genai::chat::ChatStreamEvent::End(end) => assert!(end.captured_response_headers.is_none()),
                    _ => {}
                }
            }
            assert_eq!(text, "OK");
        } else {
            let response = client.exec_chat(target, request, None).await.unwrap();
            assert_eq!(response.first_text(), Some("OK"));
            assert!(response.response_headers.is_none());
        }
        let (head, body) = tokio::time::timeout(std::time::Duration::from_secs(5), server).await.unwrap().unwrap();
        assert!(head.starts_with(&format!("POST {prefix}publishers/{publisher}/models/{code}:{method} ")), "{head}");
        assert!(head.to_ascii_lowercase().contains("authorization: bearer fixture-token"));
        assert!(!head.to_ascii_lowercase().contains("x-goog-api-key"));
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        if publisher == "anthropic" {
            assert_eq!(body["anthropic_version"], "vertex-2023-10-16");
            assert!(body.get("model").is_none());
        } else {
            assert!(body["contents"].is_array());
        }
    }
}

#[tokio::test]
async fn test_gemini_openai_stream_keeps_cache_for_conversation_stats() {
    use crate::api::ai::{chat::merge_chat_response_metadata, config::ConfigBuilder};
    use crate::db::conversation_db::parse_persisted_usage_metadata;
    use futures::StreamExt;
    use genai::chat::{ChatMessage, ChatRequest, ChatStreamEvent};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let (_, body) = crate::utils::test_http::read_request(&mut socket).await;
        let request: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let events = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"OK\"},\"finish_reason\":\"stop\"}],\"usage\":null}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":120,\"completion_tokens\":4,\"total_tokens\":124,\"prompt_tokens_details\":{\"cached_tokens\":96}}}\n\n",
            "data: [DONE]\n\n"
        );
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{events}", events.len()).as_bytes()).await.unwrap();
        request
    });
    let model = "gemini-4-carbon";
    let mut configs = endpoint_config(&endpoint);
    configs.push(LLMProviderConfig { name: "api_key".into(), value: "test-key".into(), ..configs[0].clone() });
    let client = create_client_with_config(None, &configs, model, "openai_api", Some("chat_completions"),
        None, false, None, true, &HashMap::new()).unwrap();
    let options = ConfigBuilder::build_chat_options(&HashMap::new(), None, None);
    let request = ChatRequest::new(vec![ChatMessage::user("test")]);
    let mut stream = client.exec_chat_stream(model, request, Some(&options)).await.unwrap().stream;
    let mut usage = None;
    while let Some(event) = stream.next().await {
        if let ChatStreamEvent::End(end) = event.unwrap() {
            usage = end.captured_usage;
        }
    }
    assert_eq!(server.await.unwrap()["stream_options"]["include_usage"], true);
    let usage = usage.expect("final stream frame should contain usage");
    assert_eq!((usage.prompt_tokens, usage.completion_tokens, usage.total_tokens), (Some(120), Some(4), Some(124)));
    let stored = merge_chat_response_metadata(None, Some(&usage), None, None);
    let stats = parse_persisted_usage_metadata(stored.as_deref());
    assert_eq!(stats.cached_input_tokens, 96);
    assert_eq!(stats.usage_source.as_deref(), Some("reported"));
}

/// AIPP supplies its identity and selected protocol to the independent provider.
#[tokio::test]
async fn test_magpie_client_uses_library_transport_with_aipp_identity() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1beta/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut bytes = Vec::new();
        let mut chunk = [0; 4096];
        loop {
            let n = socket.read(&mut chunk).await.unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&chunk[..n]);
            if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
                let length: usize = headers.lines().find_map(|line| line.strip_prefix("content-length: "))
                    .map(|value| value.parse().unwrap()).unwrap_or(0);
                if bytes.len() >= end + 4 + length { break; }
            }
        }
        socket.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
        String::from_utf8(bytes).unwrap()
    });
    let client = create_client_with_config(None, &endpoint_config(&endpoint), "auto/model", "magpie",
        Some("responses"), Some("http://127.0.0.1:1"), true, Some(3), false, &HashMap::new()).unwrap();
    let result = client.exec_chat("auto/model", genai::chat::ChatRequest::from_user("hello"), None).await;
    assert!(result.is_err());
    let request = tokio::time::timeout(std::time::Duration::from_secs(5), server).await.unwrap().unwrap();
    assert!(request.starts_with("POST /v1/responses HTTP/1.1"), "{request}");
    let headers = request.split("\r\n\r\n").next().unwrap().to_ascii_lowercase();
    assert!(headers.contains("authorization: bearer magpie-aipp"));
    assert!(headers.contains(&format!("user-agent: {}", crate::api::magpie::USER_AGENT.to_ascii_lowercase())));
    assert!(!headers.contains("x-magpie-session:"));
    let body: serde_json::Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert_eq!(body["model"], "auto/model");
}

#[test]
fn test_magpie_client_rejects_invalid_protocol_without_substitution() {
    let error = create_client_with_config(None, &endpoint_config("http://127.0.0.1:1"), "auto/model", "magpie",
        Some("future"), None, false, Some(1), false, &HashMap::new()).unwrap_err();
    assert!(error.to_string().contains("future"));
}

/// Invalid inputs fail during client construction, before any transport exists.
#[test]
fn test_endpoint_invalid_fails_before_client_creation() {
    for endpoint in ["bad", "http:///path", "https:host", "https://", "ftp://localhost",
        "http://localhost/v1?key=secret", "http://localhost/v1#fragment",
        "http://secret:password@localhost/v1", "http://localhost\\other", "http://local\nhost"] {
        let err = create_client_with_config(None, &endpoint_config(endpoint), "gpt-test", "openai_api",
            None, None, false, Some(2), false, &HashMap::new()).err().expect(endpoint);
        let message = err.to_string();
        assert!(message.contains("Endpoint 无效"), "{endpoint}: {message}");
        assert!(!message.contains("api.openai.com"));
        assert!(!message.contains("secret"));
        assert!(!message.contains("password"));
    }
}

/// Only loopback is contacted; verify the real genai models request path.
#[tokio::test]
async fn test_endpoint_models_request_uses_local_mock() {
    check_model_catalog("openai_api").await;
}

#[tokio::test]
async fn test_moss_catalog_chat_and_media_boundaries() {
    use crate::api::moss;
    use crate::db::llm_db::LLMDatabase;
    assert_eq!(super::provider_destination("moss", None).unwrap(), moss::ENDPOINT);
    let db = LLMDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    let id = db.add_llm_provider("MOSS", "moss", "", false, true).unwrap();
    let mut configs = endpoint_config(&format!("{}/v1/", mockito::server_url()));
    assert!(create_client_with_config(None, &configs, "", "moss", None, None, false, Some(3), false, &HashMap::new()).is_err());
    configs.push(LLMProviderConfig { name: "api_key".into(), value: "fixture".into(), ..configs[0].clone() });
    let build = |code: &str| create_client_with_config(None, &configs, code, "moss",
        None, None, false, Some(3), false, &HashMap::new());
    let list = mockito::mock("GET", "/v1/models").match_header("authorization", "Bearer fixture")
        .with_header("content-type", "application/json")
        .with_body(r#"{"object":"list","data":[{"id":"nex-n2.6","object":"model","owned_by":"MOSS","created":0},{"id":"moss-tts-1.5-flash","object":"model","owned_by":"MOSS","created":0}]}"#)
        .create();
    let rows = build("").unwrap().all_models(infer_adapter_kind_simple("moss"), ()).await.unwrap();
    list.assert();
    assert_eq!(rows.len(), 2);
    let rules = crate::db::model_inputs::ProviderInputs::load(&db, id, "moss").unwrap();
    for code in ["nex-n2.6", "nex-n2.6-2026-11-05", "kimi-k3", "kimi-k3.1-pro"] {
        db.add_llm_model(code, id, code, "", false, false, false).unwrap();
        assert_eq!(rules.resolve(code, [false; 3]), [true, false, true]);
        assert!(moss::validate_selection(code).is_ok());
    }
    for code in ["moss-tts-1.5-flash", "moss-ttsd-1.0", "moss-image-sft-1.0", "moss-mova-1.1",
        "moss-live-1.1", "moss-voice-design-2.0", "moss-vl-1.0", "moss-vl-realtime-1.0", "future-model",
        "moss-transcribe-diarize-pro", "moss-transcribe-diarize-pro-2026-07-03"] {
        db.add_llm_model(code, id, code, "", true, true, true).unwrap();
        assert!(build(code).is_err());
        let asr = code.starts_with("moss-transcribe-");
        assert_eq!(moss::validate_selection(code).is_ok(), asr);
        assert_eq!(rules.resolve(code, [true; 3]), [false, asr, false]);
    }
    assert_eq!(db.get_models_for_select_with_mode(true).unwrap().len(), 4);
    assert_eq!(db.get_filtered_models_for_select(0).unwrap().len(), 4);
    let chat = mockito::mock("POST", "/v1/chat/completions")
        .match_header("authorization", "Bearer fixture")
        .match_body(mockito::Matcher::PartialJson(serde_json::json!({"model":"nex-n2.6"})))
        .with_header("content-type", "application/json")
        .with_body(r#"{"model":"nex-n2.6","choices":[{"message":{"role":"assistant","content":"ok"},"finish_reason":"stop","index":0}]}"#)
        .create();
    let result = build("nex-n2.6").unwrap().exec_chat("nex-n2.6", genai::chat::ChatRequest::from_user("hi"), None).await.unwrap();
    assert_eq!(result.first_text(), Some("ok"));
    chat.assert();
}

#[tokio::test]
async fn test_modelbest_http_catalog_keeps_chat_and_duplex_separate() {
    check_model_catalog("modelbest").await;
    let configs = endpoint_config("http://127.0.0.1:1/v1");
    let build = |code: &str| create_client_with_config(None, &configs, code, "modelbest",
        None, None, false, Some(2), false, &HashMap::new());
    assert!(build("MiniCPM5-2B").is_ok());
    assert!(build("MiniCPM-o-5.5").is_err());
}

async fn check_model_catalog(provider: &str) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut chunk = [0; 1024];
        while !request.windows(4).any(|part| part == b"\r\n\r\n") {
            let n = socket.read(&mut chunk).await.unwrap();
            assert!(n > 0);
            request.extend_from_slice(&chunk[..n]);
        }
        let body = r#"{"object":"list","data":[
            {"id":"MiniCPM5-2B","object":"model","created":0,"owned_by":"mock"},
            {"id":"MiniCPM-o-5.5","object":"model","created":0,"owned_by":"mock"}
        ]}"#;
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        String::from_utf8(request).unwrap()
    });
    let client = create_client_with_config(None, &endpoint_config(&endpoint), "", provider,
        None, None, false, Some(2), false, &HashMap::new()).unwrap();
    let models = client.all_models(infer_adapter_kind_simple(provider), ()).await.unwrap();
    assert_eq!(models.len(), 2);
    let codes: Vec<_> = models.iter().map(|m| m.id.to_string()).collect();
    assert!(codes.iter().any(|code| code == "MiniCPM5-2B"));
    assert!(codes.iter().any(|code| code == "MiniCPM-o-5.5"));
    let request = tokio::time::timeout(std::time::Duration::from_secs(3), server).await.unwrap().unwrap();
    assert!(request.starts_with("GET /v1/models HTTP/1.1\r\n"), "{request}");
}

#[test]
fn test_endpoint_empty_is_unset_for_product_default() {
    assert_eq!(
        resolve_provider_endpoint(None).unwrap(),
        ProviderEndpointResolution::Unset
    );
    assert_eq!(
        resolve_provider_endpoint(Some("")).unwrap(),
        ProviderEndpointResolution::Unset
    );
    assert_eq!(
        resolve_provider_endpoint(Some("   ")).unwrap(),
        ProviderEndpointResolution::Unset
    );

    let openai = AdapterKind::OpenAI;
    let url = effective_endpoint_url(&ProviderEndpointResolution::Unset, openai);
    assert_eq!(url, get_default_endpoint(openai));
    // 空值提示与无效值错误必须可区分
    assert!(unset_endpoint_hint().contains("未填写"));
    assert!(!unset_endpoint_hint().contains("无效"));
}

#[test]
fn test_endpoint_invalid_rejected_without_default_fallback() {
    let err = resolve_provider_endpoint(Some("bad")).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("Endpoint 无效"),
        "expected field-level Chinese error, got: {msg}"
    );
    assert!(
        !msg.contains("api.openai.com"),
        "invalid-endpoint error must not leak default OpenAI URL: {msg}"
    );
    assert!(
        !msg.contains(unset_endpoint_hint()),
        "invalid error must be distinguishable from empty hint"
    );
    assert!(msg.contains("无效"));
    assert!(!msg.contains("未填写"));

    // 常见「半截 http」也不应静默放行 / 不触发外网默认
    for bad in ["http", "http://", "ftp://example.com", "not a url", "openai.com/v1"] {
        let e = resolve_provider_endpoint(Some(bad)).unwrap_err().to_string();
        assert!(e.contains("Endpoint 无效"), "expected reject for {bad}: {e}");
        assert!(!e.contains("api.openai.com"), "no OpenAI URL leak for {bad}: {e}");
    }
}

#[test]
fn test_endpoint_valid_loopback_kept_as_final_destination() {
    let r = resolve_provider_endpoint(Some("http://127.0.0.1:8080/v1")).unwrap();
    assert_eq!(
        r,
        ProviderEndpointResolution::Custom("http://127.0.0.1:8080/v1/".into())
    );
    assert_eq!(
        effective_endpoint_url(&r, AdapterKind::OpenAI),
        "http://127.0.0.1:8080/v1/"
    );

    let r = resolve_provider_endpoint(Some("https://localhost:8443/v1/")).unwrap();
    assert_eq!(
        r,
        ProviderEndpointResolution::Custom("https://localhost:8443/v1/".into())
    );
    assert_eq!(
        effective_endpoint_url(&r, infer_adapter_kind_simple("openai")),
        "https://localhost:8443/v1/"
    );

    let r = resolve_provider_endpoint(Some("  https://example.com/v1  ")).unwrap();
    assert_eq!(
        r,
        ProviderEndpointResolution::Custom("https://example.com/v1/".into())
    );
}

#[tokio::test]
async fn test_opencode_go_protocol_requests() {
    use crate::api::opencode_go::{route, session_id, USER_AGENT};
    use genai::chat::{ChatMessage, ChatRequest};

    async fn capture(mode: &str, sync_id: &str, suffix: &str, auth: &str) {
        let (adapter, base) = route(Some(mode)).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = base.replace("https://opencode.ai", &format!("http://{}",listener.local_addr().unwrap()));
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let (head, body) = crate::utils::test_http::read_request(&mut socket).await;
            let data = [head.as_bytes(), b"\r\n\r\n".as_slice(), &body].concat();
            socket.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
            String::from_utf8(data).unwrap().to_ascii_lowercase()
        });
        let session = session_id(sync_id);
        let client = super::build_client(None, adapter, endpoint, "test-key".into(),
            Some("go-model".into()), Some(session), genai::WebConfig::default(), HashMap::new()).unwrap();
        let req = ChatRequest::new(vec![ChatMessage::user("test")]);
        use futures::StreamExt;
        let mut stream = client.exec_chat_stream("go-model", req, None).await.unwrap().stream;
        while let Some(Ok(_)) = stream.next().await {}
        let request = tokio::time::timeout(std::time::Duration::from_secs(5), server).await.unwrap().unwrap();
        assert!(request.starts_with(&format!("post /inference/go/{suffix}")), "{request}");
        assert!(request.contains(auth), "{request}");
        assert!(request.contains(&format!("x-opencode-session: {session}")), "{request}");
        assert!(request.contains(&format!("user-agent: {}", USER_AGENT.to_ascii_lowercase())), "{request}");
    }
    let a = uuid::Uuid::new_v4().to_string();
    let b = uuid::Uuid::new_v4().to_string();
    assert_ne!(session_id(&a), session_id(&b));
    tokio::join!(
        capture("chat_completions", &a, "openai/v1/chat/completions", "authorization: bearer test-key"),
        capture("responses", &a, "openai/v1/responses", "authorization: bearer test-key"),
        capture("anthropic_messages", &b, "anthropic/v1/messages", "x-api-key: test-key"),
        capture("google_gemini", &b, "google/v1beta/models/go-model:streamgeneratecontent", "x-goog-api-key: test-key"),
    );
}

#[tokio::test]
async fn test_opencode_go_deepseek_stream_delivers_content() {
    use futures::StreamExt;
    use genai::chat::{ChatMessage, ChatRequest, ChatStreamEvent};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let model = "deepseek-v4.1-flash";
    let (adapter, base) = crate::api::opencode_go::route(Some("chat_completions")).unwrap();
    let client = super::build_client(None, adapter, base.replace("https://opencode.ai", &format!("http://{addr}")),
        "test-key".into(), Some(model.into()), Some(uuid::Uuid::new_v4()), genai::WebConfig::default(), HashMap::new()).unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let _request = crate::utils::test_http::read_request(&mut socket).await;
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Think\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"OK\"}}]}\n\n",
            "data: {\"choices\":[{\"finish_reason\":\"stop\",\"delta\":{}}],\"usage\":{\"prompt_tokens\":39,\"completion_tokens\":16,\"total_tokens\":55,\"prompt_tokens_details\":{\"cached_tokens\":0},\"completion_tokens_details\":{\"reasoning_tokens\":13},\"cost\":0,\"opencode\":{\"billing_source\":\"go\",\"allowance\":0.00000927}}}\n\n",
            "data: [DONE]\n\n");
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
    });
    let req = ChatRequest::new(vec![ChatMessage::user("test")]);
    let options = genai::chat::ChatOptions::default().with_include_usage(true);
    let (options, billing_capture) = crate::api::opencode_go::capture_billing(options);
    let mut stream = client.exec_chat_stream(model, req, Some(&options)).await.unwrap().stream;
    let mut text = String::new();
    let mut ended = false;
    while let Some(event) = stream.next().await {
        match event.unwrap() {
            ChatStreamEvent::Chunk(chunk) => text.push_str(&chunk.content),
            ChatStreamEvent::End(end) => {
                ended = true;
                let usage = end.captured_usage.expect("Go stop chunk must retain usage");
                assert_eq!((usage.prompt_tokens, usage.completion_tokens, usage.total_tokens), (Some(39), Some(16), Some(55)));
                let billing = crate::api::opencode_go::billing_metadata(&billing_capture.lock().unwrap()).unwrap();
                assert_eq!(billing["allowance"], 0.00000927);
                assert_eq!(billing["cost"], 0);
                assert_eq!(usage.completion_tokens_details.unwrap().reasoning_tokens, Some(13));
            }
            _ => {}
        }
    }
    server.await.unwrap();
    assert_eq!(text, "OK");
    assert!(ended);
}

#[tokio::test]
async fn test_opencode_go_billing_survives_translated_streams() {
    use futures::StreamExt;
    use genai::chat::{ChatMessage, ChatOptions, ChatRequest, ChatStreamEvent};
    use serde_json::json;
    let billing = json!({"billing_source":"go","allowance":0.00000927,"list_cost":0.00001545});
    let responses = json!({"type":"response.completed","response":{"id":"r1","model":"test","status":"completed","output":[],
        "usage":{"input_tokens":39,"output_tokens":16,"total_tokens":55,"cost":0,"opencode":billing}}});
    let delta = json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},
        "usage":{"output_tokens":16,"cost":0,"opencode":billing}});
    let gemini = json!({"candidates":[{"finishReason":"STOP"}],
        "usageMetadata":{"promptTokenCount":39,"candidatesTokenCount":16,"totalTokenCount":55,"cost":0,"opencode":billing}});
    let gemini_text = json!({"candidates":[{"content":{"parts":[{"text":"OK"}]}}]});
    let frames = [
        ("responses", "text/event-stream", format!("event: response.completed\ndata: {responses}\n\n")),
        ("anthropic_messages", "text/event-stream", format!(
            "event: message_start\ndata: {{\"message\":{{\"usage\":{{\"input_tokens\":39}}}}}}\n\nevent: message_delta\ndata: {delta}\n\nevent: message_stop\ndata: {{}}\n\n")),
        ("google_gemini", "text/event-stream", format!("data: {gemini_text}\n\ndata: {gemini}\n\n")),
    ];
    for (mode, content_type, body) in frames {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (adapter, base) = crate::api::opencode_go::route(Some(mode)).unwrap();
        let client = super::build_client(None, adapter, base.replace("https://opencode.ai", &format!("http://{addr}")),
            "test-key".into(), Some("test".into()), Some(uuid::Uuid::new_v4()), genai::WebConfig::default(), HashMap::new()).unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _request = crate::utils::test_http::read_request(&mut socket).await;
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
        });
        let req = ChatRequest::new(vec![ChatMessage::user("test")]);
        let options = ChatOptions::default().with_include_usage(true);
        let (options, billing_capture) = crate::api::opencode_go::capture_billing(options);
        let mut stream = client.exec_chat_stream("test", req, Some(&options)).await.unwrap().stream;
        let mut ended = false;
        while let Some(event) = stream.next().await {
            if let ChatStreamEvent::End(end) = event.unwrap() {
                let usage = end.captured_usage.expect(mode);
                assert_eq!(usage.total_tokens, Some(55), "{mode}");
                let info = crate::api::opencode_go::billing_metadata(&billing_capture.lock().unwrap()).expect(mode);
                assert_eq!(info["allowance"], 0.00000927, "{mode}");
                assert_eq!(info["cost"], 0, "{mode}");
                ended = true;
            }
        }
        assert!(ended, "{mode}");
        server.await.unwrap();
    }
}

/// A vault reference that skipped the prepare step is never sent as an API key.
#[test]
fn test_unresolved_vault_reference_blocks_client_creation() {
    let mut configs = endpoint_config("https://api.openai.com/v1/");
    configs.push(LLMProviderConfig {
        id: 2, llm_provider_id: 1, name: "api_key".into(), value: "vault://3f2a9c1e-0b7d-4e5f-9a12-6c8d0e1f2a3b#token".into(),
        append_location: "header".into(), is_addition: false,
    });
    let error = create_client_with_config(None, &configs, "gpt-test", "openai_api", None, None, false, Some(2), false, &HashMap::new())
        .err().expect("unresolved reference must fail");
    assert!(error.to_string().contains("保险箱"));
}

#[test]
fn test_cua_warmup_uses_only_https_origin_without_custom_headers() {
    use super::SessionTransport;
    let config = genai::WebConfig::default();
    assert_eq!(SessionTransport::warm_origin("https://model.example:8443/private/v1/", &config).as_deref(),
        Some("https://model.example:8443"));
    for endpoint in ["http://localhost:1234/", "https://user:password@model.example", "invalid"] {
        assert!(SessionTransport::warm_origin(endpoint, &config).is_none());
    }
    let custom = config.with_default_headers(reqwest::header::HeaderMap::new());
    assert!(SessionTransport::warm_origin("https://model.example", &custom).is_none());
}
