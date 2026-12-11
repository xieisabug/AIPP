use serde::Serialize;
use serde_json::Value;
use tauri::AppHandle;

use super::api::{feishu_http_client, fetch_tenant_access_token};
use super::config::load_runtime_config;
use super::registration::{begin_device_flow, make_ticket};
use super::types::FeishuRuntimeConfig;

#[derive(Clone, Debug, Serialize)]
pub(crate) struct PermissionTicket {
    pub url: String,
    pub svg: String,
    pub app_id: String,
    pub missing: Vec<&'static str>,
}

#[derive(Clone, Copy)]
pub(super) enum GroupAccess {
    Mentions,
    Bind,
    CreateChat,
    Attachments,
    Menu,
}

fn missing_scopes(scopes: &[Value], access: GroupAccess) -> Vec<&'static str> {
    let granted = |names: &[&str]| scopes.iter().any(|s| {
        s["grant_status"].as_i64() == Some(1)
            && s["scope_type"].as_str() != Some("user")
            && s["scope_name"].as_str().is_some_and(|name| names.contains(&name))
    });
    let mut missing = Vec::new();
    if matches!(access, GroupAccess::Menu) {
        if !granted(&["im:chat", "im:chat:readonly", "im:chat.menu_tree:read"]) {
            missing.push("im:chat.menu_tree:read");
        }
        if !granted(&["im:chat", "im:chat.menu_tree:write_only"]) {
            missing.push("im:chat.menu_tree:write_only");
        }
        return missing;
    }
    if matches!(access, GroupAccess::Attachments) {
        if !granted(&["im:message.history:readonly", "im:message:readonly", "im:message"]) {
            missing.push("im:message.history:readonly");
        }
        return missing;
    }
    let reads_group = granted(&["im:message.group_msg", "im:message.group_msg:readonly", "im:message.group_msg.include_bot:read"]);
    if matches!(access, GroupAccess::Mentions) {
        if !reads_group && !granted(&["im:message.group_at_msg:readonly", "im:message.group_at_msg", "im:message.group_at_msg.include_bot:readonly"]) {
            missing.push("im:message.group_at_msg:readonly");
        }
    } else if !reads_group {
        missing.push("im:message.group_msg");
    }
    if matches!(access, GroupAccess::CreateChat) && !granted(&["im:chat:create", "im:chat"]) {
        missing.push("im:chat:create");
    }
    missing
}

// Check actual tenant grants on every binding attempt, including retries after QR confirmation.
pub(super) async fn missing_permissions(
    app: &AppHandle, config: &FeishuRuntimeConfig, access: GroupAccess,
) -> Result<Vec<&'static str>, String> {
    let token = fetch_tenant_access_token(app, config).await?;
    let platform = config.base_url.trim_end_matches('/');
    let url = format!("{platform}/open-apis/application/v6/scopes");
    let response: Value = feishu_http_client(app)
        .get(url)
        .bearer_auth(token)
        .send().await
        .map_err(|e| format!("查询飞书授权失败：{e}"))?
        .json().await
        .map_err(|e| format!("读取飞书授权结果失败：{e}"))?;
    if response["code"].as_i64() != Some(0) {
        return Err(format!("查询飞书授权失败（{}）：{}", response["code"], response["msg"]));
    }
    let scopes = response.pointer("/data/scopes").and_then(Value::as_array).ok_or("飞书未返回权限清单，请重新检查。")?;
    let mut missing = missing_scopes(scopes, access);
    // Include the optional menu in an already necessary binding grant. Menu permissions alone never block binding.
    if !missing.is_empty() && matches!(access, GroupAccess::Bind | GroupAccess::CreateChat) {
        missing.extend(missing_scopes(scopes, GroupAccess::Menu));
    }
    Ok(missing)
}

pub(super) async fn permission_ticket(
    app: &AppHandle, config: &FeishuRuntimeConfig, access: GroupAccess,
) -> Result<Option<PermissionTicket>, String> {
    let missing = missing_permissions(app, config, access).await?;
    if missing.is_empty() {
        return Ok(None);
    }
    let data = begin_device_flow(config.base_url.trim_end_matches('/')).await?;
    let ticket = make_ticket(&data, Some((&config.app_id, &missing)))?;
    Ok(Some(PermissionTicket { app_id: config.app_id.clone(), url: ticket.url, svg: ticket.svg, missing }))
}

#[tauri::command]
pub(crate) async fn check_feishu_mention_permission(app: AppHandle, app_id: String) -> Result<Option<PermissionTicket>, String> {
    let config = load_runtime_config(&app).await?;
    if config.app_id != app_id {
        return Err("飞书机器人已更换，请重新检查。".into());
    }
    permission_ticket(&app, &config, GroupAccess::Mentions).await
}

#[cfg(test)]
#[path = "group_permissions_tests.rs"]
mod tests;

#[tauri::command]
pub(crate) async fn check_feishu_attachment_permission(app: AppHandle, app_id: String) -> Result<Option<PermissionTicket>, String> {
    let config = load_runtime_config(&app).await?;
    if config.app_id != app_id {
        return Err("飞书机器人已更换，请重新检查。".into());
    }
    permission_ticket(&app, &config, GroupAccess::Attachments).await
}
