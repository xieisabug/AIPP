//! 私聊由启动迁移和同步写入共同维护。用户主动重开产生的归档不重新提醒。
use rusqlite::{Connection, OptionalExtension, Result};
use serde_json::{json, Value};

use super::conversation_db::ensure_column_exists;

// 对应 backgroundMessageKind 和 butlerTranscript。后台投递不结束当前回合，
// 原生后台唤醒沿用父回复的接收人。内部回调本身不展示，但可以产生公开答复。
fn turn_kind(role: &str, raw: Option<&str>, parent: Option<i64>) -> &'static str {
    // 原生执行记录可能很长，普通回复不需要反复解析活动列表。
    let meta = raw.filter(|s| s.contains("\"origin\""))
        .and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or_default();
    match (role, meta["origin"].as_str()) {
        ("user", Some("scheduled_task" | "butler_proactive" | "assistant_prompt_update")) => "skip",
        ("user", Some("butler_peer")) => {
            let public = match meta["audience"].as_str() {
                Some(audience) => audience == "user",
                None => matches!(meta["leg"].as_str(), Some("reply" | "receipt")),
            };
            if meta["audience"] == "user" { "delegated" }
            else if public { "callback" } else { "private" }
        }
        ("user", Some("internal")) => "callback",
        ("user", _) => "user",
        ("response", Some("scheduled_task" | "butler_proactive")) if meta["role"] == "result" => "delivery",
        ("response", Some("native_background_wake" | "claude_background_wake")) if parent.is_some() => "wake",
        _ => "reply",
    }
}

// 对应 butlerTranscript.textBeforeSilentTools。自末尾逆序，只跨过连续的真实调用。
fn text_before_tools(rows: &str) -> Option<String> {
    use crate::api::butler_api::BUTLER_SILENT_REPLY;
    use std::sync::LazyLock;
    static SEGMENTS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(&format!(
            r"(?is)```.*?```|~~~.*?~~~|`[^`]*`|{}|<mcp_tool_call\b[^>]*>.*?</mcp_tool_call>",
            crate::utils::mcp_tool_comments::PATTERN,
        )).unwrap()
    });
    type Row = (String, Option<String>, Option<String>, i64, i64);
    let rows: Vec<Row> = serde_json::from_str(rows).ok()?;
    let mut called = false;
    for (index, (role, body, raw, calls, done)) in rows.into_iter().enumerate() {
        if matches!(role.as_str(), "tool_call" | "tool_result") {
            called = true;
            continue;
        }
        let body = body?;
        let meta = raw.as_deref().and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or_default();
        if done == 0 || meta["stream_retry"]["status"] == "interrupted"
            || matches!(meta["end_reason"].as_str(), Some("cancelled" | "interrupted" | "failed" | "goal_superseded")) {
            return None;
        }
        let final_text = super::butler_execution::agent_final_text(&body, raw.as_deref());
        let text = if index == 0 {
            let answer = final_text.as_deref().unwrap_or(&body);
            if answer.trim() == BUTLER_SILENT_REPLY {
                body.strip_suffix(answer).unwrap_or(&body)
            } else {
                body.trim_end().strip_suffix(BUTLER_SILENT_REPLY)?
            }
        } else {
            &body
        };
        let mut boundaries: Vec<_> = SEGMENTS.find_iter(text)
            .filter(|m| m.as_str().starts_with('<')).map(|m| (m.start(), m.end())).collect();
        if let Some(activities) = meta["agent_activities"].as_array() {
            for activity in activities {
                if !matches!(activity["kind"].as_str(), Some("tool" | "command" | "patch" | "sub_agent"
                    | "file_read" | "file_search" | "file_write" | "file_delete")) { continue; }
                if let Some(offset) = activity["content_offset"].as_u64() {
                    let byte = text.char_indices().map(|(i, _)| i).nth(offset as usize).unwrap_or(text.len());
                    boundaries.push((byte, byte));
                }
            }
        }
        if boundaries.is_empty() && calls != 0 { called = true; }
        boundaries.sort_unstable();
        let mut end = text.len();
        for (start, after) in boundaries.into_iter().rev().chain(std::iter::once((0, 0))) {
            let part = text.get(after..end)?.trim();
            if !part.is_empty() {
                return (called && part != BUTLER_SILENT_REPLY && !part.contains("<!-- MCP_TOOL_CALL")
                    && !part.contains("<mcp_tool_call")).then(|| part.to_owned());
            }
            if after != 0 || start != 0 { called = true; }
            end = start;
        }
    }
    None
}

// 仅在静默结尾且本轮明确面向用户时，回看工具调用前的正文。工具结果只取类型。
pub(crate) fn reply_body_sql(alias: &str) -> String {
    format!("CASE WHEN butler_silent({alias}.content,{alias}.metadata_json) THEN
        (SELECT CASE WHEN butler_turn_kind(u.message_type,u.metadata_json,u.parent_id) IN ('user','delegated')
            THEN (SELECT butler_before_tools(json_group_array(json_array(kind,body,meta,calls,done)))
                  FROM (SELECT p.message_type kind,
                            CASE WHEN p.message_type IN ('response','assistant') THEN p.content END body,
                            p.metadata_json meta, coalesce(trim(p.tool_calls_json),'') NOT IN ('','[]','null') calls,
                            p.finish_time IS NOT NULL done
                        FROM message p WHERE p.conversation_id={alias}.conversation_id
                          AND p.id>u.id AND p.id<={alias}.id AND p.message_type<>'reasoning'
                          AND butler_turn_kind(p.message_type,p.metadata_json,p.parent_id) NOT IN ('skip','delivery','wake')
                        ORDER BY p.id DESC)) END
         FROM message u WHERE u.conversation_id={alias}.conversation_id AND u.id<{alias}.id
            AND u.message_type='user' AND butler_turn_kind(u.message_type,u.metadata_json,u.parent_id)<>'skip'
         ORDER BY u.id DESC LIMIT 1)
        ELSE butler_reply_body({alias}.content,{alias}.metadata_json) END")
}

/// 与简洁聊天共用原生 Agent 最终正文边界。执行记录可能同时包含过程说明和静默结尾。
pub(crate) fn public_reply_sql(conn: &Connection) -> Result<String> {
    use rusqlite::functions::FunctionFlags;
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    conn.create_scalar_function("butler_turn_kind", 3, flags, |ctx| {
        let role: String = ctx.get(0)?;
        let metadata: Option<String> = ctx.get(1)?;
        Ok(turn_kind(&role, metadata.as_deref(), ctx.get(2)?))
    })?;
    conn.create_scalar_function("butler_silent", 2, flags, |ctx| {
        let body: String = ctx.get(0)?;
        let metadata: Option<String> = ctx.get(1)?;
        let marker = crate::api::butler_api::BUTLER_SILENT_REPLY;
        if !body.trim_end().ends_with(marker) && !metadata.as_deref().is_some_and(|s| s.contains(marker)) {
            return Ok(false);
        }
        let text = super::butler_execution::agent_final_text(&body, metadata.as_deref()).unwrap_or(body);
        Ok(text.trim_end().ends_with(marker) && (text.trim() == marker || text.contains("MCP_TOOL_CALL") || text.contains("<mcp_tool_call")))
    })?;
    conn.create_scalar_function("butler_before_tools", 1, flags, |ctx| {
        let rows: String = ctx.get(0)?;
        Ok(text_before_tools(&rows))
    })?;
    conn.create_scalar_function("butler_reply_body", 2, flags, |ctx| {
        let body: String = ctx.get(0)?;
        let metadata: Option<String> = ctx.get(1)?;
        let text = super::butler_execution::agent_final_text(&body, metadata.as_deref()).unwrap_or(body);
        let visible = !text.trim().is_empty()
            && !crate::api::butler_api::is_butler_silent_reply(&text)
            && !text.contains("<!-- MCP_TOOL_CALL")
            && !text.contains("<mcp_tool_call");
        Ok(visible.then_some(text))
    })?;

    // 后台投递独立展示，不结束当前对话轮次，也不改变协作答复的接收人。
    // 没有用户输入的历史独立消息沿用逐条确认。
    Ok(format!("r.finish_time IS NOT NULL AND r.message_type IN ('assistant','response')
        AND coalesce(trim(r.tool_calls_json),'') IN ('','[]','null')
        AND CASE WHEN json_valid(r.metadata_json) THEN
            coalesce(json_extract(r.metadata_json,'$.origin'),'') NOT IN ('internal','butler_peer')
            AND coalesce(json_extract(r.metadata_json,'$.end_reason'),'') NOT IN ('cancelled','interrupted','failed','goal_superseded')
            AND coalesce(json_extract(r.metadata_json,'$.stream_retry.status'),'') <> 'interrupted'
            ELSE 1 END
        AND ({}) IS NOT NULL
        AND (butler_turn_kind(r.message_type,r.metadata_json,r.parent_id)='delivery'
        OR coalesce((SELECT butler_turn_kind(u.message_type,u.metadata_json,u.parent_id)<>'private'
            AND (butler_turn_kind(r.message_type,r.metadata_json,r.parent_id)='wake'
            OR coalesce((SELECT n.message_type='user' FROM message n
                WHERE n.conversation_id=r.conversation_id AND n.id>r.id
                  AND n.message_type IN ('user','assistant','response')
                  AND butler_turn_kind(n.message_type,n.metadata_json,n.parent_id) NOT IN ('skip','delivery','wake')
                ORDER BY n.id LIMIT 1),1))
            FROM message u WHERE u.conversation_id=r.conversation_id AND u.message_type='user'
              AND u.id < CASE WHEN butler_turn_kind(r.message_type,r.metadata_json,r.parent_id)='wake'
                              THEN r.parent_id ELSE r.id END
              AND butler_turn_kind(u.message_type,u.metadata_json,u.parent_id)<>'skip'
            ORDER BY u.id DESC LIMIT 1),1))", reply_body_sql("r")))
}

pub(crate) fn initialize(conn: &Connection) -> Result<()> {
    ensure_column_exists(conn, "conversation", "recovered_contact", "INTEGER")?;
    ensure_column_exists(conn, "conversation", "reset_from_uuid", "TEXT")?;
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
        public_reply_sql(conn)?,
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

pub(crate) fn mark_read(conn: &Connection, conversation: i64, through: i64) -> Result<usize> {
    conn.execute(&format!(
        "INSERT OR IGNORE INTO butler_read_reply(message_id)
         SELECT r.id FROM message r WHERE r.conversation_id=?1 AND r.id<=?2
           AND EXISTS(SELECT 1 FROM message WHERE id=?2 AND conversation_id=?1)
           AND EXISTS(SELECT 1 FROM conversation WHERE id=?1 AND conversation_kind IN ('butler_contact','butler_main'))
           AND NOT EXISTS(SELECT 1 FROM butler_read_reply seen WHERE seen.message_id=r.id)
           AND {}", public_reply_sql(conn)?),
        [conversation, through],
    )
}

pub(crate) fn mark_recovered_read(conn: &Connection, conversation: i64, message: i64) -> Result<usize> {
    conn.execute(&format!(
        "INSERT OR IGNORE INTO butler_read_reply(message_id)
         SELECT r.id FROM message r JOIN conversation c ON c.id=r.conversation_id
         WHERE c.id=?1 AND r.id=?2 AND c.conversation_kind='butler_contact_archive'
           AND c.recovered_contact=1 AND {}", public_reply_sql(conn)?),
        [conversation, message],
    )
}
