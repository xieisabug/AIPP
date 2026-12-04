use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub collection: String,
    pub key: String,
    pub data: Value,
    pub seq: Option<i64>,
    pub message_uid: Option<String>,
    pub speaker: Option<String>,
    pub excerpt: Option<String>,
    pub created_at: Option<String>,
}

pub fn list(conn: &Connection, group: i64, plugin: &str) -> Result<Vec<Record>> {
    let mut stmt = conn.prepare("SELECT r.collection,r.record_key,r.data,m.seq,p.uid,
        CASE WHEN m.sender_member IS NULL THEN '我' ELSE m.sender_name END,substr(m.body,1,240),m.created_at
        FROM group_app_current r LEFT JOIN butler_chat_group_message m ON m.id=r.message_id
        LEFT JOIN butler_group_position p ON p.group_id=m.group_id AND p.local_seq=m.seq
        WHERE r.group_id=?1 AND r.plugin=?2 AND r.collection!='@enabled' AND r.deleted=0
        ORDER BY m.seq DESC,r.id")?;
    let mut rows = stmt.query(params![group, plugin])?;
    let mut result = Vec::new();
    while let Some(r) = rows.next()? {
        result.push(Record {
            collection: r.get(0)?,
            key: r.get(1)?,
            data: serde_json::from_str(&r.get::<_, String>(2)?)?,
            seq: r.get(3)?,
            message_uid: r.get(4)?,
            speaker: r.get(5)?,
            excerpt: r.get(6)?,
            created_at: r.get(7)?,
        });
    }
    Ok(result)
}

pub fn enabled(conn: &Connection, group: i64, plugin: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM group_app_current WHERE group_id=?1 AND plugin=?2
        AND collection='@enabled' AND record_key='' AND deleted=0)",
        params![group, plugin],
        |r| r.get(0),
    )?)
}

// All callers hold an immediate write transaction, including guard evaluation.
pub fn put(
    conn: &Connection,
    group: i64,
    plugin: &str,
    collection: &str,
    key: &str,
    post: Option<i64>,
    value: Option<&Value>,
) -> Result<()> {
    let data = serde_json::to_string(&value)?;
    ensure!(data.len() <= 16 * 1024, "群应用记录超过 16 KB");
    let previous = conn.query_row("SELECT revision,deleted,data,message_id FROM group_app_current WHERE group_id=?1 AND plugin=?2 AND collection=?3 AND record_key=?4",
        params![group,plugin,collection,key], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,bool>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<i64>>(3)?))).optional()?;
    if previous.as_ref().is_some_and(|(_, deleted, old, msg)| {
        *deleted == value.is_none() && old == &data && *msg == post
    }) {
        return Ok(());
    }
    conn.execute("INSERT INTO group_app_record(operation_id,group_id,plugin,collection,record_key,message_id,data,deleted,revision,updated_at)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)", params![uuid::Uuid::new_v4().to_string(),group,plugin,collection,key,post,data,value.is_none(),
            previous.map_or(1,|r|r.0+1),chrono::Utc::now().to_rfc3339()])?;
    Ok(())
}

pub fn post(conn: &Connection, group: i64, seq: i64) -> Result<(i64, String)> {
    conn.query_row("SELECT m.id,p.uid FROM butler_chat_group_message m JOIN butler_group_position p
        ON p.group_id=m.group_id AND p.local_seq=m.seq WHERE m.group_id=?1 AND m.seq=?2 AND m.kind='message'",
        params![group,seq], |r|Ok((r.get(0)?,r.get(1)?))).optional()?.context("群消息已不存在")
}

pub fn audience(conn: &Connection, group: i64, seq: i64) -> Result<()> {
    conn.execute("INSERT OR IGNORE INTO group_app_receipt(message_id,assistant_id,name,confirmed)
        SELECT p.id,m.assistant_id,m.name,0 FROM butler_chat_group_member m JOIN butler_chat_group_message p
        ON p.group_id=m.group_id WHERE m.group_id=?1 AND m.active=1 AND p.seq=?2",params![group,seq])?;
    Ok(())
}

pub fn remember_input(
    conn: &Connection,
    turn: i64,
    group: i64,
    seqs: &[i64],
    after: i64,
) -> Result<()> {
    conn.execute("INSERT OR IGNORE INTO group_app_input(turn_id,message_id,after_output_id)
        SELECT ?1,m.id,?4 FROM json_each(?3) s JOIN butler_chat_group_message m ON m.group_id=?2 AND m.seq=s.value
        WHERE m.kind='message' AND m.sender_member IS NULL",params![turn,group,serde_json::to_string(seqs)?,after])?;
    Ok(())
}

pub fn confirm_input(conn: &Connection, turn: i64) -> Result<usize> {
    let changed = conn.execute("INSERT OR IGNORE INTO group_app_receipt(message_id,assistant_id,name,confirmed)
        SELECT i.message_id,m.assistant_id,a.name,1 FROM group_app_input i JOIN butler_chat_group_turn t ON t.id=i.turn_id
        JOIN butler_chat_group_member m ON m.id=t.member_id JOIN group_app_receipt a ON a.message_id=i.message_id
        AND a.assistant_id=m.assistant_id AND a.confirmed=0 WHERE t.id=?1
        AND NOT EXISTS(SELECT 1 FROM group_app_receipt seen WHERE seen.message_id=i.message_id AND seen.assistant_id=m.assistant_id AND seen.confirmed=1)
        AND EXISTS(
        SELECT 1 FROM message out WHERE out.conversation_id=m.conversation_id AND out.id>max(i.after_output_id,t.input_message_id)
        AND out.id<coalesce((SELECT min(n.input_message_id) FROM butler_chat_group_turn n WHERE n.member_id=m.id AND n.input_message_id>t.input_message_id),9223372036854775807)
        AND ((out.message_type IN ('assistant','response','reasoning') AND (trim(out.content)!='' OR coalesce(trim(out.tool_calls_json),'') NOT IN ('','null','[]')))
        OR (i.after_output_id=0 AND out.message_type='tool_result')
        OR CASE WHEN json_valid(out.metadata_json) THEN json_array_length(out.metadata_json,'$.agent_activities')>0 END))", [turn])?;
    Ok(changed)
}

// Load counts for the currently displayed page in one query.
pub fn receipt_totals(
    conn: &Connection,
    group: i64,
    seqs: &[i64],
) -> Result<std::collections::BTreeMap<i64, (i64, i64)>> {
    let mut stmt = conn.prepare("SELECT seq,sum(seen),count(*) FROM (
        SELECT m.seq,r.assistant_id,max(r.confirmed) AS seen
        FROM json_each(?2) wanted JOIN butler_chat_group_message m ON m.group_id=?1 AND m.seq=wanted.value
        JOIN group_app_receipt r ON r.message_id=m.id GROUP BY m.id,r.assistant_id
    ) GROUP BY seq")?;
    let rows = stmt.query_map(params![group, serde_json::to_string(seqs)?], |r| {
        Ok((r.get(0)?, (r.get(1)?, r.get(2)?)))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn receipts(conn: &Connection, group: i64, seq: i64) -> Result<Vec<serde_json::Value>> {
    let mut stmt=conn.prepare("SELECT r.name,max(r.confirmed) FROM group_app_receipt r JOIN butler_chat_group_message m
        ON m.id=r.message_id WHERE m.group_id=?1 AND m.seq=?2 AND m.sender_member IS NULL GROUP BY r.assistant_id ORDER BY min(r.id)")?;
    let rows = stmt.query_map(params![group, seq], |r| {
        Ok(serde_json::json!({"name":r.get::<_,String>(0)?,"confirmed":r.get::<_,bool>(1)?}))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
