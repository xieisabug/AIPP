//! Only the schedule window can confirm an immutable plan.
use crate::db::{
    mcp_db::{MCPDatabase, MCPServer},
    scheduled_task_db::{ScheduledTask, ScheduledTaskDatabase},
};
use crate::mcp::tool_grants::{connection_key, tool_key};
use crate::scheduler::service;
use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::AppHandle;

pub(crate) mod command;
pub(crate) mod grants;
mod runner;
mod store;
pub(crate) use runner::execute;
pub(crate) use store::*;

pub(crate) fn ensure_valid(
    app: &AppHandle,
    t: &ScheduledTask,
    rev: &Revision,
) -> Result<(), String> {
    if proofs(app, t, &rev.plan)? != rev.proof {
        return Err("程序、脚本或工具已变化，请重新授权".into());
    }
    Ok(())
}

/// A review or escalation can outlive the plan it was requested under.
pub(crate) fn check_ai_run(app: &AppHandle, task: &ScheduledTask) -> Result<(), String> {
    let db = db(app)?;
    let current = db.read_task(task.id).map_err(|e| e.to_string())?.ok_or("任务已删除")?;
    let revision = active(&db, &current).inspect_err(|e| {
        let _ = db.pause_task(task.id, &format!("需要处理：{e}"), Utc::now());
    })?;
    if let Some(revision) = revision {
        if !revision.plan.ai || store::binding(&current) != store::binding(task) {
            return Err("任务执行方式或配置已变化".into());
        }
        if let Err(e) = ensure_valid(app, &current, &revision) {
            db.pause_task(task.id, &format!("需要处理：{e}"), Utc::now())
                .map_err(|e| e.to_string())?;
            return Err(e);
        }
    }
    Ok(())
}

fn check_current(
    app: &AppHandle,
    t: &ScheduledTask,
    rev: &Revision,
    index: usize,
) -> Result<(), String> {
    check_live(app, t, rev)?;
    if verify_step(app, t, &rev.plan.steps[index])? != rev.proof[index] {
        return Err("操作已变化，请重新授权".into());
    }
    Ok(())
}

fn check_live(app: &AppHandle, t: &ScheduledTask, rev: &Revision) -> Result<(), String> {
    let database = db(app)?;
    let current = database.read_task(t.id).map_err(|e| e.to_string())?.ok_or("任务已删除")?;
    let live = active(&database, &current)?.ok_or("授权已撤销")?;
    if rev.proof.len() != rev.plan.steps.len()
        || live.plan != rev.plan
        || live.proof != rev.proof
        || store::binding(t) != store::binding(&current)
    {
        return Err("操作已变化，请重新授权".into());
    }
    Ok(())
}

fn desktop() -> Result<(), String> {
    if cfg!(mobile) {
        return Err("MOBILE_UNSUPPORTED: 自动化任务仅支持桌面端".into());
    }
    Ok(())
}
fn hash(v: &Value) -> String {
    format!("{:x}", Sha256::digest(v.to_string()))
}
fn db(app: &AppHandle) -> Result<ScheduledTaskDatabase, String> {
    ScheduledTaskDatabase::new(app).map_err(|e| e.to_string())
}
fn clean(value: &Value) -> Result<(), String> {
    let text = value.to_string().to_lowercase();
    if text.chars().any(|ch| matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        || text.len() > 100_000
        || [
            "vault://",
            "<vault:",
            "authorization",
            "bearer ",
            "password",
            "api_key",
            "apikey",
            "api-key",
            "access_token",
            "--token",
            "\"token\":",
            "\"secret\":",
            "\"credentials\":",
            "refresh_token",
            "client_secret",
            "secret=",
            "cookie",
            "private key",
            "sk-proj-",
        ]
        .iter()
        .any(|key| text.contains(key))
    {
        return Err("配置过长或含凭据，请使用已配置的连接".into());
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Plan {
    #[serde(default)]
    pub ai: bool,
    pub steps: Vec<Step>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Step {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "timeout")]
    pub seconds: u64,
    #[serde(default)]
    pub continue_on_error: bool,
    pub command: Option<command::CommandSpec>,
    pub server_id: Option<i64>,
    pub tool: Option<String>,
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub contains: Vec<String>,
    pub condition: Option<Condition>,
    pub input: Option<Reference>,
}
fn timeout() -> u64 {
    120
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    pub step: String,
    pub pointer: String,
    pub field: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    pub pointer: String,
    pub equals: Value,
}

fn external(
    app: &AppHandle,
    task: &ScheduledTask,
    s: &Step,
) -> Result<(MCPServer, Value, Value), String> {
    let id = s.server_id.ok_or("请选择连接")?;
    let name = s.tool.as_deref().ok_or("请选择工具")?;
    if !crate::mcp::tool_grants::grantable_tool(name) {
        return Err("不能授权通用执行入口".into());
    }
    let db = MCPDatabase::new(app).map_err(|e| e.to_string())?;
    let server = db.get_mcp_server(id).map_err(|_| "找不到连接")?;
    let connection = connection_key(&db, &server)?;
    let tools = db.get_mcp_server_tools(id).map_err(|e| e.to_string())?;
    let mut matches = tools.iter().filter(|t| t.tool_name == name);
    let tool = matches.next().ok_or("找不到工具，请刷新连接")?;
    if !tool.is_enabled || matches.next().is_some() {
        return Err("工具已停用或有重名".into());
    }
    let assistants =
        crate::db::assistant_db::AssistantDatabase::new(app).map_err(|e| e.to_string())?;
    crate::mcp::apps::access::check_scheduled_access(
        &db,
        &assistants.conn,
        task.assistant_id,
        task.butler_mode,
        &server,
        tool,
    )?;
    let schema: Value = serde_json::from_str(tool.parameters.as_deref().unwrap_or("{}"))
        .map_err(|_| "工具参数定义无效")?;
    check_params(s, &schema)?;
    let proof = json!({"connection":server.name,"tool":name,"description":tool.tool_description,"fingerprint":tool_key(&connection,tool,"")});
    Ok((server, proof, schema))
}

fn check_params(step: &Step, schema: &Value) -> Result<(), String> {
    let args = step.params.as_object().ok_or("工具参数应为 JSON 对象")?;
    let target = step.input.as_ref().map(|r| r.field.as_str());
    if let Some(field) = target {
        if !matches!(field, "text" | "body" | "content" | "message")
            || args.contains_key(field)
            || schema["properties"][field]["type"] != "string"
        {
            return Err("引用仅限已声明的文本内容字段，不能同时提供固定值".into());
        }
    }
    for key in schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if !args.contains_key(key) && target != Some(key) {
            return Err(format!("缺少参数 {key}"));
        }
    }
    for (key, value) in args {
        let def = &schema["properties"][key];
        let ok = match def["type"].as_str() {
            Some("string") => value.is_string(),
            Some("integer") => value.is_i64() || value.is_u64(),
            Some("number") => value.is_number(),
            Some("boolean") => value.is_boolean(),
            Some("array") => value.is_array(),
            Some("object") => value.is_object(),
            _ => !def.is_null() || schema["additionalProperties"] != false,
        };
        if !ok || def["enum"].as_array().is_some_and(|a| !a.contains(value)) {
            return Err(format!("参数 {key} 与工具定义不符"));
        }
    }
    Ok(())
}

fn verify_step(app: &AppHandle, task: &ScheduledTask, step: &Step) -> Result<Value, String> {
    match step.kind.as_str() {
        "command" => {
            command::fingerprint(step.command.as_ref().ok_or("请配置命令")?, step.input.is_some())
        }
        "mcp" => external(app, task, step).map(|(_, proof, _)| proof),
        "wait" => Ok(Value::Null),
        _ => Err("不支持的步骤".into()),
    }
}

fn validate(plan: &Plan) -> Result<(), String> {
    clean(&json!(plan))?;
    if !plan.ai && plan.steps.is_empty() {
        return Err("请先添加步骤".into());
    }
    if plan.steps.len() > 64 || (!plan.ai && !plan.steps.iter().any(|s| s.kind != "wait")) {
        return Err("需要 1 至 64 个步骤，至少含一项操作".into());
    }
    let mut outputs = std::collections::HashSet::new();
    let mut ids = std::collections::HashSet::new();
    for (i, s) in plan.steps.iter().enumerate() {
        let err = |why: &str| format!("步骤 {}：{why}", i + 1);
        if s.name.chars().count() > 100 || s.name.contains(['\n', '\r']) {
            return Err(err("步骤名称限单行 100 字"));
        }
        if s.id.trim().is_empty() || !ids.insert(&s.id) || !(1..=3000).contains(&s.seconds) {
            return Err(err("步骤编号重复、缺失或时长超出 1 至 3000 秒"));
        }
        let valid_target = match s.kind.as_str() {
            "command" => {
                s.command.is_some()
                    && s.server_id.is_none()
                    && s.tool.is_none()
                    && s.params.is_null()
            }
            "mcp" => s.command.is_none() && s.server_id.is_some() && s.tool.is_some(),
            "wait" => {
                s.command.is_none()
                    && s.server_id.is_none()
                    && s.tool.is_none()
                    && s.params.is_null()
            }
            _ => false,
        };
        if !valid_target {
            return Err(err("请检查步骤类型与操作目标"));
        }
        if s.kind == "wait"
            && (s.input.is_some() || s.condition.is_some() || !s.contains.is_empty())
        {
            return Err(err("等待不支持输入或条件"));
        }
        if plan.ai && (s.input.is_some() || s.kind == "wait") {
            return Err(err("AI 任务只声明独立的固定操作"));
        }
        if let Some(input) = &s.input {
            if !outputs.contains(&input.step)
                || !input.pointer.starts_with('/')
                || s.kind == "wait"
                || (s.kind == "command" && input.field != "stdin")
            {
                return Err(err("请选择之前步骤的有效输出与接收字段"));
            }
        }
        if s.kind != "wait" {
            outputs.insert(&s.id);
        }
        if s.contains.iter().any(|t| t.is_empty())
            || s.condition.as_ref().is_some_and(|c| !c.pointer.starts_with('/'))
        {
            return Err(err("成功条件无效"));
        }
    }
    Ok(())
}

fn proofs(app: &AppHandle, task: &ScheduledTask, plan: &Plan) -> Result<Vec<Value>, String> {
    desktop()?;
    validate(plan)?;
    let mut results = Vec::new();
    let mut errors = Vec::new();
    for (index, step) in plan.steps.iter().enumerate() {
        match verify_step(app, task, step) {
            Ok(proof) => results.push(proof),
            Err(reason) => errors.push(format!("步骤 {}：{reason}", index + 1)),
        }
    }
    if errors.is_empty() {
        Ok(results)
    } else {
        Err(errors.join("\n"))
    }
}

#[cfg(test)]
#[path = "automation_tests.rs"]
mod tests;
pub fn schema() -> Value {
    json!({
        "type":"object","description":"固定操作清单。ai=false 顺序编排，无模型；ai=true 声明 AI 任务必需操作。检查授权，草稿需用户确认。",
        "required":["steps"],"properties":{
            "ai":{"type":"boolean"},
            "steps":{"type":"array","items":{"type":"object","required":["id","kind"],"properties":{
                "id":{"type":"string"},"name":{"type":"string"},"kind":{"type":"string","enum":["command","mcp","wait"]},
                "seconds":{"type":"integer","description":"超时或等待秒数"},"continueOnError":{"type":"boolean"},
                "command":{"type":"object","properties":{"program":{"type":"string"},"args":{"type":"array","items":{"type":"string"}},"cwd":{"type":"string"}},"required":["program","args","cwd"]},
                "serverId":{"type":"integer"},"tool":{"type":"string"},"params":{"type":"object"},
                "contains":{"type":"array","items":{"type":"string"}},
                "condition":{"type":"object","description":"{pointer: JSON Pointer, equals: expected value}"},
                "input":{"type":"object","description":"{step: prior ID, pointer: /stdout or /json/key, field: stdin or MCP text field}"}
            }}}
        }
    })
}
