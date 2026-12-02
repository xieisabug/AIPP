use crate::db::conversation_db::Message;
use rusqlite::{named_params, Connection};

use super::types::RelayScopeRecord;

pub(super) struct ProgressReport {
    pub id: i64,
    pub anchor: i64,
    pub text: String,
}

pub(super) enum RelayItem {
    Message(Message),
    Report(ProgressReport),
}

pub(super) fn ordered_items(messages: Vec<Message>, reports: Vec<ProgressReport>) -> Vec<RelayItem> {
    let mut items: Vec<_> = messages.into_iter().map(RelayItem::Message)
        .chain(reports.into_iter().map(RelayItem::Report)).collect();
    // A user message leads its reports. Reports anchored on a response precede its final text.
    items.sort_by_key(|item| match item {
        RelayItem::Message(m) => (m.id, if m.message_type == "user" { 0 } else { 2 }),
        RelayItem::Report(r) => (r.anchor, 1),
    });
    items
}

pub(super) fn pending_reports(
    conn: &Connection,
    scope: &RelayScopeRecord,
    after_report: i64,
) -> rusqlite::Result<Vec<ProgressReport>> {
    // A native agent can report repeatedly on the same unfinished response. Its message
    // id is an ordering anchor, while the interaction id identifies each separate report.
    let mut stmt = conn.prepare(
        "WITH RECURSIVE turn(id) AS (
            SELECT m.id FROM message m WHERE m.conversation_id=:conversation AND m.message_type='user'
              AND m.id=CASE :origin WHEN 'feishu' THEN (
                  SELECT local_message_id FROM external_channel_message_link
                  WHERE channel=:channel AND conversation_id=:conversation AND external_message_id=:incoming AND direction='inbound'
              ) WHEN 'aipp' THEN :first_message END
            UNION
            SELECT m.id FROM message m JOIN turn ON m.parent_id=turn.id
            WHERE m.conversation_id=:conversation AND m.message_type IN ('assistant','response','tool_result','reasoning')
         )
         SELECT id,anchor,json_extract(payload,'$.text') FROM butler_interaction_event
         WHERE conversation_id=:conversation AND kind='report' AND id>:after_report AND anchor IN turn ORDER BY id",
    )?;
    let rows = stmt.query_map(named_params! {
        ":conversation": scope.conversation_id,
        ":origin": scope.origin,
        ":channel": scope.channel,
        ":incoming": scope.anchor_external_message_id,
        ":first_message": scope.start_after_local_message_id.saturating_add(1),
        ":after_report": after_report,
    }, |row| Ok(ProgressReport { id: row.get(0)?, anchor: row.get(1)?, text: row.get(2)? }))?;
    rows.collect()
}

#[cfg(test)]
#[path = "progress_tests.rs"]
mod tests;
