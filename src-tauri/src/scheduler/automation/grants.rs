use super::*;
use crate::api::ai::agent_driver::unattended::UnattendedKind;
use crate::db::conversation_db::{ConversationDatabase, Repository};
use command::CommandSpec;
use std::sync::LazyLock;
use tokio_util::sync::CancellationToken;

static SESSION: LazyLock<String> = LazyLock::new(|| uuid::Uuid::new_v4().to_string());
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Scope {
    assistant_id: i64,
    task_id: Option<i64>,
    conversation_id: Option<i64>,
}
fn scope_key(app: &AppHandle, scope: &Scope) -> Result<String, String> {
    desktop()?;
    if let Some(id) = scope.task_id {
        let db = db(app)?;
        let task = db.read_task(id).map_err(|e| e.to_string())?.ok_or("任务不存在")?;
        if scope.conversation_id.is_some() || task.assistant_id != scope.assistant_id {
            return Err("任务归属无效".into());
        }
        return Ok(store::binding(&task));
    }
    if let Some(cid) = scope.conversation_id {
        let c = ConversationDatabase::new(app)
            .map_err(|e| e.to_string())?
            .conversation_repo()
            .map_err(|e| e.to_string())?
            .read(cid)
            .map_err(|e| e.to_string())?
            .ok_or("会话不存在")?;
        if c.assistant_id != Some(scope.assistant_id)
            || c.conversation_kind == "butler_contact_archive"
            || UnattendedKind::of(&c.conversation_kind).is_some()
        {
            return Err("会话归属无效".into());
        }
        return Ok(format!("{}:{cid}", SESSION.as_str()));
    }
    Ok("assistant".into())
}

#[tauri::command]
pub fn operation_command_owner(
    app: AppHandle,
    window: tauri::WebviewWindow,
    conversation_id: i64,
) -> Result<i64, String> {
    let (scope, _) = context(&app, conversation_id)?;
    allowed(&window, &scope)?;
    if scope.task_id.is_some() {
        return Err("请在定时任务窗口核对".into());
    }
    Ok(scope.assistant_id)
}

fn allowed(window: &tauri::WebviewWindow, scope: &Scope) -> Result<(), String> {
    if scope.task_id.is_some() && window.label() != "schedule" {
        return Err("请在任务窗口授权".into());
    }
    if !matches!(window.label(), "config" | "schedule" | "chat_ui" | "ask" | "butler_experiment") {
        return Err("此窗口不支持命令授权".into());
    }
    Ok(())
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rule {
    scope: Scope,
    name: String,
    spec: CommandSpec,
    expires: Option<i64>,
}

#[tauri::command]
pub async fn save_operation_command(
    app: AppHandle,
    window: tauri::WebviewWindow,
    rule: Rule,
    token: Option<String>,
) -> Result<Value, String> {
    allowed(&window, &rule.scope)?;
    let key = scope_key(&app, &rule.scope)?;
    if rule.name.trim().is_empty() || rule.expires.is_some_and(|e| e <= Utc::now().timestamp()) {
        return Err("请填写名称并检查有效期".into());
    }
    clean(&json!(&rule))?;
    let proof = command::fingerprint(&rule.spec, false)?;
    let expected = hash(&json!([key, rule, proof]));
    if token.is_none() {
        return Ok(json!({"proof":proof,"token":expected}));
    }
    if token.as_ref() != Some(&expected) {
        return Err("命令内容有变化，请重新核对".into());
    }
    db(&app)?
        .conn
        .execute(
            "INSERT INTO operation_command(assistant,task,scope,name,spec,proof,expires,created)
        VALUES(?,?,?,?,?,?,?,?)",
            params![
                rule.scope.assistant_id,
                rule.scope.task_id.unwrap_or(0),
                key,
                rule.name,
                json!(rule.spec).to_string(),
                proof.to_string(),
                rule.expires,
                Utc::now().timestamp()
            ],
        )
        .map_err(|e| e.to_string())?;
    Ok(json!({"saved":true}))
}

#[tauri::command]
pub fn operation_commands(
    app: AppHandle,
    window: tauri::WebviewWindow,
    scope: Scope,
    revoke: Option<i64>,
) -> Result<Value, String> {
    allowed(&window, &scope)?;
    let key = scope_key(&app, &scope)?;
    let db = db(&app)?;
    let task = scope.task_id.unwrap_or(0);
    if let Some(id) = revoke {
        db.conn
            .execute(
                "DELETE FROM operation_command WHERE id=?1 AND task=?3 AND (task<>0 OR (assistant=?2 AND scope=?4))",
                params![id, scope.assistant_id, task, key],
            )
            .map_err(|e| e.to_string())?;
    }
    let mut stmt=db.conn.prepare("SELECT id,name,spec,expires,(scope<>?3 OR assistant<>?1) FROM operation_command WHERE task=?2 AND (task<>0 OR (assistant=?1 AND scope=?3)) ORDER BY id DESC").map_err(|e|e.to_string())?;
    let rules=stmt.query_map(params![scope.assistant_id,task,key],|r|Ok(json!({"id":r.get::<_,i64>(0)?,"name":r.get::<_,String>(1)?,
        "spec":serde_json::from_str::<Value>(&r.get::<_,String>(2)?).unwrap_or_default(),"expires":r.get::<_,Option<i64>>(3)?,"stale":r.get::<_,bool>(4)?})))
        .and_then(|rows|rows.collect::<rusqlite::Result<Vec<_>>>()).map_err(|e|e.to_string())?;
    let mut stmt=db.conn.prepare("SELECT name,used,conversation FROM operation_command_use WHERE assistant=? AND task=? ORDER BY id DESC LIMIT 50").map_err(|e|e.to_string())?;
    let history=stmt.query_map(params![scope.assistant_id,task],|r|Ok(json!({"name":r.get::<_,String>(0)?,"used":r.get::<_,i64>(1)?,"conversation":r.get::<_,i64>(2)?})))
        .and_then(|rows|rows.collect::<rusqlite::Result<Vec<_>>>()).map_err(|e|e.to_string())?;
    Ok(json!({"rules":rules,"history":history}))
}

fn context(app: &AppHandle, cid: i64) -> Result<(Scope, Option<Revision>), String> {
    let c = ConversationDatabase::new(app)
        .map_err(|e| e.to_string())?
        .conversation_repo()
        .map_err(|e| e.to_string())?
        .read(cid)
        .map_err(|e| e.to_string())?
        .ok_or("会话不存在")?;
    let owner = c.assistant_id.ok_or("缺少助手")?;
    let mut scope = Scope { assistant_id: owner, task_id: None, conversation_id: Some(cid) };
    match UnattendedKind::of(&c.conversation_kind) {
        None => Ok((scope, None)),
        Some(UnattendedKind::Scheduled) => {
            let d = db(app)?;
            let snapshot =
                crate::scheduler::agent_run::active_task(cid).ok_or("本次任务运行已结束")?;
            let id = snapshot.id;
            let task = d.read_task(id).map_err(|e| e.to_string())?.ok_or("任务不存在")?;
            if task.assistant_id != owner || store::binding(&snapshot) != store::binding(&task) {
                return Err("执行助手已变化".into());
            }
            scope.task_id = Some(id);
            scope.conversation_id = None;
            Ok((scope, active(&d, &task)?))
        }
        _ => Err("后台整理与裁决不能执行已授权命令".into()),
    }
}

// 与 dispatch 共用命令筛选条件。运行开始时的可见性不能代替执行时复核。
const COMMANDS: &str = "SELECT id,name,spec,proof FROM operation_command
    WHERE assistant=?1 AND task=?2 AND (scope=?3 OR (task=0 AND scope='assistant'))
    AND (expires IS NULL OR expires>?4)";

pub(crate) fn has_scheduled_operations(
    db: &ScheduledTaskDatabase,
    task: &ScheduledTask,
) -> Result<bool, String> {
    if active(db, task)?.is_some_and(|rev| rev.plan.ai && !rev.plan.steps.is_empty()) {
        return Ok(true);
    }
    db.conn
        .prepare(COMMANDS)
        .and_then(|mut stmt| {
            stmt.exists(params![task.assistant_id, task.id, store::binding(task), Utc::now().timestamp()])
        })
        .map_err(|e| format!("查询任务 {} 的固定操作失败：{e}", task.id))
}

pub async fn dispatch(
    app: &AppHandle,
    cid: i64,
    args: &Value,
    cancel: CancellationToken,
) -> Result<Value, String> {
    let (scope, revision) = context(app, cid)?;
    let key = scope_key(app, &scope)?;
    let task = scope.task_id.unwrap_or(0);
    let id = args.get("id").and_then(Value::as_str);
    if args.get("id").is_some() && id.is_none() {
        return Err("操作编号应为字符串".into());
    }
    if args.as_object().is_none_or(|o| o.keys().any(|k| k != "id")) {
        return Err("只接受操作编号".into());
    }
    let mut list = vec![];
    if let Some(rev) = revision.filter(|r| r.plan.ai) {
        for (i, s) in rev.plan.steps.iter().enumerate() {
            let op = format!("step:{}", s.id);
            list.push(json!({"id":op,"name":s.name,"kind":s.kind}));
            if id == Some(op.as_str()) {
                check_current(app, &rev.task, &rev, i)?;
                let output = tokio::select! {
                    _=cancel.cancelled()=>Err("已取消".into()),
                    result=tokio::time::timeout(std::time::Duration::from_secs(s.seconds),
                        runner::invoke(app,&rev.task,cid,&rev,i,None,&cancel))=>result.map_err(|_|"操作超时")?,
                }?;
                clean(&output)?;
                return Ok(output);
            }
        }
    }
    let selected = {
        let db = db(app)?;
        let mut stmt = db
            .conn
            .prepare(COMMANDS)
            .map_err(|e| e.to_string())?;
        let mut rows = stmt
            .query(params![scope.assistant_id, task, key, Utc::now().timestamp()])
            .map_err(|e| e.to_string())?;
        let mut found = None;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let gid: i64 = row.get(0).map_err(|e| e.to_string())?;
            let name: String = row.get(1).map_err(|e| e.to_string())?;
            list.push(json!({"id":gid.to_string(),"name":name}));
            if id == Some(gid.to_string().as_str()) {
                let spec: CommandSpec =
                    serde_json::from_str(&row.get::<_, String>(2).map_err(|e| e.to_string())?)
                        .map_err(|_| "无效命令")?;
                let proof: Value =
                    serde_json::from_str(&row.get::<_, String>(3).map_err(|e| e.to_string())?)
                        .map_err(|_| "无效授权")?;
                found = Some((gid, spec, proof));
            }
        }
        found
    };
    if id.is_none() {
        return Ok(json!({"available":list}));
    }
    let (gid, spec, proof) = selected.ok_or("操作未授权或已到期")?;
    let before_spawn = || {
        let (current, _) = context(app, cid)?;
        if cancel.is_cancelled()
            || current.assistant_id != scope.assistant_id
            || current.task_id != scope.task_id
            || scope_key(app, &current)? != key
        {
            return Err("授权范围已变化".into());
        }
        let used = db(app)?
            .conn
            .execute(
                "INSERT INTO operation_command_use(grant_id,assistant,task,conversation,used,name)
             SELECT id,assistant,task,?1,?2,name FROM operation_command
             WHERE id=?3 AND assistant=?4 AND task=?5 AND proof=?6
             AND (expires IS NULL OR expires>?2) AND (scope=?7 OR (task=0 AND scope='assistant'))",
                params![
                    cid,
                    Utc::now().timestamp(),
                    gid,
                    scope.assistant_id,
                    task,
                    proof.to_string(),
                    key
                ],
            )
            .map_err(|e| e.to_string())?;
        if used != 1 {
            return Err("授权已撤销或到期".into());
        }
        Ok(())
    };
    let output = tokio::select! {
        _=cancel.cancelled()=>Err("已取消".into()),
        r=tokio::time::timeout(std::time::Duration::from_secs(120),command::run_guarded(&spec,&proof,None,before_spawn))=>r.map_err(|_|"命令执行超时")?,
    }?;
    clean(&output)?;
    Ok(output)
}
