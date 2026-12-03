use super::*;
use crate::api::attachment_api::{self, AttachmentResult};

pub(super) struct Resource {
    kind: &'static str,
    key: String,
    name: String,
}

#[cfg(test)]
#[path = "group_media_tests.rs"]
mod tests;

fn resource(node: &Value, kind: &'static str, fallback_name: &str) -> Result<Resource, String> {
    let field = if kind == "image" { "image_key" } else { "file_key" };
    let key = node[field].as_str().filter(|s| !s.is_empty()).ok_or("飞书消息缺少附件资源标识")?;
    let name = node["file_name"].as_str().filter(|s| !s.is_empty()).unwrap_or(fallback_name);
    Ok(Resource { kind, key: key.into(), name: name.into() })
}

pub(super) fn parse(kind: &str, raw: &str) -> Result<Option<(String, Vec<Resource>)>, String> {
    let value: Value = serde_json::from_str(raw).map_err(|_| "飞书消息内容格式无效")?;
    let field = |key: &str| value[key].as_str().unwrap_or_default();
    let description = match kind {
        "share_chat" => Some(format!("群名片 {}", field("chat_id"))),
        "share_user" => Some(format!("个人名片 {}", field("user_id"))),
        "location" => Some(format!("位置 {}（{}, {}）", field("name"), field("latitude"), field("longitude"))),
        "share_calendar_event" | "calendar" | "general_calendar" => Some(format!("日程 {}\n{} – {}", field("summary"), field("start_time"), field("end_time"))),
        "video_chat" => Some(format!("视频通话 {}", field("topic"))),
        "red_packet" => Some(field("text").to_owned()),
        "vote" => {
            let options: Vec<_> = value["options"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            Some(format!("投票 {}\n{}", field("topic"), options.join("\n")))
        }
        _ => None,
    };
    if let Some(body) = description { return Ok(Some((body, Vec::new()))); }
    if kind == "todo" {
        let (summary, resources) = parse_post(&value["summary"])?;
        return Ok(Some((format!("待办 {summary}"), resources)));
    }
    if kind != "post" {
        let item = match kind {
            "image" => resource(&value, "image", "图片")?,
            "file" => resource(&value, "file", "文件")?,
            "audio" => resource(&value, "file", "语音.opus")?,
            "media" => resource(&value, "file", "视频.mp4")?,
            _ => return Ok(None),
        };
        return Ok(Some((String::new(), vec![item])));
    }
    parse_post(&value).map(Some)
}

fn parse_post(value: &Value) -> Result<(String, Vec<Resource>), String> {
    let post = if value["content"].is_array() { value } else {
        value.get("zh_cn").or_else(|| value.as_object()?.values().find(|v| v["content"].is_array()))
            .ok_or("飞书富文本消息缺少正文")?
    };
    let mut lines = Vec::new();
    if let Some(title) = post["title"].as_str().filter(|s| !s.is_empty()) { lines.push(title.to_owned()); }
    let mut resources = Vec::new();
    for row in post["content"].as_array().ok_or("飞书富文本消息缺少段落")? {
        let mut line = String::new();
        for node in row.as_array().into_iter().flatten() {
            match node["tag"].as_str() {
                Some("img") => resources.push(resource(node, "image", "图片")?),
                Some("media") => resources.push(resource(node, "file", "视频.mp4")?),
                Some("at") => {
                    let id = node["user_id"].as_str().unwrap_or("");
                    if id == "all" { line.push_str("@所有人"); }
                    else if id.starts_with("@_") { line.push_str(id); }
                    else { line.push('@'); line.push_str(node["user_name"].as_str().unwrap_or(id)); }
                }
                Some("a") => {
                    line.push_str(node["text"].as_str().unwrap_or(""));
                    if let Some(url) = node["href"].as_str() { line.push_str(&format!(" ({url})")); }
                }
                Some("emotion") => line.push_str(node["emoji_type"].as_str().unwrap_or("")),
                _ => line.push_str(node["text"].as_str().unwrap_or("")),
            }
        }
        if !line.is_empty() { lines.push(line); }
    }
    Ok((lines.join("\n"), resources))
}

async fn download_error(app: &AppHandle, config: &FeishuRuntimeConfig, user: &str, status: reqwest::StatusCode, error: Value) -> String {
    let code = error["code"].as_i64().unwrap_or_default();
    if status == reqwest::StatusCode::FORBIDDEN || matches!(code, 99991672 | 99991679 | 234019) {
        match permission_ticket(app, config, GroupAccess::Attachments).await {
            Ok(Some(ticket)) => {
                let text = format!("同步群附件需要读取飞书消息资源。请为当前应用补充权限，然后在原群重新点名并发送附件。\n{}", ticket.url);
                return match crate::feishu::api::send_text_message_to_open_id(app, config, user, &text).await {
                    Ok(_) => "附件未同步。已私聊发送授权入口，请授权后重新点名并发送附件。".into(),
                    Err(_) => "附件未同步，私聊授权入口投递失败。请在 AIPP「飞书接入」查看附件权限后重发。".into(),
                };
            }
            Err(_) => return "附件下载权限检查失败，请在 AIPP「飞书接入」查看群附件权限后重发。".into(),
            Ok(None) => {}
        }
    }
    format!("附件下载失败（HTTP {}，飞书错误码 {code}）：{}", status.as_u16(), error["msg"].as_str().unwrap_or("请检查消息是否可下载"))
}

pub(super) async fn discard(app: &AppHandle, files: Vec<AttachmentResult>) {
    if files.is_empty() { return; }
    let app = app.clone();
    match tokio::task::spawn_blocking(move || attachment_api::discard_received_files(&app, files)).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => warn!(%error, "could not clean up unposted Feishu attachments"),
        Err(error) => warn!(%error, "attachment cleanup worker failed"),
    }
}

pub(super) async fn import(app: &AppHandle, config: &FeishuRuntimeConfig, event: &IncomingTextEvent, resources: Vec<Resource>) -> Result<Vec<AttachmentResult>, String> {
    if resources.is_empty() { return Ok(Vec::new()); }
    let token = fetch_tenant_access_token(app, config).await?;
    let client = feishu_http_client(app);
    let mut saved = Vec::new();
    for item in resources {
        match import_resource(app, config, &client, &token, event, item).await {
            Ok(file) => saved.push(file),
            Err(error) => {
                discard(app, saved).await;
                return Err(error);
            }
        }
    }
    Ok(saved)
}

async fn fetch_resource(client: &reqwest::Client, platform: &str, token: &str, message_id: &str, item: &Resource) -> Result<reqwest::Response, String> {
    let mut url = reqwest::Url::parse(platform).map_err(|_| "无效的飞书平台地址")?;
    url.path_segments_mut().map_err(|_| "无效的飞书平台地址")?.pop_if_empty()
        .extend(["open-apis", "im", "v1", "messages", message_id, "resources", item.key.as_str()]);
    url.query_pairs_mut().append_pair("type", item.kind);
    client.get(url).bearer_auth(token).send().await.map_err(|e| format!("请求飞书附件失败：{e}"))
}

async fn read_resource(mut response: reqwest::Response, item: Resource) -> Result<(String, String, Vec<u8>), String> {
    let mime = response.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream").split(';').next().unwrap_or("").to_owned();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| format!("飞书附件下载中断：{e}"))? {
        if bytes.len() + chunk.len() > 100 * 1024 * 1024 { return Err("附件超过飞书下载上限 100 MB".into()); }
        bytes.extend_from_slice(&chunk);
    }
    let name = if item.kind == "image" && item.name == "图片" {
        let format = image::guess_format(&bytes).map_err(|_| "无法识别飞书图片格式")?;
        format!("图片.{}", format.extensions_str().first().unwrap_or(&"png"))
    } else { item.name };
    Ok((name, mime, bytes))
}

async fn import_resource(app: &AppHandle, config: &FeishuRuntimeConfig, client: &reqwest::Client, token: &str, event: &IncomingTextEvent, item: Resource) -> Result<AttachmentResult, String> {
    let response = fetch_resource(client, &config.base_url, token, &event.message_id, &item).await?;
    let status = response.status();
    if !status.is_success() {
        let error = response.json().await.unwrap_or(Value::Null);
        return Err(download_error(app, config, &event.sender_open_id, status, error).await);
    }
    let (name, mime, bytes) = read_resource(response, item).await?;
    let app = app.clone();
    tokio::task::spawn_blocking(move ||
        attachment_api::save_received_bytes(app, &name, &mime, &bytes))
        .await.map_err(|e| format!("导入附件任务失败：{e}"))?.map_err(|e| format!("导入飞书附件失败：{e}"))
}
