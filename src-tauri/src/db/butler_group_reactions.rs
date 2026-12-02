//! 群消息表情。每次实际改变记录一项操作，两台离线设备可以独立点选。
//! 同一成员、消息、表情只取最新修订；并发的同一修订按时间和操作 UUID 确定顺序。
use std::collections::HashMap;
use std::sync::LazyLock;

use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::butler_group::Message;

pub(crate) const SYNC_TYPE: &str = "conversation.group_reaction";
pub(crate) const ASSET_TYPE: &str = "conversation.group_emoji";

pub(super) fn schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS butler_group_emoji (
        id INTEGER PRIMARY KEY AUTOINCREMENT, emoji_key TEXT NOT NULL UNIQUE, name TEXT NOT NULL, image TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS butler_group_reaction (
        id INTEGER PRIMARY KEY AUTOINCREMENT, operation_id TEXT NOT NULL UNIQUE,
        message_id INTEGER NOT NULL REFERENCES butler_chat_group_message(id) ON DELETE CASCADE,
        actor_key TEXT NOT NULL, assistant_id INTEGER, name TEXT NOT NULL, emoji TEXT NOT NULL,
        active INTEGER NOT NULL CHECK(active IN (0,1)), revision INTEGER NOT NULL CHECK(revision>0),
        reacted_at TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS idx_group_reaction_latest ON butler_group_reaction
            (message_id,actor_key,emoji,revision DESC,reacted_at DESC,operation_id DESC);
        CREATE VIEW IF NOT EXISTS butler_group_current_reaction AS
            SELECT r.* FROM butler_group_reaction r WHERE NOT EXISTS (
                SELECT 1 FROM butler_group_reaction n WHERE n.message_id=r.message_id
                AND n.actor_key=r.actor_key AND n.emoji=r.emoji
                AND (n.revision,n.reacted_at,n.operation_id)>(r.revision,r.reacted_at,r.operation_id));
        CREATE TRIGGER IF NOT EXISTS group_reaction_cleanup AFTER DELETE ON butler_chat_group_message BEGIN
            DELETE FROM butler_group_reaction WHERE message_id=OLD.id;
        END;")
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Count {
    pub emoji: String,
    pub count: i64,
    pub mine: bool,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Summary {
    /// Local insertion order protects fresh UI updates from older page reads.
    pub version: i64,
    pub items: Vec<Count>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Update {
    pub group_id: i64,
    pub seq: i64,
    pub reactions: Summary,
}

#[derive(Debug, Serialize)]
pub struct Detail {
    pub id: String,
    pub emoji: String,
    pub mine: bool,
    pub name: String,
    pub assistant_id: Option<i64>,
    pub reacted_at: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberRequest {
    pub emoji: String,
    pub seq: Option<i64>,
    pub active: Option<bool>,
}

pub(crate) static DEFAULTS: LazyLock<Vec<String>> = LazyLock::new(||
    serde_json::from_str(include_str!("../../../src/data/group-reaction-defaults.json")).expect("bundled reaction defaults"));

#[derive(Serialize, Clone, Debug)]
pub struct CustomEmoji {
    pub key: String,
    pub name: String,
    pub image: String,
}

pub fn assets(conn: &Connection) -> Result<Vec<CustomEmoji>> {
    let mut stmt = conn.prepare("SELECT emoji_key,name,image FROM butler_group_emoji ORDER BY id")?;
    let rows = stmt.query_map([], |r| Ok(CustomEmoji { key:r.get(0)?, name:r.get(1)?, image:r.get(2)? }))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn member_catalog(conn: &Connection, conversation: i64) -> Result<serde_json::Value> {
    let active: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM butler_chat_group_member WHERE conversation_id=?1 AND active=1)",
        [conversation], |r| r.get(0))?;
    ensure!(active, "只有在群成员可以读取表情列表");
    let mut stmt = conn.prepare("SELECT emoji_key,name FROM butler_group_emoji ORDER BY id")?;
    let custom = stmt.query_map([], |r| Ok(serde_json::json!({"emoji":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?})))?;
    Ok(serde_json::json!({"defaults": &*DEFAULTS, "custom": custom.collect::<rusqlite::Result<Vec<_>>>()?}))
}

/// Snapshot the changes for this turn. The operation IDs are acknowledged only after evidence of delivery.
/// Stored UUIDs keep the receipt meaningful on devices with different group and message row IDs.
pub fn feedback(conn: &mut Connection, turn: i64, conversation: i64) -> Result<Option<String>> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut stmt = tx.prepare("WITH member AS (
        SELECT m.id,m.group_id,m.joined_after,t.input_through FROM butler_chat_group_member m
        JOIN butler_chat_group_turn t ON t.member_id=m.id WHERE t.id=?1 AND m.conversation_id=?2 AND t.state='running' AND m.active=1
    ), delivered AS (
        SELECT r.message_id,r.emoji,r.active,row_number() OVER (
            PARTITION BY r.message_id,r.emoji ORDER BY r.revision DESC,r.reacted_at DESC,r.operation_id DESC) AS rank
        FROM member m JOIN butler_chat_group_turn t ON t.member_id=m.id
        JOIN json_each(t.reaction_feedback,'$.delivered') j JOIN butler_group_reaction r ON r.operation_id=j.value
    )
    SELECT r.operation_id,p.seq,p.sender_name,p.sender_member,coalesce(e.name,r.emoji),r.active
    FROM member m JOIN butler_chat_group_message p ON p.group_id=m.group_id
    JOIN butler_group_current_reaction r ON r.message_id=p.id AND r.actor_key='user'
    LEFT JOIN delivered d ON d.message_id=p.id AND d.emoji=r.emoji AND d.rank=1
    LEFT JOIN butler_group_emoji e ON e.emoji_key=r.emoji
    WHERE p.seq>m.joined_after AND p.seq<=m.input_through AND r.active!=coalesce(d.active,0)
      AND (r.emoji NOT LIKE 'custom:%' OR e.id IS NOT NULL)
    ORDER BY r.reacted_at,r.operation_id LIMIT 100")?;
    let rows = stmt.query_map([turn,conversation], |r| {
        let member: Option<i64> = r.get(3)?;
        let author = if member.is_some() { r.get::<_,String>(2)? } else { "用户".to_owned() };
        let event = serde_json::json!({"群消息序号":r.get::<_,i64>(1)?,"原作者":author,"表情":r.get::<_,String>(4)?,
            "操作":if r.get::<_,bool>(5)? { "点选" } else { "撤销" }});
        Ok((r.get::<_,String>(0)?,event))
    })?.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    if rows.is_empty() { return Ok(None); }
    let (ids, events): (Vec<_>,Vec<_>) = rows.into_iter().unzip();
    tx.execute("UPDATE butler_chat_group_turn SET reaction_feedback=?2 WHERE id=?1",
        params![turn,serde_json::json!({"pending":ids}).to_string()])?;
    tx.commit()?;
    let records = serde_json::to_string(&events)?.replace('<',"\\u003c").replace('>',"\\u003e");
    Ok(Some(format!("用户对群消息的表情变化（可用 read_group_history 按 seq 回看）：\n{records}")))
}

pub fn save_asset(conn: &mut Connection, name: &str, image: &str) -> Result<CustomEmoji> {
    let name = name.trim();
    ensure!(!name.is_empty() && name.chars().count() <= 40 && !name.chars().any(char::is_control), "表情名称须为 1 至 40 个可见字符");
    let encoded = image.strip_prefix("data:image/png;base64,").context("需要 PNG 格式的表情缩略图")?;
    ensure!(encoded.len() <= 128 * 1024, "表情图片过大");
    let bytes = STANDARD.decode(encoded)?;
    let reader = image::ImageReader::with_format(std::io::Cursor::new(&bytes), image::ImageFormat::Png);
    let (w,h) = reader.into_dimensions()?;
    ensure!((1..=128).contains(&w) && (1..=128).contains(&h), "表情缩略图最长边为 128 像素");
    image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existing: Option<String> = tx.query_row("SELECT emoji_key FROM butler_group_emoji WHERE name=?1 AND image=?2 LIMIT 1",
        [name,image], |r| r.get(0)).optional()?;
    let key = match existing {
        Some(key) => key,
        None => {
            let key = format!("custom:{}", Uuid::new_v4());
            tx.execute("INSERT INTO butler_group_emoji(emoji_key,name,image) VALUES(?1,?2,?3)", params![key,name,image])?;
            key
        }
    };
    tx.commit()?;
    Ok(CustomEmoji { key, name:name.into(), image:image.into() })
}

fn summaries(conn: &Connection, group: i64, first: i64, last: i64) -> Result<HashMap<i64, Summary>> {
    let mut stmt = conn.prepare_cached("SELECT m.seq,r.emoji,sum(r.active),
        max(r.active AND r.actor_key='user'),max(r.id) FROM butler_chat_group_message m
        JOIN butler_group_current_reaction r ON r.message_id=m.id
        WHERE m.group_id=?1 AND m.seq BETWEEN ?2 AND ?3 GROUP BY m.seq,r.emoji
        ORDER BY m.seq,sum(r.active) DESC,r.emoji")?;
    let mut rows = stmt.query(params![group, first, last])?;
    let mut result = HashMap::<i64, Summary>::new();
    while let Some(row) = rows.next()? {
        let summary = result.entry(row.get(0)?).or_default();
        summary.version = summary.version.max(row.get(4)?);
        let count = row.get(2)?;
        if count > 0 {
            summary.items.push(Count { emoji: row.get(1)?, count, mine: row.get(3)? });
        }
    }
    Ok(result)
}

pub(super) fn attach(conn: &Connection, group: i64, messages: &mut [Message]) -> Result<()> {
    if let (Some(first), Some(last)) = (messages.first(), messages.last()) {
        let mut by_seq = summaries(conn, group, first.seq, last.seq)?;
        for message in messages {
            message.reactions = by_seq.remove(&message.seq);
        }
    }
    Ok(())
}

fn post_id(conn: &Connection, group: i64, seq: i64) -> Result<i64> {
    conn.query_row("SELECT id FROM butler_chat_group_message WHERE group_id=?1 AND seq=?2 AND kind='message'",
        params![group, seq], |r| r.get(0)).optional()?
        .with_context(|| format!("群 #{group} 的第 {seq} 条消息不是可回应的群发言"))
}

pub(crate) fn summary(conn: &Connection, group_id: i64, seq: i64) -> Result<Update> {
    let reactions = summaries(conn, group_id, seq, seq)?.remove(&seq).unwrap_or_default();
    Ok(Update { group_id, seq, reactions })
}

pub fn details(conn: &Connection, group: i64, seq: i64) -> Result<Vec<Detail>> {
    let post = post_id(conn, group, seq)?;
    let mut stmt = conn.prepare_cached("SELECT emoji,actor_key='user',name,assistant_id,reacted_at,operation_id
        FROM butler_group_current_reaction WHERE message_id=?1 AND active=1 ORDER BY reacted_at DESC,operation_id DESC")?;
    let rows = stmt.query_map([post], |r| Ok(Detail {
        emoji: r.get(0)?, mine: r.get(1)?, name: r.get(2)?, assistant_id: r.get(3)?, reacted_at: r.get(4)?, id: r.get(5)?,
    }))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

struct Actor<'a> {
    key: &'a str,
    name: &'a str,
    assistant_id: Option<i64>,
}

fn set(conn: &Connection, group: i64, seq: i64, actor: Actor<'_>, emoji: &str, active: bool) -> Result<(Update, bool)> {
    let post = post_id(conn, group, seq)?;
    let raw = emoji.trim();
    let canonical = raw.replace('\u{fe0f}', "");
    let emoji = match DEFAULTS.iter().find(|e| e.replace('\u{fe0f}', "") == canonical) {
        Some(default) => default.as_str(),
        None => {
            // Old posts can still be toggled after their emoji leaves the picker.
            let exists: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM butler_group_emoji WHERE emoji_key=?1)
                OR EXISTS(SELECT 1 FROM butler_group_reaction WHERE message_id=?2 AND emoji=?1)", params![raw,post], |r| r.get(0))?;
            ensure!(exists, "请选择表情面板中的一个 Emoji");
            raw
        }
    };
    let (revision, previous): (i64, bool) = conn.query_row(
        "SELECT revision,active FROM butler_group_reaction WHERE message_id=?1 AND actor_key=?2 AND emoji=?3
        ORDER BY revision DESC,reacted_at DESC,operation_id DESC LIMIT 1", params![post,actor.key,emoji],
        |r| Ok((r.get(0)?,r.get(1)?))).optional()?.unwrap_or((0,false));
    if active != previous {
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        conn.execute("INSERT INTO butler_group_reaction
            (operation_id,message_id,actor_key,assistant_id,name,emoji,active,revision,reacted_at)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)", params![Uuid::new_v4().to_string(),post,
            actor.key, actor.assistant_id, actor.name, emoji, active, revision + 1, now])?;
    }
    Ok((summary(conn, group, seq)?, active != previous))
}

pub fn set_user(conn: &mut Connection, group: i64, seq: i64, emoji: &str, active: bool) -> Result<(Update, bool)> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let user = Actor { key: "user", name: "我", assistant_id: None };
    let result = set(&tx, group, seq, user, emoji, active)?;
    tx.commit()?;
    Ok(result)
}

pub fn set_member(conn: &mut Connection, conversation: i64, input: i64, assistant: i64, identity: &str, request: MemberRequest) -> Result<(Update, bool)> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (group, name, joined, trigger, through): (i64,String,i64,i64,i64) = tx.query_row(
        "SELECT t.group_id,m.name,m.joined_after,
            CASE WHEN t.input_message_id=?2 THEN t.trigger_seq ELSE t.input_through END,t.input_through
        FROM butler_chat_group_member m JOIN butler_chat_group_turn t ON t.member_id=m.id
        WHERE m.conversation_id=?1 AND (t.input_message_id=?2 OR t.interjection_input_id=?2)
            AND m.assistant_id=?3 AND m.active=1 AND t.state='running'",
        params![conversation,input,assistant], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))
        .optional()?.with_context(|| format!("群成员会话 #{conversation} 的原回复已结束、被停止或成员已移出"))?;
    let seq = request.seq.unwrap_or(trigger);
    ensure!(seq > joined && seq <= through, "第 {seq} 条发言不在本轮可见的群记录内");
    let actor = Actor { key: identity, name: &name, assistant_id: Some(assistant) };
    let result = set(&tx, group, seq, actor, &request.emoji, request.active.unwrap_or(true))?;
    tx.commit()?;
    Ok(result)
}
