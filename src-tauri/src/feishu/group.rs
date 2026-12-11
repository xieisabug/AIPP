//! 飞书群 ↔ 管家群（设计见 docs/butler-group-prd.md「飞书群」）。
//!
//! - 入站：已对接的飞书群里，允许的用户直接说话（不必 @ 机器人）就写进管家群，由群聊调度决定谁回复；
//!   回复某张成员卡片记为引用，交给原作者。`/bind`、`/unbind`、`/stop` 是群指令。
//! - 出站：`butler_group::changed` 唤醒每个群的同步任务，按本地行号水位线把新的公开消息发到飞书：
//!   成员发言是带名字和主题色的卡片，桌面上的用户发言代发为“你在桌面说”，系统提示是一行文字。
//!   多人回复、多轮讨论或单人回复超过 15 秒时，另有一张原地更新的进度卡片，带停止按钮。
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde::Serialize;
use serde_json::{json, Value};
use tauri::AppHandle;
use tracing::{debug, info, warn};

use super::api::{
    build_feishu_interactive_payload, build_feishu_markdown_card, build_feishu_text_payload,
    feishu_http_client, fetch_tenant_access_token, send_message_request, send_reply_message_request,
};
use super::config::load_runtime_config;
use super::group_permissions::{permission_ticket, GroupAccess, PermissionTicket};
use super::group_store::{self as store, Activity};
use super::relay::find_latest_feishu_target;
use super::runtime::mutate_status;
use super::types::*;
use crate::db::butler_group::{self as group, Message};
use crate::db::conversation_db::ConversationDatabase;
use crate::external_channels::presentation::split_group_text_for_feishu;

#[path = "group_mentions.rs"]
mod mentions;
#[path = "group_media.rs"]
mod media;
#[path = "group_menu.rs"]
mod menu;

pub(super) const CARD_ACTION_KEY: &str = "aipp_group";
/// 从飞书写进管家群的用户发言使用这个请求标识前缀：既用于去重，也让同步任务不再把它发回飞书。
const INBOUND_KEY_PREFIX: &str = "feishu:";
/// 离线太久时只补发最近这么多条，更早的只提示条数。
const BACKLOG_KEEP: usize = 20;
/// 单人回复超过这么久还没结束，才显示进度卡片；多人或讨论时立刻显示。
const STATUS_DELAY: Duration = Duration::from_secs(15);
const RETRY_DELAY: Duration = Duration::from_secs(15);
/// 同一条消息连续发送失败这么多次后跳过，避免卡住后面的消息。
const MAX_ATTEMPTS: u32 = 3;
const BIND_CARD_GROUP_LIMIT: usize = 8;
/// 成员卡片的标题主题色（不用红色和灰色：红色像报错，灰色留给系统卡片）。
const MEMBER_TEMPLATES: [&str; 10] =
    ["blue", "green", "violet", "orange", "turquoise", "indigo", "carmine", "purple", "wathet", "yellow"];

async fn db<T, F>(app: &AppHandle, work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&mut rusqlite::Connection) -> anyhow::Result<T> + Send + 'static,
{
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let db = ConversationDatabase::new(&app)?;
        let mut conn = db.get_connection()?;
        work(&mut conn)
    })
    .await
    .map_err(|e| format!("飞书群数据任务失败：{e}"))?
    .map_err(|e| format!("飞书群数据读写失败：{e:#}"))
}

/// 只有在 AIPP 里明确允许的飞书用户能让群里的助手干活：助手拥有总管家同等权限。
fn trusted(config: &FeishuRuntimeConfig, open_id: &str) -> bool {
    config.allowed_open_ids.contains(open_id)
}

fn untrusted_reply(config: &FeishuRuntimeConfig) -> &'static str {
    if config.allowed_open_ids.is_empty() {
        "请先在 AIPP「管家设置 → 飞书接入」确认私聊账号，再对接管家群。"
    } else {
        "只有在 AIPP 里允许的飞书用户才能对接管家群或让群里的助手干活。"
    }
}

// ── 文本与指令 ──────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    Members,
    Actions,
    Reset,
    Bind,
    Unbind,
    Stop,
}

pub(super) fn parse_command(text: &str) -> Option<Command> {
    let normalized = text.trim().trim_end_matches(['。', '！', '!']).trim().to_lowercase();
    match normalized.as_str() {
        "@" | "/@" | "/members" | "/at" => Some(Command::Members),
        "/actions" => Some(Command::Actions),
        "/reset" => Some(Command::Reset),
        "/bind" | "绑定群聊" | "绑定管家群" | "对接管家群" => Some(Command::Bind),
        "/unbind" | "解绑群聊" | "解绑管家群" | "解除绑定" | "取消对接" => Some(Command::Unbind),
        "/stop" | "停止" | "停止讨论" | "停止回复" => Some(Command::Stop),
        _ => None,
    }
}

/// 把飞书的 @ 占位符还原成文字：@ 机器人本身去掉；@ 其他人写成 `@名字`；@所有人 写成 `@所有人`，
/// 这样群聊调度能按原有规则识别点名。成员不是飞书用户，用户手打的 `@写作助手` 本来就是文字。
pub(super) fn clean_text(text: &str, mentions: &[IncomingMention], bot_open_id: Option<&str>) -> String {
    let mut sorted = mentions.to_vec();
    // `@_user_1` 是 `@_user_10` 的前缀，先替换长的。
    sorted.sort_by_key(|mention| std::cmp::Reverse(mention.key.len()));
    let mut output = text.to_string();
    for mention in sorted {
        let is_bot = bot_open_id.is_some_and(|bot| !mention.open_id.is_empty() && mention.open_id == bot);
        let replacement = if is_bot || mention.name.is_empty() { String::new() } else { format!("@{}", mention.name) };
        output = output.replace(&mention.key, &replacement);
    }
    output = output.replace("@_all", "@所有人");
    output
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

static BOT_OPEN_ID: LazyLock<Mutex<Option<(String, String)>>> = LazyLock::new(|| Mutex::new(None));

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(super) async fn bot_open_id(app: &AppHandle, config: &FeishuRuntimeConfig) -> Option<String> {
    if let Some((app_id, open_id)) = lock(&BOT_OPEN_ID).clone() {
        if app_id == config.app_id {
            return Some(open_id);
        }
    }
    match fetch_bot_open_id(app, config).await {
        Ok(open_id) => {
            *lock(&BOT_OPEN_ID) = Some((config.app_id.clone(), open_id.clone()));
            Some(open_id)
        }
        Err(error) => {
            // 拿不到时 @ 机器人会被写成“@机器人名”，调度可能把它当成点名，因此要记下原因。
            warn!(%error, "failed to read Feishu bot open_id; bot mentions stay as text");
            None
        }
    }
}

async fn fetch_bot_open_id(app: &AppHandle, config: &FeishuRuntimeConfig) -> Result<String, String> {
    let token = fetch_tenant_access_token(app, config).await?;
    let url = format!("{}/open-apis/bot/v3/info", config.base_url.trim_end_matches('/'));
    let body: Value = feishu_http_client(app)
        .get(url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .send()
        .await
        .map_err(|e| format!("读取飞书机器人信息失败：{e}"))?
        .json()
        .await
        .map_err(|e| format!("解析飞书机器人信息失败：{e}"))?;
    if body["code"].as_i64() != Some(0) {
        return Err(format!("读取飞书机器人信息失败(code={}): {}", body["code"], body["msg"].as_str().unwrap_or("")));
    }
    body["bot"]["open_id"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| "飞书机器人信息里没有 open_id".to_string())
}

// ── 发送 ────────────────────────────────────────────────────────────

async fn send_payload(
    app: &AppHandle,
    config: &FeishuRuntimeConfig,
    chat_id: &str,
    reply_to: Option<&str>,
    payload: Value,
) -> Result<String, String> {
    let token = fetch_tenant_access_token(app, config).await?;
    let client = feishu_http_client(app);
    match reply_to {
        Some(parent) => send_reply_message_request(&client, config, &token, parent, payload).await,
        None => send_message_request(&client, config, &token, "chat_id", chat_id, payload).await,
    }
}

fn with_uuid(mut payload: Value, uuid: &str) -> Value {
    // 飞书按 uuid 在 1 小时内去重：发送成功但没收到响应时重试不会重复发。上限 50 字符。
    payload["uuid"] = json!(uuid.chars().take(50).collect::<String>());
    payload
}

/// 依次尝试：卡片回复 → 卡片直接发送（被回复的消息可能已撤回）→ 纯文本。全部失败时返回各自原因。
async fn send_card(
    app: &AppHandle,
    config: &FeishuRuntimeConfig,
    chat_id: &str,
    reply_to: Option<&str>,
    card: Result<Value, String>,
    fallback_text: &str,
    uuid: &str,
) -> Result<String, String> {
    let mut errors = Vec::new();
    match card {
        Ok(card) => {
            let payload = with_uuid(build_feishu_interactive_payload(&card), uuid);
            if reply_to.is_some() {
                match send_payload(app, config, chat_id, reply_to, payload.clone()).await {
                    Ok(id) => return Ok(id),
                    Err(error) => errors.push(format!("回复卡片：{error}")),
                }
            }
            match send_payload(app, config, chat_id, None, with_uuid(payload, &format!("{uuid}d"))).await {
                Ok(id) => return Ok(id),
                Err(error) => errors.push(format!("卡片：{error}")),
            }
        }
        Err(error) => errors.push(format!("构建卡片：{error}")),
    }
    let text = with_uuid(build_feishu_text_payload(fallback_text), &format!("{uuid}t"));
    match send_payload(app, config, chat_id, None, text).await {
        Ok(id) => {
            warn!(chat_id, errors = %errors.join("；"), "Feishu group card fell back to text");
            Ok(id)
        }
        Err(error) => {
            errors.push(format!("文本：{error}"));
            Err(errors.join("；"))
        }
    }
}

async fn say(app: &AppHandle, config: &FeishuRuntimeConfig, chat_id: &str, reply_to: Option<&str>, text: &str) -> Result<String, String> {
    send_payload(app, config, chat_id, reply_to, build_feishu_text_payload(text)).await
}

async fn patch_card(app: &AppHandle, config: &FeishuRuntimeConfig, message_id: &str, card: &Value) -> Result<(), String> {
    let token = fetch_tenant_access_token(app, config).await?;
    let url = format!("{}/open-apis/im/v1/messages/{message_id}", config.base_url.trim_end_matches('/'));
    let body: Value = feishu_http_client(app)
        .patch(url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .header(CONTENT_TYPE, "application/json")
        .json(&json!({ "content": card.to_string() }))
        .send()
        .await
        .map_err(|e| format!("更新飞书卡片失败：{e}"))?
        .json()
        .await
        .map_err(|e| format!("解析飞书卡片更新结果失败：{e}"))?;
    if body["code"].as_i64() != Some(0) {
        return Err(format!("更新飞书卡片失败(code={}): {}", body["code"], body["msg"].as_str().unwrap_or("")));
    }
    Ok(())
}

async fn recall_message(app: &AppHandle, config: &FeishuRuntimeConfig, message_id: &str) -> Result<(), String> {
    let token = fetch_tenant_access_token(app, config).await?;
    let url = format!("{}/open-apis/im/v1/messages/{message_id}", config.base_url.trim_end_matches('/'));
    let body: Value = feishu_http_client(app)
        .delete(url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .send()
        .await
        .map_err(|e| format!("撤回飞书消息失败：{e}"))?
        .json()
        .await
        .map_err(|e| format!("解析飞书撤回结果失败：{e}"))?;
    if body["code"].as_i64() != Some(0) {
        return Err(format!("撤回飞书消息失败(code={}): {}", body["code"], body["msg"].as_str().unwrap_or("")));
    }
    Ok(())
}

/// 收起进度卡片：进度只在进行中有意义，结束后撤回，免得留在聊天记录里夹在回复上面。
/// 撤回不成（超出企业设置的撤回时限、缺权限）时退回改成结束态卡片。
async fn dismiss_status_card(app: &AppHandle, config: &FeishuRuntimeConfig, message_id: &str, title: &str, detail: &str) -> Result<(), String> {
    let Err(recall_error) = recall_message(app, config, message_id).await else {
        return Ok(());
    };
    debug!(message_id, %recall_error, "Feishu status card recall failed; marking it ended instead");
    patch_card(app, config, message_id, &ended_card(title, detail))
        .await
        .map_err(|patch_error| format!("{recall_error}；{patch_error}"))
}

// ── 卡片 ────────────────────────────────────────────────────────────

pub(super) fn member_template(assistant_id: Option<i64>) -> &'static str {
    let index = assistant_id.unwrap_or_default().rem_euclid(MEMBER_TEMPLATES.len() as i64) as usize;
    MEMBER_TEMPLATES[index]
}

fn header(title: &str, template: &str) -> Value {
    json!({ "title": { "tag": "plain_text", "content": title }, "template": template })
}

fn system_card(title: &str, template: &str, elements: Vec<Value>) -> Value {
    json!({
        "schema": "2.0",
        "config": { "update_multi": true },
        "header": header(title, template),
        "body": { "elements": elements }
    })
}

fn markdown(content: impl Into<String>) -> Value {
    json!({ "tag": "markdown", "content": content.into() })
}

fn button(text: &str, kind: &str, value: Value) -> Value {
    json!({
        "tag": "button",
        "text": { "tag": "plain_text", "content": text },
        "type": kind,
        "behaviors": [{ "type": "callback", "value": value }]
    })
}

/// 成员发言：标题栏是成员名和主题色，讨论时带“第 N/M 轮”标签。
pub(super) fn member_card(name: &str, template: &str, round: Option<(i64, i64)>, part: &str, mention_group: Option<i64>) -> Result<Value, String> {
    let mut card = build_feishu_markdown_card(part)?;
    let mut title = header(name, template);
    if let Some((round, rounds)) = round {
        title["text_tag_list"] = json!([{
            "tag": "text_tag",
            "text": { "tag": "plain_text", "content": format!("第 {round}/{rounds} 轮") },
            "color": "neutral"
        }]);
    }
    card["header"] = title;
    if let Some(group_id) = mention_group {
        let elements = card["body"]["elements"].as_array_mut().ok_or("成员回复卡片缺少正文")?;
        elements.push(mentions::open_button(group_id));
    }
    Ok(card)
}

pub(super) fn desktop_user_card(part: &str, first: bool) -> Result<Value, String> {
    if first {
        build_feishu_markdown_card(&format!("<font color='grey'>你在桌面说：</font>\n{part}"))
    } else {
        build_feishu_markdown_card(part)
    }
}

fn bold_names(names: &[String]) -> String {
    names.iter().map(|name| format!("**{name}**")).collect::<Vec<_>>().join("、")
}

pub(super) fn status_card(activity: &Activity, group_id: i64) -> Value {
    let title = match activity.round {
        Some((round, rounds)) => format!("讨论中 · 第 {round}/{rounds} 轮"),
        None => "正在回复".to_string(),
    };
    let mut lines = Vec::new();
    if !activity.running.is_empty() {
        lines.push(format!("{} 正在回复", bold_names(&activity.running)));
    }
    if !activity.queued.is_empty() {
        lines.push(format!("<font color='grey'>接下来：{}</font>", activity.queued.join("、")));
    }
    if lines.is_empty() {
        lines.push("正在安排谁来回复".to_string());
    }
    system_card(&title, "grey", vec![
        markdown(lines.join("\n")),
        button("⏹ 停止", "default", json!({ CARD_ACTION_KEY: "stop", "group_id": group_id })),
    ])
}

pub(super) fn ended_card(title: &str, detail: &str) -> Value {
    system_card(title, "grey", vec![markdown(format!("<font color='grey'>{detail}</font>"))])
}

const BOUND_USAGE: &str = "直接发言或 @成员名，回复成员卡片即可向其提问。打开「AIPP 群操作」可查看成员或重置上下文。发送 /actions 可设置群菜单，/stop 停止回复，/unbind 解除对接。";

pub(super) fn bound_card(group_id: i64, name: &str, members: &[String]) -> Value {
    system_card(&format!("已对接管家群「{name}」"), "green", vec![
        markdown(format!("成员：{}", members.join("、"))),
        markdown(BOUND_USAGE),
        mentions::open_button(group_id),
    ])
}

pub(super) struct BindChoices {
    pub chat_id: String,
    pub groups: Vec<(i64, String, usize)>,
    pub chief: String,
    pub assistants: Vec<(i64, String)>,
}

pub(super) fn bind_card(choices: &BindChoices) -> Value {
    let chat = choices.chat_id.as_str();
    let mut elements = vec![markdown(
        "对接后，这个飞书群和 AIPP 里的管家群双向同步：在这里说话会交给群里的助手，助手的回复也会发到这里。只有在 AIPP 里允许的飞书用户能让助手干活。",
    )];
    if !choices.groups.is_empty() {
        elements.push(markdown("**对接已有的管家群**"));
        for (id, name, members) in &choices.groups {
            let mut entry = button(&format!("{name} · {members} 位成员"), "default", json!({ CARD_ACTION_KEY: "bind", "group_id": id, "chat_id": chat }));
            entry["width"] = json!("fill");
            elements.push(entry);
        }
        elements.push(json!({ "tag": "hr" }));
    }
    let mut options = vec![json!({ "text": { "tag": "plain_text", "content": choices.chief }, "value": "chief" })];
    options.extend(choices.assistants.iter().map(|(id, name)| json!({ "text": { "tag": "plain_text", "content": name }, "value": id.to_string() })));
    elements.push(json!({
        "tag": "form",
        "name": "aipp_group_create",
        "elements": [
            markdown("**新建管家群**"),
            { "tag": "input", "name": "group_name", "max_length": group::MAX_NAME_CHARS,
              "placeholder": { "tag": "plain_text", "content": "群名（可不填，默认用成员名）" } },
            { "tag": "multi_select_static", "name": "members", "required": true, "selected_values": ["chief"],
              "placeholder": { "tag": "plain_text", "content": "选择至少两位成员" }, "options": options },
            { "tag": "button", "name": "aipp_group_create_submit", "type": "primary", "form_action_type": "submit",
              "text": { "tag": "plain_text", "content": "新建并对接" },
              "behaviors": [{ "type": "callback", "value": { CARD_ACTION_KEY: "create", "chat_id": chat } }] }
        ]
    }));
    elements.push(button("暂不对接", "text", json!({ CARD_ACTION_KEY: "dismiss", "chat_id": chat })));
    system_card("对接管家群", "blue", elements)
}

// ── 入站 ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Inbound {
    Handled,
    /// 不是已对接的群，也不是群指令：沿用原来交给总管家主会话的处理。
    Unbound,
}

pub(super) async fn handle_incoming(
    app: &AppHandle, config: &FeishuRuntimeConfig, event: &IncomingTextEvent, bot: Option<&str>,
) -> Result<Inbound, String> {
    if !cfg!(desktop) || event.chat_type == "p2p" {
        return Ok(Inbound::Unbound);
    }
    let Some(chat_id) = event.chat_id.clone().filter(|id| !id.trim().is_empty()) else {
        return Ok(Inbound::Unbound);
    };
    let text = clean_text(&event.text, &event.mentions, bot);
    let command = parse_command(&text);
    let lookup = chat_id.clone();
    let binding = db(app, move |conn| store::binding_for_chat(conn, &lookup)).await?;

    let Some(binding) = binding else {
        return match command {
            Some(Command::Bind) => {
                if trusted(config, &event.sender_open_id) {
                    send_bind_card(app, config, &chat_id, &event.message_id).await?;
                } else {
                    say(app, config, &chat_id, Some(&event.message_id), untrusted_reply(config)).await?;
                }
                Ok(Inbound::Handled)
            }
            Some(Command::Unbind) => {
                say(app, config, &chat_id, Some(&event.message_id), "这个群还没有对接管家群。发送 /bind 可以对接。").await?;
                Ok(Inbound::Handled)
            }
            _ => Ok(Inbound::Unbound),
        };
    };

    if !trusted(config, &event.sender_open_id) {
        debug!(chat_id, sender = %event.sender_open_id, "ignored message from a Feishu user outside the allowlist in a bound group");
        if command.is_some() && command != Some(Command::Members) {
            say(app, config, &chat_id, Some(&event.message_id), untrusted_reply(config)).await?;
        }
        return Ok(Inbound::Handled);
    }

    match command {
        Some(Command::Actions) => {
            menu::setup_requested(app, config, &chat_id, &event.sender_open_id, binding.group_id).await?;
            return Ok(Inbound::Handled);
        }
        Some(Command::Reset) => {
            menu::confirm_reset(app, config, &chat_id, &event.sender_open_id, binding.group_id, None).await?;
            return Ok(Inbound::Handled);
        }
        Some(Command::Members) => {
            mentions::open(app, config, &chat_id, &event.sender_open_id, binding.group_id).await?;
            return Ok(Inbound::Handled);
        }
        Some(Command::Bind) => {
            let group_id = binding.group_id;
            let (name, members) = db(app, move |conn| room_summary(conn, group_id)).await?;
            let card = bound_card(group_id, &name, &members);
            send_card(app, config, &chat_id, Some(&event.message_id), Ok(card), &format!("已对接管家群「{name}」"), &format!("aipp-bind-{}", event.message_id)).await?;
            return Ok(Inbound::Handled);
        }
        Some(Command::Unbind) => {
            let reply = unbind(app, config, binding.group_id).await?;
            say(app, config, &chat_id, Some(&event.message_id), &reply).await?;
            return Ok(Inbound::Handled);
        }
        Some(Command::Stop) => {
            let group_id = binding.group_id;
            if db(app, move |conn| store::activity(conn, group_id)).await?.busy() {
                let reply = stop(app, config, group_id).await?;
                say(app, config, &chat_id, Some(&event.message_id), &reply).await?;
                return Ok(Inbound::Handled);
            }
            // 没有进行中的回复时，“停止”是普通的一句话（例如回答是否继续接力）。
        }
        None => {}
    }

    let group_id = binding.group_id;
    let key = format!("{INBOUND_KEY_PREFIX}{}", event.message_id);
    let request_key = key.clone();
    let external = event.message_id.clone();
    if db(app, move |conn| store::already_received(conn, group_id, &external, &request_key)).await? {
        return Ok(Inbound::Handled);
    }
    let pending = mentions::current(config, &chat_id, &event.sender_open_id, group_id).filter(mentions::Panel::is_armed);
    let (text, resources) = if let Some((kind, raw)) = &event.group_content {
        match media::parse(kind, raw) {
            Ok(Some((body, resources))) => (clean_text(&body, &event.mentions, bot), resources),
            result => {
                if let Some(panel) = &pending {
                    mentions::close(app, config, &chat_id, &event.sender_open_id, panel).await;
                    return Err(result.err().unwrap_or_else(|| format!("飞书暂不支持同步此消息类型（{kind}），请重新点名并发送文本、图片或文件。")));
                }
                result?;
                return Ok(Inbound::Handled);
            }
        }
    } else { (text, vec![]) };
    if text.is_empty() && resources.is_empty() {
        if let Some(panel) = &pending {
            mentions::close(app, config, &chat_id, &event.sender_open_id, panel).await;
            return Err("本条消息没有可同步的正文或附件。请重新点名并发送消息。".into());
        }
        return Ok(Inbound::Handled);
    }
    let parent = event.parent_id.clone().filter(|id| !id.trim().is_empty());
    let reply_to = match parent {
        Some(parent) => db(app, move |conn| store::seq_for_external(conn, group_id, &parent)).await?,
        None => None,
    };
    let consumed = if let Some(panel) = &pending {
        let body = mentions::native_body(app, group_id, text, reply_to, panel).await;
        mentions::close(app, config, &chat_id, &event.sender_open_id, panel).await;
        body?
    } else {
        text
    };
    let attachments = media::import(app, config, event, resources).await?;
    let ids = attachments.iter().map(|file| file.attachment_id).collect();
    let message = match crate::api::butler_group::post_butler_group_message(app.clone(), group_id, key, consumed, reply_to, Some(ids)).await {
        Ok(message) => message,
        Err(error) => {
            media::discard(app, attachments).await;
            return Err(error);
        }
    };
    let external = event.message_id.clone();
    db(app, move |conn| store::record_message(conn, &external, group_id, message.seq, "inbound")).await?;
    info!(chat_id, group_id, seq = message.seq, "Feishu group message posted to butler group");
    Ok(Inbound::Handled)
}

fn room_summary(conn: &rusqlite::Connection, group_id: i64) -> anyhow::Result<(String, Vec<String>)> {
    let room = group::get(conn, group_id)?;
    let members = group::active_members(conn, group_id)?.into_iter().map(|m| m.name).collect();
    Ok((room.name, members))
}

async fn send_bind_card(app: &AppHandle, config: &FeishuRuntimeConfig, chat_id: &str, reply_to: &str) -> Result<(), String> {
    let summaries = crate::api::butler_group::list_butler_groups(app.clone()).await?;
    let bound = db(app, |conn| store::bound_groups(conn)).await?;
    let groups = summaries
        .into_iter()
        .filter(|g| !bound.contains(&g.id))
        .take(BIND_CARD_GROUP_LIMIT)
        .map(|g| (g.id, g.name, g.members.len()))
        .collect();
    let (chief, assistants) = crate::api::butler_group::invitable_assistants(app).await?;
    let card = bind_card(&BindChoices { chat_id: chat_id.to_string(), groups, chief, assistants });
    send_card(app, config, chat_id, Some(reply_to), Ok(card), "发送卡片失败，请在 AIPP 桌面端的群聊信息里选择「同步到飞书」。", &format!("aipp-bindcard-{reply_to}")).await?;
    Ok(())
}

// ── 卡片动作 ────────────────────────────────────────────────────────

pub(super) async fn handle_card_action(app: &AppHandle, config: &FeishuRuntimeConfig, callback: &FeishuCardActionCallback) -> Result<(), String> {
    let event = callback.event();
    let value = event.action.value.clone().unwrap_or_default();
    let operator = event.operator.open_id.clone();
    if value[CARD_ACTION_KEY].as_str() == Some("menu_reset") {
        if let Err(error) = menu::handle_reset(app, config, event, &value).await {
            super::api::send_text_message_to_open_id(app, config, &operator, &error).await?;
        }
        return Ok(());
    }
    if value[CARD_ACTION_KEY].as_str() == Some("mention") {
        let result = mentions::handle_action(app, config, event, &value).await;
        if let Err(error) = &result {
            let message = format!("点名操作未完成：{error}");
            if let Err(delivery_error) = super::api::send_text_message_to_open_id(app, config, &operator, &message).await {
                warn!(%delivery_error, "failed to deliver Feishu mention action error to its operator");
            }
        }
        return result;
    }
    let card_message = event.context.as_ref().and_then(|c| normalize_optional_id(c.open_message_id.clone()));
    let chat_id = value["chat_id"].as_str().map(str::to_string)
        .or_else(|| event.context.as_ref().and_then(|c| normalize_optional_id(c.open_chat_id.clone())));
    if !trusted(config, &operator) {
        warn!(operator, "ignored Feishu group card action from a user outside the allowlist");
        if let Some(chat) = chat_id.as_deref() {
            say(app, config, chat, None, untrusted_reply(config)).await?;
        }
        return Ok(());
    }
    let action = value[CARD_ACTION_KEY].as_str().unwrap_or_default();
    if matches!(action, "bind" | "create") {
        let chat = chat_id.as_deref().ok_or("对接卡片缺少飞书群标识")?;
        match permission_ticket(app, config, GroupAccess::Bind).await {
            Ok(Some(ticket)) => {
                let instructions = format!("请打开飞书授权链接，为群消息同步及群操作菜单补充所需权限。确认后回到原群，再次点击对接卡片。\n{}", ticket.url);
                super::api::send_text_message_to_open_id(app, config, &operator, &instructions).await?;
                say(app, config, chat, None, "已私聊发送授权链接。完成授权后，请再次点击这张对接卡片。").await?;
                return Ok(());
            }
            Err(error) => {
                say(app, config, chat, None, &format!("暂时无法检查群消息权限：{error}。请稍后重试原卡片。")).await?;
                return Ok(());
            }
            Ok(None) => {}
        }
    }
    match action {
        "bind" => {
            let chat = chat_id.ok_or("对接卡片缺少飞书群标识")?;
            let group_id = value["group_id"].as_i64().ok_or("对接卡片缺少管家群标识")?;
            bind_chat(app, config, &chat, group_id, &operator, card_message.as_deref()).await
        }
        "create" => {
            let chat = chat_id.ok_or("对接卡片缺少飞书群标识")?;
            let form = event.action.form_value.clone().unwrap_or_default();
            let name = form.get("group_name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
            let picked = form.get("members").and_then(Value::as_array).cloned().unwrap_or_default();
            let picked = picked.iter().filter_map(Value::as_str).collect::<Vec<_>>();
            let include_chief = picked.contains(&"chief");
            let ids = picked.iter().filter_map(|id| id.parse::<i64>().ok()).collect::<Vec<_>>();
            match crate::api::butler_group::create_butler_group(app.clone(), name, ids, include_chief).await {
                Ok(created) => bind_chat(app, config, &chat, created.id, &operator, card_message.as_deref()).await,
                Err(error) => {
                    say(app, config, &chat, None, &format!("没能新建管家群：{error}")).await?;
                    Ok(())
                }
            }
        }
        "dismiss" => {
            if let Some(message) = card_message {
                let card = ended_card("暂不对接", "之后可以在群里 @机器人 并发送 /bind 再次对接。");
                patch_card(app, config, &message, &card).await?;
            }
            Ok(())
        }
        "stop" => {
            let group_id = value["group_id"].as_i64().ok_or("停止按钮缺少管家群标识")?;
            let Some(binding) = db(app, move |conn| store::binding_for_group(conn, group_id)).await? else {
                return Ok(());
            };
            let reply = stop(app, config, group_id).await?;
            say(app, config, &binding.chat_id, None, &reply).await?;
            Ok(())
        }
        other => Err(format!("未知的飞书群卡片动作：{other}")),
    }
}

async fn bind_chat(app: &AppHandle, config: &FeishuRuntimeConfig, chat_id: &str, group_id: i64, bound_by: &str, card_message: Option<&str>) -> Result<(), String> {
    let (chat, by) = (chat_id.to_string(), bound_by.to_string());
    // 绑定与提示写在一起，并把水位线推过这条提示：飞书里已经有对接卡片，不需要再收到一遍。
    let result = db(app, move |conn| {
        store::bind(conn, &chat, group_id, &by)?;
        group::post_notice(conn, group_id, "notice", "已与飞书群同步，之后两边的消息会同时显示")?;
        let through: i64 = conn.query_row("SELECT max(id) FROM butler_chat_group_message WHERE group_id=?1", [group_id], |r| r.get(0))?;
        store::advance(conn, group_id, through)?;
        room_summary(conn, group_id)
    })
    .await;
    let (name, members) = match result {
        Ok(summary) => summary,
        Err(error) => {
            say(app, config, chat_id, None, &format!("没能对接：{error}")).await?;
            return Ok(());
        }
    };
    crate::api::butler_group::changed(app, group_id);
    menu::schedule_setup(app, config, group_id);
    let card = bound_card(group_id, &name, &members);
    match card_message {
        Some(message) => patch_card(app, config, message, &card).await,
        None => send_card(app, config, chat_id, None, Ok(card), &format!("已对接管家群「{name}」。{BOUND_USAGE}"), &format!("aipp-bound-{group_id}")).await.map(|_| ()),
    }
}

/// 解除对接：返回给飞书群的说明。
async fn unbind(app: &AppHandle, config: &FeishuRuntimeConfig, group_id: i64) -> Result<String, String> {
    let menu_lock = menu::group_lock(group_id);
    let _guard = menu_lock.lock().await;
    let menu = db(app, move |conn| menu::for_group(conn, group_id)).await?;
    let removed = db(app, move |conn| {
        let removed = store::unbind_group(conn, group_id)?;
        if removed.is_some() {
            group::post_notice(conn, group_id, "notice", "已取消与飞书群的同步")?;
        }
        Ok(removed.map(|binding| (binding, group::get(conn, group_id).map(|g| g.name).unwrap_or_default())))
    })
    .await?;
    let Some((binding, name)) = removed else {
        return Ok("这个群还没有对接管家群。".into());
    };
    crate::api::butler_group::changed(app, group_id);
    if let Some(status) = binding.status_message_id.as_deref() {
        if let Err(error) = dismiss_status_card(app, config, status, "已解除对接", "不再同步进度").await {
            warn!(group_id, %error, "failed to close Feishu status card after unbinding");
        }
    }
    mentions::clear_group(app, config, &binding.chat_id, group_id).await;
    if let Some(menu) = menu {
        if let Err(error) = menu::remove(app, config, &binding.chat_id, &menu).await {
            return Ok(format!("已解除与管家群「{name}」的对接。飞书群菜单未能移除，请在群设置中移除「AIPP 群操作」：{error}"));
        }
    }
    Ok(format!("已解除与管家群「{name}」的对接。需要重新对接时，在群里 @ 机器人并发送 /bind。"))
}

/// 停止群里进行中的回复。先收起进度卡片的记录，避免同步任务同时也去收起它。
async fn stop(app: &AppHandle, config: &FeishuRuntimeConfig, group_id: i64) -> Result<String, String> {
    let status = db(app, move |conn| {
        let card = store::binding_for_group(conn, group_id)?.and_then(|b| b.status_message_id);
        store::set_status_card(conn, group_id, None, None)?;
        Ok(card)
    })
    .await?;
    let summary = crate::api::butler_group::stop_butler_group_replies(app.clone(), group_id).await?;
    if let Some(message) = status {
        if let Err(error) = dismiss_status_card(app, config, &message, "已停止", "进行中的回复已停止").await {
            warn!(group_id, %error, "failed to update Feishu status card after stopping");
        }
    }
    Ok(if summary.errors.is_empty() {
        format!("已停止 {} 个进行中的回复。", summary.stopped)
    } else {
        format!("有回复没能停止：{}", summary.errors.join("；"))
    })
}

// ── 出站同步 ────────────────────────────────────────────────────────

#[derive(Default)]
struct Slot {
    running: bool,
    dirty: bool,
    timer: bool,
    busy_since: Option<Instant>,
    failures: HashMap<i64, u32>,
}

static SLOTS: LazyLock<Mutex<HashMap<i64, Slot>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// 同步任务异常退出（panic）时释放占位，下一次变化还能重新启动。
struct Running {
    group_id: i64,
    armed: bool,
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.armed {
            if let Some(slot) = lock(&SLOTS).get_mut(&self.group_id) {
                slot.running = false;
            }
        }
    }
}

/// 群里有变化：唤醒这个群的飞书同步任务（每个群同时只有一个任务，期间的变化合并处理）。
pub(crate) fn group_changed(app: &AppHandle, group_id: i64) {
    if !cfg!(desktop) {
        return;
    }
    {
        let mut slots = lock(&SLOTS);
        let slot = slots.entry(group_id).or_default();
        slot.dirty = true;
        if slot.running {
            return;
        }
        slot.running = true;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut guard = Running { group_id, armed: true };
        loop {
            {
                let mut slots = lock(&SLOTS);
                let slot = slots.entry(group_id).or_default();
                if !slot.dirty {
                    // 在同一把锁里判断并让出，避免期间到来的唤醒被吞掉。
                    slot.running = false;
                    guard.armed = false;
                    break;
                }
                slot.dirty = false;
            }
            if let Err(error) = flush(&app, group_id).await {
                warn!(group_id, %error, "Feishu group mirror failed; will retry");
                mutate_status(&app, |status| {
                    status.last_error = Some(format!("飞书群同步失败（管家群 #{group_id}）：{error}"));
                })
                .await;
                wake_later(&app, group_id, RETRY_DELAY);
            }
        }
    });
}

fn wake_later(app: &AppHandle, group_id: i64, delay: Duration) {
    {
        let mut slots = lock(&SLOTS);
        let slot = slots.entry(group_id).or_default();
        if slot.timer {
            return;
        }
        slot.timer = true;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(delay).await;
        if let Some(slot) = lock(&SLOTS).get_mut(&group_id) {
            slot.timer = false;
        }
        group_changed(&app, group_id);
    });
}

/// 飞书重新连上时补发所有已对接群的积压。
pub(crate) fn flush_all(app: &AppHandle) {
    if !cfg!(desktop) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        match db(&app, |conn| store::bound_groups(conn)).await {
            Ok(groups) => {
                let config = load_runtime_config(&app).await;
                for id in groups {
                    group_changed(&app, id);
                    if let Ok(config) = &config { menu::schedule_setup(&app, config, id); }
                }
            }
            Err(error) => warn!(%error, "failed to list Feishu-bound groups"),
        }
    });
}

/// Cancelled with the connection. Quiet groups also need fresh action cards before Feishu's 14-day expiry.
pub(super) async fn maintain_menus(app: &AppHandle, config: &FeishuRuntimeConfig) {
    loop {
        tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
        match db(app, |conn| store::bound_groups(conn)).await {
            Ok(groups) => {
                for group in groups { menu::schedule_setup(app, config, group); }
            }
            Err(error) => warn!(%error, "failed to check bound Feishu group menus"),
        }
    }
}

async fn flush(app: &AppHandle, group_id: i64) -> Result<(), String> {
    let Some(binding) = db(app, move |conn| store::binding_for_group(conn, group_id)).await? else {
        if let Some(slot) = lock(&SLOTS).get_mut(&group_id) {
            slot.failures.clear();
            slot.busy_since = None;
        }
        return Ok(());
    };
    let config = load_runtime_config(app).await?;
    if !config.enabled || !config.butler_enabled {
        // 断开期间的消息等重新连上后由 flush_all 补发。
        return Ok(());
    }
    let chat_id = binding.chat_id.clone();
    let after = binding.mirrored_through;
    let skipped = db(app, move |conn| store::skip_backlog(conn, group_id, after, BACKLOG_KEEP)).await?;
    if skipped > 0 {
        let text = format!("· AIPP 未连接期间，群里还有 {skipped} 条较早的消息没有同步，请在 AIPP 桌面端查看。");
        say(app, &config, &chat_id, None, &text).await?;
    }
    loop {
        let batch = db(app, move |conn| {
            let Some(binding) = store::binding_for_group(conn, group_id)? else { return Ok(Vec::new()) };
            store::pending_messages(conn, group_id, binding.mirrored_through, 10)
        })
        .await?;
        if batch.is_empty() {
            break;
        }
        for (row, message) in batch {
            if let Err(error) = deliver(app, &config, &chat_id, &message).await {
                let attempts = {
                    let mut slots = lock(&SLOTS);
                    let count = slots.entry(group_id).or_default().failures.entry(row).or_default();
                    *count += 1;
                    *count
                };
                if attempts < MAX_ATTEMPTS {
                    return Err(format!("群消息 #{} 同步失败（第 {attempts} 次）：{error}", message.seq));
                }
                warn!(group_id, seq = message.seq, %error, "skipping group message after repeated Feishu failures");
                mutate_status(app, |status| {
                    status.last_error = Some(format!("管家群 #{group_id} 的消息 #{} 连续 {attempts} 次没能发到飞书，已跳过：{error}", message.seq));
                })
                .await;
            }
            if let Some(slot) = lock(&SLOTS).get_mut(&group_id) {
                slot.failures.remove(&row);
            }
            db(app, move |conn| store::advance(conn, group_id, row)).await?;
        }
    }
    refresh_status(app, &config, group_id).await?;
    if let Err(error) = menu::refresh_members(app, &config, group_id).await {
        warn!(group_id, %error, "failed to update the Feishu group menu roster");
    }
    Ok(())
}

async fn deliver(app: &AppHandle, config: &FeishuRuntimeConfig, chat_id: &str, message: &Message) -> Result<(), String> {
    let (group_id, seq) = (message.group_id, message.seq);
    let uuid = format!("aipp-g{group_id}-{seq}");
    if message.kind != "message" {
        let prefix = if message.kind == "error" { "⚠️ " } else { "· " };
        let payload = with_uuid(build_feishu_text_payload(&format!("{prefix}{}", message.body)), &uuid);
        let id = send_payload(app, config, chat_id, None, payload).await?;
        return db(app, move |conn| store::record_message(conn, &id, group_id, seq, "outbound")).await;
    }
    let from_user = message.from_user();
    if from_user && message.request_key.as_deref().is_some_and(|key| key.starts_with(mentions::FORM_PREFIX)) {
        let echo = format!("群内提问：{}", message.body);
        let payload = with_uuid(build_feishu_text_payload(&echo), &uuid);
        let id = send_payload(app, config, chat_id, None, payload).await?;
        return db(app, move |conn| store::record_message(conn, &id, group_id, seq, "outbound")).await;
    }
    if from_user && message.request_key.as_deref().is_some_and(|key| key.starts_with(INBOUND_KEY_PREFIX)) {
        return Ok(());
    }
    let parts = split_group_text_for_feishu(&message.body_with_files());
    if parts.is_empty() {
        return Ok(());
    }
    let reply_seq = message.reply_to;
    let (parent, round) = db(app, move |conn| {
        let parent = match reply_seq {
            Some(quoted) => store::external_for_seq(conn, group_id, quoted)?,
            None => None,
        };
        Ok((parent, store::discussion_round(conn, group_id, seq)?))
    })
    .await?;
    for (index, part) in parts.iter().enumerate() {
        let (card, fallback) = if from_user {
            (desktop_user_card(part, index == 0), format!("你在桌面说：\n{part}"))
        } else {
            (
                member_card(&message.sender_name, member_template(message.sender_assistant), round, part,
                    (index + 1 == parts.len()).then_some(group_id)),
                format!("{}：\n{part}", message.sender_name),
            )
        };
        let reply = if index == 0 { parent.as_deref() } else { None };
        let id = send_card(app, config, chat_id, reply, card, &fallback, &format!("{uuid}-{index}")).await?;
        db(app, move |conn| store::record_message(conn, &id, group_id, seq, "outbound")).await?;
    }
    Ok(())
}

async fn refresh_status(app: &AppHandle, config: &FeishuRuntimeConfig, group_id: i64) -> Result<(), String> {
    let Some((binding, activity)) = db(app, move |conn| {
        Ok(match store::binding_for_group(conn, group_id)? {
            Some(binding) => Some((binding, store::activity(conn, group_id)?)),
            None => None,
        })
    })
    .await?
    else {
        return Ok(());
    };
    let busy = activity.busy();
    let since = {
        let mut slots = lock(&SLOTS);
        let slot = slots.entry(group_id).or_default();
        if busy {
            Some(*slot.busy_since.get_or_insert_with(Instant::now))
        } else {
            slot.busy_since = None;
            None
        }
    };
    let signature = activity.signature();
    match (binding.status_message_id.as_deref(), since) {
        (Some(message), Some(_)) => {
            if binding.status_state.as_deref() != Some(signature.as_str()) {
                if let Err(error) = patch_card(app, config, message, &status_card(&activity, group_id)).await {
                    warn!(group_id, %error, "failed to update Feishu status card");
                }
                db(app, move |conn| store::set_status_card(conn, group_id, binding.status_message_id.as_deref(), Some(&signature))).await?;
            }
        }
        (Some(message), None) => {
            // 无论更新成功与否都收起记录，否则下一轮会在一张旧卡片上继续更新。
            db(app, move |conn| store::set_status_card(conn, group_id, None, None)).await?;
            if let Err(error) = dismiss_status_card(app, config, message, "已结束", "本轮回复已结束").await {
                warn!(group_id, %error, "failed to close Feishu status card");
            }
        }
        (None, Some(since)) => {
            let waited = since.elapsed();
            if activity.crowded() || waited >= STATUS_DELAY {
                let card = status_card(&activity, group_id);
                let uuid = format!("aipp-status-{group_id}-{}", chrono::Utc::now().timestamp_millis());
                let id = send_payload(app, config, &binding.chat_id, None, with_uuid(build_feishu_interactive_payload(&card), &uuid)).await?;
                db(app, move |conn| store::set_status_card(conn, group_id, Some(&id), Some(&signature))).await?;
            } else {
                wake_later(app, group_id, STATUS_DELAY - waited);
            }
        }
        (None, None) => {}
    }
    Ok(())
}

// ── 审批与提问卡片的去向 ─────────────────────────────────────────────

/// 交互卡片（提问、审批）发到哪里。群成员会话：所在群已对接飞书时发到那个群，并标明是哪位成员在问；
/// 未对接时不发飞书。其他会话沿用最近一次飞书链路。
pub(super) struct InteractionTarget {
    pub target: ChannelLinkTarget,
    pub speaker: Option<(String, i64)>,
    /// 写入 `external_channel_message_link` 时绑定的会话 ID（受托成员借用主会话发审批卡时仍绑主会话，不污染成员自身）。
    pub link_conversation_id: i64,
}

pub(super) fn interaction_target(app: &AppHandle, conversation_id: i64) -> Result<Option<InteractionTarget>, String> {
    if cfg!(desktop) {
        let member = ConversationDatabase::new(app)
            .and_then(|db| db.get_connection())
            .map_err(|e| e.to_string())
            .and_then(|conn| store::member_chat(&conn, conversation_id).map_err(|e| format!("{e:#}")))?;
        if let Some(member) = member {
            return Ok(member.chat_id.map(|chat| InteractionTarget {
                target: ChannelLinkTarget { reply_to_message_id: None, external_chat_id: Some(chat), external_user_id: None },
                speaker: Some((member.name, member.assistant_id)),
                link_conversation_id: conversation_id,
            }));
        }
    }
    Ok(find_latest_feishu_target(app, conversation_id)?.map(|target| InteractionTarget {
        target,
        speaker: None,
        link_conversation_id: conversation_id,
    }))
}

/// 权限审批卡片的去向：除群成员与主会话自身外，若受托的联系人或独立任务正在执行飞书来源的工作链，
/// 借用其所属总管家主会话的飞书目标发送审批卡片（标明执行成员名），让用户无需切回桌面即可审批。
pub(super) fn permission_interaction_target(
    app: &AppHandle,
    conversation_id: i64,
) -> Result<Option<InteractionTarget>, String> {
    if let Some(direct) = interaction_target(app, conversation_id)? {
        return Ok(Some(direct));
    }
    if !cfg!(desktop) {
        return Ok(None);
    }
    let parent = ConversationDatabase::new(app)
        .and_then(|db| db.get_connection())
        .map_err(|e| e.to_string())
        .and_then(|conn| {
            crate::db::butler_peer::feishu_delegation_parent(&conn, conversation_id)
                .map_err(|e| e.to_string())
        })?;
    let Some((main_id, assistant_id)) = parent else {
        return Ok(None);
    };
    let Some(target) = find_latest_feishu_target(app, main_id)? else {
        return Ok(None);
    };
    let speaker = assistant_id.map(|id| {
        let name = crate::db::assistant_db::AssistantDatabase::new(app)
            .ok()
            .and_then(|db| db.get_assistant(id).ok())
            .map(|a| a.name)
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "助手".to_string());
        (name, id)
    });
    Ok(Some(InteractionTarget { target, speaker, link_conversation_id: main_id }))
}

/// 权限文本回复记录外部链接时使用的会话 ID：受托成员/任务归属到总管家主会话，避免给成员自身种下飞书目标。
pub(super) fn permission_link_conversation_id(app: &AppHandle, conversation_id: i64) -> i64 {
    if !cfg!(desktop) {
        return conversation_id;
    }
    ConversationDatabase::new(app)
        .and_then(|db| db.get_connection())
        .ok()
        .and_then(|conn| crate::db::butler_peer::feishu_delegation_parent(&conn, conversation_id).ok().flatten())
        .map(|(main_id, _)| main_id)
        .unwrap_or(conversation_id)
}

/// 给交互卡片加上成员标题栏。
pub(super) fn with_speaker(mut card: Value, speaker: Option<&(String, i64)>) -> Value {
    if let Some((name, assistant)) = speaker {
        card["header"] = header(name, member_template(Some(*assistant)));
    }
    card
}

// ── 桌面命令 ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct GroupFeishuState {
    pub bound: bool,
    /// 不能同步到飞书的原因（未启用飞书接入或没有允许的用户）。
    pub unavailable: Option<String>,
    pub authorization: Option<PermissionTicket>,
}

fn unavailable(config: &FeishuRuntimeConfig) -> Option<String> {
    if (!config.enabled && !config.pairing_only) || !config.butler_enabled {
        Some("飞书接入未启用：在「管家设置 → 飞书接入」中连接机器人后才能同步。".into())
    } else if config.allowed_open_ids.is_empty() {
        Some("请先在「管家设置 → 飞书接入」确认私聊账号，再同步这个群。".into())
    } else {
        None
    }
}

async fn state(app: &AppHandle, group_id: i64) -> Result<GroupFeishuState, String> {
    let config = load_runtime_config(app).await?;
    let bound = db(app, move |conn| store::binding_for_group(conn, group_id)).await?.is_some();
    Ok(GroupFeishuState { bound, unavailable: unavailable(&config), authorization: None })
}

#[tauri::command]
pub async fn get_butler_group_feishu(app_handle: AppHandle, group_id: i64) -> Result<GroupFeishuState, String> {
    state(&app_handle, group_id).await
}

/// 桌面“同步到飞书”：机器人建一个同名飞书群并拉入允许的用户，然后对接。需要建群权限。
#[tauri::command]
pub async fn sync_butler_group_to_feishu(app_handle: AppHandle, group_id: i64, expected_app: Option<String>) -> Result<GroupFeishuState, String> {
    let app = &app_handle;
    let config = load_runtime_config(app).await?;
    if expected_app.as_deref().is_some_and(|app_id| config.app_id != app_id) {
        return Err("飞书机器人已更换，请重新开始同步。".into());
    }
    if let Some(reason) = unavailable(&config) {
        return Err(reason);
    }
    if db(app, move |conn| store::binding_for_group(conn, group_id)).await?.is_some() {
        return state(app, group_id).await;
    }
    if let Some(ticket) = permission_ticket(app, &config, GroupAccess::CreateChat).await? {
        return Ok(GroupFeishuState { bound: false, unavailable: None, authorization: Some(ticket) });
    }
    let name = db(app, move |conn| Ok(group::get(conn, group_id)?.name)).await?;
    let mut users = config.allowed_open_ids.iter().cloned().collect::<Vec<_>>();
    users.sort();
    users.truncate(50);
    let mut body = json!({ "name": name, "user_id_list": users });
    if users.len() == 1 {
        body["owner_id"] = json!(users[0]);
    }
    let token = fetch_tenant_access_token(app, &config).await?;
    let url = format!(
        "{}/open-apis/im/v1/chats?user_id_type=open_id&set_bot_manager=true&uuid=aipp-group-{group_id}",
        config.base_url.trim_end_matches('/')
    );
    let response: Value = feishu_http_client(app)
        .post(url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .header(CONTENT_TYPE, "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("创建飞书群失败：{e}"))?
        .json()
        .await
        .map_err(|e| format!("解析飞书建群结果失败：{e}"))?;
    if response["code"].as_i64() != Some(0) {
        return Err(format!(
            "创建飞书群失败(code={}): {}",
            response["code"],
            response["msg"].as_str().unwrap_or("")
        ));
    }
    let chat_id = response["data"]["chat_id"].as_str().filter(|id| !id.is_empty()).ok_or("飞书建群成功但没有返回群标识")?.to_string();
    let bound_by = users.first().cloned().unwrap_or_else(|| "aipp-desktop".into());
    bind_chat(app, &config, &chat_id, group_id, &bound_by, None).await?;
    state(app, group_id).await
}

#[tauri::command]
pub async fn unbind_butler_group_feishu(app_handle: AppHandle, group_id: i64) -> Result<GroupFeishuState, String> {
    let app = &app_handle;
    let config = load_runtime_config(app).await?;
    let chat = db(app, move |conn| store::binding_for_group(conn, group_id)).await?.map(|b| b.chat_id);
    let reply = unbind(app, &config, group_id).await?;
    if let Some(chat) = chat {
        if config.enabled && config.butler_enabled {
            if let Err(error) = say(app, &config, &chat, None, &format!("AIPP 桌面端{reply}")).await {
                warn!(group_id, %error, "failed to tell the Feishu group about unbinding");
            }
        }
    }
    state(app, group_id).await
}

#[cfg(test)]
#[path = "group_tests.rs"]
mod tests;
