use super::{protocol::{self, Mode}, DuplexModel};
use crate::{db::llm_db::LLMDatabase, vault::config_ref};
use futures::{SinkExt, StreamExt};
use serde_json::Value;
use std::time::Duration;
use tokio::{io::{AsyncRead, AsyncWrite}, time::timeout};
use tokio_tungstenite::{connect_async_with_config, tungstenite::{
    client::IntoClientRequest, http::{header::AUTHORIZATION, HeaderValue},
    protocol::WebSocketConfig, Error, Message,
}, WebSocketStream};

fn handshake_failure(error: Error) -> String {
    match error {
        Error::Http(response) => match response.status().as_u16() {
            400 => "面壁连接参数错误",
            401 => "面壁鉴权失败，请检查 API Key",
            402 => "面壁账户额度或余额不足",
            403 => "当前 Key 无权访问所选面壁模型",
            404 => "找不到面壁实时接口或模型",
            429 => "面壁请求过于频繁，请稍后再试",
            300..=399 => "面壁要求重定向，已拒绝转发凭据",
            _ => "面壁服务暂不可用",
        },
        _ => "无法连接面壁实时服务，请检查网络或证书",
    }.into()
}

fn realtime_url(model: &DuplexModel, mode: Mode, endpoint: Option<&str>) -> Result<String, String> {
    if !super::is_duplex("modelbest", &model.code) {
        return Err("所选模型不支持面壁全双工协议".into());
    }
    let base = crate::api::genai_client::provider_destination("modelbest", endpoint)?;
    if base != super::ENDPOINT && base != "https://api.modelbest.cn/" {
        return Err("共享画面只支持面壁官方实时接口，请检查提供商地址".into());
    }
    let mut url = reqwest::Url::parse("wss://api.modelbest.cn/v1/realtime").map_err(|_| "面壁地址无效")?;
    url.query_pairs_mut().append_pair("model", &model.code).append_pair("mode", mode.name());
    Ok(url.to_string())
}

pub(crate) async fn connect(app: &tauri::AppHandle, model: &DuplexModel, mode: Mode)
    -> Result<WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, String> {
    if super::configured(app)?.value() != model.value() {
        return Err("管家全双工模型已变化，请重新选择共享范围".into());
    }
    let rows = LLMDatabase::new(app).map_err(|_| "无法读取模型设置")?
        .get_llm_provider_config(model.llm_provider_id).map_err(|_| "无法读取面壁配置")?;
    let endpoint = rows.iter().find(|row| row.name == "endpoint").map(|row| row.value.as_str());
    let url = realtime_url(model, mode, endpoint)?;
    let prepared = config_ref::prepare_provider_configs(app, rows).await?;
    let key = prepared.iter().find(|r| r.name == "api_key").ok_or("缺少面壁 API Key")?.value.trim();
    config_ref::check_provider_destination(&prepared, key, super::ENDPOINT)?;
    let mut request = url.into_client_request().map_err(|_| "面壁地址无效")?;
    let mut auth = HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| "面壁 API Key 格式无效")?;
    auth.set_sensitive(true);
    request.headers_mut().insert(AUTHORIZATION, auth);
    let limits = WebSocketConfig { max_message_size: Some(1024 * 1024), max_frame_size: Some(1024 * 1024), ..Default::default() };
    connect_async_with_config(request, Some(limits), true).await.map(|r| r.0).map_err(handshake_failure)
}

pub(crate) async fn send<S: AsyncRead + AsyncWrite + Unpin>(ws: &mut WebSocketStream<S>, value: Value) -> Result<(), String> {
    timeout(Duration::from_secs(4), ws.send(Message::Text(value.to_string()))).await
        .map_err(|_| "网络阻塞，已停止发送")?.map_err(|_| "面壁连接已中断".into())
}

pub(crate) async fn ping<S: AsyncRead + AsyncWrite + Unpin>(ws: &mut WebSocketStream<S>) -> Result<(), String> {
    timeout(Duration::from_secs(3), ws.send(Message::Ping(Vec::new()))).await
        .map_err(|_| "网络心跳超时")?.map_err(|_| "面壁连接已中断".into())
}

pub(crate) async fn receive<S: AsyncRead + AsyncWrite + Unpin>(ws: &mut WebSocketStream<S>) -> Result<Value, String> {
    loop {
        match ws.next().await {
            Some(Ok(Message::Text(raw))) => {
                let event = serde_json::from_str(&raw).map_err(|_| "面壁返回了无效数据")?;
                if let Some(message) = protocol::failure(&event) { return Err(message); }
                return Ok(event);
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            _ => return Err("面壁连接已中断，请重新连接".into()),
        }
    }
}

#[cfg(test)]
async fn initialize<S: AsyncRead + AsyncWrite + Unpin>(ws: &mut WebSocketStream<S>, mode: Mode) -> Result<(), String> {
    send(ws, protocol::init()).await?;
    loop {
        let event = receive(ws).await?;
        if event["type"] == "session.created" { return mode.validate(&event); }
    }
}

#[cfg(test)]
use super::{audio::Audio, protocol::Tools};
#[cfg(test)]
use {serde_json::json, tokio::{sync::mpsc, time::Instant}};

#[cfg(test)]
async fn stream<S: AsyncRead + AsyncWrite + Unpin>(ws: &mut WebSocketStream<S>, audio: Audio,
    frame: Option<String>, mut prompts: mpsc::Receiver<()>, notify: impl Fn(Value) -> Result<(), &'static str>) -> Result<(), String> {
    notify(json!({"kind":"ready"}))?;
    let mut tools = Tools::default();
    let mut index = 0u64;
    let second = Duration::from_secs(1);
    let mut tick = tokio::time::interval_at(Instant::now() + second, second);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_response = Instant::now();
    let mut pending: Option<String> = None;
    let mut tool_ids = std::collections::HashSet::new();
    let mut failed = audio.failed.lock().await;
    loop {
        tokio::select! {
            _ = failed.recv() => return Err("音频设备中断，请检查后重试".into()),
            _ = tick.tick() => {
                if last_response.elapsed() > Duration::from_secs(20) { return Err("面壁长时间没有响应，已停止通话".into()); }
                send(ws, protocol::append(index, &audio.take_unit(), frame.as_deref())).await?;
                index += 1;
                notify(json!({"kind":"sent","count":index}))?;
            }
            Some(()) = prompts.recv() => {
                audio.stop_playing();
                let id = uuid::Uuid::new_v4().to_string();
                let content = if frame.is_some() { "用户请你描述当前测试图的颜色和形状" } else { "用户请你调用工具查询本机时间并播报" };
                send(ws, json!({"type":"input.standalone_event","event_id":id,"content":content})).await?;
                pending = Some(id);
            }
            response = receive(ws) => {
                let event = response?;
                last_response = Instant::now();
                match event["type"].as_str() {
                    Some("response.spoken.delta") => {
                        let (text, pcm) = protocol::spoken(&event)?;
                        audio.play(pcm);
                        if !text.is_empty() { notify(json!({"kind":"spoken","text":text}))?; }
                    }
                    Some("response.tool_call.done") => {
                        let result = tools.result(&event)?;
                        let id = result["tool_call_id"].as_str().ok_or("缺少工具结果编号")?;
                        tool_ids.insert(id.to_string());
                        send(ws, result).await?;
                        notify(json!({"kind":"tool"}))?;
                    }
                    Some("response.unit.started") => {
                        for row in event["tool_events"].as_array().into_iter().flatten() {
                            if let Some(id) = row.as_str().or_else(|| row["tool_call_id"].as_str()) {
                                if tool_ids.remove(id) { notify(json!({"kind":"toolConsumed"}))?; }
                            }
                        }
                        if let Some(id) = &pending {
                            if event["standalone_events"].as_array().is_some_and(|rows|
                                rows.iter().any(|row| row == id || row["event_id"] == *id)) {
                                notify(json!({"kind":"consumed"}))?;
                                pending = None;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "realtime_tests.rs"]
mod tests;
