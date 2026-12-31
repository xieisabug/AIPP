use super::{Config, RunTier};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection};
use serde::Serialize;
use std::sync::LazyLock;

#[derive(Debug, Serialize, Clone)]
pub struct Source {
    pub conversation: i64,
    pub position: i64,
    pub kind: String,
    pub assistant: Option<i64>,
    pub time: i64,
    pub text: String,
    #[serde(skip)]
    pub(super) offset: usize,
    #[serde(skip)]
    pub(super) next_offset: i64,
}

// Filter before sending excerpts to a model, and again before persisting its output.
pub fn sensitive(text: &str) -> bool {
    static CREDENTIAL: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
        r"(?i)(<vault:|vault://|bearer\s+\S+|-----begin [^-]*private key|\b(?:sk-|gh[pousr]_|github_pat_|AKIA|AIza|xox[baprs]-)[A-Za-z0-9_-]{6,}|(?:api[ _-]?key|access[ _-]?token|password|passwd|密钥|密码|令牌)\s*[:=：是为]\s*\S+|\b(?:\d[ -]?){13,19}\b)"
    ).expect("credential patterns")
    });
    CREDENTIAL.is_match(text)
}

enum Selection {
    Increment,
    Exact,
    Search,
}

fn source_query(deep: bool, selection: Selection) -> String {
    let position = if deep { "digest_position" } else { "pulse_position" };
    let offset = if deep { "digest_offset" } else { "pulse_offset" };
    let (messages, posts) = match selection {
        Selection::Increment => (
            format!("(m.id>COALESCE(p.{position},0) OR (m.id=p.{position} AND p.{offset}>=0))"),
            format!("(g.seq>COALESCE(p.{position},0) OR (g.seq=p.{position} AND p.{offset}>=0))"),
        ),
        Selection::Exact => ("c.id=?4 AND m.id=?5".into(), "g.group_id=?4 AND g.seq=?5".into()),
        Selection::Search => (
            format!("instr({},?4)>0",crate::utils::turn_context::visible_sql("m.content")),
            format!("instr({},?4)>0",crate::utils::turn_context::visible_sql("g.body")),
        ),
    };
    format!("SELECT c.id, m.id, c.conversation_kind, c.assistant_id, unixepoch(m.created_time) AS timestamp, m.content,
         CASE WHEN m.id=p.{position} THEN p.{offset} ELSE 0 END
         FROM conversation c JOIN message m ON c.id=m.conversation_id
         LEFT JOIN butler_proactive_cursor p ON p.conversation_id=c.id
         WHERE m.message_type='user' AND {messages}
         AND ((?1 AND (c.conversation_kind='butler_contact' OR (c.conversation_kind='butler_main'
              AND c.id IN (SELECT butler_conversation_id FROM butler_main_state))))
              OR (?2 AND c.conversation_kind='normal' AND c.is_hidden_from_normal_chat_list=0))
         AND (m.metadata_json IS NULL OR (json_valid(m.metadata_json) AND json_extract(m.metadata_json,'$.origin') IS NULL
              AND json_extract(m.metadata_json,'$.proactive_acceptance') IS NULL
              AND json_extract(m.metadata_json,'$.relay_origin') IS NULL AND json_extract(m.metadata_json,'$.relayOrigin') IS NULL))
         AND NOT EXISTS(SELECT 1 FROM butler_work_followup w WHERE w.execution_input_id=m.id)
         UNION ALL SELECT g.group_id,g.seq,'butler_group',NULL,unixepoch(g.created_at),g.body,
         CASE WHEN g.seq=p.{position} THEN p.{offset} ELSE 0 END
         FROM butler_chat_group_message g LEFT JOIN butler_proactive_cursor p ON p.conversation_id=g.group_id
         WHERE ?3 AND g.kind='message' AND g.sender_member IS NULL AND {posts}
         ")
}

pub(super) fn quote(
    conn: &Connection,
    cfg: &Config,
    conversation: i64,
    position: i64,
    quote: &str,
) -> Result<Option<Source>> {
    use rusqlite::OptionalExtension;
    let row = conn
        .query_row(
            &source_query(false, Selection::Exact),
            params![cfg.private_chats, cfg.normal_chats, cfg.groups, conversation, position],
            |r| {
                Ok(Source {
                    conversation,
                    position,
                    kind: r.get(2)?,
                    assistant: r.get(3)?,
                    time: r.get::<_, Option<i64>>(4)?.unwrap_or_default(),
                    text: r.get(5)?,
                    offset: 0,
                    next_offset: -1,
                })
            },
        )
        .optional()?;
    Ok(row.and_then(|mut source| {
        let visible = crate::utils::turn_context::visible(&source.text);
        if quote.trim().is_empty() || sensitive(visible) {
            return None;
        }
        let start = visible.find(quote)?;
        source.offset = visible[..start].chars().count();
        source.text = quote.to_owned();
        Some(source)
    }))
}

// Search stays with the coordinator. Only its verified, topic-specific selections
// may be returned to a delegate.
pub(super) fn search(db: &Connection, cfg: &Config, term: &str) -> Result<Vec<Source>> {
    ensure!(
        (2..=80).contains(&term.trim().chars().count()) && !sensitive(term),
        "补找原话需提供具体关键词"
    );
    let mut stmt = db
        .prepare(&format!("{} ORDER BY 5 DESC LIMIT 32", source_query(false, Selection::Search)))?;
    let mut rows = stmt.query(params![cfg.private_chats, cfg.normal_chats, cfg.groups, term])?;
    let mut candidates = Vec::new();
    while let Some(r) = rows.next()? {
        let raw: String = r.get(5)?;
        let visible = crate::utils::turn_context::visible(&raw);
        let Some(at) = visible.find(term) else { continue };
        if sensitive(visible) {
            continue;
        }
        let offset = visible[..at].chars().count().saturating_sub(100);
        candidates.push(Source {
            conversation: r.get(0)?,
            position: r.get(1)?,
            kind: r.get(2)?,
            assistant: r.get(3)?,
            time: r.get::<_, Option<i64>>(4)?.unwrap_or_default(),
            text: visible.chars().skip(offset).take(320).collect(),
            offset,
            next_offset: -1,
        });
        if candidates.len() == 12 {
            break;
        }
    }
    Ok(candidates)
}

pub fn read(conn: &Connection, config: &Config, deep: bool) -> Result<Vec<Source>> {
    let mut stmt = conn
        .prepare(&format!("{} ORDER BY 1,2 LIMIT 256", source_query(deep, Selection::Increment)))?;
    let mut rows = stmt.query(params![config.private_chats, config.normal_chats, config.groups])?;
    let mut result = Vec::new();
    let mut remaining = 16_000;
    while let Some(r) = rows.next()? {
        let body: String = r.get(5)?;
        let visible = crate::utils::turn_context::visible(&body);
        if remaining == 0 {
            break;
        }
        let offset: usize = r.get(6)?;
        let mut excerpt = visible.chars().skip(offset);
        let text: String = if sensitive(visible) || visible.trim() == "继续你的工作" {
            String::new()
        } else {
            excerpt.by_ref().take(remaining).collect()
        };
        let size = text.chars().count();
        let next_offset =
            if size == remaining && excerpt.next().is_some() { (offset + size) as i64 } else { -1 };
        result.push(Source {
            conversation: r.get(0)?,
            position: r.get(1)?,
            kind: r.get(2)?,
            assistant: r.get(3)?,
            time: r.get::<_, Option<i64>>(4)?.unwrap_or_default(),
            text,
            offset,
            next_offset,
        });
        remaining -= size;
    }
    Ok(result)
}

pub fn pending(conn: &Connection, config: &Config, deep: bool) -> Result<(usize, i64)> {
    let sql = source_query(deep, Selection::Increment);
    Ok(conn.query_row(
        &format!("SELECT count(*),coalesce(max(timestamp),0) FROM ({sql})"),
        params![config.private_chats, config.normal_chats, config.groups],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}

pub(super) fn advance(conn: &Connection, rows: &[Source], tier: RunTier) -> Result<()> {
    advance_with_mode(conn, rows, tier, false)
}

pub(super) fn advance_with_mode(
    conn: &Connection,
    rows: &[Source],
    tier: RunTier,
    read_from_digest_cursor: bool,
) -> Result<()> {
    // read 按会话、位置排序，每个会话的最后一个片段就是本批读到的边界。
    for thread in rows.chunk_by(|a, b| a.conversation == b.conversation) {
        let row = &thread[thread.len() - 1];
        let deep = if read_from_digest_cursor {
            true
        } else {
            match tier {
                RunTier::LightOnly => false,
                RunTier::DeepOnly => true,
                // 升级沿用轻巡检的输入。两个起点相同时，这批内容才与此前的深度复盘连续。
                RunTier::Escalated => conn.query_row(
                    "SELECT NOT EXISTS(SELECT 1 FROM butler_proactive_cursor WHERE conversation_id=?1
                     AND (pulse_position!=digest_position OR pulse_offset!=digest_offset))",
                    [row.conversation],
                    |r| r.get::<_, bool>(0),
                )?,
            }
        };
        for prefix in if deep { &["pulse", "digest"][..] } else { &["pulse"][..] } {
            let pos = format!("{prefix}_position");
            let offset = format!("{prefix}_offset");
            conn.execute(&format!("INSERT INTO butler_proactive_cursor(conversation_id,{pos},{offset}) VALUES(?1,?2,?3)
                ON CONFLICT(conversation_id) DO UPDATE SET {pos}=excluded.{pos},{offset}=excluded.{offset}
                WHERE excluded.{pos}>{pos} OR (excluded.{pos}={pos} AND {offset}>=0 AND (excluded.{offset}=-1 OR excluded.{offset}>{offset}))"),
                params![row.conversation,row.position,row.next_offset])?;
        }
    }
    Ok(())
}

pub fn verify(conn: &Connection, source: &Source) -> Result<()> {
    let current: String = if source.kind == "butler_group" {
        conn.query_row("SELECT body FROM butler_chat_group_message WHERE group_id=?1 AND seq=?2 AND kind='message' AND sender_member IS NULL",
            params![source.conversation,source.position], |r| r.get(0))?
    } else {
        conn.query_row("SELECT m.content FROM message m JOIN conversation c ON c.id=m.conversation_id
            WHERE m.conversation_id=?1 AND m.id=?2 AND m.message_type='user' AND c.conversation_kind=?3 AND c.assistant_id IS ?4
            AND (c.conversation_kind!='butler_main' OR c.id IN (SELECT butler_conversation_id FROM butler_main_state))
            AND (m.metadata_json IS NULL OR (json_valid(m.metadata_json) AND json_extract(m.metadata_json,'$.origin') IS NULL
            AND json_extract(m.metadata_json,'$.proactive_acceptance') IS NULL
            AND json_extract(m.metadata_json,'$.relay_origin') IS NULL AND json_extract(m.metadata_json,'$.relayOrigin') IS NULL))
            AND NOT EXISTS(SELECT 1 FROM butler_work_followup WHERE execution_input_id=m.id)",
            params![source.conversation,source.position,source.kind,source.assistant], |r| r.get(0))?
    };
    let visible = crate::utils::turn_context::visible(&current);
    ensure!(
        !source.text.is_empty()
            && !sensitive(visible)
            && visible
                .chars()
                .skip(source.offset)
                .take(source.text.chars().count())
                .eq(source.text.chars()),
        "整理来源已变更"
    );
    Ok(())
}

fn clip_text(text: &str, max_chars: usize) -> String {
    let mut out: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        out.push('…');
    }
    out
}

fn sanitize_text(raw: &str, max_chars: usize) -> String {
    let visible = crate::utils::turn_context::visible(raw).trim();
    if visible.is_empty() {
        return String::new();
    }
    if sensitive(visible) {
        return "[已隐藏敏感内容]".into();
    }
    clip_text(visible, max_chars)
}

/// 授权扫描范围内的会话过滤条件（含 butler_task 独立任务；开启定时任务范围时含 scheduled_run 运行会话）。
/// 参数占位符：?1=private_chats, ?2=normal_chats, ?3=groups, ?4=scheduled_tasks
pub(super) const BROWSE_SCOPE_SQL: &str = "((?1 AND (c.conversation_kind IN ('butler_contact','butler_task')
    OR (c.conversation_kind='butler_main' AND c.id IN (SELECT butler_conversation_id FROM butler_main_state))))
    OR (?2 AND c.conversation_kind='normal' AND c.is_hidden_from_normal_chat_list=0)
    OR (?3 AND c.conversation_kind='butler_group')
    OR (?4 AND c.conversation_kind='scheduled_run'))";

fn check_conversation_in_scope(
    conn: &Connection,
    cfg: &Config,
    conversation_id: i64,
) -> Result<Option<(String, String, Option<i64>)>> {
    use rusqlite::OptionalExtension;
    let sql = format!(
        "SELECT c.conversation_kind, coalesce(c.name,''), c.assistant_id
         FROM conversation c WHERE c.id=?5 AND {BROWSE_SCOPE_SQL}"
    );
    Ok(conn
        .query_row(
            &sql,
            params![
                cfg.private_chats,
                cfg.normal_chats,
                cfg.groups,
                cfg.scheduled_tasks,
                conversation_id
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?)
}

/// 校验来自授权会话的任意消息（用户发言、助手回复或群聊公开消息）中的原话摘录。
pub(super) fn quote_any(
    conn: &Connection,
    cfg: &Config,
    conversation: i64,
    position: i64,
    quote_str: &str,
) -> Result<Option<Source>> {
    use rusqlite::OptionalExtension;
    if quote_str.trim().is_empty() {
        return Ok(None);
    }
    let Some((kind, _name, assistant)) = check_conversation_in_scope(conn, cfg, conversation)? else {
        return Ok(None);
    };
    let row: Option<(i64, String)> = if kind == "butler_group" {
        conn.query_row(
            "SELECT unixepoch(created_at), body FROM butler_chat_group_message
             WHERE group_id=?1 AND seq=?2 AND kind='message'",
            params![conversation, position],
            |r| Ok((r.get::<_, Option<i64>>(0)?.unwrap_or_default(), r.get(1)?)),
        )
        .optional()?
    } else {
        conn.query_row(
            "SELECT unixepoch(created_time), content FROM message
             WHERE conversation_id=?1 AND id=?2 AND message_type IN ('user','response','assistant')",
            params![conversation, position],
            |r| Ok((r.get::<_, Option<i64>>(0)?.unwrap_or_default(), r.get(1)?)),
        )
        .optional()?
    };
    Ok(row.and_then(|(time, raw)| {
        let visible = crate::utils::turn_context::visible(&raw);
        if sensitive(visible) {
            return None;
        }
        let start = visible.find(quote_str)?;
        Some(Source {
            conversation,
            position,
            kind,
            assistant,
            time,
            text: quote_str.to_owned(),
            offset: visible[..start].chars().count(),
            next_offset: -1,
        })
    }))
}

#[derive(Debug, Serialize)]
pub struct ConversationSummary {
    pub conversation_id: i64,
    pub kind: String,
    pub name: String,
    pub assistant_id: Option<i64>,
    pub assistant_name: String,
    pub message_count: i64,
    pub latest_time: i64,
    pub last_user_preview: String,
    pub last_assistant_preview: String,
}

/// 按最近活跃时间列出授权范围内的会话与独立任务，供主动整理 Agent 主动“翻看”。
pub(super) fn list_conversations(
    conn: &Connection,
    cfg: &Config,
    assistant_names: &std::collections::HashMap<i64, String>,
    kind_filter: Option<&str>,
    limit: usize,
) -> Result<Vec<ConversationSummary>> {
    let limit = limit.clamp(1, 50) as i64;
    let sql = format!(
        "SELECT c.id, c.conversation_kind, coalesce(c.name,''), c.assistant_id,
                CASE WHEN c.conversation_kind='butler_group'
                     THEN (SELECT count(*) FROM butler_chat_group_message g WHERE g.group_id=c.id AND g.kind='message')
                     ELSE (SELECT count(*) FROM message m WHERE m.conversation_id=c.id AND m.message_type IN ('user','response','assistant'))
                END AS msg_count,
                CASE WHEN c.conversation_kind='butler_group'
                     THEN coalesce((SELECT max(unixepoch(g.created_at)) FROM butler_chat_group_message g WHERE g.group_id=c.id AND g.kind='message'), 0)
                     ELSE coalesce((SELECT max(unixepoch(m.created_time)) FROM message m WHERE m.conversation_id=c.id AND m.message_type IN ('user','response','assistant')), 0)
                END AS latest_ts
         FROM conversation c
         WHERE {BROWSE_SCOPE_SQL}
           AND ((?5 IS NULL AND c.conversation_kind!='scheduled_run') OR c.conversation_kind=?5)
         ORDER BY latest_ts DESC, c.id DESC
         LIMIT ?6"
    );
    let mut stmt = conn.prepare(&sql)?;
    let raw_rows: Vec<(i64, String, String, Option<i64>, i64, i64)> = stmt
        .query_map(
            params![
                cfg.private_chats,
                cfg.normal_chats,
                cfg.groups,
                cfg.scheduled_tasks,
                kind_filter,
                limit
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut out = Vec::with_capacity(raw_rows.len());
    for (cid, kind, name, assistant_id, msg_count, latest_time) in raw_rows {
        if msg_count == 0 {
            continue;
        }
        let assistant_name = assistant_id
            .and_then(|id| assistant_names.get(&id).cloned())
            .unwrap_or_default();
        let (last_user, last_assistant) = if kind == "butler_group" {
            let u: Option<String> = conn
                .query_row(
                    "SELECT body FROM butler_chat_group_message WHERE group_id=?1 AND kind='message' AND sender_member IS NULL ORDER BY seq DESC LIMIT 1",
                    [cid],
                    |r| r.get(0),
                )
                .ok();
            let a: Option<String> = conn
                .query_row(
                    "SELECT body FROM butler_chat_group_message WHERE group_id=?1 AND kind='message' AND sender_member IS NOT NULL ORDER BY seq DESC LIMIT 1",
                    [cid],
                    |r| r.get(0),
                )
                .ok();
            (u.unwrap_or_default(), a.unwrap_or_default())
        } else {
            let u: Option<String> = conn
                .query_row(
                    "SELECT content FROM message WHERE conversation_id=?1 AND message_type='user' ORDER BY id DESC LIMIT 1",
                    [cid],
                    |r| r.get(0),
                )
                .ok();
            let a: Option<String> = conn
                .query_row(
                    "SELECT content FROM message WHERE conversation_id=?1 AND message_type IN ('response','assistant') AND trim(content)!='' ORDER BY id DESC LIMIT 1",
                    [cid],
                    |r| r.get(0),
                )
                .ok();
            (u.unwrap_or_default(), a.unwrap_or_default())
        };
        out.push(ConversationSummary {
            conversation_id: cid,
            kind,
            name,
            assistant_id,
            assistant_name,
            message_count: msg_count,
            latest_time,
            last_user_preview: sanitize_text(&last_user, 200),
            last_assistant_preview: sanitize_text(&last_assistant, 240),
        });
    }
    Ok(out)
}

#[derive(Debug, Serialize)]
pub struct ThreadEntry {
    pub position: i64,
    pub role: String,
    pub speaker: String,
    pub time: i64,
    pub text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct ThreadPage {
    pub conversation_id: i64,
    pub kind: String,
    pub name: String,
    pub assistant_id: Option<i64>,
    pub assistant_name: String,
    pub messages: Vec<ThreadEntry>,
    pub has_more_before: bool,
}

// 工具调用与消息分库。只读当前会话和消息的状态，不读取参数或结果正文。
fn load_tool_call_labels(mcp: &Connection, conversation_id: i64, message_id: i64) -> Result<Vec<String>> {
    let mut stmt = mcp.prepare_cached(
        "SELECT server_name, tool_name, status FROM mcp_tool_call
         WHERE conversation_id=?1 AND (assistant_message_id=?2 OR (assistant_message_id IS NULL AND message_id=?2))
         ORDER BY id",
    )?;
    let labels = stmt.query_map(params![conversation_id, message_id], |r| {
        let server: String = r.get(0)?;
        let tool: String = r.get(1)?;
        let status: String = r.get(2)?;
        Ok(format!("{server}/{tool}({status})"))
    })?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(labels)
}

/// 读取指定会话的完整对话上下文（包含用户发言、助手回复与工具调用摘要），供主动整理 Agent 按需翻看。
pub(super) fn read_thread(
    conn: &Connection,
    mcp: &Connection,
    cfg: &Config,
    assistant_names: &std::collections::HashMap<i64, String>,
    conversation_id: i64,
    before_position: Option<i64>,
    after_position: Option<i64>,
    around_position: Option<i64>,
    limit: usize,
) -> Result<ThreadPage> {
    let (kind, name, assistant_id) = check_conversation_in_scope(conn, cfg, conversation_id)?
        .ok_or_else(|| anyhow::anyhow!("会话 #{conversation_id} 不存在或不在主动整理授权范围内"))?;
    let assistant_name = assistant_id
        .and_then(|id| assistant_names.get(&id).cloned())
        .unwrap_or_default();
    let limit = limit.clamp(1, 40) as i64;
    let fetch_limit = limit + 1;

    let mut entries = Vec::new();
    let mut has_more_before = false;

    if kind == "butler_group" {
        let mut raw: Vec<(i64, Option<i64>, i64, String)> = if let Some(around) = around_position {
            let half = (limit / 2).max(1);
            let mut before_stmt = conn.prepare(
                "SELECT seq, sender_member, coalesce(unixepoch(created_at),0), body
                 FROM butler_chat_group_message
                 WHERE group_id=?1 AND kind='message' AND seq<=?2
                 ORDER BY seq DESC LIMIT ?3",
            )?;
            let mut before_rows: Vec<_> = before_stmt
                .query_map(params![conversation_id, around, half + 1], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if before_rows.len() as i64 > half {
                has_more_before = true;
                before_rows.truncate(half as usize);
            }
            before_rows.reverse();
            let mut after_stmt = conn.prepare(
                "SELECT seq, sender_member, coalesce(unixepoch(created_at),0), body
                 FROM butler_chat_group_message
                 WHERE group_id=?1 AND kind='message' AND seq>?2
                 ORDER BY seq ASC LIMIT ?3",
            )?;
            let after_rows: Vec<_> = after_stmt
                .query_map(params![conversation_id, around, limit - half], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            before_rows.extend(after_rows);
            before_rows
        } else if let Some(after) = after_position {
            let mut stmt = conn.prepare(
                "SELECT seq, sender_member, coalesce(unixepoch(created_at),0), body
                 FROM butler_chat_group_message
                 WHERE group_id=?1 AND kind='message' AND seq>?2
                 ORDER BY seq ASC LIMIT ?3",
            )?;
            let rows = stmt
                .query_map(params![conversation_id, after, limit], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        } else {
            let mut stmt = conn.prepare(
                "SELECT seq, sender_member, coalesce(unixepoch(created_at),0), body
                 FROM butler_chat_group_message
                 WHERE group_id=?1 AND kind='message' AND (?2 IS NULL OR seq<?2)
                 ORDER BY seq DESC LIMIT ?3",
            )?;
            let mut rows: Vec<_> = stmt
                .query_map(params![conversation_id, before_position, fetch_limit], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if rows.len() as i64 > limit {
                has_more_before = true;
                rows.truncate(limit as usize);
            }
            rows.reverse();
            rows
        };
        for (seq, sender_member, time, body) in raw.drain(..) {
            let role = if sender_member.is_none() { "user" } else { "assistant" };
            let speaker = match sender_member {
                None => "用户".to_string(),
                Some(mid) => assistant_names.get(&mid).cloned().unwrap_or_else(|| format!("成员 #{mid}")),
            };
            entries.push(ThreadEntry {
                position: seq,
                role: role.into(),
                speaker,
                time,
                text: sanitize_text(&body, 2000),
                tool_calls: Vec::new(),
            });
        }
    } else {
        let mut raw: Vec<(i64, String, i64, String)> = if let Some(around) = around_position {
            let half = (limit / 2).max(1);
            let mut before_stmt = conn.prepare(
                "SELECT id, message_type, coalesce(unixepoch(created_time),0), content
                 FROM message
                 WHERE conversation_id=?1 AND message_type IN ('user','response','assistant','error') AND id<=?2
                 ORDER BY id DESC LIMIT ?3",
            )?;
            let mut before_rows: Vec<_> = before_stmt
                .query_map(params![conversation_id, around, half + 1], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if before_rows.len() as i64 > half {
                has_more_before = true;
                before_rows.truncate(half as usize);
            }
            before_rows.reverse();
            let mut after_stmt = conn.prepare(
                "SELECT id, message_type, coalesce(unixepoch(created_time),0), content
                 FROM message
                 WHERE conversation_id=?1 AND message_type IN ('user','response','assistant','error') AND id>?2
                 ORDER BY id ASC LIMIT ?3",
            )?;
            let after_rows: Vec<_> = after_stmt
                .query_map(params![conversation_id, around, limit - half], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            before_rows.extend(after_rows);
            before_rows
        } else if let Some(after) = after_position {
            let mut stmt = conn.prepare(
                "SELECT id, message_type, coalesce(unixepoch(created_time),0), content
                 FROM message
                 WHERE conversation_id=?1 AND message_type IN ('user','response','assistant','error') AND id>?2
                 ORDER BY id ASC LIMIT ?3",
            )?;
            let rows = stmt
                .query_map(params![conversation_id, after, limit], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, message_type, coalesce(unixepoch(created_time),0), content
                 FROM message
                 WHERE conversation_id=?1 AND message_type IN ('user','response','assistant','error')
                   AND (?2 IS NULL OR id<?2)
                 ORDER BY id DESC LIMIT ?3",
            )?;
            let mut rows: Vec<_> = stmt
                .query_map(params![conversation_id, before_position, fetch_limit], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if rows.len() as i64 > limit {
                has_more_before = true;
                rows.truncate(limit as usize);
            }
            rows.reverse();
            rows
        };

        for (mid, msg_type, time, content) in raw.drain(..) {
            let text = sanitize_text(&content, 2400);
            let tool_calls = if msg_type != "user" {
                load_tool_call_labels(mcp, conversation_id, mid).context("读取工具执行状态失败，不能据此判断工具未执行")?
            } else {
                Vec::new()
            };
            if text.is_empty() && tool_calls.is_empty() {
                continue;
            }
            let (role, speaker) = match msg_type.as_str() {
                "user" => ("user", "用户".to_string()),
                "error" => ("error", "错误".to_string()),
                _ => (
                    "assistant",
                    if assistant_name.is_empty() { "助手".to_string() } else { assistant_name.clone() },
                ),
            };
            entries.push(ThreadEntry {
                position: mid,
                role: role.into(),
                speaker,
                time,
                text,
                tool_calls,
            });
        }
    }

    Ok(ThreadPage {
        conversation_id,
        kind,
        name,
        assistant_id,
        assistant_name,
        messages: entries,
        has_more_before,
    })
}

#[derive(Debug, Serialize)]
pub struct SearchHit {
    pub conversation_id: i64,
    pub conversation_name: String,
    pub kind: String,
    pub assistant_id: Option<i64>,
    pub assistant_name: String,
    pub position: i64,
    pub role: String,
    pub time: i64,
    pub text: String,
}

/// 在授权范围内全文检索用户发言与助手回复（大小写不敏感），供主动整理追查 PR、仓库、问题线索。
pub(super) fn search_all(
    conn: &Connection,
    cfg: &Config,
    assistant_names: &std::collections::HashMap<i64, String>,
    term: &str,
    assistant_filter: Option<i64>,
    conversation_filter: Option<i64>,
    limit: usize,
) -> Result<Vec<SearchHit>> {
    let trimmed = term.trim();
    ensure!(
        (2..=80).contains(&trimmed.chars().count()) && !sensitive(trimmed),
        "检索关键词须为 2-80 字且不含敏感信息"
    );
    let limit = limit.clamp(1, 24);
    let needle_lc = trimmed.to_lowercase();
    let vis_msg = crate::utils::turn_context::visible_sql("m.content");
    let vis_grp = crate::utils::turn_context::visible_sql("g.body");
    let sql = format!(
        "SELECT c.id, coalesce(c.name,''), c.conversation_kind, c.assistant_id,
                m.id, CASE WHEN m.message_type='user' THEN 'user' ELSE 'assistant' END,
                coalesce(unixepoch(m.created_time),0) AS ts, m.content
         FROM conversation c JOIN message m ON c.id=m.conversation_id
         WHERE {BROWSE_SCOPE_SQL}
           AND c.conversation_kind!='butler_group'
           AND m.message_type IN ('user','response','assistant')
           AND instr(lower({vis_msg}), lower(?5))>0
           AND (?6 IS NULL OR c.assistant_id=?6)
           AND (?7 IS NULL OR c.id=?7)
         UNION ALL
         SELECT g.group_id, coalesce(c.name,''), 'butler_group', g.sender_member,
                g.seq, CASE WHEN g.sender_member IS NULL THEN 'user' ELSE 'assistant' END,
                coalesce(unixepoch(g.created_at),0) AS ts, g.body
         FROM butler_chat_group_message g JOIN conversation c ON c.id=g.group_id
         WHERE ?3 AND c.conversation_kind='butler_group' AND g.kind='message'
           AND instr(lower({vis_grp}), lower(?5))>0
           AND (?6 IS NULL OR g.sender_member=?6)
           AND (?7 IS NULL OR g.group_id=?7)
         ORDER BY ts DESC
         LIMIT 60"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params![
        cfg.private_chats,
        cfg.normal_chats,
        cfg.groups,
        cfg.scheduled_tasks,
        trimmed,
        assistant_filter,
        conversation_filter,
    ])?;
    let mut hits = Vec::new();
    while let Some(r) = rows.next()? {
        let raw: String = r.get(7)?;
        let visible = crate::utils::turn_context::visible(&raw);
        if sensitive(visible) {
            continue;
        }
        let lower = visible.to_lowercase();
        let Some(byte_at) = lower.find(&needle_lc) else { continue };
        let char_at = lower[..byte_at].chars().count();
        let start = char_at.saturating_sub(140);
        let excerpt: String = visible.chars().skip(start).take(480).collect();
        let aid: Option<i64> = r.get(3)?;
        let assistant_name = aid.and_then(|id| assistant_names.get(&id).cloned()).unwrap_or_default();
        hits.push(SearchHit {
            conversation_id: r.get(0)?,
            conversation_name: r.get(1)?,
            kind: r.get(2)?,
            assistant_id: aid,
            assistant_name,
            position: r.get(4)?,
            role: r.get(5)?,
            time: r.get(6)?,
            text: excerpt,
        });
        if hits.len() >= limit {
            break;
        }
    }
    Ok(hits)
}

#[derive(Debug, Serialize)]
pub struct EnrichedTurn {
    pub conversation: i64,
    pub conversation_name: String,
    pub kind: String,
    pub assistant_id: Option<i64>,
    pub assistant_name: String,
    pub position: i64,
    pub time: i64,
    pub user_text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub assistant_reply_preview: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assistant_reply_position: Option<i64>,
}

/// 将本轮新增的用户发言补全上下文元数据（会话名、助手名、以及紧随其后的助手回复摘要），
/// 避免整理模型和初筛器只看到“帮我提个PR”这类无头无尾的单边消息。
pub(super) fn enrich_sources(
    conn: &Connection,
    rows: &[Source],
    assistant_names: &std::collections::HashMap<i64, String>,
) -> Vec<EnrichedTurn> {
    let mut conv_name_cache: std::collections::HashMap<i64, String> = std::collections::HashMap::new();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        if row.text.is_empty() {
            continue;
        }
        let conv_name = conv_name_cache
            .entry(row.conversation)
            .or_insert_with(|| {
                conn.query_row(
                    "SELECT coalesce(name,'') FROM conversation WHERE id=?1",
                    [row.conversation],
                    |r| r.get(0),
                )
                .unwrap_or_default()
            })
            .clone();
        let assistant_name = row
            .assistant
            .and_then(|id| assistant_names.get(&id).cloned())
            .unwrap_or_default();
        let (reply_pos, reply_preview) = if row.kind == "butler_group" {
            conn.query_row(
                "SELECT seq, body FROM butler_chat_group_message
                 WHERE group_id=?1 AND kind='message' AND sender_member IS NOT NULL AND seq>?2
                 ORDER BY seq ASC LIMIT 1",
                params![row.conversation, row.position],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .ok()
            .map(|(seq, body)| (Some(seq), sanitize_text(&body, 500)))
            .unwrap_or((None, String::new()))
        } else {
            conn.query_row(
                "SELECT id, content FROM message
                 WHERE conversation_id=?1 AND message_type IN ('response','assistant')
                   AND id>?2 AND trim(content)!=''
                   AND NOT EXISTS(SELECT 1 FROM message u WHERE u.conversation_id=?1 AND u.message_type='user' AND u.id>?2 AND u.id<message.id)
                 ORDER BY id DESC LIMIT 1",
                params![row.conversation, row.position],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .ok()
            .map(|(mid, body)| (Some(mid), sanitize_text(&body, 600)))
            .unwrap_or((None, String::new()))
        };
        out.push(EnrichedTurn {
            conversation: row.conversation,
            conversation_name: conv_name,
            kind: row.kind.clone(),
            assistant_id: row.assistant,
            assistant_name,
            position: row.position,
            time: row.time,
            user_text: row.text.clone(),
            assistant_reply_preview: reply_preview,
            assistant_reply_position: reply_pos,
        });
    }
    out
}
