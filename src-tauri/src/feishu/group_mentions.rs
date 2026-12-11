//! Only the Feishu user who opened the ephemeral card can consume its next-message selection.
use super::*;

pub(super) const FORM_PREFIX: &str = "feishu-mention-form:";
const TTL: Duration = Duration::from_secs(300);
const ALL: &str = "all";

#[derive(Clone)]
pub(super) struct Panel {
    group_id: i64,
    message_id: String,
    selected: Vec<String>,
    expires: Instant,
}

type Key = (String, String, String); // app, chat, operator
static PANELS: LazyLock<Mutex<HashMap<Key, Panel>>> = LazyLock::new(Default::default);

fn key(config: &FeishuRuntimeConfig, chat: &str, user: &str) -> Key {
    (config.app_id.clone(), chat.to_owned(), user.to_owned())
}

pub(super) fn current(config: &FeishuRuntimeConfig, chat: &str, user: &str, group_id: i64) -> Option<Panel> {
    lock(&PANELS).get(&key(config, chat, user))
        .filter(|panel| panel.group_id == group_id && panel.expires > Instant::now()).cloned()
}

pub(super) fn open_button(group_id: i64) -> Value {
    button("@ 点名", "default", json!({ CARD_ACTION_KEY: "mention", "op": "open", "group_id": group_id }))
}

fn action(op: &str, group_id: i64) -> Value {
    json!({ CARD_ACTION_KEY: "mention", "op": op, "group_id": group_id })
}

fn card(group_id: i64, members: &[group::Member], selected: &[String]) -> Value {
    let mut choices = vec![(ALL.to_owned(), "所有人".to_owned())];
    choices.extend(members.iter().map(|m| (m.id.to_string(), m.name.clone())));
    let mut elements = Vec::new();
    for row in choices.chunks(3) {
        let columns: Vec<_> = row.iter().map(|(id, name)| {
            let mut value = action("toggle", group_id);
            value["target"] = json!(id);
            let kind = if selected.contains(id) { "primary" } else { "default" };
            json!({"tag":"column","width":"weighted","weight":1,"elements":[button(name, kind, value)]})
        }).collect();
        elements.push(json!({"tag":"column_set","columns":columns}));
    }
    if !selected.is_empty() {
        elements.push(markdown("请在下方飞书输入框发送消息，本次点名仅对下一条生效。"));
    }
    elements.push(button("取消点名", "default", action("cancel", group_id)));
    let options: Vec<_> = choices.iter().map(|(id, name)| json!({
        "text":{"tag":"plain_text","content":name},"value":id
    })).collect();
    let mut submit = button("发送", "primary", action("submit", group_id));
    submit["name"] = json!("send");
    submit["form_action_type"] = json!("submit");
    // Card 2.0 requires form at root. Fold its fields, including the submit button, together.
    elements.push(json!({"tag":"form","name":"mention_form","elements":[{
        "tag":"collapsible_panel","expanded":false,
        "header":{"title":{"tag":"plain_text","content":"在卡片内发送"}},
        "elements":[
            {"tag":"multi_select_static","name":"members","required":true,
             "placeholder":{"tag":"plain_text","content":"选择成员"},"options":options},
            {"tag":"input","name":"body","required":true,"input_type":"text",
             "placeholder":{"tag":"plain_text","content":"输入消息"}},
            submit
        ]
    }]}));
    system_card("点名群成员", "blue", elements)
}

pub(super) async fn request(app: &AppHandle, config: &FeishuRuntimeConfig, path: &str, payload: Value) -> Result<Value, String> {
    let token = fetch_tenant_access_token(app, config).await?;
    let url = format!("{}/open-apis/{path}", config.base_url.trim_end_matches('/'));
    let body: Value = feishu_http_client(app).post(url).bearer_auth(token).json(&payload)
        .send().await.map_err(|e| format!("飞书点名请求失败：{e}"))?
        .json().await.map_err(|e| format!("读取飞书点名响应失败：{e}"))?;
    let code = body["code"].as_i64();
    if code == Some(0) || (path == "ephemeral/v1/delete" && code == Some(18051)) {
        return Ok(body);
    }
    Err(format!("飞书点名接口 {path} 失败（{}）：{}", body["code"], body["msg"]))
}

async fn delete(app: &AppHandle, config: &FeishuRuntimeConfig, id: &str) -> Result<(), String> {
    request(app, config, "ephemeral/v1/delete", json!({"message_id":id})).await.map(|_| ())
}

pub(super) async fn cleanup(app: &AppHandle, config: &FeishuRuntimeConfig, message_id: &str) {
    if let Err(error) = delete(app, config, message_id).await {
        warn!(%error, "failed to delete closed Feishu mention panel; retrying");
        let (app, config, id) = (app.clone(), config.clone(), message_id.to_owned());
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(RETRY_DELAY).await;
            if let Err(error) = delete(&app, &config, &id).await {
                warn!(%error, "failed to remove expired Feishu mention panel");
            }
        });
    }
}

pub(super) async fn close(app: &AppHandle, config: &FeishuRuntimeConfig, chat: &str, user: &str, panel: &Panel) {
    let key = key(config, chat, user);
    let removed = {
        let mut panels = lock(&PANELS);
        if panels.get(&key).is_some_and(|p| p.message_id == panel.message_id) {
            panels.remove(&key)
        } else { None }
    };
    if let Some(panel) = removed { cleanup(app, config, &panel.message_id).await; }
}

pub(super) async fn clear_group(app: &AppHandle, config: &FeishuRuntimeConfig, chat: &str, group: i64) {
    let removed: Vec<_> = lock(&PANELS).extract_if(|(app_id, chat_id, _), p|
        app_id == &config.app_id && chat_id == chat && p.group_id == group).map(|(_, p)| p).collect();
    for panel in removed { cleanup(app, config, &panel.message_id).await; }
}

pub(super) async fn open(app: &AppHandle, config: &FeishuRuntimeConfig, chat: &str, user: &str, group_id: i64) -> Result<(), String> {
    let members = db(app, move |conn| group::active_members(conn, group_id)).await?;
    let body = request(app, config, "ephemeral/v1/send", json!({
        "chat_id":chat,"open_id":user,"msg_type":"interactive","card":card(group_id, &members, &[])
    })).await?;
    let message_id = body.pointer("/data/message_id").and_then(Value::as_str)
        .filter(|id| !id.is_empty()).ok_or("飞书未返回点名面板消息标识")?.to_owned();
    let key = key(config, chat, user);
    let panel = Panel { group_id, message_id: message_id.clone(), selected: vec![], expires: Instant::now() + TTL };
    let previous = lock(&PANELS).insert(key.clone(), panel);
    let (timer_app, timer_config) = (app.clone(), config.clone());
    tauri::async_runtime::spawn(async move {
        loop {
            let remaining = {
                let mut panels = lock(&PANELS);
                let Some(active) = panels.get(&key).filter(|p| p.message_id == message_id) else { return };
                let remaining = active.expires.saturating_duration_since(Instant::now());
                if remaining.is_zero() { panels.remove(&key); }
                remaining
            };
            if remaining.is_zero() { break; }
            tokio::time::sleep(remaining).await;
        }
        cleanup(&timer_app, &timer_config, &message_id).await;
    });
    if let Some(panel) = previous { cleanup(app, config, &panel.message_id).await; }
    Ok(())
}

fn prefix(selected: &[String], members: &[group::Member]) -> Result<String, String> {
    if selected.is_empty() { return Err("请选择至少一位群成员".into()); }
    let mut names = Vec::new();
    for id in selected {
        if id == ALL { continue; }
        let member = members.iter().find(|m| Some(m.id) == id.parse().ok()).ok_or("所选成员已不在群内，请重新点名")?;
        names.push(format!("@{}", member.name));
    }
    if selected.iter().any(|id| id == ALL) { return Ok("@所有人".into()); }
    Ok(names.join(" "))
}

fn toggle(selected: &mut Vec<String>, id: &str) {
    if let Some(at) = selected.iter().position(|item| item == id) {
        selected.remove(at);
    } else {
        if id == ALL { selected.clear(); } else { selected.retain(|item| item != ALL); }
        selected.push(id.to_string());
    }
}

pub(super) async fn native_body(app: &AppHandle, group_id: i64, body: String, reply: Option<i64>, panel: &Panel) -> Result<String, String> {
    if panel.selected.is_empty() { return Ok(body); }
    let (members, quoted_member) = db(app, move |conn| {
        let quoted = reply.map(|seq| group::message(conn, group_id, seq)).transpose()?;
        Ok((group::active_members(conn, group_id)?, quoted.is_some_and(|m| m.sender_member.is_some())))
    }).await?;
    route_body(&panel.selected, &members, body, quoted_member)
}

fn route_body(selected: &[String], members: &[group::Member], body: String, quoted_member: bool) -> Result<String, String> {
    if selected.is_empty() || quoted_member || !group::parse_mentions(&body, members).is_empty() { return Ok(body); }
    Ok(format!("{} {}", prefix(selected, members)?, body).trim_end().to_string())
}

impl Panel {
    pub(super) fn is_armed(&self) -> bool { !self.selected.is_empty() }
}

pub(super) async fn handle_action(app: &AppHandle, config: &FeishuRuntimeConfig, event: &FeishuCardActionEvent, value: &Value) -> Result<(), String> {
    let user = &event.operator.open_id;
    if !trusted(config, user) { return Ok(()); }
    let Some(ctx) = &event.context else { return Ok(()) };
    let Some(chat) = ctx.open_chat_id.as_deref() else { return Ok(()) };
    if !config.allowed_chat_ids.is_empty() && !config.allowed_chat_ids.contains(chat) { return Ok(()); }
    let Some(group_id) = value["group_id"].as_i64() else { return Ok(()) };
    let lookup = chat.to_string();
    let bound = db(app, move |conn| Ok(store::binding_for_chat(conn, &lookup)?.is_some_and(|b| b.group_id == group_id))).await?;
    if !bound { return Ok(()); }
    let op = value["op"].as_str().unwrap_or("");
    if op == "open" { return open(app, config, chat, user, group_id).await; }
    let Some(mut panel) = current(config, chat, user, group_id) else { return Ok(()) };
    if ctx.open_message_id.as_deref() != Some(&panel.message_id) { return Ok(()); }
    if op == "cancel" {
        close(app, config, chat, user, &panel).await;
        return Ok(());
    }
    let members = db(app, move |conn| group::active_members(conn, group_id)).await?;
    match op {
        "toggle" => {
            let target = value["target"].as_str().ok_or("缺少点名目标")?;
            prefix(&[target.to_string()], &members)?;
            panel.selected.retain(|id| id == ALL || members.iter().any(|m| Some(m.id) == id.parse().ok()));
            toggle(&mut panel.selected, target);
            let token = event.token.as_deref().filter(|t| !t.is_empty()).ok_or("飞书未提供点名面板更新凭证")?;
            request(app, config, "interactive/v1/card/update", json!({"token":token,"card":card(group_id, &members, &panel.selected)})).await?;
            if let Some(active) = lock(&PANELS).get_mut(&key(config, chat, user)).filter(|p| p.message_id == panel.message_id) {
                active.selected = panel.selected;
                active.expires = Instant::now() + TTL;
            }
        }
        "submit" => {
            let form = event.action.form_value.as_ref().ok_or("飞书点名表单为空")?;
            let body = form.get("body").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or("请填写消息")?;
            let chosen = form.get("members").and_then(Value::as_array).ok_or("请选择群成员")?
                .iter().map(|id| id.as_str().map(str::to_owned).ok_or("无效的点名目标")).collect::<Result<Vec<_>, _>>()?;
            let text = format!("{} {body}", prefix(&chosen, &members)?);
            let request_key = format!("{FORM_PREFIX}{}", panel.message_id);
            crate::api::butler_group::post_butler_group_message(app.clone(), group_id, request_key, text, None, None).await?;
            close(app, config, chat, user, &panel).await;
        }
        _ => return Err("未知的点名面板操作".into()),
    }
    Ok(())
}

#[cfg(test)]
#[path = "group_mentions_tests.rs"]
mod tests;
