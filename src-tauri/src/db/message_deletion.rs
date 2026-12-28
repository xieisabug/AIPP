//! Deleting a visible bubble is a single operation across history, attachments and tools.
use super::conversation_db::{Message, MessageAttachment, MessageRepository};
use crate::api::ai::{
    context_manager::persistence::is_compaction_summary,
    conversation::{extract_tool_call_id, extract_tool_call_ids_from_mcp_comments},
    summary::get_latest_branch_messages,
};
use rusqlite::{params, Connection, Result};
use std::collections::HashSet;

fn invalid(reason: &str) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(std::io::Error::other(reason.to_owned()).into())
}

fn flag(message: &Message, key: &str) -> bool {
    message
        .metadata_json
        .as_deref()
        .filter(|raw| raw.contains(key))
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .is_some_and(|v| v[key] == true)
}

pub(crate) fn superseded(message: &Message) -> bool {
    flag(message, "excluded_after_deletion")
}

pub(crate) fn edited(rows: &[(Message, Option<MessageAttachment>)]) -> bool {
    rows.iter().any(|(message, _)| flag(message, "history_edited"))
}

fn reply_part(m: &Message) -> bool {
    matches!(
        m.message_type.as_str(),
        "response" | "assistant" | "reasoning" | "tool_result" | "error"
    )
}

fn reply_ids(rows: &[&Message], target: usize) -> HashSet<i64> {
    let mut ids = HashSet::new();
    if let Some(group) = rows[target].generation_group_id.as_deref() {
        // Versions form a replacement chain. Removing just the newest generation
        // would reactivate the old answer and potentially its abandoned tail.
        let mut groups = HashSet::from([group]);
        // Stream retries may allocate a different generation per attempt.
        let mut attempts = std::collections::HashMap::<String, Vec<&str>>::new();
        for m in rows {
            let Some(group) = m.generation_group_id.as_deref() else { continue };
            let Some(raw) = m.metadata_json.as_deref().filter(|s| s.contains("stream_retry"))
            else {
                continue;
            };
            let Ok(metadata) = serde_json::from_str::<serde_json::Value>(raw) else { continue };
            if let Some(session) =
                metadata["stream_retry"]["session_id"].as_str().filter(|s| !s.is_empty())
            {
                attempts.entry(session.to_owned()).or_default().push(group);
            }
        }
        loop {
            let before = groups.len();
            for m in rows.iter().filter(|m| reply_part(m)) {
                if let (Some(child), Some(parent)) =
                    (m.generation_group_id.as_deref(), m.parent_group_id.as_deref())
                {
                    if groups.contains(child) || groups.contains(parent) {
                        groups.extend([child, parent]);
                    }
                }
            }
            for retry in attempts.values() {
                if retry.iter().any(|group| groups.contains(group)) {
                    groups.extend(retry.iter().copied());
                }
            }
            if groups.len() == before {
                break;
            }
        }
        for m in rows {
            if reply_part(m) && m.generation_group_id.as_deref().is_some_and(|g| groups.contains(g))
            {
                ids.insert(m.id);
            }
        }
    } else {
        // Old histories did not record generation IDs. A deleted question still
        // marks a reply boundary on the next surviving row.
        let legacy = |m: &Message| reply_part(m) && m.generation_group_id.is_none();
        let mut start = target;
        while start > 0
            && legacy(rows[start - 1])
            && !flag(rows[start], "starts_reply_after_deletion")
        {
            start -= 1;
        }
        for (index, m) in rows.iter().enumerate().skip(start) {
            if !legacy(m) || (index > start && flag(m, "starts_reply_after_deletion")) {
                break;
            }
            ids.insert(m.id);
        }
    }
    // Older tool results can lack the generation ID, or arrive after a later turn.
    let mut calls = HashSet::new();
    for m in rows {
        if matches!(m.message_type.as_str(), "assistant" | "response") {
            for call in extract_tool_call_ids_from_mcp_comments(&m.content) {
                if ids.contains(&m.id) {
                    calls.insert(call);
                } else {
                    // Some models reuse IDs. Keep results paired to the latest owner.
                    calls.remove(&call);
                }
            }
        }
        if m.message_type == "tool_result"
            && m.generation_group_id.is_none()
            && extract_tool_call_id(&m.content).is_some_and(|id| calls.contains(&id))
        {
            ids.insert(m.id);
        }
    }
    ids
}

pub(crate) fn delete(
    conn: &Connection,
    conversation: i64,
    assistant: i64,
    target: i64,
) -> Result<()> {
    super::cascade_delete::with_transaction(conn, "message", || {
        let allowed: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM conversation
            WHERE id=?1 AND assistant_id=?2 AND conversation_kind='normal' AND is_hidden_from_normal_chat_list=0)",
            params![conversation,assistant], |row| row.get(0))?;
        if !allowed {
            return Err(invalid("只能删除普通聊天中的消息"));
        }
        let queued: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM queued_conversation_message
            WHERE conversation_id=?1 AND status='dispatching')",
            [conversation],
            |r| r.get(0),
        )?;
        if queued {
            return Err(invalid("消息正在发送，请稍后再删除"));
        }

        let history = MessageRepository::query_selected_messages(conn, conversation, None, None)?;
        let mut seen = HashSet::new();
        let rows: Vec<_> =
            history.iter().filter_map(|(m, _)| seen.insert(m.id).then_some(m)).collect();
        let index = rows
            .iter()
            .position(|m| m.id == target)
            .ok_or_else(|| invalid("消息已删除或不属于当前会话"))?;
        let mut removed = match rows[index].message_type.as_str() {
            "user" => {
                if let Some(next) = rows[index + 1..]
                    .iter()
                    .find(|m| m.message_type != "system")
                    .filter(|m| reply_part(m))
                {
                    conn.execute("UPDATE message SET metadata_json=json_set(coalesce(metadata_json,'{}'),'$.starts_reply_after_deletion',json('true')) WHERE id=?1",[next.id])?;
                }
                HashSet::from([target])
            }
            "response" | "assistant" => reply_ids(&rows, index),
            _ => return Err(invalid("只能删除用户消息或完整的助手回复")),
        };
        for m in &rows {
            if m.message_type == "system" && is_compaction_summary(&m.content) {
                removed.insert(m.id);
            }
        }
        let previous: HashSet<_> =
            get_latest_branch_messages(&history).iter().map(|m| m.id).collect();
        let mut remaining = history;
        remaining.retain(|(m, _)| !removed.contains(&m.id));
        for m in get_latest_branch_messages(&remaining) {
            if !previous.contains(&m.id) {
                conn.execute("UPDATE message SET metadata_json=json_set(coalesce(metadata_json,'{}'),'$.excluded_after_deletion',json('true')) WHERE id=?1",[m.id])?;
            }
        }
        super::cascade_delete::delete_chat_rows(conn, conversation, &removed)?;
        conn.execute("DELETE FROM conversation_summary WHERE conversation_id=?1", [conversation])?;
        // Response IDs refer to the old provider-side prefix. Remove the actual
        // IDs so this also works on another device with different local row IDs.
        conn.execute("UPDATE message SET metadata_json=json_remove(metadata_json,'$.response_id')
            WHERE conversation_id=?1 AND json_valid(metadata_json) AND json_type(metadata_json,'$.response_id') IS NOT NULL",[conversation])?;
        conn.execute("UPDATE message SET metadata_json=json_set(coalesce(metadata_json,'{}'),'$.history_edited',json('true'))
            WHERE id=(SELECT id FROM message WHERE conversation_id=?1 ORDER BY created_time,id LIMIT 1)",[conversation])?;
        conn.execute(
            "UPDATE conversation SET updated_time=CURRENT_TIMESTAMP WHERE id=?1",
            [conversation],
        )?;
        Ok(())
    })
}
