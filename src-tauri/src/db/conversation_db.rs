use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use chrono::{prelude::*, SecondsFormat};
use rusqlite::{params, types::Type, Connection, OptionalExtension, Result};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value as JsonValue;
use tracing::{debug, instrument};

use crate::errors::AppError;
use crate::utils::db_utils::{get_datetime_from_row, get_required_datetime_from_row};

use super::get_db_write_lock;

/// 已归档的管家联系人私聊：保留消息供检索与只读查看，不再是该助手的当前私聊（`butler_contact`）。
pub const BUTLER_CONTACT_ARCHIVE_KIND: &str = "butler_contact_archive";

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq)]
pub enum AttachmentType {
    Image = 1,
    Text = 2,
    PDF = 3,
    Word = 4,
    PowerPoint = 5,
    Excel = 6,
    Skill = 7,
    /// In-memory assistant context part. Persisted in message metadata, never in the files table.
    #[serde(skip)]
    DeepSeekReplay,
    File = 9,
}

impl TryFrom<i64> for AttachmentType {
    type Error = rusqlite::Error;

    fn try_from(value: i64) -> std::result::Result<Self, Self::Error> {
        match value {
            1 => Ok(AttachmentType::Image),
            2 => Ok(AttachmentType::Text),
            3 => Ok(AttachmentType::PDF),
            4 => Ok(AttachmentType::Word),
            5 => Ok(AttachmentType::PowerPoint),
            6 => Ok(AttachmentType::Excel),
            7 => Ok(AttachmentType::Skill),
            9 => Ok(AttachmentType::File),
            _ => Err(rusqlite::Error::FromSqlConversionFailure(
                2,
                rusqlite::types::Type::Integer,
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("Invalid attachment type: {}", value),
                )),
            )),
        }
    }
}

fn serialize_datetime_millis<S>(dt: &DateTime<Utc>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    serializer.serialize_str(&dt.to_rfc3339_opts(SecondsFormat::Millis, true))
}

fn serialize_option_datetime_millis<S>(
    dt: &Option<DateTime<Utc>>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    match dt {
        Some(value) => {
            serializer.serialize_str(&value.to_rfc3339_opts(SecondsFormat::Millis, true))
        }
        None => serializer.serialize_none(),
    }
}

fn deserialize_string_array(index: usize, raw: String, column_name: &str) -> Result<Vec<String>> {
    serde_json::from_str::<Vec<String>>(&raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("Invalid {column_name} JSON: {error}"),
            )),
        )
    })
}

pub(super) fn ensure_column_exists(
    conn: &Connection,
    table_name: &str,
    column_name: &str,
    column_definition: &str,
) -> Result<()> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table_name})"))?;
    let existing_columns =
        stmt.query_map([], |row| row.get::<_, String>(1))?.collect::<rusqlite::Result<Vec<_>>>()?;
    if existing_columns.iter().any(|existing| existing == column_name) {
        return Ok(());
    }

    conn.execute(
        &format!("ALTER TABLE {table_name} ADD COLUMN {column_name} {column_definition}"),
        [],
    )?;
    Ok(())
}

/// Recover completed model requests whose tool response was left open by older stream writers.
pub(crate) fn backfill_tool_response_finish_times(conn: &Connection) -> Result<usize> {
    conn.execute(
        "WITH candidates AS (
            SELECT id, conversation_id, created_time, first_token_time,
                   json_extract(CASE WHEN json_valid(metadata_json) THEN metadata_json END,
                                '$.generation_duration_ms') AS duration_ms
            FROM message
            WHERE message_type='response' AND finish_time IS NULL
              AND json_array_length(CASE WHEN json_valid(tool_calls_json) THEN tool_calls_json END)>0
        ), completed AS MATERIALIZED (
            SELECT c.id, COALESCE(
                CASE WHEN typeof(c.duration_ms)='integer' AND c.duration_ms>0 THEN
                    strftime('%Y-%m-%d %H:%M:%f+00:00', c.first_token_time,
                             printf('+%.3f seconds', c.duration_ms/1000.0))
                END,
                (SELECT min(child.created_time) FROM message child
                 WHERE child.parent_id=c.id AND child.conversation_id=c.conversation_id
                   AND child.message_type IN ('reasoning','response') AND child.id>c.id
                   AND child.created_time>=c.created_time)
            ) AS ended_at FROM candidates c
        )
        UPDATE message SET finish_time=completed.ended_at FROM completed
        WHERE message.id=completed.id AND completed.ended_at IS NOT NULL",
        [],
    )
}

fn sqlite_write_lock_poisoned_error(db_name: &str) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
        std::io::ErrorKind::Other,
        format!("{db_name} write lock poisoned"),
    )))
}

#[derive(Debug, Default, Clone)]
pub(crate) struct PersistedUsageMetadata {
    pub(crate) usage_source: Option<String>,
    pub(crate) generation_duration_ms: Option<i64>,
    pub(crate) opencode_go: Option<JsonValue>,
    pub(crate) thought_tokens: i64,
    pub(crate) cached_input_tokens: i64,
    pub(crate) cached_read_tokens: i64,
    pub(crate) cached_write_tokens: i64,
}

pub(crate) fn parse_persisted_usage_metadata(raw: Option<&str>) -> PersistedUsageMetadata {
    let Some(raw) = raw else {
        return PersistedUsageMetadata::default();
    };
    let Ok(JsonValue::Object(map)) = serde_json::from_str::<JsonValue>(raw) else {
        return PersistedUsageMetadata::default();
    };

    let cached_input_tokens = map
        .get("cached_input_tokens")
        .or_else(|| map.get("cached_read_tokens"))
        .and_then(|value| value.as_i64())
        .unwrap_or(0);

    PersistedUsageMetadata {
        generation_duration_ms: map.get("generation_duration_ms").and_then(JsonValue::as_i64).filter(|n| *n > 0),
        opencode_go: map.get("opencode_go").filter(|v| v.is_object()).cloned(),
        usage_source: map
            .get("usage_source")
            .and_then(|value| value.as_str())
            .map(ToOwned::to_owned),
        thought_tokens: map.get("thought_tokens").and_then(|value| value.as_i64()).unwrap_or(0),
        cached_input_tokens,
        cached_read_tokens: cached_input_tokens,
        cached_write_tokens: map
            .get("cached_write_tokens")
            .or_else(|| map.get("cache_creation_tokens"))
            .and_then(|value| value.as_i64())
            .unwrap_or(0),
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Conversation {
    pub id: i64,
    pub name: String,
    pub assistant_id: Option<i64>,
    #[serde(serialize_with = "serialize_datetime_millis")]
    pub created_time: DateTime<Utc>,
    #[serde(serialize_with = "serialize_datetime_millis")]
    pub updated_time: DateTime<Utc>,
    pub conversation_kind: String,
    pub parent_butler_conversation_id: Option<i64>,
    pub source_task_title: Option<String>,
    pub is_hidden_from_normal_chat_list: bool,
    pub channel_source: Option<String>,
    pub butler_task_status: Option<String>,
    pub butler_task_summary: Option<String>,
    #[serde(serialize_with = "serialize_option_datetime_millis")]
    pub butler_task_finalized_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Message {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub conversation_id: i64,
    pub message_type: String,
    pub content: String,
    pub llm_model_id: Option<i64>,
    pub llm_model_name: Option<String>,
    #[serde(serialize_with = "serialize_datetime_millis")]
    pub created_time: DateTime<Utc>,
    #[serde(serialize_with = "serialize_option_datetime_millis")]
    pub start_time: Option<DateTime<Utc>>,
    #[serde(serialize_with = "serialize_option_datetime_millis")]
    pub finish_time: Option<DateTime<Utc>>,
    pub token_count: i32,
    pub input_token_count: i32,
    pub output_token_count: i32,
    pub generation_group_id: Option<String>,
    pub parent_group_id: Option<String>,
    pub tool_calls_json: Option<String>, // 保存原始 tool_calls JSON
    pub metadata_json: Option<String>,
    #[serde(serialize_with = "serialize_option_datetime_millis")]
    pub first_token_time: Option<DateTime<Utc>>, // 首个 token 到达时间
    pub ttft_ms: Option<i64>,            // Time to First Token (毫秒)
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct LargeMessagePreviewMetadata {
    pub line_count: usize,
    pub payload_char_count: usize,
    pub content_hash: String,
    pub reason: String,
    pub should_preview: bool,
    pub summary: String,
    pub preview_text: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct MessageDetail {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub conversation_id: i64,
    pub message_type: String,
    pub content: String,
    pub llm_model_id: Option<i64>,
    #[serde(serialize_with = "serialize_datetime_millis")]
    pub created_time: DateTime<Utc>,
    #[serde(serialize_with = "serialize_option_datetime_millis")]
    pub start_time: Option<DateTime<Utc>>,
    #[serde(serialize_with = "serialize_option_datetime_millis")]
    pub finish_time: Option<DateTime<Utc>>,
    pub token_count: i32,
    pub input_token_count: i32,
    pub output_token_count: i32,
    pub generation_group_id: Option<String>,
    pub parent_group_id: Option<String>,
    pub tool_calls_json: Option<String>,
    pub metadata_json: Option<String>,
    #[serde(serialize_with = "serialize_option_datetime_millis")]
    pub first_token_time: Option<DateTime<Utc>>, // 首个 token 到达时间
    pub ttft_ms: Option<i64>, // Time to First Token (毫秒)
    pub attachment_list: Vec<MessageAttachment>,
    pub regenerate: Vec<MessageDetail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub large_message_preview: Option<LargeMessagePreviewMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub butler_final_text: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct MessageAttachment {
    pub id: i64,
    pub message_id: i64,
    pub attachment_type: AttachmentType,
    pub attachment_url: Option<String>,
    pub attachment_content: Option<String>,
    pub attachment_hash: Option<String>,
    pub use_vector: bool,
    pub token_count: Option<i32>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct QueuedConversationMessage {
    pub id: i64,
    pub conversation_id: i64,
    pub queue_kind: String,
    pub status: String,
    pub request_json: String,
    pub prompt: String,
    pub assistant_id: i64,
    #[serde(serialize_with = "serialize_datetime_millis")]
    pub created_time: DateTime<Utc>,
    #[serde(serialize_with = "serialize_datetime_millis")]
    pub updated_time: DateTime<Utc>,
}

pub trait Repository<T> {
    fn create(&self, item: &T) -> Result<T>;
    fn read(&self, id: i64) -> Result<Option<T>>;
    fn update(&self, item: &T) -> Result<()>;
    fn delete(&self, id: i64) -> Result<()>;
}

pub struct ConversationRepository {
    conn: Connection,
    write_lock: Arc<Mutex<()>>,
}

impl ConversationRepository {
    #[instrument(level = "debug", skip(conn))]
    #[allow(dead_code)]
    pub fn new(conn: Connection) -> Self {
        Self::new_with_write_lock(conn, Arc::new(Mutex::new(())))
    }

    #[instrument(level = "debug", skip(conn, write_lock))]
    pub fn new_with_write_lock(conn: Connection, write_lock: Arc<Mutex<()>>) -> Self {
        ConversationRepository { conn, write_lock }
    }

    pub fn into_connection(self) -> Connection {
        self.conn
    }

    // 远程历史读取的原始记录过滤条件（普通聊天也使用）。管家未读与提醒使用 butler_contact::public_reply_sql。
    pub(crate) const PUBLIC_BUTLER_REPLY: &'static str = "r.finish_time IS NOT NULL
        AND r.message_type IN ('assistant','response') AND trim(r.content) NOT IN ('','[[NO_REPLY]]')
        AND r.content NOT LIKE '%<!-- MCP_TOOL_CALL%' AND r.content NOT LIKE '%<mcp_tool_call%'
        AND coalesce(r.tool_calls_json,'') IN ('','[]','null')
        AND CASE WHEN json_valid(r.metadata_json) THEN coalesce(json_extract(r.metadata_json,'$.origin'),'') NOT IN ('internal','butler_peer') ELSE 1 END
        AND coalesce((SELECT CASE WHEN json_valid(u.metadata_json) THEN
            CASE WHEN json_extract(u.metadata_json,'$.origin')='butler_peer' THEN
                coalesce(json_extract(u.metadata_json,'$.audience')='user', json_extract(u.metadata_json,'$.leg') IN ('reply','receipt'),0)
            ELSE 1 END ELSE 1 END FROM message u
            WHERE u.conversation_id=r.conversation_id AND u.message_type='user' AND u.id<r.id ORDER BY u.id DESC LIMIT 1),1)";

    pub fn public_butler_reply(&self, conversation: i64, message: i64) -> Result<Option<String>> {
        let reply = super::butler_contact::public_reply_sql(&self.conn)?;
        let body = super::butler_contact::reply_body_sql("r");
        self.conn.query_row(&format!("SELECT {body}
            FROM message r WHERE r.id=?1 AND r.conversation_id=?2 AND {reply}"),
            params![message, conversation], |r| r.get(0)).optional()
    }

    pub fn butler_contact_previews(&self) -> Result<Vec<serde_json::Value>> {
        // 用户消息只取原话，不带本轮附加上下文。
        let mut stmt = self.conn.prepare(&format!(
            "SELECT CASE WHEN c.conversation_kind='butler_main' THEN 0 ELSE c.assistant_id END, c.id, nullif(max(coalesce(p.anchor,0),coalesce(m.id,0)),0),
                    CASE WHEN p.anchor IS NOT NULL AND p.anchor >= coalesce(m.id,0) THEN substr(
                        CASE WHEN p.outgoing THEN '发给 ' ELSE '来自 ' END ||
                        CASE WHEN c.id=e.owner THEN e.recipient ELSE e.sender END || '：' ||
                        CASE WHEN p.leg='request' THEN e.body ELSE e.reply END,1,140)
                    WHEN m.message_type='user' THEN substr({visible},1,140)
                    WHEN m.id IS NOT NULL THEN substr({body},1,140) END,
                    (SELECT max(r.id) FROM message r WHERE r.conversation_id=c.id AND {reply}),
                    EXISTS(SELECT 1 FROM message r WHERE r.conversation_id=c.id
                        AND NOT EXISTS(SELECT 1 FROM butler_read_reply seen WHERE seen.message_id=r.id) AND {reply})
             FROM conversation c LEFT JOIN message m ON m.id=(
                 SELECT r.id FROM message r WHERE r.conversation_id=c.id AND (
                    (r.message_type='user' AND trim(r.content)<>''
                        AND butler_turn_kind(r.message_type,r.metadata_json,r.parent_id)='user')
                    OR ({reply}))
                 ORDER BY r.id DESC LIMIT 1)
             LEFT JOIN butler_peer_post p ON p.id=(SELECT id FROM butler_peer_post WHERE conversation_id=c.id ORDER BY anchor DESC,id DESC LIMIT 1)
             LEFT JOIN butler_peer_exchange e ON e.id=p.exchange_id
             WHERE (c.conversation_kind='butler_contact' AND c.assistant_id IS NOT NULL) OR
                 (c.conversation_kind='butler_main' AND c.id IN (SELECT butler_conversation_id FROM butler_main_state)) ORDER BY c.id",
            reply = super::butler_contact::public_reply_sql(&self.conn)?,
            body = super::butler_contact::reply_body_sql("m"),
            visible = crate::utils::turn_context::visible_sql("m.content"),
        ))?;
        let rows = stmt.query_map([], |row| Ok(serde_json::json!({
            "assistantId":row.get::<_,i64>(0)?, "conversationId":row.get::<_,i64>(1)?,
            "messageId":row.get::<_,Option<i64>>(2)?, "replyId":row.get::<_,Option<i64>>(4)?, "unread":row.get::<_,bool>(5)?,
            // 助手引用回复的标记只在聊天里显示成引用，摘要只显示正文。
            "preview":row.get::<_,Option<String>>(3)?.map(|text| crate::utils::reply_quote::strip(&text).to_string()),
        })))?;
        rows.collect()
    }

    pub fn open_butler_contact(&self, assistant_id: i64, name: &str) -> Result<i64> {
        // Fast lock-free read path: existing contacts need neither the write mutex nor an INSERT.
        if let Some(existing) = super::butler_contact::current(&self.conn, assistant_id)? {
            return Ok(existing);
        }
        self.with_serialized_write(|conn| {
            // The guarded INSERT is one SQLite write statement even across connections.
            conn.execute(
                "INSERT INTO conversation (name, assistant_id, created_time, updated_time,
                     conversation_kind, is_hidden_from_normal_chat_list, assistant_type_revision)
                 SELECT ?1, ?2, ?3, ?3, 'butler_contact', 1, coalesce((SELECT revision FROM assistant_chat_revision WHERE assistant_id=?2),0) WHERE NOT EXISTS
                 (SELECT 1 FROM conversation WHERE assistant_id=?2 AND conversation_kind='butler_contact')",
                rusqlite::params![name, assistant_id, Utc::now()],
            )?;
            super::butler_contact::current(conn, assistant_id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
        })
    }

    /// 归档助手当前的管家私聊并新开一条，见 [`archive_butler_contact_conversation`]。
    pub fn archive_butler_contact(&self, assistant_id: i64, name: &str, archived_name: &str) -> Result<(Vec<i64>, i64)> {
        self.with_serialized_write(|conn| archive_butler_contact_conversation(conn, assistant_id, name, archived_name))
    }

    fn with_serialized_write<T, F>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection) -> Result<T>,
    {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| sqlite_write_lock_poisoned_error("conversation.db"))?;
        f(&self.conn)
    }

    #[instrument(level = "debug", skip(self), fields(page = page, per_page = per_page))]
    pub fn list(&self, page: u32, per_page: u32) -> Result<Vec<Conversation>> {
        let offset = (page - 1) * per_page;
        let mut stmt = self.conn.prepare(
            "SELECT id, name, assistant_id, created_time, updated_time, conversation_kind,
                    parent_butler_conversation_id, source_task_title,
                    is_hidden_from_normal_chat_list, channel_source, butler_task_status,
                    butler_task_summary, butler_task_finalized_at
              FROM conversation
             WHERE COALESCE(is_hidden_from_normal_chat_list, 0) = 0
             ORDER BY created_time DESC
             LIMIT ?1 OFFSET ?2",
        )?;
        let rows = stmt.query_map(&[&per_page, &offset], |row| {
            Ok(Conversation {
                id: row.get(0)?,
                name: row.get(1)?,
                assistant_id: row.get(2)?,
                created_time: get_required_datetime_from_row(row, 3, "created_time")?,
                updated_time: get_required_datetime_from_row(row, 4, "updated_time")?,
                conversation_kind: row.get(5)?,
                parent_butler_conversation_id: row.get(6)?,
                source_task_title: row.get(7)?,
                is_hidden_from_normal_chat_list: row.get(8)?,
                channel_source: row.get(9)?,
                butler_task_status: row.get(10)?,
                butler_task_summary: row.get(11)?,
                butler_task_finalized_at: get_datetime_from_row(row, 12)?,
            })
        })?;
        rows.collect()
    }

    /// List conversations with optional filters for conversation_kind and fuzzy search.
    /// When `search` is provided, matches against conversation name and message content.
    #[instrument(level = "debug", skip(self), fields(page = page, per_page = per_page, conversation_kind = ?conversation_kind, search = ?search))]
    pub fn list_with_filters(
        &self,
        page: u32,
        per_page: u32,
        conversation_kind: Option<&str>,
        search: Option<&str>,
    ) -> Result<Vec<Conversation>> {
        let offset = (page - 1) * per_page;
        let kind = conversation_kind.unwrap_or("normal");
        let search_pattern =
            search.filter(|s| !s.trim().is_empty()).map(|s| format!("%{}%", s.trim()));

        let sql = if search_pattern.is_some() {
            // 用户消息只按原话匹配，本轮附加上下文（记忆、工作记录等）不参与搜索。
            format!("SELECT DISTINCT c.id, c.name, c.assistant_id, c.created_time, c.updated_time,
                    c.conversation_kind, c.parent_butler_conversation_id, c.source_task_title,
                    c.is_hidden_from_normal_chat_list, c.channel_source, c.butler_task_status,
                    c.butler_task_summary, c.butler_task_finalized_at
               FROM conversation c
               LEFT JOIN message m ON m.conversation_id = c.id
              WHERE (c.conversation_kind = ?1 OR (?1='normal' AND c.conversation_kind='normal_archive'))
                AND (c.name LIKE ?2 COLLATE NOCASE OR {} LIKE ?2 COLLATE NOCASE)
              ORDER BY c.updated_time DESC
              LIMIT ?3 OFFSET ?4", crate::utils::turn_context::visible_sql("m.content"))
        } else {
            "SELECT id, name, assistant_id, created_time, updated_time, conversation_kind,
                    parent_butler_conversation_id, source_task_title,
                    is_hidden_from_normal_chat_list, channel_source, butler_task_status,
                    butler_task_summary, butler_task_finalized_at
               FROM conversation
              WHERE (conversation_kind = ?1 OR (?1='normal' AND conversation_kind='normal_archive'))
              ORDER BY updated_time DESC
              LIMIT ?3 OFFSET ?4".to_string()
        };

        let mut stmt = self.conn.prepare(&sql)?;
        let like_val = search_pattern.unwrap_or_default();
        let rows = stmt.query_map(rusqlite::params![kind, like_val, per_page, offset], |row| {
            Ok(Conversation {
                id: row.get(0)?,
                name: row.get(1)?,
                assistant_id: row.get(2)?,
                created_time: get_required_datetime_from_row(row, 3, "created_time")?,
                updated_time: get_required_datetime_from_row(row, 4, "updated_time")?,
                conversation_kind: row.get(5)?,
                parent_butler_conversation_id: row.get(6)?,
                source_task_title: row.get(7)?,
                is_hidden_from_normal_chat_list: row.get(8)?,
                channel_source: row.get(9)?,
                butler_task_status: row.get(10)?,
                butler_task_summary: row.get(11)?,
                butler_task_finalized_at: get_datetime_from_row(row, 12)?,
            })
        })?;
        rows.collect()
    }

    #[instrument(level = "debug", skip(self), fields(parent_butler_conversation_id = parent_butler_conversation_id))]
    pub fn list_by_parent_butler_conversation_id(
        &self,
        parent_butler_conversation_id: i64,
    ) -> Result<Vec<Conversation>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, assistant_id, created_time, updated_time, conversation_kind,
                    parent_butler_conversation_id, source_task_title,
                    is_hidden_from_normal_chat_list, channel_source, butler_task_status,
                    butler_task_summary, butler_task_finalized_at
             FROM conversation
             WHERE parent_butler_conversation_id = ?1
             ORDER BY updated_time DESC, id DESC",
        )?;
        let rows = stmt.query_map(params![parent_butler_conversation_id], |row| {
            Ok(Conversation {
                id: row.get(0)?,
                name: row.get(1)?,
                assistant_id: row.get(2)?,
                created_time: get_required_datetime_from_row(row, 3, "created_time")?,
                updated_time: get_required_datetime_from_row(row, 4, "updated_time")?,
                conversation_kind: row.get(5)?,
                parent_butler_conversation_id: row.get(6)?,
                source_task_title: row.get(7)?,
                is_hidden_from_normal_chat_list: row.get(8)?,
                channel_source: row.get(9)?,
                butler_task_status: row.get(10)?,
                butler_task_summary: row.get(11)?,
                butler_task_finalized_at: get_datetime_from_row(row, 12)?,
            })
        })?;
        rows.collect()
    }

    pub fn count_butler_task_conversations(
        &self,
        parent_butler_conversation_id: i64,
    ) -> Result<i64> {
        self.conn.query_row(
            "SELECT COUNT(*)
             FROM conversation
             WHERE parent_butler_conversation_id = ?1
               AND conversation_kind = 'butler_task'",
            params![parent_butler_conversation_id],
            |row| row.get(0),
        )
    }

    pub fn list_butler_task_conversations_paginated(
        &self,
        parent_butler_conversation_id: i64,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<Conversation>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, assistant_id, created_time, updated_time, conversation_kind,
                    parent_butler_conversation_id, source_task_title,
                    is_hidden_from_normal_chat_list, channel_source, butler_task_status,
                    butler_task_summary, butler_task_finalized_at
             FROM conversation
             WHERE parent_butler_conversation_id = ?1
               AND conversation_kind = 'butler_task'
             ORDER BY updated_time DESC, id DESC
             LIMIT ?2 OFFSET ?3",
        )?;
        let rows =
            stmt.query_map(params![parent_butler_conversation_id, limit, offset], |row| {
                Ok(Conversation {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    assistant_id: row.get(2)?,
                    created_time: get_required_datetime_from_row(row, 3, "created_time")?,
                    updated_time: get_required_datetime_from_row(row, 4, "updated_time")?,
                    conversation_kind: row.get(5)?,
                    parent_butler_conversation_id: row.get(6)?,
                    source_task_title: row.get(7)?,
                    is_hidden_from_normal_chat_list: row.get(8)?,
                    channel_source: row.get(9)?,
                    butler_task_status: row.get(10)?,
                    butler_task_summary: row.get(11)?,
                    butler_task_finalized_at: get_datetime_from_row(row, 12)?,
                })
            })?;
        rows.collect()
    }

    #[instrument(level = "debug", skip(self))]
    pub fn list_reconcilable_butler_task_conversation_ids(&self) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare(
            "SELECT conversation.id
             FROM conversation
             WHERE conversation_kind = 'butler_task'
               AND COALESCE(butler_task_status, '') IN ('running', 'cancelled')
               AND (
                    butler_task_finalized_at IS NULL
                    OR NOT EXISTS (
                        SELECT 1
                        FROM butler_task_result
                        WHERE butler_task_result.task_conversation_id = conversation.id
                    )
               )
             ORDER BY updated_time ASC, id ASC",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect()
    }

    #[instrument(level = "debug", skip(self))]
    pub fn list_butler_task_conversation_ids_pending_followup(&self) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare(
            "SELECT task_conversation_id
             FROM butler_task_result
             WHERE COALESCE(followup_status, 'enqueued') IN ('pending', 'handoff_injected')
             ORDER BY updated_time ASC, task_conversation_id ASC",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect()
    }

    /// 处于发送中或续跑中的回送；调用方需排除本进程仍在运行的执行者后才能接手。
    #[instrument(level = "debug", skip(self))]
    pub fn list_butler_task_conversation_ids_dispatching_followup(&self) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare(
            "SELECT task_conversation_id
             FROM butler_task_result
             WHERE followup_status IN ('dispatching', 'continuing')
             ORDER BY updated_time ASC, task_conversation_id ASC",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect()
    }

    pub fn update_assistant_id(
        &self,
        origin_assistant_id: i64,
        assistant_id: Option<i64>,
    ) -> Result<()> {
        debug!(origin_assistant_id, new_assistant_id = ?assistant_id, "update_assistant_id");
        self.with_serialized_write(|conn| {
            conn.execute(
                "UPDATE conversation SET assistant_id = ?1 WHERE assistant_id = ?2",
                (&assistant_id, &origin_assistant_id),
            )?;
            Ok(())
        })
    }

    #[instrument(level = "debug", skip(self), fields(id = conversation.id, name = conversation.name))]
    pub fn update_name(&self, conversation: &Conversation) -> Result<()> {
        let now = chrono::Utc::now();
        self.with_serialized_write(|conn| {
            conn.execute(
                "UPDATE conversation SET name = ?1, updated_time = ?2 WHERE id = ?3",
                (&conversation.name, &now, &conversation.id),
            )?;
            Ok(())
        })
    }

    #[instrument(level = "debug", skip(self), fields(origin_parent_id = origin_parent_id, new_parent_id = new_parent_id))]
    pub fn reassign_parent_butler_conversation(
        &self,
        origin_parent_id: i64,
        new_parent_id: i64,
    ) -> Result<()> {
        let now = chrono::Utc::now();
        self.with_serialized_write(|conn| {
            conn.execute(
                "UPDATE conversation
                 SET parent_butler_conversation_id = ?1,
                     updated_time = ?2
                 WHERE parent_butler_conversation_id = ?3",
                params![new_parent_id, now, origin_parent_id],
            )?;
            Ok(())
        })
    }

    pub(crate) fn create_with_previous(&self, conversation: &Conversation, previous: Option<i64>) -> Result<Conversation> {
        self.with_serialized_write(|conn| {
            let uuid = previous.map(|id| super::conversation_identity::get(conn, id)).transpose()?;
            conn.execute(
                "INSERT INTO conversation (
                    name,
                    assistant_id,
                    created_time,
                    updated_time,
                    conversation_kind,
                    parent_butler_conversation_id,
                    source_task_title,
                    is_hidden_from_normal_chat_list,
                    channel_source,
                    butler_task_status,
                    butler_task_summary,
                    butler_task_finalized_at, reset_from_uuid, assistant_type_revision
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                    coalesce((SELECT revision FROM assistant_chat_revision WHERE assistant_id=?2),0))",
                (
                    &conversation.name,
                    &conversation.assistant_id,
                    &conversation.created_time,
                    &conversation.updated_time,
                    &conversation.conversation_kind,
                    &conversation.parent_butler_conversation_id,
                    &conversation.source_task_title,
                    &conversation.is_hidden_from_normal_chat_list,
                    &conversation.channel_source,
                    &conversation.butler_task_status,
                    &conversation.butler_task_summary,
                    &conversation.butler_task_finalized_at,
                    uuid,
                ),
            )?;
            let id = conn.last_insert_rowid();
            debug!(conversation_id = id, "conversation inserted");
            Ok(Conversation {
                id,
                name: conversation.name.clone(),
                assistant_id: conversation.assistant_id,
                created_time: conversation.created_time,
                updated_time: conversation.updated_time,
                conversation_kind: conversation.conversation_kind.clone(),
                parent_butler_conversation_id: conversation.parent_butler_conversation_id,
                source_task_title: conversation.source_task_title.clone(),
                is_hidden_from_normal_chat_list: conversation.is_hidden_from_normal_chat_list,
                channel_source: conversation.channel_source.clone(),
                butler_task_status: conversation.butler_task_status.clone(),
                butler_task_summary: conversation.butler_task_summary.clone(),
                butler_task_finalized_at: conversation.butler_task_finalized_at,
            })
        })
    }
}

impl Repository<Conversation> for ConversationRepository {
    #[instrument(level = "debug", skip(self, conversation), fields(name = conversation.name))]
    fn create(&self, conversation: &Conversation) -> Result<Conversation> {
        self.create_with_previous(conversation, None)
    }

    #[instrument(level = "debug", skip(self), fields(id = id))]
    fn read(&self, id: i64) -> Result<Option<Conversation>> {
        self.conn
            .query_row(
                "SELECT id, name, assistant_id, created_time, updated_time, conversation_kind,
                        parent_butler_conversation_id, source_task_title,
                        is_hidden_from_normal_chat_list, channel_source, butler_task_status,
                        butler_task_summary, butler_task_finalized_at
                 FROM conversation
                 WHERE id = ?",
                &[&id],
                |row| {
                    Ok(Conversation {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        assistant_id: row.get(2)?,
                        created_time: get_required_datetime_from_row(row, 3, "created_time")?,
                        updated_time: get_required_datetime_from_row(row, 4, "updated_time")?,
                        conversation_kind: row.get(5)?,
                        parent_butler_conversation_id: row.get(6)?,
                        source_task_title: row.get(7)?,
                        is_hidden_from_normal_chat_list: row.get(8)?,
                        channel_source: row.get(9)?,
                        butler_task_status: row.get(10)?,
                        butler_task_summary: row.get(11)?,
                        butler_task_finalized_at: get_datetime_from_row(row, 12)?,
                    })
                },
            )
            .optional()
    }

    #[instrument(level = "debug", skip(self, conversation), fields(id = conversation.id))]
    fn update(&self, conversation: &Conversation) -> Result<()> {
        self.with_serialized_write(|conn| {
            conn.execute(
                "UPDATE conversation
                 SET name = ?1,
                     assistant_id = ?2,
                     updated_time = ?3,
                     conversation_kind = ?4,
                     parent_butler_conversation_id = ?5,
                     source_task_title = ?6,
                     is_hidden_from_normal_chat_list = ?7,
                     channel_source = ?8,
                     butler_task_status = ?9,
                     butler_task_summary = ?10,
                     butler_task_finalized_at = ?11
                 WHERE id = ?12",
                (
                    &conversation.name,
                    &conversation.assistant_id,
                    &conversation.updated_time,
                    &conversation.conversation_kind,
                    &conversation.parent_butler_conversation_id,
                    &conversation.source_task_title,
                    &conversation.is_hidden_from_normal_chat_list,
                    &conversation.channel_source,
                    &conversation.butler_task_status,
                    &conversation.butler_task_summary,
                    &conversation.butler_task_finalized_at,
                    &conversation.id,
                ),
            )?;
            Ok(())
        })
    }

    #[instrument(level = "debug", skip(self), fields(id = id))]
    fn delete(&self, id: i64) -> Result<()> {
        self.with_serialized_write(|conn| cascade_delete_conversation(conn, id))
    }
}

/// Delete owned data through the same transaction used by remote tombstones.
pub fn cascade_delete_conversation(conn: &Connection, conversation_id: i64) -> Result<()> {
    super::cascade_delete::delete(conn, "conversation", conversation_id)
}

/// 归档助手当前的管家私聊并新开一条。旧会话改为归档类型（消息保留、可检索，不再参与协作与投递），
/// 尚未发出的排队消息随之丢弃；按助手查找私聊的地方此后都落到新会话。返回（被归档的旧会话，新会话）。
pub fn archive_butler_contact_conversation(
    conn: &Connection,
    assistant_id: i64,
    name: &str,
    archived_name: &str,
) -> Result<(Vec<i64>, i64)> {
    let tx = conn.unchecked_transaction()?;
    let result = archive_contact_in_transaction(&tx, assistant_id, name, archived_name)?;
    if let [previous] = result.0.as_slice() {
        super::butler_reset_history::link(&tx, result.1, *previous)?;
    }
    tx.commit()?;
    Ok(result)
}

pub(crate) fn archive_contact_in_transaction(
    tx: &Connection, assistant_id: i64, name: &str, archived_name: &str,
) -> Result<(Vec<i64>, i64)> {
    let now = Utc::now();
    let archived: Vec<i64> = tx
        .prepare("SELECT id FROM conversation WHERE assistant_id=?1 AND conversation_kind='butler_contact' ORDER BY id")?
        .query_map([assistant_id], |row| row.get(0))?
        .collect::<Result<_>>()?;
    for id in &archived {
        tx.execute(
            "UPDATE conversation SET conversation_kind=?2, name=?3, updated_time=?4 WHERE id=?1",
            params![id, BUTLER_CONTACT_ARCHIVE_KIND, archived_name, now],
        )?;
        tx.execute(
            "DELETE FROM queued_conversation_message WHERE conversation_id=?1 AND status IN ('queued','paused')",
            [id],
        )?;
    }
    tx.execute(
        "INSERT INTO conversation (name, assistant_id, created_time, updated_time,
             conversation_kind, is_hidden_from_normal_chat_list, assistant_type_revision)
         VALUES (?1, ?2, ?3, ?3, 'butler_contact', 1, coalesce((SELECT revision FROM assistant_chat_revision WHERE assistant_id=?2),0))",
        params![name, assistant_id, now],
    )?;
    let created = tx.last_insert_rowid();
    Ok((archived, created))
}

pub struct MessageRepository {
    conn: Connection,
    write_lock: Arc<Mutex<()>>,
}

impl MessageRepository {
    #[instrument(level = "debug", skip(conn))]
    #[allow(dead_code)]
    pub fn new(conn: Connection) -> Self {
        Self::new_with_write_lock(conn, Arc::new(Mutex::new(())))
    }

    #[instrument(level = "debug", skip(conn, write_lock))]
    pub fn new_with_write_lock(conn: Connection, write_lock: Arc<Mutex<()>>) -> Self {
        MessageRepository { conn, write_lock }
    }

    fn with_serialized_write<T, F>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection) -> Result<T>,
    {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| sqlite_write_lock_poisoned_error("conversation.db"))?;
        f(&self.conn)
    }

    /// Preserve the native wake's lineage using a normal, sync-mapped message
    /// reference. The launching reply can contain megabytes of activity data.
    pub(crate) fn create_native_continuation(&self, mut message: Message, previous: i64) -> Result<Message> {
        self.conn.query_row(
            "SELECT 1 FROM message WHERE id=?1 AND conversation_id=?2 AND message_type='response'",
            params![previous, message.conversation_id], |_| Ok(()),
        )?;
        message.parent_id = Some(previous);
        self.create(&message)
    }

    #[instrument(level = "debug", skip(self), fields(conversation_id = conversation_id))]
    pub fn list_by_conversation_id(
        &self,
        conversation_id: i64,
    ) -> Result<Vec<(Message, Option<MessageAttachment>)>> {
        self.query_conversation_messages(conversation_id, None)
    }

    pub fn query_conversation_messages(
        &self, conversation_id: i64, message_id: Option<i64>,
    ) -> Result<Vec<(Message, Option<MessageAttachment>)>> {
        Self::query_selected_messages(&self.conn, conversation_id, message_id, None)
    }

    pub(crate) fn query_selected_messages(
        conn: &Connection, conversation_id: i64, message_id: Option<i64>, page: Option<&[i64]>,
    ) -> Result<Vec<(Message, Option<MessageAttachment>)>> {
        let predicate = if page.is_some() {
            "message.conversation_id = ?1 AND message.id IN (SELECT value FROM json_each(?2))"
        } else if message_id.is_some() {
            "message.conversation_id = ?1 AND message.id = ?2"
        } else { "message.conversation_id = ?1" };
        let sql = format!("SELECT message.id, message.parent_id, message.conversation_id, message.message_type, message.content, message.llm_model_id, message.llm_model_name, message.created_time, message.start_time, message.finish_time, message.token_count, message.input_token_count, message.output_token_count, message.generation_group_id, message.parent_group_id, message.tool_calls_json, message.metadata_json, message.first_token_time, message.ttft_ms, ma.attachment_type, ma.attachment_url, ma.attachment_content, ma.use_vector as attachment_use_vector, ma.token_count as attachment_token_count, ma.id as attachment_id
                                          FROM message
                                          LEFT JOIN message_attachment ma ON message.id = ma.message_id
                                          WHERE {predicate}
                                          ORDER BY message.created_time ASC, message.id ASC");
        let mut stmt = conn.prepare(&sql)?;
        let mut parameters = vec![rusqlite::types::Value::Integer(conversation_id)];
        if let Some(ids) = page {
            parameters.push(serde_json::json!(ids).to_string().into());
        } else if let Some(id) = message_id {
            parameters.push(id.into());
        }
        let rows = stmt.query_map(rusqlite::params_from_iter(parameters), |row| {
            let attachment_type_int: Option<i64> = row.get(19).ok();
            let attachment_type = attachment_type_int.map(AttachmentType::try_from).transpose()?;
            let message = Message {
                id: row.get(0)?,
                parent_id: row.get(1)?,
                conversation_id: row.get(2)?,
                message_type: row.get(3)?,
                content: row.get(4)?,
                llm_model_id: row.get(5)?,
                llm_model_name: row.get(6)?,
                created_time: get_required_datetime_from_row(row, 7, "created_time")?,
                start_time: get_datetime_from_row(row, 8)?,
                finish_time: get_datetime_from_row(row, 9)?,
                token_count: row.get(10)?,
                input_token_count: row.get(11)?,
                output_token_count: row.get(12)?,
                generation_group_id: row.get(13)?,
                parent_group_id: row.get(14)?,
                tool_calls_json: row.get(15)?,
                metadata_json: row.get(16)?,
                first_token_time: get_datetime_from_row(row, 17)?,
                ttft_ms: row.get(18).ok(),
            };
            let attachment = if attachment_type.is_some() {
                Some(MessageAttachment {
                    // 界面按附件 id 读取（如 Office 预览只读取已登记的附件），不能给占位 0
                    id: row.get(24)?,
                    message_id: row.get(0)?,
                    attachment_type: attachment_type.unwrap(),
                    attachment_url: row.get(20)?,
                    attachment_content: row.get(21)?,
                    attachment_hash: None,
                    use_vector: row.get(22)?,
                    token_count: row.get(23)?,
                })
            } else {
                None
            };
            Ok((message, attachment))
        })?;
        let mut messages=rows.collect::<Result<Vec<_>>>()?;
        let has_goal:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='butler_goal')",[],|r|r.get(0))?;
        if has_goal {
            let snapshot=crate::db::butler_goal::prompt(conn,conversation_id).map_err(|e|rusqlite::Error::InvalidParameterName(e.to_string()))?;
            messages.retain(|(m,_)| m.message_type != "system" || !(m.content.starts_with("<!-- compacted_ids:") || m.content.starts_with("<!-- compacted_range:")) || crate::db::butler_goal::checkpoint_is_current(&m.content,snapshot.as_deref()));
            if !messages.is_empty() {
                // Single batch query instead of N+1 per-message EXISTS queries.
                let stale_ids: std::collections::HashSet<i64> = if let Some(mid) = message_id {
                    let is_stale: bool = conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM butler_goal_stale_message WHERE message_id=?1)",
                        [mid],
                        |r| r.get(0),
                    )?;
                    if is_stale { std::iter::once(mid).collect() } else { std::collections::HashSet::new() }
                } else {
                    let mut stale_stmt = conn.prepare(
                        "SELECT s.message_id FROM butler_goal_stale_message s
                         JOIN message m ON m.id = s.message_id
                         WHERE m.conversation_id = ?1",
                    )?;
                    let ids = stale_stmt
                        .query_map([conversation_id], |r| r.get::<_, i64>(0))?
                        .collect::<Result<std::collections::HashSet<i64>>>()?;
                    ids
                };
                if !stale_ids.is_empty() {
                    for (message, _) in &mut messages {
                        if stale_ids.contains(&message.id) {
                            let mut metadata: serde_json::Value = message
                                .metadata_json
                                .as_deref()
                                .and_then(|v| serde_json::from_str(v).ok())
                                .unwrap_or_else(|| serde_json::json!({}));
                            if !metadata.is_object() { metadata = serde_json::json!({}); }
                            metadata["butler_goal_stale"] = serde_json::json!(true);
                            message.metadata_json = Some(metadata.to_string());
                        }
                    }
                }
            }
        }
        Ok(messages)
    }

    fn insert_message(&self, message: &Message, touch_conversation: bool, track_goal: bool) -> Result<Message> {
        let mut anchored = message.clone();
        if track_goal && anchored.parent_id.is_none() && matches!(anchored.message_type.as_str(),"response"|"assistant"|"reasoning") {
            anchored.parent_id = super::butler_goal::OUTPUT_SOURCE.try_with(|id|*id).ok().flatten();
        }
        let message=&anchored;
        self.with_serialized_write(|conn| Self::insert_on(conn, message, touch_conversation, track_goal))
    }

    fn insert_on(conn: &Connection, message: &Message, touch_conversation: bool, track_goal: bool) -> Result<Message> {
        conn.execute(
            "INSERT INTO message (parent_id, conversation_id, message_type, content, llm_model_id, llm_model_name, created_time, start_time, finish_time, token_count, input_token_count, output_token_count, generation_group_id, parent_group_id, tool_calls_json, metadata_json, first_token_time, ttft_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
            rusqlite::params![
                &message.parent_id,
                &message.conversation_id,
                &message.message_type,
                &message.content,
                &message.llm_model_id,
                &message.llm_model_name,
                &message.created_time,
                &message.start_time,
                &message.finish_time,
                &message.token_count,
                &message.input_token_count,
                &message.output_token_count,
                &message.generation_group_id,
                &message.parent_group_id,
                &message.tool_calls_json,
                &message.metadata_json,
                &message.first_token_time,
                &message.ttft_ms,
            ],
        )?;
        if touch_conversation {
            conn.execute(
                "UPDATE conversation SET updated_time = ?1 WHERE id = ?2",
                rusqlite::params![&message.created_time, &message.conversation_id],
            )?;
        }
        let id = conn.last_insert_rowid();
        if track_goal && matches!(message.message_type.as_str(), "response" | "assistant" | "reasoning") {
            super::butler_goal::bind_output(conn, message.conversation_id, id)?;
            super::butler_goal::mark_obsolete_output(conn, id)?;
        }
        Ok(Message { id, ..message.clone() })
    }

    /// One write lock, connection and transaction for deduplication, trigger and reply.
    pub(crate) fn save_delivery_pair(
        &self, task: i64, run: &str, kind: super::scheduled_task_db::DeliveryKind,
        trigger: &Message, mut reply: Message,
    ) -> anyhow::Result<i64> {
        use super::scheduled_task_db::{counts_as_failure, DeliveryKind};
        use rusqlite::OptionalExtension;
        let _guard = self.write_lock.lock().map_err(|_| sqlite_write_lock_poisoned_error("conversation.db"))?;
        let tx = super::butler_transaction::immediate(&self.conn)?;
        let notice = kind == DeliveryKind::FailureNotice;
        let conversation = trigger.conversation_id;
        anyhow::ensure!(conversation == reply.conversation_id && trigger.message_type == "user"
            && reply.message_type == "response", "投递消息类型或目标不匹配");
        if notice {
            // A failure can occur before any model output or hidden run conversation exists.
            let failure = super::scheduled_task_db::ScheduledTaskDatabase::read_run_on(&tx, run)?
                .ok_or_else(|| anyhow::anyhow!("找不到待提醒的任务运行"))?;
            anyhow::ensure!(task > 0 && failure.task_id == task
                && counts_as_failure(&failure.status, failure.error_message.as_deref())
                && !failure.end_reason.as_deref().is_some_and(|r| r.starts_with("automation_")),
                "该次运行不符合失败提醒条件");
        }
        let existing = |role: &str| tx.query_row(
            "SELECT id FROM message WHERE conversation_id=?1 AND message_type=?2
             AND json_valid(metadata_json) AND json_extract(metadata_json,'$.scheduled_run_id')=?3
             AND COALESCE(json_extract(metadata_json,'$.failure_notice'),0)=?4
             AND (?4 OR ?2<>'user' OR json_extract(metadata_json,'$.run_conversation_id') IS NOT 0)
             ORDER BY id LIMIT 1",
            rusqlite::params![conversation, role, run, notice], |r| r.get::<_, i64>(0),
        ).optional();
        if let Some(id) = existing("response")? {
            return Ok(id);
        }
        reply.parent_id = Some(match existing("user")? {
            Some(id) => id,
            None => {
                let trigger = Self::insert_on(&tx, trigger, true, false)?;
                tx.execute("DELETE FROM conversation_summary WHERE conversation_id=?1", [conversation])?;
                trigger.id
            }
        });
        if !notice {
            Self::validate_scheduled_delivery(&tx, &reply)?;
        }
        let result = Self::insert_on(&tx, &reply, true, false)?;
        tx.commit()?;
        Ok(result.id)
    }

    #[cfg(test)]
    pub(crate) fn create_scheduled_delivery(&self, message: &Message) -> anyhow::Result<Message> {
        Self::validate_scheduled_delivery(&self.conn, message)?;
        Ok(self.insert_message(message, true, false)?)
    }

    /// Scheduler-only delivery: validate provenance, without borrowing or changing the chat goal.
    fn validate_scheduled_delivery(conn: &Connection, message: &Message) -> anyhow::Result<()> {
        let invalid = || anyhow::anyhow!("定时任务投递来源校验失败：任务运行、原始回复或触发消息不匹配（投递会话 {}，触发消息 {:?}）", message.conversation_id, message.parent_id);
        let metadata: serde_json::Value = serde_json::from_str(message.metadata_json.as_deref().unwrap_or(""))
            .map_err(|_| invalid())?;
        if message.message_type != "response" || metadata["origin"] != "scheduled_task" || metadata["role"] != "result" {
            return Err(invalid().into());
        }
        let task = metadata["scheduled_task_id"].as_i64().ok_or_else(invalid)?;
        let run = metadata["scheduled_run_id"].as_str().filter(|s| !s.is_empty()).ok_or_else(invalid)?;
        let source = metadata["final_message_id"].as_i64().ok_or_else(invalid)?;
        let conversation = metadata["run_conversation_id"].as_i64().ok_or_else(invalid)?;
        let parent = message.parent_id.ok_or_else(invalid)?;
        // Webhooks have no clock schedule. Bind the actual hidden run, assistant, source and
        // trigger instead of accepting a synthetic scheduled_task_run or trusting a UI flag.
        if metadata["webhook"] == true {
            let valid: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM conversation c
                 JOIN conversation dest ON dest.id=?6 AND dest.assistant_id=c.assistant_id
                 JOIN message s ON s.id=?3 AND s.conversation_id=c.id AND s.message_type IN ('response','assistant')
                 JOIN message t ON t.id=?5 AND t.conversation_id=dest.id AND t.message_type='user'
                 WHERE ?1=0 AND ?2 LIKE 'webhook:%' AND c.source_task_title=?2 AND c.id=?4
                 AND c.conversation_kind='scheduled_run' AND c.channel_source='webhook'
                 AND c.is_hidden_from_normal_chat_list=1 AND dest.conversation_kind IN ('butler_main','butler_contact')
                 AND json_valid(t.metadata_json) AND json_extract(t.metadata_json,'$.webhook')=1
                 AND json_extract(t.metadata_json,'$.origin')='scheduled_task'
                 AND json_extract(t.metadata_json,'$.role')='trigger'
                 AND json_extract(t.metadata_json,'$.scheduled_task_id')=?1
                 AND json_extract(t.metadata_json,'$.scheduled_run_id')=?2
                 AND json_extract(t.metadata_json,'$.run_conversation_id')=?4
                 AND json_extract(t.metadata_json,'$.final_message_id')=?3)",
                rusqlite::params![task, run, source, conversation, parent, message.conversation_id], |r| r.get(0))?;
            if !valid {
                return Err(anyhow::anyhow!("Webhook {run} 投递来源与执行会话 {conversation} 或私聊不匹配"));
            }
            return Ok(());
        }
        let valid: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM scheduled_task_run r
             JOIN message s ON s.id=?3 AND s.conversation_id=?4 AND s.message_type IN ('response','assistant')
             JOIN message t ON t.id=?5 AND t.conversation_id=?6 AND t.message_type='user'
             WHERE r.task_id=?1 AND r.run_id=?2 AND r.conversation_id=?4
             AND json_valid(t.metadata_json)
             AND json_extract(t.metadata_json,'$.origin')='scheduled_task'
             AND json_extract(t.metadata_json,'$.role')='trigger'
             AND json_extract(t.metadata_json,'$.scheduled_task_id')=?1
             AND json_extract(t.metadata_json,'$.scheduled_run_id')=?2
             AND json_extract(t.metadata_json,'$.run_conversation_id')=?4)",
            rusqlite::params![task, run, source, conversation, parent, message.conversation_id], |r| r.get(0))?;
        if !valid { return Err(invalid().into()); }
        Ok(())
    }

    #[instrument(level = "debug", skip(self, message), fields(conversation_id = message.conversation_id, message_type = message.message_type))]
    pub fn create_without_touch_conversation(&self, message: &Message) -> Result<Message> {
        self.insert_message(message, false, true)
    }

    #[instrument(level = "debug", skip(self), fields(id = id))]
    pub fn update_finish_time(&self, id: i64) -> Result<()> {
        // Avoid SQLite CURRENT_TIMESTAMP (second precision) which can be earlier than millisecond
        // timestamps (e.g., first_token_time) and breaks duration-based TPS calculations.
        let now = chrono::Utc::now();
        self.with_serialized_write(|conn| {
            conn.execute(
                "UPDATE message SET finish_time = ?1 WHERE id = ?2",
                rusqlite::params![now, id],
            )?;
            super::butler_goal::mark_obsolete_output(conn, id)?;
            Ok(())
        })
    }

    /// 更新消息内容
    pub fn token_stats(&self, message_id: i64) -> Result<MessageTokenStats> {
        self.conn.query_row(
            "SELECT
                id,
                token_count,
                input_token_count,
                output_token_count,
                metadata_json,
                llm_model_name,
                ttft_ms,
                first_token_time,
                finish_time,
                start_time,
                created_time
            FROM message
            WHERE id = ?1",
            &[&message_id],
            |row| {
                let total_tokens: i32 = row.get(1)?;
                let input_tokens: i32 = row.get(2)?;
                let output_tokens: i32 = row.get(3)?;
                let metadata = parse_persisted_usage_metadata(row.get::<_, Option<String>>(4)?.as_deref());
                let first_token_time = get_datetime_from_row(row, 7)?;
                let finish_time = get_datetime_from_row(row, 8)?;
                let start_time = get_datetime_from_row(row, 9)?;
                let created_time = get_required_datetime_from_row(row, 10, "created_time")?;
                let ttft_ms: Option<i64> =
                    row.get(6).ok().or_else(|| match (start_time, first_token_time) {
                        (Some(start), Some(first_token)) => {
                            Some((first_token.timestamp_millis() - start.timestamp_millis()).max(0))
                        }
                        _ => None,
                    });

                // 计算 TPS (Tokens Per Second)，优先使用输出 token，缺失时回退到总 token
                let tokens_for_speed: i64 = if output_tokens > 0 {
                    output_tokens as i64
                } else if total_tokens > 0 {
                    total_tokens as i64
                } else if input_tokens + output_tokens > 0 {
                    (input_tokens + output_tokens) as i64
                } else {
                    0
                };

                let tps = if let Some(ms) = metadata.generation_duration_ms {
                    (output_tokens > 0).then(|| f64::from(output_tokens) * 1000.0 / ms as f64)
                } else if tokens_for_speed > 0 {
                    let mut end_point = finish_time.unwrap_or_else(chrono::Utc::now);
                    if finish_time.is_some()
                        && end_point.timestamp_subsec_millis() == 0
                        && [first_token_time, start_time].into_iter().flatten().any(|t| {
                            t.timestamp() == end_point.timestamp()
                                && t.timestamp_subsec_millis() > 0
                        })
                    {
                        end_point = end_point + chrono::Duration::milliseconds(999);
                    }
                    let start_point = {
                        let candidates = [first_token_time, start_time, Some(created_time)];
                        let mut selected: Option<DateTime<Utc>> = None;
                        for candidate in candidates {
                            if let Some(candidate_dt) = candidate {
                                if end_point.timestamp_millis() > candidate_dt.timestamp_millis() {
                                    selected = Some(candidate_dt);
                                    break;
                                }
                            }
                        }
                        selected.unwrap_or_else(|| end_point - chrono::Duration::milliseconds(1))
                    };
                    let mut duration_ms =
                        (end_point.timestamp_millis() - start_point.timestamp_millis()).max(1);
                    if let Some(ttft) = ttft_ms {
                        if ttft > 0 && ttft > duration_ms {
                            duration_ms = ttft.max(1);
                        }
                    }
                    Some((tokens_for_speed as f64) * 1000.0 / duration_ms as f64)
                } else {
                    None
                };

                Ok(MessageTokenStats {
                    message_id: row.get(0)?,
                    total_tokens,
                    input_tokens,
                    output_tokens,
                    thought_tokens: metadata.thought_tokens as i32,
                    cached_input_tokens: metadata.cached_input_tokens as i32,
                    cached_read_tokens: metadata.cached_read_tokens as i32,
                    cached_write_tokens: metadata.cached_write_tokens as i32,
                    usage_source: metadata.usage_source,
                    opencode_go: metadata.opencode_go,
                    model_name: row.get(5).ok(),
                    ttft_ms,
                    tps,
                    start_time,
                    finish_time,
                })
            },
        )
    }

    /// Write only end-of-stream measurements; a concurrent content or tool update
    /// must retain its own fields. Merge into existing retry/plugin metadata.
    pub fn update_stream_metrics(&self, id: i64, start: DateTime<Utc>, first: Option<DateTime<Utc>>,
        ttft: Option<i64>, input: Option<i32>, output: Option<i32>, total: Option<i32>, patch: &str,
    ) -> Result<()> {
        self.with_serialized_write(|conn| {
            let changed = conn.execute(
                "UPDATE message SET start_time=?2, first_token_time=COALESCE(?3,first_token_time),
                 ttft_ms=COALESCE(?4,ttft_ms), input_token_count=COALESCE(?5,input_token_count),
                 output_token_count=COALESCE(?6,output_token_count), token_count=COALESCE(?7,token_count),
                 metadata_json=json_patch(CASE WHEN json_valid(metadata_json) THEN metadata_json ELSE '{}' END, ?8)
                 WHERE id=?1", params![id,start,first,ttft,input,output,total,patch])?;
            if changed == 0 { return Err(rusqlite::Error::QueryReturnedNoRows); }
            Ok(())
        })
    }

    #[instrument(level = "debug", skip(self, content), fields(id = id, content_len = content.len()))]
    pub fn update_content(&self, id: i64, content: &str) -> Result<()> {
        self.with_serialized_write(|conn| {
            conn.execute("UPDATE message SET content = ?1 WHERE id = ?2", (content, id))?;
            super::butler_goal::mark_obsolete_output(conn, id)?;
            Ok(())
        })
    }

    /// Save the active turn's cumulative counters. A later failure or cancellation retains
    /// completed requests, and concurrent activity/Butler metadata stays on the same row.
    pub(crate) fn update_agent_usage(&self, id: i64, input: i32, output: i32, metadata: &JsonValue) -> Result<()> {
        self.with_serialized_write(|conn| {
            conn.execute(
                "UPDATE message SET token_count=?2, input_token_count=?3, output_token_count=?4,
                 metadata_json=json_patch(COALESCE(metadata_json, '{}'), ?5)
                 WHERE id=?1 AND finish_time IS NULL",
                params![id, input.saturating_add(output), input, output, metadata.to_string()],
            )?;
            Ok(())
        })
    }

    /// Keep the text used by activity offsets and the corresponding ordered history in one write.
    pub(crate) fn checkpoint_agent_activities(&self, id: i64, content: &str, activities: &[&JsonValue]) -> Result<()> {
        let activities = serde_json::to_string(activities)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
        self.with_serialized_write(|conn| {
            conn.execute(
                "UPDATE message SET content=?2,
                 metadata_json=json_set(COALESCE(metadata_json, '{}'), '$.agent_activities', json(?3))
                 WHERE id=?1 AND finish_time IS NULL",
                params![id, content, activities],
            )?;
            Ok(())
        })
    }

    /// Atomically claim an unfinished response for Agent failure publication.
    /// The existing message row is the terminal authority, not a second run map.
    pub(crate) fn finish_agent_failure(
        &self, conversation_id: i64, message_id: i64, content: &str, failure_json: &str,
        activities: Option<&[&serde_json::Value]>,
    ) -> Result<bool> {
        self.with_serialized_write(|conn| {
            let previous: Option<Option<String>> = conn.query_row(
                "SELECT metadata_json FROM message WHERE id = ?1 AND conversation_id = ?2 AND finish_time IS NULL",
                params![message_id, conversation_id], |row| row.get(0),
            ).optional()?;
            let Some(previous) = previous else { return Ok(false); };
            let mut metadata = match previous.as_deref().map(serde_json::from_str::<serde_json::Value>) {
                Some(Ok(serde_json::Value::Object(object))) => serde_json::Value::Object(object),
                Some(Ok(other)) => serde_json::json!({ "previous_metadata": other }),
                Some(Err(_)) => serde_json::json!({ "previous_metadata_raw": previous }),
                None => serde_json::json!({}),
            };
            metadata["agent_failure"] = serde_json::from_str(failure_json)
                .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
            if let Some(activities) = activities {
                metadata["agent_activities"] = serde_json::json!(activities);
            }
            let changed = conn.execute(
                "UPDATE message SET message_type = 'error', content = ?1, finish_time = ?2, metadata_json = ?3
                 WHERE id = ?4 AND conversation_id = ?5 AND finish_time IS NULL",
                params![content, Utc::now(), metadata.to_string(), message_id, conversation_id],
            )?;
            Ok(changed == 1)
        })
    }

    pub fn get_or_create_checkpoint(&self, conversation_id: i64, header: &str, content: &str) -> Result<String> {
        self.with_serialized_write(|conn| {
            // Concurrent continuations must use the same persisted summary, including the winning writer.
            conn.execute(
                "INSERT INTO message(conversation_id,message_type,content,created_time,token_count,input_token_count,output_token_count)
                 SELECT ?1,'system',?2,?3,0,0,0 WHERE NOT EXISTS (
                     SELECT 1 FROM message WHERE conversation_id=?1 AND message_type='system'
                         AND substr(content,1,length(?4))=?4)",
                rusqlite::params![conversation_id, content, Utc::now(), header],
            )?;
            conn.query_row(
                "SELECT content FROM message WHERE conversation_id=?1 AND message_type='system'
                    AND substr(content,1,length(?2))=?2 ORDER BY id LIMIT 1",
                rusqlite::params![conversation_id, header], |row| row.get(0),
            )
        })
    }

    pub fn recent_cache_activity(&self, conversation_id: i64) -> Result<Vec<serde_json::Value>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, message_type, input_token_count,
                    CASE WHEN json_valid(metadata_json) THEN
                        COALESCE(json_extract(metadata_json,'$.cached_input_tokens'), json_extract(metadata_json,'$.cached_read_tokens'))
                    END
             FROM message WHERE conversation_id=?1 AND (
                 (message_type IN ('response','assistant') AND input_token_count>0)
                 OR (message_type='system' AND (content LIKE '<!-- compacted_ids:%' OR content LIKE '<!-- compacted_range:%')))
             ORDER BY id DESC LIMIT 24")?;
        let rows = stmt.query_map([conversation_id], |row| Ok(serde_json::json!({
            "id": row.get::<_,i64>(0)?,
            "checkpoint": row.get::<_,String>(1)? == "system",
            "input": row.get::<_,i64>(2)?,
            "cached": row.get::<_,Option<i64>>(3)?,
        })))?;
        rows.collect()
    }

    /// 在本会话中检索字面短语。联系人私聊同时检索该助手已归档的私聊，总管家主会话同时检索已归档的主会话；
    /// 来自归档会话的命中带 `archived: true` 与会话名，让模型知道那是用户重开会话前的旧记录。
    /// 用户消息只在原话里查找，本轮附加上下文（记忆、工作记录等）不参与。
    pub fn search_own_history(&self, conversation_id: i64, query: &str) -> Result<Vec<serde_json::Value>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT id, message_type, substr(text, max(1, instr(text, ?2)-200), 1100), source, source_name FROM (
                SELECT m.id, m.message_type, {visible} AS text, c.id AS source, c.name AS source_name
                FROM conversation cur
                JOIN conversation c ON c.id=cur.id
                    OR (cur.conversation_kind='butler_contact' AND c.conversation_kind='butler_contact_archive'
                        AND c.assistant_id=cur.assistant_id)
                    OR (cur.conversation_kind='butler_main' AND c.conversation_kind='butler_main' AND c.id<>cur.id
                        AND NOT EXISTS(SELECT 1 FROM butler_main_state s WHERE s.butler_conversation_id=c.id))
                JOIN message m ON m.conversation_id=c.id
                WHERE cur.id=?1 AND m.message_type IN ('user','assistant','response'))
             WHERE instr(text, ?2)>0
             ORDER BY id DESC LIMIT 6",
            visible = crate::utils::turn_context::visible_sql("m.content"),
        ))?;
        let rows = stmt.query_map(rusqlite::params![conversation_id, query], |row| {
            let mut hit = serde_json::json!({
                "message_id": row.get::<_,i64>(0)?, "role": row.get::<_,String>(1)?, "excerpt": row.get::<_,String>(2)?,
            });
            let source: i64 = row.get(3)?;
            if source != conversation_id {
                hit["archived"] = true.into();
                hit["conversation_id"] = source.into();
                hit["conversation_name"] = row.get::<_,Option<String>>(4)?.unwrap_or_default().into();
            }
            Ok(hit)
        })?;
        rows.collect()
    }

    pub(crate) fn merge_metadata(&self, id: i64, patch: &str) -> Result<()> {
        self.with_serialized_write(|conn| {
            let updated = conn.execute(
                "UPDATE message SET metadata_json = json_patch(
                    CASE WHEN json_valid(metadata_json) THEN metadata_json ELSE '{}' END, ?2)
                 WHERE id = ?1",
                rusqlite::params![id, patch],
            )?;
            if updated == 0 { return Err(rusqlite::Error::QueryReturnedNoRows); }
            Ok(())
        })
    }

    #[instrument(level = "debug", skip(self, metadata_json), fields(id = id))]
    pub fn update_metadata(&self, id: i64, metadata_json: Option<&str>) -> Result<()> {
        self.with_serialized_write(|conn| {
            conn.execute(
                "UPDATE message SET metadata_json = ?1 WHERE id = ?2",
                rusqlite::params![metadata_json, id],
            )?;
            Ok(())
        })
    }

    /// 更新对话中所有正在进行的消息的 finish_time（用于取消操作）
    /// 只更新 start_time IS NOT NULL 且 finish_time IS NULL 的消息。
    /// 同时写入 metadata.end_reason="cancelled"，供 Butler 终态判定区分
    /// 「取消盖戳的半截输出」与「自然完成」——避免中途取消被误标 succeeded。
    #[instrument(level = "debug", skip(self), fields(conversation_id = conversation_id))]
    pub fn finish_pending_messages(&self, conversation_id: i64) -> Result<usize> {
        let now = chrono::Utc::now();
        self.with_serialized_write(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, metadata_json FROM message                  WHERE conversation_id = ?1 AND start_time IS NOT NULL AND finish_time IS NULL",
            )?;
            let rows: Vec<(i64, Option<String>)> = stmt
                .query_map(rusqlite::params![conversation_id], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            drop(stmt);

            let mut updated = 0usize;
            for (id, metadata_json) in rows {
                let merged = merge_message_end_reason_metadata(metadata_json.as_deref(), "cancelled");
                conn.execute(
                    "UPDATE message SET finish_time = ?1, metadata_json = ?2 WHERE id = ?3",
                    rusqlite::params![now, merged, id],
                )?;
                updated += 1;
            }
            Ok(updated)
        })
    }
}

/// Merge `end_reason` into message metadata JSON without dropping other keys.
pub(crate) fn merge_message_end_reason_metadata(
    existing: Option<&str>,
    end_reason: &str,
) -> String {
    let mut map = existing
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|raw| serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(raw).ok())
        .unwrap_or_default();
    map.insert(
        "end_reason".to_string(),
        serde_json::Value::String(end_reason.to_string()),
    );
    serde_json::Value::Object(map).to_string()
}

impl Repository<Message> for MessageRepository {
    #[instrument(level = "debug", skip(self, message), fields(conversation_id = message.conversation_id, message_type = message.message_type))]
    fn create(&self, message: &Message) -> Result<Message> {
        // Resolve the immutable request source before validating it. Ordinary model
        // handlers use OUTPUT_SOURCE rather than setting parent_id on each chunk.
        // Never replace an explicit parent with the latest conversation message.
        let mut anchored = message.clone();
        if anchored.parent_id.is_none()
            && matches!(anchored.message_type.as_str(), "response" | "assistant" | "reasoning")
        {
            anchored.parent_id = super::butler_goal::OUTPUT_SOURCE
                .try_with(|source| *source).ok().flatten();
        }
        if matches!(anchored.message_type.as_str(), "response" | "assistant") {
            super::butler_goal::assert_message_current(
                &self.conn, anchored.conversation_id, anchored.parent_id,
            ).map_err(|e| rusqlite::Error::InvalidParameterName(e.to_string()))?;
        }
        self.insert_message(&anchored, true, true)
    }

    #[instrument(level = "debug", skip(self), fields(id = id))]
    fn read(&self, id: i64) -> Result<Option<Message>> {
        self.conn
            .query_row("SELECT id, parent_id, conversation_id, message_type, content, llm_model_id, llm_model_name, created_time, start_time, finish_time, token_count, input_token_count, output_token_count, generation_group_id, parent_group_id, tool_calls_json, metadata_json, first_token_time, ttft_ms FROM message WHERE id = ?", &[&id], |row| {
                Ok(Message {
                    id: row.get(0)?,
                    parent_id: row.get(1)?,
                    conversation_id: row.get(2)?,
                    message_type: row.get(3)?,
                    content: row.get(4)?,
                    llm_model_id: row.get(5)?,
                    llm_model_name: row.get(6)?,
                    created_time: get_required_datetime_from_row(row, 7, "created_time")?,
                    start_time: get_datetime_from_row(row, 8)?,
                    finish_time: get_datetime_from_row(row, 9)?,
                    token_count: row.get(10)?,
                    input_token_count: row.get(11)?,
                    output_token_count: row.get(12)?,
                    generation_group_id: row.get(13)?,
                    parent_group_id: row.get(14)?,
                    tool_calls_json: row.get(15)?,
                    metadata_json: row.get(16)?,
                    first_token_time: get_datetime_from_row(row, 17)?,
                    ttft_ms: row.get(18).ok(),
                })
            })
            .optional()
    }

    #[instrument(level = "debug", skip(self, message), fields(id = message.id))]
    fn update(&self, message: &Message) -> Result<()> {
        if matches!(message.message_type.as_str(), "response" | "assistant") {
            super::butler_goal::assert_message_current(&self.conn,message.conversation_id,Some(message.id))
                .map_err(|e| rusqlite::Error::InvalidParameterName(e.to_string()))?;
        }
        self.with_serialized_write(|conn| {
            conn.execute(
                "UPDATE message SET conversation_id = ?1, message_type = ?2, content = ?3, llm_model_id = ?4, llm_model_name = ?5, token_count = ?6, input_token_count = ?7, output_token_count = ?8, tool_calls_json = ?9, metadata_json = ?10, first_token_time = ?11, ttft_ms = ?12, start_time = ?13, finish_time = ?14 WHERE id = ?15",
                rusqlite::params![
                    &message.conversation_id,
                    &message.message_type,
                    &message.content,
                    &message.llm_model_id,
                    &message.llm_model_name,
                    &message.token_count,
                    &message.input_token_count,
                    &message.output_token_count,
                    &message.tool_calls_json,
                    &message.metadata_json,
                    &message.first_token_time,
                    &message.ttft_ms,
                    &message.start_time,
                    &message.finish_time,
                    &message.id,
                ],
            )?;
            super::butler_goal::mark_obsolete_output(conn, message.id)?;
            Ok(())
        })
    }

    #[instrument(level = "debug", skip(self), fields(id = id))]
    fn delete(&self, id: i64) -> Result<()> {
        self.with_serialized_write(|conn| super::cascade_delete::delete(conn, "message", id))
    }
}

/// Remove `message_attachment` rows owned by a message before the message itself.
pub fn delete_attachments_for_message(conn: &Connection, message_id: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM message_attachment WHERE message_id = ?1",
        params![message_id],
    )?;
    Ok(())
}

pub(super) fn bind_message_attachment(conn: &Connection, attachment: &MessageAttachment, message_id: i64) -> Result<i64> {
    let changed = conn.execute("UPDATE message_attachment SET message_id=?1, attachment_content=?2, attachment_url=?4
        WHERE id=?3 AND (message_id=-1 OR message_id=?1)", params![message_id, attachment.attachment_content, attachment.id, attachment.attachment_url])?;
    if changed == 1 { return Ok(attachment.id); }
    let copied = conn.execute("INSERT INTO message_attachment(message_id,attachment_type,attachment_url,attachment_content,attachment_hash,use_vector,token_count)
        SELECT ?1,attachment_type,?4,?2,attachment_hash,use_vector,token_count FROM message_attachment WHERE id=?3",
        params![message_id, attachment.attachment_content, attachment.id, attachment.attachment_url])?;
    if copied == 0 { return Err(rusqlite::Error::QueryReturnedNoRows); }
    Ok(conn.last_insert_rowid())
}

pub struct MessageAttachmentRepository {
    conn: Connection,
    write_lock: Arc<Mutex<()>>,
}

impl MessageAttachmentRepository {
    #[instrument(level = "debug", skip(conn))]
    #[allow(dead_code)]
    pub fn new(conn: Connection) -> Self {
        Self::new_with_write_lock(conn, Arc::new(Mutex::new(())))
    }

    #[instrument(level = "debug", skip(conn, write_lock))]
    pub fn new_with_write_lock(conn: Connection, write_lock: Arc<Mutex<()>>) -> Self {
        MessageAttachmentRepository { conn, write_lock }
    }

    fn with_serialized_write<T, F>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection) -> Result<T>,
    {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| sqlite_write_lock_poisoned_error("conversation.db"))?;
        f(&self.conn)
    }

    /// A saved draft, resend or concurrent sender can reuse an attachment ID. Keep both messages' rows.
    pub fn bind_to_message(&self, attachment: &MessageAttachment, message_id: i64) -> Result<i64> {
        self.with_serialized_write(|conn| bind_message_attachment(conn, attachment, message_id))
    }

    /// Replaying or retrying a tool replaces its snapshots, including on a failed retry.
    pub(crate) fn replace_tool_images(&self, message_id: i64, images: &[MessageAttachment]) -> Result<()> {
        self.with_serialized_write(|conn| {
            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "DELETE FROM message_attachment WHERE message_id = ?1 AND attachment_type = ?2",
                params![message_id, AttachmentType::Image as i64],
            )?;
            for image in images {
                tx.execute(
                    "INSERT INTO message_attachment (message_id, attachment_type, attachment_content, use_vector, token_count)
                     VALUES (?1, ?2, ?3, 0, ?4)",
                    params![message_id, AttachmentType::Image as i64, image.attachment_content, image.token_count],
                )?;
            }
            tx.commit()
        })
    }

    #[instrument(level = "debug", skip(self, id_list), fields(id_count = id_list.len()))]
    pub fn list_by_id(&self, id_list: &[i64]) -> Result<Vec<MessageAttachment>> {
        let id_list_str: Vec<String> = id_list.iter().map(|id| id.to_string()).collect();
        let id_list_str = id_list_str.join(",");
        let query = format!("SELECT id, message_id, attachment_type, attachment_url, attachment_content, attachment_hash, use_vector, token_count FROM message_attachment WHERE id IN ({})", id_list_str);
        let mut stmt = self.conn.prepare(&query)?;
        let rows = stmt.query_map([], |row| {
            let attachment_type_int: i64 = row.get(2)?;
            let attachment_type = AttachmentType::try_from(attachment_type_int)?;
            Ok(MessageAttachment {
                id: row.get(0)?,
                message_id: row.get(1)?,
                attachment_type,
                attachment_url: row.get(3)?,
                attachment_content: row.get(4)?,
                attachment_hash: row.get(5)?,
                use_vector: row.get(6)?,
                token_count: row.get(7)?,
            })
        })?;
        let mut attachments = rows.collect::<Result<Vec<_>>>()?;
        // SQLite IN returns a set. Keep the sender's order when referring to multiple images.
        let positions: std::collections::HashMap<_, _> = id_list.iter().enumerate().rev()
            .map(|(index, id)| (*id, index)).collect();
        attachments.sort_by_key(|attachment| positions[&attachment.id]);
        Ok(attachments)
    }

    pub fn read_by_attachment_hash(
        &self,
        attachment_hash: &str,
    ) -> Result<Option<MessageAttachment>> {
        self.conn
            .query_row("SELECT id, message_id, attachment_type, attachment_url, attachment_content, attachment_hash, use_vector, token_count FROM message_attachment WHERE attachment_hash = ?", &[&attachment_hash], |row| {
                let attachment_type_int: i64 = row.get(2)?;
                let attachment_type = AttachmentType::try_from(attachment_type_int)?;
                Ok(MessageAttachment {
                    id: row.get(0)?,
                    message_id: row.get(1)?,
                    attachment_type,
                    attachment_url: row.get(3)?,
                    attachment_content: row.get(4)?,
                    attachment_hash: row.get(5)?,
                    use_vector: row.get(6)?,
                    token_count: row.get(7)?,
                })
            })
            .optional()
    }

    pub fn update_image_content(&self, id: i64, attachment_url: &str, attachment_content: &str) -> Result<()> {
        self.with_serialized_write(|conn| {
            conn.execute(
                "UPDATE message_attachment SET attachment_url = ?1, attachment_content = ?2 WHERE id = ?3",
                (attachment_url, attachment_content, &id),
            )?;
            Ok(())
        })
    }
}

impl Repository<MessageAttachment> for MessageAttachmentRepository {
    #[instrument(level = "debug", skip(self, attachment), fields(message_id = attachment.message_id, attachment_type = ?(attachment.attachment_type as i64)))]
    fn create(&self, attachment: &MessageAttachment) -> Result<MessageAttachment> {
        self.with_serialized_write(|conn| {
            conn.execute(
                "INSERT INTO message_attachment (message_id, attachment_type, attachment_url, attachment_content, attachment_hash, use_vector, token_count) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                (&attachment.message_id, &(attachment.attachment_type as i64), &attachment.attachment_url, &attachment.attachment_content, &attachment.attachment_hash, &attachment.use_vector, &attachment.token_count),
            )?;
            let id = conn.last_insert_rowid();
            Ok(MessageAttachment {
                id,
                message_id: attachment.message_id,
                attachment_type: attachment.attachment_type,
                attachment_url: attachment.attachment_url.clone(),
                attachment_content: attachment.attachment_content.clone(),
                attachment_hash: attachment.attachment_hash.clone(),
                use_vector: attachment.use_vector,
                token_count: attachment.token_count,
            })
        })
    }

    #[instrument(level = "debug", skip(self), fields(id = id))]
    fn read(&self, id: i64) -> Result<Option<MessageAttachment>> {
        self.conn
            .query_row("SELECT id, message_id, attachment_type, attachment_url, attachment_content, attachment_hash, use_vector, token_count FROM message_attachment WHERE id = ?", &[&id], |row| {
                let attachment_type_int: i64 = row.get(2)?;
                let attachment_type = AttachmentType::try_from(attachment_type_int)?;
                Ok(MessageAttachment {
                    id: row.get(0)?,
                    message_id: row.get(1)?,
                    attachment_type,
                    attachment_url: row.get(3)?,
                    attachment_content: row.get(4)?,
                    attachment_hash: row.get(5)?,
                    use_vector: row.get(6)?,
                    token_count: row.get(7)?,
                })
            })
            .optional()
    }

    #[instrument(level = "debug", skip(self, attachment), fields(id = attachment.id))]
    fn update(&self, attachment: &MessageAttachment) -> Result<()> {
        self.with_serialized_write(|conn| {
            conn.execute(
                "UPDATE message_attachment SET message_id = ?1 WHERE id = ?2",
                (&attachment.message_id, &attachment.id),
            )?;
            Ok(())
        })
    }

    #[instrument(level = "debug", skip(self), fields(id = id))]
    fn delete(&self, id: i64) -> Result<()> {
        self.with_serialized_write(|conn| {
            conn.execute("DELETE FROM message_attachment WHERE id = ?", &[&id])?;
            Ok(())
        })
    }
}

pub struct QueuedConversationMessageRepository {
    conn: Connection,
    write_lock: Arc<Mutex<()>>,
}

impl QueuedConversationMessageRepository {
    #[instrument(level = "debug", skip(conn, write_lock))]
    pub fn new_with_write_lock(conn: Connection, write_lock: Arc<Mutex<()>>) -> Self {
        QueuedConversationMessageRepository { conn, write_lock }
    }

    fn with_serialized_write<T, F>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection) -> Result<T>,
    {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| sqlite_write_lock_poisoned_error("conversation.db"))?;
        f(&self.conn)
    }

    pub(crate) fn queued_message_from_row(row: &rusqlite::Row<'_>) -> Result<QueuedConversationMessage> {
        Ok(QueuedConversationMessage {
            id: row.get(0)?,
            conversation_id: row.get(1)?,
            queue_kind: row.get(2)?,
            status: row.get(3)?,
            request_json: row.get(4)?,
            prompt: row.get(5)?,
            assistant_id: row.get(6)?,
            created_time: get_required_datetime_from_row(row, 7, "created_time")?,
            updated_time: get_required_datetime_from_row(row, 8, "updated_time")?,
        })
    }

    #[instrument(level = "debug", skip(self, request_json, prompt), fields(conversation_id, queue_kind, assistant_id))]
    pub fn enqueue(
        &self,
        conversation_id: i64,
        queue_kind: &str,
        request_json: &str,
        prompt: &str,
        assistant_id: i64,
    ) -> Result<QueuedConversationMessage> {
        self.with_serialized_write(|conn| {
            conn.execute(
                "INSERT INTO queued_conversation_message
                    (conversation_id, queue_kind, status, request_json, prompt, assistant_id, created_time, updated_time)
                 VALUES (?1, ?2, 'queued', ?3, ?4, ?5, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
                params![conversation_id, queue_kind, request_json, prompt, assistant_id],
            )?;
            let id = conn.last_insert_rowid();
            conn.query_row(
                "SELECT id, conversation_id, queue_kind, status, request_json, prompt, assistant_id, created_time, updated_time
                 FROM queued_conversation_message
                 WHERE id = ?1",
                params![id],
                Self::queued_message_from_row,
            )
        })
    }

    #[instrument(level = "debug", skip(self), fields(conversation_id))]
    pub fn list_queued_by_conversation(
        &self,
        conversation_id: i64,
    ) -> Result<Vec<QueuedConversationMessage>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, conversation_id, queue_kind, status, request_json, prompt, assistant_id, created_time, updated_time
             FROM queued_conversation_message
             WHERE conversation_id = ?1 AND (status IN ('queued', 'paused')
                OR (queue_kind = 'interrupt' AND status = 'dispatching'))
             ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![conversation_id], Self::queued_message_from_row)?;
        rows.collect()
    }

    /// 是否有等待派发（或刚开始派发）的用户消息。内部续跑要让用户新消息优先。
    /// 只把最近 30 秒内进入 dispatching 的记录算作在途，避免崩溃遗留记录永久阻塞。
    #[instrument(level = "debug", skip(self), fields(conversation_id))]
    pub fn has_pending_user_turn(&self, conversation_id: i64) -> Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM queued_conversation_message
                WHERE conversation_id = ?1
                  AND (status = 'queued'
                       OR (status = 'dispatching' AND updated_time >= datetime('now', '-30 seconds')))
            )",
            params![conversation_id],
            |row| row.get(0),
        )
    }

    #[instrument(level = "debug", skip(self), fields(id))]
    pub fn promote_to_interrupt(&self, id: i64) -> Result<Option<QueuedConversationMessage>> {
        self.with_serialized_write(|conn| {
            let changed = conn.execute(
                "UPDATE queued_conversation_message
                 SET queue_kind = 'interrupt', status = 'queued', updated_time = CURRENT_TIMESTAMP
                 WHERE id = ?1 AND status IN ('queued', 'paused')",
                params![id],
            )?;
            if changed == 0 {
                return Ok(None);
            }
            conn.query_row(
                "SELECT id, conversation_id, queue_kind, status, request_json, prompt, assistant_id, created_time, updated_time
                 FROM queued_conversation_message
                 WHERE id = ?1",
                params![id],
                Self::queued_message_from_row,
            )
            .optional()
        })
    }

    #[instrument(level = "debug", skip(self), fields(conversation_id, interrupt_only))]
    pub fn take_next_for_dispatch(
        &self,
        conversation_id: i64,
        interrupt_only: bool,
    ) -> Result<Option<QueuedConversationMessage>> {
        self.with_serialized_write(|conn| {
            let sql = if interrupt_only {
                "SELECT id, conversation_id, queue_kind, status, request_json, prompt, assistant_id, created_time, updated_time
                 FROM queued_conversation_message
                 WHERE conversation_id = ?1 AND status = 'queued' AND queue_kind = 'interrupt'
                 ORDER BY id ASC
                 LIMIT 1"
            } else {
                "SELECT id, conversation_id, queue_kind, status, request_json, prompt, assistant_id, created_time, updated_time
                 FROM queued_conversation_message
                 WHERE conversation_id = ?1 AND status = 'queued'
                 ORDER BY CASE queue_kind WHEN 'interrupt' THEN 0 ELSE 1 END, id ASC
                 LIMIT 1"
            };
            let queued = conn
                .query_row(sql, params![conversation_id], Self::queued_message_from_row)
                .optional()?;
            let Some(mut queued) = queued else {
                return Ok(None);
            };
            let changed = conn.execute(
                "UPDATE queued_conversation_message
                 SET status = 'dispatching', updated_time = CURRENT_TIMESTAMP
                 WHERE id = ?1 AND status = 'queued'",
                params![queued.id],
            )?;
            if changed == 0 {
                return Ok(None);
            }
            queued.status = "dispatching".to_string();
            Ok(Some(queued))
        })
    }

    /// 读取一条还在等待派发（queued/paused）的排队消息。
    pub fn get_pending(&self, id: i64) -> Result<Option<QueuedConversationMessage>> {
        self.conn
            .query_row(
                "SELECT id, conversation_id, queue_kind, status, request_json, prompt, assistant_id, created_time, updated_time
                 FROM queued_conversation_message
                 WHERE id = ?1 AND status IN ('queued', 'paused')",
                params![id],
                Self::queued_message_from_row,
            )
            .optional()
    }

    /// 用户手动“立即发送”指定的一条：只认领仍在等待的记录，自动派发已经认领的不会被重复发出。
    #[instrument(level = "debug", skip(self), fields(id))]
    pub fn take_for_dispatch_by_id(&self, id: i64) -> Result<Option<QueuedConversationMessage>> {
        self.with_serialized_write(|conn| {
            let changed = conn.execute(
                "UPDATE queued_conversation_message
                 SET status = 'dispatching', updated_time = CURRENT_TIMESTAMP
                 WHERE id = ?1 AND status IN ('queued', 'paused')",
                params![id],
            )?;
            if changed == 0 {
                return Ok(None);
            }
            conn.query_row(
                "SELECT id, conversation_id, queue_kind, status, request_json, prompt, assistant_id, created_time, updated_time
                 FROM queued_conversation_message
                 WHERE id = ?1",
                params![id],
                Self::queued_message_from_row,
            )
            .optional()
        })
    }

    #[instrument(level = "debug", skip(self), fields(id))]
    pub fn finish_dispatch(&self, id: i64) -> Result<()> {
        self.with_serialized_write(|conn| {
            conn.execute("DELETE FROM queued_conversation_message WHERE id = ?1", params![id])?;
            Ok(())
        })
    }

    pub fn interrupt_claim_exists(&self, id: i64) -> Result<bool> {
        self.conn.query_row("SELECT EXISTS(SELECT 1 FROM queued_conversation_message
            WHERE id=?1 AND queue_kind='interrupt' AND status='dispatching')", [id], |row| row.get(0))
    }

    pub fn recover_interrupted_dispatches(&self) -> Result<()> {
        self.with_serialized_write(|conn| {
            let tx = conn.unchecked_transaction()?;
            // An input already admitted to the conversation must not be offered for replay.
            tx.execute("DELETE FROM queued_conversation_message AS q
                WHERE queue_kind='interrupt' AND status='dispatching' AND EXISTS (
                    SELECT 1 FROM message m WHERE m.conversation_id=q.conversation_id
                    AND m.message_type='user' AND json_valid(m.metadata_json) AND json_valid(q.request_json)
                    AND (json_extract(m.metadata_json,'$.client_request_id')=json_extract(q.request_json,'$.client_request_id')
                      OR json_extract(m.metadata_json,'$.recovered_question_id')=json_extract(q.request_json,'$.recovered_question_id'))
                )", [])?;
            tx.execute("UPDATE queued_conversation_message SET status='paused', updated_time=CURRENT_TIMESTAMP
                WHERE queue_kind='interrupt' AND status='dispatching'", [])?;
            tx.commit()
        })
    }

    pub fn cancel_interrupt(&self, conversation: i64, id: i64) -> Result<bool> {
        self.with_serialized_write(|conn| Ok(conn.execute(
            "DELETE FROM queued_conversation_message WHERE conversation_id=?1 AND id=?2
             AND queue_kind='interrupt' AND status IN ('queued','paused','dispatching')",
            params![conversation, id],
        )? == 1))
    }

    #[instrument(level = "debug", skip(self), fields(id))]
    pub fn reset_dispatch(&self, id: i64) -> Result<Option<QueuedConversationMessage>> {
        self.set_dispatch_status(id, "queued")
    }

    pub fn pause_dispatch(&self, id: i64) -> Result<Option<QueuedConversationMessage>> {
        self.set_dispatch_status(id, "paused")
    }

    fn set_dispatch_status(&self, id: i64, status: &str) -> Result<Option<QueuedConversationMessage>> {
        self.with_serialized_write(|conn| {
            conn.execute(
                "UPDATE queued_conversation_message
                 SET status = ?2, updated_time = CURRENT_TIMESTAMP
                 WHERE id = ?1",
                params![id, status],
            )?;
            conn.query_row(
                "SELECT id, conversation_id, queue_kind, status, request_json, prompt, assistant_id, created_time, updated_time
                 FROM queued_conversation_message
                 WHERE id = ?1",
                params![id],
                Self::queued_message_from_row,
            )
            .optional()
        })
    }
}

pub struct ConversationDatabase {
    db_path: PathBuf,
    write_lock: Arc<Mutex<()>>,
}

pub(crate) fn create_assistant_revision_schema(conn: &Connection) -> rusqlite::Result<()> {
    ensure_column_exists(conn,"conversation","assistant_type_revision","INTEGER NOT NULL DEFAULT 0")?;
    conn.execute_batch("CREATE TABLE IF NOT EXISTS assistant_chat_revision (
        assistant_id INTEGER PRIMARY KEY, revision INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS idx_chat_type_revision ON conversation(assistant_id,assistant_type_revision)
        WHERE conversation_kind='normal';")
}

pub(crate) fn ensure_conversation_table(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS conversation (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            assistant_id INTEGER,
            created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_time DATETIME DEFAULT CURRENT_TIMESTAMP,
            conversation_kind TEXT NOT NULL DEFAULT 'normal',
            parent_butler_conversation_id INTEGER,
            source_task_title TEXT,
            is_hidden_from_normal_chat_list INTEGER NOT NULL DEFAULT 0,
            channel_source TEXT,
            butler_task_status TEXT,
            butler_task_summary TEXT,
            butler_task_finalized_at DATETIME
        )",
        [],
    )?;

    conn.execute("CREATE INDEX IF NOT EXISTS idx_conversation_name ON conversation(name)", [])?;

    let mut conversation_stmt = conn.prepare("PRAGMA table_info(conversation)")?;
    let conversation_columns: Vec<String> = conversation_stmt
        .query_map([], |row| {
            let column_name: String = row.get(1)?;
            Ok(column_name)
        })?
        .collect::<Result<Vec<String>, _>>()?;

    if !conversation_columns.contains(&"updated_time".to_string()) {
        conn.execute("ALTER TABLE conversation ADD COLUMN updated_time DATETIME", [])?;
    }
    conn.execute(
        "UPDATE conversation
         SET updated_time = COALESCE(updated_time, created_time, CURRENT_TIMESTAMP)
         WHERE updated_time IS NULL",
        [],
    )?;

    if !conversation_columns.contains(&"conversation_kind".to_string()) {
        conn.execute(
            "ALTER TABLE conversation ADD COLUMN conversation_kind TEXT NOT NULL DEFAULT 'normal'",
            [],
        )?;
    }
    create_assistant_revision_schema(conn)?;
    ensure_column_exists(conn, "conversation", "reset_from_uuid", "TEXT")?;
    conn.execute(
        "UPDATE conversation
         SET conversation_kind = 'butler_main'
         WHERE conversation_kind = 'butler_main_archive'",
        [],
    )?;
    if !conversation_columns.contains(&"parent_butler_conversation_id".to_string()) {
        conn.execute(
            "ALTER TABLE conversation ADD COLUMN parent_butler_conversation_id INTEGER",
            [],
        )?;
    }
    if !conversation_columns.contains(&"source_task_title".to_string()) {
        conn.execute("ALTER TABLE conversation ADD COLUMN source_task_title TEXT", [])?;
    }
    if !conversation_columns.contains(&"is_hidden_from_normal_chat_list".to_string()) {
        conn.execute(
            "ALTER TABLE conversation ADD COLUMN is_hidden_from_normal_chat_list INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !conversation_columns.contains(&"channel_source".to_string()) {
        conn.execute("ALTER TABLE conversation ADD COLUMN channel_source TEXT", [])?;
    }
    if !conversation_columns.contains(&"butler_task_status".to_string()) {
        conn.execute("ALTER TABLE conversation ADD COLUMN butler_task_status TEXT", [])?;
    }
    if !conversation_columns.contains(&"butler_task_summary".to_string()) {
        conn.execute("ALTER TABLE conversation ADD COLUMN butler_task_summary TEXT", [])?;
    }
    if !conversation_columns.contains(&"butler_task_finalized_at".to_string()) {
        conn.execute("ALTER TABLE conversation ADD COLUMN butler_task_finalized_at DATETIME", [])?;
    }

    Ok(())
}

pub(crate) fn ensure_agent_session_table(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS acp_session (
            conversation_id INTEGER NOT NULL,
            session_id TEXT NOT NULL,
            agent_kind TEXT NOT NULL DEFAULT 'acp',
            provider_instance_id INTEGER,
            updated_time DATETIME DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (conversation_id, agent_kind)
        )",
        [],
    )?;
    let columns: Vec<(String, i64)> = conn
        .prepare("PRAGMA table_info(acp_session)")?
        .query_map([], |row| Ok((row.get(1)?, row.get(5)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let has_agent_kind = columns.iter().any(|(name, _)| name == "agent_kind");
    let has_composite_primary_key = columns.iter().filter(|(_, pk)| *pk > 0).count() >= 2;
    if !has_agent_kind || !has_composite_primary_key {
        let legacy_agent_kind = if has_agent_kind { "agent_kind" } else { "'acp'" };
        let legacy_instance = if columns.iter().any(|(name, _)| name == "provider_instance_id") {
            "provider_instance_id"
        } else {
            "NULL"
        };
        conn.execute_batch(&format!(
            "ALTER TABLE acp_session RENAME TO acp_session_legacy;
             CREATE TABLE acp_session (
                 conversation_id INTEGER NOT NULL,
                 session_id TEXT NOT NULL,
                 agent_kind TEXT NOT NULL DEFAULT 'acp',
                 provider_instance_id INTEGER,
                 updated_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                 PRIMARY KEY (conversation_id, agent_kind)
             );
             INSERT INTO acp_session (conversation_id, session_id, agent_kind, provider_instance_id, updated_time)
             SELECT conversation_id, session_id, {legacy_agent_kind}, {legacy_instance}, updated_time
             FROM acp_session_legacy;
             DROP TABLE acp_session_legacy;"
        ))?;
    }
    // NULL means historical ownership is unknown. Never infer an owner from
    // the conversation's current assistant/provider configuration during migration.
    ensure_column_exists(conn, "acp_session", "provider_instance_id", "INTEGER")?;
    ensure_column_exists(conn, "acp_session", "directory_scope", "TEXT NOT NULL DEFAULT ''")?;
    ensure_column_exists(conn, "acp_session", "next_permissions", "TEXT NOT NULL DEFAULT '{}'")?;
    Ok(())
}

impl ConversationDatabase {
    #[cfg(test)]
    pub(crate) fn shared_in_memory() -> (Self, Connection) {
        // Keep one connection alive while production repositories open and close their own.
        let db_path = PathBuf::from(format!("file:{}?mode=memory&cache=shared", uuid::Uuid::new_v4()));
        let db = Self { db_path, write_lock: Arc::new(Mutex::new(())) };
        let keeper = db.get_connection().unwrap();
        (db, keeper)
    }

    pub fn new(app_handle: &tauri::AppHandle) -> rusqlite::Result<Self> {
        let db_path = super::sqlite_path(app_handle, "conversation.db")?;
        let write_lock = get_db_write_lock(&db_path);

        Ok(ConversationDatabase { db_path, write_lock })
    }

    #[instrument(level = "debug", skip(self))]
    pub fn get_connection(&self) -> rusqlite::Result<Connection> {
        let conn = Connection::open(&self.db_path)?;
        // 性能优化：为所有连接设置更合适的 PRAGMA
        // - WAL 只需对同一数据库文件执行一次，后续连接跳过以减少文件头锁探测
        // - synchronous=NORMAL 在保证安全的同时提升速度
        // - busy_timeout 防止短暂锁竞争导致的失败
        // - temp_store=MEMORY、适度增大 cache_size 提升查询性能
        super::ensure_wal_once(&conn, &self.db_path)?;
        conn.execute_batch(
            "PRAGMA synchronous=NORMAL;\nPRAGMA foreign_keys=ON;\nPRAGMA busy_timeout=5000;\nPRAGMA temp_store=MEMORY;\nPRAGMA cache_size=-20000;",
        )?;
        Ok(conn)
    }

    pub fn write_lock(&self) -> Arc<Mutex<()>> {
        self.write_lock.clone()
    }

    pub fn with_write_connection<T, F>(&self, f: F) -> Result<T, AppError>
    where
        F: FnOnce(&Connection) -> Result<T, AppError>,
    {
        let _guard = self.write_lock.lock().map_err(|_| {
            AppError::UnknownError("conversation db write lock poisoned".to_string())
        })?;
        let conn = self.get_connection().map_err(AppError::from)?;
        f(&conn)
    }

    #[instrument(level = "debug", skip(self), err)]
    pub fn conversation_repo(&self) -> Result<ConversationRepository, AppError> {
        let conn = self.get_connection().map_err(AppError::from)?;
        Ok(ConversationRepository::new_with_write_lock(conn, self.write_lock()))
    }

    #[instrument(level = "debug", skip(self), err)]
    pub fn message_repo(&self) -> Result<MessageRepository, AppError> {
        let conn = self.get_connection().map_err(AppError::from)?;
        Ok(MessageRepository::new_with_write_lock(conn, self.write_lock()))
    }

    #[instrument(level = "debug", skip(self), err)]
    pub fn attachment_repo(&self) -> Result<MessageAttachmentRepository, AppError> {
        let conn = self.get_connection().map_err(AppError::from)?;
        Ok(MessageAttachmentRepository::new_with_write_lock(conn, self.write_lock()))
    }

    #[instrument(level = "debug", skip(self), err)]
    pub fn queued_message_repo(&self) -> Result<QueuedConversationMessageRepository, AppError> {
        let conn = self.get_connection().map_err(AppError::from)?;
        Ok(QueuedConversationMessageRepository::new_with_write_lock(conn, self.write_lock()))
    }

    #[instrument(level = "debug", skip(self), err)]
    pub fn conversation_summary_repo(&self) -> Result<ConversationSummaryRepository, AppError> {
        let conn = self.get_connection().map_err(AppError::from)?;
        Ok(ConversationSummaryRepository::new_with_write_lock(conn, self.write_lock()))
    }

    #[instrument(level = "debug", skip(self), err)]
    pub fn butler_repo(&self) -> Result<ButlerRepository, AppError> {
        let conn = self.get_connection().map_err(AppError::from)?;
        Ok(ButlerRepository::new_with_write_lock(conn, self.write_lock()))
    }

    #[instrument(level = "debug", skip(self), err)]
    pub fn create_tables(&self) -> rusqlite::Result<()> {
        let conn = self.get_connection().unwrap();

        ensure_conversation_table(&conn)?;
        if !super::conversation_identity::installed(&conn)? {
            let path = self.db_path.with_file_name("sync.db");
            let legacy = if path.try_exists().map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))? {
                Some(Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?)
            } else { None };
            super::conversation_identity::initialize(&conn, legacy.as_ref())?;
        }
        super::butler_contact::initialize(&conn)?;
        super::butler_reset_history::initialize(&conn)?;
        conn.execute(
            "CREATE TABLE IF NOT EXISTS message (
                id              INTEGER
                primary key autoincrement,
                conversation_id INTEGER not null,
                message_type    TEXT    not null,
                content         TEXT    not null,
                llm_model_id    INTEGER,
                created_time    DATETIME default CURRENT_TIMESTAMP,
                token_count     INTEGER,
                input_token_count INTEGER DEFAULT 0,
                output_token_count INTEGER DEFAULT 0,
                parent_id       integer,
                start_time      DATETIME,
                finish_time     DATETIME,
                llm_model_name  TEXT,
                generation_group_id TEXT,
                parent_group_id TEXT,
                tool_calls_json TEXT,
                metadata_json TEXT
            )",
            [],
        )?;

        // Older databases used conversation_id as the sole primary key and had
        // no agent_kind column. Rebuild that small table so ACP and native
        // Codex threads can coexist for one conversation without overwriting
        // each other. Existing rows are ACP sessions for backward compatibility.
        ensure_agent_session_table(&conn)?;

        // 添加迁移逻辑：如果新增列不存在，则按需补齐
        let mut stmt = conn.prepare("PRAGMA table_info(message)")?;
        let column_info: Vec<String> = stmt
            .query_map([], |row| {
                let column_name: String = row.get(1)?;
                Ok(column_name)
            })?
            .collect::<Result<Vec<String>, _>>()?;

        if !column_info.contains(&"parent_group_id".to_string()) {
            conn.execute("ALTER TABLE message ADD COLUMN parent_group_id TEXT", [])?;
        }
        if !column_info.contains(&"tool_calls_json".to_string()) {
            conn.execute("ALTER TABLE message ADD COLUMN tool_calls_json TEXT", [])?;
        }
        if !column_info.contains(&"metadata_json".to_string()) {
            conn.execute("ALTER TABLE message ADD COLUMN metadata_json TEXT", [])?;
        }
        if !column_info.contains(&"input_token_count".to_string()) {
            conn.execute("ALTER TABLE message ADD COLUMN input_token_count INTEGER DEFAULT 0", [])?;
        }
        if !column_info.contains(&"output_token_count".to_string()) {
            conn.execute(
                "ALTER TABLE message ADD COLUMN output_token_count INTEGER DEFAULT 0",
                [],
            )?;
        }
        // 添加性能指标相关列
        if !column_info.contains(&"first_token_time".to_string()) {
            conn.execute("ALTER TABLE message ADD COLUMN first_token_time DATETIME", [])?;
        }
        if !column_info.contains(&"ttft_ms".to_string()) {
            conn.execute("ALTER TABLE message ADD COLUMN ttft_ms INTEGER", [])?;
        }

        conn.execute(
            "CREATE TABLE IF NOT EXISTS message_attachment (
                id                 INTEGER
                primary key autoincrement,
                message_id         INTEGER,
                attachment_type    INTEGER           not null,
                attachment_url     TEXT,
                attachment_hash    TEXT,
                attachment_content TEXT,
                use_vector         BOOLEAN default 0 not null,
                token_count        INTEGER
            )",
            [],
        )?;

        // 关键索引：显著提升查询性能
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_message_conversation_id ON message(conversation_id)",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_message_conversation_created ON message(conversation_id, created_time)",
            [],
        )?;
        conn.execute("CREATE INDEX IF NOT EXISTS idx_message_content ON message(content)", [])?;
        conn.execute("CREATE INDEX IF NOT EXISTS idx_message_parent_id ON message(parent_id)", [])?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_message_attachment_message_id ON message_attachment(message_id)",
            [],
        )?;
        conn.execute(
            "CREATE TABLE IF NOT EXISTS queued_conversation_message (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                conversation_id INTEGER NOT NULL,
                queue_kind TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'queued',
                request_json TEXT NOT NULL,
                prompt TEXT NOT NULL,
                assistant_id INTEGER NOT NULL,
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                updated_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (conversation_id) REFERENCES conversation(id) ON DELETE CASCADE
            )",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_queued_conversation_message_pending
             ON queued_conversation_message(conversation_id, status, queue_kind, id)",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_conversation_kind_hidden_created ON conversation(conversation_kind, is_hidden_from_normal_chat_list, created_time DESC)",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_conversation_kind_assistant ON conversation(conversation_kind, assistant_id, id)",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_conversation_parent_butler_updated ON conversation(parent_butler_conversation_id, updated_time DESC)",
            [],
        )?;
        conn.execute(
            "CREATE TABLE IF NOT EXISTS external_channel_message_link (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                channel TEXT NOT NULL,
                external_message_id TEXT NOT NULL,
                external_chat_id TEXT,
                external_user_id TEXT,
                conversation_id INTEGER NOT NULL,
                local_message_id INTEGER,
                direction TEXT NOT NULL,
                payload_type TEXT NOT NULL DEFAULT 'text',
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                UNIQUE(channel, external_message_id)
            )",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_external_channel_message_conversation ON external_channel_message_link(conversation_id, created_time DESC)",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_external_channel_message_local ON external_channel_message_link(local_message_id)",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_external_channel_message_chat_direction ON external_channel_message_link(channel, external_chat_id, direction)",
            [],
        )?;
        conn.execute(
            "CREATE TABLE IF NOT EXISTS external_channel_relay_scope (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                channel TEXT NOT NULL,
                conversation_id INTEGER NOT NULL,
                origin TEXT NOT NULL,
                external_chat_id TEXT,
                external_user_id TEXT,
                anchor_external_message_id TEXT NOT NULL,
                start_after_local_message_id INTEGER NOT NULL DEFAULT 0,
                last_delivered_local_message_id INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL DEFAULT 'pending',
                last_error TEXT,
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                updated_time DATETIME DEFAULT CURRENT_TIMESTAMP
            )",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_external_channel_relay_scope_conversation
             ON external_channel_relay_scope(channel, conversation_id, created_time DESC)",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_external_channel_relay_scope_status
             ON external_channel_relay_scope(channel, status, updated_time DESC)",
            [],
        )?;
        conn.execute(
            "CREATE TABLE IF NOT EXISTS external_channel_message_delivery (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                scope_id INTEGER NOT NULL,
                channel TEXT NOT NULL,
                conversation_id INTEGER NOT NULL,
                local_message_id INTEGER NOT NULL,
                external_message_id TEXT,
                status TEXT NOT NULL DEFAULT 'pending',
                rendered_text TEXT,
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                updated_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                UNIQUE(scope_id, local_message_id)
            )",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_external_channel_message_delivery_scope
             ON external_channel_message_delivery(scope_id, local_message_id)",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_external_channel_message_delivery_conversation
             ON external_channel_message_delivery(channel, conversation_id, local_message_id)",
            [],
        )?;

        // 创建对话总结表
        conn.execute(
            "CREATE TABLE IF NOT EXISTS conversation_summary (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                conversation_id INTEGER NOT NULL,
                summary TEXT NOT NULL,
                user_intent TEXT,
                key_outcomes TEXT,
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (conversation_id) REFERENCES conversation(id) ON DELETE CASCADE
            )",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_conversation_summary_conversation_id ON conversation_summary(conversation_id)",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_conversation_summary_summary ON conversation_summary(summary)",
            [],
        )?;

        conn.execute(
            "CREATE TABLE IF NOT EXISTS conversation_summary_retry (
                conversation_id INTEGER PRIMARY KEY REFERENCES conversation(id) ON DELETE CASCADE,
                retry_after INTEGER NOT NULL, last_error TEXT NOT NULL
            )", [],
        )?;

        // 创建对话Todo表
        conn.execute(
            "CREATE TABLE IF NOT EXISTS conversation_todo (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                conversation_id INTEGER NOT NULL,
                content TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'pending',
                active_form TEXT NOT NULL,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                updated_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (conversation_id) REFERENCES conversation(id) ON DELETE CASCADE
            )",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_conversation_todo_conversation_id ON conversation_todo(conversation_id)",
            [],
        )?;

        conn.execute(
            "CREATE TABLE IF NOT EXISTS butler_main_state (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                butler_conversation_id INTEGER NOT NULL,
                slot TEXT NOT NULL UNIQUE DEFAULT 'default',
                last_active_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                updated_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (butler_conversation_id) REFERENCES conversation(id) ON DELETE CASCADE
            )",
            [],
        )?;
        conn.execute(
            "CREATE TABLE IF NOT EXISTS butler_task_definition (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                butler_conversation_id INTEGER NOT NULL,
                task_conversation_id INTEGER NOT NULL UNIQUE,
                title TEXT NOT NULL,
                goal TEXT NOT NULL,
                executor_assistant_id INTEGER NOT NULL,
                executor_assistant_source TEXT NOT NULL,
                permission_template_source TEXT,
                handoff_contract_json TEXT,
                result_handling_mode TEXT,
                notification_policy TEXT,
                temporary_trusted_paths_json TEXT NOT NULL DEFAULT '[]',
                temporary_skill_identifiers_json TEXT NOT NULL DEFAULT '[]',
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (butler_conversation_id) REFERENCES conversation(id) ON DELETE CASCADE,
                FOREIGN KEY (task_conversation_id) REFERENCES conversation(id) ON DELETE CASCADE
            )",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_butler_task_definition_parent ON butler_task_definition(butler_conversation_id, created_time DESC)",
            [],
        )?;
        ensure_column_exists(
            &conn,
            "butler_task_definition",
            "temporary_trusted_paths_json",
            "TEXT NOT NULL DEFAULT '[]'",
        )?;
        ensure_column_exists(
            &conn,
            "butler_task_definition",
            "temporary_skill_identifiers_json",
            "TEXT NOT NULL DEFAULT '[]'",
        )?;
        conn.execute(
            "CREATE TABLE IF NOT EXISTS butler_task_result (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_conversation_id INTEGER NOT NULL UNIQUE,
                handoff_mode TEXT,
                payload_json TEXT,
                summary TEXT,
                structured_output_json TEXT,
                evidence_json TEXT,
                artifact_refs_json TEXT,
                followup_suggestions_json TEXT,
                followup_status TEXT DEFAULT 'enqueued',
                handoff_message_id INTEGER,
                final_message_id INTEGER,
                created_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                updated_time DATETIME DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (task_conversation_id) REFERENCES conversation(id) ON DELETE CASCADE
            )",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_butler_task_result_task ON butler_task_result(task_conversation_id)",
            [],
        )?;
        ensure_column_exists(
            &conn,
            "butler_task_result",
            "followup_status",
            "TEXT DEFAULT 'enqueued'",
        )?;
        ensure_column_exists(&conn, "butler_task_result", "handoff_message_id", "INTEGER")?;
        // 回送领取标识：只有持有当前领取的执行者才能推进回送状态
        ensure_column_exists(&conn, "butler_task_result", "followup_claim_id", "TEXT")?;
        super::butler_peer::schema(&conn)?;
        super::butler_group::schema(&conn)?;
        crate::feishu::group_store::schema(&conn)?;
        super::token_stats::schema(&conn)?;
        super::butler_work::schema(&conn)?;
        if super::butler_memory::needs_uuid_backfill(&conn)? {
            let path = self.db_path.with_file_name("sync.db");
            let legacy = if path.try_exists().map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))? {
                Some(Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?)
            } else {
                None
            };
            super::butler_memory::schema_with_legacy(&conn, legacy.as_ref())?;
        } else {
            super::butler_memory::schema(&conn)?;
        }
        conn.execute_batch(crate::api::ai::unattended_quota::SCHEMA)?;
        conn.execute_batch(include_str!("../proactive/schema.sql"))?;
        ensure_column_exists(&conn, "butler_proactive_item", "tracking_summary", "TEXT NOT NULL DEFAULT ''")?;
        ensure_column_exists(&conn, "butler_proactive_delivery_queue", "researched", "INTEGER NOT NULL DEFAULT 0")?;
        ensure_column_exists(&conn, "butler_proactive_delivery_queue", "summary", "TEXT NOT NULL DEFAULT ''")?;
        ensure_column_exists(&conn, "butler_proactive_delivery_queue", "brief_message_id", "INTEGER")?;
        ensure_column_exists(&conn, "butler_proactive_wake_retry", "failure_count", "INTEGER NOT NULL DEFAULT 0")?;
        ensure_column_exists(&conn, "butler_proactive_run", "trace_json", "TEXT NOT NULL DEFAULT '{}'")?;
        ensure_column_exists(&conn, "butler_proactive_watch", "pending_check_run", "TEXT")?;
        super::butler_goal::initialize_sync_schema(&conn)?;
        super::butler_interactions::schema(&conn)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.into()))?;
        super::butler_question_history::schema(&conn)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.into()))?;
        super::workspace_db::schema(&conn)?;

        Ok(())
    }

    #[instrument(level = "debug", skip(self), err)]
    pub fn get_acp_session_id(&self, conversation_id: i64) -> Result<Option<String>, AppError> {
        self.get_agent_session_id(conversation_id, "acp")
    }

    #[instrument(level = "debug", skip(self), err)]
    pub fn get_agent_session_id(
        &self,
        conversation_id: i64,
        agent_kind: &str,
    ) -> Result<Option<String>, AppError> {
        let conn = self.get_connection().map_err(AppError::from)?;
        Self::get_agent_session_id_with_conn(&conn, conversation_id, agent_kind)
    }

    pub(crate) fn get_agent_session_id_with_conn(
        conn: &Connection,
        conversation_id: i64,
        agent_kind: &str,
    ) -> Result<Option<String>, AppError> {
        let session_id = conn
            .query_row(
                "SELECT session_id FROM acp_session WHERE conversation_id = ?1 AND agent_kind = ?2",
                params![conversation_id, agent_kind],
                |row| row.get(0),
            )
            .optional()
            .map_err(AppError::from)?;
        Ok(session_id)
    }

    /// Restore only this configured instance's native context. Legacy unowned
    /// rows retain their pre-migration first-resume behavior; successful native
    /// setup must save through the scoped upsert to establish ownership.
    /// A NULL legacy owner cannot prove isolation before that first scoped save.
    #[instrument(level = "debug", skip(self), err)]
    pub fn get_agent_session_id_for_instance(
        &self,
        conversation_id: i64,
        agent_kind: &str,
        instance_id: Option<i64>,
        directory_scope: &str,
    ) -> Result<Option<String>, AppError> {
        let conn = self.get_connection().map_err(AppError::from)?;
        Self::get_agent_session_id_for_instance_with_conn(&conn, conversation_id, agent_kind, instance_id, directory_scope)
    }

    pub(crate) fn get_agent_session_id_for_instance_with_conn(
        conn: &Connection,
        conversation_id: i64,
        agent_kind: &str,
        instance_id: Option<i64>,
        directory_scope: &str,
    ) -> Result<Option<String>, AppError> {
        let row: Option<(String, Option<i64>)> = conn.query_row(
            "SELECT session_id, provider_instance_id FROM acp_session
             WHERE conversation_id = ?1 AND agent_kind = ?2 AND directory_scope = ?3",
            params![conversation_id, agent_kind, directory_scope],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional().map_err(AppError::from)?;
        match row {
            Some((session_id, None)) => {
                if let Some(instance_id) = instance_id {
                    tracing::warn!(conversation_id, agent_kind, instance_id,
                        "Restoring legacy native session with unknown provider ownership; ownership is recorded only after successful setup");
                }
                Ok(Some(session_id))
            }
            Some((session_id, owner)) if owner == instance_id => Ok(Some(session_id)),
            _ => Ok(None),
        }
    }

    #[instrument(level = "debug", skip(self), err)]
    pub fn upsert_acp_session_id(
        &self,
        conversation_id: i64,
        session_id: &str,
    ) -> Result<(), AppError> {
        self.upsert_agent_session_id(conversation_id, "acp", session_id)
    }

    #[instrument(level = "debug", skip(self), err)]
    pub fn upsert_agent_session_id(
        &self,
        conversation_id: i64,
        agent_kind: &str,
        session_id: &str,
    ) -> Result<(), AppError> {
        self.upsert_agent_session_id_for_instance(conversation_id, agent_kind, None, session_id, "")
    }

    /// Keep the existing latest-session mapping per conversation/driver. A
    /// deliberate instance switch replaces that mapping rather than resuming
    /// another provider's native session or creating a second conversation store.
    #[instrument(level = "debug", skip(self), err)]
    pub fn upsert_agent_session_id_for_instance(
        &self,
        conversation_id: i64,
        agent_kind: &str,
        instance_id: Option<i64>,
        session_id: &str,
        directory_scope: &str,
    ) -> Result<(), AppError> {
        self.with_write_connection(|conn| {
            Self::upsert_agent_session_id_for_instance_with_conn(
                conn, conversation_id, agent_kind, instance_id, session_id, directory_scope,
            )
        })
    }

    pub(crate) fn upsert_agent_session_id_for_instance_with_conn(
        conn: &Connection,
        conversation_id: i64,
        agent_kind: &str,
        instance_id: Option<i64>,
        session_id: &str,
        directory_scope: &str,
    ) -> Result<(), AppError> {
        let changed = conn.execute(
            "INSERT INTO acp_session (conversation_id, agent_kind, provider_instance_id, session_id, directory_scope, updated_time)
             VALUES (?1, ?2, ?3, ?4, ?5, CURRENT_TIMESTAMP)
             ON CONFLICT(conversation_id, agent_kind)
             DO UPDATE SET session_id = excluded.session_id,
                           next_permissions = CASE WHEN acp_session.session_id = excluded.session_id
                               AND acp_session.provider_instance_id IS excluded.provider_instance_id
                               AND acp_session.directory_scope = excluded.directory_scope
                               THEN acp_session.next_permissions ELSE '{}' END,
                           directory_scope = excluded.directory_scope,
                           provider_instance_id = excluded.provider_instance_id,
                           updated_time = CURRENT_TIMESTAMP
             WHERE excluded.provider_instance_id IS NOT NULL OR acp_session.provider_instance_id IS NULL",
            params![conversation_id, agent_kind, instance_id, session_id, directory_scope],
        ).map_err(AppError::from)?;
        if changed == 0 {
            return Err(AppError::ProviderError(format!(
                "Cannot overwrite a provider-owned native session without instance identity [conversation_id={conversation_id}, driver={agent_kind}]"
            )));
        }
        Ok(())
    }

    #[instrument(level = "debug", skip(self), err)]
    pub fn delete_agent_session_id(
        &self,
        conversation_id: i64,
        agent_kind: &str,
    ) -> Result<(), AppError> {
        self.with_write_connection(|conn| {
            conn.execute(
                "DELETE FROM acp_session WHERE conversation_id = ?1 AND agent_kind = ?2",
                params![conversation_id, agent_kind],
            )
            .map_err(AppError::from)?;
            Ok(())
        })
    }

    /// 获取对话的token统计信息（含委派工作与辅助模型调用，口径见 `db/token_stats.rs`）
    pub fn get_conversation_token_stats(
        &self,
        conversation_id: i64,
        budget: Option<super::token_stats::ContextBudgetInfo>,
    ) -> rusqlite::Result<ConversationTokenStats> {
        let conn = Connection::open(&self.db_path)?;
        super::token_stats::token_stats(&conn, super::token_stats::StatsScope::Conversation(conversation_id), budget)
    }

    /// 获取群聊的token统计信息：群会话（调度）+ 全部成员执行会话
    pub fn get_group_token_stats(&self, group_id: i64, period: super::token_stats::GroupUsagePeriod) -> rusqlite::Result<ConversationTokenStats> {
        let mut conn = Connection::open(&self.db_path)?;
        let tx = conn.transaction()?;
        let stats = super::token_stats::token_stats(&tx, super::token_stats::StatsScope::Group(group_id, period), None)?;
        tx.commit()?;
        Ok(stats)
    }

    /// 获取单个消息的token统计信息
    pub fn get_message_token_stats(&self, message_id: i64) -> rusqlite::Result<MessageTokenStats> {
        let conn = Connection::open(&self.db_path)?;

        MessageRepository::new(conn).token_stats(message_id)
    }

    // ============= Todo CRUD Methods =============

    /// Get all todos for a conversation
    #[instrument(level = "debug", skip(self), err)]
    pub fn get_todos(&self, conversation_id: i64) -> Result<Vec<ConversationTodo>, AppError> {
        let conn = self.get_connection().map_err(AppError::from)?;
        let mut stmt = conn
            .prepare(
                "SELECT id, conversation_id, content, status, active_form, sort_order, created_time, updated_time
                 FROM conversation_todo
                 WHERE conversation_id = ?1
                 ORDER BY sort_order ASC, id ASC",
            )
            .map_err(AppError::from)?;

        let todos = stmt
            .query_map(params![conversation_id], |row| {
                Ok(ConversationTodo {
                    id: row.get(0)?,
                    conversation_id: row.get(1)?,
                    content: row.get(2)?,
                    status: row.get(3)?,
                    active_form: row.get(4)?,
                    sort_order: row.get(5)?,
                    created_time: get_required_datetime_from_row(row, 6, "created_time")?,
                    updated_time: get_required_datetime_from_row(row, 7, "updated_time")?,
                })
            })
            .map_err(AppError::from)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(AppError::from)?;

        Ok(todos)
    }

    /// Replace all todos for a conversation (delete existing and insert new)
    #[instrument(level = "debug", skip(self, todos), err)]
    pub fn replace_todos(
        &self,
        conversation_id: i64,
        todos: Vec<ConversationTodoInput>,
    ) -> Result<(), AppError> {
        self.with_write_connection(|conn| {
            conn.execute("BEGIN TRANSACTION", []).map_err(AppError::from)?;

            conn.execute(
                "DELETE FROM conversation_todo WHERE conversation_id = ?1",
                params![conversation_id],
            )
            .map_err(|e| {
                let _ = conn.execute("ROLLBACK", []);
                AppError::from(e)
            })?;

            for (index, todo) in todos.iter().enumerate() {
                conn.execute(
                    "INSERT INTO conversation_todo (conversation_id, content, status, active_form, sort_order)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        conversation_id,
                        &todo.content,
                        &todo.status,
                        &todo.active_form,
                        index as i32
                    ],
                )
                .map_err(|e| {
                    let _ = conn.execute("ROLLBACK", []);
                    AppError::from(e)
                })?;
            }

            conn.execute(
                "COMMIT",
                [],
            )
            .map_err(AppError::from)?;

            debug!(
                conversation_id = conversation_id,
                todo_count = todos.len(),
                "Replaced todos for conversation"
            );

            Ok(())
        })
    }

    /// Delete all todos for a conversation
    #[instrument(level = "debug", skip(self), err)]
    pub fn delete_todos(&self, conversation_id: i64) -> Result<(), AppError> {
        self.with_write_connection(|conn| {
            conn.execute(
                "DELETE FROM conversation_todo WHERE conversation_id = ?1",
                params![conversation_id],
            )
            .map_err(AppError::from)?;
            Ok(())
        })
    }
}

/// Todo item stored in database
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ConversationTodo {
    pub id: i64,
    pub conversation_id: i64,
    pub content: String,
    pub status: String,
    pub active_form: String,
    pub sort_order: i32,
    #[serde(serialize_with = "serialize_datetime_millis")]
    pub created_time: DateTime<Utc>,
    #[serde(serialize_with = "serialize_datetime_millis")]
    pub updated_time: DateTime<Utc>,
}

/// Input for creating/updating a todo item
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ConversationTodoInput {
    pub content: String,
    pub status: String,
    pub active_form: String,
}

pub use super::token_stats::ConversationTokenStats;

/// 消息token统计信息
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct MessageTokenStats {
    pub message_id: i64,
    pub total_tokens: i32,
    pub input_tokens: i32,
    pub output_tokens: i32,
    pub thought_tokens: i32,
    pub cached_input_tokens: i32,
    pub cached_read_tokens: i32,
    pub cached_write_tokens: i32,
    pub usage_source: Option<String>,
    pub opencode_go: Option<JsonValue>,
    pub model_name: Option<String>,
    pub ttft_ms: Option<i64>, // Time to First Token (毫秒)
    pub tps: Option<f64>,     // Tokens Per Second
    // 时间戳信息
    #[serde(serialize_with = "serialize_option_datetime_millis")]
    pub start_time: Option<DateTime<Utc>>,
    #[serde(serialize_with = "serialize_option_datetime_millis")]
    pub finish_time: Option<DateTime<Utc>>,
}

/// 对话总结结构体
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ConversationSummary {
    pub id: i64,
    pub conversation_id: i64,
    pub summary: String,      // 对话整体总结
    pub user_intent: String,  // 用户目的
    pub key_outcomes: String, // 关键成果
    #[serde(serialize_with = "serialize_datetime_millis")]
    pub created_time: DateTime<Utc>,
}

pub struct ConversationSummaryRepository {
    conn: Connection,
    write_lock: Arc<Mutex<()>>,
}

impl ConversationSummaryRepository {
    #[instrument(level = "debug", skip(conn, write_lock))]
    pub fn new_with_write_lock(conn: Connection, write_lock: Arc<Mutex<()>>) -> Self {
        ConversationSummaryRepository { conn, write_lock }
    }

    fn with_serialized_write<T, F>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection) -> Result<T>,
    {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| sqlite_write_lock_poisoned_error("conversation.db"))?;
        f(&self.conn)
    }

    #[instrument(level = "debug", skip(self))]
    pub fn create(&self, summary: &ConversationSummary) -> Result<ConversationSummary> {
        self.with_serialized_write(|conn| {
            conn.execute(
                "INSERT INTO conversation_summary (conversation_id, summary, user_intent, key_outcomes, created_time) VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![
                    &summary.conversation_id,
                    &summary.summary,
                    &summary.user_intent,
                    &summary.key_outcomes,
                    &summary.created_time,
                ],
            )?;
            let id = conn.last_insert_rowid();
            Ok(ConversationSummary {
                id,
                conversation_id: summary.conversation_id,
                summary: summary.summary.clone(),
                user_intent: summary.user_intent.clone(),
                key_outcomes: summary.key_outcomes.clone(),
                created_time: summary.created_time,
            })
        })
    }
    #[instrument(level = "debug", skip(self))]
    pub fn exists(&self, conversation_id: i64) -> Result<bool> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM conversation_summary WHERE conversation_id = ?",
            &[&conversation_id],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    #[instrument(level = "debug", skip(self))]
    pub fn delete_by_conversation_id(&self, conversation_id: i64) -> Result<()> {
        self.with_serialized_write(|conn| {
            conn.execute(
                "DELETE FROM conversation_summary WHERE conversation_id = ?",
                rusqlite::params![&conversation_id],
            )?;
            Ok(())
        })
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ButlerMainState {
    pub id: i64,
    pub butler_conversation_id: i64,
    pub slot: String,
    #[serde(serialize_with = "serialize_datetime_millis")]
    pub last_active_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_datetime_millis")]
    pub created_time: DateTime<Utc>,
    #[serde(serialize_with = "serialize_datetime_millis")]
    pub updated_time: DateTime<Utc>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ButlerTaskDefinition {
    pub id: i64,
    pub butler_conversation_id: i64,
    pub task_conversation_id: i64,
    pub title: String,
    pub goal: String,
    pub executor_assistant_id: i64,
    pub executor_assistant_source: String,
    pub permission_template_source: Option<String>,
    pub handoff_contract_json: Option<String>,
    pub result_handling_mode: Option<String>,
    pub notification_policy: Option<String>,
    #[serde(default)]
    pub temporary_trusted_paths: Vec<String>,
    #[serde(default)]
    pub temporary_skill_identifiers: Vec<String>,
    #[serde(serialize_with = "serialize_datetime_millis")]
    pub created_time: DateTime<Utc>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ButlerTaskResult {
    pub id: i64,
    pub task_conversation_id: i64,
    pub handoff_mode: Option<String>,
    pub payload_json: Option<String>,
    pub summary: Option<String>,
    pub structured_output_json: Option<String>,
    pub evidence_json: Option<String>,
    pub artifact_refs_json: Option<String>,
    pub followup_suggestions_json: Option<String>,
    pub followup_status: Option<String>,
    pub handoff_message_id: Option<i64>,
    pub final_message_id: Option<i64>,
    #[serde(serialize_with = "serialize_datetime_millis")]
    pub created_time: DateTime<Utc>,
    #[serde(serialize_with = "serialize_datetime_millis")]
    pub updated_time: DateTime<Utc>,
}

pub struct ButlerRepository {
    conn: Connection,
    write_lock: Arc<Mutex<()>>,
}

impl ButlerRepository {
    #[instrument(level = "debug", skip(conn))]
    #[allow(dead_code)]
    pub fn new(conn: Connection) -> Self {
        Self::new_with_write_lock(conn, Arc::new(Mutex::new(())))
    }

    #[instrument(level = "debug", skip(conn, write_lock))]
    pub fn new_with_write_lock(conn: Connection, write_lock: Arc<Mutex<()>>) -> Self {
        Self { conn, write_lock }
    }

    fn with_serialized_write<T, F>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection) -> Result<T>,
    {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| sqlite_write_lock_poisoned_error("conversation.db"))?;
        f(&self.conn)
    }

    #[instrument(level = "debug", skip(self), fields(slot = slot))]
    pub fn get_main_state(&self, slot: &str) -> Result<Option<ButlerMainState>> {
        self.conn
            .query_row(
                "SELECT id, butler_conversation_id, slot, last_active_at, created_time, updated_time
                 FROM butler_main_state
                 WHERE slot = ?1",
                params![slot],
                |row| {
                    Ok(ButlerMainState {
                        id: row.get(0)?,
                        butler_conversation_id: row.get(1)?,
                        slot: row.get(2)?,
                        last_active_at: get_required_datetime_from_row(row, 3, "last_active_at")?,
                        created_time: get_required_datetime_from_row(row, 4, "created_time")?,
                        updated_time: get_required_datetime_from_row(row, 5, "updated_time")?,
                    })
                },
            )
            .optional()
    }

    #[instrument(level = "debug", skip(self), fields(slot = slot, butler_conversation_id = butler_conversation_id))]
    pub fn upsert_main_state(
        &self,
        butler_conversation_id: i64,
        slot: &str,
    ) -> Result<ButlerMainState> {
        let now = Utc::now();
        self.with_serialized_write(|conn| {
            conn.execute(
                "INSERT INTO butler_main_state (
                    butler_conversation_id, slot, last_active_at, created_time, updated_time
                ) VALUES (?1, ?2, ?3, ?4, ?5)
                ON CONFLICT(slot) DO UPDATE SET
                    butler_conversation_id = excluded.butler_conversation_id,
                    last_active_at = excluded.last_active_at,
                    updated_time = excluded.updated_time",
                params![butler_conversation_id, slot, now, now, now],
            )?;
            conn.query_row(
                "SELECT id, butler_conversation_id, slot, last_active_at, created_time, updated_time
                 FROM butler_main_state
                 WHERE slot = ?1",
                params![slot],
                |row| {
                    Ok(ButlerMainState {
                        id: row.get(0)?,
                        butler_conversation_id: row.get(1)?,
                        slot: row.get(2)?,
                        last_active_at: get_required_datetime_from_row(row, 3, "last_active_at")?,
                        created_time: get_required_datetime_from_row(row, 4, "created_time")?,
                        updated_time: get_required_datetime_from_row(row, 5, "updated_time")?,
                    })
                },
            )
        })
    }

    #[instrument(level = "debug", skip(self), fields(slot = slot))]
    pub fn touch_main_state(&self, slot: &str) -> Result<()> {
        let now = Utc::now();
        self.with_serialized_write(|conn| {
            conn.execute(
                "UPDATE butler_main_state
                 SET last_active_at = ?1, updated_time = ?1
                 WHERE slot = ?2",
                params![now, slot],
            )?;
            Ok(())
        })
    }

    #[instrument(level = "debug", skip(self), fields(butler_conversation_id = butler_conversation_id))]
    pub fn list_task_definitions(
        &self,
        butler_conversation_id: i64,
    ) -> Result<Vec<ButlerTaskDefinition>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, butler_conversation_id, task_conversation_id, title, goal,
                    executor_assistant_id, executor_assistant_source,
                    permission_template_source, handoff_contract_json,
                    result_handling_mode, notification_policy,
                    temporary_trusted_paths_json, temporary_skill_identifiers_json, created_time
             FROM butler_task_definition
             WHERE butler_conversation_id = ?1
             ORDER BY created_time DESC, id DESC",
        )?;
        let rows = stmt.query_map(params![butler_conversation_id], |row| {
            let temporary_trusted_paths =
                deserialize_string_array(11, row.get(11)?, "temporary_trusted_paths_json")?;
            let temporary_skill_identifiers =
                deserialize_string_array(12, row.get(12)?, "temporary_skill_identifiers_json")?;
            Ok(ButlerTaskDefinition {
                id: row.get(0)?,
                butler_conversation_id: row.get(1)?,
                task_conversation_id: row.get(2)?,
                title: row.get(3)?,
                goal: row.get(4)?,
                executor_assistant_id: row.get(5)?,
                executor_assistant_source: row.get(6)?,
                permission_template_source: row.get(7)?,
                handoff_contract_json: row.get(8)?,
                result_handling_mode: row.get(9)?,
                notification_policy: row.get(10)?,
                temporary_trusted_paths,
                temporary_skill_identifiers,
                created_time: get_required_datetime_from_row(row, 13, "created_time")?,
            })
        })?;
        rows.collect()
    }

    #[instrument(level = "debug", skip(self), fields(task_conversation_id = task_conversation_id))]
    pub fn get_task_definition_by_task_conversation_id(
        &self,
        task_conversation_id: i64,
    ) -> Result<Option<ButlerTaskDefinition>> {
        self.conn
            .query_row(
                "SELECT id, butler_conversation_id, task_conversation_id, title, goal,
                        executor_assistant_id, executor_assistant_source,
                        permission_template_source, handoff_contract_json,
                        result_handling_mode, notification_policy,
                        temporary_trusted_paths_json, temporary_skill_identifiers_json, created_time
                 FROM butler_task_definition
                 WHERE task_conversation_id = ?1",
                params![task_conversation_id],
                |row| {
                    let temporary_trusted_paths = deserialize_string_array(
                        11,
                        row.get(11)?,
                        "temporary_trusted_paths_json",
                    )?;
                    let temporary_skill_identifiers = deserialize_string_array(
                        12,
                        row.get(12)?,
                        "temporary_skill_identifiers_json",
                    )?;
                    Ok(ButlerTaskDefinition {
                        id: row.get(0)?,
                        butler_conversation_id: row.get(1)?,
                        task_conversation_id: row.get(2)?,
                        title: row.get(3)?,
                        goal: row.get(4)?,
                        executor_assistant_id: row.get(5)?,
                        executor_assistant_source: row.get(6)?,
                        permission_template_source: row.get(7)?,
                        handoff_contract_json: row.get(8)?,
                        result_handling_mode: row.get(9)?,
                        notification_policy: row.get(10)?,
                        temporary_trusted_paths,
                        temporary_skill_identifiers,
                        created_time: get_required_datetime_from_row(row, 13, "created_time")?,
                    })
                },
            )
            .optional()
    }

    #[instrument(level = "debug", skip(self), fields(origin_butler_conversation_id = origin_butler_conversation_id, new_butler_conversation_id = new_butler_conversation_id))]
    pub fn reassign_task_definitions(
        &self,
        origin_butler_conversation_id: i64,
        new_butler_conversation_id: i64,
    ) -> Result<()> {
        self.with_serialized_write(|conn| {
            conn.execute(
                "UPDATE butler_task_definition
                 SET butler_conversation_id = ?1
                 WHERE butler_conversation_id = ?2",
                params![new_butler_conversation_id, origin_butler_conversation_id],
            )?;
            Ok(())
        })
    }

    fn upsert_task_result_with_conn(conn: &Connection, result: &ButlerTaskResult) -> Result<ButlerTaskResult> {
        {
            conn.execute(
                "INSERT INTO butler_task_result (
                    task_conversation_id,
                    handoff_mode,
                    payload_json,
                    summary,
                    structured_output_json,
                    evidence_json,
                    artifact_refs_json,
                    followup_suggestions_json,
                    followup_status,
                    handoff_message_id,
                    final_message_id,
                    created_time,
                    updated_time
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                ON CONFLICT(task_conversation_id) DO UPDATE SET
                    handoff_mode = excluded.handoff_mode,
                    payload_json = excluded.payload_json,
                    summary = excluded.summary,
                    structured_output_json = excluded.structured_output_json,
                    evidence_json = excluded.evidence_json,
                    artifact_refs_json = excluded.artifact_refs_json,
                    followup_suggestions_json = excluded.followup_suggestions_json,
                    followup_status = excluded.followup_status,
                    handoff_message_id = excluded.handoff_message_id,
                    final_message_id = excluded.final_message_id,
                    followup_claim_id = NULL,
                    updated_time = excluded.updated_time",
                params![
                    result.task_conversation_id,
                    &result.handoff_mode,
                    &result.payload_json,
                    &result.summary,
                    &result.structured_output_json,
                    &result.evidence_json,
                    &result.artifact_refs_json,
                    &result.followup_suggestions_json,
                    &result.followup_status,
                    &result.handoff_message_id,
                    &result.final_message_id,
                    result.created_time,
                    result.updated_time,
                ],
            )?;
            conn.query_row(
                "SELECT id, task_conversation_id, handoff_mode, payload_json, summary,
                        structured_output_json, evidence_json, artifact_refs_json,
                        followup_suggestions_json, followup_status, handoff_message_id,
                        final_message_id, created_time, updated_time
                 FROM butler_task_result
                 WHERE task_conversation_id = ?1",
                params![result.task_conversation_id],
                |row| {
                    Ok(ButlerTaskResult {
                        id: row.get(0)?,
                        task_conversation_id: row.get(1)?,
                        handoff_mode: row.get(2)?,
                        payload_json: row.get(3)?,
                        summary: row.get(4)?,
                        structured_output_json: row.get(5)?,
                        evidence_json: row.get(6)?,
                        artifact_refs_json: row.get(7)?,
                        followup_suggestions_json: row.get(8)?,
                        followup_status: row.get(9)?,
                        handoff_message_id: row.get(10)?,
                        final_message_id: row.get(11)?,
                        created_time: get_required_datetime_from_row(row, 12, "created_time")?,
                        updated_time: get_required_datetime_from_row(row, 13, "updated_time")?,
                    })
                },
            )
        }
    }

    #[instrument(level = "debug", skip(self), fields(task_conversation_id = task_conversation_id))]
    pub fn get_task_result(&self, task_conversation_id: i64) -> Result<Option<ButlerTaskResult>> {
        self.conn
            .query_row(
                "SELECT id, task_conversation_id, handoff_mode, payload_json, summary,
                        structured_output_json, evidence_json, artifact_refs_json,
                        followup_suggestions_json, followup_status, handoff_message_id,
                        final_message_id, created_time, updated_time
                 FROM butler_task_result
                 WHERE task_conversation_id = ?1",
                params![task_conversation_id],
                |row| {
                    Ok(ButlerTaskResult {
                        id: row.get(0)?,
                        task_conversation_id: row.get(1)?,
                        handoff_mode: row.get(2)?,
                        payload_json: row.get(3)?,
                        summary: row.get(4)?,
                        structured_output_json: row.get(5)?,
                        evidence_json: row.get(6)?,
                        artifact_refs_json: row.get(7)?,
                        followup_suggestions_json: row.get(8)?,
                        followup_status: row.get(9)?,
                        handoff_message_id: row.get(10)?,
                        final_message_id: row.get(11)?,
                        created_time: get_required_datetime_from_row(row, 12, "created_time")?,
                        updated_time: get_required_datetime_from_row(row, 13, "updated_time")?,
                    })
                },
            )
            .optional()
    }

    #[instrument(level = "debug", skip(self), fields(task_conversation_id = task_conversation_id, followup_status = followup_status))]
    pub fn update_task_result_followup_state(
        &self,
        task_conversation_id: i64,
        followup_status: &str,
        handoff_message_id: Option<i64>,
    ) -> Result<()> {
        let now = Utc::now();
        self.with_serialized_write(|conn| {
            conn.execute(
                "UPDATE butler_task_result
                 SET followup_status = ?1,
                     handoff_message_id = ?2,
                     updated_time = ?3
                 WHERE task_conversation_id = ?4",
                params![followup_status, handoff_message_id, now, task_conversation_id],
            )?;
            Ok(())
        })
    }

    #[cfg(test)]
    pub(crate) fn conn_for_tests(&self) -> &Connection {
        &self.conn
    }

    /// 领取一次结果回送。`reclaim_dispatching=true` 表示调用方已确认当前 dispatching 不属于
    /// 本进程仍在运行的执行者（例如上次进程在发送中崩溃），允许重新接手。
    #[instrument(level = "debug", skip(self), fields(task_conversation_id = task_conversation_id))]
    pub fn try_claim_task_result_followup(
        &self,
        task_conversation_id: i64,
        handoff_message_id: Option<i64>,
        claim_id: &str,
        reclaim_dispatching: bool,
    ) -> Result<bool> {
        let now = Utc::now();
        self.with_serialized_write(|conn| {
            let affected = conn.execute(
                "UPDATE butler_task_result
                 SET followup_status = 'dispatching',
                     followup_claim_id = ?1,
                     handoff_message_id = COALESCE(?2, handoff_message_id),
                     updated_time = ?3
                 WHERE task_conversation_id = ?4
                   AND (COALESCE(followup_status, 'pending') IN ('pending', 'handoff_injected')
                        OR (?5 AND followup_status IN ('dispatching', 'continuing')))",
                params![claim_id, handoff_message_id, now, task_conversation_id, reclaim_dispatching],
            )?;
            Ok(affected > 0)
        })
    }

    /// 仅当仍持有领取时推进回送状态；被新执行者接手后，旧执行者的写入不会生效。
    #[instrument(level = "debug", skip(self), fields(task_conversation_id = task_conversation_id, followup_status = followup_status))]
    pub fn update_task_result_followup_state_if_claimed(
        &self,
        task_conversation_id: i64,
        followup_status: &str,
        handoff_message_id: Option<i64>,
        claim_id: &str,
    ) -> Result<bool> {
        let now = Utc::now();
        self.with_serialized_write(|conn| {
            let affected = conn.execute(
                "UPDATE butler_task_result
                 SET followup_status = ?1,
                     handoff_message_id = ?2,
                     updated_time = ?3
                 WHERE task_conversation_id = ?4 AND followup_claim_id = ?5",
                params![followup_status, handoff_message_id, now, task_conversation_id, claim_id],
            )?;
            Ok(affected > 0)
        })
    }

    /// 在同一事务中保存任务结果与任务结束状态，避免崩溃后只写入一半。
    #[instrument(level = "debug", skip(self, result, summary), fields(task_conversation_id = result.task_conversation_id, status = status))]
    pub fn save_terminal_task_result(
        &self,
        result: &ButlerTaskResult,
        status: &str,
        summary: Option<&str>,
        finalized_at: Option<DateTime<Utc>>,
    ) -> Result<ButlerTaskResult> {
        self.with_serialized_write(|conn| {
            let tx = conn.unchecked_transaction()?;
            let saved = Self::upsert_task_result_with_conn(&tx, result)?;
            Self::update_task_conversation_state_with_conn(
                &tx,
                result.task_conversation_id,
                status,
                summary,
                finalized_at,
            )?;
            tx.commit()?;
            Ok(saved)
        })
    }

    pub(crate) fn request_task_cancellation(&self, task: i64) -> Result<bool> {
        self.with_serialized_write(|conn| Ok(conn.execute(
            "UPDATE conversation SET butler_task_status='cancelled', butler_task_summary='任务取消请求已受理', updated_time=?2
             WHERE id=?1 AND conversation_kind='butler_task' AND butler_task_finalized_at IS NULL
               AND coalesce(butler_task_status,'') NOT IN ('succeeded','failed','interrupted')",
            params![task, Utc::now()],
        )? > 0))
    }

    /// Old or partially synced chats can retain a running task without its definition or result.
    pub(crate) fn finish_cancelled_orphan_task(&self, task: i64) -> Result<bool> {
        self.with_serialized_write(|conn| Ok(conn.execute(
            "UPDATE conversation SET butler_task_finalized_at=?2, updated_time=?2, butler_task_summary='用户已停止此历史任务'
             WHERE id=?1 AND conversation_kind='butler_task' AND butler_task_status='cancelled' AND butler_task_finalized_at IS NULL
               AND NOT EXISTS(SELECT 1 FROM butler_task_definition WHERE task_conversation_id=?1)
               AND NOT EXISTS(SELECT 1 FROM butler_task_result WHERE task_conversation_id=?1)",
            params![task, Utc::now()],
        )? > 0))
    }

    #[instrument(level = "debug", skip(self), fields(task_conversation_id = task_conversation_id, status = status))]
    pub fn update_task_conversation_state(
        &self,
        task_conversation_id: i64,
        status: &str,
        summary: Option<&str>,
        finalized_at: Option<DateTime<Utc>>,
    ) -> Result<()> {
        self.with_serialized_write(|conn| {
            Self::update_task_conversation_state_with_conn(conn, task_conversation_id, status, summary, finalized_at)
        })
    }

    fn update_task_conversation_state_with_conn(
        conn: &Connection,
        task_conversation_id: i64,
        status: &str,
        summary: Option<&str>,
        finalized_at: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let now = Utc::now();
        conn.execute(
            "UPDATE conversation
             SET butler_task_status = ?1,
                 butler_task_summary = COALESCE(?2, butler_task_summary),
                 butler_task_finalized_at = COALESCE(?3, butler_task_finalized_at),
                 updated_time = ?4
             WHERE id = ?5",
            params![status, summary, finalized_at, now, task_conversation_id],
        )?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "scheduled_delivery_tests.rs"]
mod scheduled_delivery_tests;
