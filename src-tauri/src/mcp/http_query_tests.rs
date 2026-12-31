use super::*;
use crate::mcp::apps::catalog::{validate_app, AppDefinition};
use rmcp::{model::CallToolRequestParams, ServiceExt};
use serde_json::{json, Value};
use std::sync::Mutex;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const HOST: &str = "maps.example";
const SPECIAL: &str = "mock+ &=%sensitive";
const ENCODED: &str = "mock%2B+%26%3D%25sensitive";
const PLAIN: &str = "mock-normal-secret";

fn app(url: &str) -> AppDefinition {
    serde_json::from_value(json!({
        "id":"maps", "version":"1", "name":"Maps", "publisher":"Test", "description":"", "category":"test",
        "platforms":["windows"], "connection":{"url":url,"transport":"http","auth":"fields"},
        "fields":[{"key":"api_key","label":"Key","kind":"password","secret":true,"required":true,"query_param":"access_key"}]
    })).unwrap()
}

fn assert_clean(s: &str) {
    for value in [SPECIAL, ENCODED, PLAIN, "rejected-secret", "redirect-secret"] {
        assert!(!s.contains(value), "a credential escaped");
    }
}

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for Logs {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

#[tokio::test]
async fn test_query_mcp_https_reject_replace_list_call_redact_and_block_redirects() {
    let logs = Logs::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone()).finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    crate::ensure_rustls_crypto_provider();
    let identity = rcgen::generate_simple_self_signed(vec![HOST.into()]).unwrap();
    let tls = rustls::ServerConfig::builder().with_no_client_auth().with_single_cert(
        vec![identity.cert.der().clone()],
        rustls::pki_types::PrivatePkcs8KeyDer::from(identity.key_pair.serialize_der()).into(),
    ).unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("https://{HOST}:{}/mcp", addr.port());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let requests = seen.clone();
    let task = tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let mut io = BufReader::new(acceptor.accept(socket).await.unwrap());
            let mut line = String::new();
            io.read_line(&mut line).await.unwrap();
            let path = line.split_whitespace().nth(1).unwrap().to_owned();
            let mut len = 0;
            loop {
                line.clear();
                io.read_line(&mut line).await.unwrap();
                if line.trim().is_empty() { break; }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = value.trim().parse().unwrap();
                }
                assert_clean(&line);
            }
            let mut body = vec![0;len];
            io.read_exact(&mut body).await.unwrap();
            let msg: Value = serde_json::from_slice(&body).unwrap_or_default();
            let method = msg["method"].as_str().unwrap_or_default();
            requests.lock().unwrap().push((method.to_owned(), path.clone()));
            let mut status = "200 OK";
            let mut extra = "";
            let mut mime = "application/json";
            let key = path.strip_prefix("/mcp?access_key=").unwrap_or_default();
            let raw = if key == ENCODED { SPECIAL } else { key };
            let echo = format!("{} https://{HOST}:{}{path}", raw, addr.port());
            let result = match (key, method) {
                ("redirect-secret", _) => {
                    status = "307 Temporary Redirect";
                    extra = "Location: /followed\r\n";
                    json!(echo)
                }
                (PLAIN | ENCODED, "initialize") => json!({"protocolVersion":msg["params"]["protocolVersion"],
                    "serverInfo":{"name":"test","version":"1"},"capabilities":{"tools":{}}}),
                (PLAIN | ENCODED, "notifications/initialized") => { status = "202 Accepted"; Value::Null }
                (PLAIN | ENCODED, "tools/list") => json!({"tools":[{"name":"place","description":echo,"inputSchema":{"type":"object"}}]}),
                (PLAIN | ENCODED, "tools/call") => {
                    mime = "text/event-stream";
                    json!({"content":[{"type":"text","text":format!("故宫 {echo}")}]})
                }
                _ => { status = "401 Unauthorized"; json!(echo) }
            };
            let mut data = json!({"jsonrpc":"2.0","id":msg["id"],"result":result}).to_string();
            if mime == "text/event-stream" { data = format!("data: {data}\n\n"); }
            let response = format!("HTTP/1.1 {status}\r\n{extra}Content-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}", data.len());
            io.write_all(response.as_bytes()).await.unwrap();
            let _ = io.shutdown().await;
        }
    });

    let mut raw = serde_json::to_value(app(&url)).unwrap();
    raw["form"]=json!({"version":2,"endpoint":{"kind":"fixed"}});
    let definition: AppDefinition = serde_json::from_value(raw).unwrap();
    validate_app(&definition).unwrap();
    for key in ["rejected-secret", PLAIN, SPECIAL, "redirect-secret"] {
        let (config, bindings) = definition.configuration(&HashMap::from([
            ("api_key".into(), key.to_owned()), ("access_key".into(),"override".into()),
        ])).unwrap();
        assert_clean(&json!({"definition":definition,"config":config}).to_string());
        assert!(bindings.headers.is_empty());
        let builder = reqwest::Client::builder().no_proxy().resolve(HOST, addr)
            .tls_certs_only([reqwest::Certificate::from_der(identity.cert.der()).unwrap()])
            .timeout(std::time::Duration::from_secs(4));
        let (transport, _, signal) = if matches!(key, "rejected-secret" | SPECIAL) {
            candidate_transport(builder, url.clone(), bindings, &definition.secret_headers()).unwrap()
        } else {
            let (client, endpoint, redactor, query) = build_managed_client(builder, url.clone(), HashMap::new(), bindings, None).unwrap();
            assert_eq!(endpoint, url);
            transport(client, endpoint, redactor, query)
        };
        let connection = crate::mcp::util::client_config(None).serve(transport).await;
        if matches!(key, "rejected-secret" | "redirect-secret") {
            let error = connection.expect_err("rejection expected");
            assert_clean(&format!("{error:?} {error}"));
            assert_eq!(signal.rejected(), key == "rejected-secret");
            continue;
        }
        let client = connection.unwrap();
        let tools = client.list_all_tools().await.unwrap();
        assert_eq!(tools[0].name, "place");
        assert_clean(&format!("{tools:?}"));
        let response = client.call_tool(CallToolRequestParams::new("place").with_arguments(json!({"access_key":"override","url":"https://other.example"}).as_object().unwrap().clone())).await.unwrap();
        let text = serde_json::to_string(&response).unwrap();
        assert!(text.contains("故宫") && text.contains("[REDACTED]"));
        assert_clean(&text);
        let _ = client.cancel().await;
    }
    assert!(!task.is_finished());
    task.abort();
    let records = seen.lock().unwrap();
    assert_eq!(records.len(), 10);
    for key in [PLAIN, ENCODED] {
        for method in ["initialize","notifications/initialized","tools/list","tools/call"] {
            assert!(records.contains(&(method.into(), format!("/mcp?access_key={key}"))));
        }
    }
    assert_clean(&String::from_utf8_lossy(&logs.0.lock().unwrap()));
}

#[test]
fn test_query_sse_limit_counts_split_lines_and_resets_only_between_events() {
    for separator in ["\n", "\r\n", "\r"] {
        let event = format!("data: A{separator}data: B{separator}{separator}");
        let mut size = query::EventSize::default();
        for chunk in event.repeat(2).as_bytes().chunks(1) {
            size.check(chunk, 16).unwrap();
        }
        let mut size = query::EventSize::default();
        for chunk in format!("data: A{separator}data: BB").as_bytes().chunks(1) {
            size.check(chunk, 16).unwrap();
        }
        assert!(size.check(b"B", 16).is_err());
    }
}

#[cfg(desktop)]
#[tokio::test]
async fn test_query_json_limit_applies_before_deserializing_the_response() {
    let response = || reqwest::Response::from(hyper::Response::new("{}"));
    assert_eq!(query::read_json(response(), 2).await.unwrap(), json!({}));
    assert!(matches!(query::read_json(response(), 1).await,
        Err(StreamableHttpError::ResponseBodyTooLarge { max_size: 1 })));
}
