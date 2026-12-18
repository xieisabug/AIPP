use super::*;
use crate::api::scheduled_task_api::{log_task_message, ScheduledRunOutcome};
use crate::db::{
    conversation_db::{Conversation, ConversationDatabase, Repository},
    scheduled_task_db::*,
};
use std::{collections::HashMap, time::Duration};
use tokio_util::sync::CancellationToken;

fn hidden(app: &AppHandle, t: &ScheduledTask, run: &str) -> Result<i64, String> {
    let db = ConversationDatabase::new(app).map_err(|e| e.to_string())?;
    let now = Utc::now();
    let conv = db
        .conversation_repo()
        .map_err(|e| e.to_string())?
        .create(&Conversation {
            id: 0,
            name: format!("自动化任务：{}", t.name),
            assistant_id: Some(t.assistant_id),
            created_time: now,
            updated_time: now,
            conversation_kind: crate::db::message_preview::SCHEDULED_RUN_KIND.into(),
            is_hidden_from_normal_chat_list: true,
            parent_butler_conversation_id: None,
            source_task_title: None,
            channel_source: None,
            butler_task_status: None,
            butler_task_summary: None,
            butler_task_finalized_at: None,
        })
        .map_err(|e| e.to_string())?;
    ScheduledTaskDatabase::new(app)
        .and_then(|d| d.set_run_conversation(run, conv.id))
        .map_err(|e| e.to_string())?;
    Ok(conv.id)
}

pub(super) fn input(s: &Step, outputs: &HashMap<String, Value>) -> Result<Option<String>, String> {
    let Some(r) = &s.input else { return Ok(None) };
    let value = outputs
        .get(&r.step)
        .and_then(|v| v.pointer(&r.pointer))
        .ok_or("依赖步骤未成功或输出字段缺失，未执行")?;
    clean(value)?;
    match value {
        Value::String(v) => Ok(Some(v.clone())),
        Value::Number(_) | Value::Bool(_) => Ok(Some(value.to_string())),
        _ => Err("只能引用文本、数字或布尔值，未执行".into()),
    }
}
pub(super) fn check(s: &Step, v: &Value) -> Result<(), String> {
    if s.kind == "mcp"
        && (v["isError"] == true
            || v["is_error"] == true
            || v.get("error").is_some_and(|e| !e.is_null()))
    {
        return Err("工具返回错误".into());
    }
    let text = if s.kind == "command" {
        v["stdout"].as_str().unwrap_or_default().into()
    } else {
        v.as_str()
            .or_else(|| v["text"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| v.to_string())
    };
    if !s.contains.iter().all(|part| text.contains(part)) {
        return Err("输出未包含全部指定文本".into());
    }
    if let Some(c) = &s.condition {
        if v.pointer(&c.pointer) != Some(&c.equals) {
            return Err("结果字段不符合成功条件".into());
        }
    }
    Ok(())
}
// The transport returns MCP content blocks. Retain them and expose parsed
// JSON fields without ever turning remote text into a command.
pub(super) fn tool_output(raw: &str) -> Value {
    let value = serde_json::from_str::<Value>(raw).unwrap_or_else(|_| Value::String(raw.into()));
    let Some(parts) = value.as_array() else { return value };
    let texts = parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>();
    let data = texts
        .last()
        .and_then(|v| serde_json::from_str::<Value>(v).ok())
        .or_else(|| parts.iter().find_map(|p| p.get("json").cloned()));
    json!({"text":texts.join("\n"),"json":data,"content":parts})
}

pub(super) async fn invoke(
    app: &AppHandle,
    task: &ScheduledTask,
    cid: i64,
    rev: &Revision,
    index: usize,
    input: Option<String>,
    cancel: &CancellationToken,
) -> Result<Value, String> {
    let s = &rev.plan.steps[index];
    let proof = &rev.proof[index];
    let before_start = || {
        if cancel.is_cancelled() {
            return Err("本次运行已停止".to_string());
        }
        check_live(app, task, rev).map_err(|e| format!("{e}，请重新授权"))
    };
    let value = match s.kind.as_str() {
        "command" => {
            command::run_guarded(s.command.as_ref().ok_or("命令缺失")?, proof, input, before_start)
                .await?
        }
        "mcp" => {
            let (server, current, schema) =
                external(app, task, s).map_err(|e| format!("{e}，请重新授权"))?;
            if &current != proof {
                return Err("连接已变化，需重新授权".into());
            }
            let mut args = s.params.clone();
            if let (Some(r), Some(text)) = (&s.input, input) {
                args[&r.field] = Value::String(text);
            }
            check_params(&Step { input: None, params: args.clone(), ..s.clone() }, &schema)?;
            clean(&args)?;
            before_start()?;
            let raw = crate::mcp::execution_api::execute_tool_by_transport_on_large_stack(
                app,
                &server,
                s.tool.as_deref().ok_or("请选择工具")?,
                &args.to_string(),
                Some(cid),
                Some(cancel.clone()),
            )
            .await
            .map_err(|_| "工具请求失败，请核对连接和远端结果")?;
            if raw.len() > 1024 * 1024 {
                return Err("工具输出超过 1 MiB".into());
            }
            tool_output(&raw)
        }
        "wait" => {
            tokio::time::sleep(Duration::from_secs(s.seconds)).await;
            Value::Null
        }
        _ => return Err("步骤无效".into()),
    };
    check(s, &value)?;
    Ok(value)
}

pub(super) fn finish(
    task: &ScheduledTask,
    success: usize,
    error: Option<String>,
    blocked: bool,
    stopped: bool,
) -> ScheduledRunOutcome {
    let mut out =
        ScheduledRunOutcome::failed("automation_failed", error.clone().unwrap_or_default(), None);
    if stopped {
        out.status = RUN_CANCELLED.into();
        out.end_reason = "cancelled".into();
        out.error = None;
        return out;
    }
    let notify = task.deliver_policy == service::DELIVER_ALWAYS
        || (task.deliver_policy == service::DELIVER_IF_NEEDED && error.is_some());
    let summary = if let Some(reason) = error {
        if success > 0 {
            out.end_reason = "automation_partial".into();
        } else if blocked {
            out.status = RUN_SKIPPED.into();
        }
        format!("《{}》完成 {success} 项操作。{reason}", task.name)
    } else {
        out.status = if notify { RUN_DELIVERED } else { RUN_QUIET }.into();
        out.error = None;
        out.end_reason = "automation_ok".into();
        format!("《{}》已完成 {success} 项操作", task.name)
    };
    let summary = if !blocked && out.status == RUN_FAILED {
        match task.consecutive_failures + 1 {
            2 => format!("{summary}。连续两次失败，请检查步骤设置。"),
            5 if task.is_enabled => format!("{summary}。已连续失败五次，将暂停后续运行。"),
            _ => summary,
        }
    } else {
        summary
    };
    out.notify = notify;
    out.text = Some(summary);
    out
}

pub async fn execute(
    app: &AppHandle,
    t: &ScheduledTask,
    run: &str,
    cancel: &CancellationToken,
) -> Option<ScheduledRunOutcome> {
    let log = |kind: &str, text: String| log_task_message(app, t.id, run, kind, text);
    let block = |why: String, success: usize| {
        let reason = format!("需要处理：{why}");
        log("needs_user", reason.clone());
        if let Ok(db) = db(app) {
            let _ = db.pause_task(t.id, &reason, Utc::now());
        }
        finish(t, success, Some(reason), true, false)
    };
    let rev = match db(app).and_then(|db| active(&db, t)) {
        Ok(Some(rev)) => rev,
        Ok(None) => return None,
        Err(e) => return Some(block(e, 0)),
    };
    if let Err(e) = ensure_valid(app, t, &rev) {
        return Some(block(e, 0));
    }
    if rev.plan.ai {
        return None;
    }
    let cid = if rev.plan.steps.iter().any(|s| s.kind == "mcp") {
        match hidden(app, t, run) {
            Ok(id) => id,
            Err(e) => return Some(block(e, 0)),
        }
    } else {
        0
    };
    log("automation", format!("已核对操作授权 · 版本 {}", &hash(&json!(rev))[..12]));
    let mut outputs = HashMap::new();
    let mut failures = Vec::new();
    let mut success = 0;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3000);
    for (idx, s) in rev.plan.steps.iter().enumerate() {
        if cancel.is_cancelled() {
            return Some(finish(t, success, None, false, true));
        }
        let action = match s.kind.as_str() {
            "command" => "执行命令",
            "mcp" => "调用工具",
            _ => "等待",
        };
        let label = format!("步骤 {} · {action} {}", idx + 1, s.name);
        if let Err(e) = check_current(app, t, &rev, idx) {
            return Some(block(format!("{label}，{e}"), success));
        }
        let start = tokio::time::Instant::now();
        let end = if s.kind == "wait" {
            deadline
        } else {
            deadline.min(start + Duration::from_secs(s.seconds))
        };
        if start >= deadline {
            failures.push("已超出本轮总时限".into());
            break;
        }
        let result = match input(s, &outputs) {
            Err(e) => Err(e),
            Ok(data) => {
                log("automation", format!("{label} · 已通过定时任务授权，开始执行"));
                let step_cancel = cancel.child_token();
                let operation = invoke(app, t, cid, &rev, idx, data, &step_cancel);
                tokio::select! {
                    biased;
                    _=cancel.cancelled()=>{
                        log("automation",format!("{label} · 已停止，已发出的请求结果未知"));
                        return Some(finish(t,success,None,false,true))
                    }
                    _=tokio::time::sleep_until(end)=>{
                        step_cancel.cancel();
                        Err("超时，已发出的请求结果未知".into())
                    },
                    result=operation=>result,
                }
            }
        };
        let elapsed = start.elapsed().as_millis();
        match result {
            Ok(value) => {
                if s.kind != "wait" {
                    success += 1;
                    outputs.insert(s.id.clone(), value);
                }
                let detail =
                    if s.kind == "command" { "退出码 0，条件满足" } else { "已完成" };
                log("automation", format!("{label} · {detail} · {elapsed} ms"));
            }
            Err(e) => {
                let why = format!("{label} · {e} · {elapsed} ms");
                log("error", why.clone());
                if e.contains("重新授权") || check_live(app, t, &rev).is_err() {
                    return Some(block(why, success));
                }
                failures.push(why);
                if !s.continue_on_error {
                    break;
                }
            }
        }
    }
    let failure = (!failures.is_empty()).then(|| failures.join("\n"));
    let out = finish(t, success, failure, false, false);
    log("response", out.text.clone().unwrap_or_default());
    Some(out)
}
