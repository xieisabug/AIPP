use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::path::PathBuf;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, Key, KeyInit, Nonce};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use chrono::Utc;
use reqwest::StatusCode;
use rusqlite::types::{Value, ValueRef};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value as JsonValue};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Mutex;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::db::get_db_path;
use crate::db::system_db::{FeatureConfig, SecureConfigEntry, SystemDatabase};

mod notifications;
mod divergence;
mod incremental;
mod butler;
pub(crate) mod butler_order;
#[cfg(test)]
mod incremental_tests;
mod persistence;
mod progress;
mod quick_assistant;
mod builtin_identity;
mod seed;
mod secrets;
mod space;
mod transfer;
pub(crate) mod webhooks;
pub(crate) mod profiles;
mod server_switch;
pub use server_switch::member;
pub use server_switch::{begin_sync_server_switch, inspect_sync_server_switch, cancel_sync_server_switch, commit_sync_server_switch};
pub(crate) mod vault;
pub(crate) mod personal_vault;
mod vault_sync;
pub(crate) mod vault_refresh;
mod provider_merge;
#[cfg(test)]
mod persistence_tests;
mod offline_recovery;
pub use offline_recovery::prepare_assistant_recovery;

const FEATURE_CODE: &str = "data_sync";
const TOKEN_SCOPE: &str = "data_sync";
const TOKEN_KEY: &str = "token";
/// Persisted feature_config key: background auto-sync on/off ("true"/"false").
const AUTO_SYNC_KEY: &str = "auto_sync";
const SECURE_MASTER_KEY_FILE: &str = "secure-config-master-key.bin";
const KEYRING_SERVICE: &str = "com.xieisabug.aipp";
const KEYRING_MASTER_KEY_USER: &str = "sync-secure-master-key";
const DEFAULT_SCOPE: &str = "default";
const CLIENT_SCHEMA_VERSION: i64 = 2;
const SYNC_INTERVAL_SECS: u64 = 30 * 60;
const DEBOUNCE_MS: u64 = 1200;
const HTTP_TIMEOUT_SECS: u64 = 30;
/// Soft per-request event cap (server allows up to 500 by default).
const PUSH_BATCH_MAX_EVENTS: usize = 100;
/// Soft serialized-body budget so normal batches stay under typical proxy/server limits.
const PUSH_BATCH_MAX_BYTES: usize = 8 * 1024 * 1024;
const OVERSIZED_PUSH_REASON: &str =
    "变更过大被服务器拒绝（HTTP 413），已跳过并记入失败项；请缩小该对象后重试";
const NOTIFY_CONNECT_TIMEOUT_SECS: u64 = 10;
/// Cooperative cancel / user stop — not a hard sync failure.
const SYNC_STOPPED_MSG: &str = "同步已停止";
/// Hard abort after cooperative cancel timed out; next run self-heals.
const SYNC_FORCED_STOP_MSG: &str =
    "同步已强制停止（协作取消超时）；下次同步会自动恢复";
/// How long stop_sync waits for in-flight run_sync_once to exit cooperatively.
const STOP_COOPERATIVE_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SyncMode {
    Local,
    SelfHosted,
}

impl Default for SyncMode {
    fn default() -> Self {
        SyncMode::Local
    }
}

impl SyncMode {
    fn from_config(value: &str) -> Self {
        match value {
            "self_hosted" | "self-hosted" => SyncMode::SelfHosted,
            _ => SyncMode::Local,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct SyncRuntimeStatus {
    connected: bool,
    running: bool,
    syncing: bool,
    /// Background auto-sync is off (mirrors persisted `auto_sync=false`).
    /// Stop cancels an in-flight round only; it does not set this flag.
    paused: bool,
    last_sync_at: Option<String>,
    last_error: Option<String>,
    /// 本轮进程内累计的"远端赢"冲突解决数，前端据此提示用户本地修改被覆盖
    conflict_resolved_count: i64,
    /// 最近一轮本地扫描中按空值处理的悬空外键次数（字段级）
    dangling_fk_count: i64,
    /// 友好中文摘要，如「有 N 条历史引用已失效，已按空值同步…」
    dangling_fk_summary: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncStatusDto {
    transfer: Option<progress::Snapshot>,
    encrypted: bool,
    member_email: Option<String>,
    mode: SyncMode,
    server_url: String,
    token_configured: bool,
    connected: bool,
    running: bool,
    syncing: bool,
    paused: bool,
    last_sync_at: Option<String>,
    last_error: Option<String>,
    pending_outbox_count: i64,
    pushing_outbox_count: i64,
    failed_outbox_count: i64,
    dead_letter_count: i64,
    dead_letter_summary: Option<String>,
    needs_reset: bool,
    conflict_resolved_count: i64,
    server_cursor: i64,
    /// 最近一轮扫描中悬空外键按空值同步的次数
    dangling_fk_count: i64,
    /// 友好中文摘要（无悬空时为 null）
    dangling_fk_summary: Option<String>,
    /// API Key 加密同步状态：not_configured / needs_passphrase / mismatch / ready
    secret_sync_state: String,
    secret_sync_message: String,
    /// 因缺少/不匹配口令而暂存、未写入本地的远端 API Key 变更数
    secret_pending_count: i64,
    /// API Key 不一致、因此未自动合并的同名供应商名称
    duplicate_provider_conflicts: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveSyncSettingsRequest {
    mode: SyncMode,
    server_url: Option<String>,
    token: Option<String>,
}

pub struct SyncState {
    progress: progress::Progress,
    switching: std::sync::atomic::AtomicBool,
    switch_session: Mutex<Option<server_switch::SwitchSession>>,
    worker_task: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    local_change: tokio::sync::Notify,
    sync_lock: Mutex<()>,
    /// Cooperative cancel for the in-flight `run_sync_once` (HTTP + between units).
    cancel: Mutex<CancellationToken>,
    /// A notification arriving during a transfer stays pending for the next round.
    wake: Arc<tokio::sync::Notify>,
    status: Mutex<SyncRuntimeStatus>,
}

impl Default for SyncState {
    fn default() -> Self {
        Self {
            progress: progress::Progress::default(),
            switching: std::sync::atomic::AtomicBool::new(false),
            switch_session: Mutex::new(None),
            worker_task: Mutex::new(None),
            local_change: tokio::sync::Notify::new(),
            sync_lock: Mutex::new(()),
            cancel: Mutex::new(CancellationToken::new()),
            wake: Arc::new(tokio::sync::Notify::new()),
            status: Mutex::new(SyncRuntimeStatus::default()),
        }
    }
}

impl SyncState {
    pub fn new() -> Self {
        Self::default()
    }
}

#[derive(Debug, Clone)]
struct SyncSettings {
    cipher: Option<space::Cipher>,
    mode: SyncMode,
    server_url: String,
    token: Option<String>,
}

#[derive(Debug, Clone)]
struct SyncTableSpec {
    db_name: &'static str,
    table: &'static str,
    object_type: &'static str,
    columns: &'static [&'static str],
    natural_key_columns: &'static [&'static str],
    /// DB UNIQUE（或种子软身份）列。apply 时按这些列 find-or-update，
    /// 并将 sync_object_map 重映射为远端 sync_id（远端获胜），避免 UNIQUE 死信。
    unique_key_columns: &'static [&'static str],
    /// 无 flag 列的固定种子 local id（如 assistant id=1），使用 official:{type}:{id}。
    seed_official_ids: &'static [i64],
    /// 官方/内置种子行的标记列（如 is_official / is_builtin）。
    /// 值为真时该行使用确定性 object_id（official:{type}:{local_id}），多端收敛不重复。
    official_column: Option<&'static str>,
    foreign_keys: &'static [ForeignKeySpec],
    where_clause: Option<&'static str>,
    order_by: &'static str,
}

/// Soft refs (deleted llm models/providers) are normal; structural parent refs warn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FkKind {
    /// Optional metadata (e.g. llm.model): NULL omit silently; not user-facing.
    Soft,
    /// Parent integrity (conversation_id, message_id, …): warn + optional cleanup.
    Structural,
}

#[derive(Debug, Clone, Copy)]
struct ForeignKeySpec {
    column: &'static str,
    object_type: &'static str,
    kind: FkKind,
}

impl ForeignKeySpec {
    fn is_soft(self) -> bool {
        matches!(self.kind, FkKind::Soft)
    }
}

#[derive(Debug, Clone)]
struct LocalObjectSnapshot {
    object_type: String,
    object_id: String,
    payload_json: String,
    payload_hash: String,
}

#[derive(Debug, Clone, Serialize)]
struct PushRequest {
    device_id: String,
    device_name: String,
    events: Vec<PushEvent>,
}

#[derive(Debug, Clone, Serialize)]
struct PushEvent {
    event_id: String,
    object_type: String,
    object_id: String,
    operation: String,
    base_version: Option<i64>,
    local_version: i64,
    payload: Option<JsonValue>,
    created_at: String,
    client_schema_version: i64,
    object_schema_version: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct PushResponse {
    accepted: Vec<AcceptedEvent>,
    conflicts: Vec<ConflictEvent>,
    rejected: Vec<RejectedEvent>,
}

#[derive(Debug, Clone, Deserialize)]
struct AcceptedEvent {
    event_id: String,
    object_type: String,
    object_id: String,
    server_version: i64,
    #[allow(dead_code)]
    server_seq: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct ConflictEvent {
    event_id: String,
    object_type: String,
    object_id: String,
    server_version: i64,
    server_payload: Option<JsonValue>,
    /// 服务端当前的操作状态：upsert / delete（v2 协议新增；旧服务端缺省按 upsert 处理）
    #[serde(default = "default_server_operation")]
    server_operation: String,
}

fn default_server_operation() -> String {
    "upsert".to_string()
}

#[derive(Debug, Clone, Deserialize)]
struct RejectedEvent {
    event_id: String,
    reason: String,
}

#[derive(Debug, Clone, Deserialize)]
struct PullResponse {
    cursor: i64,
    has_more: bool,
    changes: Vec<PullChange>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PullChange {
    #[allow(dead_code)]
    seq: i64,
    event_id: String,
    device_id: String,
    object_type: String,
    object_id: String,
    operation: String,
    version: i64,
    payload: Option<JsonValue>,
    deleted_at: Option<String>,
    #[allow(dead_code)]
    created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
struct RemoteStatus {
    #[serde(default)]
    transfer_version: u32,
    #[serde(default)]
    encrypted_generation: Option<String>,
    #[serde(default)]
    vault_protocol: u32,
    account_id: String,
    #[allow(dead_code)]
    latest_cursor: i64,
    remote_empty: bool,
    #[allow(dead_code)]
    device_registered: bool,
    #[allow(dead_code)]
    min_client_schema_version: i64,
    #[allow(dead_code)]
    max_client_schema_version: i64,
}

// Only the Vertex mode identifier is public. The key or vault reference still
// travels through llm.provider_secret and the signing document stays in the vault.
const PUBLIC_PROVIDER_CONFIG_SQL: &str = "(LOWER(name) IN ('endpoint', 'base_url', 'acp_cli_command', 'acp_working_directory', 'acp_additional_args', 'acp_claude_auth_mode')
    OR (name = 'vertex_auth' AND value IN ('oauth', 'api_key', 'service_account')))";

fn specs() -> Vec<SyncTableSpec> {
    let mut specs = vec![
        SyncTableSpec {
            db_name: "llm.db",
            table: "llm_provider",
            object_type: "llm.provider",
            columns: &["id", "name", "api_type", "description", "is_official", "is_enabled"],
            natural_key_columns: &[],
            unique_key_columns: &[],
            seed_official_ids: &[],
            official_column: Some("is_official"),
            foreign_keys: &[],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "llm.db",
            table: "llm_provider_config",
            object_type: "llm.provider_config",
            columns: &["id", "name", "llm_provider_id", "value", "append_location", "is_addition"],
            natural_key_columns: &[],
            // 每个供应商每个配置名只有一行（update_llm_provider_config 语义）。按此合并远端行，
            // 避免两端各自的 endpoint 变成两行、读取时“最后一行”盖掉本机值。
            unique_key_columns: &["llm_provider_id", "name"],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[ForeignKeySpec { column: "llm_provider_id", object_type: "llm.provider", kind: FkKind::Structural }],
            // 白名单：只以明文同步已知不含密钥的配置名。api_key 与 env 类配置（acp_env_vars /
            // acp_claude_env_vars / acp_env_* 等）走下方 llm.provider_secret 端到端加密同步；
            // 新增配置名时须评估敏感性后再加入。
            where_clause: Some(PUBLIC_PROVIDER_CONFIG_SQL),
            order_by: "id",
        },
        SyncTableSpec {
            // 同一张表里的敏感配置：value 在推送前用同步口令派生的密钥加密（服务器只见密文），
            // 拉取后解密写回本地明文。没有口令/口令不匹配的设备不推送也不覆盖本地值。
            db_name: "llm.db",
            table: "llm_provider_config",
            object_type: secrets::OBJECT_TYPE,
            columns: &["id", "name", "llm_provider_id", "value", "append_location", "is_addition"],
            natural_key_columns: &[],
            unique_key_columns: &["llm_provider_id", "name"],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[ForeignKeySpec { column: "llm_provider_id", object_type: "llm.provider", kind: FkKind::Structural }],
            where_clause: Some(secrets::SECRET_NAME_SQL),
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "llm.db",
            table: "llm_model",
            object_type: "llm.model",
            columns: &["id", "name", "llm_provider_id", "code", "description", "vision_support", "audio_support", "video_support"],
            natural_key_columns: &[],
            unique_key_columns: &["llm_provider_id", "code"],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[ForeignKeySpec { column: "llm_provider_id", object_type: "llm.provider", kind: FkKind::Structural }],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "llm.db",
            table: "llm_model_request_mode_preference",
            object_type: "llm.model_request_mode_preference",
            columns: &["id", "llm_provider_id", "model_code", "request_mode", "created_time", "updated_time"],
            natural_key_columns: &[],
            unique_key_columns: &["llm_provider_id", "model_code"],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[ForeignKeySpec { column: "llm_provider_id", object_type: "llm.provider", kind: FkKind::Structural }],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "assistant.db",
            table: "assistant",
            object_type: "assistant",
            columns: &["id", "name", "description", "assistant_type", "is_addition", "created_time", "type_revision"],
            natural_key_columns: &[],
            unique_key_columns: &[],
            seed_official_ids: &[1],
            official_column: None,
            foreign_keys: &[],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "assistant.db",
            table: "assistant_prompt",
            object_type: "assistant.prompt",
            columns: &["id", "assistant_id", "prompt", "created_time"],
            natural_key_columns: &[],
            unique_key_columns: &[],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[ForeignKeySpec { column: "assistant_id", object_type: "assistant", kind: FkKind::Structural }],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "assistant.db",
            table: "assistant_model",
            object_type: "assistant.model",
            columns: &["id", "assistant_id", "provider_id", "model_code", "alias"],
            natural_key_columns: &[],
            unique_key_columns: &["assistant_id", "provider_id", "model_code"],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[
                ForeignKeySpec { column: "assistant_id", object_type: "assistant", kind: FkKind::Structural },
                ForeignKeySpec { column: "provider_id", object_type: "llm.provider", kind: FkKind::Structural },
            ],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "assistant.db",
            table: "assistant_type_profile",
            object_type: "assistant.type_profile",
            columns: &["id", "assistant_id", "assistant_type", "provider_id", "model_code", "prompt", "settings"],
            natural_key_columns: &[],
            unique_key_columns: &["assistant_id", "assistant_type"],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[
                ForeignKeySpec { column: "assistant_id", object_type: "assistant", kind: FkKind::Structural },
                ForeignKeySpec { column: "provider_id", object_type: "llm.provider", kind: FkKind::Structural },
            ],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "assistant.db",
            table: "assistant_model_config",
            object_type: "assistant.model_config",
            columns: &["id", "assistant_id", "assistant_model_id", "name", "value", "value_type"],
            natural_key_columns: &[],
            unique_key_columns: &["assistant_id", "name"],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[
                ForeignKeySpec { column: "assistant_id", object_type: "assistant", kind: FkKind::Structural },
                ForeignKeySpec { column: "assistant_model_id", object_type: "assistant.model", kind: FkKind::Structural },
            ],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "mcp.db",
            table: "mcp_server",
            object_type: "mcp.server",
            columns: &["id", "name", "description", "transport_type", "url", "timeout", "is_long_running", "is_enabled", "is_builtin", "is_deletable", "created_time"],
            natural_key_columns: &[],
            unique_key_columns: &["name"],
            seed_official_ids: &[],
            official_column: Some("is_builtin"),
            foreign_keys: &[],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "mcp.db", table: "app_connection", object_type: vault::CONNECTION_TYPE,
            columns: &["id", "server_id", "request_id", "app_id", "definition", "label", "config", "credential_ref", "status"],
            natural_key_columns: &[], unique_key_columns: &["server_id"], seed_official_ids: &[], official_column: None,
            foreign_keys: &[ForeignKeySpec { column: "server_id", object_type: "mcp.server", kind: FkKind::Structural }],
            where_clause: None, order_by: "id",
        },
        SyncTableSpec {
            db_name: "system.db", table: "credential_vault", object_type: vault::OBJECT_TYPE,
            columns: &["id", "reference", "server_id", "value"],
            natural_key_columns: &[], unique_key_columns: &["reference"], seed_official_ids: &[], official_column: None,
            foreign_keys: &[ForeignKeySpec { column: "server_id", object_type: "mcp.server", kind: FkKind::Structural }],
            where_clause: Some("server_id > 0"), order_by: "id",
        },
        SyncTableSpec {
            // 凭据保险箱：value 是密文信封，只在同步口令就绪时推送；last_used_at 仅本机。
            db_name: "system.db", table: "vault_item", object_type: personal_vault::OBJECT_TYPE,
            columns: &["id", "uuid", "handle", "name", "description", "allowed_sites", "sync_enabled", "value", "created_at", "updated_at", "config_bindings"],
            natural_key_columns: &[], unique_key_columns: &["uuid"], seed_official_ids: &[], official_column: None,
            foreign_keys: &[], where_clause: Some("sync_enabled = 1"), order_by: "id",
        },
        SyncTableSpec {
            db_name: "mcp.db",
            table: "mcp_server_tool",
            object_type: "mcp.server_tool",
            columns: &["id", "server_id", "tool_name", "tool_description", "is_enabled", "is_auto_run", "parameters", "created_time"],
            natural_key_columns: &[],
            unique_key_columns: &["server_id", "tool_name"],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[ForeignKeySpec { column: "server_id", object_type: "mcp.server", kind: FkKind::Structural }],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "mcp.db",
            table: "mcp_server_resource",
            object_type: "mcp.server_resource",
            columns: &["id", "server_id", "resource_uri", "resource_name", "resource_type", "resource_description", "created_time"],
            natural_key_columns: &[],
            unique_key_columns: &["server_id", "resource_uri"],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[ForeignKeySpec { column: "server_id", object_type: "mcp.server", kind: FkKind::Structural }],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "mcp.db",
            table: "mcp_server_prompt",
            object_type: "mcp.server_prompt",
            columns: &["id", "server_id", "prompt_name", "prompt_description", "is_enabled", "arguments", "created_time"],
            natural_key_columns: &[],
            unique_key_columns: &["server_id", "prompt_name"],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[ForeignKeySpec { column: "server_id", object_type: "mcp.server", kind: FkKind::Structural }],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "assistant.db",
            table: "assistant_mcp_config",
            object_type: "assistant.mcp_config",
            columns: &["id", "assistant_id", "mcp_server_id", "is_enabled", "created_time"],
            natural_key_columns: &[],
            unique_key_columns: &["assistant_id", "mcp_server_id"],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[
                ForeignKeySpec { column: "assistant_id", object_type: "assistant", kind: FkKind::Structural },
                ForeignKeySpec { column: "mcp_server_id", object_type: "mcp.server", kind: FkKind::Structural },
            ],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "assistant.db",
            table: "assistant_mcp_tool_config",
            object_type: "assistant.mcp_tool_config",
            columns: &["id", "assistant_id", "mcp_tool_id", "is_enabled", "is_auto_run", "created_time"],
            natural_key_columns: &[],
            unique_key_columns: &["assistant_id", "mcp_tool_id"],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[
                ForeignKeySpec { column: "assistant_id", object_type: "assistant", kind: FkKind::Structural },
                ForeignKeySpec { column: "mcp_tool_id", object_type: "mcp.server_tool", kind: FkKind::Structural },
            ],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "conversation.db",
            table: "conversation",
            object_type: "conversation",
            columns: &["id", "name", "assistant_id", "created_time", "updated_time", "conversation_kind", "parent_butler_conversation_id", "source_task_title", "is_hidden_from_normal_chat_list", "channel_source", "butler_task_status", "butler_task_summary", "butler_task_finalized_at", "assistant_type_revision", "recovered_contact", "reset_from_uuid"],
            natural_key_columns: &[],
            unique_key_columns: &[],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[
                // Historical assistant metadata is optional; the conversation
                // itself must remain available when that assistant is gone.
                ForeignKeySpec { column: "assistant_id", object_type: "assistant", kind: FkKind::Soft },
                ForeignKeySpec { column: "parent_butler_conversation_id", object_type: "conversation", kind: FkKind::Soft },
            ],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "conversation.db",
            table: "message",
            object_type: "conversation.message",
            columns: &["id", "conversation_id", "message_type", "content", "llm_model_id", "created_time", "token_count", "input_token_count", "output_token_count", "parent_id", "start_time", "finish_time", "llm_model_name", "generation_group_id", "parent_group_id", "tool_calls_json", "metadata_json", "first_token_time", "ttft_ms"],
            natural_key_columns: &[],
            unique_key_columns: &[],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[
                ForeignKeySpec { column: "conversation_id", object_type: "conversation", kind: FkKind::Structural },
                // Parent message is optional historical lineage. A missing
                // parent must not block an otherwise valid message.
                ForeignKeySpec { column: "parent_id", object_type: "conversation.message", kind: FkKind::Soft },
                ForeignKeySpec { column: "llm_model_id", object_type: "llm.model", kind: FkKind::Soft },
            ],
            where_clause: Some("(message_type != 'response' OR finish_time IS NOT NULL)"),
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "conversation.db",
            table: "message_attachment",
            object_type: "conversation.message_attachment",
            columns: &["id", "message_id", "attachment_type", "attachment_url", "attachment_hash", "attachment_content", "use_vector", "token_count", "group_file_order"],
            natural_key_columns: &[],
            unique_key_columns: &[],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[ForeignKeySpec { column: "message_id", object_type: "conversation.message", kind: FkKind::Structural }],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "conversation.db",
            table: "conversation_summary",
            object_type: "conversation.summary",
            columns: &["id", "conversation_id", "summary", "user_intent", "key_outcomes", "created_time"],
            natural_key_columns: &[],
            unique_key_columns: &[],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[ForeignKeySpec { column: "conversation_id", object_type: "conversation", kind: FkKind::Structural }],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "conversation.db",
            table: "conversation_todo",
            object_type: "conversation.todo",
            columns: &["id", "conversation_id", "content", "status", "active_form", "sort_order", "created_time", "updated_time"],
            natural_key_columns: &[],
            unique_key_columns: &[],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[ForeignKeySpec { column: "conversation_id", object_type: "conversation", kind: FkKind::Structural }],
            where_clause: None,
            order_by: "id",
        },
        SyncTableSpec {
            db_name: "system.db",
            table: "feature_config",
            object_type: "system.feature_config",
            columns: &["id", "feature_code", "key", "value", "data_type", "description"],
            natural_key_columns: &["feature_code", "key"],
            unique_key_columns: &[],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[],
            where_clause: Some("feature_code NOT IN ('data_sync','butler_proactive')"),
            order_by: "feature_code, key",
        },
        SyncTableSpec {
            db_name: "artifacts.db",
            table: "artifacts_collection",
            object_type: "artifacts.collection",
            columns: &["id", "name", "icon", "description", "artifact_type", "code", "tags", "created_time", "last_used_time", "use_count", "db_id", "assistant_id"],
            natural_key_columns: &[],
            unique_key_columns: &[],
            seed_official_ids: &[],
            official_column: None,
            // Collected artifacts survive deletion of their originating assistant.
            foreign_keys: &[ForeignKeySpec { column: "assistant_id", object_type: "assistant", kind: FkKind::Soft }],
            where_clause: None,
            order_by: "id",
        },
    ];
    specs.extend(butler::specs());
    specs
}

pub fn start_worker_from_config(app_handle: AppHandle) {
    tauri::async_runtime::spawn(async move {
        if let Err(err) = ensure_sync_db(&app_handle) {
            warn!(error = %err, "Failed to initialize sync metadata database");
            return;
        }
        if matches!(load_settings_metadata(&app_handle).map(|s| s.mode), Ok(SyncMode::SelfHosted)) {
            apply_persisted_auto_sync_to_runtime(&app_handle).await;
            start_worker(app_handle.clone()).await;
        }
        notifications::run(app_handle).await;
    });
}

pub fn schedule_sync_after_local_change(app_handle: &AppHandle) {
    // Producers never cancel a running transfer. Coalesce edits in the same worker as SSE.
    if let Some(state) = app_handle.try_state::<SyncState>() {
        state.local_change.notify_one();
    }
}

pub fn flush_before_exit(app_handle: &AppHandle) -> tauri::async_runtime::JoinHandle<()> {
    let app = app_handle.clone();
    tauri::async_runtime::spawn(async move {
        // Respect user pause: do not flush on exit when sync was stopped.
        if let Some(state) = app.try_state::<SyncState>() {
            if state.status.lock().await.paused {
                return;
            }
        }
        if matches!(load_settings_metadata(&app).map(|s| s.mode), Ok(SyncMode::SelfHosted)) {
            run_sync_once(&app).await;
        }
    })
}

#[tauri::command]
pub async fn get_sync_status(app_handle: AppHandle) -> Result<SyncStatusDto, String> {
    sync_status(&app_handle).await
}

/// Recheck the authoritative worker state after the UI finishes its installation probes.
pub(crate) async fn onboarding_sync_keys_pending(app: &AppHandle) -> Result<bool, String> {
    let status = sync_status(app).await?;
    if status.mode == SyncMode::Local || status.syncing {
        return Err("正在等待同步完成……".into());
    }
    if let Some(error) = status.last_error {
        return Err(error);
    }
    if status.last_sync_at.is_none() {
        return Err("正在等待同步完成……".into());
    }
    Ok(status.secret_pending_count > 0
        || matches!(status.secret_sync_state.as_str(), "needs_passphrase" | "mismatch"))
}

#[tauri::command]
pub async fn save_sync_settings(
    app_handle: AppHandle,
    feature_state: State<'_, crate::FeatureConfigState>,
    request: SaveSyncSettingsRequest,
) -> Result<SyncStatusDto, String> {
    let SaveSyncSettingsRequest { mode, server_url, token } = request;
    if app_handle.state::<SyncState>().switching.load(std::sync::atomic::Ordering::SeqCst) {
        return Err("请先完成或取消正在进行的同步服务器切换".into());
    }
    let server_url = server_url.unwrap_or_default().trim().trim_end_matches('/').to_string();

    match mode {
        SyncMode::Local => {
            save_feature_config_value(&app_handle, &feature_state, "mode", "local").await?;
            save_feature_config_value(&app_handle, &feature_state, "server_url", &server_url).await?;
            clear_paused(&app_handle).await;
            stop_worker(&app_handle).await;
            member::forget_credentials().await;
        }
        SyncMode::SelfHosted => {
            if member::binding(&app_handle)?.is_some() {
                return Err("请在加密空间中重新登录或连接，不能直接替换身份".into());
            }
            if server_url.is_empty() {
                return Err("自建同步模式需要填写服务器地址".to_string());
            }
            let parsed = reqwest::Url::parse(&server_url)
                .map_err(|_| "服务器地址必须是有效的 http(s) URL".to_string())?;
            if parsed.scheme() != "http" && parsed.scheme() != "https" {
                return Err("服务器地址必须使用 http 或 https".to_string());
            }
            let previous = load_settings(&app_handle)?;
            let token = token.unwrap_or_default().trim().to_string();
            let existing = previous.token.clone();
            if token.is_empty() && existing.is_none() {
                return Err("自建同步模式需要填写访问 token（填写后点保存，或点「立即同步」会自动保存）".to_string());
            }
            // 服务器地址或账号 token 变更：若本地已有同步状态（cursor/shadow/map），
            // 不能静默沿用；禁止通过清空身份元数据把两份历史直接合并。
            let url_changed = previous.server_url != server_url;
            let token_changed = !token.is_empty() && existing.as_deref() != Some(token.as_str());
            if !token.is_empty() {
                save_sync_token(&app_handle, &token)?;
            }
            save_feature_config_value(&app_handle, &feature_state, "mode", "self_hosted").await?;
            save_feature_config_value(&app_handle, &feature_state, "server_url", &server_url).await?;
            let reset_required = (url_changed || token_changed) && {
                ensure_sync_db(&app_handle)?;
                let conn = open_sync_db(&app_handle)?;
                has_sync_state(&conn)?
            };
            if reset_required {
                let conn = open_sync_db(&app_handle)?;
                set_sync_meta(&conn, META_NEEDS_RESET, "1")?;
                warn!("Sync server/account changed with existing local state; a separate data directory is required");
            }
            notifications::subscriptions_changed();
            // Respect persisted auto_sync (default on). Saving config does not force-enable.
            apply_persisted_auto_sync_to_runtime(&app_handle).await;
            if load_auto_sync_enabled(&app_handle) {
                start_worker(app_handle.clone()).await;
                if !reset_required {
                    run_sync_once(&app_handle).await;
                }
            }
        }
    }

    let _ = app_handle.emit("feature_config_changed", ());
    sync_status(&app_handle).await
}

#[tauri::command]
pub async fn trigger_sync_now(app_handle: AppHandle) -> Result<SyncStatusDto, String> {
    // User explicitly requested a sync: allow retrying a previously denied/locked OS keychain once.
    vault::clear_blocked();
    member::retry_blocked();
    let settings = load_settings(&app_handle)?;
    if settings.mode != SyncMode::SelfHosted {
        return Err("当前是本地模式，未启用自建同步".to_string());
    }
    if settings.token.as_deref().unwrap_or_default().trim().is_empty() {
        return Err("缺少同步 token：请填写访问 token 后点「立即同步」（会自动保存），或先保存配置再同步".to_string());
    }
    // One click drains the failed queue too: reset failed → pending (same as
    // retry_failed_sync_outbox) then run a sync round. Otherwise Sync Now looks
    // idle when pending=0 while stale failed rows still hold HTTP 413 etc.
    let _ = reset_failed_events(&app_handle)?;
    // Sync Now does NOT re-enable auto-sync. When auto is off, run one manual round.
    apply_persisted_auto_sync_to_runtime(&app_handle).await;
    if load_auto_sync_enabled(&app_handle) {
        start_worker(app_handle.clone()).await;
        run_sync_once(&app_handle).await;
    } else {
        run_sync_once_manual(&app_handle).await;
    }
    sync_status(&app_handle).await
}

/// Cancel the in-flight sync round only. Does not turn off auto-sync / set paused.
/// UI shows Stop only while a manual Sync Now is running with auto-sync off.
#[tauri::command]
pub async fn stop_sync(app_handle: AppHandle) -> Result<SyncStatusDto, String> {
    let settings = load_settings_metadata(&app_handle)?;
    if settings.mode != SyncMode::SelfHosted {
        return Err("当前是本地模式，没有可停止的同步".to_string());
    }
    let Some(state) = app_handle.try_state::<SyncState>() else {
        return sync_status(&app_handle).await;
    };
    let was_syncing = state.status.lock().await.syncing;
    if !was_syncing {
        return sync_status(&app_handle).await;
    }
    request_cancel(&app_handle).await;
    // Give in-flight run_sync_once a short window to exit cooperatively
    // (HTTP select! + between-stage checks) before a hard abort.
    let cleared = wait_until_not_syncing(&app_handle, STOP_COOPERATIVE_TIMEOUT).await;
    if !cleared {
        // Hard abort stuck round; restart background worker if auto-sync is still on.
        abort_background_tasks(&app_handle).await;
        {
            let mut runtime = state.status.lock().await;
            runtime.syncing = false;
            runtime.connected = false;
            runtime.last_error = Some(SYNC_FORCED_STOP_MSG.to_string());
            if runtime.paused {
                runtime.running = false;
            }
        }
        replace_cancel_token(&app_handle).await;
        if load_auto_sync_enabled(&app_handle) {
            start_worker(app_handle.clone()).await;
        }
    } else {
        // Cooperative path: run_sync_once already set last_error / cleared syncing.
        replace_cancel_token(&app_handle).await;
    }
    emit_status_changed(&app_handle).await;
    sync_status(&app_handle).await
}

/// Persist and apply background auto-sync on/off.
/// Off → pause worker (same gate as runtime `paused`); On → clear paused + start worker.
#[tauri::command]
pub async fn set_auto_sync(
    app_handle: AppHandle,
    feature_state: State<'_, crate::FeatureConfigState>,
    enabled: bool,
) -> Result<SyncStatusDto, String> {
    let settings = load_settings_metadata(&app_handle)?;
    if settings.mode != SyncMode::SelfHosted {
        return Err("当前是本地模式，无法切换自动同步".to_string());
    }
    persist_auto_sync_enabled(&app_handle, &feature_state, enabled).await?;
    if enabled {
        vault::clear_blocked();
        member::retry_blocked();
        clear_paused(&app_handle).await;
        start_worker(app_handle.clone()).await;
        run_sync_once(&app_handle).await;
    } else {
        // Persist-pause: stop background worker; in-flight round is cancelled.
        if let Some(state) = app_handle.try_state::<SyncState>() {
            let mut runtime = state.status.lock().await;
            runtime.paused = true;
        }
        request_cancel(&app_handle).await;
        let _ = wait_until_not_syncing(&app_handle, STOP_COOPERATIVE_TIMEOUT).await;
        abort_background_tasks(&app_handle).await;
        if let Some(state) = app_handle.try_state::<SyncState>() {
            let mut runtime = state.status.lock().await;
            runtime.running = false;
            runtime.connected = false;
            runtime.syncing = false;
            runtime.paused = true;
        }
        replace_cancel_token(&app_handle).await;
        emit_status_changed(&app_handle).await;
    }
    sync_status(&app_handle).await
}

#[tauri::command]
pub async fn retry_failed_sync_outbox(app_handle: AppHandle) -> Result<SyncStatusDto, String> {
    vault::clear_blocked();
    member::retry_blocked();
    let settings = load_settings(&app_handle)?;
    if settings.mode != SyncMode::SelfHosted {
        return Err("当前是本地模式，未启用自建同步".to_string());
    }
    if settings.token.as_deref().unwrap_or_default().trim().is_empty() {
        return Err("缺少同步 token：请填写访问 token 并保存后再重试失败项".to_string());
    }

    let retried = reset_failed_events(&app_handle)?;
    if retried > 0 {
        emit_status_changed(&app_handle).await;
        apply_persisted_auto_sync_to_runtime(&app_handle).await;
        if load_auto_sync_enabled(&app_handle) {
            start_worker(app_handle.clone()).await;
            run_sync_once(&app_handle).await;
        } else {
            run_sync_once_manual(&app_handle).await;
        }
    }
    sync_status(&app_handle).await
}

#[tauri::command]
pub async fn retry_sync_dead_letters(app_handle: AppHandle) -> Result<SyncStatusDto, String> {
    let settings = load_settings_metadata(&app_handle)?;
    if settings.mode != SyncMode::SelfHosted {
        return Err("当前是本地模式，未启用自建同步".to_string());
    }
    ensure_sync_db(&app_handle)?;
    let device_id = {
        let conn = open_sync_db(&app_handle)?;
        ensure_device_id(&conn)?
    };
    replay_dead_letters(&app_handle, &device_id).await?;
    emit_status_changed(&app_handle).await;
    sync_status(&app_handle).await
}

#[tauri::command]
pub async fn reset_sync_state(app_handle: AppHandle) -> Result<SyncStatusDto, String> {
    if app_handle.state::<SyncState>().switching.load(std::sync::atomic::Ordering::SeqCst) {
        return Err("请先完成或取消正在进行的同步服务器切换".into());
    }
    let settings = load_settings_metadata(&app_handle)?;
    if settings.mode != SyncMode::SelfHosted {
        return Err("当前是本地模式，未启用自建同步".to_string());
    }
    ensure_sync_db(&app_handle)?;
    {
        // Serialize with scans/pulls; otherwise a reset can discard a cursor
        // while the worker is still applying the page that owns it.
        let state = app_handle.state::<SyncState>();
        let _guard = state.sync_lock.lock().await;
        let conn = open_sync_db(&app_handle)?;
        if needs_reset(&conn)? {
            // Identity/version state is scoped to the original server/account.
            // A blind reset cannot safely merge two already populated histories.
            return Err("同步服务器或账号已变更：请先备份，再使用独立数据目录连接；不能通过重置把现有历史自动合并到新服务器".to_string());
        }
        clear_sync_state(&conn)?;
    }
    emit_status_changed(&app_handle).await;
    // 重置完成后立即重新全量同步（bootstrap）；不强制打开自动同步
    apply_persisted_auto_sync_to_runtime(&app_handle).await;
    if load_auto_sync_enabled(&app_handle) {
        start_worker(app_handle.clone()).await;
        run_sync_once(&app_handle).await;
    } else {
        run_sync_once_manual(&app_handle).await;
    }
    sync_status(&app_handle).await
}

/// 用户确认后：把本地悬空外键列置为 NULL（不自动改库）。
/// 返回更新后的同步状态；成功后会调度一次后台同步。
#[tauri::command]
pub async fn cleanup_dangling_foreign_keys(app_handle: AppHandle) -> Result<SyncStatusDto, String> {
    let report = null_out_dangling_local_fks(&app_handle)?;
    if let Some(state) = app_handle.try_state::<SyncState>() {
        let mut runtime = state.status.lock().await;
        let cleaned = report.cleaned_count();
        if cleaned > 0 {
            runtime.dangling_fk_count = 0;
            runtime.dangling_fk_summary = Some(format!(
                "已清理 {} 条失效本地引用{}",
                cleaned,
                format_dangling_kinds_suffix(&report.by_kind)
            ));
        } else {
            runtime.dangling_fk_count = 0;
            runtime.dangling_fk_summary = Some("未发现需要清理的失效引用".to_string());
        }
    }
    emit_status_changed(&app_handle).await;
    if report.cleaned_count() > 0 {
        schedule_sync_after_local_change(&app_handle);
    }
    sync_status(&app_handle).await
}

async fn start_worker(app_handle: AppHandle) {
    let state = app_handle.state::<SyncState>();
    if state.status.lock().await.paused {
        return;
    }
    let mut task = state.worker_task.lock().await;
    if task.is_some() {
        return;
    }

    let app = app_handle.clone();
    let wake = state.wake.clone();
    *task = Some(tauri::async_runtime::spawn(async move {
        loop {
            if !matches!(load_settings_metadata(&app).map(|s| s.mode), Ok(SyncMode::SelfHosted)) {
                break;
            }
            if let Some(state) = app.try_state::<SyncState>() {
                if state.status.lock().await.paused {
                    break;
                }
            }
            let state = app.state::<SyncState>();
            run_sync_once(&app).await;
            if let Some(state) = app.try_state::<SyncState>() {
                if state.status.lock().await.paused {
                    break;
                }
            }
            let failed = state.status.lock().await.last_error.is_some();
            let delay = if failed { 60 } else { SYNC_INTERVAL_SECS };
            tokio::select! {
                _ = wake.notified() => {}
                _ = state.local_change.notified() => {
                    // Batch a burst but do not starve sync during continuous editing.
                    let deadline = tokio::time::sleep(Duration::from_secs(10));
                    tokio::pin!(deadline);
                    loop {
                        tokio::select! {
                            _ = state.local_change.notified() => {}
                            _ = tokio::time::sleep(Duration::from_millis(DEBOUNCE_MS)) => break,
                            _ = &mut deadline => break,
                            _ = wake.notified() => break,
                        }
                    }
                }
                _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
            }
        }
    }));
    drop(task);
    notifications::subscriptions_changed();

    let mut runtime = state.status.lock().await;
    runtime.running = true;
    drop(runtime);
    emit_status_changed(&app_handle).await;
}

async fn abort_background_tasks(app_handle: &AppHandle) {
    if let Some(state) = app_handle.try_state::<SyncState>() {
        if let Some(task) = state.worker_task.lock().await.take() {
            task.abort();
        }
        notifications::subscriptions_changed();
    }
}

/// Poll until `syncing` clears or `timeout` elapses. Returns true if cleared.
async fn wait_until_not_syncing(app_handle: &AppHandle, timeout: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let syncing = match app_handle.try_state::<SyncState>() {
            Some(state) => state.status.lock().await.syncing,
            None => false,
        };
        if !syncing {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn stop_worker(app_handle: &AppHandle) {
    request_cancel(app_handle).await;
    abort_background_tasks(app_handle).await;
    if let Some(state) = app_handle.try_state::<SyncState>() {
        let mut runtime = state.status.lock().await;
        runtime.running = false;
        runtime.connected = false;
        runtime.syncing = false;
        runtime.last_error = None;
    }
    replace_cancel_token(app_handle).await;
    emit_status_changed(app_handle).await;
}

async fn clear_paused(app_handle: &AppHandle) {
    if let Some(state) = app_handle.try_state::<SyncState>() {
        let mut runtime = state.status.lock().await;
        runtime.paused = false;
        if matches!(
            runtime.last_error.as_deref(),
            Some(SYNC_STOPPED_MSG) | Some(SYNC_FORCED_STOP_MSG)
        ) {
            runtime.last_error = None;
        }
    }
}

async fn current_cancel_token(app_handle: &AppHandle) -> CancellationToken {
    if let Some(state) = app_handle.try_state::<SyncState>() {
        state.cancel.lock().await.clone()
    } else {
        CancellationToken::new()
    }
}

async fn request_cancel(app_handle: &AppHandle) {
    if let Some(state) = app_handle.try_state::<SyncState>() {
        state.cancel.lock().await.cancel();
    }
}

async fn replace_cancel_token(app_handle: &AppHandle) {
    if let Some(state) = app_handle.try_state::<SyncState>() {
        *state.cancel.lock().await = CancellationToken::new();
    }
}

fn ensure_not_cancelled(cancel: &CancellationToken) -> Result<(), String> {
    if cancel.is_cancelled() {
        Err(SYNC_STOPPED_MSG.to_string())
    } else {
        Ok(())
    }
}

fn is_sync_stopped_error(err: &str) -> bool {
    err == SYNC_STOPPED_MSG
}

fn sync_http_error(error: reqwest::Error) -> String {
    use std::error::Error;

    // A configured base URL can contain credentials, a private path or a query.
    let origin = error.url().map(|url| url.origin().ascii_serialization());
    let error = error.without_url();
    let summary = match origin {
        Some(origin) => format!("{error} ({origin})"),
        None => error.to_string(),
    };
    let mut details = vec![summary];
    let mut source = error.source();
    if source.is_none() {
        details.push("网络库未提供更底层的原因".to_string());
    }
    while let Some(cause) = source {
        // Serde's Display can quote the actual value from the sync response.
        if let Some(json) = cause.downcast_ref::<serde_json::Error>() {
            details.push(format!(
                "JSON {:?} 错误（第 {} 行，第 {} 列）",
                json.classify(), json.line(), json.column()
            ));
            break;
        }
        let message = cause.to_string();
        if details.last() != Some(&message) {
            details.push(message);
        }
        source = cause.source();
    }
    details.join(" → ")
}

fn sync_stage_error(stage: &str, error: String) -> String {
    if is_sync_stopped_error(&error) {
        return error;
    }
    format!("{stage}: {error}")
}

async fn await_or_cancel<T, F>(cancel: &CancellationToken, fut: F) -> Result<T, String>
where
    F: std::future::Future<Output = reqwest::Result<T>>,
{
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(SYNC_STOPPED_MSG.to_string()),
        result = fut => result.map_err(sync_http_error),
    }
}

async fn run_sync_once(app_handle: &AppHandle) {
    run_sync_once_with_options(app_handle, false).await;
}

/// One-shot sync that ignores the auto-sync paused gate (manual Sync Now while auto is off).
async fn run_sync_once_manual(app_handle: &AppHandle) {
    run_sync_once_with_options(app_handle, true).await;
}

async fn run_sync_once_with_options(app_handle: &AppHandle, allow_when_paused: bool) {
    let Some(state) = app_handle.try_state::<SyncState>() else {
        return;
    };
    if state.status.lock().await.paused && !allow_when_paused {
        return;
    }
    let _guard = state.sync_lock.lock().await;
    // Re-check after acquiring the lock: auto-off / stop may have happened while waiting.
    if state.switching.load(std::sync::atomic::Ordering::SeqCst) { return; }
    if state.status.lock().await.paused && !allow_when_paused {
        return;
    }
    {
        let mut runtime = state.status.lock().await;
        runtime.running = matches!(load_settings_metadata(app_handle).map(|s| s.mode), Ok(SyncMode::SelfHosted));
        runtime.syncing = true;
        runtime.last_error = None;
    }
    progress::begin(app_handle, progress::Phase::Preparing, 0, None);
    emit_status_changed(app_handle).await;

    let cancel = current_cancel_token(app_handle).await;
    let result = run_sync_once_inner(app_handle, &cancel).await;
    state.progress.clear();
    let mut runtime = state.status.lock().await;
    match result {
        Ok(()) => {
            runtime.connected = true;
            runtime.last_error = None;
            let synced_at = now_string();
            runtime.last_sync_at = Some(synced_at.clone());
            let _ = set_device_last_sync_at(app_handle, &synced_at);
        }
        Err(err) if is_sync_stopped_error(&err) => {
            // Cooperative stop: honest status, not a hard failure toast-worthy error.
            runtime.connected = false;
            runtime.last_error = Some(SYNC_STOPPED_MSG.to_string());
            debug!("AIPP self-hosted sync stopped by user");
        }
        Err(err) => {
            runtime.connected = false;
            runtime.last_error = Some(err.clone());
            warn!(error = %err, "AIPP self-hosted sync failed");
        }
    }
    runtime.running = matches!(load_settings_metadata(app_handle).map(|s| s.mode), Ok(SyncMode::SelfHosted))
        && !runtime.paused;
    runtime.syncing = false;
    drop(runtime);
    emit_status_changed(app_handle).await;
}

async fn run_sync_once_inner(
    app_handle: &AppHandle,
    cancel: &CancellationToken,
) -> Result<(), String> {
    ensure_not_cancelled(cancel)?;
    ensure_sync_db(app_handle)?;
    let mut settings = load_settings(app_handle)?;
    if settings.mode != SyncMode::SelfHosted {
        return Ok(());
    }
    recover_pending_business_applies(app_handle)?;
    let profile = member::refresh_session(app_handle, &mut settings).await?;
    let token = settings
        .token
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "缺少同步 token，请先保存自建同步配置".to_string())?;
    let device_id = {
        let conn = open_sync_db(app_handle)?;
        let device_id = ensure_device_id(&conn)?;
        if needs_reset(&conn)? {
            return Err(
                "检测到同步服务器或账号变更，已停止同步；请先备份，再使用独立数据目录连接，避免混用两个账号的历史".to_string()
            );
        }
        device_id
    };
    let device_name = device_name();
    ensure_not_cancelled(cancel)?;
    let remote_status =
        fetch_remote_status(&settings.server_url, token, &device_id, cancel).await?;
    if remote_status.encrypted_generation.as_ref() != profile.as_ref().map(|binding| &binding.generation) {
        return Err("加密空间发生变化，请重新登录并核对密钥。已暂停上传。".into());
    }
    ensure_not_cancelled(cancel)?;
    if let Some(profile) = profile {
        let mut cipher = profile.cipher()?;
        cipher.transfers = remote_status.transfer_version >= 1;
        settings.cipher = Some(cipher);
    }
    ensure_not_cancelled(cancel)?;
    reset_pushing_events(app_handle)?;
    let migration_app = app_handle.clone();
    let migration = tokio::task::spawn_blocking(move || crate::mcp::apps::credentials::migrate_all(&migration_app))
        .await.map_err(|e| format!("迁移旧连接凭据任务失败: {e}")).and_then(|result| result);
    if let Err(error) = migration {
        // A locked OS store defers credential migration, not ordinary sync.
        // The scan repeats migration and skips all encrypted rows on failure.
        warn!(%error, "Vault credential migration deferred; ordinary sync continues");
    }
    if remote_status.vault_protocol < 1 {
        let system = SystemDatabase::new(app_handle).map_err(|e| e.to_string())?;
        vault::init(&system.conn)?;
        let has_vault: bool = system.conn.query_row("SELECT EXISTS(SELECT 1 FROM credential_vault)", [], |r|r.get(0)).map_err(|e|e.to_string())?;
        if has_vault { return Err("同步服务器尚不支持凭据 Vault 协议，请升级 Sync Server 后重试".into()); }
    }
    ensure_not_cancelled(cancel)?;
    ensure_remote_history_is_compatible(&open_sync_db(app_handle)?, remote_status.latest_cursor)?;

    let local_empty = is_local_sync_scope_empty(app_handle)?;
    {
        let conn = open_sync_db(app_handle)?;
        bind_remote_account(&conn, &settings.server_url, &remote_status.account_id, remote_status.remote_empty)?;
    }
    if get_sync_meta(&open_sync_db(app_handle)?, "allow_initial_merge")?.as_deref() != Some("1")
        && ensure_initial_sync_is_safe(&open_sync_db(app_handle)?, remote_status.remote_empty, local_empty).is_err() {
        // Recover only durable first-upload attempts, before scanning new edits.
        let conn = open_sync_db(app_handle)?;
        ensure_bootstrap_origin(&conn, &settings.server_url, &remote_status.account_id)?;
        drop(conn);
        loop {
            let events = load_outbox_from_db(&open_sync_db(app_handle)?, PUSH_BATCH_MAX_EVENTS as i64, true)?;
            if events.is_empty() { break; }
            let mut queue = build_push_batch_queue(&events, PUSH_BATCH_MAX_EVENTS, PUSH_BATCH_MAX_BYTES);
            while let Some(batch) = queue.pop_front() {
                match push_event_batch_once(app_handle, &settings, token, &device_id, &device_name, &batch, cancel).await? {
                    PushBatchOutcome::Split => requeue_split_batch_front(&mut queue, batch),
                    _ => (),
                }
            }
        }
        ensure_initial_sync_is_safe(&open_sync_db(app_handle)?, remote_status.remote_empty, local_empty)?;
    }
    if settings.cipher.is_none() {
        // Only legacy spaces can have pre-protocol history needing server type filters.
        butler::migrate_appearances(app_handle, &settings, token, &device_id, cancel).await?;
        butler::backfill(app_handle, &settings, token, &device_id, cancel).await?;
    }
    if get_sync_meta(&open_sync_db(app_handle)?, "new_target_pull_pending")?.as_deref() == Some("1") {
        // Capture local edits first, then learn target identities/keys before pushing.
        // The flag survives interruption; old-target receipts are never reused.
        scan_local_changes(app_handle)?;
        pull_remote(app_handle, &settings, token, &device_id, cancel).await?;
        replay_secret_pending(app_handle).await?;
        set_sync_meta(&open_sync_db(app_handle)?, "new_target_pull_pending", "0")?;
    }
    if remote_status.remote_empty && !local_empty {
        let (queued, dangling) = scan_local_changes(app_handle)?;
        store_dangling_fk_report(app_handle, &dangling).await;
        if queued > 0 || dangling.total_hits > 0 {
            emit_status_changed(app_handle).await;
        }
        ensure_not_cancelled(cancel)?;
        push_pending(app_handle, &settings, token, &device_id, &device_name, cancel).await?;
        return Ok(());
    }

    if !remote_status.remote_empty && local_empty {
        // An empty business scope can be the result of deleting an attempted
        // first upload. Persist those tombstones before pulling its echoes.
        // A fresh device has no identities to tombstone: pull first so its
        // install seeds merge into the account's rows instead of being uploaded.
        if has_local_identities(&open_sync_db(app_handle)?)? {
            scan_local_changes(app_handle)?;
            push_pending(app_handle, &settings, token, &device_id, &device_name, cancel).await?;
        }
        pull_remote(app_handle, &settings, token, &device_id, cancel).await?;
        let assistant_db = open_data_db(&get_db_path(app_handle, "assistant.db")?)?;
        seed::drop_superseded_seeds(&open_sync_db(app_handle)?, &assistant_db)?;
        return Ok(());
    }

    // Remote secrets parked while no passphrase was set win over local values
    // that were never synced (same rule as any other conflict: remote first).
    replay_secret_pending(app_handle).await?;
    auto_merge_duplicate_providers(app_handle).await?;
    let (queued, dangling) = scan_local_changes(app_handle)?;
    store_dangling_fk_report(app_handle, &dangling).await;
    if queued > 0 || dangling.total_hits > 0 {
        emit_status_changed(app_handle).await;
    }
    ensure_not_cancelled(cancel)?;
    if let Err(error) = push_pending(app_handle, &settings, token, &device_id, &device_name, cancel).await {
        if error.contains("secret_key_epoch_mismatch") || error.contains(QUOTA_REACHED) {
            pull_remote(app_handle, &settings, token, &device_id, cancel).await
                .map_err(|pull_error| format!("{error}; 获取新密钥版本失败: {pull_error}"))?;
        }
        return Err(error);
    }
    ensure_not_cancelled(cancel)?;
    pull_remote(app_handle, &settings, token, &device_id, cancel).await?;
    replay_secret_pending(app_handle).await?;
    if auto_merge_duplicate_providers(app_handle).await? > 0 {
        // Push the moved children/references in the next round.
        schedule_sync_after_local_change(app_handle);
    }
    if remote_status.vault_protocol >= 1 {
        if let Err(error) = vault::finish_rotation(app_handle) {
            warn!(%error, "Vault key retirement deferred; ordinary sync completed");
        }
    }
    Ok(())
}

async fn fetch_remote_status(
    server_url: &str,
    token: &str,
    device_id: &str,
    cancel: &CancellationToken,
) -> Result<RemoteStatus, String> {
    ensure_not_cancelled(cancel)?;
    let url = format!("{server_url}/v1/sync/status");
    let response = await_or_cancel(
        cancel,
        sync_http_client()?
            .get(url)
            .bearer_auth(token)
            .header("X-AIPP-Device-ID", device_id)
            .send(),
    )
    .await
    .map_err(|e| sync_stage_error("连接同步服务器失败（GET /v1/sync/status）", e))?;
    if !response.status().is_success() {
        return Err(format!("同步服务器 status 返回 {}", response.status()));
    }
    await_or_cancel(cancel, response.json::<RemoteStatus>()).await
        .map_err(|e| sync_stage_error("读取同步状态响应失败", e))
}

async fn push_pending(
    app_handle: &AppHandle,
    settings: &SyncSettings,
    token: &str,
    device_id: &str,
    device_name: &str,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let mut total_conflict_resolved = 0usize;
    let result = push_pending_loop(
        app_handle,
        settings,
        token,
        device_id,
        device_name,
        &mut total_conflict_resolved,
        cancel,
    )
    .await;
    if total_conflict_resolved > 0 {
        if let Some(state) = app_handle.try_state::<SyncState>() {
            let mut runtime = state.status.lock().await;
            runtime.conflict_resolved_count += total_conflict_resolved as i64;
        }
        emit_status_changed(app_handle).await;
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn push_pending_loop(
    app_handle: &AppHandle,
    settings: &SyncSettings,
    token: &str,
    device_id: &str,
    device_name: &str,
    total_conflict_resolved: &mut usize,
    cancel: &CancellationToken,
) -> Result<(), String> {
    loop {
        ensure_not_cancelled(cancel)?;
        // Load a generous window; we slice into size-aware sub-batches below.
        let events = load_pending_outbox(app_handle, (PUSH_BATCH_MAX_EVENTS * 4) as i64)?;
        if events.is_empty() {
            return Ok(());
        }
        // FIFO work queue so earlier outbox ids stay ahead of later ones
        // (including after 413 splits). Iterative — no recursive async futures.
        let mut queue = build_push_batch_queue(&events, PUSH_BATCH_MAX_EVENTS, PUSH_BATCH_MAX_BYTES);
        while let Some(batch) = queue.pop_front() {
            ensure_not_cancelled(cancel)?;
            match push_event_batch_once(
                app_handle,
                settings,
                token,
                device_id,
                device_name,
                &batch,
                cancel,
            )
            .await?
            {
                PushBatchOutcome::Done { conflicts } => {
                    *total_conflict_resolved += conflicts;
                }
                PushBatchOutcome::Split => {
                    // Bisect oversized multi-event batch; keep ascending-id order
                    // by pushing second half then first half to the front.
                    warn!(
                        batch_len = batch.len(),
                        "Push batch rejected with HTTP 413; splitting and retrying"
                    );
                    requeue_split_batch_front(&mut queue, batch);
                }
                PushBatchOutcome::SkippedOversized => {
                    // Single event permanently failed; continue with remaining work.
                }
            }
        }
    }
}

/// Slice pending events into size-aware batches in id-ascending order (FIFO).
fn build_push_batch_queue(
    events: &[(i64, PushEvent)],
    max_events: usize,
    max_bytes: usize,
) -> VecDeque<Vec<(i64, PushEvent)>> {
    let mut queue: VecDeque<Vec<(i64, PushEvent)>> = VecDeque::new();
    let mut offset = 0usize;
    while offset < events.len() {
        let remaining = &events[offset..];
        let take = select_push_batch_len(remaining, max_events, max_bytes);
        queue.push_back(remaining[..take].to_vec());
        offset += take;
    }
    queue
}

/// After a 413 Split, put first half before second half at the front of the queue.
fn requeue_split_batch_front(
    queue: &mut VecDeque<Vec<(i64, PushEvent)>>,
    batch: Vec<(i64, PushEvent)>,
) {
    let mid = batch.len() / 2;
    let second = batch[mid..].to_vec();
    let first = batch[..mid].to_vec();
    // push_front second then first → pop_front yields first, then second.
    queue.push_front(second);
    queue.push_front(first);
}

enum PushBatchOutcome {
    Done { conflicts: usize },
    /// Multi-event batch hit 413 — caller should bisect and retry.
    Split,
    /// Single event was too large; already marked failed permanently.
    SkippedOversized,
}

fn push_timeout(wire_bytes: usize) -> Duration {
    // The normal timeout also covers sending the entire encrypted request.
    // Allow a slow uplink (16 KiB/s), while keeping connection setup bounded.
    let upload_secs = (wire_bytes / (16 * 1024)).min(3600) as u64;
    Duration::from_secs(HTTP_TIMEOUT_SECS + upload_secs)
}

/// Push one concrete batch. Does not recurse — 413 split is handled by the caller queue.
#[allow(clippy::too_many_arguments)]
async fn push_event_batch_once(
    app_handle: &AppHandle,
    settings: &SyncSettings,
    token: &str,
    device_id: &str,
    device_name: &str,
    events: &[(i64, PushEvent)],
    cancel: &CancellationToken,
) -> Result<PushBatchOutcome, String> {
    if events.is_empty() {
        return Ok(PushBatchOutcome::Done { conflicts: 0 });
    }
    ensure_not_cancelled(cancel)?;
    let enabled = settings.cipher.as_ref().is_some_and(|c| c.transfers);
    let compressed = transfer::pin(&open_sync_db(app_handle)?, events, enabled)?;
    let prepared = prepare_push_batch(app_handle, events)?;
    let events = prepared.as_slice();
    if events.is_empty() {
        return Ok(PushBatchOutcome::Done { conflicts: 0 });
    }
    let mut request = PushRequest {
        device_id: device_id.to_string(),
        device_name: device_name.to_string(),
        events: events.iter().map(|(_, event)| event.clone()).collect(),
    };
    let client = sync_http_client()?;
    let url = format!("{}/v1/sync/push", settings.server_url);
    let mut http = client.post(url).bearer_auth(token);
    let mut staged = false;
    if let Some(cipher) = &settings.cipher {
        cipher.seal_request(&mut request, &compressed)?;
        if cipher.transfers && request.events.iter().any(transfer::needs_parts) {
            if request.events.len() > 1 {
                return Ok(PushBatchOutcome::Split);
            }
            let mut link = transfer::Link::new(&settings.server_url, token, device_id, cipher.generation(), cancel);
            link.app = Some(app_handle);
            if let Err(error) = link.stage(&mut request.events[0]).await {
                if !is_sync_stopped_error(&error) {
                    mark_events_failed(app_handle, events, &error)?;
                }
                return Err(sync_stage_error("推送密文分块失败", error));
            }
            staged = true;
            progress::begin(app_handle, progress::Phase::Confirming, 0, None);
        }
        http = http.header("X-AIPP-Space", cipher.generation());
    }
    emit_status_changed(app_handle).await;
    let response = match await_or_cancel(cancel, async {
        let mut upload = http.json(&request).build()?;
        if let Some(bytes) = upload.body().and_then(reqwest::Body::as_bytes) {
            let timeout = push_timeout(bytes.len());
            if !staged {
                progress::batch(app_handle, bytes.len());
            }
            *upload.timeout_mut() = Some(timeout);
        }
        client.execute(upload).await
    })
    .await
    {
        Ok(response) => response,
        Err(err) if is_sync_stopped_error(&err) => return Err(err),
        Err(err) => {
            mark_events_failed(app_handle, events, &err)?;
            return Err(format!("推送同步变更失败: {err}"));
        }
    };
    let status = response.status();
    if status == StatusCode::PAYLOAD_TOO_LARGE || status == StatusCode::UNPROCESSABLE_ENTITY {
        if events.len() > 1 {
            return Ok(PushBatchOutcome::Split);
        }
        let (id, event) = &events[0];
        let reason = if status == StatusCode::PAYLOAD_TOO_LARGE {
            format!("{OVERSIZED_PUSH_REASON}（{}/{}）", event.object_type, event.object_id)
        } else {
            let detail = await_or_cancel(cancel, response.text()).await
                .map_err(|e| sync_stage_error("读取推送校验响应失败", e))?;
            format!("同步事件校验失败 HTTP 422（{}/{}）: {detail}", event.object_type, event.object_id)
        };
        warn!(
            event_id = %event.event_id,
            object_type = %event.object_type,
            object_id = %event.object_id,
            "Skipping oversized outbox event after HTTP 413"
        );
        mark_event_failed_permanent(app_handle, *id, &reason)?;
        emit_status_changed(app_handle).await;
        return Ok(PushBatchOutcome::SkippedOversized);
    }
    if !status.is_success() {
        mark_events_failed(app_handle, events, &format!("HTTP {status}"))?;
        return Err(format!("同步服务器 push 返回 {status}"));
    }
    let mut body = match await_or_cancel(cancel, response.json::<PushResponse>()).await {
        Ok(body) => body,
        Err(err) if is_sync_stopped_error(&err) => return Err(err),
        Err(err) => {
            let err = sync_stage_error("读取推送响应失败", err);
            mark_events_failed(app_handle, events, &err)?;
            return Err(err);
        }
    };
    if let Some(cipher) = &settings.cipher {
        cipher.restore_push(events, &mut body)?;
    }
    if let Err(error) = validate_push_response(events, &body) {
        mark_events_failed(app_handle, events, &error)?;
        return Err(error);
    }
    let accepted = body.accepted.len();
    let conflicts = handle_push_response(app_handle, events, body).await?;
    if !staged {
        progress::acknowledged(app_handle, accepted);
    }
    emit_status_changed(app_handle).await;
    Ok(PushBatchOutcome::Done { conflicts })
}

fn estimate_push_event_bytes(event: &PushEvent) -> usize {
    let payload_len = event
        .payload
        .as_ref()
        .and_then(|payload| serde_json::to_vec(payload).ok())
        .map(|bytes| bytes.len())
        .unwrap_or(0);
    // event_id / type / id / operation / versions + JSON framing overhead
    payload_len
        .saturating_add(event.event_id.len())
        .saturating_add(event.object_type.len())
        .saturating_add(event.object_id.len())
        .saturating_add(event.operation.len())
        .saturating_add(192)
}

/// How many leading events fit under both the count and soft byte budgets.
fn select_push_batch_len(
    events: &[(i64, PushEvent)],
    max_events: usize,
    max_bytes: usize,
) -> usize {
    if events.is_empty() {
        return 0;
    }
    let mut total = 256usize; // PushRequest envelope overhead
    let mut count = 0usize;
    for (_, event) in events.iter().take(max_events) {
        let next = estimate_push_event_bytes(event);
        if count > 0 && total.saturating_add(next) > max_bytes {
            break;
        }
        total = total.saturating_add(next);
        count += 1;
        // Always include at least one event even if it alone exceeds the soft budget;
        // a single oversized item is handled via 413 skip-and-continue.
        if count == 1 && next > max_bytes {
            break;
        }
    }
    count.max(1).min(events.len())
}

async fn pull_remote(
    app_handle: &AppHandle,
    settings: &SyncSettings,
    token: &str,
    device_id: &str,
    cancel: &CancellationToken,
) -> Result<(), String> {
    loop {
        ensure_not_cancelled(cancel)?;
        let cursor = get_cursor(app_handle)?;
        let url = transfer::pull_url(&settings.server_url, cursor,
            settings.cipher.as_ref().is_some_and(|c| c.transfers));
        let mut http = sync_pull_http_client()?.get(url).bearer_auth(token);
        progress::begin(app_handle, progress::Phase::Download, 0, None);
        if let Some(cipher) = &settings.cipher {
            http = http.header("X-AIPP-Space", cipher.generation());
        }
        let response = await_or_cancel(
            cancel,
            http
                .header("X-AIPP-Device-ID", device_id)
                .send(),
        )
        .await
        .map_err(|e| sync_stage_error("拉取同步变更失败", e))?;
        if response.status() == StatusCode::NO_CONTENT {
            return Ok(());
        }
        if !response.status().is_success() {
            return Err(format!("同步服务器 pull 返回 {}", response.status()));
        }
        let mut body = progress::read_page(app_handle, cancel, response).await
            .map_err(|e| sync_stage_error("读取拉取响应失败", e))?;
        if let Some(cipher) = &settings.cipher {
            if cipher.transfers {
                let mut link = transfer::Link::new(&settings.server_url, token, device_id, cipher.generation(), cancel);
                link.app = Some(app_handle);
                let mut db = open_sync_db(app_handle)?;
                link.hydrate(&mut db, &mut body.changes).await?;
            }
        }
        progress::begin(app_handle, progress::Phase::Applying, 0, None);
        if let Some(cipher) = &settings.cipher {
            cipher.restore_pull(&mut body.changes)?;
        }
        // 每页复用同一个 sync.db 连接应用所有变更
        let sync_conn = open_sync_db(app_handle)?;
        let mut applied_types = HashSet::new();
        let result = apply_pull_page(&sync_conn, &body.changes, |change| {
            apply_and_record(&sync_conn, change, &mut applied_types, || {
                apply_change(app_handle, &sync_conn, change, device_id)
            })
        });
        drop(sync_conn);
        // Notify committed changes even when a later row or cursor write fails.
        let notification = emit_sync_domain_events(app_handle, &applied_types).await;
        match (result, notification) {
            (Err(error), Err(notify)) => return Err(format!("{error}; {notify}")),
            (Err(error), _) | (_, Err(error)) => return Err(error),
            (Ok(_), Ok(())) => {}
        }
        set_cursor(app_handle, body.cursor)?;
        emit_status_changed(app_handle).await;
        if !body.has_more {
            // pull 全部完成后自愈重放一次存量死信：跨页的依赖此时已就位
            if let Err(err) = replay_dead_letters(app_handle, device_id).await {
                return Err(format!("拉取后重放同步失败项失败: {err}"));
            }
            return Ok(());
        }
    }
}

/// Collect successful applications rather than received rows (which may be deferred).
fn apply_and_record(
    conn: &Connection,
    change: &PullChange,
    applied_types: &mut HashSet<String>,
    apply: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let already_applied = remote_change_already_applied(conn, change)?;
    apply()?;
    if !already_applied {
        applied_types.insert(change.object_type.clone());
    }
    Ok(())
}

#[derive(Default, Debug, PartialEq, Eq)]
struct SyncUiDomains {
    assistant: bool,
    mcp: bool,
    llm: bool,
    conversation: bool,
    feature: bool,
    artifacts: bool,
    vault: bool,
}

impl SyncUiDomains {
    fn from_types(types: &HashSet<String>) -> Self {
        let mut domains = Self::default();
        for object_type in types {
            match object_type.as_str() {
                "assistant" => domains.assistant = true,
                "assistant.appearance" => domains.feature = true,
                "conversation" => domains.conversation = true,
                "system.feature_config" => domains.feature = true,
                "artifacts.collection" => domains.artifacts = true,
                t if t.starts_with("assistant.") => domains.assistant = true,
                t if t.starts_with("mcp.") => domains.mcp = true,
                t if t.starts_with("llm.") => domains.llm = true,
                crate::db::butler_group_reactions::SYNC_TYPE => {} // Refreshed by public message after applying the operation.
                crate::db::butler_group_reactions::ASSET_TYPE => {}
                t if t.starts_with("conversation.") => domains.conversation = true,
                t if t.starts_with("vault.") => domains.vault = true,
                _ => {}
            }
        }
        domains
    }
}

/// Update reader caches before broadcasting invalidations to every window.
async fn emit_sync_domain_events(app_handle: &AppHandle, types: &HashSet<String>) -> Result<(), String> {
    let mut domains = SyncUiDomains::from_types(types);
    if types.contains("conversation.group_app_record") || types.contains("conversation.group_app_receipt") { let _ = app_handle.emit("group_apps_changed", ()); }
    if types.contains("assistant") || types.contains("conversation") || types.contains("conversation.group_member") {
        crate::api::assistant_api::type_switch::recover_revisions(app_handle).map_err(|e|e.to_string())?;
        domains.conversation = true;
    }
    let mut errors = Vec::new();
    let emit = |event: &str, result: tauri::Result<()>| {
        result.map_err(|error| format!("同步后广播 {event} 失败: {error}"))
    };
    for (kind, event) in [("conversation.butler_memory", "butler_memory_changed"), ("conversation.butler_main", "butler_main_slot_changed")] {
        if types.contains(kind) {
            if let Err(error) = emit(event, app_handle.emit(event, ())) { errors.push(error); }
        }
    }
    if domains.feature {
        let result = async {
            let state = app_handle.state::<crate::FeatureConfigState>();
            let mut configs = state.configs.lock().await;
            let mut map = state.config_feature_map.lock().await;
            let latest = SystemDatabase::new(app_handle).and_then(|db| db.get_all_feature_config())
                .map_err(|e| format!("同步后重载功能配置缓存失败: {e}"))?;
            let mut latest_map: HashMap<String, HashMap<String, FeatureConfig>> = HashMap::new();
            for config in &latest {
                latest_map.entry(config.feature_code.clone()).or_default()
                    .insert(config.key.clone(), config.clone());
            }
            let previous_order = map.get("butler_contacts").and_then(|configs| configs.get("order"));
            let next_order = latest_map.get("butler_contacts").and_then(|configs| configs.get("order"));
            let order_changed = previous_order.map(|c| &c.value) != next_order.map(|c| &c.value);
            *configs = latest;
            *map = latest_map;
            Ok::<bool, String>(order_changed)
        }.await;
        match result {
            Ok(order_changed) => {
                if order_changed {
                    if let Err(error) = emit("assistant_order_changed", app_handle.emit("assistant_order_changed", ())) { errors.push(error); }
                }
                if let Err(error) = emit("feature_config_changed", app_handle.emit("feature_config_changed", ())) { errors.push(error); }
            }
            Err(error) => errors.push(error),
        }
    }
    if domains.assistant {
        let state = app_handle.state::<crate::NameCacheState>();
        let mut names = state.assistant_names.lock().await;
        let result = crate::db::assistant_db::AssistantDatabase::new(app_handle)
            .and_then(|db| db.get_assistants());
        match result {
            Ok(assistants) => {
                *names = assistants.into_iter().map(|a| (a.id, a.name)).collect();
                drop(names);
                if let Err(error) = emit("assistant_list_changed", app_handle.emit("assistant_list_changed", ())) { errors.push(error); }
            }
            Err(error) => errors.push(format!("同步后重载助手名称缓存失败: {error}")),
        }
    }
    if domains.mcp {
        if let Err(error) = emit("mcp_state_changed", app_handle.emit("mcp_state_changed", "sync_remote")) { errors.push(error); }
    }
    if domains.llm {
        if let Err(error) = emit("llm_provider_changed", app_handle.emit("llm_provider_changed", ())) { errors.push(error); }
    }
    if domains.vault {
        if let Err(error) = emit("vault_changed", app_handle.emit("vault_changed", "sync_remote")) { errors.push(error); }
    }
    if domains.conversation {
        app_handle.state::<crate::mcp::builtin_mcp::TodoState>().invalidate_cache();
    }
    if domains.conversation || domains.assistant {
        if let Err(error) = emit("conversation_data_changed", app_handle.emit("conversation_data_changed", ())) { errors.push(error); }
    }
    if domains.artifacts {
        if let Err(error) = emit("artifacts_collection_changed", app_handle.emit("artifacts_collection_changed", ())) { errors.push(error); }
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
}

#[cfg(test)]
mod ui_refresh_tests;

/// 判断 apply 失败是否属于"依赖对象尚未同步"类错误（可等后续变更就位后重试）。
fn is_dependency_pending_error(err: &str) -> bool {
    err.starts_with("缺少同步依赖") || err.starts_with("远端变更缺少外键引用")
}

fn sync_dependency_rank(object_type: &str, operation: &str) -> usize {
    let tables = specs();
    let rank = tables.iter().position(|s| s.object_type == object_type).unwrap_or(tables.len());
    if operation == "delete" { tables.len() * 2 - rank } else { rank }
}

/// Apply parents first, retry dependency chains until no progress. Cursor remains
/// the server sequence cursor; only application order inside a page changes.
fn apply_pull_page(
    sync: &Connection,
    changes: &[PullChange],
    mut apply: impl FnMut(&PullChange) -> Result<(), String>,
) -> Result<(), String> {
    let mut pending: Vec<_> = changes.iter().collect();
    pending.sort_by_key(|c| (sync_dependency_rank(&c.object_type, &c.operation), c.seq));
    loop {
        let before = pending.len();
        let mut deferred = Vec::new();
        for change in pending {
            match apply(change) {
                Ok(()) => {
                    sync.execute("DELETE FROM sync_dead_letter WHERE object_type = ?1 AND object_id = ?2
                        AND json_extract(change_json, '$.seq') <= ?3",
                        params![change.object_type, change.object_id, change.seq]).map_err(|e| e.to_string())?;
                }
                Err(err) if is_dependency_pending_error(&err) => deferred.push((change, err)),
                Err(err) => record_dead_letter(sync, change, &err)?,
            }
        }
        if deferred.len() == before || deferred.is_empty() {
            for (change, err) in deferred { record_dead_letter(sync, change, &err)?; }
            return Ok(());
        }
        pending = deferred.into_iter().map(|(change, _)| change).collect();
    }
}

/// 将无法应用的远端变更写入死信表；同一对象只保留最新一条。
/// 持久化失败必须阻断游标推进，避免永久丢失无法应用的变更。
fn record_dead_letter(conn: &Connection, change: &PullChange, error: &str) -> Result<(), String> {
    let result = (|| -> Result<(), String> {
        let transaction = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        let newer: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_dead_letter WHERE object_type = ?1 AND object_id = ?2
                AND json_extract(change_json, '$.seq') > ?3)",
            params![change.object_type, change.object_id, change.seq], |r| r.get(0),
        ).map_err(|e| e.to_string())?;
        if newer { return Ok(()); }
        let change_json =
            serde_json::to_string(change).map_err(|e| format!("serialize dead letter: {e}"))?;
        conn.execute(
            "DELETE FROM sync_dead_letter WHERE object_type = ?1 AND object_id = ?2",
            params![change.object_type, change.object_id],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO sync_dead_letter
             (object_type, object_id, operation, change_json, error, failed_at, retry_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)",
            params![
                change.object_type,
                change.object_id,
                change.operation,
                change_json,
                error,
                now_string(),
            ],
        )
        .map_err(|e| e.to_string())?;
        transaction.commit().map_err(|e| e.to_string())?;
        Ok(())
    })();
    result.map_err(|err| format!("无法持久化同步失败项 {}:{}；保留拉取游标以便重试: {err}", change.object_type, change.object_id))?;
    warn!(
        object_type = %change.object_type,
        object_id = %change.object_id,
        error = %error,
        "Remote change moved to sync dead letter"
    );
    Ok(())
}

/// 按序重放死信表中的变更：成功则删除，失败则更新错误信息并保留。
/// 返回（成功数，剩余数）。
async fn replay_dead_letters(app_handle: &AppHandle, device_id: &str) -> Result<(usize, usize), String> {
    ensure_sync_db(app_handle)?;
    let conn = open_sync_db(app_handle)?;
    let mut applied_types = HashSet::new();
    let result = replay_dead_letter_rows(&conn, |change| {
        apply_and_record(&conn, change, &mut applied_types, || apply_change(app_handle, &conn, change, device_id))
    });
    drop(conn);
    let notification = emit_sync_domain_events(app_handle, &applied_types).await;
    match (result, notification) {
        (Err(error), Err(notify)) => Err(format!("{error}; {notify}")),
        (Err(error), _) | (_, Err(error)) => Err(error),
        (Ok(counts), Ok(())) => Ok(counts),
    }
}

fn replay_dead_letter_rows(conn: &Connection, mut apply: impl FnMut(&PullChange) -> Result<(), String>) -> Result<(usize, usize), String> {
    let pending: Vec<(i64, String)> = {
        let mut stmt = conn
            .prepare("SELECT id, change_json FROM sync_dead_letter ORDER BY id")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?
    };
    if pending.is_empty() {
        return Ok((0, 0));
    }
    let total = pending.len();
    let mut resolved = 0usize;
    let mut retry = pending;
    loop {
      let before = resolved;
      let mut deferred = Vec::new();
      for (id, change_json) in retry {
        let change: PullChange = match serde_json::from_str(&change_json) {
            Ok(change) => change,
            Err(err) => {
                update_dead_letter_failure(conn, id, &format!("死信反序列化失败: {err}"))?;
                continue;
            }
        };
        match apply(&change) {
            Ok(()) => {
                conn.execute("DELETE FROM sync_dead_letter WHERE id = ?1", params![id])
                    .map_err(|e| e.to_string())?;
                resolved += 1;
            }
            Err(err) => {
                update_dead_letter_failure(conn, id, &err)?;
                if is_dependency_pending_error(&err) {
                    deferred.push((id, change_json));
                }
            }
        }
      }
      if deferred.is_empty() || resolved == before { break; }
      retry = deferred;
    }
    let remaining = total - resolved;
    if resolved > 0 {
        debug!(resolved, remaining, "Replayed sync dead letters");
    }
    Ok((resolved, remaining))
}

fn update_dead_letter_failure(conn: &Connection, id: i64, error: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE sync_dead_letter
         SET error = ?2, failed_at = ?3, retry_count = retry_count + 1
         WHERE id = ?1",
        params![id, error, now_string()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn sync_http_builder() -> reqwest::ClientBuilder {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("x-aipp-provider-refs", reqwest::header::HeaderValue::from_static("1"));
    reqwest::Client::builder()
        .default_headers(headers)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
}

fn sync_http_client() -> Result<reqwest::Client, String> {
    static CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        sync_http_builder()
            .timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
            .build()
            .map_err(|e| format!("初始化同步客户端失败: {}", sync_http_error(e)))
    }).clone()
}

fn sync_pull_http_client() -> Result<reqwest::Client, String> {
    // A single encrypted page can take longer than 30s even on a healthy link.
    // Bound stalled reads independently from the overall download budget.
    static CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        sync_http_builder()
            .read_timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
            .timeout(Duration::from_secs(3600))
            .build()
            .map_err(|e| format!("初始化同步拉取客户端失败: {}", sync_http_error(e)))
    }).clone()
}

fn sync_notify_http_client() -> Result<reqwest::Client, String> {
    // SSE streams outlive the normal request timeout; only bound connect.
    // Same no_proxy policy as sync_http_client — notify must reach LAN host directly.
    reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(NOTIFY_CONNECT_TIMEOUT_SECS))
        .pool_idle_timeout(Duration::from_secs(90))
        .build()
        .map_err(|e| format!("初始化同步通知客户端失败: {}", sync_http_error(e)))
}

fn parse_sse_sync_cursor(block: &str) -> Option<i64> {
    let mut event_name: Option<&str> = None;
    let mut data_line: Option<&str> = None;
    for line in block.lines() {
        if line.starts_with(':') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("event:") {
            event_name = Some(rest.trim());
        } else if let Some(rest) = line.strip_prefix("data:") {
            data_line = Some(rest.trim());
        }
    }
    if event_name != Some("sync") {
        return None;
    }
    let data = data_line?;
    let value: JsonValue = serde_json::from_str(data).ok()?;
    value.get("cursor")?.as_i64()
}

fn recover_pending_business_applies(app_handle: &AppHandle) -> Result<(), String> {
    let sync = open_sync_db(app_handle)?;
    let mut seen = HashSet::new();
    for spec in specs() {
        if seen.insert(spec.db_name) {
            let data = open_data_db(&get_db_path(app_handle, spec.db_name)?)?;
            data.execute_batch("PRAGMA synchronous=FULL").map_err(|e| e.to_string())?;
            persistence::recover(&sync, &data)?;
        }
    }
    Ok(())
}

fn scan_local_changes(app_handle: &AppHandle) -> Result<(usize, DanglingFkScanReport), String> {
    ensure_sync_db(app_handle)?;
    recover_pending_business_applies(app_handle)?;
    // 整轮扫描复用同一个 sync.db 连接，避免每行/每对象都重开连接
    let sync_conn = open_sync_db(app_handle)?;
    let assistant_db = open_data_db(&get_db_path(app_handle, "assistant.db")?)?;
    // Finish any interrupted duplicate-provider merge before reading references.
    finish_provider_merge_redirects(app_handle, &sync_conn, &assistant_db)?;
    let llm_db = open_data_db(&get_db_path(app_handle, "llm.db")?)?;
    provider_merge::dedupe_provider_configs(&sync_conn, &llm_db)?;
    drop(llm_db);
    quick_assistant::prepare(&sync_conn, &assistant_db)?;
    seed::drop_superseded_seeds(&sync_conn, &assistant_db)?;
    // Do not scan partially migrated credentials: that could enqueue deletions
    // for legacy entries that are still safely held by the OS store.
    let secret_state = secret_state_for_sync(
        crate::mcp::apps::credentials::migrate_all(app_handle)
            .and_then(|()| vault::state(app_handle)),
    );
    vault_sync::discard_obsolete_outbox(&sync_conn, secret_state.ready_key())?;
    let device_id = ensure_device_id(&sync_conn)?;
    let mut enqueued = 0;
    let mut dangling = DanglingFkScanReport::default();
    for spec in specs() {
        let secret_key = if vault_sync::encrypted_type(spec.object_type) {
            // Without a matching passphrase secrets are neither pushed nor tombstoned.
            let Some(key) = secret_state.ready_key() else { continue };
            // Just unlocked: server values must land first (replay_secret_pending).
            if secrets::server_wins_pending(&sync_conn) { continue; }
            Some(key)
        } else { None };
        let data = open_data_db(&get_db_path(app_handle, spec.db_name)?)?;
        let mut dependencies = HashMap::new();
        enqueued += incremental::scan(&data, &sync_conn, &spec, &device_id, secret_key, &mut dangling,
            |kind, id| dependency_row_exists(app_handle, kind, id, &mut dependencies),
            |object| local_row_exists_in_db(&sync_conn, &data, &spec, object))?;
    }
    log_dangling_fk_summary(&dangling);
    Ok((enqueued, dangling))
}

/// 删除检测：shadow 中已同步（非墓碑）但本轮快照里不存在的对象，
/// 确认本地行确实不存在后入队 delete 事件。
/// 同时清理"本地行已删除但 outbox 里还留着 upsert"的过期事件。
fn scan_local_deletes_in_db(
    sync_conn: &Connection, spec: &SyncTableSpec, present_ids: &HashSet<String>,
    mut exists: impl FnMut(&str) -> Result<bool, String>,
) -> Result<usize, String> {
    let candidates = find_deleted_candidates(sync_conn, spec.object_type, present_ids)?;
    let stale_upserts = find_stale_pending_upserts(sync_conn, spec.object_type, present_ids)?;
    reconcile_missing_objects(sync_conn, spec, candidates, stale_upserts, &mut exists)
}

fn reconcile_missing_objects(
    sync_conn: &Connection, spec: &SyncTableSpec, candidates: Vec<(String, i64)>,
    stale_upserts: Vec<String>, mut exists: impl FnMut(&str) -> Result<bool, String>,
) -> Result<usize, String> {
    let device_id = ensure_device_id(sync_conn)?;
    let mut enqueued = 0;
    for (object_id, base_version) in candidates {
        // 行可能只是被 where_clause 过滤出同步范围，必须确认行真的不存在
        if exists(&object_id)? {
            continue;
        }
        if enqueue_delete_event(sync_conn, spec, &object_id, base_version, &device_id)? {
            enqueued += 1;
        }
    }

    // 新增后未推送即删除：没有 shadow，但 outbox 可能残留 pending/failed upsert，
    // 不清理的话会把已删除的对象推上服务器（幽灵复活）。
    for object_id in stale_upserts {
        if exists(&object_id)? {
            continue;
        }
        let attempted: bool = sync_conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_outbox WHERE object_type=?1 AND object_id=?2 AND sent_once=1)",
            params![spec.object_type, object_id], |r| r.get(0),
        ).map_err(|e| e.to_string())?;
        if attempted {
            let version = sync_conn.query_row(
                "SELECT server_version FROM sync_shadow WHERE object_type=?1 AND object_id=?2",
                params![spec.object_type, object_id], |r| r.get(0),
            ).optional().map_err(|e| e.to_string())?.unwrap_or(0);
            if enqueue_delete_event(sync_conn, spec, &object_id, version, &device_id)? { enqueued += 1; }
        } else {
            sync_conn.execute("DELETE FROM sync_outbox WHERE object_type=?1 AND object_id=?2
                AND operation='upsert' AND sent_once=0 AND status IN ('pending','failed')",
                params![spec.object_type, object_id]).map_err(|e| e.to_string())?;
        }
    }
    Ok(enqueued)
}

/// shadow 中已同步且非墓碑、但不在 present_ids 中的对象，返回 (object_id, base_version)。
fn find_deleted_candidates(
    conn: &Connection,
    object_type: &str,
    present_ids: &HashSet<String>,
) -> Result<Vec<(String, i64)>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT object_id, server_version FROM sync_shadow
             WHERE object_type = ?1 AND deleted_at IS NULL",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![object_type], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .map_err(|e| e.to_string())?;
    let mut result = Vec::new();
    for row in rows {
        let (object_id, server_version) = row.map_err(|e| e.to_string())?;
        if !present_ids.contains(&object_id) {
            result.push((object_id, server_version));
        }
    }
    Ok(result)
}

/// outbox 中 pending/failed 的 upsert 事件里，object_id 不在 present_ids 中的条目。
fn find_stale_pending_upserts(
    conn: &Connection,
    object_type: &str,
    present_ids: &HashSet<String>,
) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT object_id FROM sync_outbox
             WHERE object_type = ?1 AND operation = 'upsert'
               AND status IN ('pending', 'pushing', 'failed')",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![object_type], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    let mut result = Vec::new();
    for row in rows {
        let object_id = row.map_err(|e| e.to_string())?;
        if !present_ids.contains(&object_id) {
            result.push(object_id);
        }
    }
    Ok(result)
}

/// 确认本地行是否仍然存在（忽略普通 where_clause 的同步范围过滤）。
/// 保险箱条目主动关闭同步是例外：保留本机行，但撤回已同步的副本。
fn local_row_exists_in_db(
    sync_conn: &Connection, conn: &Connection, spec: &SyncTableSpec, object_id: &str,
) -> Result<bool, String> {
    if spec.natural_key_columns.is_empty() {
        let Some(local_id) = find_local_id_by_object_id(sync_conn, spec.object_type, object_id)?
        else {
            return Ok(false);
        };
        if spec.object_type == personal_vault::OBJECT_TYPE && personal_vault::is_local_only(conn, local_id)? {
            return Ok(false);
        }
        let found = conn
            .query_row(
                &format!("SELECT 1 FROM {} WHERE id = ?1", spec.table),
                params![local_id],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        return Ok(found.is_some());
    }
    let Some(values) = natural_values_for_object(sync_conn, spec.object_type, object_id)? else { return Ok(false); };
    let where_clause = spec
        .natural_key_columns
        .iter()
        .map(|column| format!("{column} = ?"))
        .collect::<Vec<_>>()
        .join(" AND ");
    let found = conn
        .query_row(
            &format!("SELECT 1 FROM {} WHERE {}", spec.table, where_clause),
            params_from_iter(values.iter()),
            |_| Ok(()),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(found.is_some())
}

/// 入队 delete 事件。已有未完成的 delete 事件时去重；
/// 同对象的 pending/failed upsert 一并移除（行已删除，不应再上传）。
fn enqueue_delete_event(
    conn: &Connection,
    spec: &SyncTableSpec,
    object_id: &str,
    base_version: i64,
    device_id: &str,
) -> Result<bool, String> {
    conn.execute_batch("SAVEPOINT enqueue_local_delete").map_err(|err| err.to_string())?;
    let result = enqueue_delete_in_transaction(conn, spec, object_id, base_version, device_id);
    persistence::finish_savepoint(conn, "enqueue_local_delete", result)
}

fn enqueue_delete_in_transaction(conn: &Connection, spec: &SyncTableSpec, object_id: &str,
    base_version: i64, device_id: &str) -> Result<bool, String> {
    let mut base_version = base_version;
    if matches!(spec.object_type, "system.feature_config" | "assistant.model_config") {
        conn.execute("DELETE FROM sync_outbox WHERE object_type=?1 AND object_id=?2
            AND status='failed' AND outcome_known=1 AND last_error='provider_sync_id_required'",
            params![spec.object_type, object_id]).map_err(|e| e.to_string())?;
        let unsent_base: Option<i64> = conn.query_row("SELECT MAX(base_version) FROM sync_outbox
            WHERE object_type=?1 AND object_id=?2 AND operation='upsert' AND sent_once=0",
            params![spec.object_type, object_id], |r| r.get(0)).map_err(|e| e.to_string())?;
        base_version = base_version.max(unsent_base.unwrap_or(0));
        let parked: Option<i64> = conn.query_row("DELETE FROM sync_outbox WHERE object_type=?1 AND object_id=?2
            AND provider_conflict_version IS NOT NULL RETURNING provider_conflict_version",
            params![spec.object_type, object_id], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
        if let Some(version) = parked {
            base_version = base_version.max(version);
            conn.execute("UPDATE sync_outbox SET base_version=MAX(COALESCE(base_version,0),?3)
                WHERE object_type=?1 AND object_id=?2 AND operation='delete' AND sent_once=0",
                params![spec.object_type, object_id, base_version]).map_err(|e| e.to_string())?;
        }
    }
    if spec.object_type == personal_vault::OBJECT_TYPE {
        // Explicitly rejected uploads can no longer block a withdrawal. Also discard stale scans
        // queued after an existing delete. Unknown outcomes must keep their immutable retry.
        conn.execute("DELETE FROM sync_outbox WHERE object_type=?1 AND object_id=?2
            AND operation='upsert' AND status IN ('pending','failed')
            AND (sent_once=0 OR (status='failed' AND outcome_known=1))",
            params![spec.object_type, object_id]).map_err(|e| e.to_string())?;
    }
    let pending_delete: Option<i64> = conn
        .query_row(
            "SELECT id FROM sync_outbox
             WHERE object_type = ?1 AND object_id = ?2 AND operation = 'delete'
               AND status IN ('pending', 'pushing', 'failed')
             LIMIT 1",
            params![spec.object_type, object_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if pending_delete.is_some() {
        return Ok(false);
    }
    conn.execute(
        "DELETE FROM sync_outbox
         WHERE object_type = ?1 AND object_id = ?2 AND operation = 'upsert'
           AND status IN ('pending', 'failed') AND sent_once = 0",
        params![spec.object_type, object_id],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO sync_outbox
         (event_id, object_type, object_id, operation, payload_json, base_version, local_version, device_id, created_at, status, sent_once)
         VALUES (?1, ?2, ?3, 'delete', NULL, ?4, ?5, ?6, ?7, 'pending', 0)",
        params![
            Uuid::new_v4().to_string(),
            spec.object_type,
            object_id,
            base_version,
            Utc::now().timestamp_millis(),
            device_id,
            now_string(),
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(true)
}

fn read_local_snapshots_from_db(
    conn: &Connection,
    spec: &SyncTableSpec,
    sync_conn: &Connection,
    dangling: &mut DanglingFkScanReport,
    dependency_exists: impl FnMut(&str, i64) -> Result<bool, String>,
) -> Result<(Vec<LocalObjectSnapshot>, HashSet<String>), String> {
    read_snapshot_rows(conn, spec, sync_conn, dangling, None, |_, _| {}, dependency_exists, SnapshotPurpose::Sync)
}

enum SnapshotPurpose<'a> {
    Sync,
    Estimate { omitted_bytes: &'a mut i64 },
}

fn read_snapshot_rows(
    conn: &Connection, spec: &SyncTableSpec, sync_conn: &Connection, dangling: &mut DanglingFkScanReport,
    ids: Option<&[i64]>, mut record_refs: impl FnMut(i64, &HashMap<String, JsonValue>),
    mut dependency_exists: impl FnMut(&str, i64) -> Result<bool, String>,
    mut purpose: SnapshotPurpose<'_>,
) -> Result<(Vec<LocalObjectSnapshot>, HashSet<String>), String> {
    let columns = existing_columns(&conn, spec.table, spec.columns)?;
    if columns.is_empty() || !columns.iter().any(|c| c == "id") {
        return Ok((Vec::new(), HashSet::new()));
    }
    let mut filters: Vec<String> = spec.where_clause.map(|filter| format!("({filter})")).into_iter().collect();
    const LOCAL_ONLY_CONVERSATION_KINDS: &str = "'butler_proactive_run','butler_proactive_brief','onboarding_probe','mcp_summary','scheduled_approval'";
    if spec.object_type=="conversation" && columns.iter().any(|c|c=="conversation_kind") {
        filters.push(format!("coalesce(conversation_kind,'normal') NOT IN ({LOCAL_ONLY_CONVERSATION_KINDS})"));
    }
    if spec.object_type=="conversation.message" && columns.iter().any(|c|c=="conversation_id")
        && !existing_columns(conn,"conversation",&["conversation_kind"])?.is_empty() {
        filters.push(format!("conversation_id NOT IN (SELECT id FROM conversation WHERE conversation_kind IN ({LOCAL_ONLY_CONVERSATION_KINDS}))"));
    }
    if spec.db_name == "llm.db" && !existing_columns(conn, "onboarding_draft_provider", &["provider_id"])?.is_empty() {
        if spec.object_type == "llm.provider" {
            filters.push("id NOT IN (SELECT provider_id FROM onboarding_draft_provider)".into());
        } else if columns.iter().any(|c| c == "llm_provider_id") {
            filters.push("llm_provider_id NOT IN (SELECT provider_id FROM onboarding_draft_provider)".into());
        }
    }
    if let Some(ids) = ids {
        filters.push(format!("id IN ({})", ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")));
    }
    // The preview needs the encoded size of large text, never its value. Keep
    // the normal FK, identity and exclusion rules without copying whole chats.
    let preview = matches!(purpose, SnapshotPurpose::Estimate { .. });
    let mut projection = columns.clone();
    let mut measured = Vec::new();
    if preview {
        for (index, column) in columns.iter().enumerate() {
            if matches!((spec.object_type, column.as_str()),
                ("conversation.message", "content" | "tool_calls_json" | "metadata_json")
                | ("conversation.message_attachment", "attachment_content")
                | ("conversation.group_message", "body"))
            {
                projection[index] = format!(
                    "CASE WHEN typeof({column})='blob' THEN 2+4*((length({column})+2)/3)
                     ELSE length(CAST(json_quote({column}) AS BLOB)) END"
                );
                measured.push(index);
            }
        }
    }
    let sql = format!(
        "SELECT {} FROM {} {} ORDER BY {}",
        projection.join(", "),
        spec.table,
        if filters.is_empty() { String::new() } else { format!("WHERE {}", filters.join(" AND ")) },
        spec.order_by
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let mut snapshots = Vec::new();
    let mut present_ids = HashSet::new();
    let mut skipped_rows = 0usize;
    let mut skipped_examples = Vec::new();
    // 跨库外键（如 message.llm_model_id → llm.model）在本表扫描内缓存连接

    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let mut fields = Map::new();
        let mut local_id = None;
        let mut raw_values: HashMap<String, JsonValue> = HashMap::new();

        let mut omitted = 0_i64;
        for (index, column) in columns.iter().enumerate() {
            if measured.contains(&index) {
                // Subtract the two quotes already counted by the empty string.
                omitted += row.get::<_, i64>(index).map_err(|e| e.to_string())? - 2;
                fields.insert(column.clone(), json!(""));
                continue;
            }
            let value = json_from_value_ref(row.get_ref(index).map_err(|e| e.to_string())?);
            if column == "id" {
                local_id = value.as_i64();
            } else {
                fields.insert(column.clone(), value.clone());
            }
            raw_values.insert(column.clone(), value);
        }

        let local_id = local_id.ok_or_else(|| format!("{} row missing id", spec.table))?;
        // 不改变普通会话的同步快照，避免升级后全量重推。
        if spec.object_type == "conversation" {
            for key in ["recovered_contact", "reset_from_uuid"] {
                if fields.get(key).is_some_and(JsonValue::is_null) {
                    fields.remove(key);
                }
            }
        }
        let scoped;
        let spec = if spec.object_type == "conversation.butler_memory" {
            scoped = butler::memory_spec(spec, fields.get("scope_type").and_then(JsonValue::as_str))?;
            &scoped
        } else { spec };
        record_refs(local_id, &raw_values);
        if spec.object_type == vault::OBJECT_TYPE {
            fields.insert("vault_local_id".into(), raw_values.get("server_id").cloned().unwrap_or(JsonValue::Null));
        }
        if spec.object_type == vault::CONNECTION_TYPE {
            fields.insert("status".into(), json!(if raw_values.get("status").and_then(JsonValue::as_str) == Some("disconnected") { "disconnected" } else { "unchecked" }));
        }
        let is_official_row = spec.seed_official_ids.contains(&local_id)
            || spec
                .official_column
                .and_then(|column| raw_values.get(column))
                .and_then(JsonValue::as_i64)
                .is_some_and(|value| value != 0);
        let object_id = if spec.object_type=="conversation.proactive_item" {
            let id=raw_values.get("uuid").and_then(JsonValue::as_str).ok_or("主动事项缺少 UUID")?;
            remap_sync_object_map(sync_conn,spec.object_type,spec.table,local_id,id)?;
            id.to_owned()
        } else if !spec.natural_key_columns.is_empty() {
            let id = natural_object_id(spec, &raw_values)?;
            remember_natural_key(sync_conn, spec, &id, &raw_values)?;
            id
        } else if is_official_row && spec.object_type == "llm.provider"
            && matches!(raw_values.get("api_type").and_then(JsonValue::as_str), Some("opencode_go" | "magpie"))
        {
            let identity = match raw_values.get("api_type").and_then(JsonValue::as_str) {
                Some("magpie") => crate::api::magpie::BUILTIN_SYNC_ID,
                _ => crate::api::opencode_go::BUILTIN_SYNC_ID,
            };
            remap_sync_object_map(sync_conn, spec.object_type, spec.table, local_id, identity)?;
            identity.to_owned()
        } else if is_official_row && spec.object_type == "mcp.server" {
            match builtin_identity::server_id(sync_conn, conn, local_id) {
                Ok(identity) => identity,
                Err(reason) if builtin_identity::is_identity_error(&reason) => {
                    if let Some(identity) = find_object_id(sync_conn, spec.object_type, local_id)? {
                        present_ids.insert(identity);
                    }
                    continue;
                }
                Err(reason) => return Err(reason),
            }
        } else if is_official_row {
            // 官方/内置种子行：确定性 object_id，各设备对同一内置行生成相同标识
            if !spec.seed_official_ids.contains(&local_id) {
                // A mutable official flag is not a cross-device numeric ID.
                // Imported/previously synced rows must retain their identity;
                // using this device's rowid can collide with a different seed.
                find_object_id(sync_conn, spec.object_type, local_id)?
                    .map(Ok).unwrap_or_else(|| upsert_official_object_map(sync_conn, spec.object_type, spec.table, local_id))?
            } else {
                upsert_official_object_map(sync_conn, spec.object_type, spec.table, local_id)?
            }
        } else if let Some(child_id) =
            try_deterministic_child_object_id(sync_conn, spec, &raw_values)?
        {
            // 内置父行下的子配置（tool/resource/prompt/model…）：确定性 id，避免多端各推 UUID
            let existing = find_object_id(sync_conn, spec.object_type, local_id)?;
            let id = existing.filter(|id| valid_sync_id(id)).unwrap_or(child_id);
            remap_sync_object_map(sync_conn, spec.object_type, spec.table, local_id, &id)?;
            id
        } else {
            if spec.object_type == "conversation" {
                map_conversation_identity(conn, sync_conn, local_id)?
            } else if spec.object_type == "conversation.butler_memory" {
                map_butler_memory_identity(conn, sync_conn, local_id)?
            } else {
                ensure_object_id(sync_conn, spec.object_type, spec.table, local_id)?
            }
        };
        // 无论本行是否因外键未决而跳过，都要计入 present 集合，
        // 否则删除检测会把"暂时跳过"误判成"已删除"。
        present_ids.insert(object_id.clone());
        if butler::numeric_appearance(spec.object_type, &fields) {
            // Retain legacy rows for migration without publishing a device-local assistant ID.
            continue;
        }

        let Some(mut refs) = build_fk_refs(
            spec,
            &raw_values,
            &mut fields,
            |object_type, value| {
                // A mapping outlives deletion of its business row. Never publish
                // its old UUID as a dependency that another device cannot fetch.
                if !dependency_exists(object_type, value)? {
                    return Ok(FkLookup::Dangling);
                }
                if let Some(sync_id) = find_object_id(sync_conn, object_type, value)? {
                    return Ok(FkLookup::Resolved(sync_id));
                }
                Ok(FkLookup::Pending)
            },
            Some(dangling),
        )?
        else {
            // 外键指向的依赖行存在但尚未建立映射：本轮跳过该行，
            // 绝不把本地 rowid 作为外键值推送出去。下轮扫描会自然重试。
            skipped_rows += 1;
            if skipped_examples.len() < 3 { skipped_examples.push(local_id); }
            continue;
        };

        if let Some((_, provider_id)) = embedded_provider_value(spec.object_type, &fields) {
            let Some(provider_sync_id) = find_object_id(sync_conn, "llm.provider", provider_id)? else {
                // Never transport a device-local provider ID without its sync identity.
                skipped_rows += 1;
                if skipped_examples.len() < 3 { skipped_examples.push(local_id); }
                continue;
            };
            refs.insert("value_provider_id".into(), json!(provider_sync_id));
        }

        match &mut purpose {
            SnapshotPurpose::Sync => butler::encode_positions(conn, spec.object_type, &mut fields, &mut refs)?,
            SnapshotPurpose::Estimate { omitted_bytes } => {
                butler::preview_positions(conn, spec.object_type, &mut fields, &mut refs)?;
                **omitted_bytes += omitted;
            }
        }
        let payload = json!({ "fields": fields, "refs": refs });
        let payload_json =
            serde_json::to_string(&payload).map_err(|e| format!("serialize payload: {e}"))?;
        let payload_hash = if preview { String::new() } else { sync_payload_hash(sync_conn, Some(&payload))? };
        snapshots.push(LocalObjectSnapshot {
            object_type: spec.object_type.to_string(),
            object_id,
            payload_json,
            payload_hash,
        });
    }
    if skipped_rows > 0 {
        debug!(
            object_type = %spec.object_type,
            skipped_rows,
            example_local_ids = ?skipped_examples,
            "Sync snapshots skipped with unresolved foreign keys (scan summary)"
        );
    }
    Ok((snapshots, present_ids))
}

/// 一轮本地扫描内 **structural** 悬空外键的聚合报告（soft/llm.* 不计）。
///
/// 键为 (object_type, column, local_fk)；值为命中行数。整轮结束后打一条 INFO
/// 摘要（detail 走 debug），并把友好中文摘要写入 SyncRuntimeStatus 供 UI 展示。
#[derive(Debug, Default, Clone)]
struct DanglingFkScanReport {
    /// 字段级命中总数（一行多列悬空会计多次）
    total_hits: i64,
    /// (object_type, column, local_fk) → 行数
    by_key: HashMap<(String, String, i64), usize>,
    /// (object_type, column) → 行数，用于 UI top kinds
    by_kind: HashMap<(String, String), usize>,
}

impl DanglingFkScanReport {
    fn record(&mut self, object_type: &str, column: &str, local_fk: i64) {
        self.total_hits += 1;
        *self
            .by_key
            .entry((object_type.to_string(), column.to_string(), local_fk))
            .or_default() += 1;
        *self
            .by_kind
            .entry((object_type.to_string(), column.to_string()))
            .or_default() += 1;
    }
}

/// 清理结果（用户确认后的本地 NULL / 孤儿行删除）。
#[derive(Debug, Default, Clone)]
struct DanglingFkCleanupReport {
    /// 置空外键列的次数
    nulled_count: i64,
    /// 删除的孤儿子行数（owned-by-parent 结构外键）
    deleted_count: i64,
    by_kind: HashMap<(String, String), usize>,
}

impl DanglingFkCleanupReport {
    fn cleaned_count(&self) -> i64 {
        self.nulled_count + self.deleted_count
    }
}

/// Owned child rows whose parent is gone should be deleted, not NULLed
/// (parent id columns are often NOT NULL).
fn orphan_cleanup_deletes_row(object_type: &str, column: &str) -> bool {
    matches!(
        (object_type, column),
        ("conversation.message", "conversation_id")
            | ("conversation.message_attachment", "message_id")
            | ("conversation.summary", "conversation_id")
            | ("conversation.todo", "conversation_id")
            | ("assistant.model" | "assistant.type_profile", "assistant_id")
            | ("assistant.model_config", "assistant_id")
            | ("assistant.model_config", "assistant_model_id")
            | ("assistant.prompt", "assistant_id")
            | ("assistant.skill" | "assistant.prompt_param", "assistant_id")
            | ("assistant.prompt_param", "assistant_prompt_id")
            | ("conversation.butler_main", "butler_conversation_id")
            | ("conversation.butler_goal", "conversation_id")
            | ("conversation.butler_memory", "scope_id")
            | ("assistant.mcp_config", "assistant_id")
            | ("assistant.mcp_tool_config", "assistant_id")
    )
}

fn format_dangling_kinds_suffix(by_kind: &HashMap<(String, String), usize>) -> String {
    if by_kind.is_empty() {
        return String::new();
    }
    let mut kinds: Vec<_> = by_kind.iter().collect();
    kinds.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let top: Vec<String> = kinds
        .iter()
        .take(3)
        .map(|((obj, col), n)| format!("{obj}.{col}×{n}"))
        .collect();
    format!("（{}）", top.join("、"))
}

fn format_dangling_fk_summary(report: &DanglingFkScanReport) -> Option<String> {
    if report.total_hits <= 0 {
        return None;
    }
    Some(format!(
        "有 {} 条历史引用已失效，缺少必需归属的记录已暂停上传{}",
        report.total_hits,
        format_dangling_kinds_suffix(&report.by_kind)
    ))
}

fn log_dangling_fk_summary(report: &DanglingFkScanReport) {
    if report.total_hits <= 0 {
        return;
    }
    // One INFO per scan (totals + top kinds). Per-(type,column,fk) detail stays
    // at debug — UI already surfaces dangling_fk_count / summary.
    info!(
        total = report.total_hits,
        kinds = report.by_kind.len(),
        top = %format_dangling_kinds_suffix(&report.by_kind),
        "Dangling foreign key scan summary"
    );
    let mut keys: Vec<_> = report.by_key.iter().collect();
    keys.sort_by(|a, b| a.0.cmp(b.0));
    for ((object_type, column, local_fk), rows) in keys {
        debug!(
            object_type = %object_type,
            column = %column,
            local_fk = %local_fk,
            rows = %rows,
            "Dangling foreign key omitted from sync snapshot (aggregated)"
        );
    }
}

async fn store_dangling_fk_report(app_handle: &AppHandle, report: &DanglingFkScanReport) {
    let Some(state) = app_handle.try_state::<SyncState>() else {
        return;
    };
    let mut runtime = state.status.lock().await;
    runtime.dangling_fk_count = report.total_hits;
    runtime.dangling_fk_summary = format_dangling_fk_summary(report);
}

/// 扫描并可选地把本地悬空外键列置为 NULL。
///
/// `mutate=false` 仅统计；`mutate=true` 写库。provider_id=0 哨兵不处理。
fn scan_or_null_dangling_local_fks(
    app_handle: &AppHandle,
    mutate: bool,
) -> Result<DanglingFkCleanupReport, String> {
    let mut report = DanglingFkCleanupReport::default();
    // 按 db_name 缓存连接，避免重复打开
    let mut data_conns: HashMap<&'static str, Connection> = HashMap::new();
    let mut dep_conns: HashMap<&'static str, Connection> = HashMap::new();
    // Rows already scheduled for DELETE in this pass (avoid double-count when
    // multiple structural FKs on the same owned row are dangling).
    let mut delete_ids: HashMap<&'static str, std::collections::HashSet<i64>> = HashMap::new();

    // Memory ownership depends on each row's scope. The maintenance scan must use
    // the same parent type as the upload and restore paths.
    let mut cleanup_specs = specs();
    if let Some(index) = cleanup_specs.iter().position(|s| s.object_type == "conversation.butler_memory") {
        let memory = cleanup_specs.remove(index);
        for (scope, predicate) in [("assistant", "scope_type='assistant'"), ("group", "scope_type='group'"), ("global", "scope_type='global'")] {
            let mut scoped = butler::memory_spec(&memory, Some(scope))?;
            scoped.where_clause = Some(predicate);
            cleanup_specs.push(scoped);
        }
    }
    for spec in cleanup_specs {
        if spec.foreign_keys.is_empty() {
            continue;
        }
        if !data_conns.contains_key(spec.db_name) {
            let path = get_db_path(app_handle, spec.db_name)?;
            data_conns.insert(spec.db_name, open_data_db(&path)?);
        }
        let columns = {
            let conn = data_conns.get(spec.db_name).expect("data conn inserted");
            existing_columns(conn, spec.table, spec.columns)?
        };
        if !columns.iter().any(|c| c == "id") {
            continue;
        }
        let fk_cols: Vec<&ForeignKeySpec> = spec
            .foreign_keys
            .iter()
            .filter(|fk| columns.iter().any(|c| c == fk.column))
            .collect();
        if fk_cols.is_empty() {
            continue;
        }
        let select_cols = {
            let mut cols = vec!["id".to_string()];
            for fk in &fk_cols {
                cols.push(fk.column.to_string());
            }
            cols
        };
        let sql = format!(
            "SELECT {} FROM {} {}",
            select_cols.join(", "),
            spec.table,
            spec.where_clause
                .map(|w| format!("WHERE {w}"))
                .unwrap_or_default(),
        );
        // 先读出待清理列表，结束对 data_conns 的不可变借用后再写
        let mut to_null: Vec<(i64, &'static str)> = Vec::new();
        let mut to_delete: Vec<i64> = Vec::new();
        {
            let conn = data_conns.get(spec.db_name).expect("data conn inserted");
            let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
            let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                let local_id: i64 = row.get(0).map_err(|e| e.to_string())?;
                let mut should_delete = false;
                let mut null_cols: Vec<&'static str> = Vec::new();
                for (idx, fk) in fk_cols.iter().enumerate() {
                    let value: Option<i64> = row.get(idx + 1).map_err(|e| e.to_string())?;
                    let Some(value) = value else { continue };
                    // Soft refs (deleted models/providers) are not cleanup issues.
                    if fk.is_soft() {
                        continue;
                    }
                    if spec.object_type == "assistant.model_config" && fk.column == "assistant_model_id" && value <= 0 {
                        continue;
                    }
                    if is_provider_id_unset_sentinel(fk, value) {
                        continue;
                    }
                    if dependency_row_exists(app_handle, fk.object_type, value, &mut dep_conns)? {
                        continue;
                    }
                    *report
                        .by_kind
                        .entry((spec.object_type.to_string(), fk.column.to_string()))
                        .or_default() += 1;
                    if orphan_cleanup_deletes_row(spec.object_type, fk.column) {
                        should_delete = true;
                    } else {
                        null_cols.push(fk.column);
                    }
                }
                if should_delete {
                    let seen = delete_ids.entry(spec.object_type).or_default();
                    if seen.insert(local_id) {
                        to_delete.push(local_id);
                        report.deleted_count += 1;
                    }
                } else {
                    for column in null_cols {
                        to_null.push((local_id, column));
                        report.nulled_count += 1;
                    }
                }
            }
        }
        if mutate && (!to_null.is_empty() || !to_delete.is_empty()) {
            let conn = data_conns.get_mut(spec.db_name).expect("data conn");
            let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
            // Delete owned orphans first; when deleting messages also clear
            // their attachments so we do not leave a new dangling wave.
            for local_id in &to_delete {
                if spec.object_type == "conversation.message" {
                    tx.execute(
                        "DELETE FROM message_attachment WHERE message_id = ?1",
                        params![local_id],
                    )
                    .map_err(|e| e.to_string())?;
                }
                if spec.object_type == "assistant.model" {
                    tx.execute(
                        "DELETE FROM assistant_model_config WHERE assistant_model_id = ?1",
                        params![local_id],
                    )
                    .map_err(|e| e.to_string())?;
                }
                tx.execute(
                    &format!("DELETE FROM {} WHERE id = ?1", spec.table),
                    params![local_id],
                )
                .map_err(|e| e.to_string())?;
            }
            for (local_id, column) in to_null {
                // Skip NULL if this row was deleted as an orphan.
                if to_delete.contains(&local_id) {
                    continue;
                }
                if matches!(spec.object_type, "conversation.butler_memory" | "conversation.butler_memory_source")
                    && column == "source_group_id"
                {
                    tx.execute(
                        &format!("UPDATE {} SET source_group_id=NULL, source_group_seq=NULL WHERE id=?1", spec.table),
                        [local_id],
                    ).map_err(|e| e.to_string())?;
                    continue;
                }
                tx.execute(
                    &format!("UPDATE {} SET {} = NULL WHERE id = ?1", spec.table, column),
                    params![local_id],
                )
                .map_err(|e| e.to_string())?;
            }
            tx.commit().map_err(|e| e.to_string())?;
        }
    }
    Ok(report)
}

fn null_out_dangling_local_fks(app_handle: &AppHandle) -> Result<DanglingFkCleanupReport, String> {
    scan_or_null_dangling_local_fks(app_handle, true)
}

/// 外键本地解析结果：区分「已映射 / 依赖未入 map / 悬空」。
#[derive(Debug, Clone, PartialEq, Eq)]
enum FkLookup {
    /// sync_object_map 中已有同步 object_id
    Resolved(String),
    /// 依赖行本地存在，但尚未进入 sync_object_map —— 本轮跳过，下轮重试
    Pending,
    /// 依赖行本地不存在（悬空外键）—— 按 NULL 处理，避免永久卡住
    Dangling,
}

/// 构建一行的外键引用表。
///
/// 返回 `Ok(Some(refs))` 表示可推送：已解析的外键写入 refs；悬空外键从
/// `fields` 置为 NULL 且不进入 refs。
/// 返回 `Ok(None)` 表示存在「行在但尚未映射」的依赖，调用方必须跳过该行，
/// 避免把本地 rowid 作为外键值泄露到 payload 中。
///
/// `dangling` 若提供，则仅对 **structural** 悬空外键按 (object_type, column, local_fk)
/// 聚合计数，供整轮扫描后打一条摘要日志 / UI 警告；soft（llm.*）静默省略、不计入。
fn build_fk_refs(
    spec: &SyncTableSpec,
    raw_values: &HashMap<String, JsonValue>,
    fields: &mut Map<String, JsonValue>,
    mut resolve: impl FnMut(&str, i64) -> Result<FkLookup, String>,
    mut dangling: Option<&mut DanglingFkScanReport>,
) -> Result<Option<Map<String, JsonValue>>, String> {
    let mut refs = Map::new();
    let mut blocked = false;
    for fk in spec.foreign_keys {
        if spec.object_type == "assistant.model_config" && fk.column == "assistant_model_id"
            && raw_values.get(fk.column).and_then(JsonValue::as_i64).unwrap_or(-1) <= 0
        {
            fields.insert(fk.column.to_string(), json!(-1));
            continue;
        }
        if required_sync_owner(spec.object_type, fk.column)
            && raw_values.get(fk.column).and_then(JsonValue::as_i64).is_none()
        {
            if let Some(report) = dangling.as_mut() {
                report.record(spec.object_type, fk.column, 0);
            }
            blocked = true;
        }
        if let Some(value) = raw_values.get(fk.column).and_then(JsonValue::as_i64) {
            // provider_id=0 是「未选 provider」哨兵，不是真实 llm.provider 行；保留 0，不进 refs。
            if is_provider_id_unset_sentinel(fk, value) {
                fields.insert(fk.column.to_string(), JsonValue::Number(0.into()));
                continue;
            }
            match resolve(fk.object_type, value)? {
                FkLookup::Resolved(ref_id) => {
                    refs.insert(fk.column.to_string(), JsonValue::String(ref_id));
                }
                FkLookup::Pending => return Ok(None),
                FkLookup::Dangling => {
                    // 悬空外键：当作 NULL 推送，不永久卡住同步
                    fields.insert(fk.column.to_string(), JsonValue::Null);
                    // 历史模型被删属于正常情况；逐行记录会在每轮扫描重复刷屏。
                    if !fk.is_soft() {
                        if let Some(report) = dangling.as_mut() {
                            report.record(spec.object_type, fk.column, value);
                        }
                        if required_sync_owner(spec.object_type, fk.column)
                            || (spec.object_type == "assistant.model_config" && fk.column == "assistant_model_id") {
                            blocked = true;
                        }
                    }
                }
            }
        }
    }
    if blocked { Ok(None) } else { Ok(Some(refs)) }
}

fn is_provider_id_unset_sentinel(fk: &ForeignKeySpec, value: i64) -> bool {
    value == 0 && fk.column == "provider_id" && fk.object_type == "llm.provider"
}

fn required_sync_owner(object_type: &str, column: &str) -> bool {
    (orphan_cleanup_deletes_row(object_type, column)
        && !(object_type == "assistant.model_config" && column == "assistant_model_id"))
        || matches!((object_type, column),
            ("assistant.appearance", "assistant_id")
            | ("conversation.group_member", "group_id" | "conversation_id")
            | ("conversation.group_turn", "group_id" | "member_id")
            | ("conversation.group_message" | "conversation.group_app_record", "group_id")
            | ("conversation.group_app_receipt", "message_id" | "assistant_id")
            | ("conversation.proactive_item","source_conversation_id")
            | ("conversation.proactive_occurrence","item_id")
            | ("conversation.proactive_source","item_id")
            | ("conversation.proactive_source","conversation_id")
            | ("conversation.read_reply" | "conversation.read_group_reply" | crate::db::butler_group_reactions::SYNC_TYPE, "message_id")
            | ("assistant.model", "provider_id")
            | ("mcp.server_tool", "server_id")
            | ("mcp.app_connection", "server_id")
            | ("mcp.vault_secret", "server_id")
            | ("mcp.server_resource", "server_id")
            | ("mcp.server_prompt", "server_id")
            | ("assistant.mcp_config", "mcp_server_id")
            | ("assistant.mcp_tool_config", "mcp_tool_id"))
        || (object_type.starts_with("llm.") && column == "llm_provider_id")
}

/// 检查外键指向的依赖行是否在本地业务库中真实存在。
///
/// 按目标 `db_name` 缓存只读连接；不复用正在扫描的 `conn`，避免与行游标争用借用。
fn dependency_row_exists(
    app_handle: &AppHandle,
    object_type: &str,
    local_id: i64,
    dep_conns: &mut HashMap<&'static str, Connection>,
) -> Result<bool, String> {
    let Some(dep_spec) = specs().into_iter().find(|s| s.object_type == object_type) else {
        // 未知 object_type：无法核实行是否存在，按悬空处理以免永久卡住
        return Ok(false);
    };
    if !dep_conns.contains_key(dep_spec.db_name) {
        let path = get_db_path(app_handle, dep_spec.db_name)?;
        let conn = open_data_db(&path)?;
        dep_conns.insert(dep_spec.db_name, conn);
    }
    let dep_conn = dep_conns
        .get(dep_spec.db_name)
        .expect("dep conn just inserted");
    row_exists_by_id(dep_conn, &dep_spec, local_id)
}

/// 用 refs 中的同步 object_id 外键引用覆盖 fields 里的值。
///
/// 外键在 fields 中有非空值但 refs 缺失时返回错误——拒绝把来源设备
/// 的本地 rowid 写进本机数据库（那会指向本机完全无关的行）。
fn resolve_remote_foreign_keys(
    spec: &SyncTableSpec,
    field_values: &mut Map<String, JsonValue>,
    refs: &Map<String, JsonValue>,
    mut resolve_local_id: impl FnMut(&str, &str) -> Result<Option<i64>, String>,
) -> Result<(), String> {
    for fk in spec.foreign_keys {
        if spec.object_type == "assistant.model_config" && fk.column == "assistant_model_id"
            && !refs.contains_key(fk.column)
            && field_values.get(fk.column).and_then(JsonValue::as_i64).unwrap_or(-1) <= 0
        {
            field_values.insert(fk.column.to_string(), json!(-1));
            continue;
        }
        if let Some(JsonValue::String(ref_object_id)) = refs.get(fk.column) {
            match resolve_local_id(fk.object_type, ref_object_id)? {
                Some(local_id) => {
                    field_values.insert(fk.column.to_string(), JsonValue::Number(local_id.into()));
                }
                None if fk.is_soft() => {
                    // Optional historical metadata may refer to an object that
                    // was deleted or never uploaded. Preserve the owner row
                    // and clear only this relation; never guess another ID.
                    field_values.insert(fk.column.to_string(), JsonValue::Null);
                }
                None => {
                    return Err(format!(
                        "缺少同步依赖: {}.{} -> {}",
                        spec.object_type, fk.column, ref_object_id
                    ));
                }
            }
        } else if required_sync_owner(spec.object_type, fk.column)
            && !is_provider_id_unset_sentinel(fk, 0)
            && field_values.get(fk.column).is_none_or(JsonValue::is_null)
        {
            return Err(format!("无法应用 {}: 必需归属 {} 为空且缺少 refs；来源变更未提供可恢复的同步身份", spec.object_type, fk.column));
        } else if is_provider_id_unset_sentinel(fk, 0) {
            // 哨兵列：refs 缺失时保留 0；旧客户端推上来的 NULL 也回落为 0（NOT NULL 列）
            let keep_zero = field_values
                .get(fk.column)
                .map(|v| v.is_null() || v.as_i64() == Some(0))
                .unwrap_or(true);
            if keep_zero {
                field_values.insert(fk.column.to_string(), JsonValue::Number(0.into()));
            } else if field_values.get(fk.column).and_then(JsonValue::as_i64).is_some() {
                return Err(format!(
                    "远端变更缺少外键引用: {}.{}（refs 缺失，拒绝写入原始本地 id）",
                    spec.object_type, fk.column
                ));
            }
        } else if field_values
            .get(fk.column)
            .and_then(JsonValue::as_i64)
            .is_some()
        {
            return Err(format!(
                "远端变更缺少外键引用: {}.{}（refs 缺失，拒绝写入原始本地 id）",
                spec.object_type, fk.column
            ));
        }
    }
    resolve_embedded_provider_value(spec.object_type, field_values, refs, resolve_local_id)?;
    Ok(())
}

/// Known settings that embed a provider row ID in a string rather than a SQL FK.
fn embedded_provider_value(object_type: &str, fields: &Map<String, JsonValue>) -> Option<(String, i64)> {
    let (prefix, id) = embedded_provider_parts(object_type, fields)?;
    Some((prefix, id.parse::<i64>().ok().filter(|id| *id > 0)?))
}

fn embedded_provider_parts<'a>(object_type: &str, fields: &'a Map<String, JsonValue>) -> Option<(String, &'a str)> {
    let value = fields.get("value")?.as_str()?.trim();
    let combined = match object_type {
        "assistant.model_config" if fields.get("name")?.as_str()? == "acp_provider" => false,
        "system.feature_config" => {
            let feature = fields.get("feature_code")?.as_str()?;
            let key = fields.get("key")?.as_str()?;
            match (feature, key) {
                ("conversation_summary", "provider_id" | "title_provider_id" | "form_autofill_provider_id"
                    | "memory_summary_provider_id" | "auto_review_provider_id" | "conversation_summary_provider_id")
                | ("experimental", "conversation_summary_provider_id") => false,
                ("conversation_summary", "title_model" | "form_autofill_model" | "memory_summary_model"
                    | "auto_review_model" | "conversation_summary_model"
                    | "default_light_model" | "default_decision_model")
                | ("experimental", "butler_model_id" | "mcp_summarizer_model_id"
                    | "assistant_summarizer_model_id" | "conversation_summary_model"
                    | "butler_helper_model_id" | "butler_duplex_model_id" | "butler_cua_vision_model_id" | "butler_group_dispatch_model_id") => true,
                _ => return None,
            }
        }
        _ => return None,
    };
    let (prefix, id) = if combined {
        let (model, id) = value.rsplit_once("%%")?;
        (format!("{model}%%"), id)
    } else {
        (String::new(), value)
    };
    Some((prefix, id))
}

fn resolve_embedded_provider_value(
    object_type: &str,
    fields: &mut Map<String, JsonValue>,
    refs: &Map<String, JsonValue>,
    mut resolve: impl FnMut(&str, &str) -> Result<Option<i64>, String>,
) -> Result<(), String> {
    if let Some((prefix, id)) = embedded_provider_parts(object_type, fields) {
        if id != "@ref" && !id.parse::<i64>().is_ok_and(|id| id > 0) { return Ok(()); }
        let remote_id = refs.get("value_provider_id").and_then(JsonValue::as_str).ok_or_else(|| {
            let key = fields.get("key").or_else(|| fields.get("name")).and_then(JsonValue::as_str).unwrap_or("value");
            format!("远端变更缺少外键引用: {object_type}.value_provider_id（设置 {key} 缺少供应商全局 ID，无法确定本机供应商）")
        })?;
        let local_id = resolve("llm.provider", remote_id)?
            .ok_or_else(|| format!("缺少同步依赖: {object_type}.value_provider_id -> {remote_id}"))?;
        fields.insert("value".into(), json!(format!("{prefix}{local_id}")));
    }
    Ok(())
}

fn enqueue_snapshot_if_changed(
    conn: &Connection,
    snapshot: &LocalObjectSnapshot,
    device_id: &str,
) -> Result<bool, String> {
    let shadow = conn
        .query_row(
            "SELECT server_version, payload_hash, deleted_at FROM sync_shadow WHERE object_type = ?1 AND object_id = ?2",
            params![snapshot.object_type, snapshot.object_id],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<String>>(2)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let mut base_version = shadow.as_ref().map(|(version, _, _)| *version);
    if matches!(snapshot.object_type.as_str(), "system.feature_config" | "assistant.model_config") {
        // This server rejection confirms the old event never wrote anything. A
        // freshly scanned payload with references (or a cleared selection) can replace it.
        conn.execute("DELETE FROM sync_outbox WHERE object_type=?1 AND object_id=?2
            AND status='failed' AND outcome_known=1 AND last_error='provider_sync_id_required'
            AND payload_json!=?3", params![snapshot.object_type, snapshot.object_id, snapshot.payload_json])
            .map_err(|e| e.to_string())?;
        let unsent_base: Option<i64> = conn.query_row(
            "SELECT MAX(base_version) FROM sync_outbox WHERE object_type=?1 AND object_id=?2
             AND operation='upsert' AND sent_once=0",
            params![snapshot.object_type, snapshot.object_id], |r| r.get(0),
        ).map_err(|e| e.to_string())?;
        base_version = base_version.max(unsent_base);
        let parked = conn.query_row(
            "SELECT id, provider_conflict_version, payload_json FROM sync_outbox
             WHERE object_type=?1 AND object_id=?2 AND provider_conflict_version IS NOT NULL",
            params![snapshot.object_type, snapshot.object_id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)),
        ).optional().map_err(|e| e.to_string())?;
        if let Some((id, version, previous)) = parked {
            if shadow.as_ref().map_or(0, |row| row.0) < version {
                let before: JsonValue = serde_json::from_str(&previous).map_err(|e| e.to_string())?;
                let after: JsonValue = serde_json::from_str(&snapshot.payload_json).map_err(|e| e.to_string())?;
                let selection_hash = |payload: &JsonValue| {
                    let mut refs = Map::new();
                    if let Some(id) = payload["refs"].get("value_provider_id") {
                        refs.insert("value_provider_id".into(), id.clone());
                    }
                    sync_payload_hash(conn, Some(&json!({"fields":{"value":payload["fields"]["value"]},"refs":refs})))
                };
                let enriched_same_value = before["refs"]["value_provider_id"].is_null()
                    && before["fields"]["value"] == after["fields"]["value"];
                if enriched_same_value || selection_hash(&before)? == selection_hash(&after)? {
                    return Ok(false);
                }
                base_version = base_version.max(Some(version));
            }
            // The scan transaction rebuilds unsent successors from the live selection.
            conn.execute("DELETE FROM sync_outbox WHERE id=?1 OR
                (object_type=?2 AND object_id=?3 AND operation='upsert' AND sent_once=0)",
                params![id, snapshot.object_type, snapshot.object_id]).map_err(|e| e.to_string())?;
        }
    }
    // Only coalesce events that have never been sent. Retried event identities
    // and payloads must remain immutable for server-side idempotency.
    conn.execute(
        "DELETE FROM sync_outbox WHERE object_type = ?1 AND object_id = ?2
         AND operation = 'upsert' AND status = 'pending' AND sent_once = 0
         AND payload_json != ?3",
        params![snapshot.object_type, snapshot.object_id, snapshot.payload_json],
    ).map_err(|e| e.to_string())?;
    let outstanding: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sync_outbox WHERE object_type = ?1 AND object_id = ?2 AND status IN ('pending', 'pushing', 'failed'))",
        params![snapshot.object_type, snapshot.object_id], |row| row.get(0),
    ).map_err(|e| e.to_string())?;
    if !outstanding && shadow.as_ref().is_some_and(|(version, hash, deleted)| Some(*version) == base_version && deleted.is_none() && hash == &snapshot.payload_hash) {
        return Ok(false);
    }

    let pending_same: Option<i64> = conn
        .query_row(
            "SELECT id FROM sync_outbox
             WHERE object_type = ?1 AND object_id = ?2 AND operation = 'upsert'
               AND payload_json = ?3 AND status IN ('pending', 'pushing', 'failed')
             LIMIT 1",
            params![snapshot.object_type, snapshot.object_id, snapshot.payload_json],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if pending_same.is_some() {
        return Ok(false);
    }

    // 新 payload 入队前清理同对象的 failed 旧事件，避免旧 payload 之后被重试覆盖新数据
    drop_failed_upserts_for_object(conn, &snapshot.object_type, &snapshot.object_id)?;

    let now = now_string();
    conn.execute(
        "INSERT INTO sync_outbox
         (event_id, object_type, object_id, operation, payload_json, base_version, local_version, device_id, created_at, status, sent_once)
         VALUES (?1, ?2, ?3, 'upsert', ?4, ?5, ?6, ?7, ?8, 'pending', 0)",
        params![
            Uuid::new_v4().to_string(),
            snapshot.object_type,
            snapshot.object_id,
            snapshot.payload_json,
            base_version,
            Utc::now().timestamp_millis(),
            device_id,
            now,
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(true)
}

/// 删除同对象残留的 failed upsert 事件（已被更新的本地数据取代）。
fn drop_failed_upserts_for_object(
    conn: &Connection,
    object_type: &str,
    object_id: &str,
) -> Result<usize, String> {
    conn.execute(
        "DELETE FROM sync_outbox
         WHERE object_type = ?1 AND object_id = ?2 AND operation = 'upsert' AND status = 'failed' AND sent_once = 0",
        params![object_type, object_id],
    )
    .map_err(|e| e.to_string())
}

fn apply_change(
    app_handle: &AppHandle,
    sync_conn: &Connection,
    change: &PullChange,
    local_device_id: &str,
) -> Result<(), String> {
    let Some(spec) = specs().into_iter().find(|s| s.object_type == change.object_type) else {
        warn!(object_type = %change.object_type, "Ignoring unknown sync object type");
        return Ok(());
    };
    let db_path = get_db_path(app_handle, spec.db_name)?;
    let conn = open_data_db(&db_path)?;
    if spec.object_type == vault::OBJECT_TYPE { vault::init(&conn)?; }
    if spec.object_type == personal_vault::OBJECT_TYPE { personal_vault::init(&conn)?; }
    if spec.object_type == vault::CONNECTION_TYPE { crate::mcp::apps::init(&conn)?; }
    // Only secret rows need the passphrase state; avoid touching system.db per message.
    let secret_state = if vault_sync::encrypted_type(spec.object_type) { Some(load_secret_state(app_handle)?) } else { None };
    let reaction_target = || -> Result<Option<(i64,i64)>, String> {
        if spec.object_type != crate::db::butler_group_reactions::SYNC_TYPE { return Ok(None); }
        let keys = natural_values_for_object(sync_conn, spec.object_type, &change.object_id)?;
        let Some(key) = keys.as_ref().and_then(|v| v.first()) else { return Ok(None); };
        conn.query_row("SELECT m.group_id,m.seq FROM butler_group_reaction r JOIN butler_chat_group_message m ON m.id=r.message_id
            WHERE r.operation_id=?1", [key], |r| Ok((r.get(0)?,r.get(1)?))).optional().map_err(|e| e.to_string())
    };
    let removed = if change.operation == "delete" { reaction_target()? } else { None };
    secrets::with_state(secret_state, || {
        apply_change_to_db(sync_conn, &conn, &spec, change, local_device_id, |fields| {
            maybe_fork_before_message_insert(app_handle, sync_conn, &conn, fields)
        })
    })?;
    if let Some((group, seq)) = if change.operation == "delete" { removed } else { reaction_target()? } {
        let update = crate::db::butler_group_reactions::summary(&conn, group, seq).map_err(|e| e.to_string())?;
        crate::api::butler_group::emit_reactions(app_handle, &update);
    }
    if spec.object_type == crate::db::butler_group_reactions::ASSET_TYPE {
        let _ = app_handle.emit("group_emoji_catalog_changed", ());
    }
    Ok(())
}

fn apply_change_to_db(
    sync_conn: &Connection,
    conn: &Connection,
    spec: &SyncTableSpec,
    change: &PullChange,
    local_device_id: &str,
    before_message_insert: impl FnMut(&mut Map<String, JsonValue>) -> Result<(), String>,
) -> Result<(), String> {
    persistence::recover(sync_conn, conn)?;
    if acknowledge_pulled_outbox_event(sync_conn, change)? { return Ok(()); }
    if remote_change_already_applied(sync_conn, change)? { return Ok(()); }
    let _delete_journals = if change.operation == "delete" {
        Some(crate::db::cascade_delete::prepare_transaction(conn, spec.table)
            .map_err(|e| format!("sync delete {} object={}: {e}", spec.object_type, change.object_id))?)
    } else { None };
    persistence::coordinated(sync_conn, conn, || {
        if change.device_id != local_device_id && butler::legacy_appearance(change) {
            return upsert_shadow_from_remote(sync_conn,change);
        }
        apply_change_to_db_inner(sync_conn, conn, spec, change, local_device_id, before_message_insert)
    })
}

// A pull echo is also a durable ACK. In particular, never apply an old
// accepted payload over a newer local edit while its transport retry backs off.
fn acknowledge_pulled_outbox_event(sync: &Connection, change: &PullChange) -> Result<bool, String> {
    if change.seq <= 0 { return Ok(false); }
    let row: Option<(i64, String, Option<String>)> = sync.query_row(
        "SELECT id, operation, payload_json FROM sync_outbox WHERE event_id=?1 AND object_type=?2 AND object_id=?3 AND sent_once=1",
        params![change.event_id, change.object_type, change.object_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).optional().map_err(|e| e.to_string())?;
    let Some((id, operation, raw)) = row else { return Ok(false); };
    let payload: Option<JsonValue> = raw.map(|s| serde_json::from_str(&s)).transpose().map_err(|e| e.to_string())?;
    if operation != change.operation || payload != change.payload { return Ok(false); }
    let event = PushEvent { event_id: change.event_id.clone(), object_type: change.object_type.clone(),
        object_id: change.object_id.clone(), operation, payload, base_version: None,
        local_version: 0, created_at: now_string(), client_schema_version: CLIENT_SCHEMA_VERSION, object_schema_version: 1 };
    consume_accepted_event(sync, id, &event, &AcceptedEvent { event_id: change.event_id.clone(),
        object_type: change.object_type.clone(), object_id: change.object_id.clone(),
        server_version: change.version, server_seq: change.seq })?;
    Ok(true)
}

fn remote_attachment_name(url: &str) -> Option<&str> {
    if url.is_empty() || url.starts_with("data:") ||
        (url.contains("://") && !url.starts_with("file://")) {
        return None;
    }
    Some(url.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or("附件"))
}

fn apply_change_to_db_inner(
    sync_conn: &Connection, conn: &Connection, spec: &SyncTableSpec, change: &PullChange, local_device_id: &str,
    mut before_message_insert: impl FnMut(&mut Map<String, JsonValue>) -> Result<(), String>,
) -> Result<(), String> {
    if remote_change_already_applied(sync_conn, change)? {
        // Keep the hash of the resolved local representation. Rehashing the
        // original payload resurrects missing optional refs and causes echo
        // uploads after replay/reset even though no local data changed.
        return Ok(());
    }
    // A device ID identifies the author, not whether this local DB has applied
    // the event (restored databases may predate that device's own writes).
    // Only the confirmed version/sequence above is an application receipt.

    // Link the built-in provider even when the first pull precedes the first local scan.
    if spec.object_type == "llm.provider" {
        let builtin = match change.object_id.as_str() {
            id if id == crate::api::opencode_go::BUILTIN_SYNC_ID => Some("opencode_go"),
            id if id == crate::api::magpie::BUILTIN_SYNC_ID => Some("magpie"),
            _ => None,
        };
        if let Some(api_type) = builtin {
            if let Some(id) = conn.query_row("SELECT id FROM llm_provider WHERE api_type=?1 AND is_official=1 LIMIT 1",
                [api_type], |row| row.get::<_, i64>(0)).optional().map_err(|e| e.to_string())? {
                remap_sync_object_map(sync_conn, spec.object_type, spec.table, id, &change.object_id)?;
            }
        }
    }

    if change.operation == "delete" {
        if quick_assistant::apply_delete(sync_conn, conn, change)? { return Ok(()); }
        builtin_identity::check_delete(sync_conn, conn, change)?;
        if vault_sync::encrypted_type(spec.object_type) { secrets::forget_server_copy(sync_conn, &change.object_id)?; }
        apply_delete(sync_conn, &conn, &spec, change)?;
        upsert_shadow_from_remote(sync_conn, change)?;
        return Ok(());
    }

    let deleting: bool = sync_conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sync_outbox WHERE object_type=?1 AND object_id=?2
         AND operation='delete' AND status IN ('pending','pushing','failed'))",
        params![change.object_type, change.object_id], |r| r.get(0),
    ).map_err(|e| e.to_string())?;
    if deleting {
        upsert_shadow_from_remote(sync_conn, change)?;
        sync_conn.execute("UPDATE sync_outbox SET base_version=MAX(COALESCE(base_version,0),?3)
            WHERE object_type=?1 AND object_id=?2 AND operation='delete' AND sent_once=0",
            params![change.object_type, change.object_id, change.version]).map_err(|e| e.to_string())?;
        return Ok(());
    }

    let payload = change
        .payload
        .as_ref()
        .ok_or_else(|| format!("remote change {} missing payload", change.event_id))?;
    let fields = payload
        .get("fields")
        .and_then(JsonValue::as_object)
        .ok_or_else(|| "remote payload missing fields".to_string())?;
    let refs = payload.get("refs").and_then(JsonValue::as_object).cloned().unwrap_or_default();
    let scoped;
    let spec = if spec.object_type == "conversation.butler_memory" {
        scoped = butler::memory_spec(spec, fields.get("scope_type").and_then(JsonValue::as_str))?;
        &scoped
    } else { spec };
    let mut field_values = fields.clone();
    resolve_remote_foreign_keys(&spec, &mut field_values, &refs, |object_type, ref_object_id| {
        builtin_identity::check_reference(sync_conn, object_type, ref_object_id)?;
        find_local_id_by_object_id(sync_conn, object_type, ref_object_id)
    })?;

    if spec.object_type == vault::OBJECT_TYPE { return vault_sync::apply(sync_conn, conn, spec, change, &field_values); }
    if spec.object_type == personal_vault::OBJECT_TYPE { return personal_vault::apply(sync_conn, conn, spec, change, &field_values); }
    if spec.object_type == vault::CONNECTION_TYPE {
        field_values.insert("status".into(), json!(if field_values.get("status").and_then(JsonValue::as_str) == Some("disconnected") { "disconnected" } else { "unchecked" }));
    }
    if spec.object_type == secrets::OBJECT_TYPE {
        return secrets::apply_upsert(sync_conn, conn, spec, change, &field_values);
    }

    butler::prepare_group_parent(conn, spec, &field_values)?;
    butler::decode_positions(conn, spec.object_type, &mut field_values, &refs)?;

    if quick_assistant::apply_model(sync_conn, conn, spec, change, &field_values)? {
        return Ok(());
    }

    // Older cascade clients may leave mappings pointing at removed child rows.
    // Keep shadow versions, but repair identity placement before UPDATE/INSERT.
    if let Some(id) = find_local_id_by_object_id(sync_conn, &change.object_type, &change.object_id)? {
        if !row_exists_by_id(conn, spec, id)? {
            clear_missing_row_mapping(sync_conn, spec.object_type, id)?;
        }
    }
    let mapped_id = find_local_id_by_object_id(sync_conn, &change.object_type, &change.object_id)?;
    if spec.object_type == "conversation.message_attachment" && change.device_id != local_device_id
        && field_values.get("attachment_type").and_then(JsonValue::as_i64) != Some(7) {
        if let Some(remote) = field_values.get("attachment_url").and_then(JsonValue::as_str) {
            if let Some(name) = remote_attachment_name(remote) {
                // A local registration of the same object retains its original file.
                let local: Option<(String, Option<String>)> = match mapped_id {
                    Some(id) => conn.query_row("SELECT attachment_url,attachment_hash FROM message_attachment WHERE id=?1 AND attachment_url IS NOT NULL",
                        [id], |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(|e| e.to_string())?,
                    None => None,
                };
                let hash = field_values.get("attachment_hash").and_then(JsonValue::as_str);
                let resolved = local.filter(|(path, digest)| hash.is_some() && digest.as_deref() == hash &&
                    std::path::Path::new(path).is_absolute() && remote_attachment_name(path) == Some(name))
                    .map(|(path, _)| path).unwrap_or_else(|| format!("aipp-remote:/{name}"));
                field_values.insert("attachment_url".into(), json!(resolved));
            }
        }
    }
    // A same-named provider created independently on this device is the same
    // provider for the user: link instead of inserting a keyless duplicate.
    let provider_link = if mapped_id.is_none() {
        provider_merge::find_link_target(sync_conn, conn, change, &field_values)?
    } else { None };
    let unique_target = find_row_by_unique_key(conn, spec, &field_values)?;
    if builtin_identity::reconcile(sync_conn, conn, change, mapped_id, unique_target, &field_values)? {
        return Ok(());
    }
    let merge_target = mapped_id.or(unique_target).or(provider_link);
    // Never turn a user's same-named connection into a built-in server.
    if let ("mcp.server", Some(id)) = (spec.object_type, merge_target) {
        let builtin: bool = conn.query_row(
            "SELECT is_builtin FROM mcp_server WHERE id=?1", [id], |row| row.get(0),
        ).map_err(|e| e.to_string())?;
        if builtin != (field_as_i64(&field_values, "is_builtin") == Some(1)) {
            return Err("内置 MCP 与自定义连接同名或共用同步标识，已保留本地配置".into());
        }
        if unique_target.is_some_and(|named| named != id) {
            return Err("MCP 同步标识和名称分别对应两个本地连接，已保留本地配置".into());
        }
    }
    if let Some(local_id) = provider_link {
        let stale = remote_row_change_is_stale(sync_conn, change, local_id)?;
        provider_merge::link(sync_conn, conn, spec, change, local_id, &field_values, stale)?;
        upsert_shadow_from_remote_with_fields(sync_conn, &spec, change, &field_values)?;
        return Ok(());
    }
    if let Some(local_id) = merge_target {
        if remote_row_change_is_stale(sync_conn, change, local_id)? {
            if find_local_id_by_object_id(sync_conn, &change.object_type, &change.object_id)?.is_none() {
                sync_conn.execute(
                    "INSERT OR REPLACE INTO sync_object_alias (object_type, sync_id, local_id) VALUES (?1, ?2, ?3)",
                    params![change.object_type, change.object_id, local_id],
                ).map_err(|e| e.to_string())?;
            }
            upsert_shadow_from_remote_with_fields(sync_conn, &spec, change, &field_values)?;
            return Ok(());
        }
    }

    butler::merge_member(sync_conn, conn, change, &mut field_values)?;
    let goal_changed = butler::prepare_intent(conn, spec.object_type, &mut field_values, merge_target)?;
    // Built-ins are numbered locally. After the stale check, link the latest
    // identity to the existing row so the next scan uses its shadow. Older
    // references (including queued tool bindings) still resolve via aliases.
    if let ("mcp.server", Some(id)) = (spec.object_type, unique_target) {
        if field_as_i64(&field_values, "is_builtin") == Some(1) {
            remap_sync_object_map(sync_conn, spec.object_type, spec.table, id, &change.object_id)?;
        }
    }
    if let Some(local_id) = find_local_id_by_object_id(sync_conn, &change.object_type, &change.object_id)? {
        if change.object_type == "conversation.message" {
            // Streaming updates must stay with the message already placed in a fork.
            let conversation_id: i64 = conn.query_row(
                "SELECT conversation_id FROM message WHERE id = ?1", params![local_id], |row| row.get(0),
            ).map_err(|e| e.to_string())?;
            field_values.insert("conversation_id".into(), json!(conversation_id));
        }
        if let Err(err) = update_row(&conn, &spec, local_id, &field_values) {
            if spec.object_type == "conversation.butler_memory" && is_unique_constraint_error(&err) {
                if let Some(conflict_id) = find_row_by_unique_key(&conn, &spec, &field_values)?
                    .filter(|other| *other != local_id)
                {
                    if remote_row_change_is_stale(sync_conn, change, conflict_id)? {
                        return Err(err);
                    }
                    merge_conflicting_memory_row(sync_conn, &conn, conflict_id, local_id)?;
                    update_row(&conn, &spec, local_id, &field_values)?;
                } else {
                    return Err(err);
                }
            } else {
                return Err(err);
            }
        }
    } else if let Some(official_id) = parse_official_object_id(&change.object_id, &change.object_type) {
        // Hard seeds keep fixed IDs; imported official rows may use another
        // local rowid when that numeric slot belongs to a different identity.
        let occupied = row_exists_by_id(&conn, &spec, official_id)?;
        let known_identity = find_object_id(sync_conn, spec.object_type, official_id)?;
        let seeded_slot = if let Some(column) = spec.official_column {
            occupied && conn.query_row(&format!("SELECT COALESCE({column}, 0) != 0 FROM {} WHERE id=?1", spec.table),
                params![official_id], |r| r.get::<_, bool>(0)).map_err(|e| e.to_string())?
        } else { false };
        let unrelated_slot = occupied && !spec.seed_official_ids.contains(&official_id)
            && (spec.object_type == "mcp.server"
                || known_identity.as_ref().is_some_and(|id| id != &change.object_id)
                || (known_identity.is_none() && !seeded_slot));
        if unrelated_slot {
            // The number inside an official sync ID is not a reservation of
            // that rowid on every device. Never overwrite an unrelated provider.
            if !spec.unique_key_columns.is_empty() {
                upsert_by_unique_key(sync_conn, conn, spec, &change.object_id, &field_values)?;
            } else {
                let id = insert_row(conn, spec, &field_values)?;
                remap_sync_object_map(sync_conn, spec.object_type, spec.table, id, &change.object_id)?;
            }
        } else {
            if occupied {
                update_row(&conn, &spec, official_id, &field_values)?;
            } else {
                insert_row_with_id(&conn, &spec, official_id, &field_values)?;
            }
            remap_sync_object_map(sync_conn, &change.object_type, spec.table, official_id, &change.object_id)?;
        }
    } else if !spec.natural_key_columns.is_empty() {
        remember_natural_key(sync_conn, spec, &change.object_id, &field_values.clone().into_iter().collect())?;
        upsert_natural_row(&conn, &spec, &field_values)?;
    } else if !spec.unique_key_columns.is_empty() {
        // UNIQUE / 种子软身份：合并到已有行，远端 sync_id 获胜，避免 UNIQUE 死信
        upsert_by_unique_key(sync_conn, &conn, &spec, &change.object_id, &field_values)?;
    } else {
        // New insert: conversation.message may need concurrent-continue auto-fork.
        if change.object_type == "conversation.message" {
            before_message_insert(&mut field_values)?;
        }
        match insert_row(&conn, &spec, &field_values) {
            Ok(new_id) => {
                remap_sync_object_map(sync_conn, &change.object_type, spec.table, new_id, &change.object_id)?;
            }
            Err(err) if is_unique_constraint_error(&err) && !spec.unique_key_columns.is_empty() => {
                upsert_by_unique_key(sync_conn, &conn, &spec, &change.object_id, &field_values)?;
            }
            Err(err) => return Err(err),
        }
    }

    butler::cancel_inactive_member_turns(sync_conn, conn, change, &field_values)?;

    if goal_changed {
        let conversation = field_as_i64(&field_values,"conversation_id").ok_or("管家目标缺少会话")?;
        crate::db::butler_goal::invalidate_previous_goal(conn,conversation).map_err(|e|e.to_string())?;
    }
    if spec.object_type == "conversation" && crate::db::conversation_identity::installed(conn).map_err(|err| err.to_string())? {
        if let Some(id) = find_local_id_by_object_id(sync_conn, "conversation", &change.object_id)? {
            let canonical = find_object_id(sync_conn, "conversation", id)?.ok_or("缺少会话同步映射")?;
            conn.execute("UPDATE conversation_identity SET uuid=?1 WHERE conversation_id=?2", params![canonical, id])
                .map_err(|err| err.to_string())?;
            if field_values.get("conversation_kind").and_then(JsonValue::as_str) == Some("butler_contact") {
                if let Some(assistant) = field_as_i64(&field_values, "assistant_id") {
                    crate::db::butler_contact::reconcile(conn, assistant).map_err(|err| err.to_string())?;
                }
            }
        }
    }
    if spec.object_type == "conversation.butler_memory"
        && !existing_columns(conn, "butler_memory", &["uuid"])?.is_empty()
    {
        if let Some(id) = find_local_id_by_object_id(sync_conn, "conversation.butler_memory", &change.object_id)? {
            let canonical = find_object_id(sync_conn, "conversation.butler_memory", id)?.ok_or("缺少记忆同步映射")?;
            conn.execute(
                "UPDATE butler_memory SET uuid=?1 WHERE id=?2 AND COALESCE(uuid,'')<>?1",
                params![canonical, id],
            )
            .map_err(|err| err.to_string())?;
        }
    }
    if spec.object_type == "conversation" && field_values.get("conversation_kind").and_then(JsonValue::as_str) == Some("butler_group") {
        if let Some(id) = find_local_id_by_object_id(sync_conn, "conversation", &change.object_id)? {
            butler::ensure_room(conn, id)?;
        }
    }
    if spec.object_type == vault::CONNECTION_TYPE { vault_sync::connection_headers(conn)?; }
    provider_merge::record_origin(sync_conn, change)?;
    upsert_shadow_from_remote_with_fields(sync_conn, &spec, change, &field_values)?;
    Ok(())
}

fn field_as_i64(fields: &Map<String, JsonValue>, key: &str) -> Option<i64> {
    fields.get(key).and_then(|value| match value {
        JsonValue::Number(n) => n.as_i64(),
        JsonValue::Null => None,
        _ => None,
    })
}

fn field_as_string(fields: &Map<String, JsonValue>, key: &str) -> Option<String> {
    fields.get(key).and_then(|value| match value {
        JsonValue::String(s) if !s.is_empty() => Some(s.clone()),
        JsonValue::Null => None,
        _ => None,
    })
}

fn message_sibling_exists(
    conn: &Connection,
    conversation_id: i64,
    parent_id: i64,
    exclude_message_id: Option<i64>,
) -> Result<bool, String> {
    let count: i64 = if let Some(exclude_id) = exclude_message_id {
        conn.query_row(
            "SELECT COUNT(1) FROM message
             WHERE conversation_id = ?1 AND parent_id = ?2 AND id != ?3",
            params![conversation_id, parent_id, exclude_id],
            |row| row.get(0),
        )
    } else {
        conn.query_row(
            "SELECT COUNT(1) FROM message
             WHERE conversation_id = ?1 AND parent_id = ?2",
            params![conversation_id, parent_id],
            |row| row.get(0),
        )
    }
    .map_err(|e| e.to_string())?;
    Ok(count > 0)
}

fn generation_group_exists(
    conn: &Connection,
    conversation_id: i64,
    generation_group_id: &str,
    exclude_message_id: Option<i64>,
) -> Result<bool, String> {
    let count: i64 = if let Some(exclude_id) = exclude_message_id {
        conn.query_row(
            "SELECT COUNT(1) FROM message
             WHERE conversation_id = ?1 AND generation_group_id = ?2 AND id != ?3",
            params![conversation_id, generation_group_id, exclude_id],
            |row| row.get(0),
        )
    } else {
        conn.query_row(
            "SELECT COUNT(1) FROM message
             WHERE conversation_id = ?1 AND generation_group_id = ?2",
            params![conversation_id, generation_group_id],
            |row| row.get(0),
        )
    }
    .map_err(|e| e.to_string())?;
    Ok(count > 0)
}

/// Local has another generation_group that shares `parent_group_id` but is not
/// `exclude_generation_group_id` (sibling version / concurrent regenerate).
fn local_sibling_under_parent_group(
    conn: &Connection,
    conversation_id: i64,
    parent_group_id: &str,
    exclude_generation_group_id: Option<&str>,
    exclude_message_id: Option<i64>,
) -> Result<bool, String> {
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(1) FROM message
             WHERE conversation_id = ?1
               AND parent_group_id = ?2
               AND (?3 IS NULL OR generation_group_id IS NULL OR generation_group_id != ?3)
               AND (?4 IS NULL OR id != ?4)",
            params![
                conversation_id,
                parent_group_id,
                exclude_generation_group_id,
                exclude_message_id,
            ],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    Ok(count > 0)
}

/// Latest finalized tip generation_group_id (prefer response/assistant with finish_time,
/// else any message with a generation_group_id), newest id wins.
fn local_tip_generation_group_id(
    conn: &Connection,
    conversation_id: i64,
    exclude_message_id: Option<i64>,
) -> Result<Option<String>, String> {
    let sql = if exclude_message_id.is_some() {
        "SELECT generation_group_id FROM message
         WHERE conversation_id = ?1
           AND generation_group_id IS NOT NULL
           AND id != ?2
           AND (message_type NOT IN ('response', 'assistant') OR finish_time IS NOT NULL)
         ORDER BY id DESC LIMIT 1"
    } else {
        "SELECT generation_group_id FROM message
         WHERE conversation_id = ?1
           AND generation_group_id IS NOT NULL
           AND (message_type NOT IN ('response', 'assistant') OR finish_time IS NOT NULL)
         ORDER BY id DESC LIMIT 1"
    };
    if let Some(exclude_id) = exclude_message_id {
        conn.query_row(sql, params![conversation_id, exclude_id], |row| row.get(0))
            .optional()
            .map_err(|e| e.to_string())
    } else {
        conn.query_row(sql, params![conversation_id], |row| row.get(0))
            .optional()
            .map_err(|e| e.to_string())
    }
}

fn conversation_has_unfinished_response(
    conn: &Connection,
    conversation_id: i64,
    exclude_message_id: Option<i64>,
) -> Result<bool, String> {
    let count: i64 = if let Some(exclude_id) = exclude_message_id {
        conn.query_row(
            "SELECT COUNT(1) FROM message
             WHERE conversation_id = ?1
               AND message_type IN ('response', 'assistant')
               AND finish_time IS NULL
               AND id != ?2",
            params![conversation_id, exclude_id],
            |row| row.get(0),
        )
    } else {
        conn.query_row(
            "SELECT COUNT(1) FROM message
             WHERE conversation_id = ?1
               AND message_type IN ('response', 'assistant')
               AND finish_time IS NULL",
            params![conversation_id],
            |row| row.get(0),
        )
    }
    .map_err(|e| e.to_string())?;
    Ok(count > 0)
}

/// True when conversation C has at least one mapped message whose sync_id is not
/// yet in sync_shadow (local continue not confirmed by server).
fn local_has_unconfirmed_tip(
    data_conn: &Connection,
    sync_conn: &Connection,
    conversation_id: i64,
    exclude_message_id: Option<i64>,
) -> Result<bool, String> {
    let mut stmt = data_conn
        .prepare(
            "SELECT id FROM message WHERE conversation_id = ?1 ORDER BY id",
        )
        .map_err(|e| e.to_string())?;
    let ids = stmt
        .query_map(params![conversation_id], |row| row.get::<_, i64>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    let ids: Vec<_> = ids.into_iter().filter(|id| Some(*id) != exclude_message_id).collect();
    message_ids_have_unconfirmed(sync_conn, &ids, false)
}

/// Query identities in one indexed operation instead of preparing two queries
/// per historical message on every insert (quadratic SQL round trips on bootstrap).
fn message_ids_have_unconfirmed(sync: &Connection, ids: &[i64], include_outbox: bool) -> Result<bool, String> {
    if ids.is_empty() { return Ok(false); }
    let ids_json = serde_json::to_string(ids).map_err(|e| e.to_string())?;
    sync.query_row(
        "SELECT EXISTS(SELECT 1 FROM json_each(?1) candidate
         LEFT JOIN sync_object_map map ON map.object_type = 'conversation.message' AND map.local_id = candidate.value
         LEFT JOIN sync_shadow shadow ON shadow.object_type = map.object_type AND shadow.object_id = map.sync_id
         WHERE map.local_id IS NULL OR shadow.object_id IS NULL OR shadow.deleted_at IS NOT NULL
           OR (?2 AND EXISTS(SELECT 1 FROM sync_outbox outbox WHERE outbox.object_type = map.object_type
               AND outbox.object_id = map.sync_id AND outbox.operation = 'upsert'
               AND outbox.status IN ('pending', 'pushing', 'failed'))))",
        params![ids_json, include_outbox], |r| r.get(0),
    ).map_err(|e| e.to_string())
}

/// Last message id that is confirmed in sync_shadow — the common-history tip.
/// Used as fork_at so C' copies shared history only, not the local divergent tip.
fn common_history_tip_message_id(
    data_conn: &Connection,
    sync_conn: &Connection,
    conversation_id: i64,
    exclude_message_id: Option<i64>,
) -> Result<Option<i64>, String> {
    let mut stmt = data_conn
        .prepare(
            "SELECT id FROM message WHERE conversation_id = ?1 ORDER BY id",
        )
        .map_err(|e| e.to_string())?;
    let ids = stmt
        .query_map(params![conversation_id], |row| row.get::<_, i64>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    let mut last_common = None;
    for id in ids {
        if exclude_message_id == Some(id) {
            continue;
        }
        let sync_id: Option<String> = sync_conn
            .query_row(
                "SELECT sync_id FROM sync_object_map
                 WHERE object_type = 'conversation.message' AND local_id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some(sync_id) = sync_id else {
            break;
        };
        let shadowed: bool = sync_conn
            .query_row(
                "SELECT 1 FROM sync_shadow
                 WHERE object_type = 'conversation.message' AND object_id = ?1
                   AND deleted_at IS NULL",
                params![sync_id],
                |_| Ok(true),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .unwrap_or(false);
        if shadowed {
            last_common = Some(id);
        } else {
            break;
        }
    }
    Ok(last_common)
}

fn last_message_id_in_generation_group(
    conn: &Connection,
    conversation_id: i64,
    generation_group_id: &str,
) -> Result<Option<i64>, String> {
    conn.query_row(
        "SELECT id FROM message
         WHERE conversation_id = ?1 AND generation_group_id = ?2
         ORDER BY id DESC LIMIT 1",
        params![conversation_id, generation_group_id],
        |row| row.get(0),
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn gather_divergence_input(
    data_conn: &Connection,
    sync_conn: &Connection,
    field_values: &Map<String, JsonValue>,
    exclude_message_id: Option<i64>,
    is_new_insert: bool,
) -> Result<divergence::DivergenceInput, String> {
    let conversation_id = field_as_i64(field_values, "conversation_id")
        .ok_or_else(|| "conversation.message missing conversation_id".to_string())?;
    let remote_parent_id = field_as_i64(field_values, "parent_id");
    let remote_generation_group_id = field_as_string(field_values, "generation_group_id");
    let remote_parent_group_id = field_as_string(field_values, "parent_group_id");

    let sibling_exists_under_parent_id = match remote_parent_id {
        Some(p) => message_sibling_exists(data_conn, conversation_id, p, exclude_message_id)?,
        None => false,
    };
    let remote_generation_group_already_local = match remote_generation_group_id.as_deref() {
        Some(g) => generation_group_exists(data_conn, conversation_id, g, exclude_message_id)?,
        None => false,
    };
    let local_has_sibling_under_parent_group = match remote_parent_group_id.as_deref() {
        Some(pg) => local_sibling_under_parent_group(
            data_conn,
            conversation_id,
            pg,
            remote_generation_group_id.as_deref(),
            exclude_message_id,
        )?,
        None => false,
    };
    let tip_group =
        local_tip_generation_group_id(data_conn, conversation_id, exclude_message_id)?;
    let runtime_running =
        conversation_has_unfinished_response(data_conn, conversation_id, exclude_message_id)?;
    let unconfirmed_tip =
        local_has_unconfirmed_tip(data_conn, sync_conn, conversation_id, exclude_message_id)?;
    let unconfirmed_sibling = local_has_unconfirmed_sibling(
        data_conn, sync_conn, conversation_id, remote_parent_id,
        remote_parent_group_id.as_deref(), remote_generation_group_id.as_deref(), exclude_message_id,
    )?;

    Ok(divergence::DivergenceInput {
        is_new_insert,
        remote_parent_id,
        remote_generation_group_id,
        remote_parent_group_id,
        sibling_exists_under_parent_id,
        local_has_sibling_under_parent_group,
        remote_generation_group_already_local,
        local_tip_generation_group_id: tip_group,
        local_runtime_running: runtime_running,
        local_has_unconfirmed_tip: unconfirmed_tip,
        local_has_unconfirmed_sibling: unconfirmed_sibling,
    })
}

fn local_has_unconfirmed_sibling(
    data: &Connection,
    sync: &Connection,
    conversation_id: i64,
    parent_id: Option<i64>,
    parent_group: Option<&str>,
    generation_group: Option<&str>,
    exclude_id: Option<i64>,
) -> Result<bool, String> {
    let mut stmt = data.prepare(
        "SELECT id FROM message WHERE conversation_id = ?1 AND (?2 IS NULL OR id != ?2)
         AND ((?3 IS NOT NULL AND parent_id = ?3)
           OR (?3 IS NULL AND ?4 IS NOT NULL AND parent_group_id = ?4))
         AND (?5 IS NULL OR generation_group_id IS NULL OR generation_group_id != ?5)"
    ).map_err(|e| e.to_string())?;
    let ids = stmt.query_map(params![conversation_id, exclude_id, parent_id, parent_group, generation_group], |r| r.get::<_, i64>(0))
        .map_err(|e| e.to_string())?.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
    message_ids_have_unconfirmed(sync, &ids, true)
}

fn resolve_sync_fork_point(
    data_conn: &Connection,
    sync_conn: &Connection,
    conversation_id: i64,
    remote_parent_id: Option<i64>,
    remote_parent_group_id: Option<&str>,
    exclude_message_id: Option<i64>,
) -> Result<Option<i64>, String> {
    if let Some(p) = remote_parent_id {
        return Ok(Some(p));
    }
    if let Some(pg) = remote_parent_group_id {
        if let Some(id) = last_message_id_in_generation_group(data_conn, conversation_id, pg)? {
            return Ok(Some(id));
        }
    }
    let common = common_history_tip_message_id(
        data_conn,
        sync_conn,
        conversation_id,
        exclude_message_id,
    )?;
    Ok(divergence::resolve_fork_at_message_id(None, common))
}

/// If inserting this remote message into C would diverge, fork C → C' and remap
/// `conversation_id` in `field_values` to C' so the insert lands on the fork.
// Use the same business connection as the incoming message. Fork creation,
// copied history, routing and message identity then share the recovery journal.
fn fork_sync_conversation_in_db(data: &Connection, source: i64, point: Option<i64>) -> Result<i64, String> {
    fn copy(data: &Connection, table: &str, id: i64, overrides: &Map<String, JsonValue>) -> Result<i64, String> {
        let mut stmt = data.prepare(&format!("SELECT * FROM {table} WHERE id=?1")).map_err(|e| e.to_string())?;
        let columns = stmt.column_names().map(str::to_owned).collect::<Vec<_>>();
        let mut fields = stmt.query_row(params![id], |r| {
            let mut fields = Map::new();
            for (i, name) in columns.iter().enumerate() {
                if name != "id" { fields.insert(name.clone(), json_from_value_ref(r.get_ref(i)?)); }
            }
            Ok(fields)
        }).map_err(|e| e.to_string())?;
        for (key, value) in overrides {
            if fields.contains_key(key) { fields.insert(key.clone(), value.clone()); }
        }
        let names = fields.keys().map(String::as_str).collect::<Vec<_>>().join(",");
        let marks = vec!["?"; fields.len()].join(",");
        data.execute(&format!("INSERT INTO {table} ({names}) VALUES ({marks})"),
            params_from_iter(fields.values().map(sql_value_from_json))).map_err(|e| e.to_string())?;
        Ok(data.last_insert_rowid())
    }
    let name: String = data.query_row("SELECT name FROM conversation WHERE id=?1", params![source], |r| r.get(0)).map_err(|e| e.to_string())?;
    let mut overrides = Map::from_iter([
        ("name".into(), json!(format!("{} 同步分叉", name.trim_end_matches(" 同步分叉").trim()))),
        ("conversation_kind".into(), json!("normal")), ("parent_butler_conversation_id".into(), JsonValue::Null),
        ("source_task_title".into(), json!("sync_fork:concurrent_continue")),
        ("is_hidden_from_normal_chat_list".into(), json!(false)),
        ("butler_task_status".into(), JsonValue::Null), ("butler_task_summary".into(), JsonValue::Null),
        ("butler_task_finalized_at".into(), JsonValue::Null),
    ]);
    let ids: Vec<i64> = if let Some(point) = point {
        if !data.query_row("SELECT EXISTS(SELECT 1 FROM message WHERE conversation_id=?1 AND id=?2)", params![source, point], |r| r.get::<_, bool>(0)).map_err(|e| e.to_string())? {
            return Err(format!("同步分叉点不存在: conversation={source}, message={point}"));
        }
        data.prepare("SELECT id FROM message WHERE conversation_id=?1 AND id<=?2 ORDER BY id").map_err(|e| e.to_string())?
            .query_map(params![source, point], |r| r.get(0)).map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>().map_err(|e| e.to_string())?
    } else { Vec::new() };
    let has_times = existing_columns(data, "conversation", &["created_time", "updated_time"])?.len() == 2;
    if has_times {
        let updated: String = if let Some(point) = point {
            data.query_row("SELECT COALESCE(MAX(created_time), (SELECT created_time FROM conversation WHERE id=?1)) FROM message WHERE conversation_id=?1 AND id<=?2", params![source, point], |r| r.get(0))
        } else {
            data.query_row("SELECT created_time FROM conversation WHERE id=?1", params![source], |r| r.get(0))
        }.map_err(|e| e.to_string())?;
        overrides.insert("updated_time".into(), json!(updated));
    }
    let fork = copy(data, "conversation", source, &overrides)?;
    for id in ids {
        let message = copy(data, "message", id, &Map::from_iter([("conversation_id".into(), json!(fork))]))?;
        let attachments: Vec<i64> = data.prepare("SELECT id FROM message_attachment WHERE message_id=?1 ORDER BY id").map_err(|e| e.to_string())?
            .query_map(params![id], |r| r.get(0)).map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>().map_err(|e| e.to_string())?;
        for attachment in attachments { copy(data, "message_attachment", attachment, &Map::from_iter([("message_id".into(), json!(message))]))?; }
    }
    Ok(fork)
}

fn maybe_fork_before_message_insert(
    app_handle: &AppHandle,
    sync_conn: &Connection,
    data_conn: &Connection,
    field_values: &mut Map<String, JsonValue>,
) -> Result<(), String> {
    maybe_fork_message_in_db(sync_conn, data_conn, field_values, |conversation_id, fork_point| {
        let id = fork_sync_conversation_in_db(data_conn, conversation_id, fork_point)?;
        schedule_sync_after_local_change(app_handle);
        Ok(id)
    })
}

fn maybe_fork_message_in_db(
    sync_conn: &Connection,
    data_conn: &Connection,
    field_values: &mut Map<String, JsonValue>,
    fork: impl FnOnce(i64, Option<i64>) -> Result<i64, String>,
) -> Result<(), String> {
    let conversation_id = field_as_i64(field_values, "conversation_id")
        .ok_or_else(|| "conversation.message insert missing conversation_id".to_string())?;
    if route_sync_branch(sync_conn, data_conn, field_values)? {
        return Ok(());
    }
    if field_as_i64(field_values, "parent_id").is_none() && field_as_string(field_values, "parent_group_id").is_none() {
        return Ok(());
    }
    let input = gather_divergence_input(data_conn, sync_conn, field_values, None, true)?;
    if !divergence::detect_concurrent_message_divergence(&input) {
        return Ok(());
    }

    let fork_point = resolve_sync_fork_point(
        data_conn,
        sync_conn,
        conversation_id,
        input.remote_parent_id,
        input.remote_parent_group_id.as_deref(),
        None,
    )?;

    let forked_id = fork(conversation_id, fork_point)?;

    // Ensure the forked conversation has a sync_id so subsequent local scan uploads C'.
    map_conversation_identity(data_conn, sync_conn, forked_id)?;
    remember_sync_branch(sync_conn, conversation_id, field_values, forked_id)?;
    field_values.insert(
        "conversation_id".to_string(),
        JsonValue::Number(forked_id.into()),
    );
    debug!(
        original_conversation_id = conversation_id,
        forked_conversation_id = forked_id,
        fork_point = ?fork_point,
        remote_parent_id = ?input.remote_parent_id,
        remote_parent_group_id = ?input.remote_parent_group_id,
        "Sync concurrent divergence: forked conversation for remote message insert"
    );
    Ok(())
}

/// A response and later descendants of one remote turn belong to the same fork.
fn route_sync_branch(sync: &Connection, data: &Connection, fields: &mut Map<String, JsonValue>) -> Result<bool, String> {
    let Some(source) = field_as_i64(fields, "conversation_id") else { return Ok(false) };
    for key in ["generation_group_id", "parent_group_id"] {
        let Some(group) = field_as_string(fields, key) else { continue };
        let target: Option<i64> = sync.query_row(
            "SELECT fork_conversation_id FROM sync_branch_route WHERE source_conversation_id = ?1 AND generation_group_id = ?2",
            params![source, group], |row| row.get(0),
        ).optional().map_err(|e| e.to_string())?;
        if let Some(target) = target {
            let exists: bool = data.query_row("SELECT EXISTS(SELECT 1 FROM conversation WHERE id = ?1)", params![target], |row| row.get(0))
                .map_err(|e| e.to_string())?;
            if exists {
                remember_sync_branch(sync, source, fields, target)?;
                fields.insert("conversation_id".into(), json!(target));
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn remember_sync_branch(sync: &Connection, source: i64, fields: &Map<String, JsonValue>, target: i64) -> Result<(), String> {
    if let Some(group) = field_as_string(fields, "generation_group_id") {
        sync.execute(
            "INSERT OR REPLACE INTO sync_branch_route (source_conversation_id, generation_group_id, fork_conversation_id) VALUES (?1, ?2, ?3)",
            params![source, group, target],
        ).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Conflict path: when remote-wins would overwrite a local tip that already diverged,
/// keep local tip and land the server payload on a fork (same §4.3 detection).
fn try_fork_message_conflict_instead_of_overwrite(
    app_handle: &AppHandle,
    sync_conn: &Connection,
    change: &PullChange,
) -> Result<bool, String> {
    if change.object_type != "conversation.message" || change.operation == "delete" {
        return Ok(false);
    }
    if remote_change_already_applied(sync_conn, change)? {
        return Ok(false);
    }

    let Some(spec) = specs().into_iter().find(|s| s.object_type == change.object_type) else {
        return Ok(false);
    };
    let db_path = get_db_path(app_handle, spec.db_name)?;
    let data_conn = open_data_db(&db_path)?;

    persistence::coordinated(sync_conn, &data_conn, || {
        try_fork_message_conflict_in_db(sync_conn, &data_conn, &spec, change)
    })
}

fn try_fork_message_conflict_in_db(sync_conn: &Connection, data_conn: &Connection, spec: &SyncTableSpec, change: &PullChange) -> Result<bool, String> {
    let payload = match change.payload.as_ref() {
        Some(p) => p,
        None => return Ok(false),
    };
    let fields = match payload.get("fields").and_then(JsonValue::as_object) {
        Some(f) => f,
        None => return Ok(false),
    };
    let refs = payload.get("refs").and_then(JsonValue::as_object).cloned().unwrap_or_default();
    let mut field_values = fields.clone();
    resolve_remote_foreign_keys(&spec, &mut field_values, &refs, |object_type, ref_object_id| {
        find_local_id_by_object_id(sync_conn, object_type, ref_object_id)
    })?;

    let local_id = find_local_id_by_object_id(sync_conn, &change.object_type, &change.object_id)?;
    let conversation_id = match field_as_i64(&field_values, "conversation_id") {
        Some(id) => id,
        None => return Ok(false),
    };

    if let Some(local_id) = local_id {
        let current_conversation: Option<i64> = data_conn.query_row(
            "SELECT conversation_id FROM message WHERE id = ?1", params![local_id], |row| row.get(0),
        ).optional().map_err(|e| e.to_string())?;
        if current_conversation.is_some_and(|current| current != conversation_id) {
            // This identity already lives on a fork. Normal apply preserves that placement.
            return Ok(false);
        }
    }

    let routed = route_sync_branch(sync_conn, &data_conn, &mut field_values)?;
    if !routed && field_as_i64(&field_values, "parent_id").is_none() && field_as_string(&field_values, "parent_group_id").is_none() {
        return Ok(false);
    }

    // Conflict is an update of an existing sync_id, but we evaluate divergence against
    // *other* local messages / tip state (exclude the mapped local row).
    let input = gather_divergence_input(&data_conn, sync_conn, &field_values, local_id, true)?;
    if !routed && !divergence::detect_concurrent_message_divergence(&input) {
        return Ok(false);
    }

    let fork_point = resolve_sync_fork_point(
        &data_conn,
        sync_conn,
        conversation_id,
        input.remote_parent_id,
        input.remote_parent_group_id.as_deref(),
        local_id,
    )?;

    let forked_id = if routed {
        field_as_i64(&field_values, "conversation_id").expect("routed conversation")
    } else { fork_sync_conversation_in_db(data_conn, conversation_id, fork_point)? };
    map_conversation_identity(data_conn, sync_conn, forked_id)?;
    remember_sync_branch(sync_conn, conversation_id, &field_values, forked_id)?;

    // Keep local tip: detach this sync_id from the local row so scan will re-id it,
    // then insert the server payload into the forked conversation under the server sync_id.
    if let Some(existing_local_id) = local_id {
        sync_conn
            .execute(
                "DELETE FROM sync_object_map WHERE object_type = ?1 AND sync_id = ?2",
                params![change.object_type, change.object_id],
            )
            .map_err(|e| e.to_string())?;
        // Ensure orphaned local tip gets a fresh sync identity on next scan.
        let _ = ensure_object_id(
            sync_conn,
            "conversation.message",
            "message",
            existing_local_id,
        )?;
    }

    field_values.insert(
        "conversation_id".to_string(),
        JsonValue::Number(forked_id.into()),
    );
    let new_id = insert_row(&data_conn, &spec, &field_values)?;
    save_object_map(
        sync_conn,
        &change.object_type,
        spec.table,
        new_id,
        &change.object_id,
    )?;
    upsert_shadow_from_remote_with_fields(sync_conn, spec, change, &field_values)?;
    debug!(
        original_conversation_id = conversation_id,
        forked_conversation_id = forked_id,
        fork_point = ?fork_point,
        "Sync message conflict: kept local tip, applied server payload into fork"
    );
    Ok(true)
}

fn clear_missing_row_mapping(sync: &Connection, kind: &str, local_id: i64) -> Result<(), String> {
    for table in ["sync_object_alias", "sync_object_map"] {
        sync.execute(&format!("DELETE FROM {table} WHERE object_type=?1 AND local_id=?2"),
            params![kind, local_id]).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn apply_delete(
    sync_conn: &Connection,
    conn: &Connection,
    spec: &SyncTableSpec,
    change: &PullChange,
) -> Result<(), String> {
    // An obsolete merged identity can be tombstoned without deleting the row
    // still owned by its canonical identity.
    if sync_conn.execute(
        "DELETE FROM sync_object_alias WHERE object_type = ?1 AND sync_id = ?2",
        params![change.object_type, change.object_id],
    ).map_err(|e| e.to_string())? > 0 {
        return Ok(());
    }
    if let Some(local_id) = find_local_id_by_object_id(sync_conn, &change.object_type, &change.object_id)? {
        // A concurrent remote tombstone must not delete the copy the user kept on this device.
        let local_only = spec.object_type == personal_vault::OBJECT_TYPE && personal_vault::is_local_only(conn, local_id)?;
        if !local_only {
            let deleted = crate::db::cascade_delete::delete_tracked(conn, spec.table, local_id)
                .map_err(|e| format!("sync delete {} object={} local_id={local_id}: {e}", change.object_type, change.object_id))?;
            let tables = specs();
            for row in deleted {
                if let Some(child) = tables.iter().find(|candidate| candidate.table == row.table) {
                    clear_missing_row_mapping(sync_conn, child.object_type, row.id)?;
                }
            }
        }
        // 同步删除 object_map 映射：同 object_id 后续 upsert 时应重新 insert（对象复活），
        // 而不是命中这条指向已删除行的旧映射。
        sync_conn
            .execute(
                "DELETE FROM sync_object_map WHERE object_type = ?1 AND sync_id = ?2",
                params![change.object_type, change.object_id],
            )
            .map_err(|e| e.to_string())?;
        sync_conn.execute(
            "DELETE FROM sync_object_alias WHERE object_type = ?1 AND local_id = ?2",
            params![change.object_type, local_id],
        ).map_err(|e| e.to_string())?;
        return Ok(());
    }
    if !spec.natural_key_columns.is_empty() {
        let Some(values) = natural_values_for_object(sync_conn, spec.object_type, &change.object_id)? else { return Ok(()); };
        let where_clause = spec
            .natural_key_columns
            .iter()
            .map(|column| format!("{column} = ?"))
            .collect::<Vec<_>>()
            .join(" AND ");
        conn.execute(
            &format!("DELETE FROM {} WHERE {}", spec.table, where_clause),
            params_from_iter(values.iter()),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn update_row(
    conn: &Connection,
    spec: &SyncTableSpec,
    local_id: i64,
    fields: &Map<String, JsonValue>,
) -> Result<(), String> {
    let columns = existing_columns(conn, spec.table, spec.columns)?;
    let mut set_columns = Vec::new();
    let mut values = Vec::new();
    for column in columns {
        if column == "id" {
            continue;
        }
        if let Some(value) = fields.get(&column) {
            set_columns.push(format!("{column} = ?"));
            values.push(sql_value_from_json(value));
        }
    }
    if set_columns.is_empty() {
        return Ok(());
    }
    values.push(Value::Integer(local_id));
    let sql = format!("UPDATE {} SET {} WHERE id = ?", spec.table, set_columns.join(", "));
    let changed = conn.execute(&sql, params_from_iter(values.iter())).map_err(|e| e.to_string())?;
    if changed == 0 {
        return Err(format!("同步更新 {} local_id={local_id} 失败：映射对应的业务行不存在", spec.object_type));
    }
    Ok(())
}

fn insert_row(conn: &Connection, spec: &SyncTableSpec, fields: &Map<String, JsonValue>) -> Result<i64, String> {
    insert_row_inner(conn, spec, None, fields)
}

/// 按指定 id 插入（官方/内置种子行的确定性 id 对齐用）。
fn insert_row_with_id(
    conn: &Connection,
    spec: &SyncTableSpec,
    id: i64,
    fields: &Map<String, JsonValue>,
) -> Result<i64, String> {
    insert_row_inner(conn, spec, Some(id), fields)
}

fn insert_row_inner(
    conn: &Connection,
    spec: &SyncTableSpec,
    id: Option<i64>,
    fields: &Map<String, JsonValue>,
) -> Result<i64, String> {
    let columns = existing_columns(conn, spec.table, spec.columns)?;
    let mut insert_columns = Vec::new();
    let mut placeholders = Vec::new();
    let mut values = Vec::new();
    if id.is_some() && columns.iter().any(|c| c == "id") {
        insert_columns.push("id".to_string());
        placeholders.push("?".to_string());
        values.push(Value::Integer(id.unwrap()));
    }
    for column in columns {
        if column == "id" {
            continue;
        }
        if let Some(value) = fields.get(&column) {
            insert_columns.push(column);
            placeholders.push("?".to_string());
            values.push(sql_value_from_json(value));
        }
    }
    let sql = format!(
        "INSERT INTO {} ({}) VALUES ({})",
        spec.table,
        insert_columns.join(", "),
        placeholders.join(", ")
    );
    conn.execute(&sql, params_from_iter(values.iter())).map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

fn row_exists_by_id(conn: &Connection, spec: &SyncTableSpec, id: i64) -> Result<bool, String> {
    let found = conn
        .query_row(&format!("SELECT 1 FROM {} WHERE id = ?1", spec.table), params![id], |_| Ok(()))
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(found.is_some())
}


/// 内置父行下的子对象确定性 id：`official:{type}:{parent_sync_id}:{key…}`。
/// 仅当 unique_key 中的父 FK 已映射且为 official:* 时生成，使 A/B 对同一 builtin tool 推同一 object_id。
fn try_deterministic_child_object_id(
    sync_conn: &Connection,
    spec: &SyncTableSpec,
    raw_values: &HashMap<String, JsonValue>,
) -> Result<Option<String>, String> {
    if spec.unique_key_columns.is_empty() || spec.object_type == "conversation.butler_memory" {
        return Ok(None);
    }
    let mut parent_sync_id: Option<String> = None;
    let mut name_parts: Vec<String> = Vec::new();
    for column in spec.unique_key_columns {
        if let Some(fk) = spec.foreign_keys.iter().find(|fk| fk.column == *column) {
            let Some(local_fk) = raw_values.get(*column).and_then(JsonValue::as_i64) else {
                return Ok(None);
            };
            if is_provider_id_unset_sentinel(fk, local_fk) {
                name_parts.push("0".to_string());
                continue;
            }
            let Some(sync_id) = find_object_id(sync_conn, fk.object_type, local_fk)? else {
                return Ok(None);
            };
            if matches!(spec.object_type, "conversation.read_reply" | "conversation.read_group_reply") {
                return Ok(Some(format!("read:{}", hash_text(&sync_id))));
            }
            if spec.object_type == "conversation.butler_goal" {
                return Ok(Some(format!("goal:{}", hash_text(&sync_id))));
            }
            if spec.object_type == "assistant.skill" {
                let skill = raw_values.get("skill_identifier").and_then(JsonValue::as_str).ok_or("缺少 Skill 标识")?;
                return Ok(Some(format!("skill:{}", hash_text(&json!([sync_id,skill]).to_string()))));
            }
            if spec.object_type == "assistant.appearance" {
                return Ok(Some(format!("appearance:{}", hash_text(&sync_id))));
            }
            if !sync_id.starts_with("official:") {
                return Ok(None);
            }
            if parent_sync_id.is_none() {
                parent_sync_id = Some(sync_id);
            } else {
                name_parts.push(sync_id);
            }
        } else {
            let value = raw_values
                .get(*column)
                .ok_or_else(|| format!("unique key column {column} missing"))?;
            name_parts.push(
                value
                    .as_str()
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| value.to_string()),
            );
        }
    }
    let Some(parent) = parent_sync_id else {
        return Ok(None);
    };
    let legacy = if name_parts.is_empty() {
        format!("official:{}:{}", spec.object_type, parent)
    } else {
        format!("official:{}:{}:{}", spec.object_type, parent, name_parts.join(":"))
    };
    // Preserve all valid legacy IDs. Invalid/oversized keys use an unambiguous
    // tuple encoding before hashing so ':' in different parts cannot collide.
    let identity = serde_json::to_string(&(spec.object_type, parent, name_parts)).map_err(|e| e.to_string())?;
    Ok(Some(if valid_sync_id(&legacy) { legacy } else { format!("child-sha256:{}", hash_text(&identity)) }))
}

/// 远端 sync_id 获胜：清掉占用该 sync_id 的旧映射，再按 local_id upsert。
fn remap_sync_object_map(
    conn: &Connection,
    object_type: &str,
    local_table: &str,
    local_id: i64,
    sync_id: &str,
) -> Result<(), String> {
    if find_object_id(conn, object_type, local_id)?.as_deref() == Some(sync_id) {
        return Ok(());
    }
    conn.execute_batch("SAVEPOINT remap_object").map_err(|err| err.to_string())?;
    let result = remap_object_inner(conn, object_type, local_table, local_id, sync_id);
    persistence::finish_savepoint(conn, "remap_object", result)
}

fn remap_object_inner(conn: &Connection, object_type: &str, local_table: &str, local_id: i64, sync_id: &str) -> Result<(), String> {
    conn.execute(
        "INSERT OR REPLACE INTO sync_object_alias (object_type, sync_id, local_id)
         SELECT object_type, sync_id, local_id FROM sync_object_map
         WHERE object_type = ?1 AND local_id = ?2 AND sync_id != ?3",
        params![object_type, local_id, sync_id],
    ).map_err(|e| e.to_string())?;
    conn.execute(
        "DELETE FROM sync_object_alias WHERE object_type = ?1 AND sync_id = ?2",
        params![object_type, sync_id],
    ).map_err(|e| e.to_string())?;
    conn.execute(
        "DELETE FROM sync_object_map WHERE sync_id = ?1",
        params![sync_id],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO sync_object_map (object_type, local_table, local_id, sync_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(object_type, local_id) DO UPDATE SET sync_id = excluded.sync_id",
        params![object_type, local_table, local_id, sync_id, now_string()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn is_unique_constraint_error(err: &str) -> bool {
    err.to_ascii_lowercase().contains("unique constraint failed")
}

fn find_row_by_unique_key(
    conn: &Connection,
    spec: &SyncTableSpec,
    fields: &Map<String, JsonValue>,
) -> Result<Option<i64>, String> {
    if spec.unique_key_columns.is_empty() {
        return Ok(None);
    }
    let where_clause = spec
        .unique_key_columns
        .iter()
        .map(|column| format!("{column} = ?"))
        .collect::<Vec<_>>()
        .join(" AND ");
    let mut where_values = Vec::new();
    for column in spec.unique_key_columns {
        let value = fields
            .get(*column)
            .ok_or_else(|| format!("unique key column {column} missing"))?;
        where_values.push(sql_value_from_json(value));
    }
    conn.query_row(
        &format!("SELECT id FROM {} WHERE {}", spec.table, where_clause),
        params_from_iter(where_values.iter()),
        |row| row.get::<_, i64>(0),
    )
    .optional()
    .map_err(|e| e.to_string())
}

/// 按 unique_key_columns find-or-insert，并把 sync_object_map 重映射为远端 sync_id。
fn upsert_by_unique_key(
    sync_conn: &Connection,
    data_conn: &Connection,
    spec: &SyncTableSpec,
    remote_sync_id: &str,
    fields: &Map<String, JsonValue>,
) -> Result<(), String> {
    if let Some(existing_id) = find_row_by_unique_key(data_conn, spec, fields)? {
        update_row(data_conn, spec, existing_id, fields)?;
        remap_sync_object_map(
            sync_conn,
            spec.object_type,
            spec.table,
            existing_id,
            remote_sync_id,
        )?;
        return Ok(());
    }
    match insert_row(data_conn, spec, fields) {
        Ok(new_id) => {
            remap_sync_object_map(
                sync_conn,
                spec.object_type,
                spec.table,
                new_id,
                remote_sync_id,
            )?;
            Ok(())
        }
        Err(err) if is_unique_constraint_error(&err) => {
            let existing_id = find_row_by_unique_key(data_conn, spec, fields)?.ok_or_else(|| {
                format!(
                    "UNIQUE conflict on {} but row not found by unique key",
                    spec.table
                )
            })?;
            update_row(data_conn, spec, existing_id, fields)?;
            remap_sync_object_map(
                sync_conn,
                spec.object_type,
                spec.table,
                existing_id,
                remote_sync_id,
            )?;
            Ok(())
        }
        Err(err) => Err(err),
    }
}

fn upsert_natural_row(
    conn: &Connection,
    spec: &SyncTableSpec,
    fields: &Map<String, JsonValue>,
) -> Result<(), String> {
    let where_clause = spec
        .natural_key_columns
        .iter()
        .map(|column| format!("{column} = ?"))
        .collect::<Vec<_>>()
        .join(" AND ");
    let mut where_values = Vec::new();
    for column in spec.natural_key_columns {
        let value = fields
            .get(*column)
            .ok_or_else(|| format!("natural key column {column} missing"))?;
        where_values.push(sql_value_from_json(value));
    }
    let existing_id = conn
        .query_row(
            &format!("SELECT id FROM {} WHERE {}", spec.table, where_clause),
            params_from_iter(where_values.iter()),
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some(id) = existing_id {
        update_row(conn, spec, id, fields)
    } else {
        let _ = insert_row(conn, spec, fields)?;
        Ok(())
    }
}

fn load_pending_outbox(app_handle: &AppHandle, limit: i64) -> Result<Vec<(i64, PushEvent)>, String> {
    let conn = open_sync_db(app_handle)?;
    conn.execute("UPDATE sync_outbox SET status='pending',next_retry_at=NULL WHERE status='failed'
         AND outcome_known=1 AND sent_once=0 AND last_error IN (?1,?2) AND next_retry_at<=?3",
        params![QUOTA_REACHED,"该对象更新过于频繁，请稍后重试",Utc::now().timestamp()]).map_err(|e|e.to_string())?;
    let state = load_secret_state(app_handle)?;
    vault_sync::discard_obsolete_outbox(&conn, state.ready_key())?;
    if state.ready_key().is_some() {
        let _lock = vault::LOCK.lock().map_err(|_| "凭据库锁已损坏")?;
        let db = SystemDatabase::new(app_handle).map_err(|e| e.to_string())?;
        personal_vault::reconcile_withdrawals(&conn, &db.conn)?;
    }
    load_outbox_from_db_with_secret_readiness(&conn, limit, false, state.ready_key().is_some())
}

fn load_pending_outbox_from_db(conn: &Connection, limit: i64) -> Result<Vec<(i64, PushEvent)>, String> {
    load_outbox_from_db(conn, limit, false)
}

fn load_outbox_from_db(conn: &Connection, limit: i64, bootstrap_only: bool) -> Result<Vec<(i64, PushEvent)>, String> {
    // Bootstrap recovery must replay already-attempted ciphertext even while locked.
    load_outbox_from_db_with_secret_readiness(conn, limit, bootstrap_only, true)
}

fn load_outbox_from_db_with_secret_readiness(
    conn: &Connection,
    limit: i64,
    bootstrap_only: bool,
    secrets_ready: bool,
) -> Result<Vec<(i64, PushEvent)>, String> {
    let rank_sql = specs().iter().enumerate().map(|(rank, spec)|
        format!("WHEN '{}' THEN {rank}", spec.object_type)).collect::<Vec<_>>().join(" ");
    let order_sql = format!("CASE object_type {rank_sql} ELSE 999 END");
    let filter = if bootstrap_only {
        "sent_once=1 AND outcome_known=0 AND status IN ('pending','pushing','failed') AND event_id IN (SELECT event_id FROM sync_bootstrap_attempt)"
    } else { "status = 'pending'" };
    // Sort only IDs. Stop parsing payloads as soon as enough eligible rows have
    // been found, without applying LIMIT before the dependency check.
    let mut stmt = conn
        .prepare(
            &format!("SELECT id
             FROM sync_outbox
             WHERE ({filter})
               AND (?2 OR object_type NOT IN (?3, ?4, ?5))
               AND ({bootstrap_only} OR NOT EXISTS (SELECT 1 FROM sync_outbox earlier
                   WHERE earlier.object_type = sync_outbox.object_type
                     AND earlier.object_id = sync_outbox.object_id
                     AND earlier.id < sync_outbox.id AND earlier.status IN ('pending', 'pushing', 'failed')))
               AND ({bootstrap_only} OR sync_outbox.object_type != 'assistant.model'
                    OR sync_outbox.object_id != '{quick_model_id}' OR NOT EXISTS (
                        SELECT 1 FROM sync_outbox legacy JOIN sync_object_alias alias
                        ON alias.object_type=legacy.object_type AND alias.sync_id=legacy.object_id
                        JOIN sync_object_map canonical ON canonical.object_type=alias.object_type AND canonical.local_id=alias.local_id
                        WHERE canonical.sync_id='{quick_model_id}' AND legacy.sent_once=1 AND legacy.outcome_known=0
                        AND legacy.status IN ('pending','pushing','failed')))
               AND (operation='delete' OR object_type NOT IN ('llm.provider_secret','mcp.vault_secret','vault.entry') OR NOT EXISTS (
                   SELECT 1 FROM sync_outbox key_event WHERE key_event.object_type='system.feature_config'
                   AND json_valid(key_event.payload_json) AND json_extract(key_event.payload_json,'$.fields.feature_code')='data_sync_secret'
                   AND key_event.status IN ('pending','pushing','failed')))
               AND ({bootstrap_only} OR next_retry_at IS NULL OR next_retry_at <= ?1)
             ORDER BY CASE WHEN object_type='system.feature_config' AND json_valid(payload_json)
                 AND json_extract(payload_json,'$.fields.feature_code')='data_sync_secret' THEN -1
                 WHEN operation = 'delete' THEN 1000 - ({order_sql}) ELSE {order_sql} END, id",
                 quick_model_id = quick_assistant::MODEL_ID),
        )
        .map_err(|e| e.to_string())?;
    // Qualify the child's JSON: an unqualified payload_json inside NOT EXISTS
    // can bind to parent instead. CROSS JOIN keeps the reference list outermost.
    let mut ready = conn.prepare(
        "SELECT id, event_id, object_type, object_id, operation, payload_json, base_version, local_version, created_at
         FROM sync_outbox child WHERE child.id=?1
         AND (child.sent_once=1 OR child.object_type NOT IN ('mcp.server','mcp.server_tool','assistant.mcp_config','assistant.mcp_tool_config')
             OR NOT EXISTS (SELECT 1 FROM sync_dead_letter blocked
                WHERE blocked.object_type IN ('mcp.server','mcp.server_tool') AND blocked.object_id LIKE 'official:mcp.server%'
                    AND (blocked.object_id=child.object_id
                    OR blocked.object_id IN (SELECT value FROM json_each(CASE WHEN json_valid(child.payload_json) THEN child.payload_json END,'$.refs')))))
         AND (?2 OR NOT EXISTS (
             SELECT 1 FROM json_each(CASE WHEN json_valid(child.payload_json) THEN child.payload_json END, '$.refs') ref
             CROSS JOIN sync_outbox parent INDEXED BY idx_sync_outbox_dependency ON parent.object_id=ref.value
             WHERE parent.operation='upsert' AND parent.status IN ('pending','pushing','failed')
               AND parent.object_id != child.object_id))"
    ).map_err(|e| e.to_string())?;
    let mut raw_rows = Vec::new();
    {
        let mut candidates = stmt.query(params![Utc::now().timestamp(), secrets_ready, secrets::OBJECT_TYPE,
            vault::OBJECT_TYPE, personal_vault::OBJECT_TYPE]).map_err(|e| e.to_string())?;
        while (raw_rows.len() as i64) < limit {
            let Some(candidate) = candidates.next().map_err(|e| e.to_string())? else { break };
            let id: i64 = candidate.get(0).map_err(|e| e.to_string())?;
            let eligible = ready.query_row(params![id, bootstrap_only], |row| Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<i64>>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, String>(8)?,
            ))).optional().map_err(|e| e.to_string())?;
            if let Some(row) = eligible {
                raw_rows.push(row);
            }
        }
    }

    let mut events = Vec::with_capacity(raw_rows.len());
    for (id, event_id, object_type, object_id, operation, payload_json, base_version, local_version, created_at) in raw_rows
    {
        let payload = match payload_json.as_deref() {
            Some(raw) => match serde_json::from_str::<JsonValue>(raw) {
                Ok(value) => Some(value),
                Err(err) => {
                    // 损坏的 payload 不能静默当 None 推上去（upsert 会变空数据）：
                    // 记失败并跳过该事件，由退避/人工重试处理。
                    let message = format!("outbox event {event_id} payload 反序列化失败: {err}");
                    warn!(event_id = %event_id, "Skipping outbox event with corrupt payload");
                    record_event_failure(&conn, id, &message)?;
                    continue;
                }
            },
            None => None,
        };
        if ![event_id.as_str(), object_type.as_str(), object_id.as_str()].iter().all(|v| valid_sync_id(v)) {
            conn.execute("UPDATE sync_outbox SET status='failed', outcome_known=1, last_error=?2 WHERE id=?1",
                params![id, format!("同步 ID 不符合协议（1–128 ASCII 字符）: {object_type}/{object_id}, event={event_id}")]).map_err(|e| e.to_string())?;
            continue;
        }
        events.push((
            id,
            PushEvent {
                event_id,
                object_type,
                object_id,
                operation,
                payload,
                base_version,
                local_version,
                created_at,
                client_schema_version: CLIENT_SCHEMA_VERSION,
                object_schema_version: 1,
            },
        ));
    }
    Ok(events)
}

fn prepare_push_batch(app: &AppHandle, events: &[(i64, PushEvent)]) -> Result<Vec<(i64, PushEvent)>, String> {
    if !events.iter().any(|(_, event)| event.object_type == personal_vault::OBJECT_TYPE) {
        let sync = open_sync_db(app)?;
        if events.iter().any(|(_, event)| matches!(event.object_type.as_str(),
            "mcp.server" | "mcp.server_tool" | "assistant.mcp_config" | "assistant.mcp_tool_config")) {
            return prepare_existing_events(&sync, events);
        }
        mark_events_pushing_in_db(&sync, events)?;
        return Ok(events.to_vec());
    }
    // Serialize the last metadata check and dispatch marker with the user's opt-out. Do not hold
    // this lock over HTTP: an already-dispatched request must be acknowledged, then withdrawn.
    let _lock = vault::LOCK.lock().map_err(|_| "凭据库锁已损坏")?;
    let sync = open_sync_db(app)?;
    let db = SystemDatabase::new(app).map_err(|e| e.to_string())?;
    prepare_vault_push_batch_in_db(&sync, &db.conn, events)
}

fn prepare_vault_push_batch_in_db(sync: &Connection, data: &Connection, events: &[(i64, PushEvent)]) -> Result<Vec<(i64, PushEvent)>, String> {
    personal_vault::reconcile_withdrawals(sync, data)?;
    prepare_existing_events(sync, events)
}

fn prepare_existing_events(sync: &Connection, events: &[(i64, PushEvent)]) -> Result<Vec<(i64, PushEvent)>, String> {
    let mut prepared = Vec::new();
    for (id, event) in events {
        let exists: bool = sync.query_row("SELECT EXISTS(SELECT 1 FROM sync_outbox WHERE id=?1 AND event_id=?2)",
            params![id, event.event_id], |r| r.get(0)).map_err(|e| e.to_string())?;
        if exists { prepared.push((*id, event.clone())); }
    }
    mark_events_pushing_in_db(sync, &prepared)?;
    Ok(prepared)
}

fn mark_events_pushing_in_db(conn: &Connection, events: &[(i64, PushEvent)]) -> Result<(), String> {
    conn.execute_batch("SAVEPOINT mark_sync_attempt").map_err(|e| e.to_string())?;
    let result = (|| {
        for (id, event) in events {
            if get_sync_meta(conn, "bootstrap_origin")?.is_some() {
                conn.execute("INSERT OR IGNORE INTO sync_bootstrap_attempt VALUES (?1)", params![event.event_id]).map_err(|e| e.to_string())?;
            }
            conn.execute("UPDATE sync_outbox SET status='pushing', sent_once=1, outcome_known=0 WHERE id=?1", params![id]).map_err(|e| e.to_string())?;
        }
        Ok(())
    })();
    persistence::finish_savepoint(conn, "mark_sync_attempt", result)
}

/// 推送失败按 retry_count 指数退避。已发送且结果未知的事件不能因重试次数耗尽被丢弃。
const MAX_EVENT_RETRY_COUNT: i64 = 10;
const MAX_RETRY_BACKOFF_SECS: i64 = 300;

fn compute_next_retry_at(retry_count: i64) -> i64 {
    let backoff = (1i64 << retry_count.clamp(0, 8)).min(MAX_RETRY_BACKOFF_SECS);
    Utc::now().timestamp() + backoff
}

/// 记录一次失败：已发送事件持续 pending；未发送的本地准备失败达到上限转 failed。
fn record_event_failure(conn: &Connection, id: i64, error: &str) -> Result<(), String> {
    let (retry_count, sent_once): (i64, bool) = conn
        .query_row("SELECT retry_count, sent_once FROM sync_outbox WHERE id = ?1", params![id], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|e| e.to_string())?;
    let next_retry_count = retry_count + 1;
    let (status, next_retry_at): (&str, Option<i64>) = if next_retry_count >= MAX_EVENT_RETRY_COUNT && !sent_once {
        ("failed", None)
    } else {
        ("pending", Some(compute_next_retry_at(next_retry_count)))
    };
    conn.execute(
        "UPDATE sync_outbox
         SET status = ?2, retry_count = ?3, last_error = ?4, next_retry_at = ?5
         WHERE id = ?1",
        params![id, status, next_retry_count, error, next_retry_at],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn mark_events_failed(
    app_handle: &AppHandle,
    events: &[(i64, PushEvent)],
    error: &str,
) -> Result<(), String> {
    let conn = open_sync_db(app_handle)?;
    for (id, _) in events {
        record_event_failure(&conn, *id, error)?;
    }
    Ok(())
}

/// Mark one outbox row failed immediately (no backoff retry) — used for inherent
/// oversized payloads that will keep hitting 413.
fn mark_event_failed_permanent(app_handle: &AppHandle, id: i64, error: &str) -> Result<(), String> {
    let conn = open_sync_db(app_handle)?;
    conn.execute(
        "UPDATE sync_outbox
         SET status = 'failed', outcome_known = 1, retry_count = retry_count + 1, last_error = ?2, next_retry_at = NULL
         WHERE id = ?1",
        params![id, error],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn reset_pushing_events(app_handle: &AppHandle) -> Result<(), String> {
    let conn = open_sync_db(app_handle)?;
    conn.execute(
        "UPDATE sync_outbox
         SET status = 'pending', last_error = NULL
         WHERE status = 'pushing' OR (status = 'failed' AND sent_once = 1 AND outcome_known = 0)",
        [],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn reset_failed_events(app_handle: &AppHandle) -> Result<usize, String> {
    let conn = open_sync_db(app_handle)?;
    reset_failed_events_inner(&conn)
}

/// 仅未发送事件可以刷新基线；已尝试事件必须保留原始内容和基线，
/// 否则重试可能把旧内容当成基于最新版本的编辑覆盖到服务器。
fn reset_failed_events_inner(conn: &Connection) -> Result<usize, String> {
    conn.execute(
        "UPDATE sync_outbox
         SET base_version = CASE WHEN sent_once = 0 THEN COALESCE((
                 SELECT s.server_version FROM sync_shadow s
                 WHERE s.object_type = sync_outbox.object_type
                   AND s.object_id = sync_outbox.object_id
             ), base_version) ELSE base_version END,
             status = 'pending',
             last_error = NULL,
             next_retry_at = NULL
         WHERE status = 'failed' AND provider_conflict_version IS NULL",
        [],
    )
    .map_err(|e| e.to_string())
}

/// push ack 后更新 shadow：upsert 刷新版本与哈希；delete 置墓碑（保留行供删除检测去重）
/// 并清理 object_map，使同 object_id 的后续 upsert 走重新 insert（对象复活）。
fn apply_ack_to_shadow(
    conn: &Connection,
    object_type: &str,
    object_id: &str,
    server_version: i64,
    server_seq: i64,
    operation: &str,
    payload_hash: &str,
) -> Result<(), String> {
    let newer: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sync_shadow WHERE object_type = ?1 AND object_id = ?2 AND server_version > ?3)",
        params![object_type, object_id, server_version], |row| row.get(0),
    ).map_err(|e| e.to_string())?;
    if newer { return Ok(()); }
    if operation == "delete" {
        let now = now_string();
        conn.execute(
            "INSERT INTO sync_shadow (object_type, object_id, server_version, payload_hash, deleted_at, updated_at, server_seq)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6)
             ON CONFLICT(object_type, object_id)
             DO UPDATE SET server_version = excluded.server_version,
                           deleted_at = excluded.deleted_at,
                           updated_at = excluded.updated_at,
                           server_seq = MAX(sync_shadow.server_seq, excluded.server_seq)",
            params![object_type, object_id, server_version, payload_hash, now, server_seq],
        )
        .map_err(|e| e.to_string())?;
        // The user may have re-enabled an entry while its withdrawal was in flight. Its queued
        // restore still uses this identity; dropping the mapping would create a second upload ID.
        let restoring_vault = object_type == personal_vault::OBJECT_TYPE && conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_outbox WHERE object_type=?1 AND object_id=?2
             AND operation='upsert' AND status IN ('pending','pushing','failed'))",
            params![object_type, object_id], |r| r.get::<_, bool>(0),
        ).map_err(|e| e.to_string())?;
        if restoring_vault { return Ok(()); }
        conn.execute(
            "DELETE FROM sync_object_alias WHERE object_type = ?1 AND local_id IN
             (SELECT local_id FROM sync_object_map WHERE object_type = ?1 AND sync_id = ?2)",
            params![object_type, object_id],
        ).map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM sync_object_alias WHERE object_type = ?1 AND sync_id = ?2
             AND NOT (object_type='assistant.model' AND local_id IN
                 (SELECT local_id FROM sync_object_map WHERE object_type='assistant.model' AND sync_id=?3))",
            params![object_type, object_id, quick_assistant::MODEL_ID],
        ).map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM sync_object_map WHERE object_type = ?1 AND sync_id = ?2",
            params![object_type, object_id],
        )
        .map_err(|e| e.to_string())?;
        return Ok(());
    }
    conn.execute(
        "INSERT INTO sync_shadow (object_type, object_id, server_version, payload_hash, deleted_at, updated_at, server_seq)
         VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6)
         ON CONFLICT(object_type, object_id)
         DO UPDATE SET server_version = excluded.server_version,
                       payload_hash = excluded.payload_hash,
                       deleted_at = NULL,
                       updated_at = excluded.updated_at,
                           server_seq = MAX(sync_shadow.server_seq, excluded.server_seq)",
        params![object_type, object_id, server_version, payload_hash, now_string(), server_seq],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn consume_accepted_event(conn: &Connection, id: i64, event: &PushEvent, ack: &AcceptedEvent) -> Result<(), String> {
    if ack.object_type != event.object_type || ack.object_id != event.object_id || ack.event_id != event.event_id {
        return Err(format!("同步 ACK 身份不匹配: event={}", event.event_id));
    }
    conn.execute_batch("SAVEPOINT consume_sync_ack").map_err(|e| e.to_string())?;
    let result = (|| {
        let hash = sync_payload_hash(conn, event.payload.as_ref())?;
        apply_ack_to_shadow(conn, &ack.object_type, &ack.object_id, ack.server_version,
            ack.server_seq, &event.operation, &hash)?;
        if vault_sync::encrypted_type(&event.object_type) {
            secrets::remember_accepted_push(conn, event, ack)?;
        }
        conn.execute("DELETE FROM sync_outbox WHERE id=?1 AND event_id=?2", params![id, ack.event_id]).map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM sync_bootstrap_attempt WHERE event_id=?1", params![ack.event_id]).map_err(|e| e.to_string())?;
        conn.execute("UPDATE sync_outbox SET base_version=MAX(COALESCE(base_version,0),?3)
            WHERE object_type=?1 AND object_id=?2 AND status IN ('pending','failed') AND sent_once=0",
            params![ack.object_type, ack.object_id, ack.server_version]).map_err(|e| e.to_string())?;
        Ok(())
    })();
    persistence::finish_savepoint(conn, "consume_sync_ack", result)
}

// Check every outcome before any local mutation. Missing results are unknown
// transport outcomes; fail this attempt so bootstrap recovery cannot spin.
fn validate_push_response(events: &[(i64, PushEvent)], response: &PushResponse) -> Result<(), String> {
    let by_event_id: HashMap<&str, &(i64, PushEvent)> =
        events.iter().map(|item| (item.1.event_id.as_str(), item)).collect();
    let mut response_ids = HashSet::new();
    for event_id in response.accepted.iter().map(|item| item.event_id.as_str())
        .chain(response.rejected.iter().map(|item| item.event_id.as_str()))
        .chain(response.conflicts.iter().map(|item| item.event_id.as_str())) {
        if !by_event_id.contains_key(event_id) {
            return Err(format!("同步服务器返回未提交事件结果: {event_id}"));
        }
        if !response_ids.insert(event_id.to_string()) {
            return Err(format!("同步服务器重复返回事件结果: {event_id}"));
        }
    }
    for accepted in &response.accepted {
        let (_, event) = by_event_id[accepted.event_id.as_str()];
        if accepted.object_type != event.object_type || accepted.object_id != event.object_id {
            return Err(format!("同步 ACK 身份不匹配: event={}", accepted.event_id));
        }
    }
    for conflict in &response.conflicts {
        let (_, event) = by_event_id[conflict.event_id.as_str()];
        if conflict.object_type != event.object_type || conflict.object_id != event.object_id {
            return Err(format!("同步冲突身份不匹配: event={}", conflict.event_id));
        }
    }
    if response_ids.len() != events.len() {
        return Err(format!("同步服务器响应缺少 {} 条事件结果", events.len() - response_ids.len()));
    }
    Ok(())
}

const QUOTA_REACHED: &str = "云端容量不足，变更保留在本机";

async fn handle_push_response(
    app_handle: &AppHandle,
    events: &[(i64, PushEvent)],
    response: PushResponse,
) -> Result<usize, String> {
    let mut resolved_object_types = HashSet::new();
    let result = (|| {
    let conn = open_sync_db(app_handle)?;
    let by_event_id: HashMap<&str, &(i64, PushEvent)> =
        events.iter().map(|item| (item.1.event_id.as_str(), item)).collect();
    for accepted in response.accepted {
        if let Some((id, event)) = by_event_id.get(accepted.event_id.as_str()) {
            consume_accepted_event(&conn, *id, event, &accepted)?;
        }
    }

    let mut rejected_count = 0;
    let mut latest_failure: Option<String> = None;

    for rejected in response.rejected {
        if let Some((id, _)) = by_event_id.get(rejected.event_id.as_str()) {
            rejected_count += 1;
            latest_failure = Some(rejected.reason.clone());
            if rejected.reason == QUOTA_REACHED || rejected.reason == "该对象更新过于频繁，请稍后重试" {
                // A definitive quota refusal can be superseded by a smaller
                // local edit or a delete. Retry otherwise, without a busy loop.
                conn.execute("UPDATE sync_outbox SET status='failed', sent_once=0, outcome_known=1,
                    last_error=?2, next_retry_at=?3 WHERE id=?1",
                    params![id,rejected.reason,Utc::now().timestamp()+300]).map_err(|e|e.to_string())?;
                continue;
            }
            conn.execute(
                "UPDATE sync_outbox
                 SET status = 'failed', outcome_known = 1, retry_count = retry_count + 1, last_error = ?2
                 WHERE id = ?1",
                params![id, rejected.reason],
            )
            .map_err(|e| e.to_string())?;
        }
    }

    let mut conflict_resolved = 0usize;
    let mut conflict_failures = 0usize;
    for conflict in response.conflicts {
        if let Some((id, event)) = by_event_id.get(conflict.event_id.as_str()) {
            let equivalent = event.operation == conflict.server_operation
                && sync_payload_hash(&conn, event.payload.as_ref())? == sync_payload_hash(&conn, conflict.server_payload.as_ref())?;
            let already_applied: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sync_shadow WHERE object_type = ?1 AND object_id = ?2 AND server_version >= ?3)",
                params![conflict.object_type, conflict.object_id, conflict.server_version], |row| row.get(0),
            ).map_err(|e| e.to_string())?;
            // 远端赢：把服务端版本按 pull 语义落地到本地，然后删除该 outbox 事件
            // （冲突已解决，无需重试；本地未推送修改被服务端版本覆盖）。
            let pseudo_change = PullChange {
                seq: 0,
                event_id: conflict.event_id.clone(),
                // 与本机 device_id（UUID）永不相等，确保 apply_change 走远端应用路径
                device_id: "server-conflict".to_string(),
                object_type: conflict.object_type.clone(),
                object_id: conflict.object_id.clone(),
                operation: conflict.server_operation.clone(),
                version: conflict.server_version,
                payload: conflict.server_payload.clone(),
                deleted_at: if conflict.server_operation == "delete" {
                    Some(now_string())
                } else {
                    None
                },
                created_at: now_string(),
            };
            let builtin_conflict = builtin_identity::is_builtin_event(event);
            if builtin_conflict { builtin_identity::mark_conflict(&conn, &pseudo_change)?; }
            let apply_result = match try_fork_message_conflict_instead_of_overwrite(
                app_handle,
                &conn,
                &pseudo_change,
            ) {
                Ok(true) => Ok(()),
                Ok(false) => apply_change(app_handle, &conn, &pseudo_change, ""),
                Err(err) => Err(err),
            };
            match apply_result {
                Ok(()) => {
                    resolved_object_types.insert(conflict.object_type.clone());
                    conn.execute("DELETE FROM sync_outbox WHERE id = ?1", params![id])
                        .map_err(|e| e.to_string())?;
                    if builtin_conflict && !already_applied { schedule_sync_after_local_change(app_handle); }
                    if !equivalent && !already_applied { conflict_resolved += 1; }
                }
                Err(err) => {
                    if (builtin_conflict || matches!(event.object_type.as_str(), "mcp.server_tool" | "assistant.mcp_config" | "assistant.mcp_tool_config"))
                        && builtin_identity::park_conflict(&conn, &pseudo_change, &err)? {
                        continue;
                    }
                    // 落地失败（如依赖未就绪）：标 failed 等待重试，保留已发送事件的基线。
                    // 服务器变更后续也会经 pull 正常下发。
                    if let Some(message) = park_legacy_provider_conflict(&conn, *id, event, &pseudo_change, &err)? {
                        latest_failure = Some(message);
                        conflict_failures += 1;
                        continue;
                    }
                    let message = format!("冲突落地失败: {err}");
                    latest_failure = Some(message.clone());
                    conflict_failures += 1;
                    record_event_failure(&conn, *id, &message)?;
                }
            }
        }
    }
    if rejected_count + conflict_failures > 0 {
        return Err(format!(
            "同步服务器拒绝 {} 条，冲突落地失败 {} 条；最近原因：{}",
            rejected_count, conflict_failures,
            latest_failure.unwrap_or_else(|| "未提供原因".to_string())
        ));
    }
    Ok(conflict_resolved)
    })();
    let notification = emit_sync_domain_events(app_handle, &resolved_object_types).await;
    match (result, notification) {
        (Err(error), Err(notify)) => Err(format!("{error}; {notify}")),
        (Err(error), _) | (_, Err(error)) => Err(error),
        (Ok(count), Ok(())) => Ok(count),
    }
}

fn park_legacy_provider_conflict(
    conn: &Connection, id: i64, event: &PushEvent, remote: &PullChange, error: &str,
) -> Result<Option<String>, String> {
    let Some(fields) = remote.payload.as_ref().and_then(|p| p["fields"].as_object()) else { return Ok(None) };
    if event.operation != "upsert" || remote.operation != "upsert" ||
        !error.starts_with(&format!("远端变更缺少外键引用: {}.value_provider_id", event.object_type)) ||
        embedded_provider_value(&event.object_type, fields).is_none() {
        return Ok(None);
    }
    let key = fields.get("key").or_else(|| fields.get("name"))
        .and_then(JsonValue::as_str).unwrap_or(&event.object_type);
    let message = format!("模型设置 {key} 的远端版本 {} 缺少可确认的供应商，请更改模型选择或清空后保存。", remote.version);
    conn.execute("UPDATE sync_outbox SET status='failed', outcome_known=1, last_error=?2,
        next_retry_at=NULL, provider_conflict_version=?3 WHERE id=?1",
        params![id, message, remote.version]).map_err(|e| e.to_string())?;
    Ok(Some(message))
}

/// Device-local FK numbers are transport hints only. refs carry identity.
fn sync_payload_hash(conn: &Connection, payload: Option<&JsonValue>) -> Result<String, String> {
    let mut payload = payload.cloned().unwrap_or(JsonValue::Null);
    if let Some(refs) = payload.get("refs").and_then(JsonValue::as_object).cloned() {
        for (column, reference) in refs {
            if let Some(fields) = payload.get_mut("fields").and_then(JsonValue::as_object_mut) {
                if column == "value_provider_id" {
                    // Retain the model code: only the provider suffix is device-local.
                    let value = fields.get("value").and_then(JsonValue::as_str).unwrap_or("");
                    let normalized = value.rsplit_once("%%").map(|(model, _)| format!("{model}%%@ref"))
                        .unwrap_or_else(|| "@ref".into());
                    fields.insert("value".into(), json!(normalized));
                } else {
                    fields.insert(column.clone(), JsonValue::Null);
                }
            }
            // Resolve known aliases to the local canonical identity for comparisons.
            if let Some(remote_id) = reference.as_str() {
                let canonical: Option<String> = conn.query_row(
                    "SELECT m.sync_id FROM sync_object_alias a JOIN sync_object_map m
                     ON m.object_type = a.object_type AND m.local_id = a.local_id
                     WHERE a.sync_id = ?1 LIMIT 1",
                    params![remote_id], |row| row.get(0),
                ).optional().map_err(|e| e.to_string())?;
                if let Some(canonical) = canonical {
                    if let Some(refs) = payload.get_mut("refs").and_then(JsonValue::as_object_mut) {
                        refs.insert(column, json!(canonical));
                    }
                }
            }
        }
    }
    serde_json::to_string(&payload).map(|text| hash_text(&text)).map_err(|e| e.to_string())
}

fn remote_change_already_applied(conn: &Connection, change: &PullChange) -> Result<bool, String> {
    let version: Option<i64> = conn.query_row(
        "SELECT server_version FROM sync_shadow WHERE object_type = ?1 AND object_id = ?2",
        params![change.object_type, change.object_id], |row| row.get(0),
    ).optional().map_err(|e| e.to_string())?;
    if version.is_some_and(|version| version >= change.version) { return Ok(true); }
    if change.object_type == "mcp.server" && change.operation == "upsert" && version.is_none()
        && parse_official_object_id(&change.object_id, "mcp.server").is_some() { return Ok(false); }
    if let Some(local_id) = find_local_id_by_object_id(conn, &change.object_type, &change.object_id)? {
        return remote_row_change_is_stale(conn, change, local_id);
    }
    Ok(false)
}

/// Versions belong to individual UUIDs. Merged UUIDs can only be ordered by server sequence.
fn remote_row_change_is_stale(conn: &Connection, change: &PullChange, local_id: i64) -> Result<bool, String> {
    if change.seq <= 0 { return Ok(false); }
    if change.object_type == "assistant.model" && change.object_id == quick_assistant::MODEL_ID {
        return Ok(false); // Only the fixed identity's own version orders its updates.
    }
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sync_shadow s WHERE s.object_type = ?1 AND s.server_seq >= ?3
         AND s.object_id IN (SELECT sync_id FROM sync_object_map WHERE object_type = ?1 AND local_id = ?2
             UNION SELECT sync_id FROM sync_object_alias WHERE object_type = ?1 AND local_id = ?2))",
        params![change.object_type, local_id, change.seq], |row| row.get(0),
    ).map_err(|e| e.to_string())
}

fn upsert_shadow_from_remote(conn: &Connection, change: &PullChange) -> Result<(), String> {
    let payload_hash = sync_payload_hash(conn, change.payload.as_ref())?;
    upsert_shadow_from_remote_with_hash(conn, change, payload_hash)
}

/// Store the shadow hash after remote foreign keys have been resolved locally.
///
/// A soft reference can legitimately be absent on this device. In that case
/// `resolve_remote_foreign_keys` clears the local FK and the local scanner
/// omits the reference from its payload. Hashing the untouched remote payload
/// would retain the missing ref and make the next scan upload an unchanged row.
fn upsert_shadow_from_remote_with_fields(
    conn: &Connection,
    spec: &SyncTableSpec,
    change: &PullChange,
    resolved_fields: &Map<String, JsonValue>,
) -> Result<(), String> {
    let Some(payload) = change.payload.as_ref() else {
        return upsert_shadow_from_remote(conn, change);
    };
    let mut normalized = payload.clone();
    // JSON field order participates in the hash. A replayed builtin may come
    // from a client with a different column order. Match our next local scan.
    let fields = if spec.object_type == "mcp.server" && field_as_i64(resolved_fields, "is_builtin") == Some(1) {
        spec.columns.iter().filter_map(|&column| {
            resolved_fields.get(column).map(|value| (column.to_owned(), value.clone()))
        }).collect()
    } else {
        resolved_fields.clone()
    };
    normalized["fields"] = JsonValue::Object(fields);
    if let Some(refs) = normalized.get_mut("refs").and_then(JsonValue::as_object_mut) {
        // A routed insert or an update on an existing fork keeps its local owner.
        // Compare against the same UUID the next scan will emit. Normalizing the
        // numeric field alone is insufficient: sync_payload_hash keeps the ref.
        if spec.object_type == "conversation.message" {
            if let Some(id) = field_as_i64(resolved_fields, "conversation_id") {
                if let Some(owner) = find_object_id(conn, "conversation", id)? {
                    refs.insert("conversation_id".into(), json!(owner));
                }
            }
        }
        for fk in spec.foreign_keys {
            if fk.is_soft() && resolved_fields.get(fk.column).is_some_and(JsonValue::is_null) {
                refs.remove(fk.column);
            }
        }
        if matches!(spec.object_type, "conversation.butler_memory" | "conversation.butler_memory_source")
            && resolved_fields.get("source_group_id").is_some_and(JsonValue::is_null)
        {
            refs.remove("source_group_seq");
        }
    }
    let payload_hash = sync_payload_hash(conn, Some(&normalized))?;
    upsert_shadow_from_remote_with_hash(conn, change, payload_hash)
}

fn upsert_shadow_from_remote_with_hash(
    conn: &Connection,
    change: &PullChange,
    payload_hash: String,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO sync_shadow (object_type, object_id, server_version, payload_hash, deleted_at, updated_at, server_seq)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(object_type, object_id)
         DO UPDATE SET server_version = excluded.server_version,
                       payload_hash = excluded.payload_hash,
                       deleted_at = excluded.deleted_at,
                       updated_at = excluded.updated_at,
                       server_seq = MAX(sync_shadow.server_seq, excluded.server_seq)
         WHERE excluded.server_version >= sync_shadow.server_version",
        params![
            change.object_type,
            change.object_id,
            change.version,
            payload_hash,
            change.deleted_at,
            now_string(),
            change.seq,
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// sync.db 的完整建表 DDL。抽成常量以便单测在内存库上复用同一 schema。
const SYNC_SCHEMA_SQL: &str = "CREATE TABLE IF NOT EXISTS sync_object_map (
            object_type TEXT NOT NULL,
            local_table TEXT NOT NULL,
            local_id INTEGER NOT NULL,
            sync_id TEXT NOT NULL,
            created_at TEXT NOT NULL,
            PRIMARY KEY (object_type, local_id),
            UNIQUE (sync_id)
        );
        CREATE TABLE IF NOT EXISTS sync_object_alias (
            object_type TEXT NOT NULL,
            sync_id TEXT NOT NULL,
            local_id INTEGER NOT NULL,
            PRIMARY KEY (object_type, sync_id)
        );
        CREATE INDEX IF NOT EXISTS idx_sync_object_alias_local ON sync_object_alias(object_type, local_id);
        CREATE TABLE IF NOT EXISTS sync_branch_route (
            source_conversation_id INTEGER NOT NULL,
            generation_group_id TEXT NOT NULL,
            fork_conversation_id INTEGER NOT NULL,
            PRIMARY KEY (source_conversation_id, generation_group_id)
        );
        CREATE TABLE IF NOT EXISTS sync_device (
            device_id TEXT PRIMARY KEY,
            device_name TEXT NOT NULL,
            created_at TEXT NOT NULL,
            last_sync_at TEXT
        );
        CREATE TABLE IF NOT EXISTS sync_cursor (
            scope TEXT PRIMARY KEY,
            server_cursor INTEGER NOT NULL DEFAULT 0,
            updated_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS sync_download_part (
            tag TEXT NOT NULL, offset INTEGER NOT NULL, data BLOB NOT NULL,
            PRIMARY KEY(tag, offset)
        );
        CREATE TABLE IF NOT EXISTS sync_outbox (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            event_id TEXT NOT NULL UNIQUE,
            object_type TEXT NOT NULL,
            object_id TEXT NOT NULL,
            operation TEXT NOT NULL CHECK(operation IN ('upsert', 'delete')),
            payload_json TEXT,
            base_version INTEGER,
            local_version INTEGER NOT NULL,
            device_id TEXT NOT NULL,
            created_at TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending'
                CHECK(status IN ('pending', 'pushing', 'acked', 'failed')),
            retry_count INTEGER NOT NULL DEFAULT 0,
            sent_once INTEGER NOT NULL DEFAULT 0,
            use_compression INTEGER NOT NULL DEFAULT 0,
            outcome_known INTEGER NOT NULL DEFAULT 0,
            provider_conflict_version INTEGER,
            last_error TEXT,
            next_retry_at INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_sync_outbox_status_id
            ON sync_outbox(status, id);
        CREATE INDEX IF NOT EXISTS idx_sync_outbox_object_status
            ON sync_outbox(object_type, object_id, status);
        CREATE INDEX IF NOT EXISTS idx_sync_outbox_dependency
            ON sync_outbox(object_id, status) WHERE operation = 'upsert';
        CREATE TABLE IF NOT EXISTS sync_shadow (
            object_type TEXT NOT NULL,
            object_id TEXT NOT NULL,
            server_version INTEGER NOT NULL,
            server_seq INTEGER NOT NULL DEFAULT 0,
            payload_hash TEXT NOT NULL,
            deleted_at TEXT,
            updated_at TEXT NOT NULL,
            PRIMARY KEY (object_type, object_id)
        );
        CREATE TABLE IF NOT EXISTS sync_dead_letter (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            object_type TEXT NOT NULL,
            object_id TEXT NOT NULL,
            operation TEXT NOT NULL,
            change_json TEXT NOT NULL,
            error TEXT NOT NULL,
            failed_at TEXT NOT NULL,
            retry_count INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_sync_dead_letter_object
            ON sync_dead_letter(object_type, object_id);
        CREATE TABLE IF NOT EXISTS sync_bootstrap_attempt (event_id TEXT PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS sync_apply_receipt (id TEXT PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS sync_natural_key (
            object_type TEXT NOT NULL, object_id TEXT NOT NULL, values_json TEXT NOT NULL,
            PRIMARY KEY (object_type, object_id)
        );
        CREATE TABLE IF NOT EXISTS sync_scan_reference (
            kind TEXT NOT NULL,id INTEGER NOT NULL,parent TEXT NOT NULL,parent_id INTEGER NOT NULL,
            PRIMARY KEY(kind,id,parent,parent_id)) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS sync_scan_parent ON sync_scan_reference(parent,parent_id);
        CREATE TABLE IF NOT EXISTS sync_scan_retry(kind TEXT NOT NULL,id INTEGER NOT NULL,rev INTEGER NOT NULL,
            PRIMARY KEY(kind,id)) WITHOUT ROWID;
        CREATE TRIGGER IF NOT EXISTS sync_scan_map_insert AFTER INSERT ON sync_object_map BEGIN
            INSERT INTO sync_scan_retry SELECT kind,id,random() FROM sync_scan_reference
                WHERE parent=NEW.object_type AND parent_id=NEW.local_id
                ON CONFLICT(kind,id) DO UPDATE SET rev=excluded.rev;
        END;
        CREATE TRIGGER IF NOT EXISTS sync_scan_map_delete AFTER DELETE ON sync_object_map BEGIN
            INSERT INTO sync_scan_retry VALUES(OLD.object_type,OLD.local_id,random()) ON CONFLICT(kind,id) DO UPDATE SET rev=excluded.rev;
            INSERT INTO sync_scan_retry SELECT kind,id,random() FROM sync_scan_reference
                WHERE parent=OLD.object_type AND parent_id=OLD.local_id
                ON CONFLICT(kind,id) DO UPDATE SET rev=excluded.rev;
        END;
        CREATE TRIGGER IF NOT EXISTS sync_scan_map_update AFTER UPDATE ON sync_object_map
            WHEN OLD.local_id!=NEW.local_id OR OLD.sync_id!=NEW.sync_id BEGIN
            INSERT INTO sync_scan_retry VALUES(OLD.object_type,OLD.local_id,random()),(NEW.object_type,NEW.local_id,random())
                ON CONFLICT(kind,id) DO UPDATE SET rev=excluded.rev;
            INSERT INTO sync_scan_retry SELECT kind,id,random() FROM sync_scan_reference
                WHERE parent=NEW.object_type AND parent_id IN (OLD.local_id,NEW.local_id)
                ON CONFLICT(kind,id) DO UPDATE SET rev=excluded.rev;
        END;
        CREATE TABLE IF NOT EXISTS sync_meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS sync_secret_pending (
            object_id TEXT PRIMARY KEY,
            version INTEGER NOT NULL,
            change_json TEXT NOT NULL,
            reason TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS sync_secret_server (
            object_id TEXT PRIMARY KEY,
            version INTEGER NOT NULL,
            change_json TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS sync_identity_origin (
            object_type TEXT NOT NULL,
            sync_id TEXT NOT NULL,
            device_id TEXT NOT NULL,
            PRIMARY KEY (object_type, sync_id)
        );
        CREATE TABLE IF NOT EXISTS sync_merge_redirect (
            kind TEXT NOT NULL,
            from_id INTEGER NOT NULL,
            to_id INTEGER NOT NULL,
            PRIMARY KEY (kind, from_id)
        );";

fn ensure_sync_db(app_handle: &AppHandle) -> Result<(), String> {
    let conn = open_sync_db(app_handle)?;
    conn.execute_batch(SYNC_SCHEMA_SQL).map_err(|e| e.to_string())?;
    ensure_sync_db_columns(&conn)?;
    Ok(())
}

/// CREATE TABLE IF NOT EXISTS 不会给已存在的表补列，这里做幂等的列迁移。
fn ensure_sync_db_columns(conn: &Connection) -> Result<(), String> {
    ensure_column(conn, "sync_outbox", "provider_conflict_version", "ALTER TABLE sync_outbox ADD COLUMN provider_conflict_version INTEGER")?;
    ensure_column(conn, "sync_shadow", "server_seq", "ALTER TABLE sync_shadow ADD COLUMN server_seq INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "sync_outbox", "next_retry_at", "ALTER TABLE sync_outbox ADD COLUMN next_retry_at INTEGER")?;
    ensure_column(conn, "sync_outbox", "outcome_known", "ALTER TABLE sync_outbox ADD COLUMN outcome_known INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "sync_outbox", "use_compression", "ALTER TABLE sync_outbox ADD COLUMN use_compression INTEGER NOT NULL DEFAULT 0")?;
    // Existing events may already have reached the server before an interrupted push.
    ensure_column(conn, "sync_outbox", "sent_once", "ALTER TABLE sync_outbox ADD COLUMN sent_once INTEGER NOT NULL DEFAULT 1")
}

fn ensure_column(conn: &Connection, table: &str, column: &str, alter_sql: &str) -> Result<(), String> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})")).map_err(|e| e.to_string())?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    if !columns.iter().any(|c| c == column) {
        conn.execute_batch(alter_sql).map_err(|e| e.to_string())?;
    }
    Ok(())
}

const META_NEEDS_RESET: &str = "needs_reset";

fn get_sync_meta(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    conn.query_row("SELECT value FROM sync_meta WHERE key = ?1", params![key], |row| row.get(0))
        .optional()
        .map_err(|e| e.to_string())
}

fn set_sync_meta(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO sync_meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 配置已变更，旧账号的身份和版本状态不能用于新账号。
fn needs_reset(conn: &Connection) -> Result<bool, String> {
    Ok(get_sync_meta(conn, META_NEEDS_RESET)?.as_deref() == Some("1"))
}

/// sync.db 中是否已有任何同步状态（cursor/shadow/map）。
/// 换服务器/账号时据此判断是否需要重置，而不是静默沿用旧状态。
fn has_sync_state(conn: &Connection) -> Result<bool, String> {
    for table in ["sync_cursor", "sync_shadow", "sync_object_map"] {
        let count: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        if count > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Replay transport history without regenerating object identities or losing
/// unacknowledged event IDs. Only safe within the same server/account.
fn clear_sync_state(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "SAVEPOINT reset_sync_transport;
         DELETE FROM sync_cursor;
         DELETE FROM sync_meta WHERE key GLOB 'scan_v1:*';
         DELETE FROM sync_dead_letter;
         UPDATE sync_outbox SET status = 'pending', next_retry_at = NULL
             WHERE status IN ('pushing', 'failed') AND provider_conflict_version IS NULL;
         RELEASE reset_sync_transport;",
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn remote_scope(server_url: &str, account_id: &str) -> String {
    json!([server_url.trim_end_matches('/'), account_id]).to_string()
}

fn bind_remote_account(conn: &Connection, server_url: &str, account_id: &str, remote_empty: bool) -> Result<(), String> {
    let scope = remote_scope(server_url, account_id);
    if let Some(previous) = get_sync_meta(conn, "remote_account_scope")? {
        if previous != scope {
            return Err("同步服务端返回的账号身份已变更，已停止同步；请使用配套的数据目录，避免混合账号历史".into());
        }
    }
    set_sync_meta(conn, "remote_account_scope", &scope)?;
    let has_baseline: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM sync_shadow)", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if remote_empty && !has_baseline {
        set_sync_meta(conn, "bootstrap_origin", &scope)?;
    } else if has_baseline {
        conn.execute("DELETE FROM sync_meta WHERE key='bootstrap_origin'", []).map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM sync_bootstrap_attempt", []).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn has_local_identities(conn: &Connection) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sync_object_map) OR EXISTS(SELECT 1 FROM sync_outbox)",
        [], |r| r.get(0),
    ).map_err(|e| e.to_string())
}

fn ensure_bootstrap_origin(conn: &Connection, server_url: &str, account_id: &str) -> Result<(), String> {
    let scope = remote_scope(server_url, account_id);
    if get_sync_meta(conn, "bootstrap_origin")?.as_deref() != Some(scope.as_str()) {
        return Err("首次同步缺少同服务器、同账号的初始上传记录，无法自动恢复回执；请保留配套数据库并核验远端历史".into());
    }
    Ok(())
}

fn ensure_initial_sync_is_safe(conn: &Connection, remote_empty: bool, local_empty: bool) -> Result<(), String> {
    if remote_empty || local_empty { return Ok(()); }
    let has_baseline: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sync_shadow)", [], |row| row.get(0),
    ).map_err(|e| e.to_string())?;
    if has_baseline { return Ok(()); }
    Err("本地和远端都已有数据，但本机没有已确认的同步基线。已停止上传，避免同一历史生成新 UUID 和重复会话；请备份后在空数据目录从远端恢复，或恢复与本地数据库配套的 sync.db".to_string())
}

/// A rebuilt/rolled-back server cannot reuse receipts from its old history.
/// Stop before scanning or pushing; clearing identities would create duplicates.
fn ensure_remote_history_is_compatible(conn: &Connection, remote_cursor: i64) -> Result<(), String> {
    let confirmed_cursor: i64 = conn.query_row(
        "SELECT MAX(COALESCE((SELECT MAX(server_cursor) FROM sync_cursor), 0),
                    COALESCE((SELECT MAX(server_seq) FROM sync_shadow), 0))",
        [], |row| row.get(0),
    ).map_err(|e| e.to_string())?;
    let has_receipts: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sync_shadow)", [], |row| row.get(0),
    ).map_err(|e| e.to_string())?;
    if remote_cursor < confirmed_cursor || (remote_cursor == 0 && has_receipts) {
        return Err(format!(
            "同步服务端历史已回退或重建（远端游标 {remote_cursor}，本机已确认游标 {confirmed_cursor}）。已停止上传和拉取，旧确认状态不能证明数据仍在远端；请先备份并核验服务端数据，不要删除 sync.db 或直接重置后合并"
        ));
    }
    Ok(())
}

fn open_sync_db(app_handle: &AppHandle) -> Result<Connection, String> {
    let path = get_db_path(app_handle, "sync.db")?;
    let conn = open_data_db(&path)?;
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA busy_timeout=5000;")
        .map_err(|e| e.to_string())?;
    Ok(conn)
}

pub(crate) const PROACTIVE_OWNER_KEY: &str = "butler_proactive_owner";

/// Account ownership is durable. Only the current owner can release it; disconnecting
/// a device never causes another machine to take over an offline scheduler.
pub(crate) async fn proactive_owner(app: &AppHandle, enable: bool) -> Result<(), String> {
    let local = SystemDatabase::new(app).map_err(|e| e.to_string())?;
    let cached = local.get_config(PROACTIVE_OWNER_KEY).map_err(|e| e.to_string())?;
    if !enable && cached.is_empty() { return Ok(()); }
    let settings = load_settings(app)?;
    if settings.mode == SyncMode::Local {
        return if enable { Ok(()) } else { Err("请重新连接原同步服务，再保存配置以释放执行权".into()) };
    }
    ensure_sync_db(app)?;
    let device = ensure_device_id(&open_sync_db(app)?)?;
    let token = settings.token.ok_or("请先连接同步服务")?;
    use sha2::Digest;
    let signature = format!("{:x}",sha2::Sha256::digest(format!("{}\n{device}\n{token}",settings.server_url).as_bytes()));
    if enable && cached == signature { return Ok(()); }
    if !enable {
        // Persist a release intent before the network call. A crash can never reuse the old grant.
        local.conn.execute("UPDATE system_config SET value='releasing' WHERE key='butler_proactive_owner'",[]).map_err(|e|e.to_string())?;
        sync_proactive_handover(app).await?;
    }
    let url = format!("{}/v1/sync/proactive/owner",settings.server_url);
    let client = sync_http_client()?;
    let req = if enable { client.put(url) } else { client.delete(url) };
    let response = req.header("X-AIPP-Device-ID",device).bearer_auth(token)
        .send().await.map_err(|e|format!("主动整理设备登记失败：{}",sync_http_error(e)))?;
    if response.status() == StatusCode::NOT_FOUND {
        return Err("当前同步服务未提供主动整理设备接口（HTTP 404）。请确认同步服务地址，并更新自建 AIPP Sync Server 后重新保存。".into());
    }
    if !response.status().is_success() {
        return Err(format!("主动整理设备登记失败：HTTP {} {}",response.status(),response.text().await.unwrap_or_default()));
    }
    if enable {
        // A newly elected scheduler must observe reminders already delivered by its predecessor.
        local.conn.execute("INSERT INTO system_config(key,value) VALUES('butler_proactive_owner','claiming')
            ON CONFLICT(key) DO UPDATE SET value='claiming'",[]).map_err(|e|e.to_string())?;
        sync_proactive_handover(app).await?;
    }
    local.conn.execute("INSERT INTO system_config(key,value) VALUES('butler_proactive_owner',?1)
        ON CONFLICT(key) DO UPDATE SET value=excluded.value",[if enable {signature} else {String::new()}]).map_err(|e|e.to_string())?;
    Ok(())
}

async fn sync_proactive_handover(app:&AppHandle)->Result<(),String>{
    run_sync_once_manual(app).await;
    let status=sync_status(app).await?;
    if let Some(error)=status.last_error{return Err(format!("交接主动整理前同步失败：{error}"))}
    if !status.connected{return Err("交接主动整理前尚未完成同步".into())}
    let sync=open_sync_db(app)?;
    let pending:bool=sync.query_row("SELECT EXISTS(SELECT 1 FROM sync_outbox WHERE object_type IN
        ('conversation.proactive_item','conversation.proactive_occurrence','conversation.proactive_source') AND status IN ('pending','pushing','failed'))
        OR EXISTS(SELECT 1 FROM sync_dead_letter WHERE object_type IN ('conversation.proactive_item','conversation.proactive_occurrence','conversation.proactive_source'))",[],|r|r.get(0)).map_err(|e|e.to_string())?;
    if pending{return Err("仍有跟进事项尚未同步，设备保留执行权，请在同步完成后重试".into())}
    Ok(())
}

/// 打开业务数据 DB（读多写少），加 busy_timeout 避免与其他写路径偶发冲突直接报错。
fn open_data_db(path: &std::path::Path) -> Result<Connection, String> {
    let conn = Connection::open(path).map_err(|e| e.to_string())?;
    conn.execute_batch("PRAGMA busy_timeout=5000;").map_err(|e| e.to_string())?;
    Ok(conn)
}

/// 调用方需保证 schema 已建好（各入口都会先调 ensure_sync_db）。
fn ensure_device_id(conn: &Connection) -> Result<String, String> {
    if let Some(id) = conn
        .query_row("SELECT device_id FROM sync_device LIMIT 1", [], |row| row.get::<_, String>(0))
        .optional()
        .map_err(|e| e.to_string())?
    {
        return Ok(id);
    }
    let id = Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO sync_device (device_id, device_name, created_at) VALUES (?1, ?2, ?3)",
        params![id, device_name(), now_string()],
    )
    .map_err(|e| e.to_string())?;
    Ok(id)
}

fn get_device_last_sync_at(app_handle: &AppHandle) -> Result<Option<String>, String> {
    ensure_sync_db(app_handle)?;
    let conn = open_sync_db(app_handle)?;
    let value = conn
        .query_row(
            "SELECT last_sync_at FROM sync_device LIMIT 1",
            [],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .flatten();
    Ok(value)
}

fn set_device_last_sync_at(app_handle: &AppHandle, last_sync_at: &str) -> Result<(), String> {
    ensure_sync_db(app_handle)?;
    let conn = open_sync_db(app_handle)?;
    conn.execute(
        "UPDATE sync_device
         SET last_sync_at = ?1
         WHERE device_id = (SELECT device_id FROM sync_device LIMIT 1)",
        params![last_sync_at],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "AIPP Desktop".to_string())
}

fn get_cursor(app_handle: &AppHandle) -> Result<i64, String> {
    ensure_sync_db(app_handle)?;
    let conn = open_sync_db(app_handle)?;
    let cursor = conn
        .query_row(
            "SELECT server_cursor FROM sync_cursor WHERE scope = ?1",
            params![DEFAULT_SCOPE],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .unwrap_or(0);
    Ok(cursor)
}

fn set_cursor(app_handle: &AppHandle, cursor: i64) -> Result<(), String> {
    let conn = open_sync_db(app_handle)?;
    conn.execute(
        "INSERT INTO sync_cursor (scope, server_cursor, updated_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(scope)
         DO UPDATE SET server_cursor = excluded.server_cursor,
                       updated_at = excluded.updated_at",
        params![DEFAULT_SCOPE, cursor, now_string()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn conversation_sync_id(app: &AppHandle, id: i64) -> Result<String, String> {
    let data = open_data_db(&get_db_path(app, "conversation.db")?)?;
    crate::db::conversation_identity::get(&data, id).map_err(|err| format!("读取 conversation.db 会话 {id} 的 UUID 失败: {err}"))
}

pub(crate) fn assistant_sync_id(app: &AppHandle, id: i64) -> Result<String, String> {
    ensure_sync_db(app)?;
    let sync = open_sync_db(app)?;
    let spec = specs().into_iter().find(|s| s.object_type == "assistant").expect("assistant sync spec");
    if spec.seed_official_ids.contains(&id) {
        upsert_official_object_map(&sync, spec.object_type, spec.table, id)
    } else {
        ensure_object_id(&sync, spec.object_type, spec.table, id)
    }
}

fn map_conversation_identity(data: &Connection, sync: &Connection, id: i64) -> Result<String, String> {
    use crate::db::conversation_identity;
    if !conversation_identity::installed(data).map_err(|err| err.to_string())? {
        return ensure_object_id(sync, "conversation", "conversation", id);
    }
    let uuid = conversation_identity::get(data, id).map_err(|err| err.to_string())?;
    if find_object_id(sync, "conversation", id)?.as_ref() != Some(&uuid) {
        remap_sync_object_map(sync, "conversation", "conversation", id, &uuid)?;
    }
    Ok(uuid)
}

fn map_butler_memory_identity(data: &Connection, sync: &Connection, id: i64) -> Result<String, String> {
    let Some(uuid) = crate::db::butler_memory::get_uuid(data, id).map_err(|err| err.to_string())? else {
        return ensure_object_id(sync, "conversation.butler_memory", "butler_memory", id);
    };
    if find_object_id(sync, "conversation.butler_memory", id)?.as_ref() != Some(&uuid) {
        remap_sync_object_map(sync, "conversation.butler_memory", "butler_memory", id, &uuid)?;
    }
    Ok(uuid)
}

/// 当更新记忆内容撞上同范围另一条重复记录（如删旧改新同页到达，或本机离线新建同内容）时，
/// 把被替换行的同步身份收编为目标行的别名后再删除重复行，后续若收到旧行墓碑会仅清理别名而不误删目标行。
fn merge_conflicting_memory_row(
    sync_conn: &Connection,
    data_conn: &Connection,
    duplicate_id: i64,
    target_id: i64,
) -> Result<(), String> {
    const KIND: &str = "conversation.butler_memory";
    if let Some(dup_sync_id) = find_object_id(sync_conn, KIND, duplicate_id)? {
        sync_conn
            .execute(
                "DELETE FROM sync_outbox WHERE object_type = ?1 AND object_id = ?2
                 AND operation = 'upsert' AND sent_once = 0 AND status IN ('pending', 'failed')",
                params![KIND, dup_sync_id],
            )
            .map_err(|e| e.to_string())?;
    }
    sync_conn
        .execute(
            "INSERT OR REPLACE INTO sync_object_alias (object_type, sync_id, local_id)
             SELECT object_type, sync_id, ?3 FROM sync_object_map
             WHERE object_type = ?1 AND local_id = ?2",
            params![KIND, duplicate_id, target_id],
        )
        .map_err(|e| e.to_string())?;
    sync_conn
        .execute(
            "UPDATE sync_object_alias SET local_id = ?3
             WHERE object_type = ?1 AND local_id = ?2",
            params![KIND, duplicate_id, target_id],
        )
        .map_err(|e| e.to_string())?;
    sync_conn
        .execute(
            "DELETE FROM sync_object_map WHERE object_type = ?1 AND local_id = ?2",
            params![KIND, duplicate_id],
        )
        .map_err(|e| e.to_string())?;
    data_conn
        .execute("DELETE FROM butler_memory WHERE id = ?1", [duplicate_id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn ensure_object_id(
    conn: &Connection,
    object_type: &str,
    local_table: &str,
    local_id: i64,
) -> Result<String, String> {
    if let Some(existing) = conn
        .query_row(
            "SELECT sync_id FROM sync_object_map WHERE object_type = ?1 AND local_id = ?2",
            params![object_type, local_id],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
    {
        return Ok(existing);
    }
    let sync_id = Uuid::new_v4().to_string();
    let inserted = conn.execute(
        "INSERT INTO sync_object_map (object_type, local_table, local_id, sync_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(object_type, local_id) DO NOTHING",
        params![object_type, local_table, local_id, sync_id, now_string()],
    )
    .map_err(|e| e.to_string())?;
    if inserted == 1 { return Ok(sync_id); }
    conn.query_row("SELECT sync_id FROM sync_object_map WHERE object_type=?1 AND local_id=?2",
        params![object_type, local_id], |row| row.get(0)).map_err(|e| e.to_string())
}

/// 官方/内置种子行的确定性 object_id：`official:{object_type}:{local_id}`。
fn official_object_id(object_type: &str, local_id: i64) -> String {
    format!("official:{object_type}:{local_id}")
}

/// 解析 `official:{object_type}:{local_id}`，类型不匹配或格式非法返回 None。
fn parse_official_object_id(object_id: &str, expected_object_type: &str) -> Option<i64> {
    let rest = object_id.strip_prefix("official:")?;
    let (object_type, local_id) = rest.rsplit_once(':')?;
    if object_type != expected_object_type {
        return None;
    }
    local_id.parse().ok()
}

/// 官方/内置种子行使用确定性 object_id，保证各设备对同一内置行生成相同标识。
/// Preserve the old UUID as an alias: historical children still reference it.
fn upsert_official_object_map(
    conn: &Connection,
    object_type: &str,
    local_table: &str,
    local_id: i64,
) -> Result<String, String> {
    let sync_id = official_object_id(object_type, local_id);
    // A different builtin may already use this number as a remote identity
    // or alias. A later local insert must not take its children away.
    if object_type == "mcp.server"
        && find_local_id_by_object_id(conn, object_type, &sync_id)?.is_some_and(|owner| owner != local_id)
    {
        return ensure_object_id(conn, object_type, local_table, local_id);
    }
    remap_sync_object_map(conn, object_type, local_table, local_id, &sync_id)?;
    Ok(sync_id)
}

fn save_object_map(
    conn: &Connection,
    object_type: &str,
    local_table: &str,
    local_id: i64,
    sync_id: &str,
) -> Result<(), String> {
    conn.execute(
        "INSERT OR IGNORE INTO sync_object_map (object_type, local_table, local_id, sync_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![object_type, local_table, local_id, sync_id, now_string()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn find_object_id(conn: &Connection, object_type: &str, local_id: i64) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT sync_id FROM sync_object_map WHERE object_type = ?1 AND local_id = ?2",
        params![object_type, local_id],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn find_local_id_by_object_id(
    conn: &Connection,
    object_type: &str,
    object_id: &str,
) -> Result<Option<i64>, String> {
    conn.query_row(
        "SELECT local_id FROM sync_object_map WHERE object_type = ?1 AND sync_id = ?2
         UNION ALL SELECT local_id FROM sync_object_alias WHERE object_type = ?1 AND sync_id = ?2 LIMIT 1",
        params![object_type, object_id],
        |row| row.get::<_, i64>(0),
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn natural_object_id(
    spec: &SyncTableSpec,
    raw_values: &HashMap<String, JsonValue>,
) -> Result<String, String> {
    let mut parts = Vec::new();
    for column in spec.natural_key_columns {
        let value = raw_values
            .get(*column)
            .ok_or_else(|| format!("natural key {column} missing"))?;
        parts.push(value.as_str().map(ToOwned::to_owned).unwrap_or_else(|| value.to_string()));
    }
    let legacy = format!("natural:{}", BASE64.encode(parts.join("\u{1f}")));
    if valid_sync_id(&legacy) && parts.iter().all(|p| !p.contains('\u{1f}')) { return Ok(legacy); }
    Ok(format!("natural-sha256:{}", hash_text(&serde_json::to_string(&parts).map_err(|e| e.to_string())?)))
}

fn valid_sync_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && value.bytes().all(|c|
        c.is_ascii_alphanumeric() || b"._:+/=-".contains(&c))
}

fn remember_natural_key(sync: &Connection, spec: &SyncTableSpec, id: &str, fields: &HashMap<String, JsonValue>) -> Result<(), String> {
    let values = spec.natural_key_columns.iter().map(|key| {
        let value = fields.get(*key).ok_or_else(|| format!("natural key {key} missing"))?;
        Ok(value.as_str().map(ToOwned::to_owned).unwrap_or_else(|| value.to_string()))
    }).collect::<Result<Vec<_>, String>>()?;
    sync.execute("INSERT INTO sync_natural_key VALUES (?1,?2,?3)
        ON CONFLICT(object_type,object_id) DO UPDATE SET values_json=excluded.values_json",
        params![spec.object_type, id, serde_json::to_string(&values).map_err(|e| e.to_string())?]).map_err(|e| e.to_string())?;
    Ok(())
}

fn natural_values_for_object(sync: &Connection, object_type: &str, id: &str) -> Result<Option<Vec<String>>, String> {
    if id.starts_with("natural:") { return natural_values_from_object_id(id).map(Some); }
    if !id.starts_with("natural-sha256:") { return Err(format!("invalid natural object id: {id}")); }
    let values: Option<String> = sync.query_row("SELECT values_json FROM sync_natural_key WHERE object_type=?1 AND object_id=?2",
        params![object_type, id], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
    values.map(|v| serde_json::from_str(&v).map_err(|e| e.to_string())).transpose()
}

fn natural_values_from_object_id(object_id: &str) -> Result<Vec<String>, String> {
    let encoded = object_id
        .strip_prefix("natural:")
        .ok_or_else(|| "invalid natural object id".to_string())?;
    let decoded = BASE64.decode(encoded).map_err(|e| e.to_string())?;
    let raw = String::from_utf8(decoded).map_err(|e| e.to_string())?;
    Ok(raw.split('\u{1f}').map(ToOwned::to_owned).collect())
}

fn existing_columns(
    conn: &Connection,
    table: &str,
    desired: &[&str],
) -> Result<Vec<String>, String> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_xinfo({table})")).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| e.to_string())?;
    let existing = rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| e.to_string())?;
    Ok(desired
        .iter()
        .filter(|column| existing.iter().any(|existing| existing == **column))
        .map(|column| (*column).to_string())
        .collect())
}

/// Empty = only official rows and pristine install seeds (see `seed`), so a
/// fresh device can join an existing account by pulling.
fn is_local_sync_scope_empty(app_handle: &AppHandle) -> Result<bool, String> {
    seed::local_scope_is_empty(|db_name| open_data_db(&get_db_path(app_handle, db_name)?))
}

fn json_from_value_ref(value: ValueRef<'_>) -> JsonValue {
    match value {
        ValueRef::Null => JsonValue::Null,
        ValueRef::Integer(v) => JsonValue::Number(v.into()),
        ValueRef::Real(v) => serde_json::Number::from_f64(v)
            .map(JsonValue::Number)
            .unwrap_or(JsonValue::Null),
        ValueRef::Text(v) => JsonValue::String(String::from_utf8_lossy(v).to_string()),
        ValueRef::Blob(v) => JsonValue::String(BASE64.encode(v)),
    }
}

fn sql_value_from_json(value: &JsonValue) -> Value {
    match value {
        JsonValue::Null => Value::Null,
        JsonValue::Bool(v) => Value::Integer(if *v { 1 } else { 0 }),
        JsonValue::Number(v) => {
            if let Some(i) = v.as_i64() {
                Value::Integer(i)
            } else if let Some(f) = v.as_f64() {
                Value::Real(f)
            } else {
                Value::Null
            }
        }
        JsonValue::String(v) => Value::Text(v.clone()),
        JsonValue::Array(_) | JsonValue::Object(_) => Value::Text(value.to_string()),
    }
}

fn hash_text(value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(value.as_bytes());
    hex::encode(hasher.finalize())
}

fn now_string() -> String {
    Utc::now().to_rfc3339()
}

/// Build the status `last_error` shown as「最近错误」.
///
/// - Runtime error from the current/last sync round wins.
/// - After a clean idle run (`syncing=false`, no runtime error), never prefer
///   raw failed-outbox row errors (stale HTTP 413 etc.); show soft copy when
///   failed items remain so the UI still hints that retry is available.
fn compose_status_last_error(
    runtime_last_error: Option<String>,
    syncing: bool,
    failed_outbox_count: i64,
) -> Option<String> {
    if let Some(err) = runtime_last_error.filter(|e| !e.trim().is_empty()) {
        return Some(err);
    }
    if !syncing && failed_outbox_count > 0 {
        return Some(format!("有 {} 条待重试", failed_outbox_count));
    }
    None
}

async fn sync_status(app_handle: &AppHandle) -> Result<SyncStatusDto, String> {
    let settings = load_settings_metadata(app_handle)?;
    ensure_sync_db(app_handle)?;
    let conn = open_sync_db(app_handle)?;
    let pending_outbox_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM sync_outbox WHERE status = 'pending'", [], |row| {
            row.get(0)
        })
        .unwrap_or(0);
    let pushing_outbox_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sync_outbox WHERE status = 'pushing' OR (status = 'failed' AND sent_once = 1 AND outcome_known = 0)",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);
    let failed_outbox_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM sync_outbox WHERE status = 'failed'", [], |row| {
            row.get(0)
        })
        .unwrap_or(0);
    let dead_letter_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM sync_dead_letter", [], |row| row.get(0))
        .unwrap_or(0);
    let dead_letter_summary = summarize_dead_letters(&conn)?;
    let needs_reset = needs_reset(&conn).unwrap_or(false);
    let secret_pending_count = secrets::pending_count(&conn);
    let secret_state = vault::display_state(app_handle).unwrap_or_else(secrets::SecretState::Unavailable);
    let duplicate_provider_conflicts = get_db_path(app_handle, "llm.db")
        .and_then(|path| open_data_db(&path))
        .and_then(|llm| provider_merge::find_key_conflicts(&llm))
        .unwrap_or_default();
    // Keep runtime.paused aligned with persisted auto_sync for status reads.
    apply_persisted_auto_sync_to_runtime(app_handle).await;
    let runtime = if let Some(state) = app_handle.try_state::<SyncState>() {
        state.status.lock().await.clone()
    } else {
        let mut runtime = SyncRuntimeStatus::default();
        runtime.paused = !load_auto_sync_enabled(app_handle);
        runtime
    };
    let persisted_last_sync_at = get_device_last_sync_at(app_handle).unwrap_or(None);
    // Prefer runtime error from this run. Do NOT fall back to ancient outbox
    // last_error (e.g. HTTP 413) after a clean successful sync — that made
    // 「最近错误」look like the current round failed when pending=0.
    let last_error = compose_status_last_error(
        runtime.last_error.clone(),
        runtime.syncing,
        failed_outbox_count,
    );
    let profile = member::binding(app_handle)?;
    Ok(SyncStatusDto {
        transfer: if runtime.syncing {
            app_handle.try_state::<SyncState>().and_then(|state| state.progress.snapshot())
        } else {
            None
        },
        encrypted: profile.is_some(),
        member_email: profile.and_then(|p|p.email),
        mode: settings.mode,
        server_url: settings.server_url,
        token_configured: settings.token_configured,
        connected: runtime.connected,
        running: runtime.running,
        syncing: runtime.syncing,
        paused: runtime.paused,
        last_sync_at: runtime.last_sync_at.or(persisted_last_sync_at),
        last_error,
        pending_outbox_count,
        pushing_outbox_count,
        failed_outbox_count,
        dead_letter_count,
        dead_letter_summary,
        needs_reset,
        conflict_resolved_count: runtime.conflict_resolved_count,
        server_cursor: get_cursor(app_handle).unwrap_or(0),
        dangling_fk_count: runtime.dangling_fk_count,
        dangling_fk_summary: runtime.dangling_fk_summary.clone(),
        secret_sync_state: secret_state.code().to_string(),
        secret_sync_message: secret_state.message(secret_pending_count),
        secret_pending_count,
        duplicate_provider_conflicts,
    })
}

fn summarize_dead_letters(conn: &Connection) -> Result<Option<String>, String> {
    let mut stmt = conn.prepare(
        "SELECT object_type, error, COUNT(*), MIN(object_id) FROM sync_dead_letter
         GROUP BY object_type, error ORDER BY COUNT(*) DESC, object_type, error LIMIT 5",
    ).map_err(|e| e.to_string())?;
    let rows = stmt.query_map([], |row| Ok(format!("{} ×{}：{}（对象 {}）",
        row.get::<_, String>(0)?, row.get::<_, i64>(2)?, row.get::<_, String>(1)?, row.get::<_, String>(3)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
    Ok(if rows.is_empty() { None } else { Some(rows.join("\n")) })
}

async fn emit_status_changed(app_handle: &AppHandle) {
    if let Ok(status) = sync_status(app_handle).await {
        let _ = app_handle.emit("sync_status_changed", status);
    }
}

fn parse_auto_sync_value(raw: &str) -> bool {
    let normalized = raw.trim().to_ascii_lowercase();
    !(normalized == "false" || normalized == "0" || normalized == "off" || normalized == "no")
}

/// Background auto-sync enabled? Missing key defaults to true (historical behavior).
fn load_auto_sync_enabled(app_handle: &AppHandle) -> bool {
    let Ok(db) = SystemDatabase::new(app_handle) else {
        return true;
    };
    match db.get_feature_config(FEATURE_CODE, AUTO_SYNC_KEY) {
        Ok(Some(config)) => parse_auto_sync_value(&config.value),
        _ => true,
    }
}

async fn persist_auto_sync_enabled(
    app_handle: &AppHandle,
    feature_state: &State<'_, crate::FeatureConfigState>,
    enabled: bool,
) -> Result<(), String> {
    let value = if enabled { "true" } else { "false" };
    save_feature_config_value(app_handle, feature_state, AUTO_SYNC_KEY, value).await
}

async fn apply_persisted_auto_sync_to_runtime(app_handle: &AppHandle) {
    let enabled = load_auto_sync_enabled(app_handle);
    if let Some(state) = app_handle.try_state::<SyncState>() {
        let mut runtime = state.status.lock().await;
        runtime.paused = !enabled;
    }
}


pub(crate) fn credential_sync_state(app: &AppHandle) -> (String, &'static str) {
    let state = vault::display_state(app).unwrap_or_else(secrets::SecretState::Unavailable);
    (state.message(0), state.code())
}

fn load_secret_state(app_handle: &AppHandle) -> Result<secrets::SecretState, String> {
    Ok(secret_state_for_sync(vault::state(app_handle)))
}

/// Credential failures pause only the encrypted domain. Existing ciphertext,
/// pending remote secrets and outbox events remain available for a later retry.
fn secret_state_for_sync(result: Result<secrets::SecretState, String>) -> secrets::SecretState {
    result.unwrap_or_else(|error| {
        warn!(%error, "Vault unavailable; encrypted sync paused");
        secrets::SecretState::Unavailable(error)
    })
}

/// Apply remote API keys that were parked while this device had no (matching) passphrase.
async fn replay_secret_pending(app_handle: &AppHandle) -> Result<usize, String> {
    let applied = {
        let sync = open_sync_db(app_handle)?;
        let state = load_secret_state(app_handle)?;
        let Some(key) = state.ready_key() else { return Ok(0) };
        let mut applied = 0;
        if secrets::pending_count(&sync) > 0 {
            applied += secrets::replay_pending(&sync, |change| apply_change(app_handle, &sync, change, ""))?.0;
        }
        if secrets::server_wins_pending(&sync) {
            applied += secrets::reconcile_server_wins(&sync, key, |change| apply_change(app_handle, &sync, change, ""))?;
        }
        applied
    };
    if applied > 0 {
        let types = HashSet::from([secrets::OBJECT_TYPE.to_string(), vault::OBJECT_TYPE.to_string(), vault::CONNECTION_TYPE.to_string(), personal_vault::OBJECT_TYPE.to_string()]);
        emit_sync_domain_events(app_handle, &types).await?;
    }
    Ok(applied)
}

/// Fold same-name duplicate providers left by earlier syncs when their API keys
/// do not conflict (runs inside every sync round, under the sync lock).
async fn auto_merge_duplicate_providers(app_handle: &AppHandle) -> Result<usize, String> {
    let merged = {
        let sync = open_sync_db(app_handle)?;
        let llm = open_data_db(&get_db_path(app_handle, "llm.db")?)?;
        let merged = provider_merge::auto_merge(&sync, &llm)?;
        if merged > 0 {
            let assistant = open_data_db(&get_db_path(app_handle, "assistant.db")?)?;
            finish_provider_merge_redirects(app_handle, &sync, &assistant)?;
        }
        merged
    };
    if merged > 0 {
        info!(merged, "Auto-merged duplicate providers without API key conflicts");
        let types = HashSet::from(["llm.provider".to_string(), "assistant.model".to_string(), "system.feature_config".to_string()]);
        emit_sync_domain_events(app_handle, &types).await?;
    }
    Ok(merged)
}

fn finish_provider_merge_redirects(app_handle: &AppHandle, sync: &Connection, assistant: &Connection) -> Result<usize, String> {
    let pending: i64 = sync.query_row("SELECT COUNT(*) FROM sync_merge_redirect", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if pending == 0 { return Ok(0); }
    let conversation = open_data_db(&get_db_path(app_handle, "conversation.db")?)?;
    let system = open_data_db(&get_db_path(app_handle, "system.db")?)?;
    provider_merge::finish_redirects(sync, Some(assistant), Some(&conversation), Some(&system))
}

#[derive(Debug, Clone, Deserialize)]
pub struct SetSyncPassphraseRequest {
    passphrase: String,
    /// true：更换口令（生成新 salt，其他设备需要重新输入新口令）
    #[serde(default)]
    replace_existing: bool,
}

/// 设置/验证本机同步口令。口令只在本机派生密钥，派生密钥用本地主密钥加密保存，
/// 不会上传；服务器只保存不含密钥的 salt 与校验值。
#[tauri::command]
pub async fn set_sync_passphrase(
    app_handle: AppHandle,
    request: SetSyncPassphraseRequest,
) -> Result<SyncStatusDto, String> {
    if app_handle.state::<SyncState>().switching.load(std::sync::atomic::Ordering::SeqCst) {
        return Err("请在服务器切换确认框中设置目标口令，或先取消切换".into());
    }
    let SetSyncPassphraseRequest { passphrase, replace_existing } = request;
    if member::binding(&app_handle)?.is_some() {
        return Err("当前凭据与空间密钥一起解锁，不能单独更换旧版口令".into());
    }
    if passphrase.chars().count() < secrets::MIN_PASSPHRASE_CHARS {
        return Err(format!("同步口令至少需要 {} 个字符", secrets::MIN_PASSPHRASE_CHARS));
    }
    vault::clear_blocked();
    ensure_sync_db(&app_handle)?;
    // Pull first: an existing record must be verified (not replaced) and the
    // latest server API keys must be known before they win over local values.
    let settings = load_settings(&app_handle)?;
    if settings.mode == SyncMode::SelfHosted && settings.token.as_deref().is_some_and(|t| !t.trim().is_empty()) {
        run_sync_once_manual(&app_handle).await;
        if let Some(error) = app_handle.state::<SyncState>().status.lock().await.last_error.clone() {
            return Err(format!("设置口令前同步失败，尚未更换密钥: {error}"));
        }
    }
    let sync_state = app_handle.state::<SyncState>();
    let _sync_guard = sync_state.sync_lock.lock().await;
    let _credential_guard = crate::mcp::apps::credentials::CREDENTIAL_LOCK.lock().await;
    let has_record = {
        let system = open_data_db(&get_db_path(&app_handle, "system.db")?)?;
        secrets::read_record(&system)?.is_some()
    };
    let migration_app = app_handle.clone();
    tauri::async_runtime::spawn_blocking(move || crate::mcp::apps::credentials::migrate_all(&migration_app))
        .await.map_err(|e| format!("迁移连接凭据任务失败: {e}"))??;
    let key_app = app_handle.clone();
    // Unlocking an existing passphrase: server keys win over local ones once.
    // Creating or replacing the passphrase is the deliberate write instead.
    // Flag first so no concurrent scan can upload local keys in between.
    let server_wins = has_record && !replace_existing;
    let sync = open_sync_db(&app_handle)?;
    if replace_existing {
        let uncertain: bool = sync.query_row("SELECT EXISTS(SELECT 1 FROM sync_outbox WHERE object_type IN ('llm.provider_secret','mcp.vault_secret','vault.entry') AND sent_once=1 AND outcome_known=0)", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        if uncertain || secrets::pending_count(&sync) > 0 {
            return Err("仍有结果未确认或无法解密的同步凭据，请先完成同步并解锁旧凭据，再更换口令".into());
        }
    }
    let flag_was_set = secrets::server_wins_pending(&sync);
    if server_wins { secrets::begin_server_wins(&sync)?; }
    // PBKDF2 is intentionally slow; keep it off the async runtime.
    let result = tauri::async_runtime::spawn_blocking(move || {
        vault::set_passphrase(&key_app, &passphrase, replace_existing)
    })
    .await
    .map_err(|e| format!("设置同步口令失败: {e}"))
    .and_then(|r| r);
    if let Err(err) = result {
        if server_wins && !flag_was_set { secrets::cancel_server_wins(&sync)?; }
        return Err(err);
    }
    info!(replace_existing, "Sync passphrase configured on this device");
    let types = HashSet::from(["system.feature_config".to_string()]);
    let _ = emit_sync_domain_events(&app_handle, &types).await;
    if let Err(err) = replay_secret_pending(&app_handle).await {
        warn!(error = %err, "Replaying parked API keys after passphrase change failed");
    }
    schedule_sync_after_local_change(&app_handle);
    emit_status_changed(&app_handle).await;
    sync_status(&app_handle).await
}

struct SyncSettingsMetadata {
    mode: SyncMode,
    server_url: String,
    token_configured: bool,
}

fn load_settings_metadata(app_handle: &AppHandle) -> Result<SyncSettingsMetadata, String> {
    let db = SystemDatabase::new(app_handle).map_err(|e| e.to_string())?;
    let mode_value = db
        .get_feature_config(FEATURE_CODE, "mode")
        .map_err(|e| e.to_string())?
        .map(|config| config.value)
        .unwrap_or_else(|| "local".to_string());
    let server_url = db
        .get_feature_config(FEATURE_CODE, "server_url")
        .map_err(|e| e.to_string())?
        .map(|config| config.value)
        .unwrap_or_default();
    let mode = SyncMode::from_config(&mode_value);
    let token_configured = db.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM secure_config WHERE scope=?1 AND key=?2)",
        params![TOKEN_SCOPE, TOKEN_KEY], |row| row.get(0),
    ).map_err(|e| e.to_string())?;
    Ok(SyncSettingsMetadata { mode, server_url, token_configured })
}

fn load_settings(app_handle: &AppHandle) -> Result<SyncSettings, String> {
    let SyncSettingsMetadata { mode, server_url, .. } = load_settings_metadata(app_handle)?;
    let token = load_sync_token(app_handle)?;
    Ok(SyncSettings { mode, server_url, token, cipher: None })
}

async fn save_feature_config_value(
    app_handle: &AppHandle,
    state: &State<'_, crate::FeatureConfigState>,
    key: &str,
    value: &str,
) -> Result<(), String> {
    let db = SystemDatabase::new(app_handle).map_err(|e| e.to_string())?;
    if db
        .get_feature_config(FEATURE_CODE, key)
        .map_err(|e| e.to_string())?
        .is_some()
    {
        db.update_feature_config(&FeatureConfig {
            id: None,
            feature_code: FEATURE_CODE.to_string(),
            key: key.to_string(),
            value: value.to_string(),
            data_type: "string".to_string(),
            description: Some(String::new()),
        })
        .map_err(|e| e.to_string())?;
    } else {
        db.add_feature_config(&FeatureConfig {
            id: None,
            feature_code: FEATURE_CODE.to_string(),
            key: key.to_string(),
            value: value.to_string(),
            data_type: "string".to_string(),
            description: Some(String::new()),
        })
        .map_err(|e| e.to_string())?;
    }

    let config = FeatureConfig {
        id: None,
        feature_code: FEATURE_CODE.to_string(),
        key: key.to_string(),
        value: value.to_string(),
        data_type: "string".to_string(),
        description: Some(String::new()),
    };
    let mut configs = state.configs.lock().await;
    configs.retain(|item| !(item.feature_code == FEATURE_CODE && item.key == key));
    configs.push(config.clone());
    let mut map = state.config_feature_map.lock().await;
    map.entry(FEATURE_CODE.to_string())
        .or_insert_with(HashMap::new)
        .insert(key.to_string(), config);
    Ok(())
}

fn load_sync_token(app_handle: &AppHandle) -> Result<Option<String>, String> {
    let db = SystemDatabase::new(app_handle).map_err(|e| e.to_string())?;
    let Some(entry) = db.get_secure_config(TOKEN_SCOPE, TOKEN_KEY).map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    let key = get_or_create_master_key(app_handle)?;
    // 主密钥轮换/文件重建后，旧 ciphertext 会 decrypt 失败；若把 Err 冒泡，
    // save_sync_settings / get_sync_status / trigger_sync_now 都会被砖死，无法写入新 token。
    decrypt_stored_sync_token(&key, &entry.ciphertext, &entry.nonce, || {
        db.delete_secure_config(TOKEN_SCOPE, TOKEN_KEY)
            .map_err(|e| e.to_string())
    })
}

/// 解密已持久化的 sync token。成功返回 `Some`；AEAD/密钥不匹配/损坏时记 warn，
/// 可选清理坏行后返回 `None`（视为未配置），避免设置/同步 API 被砖死。
fn decrypt_stored_sync_token(
    key: &[u8; 32],
    ciphertext: &str,
    nonce: &str,
    clear_bad_row: impl FnOnce() -> Result<(), String>,
) -> Result<Option<String>, String> {
    match decrypt_secret_with_key(key, ciphertext, nonce) {
        Ok(token) => Ok(Some(token)),
        Err(err) => {
            warn!(
                error = %err,
                scope = TOKEN_SCOPE,
                key = TOKEN_KEY,
                "Stored sync token decrypt failed (master key mismatch or corrupt); treating as unset"
            );
            if let Err(delete_err) = clear_bad_row() {
                warn!(
                    error = %delete_err,
                    "Failed to delete undecryptable sync token secure_config row"
                );
            }
            Ok(None)
        }
    }
}

fn save_sync_token(app_handle: &AppHandle, token: &str) -> Result<(), String> {
    let key = get_or_create_master_key(app_handle)?;
    let (ciphertext, nonce) = encrypt_secret_with_key(&key, token)?;
    let db = SystemDatabase::new(app_handle).map_err(|e| e.to_string())?;
    db.upsert_secure_config(&SecureConfigEntry {
        scope: TOKEN_SCOPE.to_string(),
        key: TOKEN_KEY.to_string(),
        ciphertext,
        nonce,
        updated_time: None,
    })
    .map_err(|e| e.to_string())
}

fn get_or_create_master_key(app_handle: &AppHandle) -> Result<[u8; 32], String> {
    // 与 feishu/config.rs 对齐：优先使用本地文件 master key，保证 Linux（无 Secret
    // Service / mock keyring）上 encrypt/decrypt 使用同一把持久化密钥。
    // OS keychain 仅在能真正 round-trip 持久化时使用。
    if let Some(key) = read_master_key_from_file(app_handle)? {
        return Ok(key);
    }

    match keyring::Entry::new(KEYRING_SERVICE, KEYRING_MASTER_KEY_USER) {
        Ok(entry) => match entry.get_password() {
            Ok(encoded) => match decode_master_key_b64(&encoded) {
                Ok(key) => {
                    // 可选迁移：把已有 keychain key 落到文件，后续走稳定的 file-first 路径。
                    if let Err(err) = write_master_key_to_file(app_handle, &key) {
                        warn!(error = %err, "Failed to mirror OS keychain master key to local file");
                    }
                    return Ok(key);
                }
                Err(err) => {
                    warn!(error = %err, "OS keychain master key invalid, falling back to file");
                }
            },
            Err(keyring::Error::NoEntry) => {
                let key: [u8; 32] = rand::random();
                match try_persist_master_key_in_keyring(&entry, &key) {
                    Ok(()) => {
                        if let Err(err) = write_master_key_to_file(app_handle, &key) {
                            warn!(
                                error = %err,
                                "Keychain persist ok but failed to mirror master key to local file"
                            );
                        }
                        return Ok(key);
                    }
                    Err(err) => {
                        warn!(
                            error = %err,
                            "OS keychain did not persist master key (mock/no backend); using file fallback"
                        );
                    }
                }
            }
            Err(err) => {
                warn!(error = %err, "OS keychain unavailable, falling back to file-based master key");
            }
        },
        Err(err) => {
            warn!(error = %err, "OS keychain entry creation failed, falling back to file-based master key");
        }
    }
    get_or_create_master_key_from_file(app_handle)
}

/// 写入 keychain 后立即 get+decode+compare；mock/无后端 keyring 的 set 看似成功但不持久化，
/// 必须在此时失败并让调用方退回文件，否则下次 NoEntry 会生成新 key 导致 aead 解密失败。
fn try_persist_master_key_in_keyring(
    entry: &keyring::Entry,
    key: &[u8; 32],
) -> Result<(), String> {
    persist_master_key_with_roundtrip_verify(
        |encoded| {
            entry
                .set_password(encoded)
                .map_err(|e| format!("写入同步主密钥到 OS keychain 失败: {e}"))
        },
        || {
            entry
                .get_password()
                .map_err(|e| format!("OS keychain round-trip get 失败: {e}"))
        },
        key,
    )
}

/// 可单测的 round-trip 校验：set 后立刻 get，解码并与刚生成的 key 比较。
fn persist_master_key_with_roundtrip_verify(
    set_password: impl FnOnce(&str) -> Result<(), String>,
    get_password: impl FnOnce() -> Result<String, String>,
    key: &[u8; 32],
) -> Result<(), String> {
    let encoded = BASE64.encode(key);
    set_password(&encoded)?;
    let stored = get_password()?;
    let stored_key = decode_master_key_b64(&stored)?;
    if &stored_key != key {
        return Err("OS keychain round-trip master key mismatch".to_string());
    }
    Ok(())
}

fn decode_master_key_b64(encoded: &str) -> Result<[u8; 32], String> {
    let bytes = BASE64
        .decode(encoded.trim())
        .map_err(|e| format!("同步主密钥解码失败: {e}"))?;
    bytes
        .try_into()
        .map_err(|_| "同步主密钥长度非法".to_string())
}

/// 文件存储的 master key（稳定回退；与 feishu 的 local-secrets 策略一致）。
fn get_or_create_master_key_from_file(app_handle: &AppHandle) -> Result<[u8; 32], String> {
    if let Some(key) = read_master_key_from_file(app_handle)? {
        return Ok(key);
    }
    let key: [u8; 32] = rand::random();
    write_master_key_to_file(app_handle, &key)?;
    Ok(key)
}

fn master_key_file_path(app_handle: &AppHandle) -> Result<PathBuf, String> {
    let app_dir = app_handle.path().app_data_dir().map_err(|e| e.to_string())?;
    let secret_dir = app_dir.join("local-secrets");
    std::fs::create_dir_all(&secret_dir).map_err(|e| e.to_string())?;
    Ok(secret_dir.join(SECURE_MASTER_KEY_FILE))
}

fn read_master_key_from_file(app_handle: &AppHandle) -> Result<Option<[u8; 32]>, String> {
    let path = master_key_file_path(app_handle)?;
    read_master_key_at_path(&path)
}

fn write_master_key_to_file(app_handle: &AppHandle, key: &[u8; 32]) -> Result<(), String> {
    let path = master_key_file_path(app_handle)?;
    write_master_key_at_path(&path, key)
}

fn read_master_key_at_path(path: &std::path::Path) -> Result<Option<[u8; 32]>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let bytes = std::fs::read(path)
        .map_err(|e| format!("Failed to read secure master key `{}`: {}", path.display(), e))?;
    let key: [u8; 32] = bytes
        .try_into()
        .map_err(|_| format!("Invalid secure master key length in `{}`", path.display()))?;
    Ok(Some(key))
}

fn write_master_key_at_path(path: &std::path::Path, key: &[u8; 32]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, key)
        .map_err(|e| format!("Failed to write secure master key `{}`: {}", path.display(), e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|e| {
            format!(
                "Failed to set secure permissions on master key `{}`: {}",
                path.display(),
                e
            )
        })?;
    }
    Ok(())
}

fn get_or_create_master_key_at_path(path: &std::path::Path) -> Result<[u8; 32], String> {
    if let Some(key) = read_master_key_at_path(path)? {
        return Ok(key);
    }
    let key: [u8; 32] = rand::random();
    write_master_key_at_path(path, &key)?;
    Ok(key)
}

fn encrypt_secret_with_key(key_bytes: &[u8; 32], plaintext: &str) -> Result<(String, String), String> {
    let key = Key::<Aes256Gcm>::from_slice(key_bytes);
    let cipher = Aes256Gcm::new(key);
    let nonce_bytes: [u8; 12] = rand::random();
    let nonce = Nonce::from_slice(&nonce_bytes);
    let encrypted = cipher
        .encrypt(nonce, plaintext.as_bytes())
        .map_err(|e| format!("Failed to encrypt secret: {e}"))?;
    Ok((BASE64.encode(encrypted), BASE64.encode(nonce_bytes)))
}

fn decrypt_secret_with_key(key_bytes: &[u8; 32], ciphertext: &str, nonce: &str) -> Result<String, String> {
    let key = Key::<Aes256Gcm>::from_slice(key_bytes);
    let cipher = Aes256Gcm::new(key);
    let nonce_bytes = BASE64.decode(nonce).map_err(|e| e.to_string())?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    let encrypted = BASE64.decode(ciphertext).map_err(|e| e.to_string())?;
    let decrypted = cipher
        .decrypt(nonce, encrypted.as_ref())
        .map_err(|e| format!("Failed to decrypt secret: {e}"))?;
    String::from_utf8(decrypted).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::iter::FromIterator;

    #[test]
    fn select_push_batch_len_respects_byte_budget_but_keeps_single_oversized() {
        let small = PushEvent {
            event_id: "e1".into(),
            object_type: "message".into(),
            object_id: "m1".into(),
            operation: "upsert".into(),
            base_version: None,
            local_version: 1,
            payload: Some(serde_json::json!({"fields": {"text": "hi"}, "refs": {}})),
            created_at: "now".into(),
            client_schema_version: CLIENT_SCHEMA_VERSION,
            object_schema_version: 1,
        };
        let huge_payload = "x".repeat(5000);
        let huge = PushEvent {
            event_id: "e2".into(),
            object_type: "message".into(),
            object_id: "m2".into(),
            operation: "upsert".into(),
            base_version: None,
            local_version: 1,
            payload: Some(serde_json::json!({"fields": {"blob": huge_payload}, "refs": {}})),
            created_at: "now".into(),
            client_schema_version: CLIENT_SCHEMA_VERSION,
            object_schema_version: 1,
        };
        let events = vec![(1, small.clone()), (2, small.clone()), (3, huge.clone())];
        // Tiny budget: first small fits alone; second would exceed → take 1
        assert_eq!(select_push_batch_len(&events, 25, 400), 1);
        // Single oversized still returns 1 so 413 handler can skip it
        let only_huge = vec![(3, huge)];
        assert_eq!(select_push_batch_len(&only_huge, 25, 100), 1);
        // Generous budget takes multiple
        assert!(select_push_batch_len(&events[..2], 25, 10_000) >= 2);
    }

    fn tiny_push_event(id: &str) -> PushEvent {
        PushEvent {
            event_id: id.into(),
            object_type: "message".into(),
            object_id: id.into(),
            operation: "upsert".into(),
            base_version: None,
            local_version: 1,
            payload: Some(serde_json::json!({"fields": {"text": id}, "refs": {}})),
            created_at: "now".into(),
            client_schema_version: CLIENT_SCHEMA_VERSION,
            object_schema_version: 1,
        }
    }

    /// Multi-batch selection + FIFO queue keeps outbox ids ascending when drained.
    #[test]
    fn push_batch_queue_fifo_keeps_ascending_outbox_ids() {
        // Force one-event batches via tiny byte budget so we get multiple queue entries.
        let events: Vec<(i64, PushEvent)> = (1..=5)
            .map(|id| (id, tiny_push_event(&format!("e{id}"))))
            .collect();
        let mut queue = build_push_batch_queue(&events, 25, 400);
        assert!(queue.len() >= 3, "expected multiple batches, got {}", queue.len());
        let mut drained_ids = Vec::new();
        while let Some(batch) = queue.pop_front() {
            for (id, _) in batch {
                drained_ids.push(id);
            }
        }
        assert_eq!(drained_ids, vec![1, 2, 3, 4, 5]);
    }

    /// 413 Split requeue puts the first half before the second half (still FIFO).
    #[test]
    fn push_batch_split_requeue_keeps_first_half_before_second() {
        let batch: Vec<(i64, PushEvent)> = (10..=13)
            .map(|id| (id, tiny_push_event(&format!("e{id}"))))
            .collect();
        let mut queue: VecDeque<Vec<(i64, PushEvent)>> = VecDeque::new();
        // Existing later work should stay behind the split halves.
        queue.push_back(vec![(99, tiny_push_event("later"))]);
        requeue_split_batch_front(&mut queue, batch);
        let first = queue.pop_front().expect("first half");
        let second = queue.pop_front().expect("second half");
        let later = queue.pop_front().expect("later work");
        assert_eq!(
            first.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            vec![10, 11]
        );
        assert_eq!(
            second.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            vec![12, 13]
        );
        assert_eq!(later[0].0, 99);
        assert!(queue.is_empty());
    }

    #[test]
    fn ensure_not_cancelled_errors_only_after_cancel() {
        let token = CancellationToken::new();
        assert!(ensure_not_cancelled(&token).is_ok());
        token.cancel();
        let err = ensure_not_cancelled(&token).unwrap_err();
        assert_eq!(err, SYNC_STOPPED_MSG);
        assert!(is_sync_stopped_error(&err));
        assert!(!is_sync_stopped_error("连接同步服务器失败"));
    }

    #[tokio::test]
    async fn await_or_cancel_returns_stopped_when_cancelled() {
        let token = CancellationToken::new();
        token.cancel();
        let result = await_or_cancel(&token, async { Ok(1) }).await;
        assert_eq!(result.unwrap_err(), SYNC_STOPPED_MSG);
    }

    #[tokio::test]
    async fn await_or_cancel_passes_through_success() {
        let token = CancellationToken::new();
        let result = await_or_cancel(&token, async { Ok(7) }).await;
        assert_eq!(result.unwrap(), 7);
    }

    #[test]
    fn dependency_pending_error_matches_only_dependency_prefixes() {
        assert!(is_dependency_pending_error("缺少同步依赖: message.conversation_id -> abc"));
        assert!(is_dependency_pending_error("远端变更缺少外键引用: message.conversation_id（refs 缺失，拒绝写入原始本地 id）"));
        assert!(!is_dependency_pending_error("remote change evt-1 missing payload"));
        assert!(!is_dependency_pending_error("数据库写入失败: locked"));
    }

    #[test]
    fn sync_mode_parses_legacy_and_default_values() {
        assert_eq!(SyncMode::from_config("self_hosted"), SyncMode::SelfHosted);
        assert_eq!(SyncMode::from_config("self-hosted"), SyncMode::SelfHosted);
        assert_eq!(SyncMode::from_config(""), SyncMode::Local);
    }

    #[test]
    fn parse_sse_sync_cursor_reads_sync_events() {
        let block = "event: sync\ndata: {\"cursor\":42,\"device_id\":\"d1\"}\n";
        assert_eq!(parse_sse_sync_cursor(block), Some(42));
        assert_eq!(parse_sse_sync_cursor(": keepalive\n"), None);
        assert_eq!(parse_sse_sync_cursor("event: ping\ndata: {\"cursor\":1}\n"), None);
    }

    #[test]
    fn secret_roundtrip_uses_aes_gcm_payload() {
        let key: [u8; 32] = [7; 32];
        let (ciphertext, nonce) = encrypt_secret_with_key(&key, "dev-token").unwrap();
        assert_ne!(ciphertext, "dev-token");
        assert_eq!(decrypt_secret_with_key(&key, &ciphertext, &nonce).unwrap(), "dev-token");
    }

    #[test]
    fn decrypt_stored_sync_token_wrong_key_returns_none_and_clears_row() {
        let old_key: [u8; 32] = [1; 32];
        let new_key: [u8; 32] = [2; 32];
        let (ciphertext, nonce) = encrypt_secret_with_key(&old_key, "stale-token").unwrap();
        let mut cleared = false;
        let result = decrypt_stored_sync_token(&new_key, &ciphertext, &nonce, || {
            cleared = true;
            Ok(())
        })
        .expect("decrypt mismatch must not brick load path");
        assert_eq!(result, None);
        assert!(cleared, "undecryptable row should be cleared for a clean re-save");
    }

    #[test]
    fn decrypt_stored_sync_token_wrong_key_still_none_when_clear_fails() {
        let old_key: [u8; 32] = [3; 32];
        let new_key: [u8; 32] = [4; 32];
        let (ciphertext, nonce) = encrypt_secret_with_key(&old_key, "stale-token").unwrap();
        let result = decrypt_stored_sync_token(&new_key, &ciphertext, &nonce, || {
            Err("delete failed".to_string())
        })
        .expect("clear failure must still return Ok(None)");
        assert_eq!(result, None);
    }

    #[test]
    fn decrypt_stored_sync_token_success_keeps_token_and_skips_clear() {
        let key: [u8; 32] = [8; 32];
        let (ciphertext, nonce) = encrypt_secret_with_key(&key, "good-token").unwrap();
        let mut cleared = false;
        let result = decrypt_stored_sync_token(&key, &ciphertext, &nonce, || {
            cleared = true;
            Ok(())
        })
        .unwrap();
        assert_eq!(result.as_deref(), Some("good-token"));
        assert!(!cleared, "successful decrypt must not delete the row");
    }

    /// mock keyring：set_password 看似成功，但随后 get 仍 NoEntry（不持久化）。
    #[test]
    fn keyring_roundtrip_verify_fails_when_store_does_not_persist() {
        let key: [u8; 32] = [9; 32];
        let err = persist_master_key_with_roundtrip_verify(
            |_encoded| Ok(()),
            || Err("NoEntry".to_string()),
            &key,
        )
        .expect_err("non-persisting keyring must fail round-trip verify");
        assert!(err.contains("round-trip") || err.contains("NoEntry"), "unexpected err: {err}");
    }

    #[test]
    fn keyring_roundtrip_verify_fails_on_key_mismatch() {
        let key: [u8; 32] = [3; 32];
        let other = BASE64.encode([4u8; 32]);
        let err = persist_master_key_with_roundtrip_verify(
            |_encoded| Ok(()),
            move || Ok(other),
            &key,
        )
        .expect_err("mismatched key must fail verify");
        assert!(err.contains("mismatch"), "unexpected err: {err}");
    }

    #[test]
    fn keyring_roundtrip_verify_ok_when_get_returns_same_key() {
        let key: [u8; 32] = [5; 32];
        let encoded = BASE64.encode(key);
        persist_master_key_with_roundtrip_verify(
            |_encoded| Ok(()),
            move || Ok(encoded),
            &key,
        )
        .expect("persisting keyring should pass round-trip verify");
    }

    /// 模拟「keyring 不持久化 → 退回文件」后，同一文件 key 可稳定 encrypt/decrypt。
    #[test]
    fn file_fallback_after_failed_keyring_persist_keeps_encrypt_decrypt_stable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SECURE_MASTER_KEY_FILE);
        let key: [u8; 32] = [11; 32];

        let verify_err = persist_master_key_with_roundtrip_verify(
            |_encoded| Ok(()), // mock set "succeeds"
            || Err("NoEntry".to_string()), // mock get fails → not persisted
            &key,
        )
        .expect_err("fake keyring must not look persisted");
        assert!(!verify_err.is_empty());

        // 失败后走文件路径（与 get_or_create_master_key 的 fallthrough 一致）
        write_master_key_at_path(&path, &key).unwrap();
        let loaded = get_or_create_master_key_at_path(&path).unwrap();
        assert_eq!(loaded, key);
        let again = get_or_create_master_key_at_path(&path).unwrap();
        assert_eq!(again, key, "file master key must be stable across calls");

        let (ciphertext, nonce) = encrypt_secret_with_key(&loaded, "sync-token").unwrap();
        assert_eq!(
            decrypt_secret_with_key(&again, &ciphertext, &nonce).unwrap(),
            "sync-token"
        );
    }

    #[test]
    fn file_master_key_create_then_reload_roundtrips_secret() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SECURE_MASTER_KEY_FILE);
        let key1 = get_or_create_master_key_at_path(&path).unwrap();
        let key2 = get_or_create_master_key_at_path(&path).unwrap();
        assert_eq!(key1, key2);
        let (ciphertext, nonce) = encrypt_secret_with_key(&key1, "hello").unwrap();
        assert_eq!(decrypt_secret_with_key(&key2, &ciphertext, &nonce).unwrap(), "hello");
    }

    #[test]
    fn natural_object_id_roundtrip_preserves_parts() {
        let spec = SyncTableSpec {
            db_name: "system.db",
            table: "feature_config",
            object_type: "system.feature_config",
            columns: &["id", "feature_code", "key"],
            natural_key_columns: &["feature_code", "key"],
            unique_key_columns: &[],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[],
            where_clause: None,
            order_by: "id",
        };
        let values = HashMap::from([
            ("feature_code".to_string(), JsonValue::String("display".to_string())),
            ("key".to_string(), JsonValue::String("theme".to_string())),
        ]);
        let object_id = natural_object_id(&spec, &values).unwrap();
        assert_eq!(
            natural_values_from_object_id(&object_id).unwrap(),
            vec!["display".to_string(), "theme".to_string()]
        );
    }

    fn message_spec() -> SyncTableSpec {
        SyncTableSpec {
            db_name: "conversation.db",
            table: "message",
            object_type: "conversation.message",
            columns: &["id", "conversation_id", "parent_id", "content", "llm_model_id"],
            natural_key_columns: &[],
            unique_key_columns: &[],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[
                ForeignKeySpec { column: "conversation_id", object_type: "conversation", kind: FkKind::Structural },
                ForeignKeySpec { column: "parent_id", object_type: "conversation.message", kind: FkKind::Structural },
                ForeignKeySpec { column: "llm_model_id", object_type: "llm.model", kind: FkKind::Soft },
            ],
            where_clause: None,
            order_by: "id",
        }
    }

    fn assistant_model_spec() -> SyncTableSpec {
        SyncTableSpec {
            db_name: "assistant.db",
            table: "assistant_model",
            object_type: "assistant.model",
            columns: &["id", "assistant_id", "provider_id", "model_code", "alias"],
            natural_key_columns: &[],
            unique_key_columns: &["assistant_id", "provider_id", "model_code"],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[
                ForeignKeySpec { column: "assistant_id", object_type: "assistant", kind: FkKind::Structural },
                ForeignKeySpec { column: "provider_id", object_type: "llm.provider", kind: FkKind::Soft },
            ],
            where_clause: None,
            order_by: "id",
        }
    }

    /// 所有非空外键都能解析时，refs 完整返回
    #[test]
    fn fk_refs_resolve_all_non_null_columns() {
        let spec = message_spec();
        let raw_values = HashMap::from([
            ("id".to_string(), json!(9)),
            ("conversation_id".to_string(), json!(3)),
            ("parent_id".to_string(), json!(7)),
            ("content".to_string(), json!("hi")),
        ]);
        let mut fields = Map::new();
        let refs = build_fk_refs(&spec, &raw_values, &mut fields, |object_type, value| {
            Ok(FkLookup::Resolved(format!("{object_type}-{value}")))
        }, None)
        .unwrap()
        .expect("all foreign keys resolvable");
        assert_eq!(refs.get("conversation_id").unwrap(), &json!("conversation-3"));
        assert_eq!(refs.get("parent_id").unwrap(), &json!("conversation.message-7"));
    }

    /// 依赖行存在但尚未映射时返回 None（调用方跳过该行），不产出裸 rowid
    #[test]
    fn fk_refs_return_none_when_dependency_unresolved() {
        let spec = message_spec();
        let raw_values = HashMap::from([
            ("id".to_string(), json!(9)),
            ("conversation_id".to_string(), json!(3)),
            ("parent_id".to_string(), json!(7)),
        ]);
        let mut fields = Map::new();
        let result = build_fk_refs(&spec, &raw_values, &mut fields, |object_type, _| {
            if object_type == "conversation.message" {
                Ok(FkLookup::Pending)
            } else {
                Ok(FkLookup::Resolved(format!("{object_type}-x")))
            }
        }, None)
        .unwrap();
        assert!(result.is_none());
    }

    /// 外键为 null 时不需要 ref，正常返回
    #[test]
    fn fk_refs_ignore_null_foreign_keys() {
        let spec = message_spec();
        let raw_values = HashMap::from([
            ("id".to_string(), json!(9)),
            ("conversation_id".to_string(), json!(3)),
            ("parent_id".to_string(), JsonValue::Null),
        ]);
        let mut fields = Map::new();
        let refs = build_fk_refs(&spec, &raw_values, &mut fields, |object_type, value| {
            Ok(FkLookup::Resolved(format!("{object_type}-{value}")))
        }, None)
        .unwrap()
        .expect("null foreign key needs no ref");
        assert!(!refs.contains_key("parent_id"));
    }

    /// Soft llm_model_id 悬空：按 NULL 推送，但不计入 dangling 警告/摘要
    #[test]
    fn fk_refs_dangling_llm_model_id_nulls_silently_without_warning() {
        let spec = message_spec();
        let raw_values = HashMap::from([
            ("id".to_string(), json!(1)),
            ("conversation_id".to_string(), json!(10)),
            ("parent_id".to_string(), JsonValue::Null),
            ("llm_model_id".to_string(), json!(1)),
            ("content".to_string(), json!("hello")),
        ]);
        let mut fields = Map::from_iter([
            ("conversation_id".to_string(), json!(10)),
            ("llm_model_id".to_string(), json!(1)),
            ("content".to_string(), json!("hello")),
        ]);
        let mut dangling = DanglingFkScanReport::default();
        let refs = build_fk_refs(
            &spec,
            &raw_values,
            &mut fields,
            |object_type, value| match object_type {
                "conversation" => Ok(FkLookup::Resolved(format!("conv-{value}"))),
                "llm.model" => Ok(FkLookup::Dangling),
                other => panic!("unexpected fk target {other}"),
            },
            Some(&mut dangling),
        )
        .unwrap()
        .expect("dangling llm_model_id must not block snapshot");
        assert_eq!(refs.get("conversation_id").unwrap(), &json!("conv-10"));
        assert!(!refs.contains_key("llm_model_id"));
        assert_eq!(fields.get("llm_model_id").unwrap(), &JsonValue::Null);
        // Soft: omitted silently — not a user-facing dangling problem
        assert_eq!(dangling.total_hits, 0);
        assert!(dangling.by_key.is_empty());
        assert!(format_dangling_fk_summary(&dangling).is_none());
    }

    /// Structural conversation_id 悬空：按 NULL 推送，并计入警告摘要
    #[test]
    fn fk_refs_dangling_conversation_id_counts_as_structural_warning() {
        let spec = message_spec();
        let raw_values = HashMap::from([
            ("id".to_string(), json!(1)),
            ("conversation_id".to_string(), json!(10)),
            ("parent_id".to_string(), JsonValue::Null),
            ("llm_model_id".to_string(), JsonValue::Null),
            ("content".to_string(), json!("hello")),
        ]);
        let mut fields = Map::from_iter([
            ("conversation_id".to_string(), json!(10)),
            ("content".to_string(), json!("hello")),
        ]);
        let mut dangling = DanglingFkScanReport::default();
        let refs = build_fk_refs(
            &spec,
            &raw_values,
            &mut fields,
            |object_type, value| match object_type {
                "conversation" => Ok(FkLookup::Dangling),
                other => panic!("unexpected fk target {other}={value}"),
            },
            Some(&mut dangling),
        )
        .unwrap();
        assert!(refs.is_none(), "orphan message must not be uploaded");
        assert_eq!(fields.get("conversation_id").unwrap(), &JsonValue::Null);
        assert_eq!(dangling.total_hits, 1);
        assert_eq!(
            dangling
                .by_key
                .get(&("conversation.message".into(), "conversation_id".into(), 10)),
            Some(&1)
        );
        let summary = format_dangling_fk_summary(&dangling).expect("summary");
        assert!(summary.contains("有 1 条历史引用已失效"));
        assert!(summary.contains("conversation_id"));
    }

    /// Soft 与 structural 混在同一行：只警告 structural
    #[test]
    fn fk_refs_mixed_soft_and_structural_dangling_only_counts_structural() {
        let spec = message_spec();
        let raw_values = HashMap::from([
            ("id".to_string(), json!(1)),
            ("conversation_id".to_string(), json!(10)),
            ("llm_model_id".to_string(), json!(99)),
        ]);
        let mut fields = Map::from_iter([
            ("conversation_id".to_string(), json!(10)),
            ("llm_model_id".to_string(), json!(99)),
        ]);
        let mut dangling = DanglingFkScanReport::default();
        let _refs = build_fk_refs(
            &spec,
            &raw_values,
            &mut fields,
            |object_type, value| match object_type {
                "conversation" => Ok(FkLookup::Dangling),
                "llm.model" => Ok(FkLookup::Dangling),
                other => panic!("unexpected fk target {other}={value}"),
            },
            Some(&mut dangling),
        )
        .unwrap();
        assert!(_refs.is_none(), "orphan message must not be uploaded");
        assert_eq!(fields.get("conversation_id").unwrap(), &JsonValue::Null);
        assert_eq!(fields.get("llm_model_id").unwrap(), &JsonValue::Null);
        assert_eq!(dangling.total_hits, 1);
        assert!(dangling.by_kind.contains_key(&("conversation.message".into(), "conversation_id".into())));
        assert!(!dangling.by_kind.contains_key(&("conversation.message".into(), "llm_model_id".into())));
        let summary = format_dangling_fk_summary(&dangling).unwrap();
        assert!(summary.contains("conversation_id"));
        assert!(!summary.contains("llm_model_id"));
    }

    /// FK 分类：llm.* 为 soft，conversation/message 父引用为 structural
    #[test]
    fn fk_kind_classifies_llm_soft_and_conversation_structural() {
        assert!(ForeignKeySpec { column: "llm_model_id", object_type: "llm.model", kind: FkKind::Soft }.is_soft());
        assert!(ForeignKeySpec { column: "provider_id", object_type: "llm.provider", kind: FkKind::Soft }.is_soft());
        assert!(!ForeignKeySpec { column: "conversation_id", object_type: "conversation", kind: FkKind::Structural }.is_soft());
        assert!(!ForeignKeySpec { column: "message_id", object_type: "conversation.message", kind: FkKind::Structural }.is_soft());
        assert!(!ForeignKeySpec { column: "parent_id", object_type: "conversation.message", kind: FkKind::Structural }.is_soft());
        // Real message table specs match classification
        let msg = message_spec();
        let soft_cols: Vec<_> = msg
            .foreign_keys
            .iter()
            .filter(|fk| fk.is_soft())
            .map(|fk| fk.column)
            .collect();
        let structural_cols: Vec<_> = msg
            .foreign_keys
            .iter()
            .filter(|fk| !fk.is_soft())
            .map(|fk| fk.column)
            .collect();
        assert_eq!(soft_cols, vec!["llm_model_id"]);
        assert_eq!(structural_cols, vec!["conversation_id", "parent_id"]);
        let conversation = specs()
            .into_iter()
            .find(|spec| spec.object_type == "conversation")
            .expect("conversation sync spec");
        assert!(conversation
            .foreign_keys
            .iter()
            .find(|fk| fk.column == "assistant_id")
            .expect("conversation assistant reference")
            .is_soft());
    }

    #[test]
    fn orphan_cleanup_deletes_owned_child_rows_not_optional_parent_id() {
        assert!(orphan_cleanup_deletes_row("conversation.message", "conversation_id"));
        assert!(orphan_cleanup_deletes_row("conversation.message_attachment", "message_id"));
        assert!(orphan_cleanup_deletes_row("conversation.summary", "conversation_id"));
        assert!(orphan_cleanup_deletes_row("assistant.model", "assistant_id"));
        assert!(!orphan_cleanup_deletes_row("conversation.message", "parent_id"));
        assert!(!orphan_cleanup_deletes_row("conversation", "assistant_id"));
    }

    /// 同一 (object_type, column, local_fk) 多次命中只聚合计数，摘要只出一条
    #[test]
    fn dangling_fk_report_aggregates_same_key() {
        let mut report = DanglingFkScanReport::default();
        report.record("conversation.message", "conversation_id", 1);
        report.record("conversation.message", "conversation_id", 1);
        report.record("conversation.message", "conversation_id", 2);
        report.record("conversation.message_attachment", "message_id", 99);
        assert_eq!(report.total_hits, 4);
        assert_eq!(
            report
                .by_key
                .get(&("conversation.message".into(), "conversation_id".into(), 1)),
            Some(&2)
        );
        assert_eq!(
            report
                .by_kind
                .get(&("conversation.message".into(), "conversation_id".into())),
            Some(&3)
        );
        let summary = format_dangling_fk_summary(&report).unwrap();
        assert!(summary.starts_with("有 4 条历史引用已失效，缺少必需归属的记录已暂停上传"));
        assert!(summary.contains("conversation_id"));
    }

    #[test]
    fn compose_status_last_error_prefers_runtime_over_failed_count() {
        assert_eq!(
            compose_status_last_error(Some("网络错误".into()), false, 100),
            Some("网络错误".into())
        );
        assert_eq!(
            compose_status_last_error(Some("  ".into()), false, 3),
            Some("有 3 条待重试".into())
        );
    }

    #[test]
    fn compose_status_last_error_softens_failed_outbox_when_idle() {
        // Clean successful run: no runtime error, but failed rows remain → soft copy,
        // never raw ancient outbox HTTP 413.
        assert_eq!(
            compose_status_last_error(None, false, 100),
            Some("有 100 条待重试".into())
        );
        assert_eq!(compose_status_last_error(None, false, 0), None);
        // While syncing, don't flash soft failed copy over a cleared runtime error.
        assert_eq!(compose_status_last_error(None, true, 50), None);
    }

    /// sync HTTP client builders must disable system proxy (Clash LAN bypass)
    #[test]
    fn sync_http_clients_build_with_no_proxy() {
        assert!(sync_http_client().is_ok());
        assert!(sync_pull_http_client().is_ok());
        assert!(sync_notify_http_client().is_ok());
    }

    /// provider_id=0 是未选 provider 哨兵：保留 0、不进 refs、不挡快照
    #[test]
    fn fk_refs_provider_id_zero_kept_as_sentinel() {
        let spec = assistant_model_spec();
        let raw_values = HashMap::from([
            ("id".to_string(), json!(1)),
            ("assistant_id".to_string(), json!(1)),
            ("provider_id".to_string(), json!(0)),
            ("model_code".to_string(), json!("")),
        ]);
        let mut fields = Map::from_iter([
            ("assistant_id".to_string(), json!(1)),
            ("provider_id".to_string(), json!(0)),
            ("model_code".to_string(), json!("")),
        ]);
        let refs = build_fk_refs(&spec, &raw_values, &mut fields, |object_type, value| {
            match object_type {
                "assistant" => Ok(FkLookup::Resolved(format!("asst-{value}"))),
                "llm.provider" => panic!("provider_id=0 must not call resolve"),
                other => panic!("unexpected fk target {other}"),
            }
        }, None)
        .unwrap()
        .expect("provider_id=0 must not block assistant.model");
        assert_eq!(refs.get("assistant_id").unwrap(), &json!("asst-1"));
        assert!(!refs.contains_key("provider_id"));
        assert_eq!(fields.get("provider_id").unwrap(), &json!(0));
    }

    /// provider_id=0 round-trip：push 侧保留 0；apply 侧 refs 缺失/NULL → 写回 0
    #[test]
    fn provider_id_zero_round_trip_on_resolve_remote() {
        let spec = assistant_model_spec();
        let mut fields = Map::from_iter([
            ("assistant_id".to_string(), json!(1)),
            ("provider_id".to_string(), JsonValue::Null),
            ("model_code".to_string(), json!("")),
        ]);
        let refs = Map::from_iter([("assistant_id".to_string(), json!("asst-1"))]);
        resolve_remote_foreign_keys(&spec, &mut fields, &refs, |_, _| Ok(Some(10))).unwrap();
        assert_eq!(fields.get("assistant_id").unwrap(), &json!(10));
        assert_eq!(fields.get("provider_id").unwrap(), &json!(0));

        let mut fields_keep = Map::from_iter([
            ("assistant_id".to_string(), json!(1)),
            ("provider_id".to_string(), json!(0)),
            ("model_code".to_string(), json!("")),
        ]);
        resolve_remote_foreign_keys(&spec, &mut fields_keep, &refs, |_, _| Ok(Some(10))).unwrap();
        assert_eq!(fields_keep.get("provider_id").unwrap(), &json!(0));
    }

    /// 真实「未映射但行存在」的依赖仍跳过（与悬空外键区分）
    #[test]
    fn fk_refs_pending_existing_dependency_still_skips() {
        let spec = message_spec();
        let raw_values = HashMap::from([
            ("id".to_string(), json!(2)),
            ("conversation_id".to_string(), json!(10)),
            ("llm_model_id".to_string(), json!(5)),
        ]);
        let mut fields = Map::from_iter([
            ("conversation_id".to_string(), json!(10)),
            ("llm_model_id".to_string(), json!(5)),
        ]);
        let result = build_fk_refs(&spec, &raw_values, &mut fields, |object_type, value| {
            match object_type {
                "conversation" => Ok(FkLookup::Resolved(format!("conv-{value}"))),
                // llm.model id=5 本地存在但尚未写入 sync_object_map
                "llm.model" => Ok(FkLookup::Pending),
                other => panic!("unexpected fk target {other}"),
            }
        }, None)
        .unwrap();
        assert!(result.is_none(), "existing-but-unmapped dependency must still skip");
        // fields 未被清空（跳过时不应改写为 NULL）
        assert_eq!(fields.get("llm_model_id").unwrap(), &json!(5));
    }

    /// 接收端：refs 完整时外键被改写为本机 local_id
    #[test]
    fn remote_fk_resolved_from_refs() {
        let spec = message_spec();
        let mut fields = Map::from_iter([
            ("conversation_id".to_string(), json!(3)),
            ("parent_id".to_string(), json!(7)),
            ("content".to_string(), json!("hi")),
        ]);
        let refs = Map::from_iter([
            ("conversation_id".to_string(), json!("conv-uuid")),
            ("parent_id".to_string(), json!("msg-uuid")),
        ]);
        resolve_remote_foreign_keys(&spec, &mut fields, &refs, |_, object_id| {
            Ok(Some(if object_id == "conv-uuid" { 100 } else { 200 }))
        })
        .unwrap();
        assert_eq!(fields.get("conversation_id").unwrap(), &json!(100));
        assert_eq!(fields.get("parent_id").unwrap(), &json!(200));
    }

    /// 接收端：fields 有值但 refs 缺失时拒绝写入（防止写入来源设备的本地 rowid）
    #[test]
    fn remote_fk_missing_ref_with_raw_value_is_rejected() {
        let spec = message_spec();
        let mut fields = Map::from_iter([
            ("conversation_id".to_string(), json!(3)),
            ("content".to_string(), json!("hi")),
        ]);
        let refs = Map::new();
        let result = resolve_remote_foreign_keys(&spec, &mut fields, &refs, |_, _| Ok(None));
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("缺少外键引用"));
    }

    /// 接收端：可选外键为 null 且 refs 缺失时允许，必需归属仍须解析
    #[test]
    fn remote_fk_null_without_ref_is_allowed() {
        let spec = message_spec();
        let mut fields = Map::from_iter([
            ("conversation_id".to_string(), json!(3)),
            ("parent_id".to_string(), JsonValue::Null),
            ("content".to_string(), json!("hi")),
        ]);
        let refs = Map::from_iter([("conversation_id".to_string(), json!("conv-uuid"))]);
        resolve_remote_foreign_keys(&spec, &mut fields, &refs, |_, _| Ok(Some(100))).unwrap();
        assert_eq!(fields.get("conversation_id").unwrap(), &json!(100));
        assert_eq!(fields.get("parent_id").unwrap(), &JsonValue::Null);
    }

    fn test_sync_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SYNC_SCHEMA_SQL).unwrap();
        conn
    }

    fn seed_shadow(conn: &Connection, object_id: &str, deleted: bool) {
        conn.execute(
            "INSERT INTO sync_shadow (object_type, object_id, server_version, payload_hash, deleted_at, updated_at)
             VALUES ('conversation', ?1, 3, 'hash', ?2, 'now')",
            params![object_id, if deleted { Some("now".to_string()) } else { None }],
        )
        .unwrap();
    }

    /// 删除检测：shadow 有而快照无（非墓碑）的对象成为 delete 候选；
    /// 墓碑与仍存在的对象不产生候选
    #[test]
    fn deleted_candidates_skip_tombstones_and_present_objects() {
        let conn = test_sync_conn();
        seed_shadow(&conn, "alive", false);
        seed_shadow(&conn, "gone", false);
        seed_shadow(&conn, "tombstoned", true);
        let present = HashSet::from_iter(["alive".to_string()]);
        let candidates =
            find_deleted_candidates(&conn, "conversation", &present).unwrap();
        assert_eq!(candidates, vec![("gone".to_string(), 3)]);
    }

    /// delete 事件入队：正常插入、重复去重、并清掉同对象的 pending upsert
    #[test]
    fn enqueue_delete_event_dedups_and_drops_stale_upserts() {
        let conn = test_sync_conn();
        let spec = message_spec();
        conn.execute(
            "INSERT INTO sync_outbox
             (event_id, object_type, object_id, operation, payload_json, base_version, local_version, device_id, created_at, status)
             VALUES ('e1', 'conversation.message', 'obj-1', 'upsert', '{}', NULL, 1, 'dev', 'now', 'pending')",
            [],
        )
        .unwrap();

        assert!(enqueue_delete_event(&conn, &spec, "obj-1", 7, "dev").unwrap());
        // 重复入队被去重
        assert!(!enqueue_delete_event(&conn, &spec, "obj-1", 7, "dev").unwrap());

        let events: Vec<(String, Option<i64>)> = conn
            .prepare("SELECT operation, base_version FROM sync_outbox ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        // 只剩一条 delete 事件，upsert 被移除
        assert_eq!(events, vec![("delete".to_string(), Some(7))]);
    }

    /// delete ack：shadow 置墓碑且 object_map 映射被清理；upsert ack 正常刷新
    #[test]
    fn ack_delete_marks_tombstone_and_clears_object_map() {
        let conn = test_sync_conn();
        seed_shadow(&conn, "obj-1", false);
        conn.execute(
            "INSERT INTO sync_object_map (object_type, local_table, local_id, sync_id, created_at)
             VALUES ('conversation', 'conversation', 42, 'obj-1', 'now')",
            [],
        )
        .unwrap();

        apply_ack_to_shadow(&conn, "conversation", "obj-1", 4, 0, "delete", "hash").unwrap();
        let deleted_at: Option<String> = conn
            .query_row(
                "SELECT deleted_at FROM sync_shadow WHERE object_type = 'conversation' AND object_id = 'obj-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(deleted_at.is_some());
        let map_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM sync_object_map WHERE sync_id = 'obj-1'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(map_count, 0);

        // upsert ack 会清除墓碑标记（对象复活场景）
        apply_ack_to_shadow(&conn, "conversation", "obj-1", 5, 0, "upsert", "hash2").unwrap();
        let (deleted_at, version): (Option<String>, i64) = conn
            .query_row(
                "SELECT deleted_at, server_version FROM sync_shadow WHERE object_id = 'obj-1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert!(deleted_at.is_none());
        assert_eq!(version, 5);
    }

    /// 过期 upsert 检测：不在 present 集合中的 pending/failed upsert 被列出
    #[test]
    fn stale_pending_upserts_detects_vanished_rows() {
        let conn = test_sync_conn();
        for (event_id, object_id, status) in
            [("e1", "kept", "pending"), ("e2", "vanished", "pending"), ("e3", "gone-failed", "failed"), ("e4", "acked-obj", "acked")]
        {
            conn.execute(
                "INSERT INTO sync_outbox
                 (event_id, object_type, object_id, operation, payload_json, base_version, local_version, device_id, created_at, status)
                 VALUES (?1, 'message', ?2, 'upsert', '{}', NULL, 1, 'dev', 'now', ?3)",
                params![event_id, object_id, status],
            )
            .unwrap();
        }
        let present = HashSet::from_iter(["kept".to_string(), "acked-obj".to_string()]);
        let mut stale = find_stale_pending_upserts(&conn, "message", &present).unwrap();
        stale.sort();
        assert_eq!(stale, vec!["gone-failed".to_string(), "vanished".to_string()]);
    }

    /// failed 重试前用 shadow 的 server_version 刷新 base_version，消除冲突死循环
    #[test]
    fn reset_failed_events_refreshes_base_version() {
        let conn = test_sync_conn();
        seed_shadow(&conn, "obj-1", false); // server_version = 3
        conn.execute(
            "INSERT INTO sync_outbox
             (event_id, object_type, object_id, operation, payload_json, base_version, local_version, device_id, created_at, status)
             VALUES ('e1', 'conversation', 'obj-1', 'upsert', '{}', 1, 1, 'dev', 'now', 'failed')",
            [],
        )
        .unwrap();
        // 没有 shadow 的 failed 事件保持原 base_version
        conn.execute(
            "INSERT INTO sync_outbox
             (event_id, object_type, object_id, operation, payload_json, base_version, local_version, device_id, created_at, status)
             VALUES ('e2', 'conversation', 'obj-2', 'upsert', '{}', 2, 1, 'dev', 'now', 'failed')",
            [],
        )
        .unwrap();

        let reset = reset_failed_events_inner(&conn).unwrap();
        assert_eq!(reset, 2);
        let rows: Vec<(String, Option<i64>, String)> = conn
            .prepare("SELECT object_id, base_version, status FROM sync_outbox ORDER BY event_id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                ("obj-1".to_string(), Some(3), "pending".to_string()),
                ("obj-2".to_string(), Some(2), "pending".to_string()),
            ]
        );
    }

    /// 官方 object_id 的生成与解析（含类型不匹配/非法格式）
    #[test]
    fn official_object_id_roundtrip() {
        let id = official_object_id("llm.provider", 10);
        assert_eq!(id, "official:llm.provider:10");
        assert_eq!(parse_official_object_id(&id, "llm.provider"), Some(10));
        assert_eq!(parse_official_object_id(&id, "mcp.server"), None);
        assert_eq!(
            parse_official_object_id("550e8400-e29b-41d4-a716-446655440000", "llm.provider"),
            None
        );
        assert_eq!(parse_official_object_id("natural:abc", "llm.provider"), None);
    }

    /// 官方行的 map 迁移：已存在的随机 UUID 映射被就地替换为确定性 id
    #[test]
    fn official_object_map_migrates_random_uuid() {
        let conn = test_sync_conn();
        conn.execute(
            "INSERT INTO sync_object_map (object_type, local_table, local_id, sync_id, created_at)
             VALUES ('llm.provider', 'llm_provider', 1, 'random-uuid-1', 'now')",
            [],
        )
        .unwrap();
        let sync_id = upsert_official_object_map(&conn, "llm.provider", "llm_provider", 1).unwrap();
        assert_eq!(sync_id, "official:llm.provider:1");
        let stored: String = conn
            .query_row(
                "SELECT sync_id FROM sync_object_map WHERE object_type = 'llm.provider' AND local_id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, "official:llm.provider:1");
        // 幂等
        upsert_official_object_map(&conn, "llm.provider", "llm_provider", 1).unwrap();
    }

    /// 确定性 id 插入：insert_row_with_id 使用给定 id，insert_row 保持自增
    #[test]
    fn insert_row_with_id_uses_given_id() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE llm_provider (
                id INTEGER PRIMARY KEY,
                name TEXT, api_type TEXT, description TEXT,
                is_official INTEGER, is_enabled INTEGER
            );",
        )
        .unwrap();
        let spec = SyncTableSpec {
            db_name: "llm.db",
            table: "llm_provider",
            object_type: "llm.provider",
            columns: &["id", "name", "api_type", "description", "is_official", "is_enabled"],
            natural_key_columns: &[],
            unique_key_columns: &[],
            seed_official_ids: &[],
            official_column: Some("is_official"),
            foreign_keys: &[],
            where_clause: None,
            order_by: "id",
        };
        let fields = Map::from_iter([
            ("name".to_string(), json!("OpenAI")),
            ("api_type".to_string(), json!("openai_api")),
            ("is_official".to_string(), json!(1)),
        ]);
        let id = insert_row_with_id(&conn, &spec, 1, &fields).unwrap();
        assert_eq!(id, 1);
        assert!(row_exists_by_id(&conn, &spec, 1).unwrap());
        let auto_id = insert_row(&conn, &spec, &fields).unwrap();
        assert_ne!(auto_id, 1);
    }

    /// 推送失败退避：低于上限保持 pending 并设置 next_retry_at，达到上限转 failed
    #[test]
    fn record_event_failure_backs_off_then_fails() {
        let conn = test_sync_conn();
        conn.execute(
            "INSERT INTO sync_outbox
             (event_id, object_type, object_id, operation, payload_json, base_version, local_version, device_id, created_at, status)
             VALUES ('e1', 'conversation', 'obj-1', 'upsert', '{}', NULL, 1, 'dev', 'now', 'pushing')",
            [],
        )
        .unwrap();

        for expected_count in 1..MAX_EVENT_RETRY_COUNT {
            record_event_failure(&conn, 1, "network down").unwrap();
            let (status, retry_count, next_retry_at): (String, i64, Option<i64>) = conn
                .query_row(
                    "SELECT status, retry_count, next_retry_at FROM sync_outbox WHERE id = 1",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .unwrap();
            assert_eq!(status, "pending", "retry {expected_count} should stay pending");
            assert_eq!(retry_count, expected_count);
            assert!(next_retry_at.is_some_and(|t| t > Utc::now().timestamp()));
        }
        record_event_failure(&conn, 1, "network down").unwrap();
        let (status, retry_count, next_retry_at): (String, i64, Option<i64>) = conn
            .query_row(
                "SELECT status, retry_count, next_retry_at FROM sync_outbox WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(status, "failed");
        assert_eq!(retry_count, MAX_EVENT_RETRY_COUNT);
        assert_eq!(next_retry_at, None);
    }

    /// 入队新 upsert 前清理同对象的 failed 旧事件，pending 事件不受影响
    #[test]
    fn drop_failed_upserts_keeps_pending_events() {
        let conn = test_sync_conn();
        for (event_id, status) in [("e1", "failed"), ("e2", "failed"), ("e3", "pending")] {
            conn.execute(
                "INSERT INTO sync_outbox
                 (event_id, object_type, object_id, operation, payload_json, base_version, local_version, device_id, created_at, status)
                 VALUES (?1, 'conversation', 'obj-1', 'upsert', '{}', NULL, 1, 'dev', 'now', ?2)",
                params![event_id, status],
            )
            .unwrap();
        }
        let dropped = drop_failed_upserts_for_object(&conn, "conversation", "obj-1").unwrap();
        assert_eq!(dropped, 2);
        let remaining: Vec<String> = conn
            .prepare("SELECT event_id FROM sync_outbox")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(remaining, vec!["e3".to_string()]);
    }

    /// needs_reset 元数据的设置与读取
    #[test]
    fn needs_reset_roundtrip() {
        let conn = test_sync_conn();
        assert!(!needs_reset(&conn).unwrap());
        set_sync_meta(&conn, META_NEEDS_RESET, "1").unwrap();
        assert!(needs_reset(&conn).unwrap());
        set_sync_meta(&conn, META_NEEDS_RESET, "1").unwrap();
        assert!(needs_reset(&conn).unwrap());
    }

    /// has_sync_state：任一状态表有记录即视为已有同步状态
    #[test]
    fn has_sync_state_detects_any_state_table() {
        let conn = test_sync_conn();
        assert!(!has_sync_state(&conn).unwrap());
        seed_shadow(&conn, "obj-1", false);
        assert!(has_sync_state(&conn).unwrap());
    }

    /// Transport reset must retain the identities and pending event IDs.
    #[test]
    fn test_clear_sync_state_preserves_identity_and_pending_event() {
        let conn = test_sync_conn();
        seed_shadow(&conn, "obj-1", false);
        conn.execute(
            "INSERT INTO sync_cursor (scope, server_cursor, updated_at) VALUES ('default', 10, 'now')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sync_object_map (object_type, local_table, local_id, sync_id, created_at)
             VALUES ('conversation', 'conversation', 1, 'obj-1', 'now')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sync_outbox
             (event_id, object_type, object_id, operation, payload_json, base_version, local_version, device_id, created_at, status)
             VALUES ('e1', 'conversation', 'obj-1', 'delete', NULL, 3, 1, 'dev', 'now', 'pending')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sync_dead_letter (object_type, object_id, operation, change_json, error, failed_at, retry_count)
             VALUES ('conversation', 'obj-2', 'upsert', '{}', 'err', 'now', 0)",
            [],
        )
        .unwrap();
        set_sync_meta(&conn, META_NEEDS_RESET, "1").unwrap();

        clear_sync_state(&conn).unwrap();
        assert!(needs_reset(&conn).unwrap());
        assert!(has_sync_state(&conn).unwrap());
        assert_eq!(ensure_object_id(&conn, "conversation", "conversation", 1).unwrap(), "obj-1");
        assert_eq!(conn.query_row("SELECT event_id FROM sync_outbox", [], |r| r.get::<_, String>(0)).unwrap(), "e1");
        for table in ["sync_cursor", "sync_dead_letter"] {
            let count: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
                .unwrap();
            assert_eq!(count, 0, "{table} should be empty");
        }
    }

    fn message_test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE message (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                conversation_id INTEGER NOT NULL,
                message_type TEXT NOT NULL,
                content TEXT NOT NULL DEFAULT '',
                parent_id INTEGER,
                finish_time TEXT,
                generation_group_id TEXT,
                parent_group_id TEXT
            );",
        )
        .unwrap();
        conn
    }

    fn insert_msg(
        conn: &Connection,
        conversation_id: i64,
        message_type: &str,
        generation_group_id: Option<&str>,
        parent_group_id: Option<&str>,
        parent_id: Option<i64>,
        finish_time: Option<&str>,
    ) -> i64 {
        conn.execute(
            "INSERT INTO message
             (conversation_id, message_type, content, parent_id, finish_time, generation_group_id, parent_group_id)
             VALUES (?1, ?2, 'x', ?3, ?4, ?5, ?6)",
            params![
                conversation_id,
                message_type,
                parent_id,
                finish_time,
                generation_group_id,
                parent_group_id,
            ],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    #[test]
    fn concurrent_divergence_regression_nonempty_parent_id_none_no_fork() {
        // Guarantee: non-empty conversation + parent_id None normal insert must NOT fork
        // when there is no unconfirmed local tip / runtime / parent_group sibling.
        let input = divergence::DivergenceInput {
            is_new_insert: true,
            ..divergence::DivergenceInput::default()
        };
        assert!(!divergence::detect_concurrent_message_divergence(&input));
    }

    #[test]
    fn concurrent_divergence_legacy_parent_id_sibling() {
        let mut input = divergence::DivergenceInput {
            is_new_insert: true,
            remote_parent_id: Some(42),
            sibling_exists_under_parent_id: true,
            local_has_unconfirmed_sibling: true,
            ..divergence::DivergenceInput::default()
        };
        assert!(divergence::detect_concurrent_message_divergence(&input));
        input.sibling_exists_under_parent_id = false;
        assert!(!divergence::detect_concurrent_message_divergence(&input));
    }

    #[test]
    fn concurrent_divergence_parent_group_sibling_and_conflict_path_inputs() {
        let mut input = divergence::DivergenceInput {
            is_new_insert: true,
            remote_parent_group_id: Some("pg".into()),
            remote_generation_group_id: Some("g-remote".into()),
            local_has_sibling_under_parent_group: true,
            local_has_unconfirmed_sibling: true,
            ..divergence::DivergenceInput::default()
        };
        assert!(divergence::detect_concurrent_message_divergence(&input));
        // Conflict path reuses the same detector.
        input.local_has_sibling_under_parent_group = false;
        input.local_tip_generation_group_id = Some("pg".into());
        assert!(!divergence::detect_concurrent_message_divergence(&input));
    }

    #[test]
    fn common_history_fork_point_excludes_unconfirmed_local_tip() {
        let data = message_test_db();
        let sync = test_sync_conn();
        let common = insert_msg(&data, 1, "user", Some("g0"), None, None, Some("t0"));
        let common_resp = insert_msg(&data, 1, "response", Some("g0"), None, None, Some("t1"));
        let local_tip = insert_msg(&data, 1, "user", Some("g-local"), None, None, Some("t2"));

        sync.execute(
            "INSERT INTO sync_object_map (object_type, local_table, local_id, sync_id, created_at)
             VALUES
             ('conversation.message', 'message', ?1, 'sync-common-u', 'now'),
             ('conversation.message', 'message', ?2, 'sync-common-r', 'now'),
             ('conversation.message', 'message', ?3, 'sync-local-tip', 'now')",
            params![common, common_resp, local_tip],
        )
        .unwrap();
        for sid in ["sync-common-u", "sync-common-r"] {
            sync.execute(
                "INSERT INTO sync_shadow (object_type, object_id, server_version, payload_hash, deleted_at, updated_at)
                 VALUES ('conversation.message', ?1, 1, 'h', NULL, 'now')",
                params![sid],
            )
            .unwrap();
        }

        assert!(local_has_unconfirmed_tip(&data, &sync, 1, None).unwrap());
        let fork_at = common_history_tip_message_id(&data, &sync, 1, None).unwrap();
        assert_eq!(fork_at, Some(common_resp));
        // parent_id None → copy common history only, not local tip
        assert_eq!(
            resolve_sync_fork_point(&data, &sync, 1, None, None, None).unwrap(),
            Some(common_resp)
        );
        assert_ne!(fork_at, Some(local_tip));
    }

    #[test]
    fn gather_divergence_normal_insert_into_synced_nonempty_does_not_fork() {
        let data = message_test_db();
        let sync = test_sync_conn();
        let m1 = insert_msg(&data, 5, "user", Some("g0"), None, None, Some("t0"));
        let m2 = insert_msg(&data, 5, "response", Some("g0"), None, None, Some("t1"));
        sync.execute(
            "INSERT INTO sync_object_map (object_type, local_table, local_id, sync_id, created_at)
             VALUES
             ('conversation.message', 'message', ?1, 's1', 'now'),
             ('conversation.message', 'message', ?2, 's2', 'now')",
            params![m1, m2],
        )
        .unwrap();
        for sid in ["s1", "s2"] {
            sync.execute(
                "INSERT INTO sync_shadow (object_type, object_id, server_version, payload_hash, deleted_at, updated_at)
                 VALUES ('conversation.message', ?1, 1, 'h', NULL, 'now')",
                params![sid],
            )
            .unwrap();
        }

        let fields = Map::from_iter([
            ("conversation_id".to_string(), json!(5)),
            ("parent_id".to_string(), JsonValue::Null),
            ("generation_group_id".to_string(), json!("g-remote")),
            ("parent_group_id".to_string(), JsonValue::Null),
        ]);
        let input = gather_divergence_input(&data, &sync, &fields, None, true).unwrap();
        assert!(!input.local_has_unconfirmed_tip);
        assert!(!input.local_runtime_running);
        assert!(!divergence::detect_concurrent_message_divergence(&input));
    }

    #[test]
    fn test_gather_divergence_unconfirmed_tip_without_ancestry_does_not_fork() {
        let data = message_test_db();
        let sync = test_sync_conn();
        let common = insert_msg(&data, 9, "response", Some("g0"), None, None, Some("t0"));
        let _local = insert_msg(&data, 9, "user", Some("g-local"), None, None, Some("t1"));
        sync.execute(
            "INSERT INTO sync_object_map (object_type, local_table, local_id, sync_id, created_at)
             VALUES ('conversation.message', 'message', ?1, 's-common', 'now')",
            params![common],
        )
        .unwrap();
        sync.execute(
            "INSERT INTO sync_shadow (object_type, object_id, server_version, payload_hash, deleted_at, updated_at)
             VALUES ('conversation.message', 's-common', 1, 'h', NULL, 'now')",
            [],
        )
        .unwrap();

        let fields = Map::from_iter([
            ("conversation_id".to_string(), json!(9)),
            ("parent_id".to_string(), JsonValue::Null),
            ("content".to_string(), json!("remote")),
        ]);
        let input = gather_divergence_input(&data, &sync, &fields, None, true).unwrap();
        assert!(input.local_has_unconfirmed_tip);
        assert!(!divergence::detect_concurrent_message_divergence(&input));
        let fork_at = resolve_sync_fork_point(&data, &sync, 9, None, None, None).unwrap();
        assert_eq!(fork_at, Some(common));
    }

    fn mcp_server_tool_spec() -> SyncTableSpec {
        SyncTableSpec {
            db_name: "mcp.db",
            table: "mcp_server_tool",
            object_type: "mcp.server_tool",
            columns: &[
                "id",
                "server_id",
                "tool_name",
                "tool_description",
                "is_enabled",
                "is_auto_run",
                "parameters",
                "created_time",
            ],
            natural_key_columns: &[],
            unique_key_columns: &["server_id", "tool_name"],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[ForeignKeySpec { column: "server_id", object_type: "mcp.server", kind: FkKind::Structural }],
            where_clause: None,
            order_by: "id",
        }
    }

    fn assistant_model_config_spec() -> SyncTableSpec {
        SyncTableSpec {
            db_name: "assistant.db",
            table: "assistant_model_config",
            object_type: "assistant.model_config",
            columns: &["id", "assistant_id", "assistant_model_id", "name", "value", "value_type"],
            natural_key_columns: &[],
            unique_key_columns: &["assistant_id", "name"],
            seed_official_ids: &[],
            official_column: None,
            foreign_keys: &[
                ForeignKeySpec { column: "assistant_id", object_type: "assistant", kind: FkKind::Structural },
                ForeignKeySpec { column: "assistant_model_id", object_type: "assistant.model", kind: FkKind::Structural },
            ],
            where_clause: None,
            order_by: "id",
        }
    }

    /// 把远端 builtin tool 应用到已有种子行：UNIQUE 合并 + sync_id 重映射为远端
    #[test]
    fn apply_builtin_tool_onto_existing_seed_merges_unique_and_remaps() {
        let sync = test_sync_conn();
        let data = Connection::open_in_memory().unwrap();
        data.execute_batch(
            "CREATE TABLE mcp_server_tool (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                server_id INTEGER NOT NULL,
                tool_name TEXT NOT NULL,
                tool_description TEXT,
                is_enabled INTEGER NOT NULL DEFAULT 1,
                is_auto_run INTEGER NOT NULL DEFAULT 0,
                parameters TEXT,
                created_time TEXT,
                UNIQUE(server_id, tool_name)
            );",
        )
        .unwrap();
        data.execute(
            "INSERT INTO mcp_server_tool (id, server_id, tool_name, tool_description, is_enabled, is_auto_run)
             VALUES (1, 1, 'read_file', 'local seed', 1, 0)",
            [],
        )
        .unwrap();
        // 本地种子曾用随机 UUID 映射
        sync.execute(
            "INSERT INTO sync_object_map (object_type, local_table, local_id, sync_id, created_at)
             VALUES ('mcp.server_tool', 'mcp_server_tool', 1, 'local-random-uuid', 'now')",
            [],
        )
        .unwrap();

        let spec = mcp_server_tool_spec();
        let remote_id = "official:mcp.server_tool:official:mcp.server:1:read_file";
        let fields = Map::from_iter([
            ("server_id".to_string(), json!(1)),
            ("tool_name".to_string(), json!("read_file")),
            ("tool_description".to_string(), json!("from remote")),
            ("is_enabled".to_string(), json!(1)),
            ("is_auto_run".to_string(), json!(0)),
        ]);
        upsert_by_unique_key(&sync, &data, &spec, remote_id, &fields).unwrap();

        let count: i64 = data
            .query_row("SELECT COUNT(*) FROM mcp_server_tool", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1, "must not insert a second tool row");
        let desc: String = data
            .query_row(
                "SELECT tool_description FROM mcp_server_tool WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(desc, "from remote");
        let mapped: String = sync
            .query_row(
                "SELECT sync_id FROM sync_object_map WHERE object_type = 'mcp.server_tool' AND local_id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(mapped, remote_id);
        let row_count: i64 = sync
            .query_row("SELECT COUNT(*) FROM sync_object_map WHERE object_type = 'mcp.server_tool'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(row_count, 1, "must not leave two sync ids for one row");
    }

    /// 父 model 合并成功后，model_config 依赖可解析并按 (assistant_id, name) upsert
    #[test]
    fn model_config_applies_after_parent_model_unique_merge() {
        let sync = test_sync_conn();
        let data = Connection::open_in_memory().unwrap();
        data.execute_batch(
            "CREATE TABLE assistant_model (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                assistant_id INTEGER NOT NULL,
                provider_id INTEGER NOT NULL,
                model_code TEXT NOT NULL,
                alias TEXT
            );
            CREATE TABLE assistant_model_config (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                assistant_id INTEGER,
                assistant_model_id INTEGER,
                name TEXT NOT NULL,
                value TEXT,
                value_type TEXT NOT NULL DEFAULT 'float',
                UNIQUE(assistant_id, name)
            );",
        )
        .unwrap();
        data.execute(
            "INSERT INTO assistant_model (id, assistant_id, provider_id, model_code, alias)
             VALUES (1, 1, 0, '', '')",
            [],
        )
        .unwrap();
        data.execute(
            "INSERT INTO assistant_model_config (id, assistant_id, assistant_model_id, name, value, value_type)
             VALUES (1, 1, 1, 'temperature', '0.75', 'float')",
            [],
        )
        .unwrap();

        let model_spec = assistant_model_spec();
        let remote_model = "official:assistant.model:official:assistant:1:0:";
        let model_fields = Map::from_iter([
            ("assistant_id".to_string(), json!(1)),
            ("provider_id".to_string(), json!(0)),
            ("model_code".to_string(), json!("")),
            ("alias".to_string(), json!("")),
        ]);
        upsert_by_unique_key(&sync, &data, &model_spec, remote_model, &model_fields).unwrap();
        let model_local = find_local_id_by_object_id(&sync, "assistant.model", remote_model)
            .unwrap()
            .expect("model map after merge");
        assert_eq!(model_local, 1);

        // 模拟 resolve_remote_foreign_keys 后的 fields
        let config_spec = assistant_model_config_spec();
        let remote_config = "official:assistant.model_config:official:assistant:1:temperature";
        let config_fields = Map::from_iter([
            ("assistant_id".to_string(), json!(1)),
            ("assistant_model_id".to_string(), json!(model_local)),
            ("name".to_string(), json!("temperature")),
            ("value".to_string(), json!("0.9")),
            ("value_type".to_string(), json!("float")),
        ]);
        upsert_by_unique_key(&sync, &data, &config_spec, remote_config, &config_fields).unwrap();

        let count: i64 = data
            .query_row("SELECT COUNT(*) FROM assistant_model_config", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
        let value: String = data
            .query_row(
                "SELECT value FROM assistant_model_config WHERE assistant_id = 1 AND name = 'temperature'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(value, "0.9");
        let mapped = find_local_id_by_object_id(&sync, "assistant.model_config", remote_config)
            .unwrap()
            .expect("config mapped");
        assert_eq!(mapped, 1);
    }

    /// 内置父 server 下的 tool 生成确定性 child object_id
    #[test]
    fn deterministic_child_object_id_for_builtin_server_tool() {
        let sync = test_sync_conn();
        sync.execute(
            "INSERT INTO sync_object_map (object_type, local_table, local_id, sync_id, created_at)
             VALUES ('mcp.server', 'mcp_server', 1, 'official:mcp.server:1', 'now')",
            [],
        )
        .unwrap();
        let spec = mcp_server_tool_spec();
        let raw = HashMap::from([
            ("id".to_string(), json!(7)),
            ("server_id".to_string(), json!(1)),
            ("tool_name".to_string(), json!("read_file")),
        ]);
        let id = try_deterministic_child_object_id(&sync, &spec, &raw)
            .unwrap()
            .expect("builtin parent should yield deterministic id");
        assert_eq!(
            id,
            "official:mcp.server_tool:official:mcp.server:1:read_file"
        );
    }

    #[test]
    fn after_fork_ensure_object_id_maps_forked_conversation_for_upload() {
        // Sync-map scheduling contract used by maybe_fork / conflict path:
        // forked conversation must get a sync_id so scan uploads C'.
        let sync = test_sync_conn();
        let forked_local_id = 77_i64;
        let sync_id = ensure_object_id(&sync, "conversation", "conversation", forked_local_id).unwrap();
        let mapped: i64 = sync
            .query_row(
                "SELECT local_id FROM sync_object_map
                 WHERE object_type = 'conversation' AND sync_id = ?1",
                params![sync_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(mapped, forked_local_id);
        // Second call is stable (upload scheduling idempotent).
        let again = ensure_object_id(&sync, "conversation", "conversation", forked_local_id).unwrap();
        assert_eq!(sync_id, again);
    }
}

#[cfg(test)]
#[path = "seed_tests.rs"]
mod seed_tests;
#[cfg(test)]
#[path = "mod_tests.rs"]
mod regression_tests;

#[cfg(test)]
mod convergence_tests;

