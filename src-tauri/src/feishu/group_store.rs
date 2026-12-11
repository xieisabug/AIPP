//! 飞书群与管家群的绑定记录（仅本机，不参与同步：飞书长连接也只在本机运行）。
//!
//! - `feishu_group_binding`：一个飞书群只对接一个管家群，反之亦然。`mirrored_through`
//!   是已经处理到的群消息本地行号（`butler_chat_group_message.id`）。用行号而不是 `seq`，
//!   因为跨设备同步来的消息 `seq` 可能稀疏、乱序，而本地行号只增不减。
//! - `feishu_group_message`：飞书消息与群消息的对应关系，用来把飞书里的“回复某张卡片”
//!   还原成引用，把成员的引用还原成飞书 reply，以及给入站消息去重。
use anyhow::{bail, Result};
use rusqlite::{params, Connection, OptionalExtension};

use crate::db::butler_group::{self as group, Message};

pub(crate) fn schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS feishu_group_binding (
            chat_id TEXT PRIMARY KEY,
            group_id INTEGER NOT NULL UNIQUE REFERENCES butler_chat_group(id) ON DELETE CASCADE,
            mirrored_through INTEGER NOT NULL DEFAULT 0,
            status_message_id TEXT,
            status_state TEXT,
            bound_by TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );
        CREATE TABLE IF NOT EXISTS feishu_group_menu (
            chat_id TEXT PRIMARY KEY REFERENCES feishu_group_binding(chat_id) ON DELETE CASCADE,
            app_id TEXT NOT NULL,
            generation TEXT NOT NULL UNIQUE,
            state TEXT NOT NULL DEFAULT '{}'
        );
        CREATE TABLE IF NOT EXISTS feishu_group_message (
            external_message_id TEXT PRIMARY KEY,
            group_id INTEGER NOT NULL REFERENCES butler_chat_group(id) ON DELETE CASCADE,
            seq INTEGER NOT NULL,
            direction TEXT NOT NULL CHECK(direction IN ('inbound','outbound')),
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );
        CREATE INDEX IF NOT EXISTS idx_feishu_group_message_seq ON feishu_group_message(group_id, seq);",
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Binding {
    pub chat_id: String,
    pub group_id: i64,
    pub mirrored_through: i64,
    pub status_message_id: Option<String>,
    pub status_state: Option<String>,
    pub bound_by: String,
}

const BINDING_COLUMNS: &str = "chat_id,group_id,mirrored_through,status_message_id,status_state,bound_by";

fn binding_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Binding> {
    Ok(Binding {
        chat_id: r.get(0)?,
        group_id: r.get(1)?,
        mirrored_through: r.get(2)?,
        status_message_id: r.get(3)?,
        status_state: r.get(4)?,
        bound_by: r.get(5)?,
    })
}

pub(crate) fn binding_for_chat(conn: &Connection, chat_id: &str) -> Result<Option<Binding>> {
    Ok(conn
        .query_row(&format!("SELECT {BINDING_COLUMNS} FROM feishu_group_binding WHERE chat_id=?1"), [chat_id], binding_row)
        .optional()?)
}

pub(crate) fn binding_for_group(conn: &Connection, group_id: i64) -> Result<Option<Binding>> {
    Ok(conn
        .query_row(&format!("SELECT {BINDING_COLUMNS} FROM feishu_group_binding WHERE group_id=?1"), [group_id], binding_row)
        .optional()?)
}

pub(crate) fn bound_groups(conn: &Connection) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare("SELECT group_id FROM feishu_group_binding ORDER BY group_id")?;
    let rows = stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?;
    Ok(rows)
}

/// 绑定后只同步之后的新消息，不把群里的历史一次性倒进飞书。
pub(crate) fn bind(conn: &Connection, chat_id: &str, group_id: i64, bound_by: &str) -> Result<Binding> {
    let room = group::get(conn, group_id)?;
    if let Some(existing) = binding_for_chat(conn, chat_id)? {
        if existing.group_id == group_id {
            return Ok(existing);
        }
        let other = group::get(conn, existing.group_id).map(|g| g.name).unwrap_or_else(|_| format!("#{}", existing.group_id));
        bail!("这个飞书群已经对接了管家群「{other}」，请先在群里发送 /unbind 解绑");
    }
    if binding_for_group(conn, group_id)?.is_some() {
        bail!("管家群「{}」已经对接了另一个飞书群，请先在 AIPP 的群聊信息里解除同步", room.name);
    }
    let through: i64 = conn.query_row(
        "SELECT coalesce(max(id),0) FROM butler_chat_group_message WHERE group_id=?1",
        [group_id],
        |r| r.get(0),
    )?;
    conn.execute(
        "INSERT INTO feishu_group_binding(chat_id,group_id,mirrored_through,bound_by) VALUES(?1,?2,?3,?4)",
        params![chat_id, group_id, through, bound_by],
    )?;
    Ok(binding_for_chat(conn, chat_id)?.expect("binding was just inserted"))
}

/// 解除绑定并清掉消息对应关系；返回原来的绑定。
pub(crate) fn unbind_group(conn: &Connection, group_id: i64) -> Result<Option<Binding>> {
    let existing = binding_for_group(conn, group_id)?;
    if existing.is_some() {
        conn.execute("DELETE FROM feishu_group_binding WHERE group_id=?1", [group_id])?;
        conn.execute("DELETE FROM feishu_group_message WHERE group_id=?1", [group_id])?;
    }
    Ok(existing)
}

/// 还没同步到飞书的群消息（按本地行号排序），连同各自的行号。
pub(crate) fn pending_messages(conn: &Connection, group_id: i64, after_id: i64, limit: usize) -> Result<Vec<(i64, Message)>> {
    let mut stmt = conn.prepare(
        "SELECT id,seq FROM butler_chat_group_message WHERE group_id=?1 AND id>?2 ORDER BY id LIMIT ?3",
    )?;
    let rows = stmt
        .query_map(params![group_id, after_id, limit as i64], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter().map(|(id, seq)| Ok((id, group::message(conn, group_id, seq)?))).collect()
}

/// 积压条数（用于离线太久时只补最近的消息）。
pub(crate) fn pending_count(conn: &Connection, group_id: i64, after_id: i64) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT count(*) FROM butler_chat_group_message WHERE group_id=?1 AND id>?2",
        params![group_id, after_id],
        |r| r.get(0),
    )?)
}

/// 只往前推进，避免并发的旧结果把水位线拉回去。
pub(crate) fn advance(conn: &Connection, group_id: i64, through_id: i64) -> Result<()> {
    conn.execute(
        "UPDATE feishu_group_binding SET mirrored_through=max(mirrored_through,?2) WHERE group_id=?1",
        params![group_id, through_id],
    )?;
    Ok(())
}

/// 跳过积压：直接把水位线移到倒数第 `keep` 条之前，返回跳过的条数。
pub(crate) fn skip_backlog(conn: &Connection, group_id: i64, after_id: i64, keep: usize) -> Result<i64> {
    let total = pending_count(conn, group_id, after_id)?;
    let skipped = total - keep as i64;
    if skipped <= 0 {
        return Ok(0);
    }
    let through: i64 = conn.query_row(
        "SELECT id FROM butler_chat_group_message WHERE group_id=?1 AND id>?2 ORDER BY id LIMIT 1 OFFSET ?3",
        params![group_id, after_id, skipped - 1],
        |r| r.get(0),
    )?;
    advance(conn, group_id, through)?;
    Ok(skipped)
}

pub(crate) fn record_message(conn: &Connection, external_message_id: &str, group_id: i64, seq: i64, direction: &str) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO feishu_group_message(external_message_id,group_id,seq,direction) VALUES(?1,?2,?3,?4)",
        params![external_message_id, group_id, seq, direction],
    )?;
    Ok(())
}

pub(crate) fn seq_for_external(conn: &Connection, group_id: i64, external_message_id: &str) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT seq FROM feishu_group_message WHERE group_id=?1 AND external_message_id=?2",
            params![group_id, external_message_id],
            |r| r.get(0),
        )
        .optional()?)
}

/// Recover a post committed just before the process stopped recording its Feishu ID.
pub(super) fn already_received(conn: &Connection, group_id: i64, id: &str, request_key: &str) -> Result<bool> {
    if seq_for_external(conn, group_id, id)?.is_some() { return Ok(true); }
    let seq = conn.query_row("SELECT seq FROM butler_chat_group_message WHERE group_id=?1 AND request_key=?2",
        params![group_id, request_key], |r| r.get(0)).optional()?;
    if let Some(seq) = seq {
        record_message(conn, id, group_id, seq, "inbound")?;
        return Ok(true);
    }
    Ok(false)
}

/// 一条群消息在飞书里对应的消息；长回复拆成多张卡片时取第一张。
pub(crate) fn external_for_seq(conn: &Connection, group_id: i64, seq: i64) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT external_message_id FROM feishu_group_message WHERE group_id=?1 AND seq=?2 ORDER BY rowid LIMIT 1",
            params![group_id, seq],
            |r| r.get(0),
        )
        .optional()?)
}

pub(crate) fn set_status_card(conn: &Connection, group_id: i64, message_id: Option<&str>, state: Option<&str>) -> Result<()> {
    conn.execute(
        "UPDATE feishu_group_binding SET status_message_id=?2,status_state=?3 WHERE group_id=?1",
        params![group_id, message_id, state],
    )?;
    Ok(())
}

/// 群里此刻的进展：正在回复的成员、接下来要回复的成员、讨论轮次、是否在安排谁来回复。
/// 等用户确认是否继续接力的回复不算进行中，否则进度卡片会一直停在“接下来”。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Activity {
    pub running: Vec<String>,
    pub queued: Vec<String>,
    pub round: Option<(i64, i64)>,
    pub routing: bool,
}

impl Activity {
    pub fn busy(&self) -> bool {
        self.routing || !self.running.is_empty() || !self.queued.is_empty()
    }

    /// 多人同时回复或多轮讨论时值得马上显示进度。
    pub fn crowded(&self) -> bool {
        self.round.is_some() || self.running.len() + self.queued.len() > 1
    }

    /// 内容变化时才更新飞书卡片。
    pub fn signature(&self) -> String {
        let round = self.round.map(|(r, n)| format!("{r}/{n}")).unwrap_or_default();
        format!("run:{}|next:{}|round:{round}|routing:{}", self.running.join(","), self.queued.join(","), self.routing)
    }
}

pub(crate) fn activity(conn: &Connection, group_id: i64) -> Result<Activity> {
    let mut stmt = conn.prepare(
        "SELECT m.name,t.state,t.round,t.rounds FROM butler_chat_group_turn t
         JOIN butler_chat_group_member m ON m.id=t.member_id
         WHERE t.group_id=?1 AND (t.state='running' OR (t.state='queued' AND t.relay_confirmation_seq IS NULL))
         ORDER BY t.id",
    )?;
    let rows = stmt
        .query_map([group_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut activity = Activity { routing: group::has_pending_route(conn, group_id)?, ..Default::default() };
    for (name, state, round, rounds) in rows {
        if rounds > 1 && activity.round.is_none_or(|(current, _)| round < current) {
            activity.round = Some((round, rounds));
        }
        let list = if state == "running" { &mut activity.running } else { &mut activity.queued };
        if !list.contains(&name) {
            list.push(name);
        }
    }
    let running = activity.running.clone();
    activity.queued.retain(|name| !running.contains(name));
    Ok(activity)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MemberChat {
    /// 成员所在群对接的飞书群；群未对接时为 `None`。
    pub chat_id: Option<String>,
    pub name: String,
    pub assistant_id: i64,
}

/// 群成员执行会话所在的群；不是群成员会话时为 `None`。
pub(crate) fn member_chat(conn: &Connection, conversation_id: i64) -> Result<Option<MemberChat>> {
    Ok(conn
        .query_row(
            "SELECT b.chat_id,m.name,m.assistant_id FROM butler_chat_group_member m
             LEFT JOIN feishu_group_binding b ON b.group_id=m.group_id
             WHERE m.conversation_id=?1",
            [conversation_id],
            |r| Ok(MemberChat { chat_id: r.get(0)?, name: r.get(1)?, assistant_id: r.get(2)? }),
        )
        .optional()?)
}

/// 这条成员回复属于多轮讨论的第几轮（普通回复返回 `None`）。
pub(crate) fn discussion_round(conn: &Connection, group_id: i64, seq: i64) -> Result<Option<(i64, i64)>> {
    Ok(conn
        .query_row(
            "SELECT round,rounds FROM butler_chat_group_turn WHERE group_id=?1 AND reply_seq=?2 AND rounds>1",
            params![group_id, seq],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

#[cfg(test)]
#[path = "group_store_tests.rs"]
mod tests;
