//! 私聊由启动迁移和同步写入共同维护。用户主动重开产生的归档不重新提醒。
use rusqlite::{Connection, OptionalExtension, Result};
use serde_json::{json, Value};

use super::conversation_db::{ensure_column_exists, ConversationRepository};

pub(crate) fn initialize(conn: &Connection) -> Result<()> {
    ensure_column_exists(conn, "conversation", "recovered_contact", "INTEGER")?;
    let tx = conn.unchecked_transaction()?;
    let duplicates = tx.prepare(
        "SELECT assistant_id FROM conversation WHERE conversation_kind='butler_contact'
         AND assistant_id IS NOT NULL GROUP BY assistant_id HAVING count(*)>1",
    )?.query_map([], |row| row.get::<_, i64>(0))?.collect::<Result<Vec<_>>>()?;
    for assistant in duplicates {
        reconcile(&tx, assistant)?;
    }
    tx.commit()
}

/// 在同一写事务内、同步 UUID 已落库后调用。不能用自增 ID 或最后投递时间决定归属。
pub(crate) fn reconcile(conn: &Connection, assistant: i64) -> Result<()> {
    conn.execute(
        "UPDATE conversation SET conversation_kind='butler_contact_archive', recovered_contact=1
         WHERE id IN (
             SELECT c.id FROM conversation c JOIN conversation_identity i ON i.conversation_id=c.id
             WHERE c.assistant_id=?1 AND c.conversation_kind='butler_contact'
             ORDER BY julianday(c.created_time) DESC, i.uuid DESC LIMIT -1 OFFSET 1
         )",
        [assistant],
    )?;
    Ok(())
}

pub(crate) fn current(conn: &Connection, assistant: i64) -> Result<Option<i64>> {
    conn.query_row(
        "SELECT id FROM conversation WHERE assistant_id=?1 AND conversation_kind='butler_contact'",
        [assistant], |row| row.get(0),
    ).optional()
}

/// 只带出未读数量和下一条原文的位置。即使还没有新私聊，也能从联系人入口发现未读。
pub(crate) fn append_recovered(conn: &Connection, previews: &mut Vec<Value>) -> Result<()> {
    let mut stmt = conn.prepare(&format!(
        "SELECT c.assistant_id, c.id, c.name, min(r.id), count(*)
         FROM conversation c JOIN message r ON r.conversation_id=c.id
         WHERE c.conversation_kind='butler_contact_archive' AND c.recovered_contact=1
           AND c.assistant_id IS NOT NULL
           AND NOT EXISTS(SELECT 1 FROM butler_read_reply seen WHERE seen.message_id=r.id)
           AND {} GROUP BY c.id ORDER BY min(r.id)",
        ConversationRepository::PUBLIC_BUTLER_REPLY,
    ))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let assistant: i64 = row.get(0)?;
        let preview = match previews.iter_mut().find(|p| p["assistantId"] == assistant) {
            Some(p) => p,
            None => {
                previews.push(json!({"assistantId":assistant, "conversationId":0,
                    "messageId":null, "replyId":null, "unread":false, "preview":null}));
                previews.last_mut().unwrap()
            }
        };
        let count: i64 = row.get(4)?;
        if let Some(previous) = preview["recovered"]["count"].as_i64() {
            preview["recovered"]["count"] = json!(previous + count);
        } else {
            preview["recovered"] = json!({
                "conversationId":row.get::<_, i64>(1)?, "title":row.get::<_, String>(2)?,
                "messageId":row.get::<_, i64>(3)?, "count":count,
            });
        }
    }
    Ok(())
}

pub(crate) fn mark_recovered_read(conn: &Connection, conversation: i64, message: i64) -> Result<usize> {
    conn.execute(&format!(
        "INSERT OR IGNORE INTO butler_read_reply(message_id)
         SELECT r.id FROM message r JOIN conversation c ON c.id=r.conversation_id
         WHERE c.id=?1 AND r.id=?2 AND c.conversation_kind='butler_contact_archive'
           AND c.recovered_contact=1 AND {}", ConversationRepository::PUBLIC_BUTLER_REPLY),
        [conversation, message],
    )
}
