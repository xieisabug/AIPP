use super::*;
use crate::scheduler::service::TaskView;
use uuid::Uuid;

pub(crate) fn init(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS schedule_plan(
        task INTEGER PRIMARY KEY, original INTEGER NOT NULL DEFAULT 0, draft TEXT, approved TEXT, stamp TEXT NOT NULL, expires INTEGER);
        CREATE TRIGGER IF NOT EXISTS clear_schedule_plan AFTER DELETE ON scheduled_task BEGIN
            DELETE FROM schedule_plan WHERE task=OLD.id;
            DELETE FROM operation_command WHERE task=OLD.id;
        END;
        CREATE TABLE IF NOT EXISTS operation_command(
            id INTEGER PRIMARY KEY AUTOINCREMENT, assistant INTEGER NOT NULL, task INTEGER NOT NULL, scope TEXT NOT NULL,
            name TEXT NOT NULL, spec TEXT NOT NULL, proof TEXT NOT NULL, expires INTEGER, created INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS operation_command_use(
            id INTEGER PRIMARY KEY, grant_id INTEGER NOT NULL, assistant INTEGER NOT NULL, task INTEGER NOT NULL,
            conversation INTEGER NOT NULL, used INTEGER NOT NULL, name TEXT NOT NULL);")
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Revision {
    pub task: ScheduledTask,
    pub plan: Plan,
    #[serde(default)]
    pub proof: Vec<Value>,
    pub relative: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct State {
    pub original: bool,
    pub draft: Option<Revision>,
    pub approved: Option<Revision>,
    pub stamp: String,
    pub expires: Option<i64>,
}

pub fn state(db: &ScheduledTaskDatabase, id: i64) -> Result<Option<State>, String> {
    let row: Option<(Option<String>, Option<String>, String, Option<i64>, bool)> = db
        .conn
        .query_row(
            "SELECT draft,approved,stamp,expires,original FROM schedule_plan WHERE task=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let parse = |s: String| {
        serde_json::from_str::<Revision>(&s).map_err(|_| "无法读取任务版本".to_string())
    };
    row.map(|(d, a, stamp, expires, original)| {
        Ok(State {
            original,
            draft: d.map(parse).transpose()?,
            approved: a.map(parse).transpose()?,
            stamp,
            expires,
        })
    })
    .transpose()
}
pub(super) fn binding(t: &ScheduledTask) -> String {
    hash(&json!([
        t.id,
        t.created_time,
        t.task_prompt,
        t.assistant_id,
        t.butler_mode,
        t.schedule_expr,
        t.schedule_anchor,
        t.deliver_to,
        t.deliver_policy,
        t.deliver_conversation_id,
        t.ends_at,
        t.max_runs,
        t.missed_policy
    ]))
}
pub fn active(
    db: &ScheduledTaskDatabase,
    task: &ScheduledTask,
) -> Result<Option<Revision>, String> {
    let Some(row) = state(db, task.id)? else { return Ok(None) };
    let Some(current) = row.approved else {
        if row.original {
            return Ok(None);
        }
        return Err("请先核对并授权任务".into());
    };
    if row.expires.is_some_and(|e| e <= Utc::now().timestamp()) {
        return Err("操作授权已到期".into());
    }
    if binding(task) != binding(&current.task) {
        return Err("任务配置已变化，请重新授权".into());
    }
    Ok(Some(current))
}
/// The frontend can name a version but cannot choose whether the caller is a model.
#[derive(Clone, Copy)]
pub(crate) enum Caller<'a> {
    Model,
    User { stamp: Option<&'a str> },
}

pub(crate) fn check_version(row: Option<&State>, expected: Option<&str>) -> Result<(), String> {
    if row.map(|s| s.stamp.as_str()) != expected {
        return Err("任务方案已变化，请刷新后重新核对".into());
    }
    Ok(())
}

pub(crate) fn check_control(
    app: &AppHandle,
    db: &ScheduledTaskDatabase,
    id: i64,
    caller: Caller<'_>,
) -> Result<(), String> {
    let row = state(db, id)?;
    match caller {
        Caller::User { stamp } => check_version(row.as_ref(), stamp),
        Caller::Model => {
            let tools = MCPDatabase::new(app).map_err(|e| e.to_string())?;
            check_model_control(db, &tools.conn, id, row.is_some())
        }
    }
}

pub(super) fn check_model_control(
    db: &ScheduledTaskDatabase,
    tools: &rusqlite::Connection,
    id: i64,
    planned: bool,
) -> Result<(), String> {
    // A paused task may still have grants. Restoring an old prompt can make a
    // dormant grant match again, so protect dormant rules as well.
    let has_rule = |conn: &rusqlite::Connection, sql: &str| {
        conn.query_row(sql, [id], |r| r.get::<_, bool>(0)).map_err(|e| e.to_string())
    };
    if planned
        || has_rule(&db.conn, "SELECT EXISTS(SELECT 1 FROM operation_command WHERE task=?)")?
        || has_rule(tools, "SELECT EXISTS(SELECT 1 FROM tool_grant WHERE task=?)")?
    {
        return Err("此任务涉及操作授权，请在定时任务窗口操作，或提交待核对方案".into());
    }
    Ok(())
}

pub fn decorate(db: &ScheduledTaskDatabase, mut view: TaskView) -> Result<TaskView, String> {
    view.operations = state(db, view.id)?;
    if view.operations.as_ref().is_some_and(|p| p.draft.is_some()) {
        view.needs_attention = true;
    }
    if !view.enabled {
        view.next_run_at = None;
    }
    Ok(view)
}
fn read(db: &ScheduledTaskDatabase, id: i64) -> Result<ScheduledTask, String> {
    db.read_task(id).map_err(|e| e.to_string())?.ok_or("定时任务不存在".into())
}
fn check_idle(db: &ScheduledTaskDatabase, id: i64) -> Result<(), String> {
    let running: bool = db
        .conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM scheduled_task_run WHERE task_id=? AND status='running')",
            [id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if running {
        return Err("请先等待本轮结束或停止运行".into());
    }
    Ok(())
}

pub fn stage(
    app: &AppHandle,
    existing: Option<&ScheduledTask>,
    proposed: ScheduledTask,
    plan: Plan,
    schedule: Option<&str>,
) -> Result<TaskView, String> {
    stage_checked(app, existing, proposed, plan, schedule, Caller::Model)
}

pub(crate) fn stage_checked(
    app: &AppHandle,
    existing: Option<&ScheduledTask>,
    proposed: ScheduledTask,
    plan: Plan,
    schedule: Option<&str>,
    caller: Caller<'_>,
) -> Result<TaskView, String> {
    desktop()?;
    let id = save_draft(&db(app)?, existing, proposed, plan, schedule, caller)?;
    service::emit_changed(app, id);
    service::get(app, id)
}

pub(super) fn save_draft(
    db: &ScheduledTaskDatabase,
    existing: Option<&ScheduledTask>,
    mut proposed: ScheduledTask,
    plan: Plan,
    schedule: Option<&str>,
    caller: Caller<'_>,
) -> Result<i64, String> {
    clean(&json!(plan))?;
    let tx = db.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    if let Some(old) = existing {
        if let Caller::User { stamp } = caller {
            check_version(state(db, old.id)?.as_ref(), stamp)?;
        }
        if read(db, old.id)? != *old {
            return Err("任务已变化，请刷新".into());
        }
    } else {
        proposed.is_enabled = false;
        proposed.paused_reason = Some("待授权".into());
        proposed.next_run_at = None;
        proposed = db.create_task(&proposed).map_err(|e| e.to_string())?;
    }
    let id = proposed.id;
    let relative = schedule.filter(|s| s.trim().starts_with("in ")).map(str::to_owned);
    let revision = Revision { task: proposed, plan, proof: vec![], relative };
    tx.execute(
        "INSERT INTO schedule_plan(task,draft,stamp,original) VALUES(?,?,?,?)
        ON CONFLICT(task) DO UPDATE SET draft=excluded.draft,stamp=excluded.stamp",
        params![id, json!(revision).to_string(), Uuid::new_v4().to_string(), existing.is_some()],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(id)
}

fn review(
    app: &AppHandle,
    db: &ScheduledTaskDatabase,
    id: i64,
    stamp: &str,
) -> Result<(Revision, String), String> {
    let state = state(db, id)?.ok_or("没有待确认的任务")?;
    if state.stamp != stamp {
        return Err("方案已变化，请重新打开".into());
    }
    let task = read(db, id)?;
    let mut rev = state.draft.or(state.approved).ok_or("请先保存方案")?;
    if task.created_time != rev.task.created_time {
        return Err("任务身份发生变化".into());
    }
    rev.task.run_count = task.run_count;
    rev.task.last_run_at = task.last_run_at;
    service::validate_assistant(app, rev.task.assistant_id)?;
    if !rev.plan.ai && rev.task.deliver_to == crate::db::scheduled_task_db::DELIVER_RUN_CONVERSATION
    {
        return Err("自动化任务请选择助手私聊或现有会话".into());
    }
    if let Some(cid) = rev.task.deliver_conversation_id {
        service::ensure_conversation_exists(app, cid)?;
    }
    rev.proof = proofs(app, &rev.task, &rev.plan)?;
    let token = hash(&json!([stamp, rev, task.updated_time, task.run_count, task.is_enabled]));
    Ok((rev, token))
}
fn window_only(window: &tauri::WebviewWindow) -> Result<(), String> {
    desktop()?;
    if window.label() != "schedule" {
        return Err("请在定时任务窗口确认".into());
    }
    Ok(())
}
#[tauri::command]
pub async fn review_schedule_plan(
    window: tauri::WebviewWindow,
    app: AppHandle,
    task_id: i64,
    stamp: String,
) -> Result<Value, String> {
    window_only(&window)?;
    let (revision, token) = review(&app, &db(&app)?, task_id, &stamp)?;
    let when = revision.relative.as_ref().unwrap_or(&revision.task.schedule_expr);
    let mut preview = service::preview_schedule(when, Utc::now())?;
    let task = &revision.task;
    let remaining = task.max_runs.map(|n| (n - task.run_count).max(0) as usize).unwrap_or(3);
    let count = preview
        .upcoming
        .iter()
        .take(remaining)
        .take_while(|s| {
            task.ends_at.is_none_or(|end| {
                chrono::DateTime::parse_from_rfc3339(s).is_ok_and(|time| time <= end)
            })
        })
        .count();
    preview.upcoming.truncate(count);
    preview.upcoming_text.truncate(count);
    let names = service::view_names(&app, std::slice::from_ref(task))?;
    Ok(json!({"revision":revision,"token":token,"preview":preview,
        "owner":names.assistants.get(&task.assistant_id),"target":service::deliver_target_text(task,&names)}))
}
#[tauri::command]
pub async fn confirm_schedule_plan(
    window: tauri::WebviewWindow,
    app: AppHandle,
    task_id: i64,
    stamp: String,
    token: String,
    enable: bool,
    expires: Option<i64>,
) -> Result<TaskView, String> {
    window_only(&window)?;
    let db = db(&app)?;
    let (rev, expected) = review(&app, &db, task_id, &stamp)?;
    if token != expected {
        return Err("确认内容已变化，请重新核对".into());
    }
    commit_revision(&db, task_id, &stamp, &token, rev, enable, expires)?;
    service::emit_changed(&app, task_id);
    service::get(&app, task_id)
}

pub(super) fn commit_revision(
    db: &ScheduledTaskDatabase,
    task_id: i64,
    stamp: &str,
    token: &str,
    mut rev: Revision,
    enable: bool,
    expires: Option<i64>,
) -> Result<(), String> {
    if expires.is_some_and(|v| v <= Utc::now().timestamp()) {
        return Err("确认内容已过期或发生变化，请刷新".into());
    }
    let tx = db.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    check_idle(db, task_id)?;
    let current = read(db, task_id)?;
    let now = Utc::now();
    if hash(&json!([stamp, rev, current.updated_time, current.run_count, current.is_enabled]))
        != token
    {
        return Err("任务已变化，请刷新".into());
    }
    let task = &mut rev.task;
    task.run_count = current.run_count;
    task.last_run_at = current.last_run_at;
    task.updated_time = now;
    task.schedule_anchor = now;
    task.is_enabled = enable;
    task.paused_reason = (!enable).then(|| "已手动暂停".into());
    task.consecutive_failures = 0;
    if let Some(relative) = rev.relative.take() {
        task.schedule_expr = service::normalize_schedule(&relative, now)?.0;
    }
    task.next_run_at = service::next_run(task, &task.schedule()?, now);
    if enable
        && expires.is_some_and(|end| task.next_run_at.is_some_and(|next| next.timestamp() >= end))
    {
        return Err("授权会在首次执行前到期，请延长有效期".into());
    }
    if enable && task.next_run_at.is_none() {
        return Err("计划已结束，请修改运行时间或结束条件".into());
    }
    db.update_task(task).map_err(|e| e.to_string())?;
    let changed=tx.execute("UPDATE schedule_plan SET original=0,approved=?,draft=NULL,stamp=?,expires=? WHERE task=? AND stamp=?",
        params![json!(rev).to_string(),Uuid::new_v4().to_string(),expires,task_id,stamp]).map_err(|e|e.to_string())?;
    if changed != 1 {
        return Err("方案已变化，请重新核对".into());
    }
    tx.commit().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn change_schedule_plan(
    window: tauri::WebviewWindow,
    app: AppHandle,
    task_id: i64,
    stamp: String,
    revoke: bool,
) -> Result<(), String> {
    window_only(&window)?;
    let db = db(&app)?;
    let tx = db.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let row = state(&db, task_id)?.ok_or("任务没有方案")?;
    if row.stamp != stamp {
        return Err("方案已变化".into());
    }
    if revoke {
        db.pause_task(task_id, "待授权", Utc::now()).map_err(|e| e.to_string())?;
        tx.execute("UPDATE schedule_plan SET draft=COALESCE(draft,approved),approved=NULL,stamp=? WHERE task=?",
            params![Uuid::new_v4().to_string(),task_id]).map_err(|e|e.to_string())?;
    } else if row.approved.is_some() {
        tx.execute(
            "UPDATE schedule_plan SET draft=NULL,stamp=? WHERE task=?",
            params![Uuid::new_v4().to_string(), task_id],
        )
        .map_err(|e| e.to_string())?;
    } else {
        if !row.original {
            return Err("请直接删除未启用的草稿".into());
        }
        tx.execute("DELETE FROM schedule_plan WHERE task=?", [task_id])
            .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    service::emit_changed(&app, task_id);
    Ok(())
}

pub fn args_plan(args: &Value) -> Result<Option<Plan>, String> {
    if ["approved", "authorized", "skip_review", "skipReview", "steps"]
        .iter()
        .any(|key| args.get(key).is_some())
    {
        return Err("请通过 operations 提交方案，授权只能由用户在桌面端确认".into());
    }
    args.get("operations")
        .map(|v| serde_json::from_value(v.clone()).map_err(|e| format!("操作配置不完整：{e}")))
        .transpose()
}
pub fn check_action(app: &AppHandle, id: i64) -> Result<(), String> {
    check_control(app, &db(app)?, id, Caller::Model)
}
pub fn report(app: &AppHandle, view: &TaskView) -> Value {
    let Some(row) = &view.operations else {
        return json!({"state":"无需预授权","dynamic":"动态操作按实际调用审核","mode":"ai","device":"本机"});
    };
    let db = match db(app) {
        Ok(d) => d,
        Err(e) => return json!({"state":"检查失败","error":e}),
    };
    match review(app, &db, view.id, &row.stamp) {
        Ok((rev, _)) => {
            let changed = row.approved.as_ref().is_some_and(|a| a.proof != rev.proof);
            let expired = row.expires.is_some_and(|v| v <= Utc::now().timestamp());
            let status = if row.draft.is_some() {
                "待授权"
            } else if changed || expired {
                "需重新授权"
            } else {
                "已授权"
            };
            let schedule = rev.relative.as_ref().unwrap_or(&rev.task.schedule_expr);
            let operations = rev
                .plan
                .steps
                .iter()
                .enumerate()
                .map(|(i, step)| {
                    json!({"step":i+1, "name":step.name, "kind":step.kind,
                    "state": if step.kind=="wait" {"无需授权"} else {status}})
                })
                .collect::<Vec<_>>();
            json!({
                "state":status, "version":row.stamp, "device":"本机",
                "mode":if rev.plan.ai{"ai"}else{"automation"}, "schedule":schedule,
                "assistant_id":rev.task.assistant_id, "deliver":rev.task.deliver_policy,
                "deliver_to":rev.task.deliver_to, "ends_at":rev.task.ends_at, "max_runs":rev.task.max_runs,
                "preview":service::preview_schedule(schedule,Utc::now()).ok(),
                "operations":operations, "entry":"定时任务 → 核对授权"
            })
        }
        Err(e) => {
            json!({"state":"需要处理","reason":e,"version":row.stamp,"entry":"定时任务 → 核对授权"})
        }
    }
}
