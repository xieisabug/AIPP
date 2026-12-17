//! Display-only history. Neither model input nor the active session's snapshot follows these links.
use super::conversation_db::{ConversationDatabase, MessageDetail, MessageRepository};
use super::{butler_interactions, butler_timeline, mcp_db};
use crate::api::conversation_api::{build_message_details, process_message_versions};
use rusqlite::{params, Connection, OptionalExtension, Result};
use serde::{Deserialize, Serialize};

pub(crate) fn link(conn: &Connection, current: i64, previous: i64) -> Result<()> {
    let uuid = super::conversation_identity::get(conn, previous)?;
    conn.execute("UPDATE conversation SET reset_from_uuid=?2 WHERE id=?1", params![current, uuid])?;
    Ok(())
}

/// Legacy contacts used the exact same timestamp for archive and creation. Mains used two
/// successive clock reads. Never infer a link from a local row number or a name alone.
pub(crate) fn initialize(conn: &Connection) -> Result<()> {
    if conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='idx_butler_reset_from')", [], |r| r.get(0))? {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch("CREATE INDEX IF NOT EXISTS idx_butler_reset_from ON conversation(reset_from_uuid)
        WHERE reset_from_uuid IS NOT NULL;
        WITH candidates AS (
            SELECT n.id, i.uuid, count(*) OVER (PARTITION BY n.id) AS predecessors,
                count(*) OVER (PARTITION BY p.id) AS successors
            FROM conversation n JOIN conversation p ON n.assistant_id=p.assistant_id
                AND n.assistant_type_revision=p.assistant_type_revision AND p.id<>n.id
            JOIN conversation_identity i ON i.conversation_id=p.id
            WHERE n.reset_from_uuid IS NULL AND p.recovered_contact IS NULL AND n.recovered_contact IS NULL
                AND p.name LIKE '%（存档 ____-__-__ __:__:__）'
                AND julianday(p.created_time)<julianday(n.created_time)
                AND ((n.conversation_kind IN ('butler_contact','butler_contact_archive')
                    AND p.conversation_kind='butler_contact_archive' AND p.updated_time=n.created_time)
                 OR (n.conversation_kind='butler_main' AND p.conversation_kind='butler_main'
                    AND (julianday(n.created_time)-julianday(p.updated_time))*86400 BETWEEN 0 AND 1))
        )
        UPDATE conversation SET reset_from_uuid=c.uuid FROM candidates c
        WHERE conversation.id=c.id AND c.predecessors=1 AND c.successors=1;")?;
    tx.commit()
}

/// UNION also terminates a malformed cycle received through sync.
fn chain(conn: &Connection, current: i64) -> Result<Vec<(i64, Option<i64>)>> {
    let mut stmt = conn.prepare("WITH RECURSIVE history(id) AS (
        SELECT id FROM conversation WHERE id=?1 AND (conversation_kind='butler_contact'
            OR (conversation_kind='butler_main' AND EXISTS(
                SELECT 1 FROM butler_main_state WHERE butler_conversation_id=?1)))
        UNION
        SELECT p.id FROM history h JOIN conversation n ON n.id=h.id
        JOIN conversation_identity i ON i.uuid=n.reset_from_uuid
        JOIN conversation p ON p.id=i.conversation_id AND p.assistant_id=n.assistant_id
        WHERE p.id<>?1 AND p.recovered_contact IS NULL AND (
            (p.conversation_kind='butler_main' AND n.conversation_kind='butler_main'
             AND NOT EXISTS(SELECT 1 FROM butler_main_state WHERE butler_conversation_id=p.id))
            OR (p.conversation_kind='butler_contact_archive'
                AND n.conversation_kind IN ('butler_contact','butler_contact_archive')))
    ) SELECT h.id, i.conversation_id FROM history h JOIN conversation c ON c.id=h.id
        LEFT JOIN conversation_identity i ON i.uuid=c.reset_from_uuid")?;
    let mut links = stmt.query_map([current], |r| Ok((r.get::<_,i64>(0)?, r.get::<_,Option<i64>>(1)?)))?
        .collect::<Result<std::collections::HashMap<_,_>>>()?;
    let mut result = Vec::new();
    let mut id = current;
    while let Some(next) = links.remove(&id) {
        let previous = next.filter(|p| links.contains_key(p));
        result.push((id, previous));
        let Some(p) = previous else { break };
        id = p;
    }
    Ok(result)
}

pub(crate) fn search_targets(conn: &Connection, main: bool, assistant: i64)
    -> Result<std::collections::HashMap<i64, i64>>
{
    let current = if main {
        conn.query_row("SELECT butler_conversation_id FROM butler_main_state LIMIT 1", [], |r| r.get(0)).optional()?
    } else {
        super::butler_contact::current(conn, assistant)?
    };
    let Some(id) = current else { return Ok(Default::default()) };
    Ok(chain(conn, id)?.into_iter().skip(1).map(|(archive, _)| (archive, id)).collect())
}

pub(crate) fn contains(conn: &Connection, current: i64, archive: i64) -> Result<bool> {
    let eligible: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM conversation p JOIN conversation n ON p.assistant_id=n.assistant_id
         WHERE p.id=?1 AND n.id=?2 AND p.conversation_kind IN ('butler_contact_archive','butler_main'))",
        params![archive, current], |row| row.get(0))?;
    Ok(eligible && chain(conn, current)?.iter().skip(1).any(|(id, _)| *id == archive))
}

#[derive(Serialize, Deserialize, Clone, Copy)]
pub(crate) struct Cursor {
    conversation_id: i64,
    before: Option<i64>,
}

#[derive(Serialize)]
pub(crate) struct Page {
    conversation_id: i64,
    boundary: bool,
    messages: Vec<MessageDetail>,
    calls: Vec<mcp_db::MCPToolCall>,
    posts: Vec<butler_timeline::Post>,
    interactions: Vec<butler_interactions::InteractionRow>,
    next: Option<Cursor>,
}

// Page by complete turns. The index covers the backwards scan, and only the selected
// message IDs are joined to attachments. A tool-heavy single turn is never cut in two.
fn page_ids(conn: &Connection, id: i64, before: Option<i64>) -> Result<(Vec<i64>, Option<i64>)> {
    let mut stmt = conn.prepare("SELECT id, message_type FROM message WHERE conversation_id=?1
        AND (?2 IS NULL OR (created_time,id)<(SELECT created_time,id FROM message WHERE conversation_id=?1 AND id=?2))
        ORDER BY created_time DESC,id DESC")?;
    let mut rows = stmt.query(params![id, before])?;
    let mut ids = Vec::new();
    let mut turns = 0;
    while let Some(row) = rows.next()? {
        if turns == 20 {
            let next = ids.last().copied();
            return Ok((ids, next));
        }
        ids.push(row.get(0)?);
        if row.get::<_,String>(1)? == "user" { turns += 1; }
    }
    Ok((ids, None))
}

#[tauri::command]
pub(crate) async fn list_butler_reset_history(
    app_handle: tauri::AppHandle, conversation_id: i64, cursor: Option<Cursor>,
) -> Result<Vec<Page>, String> {
    let names = crate::api::butler_peer::bot_names(&app_handle).await.map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let db = ConversationDatabase::new(&app_handle)?;
        let conn = db.get_connection()?;
        let tx = conn.unchecked_transaction()?;
        let mcp = mcp_db::MCPDatabase::new(&app_handle)?;
        let pages = read_pages(&tx, conversation_id, cursor, &names, |id, ids| {
            mcp.get_mcp_tool_calls_for_page(id, Some(ids)).map_err(Into::into)
        })?;
        tx.commit()?;
        Ok(pages)
    }).await.map_err(|e| format!("读取历史会话任务失败：{e}"))?
        .map_err(|e| format!("读取会话 {conversation_id} 重置前的消息失败：{e:#}"))
}

// A single IPC round-trip can span several short or empty reset segments.
// Keep each segment separate for projecting its own tools, quotes and boundary.
fn read_pages(
    tx: &Connection,
    conversation_id: i64,
    mut cursor: Option<Cursor>,
    names: &std::collections::HashMap<i64, String>,
    mut load_calls: impl FnMut(i64, &[i64]) -> anyhow::Result<Vec<mcp_db::MCPToolCall>>,
) -> anyhow::Result<Vec<Page>> {
    let links = chain(tx, conversation_id)?;
    let mut pages = Vec::new();
    let mut total = 0;
    while total < 16 && pages.len() < 8 {
        let Some(&(first, _)) = links.get(1) else { break };
        let Cursor { conversation_id: id, before } = cursor.unwrap_or(Cursor { conversation_id: first, before: None });
        let pair = links.windows(2).find(|pair| pair[1].0 == id)
            .ok_or_else(|| anyhow::anyhow!("会话 {conversation_id} 的重置记录已变化，无法读取归档 {id}"))?;
        let successor = pair[0].0;
        let previous = pair[1].1;
        let (ids, more) = page_ids(tx, id, before)?;
        let next = match more {
            Some(before) => Some(Cursor { conversation_id: id, before: Some(before) }),
            None => previous.map(|conversation_id| Cursor { conversation_id, before: None }),
        };
        let mut posts = butler_timeline::list(tx, id)?;
        posts.extend(butler_timeline::task_posts_in_segment(tx, id, names, Some((conversation_id, successor)))?);
        let mut interactions = butler_interactions::list(tx, id)?;
        let selected: std::collections::HashSet<_> = ids.iter().copied().collect();
        // Deliveries can have no anchor, or an anchor in the execution conversation.
        // Partition by event time so those posts appear once in chronological order.
        let stamp = |message: Option<i64>| -> Result<Option<chrono::DateTime<chrono::Utc>>> {
            message.map(|mid| tx.query_row("SELECT created_time FROM message WHERE id=?1 AND conversation_id=?2",
                params![mid, id], |r| r.get(0))).transpose()
        };
        let start = stamp(more)?;
        let end = stamp(before)?;
        let in_page = |time| start.is_none_or(|from| time >= from) && end.is_none_or(|until| time < until);
        posts.retain(|post| in_page(post.occurred_at));
        interactions.retain(|row| match row.anchor {
            Some(anchor) => selected.contains(&anchor),
            None => chrono::DateTime::from_timestamp_millis(row.occurred_ms as i64).is_some_and(in_page),
        });
        let calls = load_calls(id, &ids)?;
        let rows = MessageRepository::query_selected_messages(tx, id, None, Some(&ids))?;
        let messages = process_message_versions(build_message_details(rows, true));
        total += messages.len() + posts.len() + interactions.len();
        pages.push(Page { conversation_id: id, boundary: before.is_none(), messages, calls, posts, interactions, next });
        if next.is_none() || more.is_some() { break; }
        cursor = next;
    }
    Ok(pages)
}

#[cfg(test)]
#[path = "butler_reset_history_tests.rs"]
mod tests;
