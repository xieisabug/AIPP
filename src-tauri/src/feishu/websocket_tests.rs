use super::*;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::accept_async;

async fn endpoint(body: Value) -> (reqwest::Client, openlark_client::Config) {
    crate::ensure_rustls_crypto_provider();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut input = [0; 4096];
        let n = socket.read(&mut input).await.unwrap();
        assert!(String::from_utf8_lossy(&input[..n]).starts_with("POST /callback/ws/endpoint "));
        let body = body.to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(response.as_bytes()).await.unwrap();
    });
    let config = openlark_client::Config::builder()
        .base_url(format!("http://{address}"))
        .app_id("test-app")
        .app_secret("test-secret")
        .build()
        .unwrap();
    (reqwest::Client::builder().no_proxy().build().unwrap(), config)
}

async fn socket_endpoint(listener: &TcpListener) -> (reqwest::Client, openlark_client::Config) {
    endpoint(json!({"code":0,"data":{
        "URL":format!("ws://{}/?service_id=3", listener.local_addr().unwrap()),
        "ClientConfig":{"PingInterval":30,"ReconnectCount":1,"ReconnectInterval":5,"ReconnectNonce":1}
    }})).await
}

#[tokio::test]
async fn test_feishu_session_ready_without_events_and_reports_disconnect() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (client, config) = socket_endpoint(&listener).await;
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let (ready, mut ready_rx) = tokio::sync::oneshot::channel();
    let receive = tokio::spawn(async move {
        listen(&client, &config, sender, async { ready.send(()).unwrap() }).await
    });
    let (tcp, _) = timeout(Duration::from_secs(3), listener.accept()).await.unwrap().unwrap();
    assert_eq!(ready_rx.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Empty));
    let mut peer = accept_async(tcp).await.unwrap();
    timeout(Duration::from_secs(3), ready_rx).await.unwrap().unwrap();
    let ping = timeout(Duration::from_secs(3), peer.next()).await.unwrap().unwrap().unwrap();
    let ping = Frame::decode(ping.into_data().as_slice()).unwrap();
    assert_eq!(header(&ping, "type"), Some("ping"));
    assert_eq!(ping.service, 3);
    assert!(receiver.try_recv().is_err());

    // The same socket still reassembles out-of-order fragments and acknowledges the event.
    for seq in [1, 0] {
        let mut frame = FrameHandler::build_response_frame(3, vec![], vec![b'a' + seq]);
        for (key, value) in [
            ("message_id", "msg"),
            ("sum", "2"),
            ("seq", if seq == 1 { "1" } else { "0" }),
            ("type", "event"),
        ] {
            frame.headers.push(lark_websocket_protobuf::pbbp2::Header {
                key: key.into(),
                value: value.into(),
            });
        }
        peer.send(Message::Binary(frame.encode_to_vec())).await.unwrap();
    }
    assert_eq!(timeout(Duration::from_secs(3), receiver.recv()).await.unwrap().unwrap(), b"ab");
    let ack = timeout(Duration::from_secs(3), peer.next()).await.unwrap().unwrap().unwrap();
    let ack = Frame::decode(ack.into_data().as_slice()).unwrap();
    let body: Value = serde_json::from_slice(&ack.payload.unwrap()).unwrap();
    assert_eq!(body["code"], 200);
    // Feishu requires the callback acknowledgement before a delayed card update.
    for wire_type in ["card", "event"] {
        let callback = br#"{"header":{"event_type":"card.action.trigger"},"event":{"token":"test"}}"#;
        let mut frame = FrameHandler::build_response_frame(3, vec![], callback.to_vec());
        frame.headers.push(lark_websocket_protobuf::pbbp2::Header { key: "type".into(), value: wire_type.into() });
        peer.send(Message::Binary(frame.encode_to_vec())).await.unwrap();
        let ack = timeout(Duration::from_secs(3), peer.next()).await.unwrap().unwrap().unwrap();
        let ack = Frame::decode(ack.into_data().as_slice()).unwrap();
        let body: Value = serde_json::from_slice(&ack.payload.unwrap()).unwrap();
        assert_eq!(body["data"], "e30=");
        assert_eq!(timeout(Duration::from_secs(3), receiver.recv()).await.unwrap().unwrap(), callback);
    }
    peer.close(None).await.unwrap();
    assert!(receive.await.unwrap().unwrap_err().contains("关闭"));
}

#[tokio::test]
async fn test_feishu_session_rejected_upgrade_reports_http_status_and_reason() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (client, config) = socket_endpoint(&listener).await;
    let reject = async {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0; 4096];
        socket.read(&mut request).await.unwrap();
        socket.write_all(b"HTTP/1.1 403 Forbidden\r\nHandshake-Status: 1001\r\nHandshake-Msg: connection limit\r\nContent-Length: 0\r\n\r\n").await.unwrap();
    };
    let (sender, _receiver) = mpsc::unbounded_channel();
    let connect = listen(&client, &config, sender, async { panic!("rejected handshake reported ready") });
    let (result, _) = tokio::join!(connect, reject);
    let error = result.err().expect("a rejected handshake cannot create a ready session");
    assert!(
        error.contains("握手失败") && error.contains("403") && error.contains("1001") && error.contains("connection limit")
    );
}

#[tokio::test]
async fn test_feishu_session_endpoint_error_preserves_code_and_redacts_secret() {
    let (client, config) = endpoint(json!({"code":1001,"msg":"invalid test-secret"})).await;
    let error = Session::connect(&client, &config).await.err().unwrap();
    assert!(error.contains("1001") && error.contains("invalid"));
    assert!(!error.contains("test-secret"));
}
