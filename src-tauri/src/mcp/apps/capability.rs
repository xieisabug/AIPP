//! 能力页（需求 306）：helper v2 目录、技能与助手绑定、能力在用统计。
//!
//! 能力包的助手授权沿用 `bundles::api::{get,set}_agent_plugin_assistant`，应用连接沿用
//! `get_app_assistant_access` + `update_assistant_mcp_config`；这里只补单独安装的技能。
use super::{oauth, AssistantAccess};
use rusqlite::{params, Connection};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;
use std::time::Duration;

pub const STORE_URL: &str = "https://aipp-helper.xiejingyang.com/api/v2";

static CLIENT: LazyLock<Result<reqwest::Client, String>> = LazyLock::new(oauth::http);

fn client() -> Result<&'static reqwest::Client, String> { CLIENT.as_ref().map_err(Clone::clone) }

fn sql<T>(result: rusqlite::Result<T>) -> Result<T, String> { result.map_err(|e| e.to_string()) }

fn base(segment: &str) -> Result<reqwest::Url, String> {
    let mut url = reqwest::Url::parse(STORE_URL).map_err(|e| e.to_string())?;
    url.path_segments_mut().map_err(|_| "能力目录地址无效")?.push(segment);
    url.query_pairs_mut().append_pair("lang", "zh-CN");
    // 与应用目录一致，首页和分页必须请求同一版本的本机应用目录。
    if cfg!(desktop) {
        url.query_pairs_mut().append_pair("local_mcp", "1").append_pair("mcp_query", "1").append_pair("mcp_instance", "1").append_pair("mcp_oauth_ext", "1").append_pair("mcp_ragflow", "1");
    }
    Ok(url)
}

pub(crate) fn home_url() -> Result<reqwest::Url, String> { base("home") }

pub(crate) fn page_url(tab: &str, category: Option<&str>, sort: Option<&str>, query: Option<&str>,
    cursor: Option<u32>, version: Option<&str>) -> Result<reqwest::Url, String> {
    if !matches!(tab, "apps" | "skills") { return Err(format!("未知的能力标签页：{tab}")); }
    if let Some(sort) = sort { if !matches!(sort, "recommended" | "newest") { return Err(format!("未知的排序方式：{sort}")); } }
    let mut url = base(tab)?;
    {
        let mut args = url.query_pairs_mut();
        if let Some(category) = category.filter(|c| !c.is_empty()) { args.append_pair("category", category); }
        if let Some(sort) = sort { args.append_pair("sort", sort); }
        if let Some(query) = query.map(str::trim).filter(|q| !q.is_empty()) { args.append_pair("q", query); }
        if let Some(cursor) = cursor { args.append_pair("cursor", &cursor.to_string()); }
        if let Some(version) = version.filter(|v| !v.is_empty()) { args.append_pair("version", version); }
    }
    Ok(url)
}

/// `{unchanged:true}` for 304, `{changed:true}` for 409 (catalog moved on while paging), else `{data,etag}`.
async fn fetch(url: reqwest::Url, etag: Option<String>, label: &str) -> Result<Value, String> {
    let mut request = client()?.get(url).timeout(Duration::from_secs(15));
    if let Some(tag) = etag.filter(|t| !t.is_empty()) { request = request.header(reqwest::header::IF_NONE_MATCH, tag); }
    let response = request.send().await.map_err(|e| format!("获取{label}失败：{}", e.without_url()))?;
    if response.status() == reqwest::StatusCode::NOT_MODIFIED { return Ok(serde_json::json!({"unchanged": true})); }
    if response.status() == reqwest::StatusCode::CONFLICT { return Ok(serde_json::json!({"changed": true})); }
    let tag = response.headers().get(reqwest::header::ETAG).and_then(|s| s.to_str().ok()).map(str::to_owned);
    let payload = oauth::json(response, label).await?;
    Ok(serde_json::json!({"data": payload, "etag": tag}))
}

#[tauri::command]
pub async fn fetch_store_home(etag: Option<String>) -> Result<Value, String> {
    fetch(home_url()?, etag, "能力页首页").await
}

#[tauri::command]
pub async fn fetch_store_page(tab: String, category: Option<String>, sort: Option<String>, query: Option<String>,
    cursor: Option<u32>, version: Option<String>, etag: Option<String>) -> Result<Value, String> {
    let url = page_url(&tab, category.as_deref(), sort.as_deref(), query.as_deref(), cursor, version.as_deref())?;
    fetch(url, etag, "能力目录").await
}

pub(crate) fn check_identifiers(identifiers: &[String]) -> Result<(), String> {
    if identifiers.is_empty() { return Err("没有要绑定的技能".into()); }
    let invalid = identifiers.iter().find(|id| {
        crate::skills::types::ScannedSkill::parse_identifier(id).is_none_or(|(_, path)| path.is_empty())
    });
    match invalid { Some(id) => Err(format!("技能标识无效：{id}")), None => Ok(()) }
}

fn assistants(conn: &Connection) -> Result<Vec<(i64, String)>, String> {
    let mut stmt = sql(conn.prepare("SELECT id,name FROM assistant ORDER BY name"))?;
    let rows = sql(stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))))?;
    sql(rows.collect())
}

pub(crate) fn missing_assistant(conn: &Connection, selected: &[i64]) -> Result<Option<i64>, String> {
    let known: HashSet<i64> = assistants(conn)?.into_iter().map(|(id, _)| id).collect();
    Ok(selected.iter().copied().find(|id| !known.contains(id)))
}

/// An assistant counts as bound only when every identifier is enabled for it (same rule as plugin packs).
pub(crate) fn read_skill_bindings(conn: &Connection, identifiers: &[String]) -> Result<Vec<AssistantAccess>, String> {
    let mut stmt = sql(conn.prepare("SELECT assistant_id,skill_identifier FROM assistant_skill_config WHERE is_enabled=1"))?;
    let rows = sql(stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))))?;
    let enabled: HashSet<(i64, String)> = sql(rows.collect())?;
    Ok(assistants(conn)?.into_iter().map(|(id, name)| {
        let enabled = identifiers.iter().all(|skill| enabled.contains(&(id, skill.clone())));
        AssistantAccess { id, name, enabled }
    }).collect())
}

fn enable_skill(conn: &Connection, assistant: i64, skill: &str) -> Result<(), String> {
    sql(conn.execute(
        "INSERT INTO assistant_skill_config(assistant_id,skill_identifier,is_enabled) VALUES(?1,?2,1)
         ON CONFLICT(assistant_id,skill_identifier) DO UPDATE SET is_enabled=1",
        params![assistant, skill],
    ))?;
    Ok(())
}

/// Adding skills from the assistant page only changes the selected assistant.
fn add_assistant_skills(conn: &Connection, assistant_id: i64, identifiers: &[String]) -> Result<(), String> {
    check_identifiers(identifiers)?;
    let tx = sql(conn.unchecked_transaction())?;
    if missing_assistant(&tx, &[assistant_id])?.is_some() {
        return Err(format!("助手 {assistant_id} 不存在"));
    }
    for skill in identifiers {
        enable_skill(&tx, assistant_id, skill)?;
    }
    sql(tx.commit())
}

#[tauri::command]
pub fn bind_assistant_skills(app_handle: tauri::AppHandle, assistant_id: i64, identifiers: Vec<String>) -> Result<(), String> {
    use crate::api::assistant_api::management;
    check_identifiers(&identifiers)?;
    let assistants = sql(crate::db::assistant_db::AssistantDatabase::new(&app_handle))?;
    management::editable(&assistants, assistant_id)?;
    let installed: HashSet<_> = crate::api::skill_api::create_scanner(&app_handle).scan_all()
        .into_iter().filter(|skill| skill.exists).map(|skill| skill.identifier).collect();
    if let Some(id) = identifiers.iter().find(|id| !installed.contains(*id)) {
        return Err(format!("未找到已安装的技能 {id}，请刷新列表"));
    }
    crate::mcp::registry_api::ensure_agent_load_skill_for_assistant(&app_handle, assistant_id)?;
    let db = sql(crate::db::skill_db::SkillDatabase::new(&app_handle))?;
    add_assistant_skills(&db.conn, assistant_id, &identifiers)?;
    management::notify(&app_handle);
    Ok(())
}

/// Selected assistants get the skills enabled; others only have existing rows switched off.
pub(crate) fn write_skill_bindings(conn: &Connection, identifiers: &[String], selected: &[i64]) -> Result<(), String> {
    check_identifiers(identifiers)?;
    if let Some(id) = missing_assistant(conn, selected)? { return Err(format!("助手 {id} 不存在")); }
    let selected: HashSet<i64> = selected.iter().copied().collect();
    let tx = sql(conn.unchecked_transaction())?;
    for skill in identifiers {
        for assistant in &selected {
            enable_skill(&tx, *assistant, skill)?;
        }
        let bound: Vec<i64> = {
            let mut stmt = sql(tx.prepare("SELECT assistant_id FROM assistant_skill_config WHERE skill_identifier=?1 AND is_enabled=1"))?;
            let rows = sql(stmt.query_map([skill], |r| r.get(0)))?;
            sql(rows.collect())?
        };
        for assistant in bound.into_iter().filter(|id| !selected.contains(id)) {
            sql(tx.execute("UPDATE assistant_skill_config SET is_enabled=0 WHERE assistant_id=?1 AND skill_identifier=?2", params![assistant, skill]))?;
        }
    }
    sql(tx.commit())
}

#[tauri::command]
pub async fn get_skill_bindings(app_handle: tauri::AppHandle, identifiers: Vec<String>) -> Result<Vec<AssistantAccess>, String> {
    check_identifiers(&identifiers)?;
    let db = crate::db::skill_db::SkillDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    read_skill_bindings(&db.conn, &identifiers)
}

#[tauri::command]
pub async fn set_skill_bindings(app_handle: tauri::AppHandle, identifiers: Vec<String>, assistant_ids: Vec<i64>) -> Result<(), String> {
    check_identifiers(&identifiers)?;
    let db = crate::db::skill_db::SkillDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    if let Some(id) = missing_assistant(&db.conn, &assistant_ids)? { return Err(format!("助手 {id} 不存在")); }
    // load_skill lives in other tables/connections; enable it before the binding transaction.
    for assistant in &assistant_ids { crate::mcp::registry_api::ensure_agent_load_skill_for_assistant(&app_handle, *assistant)?; }
    write_skill_bindings(&db.conn, &identifiers, &assistant_ids)?;
    crate::sync::schedule_sync_after_local_change(&app_handle);
    Ok(())
}

/// Assistants that explicitly enable each skill / MCP server. App connections are opt-in per
/// assistant, so explicit rows are exactly the assistants that can use them.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct CapabilityUsage {
    pub skills: BTreeMap<String, Vec<i64>>,
    pub servers: BTreeMap<i64, Vec<i64>>,
}

pub(crate) fn read_usage(conn: &Connection) -> Result<CapabilityUsage, String> {
    let mut usage = CapabilityUsage::default();
    let mut stmt = sql(conn.prepare("SELECT c.skill_identifier,c.assistant_id FROM assistant_skill_config c
        JOIN assistant a ON a.id=c.assistant_id WHERE c.is_enabled=1 ORDER BY c.assistant_id"))?;
    for row in sql(stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))))? {
        let (skill, assistant) = sql(row)?;
        usage.skills.entry(skill).or_default().push(assistant);
    }
    let mut stmt = sql(conn.prepare("SELECT c.mcp_server_id,c.assistant_id FROM assistant_mcp_config c
        JOIN assistant a ON a.id=c.assistant_id WHERE c.is_enabled=1 ORDER BY c.assistant_id"))?;
    for row in sql(stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))))? {
        let (server, assistant) = sql(row)?;
        usage.servers.entry(server).or_default().push(assistant);
    }
    Ok(usage)
}

#[tauri::command]
pub async fn get_capability_usage(app_handle: tauri::AppHandle) -> Result<CapabilityUsage, String> {
    let db = crate::db::skill_db::SkillDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    read_usage(&db.conn)
}

#[cfg(test)]
#[path = "capability_tests.rs"]
mod tests;
