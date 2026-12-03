use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use lark_websocket_protobuf::pbbp2::Frame;
use openlark_client::ws_client::{
    ClientConfig, EndPointResponse, EventDispatcherHandler, FrameHandler,
};
use prost::Message as _;
use serde::Deserialize;
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::{sleep_until, timeout, Instant};
use tokio_tungstenite::{connect_async, tungstenite, MaybeTlsStream, WebSocketStream};
use tungstenite::Message;

use super::types::FEISHU_HTTP_TIMEOUT;

#[derive(Deserialize)]
struct EndpointResult {
    code: i32,
    #[serde(default)]
    msg: String,
    data: Option<EndPointResponse>,
}

/// A session exists only after the upgrade on the socket used for event delivery.
struct Session {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    service_id: i32,
    ping_interval: Duration,
}

pub(super) async fn listen(
    client: &reqwest::Client,
    config: &openlark_client::Config,
    payloads: mpsc::UnboundedSender<Vec<u8>>,
    on_connected: impl Future<Output = ()>,
) -> Result<(), String> {
    let session = Session::connect(client, config).await?;
    on_connected.await;
    session.receive(payloads).await
}

impl Session {
    async fn connect(
        client: &reqwest::Client,
        config: &openlark_client::Config,
    ) -> Result<Self, String> {
        let response = client
            .post(format!("{}/callback/ws/endpoint", config.base_url.trim_end_matches('/')))
            .header("locale", "zh")
            .json(&serde_json::json!({ "AppID": config.app_id, "AppSecret": config.app_secret }))
            .send()
            .await
            .map_err(|e| {
                format!("获取飞书长连接地址失败：{:#}", anyhow::Error::new(e.without_url()))
            })?;
        let status = response.status();
        let result: EndpointResult = response
            .json()
            .await
            .map_err(|_| format!("飞书长连接接口返回了无效响应（HTTP {status}）"))?;
        if !status.is_success() || result.code != 0 {
            let message = result.msg.replace(&config.app_secret, "[已隐藏]");
            return Err(format!(
                "飞书长连接接口返回错误（HTTP {status}，错误码 {}）：{message}",
                result.code
            ));
        }
        let endpoint = result.data.ok_or("飞书未返回长连接配置")?;
        let address = endpoint.url.ok_or("飞书未返回长连接地址")?;
        let url = reqwest::Url::parse(&address).map_err(|_| "飞书返回的长连接地址无效")?;
        let service_id = url
            .query_pairs()
            .find(|(key, _)| key == "service_id")
            .and_then(|(_, value)| value.parse().ok())
            .ok_or("飞书长连接地址缺少有效的 service_id")?;
        let settings = endpoint.client_config.ok_or("飞书未返回心跳配置")?;
        let ping_interval = heartbeat_interval(&settings).ok_or("飞书返回的心跳间隔无效")?;
        let (socket, _) = timeout(FEISHU_HTTP_TIMEOUT, connect_async(url.as_str()))
            .await
            .map_err(|_| "飞书 WebSocket 握手超时")?
            .map_err(|error| format!("飞书 WebSocket 握手失败：{}", socket_error(error)))?;
        Ok(Self { socket, service_id, ping_interval })
    }

    async fn receive(
        mut self,
        payloads: mpsc::UnboundedSender<Vec<u8>>,
    ) -> Result<(), String> {
        let handler = EventDispatcherHandler::builder().payload_sender(payloads.clone()).build();
        let (events, _receiver) = mpsc::unbounded_channel();
        let mut parts = HashMap::new();
        let mut last_received = Instant::now();
        let mut next_ping = Instant::now();
        loop {
            let deadline = last_received + (self.ping_interval * 2).max(Duration::from_secs(120));
            let reply = tokio::select! {
                _ = sleep_until(deadline) => return Err("飞书长连接心跳超时".into()),
                _ = sleep_until(next_ping) => {
                    next_ping = Instant::now() + self.ping_interval;
                    FrameHandler::build_ping_frame(self.service_id)
                }
                message = self.socket.next() => {
                    let message = message.ok_or("飞书长连接已关闭")?.map_err(socket_error)?;
                    last_received = Instant::now();
                    let bytes = match message {
                        Message::Binary(bytes) => bytes,
                        Message::Ping(_) => {
                            // tungstenite queues the matching pong when reading a ping.
                            timeout(FEISHU_HTTP_TIMEOUT, self.socket.flush()).await
                                .map_err(|_| "发送飞书心跳响应超时")?.map_err(socket_error)?;
                            continue;
                        }
                        Message::Close(Some(frame)) => return Err(format!("飞书关闭了长连接（{}）{}", frame.code, frame.reason)),
                        Message::Close(None) => return Err("飞书关闭了长连接".into()),
                        _ => continue,
                    };
                    let frame = Frame::decode(bytes.as_slice()).map_err(|e| format!("飞书消息帧解析失败：{e}"))?;
                    if frame.method == 0 {
                        if header(&frame, "type") == Some("pong") {
                            if let Some(interval) = frame.payload.as_deref()
                                .and_then(|bytes| serde_json::from_slice::<ClientConfig>(bytes).ok())
                                .and_then(|settings| heartbeat_interval(&settings)) {
                                self.ping_interval = interval;
                                next_ping = Instant::now() + interval;
                            }
                        }
                        continue;
                    }
                    let Some(mut frame) = assemble(&mut parts, frame) else { continue };
                    // Card updates must follow the callback ACK. The SDK queues payloads before
                    // sending the ACK and ignores frames with type "card".
                    if frame.payload.as_deref().and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
                        .is_some_and(|v| v.pointer("/header/event_type").and_then(|t| t.as_str()) == Some("card.action.trigger")) {
                        let payload = frame.payload.take().unwrap_or_default();
                        // Wire data is base64 of the empty JSON callback response {}.
                        frame.payload = Some(br#"{"code":200,"headers":{},"data":"e30="}"#.to_vec());
                        timeout(FEISHU_HTTP_TIMEOUT, self.socket.send(Message::Binary(frame.encode_to_vec())))
                            .await.map_err(|_| "飞书卡片回执超时")?.map_err(socket_error)?;
                        payloads.send(payload).map_err(|_| "飞书卡片处理队列已关闭")?;
                        continue;
                    }
                    let Some(reply) = FrameHandler::handle_frame(frame, &handler, &events).await else { continue };
                    reply
                }
            };
            timeout(FEISHU_HTTP_TIMEOUT, self.socket.send(Message::Binary(reply.encode_to_vec())))
                .await
                .map_err(|_| "写入飞书长连接超时")?
                .map_err(socket_error)?;
        }
    }
}

fn socket_error(error: tungstenite::Error) -> String {
    match error {
        tungstenite::Error::Http(response) => {
            let code = response.headers().get("handshake-status").and_then(|v| v.to_str().ok());
            let message =
                response.headers().get("handshake-msg").and_then(|v| v.to_str().ok()).unwrap_or("");
            let mut detail = format!("HTTP {}", response.status());
            if let Some(code) = code {
                detail.push_str(&format!("，飞书错误码 {code}"));
            }
            if !message.is_empty() {
                detail.push_str(&format!("：{message}"));
            }
            detail
        }
        other => other.to_string(),
    }
}

fn heartbeat_interval(config: &ClientConfig) -> Option<Duration> {
    (config.ping_interval > 0).then(|| Duration::from_secs(config.ping_interval as u64))
}

fn header<'a>(frame: &'a Frame, name: &str) -> Option<&'a str> {
    frame.headers.iter().find(|header| header.key == name).map(|header| header.value.as_str())
}

#[derive(Default)]
struct Parts {
    total: usize,
    payloads: BTreeMap<usize, Vec<u8>>,
}

fn assemble(pending: &mut HashMap<String, Parts>, mut frame: Frame) -> Option<Frame> {
    let total = header(&frame, "sum").and_then(|s| s.parse().ok()).unwrap_or(1);
    let seq = header(&frame, "seq").and_then(|s| s.parse().ok()).unwrap_or(0);
    let id = header(&frame, "message_id").unwrap_or("");
    if total <= 1 || seq >= total || id.is_empty() {
        return Some(frame);
    }
    let id = id.to_string();
    let payload = frame.payload.take()?;
    let parts = pending.entry(id.clone()).or_default();
    if parts.total != total {
        parts.payloads.clear();
        parts.total = total;
    }
    parts.payloads.entry(seq).or_insert(payload);
    if parts.payloads.len() != total {
        return None;
    }
    frame.payload = Some(pending.remove(&id)?.payloads.into_values().flatten().collect());
    Some(frame)
}

#[cfg(test)]
#[path = "websocket_tests.rs"]
mod tests;
