//! 持续关注清单（Watchlist）：追踪 MR/PR、代码仓库、推进中的项目、外部线索等需要周期性核查状态的对象。
//!
//! 与按日历日期触发的 `butler_proactive_item` 不同，Watch 以“状态快照 + 巡检间隔”驱动：
//! 到点自动唤醒后台巡检，对比外部真实状态与 `last_state_json`，仅在发现实质变化或风险时打扰用户，
//! 并在目标闭环（例如 PR 已合并/关闭）后自动标记为 `resolved`。
use super::delta;
use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub const VALID_KINDS: &[&str] = &["pr_mr", "repo", "project", "external_thread", "custom"];
pub const VALID_STATUSES: &[&str] = &["active", "paused", "resolved"];
pub const DEFAULT_INTERVAL_HOURS: u32 = 6;
pub const MAX_INTERVAL_HOURS: u32 = 168;
const RETRY_SECONDS: i64 = 15 * 60;

#[derive(Debug, Clone, Serialize)]
pub struct Watch {
    pub id: i64,
    pub uuid: String,
    pub watch_kind: String,
    pub title: String,
    pub target_ref: String,
    pub check_instruction: String,
    pub check_interval_hours: u32,
    pub next_check_at: i64,
    pub last_checked_at: Option<i64>,
    pub check_status: Option<String>,
    pub last_state_json: String,
    pub last_summary: String,
    pub status: String,
    pub source_conversation_id: Option<i64>,
    pub source_message_id: Option<i64>,
    pub owner_assistant_id: Option<i64>,
    pub revision: i64,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pending_notices: Vec<serde_json::Value>,
}

fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Watch> {
    Ok(Watch {
        id: r.get(0)?,
        uuid: r.get(1)?,
        watch_kind: r.get(2)?,
        title: r.get(3)?,
        target_ref: r.get(4)?,
        check_instruction: r.get(5)?,
        check_interval_hours: r.get(6)?,
        next_check_at: r.get(7)?,
        last_checked_at: r.get(8)?,
        last_state_json: r.get(9)?,
        last_summary: r.get(10)?,
        status: r.get(11)?,
        source_conversation_id: r.get(12)?,
        source_message_id: r.get(13)?,
        owner_assistant_id: r.get(14)?,
        revision: r.get(15)?,
        created_at: r.get(16)?,
        updated_at: r.get(17)?,
        check_status: r.get(18)?,
        pending_notices: serde_json::from_str(&r.get::<_, String>(19)?)
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(19, rusqlite::types::Type::Text, Box::new(e)))?,
    })
}

const SELECT_COLS: &str = "id,uuid,watch_kind,title,target_ref,check_instruction,check_interval_hours,
    next_check_at,last_checked_at,last_state_json,last_summary,status,
    source_conversation_id,source_message_id,owner_assistant_id,revision,created_at,updated_at,
    CASE WHEN pending_check_run IS NULL THEN NULL
         WHEN EXISTS(SELECT 1 FROM butler_proactive_run WHERE id=pending_check_run AND status='running')
         THEN 'checking' ELSE 'retry' END,
    (SELECT json_group_array(json_object('notice_id',q.id,'title',i.title,
        'summary',coalesce(nullif(q.summary,''),i.detail)))
     FROM butler_proactive_watch_notice n JOIN butler_proactive_delivery_queue q ON q.id=n.queue_id
     JOIN butler_proactive_item i ON i.id=q.item_id
     WHERE n.watch_uuid=butler_proactive_watch.uuid AND i.status='active'
       AND q.status='queued' AND q.delivered_at IS NULL)";

// 调整巡检间隔或原样刷新快照也会增加 revision，不应因此丢弃仍有效的提醒。
pub(super) fn snapshot_hash(status: &str, state: &str, summary: &str) -> Vec<u8> {
    Sha256::new().chain_update(status).chain_update([0]).chain_update(state)
        .chain_update([0]).chain_update(summary).finalize().to_vec()
}

pub(super) fn bind_notice(tx: &Transaction<'_>, queue: i64, watch: &Watch) -> Result<()> {
    let inserted = tx.execute(
        "INSERT INTO butler_proactive_watch_notice(queue_id,watch_uuid,snapshot_hash)
         SELECT ?1,uuid,?2 FROM butler_proactive_watch WHERE uuid=?3 AND revision=?4 AND status!='paused'
         ON CONFLICT(queue_id) DO UPDATE SET snapshot_hash=excluded.snapshot_hash
         WHERE watch_uuid=excluded.watch_uuid",
        params![queue, snapshot_hash(&watch.status, &watch.last_state_json, &watch.last_summary), watch.uuid, watch.revision],
    )?;
    ensure!(inserted == 1, "关注对象已变化，请重新核查");
    Ok(())
}

pub(super) fn confirm_notices(tx: &Transaction<'_>, watch: &Watch, ids: &[serde_json::Value]) -> Result<()> {
    // 旧编号或另一对象的编号不能保留，也不能让刚核实的新进展随事务回滚。
    if watch.status != "active" {
        return Ok(());
    }
    let hash = snapshot_hash(&watch.status, &watch.last_state_json, &watch.last_summary);
    for notice in &watch.pending_notices {
        if ids.contains(&notice["notice_id"]) {
            tx.execute("UPDATE butler_proactive_watch_notice SET snapshot_hash=?1 WHERE watch_uuid=?2 AND queue_id=?3",
                params![hash, watch.uuid, notice["notice_id"].as_i64()])?;
        }
    }
    Ok(())
}

pub fn list(conn: &Connection, include_closed: bool) -> Result<Vec<Watch>> {
    let where_clause = if include_closed { "" } else { "WHERE status='active'" };
    let mut stmt = conn.prepare(&format!(
        "SELECT {SELECT_COLS} FROM butler_proactive_watch {where_clause}
         ORDER BY CASE status WHEN 'active' THEN 0 WHEN 'paused' THEN 1 ELSE 2 END, updated_at DESC, id DESC LIMIT 100"
    ))?;
    let rows = stmt.query_map([], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<Watch>> {
    Ok(conn
        .query_row(&format!("SELECT {SELECT_COLS} FROM butler_proactive_watch WHERE id=?1"), [id], from_row)
        .optional()?)
}

pub fn due(conn: &Connection, now_ts: i64, limit: usize) -> Result<Vec<Watch>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {SELECT_COLS} FROM butler_proactive_watch
         WHERE status='active' AND next_check_at<=?1
         ORDER BY next_check_at ASC, id ASC LIMIT ?2"
    ))?;
    let rows = stmt
        .query_map(params![now_ts, limit as i64], from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn has_due(conn: &Connection, now_ts: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM butler_proactive_watch WHERE status='active' AND next_check_at<=?1)",
        [now_ts],
        |r| r.get(0),
    )?)
}

/// 调用模型前预留补查时间，运行中断时也能继续核查。
pub fn begin_checks(tx: &Transaction<'_>, watches: &[Watch], run_id: &str, now_ts: i64) -> Result<()> {
    for watch in watches {
        tx.execute(
            "UPDATE butler_proactive_watch SET pending_check_run=?1,
                 next_check_at=CASE WHEN next_check_at>?2 THEN min(next_check_at,?3) ELSE ?3 END
             WHERE uuid=?4 AND revision=?5 AND status='active'",
            params![run_id, now_ts, now_ts + RETRY_SECONDS, watch.uuid, watch.revision],
        )?;
    }
    Ok(())
}

pub fn pending_checks(conn: &Connection, run_id: &str) -> Result<Vec<Watch>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {SELECT_COLS} FROM butler_proactive_watch WHERE pending_check_run=?1 ORDER BY next_check_at,id"
    ))?;
    let watches = stmt.query_map([run_id], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(watches)
}

#[derive(Clone, Copy, Default)]
pub struct CheckResult<'a> {
    state: Option<&'a str>,
    summary: Option<&'a str>,
}

impl<'a> CheckResult<'a> {
    pub fn new(state: Option<&'a str>, summary: Option<&'a str>) -> Result<Self> {
        let mut state = state.map(str::trim).filter(|s| !s.is_empty());
        if let Some(raw) = state {
            ensure!(raw.chars().count() <= 16_000, "状态快照不能超过 16000 字");
            let value: serde_json::Value = serde_json::from_str(raw).context("last_state_json 必须是合法 JSON")?;
            if value.is_null() || value.as_object().is_some_and(|v| v.is_empty())
                || value.as_str().is_some_and(|s| s.trim().is_empty())
            {
                state = None;
            }
        }
        Ok(Self { state, summary: summary.map(str::trim).filter(|s| !s.is_empty()) })
    }

    pub fn reported(&self) -> bool {
        self.state.is_some() || self.summary.is_some()
    }
}

pub struct UpsertWatchInput<'a> {
    pub watch_kind: &'a str,
    pub title: &'a str,
    pub target_ref: &'a str,
    pub check_instruction: &'a str,
    pub check_interval_hours: u32,
    pub result: CheckResult<'a>,
    pub source_conversation_id: Option<i64>,
    pub source_message_id: Option<i64>,
    pub owner_assistant_id: Option<i64>,
    pub check_immediately: bool,
}

fn validate_text_fields(title: &str, target_ref: &str, instruction: &str, state_json: &str, summary: &str) -> Result<()> {
    ensure!(!title.trim().is_empty() && title.chars().count() <= 300, "关注标题不能为空且不能超过 300 字");
    ensure!(!target_ref.trim().is_empty() && target_ref.chars().count() <= 500, "关注目标标识不能为空且不能超过 500 字");
    ensure!(instruction.chars().count() <= 2000, "巡检说明不能超过 2000 字");
    ensure!(state_json.chars().count() <= 16_000, "状态快照不能超过 16000 字");
    ensure!(summary.chars().count() <= 1000, "状态摘要不能超过 1000 字");
    ensure!(
        ![title, target_ref, instruction, state_json, summary].iter().any(|s| delta::sensitive(s)),
        "关注内容含疑似敏感凭据，禁止保存"
    );
    Ok(())
}

pub fn upsert(tx: &Transaction<'_>, now_ts: i64, input: UpsertWatchInput<'_>) -> Result<(Watch, bool)> {
    ensure!(VALID_KINDS.contains(&input.watch_kind), "不支持的关注类型：{}", input.watch_kind);
    let interval = input.check_interval_hours.clamp(1, MAX_INTERVAL_HOURS);
    let state_json = input.result.state.unwrap_or("{}");
    let summary = input.result.summary.unwrap_or("");
    validate_text_fields(input.title, input.target_ref, input.check_instruction, state_json, summary)?;

    let next_check = if input.check_immediately {
        now_ts
    } else {
        now_ts + i64::from(interval) * 3600
    };
    let last_checked = input.result.reported().then_some(now_ts);

    let existing: Option<(i64, String)> = tx
        .query_row(
            "SELECT id, status FROM butler_proactive_watch WHERE watch_kind=?1 AND target_ref=?2",
            params![input.watch_kind, input.target_ref.trim()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;

    let (id, created) = if let Some((existing_id, status)) = existing {
        ensure!(status == "active" || last_checked.is_none(), "关注对象已暂停或闭环，请先恢复关注");
        tx.execute(
            "UPDATE butler_proactive_watch
             SET title=?2,
                 check_instruction=CASE WHEN ?3!='' THEN ?3 ELSE check_instruction END,
                 check_interval_hours=?4,
                 next_check_at=CASE WHEN ?6 IS NOT NULL OR ?13 OR status!='active' THEN ?5 ELSE next_check_at END,
                 pending_check_run=CASE WHEN ?6 IS NULL AND status='active' THEN pending_check_run END,
                 last_checked_at=COALESCE(?6, last_checked_at),
                 last_state_json=CASE WHEN ?7!='{}' THEN ?7 ELSE last_state_json END,
                 last_summary=CASE WHEN ?8!='' THEN ?8 ELSE last_summary END,
                 source_conversation_id=COALESCE(?9, source_conversation_id),
                 source_message_id=COALESCE(?10, source_message_id),
                 owner_assistant_id=COALESCE(?11, owner_assistant_id),
                 status='active',
                 revision=revision+1,
                 updated_at=?12
             WHERE id=?1",
            params![
                existing_id,
                input.title.trim(),
                input.check_instruction.trim(),
                interval,
                next_check,
                last_checked,
                state_json,
                summary,
                input.source_conversation_id,
                input.source_message_id,
                input.owner_assistant_id,
                now_ts,
                input.check_immediately,
            ],
        )?;
        (existing_id, false)
    } else {
        let uuid = uuid::Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO butler_proactive_watch(
                uuid,watch_kind,title,target_ref,check_instruction,check_interval_hours,
                next_check_at,last_checked_at,last_state_json,last_summary,status,
                source_conversation_id,source_message_id,owner_assistant_id,revision,created_at,updated_at
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'active',?11,?12,?13,1,?14,?14)",
            params![
                uuid,
                input.watch_kind,
                input.title.trim(),
                input.target_ref.trim(),
                input.check_instruction.trim(),
                interval,
                next_check,
                last_checked,
                state_json,
                summary,
                input.source_conversation_id,
                input.source_message_id,
                input.owner_assistant_id,
                now_ts,
            ],
        )?;
        (tx.last_insert_rowid(), true)
    };
    let watch = tx.query_row(
        &format!("SELECT {SELECT_COLS} FROM butler_proactive_watch WHERE id=?1"),
        [id],
        from_row,
    )?;
    Ok((watch, created))
}

pub struct UpdateWatchInput<'a> {
    pub id: i64,
    pub revision: i64,
    pub title: Option<&'a str>,
    pub check_instruction: Option<&'a str>,
    pub check_interval_hours: Option<u32>,
    pub result: CheckResult<'a>,
    pub status: Option<&'a str>,
}

pub fn update(tx: &Transaction<'_>, now_ts: i64, input: UpdateWatchInput<'_>) -> Result<Watch> {
    let current = tx
        .query_row(
            &format!("SELECT {SELECT_COLS} FROM butler_proactive_watch WHERE id=?1"),
            [input.id],
            from_row,
        )
        .optional()?
        .with_context(|| format!("关注对象 #{} 不存在", input.id))?;
    ensure!(current.revision == input.revision, "关注对象版本已变更，请先刷新");

    let new_title = input.title.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&current.title);
    let new_instruction = input.check_instruction.map(str::trim).unwrap_or(&current.check_instruction);
    let new_interval = input.check_interval_hours.unwrap_or(current.check_interval_hours).clamp(1, MAX_INTERVAL_HOURS);
    let new_state = input.result.state.unwrap_or(&current.last_state_json);
    let new_summary = input.result.summary.unwrap_or(&current.last_summary);
    let new_status = input.status.unwrap_or(&current.status);
    ensure!(VALID_STATUSES.contains(&new_status), "无效的关注状态：{new_status}");
    validate_text_fields(new_title, &current.target_ref, new_instruction, new_state, new_summary)?;
    let checked = input.result.reported();
    let new_last_checked = if checked { Some(now_ts) } else { current.last_checked_at };
    let new_next_check = if new_status != "active" {
        current.next_check_at
    } else if checked {
        now_ts + i64::from(new_interval) * 3600
    } else if current.status != "active" {
        now_ts
    } else {
        current.next_check_at
    };

    tx.execute(
        "UPDATE butler_proactive_watch
         SET title=?2, check_instruction=?3, check_interval_hours=?4,
             next_check_at=?5, last_checked_at=?6, last_state_json=?7, last_summary=?8,
             status=?9, revision=revision+1, updated_at=?10,
             pending_check_run=CASE WHEN NOT ?12 AND ?9='active' THEN pending_check_run END
         WHERE id=?1 AND revision=?11",
        params![
            input.id,
            new_title,
            new_instruction,
            new_interval,
            new_next_check,
            new_last_checked,
            new_state,
            new_summary,
            new_status,
            now_ts,
            input.revision,
            checked,
        ],
    )?;
    let updated = tx.query_row(
        &format!("SELECT {SELECT_COLS} FROM butler_proactive_watch WHERE id=?1"),
        [input.id],
        from_row,
    )?;
    Ok(updated)
}

pub fn apply_action(tx: &Transaction<'_>, now_ts: i64, id: i64, revision: i64, action: &str) -> Result<()> {
    let changed = match action {
        "pause" => tx.execute(
            "UPDATE butler_proactive_watch SET status='paused', pending_check_run=NULL, revision=revision+1, updated_at=?3
             WHERE id=?1 AND revision=?2",
            params![id, revision, now_ts],
        )?,
        "resume" | "check_now" => tx.execute(
            "UPDATE butler_proactive_watch SET status='active', next_check_at=?3, pending_check_run=NULL, revision=revision+1, updated_at=?3
             WHERE id=?1 AND revision=?2",
            params![id, revision, now_ts],
        )?,
        "resolve" => tx.execute(
            "UPDATE butler_proactive_watch SET status='resolved', pending_check_run=NULL, revision=revision+1, updated_at=?3
             WHERE id=?1 AND revision=?2",
            params![id, revision, now_ts],
        )?,
        "delete" => tx.execute(
            "DELETE FROM butler_proactive_watch WHERE id=?1 AND revision=?2",
            params![id, revision],
        )?,
        other => bail!("不支持的关注对象操作：{other}"),
    };
    ensure!(changed == 1, "关注对象不存在或版本已变更，请刷新后重试");
    Ok(())
}
