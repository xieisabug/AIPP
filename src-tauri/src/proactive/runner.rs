//! 主动整理调度与主执行器：
//! 1. 空闲与触发判断（`idle_after_chat` / `pulse` / `patrol` / `digest` / `milestone` / `manual`）；
//! 2. 轻巡检（小模型 `ACT` / `QUIET`，含用户发言与助手回复摘要）跳过无需介入的日常闲聊；
//! 3. 深度运行与持续关注巡检统一交给 `agent::execute`（支持普通模型无头循环与原生 Agent），
//!    由 AI 自主翻看对话/任务、核查外部真实状态并维护关注清单（Watchlist）；
//! 4. 推进双水位线与巡检周期、收尾唤醒事项、按节律投递桌面卡片与管家飞书提醒。
use super::{agent, config, connection, delivery, delta, lunar, memory, prompt, proposal, tools, topics, watch, Config, RunTier};
use crate::db::butler_memory::Scope;
use anyhow::{ensure, Context, Result};
use chrono::{Duration, Local, NaiveDate};
use rusqlite::{params, Connection, TransactionBehavior};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Mutex;

pub(super) static RUN: Mutex<()> = Mutex::const_new(());

pub fn event_date(raw: &str, yearly: bool, lunar: bool, today: NaiveDate) -> Result<NaiveDate> {
    if !yearly {
        if lunar {
            let (year, md) = raw.split_once('-').context("一次性农历日期格式为 YYYY-MM-DD")?;
            let (month, day) = md.trim_start_matches('L').split_once('-').context("缺少农历日")?;
            return lunar::anniversary(
                year.parse()?,
                month.parse()?,
                md.starts_with('L'),
                day.parse()?,
            )
            .context("无效农历日期");
        }
        return Ok(NaiveDate::parse_from_str(raw, "%Y-%m-%d")?);
    }
    let (month, day) =
        raw.trim_start_matches('L').split_once('-').context("年度日期格式为 MM-DD")?;
    lunar::next_annual(today, lunar, month.parse()?, raw.starts_with('L'), day.parse()?)
        .context("纪念日超出有效日期范围")
}

fn trigger(conn: &Connection, cfg: &Config, manual: bool) -> Result<Option<&'static str>> {
    if manual {
        return Ok(Some("manual"));
    }
    let now = Local::now();
    let time = now.format("%H:%M").to_string();
    let day =
        if time >= cfg.digest { now.date_naive() } else { now.date_naive() - Duration::days(1) };
    let last = conn.query_row(
        "SELECT max(started_at) FROM butler_proactive_run WHERE trigger_kind='digest' AND status IN ('quiet','acted','failed')",
        [],
        |r| r.get::<_, Option<i64>>(0),
    )?;
    let due = day
        .and_time(chrono::NaiveTime::parse_from_str(&cfg.digest, "%H:%M")?)
        .and_local_timezone(Local)
        .earliest()
        .context("整理时间无效")?
        .timestamp();
    if last.is_none_or(|v| v < due) {
        return Ok(Some("digest"));
    }
    let last = conn
        .query_row(
            "SELECT max(started_at) FROM butler_proactive_run WHERE trigger_kind IN ('pulse','idle_after_chat','digest','manual')",
            [],
            |r| r.get::<_, Option<i64>>(0),
        )?
        .unwrap_or(0);
    if !cfg.quiet(&time) && now.timestamp() - last >= i64::from(cfg.pulse_hours) * 3600 {
        return Ok(Some("pulse"));
    }
    Ok(Some("idle_after_chat"))
}

pub(super) fn chat_idle_requirements(kind: &str, has_due_work: bool) -> Option<(usize, i64)> {
    if has_due_work || kind == "manual" {
        return None;
    }
    match kind {
        "idle_after_chat" => Some((4, 20 * 60)),
        _ => Some((0, 10 * 60)),
    }
}

fn collect_context_snapshot(
    conn: &Connection,
    cfg: &Config,
    chief: i64,
    rows: &[delta::Source],
) -> Result<(Vec<Value>, Vec<topics::Topic>, Vec<Value>)> {
    let mut memories = Vec::new();
    let mut seen_memory_ids = std::collections::HashSet::new();
    let push_viewer = |memories: &mut Vec<Value>,
                       seen_memory_ids: &mut std::collections::HashSet<i64>,
                       viewer: crate::db::butler_memory::Viewer|
     -> Result<()> {
        for m in crate::db::butler_memory::list(conn, viewer)?.into_iter().take(25) {
            if delta::sensitive(&m.content) || !seen_memory_ids.insert(m.id) {
                continue;
            }
            memories.push(json!({
                "id": m.id,
                "revision": m.revision,
                "scope": m.scope_type,
                "text": m.content,
            }));
        }
        Ok(())
    };
    push_viewer(&mut memories, &mut seen_memory_ids, crate::db::butler_memory::Viewer::Assistant(chief))?;
    let mut visited_viewers = std::collections::HashSet::new();
    for row in rows {
        if row.kind == "butler_group" && visited_viewers.insert((1u8, row.conversation)) {
            push_viewer(&mut memories, &mut seen_memory_ids, crate::db::butler_memory::Viewer::Group(row.conversation))?;
        } else if row.kind == "butler_contact" {
            if let Some(a) = row.assistant {
                if visited_viewers.insert((2u8, a)) {
                    push_viewer(&mut memories, &mut seen_memory_ids, crate::db::butler_memory::Viewer::Assistant(a))?;
                }
            }
        }
        if memories.len() >= 60 {
            break;
        }
    }

    let tracked = topics::active(conn, cfg)?;

    let mut notes_stmt = conn.prepare(
        "SELECT trigger_kind, status, summary, started_at FROM butler_proactive_run
         WHERE summary!='' AND status IN ('acted','quiet','partial') ORDER BY started_at DESC LIMIT 6",
    )?;
    let recent_notes: Vec<Value> = notes_stmt
        .query_map([], |r| {
            Ok(json!({
                "trigger": r.get::<_, String>(0)?,
                "status": r.get::<_, String>(1)?,
                "summary": r.get::<_, String>(2)?,
                "time": r.get::<_, i64>(3)?,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    Ok((memories, tracked, recent_notes))
}

/// 仅用于判断本轮是否有必要启动定时任务巡检（不向提示词注入任务详情，由整理 Agent 主动按需翻看）。
pub(super) fn has_scheduled_task_activity(
    conn: &Connection,
    cfg: &Config,
    kind: &str,
    manual: bool,
) -> Result<bool> {
    if !cfg.scheduled_tasks {
        return Ok(false);
    }
    let has_tables: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='scheduled_task')
            AND EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='scheduled_task_run')",
        [],
        |r| r.get(0),
    )?;
    if !has_tables {
        return Ok(false);
    }
    if manual {
        return Ok(conn.query_row("SELECT EXISTS(SELECT 1 FROM scheduled_task)", [], |r| r.get(0))?);
    }
    if kind == "digest" {
        let last_digest: i64 = conn
            .query_row(
                "SELECT COALESCE(max(started_at), unixepoch() - 86400) FROM butler_proactive_run
                 WHERE trigger_kind='digest' AND status IN ('quiet','acted','partial')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let ran_recently: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM scheduled_task_run WHERE COALESCE(unixepoch(started_time),0) >= ?1)",
            [last_digest],
            |r| r.get(0),
        )?;
        if ran_recently {
            return Ok(true);
        }
        return Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM scheduled_task
             WHERE consecutive_failures >= 2
                OR (is_enabled=0 AND paused_reason IS NOT NULL AND paused_reason NOT IN ('已完成','已手动暂停')))",
            [],
            |r| r.get(0),
        )?);
    }
    if kind == "pulse" {
        let last_check: i64 = conn
            .query_row(
                "SELECT COALESCE(max(started_at), 0) FROM butler_proactive_run
                 WHERE trigger_kind IN ('pulse','digest','manual') AND status IN ('quiet','acted','partial')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        return Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM scheduled_task_run
             WHERE status='failed' AND COALESCE(unixepoch(started_time),0) > ?1)
             OR EXISTS(SELECT 1 FROM scheduled_task
             WHERE (consecutive_failures >= 2
                    OR (is_enabled=0 AND paused_reason IS NOT NULL AND paused_reason NOT IN ('已完成','已手动暂停')))
               AND COALESCE(unixepoch(updated_time),0) > ?1)",
            [last_check],
            |r| r.get(0),
        )?);
    }
    Ok(false)
}

pub(super) async fn light_model(app: &AppHandle, cfg: &Config) -> Result<Option<String>> {
    let state = app.state::<crate::FeatureConfigState>();
    let map = state.config_feature_map.lock().await;
    let configured = |group: &str, key: &str| map.get(group).and_then(|g| g.get(key)).map(|v| v.value.as_str());
    let db = crate::db::llm_db::LLMDatabase::new(app)?;
    let default_light = configured("conversation_summary", crate::api::ai::config::DEFAULT_LIGHT_MODEL_KEY);
    // 统一复用管家辅助模型或全局轻量模型（保留旧版 small_model 兼容）；不再静默回退到昂贵的总管家主力模型。
    for raw in [
        Some(cfg.small_model.as_str()),
        configured("experimental", crate::api::butler_progress::HELPER_MODEL_KEY),
        default_light,
    ]
    .into_iter()
    .flatten()
    {
        if raw.trim().is_empty() {
            continue;
        }
        let (_, id) = raw.rsplit_once("%%").context("轻量模型缺少提供商编号")?;
        let provider = match db.get_llm_provider(id.parse()?) {
            Ok(provider) => provider,
            Err(rusqlite::Error::QueryReturnedNoRows) => continue,
            Err(e) => return Err(e.into()),
        };
        if provider.is_enabled
            && (Some(raw) == default_light || !crate::db::llm_db::is_local_agent_api_type(&provider.api_type))
        {
            return Ok(Some(raw.to_owned()));
        }
    }
    Ok(None)
}

fn enrich_run_trace(
    tx: &Connection,
    run_id: &str,
    sessions: &[i64],
    tier: RunTier,
    tool_calls_total: usize,
) {
    let raw: String = tx
        .query_row("SELECT trace_json FROM butler_proactive_run WHERE id=?1", [run_id], |r| r.get(0))
        .unwrap_or_else(|_| "{}".into());
    let mut doc = serde_json::from_str::<Value>(&raw).unwrap_or_else(|_| json!({}));
    if !doc.is_object() {
        doc = json!({});
    }
    let mut mcp_servers: Vec<String> = Vec::new();
    let mut skills: Vec<String> = Vec::new();
    let push_unique = |list: &mut Vec<String>, item: String| {
        let trimmed = item.trim();
        if !trimmed.is_empty() && !list.iter().any(|x| x == trimmed) && list.len() < 20 {
            list.push(trimmed.to_string());
        }
    };
    for &sid in sessions {
        let Ok(mut stmt) = tx.prepare(
            "SELECT server_name, tool_name, parameters FROM mcp_tool_call WHERE conversation_id=?1 ORDER BY id ASC LIMIT 200",
        ) else {
            break;
        };
        let Ok(rows) = stmt.query_map([sid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        }) else {
            continue;
        };
        for row in rows.flatten() {
            let (server_name, tool_name, params_str) = row;
            if tool_name == "load_skill" {
                if let Ok(v) = serde_json::from_str::<Value>(&params_str) {
                    if let Some(cmd) = v["command"].as_str() {
                        push_unique(&mut skills, cmd.to_string());
                    }
                }
            } else if tool_name == "call_mcp_tool" {
                if let Ok(v) = serde_json::from_str::<Value>(&params_str) {
                    if let Some(srv) = v["server_name"].as_str().or_else(|| v["server"].as_str()) {
                        push_unique(&mut mcp_servers, srv.to_string());
                    }
                }
            } else if !tools::is_proactive_tool(&tool_name)
                && !matches!(tool_name.as_str(), "load_mcp_server" | "load_mcp_tool")
            {
                push_unique(&mut mcp_servers, server_name);
            }
        }
    }
    if let Some(obj) = doc.as_object_mut() {
        obj.insert("tier".to_string(), json!(tier));
        obj.insert("tool_calls_total".to_string(), json!(tool_calls_total));
        if !mcp_servers.is_empty() {
            obj.insert("mcp_servers".to_string(), json!(mcp_servers));
        }
        if !skills.is_empty() {
            obj.insert("skills".to_string(), json!(skills));
        }
    }
    if let Ok(encoded) = serde_json::to_string(&doc) {
        let _ = tx.execute(
            "UPDATE butler_proactive_run SET trace_json=?2 WHERE id=?1",
            params![run_id, encoded],
        );
    }
}

pub async fn run(app: &AppHandle, manual: bool) -> Result<String> {
    run_internal(app, manual, None, None).await
}

pub async fn run_for_watch(app: &AppHandle, watch_id: i64) -> Result<String> {
    run_internal(app, true, Some(watch_id), None).await
}

pub async fn run_for_memory_scope(app: &AppHandle, scope: Scope) -> Result<String> {
    run_internal(app, true, None, Some(scope)).await
}

async fn run_internal(
    app: &AppHandle,
    manual: bool,
    target_watch_id: Option<i64>,
    target_memory_scope: Option<Scope>,
) -> Result<String> {
    let Ok(_guard) = RUN.try_lock() else {
        if manual {
            anyhow::bail!("已有整理正在进行")
        }
        return Ok(String::new());
    };
    if let Err(reason) = crate::api::butler_api::ensure_butler_enabled(app).await {
        if manual {
            anyhow::bail!(reason);
        }
        return Ok(String::new());
    }
    let stored = config(app)?;
    if !stored.enabled && target_memory_scope.is_none() {
        proposal::recover(app).await?;
        if manual {
            anyhow::bail!("请先开启主动整理")
        }
        return Ok(String::new());
    }
    {
        let _owner = super::OWNER_CHANGE.lock().await;
        crate::sync::proactive_owner(app, true).await.map_err(anyhow::Error::msg)?;
    }
    let mut conn = connection(app)?;
    let run_id = uuid::Uuid::new_v4().to_string();
    let result = run_batch(
        app,
        &mut conn,
        stored,
        manual,
        target_watch_id,
        target_memory_scope,
        &run_id,
    )
    .await;
    if let Err(e) = &result {
        let changed = conn.execute(
            "UPDATE butler_proactive_run SET status='failed',summary=?2,finished_at=unixepoch()
             WHERE id=?1 AND status='running'",
            params![run_id, format!("{e:#}")],
        )?;
        if changed > 0 {
            let _ = app.emit("butler_proactive_changed", ());
            cleanup(&mut conn)?;
        }
    }
    result
}

async fn run_batch(
    app: &AppHandle,
    conn: &mut Connection,
    stored: Config,
    manual: bool,
    target_watch_id: Option<i64>,
    target_memory_scope: Option<Scope>,
    run_id: &str,
) -> Result<String> {
    let cfg = super::effective_config(conn, stored.clone())?;
    let interrupted = conn.execute(
        "UPDATE butler_proactive_run SET status='failed',finished_at=unixepoch(),summary='上次整理在提交结果前中断，保留原扫描位置'
         WHERE status='running'",
        [],
    )?;
    if interrupted > 0 {
        let _ = app.emit("butler_proactive_changed", ());
    }
    if let Err(e) = proposal::recover(app).await {
        record_failure(conn, "proposal", &e)?;
    }
    {
        let tx = conn.transaction()?;
        delivery::schedule(&tx, Local::now(), &cfg)?;
        tx.commit()?;
    }
    if cfg.allow_notifications {
        if let Err(e) = delivery::flush(app, conn, &cfg).await {
            record_failure(conn, "delivery", &e)?;
        }
        if let Err(e) = delivery::external(app, &cfg).await {
            record_failure(conn, "feishu", &e)?;
        }
    }
    let now_ts = Local::now().timestamp();
    let Some(base_kind) = trigger(conn, &cfg, manual)? else {
        return Ok(String::new());
    };
    let waking = target_memory_scope.is_none() && topics::pending(conn, &cfg)?;
    let has_due_watches = target_memory_scope.is_none()
        && (target_watch_id.is_some() || watch::has_due(conn, now_ts)?);
    let kind = if target_memory_scope.is_some() {
        "memory_tidy"
    } else if target_watch_id.is_some() {
        "patrol"
    } else if waking && !matches!(base_kind, "digest" | "manual") {
        "milestone"
    } else if has_due_watches && !matches!(base_kind, "digest" | "manual") {
        "patrol"
    } else {
        base_kind
    };
    // 聊后、定期巡检和自动 Watch 巡检优先交由轻量模型多轮全工具侦察；每日复盘、手动整理、专项记忆整理与事项唤醒直达主力深度执行。
    let prefer_light_scout = matches!(kind, "idle_after_chat" | "pulse") || (kind == "patrol" && target_watch_id.is_none());
    let light_selection = if prefer_light_scout {
        light_model(app, &cfg).await?
    } else {
        None
    };
    // 聊后与定期巡检没有配置轻量模型时直接跳过，绝不静默消耗昂贵的主力模型额度。
    if matches!(kind, "idle_after_chat" | "pulse") && light_selection.is_none() {
        return Ok(String::new());
    }
    let deep_cursor = light_selection.is_none();
    if let Some((min_messages, min_idle)) = chat_idle_requirements(kind, waking || has_due_watches || target_memory_scope.is_some()) {
        if !app
            .state::<crate::ConversationActivityManager>()
            .list_running_conversation_ids()
            .await
            .is_empty()
        {
            return Ok(String::new());
        }
        let (pending, latest) = delta::pending(conn, &cfg, deep_cursor)?;
        if pending < min_messages || now_ts - latest < min_idle {
            return Ok(String::new());
        }
    }
    let rows = if target_memory_scope.is_some() {
        Vec::new()
    } else {
        delta::read(conn, &cfg, deep_cursor)?
    };
    let assistant_names = tools::load_assistant_names(app);
    let recent_conversations = if target_memory_scope.is_some() {
        Vec::new()
    } else {
        delta::list_conversations(conn, &cfg, &assistant_names, None, 12)?
    };
    let due_watches = if target_memory_scope.is_some() {
        Vec::new()
    } else if let Some(wid) = target_watch_id {
        match watch::get(conn, wid)? {
            Some(w) if w.status == "active" => vec![w],
            Some(_) => anyhow::bail!("关注对象 #{wid} 已暂停或闭环"),
            None => anyhow::bail!("关注对象 #{wid} 不存在"),
        }
    } else {
        let mut due = watch::due(conn, now_ts, 8)?;
        if due.is_empty() && manual {
            due = watch::list(conn, false)?.into_iter().take(8).collect();
        }
        due
    };
    let main_conv_id = crate::api::butler_api::active_butler_main_conversation_id(app)
        .map_err(anyhow::Error::msg)?;
    let chief_opt: Option<i64> = match main_conv_id {
        Some(main) => conn
            .query_row("SELECT assistant_id FROM conversation WHERE id=?1", [main], |r| r.get(0))
            .ok(),
        None => None,
    };
    let dirty_memory_scopes = if let Some(target_scope) = target_memory_scope {
        let chief_id = chief_opt.context("请先配置总管家主会话")?;
        let mems = crate::db::butler_memory::list_scope(conn, target_scope)?;
        ensure!(!mems.is_empty(), "当前作用域暂无可整理的长期记忆");
        let (st, sid) = memory::scope_key(target_scope);
        let label = match target_scope {
            Scope::Global => "全局记忆".into(),
            Scope::Assistant(id) => {
                let name = assistant_names.get(&id).cloned().unwrap_or_else(|| format!("助手 #{id}"));
                if id == chief_id {
                    format!("总管家「{name}」私有记忆")
                } else {
                    format!("助手「{name}」私有记忆")
                }
            }
            Scope::Group(id) => conn
                .query_row("SELECT name FROM butler_chat_group WHERE id=?1", [id], |r| r.get::<_, String>(0))
                .ok()
                .filter(|s| !s.trim().is_empty())
                .map(|name| format!("群聊「{name}」记忆"))
                .unwrap_or_else(|| format!("群聊 #{id} 记忆")),
        };
        let total_chars: usize = mems.iter().map(|m| m.content.chars().count()).sum();
        vec![memory::DirtyScope {
            scope_type: st.into(),
            scope_id: (sid > 0).then_some(sid),
            label,
            memory_count: mems.len(),
            total_chars,
            last_tidied_at: None,
        }]
    } else if matches!(kind, "digest" | "manual") {
        match chief_opt {
            Some(chief_id) => memory::dirty_scopes(conn, &cfg, chief_id, &assistant_names)?,
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };
    let has_scheduled_activity =
        target_memory_scope.is_none() && has_scheduled_task_activity(conn, &cfg, kind, manual)?;
    let has_work = !rows.is_empty()
        || waking
        || !due_watches.is_empty()
        || !dirty_memory_scopes.is_empty()
        || has_scheduled_activity
        || (manual && !recent_conversations.is_empty());
    if !has_work {
        if kind == "digest" {
            conn.execute(
                "INSERT INTO butler_proactive_run(id,trigger_kind,status,started_at,finished_at,summary)
                 VALUES(?1,'digest','quiet',unixepoch(),unixepoch(),'没有新增对话、记忆改动或待巡检关注对象')",
                [uuid::Uuid::new_v4().to_string()],
            )?;
        }
        return Ok("没有新增对话、记忆改动或待巡检关注对象，已跳过整理".into());
    }
    let chief = chief_opt.context("请先配置总管家主会话")?;
    let (session, due_watches) = {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO conversation(name,assistant_id,conversation_kind,is_hidden_from_normal_chat_list)
             VALUES('管家主动整理',?1,'butler_proactive_run',1)",
            [chief],
        )?;
        let session = tx.last_insert_rowid();
        watch::begin_checks(&tx, &due_watches, run_id, now_ts)?;
        tx.execute(
            "INSERT INTO butler_proactive_run(id,trigger_kind,status,conversation_id,started_at,scanned)
             VALUES(?1,?2,'running',?3,unixepoch(),?4)",
            params![run_id, kind, session, rows.len()],
        )?;
        let due_watches = watch::pending_checks(&tx, run_id)?;
        ensure!(target_watch_id.is_none() || !due_watches.is_empty(), "关注对象已变更，请刷新后重试");
        tx.commit()?;
        (session, due_watches)
    };
    if !due_watches.is_empty() {
        let _ = app.emit("butler_proactive_changed", ());
    }

    let active_watches = watch::list(conn, false)?;
    let (memories, tracked, recent_notes) =
        collect_context_snapshot(conn, &cfg, chief, &rows)?;
    let (waking_stages, waking_items) = if deep_cursor {
        topics::waking_jobs(conn, &cfg, None)?
    } else {
        (Vec::new(), Vec::new())
    };
    let recent_activity = delta::enrich_sources(conn, &rows, &assistant_names);
    let today = Local::now().date_naive();

    let mut used_sessions = vec![session];
    let (tier, output) = if let Some(light_sel) = light_selection {
        let scout_system = prompt::light_scout_prompt(&cfg, kind);
        let scout_input = prompt::user_input(
            today,
            kind,
            &recent_activity,
            &recent_conversations,
            &due_watches,
            &active_watches,
            &memories,
            &dirty_memory_scopes,
            &tracked,
            &recent_notes,
            &waking_items,
            None,
        );
        let scout_out = agent::execute_light_scout(
            app,
            session,
            &light_sel,
            &cfg,
            chief,
            &scout_system,
            &scout_input,
        )
        .await
        .with_context(|| format!("主动整理轻量侦察 {run_id}，会话 #{session}"))?;

        if let Some(handoff) = tools::read_escalation_handoff(conn, session) {
            // 轻量侦察显式要求升级：创建干净的深度会话交由主力整理执行者接力深挖
            let deep_session = {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                tx.execute(
                    "INSERT INTO conversation(name,assistant_id,conversation_kind,is_hidden_from_normal_chat_list)
                     VALUES('管家主动整理（深度）',?1,'butler_proactive_run',1)",
                    [chief],
                )?;
                let sid = tx.last_insert_rowid();
                attach_deep_session(&tx, run_id, sid)?;
                tx.commit()?;
                sid
            };
            used_sessions.push(deep_session);
            let refreshed_watches = watch::list(conn, false)?;
            let remaining_checks = watch::pending_checks(conn, run_id)?;
            let (m2, t2, n2) = collect_context_snapshot(conn, &cfg, chief, &rows)?;
            let deep_system = prompt::system_prompt(&cfg, kind, !dirty_memory_scopes.is_empty());
            let deep_input = prompt::user_input(
                today,
                kind,
                &recent_activity,
                &recent_conversations,
                &remaining_checks,
                &refreshed_watches,
                &m2,
                &dirty_memory_scopes,
                &t2,
                &n2,
                &waking_items,
                Some(&handoff),
            );
            let deep_out = agent::execute(app, deep_session, &cfg, chief, &deep_system, &deep_input)
                .await
                .with_context(|| format!("主动整理深度接力 {run_id}，会话 #{deep_session}"))?;
            (
                RunTier::Escalated,
                agent::ExecutionOutput {
                    final_text: deep_out.final_text,
                    tool_calls_total: scout_out.tool_calls_total + deep_out.tool_calls_total,
                },
            )
        } else {
            (RunTier::LightOnly, scout_out)
        }
    } else {
        let system_prompt = prompt::system_prompt(&cfg, kind, !dirty_memory_scopes.is_empty());
        let user_prompt = prompt::user_input(
            today,
            kind,
            &recent_activity,
            &recent_conversations,
            &due_watches,
            &active_watches,
            &memories,
            &dirty_memory_scopes,
            &tracked,
            &recent_notes,
            &waking_items,
            None,
        );
        let deep_out = agent::execute(app, session, &cfg, chief, &system_prompt, &user_prompt)
            .await
            .with_context(|| format!("主动整理 {run_id}，会话 #{session}"))?;
        (RunTier::DeepOnly, deep_out)
    };

    let summary = (|| -> Result<String> {
        ensure!(config(app)? == stored, "整理期间设置已改变，本批次保留待重新扫描");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        delta::advance(&tx, &rows, tier)?;
        topics::finalize_woken(&tx, &waking_stages)?;
        if !dirty_memory_scopes.is_empty() {
            let tidied_scopes: Vec<Scope> = dirty_memory_scopes
                .iter()
                .filter_map(|s| memory::scope_from_parts(&s.scope_type, s.scope_id).ok())
                .collect();
            memory::mark_scopes_tidied(&tx, &tidied_scopes)?;
        }
        let pending_count = watch::pending_checks(&tx, run_id)?.len();
        enrich_run_trace(&tx, run_id, &used_sessions, tier, output.tool_calls_total);
        let recorded_summary: String = tx
            .query_row("SELECT summary FROM butler_proactive_run WHERE id=?1", [run_id], |r| r.get(0))
            .unwrap_or_default();
        let mut summary = if !recorded_summary.trim().is_empty() {
            recorded_summary
        } else {
            let excerpt: String = output
                .final_text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(240)
                .collect();
            if excerpt.is_empty() || delta::sensitive(&excerpt) {
                format!(
                    "翻看 {} 条新增对话，执行 {} 次工具调用。",
                    rows.len(),
                    output.tool_calls_total
                )
            } else {
                excerpt
            }
        };
        if pending_count > 0 {
            summary.push_str(&format!("\n{pending_count} 个关注对象未取得本轮结果，已安排补查。"));
        }
        let status = if kind == "digest" && delta::pending(&tx, &cfg, true)?.0 > 0 {
            "partial"
        } else if output.tool_calls_total == 0 && waking_stages.is_empty() {
            "quiet"
        } else {
            "acted"
        };
        tx.execute(
            "UPDATE butler_proactive_run SET status=?2,summary=?3,finished_at=unixepoch() WHERE id=?1",
            params![run_id, status, summary],
        )?;
        tx.commit()?;
        if target_watch_id.is_some() && pending_count > 0 {
            return Ok("本轮未取得巡检结果，已安排补查".into());
        }
        Ok(summary)
    })().with_context(|| format!("主动整理提交 {run_id}，会话 #{session}"))?;

    crate::sync::schedule_sync_after_local_change(app);
    let _ = app.emit(crate::api::butler_memory::CHANGED_EVENT, ());
    let _ = app.emit("butler_proactive_changed", ());
    if cfg.allow_notifications {
        if let Err(e) = delivery::flush(app, conn, &cfg).await {
            record_failure(conn, "delivery", &e)?;
        }
        if let Err(e) = delivery::external(app, &cfg).await {
            record_failure(conn, "feishu", &e)?;
        }
    }
    cleanup(conn)?;
    Ok(summary)
}

pub(super) fn record_failure(conn: &Connection, kind: &str, error: &anyhow::Error) -> Result<()> {
    let detail = format!("{error:#}");
    tracing::warn!(kind, "主动管家：{detail}");
    conn.execute(
        "INSERT INTO butler_proactive_run(id,trigger_kind,status,summary,started_at,finished_at)
        SELECT ?1,?2,'failed',?3,unixepoch(),unixepoch() WHERE NOT EXISTS(SELECT 1 FROM butler_proactive_run
        WHERE trigger_kind=?2 AND summary=?3 AND started_at>unixepoch()-3600)",
        params![uuid::Uuid::new_v4().to_string(), kind, detail],
    )?;
    Ok(())
}

/// 切换工具写入的会话时保留侦察入口，深度阶段失败时也能回看两段过程。
pub(super) fn attach_deep_session(conn: &Connection, run_id: &str, session: i64) -> Result<()> {
    conn.execute(
        "UPDATE butler_proactive_run SET
            trace_json=json_set(trace_json,'$.scout_conversation',conversation_id,'$.tier','escalated'),
            conversation_id=?2, summary='' WHERE id=?1",
        params![run_id, session],
    )?;
    Ok(())
}

pub(super) fn cleanup(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS expired_proactive(id INTEGER PRIMARY KEY);
        DELETE FROM expired_proactive;
        INSERT INTO expired_proactive
        WITH retained AS (
            SELECT conversation_id, json_extract(trace_json,'$.scout_conversation') AS scout
            FROM butler_proactive_run WHERE conversation_id IS NOT NULL
            ORDER BY started_at DESC,rowid DESC LIMIT 30
        )
        SELECT id FROM conversation
        WHERE conversation_kind='butler_proactive_run'
        AND id NOT IN (SELECT conversation_id FROM retained UNION SELECT scout FROM retained WHERE scout IS NOT NULL);
        INSERT INTO conversation(name,conversation_kind,is_hidden_from_normal_chat_list)
        SELECT '管家预研简报','butler_proactive_brief',1 WHERE EXISTS(SELECT 1 FROM message m WHERE m.conversation_id IN (SELECT id FROM expired_proactive) AND m.id IN
        (SELECT prep_message_id FROM butler_proactive_item UNION SELECT brief_message_id FROM butler_proactive_delivery_queue))
        AND NOT EXISTS(SELECT 1 FROM conversation WHERE conversation_kind='butler_proactive_brief');
        UPDATE message SET conversation_id=(SELECT min(id) FROM conversation WHERE conversation_kind='butler_proactive_brief')
        WHERE conversation_id IN (SELECT id FROM expired_proactive) AND id IN (SELECT prep_message_id FROM butler_proactive_item UNION SELECT brief_message_id FROM butler_proactive_delivery_queue);
        DELETE FROM message WHERE conversation_id IN (SELECT id FROM expired_proactive);
        DELETE FROM conversation WHERE id IN (SELECT id FROM expired_proactive) AND conversation_kind='butler_proactive_run';
        UPDATE butler_proactive_run SET conversation_id=NULL,trace_json=json_remove(trace_json,'$.scout_conversation')
        WHERE conversation_id IN (SELECT id FROM expired_proactive);",
    )?;
    tx.commit()?;
    Ok(())
}
