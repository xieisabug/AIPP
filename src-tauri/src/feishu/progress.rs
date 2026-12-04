use crate::db::conversation_db::Message;
use rusqlite::{named_params, Connection, OptionalExtension};

use super::types::RelayScopeRecord;

pub(super) enum NoticeContent {
    Progress(String),
    MessagePreview(serde_json::Value),
    Artifact(serde_json::Value),
    FilePreview(crate::mcp::builtin_mcp::interaction::PreviewFileRequest),
}

#[derive(Default)]
pub(super) struct NoticeCursor {
    event: i64,
    file: i64,
}

impl NoticeCursor {
    pub fn advance(&mut self, notice: &ButlerNotice) {
        let cursor = match &notice.content {
            NoticeContent::FilePreview(_) => &mut self.file,
            _ => &mut self.event,
        };
        *cursor = (*cursor).max(notice.id);
    }
}

pub(super) struct ButlerNotice {
    pub id: i64,
    pub anchor: i64,
    pub content: NoticeContent,
}

pub(super) enum RelayItem {
    Message(Message),
    Notice(ButlerNotice),
}

pub(super) fn ordered_items(messages: Vec<Message>, notices: Vec<ButlerNotice>) -> Vec<RelayItem> {
    let mut items: Vec<_> = messages.into_iter().map(RelayItem::Message)
        .chain(notices.into_iter().map(RelayItem::Notice)).collect();
    // A user message leads its reports. Reports anchored on a response precede its final text.
    items.sort_by_key(|item| match item {
        RelayItem::Message(m) => (m.id, if m.message_type == "user" { 0 } else { 2 }),
        RelayItem::Notice(r) => (r.anchor, 1),
    });
    items
}

pub(super) fn scope_input_id(conn: &Connection, scope: &RelayScopeRecord) -> rusqlite::Result<Option<i64>> {
    if scope.origin == super::types::RELAY_ORIGIN_AIPP {
        return Ok(Some(scope.start_after_local_message_id.saturating_add(1)));
    }
    Ok(conn.query_row(
        "SELECT local_message_id FROM external_channel_message_link
         WHERE channel=?1 AND conversation_id=?2 AND external_message_id=?3 AND direction='inbound'",
        rusqlite::params![scope.channel, scope.conversation_id, scope.anchor_external_message_id],
        |row| row.get::<_, Option<i64>>(0),
    ).optional()?.flatten())
}

pub(super) fn pending_notices(
    conn: &Connection,
    scope: &RelayScopeRecord,
    input_id: i64,
    after: &NoticeCursor,
) -> rusqlite::Result<Vec<ButlerNotice>> {
    let has_metadata: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('message') WHERE name='metadata_json')",
        [],
        |row| row.get(0),
    )?;
    // A native agent can report repeatedly on the same unfinished response. Its message
    // id is an ordering anchor, while the interaction id identifies each separate report.
    // Match `transcript::compact_batch`: include follow-up internal/peer callback turns
    // belonging to this relay scope before the next human message.
    let sql = if has_metadata {
        "WITH RECURSIVE next_human(id) AS (
            SELECT MIN(m.id) FROM message m
            WHERE m.conversation_id=:conversation AND m.message_type='user' AND m.id>:input
              AND COALESCE(
                CASE WHEN json_valid(m.metadata_json) THEN json_extract(m.metadata_json,'$.origin') END,
                ''
              ) NOT IN ('internal','butler_peer','scheduled_task','butler_proactive')
         ),
         turn_root(id) AS (
            SELECT m.id FROM message m
            WHERE m.conversation_id=:conversation AND m.message_type='user' AND m.id>=:input
              AND ((SELECT id FROM next_human) IS NULL OR m.id<(SELECT id FROM next_human))
              AND (
                m.id=:input
                OR (
                  json_valid(m.metadata_json)
                  AND (
                    json_extract(m.metadata_json,'$.origin') IN ('internal','scheduled_task')
                    OR (
                      json_extract(m.metadata_json,'$.origin')='butler_peer'
                      AND (
                        json_extract(m.metadata_json,'$.audience')='user'
                        OR (
                          json_extract(m.metadata_json,'$.audience') IS NULL
                          AND json_extract(m.metadata_json,'$.leg') IN ('reply','receipt')
                        )
                      )
                    )
                  )
                )
              )
         ),
         turn(id) AS (
            SELECT id FROM turn_root
            UNION
            SELECT m.id FROM message m JOIN turn ON m.parent_id=turn.id
            WHERE m.conversation_id=:conversation AND m.message_type IN ('assistant','response','tool_result','reasoning')
         )
         SELECT id,anchor,kind,payload,occurred_ms FROM butler_interaction_event
         WHERE conversation_id=:conversation AND kind IN ('report','message_preview','artifact') AND id>:event AND anchor IN turn
         UNION ALL SELECT id,anchor,'file',parameters,occurred_ms FROM butler_file_preview
         WHERE conversation_id=:conversation AND id>:file AND anchor IN turn
         ORDER BY 5,1"
    } else {
        "WITH RECURSIVE turn(id) AS (
            SELECT m.id FROM message m WHERE m.conversation_id=:conversation AND m.message_type='user'
              AND m.id=:input
            UNION
            SELECT m.id FROM message m JOIN turn ON m.parent_id=turn.id
            WHERE m.conversation_id=:conversation AND m.message_type IN ('assistant','response','tool_result','reasoning')
         )
         SELECT id,anchor,kind,payload,occurred_ms FROM butler_interaction_event
         WHERE conversation_id=:conversation AND kind IN ('report','message_preview','artifact') AND id>:event AND anchor IN turn
         UNION ALL SELECT id,anchor,'file',parameters,occurred_ms FROM butler_file_preview
         WHERE conversation_id=:conversation AND id>:file AND anchor IN turn
         ORDER BY 5,1"
    };
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(named_params! {
        ":conversation": scope.conversation_id, ":input": input_id,
        ":event": after.event, ":file": after.file,
    }, |row| {
        let kind: String = row.get(2)?;
        let payload: String = row.get(3)?;
        let content = match kind.as_str() {
            "file" => serde_json::from_str(&payload).map(NoticeContent::FilePreview),
            "message_preview" => serde_json::from_str(&payload).map(NoticeContent::MessagePreview),
            "artifact" => serde_json::from_str(&payload).map(NoticeContent::Artifact),
            _ => {
                #[derive(serde::Deserialize)]
                struct Report { text: String }
                serde_json::from_str::<Report>(&payload).map(|report| NoticeContent::Progress(report.text))
            }
        }.map_err(|err| rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(err)))?;
        Ok(ButlerNotice { id: row.get(0)?, anchor: row.get(1)?, content })
    })?;
    rows.collect()
}

#[cfg(test)]
#[path = "progress_tests.rs"]
mod tests;
