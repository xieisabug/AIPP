//! Native chat menus can only open links. Each item opens a bot card in the bound
//! chat; callbacks still carry the Feishu operator and the actual chat identity.
use super::*;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Weak};
use tokio::sync::Mutex as AsyncMutex;

const TITLE: &str = "AIPP 群操作";
const FALLBACK: &str = "发送 /members 查看群成员，/reset 重置上下文，/actions 检查或启用群菜单。";
type MenuLock = AsyncMutex<()>;
static LOCKS: LazyLock<Mutex<HashMap<i64, Weak<MenuLock>>>> = LazyLock::new(Default::default);

pub(super) fn group_lock(group: i64) -> Arc<MenuLock> {
    let mut locks = lock(&LOCKS);
    locks.retain(|_, item| item.strong_count() > 0);
    if let Some(existing) = locks.get(&group).and_then(Weak::upgrade) { return existing; }
    let new = Arc::new(MenuLock::new(()));
    locks.insert(group, Arc::downgrade(&new));
    new
}

#[derive(Clone, Serialize, Deserialize)]
struct Anchor { id: String, url: String }

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    menu_id: Option<String>,
    previous_links: Option<[String; 2]>,
    members: Option<Anchor>,
    reset: Option<Anchor>,
    roster: Vec<String>,
    last_error: Option<String>,
    // Card JSON 2.0 accepts updates and interactions for 14 days after sending.
    issued_at: i64,
}

const RENEW_AFTER: i64 = 13 * 24 * 3600;

fn renewal_due(state: &State, now: i64) -> bool {
    state.issued_at != 0 && now.saturating_sub(state.issued_at) >= RENEW_AFTER
}

pub(super) struct Menu {
    app_id: String,
    generation: String,
    state: State,
}

pub(super) fn for_group(conn: &Connection, group: i64) -> anyhow::Result<Option<Menu>> {
    let row = conn.query_row(
        "SELECT m.app_id,m.generation,m.state FROM feishu_group_menu m
         JOIN feishu_group_binding b ON b.chat_id=m.chat_id WHERE b.group_id=?1", [group],
        |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)),
    ).optional()?;
    row.map(|(app_id, generation, raw)| Ok(Menu { app_id, generation, state: serde_json::from_str(&raw)? })).transpose()
}

fn load(conn: &Connection, chat: &str, group: i64, app_id: &str) -> anyhow::Result<Menu> {
    anyhow::ensure!(store::binding_for_chat(conn, chat)?.is_some_and(|b| b.group_id == group), "群绑定已变更");
    conn.execute("INSERT OR IGNORE INTO feishu_group_menu(chat_id,app_id,generation) VALUES(?1,?2,?3)",
        params![chat, app_id, uuid::Uuid::new_v4().to_string()])?;
    let menu = for_group(conn, group)?.ok_or_else(|| anyhow::anyhow!("群绑定已变更"))?;
    anyhow::ensure!(menu.app_id == app_id, "机器人已更换，请重新对接群聊");
    Ok(menu)
}

async fn save(app: &AppHandle, menu: &Menu) -> Result<(), String> {
    let generation = menu.generation.clone();
    let raw = serde_json::to_string(&menu.state).map_err(|e| e.to_string())?;
    db(app, move |conn| {
        let rows = conn.execute("UPDATE feishu_group_menu SET state=?2 WHERE generation=?1", params![generation, raw])?;
        anyhow::ensure!(rows == 1, "群绑定已变更");
        Ok(())
    }).await
}

fn members_card(group: i64, roster: &[String]) -> Value {
    system_card("群成员", "blue", vec![
        json!({"tag":"div","text":{"tag":"plain_text","content":roster.join("、")}}),
        mentions::open_button(group),
    ])
}

fn reset_card(group: i64, generation: &str) -> Value {
    system_card("重置成员上下文", "grey", vec![
        markdown("所有助手将从新的上下文开始，群消息和群记忆会保留。"),
        button("重置成员上下文…", "default", json!({CARD_ACTION_KEY:"menu_reset","group_id":group,"generation":generation,"op":"open"})),
    ])
}

fn message_link(receipt: &SendMessageData, base_url: &str, chat: &str) -> Result<String, String> {
    if let Some(link) = receipt.message_app_link.as_ref().filter(|s| s.starts_with("https://")) {
        return Ok(link.clone());
    }
    let position = receipt.message_position.as_ref().and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse::<u64>().ok()))
        .ok_or("飞书未返回卡片的消息链接或位置，无法创建群菜单")?;
    let domain = if base_url.contains("larksuite.com") { "applink.larksuite.com" } else { "applink.feishu.cn" };
    let mut url = reqwest::Url::parse(&format!("https://{domain}/client/chat/open")).map_err(|e| e.to_string())?;
    url.query_pairs_mut().append_pair("openChatId", chat).append_pair("position", &position.to_string());
    Ok(url.into())
}

async fn send_anchor(app: &AppHandle, config: &FeishuRuntimeConfig, chat: &str, card: Value, id: &str) -> Result<Anchor, String> {
    let token = fetch_tenant_access_token(app, config).await?;
    let receipt = super::super::api::send_message_receipt(&feishu_http_client(app), config, &token, "chat_id", chat,
        with_uuid(build_feishu_interactive_payload(&card), id)).await?;
    // Persist the sent message ID even when the send response omits its link. A later retry can read this card.
    let url = message_link(&receipt, &config.base_url, chat).unwrap_or_default();
    Ok(Anchor { id: receipt.message_id, url })
}

async fn resolve_anchor(app: &AppHandle, config: &FeishuRuntimeConfig, chat: &str, anchor: &mut Anchor) -> Result<(), String> {
    if !anchor.url.is_empty() { return Ok(()); }
    let token = fetch_tenant_access_token(app, config).await?;
    let endpoint = format!("{}/open-apis/im/v1/messages/{}", config.base_url.trim_end_matches('/'), anchor.id);
    let response: Value = feishu_http_client(app).get(endpoint).bearer_auth(token)
        .send().await.map_err(|e| e.to_string())?.json().await.map_err(|e| e.to_string())?;
    let original = response.pointer("/data/items/0").ok_or_else(|| format!("飞书没有返回卡片定位信息（{}）：{}", response["code"], response["msg"]))?;
    let full: SendMessageData = serde_json::from_value(original.clone()).map_err(|e| e.to_string())?;
    anchor.url = message_link(&full, &config.base_url, chat)?;
    Ok(())
}

fn menu_payload(members: &str, reset: &str) -> Value {
    let child = |name: &str, url: &str| json!({"chat_menu_item":{
        "name":name,"action_type":"REDIRECT_LINK","redirect_link":{"common_url":url}
    }});
    json!({"menu_tree":{"chat_menu_top_levels":[{
        "chat_menu_item":{"name":TITLE,"action_type":"NONE"},
        "children":[child("查看群成员",members),child("重置成员上下文",reset)]
    }]}})
}

// Match both of our unique message links. Another app or the group owner can use the same menu name.
fn owned_id<'a>(items: &'a [Value], state: &State) -> Option<&'a str> {
    let (members, reset) = (state.members.as_ref()?, state.reset.as_ref()?);
    if members.url.is_empty() || reset.url.is_empty() { return None; }
    items.iter().filter(|item| state.menu_id.as_deref().is_none_or(|id| item["chat_menu_top_level_id"].as_str() == Some(id)))
    .find(|item| item["children"].as_array().is_some_and(|children| {
        let has = |url: &str| children.iter().any(|c| c.pointer("/chat_menu_item/redirect_link/common_url").and_then(Value::as_str) == Some(url));
        children.len() == 2 && has(&members.url) && has(&reset.url)
    }))?.get("chat_menu_top_level_id")?.as_str()
}

// Keep the top-level item and its position during renewal. A retry may find one child already patched.
fn renewal_children<'a>(items: &'a [Value], state: &State) -> Option<[&'a Value; 2]> {
    let previous = state.previous_links.as_ref()?;
    let id = state.menu_id.as_deref()?;
    let item = items.iter().find(|item| item["chat_menu_top_level_id"].as_str() == Some(id))?;
    let children = item["children"].as_array()?;
    if children.len() != 2 { return None; }
    let child = |old: &str, anchor: Option<&Anchor>| children.iter().find(|c| {
        c.pointer("/chat_menu_item/redirect_link/common_url").and_then(Value::as_str)
            .is_some_and(|url| url == old || anchor.is_some_and(|a| a.url == url))
    });
    Some([child(&previous[0], state.members.as_ref())?, child(&previous[1], state.reset.as_ref())?])
}

async fn menu_request(app: &AppHandle, config: &FeishuRuntimeConfig, chat: &str, method: reqwest::Method, payload: Option<Value>) -> Result<Vec<Value>, String> {
    let body = chat_request(app, config, chat, "menu_tree", method, payload).await?;
    let tree = body.pointer("/data/menu_tree").ok_or("飞书未返回群菜单数据")?;
    match tree.get("chat_menu_top_levels") {
        Some(Value::Array(items)) => Ok(items.clone()),
        None | Some(Value::Null) => Ok(Vec::new()),
        _ => Err("飞书返回的群菜单格式无效".into()),
    }
}

async fn chat_request(app: &AppHandle, config: &FeishuRuntimeConfig, chat: &str, path: &str, method: reqwest::Method, payload: Option<Value>) -> Result<Value, String> {
    let token = fetch_tenant_access_token(app, config).await?;
    let url = format!("{}/open-apis/im/v1/chats/{chat}/{path}", config.base_url.trim_end_matches('/'));
    let mut request = feishu_http_client(app).request(method, url).bearer_auth(token);
    if let Some(payload) = payload { request = request.json(&payload); }
    let body: Value = request.send().await.map_err(|e| e.to_string())?.json().await.map_err(|e| e.to_string())?;
    if body["code"].as_i64() != Some(0) {
        return Err(format!("飞书群菜单操作失败（{}）：{}", body["code"], body["msg"]));
    }
    Ok(body)
}

async fn install(app: &AppHandle, config: &FeishuRuntimeConfig, chat: &str, group: i64, menu: &mut Menu) -> Result<(), String> {
    use reqwest::Method;
    let missing = super::super::group_permissions::missing_permissions(app, config, GroupAccess::Menu).await?;
    if !missing.is_empty() { return Err("应用缺少群菜单权限。".into()); }
    let items = menu_request(app, config, chat, Method::GET, None).await?;
    let now = chrono::Utc::now().timestamp();
    if renewal_due(&menu.state, now) {
        let prior = renewal_children(&items, &menu.state).map(|children| children.map(|child|
            child["chat_menu_item"]["redirect_link"]["common_url"].as_str().unwrap().to_owned()));
        menu.state.previous_links = prior.or_else(|| {
            owned_id(&items, &menu.state)?;
            Some([menu.state.members.as_ref()?.url.clone(), menu.state.reset.as_ref()?.url.clone()])
        });
        menu.state.members = None;
        menu.state.reset = None;
        menu.state.issued_at = 0;
        save(app, menu).await?;
    }
    if let Some(id) = owned_id(&items, &menu.state) {
        if menu.state.menu_id.is_none() || menu.state.previous_links.is_some() {
            menu.state.menu_id = Some(id.to_owned());
            menu.state.previous_links = None;
            save(app, menu).await?;
        }
        return Ok(());
    }
    let renewing = renewal_children(&items, &menu.state);
    if renewing.is_none() && items.len() >= 3 { return Err("飞书群的三个一级菜单已满，请腾出一个位置后发送 /actions。".into()); }
    if menu.state.members.is_none() {
        if menu.state.issued_at == 0 {
            menu.state.issued_at = now;
            save(app, menu).await?;
        }
        let roster = db(app, move |conn| Ok(room_summary(conn, group)?.1)).await?;
        let anchor = send_anchor(app, config, chat, members_card(group, &roster), &anchor_uuid(menu, "members")).await?;
        menu.state.members = Some(anchor);
        menu.state.roster = roster;
        save(app, menu).await?;
    }
    if menu.state.reset.is_none() {
        let anchor = send_anchor(app, config, chat, reset_card(group, &menu.generation), &anchor_uuid(menu, "reset")).await?;
        menu.state.reset = Some(anchor);
        save(app, menu).await?;
    }
    let (Some(members), Some(reset)) = (&mut menu.state.members, &mut menu.state.reset) else {
        return Err("群菜单卡片尚未创建".into());
    };
    resolve_anchor(app, config, chat, members).await?;
    resolve_anchor(app, config, chat, reset).await?;
    let payload = menu_payload(&members.url, &reset.url);
    if let Some(children) = renewing {
        let links = [members.url.clone(), reset.url.clone()];
        save(app, menu).await?;
        for (child, url) in children.into_iter().zip(links) {
            if child["chat_menu_item"]["redirect_link"]["common_url"].as_str() == Some(&url) { continue; }
            let id = child["chat_menu_second_level_id"].as_str().ok_or("飞书未返回子菜单标识")?;
            let update = json!({"update_fields":["REDIRECT_LINK"],"chat_menu_item":{"redirect_link":{"common_url":url}}});
            chat_request(app, config, chat, &format!("menu_items/{id}"), Method::PATCH, Some(update)).await?;
        }
        menu.state.previous_links = None;
        return save(app, menu).await;
    }
    menu.state.menu_id = None;
    menu.state.previous_links = None;
    save(app, menu).await?;
    let updated = menu_request(app, config, chat, Method::POST, Some(payload)).await?;
    let id = owned_id(&updated, &menu.state).ok_or("飞书未返回新增的群菜单")?;
    menu.state.menu_id = Some(id.to_owned());
    save(app, menu).await
}

fn anchor_uuid(menu: &Menu, kind: &str) -> String {
    let key = format!("{}/{}/{kind}", menu.generation, menu.state.issued_at);
    uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, key.as_bytes()).to_string()
}

async fn setup(app: &AppHandle, config: &FeishuRuntimeConfig, group: i64, explicit: bool) -> Result<(), String> {
    let mutex = group_lock(group);
    let _guard = mutex.lock().await;
    let app_id = config.app_id.clone();
    let Some((chat, mut menu)) = db(app, move |conn| {
        let Some(b) = store::binding_for_group(conn, group)? else { return Ok(None) };
        let menu = load(conn, &b.chat_id, group, &app_id)?;
        Ok(Some((b.chat_id, menu)))
    }).await? else { return Ok(()) };
    let result = install(app, config, &chat, group, &mut menu).await;
    let error = result.as_ref().err().cloned();
    if menu.state.last_error != error || explicit {
        if let Some(problem) = &error {
            say(app, config, &chat, None, &format!("群同步已启用。{problem} {FALLBACK}")).await?;
        } else if explicit || menu.state.last_error.is_some() {
            say(app, config, &chat, None, "「AIPP 群操作」菜单已就绪。").await?;
        }
        menu.state.last_error = error;
        save(app, &menu).await?;
    }
    result
}

pub(super) fn schedule_setup(app: &AppHandle, config: &FeishuRuntimeConfig, group: i64) {
    let (app, config) = (app.clone(), config.clone());
    tauri::async_runtime::spawn(async move {
        if let Err(error) = setup(&app, &config, group, false).await {
            warn!(group, %error, "could not install Feishu group menu");
        }
    });
}

pub(super) async fn setup_requested(app: &AppHandle, config: &FeishuRuntimeConfig, chat: &str, user: &str, group: i64) -> Result<(), String> {
    if let Some(ticket) = permission_ticket(app, config, GroupAccess::Menu).await? {
        super::super::api::send_text_message_to_open_id(app, config, user,
            &format!("启用群菜单需要飞书授权。完成后回原群发送 /actions。\n{}", ticket.url)).await?;
        say(app, config, chat, None, &format!("已私聊发送群菜单授权链接。{FALLBACK}")).await?;
        return Ok(());
    }
    setup(app, config, group, true).await
}

pub(super) async fn refresh_members(app: &AppHandle, config: &FeishuRuntimeConfig, group: i64) -> Result<(), String> {
    let mutex = group_lock(group);
    let _guard = mutex.lock().await;
    let app_id = config.app_id.clone();
    let update = db(app, move |conn| {
        let Some(menu) = for_group(conn, group)? else { return Ok(None) };
        if menu.app_id != app_id || menu.state.members.is_none() { return Ok(None); }
        if renewal_due(&menu.state, chrono::Utc::now().timestamp()) { return Ok(None); }
        let roster = room_summary(conn, group)?.1;
        Ok((roster != menu.state.roster).then_some((menu, roster)))
    }).await?;
    if let Some((mut menu, roster)) = update {
        let Some(anchor) = &menu.state.members else { return Ok(()) };
        patch_card(app, config, &anchor.id, &members_card(group, &roster)).await?;
        menu.state.roster = roster;
        save(app, &menu).await?;
    }
    Ok(())
}

pub(super) async fn remove(app: &AppHandle, config: &FeishuRuntimeConfig, chat: &str, menu: &Menu) -> Result<(), String> {
    if menu.app_id != config.app_id || (menu.state.reset.is_none() && menu.state.previous_links.is_none()) { return Ok(()); }
    let items = menu_request(app, config, chat, reqwest::Method::GET, None).await?;
    let id = owned_id(&items, &menu.state).or_else(|| {
        renewal_children(&items, &menu.state)?;
        menu.state.menu_id.as_deref()
    });
    if let Some(id) = id {
        menu_request(app, config, chat, reqwest::Method::DELETE, Some(json!({"chat_menu_top_level_ids":[id]}))).await?;
    }
    Ok(())
}

pub(super) async fn confirm_reset(app: &AppHandle, config: &FeishuRuntimeConfig, chat: &str, user: &str, group: i64, source: Option<&str>) -> Result<(), String> {
    let (chat_id, app_id) = (chat.to_owned(), config.app_id.clone());
    let (generation, name, ids) = db(app, move |conn| {
        let menu = load(conn, &chat_id, group, &app_id)?;
        let ids: Vec<_> = group::active_members(conn, group)?.iter().map(|m| m.conversation_id).collect();
        anyhow::ensure!(!ids.is_empty(), "群里没有成员");
        Ok((menu.generation, group::get(conn, group)?.name, ids))
    }).await?;
    if source.is_some_and(|s| s != generation) { return Err("群绑定已变更，请重新打开群菜单。".into()); }
    let ticket = uuid::Uuid::new_v4().to_string();
    let value = json!({CARD_ACTION_KEY:"menu_reset","op":"confirm","group_id":group,"generation":generation,"ticket":ticket});
    let mut cancel = value.clone();
    cancel["op"] = json!("cancel");
    let card = system_card(&format!("重置「{name}」的成员上下文？"), "orange", vec![
        markdown("将停止当前回复，所有助手从新的上下文开始。群消息和群记忆会保留。"),
        button("确认重置", "danger", value), button("取消", "default", cancel),
    ]);
    let response = mentions::request(app, config, "ephemeral/v1/send", json!({"chat_id":chat,"open_id":user,"msg_type":"interactive","card":card})).await?;
    let message = response.pointer("/data/message_id").and_then(Value::as_str).ok_or("飞书未返回确认卡标识")?.to_owned();
    lock(&PENDING).insert(ticket.clone(), Confirmation {
        app_id: config.app_id.clone(), chat: chat.into(), group, generation, user: user.into(), message: message.clone(),
        ids, expires: Instant::now() + Duration::from_secs(300),
    });
    let (app, config) = (app.clone(), config.clone());
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(300)).await;
        let expired = lock(&PENDING).remove(&ticket).is_some();
        if expired { mentions::cleanup(&app, &config, &message).await; }
    });
    Ok(())
}

struct Confirmation {
    app_id: String, chat: String, group: i64, generation: String, user: String, message: String,
    ids: Vec<i64>, expires: Instant,
}
static PENDING: LazyLock<Mutex<HashMap<String, Confirmation>>> = LazyLock::new(Default::default);

impl Confirmation {
    fn matches(&self, app_id: &str, chat: &str, group: i64, generation: &str, user: &str, message: &str) -> bool {
        self.app_id == app_id && self.chat == chat && self.group == group && self.generation == generation
            && self.user == user && self.message == message && self.expires > Instant::now()
    }
}

pub(super) async fn handle_reset(app: &AppHandle, config: &FeishuRuntimeConfig, event: &FeishuCardActionEvent, value: &Value) -> Result<(), String> {
    let user = &event.operator.open_id;
    if !cfg!(desktop) || !trusted(config, user) { return Ok(()); }
    let context = event.context.as_ref().ok_or("请在原飞书群打开群操作")?;
    let chat = context.open_chat_id.as_deref().ok_or("请在原飞书群打开群操作")?;
    if !config.allowed_chat_ids.is_empty() && !config.allowed_chat_ids.contains(chat) { return Ok(()); }
    let group = value["group_id"].as_i64().ok_or("缺少管家群标识")?;
    let generation = value["generation"].as_str().ok_or("请重新打开群菜单")?;
    let op = value["op"].as_str();
    if op == Some("open") { return confirm_reset(app, config, chat, user, group, Some(generation)).await; }
    let message = context.open_message_id.as_deref().ok_or("飞书未返回确认卡标识")?;
    let ticket = value["ticket"].as_str().ok_or("请重新打开确认卡")?;
    let pending = {
        let mut pending = lock(&PENDING);
        if !pending.get(ticket).is_some_and(|p| p.matches(&config.app_id, chat, group, generation, user, message)) {
            return Err("确认卡已失效，请重新打开群菜单。".into());
        }
        pending.remove(ticket).unwrap()
    };
    if op == Some("cancel") {
        mentions::cleanup(app, config, message).await;
        return Ok(());
    }
    if op != Some("confirm") { return Err("未知的群操作".into()); }
    let mutex = group_lock(group);
    let _guard = mutex.lock().await;
    let (chat_id, app_id, expected) = (chat.to_owned(), config.app_id.clone(), generation.to_owned());
    db(app, move |conn| {
        let menu = load(conn, &chat_id, group, &app_id)?;
        anyhow::ensure!(menu.generation == expected, "群绑定已变更，请重新打开群菜单");
        Ok(())
    }).await?;
    let result = crate::api::butler_group::reset_butler_group_context(app.clone(), group, pending.ids).await;
    mentions::cleanup(app, config, message).await;
    let summary = result?;
    if !summary.errors.is_empty() {
        return Err(format!("群成员上下文已重置，停止旧回复时出错：{}", summary.errors.join("；")));
    }
    Ok(())
}

#[cfg(test)]
#[path = "group_menu_tests.rs"]
mod tests;
