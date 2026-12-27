use crate::db::assistant_db::{AssistantDatabase, AssistantPrompt};
use crate::db::conversation_db::{
    AttachmentType, ConversationDatabase, Message, MessageAttachment, Repository,
};
use crate::skills::installer::{
    copy_dir_recursive, extract_zip_bytes_to_dir_with_limits, ZipExtractLimits,
};
use crate::NameCacheState;
use chrono::Utc;
use base64::Engine;
use futures::StreamExt;
use rusqlite::{Connection, OpenFlags, ToSql, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;
use tauri::{Emitter, Manager};
use tracing::{info, warn};

use crate::api::ai::config::get_network_proxy_from_config;
use crate::api::ai::events::{ConversationEvent, MessageAddEvent};
use crate::db::plugin_db::{
    NewPluginHookRegistration, Plugin, PluginAssistantConfiguration, PluginData, PluginDatabase,
    PluginHookAuditLog, PluginHookRegistration, PluginInstallSource,
};
use crate::plugin::avatar_assets::{
    load_plugin_avatar_assets_from_dir, PluginAvatarAssetBundle,
};
use crate::plugin::runtime::verify_entry_checksum as verify_runtime_entry_checksum;

const PLUGIN_TYPE_CONFIG_KEY: &str = "plugin_type";
const DEFAULT_PLUGIN_QUERY_MAX_ROWS: usize = 1000;
const ABSOLUTE_PLUGIN_QUERY_MAX_ROWS: usize = 10000;
const OFFICIAL_PLUGINS_API: &str = "https://aipp-helper.xiejingyang.com/api/plugins";
/// 告诉 helper 当前客户端版本，helper 据此隐藏 `minAippVersion` 更高、本机装不了的插件。
/// 不带此头的请求被 helper 视为 1.6.1 及更早的客户端。
pub(crate) const AIPP_VERSION_HEADER: &str = "X-AIPP-Version";
const OFFICIAL_PLUGINS_TIMEOUT_SECS: u64 = 5;
const PLUGIN_ARCHIVE_DOWNLOAD_TIMEOUT_SECS: u64 = 300;
const PLUGIN_ARCHIVE_MAX_DISCOVERY_DEPTH: usize = 6;
/// 插件包可能自带 WASM 与字体（如 Office 预览约 42 MiB 压缩 / 85 MiB 解压），上限高于 Skills。
pub(crate) const PLUGIN_ARCHIVE_LIMITS: ZipExtractLimits = ZipExtractLimits {
    label: "Plugin",
    max_archive_bytes: 128 * 1024 * 1024,
    max_expanded_bytes: 256 * 1024 * 1024,
    max_entries: 4096,
};
const COMFYUI_IMAGE_MAX_BYTES: usize = 20 * 1024 * 1024;
const COMFYUI_GENERATION_TIMEOUT_SECS: u64 = 120;
const IGNORED_PLUGIN_DISCOVERY_SEGMENTS: &[&str] = &[
    ".git",
    ".github",
    ".vscode",
    "coverage",
    "docs",
    "node_modules",
    "scripts",
    "src-tauri",
    "target",
];

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginListItem {
    #[serde(default)]
    pub isolated: bool,
    pub requires_consent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_access_error: Option<String>,
    #[serde(default)]
    pub mobile_unavailable_reason: Option<String>,
    pub plugin_id: i64,
    pub name: String,
    pub version: String,
    pub code: String,
    pub description: Option<String>,
    pub author: Option<String>,
    pub plugin_type: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub runtime: Option<PluginRuntimeManifest>,
    #[serde(default)]
    pub contributions: PluginContributions,
    pub is_active: bool,
    pub is_installed: bool,
    /// 安装来源；手动放进插件目录的插件没有记录。
    #[serde(default)]
    pub install_source: Option<PluginInstallSource>,
    /// plugin.json 声明的预览图（相对插件目录，已校验存在）。
    #[serde(default)]
    pub preview: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginConfigItem {
    pub config_id: i64,
    pub plugin_id: i64,
    pub config_key: String,
    pub config_value: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginDataItem {
    pub data_id: i64,
    pub plugin_id: i64,
    pub session_id: String,
    pub data_key: String,
    pub data_value: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginHookRegistrationItem {
    pub id: i64,
    pub plugin_id: i64,
    pub hook_name: String,
    pub hook_kind: String,
    pub priority: i64,
    pub timeout_ms: i64,
    pub failure_policy: String,
    pub is_active: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginHookAuditLogItem {
    pub id: i64,
    pub plugin_id: i64,
    pub hook_name: String,
    pub conversation_id: Option<i64>,
    pub message_id: Option<i64>,
    pub status: String,
    pub action: Option<String>,
    pub duration_ms: Option<i64>,
    pub error: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginAssistantConfigItem {
    pub config_id: i64,
    pub plugin_id: i64,
    pub assistant_id: i64,
    pub config_key: String,
    pub config_value: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginUpdateAssistantPromptRequest {
    pub assistant_id: i64,
    pub prompt: String,
    #[serde(default)]
    pub expected_prompt_id: Option<i64>,
    #[serde(default)]
    pub expected_old_prompt: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginDataQueryRequest {
    pub database: String,
    pub sql: String,
    #[serde(default)]
    pub params: Vec<JsonValue>,
    #[serde(default)]
    pub max_rows: Option<usize>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginStorageQueryRequest {
    pub sql: String,
    #[serde(default)]
    pub params: Vec<JsonValue>,
    #[serde(default)]
    pub max_rows: Option<usize>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginStorageExecuteRequest {
    pub sql: String,
    #[serde(default)]
    pub params: Vec<JsonValue>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginCreateConversationRequest {
    pub assistant_id: i64,
    #[serde(default)]
    pub conversation_name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginAppendMessageRequest {
    pub conversation_id: i64,
    pub message_type: String,
    pub content: String,
    #[serde(default)]
    pub metadata: Option<JsonValue>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginUpdateMessageMetadataRequest {
    pub message_id: i64,
    #[serde(default)]
    pub metadata: Option<JsonValue>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginComfyUiConnectionRequest {
    pub base_url: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginComfyUiGenerateRequest {
    pub base_url: String,
    pub workflow: JsonValue,
    pub prompt: String,
    #[serde(default)]
    pub prompt_node_id: Option<String>,
    #[serde(default)]
    pub prompt_input_name: Option<String>,
    pub conversation_id: i64,
    pub message_id: i64,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginComfyUiGenerateResult {
    pub prompt_id: String,
    pub attachment_id: i64,
    pub file_name: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginHttpRequestSpec {
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub query: HashMap<String, String>,
    #[serde(default)]
    pub body: Option<JsonValue>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginImagePollSpec {
    pub request: PluginHttpRequestSpec,
    pub task_id_path: String,
    pub status_path: String,
    #[serde(default)]
    pub success_values: Vec<String>,
    #[serde(default)]
    pub failure_values: Vec<String>,
    pub result_path: String,
    #[serde(default)]
    pub result_urls_path: Option<String>,
    #[serde(default)]
    pub parse_json_string: bool,
    #[serde(default = "default_poll_interval_ms")]
    pub interval_ms: u64,
    #[serde(default = "default_poll_timeout_ms")]
    pub timeout_ms: u64,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginImageTaskRequest {
    pub create: PluginHttpRequestSpec,
    pub poll: PluginImagePollSpec,
    pub conversation_id: i64,
    pub message_id: i64,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginImageTaskResult {
    pub task_id: String,
    pub attachment_id: i64,
    pub file_name: String,
}

fn default_poll_interval_ms() -> u64 { 1000 }
fn default_poll_timeout_ms() -> u64 { 180_000 }

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ComfyUiOutputImage {
    pub(crate) filename: String,
    pub(crate) subfolder: String,
    pub(crate) image_type: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginSqlQueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<JsonValue>>,
    pub row_count: usize,
    pub truncated: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginSqlExecuteResult {
    pub rows_affected: usize,
    pub last_insert_rowid: i64,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginDatabaseSchema {
    pub database: String,
    pub tables: Vec<PluginDatabaseTableSchema>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginDatabaseTableSchema {
    pub name: String,
    pub object_type: String,
    pub sql: Option<String>,
    pub columns: Vec<PluginDatabaseColumnSchema>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginDatabaseColumnSchema {
    pub name: String,
    pub data_type: String,
    pub not_null: bool,
    pub default_value: Option<String>,
    pub primary_key: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct PluginRegistryChangedEvent {
    reason: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginManifest {
    min_aipp_version: Option<String>,
    id: Option<String>,
    code: Option<String>,
    name: Option<String>,
    version: Option<String>,
    description: Option<String>,
    author: Option<String>,
    #[serde(default, alias = "pluginType", alias = "pluginTypes", alias = "type")]
    plugin_types: Vec<String>,
    #[serde(default)]
    kinds: Vec<String>,
    #[serde(default)]
    permissions: Vec<String>,
    #[serde(default)]
    runtime: Option<PluginRuntimeManifest>,
    #[serde(default)]
    entry: Option<String>,
    #[serde(default)]
    activation_events: Vec<String>,
    #[serde(default)]
    contributions: PluginContributions,
    /// 预览图，相对插件目录的路径；第一张用作卡片缩略图。
    #[serde(default)]
    preview: Vec<String>,
}

#[derive(Debug, Clone)]
struct DiscoveredPlugin {
    permissions: Vec<String>,
    code: String,
    name: String,
    version: String,
    description: Option<String>,
    author: Option<String>,
    plugin_type: Vec<String>,
    runtime: PluginRuntimeManifest,
    contributions: PluginContributions,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct PluginContributions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_app: Option<super::group_apps::GroupApp>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_tools: Vec<super::group_apps::MemberTool>,
    #[serde(default)]
    pub bangs: Vec<PluginBangContribution>,
    #[serde(default)]
    pub hooks: Vec<PluginHookContribution>,
    #[serde(default)]
    pub views: Vec<PluginViewContribution>,
    #[serde(default)]
    pub actions: Vec<PluginActionContribution>,
    #[serde(default)]
    pub slots: Vec<PluginSlotContribution>,
    #[serde(default)]
    pub assistant_form_fields: Vec<PluginAssistantFormFieldContribution>,
    #[serde(default)]
    pub avatars: Vec<JsonValue>,
    #[serde(default)]
    pub accessories: Vec<JsonValue>,
    #[serde(default)]
    pub legacy_assistant_type: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginViewContribution {
    pub id: String,
    pub location: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginActionContribution {
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub when: Option<String>,
    pub id: String,
    pub location: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub order: Option<i64>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginSlotContribution {
    pub id: String,
    pub location: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub order: Option<i64>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginAssistantFormFieldContribution {
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub field_type: String,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub tooltip: Option<String>,
    #[serde(default)]
    pub default_value: Option<JsonValue>,
    #[serde(default)]
    pub options: Vec<PluginSelectOption>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginSelectOption {
    pub value: String,
    pub label: String,
    #[serde(default)]
    pub tooltip: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginRuntimeManifest {
    #[serde(rename = "type")]
    pub runtime_type: String,
    #[serde(default)]
    pub entry: String,
    #[serde(default)]
    pub protocol: Option<String>,
    #[serde(default)]
    pub checksum: Option<String>,
}

impl Default for PluginRuntimeManifest {
    fn default() -> Self {
        Self {
            runtime_type: "js".to_string(),
            entry: "dist/main.js".to_string(),
            protocol: None,
            checksum: None,
        }
    }
}

fn default_hook_kind() -> String {
    "event".to_string()
}

fn default_hook_priority() -> i64 {
    100
}

fn default_hook_timeout_ms() -> i64 {
    3000
}

fn default_hook_failure_policy() -> String {
    "log".to_string()
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginHookContribution {
    pub name: String,
    #[serde(default = "default_hook_kind")]
    pub kind: String,
    #[serde(default = "default_hook_priority")]
    pub priority: i64,
    #[serde(default = "default_hook_timeout_ms")]
    pub timeout_ms: i64,
    #[serde(default = "default_hook_failure_policy")]
    pub failure_policy: String,
    #[serde(default = "default_hook_active")]
    pub is_active: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginBangContribution {
    pub name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub complete: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub bang_type: Option<String>,
    pub executor: PluginBangExecutor,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PluginBangExecutor {
    #[serde(rename_all = "camelCase")]
    BuiltinTool {
        #[serde(default)]
        command: Option<String>,
        tool_name: String,
        #[serde(default)]
        arguments: HashMap<String, PluginBangArgumentSpec>,
    },
    #[serde(rename_all = "camelCase")]
    McpTool {
        server: String,
        tool_name: String,
        #[serde(default)]
        arguments: HashMap<String, PluginBangArgumentSpec>,
    },
    #[serde(rename_all = "camelCase")]
    PluginMcpTool {
        server: PluginBangServerDefinition,
        tool_name: String,
        #[serde(default)]
        arguments: HashMap<String, PluginBangArgumentSpec>,
    },
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginBangServerDefinition {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub transport_type: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub environment_variables: HashMap<String, String>,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub timeout: Option<i32>,
    #[serde(default)]
    pub is_long_running: bool,
    #[serde(default)]
    pub proxy_enabled: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginBangArgumentSpec {
    pub source: PluginBangArgumentSource,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub index: Option<usize>,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: Option<serde_json::Value>,
    #[serde(default)]
    pub value_type: Option<PluginBangArgumentValueType>,
    #[serde(default)]
    pub value: Option<serde_json::Value>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub enum PluginBangArgumentSource {
    Raw,
    Arg,
    FirstArg,
    Named,
    Context,
    Const,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub enum PluginBangArgumentValueType {
    String,
    Number,
    Boolean,
    Json,
}

#[derive(Debug, Clone)]
pub struct ResolvedPluginManifest {
    pub plugin_id: Option<i64>,
    pub code: String,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    pub author: Option<String>,
    pub plugin_type: Vec<String>,
    pub permissions: Vec<String>,
    pub runtime: PluginRuntimeManifest,
    pub activation_events: Vec<String>,
    pub contributions: PluginContributions,
    pub plugin_dir: PathBuf,
    pub preview: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficialPlugin {
    pub id: String,
    pub code: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, alias = "pluginType", alias = "pluginTypes")]
    pub plugin_types: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub min_aipp_version: Option<String>,
    #[serde(default)]
    pub source: Option<PluginInstallRecipeSource>,
    #[serde(default)]
    pub dirs: Vec<PluginInstallRecipeDir>,
    #[serde(default)]
    pub download_url: Option<String>,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub is_experimental: bool,
    #[serde(default)]
    pub is_installed: bool,
    #[serde(default)]
    pub installed_version: Option<String>,
    #[serde(default)]
    pub is_active: bool,
    /// helper 托管的预览图地址；只接受可信前缀，其余在 normalize 时丢弃。
    #[serde(default)]
    pub preview_images: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginInstallRecipeSource {
    #[serde(rename = "type", alias = "source_type")]
    pub source_type: PluginInstallRecipeSourceType,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(rename = "ref", alias = "git_ref", default = "default_git_ref")]
    pub git_ref: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum PluginInstallRecipeSourceType {
    #[serde(rename = "github", alias = "git_hub")]
    GitHub,
    #[serde(rename = "zip")]
    Zip,
    #[serde(rename = "localZip", alias = "local_zip", alias = "file")]
    LocalZip,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginInstallRecipeDir {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInstallValidation {
    pub is_installable: bool,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInstallPlanPlugin {
    pub from: String,
    pub to: String,
    pub code: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    pub detected_manifest_file: String,
    pub detected_entry_file: String,
    pub normalized_entry_file: String,
    pub plugin_type: Vec<String>,
    pub permissions: Vec<String>,
    pub runtime: PluginRuntimeManifest,
    pub contributions: PluginContributions,
    pub added_permissions: Vec<String>,
    pub source_changed: bool,
    pub will_replace: bool,
    pub installed_version: Option<String>,
    pub validation: PluginInstallValidation,
    pub preview: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginArchiveInspection {
    pub source: PluginInstallRecipeSource,
    pub source_label: String,
    pub download_url: String,
    pub target_directory: String,
    pub archive_sha256: String,
    pub plugins: Vec<PluginInstallPlanPlugin>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginArchiveInstallResult {
    pub source: PluginInstallRecipeSource,
    pub source_label: String,
    pub download_url: String,
    pub target_directory: String,
    pub archive_sha256: String,
    pub installed_plugins: Vec<PluginInstallPlanPlugin>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginDetailItem {
    pub plugin_id: Option<i64>,
    pub code: String,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    pub author: Option<String>,
    pub plugin_type: Vec<String>,
    pub permissions: Vec<String>,
    pub runtime: PluginRuntimeManifest,
    pub contributions: PluginContributions,
    pub is_installed: bool,
    pub is_active: bool,
    pub plugin_dir: String,
    pub entry_path: String,
    pub entry_sha256: Option<String>,
    pub configs: Vec<PluginConfigItem>,
    pub hook_registrations: Vec<PluginHookRegistrationItem>,
}

fn default_git_ref() -> String {
    "main".to_string()
}

fn default_hook_active() -> bool {
    true
}

pub(crate) fn emit_plugin_registry_changed(app_handle: &tauri::AppHandle, reason: &str) {
    let payload = PluginRegistryChangedEvent { reason: reason.to_string() };
    if let Err(e) = app_handle.emit("plugin_registry_changed", payload) {
        warn!(error = %e, "Failed to emit plugin_registry_changed");
    }
}

fn plugin_file_error(path: &Path, error: std::io::Error) -> String {
    let kind = if error.kind() == std::io::ErrorKind::PermissionDenied {
        "PLUGIN_FILE_PERMISSION_DENIED"
    } else {
        "PLUGIN_FILE_ERROR"
    };
    format!("{kind}: {}: {error}", path.display())
}

pub(crate) fn get_plugin_root_path(app_handle: &tauri::AppHandle) -> Result<PathBuf, String> {
    let app_data_dir = app_handle.path().app_data_dir().map_err(|e| e.to_string())?;
    let plugin_root = app_data_dir.join("plugin");
    fs::create_dir_all(&plugin_root).map_err(|e| plugin_file_error(&plugin_root, e))?;
    Ok(plugin_root)
}

fn plugin_entry_exists(app_handle: &tauri::AppHandle, code: &str) -> bool {
    get_plugin_root_path(app_handle)
        .is_ok_and(|root| probe_plugin_entry(&root.join(code)).unwrap_or(false))
}

// Manually installed legacy plugins may only have dist/main.js.
fn probe_plugin_entry(plugin_dir: &Path) -> Result<bool, String> {
    let manifest_path = plugin_dir.join("plugin.json");
    let manifest = match fs::read(&manifest_path) {
        Ok(bytes) => serde_json::from_slice::<PluginManifest>(&bytes).ok(),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(format!("{}: {e}", manifest_path.display()));
        }
        Err(_) => None,
    };
    let runtime = manifest.as_ref().map(resolve_runtime_manifest).unwrap_or_default();
    let entry = plugin_dir.join(runtime.entry);
    match fs::metadata(&entry) {
        Ok(info) => Ok(info.is_file()),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            Err(format!("{}: {e}", entry.display()))
        }
        Err(_) => Ok(false),
    }
}

fn normalize_plugin_type_name(raw: &str) -> Option<String> {
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    let key = value.to_ascii_lowercase();
    let normalized = match key.as_str() {
        "assistant" | "assistanttype" => "assistantType".to_string(),
        "ui" | "interface" | "interfacetype" => "interfaceType".to_string(),
        "worker" | "application" | "applicationtype" => "applicationType".to_string(),
        "theme" | "themetype" => "themeType".to_string(),
        "avatar" | "avatartype" => "avatarType".to_string(),
        "markdown" | "markdowntype" => "markdownType".to_string(),
        "message" | "messagetype" => "messageType".to_string(),
        "tool" | "tooltype" => "toolType".to_string(),
        "export" | "exporttype" => "exportType".to_string(),
        _ => value.to_string(),
    };
    Some(normalized)
}

fn normalize_plugin_types(raw_values: &[String]) -> Vec<String> {
    let mut unique = HashSet::new();
    let mut normalized = Vec::new();
    for value in raw_values {
        if let Some(item) = normalize_plugin_type_name(value) {
            let key = item.to_ascii_lowercase();
            if unique.insert(key) {
                normalized.push(item);
            }
        }
    }
    if normalized.is_empty() {
        vec!["assistantType".to_string()]
    } else {
        normalized
    }
}

fn normalize_permissions(raw_values: &[String]) -> Vec<String> {
    let mut unique = HashSet::new();
    let mut normalized = Vec::new();
    for value in raw_values {
        let permission = value.trim().to_ascii_lowercase();
        if permission.is_empty() {
            continue;
        }
        if unique.insert(permission.clone()) {
            normalized.push(permission);
        }
    }
    normalized
}

fn permission_matches(granted: &str, required: &str) -> bool {
    if granted == "*" || granted == required {
        return true;
    }
    if let Some(prefix) = granted.strip_suffix(".*") {
        return required.starts_with(&format!("{}.", prefix));
    }
    false
}

fn was_granted(permissions: &[String], required: &str) -> bool {
    permissions.iter().any(|grant| if required.starts_with("hook.") {
        grant == required
    } else {
        permission_matches(grant, required)
    })
}

fn assert_plugin_permission(
    app_handle: &tauri::AppHandle,
    plugin_id: i64,
    permission: &str,
) -> Result<ResolvedPluginManifest, String> {
    ensure_mobile_plugin(app_handle, plugin_id)?;
    let db = PluginDatabase::new(app_handle).map_err(|e| e.to_string())?;
    sync_registry(&db, app_handle)?;
    authorized_manifest(&db, app_handle, plugin_id, permission)
}

pub(super) fn authorized_manifest(db: &PluginDatabase, app_handle: &tauri::AppHandle, plugin_id: i64, permission: &str) -> Result<ResolvedPluginManifest,String> {
    let plugin = db
        .get_plugin(plugin_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("Plugin not found: {}", plugin_id))?;
    let is_active = db
        .get_plugin_status(plugin_id)
        .map_err(|e| e.to_string())?
        .map(|status| status.is_active)
        .unwrap_or(false);
    if !is_active {
        return Err(format!("Plugin is disabled: {}", plugin.folder_name));
    }
    let mut manifest = resolve_plugin_manifest_for_code(app_handle, &plugin.folder_name)
        .ok_or_else(|| format!("Plugin manifest not found or invalid: {}", plugin.folder_name))?;
    let required = permission.trim().to_ascii_lowercase();
    let has_permission =
        manifest.permissions.iter().any(|granted| permission_matches(granted, &required));
    let approved: Vec<String> = db.grant(plugin_id).map_err(|e|e.to_string())?
        .and_then(|g|g.1).map(|json|serde_json::from_str(&json)).transpose().map_err(|e|e.to_string())?.unwrap_or_default();
    if !has_permission || !approved.iter().any(|p| permission_matches(p,&required)) {
        return Err(format!(
            "Plugin '{}' lacks required permission '{}'",
            plugin.folder_name, required
        ));
    }
    manifest.plugin_id = Some(plugin_id);
    Ok(manifest)
}

fn normalize_plugin_database_name(database: &str) -> Result<(&'static str, &'static str, String), String> {
    let normalized = database.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "conversation" | "scheduled_task" | "scheduled-tasks" | "scheduledtasks" => Ok((
            "conversation",
            "conversation.db",
            "data.read.conversation".to_string(),
        )),
        "assistant" => Ok(("assistant", "assistant.db", "data.read.assistant".to_string())),
        "llm" | "model" | "models" => Ok(("llm", "llm.db", "data.read.llm".to_string())),
        "mcp" => Ok(("mcp", "mcp.db", "data.read.mcp".to_string())),
        "plugin" => Ok(("plugin", "plugin.db", "data.read.plugin".to_string())),
        "system" => Ok(("system", "system.db", "data.read.system".to_string())),
        "artifacts" | "artifact" => Ok(("artifacts", "artifacts.db", "data.read.artifacts".to_string())),
        _ => Err(format!("Unsupported plugin data database: {}", database)),
    }
}

fn validate_single_statement(sql: &str) -> Result<String, String> {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return Err("SQL cannot be empty".to_string());
    }
    if trimmed.contains(';') {
        return Err("Only a single SQL statement without semicolons is allowed".to_string());
    }
    Ok(trimmed.to_string())
}

fn validate_readonly_sql(sql: &str) -> Result<String, String> {
    let trimmed = validate_single_statement(sql)?;
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("select") || lower.starts_with("with")) {
        return Err("Only SELECT or WITH read-only queries are allowed".to_string());
    }
    Ok(trimmed)
}

fn validate_storage_execute_sql(sql: &str) -> Result<String, String> {
    let trimmed = validate_single_statement(sql)?;
    let lower = trimmed.to_ascii_lowercase();
    let forbidden = ["attach", "detach", "pragma writable_schema", "vacuum into"];
    if forbidden.iter().any(|keyword| lower.contains(keyword)) {
        return Err("Storage SQL contains a forbidden operation".to_string());
    }
    Ok(trimmed)
}

fn clamp_query_max_rows(max_rows: Option<usize>) -> usize {
    max_rows
        .unwrap_or(DEFAULT_PLUGIN_QUERY_MAX_ROWS)
        .clamp(1, ABSOLUTE_PLUGIN_QUERY_MAX_ROWS)
}

fn json_to_sql_param(value: &JsonValue) -> Box<dyn ToSql> {
    match value {
        JsonValue::Null => Box::new(rusqlite::types::Null),
        JsonValue::Bool(value) => Box::new(*value),
        JsonValue::Number(number) => {
            if let Some(value) = number.as_i64() {
                Box::new(value)
            } else if let Some(value) = number.as_f64() {
                Box::new(value)
            } else {
                Box::new(number.to_string())
            }
        }
        JsonValue::String(value) => Box::new(value.clone()),
        JsonValue::Array(_) | JsonValue::Object(_) => Box::new(value.to_string()),
    }
}

fn row_value_to_json(row: &rusqlite::Row, index: usize) -> Result<JsonValue, String> {
    use base64::Engine;
    use rusqlite::types::ValueRef;

    let value = row.get_ref(index).map_err(|e| format!("Failed to read column: {}", e))?;
    Ok(match value {
        ValueRef::Null => JsonValue::Null,
        ValueRef::Integer(value) => JsonValue::Number(value.into()),
        ValueRef::Real(value) => serde_json::Number::from_f64(value)
            .map(JsonValue::Number)
            .unwrap_or(JsonValue::Null),
        ValueRef::Text(value) => {
            let text = std::str::from_utf8(value).map_err(|e| format!("Invalid UTF-8: {}", e))?;
            JsonValue::String(text.to_string())
        }
        ValueRef::Blob(value) => JsonValue::String(format!(
            "base64:{}",
            base64::engine::general_purpose::STANDARD.encode(value)
        )),
    })
}

fn execute_readonly_query(
    conn: &Connection,
    sql: &str,
    params: Vec<JsonValue>,
    max_rows: usize,
) -> Result<PluginSqlQueryResult, String> {
    let sql = validate_readonly_sql(sql)?;
    let mut stmt =
        conn.prepare(&sql).map_err(|e| format!("Failed to prepare plugin query: {}", e))?;
    if !stmt.readonly() {
        return Err("Only read-only queries are allowed".to_string());
    }

    let columns: Vec<String> = stmt.column_names().map(str::to_owned).collect();
    let params_vec: Vec<Box<dyn ToSql>> = params.iter().map(json_to_sql_param).collect();
    let param_refs: Vec<&dyn ToSql> = params_vec.iter().map(|value| value.as_ref()).collect();
    let mut rows = stmt
        .query(param_refs.as_slice())
        .map_err(|e| format!("Failed to execute plugin query: {}", e))?;
    let mut result_rows = Vec::new();
    let mut truncated = false;

    while let Some(row) = rows.next().map_err(|e| format!("Failed to fetch query row: {}", e))? {
        if result_rows.len() >= max_rows {
            truncated = true;
            break;
        }
        let mut row_values = Vec::with_capacity(columns.len());
        for index in 0..columns.len() {
            row_values.push(row_value_to_json(row, index)?);
        }
        result_rows.push(row_values);
    }

    Ok(PluginSqlQueryResult {
        row_count: result_rows.len(),
        columns,
        rows: result_rows,
        truncated,
    })
}

fn execute_storage_statement(
    conn: &Connection,
    sql: &str,
    params: Vec<JsonValue>,
) -> Result<PluginSqlExecuteResult, String> {
    let sql = validate_storage_execute_sql(sql)?;
    let params_vec: Vec<Box<dyn ToSql>> = params.iter().map(json_to_sql_param).collect();
    let param_refs: Vec<&dyn ToSql> = params_vec.iter().map(|value| value.as_ref()).collect();
    let rows_affected = conn
        .execute(&sql, param_refs.as_slice())
        .map_err(|e| format!("Failed to execute plugin storage statement: {}", e))?;
    Ok(PluginSqlExecuteResult {
        rows_affected,
        last_insert_rowid: conn.last_insert_rowid(),
    })
}

fn quote_sql_identifier(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

fn read_database_schema(conn: &Connection, database: &str) -> Result<PluginDatabaseSchema, String> {
    let mut stmt = conn
        .prepare(
            "SELECT name, type, sql
             FROM sqlite_master
             WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%'
             ORDER BY type ASC, name ASC",
        )
        .map_err(|e| format!("Failed to prepare schema query: {}", e))?;
    let table_rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(|e| format!("Failed to query database schema: {}", e))?;

    let mut tables = Vec::new();
    for table_row in table_rows {
        let (name, object_type, sql) =
            table_row.map_err(|e| format!("Failed to read schema row: {}", e))?;
        let pragma_sql = format!("PRAGMA table_info({})", quote_sql_identifier(&name));
        let mut column_stmt = conn
            .prepare(&pragma_sql)
            .map_err(|e| format!("Failed to prepare column schema query: {}", e))?;
        let column_rows = column_stmt
            .query_map([], |row| {
                Ok(PluginDatabaseColumnSchema {
                    name: row.get(1)?,
                    data_type: row.get(2)?,
                    not_null: row.get::<_, i64>(3)? != 0,
                    default_value: row.get(4)?,
                    primary_key: row.get::<_, i64>(5)? != 0,
                })
            })
            .map_err(|e| format!("Failed to query table columns: {}", e))?;
        let columns = column_rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to read table columns: {}", e))?;
        tables.push(PluginDatabaseTableSchema { name, object_type, sql, columns });
    }

    Ok(PluginDatabaseSchema { database: database.to_string(), tables })
}

fn open_readonly_app_database(
    app_handle: &tauri::AppHandle,
    db_file: &str,
) -> Result<Connection, String> {
    let db_path = crate::db::get_db_path(app_handle, db_file)?;
    Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("Failed to open read-only plugin data database: {}", e))
}

fn validate_plugin_code_for_storage(code: &str) -> Result<(), String> {
    if code.is_empty() {
        return Err("Plugin code cannot be empty".to_string());
    }
    if !code.chars().all(|value| value.is_ascii_alphanumeric() || value == '-' || value == '_') {
        return Err(format!("Plugin code is not valid for private storage: {}", code));
    }
    Ok(())
}

fn private_storage_path(db: &PluginDatabase, dir: &Path, code: &str, id: i64) -> Result<PathBuf, String> {
    validate_target_dir_name(code)?;
    if db.uses_legacy_storage(code, id).map_err(|e| e.to_string())? {
        Ok(dir.join(format!("{code}.db")))
    } else {
        Ok(dir.join("instances").join(format!("{id}.db")))
    }
}

fn source_key(source: Option<&PluginInstallSource>) -> String {
    match source {
        Some(s) => format!("{}:{}", s.kind, s.official_id.as_deref().unwrap_or(&s.source_label)),
        None => "directory".into(),
    }
}

fn open_plugin_storage_database(
    db: &PluginDatabase, app_handle: &tauri::AppHandle,
    manifest: &ResolvedPluginManifest,
) -> Result<Connection, String> {
    validate_plugin_code_for_storage(&manifest.code)?;
    let app_data_dir = app_handle.path().app_data_dir().map_err(|e| e.to_string())?;
    let storage_dir = app_data_dir.join("plugin_data");
    fs::create_dir_all(&storage_dir).map_err(|e| e.to_string())?;
    let id = manifest.plugin_id.ok_or("插件未注册")?;
    let db_path = private_storage_path(db, &storage_dir, &manifest.code, id)?;
    fs::create_dir_all(db_path.parent().ok_or("插件数据目录无效")?).map_err(|e| e.to_string())?;
    let mut conn = Connection::open(db_path)
        .map_err(|e| format!("Failed to open plugin private storage database: {}", e))?;
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000;")
        .map_err(|e| format!("Failed to initialize plugin private storage database: {}", e))?;
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    conn.authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
        AuthAction::Attach { .. } | AuthAction::Detach { .. } | AuthAction::CreateVtable { .. } => Authorization::Deny,
        AuthAction::Pragma { pragma_name, .. } if !pragma_name.eq_ignore_ascii_case("table_info") => Authorization::Deny,
        _ => Authorization::Allow,
    })).map_err(|e| format!("无法设置插件私有数据库的访问权限：{e}"))?;
    Ok(conn)
}

fn parse_plugin_types(raw: Option<&str>) -> Vec<String> {
    let Some(raw_value) = raw else {
        return vec!["assistantType".to_string()];
    };
    let trimmed = raw_value.trim();
    if trimmed.is_empty() {
        return vec!["assistantType".to_string()];
    }

    if let Ok(types) = serde_json::from_str::<Vec<String>>(trimmed) {
        return normalize_plugin_types(&types);
    }

    let csv_types: Vec<String> = trimmed
        .split(',')
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect();
    normalize_plugin_types(&csv_types)
}

fn plugin_types_to_json(types: &[String]) -> Result<Option<String>, String> {
    let normalized = normalize_plugin_types(types);
    serde_json::to_string(&normalized).map(Some).map_err(|e| e.to_string())
}

fn normalize_runtime_type(raw: &str) -> String {
    let normalized = raw.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return "js".to_string();
    }
    match normalized.as_str() {
        "wasm" | "rust-wasm" | "rustwasm" => "wasm".to_string(),
        "process" | "stdio" => "process".to_string(),
        "native" => "native".to_string(),
        "mock" => "mock".to_string(),
        "declarative" | "asset" | "assets" => "declarative".to_string(),
        "js" | "javascript" => "js".to_string(),
        _ => normalized,
    }
}

fn resolve_runtime_manifest(manifest: &PluginManifest) -> PluginRuntimeManifest {
    let mut runtime = manifest.runtime.clone().unwrap_or_else(|| PluginRuntimeManifest {
        runtime_type: "js".to_string(),
        entry: manifest.entry.clone().unwrap_or_else(|| "dist/main.js".to_string()),
        protocol: None,
        checksum: None,
    });
    runtime.runtime_type = normalize_runtime_type(&runtime.runtime_type);
    if runtime.entry.trim().is_empty() {
        runtime.entry = if runtime.runtime_type == "declarative" {
            "plugin.json".to_string()
        } else {
            "dist/main.js".to_string()
        };
    }
    runtime
}

/// Hooks dispatch only on an exact `hook.<name>` grant (see `plugin/hook_bus.rs`); wildcard
/// permissions never cover them. Returns the declared hooks lacking that grant.
fn hooks_missing_exact_permission(hooks: &[PluginHookContribution], permissions: &[String]) -> Vec<String> {
    hooks
        .iter()
        .map(|hook| hook.name.trim())
        .filter(|name| !name.is_empty())
        .filter(|name| !permissions.iter().any(|granted| granted.eq_ignore_ascii_case(&format!("hook.{name}"))))
        .map(str::to_string)
        .collect()
}

fn hook_contributions_to_registrations(
    hooks: &[PluginHookContribution],
) -> Vec<NewPluginHookRegistration> {
    hooks
        .iter()
        .filter(|hook| !hook.name.trim().is_empty())
        .map(|hook| NewPluginHookRegistration {
            hook_name: hook.name.trim().to_string(),
            hook_kind: hook.kind.trim().to_ascii_lowercase(),
            priority: hook.priority,
            timeout_ms: hook.timeout_ms.max(1),
            failure_policy: hook.failure_policy.trim().to_ascii_lowercase(),
            is_active: hook.is_active,
        })
        .collect()
}

fn read_plugin_manifest(path: &Path) -> Option<PluginManifest> {
    if !path.is_file() {
        return None;
    }

    let raw = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(e) => {
            warn!(error = %e, manifest = %path.display(), "Failed to read plugin manifest");
            return None;
        }
    };

    match serde_json::from_str::<PluginManifest>(&raw) {
        Ok(manifest) => Some(manifest),
        Err(e) => {
            warn!(error = %e, manifest = %path.display(), "Failed to parse plugin manifest");
            None
        }
    }
}

fn resolve_plugin_manifest_from_dir(dir_path: &Path, code: &str) -> Option<ResolvedPluginManifest> {
    let manifest = read_plugin_manifest(&dir_path.join("plugin.json"));
    let (
        name,
        version,
        description,
        author,
        plugin_type,
        permissions,
        runtime,
        activation_events,
        contributions,
        preview,
    ) =
        if let Some(manifest_data) = manifest {
            let runtime = resolve_runtime_manifest(&manifest_data);
            let mut raw_types = manifest_data.plugin_types;
            raw_types.extend(manifest_data.kinds);

            let declared_code =
                manifest_data.code.or(manifest_data.id).unwrap_or_else(|| code.to_string());
            if declared_code != code {
                warn!(
                    folder = %code,
                    manifest_code = %declared_code,
                    "Plugin folder code and manifest code mismatch, using folder code"
                );
            }

            (
                manifest_data.name.unwrap_or_else(|| code.to_string()),
                manifest_data.version.unwrap_or_else(|| "0.0.0".to_string()),
                manifest_data.description,
                manifest_data.author,
                normalize_plugin_types(&raw_types),
                normalize_permissions(&manifest_data.permissions),
                runtime,
                manifest_data.activation_events,
                manifest_data.contributions,
                sanitize_preview_paths(dir_path, &manifest_data.preview),
            )
        } else {
            let runtime = PluginRuntimeManifest::default();
            (
                code.to_string(),
                "0.0.0".to_string(),
                None,
                None,
                vec!["assistantType".to_string()],
                Vec::new(),
                runtime,
                vec!["onStartup:ui".to_string()],
                PluginContributions::default(),
                Vec::new(),
            )
        };

    if !dir_path.join(&runtime.entry).is_file() {
        warn!(
            plugin_code = %code,
            entry = %runtime.entry,
            "Plugin runtime entry is missing"
        );
        return None;
    }

    Some(ResolvedPluginManifest {
        plugin_id: None,
        code: code.to_string(),
        name,
        version,
        description,
        author,
        plugin_type,
        permissions,
        runtime,
        activation_events,
        contributions,
        plugin_dir: dir_path.to_path_buf(),
        preview,
    })
}

const PLUGIN_PREVIEW_MAX_IMAGES: usize = 6;
const PLUGIN_PREVIEW_MAX_BYTES: u64 = 2 * 1024 * 1024;
/// helper 托管预览图的唯一可信前缀，与前端应用图标的 TRUSTED_ICON_PREFIX 同域。
const TRUSTED_PLUGIN_PREVIEW_PREFIX: &str = "https://aipp-helper.xiejingyang.com/plugin-previews/";

fn plugin_preview_mime(path: &str) -> Option<&'static str> {
    let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "svg" => Some("image/svg+xml"),
        _ => None,
    }
}

/// 只保留插件目录内、受支持格式、真实存在的预览图；非法项记日志后丢弃，不影响插件加载。
fn sanitize_preview_paths(dir_path: &Path, raw: &[String]) -> Vec<String> {
    let mut result = Vec::new();
    for item in raw {
        let path = item.trim().trim_start_matches("./");
        if validate_relative_source_path(path).is_err() || plugin_preview_mime(path).is_none() {
            warn!(preview = %item, plugin_dir = %dir_path.display(), "Ignored invalid plugin preview path");
            continue;
        }
        if !dir_path.join(path).is_file() {
            warn!(preview = %item, plugin_dir = %dir_path.display(), "Plugin preview image not found");
            continue;
        }
        if !result.iter().any(|existing| existing == path) {
            result.push(path.to_string());
        }
        if result.len() == PLUGIN_PREVIEW_MAX_IMAGES {
            break;
        }
    }
    result
}

fn sanitize_official_preview_images(raw: &[String]) -> Vec<String> {
    raw.iter()
        .map(|url| url.trim())
        .filter(|url| url.starts_with(TRUSTED_PLUGIN_PREVIEW_PREFIX) && !url.contains(".."))
        .take(PLUGIN_PREVIEW_MAX_IMAGES)
        .map(str::to_string)
        .collect()
}

fn resolve_plugin_manifest_for_code(
    app_handle: &tauri::AppHandle,
    code: &str,
) -> Option<ResolvedPluginManifest> {
    get_plugin_root_path(app_handle)
        .ok()
        .and_then(|root| resolve_plugin_manifest_from_dir(&root.join(code), code))
}

impl PluginInstallRecipeSource {
    fn validate(&self) -> Result<(), String> {
        match self.source_type {
            PluginInstallRecipeSourceType::GitHub => {
                let repo =
                    self.repo.as_deref().ok_or_else(|| "GitHub source requires repo".to_string())?;
                validate_github_repo(repo)?;
                if self.git_ref.trim().is_empty() {
                    return Err("Git ref cannot be empty".to_string());
                }
            }
            PluginInstallRecipeSourceType::Zip => {
                let url = self.url.as_deref().ok_or_else(|| "Zip source requires url".to_string())?;
                validate_zip_url(url)?;
            }
            PluginInstallRecipeSourceType::LocalZip => {
                let path = self
                    .path
                    .as_deref()
                    .ok_or_else(|| "Local zip source requires path".to_string())?;
                validate_local_zip_path(path)?;
            }
        }
        Ok(())
    }

    fn archive_url(&self) -> Result<String, String> {
        self.validate()?;
        match self.source_type {
            PluginInstallRecipeSourceType::GitHub => Ok(format!(
                "https://codeload.github.com/{}/zip/{}",
                self.repo.as_deref().unwrap_or_default(),
                self.git_ref
            )),
            PluginInstallRecipeSourceType::Zip => Ok(self.url.clone().unwrap_or_default()),
            PluginInstallRecipeSourceType::LocalZip => Ok(self.path.clone().unwrap_or_default()),
        }
    }

    fn source_label(&self) -> String {
        match self.source_type {
            PluginInstallRecipeSourceType::GitHub => {
                format!("{}#{}", self.repo.as_deref().unwrap_or_default(), self.git_ref)
            }
            PluginInstallRecipeSourceType::Zip => self.url.clone().unwrap_or_default(),
            PluginInstallRecipeSourceType::LocalZip => self.path.clone().unwrap_or_default(),
        }
    }
}

impl OfficialPlugin {
    fn resolve_source(&self) -> Result<PluginInstallRecipeSource, String> {
        if let Some(source) = &self.source {
            source.validate()?;
            return Ok(source.clone());
        }
        if let Some(download_url) = &self.download_url {
            let source = PluginInstallRecipeSource {
                source_type: PluginInstallRecipeSourceType::Zip,
                repo: None,
                git_ref: default_git_ref(),
                url: Some(download_url.clone()),
                path: None,
            };
            source.validate()?;
            return Ok(source);
        }
        Err(format!("Official plugin {} is missing source information", self.id))
    }

    fn normalize(mut self, app_handle: &tauri::AppHandle) -> Result<Self, String> {
        let source = self.resolve_source()?;
        validate_plugin_install_dirs(&self.dirs, false)?;
        if self.source_url.is_none() {
            self.source_url = Some(official_plugin_source_url(&source));
        }
        self.source = Some(source);
        self.plugin_types = normalize_plugin_types(&self.plugin_types);
        self.permissions = normalize_permissions(&self.permissions);
        self.preview_images = sanitize_official_preview_images(&self.preview_images);
        enrich_official_plugin_install_state(&mut self, app_handle)?;
        Ok(self)
    }
}

/// 安装来源记录的 kind；官方必须经过 [`verify_official_install`]。
fn install_source_kind(source: &PluginInstallRecipeSource) -> &'static str {
    match source.source_type {
        PluginInstallRecipeSourceType::GitHub => "github",
        PluginInstallRecipeSourceType::Zip => "zip",
        PluginInstallRecipeSourceType::LocalZip => "localZip",
    }
}

fn same_install_source(a: &PluginInstallRecipeSource, b: &PluginInstallRecipeSource) -> bool {
    a.source_type == b.source_type
        && a.repo.as_deref().map(str::to_ascii_lowercase) == b.repo.as_deref().map(str::to_ascii_lowercase)
        && a.git_ref == b.git_ref
        && a.url == b.url
        && a.path == b.path
}

/// 核对一次安装请求确实对应官方目录里的条目：来源一致、带 sha256 且与请求一致、目标目录在条目声明内。
/// 返回 Err 时说明具体哪一项对不上，调用方据此拒绝把这次安装记为官方。
fn verify_official_install(
    entry: &OfficialPlugin,
    source: &PluginInstallRecipeSource,
    selections: &[PluginInstallRecipeDir],
    expected_sha256: Option<&str>,
) -> Result<(), String> {
    let entry_source = entry.resolve_source()?;
    if !same_install_source(&entry_source, source) {
        return Err(format!("安装来源 {} 与官方条目 {} 的来源 {} 不一致", source.source_label(), entry.id, entry_source.source_label()));
    }
    let entry_sha = entry.sha256.as_deref().map(normalize_sha256_value).filter(|v| !v.is_empty())
        .ok_or_else(|| format!("官方条目 {} 没有提供 sha256，无法校验安装包", entry.id))?;
    let requested = expected_sha256.map(normalize_sha256_value).unwrap_or_default();
    if requested != entry_sha {
        return Err(format!("安装请求的 sha256 与官方条目 {} 不一致", entry.id));
    }
    if !entry.dirs.is_empty() {
        for selection in selections {
            if !entry.dirs.iter().any(|dir| dir.from == selection.from && dir.to == selection.to) {
                return Err(format!("目录 {} 不在官方条目 {} 的安装范围内", selection.to, entry.id));
            }
        }
    }
    Ok(())
}

struct TempPluginExtractDir {
    path: PathBuf,
}

impl TempPluginExtractDir {
    fn new(prefix: &str) -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!("{}_{}", prefix, uuid::Uuid::new_v4()));
        fs::create_dir_all(&path).map_err(|e| {
            format!("Failed to create temporary plugin extraction directory {}: {}", path.display(), e)
        })?;
        Ok(Self { path })
    }
}

impl Drop for TempPluginExtractDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct DownloadedPluginArchive {
    _temp_dir: TempPluginExtractDir,
    repo_root: PathBuf,
    download_url: String,
    archive_sha256: String,
}

async fn resolve_plugin_proxy_url(
    app_handle: &tauri::AppHandle,
    use_proxy: bool,
) -> Result<Option<String>, String> {
    if !use_proxy {
        return Ok(None);
    }
    let feature_config_state = app_handle.state::<crate::FeatureConfigState>();
    let config_feature_map = feature_config_state.config_feature_map.lock().await;
    let proxy_url = get_network_proxy_from_config(&config_feature_map);
    if proxy_url.is_none() {
        return Err("当前未配置网络代理，请先在网络设置中填写代理地址".to_string());
    }
    Ok(proxy_url)
}

fn build_plugin_archive_http_client(proxy_url: Option<&str>) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder().user_agent("AIPP plugin installer");
    if let Some(proxy_url) = proxy_url {
        let proxy = reqwest::Proxy::all(proxy_url).map_err(|e| format!("代理配置失败: {}", e))?;
        builder = builder.proxy(proxy);
    }
    builder.build().map_err(|e| format!("Failed to build HTTP client: {}", e))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInstallProgressEvent {
    pub plugin_code: String,
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<u8>,
    pub message: String,
}

async fn download_and_extract_plugin_source(
    app_handle: Option<&tauri::AppHandle>,
    progress_plugin_code: Option<&str>,
    source: &PluginInstallRecipeSource,
    expected_sha256: Option<&str>,
    proxy_url: Option<&str>,
) -> Result<DownloadedPluginArchive, String> {
    let emit_progress = |stage: &str, downloaded: u64, total: Option<u64>, msg: String| {
        if let (Some(app), Some(code)) = (app_handle, progress_plugin_code) {
            let percent = total
                .filter(|t| *t > 0)
                .map(|t| ((downloaded.saturating_mul(100)) / t).min(100) as u8);
            let _ = app.emit(
                "plugin_install_progress",
                PluginInstallProgressEvent {
                    plugin_code: code.to_string(),
                    stage: stage.to_string(),
                    downloaded_bytes: downloaded,
                    total_bytes: total,
                    percent,
                    message: msg,
                },
            );
        }
    };

    source.validate()?;
    let download_url = source.archive_url()?;
    let archive_bytes: Vec<u8> = if source.source_type == PluginInstallRecipeSourceType::LocalZip {
        emit_progress("downloading", 0, None, "正在读取本地插件压缩包...".to_string());
        let bytes = fs::read(&download_url)
            .map_err(|e| format!("读取本地插件 ZIP 失败：{}（{}）", download_url, e))?;
        let total = bytes.len() as u64;
        emit_progress("downloading", total, Some(total), "已读取本地插件压缩包".to_string());
        bytes
    } else {
        emit_progress("downloading", 0, None, "正在连接插件下载源...".to_string());
        let client = build_plugin_archive_http_client(proxy_url)?;
        let response = client
            .get(&download_url)
            .timeout(Duration::from_secs(PLUGIN_ARCHIVE_DOWNLOAD_TIMEOUT_SECS))
            .send()
            .await
            .map_err(|e| format_plugin_archive_download_error(source, &download_url, &e))?;

        if !response.status().is_success() {
            return Err(format!(
                "下载插件压缩包失败：{} 返回 HTTP {}。可以尝试检查链接或使用代理后重试",
                download_url,
                response.status()
            ));
        }

        let total_bytes = response.content_length();
        let mut buffer = Vec::with_capacity(total_bytes.unwrap_or(1024 * 1024) as usize);
        let mut stream = response.bytes_stream();
        let mut last_emitted_percent: i16 = -1;
        let mut last_emitted_bytes: u64 = 0;

        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res
                .map_err(|e| format!("读取下载的插件压缩包失败：{}（{}）", download_url, e))?;
            buffer.extend_from_slice(&chunk);
            let downloaded = buffer.len() as u64;
            let cur_pct = total_bytes
                .filter(|t| *t > 0)
                .map(|t| ((downloaded.saturating_mul(100)) / t).min(100) as i16)
                .unwrap_or(-1);
            if cur_pct != last_emitted_percent
                || downloaded.saturating_sub(last_emitted_bytes) >= 512 * 1024
            {
                last_emitted_percent = cur_pct;
                last_emitted_bytes = downloaded;
                let mb_done = (downloaded as f64) / (1024.0 * 1024.0);
                let msg = if let Some(total) = total_bytes {
                    let mb_total = (total as f64) / (1024.0 * 1024.0);
                    format!("正在下载插件包 ({:.1} / {:.1} MiB)...", mb_done, mb_total)
                } else {
                    format!("正在下载插件包 ({:.1} MiB)...", mb_done)
                };
                emit_progress("downloading", downloaded, total_bytes, msg);
            }
        }
        buffer
    };

    let total_len = archive_bytes.len() as u64;
    emit_progress(
        "verifying",
        total_len,
        Some(total_len),
        "正在校验插件包完整性 (SHA-256)...".to_string(),
    );
    let actual_sha256 = format!("sha256:{}", hex::encode(Sha256::digest(&archive_bytes)));
    if let Some(expected_sha256) = expected_sha256.filter(|value| !value.trim().is_empty()) {
        verify_sha256_value(&actual_sha256, expected_sha256)?;
    }

    emit_progress(
        "extracting",
        total_len,
        Some(total_len),
        "正在解压插件包到本地目录...".to_string(),
    );
    let temp_dir = TempPluginExtractDir::new("plugin_archive_extract")?;
    extract_zip_bytes_to_dir_with_limits(&archive_bytes, &temp_dir.path, PLUGIN_ARCHIVE_LIMITS)?;
    let repo_root = resolve_plugin_archive_root(&temp_dir.path)?;
    Ok(DownloadedPluginArchive {
        _temp_dir: temp_dir,
        repo_root,
        download_url,
        archive_sha256: actual_sha256,
    })
}

fn format_plugin_archive_download_error(
    source: &PluginInstallRecipeSource,
    download_url: &str,
    error: &reqwest::Error,
) -> String {
    let source_label = source.source_label();
    if error.is_timeout() {
        format!(
            "下载插件压缩包超时（{} 秒）：{}（{}）。可以尝试使用代理后重试",
            PLUGIN_ARCHIVE_DOWNLOAD_TIMEOUT_SECS, source_label, download_url
        )
    } else if error.is_connect() {
        format!(
            "连接插件压缩包地址失败：{}（{}）。请检查网络或尝试使用代理后重试",
            source_label, download_url
        )
    } else {
        format!("下载插件压缩包失败：{}（{}）：{}", source_label, download_url, error)
    }
}

fn normalize_sha256_value(value: &str) -> String {
    value
        .trim()
        .strip_prefix("sha256:")
        .unwrap_or_else(|| value.trim())
        .trim()
        .to_ascii_lowercase()
}

fn verify_sha256_value(actual: &str, expected: &str) -> Result<(), String> {
    let actual = normalize_sha256_value(actual);
    let expected = normalize_sha256_value(expected);
    if actual == expected {
        Ok(())
    } else {
        Err(format!("插件包校验失败：expected {}, got {}", expected, actual))
    }
}

fn official_plugin_source_url(source: &PluginInstallRecipeSource) -> String {
    match source.source_type {
        PluginInstallRecipeSourceType::GitHub => format!(
            "https://github.com/{}/tree/{}",
            source.repo.as_deref().unwrap_or_default(),
            source.git_ref
        ),
        PluginInstallRecipeSourceType::Zip => source.url.clone().unwrap_or_default(),
        PluginInstallRecipeSourceType::LocalZip => source.path.clone().unwrap_or_default(),
    }
}

fn enrich_official_plugin_install_state(
    plugin: &mut OfficialPlugin,
    app_handle: &tauri::AppHandle,
) -> Result<(), String> {
    let db = PluginDatabase::new(app_handle).map_err(|e| e.to_string())?;
    let plugins = db.get_plugins().map_err(|e| e.to_string())?;
    if let Some(local) = plugins.into_iter().find(|item| item.folder_name == plugin.code) {
        plugin.is_installed = plugin_entry_exists(app_handle, &plugin.code);
        plugin.installed_version = Some(local.version);
        plugin.is_active = db
            .get_plugin_status(local.plugin_id)
            .map_err(|e| e.to_string())?
            .map(|status| status.is_active)
            .unwrap_or(true);
    }
    Ok(())
}

fn validate_plugin_install_dirs(
    dirs: &[PluginInstallRecipeDir],
    require_non_empty: bool,
) -> Result<(), String> {
    if require_non_empty && dirs.is_empty() {
        return Err("At least one plugin directory mapping is required".to_string());
    }
    let mut seen_targets = HashSet::new();
    for dir in dirs {
        validate_relative_source_path(&dir.from)?;
        validate_target_dir_name(&dir.to)?;
        if !seen_targets.insert(dir.to.to_lowercase()) {
            return Err(format!("Duplicate plugin target directory: {}", dir.to));
        }
    }
    Ok(())
}

fn validate_github_repo(repo: &str) -> Result<(), String> {
    let mut segments = repo.split('/');
    let owner = segments.next().unwrap_or_default().trim();
    let name = segments.next().unwrap_or_default().trim();
    if owner.is_empty() || name.is_empty() || segments.next().is_some() {
        return Err(format!("GitHub source repo must be owner/repo, got: {}", repo));
    }
    Ok(())
}

fn validate_zip_url(url: &str) -> Result<(), String> {
    let parsed =
        reqwest::Url::parse(url.trim()).map_err(|e| format!("Zip source url is invalid: {}", e))?;
    match parsed.scheme() {
        "http" | "https" => Ok(()),
        scheme => Err(format!("Zip source url must use http or https, got scheme: {}", scheme)),
    }
}

fn validate_local_zip_path(path: &str) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Local zip path cannot be empty".to_string());
    }
    let path = Path::new(trimmed);
    if !path.is_file() {
        return Err(format!("Local zip file does not exist: {}", trimmed));
    }
    if path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| !value.eq_ignore_ascii_case("zip"))
        .unwrap_or(true)
    {
        return Err(format!("Local plugin archive must be a .zip file: {}", trimmed));
    }
    Ok(())
}

fn validate_relative_source_path(path: &str) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Plugin source directory cannot be empty".to_string());
    }
    if trimmed == "." {
        return Ok(());
    }
    for component in Path::new(trimmed).components() {
        match component {
            Component::Normal(_) => {}
            _ => return Err(format!("Invalid plugin source directory path: {}", path)),
        }
    }
    Ok(())
}

fn validate_target_dir_name(path: &str) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed != path || trimmed.ends_with('.') || trimmed.contains(['/', '\\', ':']) {
        return Err(format!("无效的插件目录名：{path}"));
    }
    let mut components = Path::new(trimmed).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err(format!("Plugin target directory must be a single directory name, got: {}", path)),
    }
}

fn resolve_plugin_archive_root(extract_dir: &Path) -> Result<PathBuf, String> {
    let entries = collect_plugin_directory_entries(extract_dir)?;
    if entries.is_empty() {
        return Err(format!("Extracted plugin archive directory {} is empty", extract_dir.display()));
    }
    let has_files = entries.iter().any(|path| path.is_file());
    let dirs: Vec<PathBuf> = entries.into_iter().filter(|path| path.is_dir()).collect();
    if dirs.len() == 1 && !has_files {
        Ok(dirs[0].clone())
    } else {
        Ok(extract_dir.to_path_buf())
    }
}

fn collect_plugin_directory_entries(path: &Path) -> Result<Vec<PathBuf>, String> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)
        .map_err(|e| format!("Failed to read directory {}: {}", path.display(), e))?
    {
        let entry = entry.map_err(|e| format!("Failed to read directory entry: {}", e))?;
        entries.push(entry.path());
    }
    entries.sort();
    Ok(entries)
}

fn resolve_plugin_recipe_dir(repo_root: &Path, from: &str) -> Result<PathBuf, String> {
    validate_relative_source_path(from)?;
    let resolved = if from.trim() == "." {
        repo_root.to_path_buf()
    } else {
        let joined = repo_root.join(from);
        // 官方 zip 顶层是单个 `<code>/` 目录，`resolve_plugin_archive_root` 已剥掉这一层；
        // 旧版目录数据仍写 `from: <code>`，此时它指的就是归档根本身。
        let names_stripped_root = repo_root.file_name().and_then(|n| n.to_str()) == Some(from.trim());
        if !joined.exists() && names_stripped_root { repo_root.to_path_buf() } else { joined }
    };
    if !resolved.exists() {
        return Err(format!("Configured plugin directory {} does not exist in archive", from));
    }
    if !resolved.is_dir() {
        return Err(format!("Configured plugin directory {} is not a directory in archive", from));
    }
    let canonical_root = repo_root
        .canonicalize()
        .map_err(|e| format!("Failed to resolve archive root {}: {}", repo_root.display(), e))?;
    let canonical_resolved = resolved
        .canonicalize()
        .map_err(|e| format!("Failed to resolve plugin directory {}: {}", resolved.display(), e))?;
    if !canonical_resolved.starts_with(&canonical_root) {
        return Err(format!("Configured plugin directory {} resolves outside archive root", from));
    }
    Ok(resolved)
}

fn build_archive_plan_plugins(
    configured_dirs: Option<&[PluginInstallRecipeDir]>,
    repo_root: &Path,
    plugin_root: &Path,
) -> Result<Vec<PluginInstallPlanPlugin>, String> {
    if let Some(dirs) = configured_dirs.filter(|dirs| !dirs.is_empty()) {
        validate_plugin_install_dirs(dirs, true)?;
        let mut plugins = Vec::with_capacity(dirs.len());
        for dir in dirs {
            let source_dir = resolve_plugin_recipe_dir(repo_root, &dir.from)?;
            plugins.push(build_plan_plugin(&dir.from, &dir.to, &source_dir, plugin_root)?);
        }
        return Ok(plugins);
    }

    let candidates = discover_archive_plugin_candidates(repo_root)?;
    if candidates.is_empty() {
        return Err("未在压缩包中发现可安装插件，请确认包含 plugin.json 和 dist/main.js".to_string());
    }
    let mut plugins = Vec::with_capacity(candidates.len());
    for (from, source_dir) in candidates {
        let manifest = read_plugin_manifest(&source_dir.join("plugin.json"))
            .ok_or_else(|| format!("Failed to read plugin manifest in {}", source_dir.display()))?;
        let fallback_code = source_dir
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("plugin")
            .to_string();
        let to = manifest_declared_code(&manifest, &fallback_code);
        plugins.push(build_plan_plugin(&from, &to, &source_dir, plugin_root)?);
    }
    plugins.sort_by(|left, right| left.from.cmp(&right.from));
    Ok(plugins)
}

fn discover_archive_plugin_candidates(repo_root: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let mut candidates = Vec::new();
    discover_archive_plugin_candidates_inner(repo_root, repo_root, 0, &mut candidates)?;
    Ok(candidates)
}

fn discover_archive_plugin_candidates_inner(
    repo_root: &Path,
    current_dir: &Path,
    depth: usize,
    candidates: &mut Vec<(String, PathBuf)>,
) -> Result<(), String> {
    if current_dir.join("plugin.json").is_file() {
        candidates.push((archive_relative_path(repo_root, current_dir)?, current_dir.to_path_buf()));
        return Ok(());
    }
    if depth >= PLUGIN_ARCHIVE_MAX_DISCOVERY_DEPTH {
        return Ok(());
    }
    for entry in collect_plugin_directory_entries(current_dir)? {
        if !entry.is_dir() {
            continue;
        }
        let name = entry.file_name().and_then(|value| value.to_str()).unwrap_or_default();
        if IGNORED_PLUGIN_DISCOVERY_SEGMENTS.contains(&name) {
            continue;
        }
        discover_archive_plugin_candidates_inner(repo_root, &entry, depth + 1, candidates)?;
    }
    Ok(())
}

fn archive_relative_path(repo_root: &Path, path: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(repo_root)
        .map_err(|e| format!("Failed to build archive relative path: {}", e))?;
    if relative.as_os_str().is_empty() {
        return Ok(".".to_string());
    }
    let parts: Vec<String> = relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(value) => Some(value.to_string_lossy().to_string()),
            _ => None,
        })
        .collect();
    Ok(parts.join("/"))
}

fn manifest_declared_code(manifest: &PluginManifest, fallback: &str) -> String {
    manifest
        .code
        .clone()
        .or_else(|| manifest.id.clone())
        .unwrap_or_else(|| fallback.to_string())
}

fn check_host_version(minimum: Option<&str>, current: &str) -> Result<(), String> {
    let Some(minimum) = minimum else { return Ok(()) };
    let required = semver::Version::parse(minimum.trim().trim_start_matches('v'))
        .map_err(|_| format!("插件声明的最低 AIPP 版本无效：{minimum}"))?;
    let installed = semver::Version::parse(current).map_err(|e| e.to_string())?;
    if installed.cmp_precedence(&required).is_lt() {
        return Err(format!("此插件需要 AIPP {minimum} 或更高版本，当前为 {current}。请升级 AIPP 或改选兼容的安装包。"));
    }
    Ok(())
}

fn build_plan_plugin(
    from: &str,
    to: &str,
    source_dir: &Path,
    plugin_root: &Path,
) -> Result<PluginInstallPlanPlugin, String> {
    validate_target_dir_name(to)?;
    let manifest_path = source_dir.join("plugin.json");
    let manifest = read_plugin_manifest(&manifest_path)
        .ok_or_else(|| format!("插件目录 {} 缺少有效 plugin.json", from))?;
    let runtime = resolve_runtime_manifest(&manifest);
    let fallback_code = source_dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(to)
        .to_string();
    let declared_code = manifest_declared_code(&manifest, &fallback_code);
    let mut raw_types = manifest.plugin_types.clone();
    raw_types.extend(manifest.kinds.clone());
    let plugin_type = normalize_plugin_types(&raw_types);
    let permissions = normalize_permissions(&manifest.permissions);
    let entry_path = source_dir.join(&runtime.entry);
    let mut warnings = Vec::new();
    let mut errors = Vec::new();

    if let Err(reason) = check_host_version(manifest.min_aipp_version.as_deref(), env!("CARGO_PKG_VERSION")) {
        errors.push(reason);
    }
    validate_relative_source_path(&runtime.entry)?;
    if declared_code != to {
        errors.push(format!("插件目录名与 plugin.json code 不一致：目录 {}，manifest {}", to, declared_code));
    }
    if !entry_path.is_file() {
        errors.push(format!("插件入口文件不存在：{}/{}", to, runtime.entry));
    }
    for hook in hooks_missing_exact_permission(&manifest.contributions.hooks, &permissions) {
        errors.push(format!("声明了 hook {hook}，但 permissions 里缺少 hook.{hook}（通配符不授予 hook 权限）"));
    }
    if runtime.runtime_type != "js" && runtime.runtime_type != "declarative" {
        warnings.push(format!("当前插件商店第一版主要面向 JS runtime，检测到 {}", runtime.runtime_type));
    }
    let has_avatar_assets = !manifest.contributions.avatars.is_empty()
        || !manifest.contributions.accessories.is_empty();
    if runtime.runtime_type == "declarative" && !has_avatar_assets && manifest.contributions.group_app.is_none() {
        errors.push("声明式插件需要声明形象、配饰或群应用".to_string());
    }
    if has_avatar_assets {
        let display_name = manifest.name.as_deref().unwrap_or(to);
        if let Err(asset_errors) = load_plugin_avatar_assets_from_dir(
            source_dir,
            to,
            display_name,
            &manifest.contributions.avatars,
            &manifest.contributions.accessories,
        ) {
            errors.extend(asset_errors);
        }
    }

    let installed = resolve_plugin_manifest_from_dir(&plugin_root.join(to), to);
    let added_permissions = permissions.iter().filter(|p| installed.as_ref()
        .is_none_or(|old| !was_granted(&old.permissions,p))).cloned().collect();
    let installed_version = installed.map(|old| old.version);
    let preview = build_plugin_preview(source_dir, manifest.description.clone())?;
    let detected_entry_file = Path::new(&runtime.entry)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("main.js")
        .to_string();

    Ok(PluginInstallPlanPlugin {
        from: from.to_string(),
        to: to.to_string(),
        code: declared_code,
        name: manifest.name.unwrap_or_else(|| to.to_string()),
        version: manifest.version.unwrap_or_else(|| "0.0.0".to_string()),
        description: manifest.description,
        author: manifest.author,
        detected_manifest_file: "plugin.json".to_string(),
        detected_entry_file,
        normalized_entry_file: runtime.entry.clone(),
        plugin_type,
        permissions,
        runtime,
        contributions: manifest.contributions,
        added_permissions,
        source_changed: false,
        will_replace: plugin_root.join(to).exists(),
        installed_version,
        validation: PluginInstallValidation {
            is_installable: errors.is_empty(),
            warnings,
            errors,
        },
        preview,
    })
}

fn build_plugin_preview(source_dir: &Path, fallback: Option<String>) -> Result<Option<String>, String> {
    for name in ["README.md", "readme.md", "README.MD"] {
        let path = source_dir.join(name);
        if path.is_file() {
            let raw = fs::read_to_string(&path)
                .map_err(|e| format!("Failed to read plugin preview {}: {}", path.display(), e))?;
            return Ok(Some(raw.chars().take(1200).collect()));
        }
    }
    Ok(fallback)
}

pub(crate) fn install_plugin_dir_atomic(source_dir: &Path, plugin_root: &Path, code: &str) -> Result<(), String> {
    fs::create_dir_all(plugin_root)
        .map_err(|e| format!("Failed to create plugin root {}: {}", plugin_root.display(), e))?;
    let staging_dir = plugin_root.join(format!("{}.installing-{}", code, uuid::Uuid::new_v4()));
    let backup_dir = plugin_root.join(format!("{}.backup-{}", code, uuid::Uuid::new_v4()));
    let target_dir = plugin_root.join(code);
    if staging_dir.exists() {
        fs::remove_dir_all(&staging_dir).map_err(|e| {
            format!("Failed to clean stale staging plugin directory {}: {}", staging_dir.display(), e)
        })?;
    }
    copy_dir_recursive(source_dir, &staging_dir)?;

    let had_existing = target_dir.exists();
    if had_existing {
        fs::rename(&target_dir, &backup_dir).map_err(|e| {
            format!("Failed to backup existing plugin directory {}: {}", target_dir.display(), e)
        })?;
    }

    match fs::rename(&staging_dir, &target_dir) {
        Ok(()) => {
            if had_existing {
                let _ = fs::remove_dir_all(&backup_dir);
            }
            Ok(())
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&staging_dir);
            if had_existing && backup_dir.exists() {
                let _ = fs::rename(&backup_dir, &target_dir);
            }
            Err(format!("Failed to install plugin directory {}: {}", code, error))
        }
    }
}

fn calculate_file_sha256(path: &Path) -> Result<String, String> {
    let bytes =
        fs::read(path).map_err(|e| format!("Failed to read file {}: {}", path.display(), e))?;
    Ok(format!("sha256:{}", hex::encode(Sha256::digest(&bytes))))
}

fn discover_plugins(plugin_root: &Path) -> Result<Vec<DiscoveredPlugin>, String> {
    let mut discovered = Vec::new();
    let entries = fs::read_dir(&plugin_root).map_err(|e| plugin_file_error(&plugin_root, e))?;

    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let file_type = entry.file_type().map_err(|e| e.to_string())?;
        if !file_type.is_dir() {
            continue;
        }

        let dir_path = entry.path();
        let code = entry.file_name().to_string_lossy().to_string();
        if code.is_empty() {
            continue;
        }

        let Some(manifest) = resolve_plugin_manifest_from_dir(&dir_path, &code) else {
            continue;
        };

        discovered.push(DiscoveredPlugin {
            permissions: manifest.permissions,
            code,
            name: manifest.name,
            version: manifest.version,
            description: manifest.description,
            author: manifest.author,
            plugin_type: manifest.plugin_type,
            runtime: manifest.runtime,
            contributions: manifest.contributions,
        });
    }

    discovered.sort_by(|a, b| a.code.cmp(&b.code));
    Ok(discovered)
}

fn get_plugin_type_value(db: &PluginDatabase, plugin_id: i64) -> Result<Option<String>, String> {
    let configs = db.get_plugin_configurations(plugin_id).map_err(|e| e.to_string())?;
    Ok(configs
        .into_iter()
        .find(|config| config.config_key == PLUGIN_TYPE_CONFIG_KEY)
        .and_then(|config| config.config_value))
}

fn get_plugin_types(db: &PluginDatabase, plugin_id: i64) -> Result<Vec<String>, String> {
    let raw = get_plugin_type_value(db, plugin_id)?;
    Ok(parse_plugin_types(raw.as_deref()))
}

fn plugin_hook_registration_to_item(
    registration: PluginHookRegistration,
) -> PluginHookRegistrationItem {
    PluginHookRegistrationItem {
        id: registration.id,
        plugin_id: registration.plugin_id,
        hook_name: registration.hook_name,
        hook_kind: registration.hook_kind,
        priority: registration.priority,
        timeout_ms: registration.timeout_ms,
        failure_policy: registration.failure_policy,
        is_active: registration.is_active,
    }
}

fn plugin_hook_audit_log_to_item(log: PluginHookAuditLog) -> PluginHookAuditLogItem {
    PluginHookAuditLogItem {
        id: log.id,
        plugin_id: log.plugin_id,
        hook_name: log.hook_name,
        conversation_id: log.conversation_id,
        message_id: log.message_id,
        status: log.status,
        action: log.action,
        duration_ms: log.duration_ms,
        error: log.error,
        created_at: log.created_at.to_rfc3339(),
    }
}

fn plugin_assistant_config_to_item(
    config: PluginAssistantConfiguration,
) -> PluginAssistantConfigItem {
    PluginAssistantConfigItem {
        config_id: config.config_id,
        plugin_id: config.plugin_id,
        assistant_id: config.assistant_id,
        config_key: config.config_key,
        config_value: config.config_value,
        updated_at: config.updated_at.to_rfc3339(),
    }
}

fn normalize_message_type(message_type: &str) -> Result<String, String> {
    let normalized = message_type.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "user" | "assistant" | "response" | "system" | "tool_result" | "error" => {
            Ok(normalized)
        }
        _ => Err(format!("Unsupported plugin message type: {}", message_type)),
    }
}

fn serialize_metadata(metadata: Option<JsonValue>) -> Result<Option<String>, String> {
    match metadata {
        Some(value) => serde_json::to_string(&value)
            .map(Some)
            .map_err(|e| format!("Failed to serialize metadata JSON: {}", e)),
        None => Ok(None),
    }
}

pub(crate) fn normalize_comfyui_base_url(raw: &str) -> Result<reqwest::Url, String> {
    let mut url = reqwest::Url::parse(raw.trim())
        .map_err(|error| format!("Invalid ComfyUI address: {error}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("ComfyUI address must use http or https".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("ComfyUI address must not contain credentials".to_string());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("ComfyUI address must not contain a query or fragment".to_string());
    }
    let normalized_path = format!("{}/", url.path().trim_end_matches('/'));
    url.set_path(&normalized_path);
    Ok(url)
}

fn comfyui_endpoint(base_url: &reqwest::Url, relative: &str) -> Result<reqwest::Url, String> {
    base_url
        .join(relative.trim_start_matches('/'))
        .map_err(|error| format!("Failed to build ComfyUI endpoint: {error}"))
}

pub(crate) fn validate_comfyui_workflow(workflow: &JsonValue, prompt: &str, prompt_node_id: &str, prompt_input_name: &str) -> Result<(), String> {
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return Err("ComfyUI prompt cannot be empty".to_string());
    }
    let node = workflow.get(prompt_node_id)
        .and_then(JsonValue::as_object)
        .ok_or_else(|| format!("ComfyUI workflow is missing node {prompt_node_id}"))?;
    let workflow_prompt = node.get("inputs")
        .and_then(JsonValue::as_object)
        .and_then(|inputs| inputs.get(prompt_input_name))
        .and_then(JsonValue::as_str)
        .ok_or_else(|| format!("ComfyUI workflow is missing string node {prompt_node_id}.inputs.{prompt_input_name}"))?;
    if workflow_prompt != prompt {
        return Err(format!("ComfyUI workflow node {prompt_node_id}.inputs.{prompt_input_name} does not match prompt"));
    }
    Ok(())
}

pub(crate) fn parse_comfyui_history(
    history: &JsonValue,
    prompt_id: &str,
) -> Result<Option<Vec<ComfyUiOutputImage>>, String> {
    let Some(entry) = history.get(prompt_id) else {
        return Ok(None);
    };
    let status = entry.get("status").unwrap_or(&JsonValue::Null);
    if status.get("status_str").and_then(JsonValue::as_str) == Some("error") {
        return Err(format!("ComfyUI execution failed: {status}"));
    }

    let mut images = Vec::new();
    if let Some(outputs) = entry.get("outputs").and_then(JsonValue::as_object) {
        for output in outputs.values() {
            let Some(output_images) = output.get("images").and_then(JsonValue::as_array) else {
                continue;
            };
            for image in output_images {
                let Some(filename) = image.get("filename").and_then(JsonValue::as_str) else {
                    continue;
                };
                if filename.trim().is_empty() {
                    continue;
                }
                images.push(ComfyUiOutputImage {
                    filename: filename.to_string(),
                    subfolder: image
                        .get("subfolder")
                        .and_then(JsonValue::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    image_type: image
                        .get("type")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("output")
                        .to_string(),
                });
            }
        }
    }
    if !images.is_empty() {
        return Ok(Some(images));
    }
    if status.get("completed").and_then(JsonValue::as_bool) == Some(true) {
        return Err("ComfyUI completed without an image output".to_string());
    }
    Ok(None)
}

pub(crate) fn validate_comfyui_target_message(
    message: &Message,
    conversation_id: i64,
) -> Result<(), String> {
    if message.conversation_id != conversation_id {
        return Err("Target message does not belong to the requested conversation".to_string());
    }
    if !matches!(message.message_type.as_str(), "assistant" | "response") {
        return Err("ComfyUI images can only be attached to an assistant message".to_string());
    }
    Ok(())
}

fn comfyui_image_mime(headers: &reqwest::header::HeaderMap, filename: &str) -> String {
    if let Some(value) = headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(';').next().unwrap_or(value).trim())
        .filter(|value| value.starts_with("image/"))
    {
        return value.to_string();
    }
    match Path::new(filename)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        _ => "image/png",
    }
    .to_string()
}

pub(crate) fn build_comfyui_attachment(message_id: i64, filename: &str, mime: &str, bytes: Vec<u8>) -> MessageAttachment {
    MessageAttachment {
        id: 0,
        message_id,
        attachment_type: AttachmentType::Image,
        attachment_url: Some(Path::new(filename).file_name().and_then(|value| value.to_str()).unwrap_or("comfyui-image.png").to_string()),
        attachment_content: Some(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))),
        attachment_hash: None,
        use_vector: false,
        token_count: Some(0),
    }
}

async fn read_limited_comfyui_image(response: reqwest::Response) -> Result<Vec<u8>, String> {
    if let Some(length) = response.content_length() {
        if length > COMFYUI_IMAGE_MAX_BYTES as u64 {
            return Err(format!(
                "ComfyUI image exceeds the {} MiB limit",
                COMFYUI_IMAGE_MAX_BYTES / 1024 / 1024
            ));
        }
    }
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| format!("Failed to download ComfyUI image: {error}"))?;
        if bytes.len().saturating_add(chunk.len()) > COMFYUI_IMAGE_MAX_BYTES {
            return Err(format!(
                "ComfyUI image exceeds the {} MiB limit",
                COMFYUI_IMAGE_MAX_BYTES / 1024 / 1024
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.is_empty() {
        return Err("ComfyUI returned an empty image".to_string());
    }
    Ok(bytes)
}

fn emit_conversation_event(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    event_type: &str,
    data: serde_json::Value,
) {
    let event = ConversationEvent {
        r#type: event_type.to_string(),
        data,
    };
    let channel = format!("conversation_event_{}", conversation_id);
    if let Err(error) = app_handle.emit(channel.as_str(), event) {
        warn!(conversation_id, event_type, error = %error, "Failed to emit plugin conversation event");
    }
}

fn sync_discovered_plugins(
    db: &PluginDatabase,
    root: &Path,
) -> Result<(), String> {
    let discovered = discover_plugins(root)?;
    let plugins = db.get_plugins().map_err(|e| e.to_string())?;
    let by_code: HashMap<String, Plugin> =
        plugins.into_iter().map(|plugin| (plugin.folder_name.clone(), plugin)).collect();

    let sources = db.get_plugin_install_sources().map_err(|e| e.to_string())?;
    for discovered_plugin in discovered {
        let plugin_id = if let Some(mut existing) = by_code.get(&discovered_plugin.code).cloned() {
            existing.name = discovered_plugin.name.clone();
            existing.version = discovered_plugin.version.clone();
            existing.description = discovered_plugin.description.clone();
            existing.author = discovered_plugin.author.clone();
            existing.updated_at = Utc::now();
            db.update_plugin(&existing).map_err(|e| e.to_string())?;
            existing.plugin_id
        } else {
            let source = sources.iter().find(|s| s.folder_name == discovered_plugin.code);
            match db.restore_retained(&discovered_plugin.code, &source_key(source)).map_err(|e| e.to_string())? {
                Some(id) => id,
                None => db.add_plugin(&discovered_plugin.name, &discovered_plugin.version, &discovered_plugin.code,
                    discovered_plugin.description.as_deref(), discovered_plugin.author.as_deref()).map_err(|e| e.to_string())?,
            }
        };
        let existed = by_code.contains_key(&discovered_plugin.code);
        let grant = db.grant(plugin_id).map_err(|e| e.to_string())?;
        let current = serde_json::to_string(&discovered_plugin.permissions).map_err(|e| e.to_string())?;
        if grant.is_none() {
            // Existing registrations retain their previous execution mode and consent.
            db.set_grant(plugin_id, !existed, existed.then_some(current.as_str())).map_err(|e| e.to_string())?;
        }
        let requires_consent = match &grant {
            None => !existed,
            Some((_, None)) => true,
            Some((isolated, Some(json))) => {
                let approved: Vec<String> = serde_json::from_str(json).map_err(|e| e.to_string())?;
                (*isolated && !matches!(discovered_plugin.runtime.runtime_type.as_str(), "js" | "declarative"))
                    || discovered_plugin.permissions.iter().any(|p| !was_granted(&approved,p))
            }
        };
        if requires_consent || db.get_plugin_status(plugin_id).map_err(|e| e.to_string())?.is_none() {
            db.upsert_plugin_status(plugin_id, !requires_consent && !cfg!(mobile), None).map_err(|e| e.to_string())?;
        }

        let plugin_type_value = plugin_types_to_json(&discovered_plugin.plugin_type)?;
        db.set_plugin_configuration(
            plugin_id,
            PLUGIN_TYPE_CONFIG_KEY,
            plugin_type_value.as_deref(),
        )
        .map_err(|e| e.to_string())?;

        db.upsert_plugin_runtime(
            plugin_id,
            &discovered_plugin.runtime.runtime_type,
            &discovered_plugin.runtime.entry,
            discovered_plugin.runtime.protocol.as_deref(),
            discovered_plugin.runtime.checksum.as_deref(),
        )
        .map_err(|e| e.to_string())?;

        let hook_registrations =
            hook_contributions_to_registrations(&discovered_plugin.contributions.hooks);
        db.replace_plugin_hook_registrations(plugin_id, &hook_registrations)
            .map_err(|e| e.to_string())?;
    }

    Ok(())
}

pub(crate) fn sync_registry(db: &PluginDatabase, app_handle: &tauri::AppHandle) -> Result<(), String> {
    let tx = Transaction::new_unchecked(&db.conn, TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
    sync_discovered_plugins(db, &get_plugin_root_path(app_handle)?)?;
    tx.commit().map_err(|e| e.to_string())
}

fn dedupe_plugins_by_code(plugins: Vec<Plugin>) -> Vec<Plugin> {
    let mut seen_codes = HashSet::new();
    plugins.into_iter().filter(|plugin| seen_codes.insert(plugin.folder_name.clone())).collect()
}

fn plugin_to_item(
    db: &PluginDatabase,
    app_handle: &tauri::AppHandle,
    plugin: Plugin,
    install_sources: &HashMap<String, PluginInstallSource>,
) -> Result<PluginListItem, String> {
    let status = db.get_plugin_status(plugin.plugin_id).map_err(|e| e.to_string())?;
    let plugin_type = get_plugin_types(db, plugin.plugin_id)?;
    let code = plugin.folder_name.clone();
    let manifest = resolve_plugin_manifest_for_code(app_handle, &code);
    let entry = probe_plugin_entry(&get_plugin_root_path(app_handle)?.join(&code));
    let grant = db.grant(plugin.plugin_id).map_err(|e| e.to_string())?;
    let approved: Option<Vec<String>> = grant.as_ref().and_then(|g| g.1.as_ref())
        .map(|json| serde_json::from_str(json)).transpose().map_err(|e| e.to_string())?;
    Ok(PluginListItem {
        requires_consent: approved.is_none() || manifest.as_ref().is_some_and(|m| m.permissions.iter().any(|p| !approved.as_ref().is_some_and(|a| was_granted(a,p)))),
        isolated: grant.is_some_and(|g| g.0),
        is_installed: entry.as_ref().copied().unwrap_or(true),
        entry_access_error: entry.err(),
        mobile_unavailable_reason: manifest.as_ref().and_then(crate::plugin::mobile::compatibility_issue),
        plugin_id: plugin.plugin_id,
        name: plugin.name,
        version: plugin.version,
        install_source: install_sources.get(&code).cloned(),
        code: code.clone(),
        description: plugin.description,
        author: plugin.author,
        plugin_type,
        permissions: manifest.as_ref().map(|item| item.permissions.clone()).unwrap_or_default(),
        runtime: manifest.as_ref().map(|item| item.runtime.clone()),
        preview: manifest.as_ref().map(|item| item.preview.clone()).unwrap_or_default(),
        contributions: manifest.map(|item| item.contributions).unwrap_or_default(),
        is_active: status.map(|value| value.is_active).unwrap_or(true),
    })
}

pub fn get_enabled_plugin_manifests(
    app_handle: &tauri::AppHandle,
) -> Result<Vec<ResolvedPluginManifest>, String> {
    let db = PluginDatabase::new(app_handle).map_err(|e| e.to_string())?;
    sync_registry(&db, app_handle)?;
    let plugins = dedupe_plugins_by_code(db.get_plugins().map_err(|e| e.to_string())?);
    let mut manifests = Vec::new();

    for plugin in plugins {
        let is_active = db
            .get_plugin_status(plugin.plugin_id)
            .map_err(|e| e.to_string())?
            .map(|status| status.is_active)
            .unwrap_or(true);
        if !is_active || !plugin_entry_exists(app_handle, &plugin.folder_name) {
            continue;
        }
        if let Some(mut manifest) = resolve_plugin_manifest_for_code(app_handle, &plugin.folder_name) {
            if cfg!(mobile) && crate::plugin::mobile::compatibility_issue(&manifest).is_some() {
                continue;
            }
            manifest.plugin_id = Some(plugin.plugin_id);
            manifests.push(manifest);
        }
    }

    Ok(manifests)
}

#[tauri::command]
pub async fn fetch_official_plugins(
    app_handle: tauri::AppHandle,
    use_proxy: bool,
) -> Result<Vec<OfficialPlugin>, String> {
    fetch_official_plugin_entries(&app_handle, use_proxy)
        .await?
        .into_iter()
        .map(|plugin| plugin.normalize(&app_handle))
        .collect::<Result<Vec<_>, _>>()
}

async fn fetch_official_plugin_entries(
    app_handle: &tauri::AppHandle,
    use_proxy: bool,
) -> Result<Vec<OfficialPlugin>, String> {
    let proxy_url = resolve_plugin_proxy_url(app_handle, use_proxy).await?;
    let client = build_plugin_archive_http_client(proxy_url.as_deref())?;
    let response = client
        .get(OFFICIAL_PLUGINS_API)
        .header(AIPP_VERSION_HEADER, env!("CARGO_PKG_VERSION"))
        .timeout(Duration::from_secs(OFFICIAL_PLUGINS_TIMEOUT_SECS))
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                format!("请求超时（超过{}秒），请尝试使用代理访问", OFFICIAL_PLUGINS_TIMEOUT_SECS)
            } else if e.is_connect() {
                "网络连接失败，请检查网络或尝试使用代理".to_string()
            } else {
                format!("获取官方插件列表失败: {}", e)
            }
        })?;

    if !response.status().is_success() {
        return Err(format!("Official plugins API returned error: {}", response.status()));
    }

    response
        .json::<Vec<OfficialPlugin>>()
        .await
        .map_err(|e| format!("Failed to parse official plugins response: {}", e))
}

#[tauri::command]
pub async fn inspect_plugin_archive_source(
    app_handle: tauri::AppHandle,
    source: PluginInstallRecipeSource,
    dirs: Option<Vec<PluginInstallRecipeDir>>,
    expected_sha256: Option<String>,
    use_proxy: bool,
) -> Result<PluginArchiveInspection, String> {
    let plugin_root = get_plugin_root_path(&app_handle)?;
    let proxy_url = resolve_plugin_proxy_url(&app_handle, use_proxy).await?;
    let progress_code = dirs
        .as_ref()
        .and_then(|d| d.first())
        .map(|d| d.to.as_str());
    let archive = download_and_extract_plugin_source(
        Some(&app_handle),
        progress_code,
        &source,
        expected_sha256.as_deref(),
        proxy_url.as_deref(),
    )
    .await?;
    let mut plugins = build_archive_plan_plugins(dirs.as_deref(), &archive.repo_root, &plugin_root)?;
    let db = PluginDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    sync_registry(&db, &app_handle)?;
    let installed = db.get_plugins().map_err(|e|e.to_string())?;
    let sources = db.get_plugin_install_sources().map_err(|e|e.to_string())?;
    for p in &mut plugins {
        let same_source = sources.iter().any(|s| s.folder_name == p.to && s.kind == install_source_kind(&source) && s.source_label == source.source_label());
        p.source_changed = p.will_replace && !same_source;
        let previous = installed.iter().find(|item| item.folder_name == p.to);
        let grant = previous.map(|item|db.grant(item.plugin_id)).transpose().map_err(|e|e.to_string())?.flatten();
        let isolated = !same_source || !grant.as_ref().is_some_and(|g| !g.0);
        if isolated && (p.code.eq_ignore_ascii_case(super::office_api::OFFICE_PREVIEW_PLUGIN_CODE) || !matches!(p.runtime.runtime_type.as_str(),"js"|"declarative")) {
            p.validation.is_installable = false;
            p.validation.errors.push("此插件需要通过官方来源安装".into());
        }
        let prior: Vec<String> = if same_source {
            grant.and_then(|g|g.1).map(|s|serde_json::from_str(&s)).transpose().map_err(|e|e.to_string())?.unwrap_or_default()
        } else { Vec::new() };
        p.added_permissions = p.permissions.iter().filter(|perm| !was_granted(&prior,perm)).cloned().collect();
    }
    Ok(PluginArchiveInspection {
        source: source.clone(),
        source_label: source.source_label(),
        download_url: archive.download_url,
        target_directory: plugin_root.to_string_lossy().to_string(),
        archive_sha256: archive.archive_sha256,
        plugins,
    })
}

#[tauri::command]
pub async fn install_plugin_archive_source(
    app_handle: tauri::AppHandle,
    source: PluginInstallRecipeSource,
    selections: Vec<PluginInstallRecipeDir>,
    expected_sha256: Option<String>,
    use_proxy: bool,
    enable_after_install: bool,
    official_id: Option<String>,
    approved_permissions: Option<HashMap<String, Vec<String>>>,
) -> Result<PluginArchiveInstallResult, String> {
    validate_plugin_install_dirs(&selections, false)?;
    // 从市场安装时由后端重新拉取官方目录核对；对不上直接报错，不会退化成普通来源安装。
    if let Some(id) = official_id.as_deref() {
        let entries = fetch_official_plugin_entries(&app_handle, use_proxy).await?;
        let entry = entries
            .iter()
            .find(|entry| entry.id == id)
            .ok_or_else(|| format!("官方插件目录里没有 {}，无法按官方插件安装", id))?;
        verify_official_install(entry, &source, &selections, expected_sha256.as_deref())?;
    }
    let plugin_root = get_plugin_root_path(&app_handle)?;
    let proxy_url = resolve_plugin_proxy_url(&app_handle, use_proxy).await?;
    let progress_code = selections.first().map(|d| d.to.clone());
    let archive = download_and_extract_plugin_source(
        Some(&app_handle),
        progress_code.as_deref(),
        &source,
        expected_sha256.as_deref(),
        proxy_url.as_deref(),
    )
    .await?;
    let db = PluginDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    if let Some(code) = progress_code.as_deref() {
        let _ = app_handle.emit(
            "plugin_install_progress",
            PluginInstallProgressEvent {
                plugin_code: code.to_string(),
                stage: "installing".to_string(),
                downloaded_bytes: 100,
                total_bytes: Some(100),
                percent: Some(95),
                message: "正在写入并注册插件...".to_string(),
            },
        );
    }

    let plugins = apply_archive(&db, &plugin_root, &archive, &source, &selections, official_id,
        approved_permissions.as_ref(), enable_after_install)?;
    emit_plugin_registry_changed(&app_handle, "archive-installed");

    if let Some(code) = progress_code.as_deref() {
        let _ = app_handle.emit(
            "plugin_install_progress",
            PluginInstallProgressEvent {
                plugin_code: code.to_string(),
                stage: "done".to_string(),
                downloaded_bytes: 100,
                total_bytes: Some(100),
                percent: Some(100),
                message: "插件安装完成".to_string(),
            },
        );
    }

    Ok(PluginArchiveInstallResult {
        source: source.clone(),
        source_label: source.source_label(),
        download_url: archive.download_url,
        target_directory: plugin_root.to_string_lossy().to_string(),
        archive_sha256: archive.archive_sha256,
        installed_plugins: plugins,
    })
}

fn apply_archive(
    db: &PluginDatabase, plugin_root: &Path, archive: &DownloadedPluginArchive, source: &PluginInstallRecipeSource,
    selections: &[PluginInstallRecipeDir], official_id: Option<String>,
    approved_permissions: Option<&HashMap<String, Vec<String>>>, enable_after_install: bool,
) -> Result<Vec<PluginInstallPlanPlugin>, String> {
    let tx = Transaction::new_unchecked(&db.conn, TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
    sync_discovered_plugins(db, plugin_root)?;
    let previous = db.get_plugins().map_err(|e| e.to_string())?;
    let previous_sources = db.get_plugin_install_sources().map_err(|e| e.to_string())?;
    let plugins = build_archive_plan_plugins(Some(selections), &archive.repo_root, plugin_root)?;
    let invalid = plugins.iter().find(|plugin| !plugin.validation.is_installable);
    if let Some(plugin) = invalid {
        return Err(format!(
            "插件 {} 不可安装：{}",
            plugin.to,
            plugin.validation.errors.join("；")
        ));
    }

    let mut changes = PluginFileChanges::new(plugin_root.parent().ok_or("插件目录无效")?)?;
    for plugin in &plugins {
        if previous.iter().any(|p| p.folder_name != plugin.to && p.folder_name.eq_ignore_ascii_case(&plugin.to)) {
            return Err(format!("插件目录 {} 与已安装插件仅大小写不同",plugin.to));
        }
        let old = previous.iter().find(|p| p.folder_name == plugin.to);
        let source_record = PluginInstallSource {
            folder_name: plugin.to.clone(),
            kind: if official_id.is_some() { "official" } else { install_source_kind(&source) }.to_owned(),
            official_id: official_id.clone(), source_label: source.source_label(),
            archive_sha256: Some(archive.archive_sha256.clone()), installed_at: Utc::now(),
        };
        let prior_source = previous_sources.iter().find(|s| s.folder_name == plugin.to);
        let same_source = source_key(prior_source) == source_key(Some(&source_record));
        let old_grant = old.map(|p| db.grant(p.plugin_id)).transpose().map_err(|e| e.to_string())?.flatten();
        let builtin_viewer = plugin.code == super::office_api::OFFICE_PREVIEW_PLUGIN_CODE
            && plugin.runtime.runtime_type == "viewer" && source.url.as_deref() == Some(super::office_api::OFFICE_PLUGIN_FALLBACK_URL)
            && source.source_type == PluginInstallRecipeSourceType::Zip;
        let isolated = !builtin_viewer && official_id.is_none() && !(same_source && old_grant.as_ref().is_some_and(|g| !g.0));
        if isolated && (plugin.code.eq_ignore_ascii_case(super::office_api::OFFICE_PREVIEW_PLUGIN_CODE) || !matches!(plugin.runtime.runtime_type.as_str(), "js" | "declarative")) {
            return Err(format!("第三方插件不支持 {} 运行方式", plugin.runtime.runtime_type));
        }
        let approved = approved_permissions.and_then(|all| all.get(&plugin.to))
            .map(|values| normalize_permissions(values)).unwrap_or_default();
        let prior: Vec<String> = if same_source {
            old_grant.and_then(|g|g.1).map(|s|serde_json::from_str(&s)).transpose().map_err(|e|e.to_string())?.unwrap_or_default()
        } else { Vec::new() };
        if plugin.permissions.iter().any(|p| !was_granted(&prior,p) && !was_granted(&approved,p)) {
            return Err(format!("{} 的权限已变化，请重新读取安装包并确认权限", plugin.name));
        }
        let was_active = old.map(|p| db.get_plugin_status(p.plugin_id)).transpose().map_err(|e| e.to_string())?
            .flatten().map(|s| s.is_active);
        let target = plugin_root.join(&plugin.to);
        changes.stage(&target)?;
        let source_dir = resolve_plugin_recipe_dir(&archive.repo_root, &plugin.from)?;
        copy_dir_recursive(&source_dir, &target)?;
        db.upsert_plugin_install_source(&source_record).map_err(|e| e.to_string())?;
        let id = match old {
            Some(old) if same_source => old.plugin_id,
            other => {
                if let Some(old) = other {
                    retain_plugin(db, old, prior_source)?;
                }
                match db.restore_retained(&plugin.to, &source_key(Some(&source_record))).map_err(|e| e.to_string())? {
                    Some(id) => id,
                    None => db.add_plugin(&plugin.name,&plugin.version,&plugin.to,plugin.description.as_deref(),plugin.author.as_deref()).map_err(|e| e.to_string())?,
                }
            }
        };
        db.set_grant(id, isolated, Some(&serde_json::to_string(&plugin.permissions).map_err(|e| e.to_string())?)).map_err(|e| e.to_string())?;
        let active = was_active.unwrap_or(enable_after_install)
            && (!cfg!(mobile) || resolve_plugin_manifest_from_dir(&target,&plugin.to)
                .is_some_and(|m| crate::plugin::mobile::compatibility_issue(&m).is_none()));
        db.upsert_plugin_status(id,active,None).map_err(|e| e.to_string())?;
    }
    sync_discovered_plugins(db, plugin_root)?;
    changes.commit(tx)?;
    Ok(plugins)
}

#[tauri::command]
pub async fn get_plugin_detail(
    app_handle: tauri::AppHandle,
    code: String,
) -> Result<PluginDetailItem, String> {
    let db = PluginDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    sync_registry(&db, &app_handle)?;
    let plugin_root = get_plugin_root_path(&app_handle)?;
    let plugin_dir = plugin_root.join(&code);
    let manifest = resolve_plugin_manifest_from_dir(&plugin_dir, &code)
        .ok_or_else(|| format!("Plugin manifest not found or invalid: {}", code))?;
    let plugin = db
        .get_plugins()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|item| item.folder_name == code);
    let plugin_id = plugin.as_ref().map(|item| item.plugin_id);
    let is_active = if let Some(plugin_id) = plugin_id {
        db.get_plugin_status(plugin_id)
            .map_err(|e| e.to_string())?
            .map(|status| status.is_active)
            .unwrap_or(true)
    } else {
        false
    };
    let configs = if let Some(plugin_id) = plugin_id {
        db.get_plugin_configurations(plugin_id)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|config| PluginConfigItem {
                config_id: config.config_id,
                plugin_id: config.plugin_id,
                config_key: config.config_key,
                config_value: config.config_value,
            })
            .collect()
    } else {
        Vec::new()
    };
    let hook_registrations = if let Some(plugin_id) = plugin_id {
        db.get_plugin_hook_registrations(plugin_id)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(plugin_hook_registration_to_item)
            .collect()
    } else {
        Vec::new()
    };
    let entry_path = plugin_dir.join(&manifest.runtime.entry);
    let entry_sha256 = if entry_path.is_file() {
        Some(calculate_file_sha256(&entry_path)?)
    } else {
        None
    };

    Ok(PluginDetailItem {
        plugin_id,
        code: manifest.code,
        name: manifest.name,
        version: manifest.version,
        description: manifest.description,
        author: manifest.author,
        plugin_type: manifest.plugin_type,
        permissions: manifest.permissions,
        runtime: manifest.runtime,
        contributions: manifest.contributions,
        is_installed: plugin_entry_exists(&app_handle, &code),
        is_active,
        plugin_dir: plugin_dir.to_string_lossy().to_string(),
        entry_path: entry_path.to_string_lossy().to_string(),
        entry_sha256,
        configs,
        hook_registrations,
    })
}

#[tauri::command]
pub async fn verify_plugin_entry_checksum(
    app_handle: tauri::AppHandle,
    code: String,
    entry: Option<String>,
) -> Result<(), String> {
    validate_target_dir_name(&code)?;
    let manifest = resolve_plugin_manifest_for_code(&app_handle, &code)
        .ok_or_else(|| format!("Plugin manifest not found or invalid: {}", code))?;
    if cfg!(mobile) {
        if let Some(reason) = crate::plugin::mobile::compatibility_issue(&manifest) {
            return Err(format!("MOBILE_UNSUPPORTED: capability=plugin; stage=load; plugin={code}; {reason}"));
        }
    }
    let entry_path = manifest.plugin_dir.join(&manifest.runtime.entry);
    if let Some(entry) = entry {
        if entry != manifest.runtime.entry || manifest.runtime.runtime_type != "js" {
            return Err(format!("插件入口已更改，请重新扫描插件：{code}/{entry}"));
        }
        validate_relative_source_path(&entry)?;
        let root = get_plugin_root_path(&app_handle)?;
        let root = root.canonicalize().map_err(|e| plugin_file_error(&root, e))?;
        let dir = manifest.plugin_dir.canonicalize().map_err(|e| plugin_file_error(&manifest.plugin_dir, e))?;
        let file = entry_path.canonicalize().map_err(|e| plugin_file_error(&entry_path, e))?;
        if dir.parent() != Some(root.as_path()) || !file.starts_with(&dir) {
            return Err(format!("插件脚本超出安装目录：{}", entry_path.display()));
        }
        fs::File::open(&file).map_err(|e| plugin_file_error(&entry_path, e))?;
        if !app_handle.asset_protocol_scope().is_allowed(&entry_path) {
            return Err(format!("AIPP 的本地资源访问策略阻止了插件入口：{}", entry_path.display()));
        }
    }
    verify_runtime_entry_checksum(&entry_path, manifest.runtime.checksum.as_deref())
}

#[tauri::command]
pub fn validate_isolated_plugin_access(app_handle: tauri::AppHandle, plugin_id: i64, permission: String) -> Result<(),String> {
    let db = PluginDatabase::new(&app_handle).map_err(|e|e.to_string())?;
    if !db.grant(plugin_id).map_err(|e|e.to_string())?.is_some_and(|g|g.0) {
        return Err("插件运行方式已改变，请重新加载".into());
    }
    authorized_manifest(&db,&app_handle,plugin_id,&permission).map(|_| ())
}

#[tauri::command]
pub async fn read_plugin_script(app_handle: tauri::AppHandle, plugin_id: i64, entry: String, isolated: bool, permissions: Vec<String>) -> Result<String, String> {
    let db = PluginDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let tx = Transaction::new_unchecked(&db.conn, TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
    let plugin = db.get_plugin(plugin_id).map_err(|e| e.to_string())?.ok_or("插件已卸载")?;
    let grant = db.grant(plugin_id).map_err(|e| e.to_string())?;
    if !grant.as_ref().is_some_and(|(mode, approved)| *mode == isolated && approved.is_some()) || !db.get_plugin_status(plugin_id).map_err(|e| e.to_string())?.is_some_and(|s|s.is_active) {
        return Err("插件未启用或未授权".into());
    }
    validate_relative_source_path(&entry)?;
    let dir = get_plugin_root_path(&app_handle)?.join(&plugin.folder_name);
    let manifest = resolve_plugin_manifest_from_dir(&dir,&plugin.folder_name).ok_or("无法读取插件清单")?;
    if manifest.runtime.runtime_type != "js" || manifest.runtime.entry != entry { return Err("插件入口已更改，请重新扫描".into()); }
    if manifest.permissions != permissions { return Err("插件权限已更改，请重新扫描".into()); }
    let approved: Vec<String> = serde_json::from_str(grant.as_ref().and_then(|g|g.1.as_deref()).ok_or("插件尚未授权")?).map_err(|e|e.to_string())?;
    if permissions.iter().any(|p| !was_granted(&approved,p)) { return Err("插件需要确认新增权限".into()); }
    if cfg!(mobile) {
        if let Some(reason) = crate::plugin::mobile::compatibility_issue(&manifest) { return Err(reason); }
    }
    let root = dir.canonicalize().map_err(|e| plugin_file_error(&dir,e))?;
    let path = root.join(entry).canonicalize().map_err(|e| plugin_file_error(&root,e))?;
    if !path.starts_with(&root) { return Err("插件脚本超出插件目录".into()); }
    let registry_root = get_plugin_root_path(&app_handle)?.canonicalize().map_err(|e| e.to_string())?;
    if root.parent() != Some(registry_root.as_path()) || !app_handle.asset_protocol_scope().is_allowed(&path) {
        return Err("AIPP 的本地资源访问策略阻止了插件入口".into());
    }
    let source = fs::read_to_string(&path).map_err(|e| plugin_file_error(&path,e))?;
    if let Some(expected) = manifest.runtime.checksum.filter(|s| !s.trim().is_empty()) {
        verify_sha256_value(&hex::encode(Sha256::digest(source.as_bytes())), &expected)?;
    }
    tx.commit().map_err(|e|e.to_string())?;
    Ok(source)
}

#[tauri::command]
pub async fn get_plugin_root_dir(app_handle: tauri::AppHandle) -> Result<String, String> {
    let plugin_root = get_plugin_root_path(&app_handle)?;
    Ok(plugin_root.to_string_lossy().to_string())
}

#[tauri::command]
pub async fn list_plugins(app_handle: tauri::AppHandle) -> Result<Vec<PluginListItem>, String> {
    let db = PluginDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    sync_registry(&db, &app_handle)?;
    let plugins = dedupe_plugins_by_code(db.get_plugins().map_err(|e| e.to_string())?);
    let install_sources: HashMap<String, PluginInstallSource> = db
        .get_plugin_install_sources()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|record| (record.folder_name.clone(), record))
        .collect();
    plugins
        .into_iter()
        .map(|plugin| plugin_to_item(&db, &app_handle, plugin, &install_sources))
        .collect()
}

/// 读取 plugin.json 声明的本地预览图，返回 data URL。只允许读取 manifest 预览列表里的文件。
#[tauri::command]
pub async fn get_plugin_preview_image(
    app_handle: tauri::AppHandle,
    code: String,
    path: String,
) -> Result<String, String> {
    validate_target_dir_name(&code)?;
    let manifest = resolve_plugin_manifest_for_code(&app_handle, &code)
        .ok_or_else(|| format!("插件 {} 的 plugin.json 不存在或无效", code))?;
    if !manifest.preview.iter().any(|item| item == &path) {
        return Err(format!("{} 不在插件 {} 声明的预览图里", path, code));
    }
    let mime = plugin_preview_mime(&path).ok_or_else(|| format!("不支持的预览图格式：{}", path))?;
    let file = manifest.plugin_dir.join(&path);
    let size = fs::metadata(&file).map_err(|e| plugin_file_error(&file, e))?.len();
    if size > PLUGIN_PREVIEW_MAX_BYTES {
        return Err(format!("预览图 {} 超过 {} MB 上限", path, PLUGIN_PREVIEW_MAX_BYTES / 1024 / 1024));
    }
    let bytes = fs::read(&file).map_err(|e| plugin_file_error(&file, e))?;
    Ok(format!("data:{};base64,{}", mime, base64::engine::general_purpose::STANDARD.encode(bytes)))
}

#[tauri::command]
pub async fn get_enabled_plugins(
    app_handle: tauri::AppHandle,
) -> Result<Vec<PluginListItem>, String> {
    let plugins = list_plugins(app_handle.clone()).await?;
    Ok(plugins
        .into_iter()
        .filter(|plugin| plugin.is_active && plugin.is_installed && plugin.entry_access_error.is_none()
            && (!cfg!(mobile) || plugin.mobile_unavailable_reason.is_none()))
        .collect())
}

#[tauri::command]
pub async fn list_plugin_avatar_assets(
    app_handle: tauri::AppHandle,
) -> Result<PluginAvatarAssetBundle, String> {
    let manifests = get_enabled_plugin_manifests(&app_handle)?;
    let mut bundle = PluginAvatarAssetBundle::default();
    for manifest in manifests {
        if manifest.contributions.avatars.is_empty() && manifest.contributions.accessories.is_empty() {
            continue;
        }
        match load_plugin_avatar_assets_from_dir(
            &manifest.plugin_dir,
            &manifest.code,
            &manifest.name,
            &manifest.contributions.avatars,
            &manifest.contributions.accessories,
        ) {
            Ok(plugin_bundle) => {
                bundle.avatars.extend(plugin_bundle.avatars);
                bundle.accessories.extend(plugin_bundle.accessories);
            }
            Err(errors) => {
                warn!(
                    plugin = %manifest.code,
                    errors = %errors.join("; "),
                    "Failed to load avatar assets from plugin"
                );
            }
        }
    }
    Ok(bundle)
}

#[tauri::command]
pub async fn get_plugin_avatar_assets(
    app_handle: tauri::AppHandle,
    code: String,
) -> Result<PluginAvatarAssetBundle, String> {
    validate_target_dir_name(&code)?;
    let manifest = resolve_plugin_manifest_for_code(&app_handle, &code)
        .ok_or_else(|| format!("Plugin manifest not found or invalid: {}", code))?;
    if manifest.contributions.avatars.is_empty() && manifest.contributions.accessories.is_empty() {
        return Ok(PluginAvatarAssetBundle::default());
    }
    load_plugin_avatar_assets_from_dir(
        &manifest.plugin_dir,
        &manifest.code,
        &manifest.name,
        &manifest.contributions.avatars,
        &manifest.contributions.accessories,
    )
    .map_err(|errors| errors.join("；"))
}

#[tauri::command]
pub async fn install_plugin(
    app_handle: tauri::AppHandle,
    name: String,
    version: String,
    code: String,
    description: Option<String>,
    author: Option<String>,
    plugin_type: Option<Vec<String>>,
) -> Result<i64, String> {
    if !plugin_entry_exists(&app_handle, &code) {
        return Err(format!("Plugin entry not found: {}/dist/main.js", code));
    }

    let db = PluginDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let tx = Transaction::new_unchecked(&db.conn,TransactionBehavior::Immediate).map_err(|e|e.to_string())?;
    sync_discovered_plugins(&db, &get_plugin_root_path(&app_handle)?)?;
    let plugins = db.get_plugins().map_err(|e| e.to_string())?;
    let now = Utc::now();
    let plugin_id =
        if let Some(mut existing) = plugins.into_iter().find(|plugin| plugin.folder_name == code) {
            existing.name = name;
            existing.version = version;
            existing.description = description;
            existing.author = author;
            existing.updated_at = now;
            db.update_plugin(&existing).map_err(|e| e.to_string())?;
            existing.plugin_id
        } else {
            db.add_plugin(&name, &version, &code, description.as_deref(), author.as_deref())
                .map_err(|e| e.to_string())?
        };

    let plugin_types =
        normalize_plugin_types(&plugin_type.unwrap_or_else(|| vec!["assistantType".to_string()]));
    let plugin_types_json = plugin_types_to_json(&plugin_types)?;
    db.set_plugin_configuration(plugin_id, PLUGIN_TYPE_CONFIG_KEY, plugin_types_json.as_deref())
        .map_err(|e| e.to_string())?;

    if let Some(manifest) = resolve_plugin_manifest_for_code(&app_handle, &code) {
        db.upsert_plugin_runtime(
            plugin_id,
            &manifest.runtime.runtime_type,
            &manifest.runtime.entry,
            manifest.runtime.protocol.as_deref(),
            manifest.runtime.checksum.as_deref(),
        )
        .map_err(|e| e.to_string())?;
        let hook_registrations = hook_contributions_to_registrations(&manifest.contributions.hooks);
        db.replace_plugin_hook_registrations(plugin_id, &hook_registrations)
            .map_err(|e| e.to_string())?;
    }

    tx.commit().map_err(|e|e.to_string())?;
    emit_plugin_registry_changed(&app_handle, "installed");
    Ok(plugin_id)
}


#[path = "plugin_file_changes.rs"]
pub(crate) mod file_changes;
use file_changes::PluginFileChanges;

fn retain_plugin(db: &PluginDatabase, plugin: &Plugin, source: Option<&PluginInstallSource>) -> Result<(), String> {
    let id = plugin.plugin_id;
    db.uses_legacy_storage(&plugin.folder_name,id).map_err(|e| e.to_string())?;
    db.set_grant(id, true, None).map_err(|e| e.to_string())?;
    db.upsert_plugin_status(id,false,None).map_err(|e| e.to_string())?;
    db.conn.execute("UPDATE PluginLifecycle SET retained_source=?1 WHERE plugin_id=?2",
        rusqlite::params![source_key(source),id]).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn uninstall_plugin(app_handle: tauri::AppHandle, plugin_id: i64, clear_data: Option<bool>) -> Result<(), String> {
    let db = PluginDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    remove_installed(&db, &get_plugin_root_path(&app_handle)?, plugin_id, clear_data.unwrap_or(false))?;
    emit_plugin_registry_changed(&app_handle, "uninstalled");
    Ok(())
}

fn remove_installed(db: &PluginDatabase, root: &Path, plugin_id: i64, clear_data: bool) -> Result<(), String> {
    let tx = Transaction::new_unchecked(&db.conn, TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
    let plugin = db.get_plugin(plugin_id).map_err(|e| e.to_string())?.ok_or("插件已卸载")?;
    validate_target_dir_name(&plugin.folder_name)?;
    let app_data = root.parent().ok_or("插件目录无效")?;
    let mut changes = PluginFileChanges::new(app_data)?;
    changes.stage(&root.join(&plugin.folder_name))?;
    if clear_data {
        let private = private_storage_path(db, &app_data.join("plugin_data"), &plugin.folder_name, plugin_id)?;
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut name = private.as_os_str().to_owned(); name.push(suffix);
            changes.stage(Path::new(&name))?;
        }
        db.conn.execute("DELETE FROM PluginLifecycle WHERE plugin_id=?", [plugin_id]).map_err(|e| e.to_string())?;
        db.delete_plugin(plugin_id).map_err(|e| e.to_string())?;
    } else {
        let sources = db.get_plugin_install_sources().map_err(|e| e.to_string())?;
        retain_plugin(db,&plugin,sources.iter().find(|s| s.folder_name == plugin.folder_name))?;
    }
    db.delete_plugin_install_source(&plugin.folder_name).map_err(|e| e.to_string())?;
    changes.commit(tx)?;
    Ok(())
}

#[tauri::command]
pub async fn enable_plugin(app_handle: tauri::AppHandle, plugin_id: i64, approved_permissions: Option<Vec<String>>) -> Result<(), String> {
    let db = PluginDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    ensure_mobile_plugin(&app_handle, plugin_id)?;
    let tx = Transaction::new_unchecked(&db.conn, TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
    let plugin = db.get_plugin(plugin_id).map_err(|e| e.to_string())?.ok_or("插件不存在")?;
    let manifest = resolve_plugin_manifest_for_code(&app_handle,&plugin.folder_name).ok_or("插件文件不存在")?;
    let (isolated, prior) = db.grant(plugin_id).map_err(|e| e.to_string())?.unwrap_or((false,None));
    if isolated && (plugin.folder_name.eq_ignore_ascii_case(super::office_api::OFFICE_PREVIEW_PLUGIN_CODE) || !matches!(manifest.runtime.runtime_type.as_str(), "js" | "declarative")) {
        return Err("该插件运行方式不支持权限隔离".into());
    }
    let permissions = serde_json::to_string(&manifest.permissions).map_err(|e| e.to_string())?;
    if prior.as_deref() != Some(&permissions) && approved_permissions.as_ref() != Some(&manifest.permissions) {
        return Err("插件权限已变化，请重新确认".into());
    }
    db.set_grant(plugin_id,isolated,Some(&permissions)).map_err(|e| e.to_string())?;
    db.upsert_plugin_status(plugin_id, true, None).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    emit_plugin_registry_changed(&app_handle, "enabled");
    Ok(())
}

fn ensure_mobile_plugin(app_handle: &tauri::AppHandle, plugin_id: i64) -> Result<(), String> {
    if !cfg!(mobile) { return Ok(()); }
    let db = PluginDatabase::new(app_handle).map_err(|e| e.to_string())?;
    let plugin = db.get_plugin(plugin_id).map_err(|e| e.to_string())?
        .ok_or_else(|| format!("plugin_id={plugin_id}; 插件不存在"))?;
    let manifest = resolve_plugin_manifest_for_code(app_handle, &plugin.folder_name)
        .ok_or_else(|| format!("plugin_id={plugin_id}; 插件 manifest 不可用"))?;
    if let Some(reason) = crate::plugin::mobile::compatibility_issue(&manifest) {
        return Err(format!("MOBILE_UNSUPPORTED: capability=plugin; stage=plugin_api; plugin_id={plugin_id}; {reason}"));
    }
    Ok(())
}

#[tauri::command]
pub fn validate_mobile_plugin_command(app_handle: tauri::AppHandle, plugin_id: i64, command: String) -> Result<(), String> {
    if !cfg!(mobile) { return Ok(()); }
    ensure_mobile_plugin(&app_handle, plugin_id)?;
    if !crate::plugin::mobile::command_allowed(&command) {
        return Err(format!("MOBILE_UNSUPPORTED: capability=plugin_command; plugin_id={plugin_id}; command={command}; 此命令不属于移动插件 API v1"));
    }
    Ok(())
}

#[tauri::command]
pub async fn disable_plugin(app_handle: tauri::AppHandle, plugin_id: i64) -> Result<(), String> {
    let db = PluginDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    db.upsert_plugin_status(plugin_id, false, None).map_err(|e| e.to_string())?;
    emit_plugin_registry_changed(&app_handle, "disabled");
    Ok(())
}

#[tauri::command]
pub async fn get_plugin_config(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
) -> Result<Vec<PluginConfigItem>, String> {
    let db = PluginDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let configs = db.get_plugin_configurations(plugin_id).map_err(|e| e.to_string())?;
    Ok(configs
        .into_iter()
        .map(|config| PluginConfigItem {
            config_id: config.config_id,
            plugin_id: config.plugin_id,
            config_key: config.config_key,
            config_value: config.config_value,
        })
        .collect())
}

#[tauri::command]
pub async fn set_plugin_config(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
    key: String,
    value: Option<String>,
) -> Result<i64, String> {
    let db = PluginDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let result = db
        .set_plugin_configuration(plugin_id, &key, value.as_deref())
        .map_err(|e| e.to_string())?;
    emit_plugin_registry_changed(&app_handle, "config-updated");
    Ok(result)
}

#[tauri::command]
pub async fn get_plugin_assistant_configs(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
    assistant_id: i64,
) -> Result<Vec<PluginAssistantConfigItem>, String> {
    let db = PluginDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let configs = db
        .get_plugin_assistant_configurations(plugin_id, assistant_id)
        .map_err(|e| e.to_string())?;
    Ok(configs
        .into_iter()
        .map(plugin_assistant_config_to_item)
        .collect())
}

#[tauri::command]
pub async fn set_plugin_assistant_config(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
    assistant_id: i64,
    key: String,
    value: Option<String>,
) -> Result<i64, String> {
    let db = PluginDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    db.set_plugin_assistant_configuration(plugin_id, assistant_id, &key, value.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn plugin_get_conversation_with_messages(
    app_handle: tauri::AppHandle,
    name_cache_state: tauri::State<'_, NameCacheState>,
    plugin_id: i64,
    conversation_id: i64,
) -> Result<crate::api::conversation_api::ConversationWithMessages, String> {
    assert_plugin_permission(&app_handle, plugin_id, "conversation.read")?;
    crate::api::conversation_api::get_conversation_with_messages(
        app_handle,
        name_cache_state,
        conversation_id,
    )
    .await
}

#[tauri::command]
pub async fn plugin_get_assistant_detail(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
    assistant_id: i64,
) -> Result<crate::api::assistant_api::AssistantDetail, String> {
    assert_plugin_permission(&app_handle, plugin_id, "assistant.read")?;
    crate::api::assistant_api::get_assistant(app_handle, assistant_id)
}

#[tauri::command]
pub async fn plugin_update_assistant_prompt(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
    request: PluginUpdateAssistantPromptRequest,
) -> Result<AssistantPrompt, String> {
    assert_plugin_permission(&app_handle, plugin_id, "assistant.prompt.write")?;

    let prompt = request.prompt.trim().to_string();
    if prompt.is_empty() {
        return Err("Assistant prompt cannot be empty".to_string());
    }

    let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    assistant_db
        .get_assistant(request.assistant_id)
        .map_err(|e| format!("Failed to load assistant {}: {}", request.assistant_id, e))?;

    let existing_prompt = assistant_db
        .get_assistant_prompt(request.assistant_id)
        .map_err(|e| e.to_string())?
        .into_iter()
        .next();

    if let Some(expected_prompt_id) = request.expected_prompt_id {
        match existing_prompt.as_ref() {
            Some(prompt_item) if prompt_item.id == expected_prompt_id => {}
            Some(prompt_item) => {
                return Err(format!(
                    "Assistant prompt changed while editing (expected prompt id {}, found {})",
                    expected_prompt_id, prompt_item.id
                ));
            }
            None => {
                return Err(format!(
                    "Assistant prompt changed while editing (expected prompt id {}, found none)",
                    expected_prompt_id
                ));
            }
        }
    }

    if let Some(expected_old_prompt) = request.expected_old_prompt.as_ref() {
        let current_prompt = existing_prompt
            .as_ref()
            .map(|prompt_item| prompt_item.prompt.as_str())
            .unwrap_or("");
        if current_prompt != expected_old_prompt {
            return Err("Assistant prompt changed while editing; please reopen the optimizer.".to_string());
        }
    }

    let updated_prompt = match existing_prompt {
        Some(mut prompt_item) => {
            if prompt_item.prompt.as_str() != prompt.as_str() {
                assistant_db
                    .update_assistant_prompt(prompt_item.id, &prompt)
                    .map_err(|e| e.to_string())?;
                prompt_item.prompt = prompt.clone();
            }
            prompt_item
        }
        None => {
            let prompt_id = assistant_db
                .add_assistant_prompt(request.assistant_id, &prompt)
                .map_err(|e| e.to_string())?;
            AssistantPrompt {
                id: prompt_id,
                assistant_id: request.assistant_id,
                prompt,
                created_time: None,
            }
        }
    };

    Ok(updated_prompt)
}

fn check_plugin_data_access(db: &PluginDatabase, app: &tauri::AppHandle, id: i64) -> Result<(), String> {
    db.get_plugin(id).map_err(|e|e.to_string())?.ok_or("插件已卸载")?;
    if db.grant(id).map_err(|e|e.to_string())?.is_some_and(|g|g.0) {
        authorized_manifest(db,app,id,"plugin.storage")?;
    }
    Ok(())
}

#[tauri::command]
pub async fn get_plugin_data(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
    session_id: String,
) -> Result<Vec<PluginDataItem>, String> {
    let db = PluginDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let tx = Transaction::new_unchecked(&db.conn,TransactionBehavior::Immediate).map_err(|e|e.to_string())?;
    check_plugin_data_access(&db,&app_handle,plugin_id)?;
    let data = db.get_plugin_data_by_session(plugin_id, &session_id).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e|e.to_string())?;
    Ok(data
        .into_iter()
        .map(|item| PluginDataItem {
            data_id: item.data_id,
            plugin_id: item.plugin_id,
            session_id: item.session_id,
            data_key: item.data_key,
            data_value: item.data_value,
            created_at: item.created_at.to_rfc3339(),
            updated_at: item.updated_at.to_rfc3339(),
        })
        .collect())
}

#[tauri::command]
pub async fn set_plugin_data(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
    session_id: String,
    key: String,
    value: Option<String>,
) -> Result<i64, String> {
    let db = PluginDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let tx = Transaction::new_unchecked(&db.conn,TransactionBehavior::Immediate).map_err(|e|e.to_string())?;
    check_plugin_data_access(&db,&app_handle,plugin_id)?;
    let existing =
        db.get_plugin_data_by_session(plugin_id, &session_id).map_err(|e| e.to_string())?;
    if let Some(item) = existing.into_iter().find(|entry| entry.data_key == key) {
        db.update_plugin_data(item.data_id, value.as_deref(), Utc::now())
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e|e.to_string())?;
        return Ok(item.data_id);
    }

    let now = Utc::now();
    let data = PluginData {
        data_id: 0,
        plugin_id,
        session_id,
        data_key: key,
        data_value: value,
        created_at: now,
        updated_at: now,
    };
    let id = db.add_plugin_data(&data).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e|e.to_string())?;
    Ok(id)
}

#[tauri::command]
pub async fn get_plugin_hook_registrations(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
) -> Result<Vec<PluginHookRegistrationItem>, String> {
    let db = PluginDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let registrations = db.get_plugin_hook_registrations(plugin_id).map_err(|e| e.to_string())?;
    Ok(registrations.into_iter().map(plugin_hook_registration_to_item).collect())
}

#[tauri::command]
pub async fn list_plugin_hook_audit_logs(
    app_handle: tauri::AppHandle,
    limit: Option<i64>,
) -> Result<Vec<PluginHookAuditLogItem>, String> {
    let db = PluginDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let limit = limit.unwrap_or(100).clamp(1, 500);
    let logs = db.list_plugin_hook_audit_logs(limit).map_err(|e| e.to_string())?;
    Ok(logs.into_iter().map(plugin_hook_audit_log_to_item).collect())
}

#[tauri::command]
pub async fn submit_js_plugin_hook_result(
    request_id: String,
    result: Option<serde_json::Value>,
    error: Option<String>,
) -> Result<(), String> {
    crate::plugin::runtime::js_bridge::submit_js_plugin_hook_result(request_id, result, error)
}

#[tauri::command]
pub async fn plugin_data_query(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
    request: PluginDataQueryRequest,
) -> Result<PluginSqlQueryResult, String> {
    let (_database, db_file, permission) = normalize_plugin_database_name(&request.database)?;
    assert_plugin_permission(&app_handle, plugin_id, &permission)?;
    let conn = open_readonly_app_database(&app_handle, db_file)?;
    execute_readonly_query(&conn, &request.sql, request.params, clamp_query_max_rows(request.max_rows))
}

#[tauri::command]
pub async fn plugin_data_schema(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
    database: String,
) -> Result<PluginDatabaseSchema, String> {
    let (database, db_file, permission) = normalize_plugin_database_name(&database)?;
    assert_plugin_permission(&app_handle, plugin_id, &permission)?;
    let conn = open_readonly_app_database(&app_handle, db_file)?;
    read_database_schema(&conn, database)
}

fn with_private_storage<T>(app: &tauri::AppHandle, id: i64, operation: impl FnOnce(&Connection) -> Result<T,String>) -> Result<T,String> {
    ensure_mobile_plugin(app,id)?;
    let db = PluginDatabase::new(app).map_err(|e|e.to_string())?;
    let tx = Transaction::new_unchecked(&db.conn,TransactionBehavior::Immediate).map_err(|e|e.to_string())?;
    let manifest = authorized_manifest(&db,app,id,"plugin.storage")?;
    let conn = open_plugin_storage_database(&db,app,&manifest)?;
    let result = operation(&conn)?;
    drop(conn);
    tx.commit().map_err(|e|e.to_string())?;
    Ok(result)
}

#[tauri::command]
pub async fn plugin_storage_query(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
    request: PluginStorageQueryRequest,
) -> Result<PluginSqlQueryResult, String> {
    with_private_storage(&app_handle, plugin_id, |conn| execute_readonly_query(conn, &request.sql, request.params, clamp_query_max_rows(request.max_rows)))
}

#[tauri::command]
pub async fn plugin_storage_execute(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
    request: PluginStorageExecuteRequest,
) -> Result<PluginSqlExecuteResult, String> {
    with_private_storage(&app_handle, plugin_id, |conn| execute_storage_statement(conn, &request.sql, request.params))
}

#[tauri::command]
pub async fn plugin_storage_schema(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
) -> Result<PluginDatabaseSchema, String> {
    with_private_storage(&app_handle, plugin_id, |conn| read_database_schema(conn, "plugin-storage"))
}

#[tauri::command]
pub async fn plugin_create_conversation(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
    request: PluginCreateConversationRequest,
) -> Result<i64, String> {
    assert_plugin_permission(&app_handle, plugin_id, "conversation.write")?;
    let assistant_db = crate::db::assistant_db::AssistantDatabase::new(&app_handle)
        .map_err(|e| e.to_string())?;
    assistant_db
        .get_assistant(request.assistant_id)
        .map_err(|e| format!("Failed to load assistant {}: {}", request.assistant_id, e))?;

    let db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let repo = db.conversation_repo().map_err(|e| e.to_string())?;
    let created = repo
        .create(&crate::db::conversation_db::Conversation {
            id: 0,
            name: request
                .conversation_name
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or("插件会话")
                .to_string(),
            assistant_id: Some(request.assistant_id),
            created_time: Utc::now(),
            updated_time: Utc::now(),
            conversation_kind: "normal".to_string(),
            parent_butler_conversation_id: None,
            source_task_title: None,
            is_hidden_from_normal_chat_list: false,
            channel_source: Some("plugin".to_string()),
            butler_task_status: None,
            butler_task_summary: None,
            butler_task_finalized_at: None,
        })
        .map_err(|e| e.to_string())?;
    Ok(created.id)
}

#[tauri::command]
pub async fn plugin_append_message(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
    request: PluginAppendMessageRequest,
) -> Result<Message, String> {
    assert_plugin_permission(&app_handle, plugin_id, "conversation.write")?;
    let db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let conversation_repo = db.conversation_repo().map_err(|e| e.to_string())?;
    conversation_repo
        .read(request.conversation_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("Conversation not found: {}", request.conversation_id))?;

    let message_type = normalize_message_type(&request.message_type)?;
    let content = request.content.trim().to_string();
    if content.is_empty() {
        return Err("Plugin message content cannot be empty".to_string());
    }
    let metadata_json = serialize_metadata(request.metadata)?;
    let now = Utc::now();
    let message = Message {
        id: 0,
        parent_id: None,
        conversation_id: request.conversation_id,
        message_type: message_type.clone(),
        content,
        llm_model_id: None,
        llm_model_name: None,
        created_time: now,
        start_time: Some(now),
        finish_time: Some(now),
        token_count: 0,
        input_token_count: 0,
        output_token_count: 0,
        generation_group_id: None,
        parent_group_id: None,
        tool_calls_json: None,
        metadata_json,
        first_token_time: None,
        ttft_ms: None,
    };
    let repo = db.message_repo().map_err(|e| e.to_string())?;
    let created = repo.create(&message).map_err(|e| e.to_string())?;
    emit_conversation_event(
        &app_handle,
        created.conversation_id,
        "message_add",
        serde_json::to_value(MessageAddEvent {
            message_id: created.id,
            message_type,
        })
        .map_err(|e| e.to_string())?,
    );
    Ok(created)
}

#[tauri::command]
pub async fn plugin_update_message_metadata(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
    request: PluginUpdateMessageMetadataRequest,
) -> Result<Message, String> {
    assert_plugin_permission(&app_handle, plugin_id, "conversation.write")?;
    let db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
    let repo = db.message_repo().map_err(|e| e.to_string())?;
    let existing = repo
        .read(request.message_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("Message not found: {}", request.message_id))?;
    let mut metadata = request.metadata;
    if let Some(value) = metadata.as_mut() {
        // Plugins read compacted snapshots; never let one overwrite the full execution record.
        crate::api::ai::activity_payload::restore_compacted_activities(
            request.message_id,
            value,
            existing.metadata_json.as_deref(),
        )?;
    }
    let metadata_json = serialize_metadata(metadata)?;
    repo.update_metadata(request.message_id, metadata_json.as_deref())
        .map_err(|e| e.to_string())?;
    let updated = repo
        .read(request.message_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("Message not found after metadata update: {}", request.message_id))?;
    emit_conversation_event(
        &app_handle,
        existing.conversation_id,
        "message_metadata_update",
        serde_json::json!({
            "message_id": request.message_id,
        }),
    );
    Ok(updated)
}

#[tauri::command]
pub async fn plugin_comfyui_test_connection(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
    request: PluginComfyUiConnectionRequest,
) -> Result<(), String> {
    assert_plugin_permission(&app_handle, plugin_id, "network.comfyui")?;
    let base_url = normalize_comfyui_base_url(&request.base_url)?;
    let endpoint = comfyui_endpoint(&base_url, "system_stats")?;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| format!("Failed to create ComfyUI HTTP client: {error}"))?;
    let response = client
        .get(endpoint)
        .send()
        .await
        .map_err(|error| format!("ComfyUI connection failed: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("ComfyUI connection returned HTTP {}", response.status()));
    }
    Ok(())
}

#[tauri::command]
pub async fn plugin_comfyui_generate_and_attach(
    app_handle: tauri::AppHandle,
    plugin_id: i64,
    request: PluginComfyUiGenerateRequest,
) -> Result<PluginComfyUiGenerateResult, String> {
    assert_plugin_permission(&app_handle, plugin_id, "network.comfyui")?;
    assert_plugin_permission(&app_handle, plugin_id, "conversation.write")?;
    let base_url = normalize_comfyui_base_url(&request.base_url)?;
    let prompt = request.prompt.trim().to_string();
    let prompt_node_id = request.prompt_node_id.as_deref().unwrap_or("57:27");
    let prompt_input_name = request.prompt_input_name.as_deref().unwrap_or("text");
    validate_comfyui_workflow(&request.workflow, &prompt, prompt_node_id, prompt_input_name)?;

    let db = ConversationDatabase::new(&app_handle).map_err(|error| error.to_string())?;
    let message_repo = db.message_repo().map_err(|error| error.to_string())?;
    let message = message_repo
        .read(request.message_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("Target message not found: {}", request.message_id))?;
    validate_comfyui_target_message(&message, request.conversation_id)?;

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| format!("Failed to create ComfyUI HTTP client: {error}"))?;
    let prompt_endpoint = comfyui_endpoint(&base_url, "prompt")?;
    let prompt_response = client
        .post(prompt_endpoint)
        .json(&serde_json::json!({
            "prompt": request.workflow,
            "client_id": uuid::Uuid::new_v4().to_string(),
        }))
        .send()
        .await
        .map_err(|error| format!("ComfyUI prompt request failed: {error}"))?;
    let prompt_status = prompt_response.status();
    let prompt_payload: JsonValue = prompt_response
        .json()
        .await
        .map_err(|error| format!("Invalid ComfyUI prompt response: {error}"))?;
    if !prompt_status.is_success() {
        return Err(format!("ComfyUI prompt returned HTTP {prompt_status}: {prompt_payload}"));
    }
    if let Some(node_errors) = prompt_payload.get("node_errors").filter(|value| match value {
        JsonValue::Object(values) => !values.is_empty(),
        JsonValue::Array(values) => !values.is_empty(),
        JsonValue::Null => false,
        _ => true,
    }) {
        return Err(format!("ComfyUI rejected workflow: {node_errors}"));
    }
    let prompt_id = prompt_payload
        .get("prompt_id")
        .and_then(JsonValue::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "ComfyUI prompt response did not contain prompt_id".to_string())?
        .to_string();

    let history_endpoint = comfyui_endpoint(&base_url, &format!("history/{prompt_id}"))?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(COMFYUI_GENERATION_TIMEOUT_SECS);
    let images = loop {
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("ComfyUI generation timed out after {COMFYUI_GENERATION_TIMEOUT_SECS} seconds (prompt_id={prompt_id})"));
        }
        let response = client
            .get(history_endpoint.clone())
            .send()
            .await
            .map_err(|error| format!("ComfyUI history request failed: {error}"))?;
        if !response.status().is_success() {
            return Err(format!("ComfyUI history returned HTTP {}", response.status()));
        }
        let history: JsonValue = response
            .json()
            .await
            .map_err(|error| format!("Invalid ComfyUI history response: {error}"))?;
        if let Some(images) = parse_comfyui_history(&history, &prompt_id)? {
            break images;
        }
        tokio::time::sleep(Duration::from_millis(750)).await;
    };
    let image = images
        .into_iter()
        .next()
        .ok_or_else(|| "ComfyUI produced no image output".to_string())?;
    let mut view_endpoint = comfyui_endpoint(&base_url, "view")?;
    {
        let mut query = view_endpoint.query_pairs_mut();
        query.append_pair("filename", &image.filename);
        query.append_pair("subfolder", &image.subfolder);
        query.append_pair("type", &image.image_type);
    }
    let response = client
        .get(view_endpoint)
        .send()
        .await
        .map_err(|error| format!("ComfyUI image request failed: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("ComfyUI image request returned HTTP {}", response.status()));
    }
    let mime = comfyui_image_mime(response.headers(), &image.filename);
    let bytes = read_limited_comfyui_image(response).await?;
    let attachment = db
        .attachment_repo()
        .map_err(|error| error.to_string())?
        .create(&build_comfyui_attachment(request.message_id, &image.filename, &mime, bytes))
        .map_err(|error| format!("Failed to persist ComfyUI image attachment: {error}"))?;
    emit_conversation_event(
        &app_handle,
        message.conversation_id,
        "message_metadata_update",
        serde_json::json!({ "message_id": request.message_id }),
    );
    Ok(PluginComfyUiGenerateResult {
        prompt_id,
        attachment_id: attachment.id,
        file_name: attachment.attachment_url.unwrap_or_else(|| "comfyui-image.png".to_string()),
    })
}

fn replace_task_id(value: &mut JsonValue, task_id: &str) {
    match value {
        JsonValue::String(text) => *text = text.replace("$task_id", task_id),
        JsonValue::Array(items) => items.iter_mut().for_each(|item| replace_task_id(item, task_id)),
        JsonValue::Object(items) => items.values_mut().for_each(|item| replace_task_id(item, task_id)),
        _ => {}
    }
}

fn json_pointer_value<'a>(payload: &'a JsonValue, path: &str) -> Option<&'a JsonValue> {
    if path.is_empty() { Some(payload) } else { payload.pointer(path) }
}

pub(crate) fn extract_image_urls(payload: &JsonValue, spec: &PluginImagePollSpec) -> Vec<String> {
    let Some(mut result) = json_pointer_value(payload, &spec.result_path).cloned() else { return Vec::new(); };
    if spec.parse_json_string {
        if let Some(text) = result.as_str() {
            if let Ok(parsed) = serde_json::from_str::<JsonValue>(text) { result = parsed; }
        }
    }
    let target = spec.result_urls_path.as_deref().and_then(|path| json_pointer_value(&result, path)).unwrap_or(&result);
    target.as_array().into_iter().flatten().filter_map(JsonValue::as_str)
        .filter(|url| matches!(reqwest::Url::parse(url).ok().as_ref().map(reqwest::Url::scheme), Some("http" | "https")))
        .map(str::to_string).collect()
}

fn image_generation_placeholder(text: &str) -> String {
    let escaped = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"512\" height=\"512\" viewBox=\"0 0 512 512\"><rect width=\"512\" height=\"512\" fill=\"#e5e5e5\"/><text x=\"256\" y=\"256\" text-anchor=\"middle\" dominant-baseline=\"middle\" fill=\"#525252\" font-family=\"sans-serif\" font-size=\"28\">{escaped}</text></svg>");
    format!("data:image/svg+xml;base64,{}", base64::engine::general_purpose::STANDARD.encode(svg.as_bytes()))
}

async fn send_plugin_image_request(client: &reqwest::Client, spec: &PluginHttpRequestSpec) -> Result<JsonValue, String> {
    let method = reqwest::Method::from_bytes(spec.method.as_bytes()).map_err(|error| format!("Invalid HTTP method: {error}"))?;
    let mut url = reqwest::Url::parse(&spec.url).map_err(|error| format!("Invalid image task URL: {error}"))?;
    { let mut query = url.query_pairs_mut(); for (key, value) in &spec.query { query.append_pair(key, value); } }
    let mut builder = client.request(method, url);
    for (key, value) in &spec.headers {
        let header_name = reqwest::header::HeaderName::try_from(key).map_err(|error| format!("Invalid HTTP header name: {error}"))?;
        let header_value = reqwest::header::HeaderValue::try_from(value).map_err(|error| format!("Invalid HTTP header value: {error}"))?;
        builder = builder.header(header_name, header_value);
    }
    if let Some(body) = &spec.body { builder = builder.json(body); }
    let response = builder.send().await.map_err(|error| format!("Image task request failed: {error}"))?;
    let status = response.status();
    let payload = response.json::<JsonValue>().await.map_err(|error| format!("Invalid image task response: {error}"))?;
    if !status.is_success() { return Err(format!("Image task request returned HTTP {status}: {payload}")); }
    Ok(payload)
}

async fn execute_plugin_image_task(
    app_handle: &tauri::AppHandle,
    plugin_id: i64,
    request: PluginImageTaskRequest,
) -> Result<PluginImageTaskResult, String> {
    assert_plugin_permission(app_handle, plugin_id, "network.image-generation")?;
    assert_plugin_permission(app_handle, plugin_id, "conversation.write")?;
    let db = ConversationDatabase::new(app_handle).map_err(|error| error.to_string())?;
    let message_repo = db.message_repo().map_err(|error| error.to_string())?;
    let message = message_repo.read(request.message_id).map_err(|error| error.to_string())?
        .ok_or_else(|| format!("Target message not found: {}", request.message_id))?;
    validate_comfyui_target_message(&message, request.conversation_id)?;
    let client = reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(30)).redirect(reqwest::redirect::Policy::none()).build().map_err(|error| format!("Failed to create image task HTTP client: {error}"))?;
    let create_payload = send_plugin_image_request(&client, &request.create).await?;
    warn!(plugin_id, response = %create_payload, "image task create response");
    let task_id = json_pointer_value(&create_payload, &request.poll.task_id_path).and_then(JsonValue::as_str).filter(|id| !id.trim().is_empty()).ok_or_else(|| format!("Image task response did not contain task id at {}", request.poll.task_id_path))?.to_string();
    info!(plugin_id, task_id = %task_id, task_id_path = %request.poll.task_id_path, "image task created");
    let placeholder_url = format!("aipp://image-generation/pending/{task_id}");
    let placeholder_content = image_generation_placeholder("正在生成中…");
    let placeholder = db.attachment_repo().map_err(|error| error.to_string())?.create(&MessageAttachment {
        id: 0,
        message_id: request.message_id,
        attachment_type: AttachmentType::Image,
        attachment_url: Some(placeholder_url),
        attachment_content: Some(placeholder_content),
        attachment_hash: None,
        use_vector: false,
        token_count: None,
    }).map_err(|error| format!("Failed to create image generation placeholder: {error}"))?;
    emit_conversation_event(app_handle, message.conversation_id, "message_metadata_update", serde_json::json!({ "message_id": request.message_id }));
    let deadline = tokio::time::Instant::now() + Duration::from_millis(request.poll.timeout_ms.max(1));
    let result_urls = loop {
        if tokio::time::Instant::now() >= deadline { return Err(format!("Image generation timed out (taskId={task_id})")); }
        let mut poll = request.poll.request.clone();
        poll.url = poll.url.replace("$task_id", &task_id);
        poll.query.values_mut().for_each(|value| *value = value.replace("$task_id", &task_id));
        if let Some(body) = poll.body.as_mut() { replace_task_id(body, &task_id); }
        let task_id_applied = poll.url.contains(&task_id) || poll.query.values().any(|value| value == &task_id);
        warn!(plugin_id, task_id = %task_id, method = %poll.method, url = %poll.url, task_id_applied, "image task poll request");
        let payload = send_plugin_image_request(&client, &poll).await?;
        warn!(plugin_id, task_id = %task_id, response = %payload, "image task poll response");
        let state = json_pointer_value(&payload, &request.poll.status_path).and_then(JsonValue::as_str).unwrap_or_default().to_ascii_lowercase();
        if request.poll.failure_values.iter().any(|value| value.eq_ignore_ascii_case(&state)) { return Err(format!("Image generation failed: {payload}")); }
        let urls = extract_image_urls(&payload, &request.poll);
        if state == "success" || !urls.is_empty() {
            info!(plugin_id, task_id = %task_id, state = %state, result_count = urls.len(), result_path = %request.poll.result_path, "image task result ready");
        }
        if !urls.is_empty() { break urls; }
        tokio::time::sleep(Duration::from_millis(request.poll.interval_ms.max(100))).await;
    };
    let image_url = reqwest::Url::parse(&result_urls[0]).map_err(|error| format!("Invalid image result URL: {error}"))?;
    let download_client = reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(30)).redirect(reqwest::redirect::Policy::limited(5)).build().map_err(|error| format!("Failed to create image download client: {error}"))?;
    let response = download_client.get(image_url.clone()).send().await.map_err(|error| format!("Image result request failed: {error}"))?;
    if !response.status().is_success() { return Err(format!("Image result request returned HTTP {}", response.status())); }
    let file_name = image_url.path_segments().and_then(|segments| segments.last()).filter(|value| !value.is_empty()).unwrap_or("generated-image.png");
    let mime = comfyui_image_mime(response.headers(), file_name);
    let bytes = read_limited_comfyui_image(response).await?;
    let image_content = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
    db.attachment_repo().map_err(|error| error.to_string())?.update_image_content(placeholder.id, file_name, &image_content).map_err(|error| format!("Failed to update image attachment: {error}"))?;
    emit_conversation_event(app_handle, message.conversation_id, "message_metadata_update", serde_json::json!({ "message_id": request.message_id }));
    Ok(PluginImageTaskResult { task_id, attachment_id: placeholder.id, file_name: file_name.to_string() })
}

#[tauri::command]
pub async fn plugin_execute_image_task(app_handle: tauri::AppHandle, plugin_id: i64, request: PluginImageTaskRequest) -> Result<PluginImageTaskResult, String> {
    execute_plugin_image_task(&app_handle, plugin_id, request).await
}

#[cfg(test)]
#[path = "tests/plugin_lifecycle_tests.rs"]
mod plugin_lifecycle_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn hook_contributions_require_exact_hook_permission() {
        let hooks: Vec<PluginHookContribution> = serde_json::from_value(serde_json::json!([
            {"name": "chat.beforeSend"}, {"name": "chat.afterResponseCompleted"}, {"name": " "}
        ]))
        .unwrap();
        let granted = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            hooks_missing_exact_permission(&hooks, &granted(&["*", "hook.*", "hook.chat.beforesend"])),
            vec!["chat.afterResponseCompleted"],
            "wildcards never grant hooks; names compare case-insensitively"
        );
        assert!(hooks_missing_exact_permission(&hooks, &granted(&["hook.chat.beforeSend", "hook.chat.afterResponseCompleted"])).is_empty());
    }

    fn official_entry(sha256: Option<&str>, dirs: Vec<PluginInstallRecipeDir>) -> OfficialPlugin {
        serde_json::from_value(serde_json::json!({
            "id": "demo",
            "code": "demo-plugin",
            "name": "Demo",
            "source": { "type": "zip", "url": "https://github.com/xieisabug/AIPP/releases/download/v1/demo.zip" },
            "dirs": dirs.iter().map(|d| serde_json::json!({"from": d.from, "to": d.to})).collect::<Vec<_>>(),
            "sha256": sha256,
            "previewImages": [
                "https://aipp-helper.xiejingyang.com/plugin-previews/demo-1.webp",
                "https://evil.example.com/demo.png",
                "https://aipp-helper.xiejingyang.com/plugin-previews/../secret.png"
            ]
        }))
        .unwrap()
    }

    fn zip_source(url: &str) -> PluginInstallRecipeSource {
        PluginInstallRecipeSource {
            source_type: PluginInstallRecipeSourceType::Zip,
            repo: None,
            git_ref: default_git_ref(),
            url: Some(url.to_string()),
            path: None,
        }
    }

    fn dir(from: &str, to: &str) -> PluginInstallRecipeDir {
        PluginInstallRecipeDir { from: from.to_string(), to: to.to_string() }
    }

    #[test]
    fn test_verify_official_install_accepts_matching_entry() {
        let entry = official_entry(Some("sha256:ABC"), vec![dir("demo-plugin", "demo-plugin")]);
        let source = zip_source("https://github.com/xieisabug/AIPP/releases/download/v1/demo.zip");
        verify_official_install(&entry, &source, &[dir("demo-plugin", "demo-plugin")], Some("abc")).unwrap();
    }

    #[test]
    fn test_verify_official_install_rejects_mismatches() {
        let entry = official_entry(Some("abc"), vec![dir("demo-plugin", "demo-plugin")]);
        let source = zip_source("https://github.com/xieisabug/AIPP/releases/download/v1/demo.zip");
        let other = zip_source("https://example.com/demo.zip");
        assert!(verify_official_install(&entry, &other, &[], Some("abc")).unwrap_err().contains("不一致"));
        assert!(verify_official_install(&entry, &source, &[], Some("def")).unwrap_err().contains("sha256"));
        assert!(verify_official_install(&entry, &source, &[], None).unwrap_err().contains("sha256"));
        let err = verify_official_install(&entry, &source, &[dir("demo-plugin", "other")], Some("abc")).unwrap_err();
        assert!(err.contains("安装范围"), "{err}");
        let unsigned = official_entry(None, vec![]);
        assert!(verify_official_install(&unsigned, &source, &[], None).unwrap_err().contains("没有提供 sha256"));
    }

    #[test]
    fn test_official_preview_images_keep_only_trusted_urls() {
        let entry = official_entry(None, vec![]);
        assert_eq!(
            sanitize_official_preview_images(&entry.preview_images),
            vec!["https://aipp-helper.xiejingyang.com/plugin-previews/demo-1.webp".to_string()]
        );
    }

    #[test]
    fn test_sanitize_preview_paths_keeps_existing_images_inside_plugin_dir() {
        let temp_dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(temp_dir.path().join("assets")).unwrap();
        fs::write(temp_dir.path().join("assets/a.png"), b"png").unwrap();
        fs::write(temp_dir.path().join("notes.txt"), b"txt").unwrap();
        let raw = ["./assets/a.png", "assets/a.png", "../outside.png", "/abs.png", "notes.txt", "assets/missing.webp"]
            .map(String::from);
        assert_eq!(sanitize_preview_paths(temp_dir.path(), &raw), vec!["assets/a.png".to_string()]);
    }

    #[test]
    fn test_plugin_install_source_upsert_and_delete() {
        let db = PluginDatabase { conn: Connection::open_in_memory().unwrap() };
        db.create_tables().unwrap();
        let mut record = PluginInstallSource {
            folder_name: "demo-plugin".into(),
            kind: "github".into(),
            official_id: None,
            source_label: "owner/repo#main".into(),
            archive_sha256: Some("abc".into()),
            installed_at: Utc::now(),
        };
        db.upsert_plugin_install_source(&record).unwrap();
        record.kind = "official".into();
        record.official_id = Some("demo".into());
        db.upsert_plugin_install_source(&record).unwrap();
        let stored = db.get_plugin_install_sources().unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].kind, "official");
        assert_eq!(stored[0].official_id.as_deref(), Some("demo"));
        db.delete_plugin_install_source("demo-plugin").unwrap();
        assert!(db.get_plugin_install_sources().unwrap().is_empty());
    }

    #[test]
    fn test_resolve_plugin_recipe_dir_accepts_legacy_code_for_stripped_root() {
        let temp_dir = tempfile::tempdir().unwrap();
        // 官方 zip 解压后是 `<extract>/demo-plugin/...`，归档根已被剥到 demo-plugin
        let root = temp_dir.path().join("demo-plugin");
        fs::create_dir_all(root.join("dist")).unwrap();

        assert_eq!(resolve_plugin_recipe_dir(&root, ".").unwrap(), root);
        assert_eq!(resolve_plugin_recipe_dir(&root, "demo-plugin").unwrap(), root);
        assert_eq!(resolve_plugin_recipe_dir(&root, "dist").unwrap(), root.join("dist"));
        assert!(resolve_plugin_recipe_dir(&root, "other-plugin").is_err());
    }

    #[test]
    fn test_plugin_archive_limits_accept_archives_above_skill_limit() {
        use std::io::Write;
        // 21 MiB 不压缩条目：超过 Skills 的 20 MiB 上限，但在插件上限内
        let payload = vec![0u8; 21 * 1024 * 1024];
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            zip.start_file("big-plugin/dist/core.wasm", opts).unwrap();
            zip.write_all(&payload).unwrap();
            zip.finish().unwrap();
        }
        let bytes = buf.into_inner();
        let temp_dir = tempfile::tempdir().unwrap();

        let skill_err = crate::skills::installer::extract_zip_bytes_to_dir(&bytes, temp_dir.path()).unwrap_err();
        assert!(skill_err.contains("20 MiB"), "{skill_err}");

        extract_zip_bytes_to_dir_with_limits(&bytes, temp_dir.path(), PLUGIN_ARCHIVE_LIMITS).unwrap();
        assert_eq!(
            fs::metadata(temp_dir.path().join("big-plugin/dist/core.wasm")).unwrap().len(),
            payload.len() as u64
        );

        let tiny = ZipExtractLimits { max_expanded_bytes: 1024 * 1024, ..PLUGIN_ARCHIVE_LIMITS };
        let expanded_err = extract_zip_bytes_to_dir_with_limits(&bytes, temp_dir.path(), tiny).unwrap_err();
        assert!(expanded_err.contains("Expanded plugin archive"), "{expanded_err}");
    }

    #[test]
    fn test_official_zip_layout_resolves_plugin_root_with_dot_and_legacy_dirs() {
        use std::io::Write;
        // 与 scripts/package-official-plugins.js 一致：zip 顶层只有 `<code>/`
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            zip.add_directory("office-preview-plugin/", opts).unwrap();
            zip.start_file("office-preview-plugin/plugin.json", opts).unwrap();
            zip.write_all(br#"{"code":"office-preview-plugin"}"#).unwrap();
            zip.start_file("office-preview-plugin/dist/viewer/index.html", opts).unwrap();
            zip.write_all(b"<html></html>").unwrap();
            zip.finish().unwrap();
        }
        let temp_dir = tempfile::tempdir().unwrap();
        extract_zip_bytes_to_dir_with_limits(buf.get_ref(), temp_dir.path(), PLUGIN_ARCHIVE_LIMITS).unwrap();
        let repo_root = resolve_plugin_archive_root(temp_dir.path()).unwrap();

        for from in [".", "office-preview-plugin"] {
            let dir = resolve_plugin_recipe_dir(&repo_root, from).unwrap();
            assert!(dir.join("plugin.json").is_file(), "from={from}");
            assert!(dir.join("dist/viewer/index.html").is_file(), "from={from}");
        }
    }

    #[test]
    fn resolve_manifest_reads_permissions_and_bangs() {
        let temp_dir = tempfile::tempdir().unwrap();
        let plugin_dir = temp_dir.path().join("demo-plugin");
        fs::create_dir_all(plugin_dir.join("dist")).unwrap();
        fs::write(plugin_dir.join("dist").join("main.js"), "// plugin").unwrap();
        fs::write(
            plugin_dir.join("plugin.json"),
            r#"
            {
              "id": "demo-plugin",
              "code": "demo-plugin",
              "name": "Demo Plugin",
              "version": "0.1.0",
              "pluginTypes": ["toolType"],
              "runtime": { "type": "js", "entry": "dist/main.js" },
              "permissions": ["bang.register", "markdown.register", "bang.register", "hook.chat.beforeSend"],
              "contributions": {
                "hooks": [
                  {
                    "name": "chat.beforeSend",
                    "kind": "guard",
                    "priority": 50,
                    "timeoutMs": 1500,
                    "failurePolicy": "block"
                  }
                ],
                "bangs": [
                  {
                    "name": "directory",
                    "aliases": ["dir"],
                    "executor": {
                      "type": "builtinTool",
                      "command": "aipp:operation",
                      "toolName": "list_directory",
                      "arguments": {
                        "path": {
                          "source": "firstArg",
                          "required": true
                        }
                      }
                    }
                  }
                ],
                "slots": [
                  {
                    "id": "demo-send-icon",
                    "location": "chat.input.send-button-icon",
                    "title": "Demo Send Icon",
                    "order": 10
                  }
                ]
              }
            }
            "#,
        )
        .unwrap();

        let raw_manifest = fs::read_to_string(plugin_dir.join("plugin.json")).unwrap();
        let parsed_manifest: PluginManifest = serde_json::from_str(&raw_manifest).unwrap();
        assert_eq!(
            normalize_permissions(&parsed_manifest.permissions),
            vec!["bang.register", "markdown.register", "hook.chat.beforesend"]
        );

        let manifest = resolve_plugin_manifest_from_dir(&plugin_dir, "demo-plugin").unwrap();
        assert_eq!(manifest.code, "demo-plugin");
        assert_eq!(
            manifest.permissions,
            vec!["bang.register", "markdown.register", "hook.chat.beforesend"]
        );
        assert_eq!(manifest.runtime.runtime_type, "js");
        assert_eq!(manifest.runtime.entry, "dist/main.js");
        assert_eq!(manifest.contributions.hooks.len(), 1);
        assert_eq!(manifest.contributions.hooks[0].kind, "guard");
        assert_eq!(manifest.contributions.bangs.len(), 1);
        assert_eq!(manifest.contributions.bangs[0].aliases, vec!["dir"]);
        assert_eq!(manifest.contributions.slots.len(), 1);
        assert_eq!(
            manifest.contributions.slots[0].location,
            "chat.input.send-button-icon"
        );
    }

    #[test]
    fn normalize_permissions_dedupes_and_lowers() {
        let permissions = normalize_permissions(&[
            " Bang.Register ".to_string(),
            "markdown.register".to_string(),
            "bang.register".to_string(),
        ]);
        assert_eq!(permissions, vec!["bang.register", "markdown.register"]);
    }

    #[test]
    fn plugin_readonly_query_rejects_mutations() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute("CREATE TABLE demo (id INTEGER PRIMARY KEY, name TEXT)", [])
            .unwrap();
        conn.execute("INSERT INTO demo (name) VALUES ('alpha')", []).unwrap();

        let result = execute_readonly_query(
            &conn,
            "SELECT id, name FROM demo WHERE name = ?",
            vec![JsonValue::String("alpha".to_string())],
            10,
        )
        .unwrap();
        assert_eq!(result.columns, vec!["id", "name"]);
        assert_eq!(result.row_count, 1);
        assert_eq!(result.rows[0][1], JsonValue::String("alpha".to_string()));

        let err = execute_readonly_query(
            &conn,
            "UPDATE demo SET name = 'beta'",
            Vec::new(),
            10,
        )
        .unwrap_err();
        assert!(err.contains("Only SELECT or WITH"));
    }

    #[test]
    fn plugin_storage_execute_and_schema_work_on_private_connection() {
        let conn = Connection::open_in_memory().unwrap();
        execute_storage_statement(
            &conn,
            "CREATE TABLE cache (key TEXT PRIMARY KEY, value TEXT)",
            Vec::new(),
        )
        .unwrap();
        execute_storage_statement(
            &conn,
            "INSERT INTO cache (key, value) VALUES (?, ?)",
            vec![
                JsonValue::String("lastSync".to_string()),
                JsonValue::String("ok".to_string()),
            ],
        )
        .unwrap();

        let result = execute_readonly_query(&conn, "SELECT value FROM cache", Vec::new(), 10)
            .unwrap();
        assert_eq!(result.rows[0][0], JsonValue::String("ok".to_string()));

        let schema = read_database_schema(&conn, "plugin-storage").unwrap();
        assert_eq!(schema.database, "plugin-storage");
        assert_eq!(schema.tables.len(), 1);
        assert_eq!(schema.tables[0].name, "cache");
        assert_eq!(schema.tables[0].columns[0].name, "key");
    }

    #[test]
    fn group_apps_official_manifests_pass_the_installer() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugin");
        let target=tempfile::tempdir().unwrap();
        for code in ["group-relay","group-read-receipts","group-essentials"] {
            let path=source.join(code);
            assert!(probe_plugin_entry(&path).unwrap());
            let manifest=resolve_plugin_manifest_from_dir(&path,code).unwrap();
            assert!(manifest.contributions.group_app.is_some());
            let plan=build_plan_plugin(".",code,&path,target.path()).unwrap();
            assert!(plan.validation.is_installable,"{code}: {:?}",plan.validation.errors);
        }
    }

    #[test]
    fn declarative_avatar_plugin_resolves_and_validates_without_js_entry() {
        let base = std::env::temp_dir().join(format!(
            "aipp_decl_avatar_plugin_{}",
            uuid::Uuid::new_v4()
        ));
        let plugin_dir = base.join("cute-pets");
        fs::create_dir_all(plugin_dir.join("avatars")).unwrap();
        fs::create_dir_all(plugin_dir.join("accessories")).unwrap();
        fs::write(
            plugin_dir.join("plugin.json"),
            serde_json::to_string(&serde_json::json!({
                "id": "cute-pets",
                "code": "cute-pets",
                "name": "萌宠包",
                "version": "1.0.0",
                "pluginTypes": ["avatarType"],
                "runtime": { "type": "declarative" },
                "contributions": {
                    "avatars": ["avatars/cat.json"],
                    "accessories": ["accessories/star.json"]
                }
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            plugin_dir.join("avatars/cat.json"),
            serde_json::to_string(&serde_json::json!({
                "schemaVersion": 1,
                "id": "cat",
                "label": "小猫",
                "parts": [{ "color": "secondary", "path": "M100 100 H400 V400 H100 Z" }],
                "face": { "x": 255, "y": 230, "scale": 1.0 }
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            plugin_dir.join("accessories/star.json"),
            serde_json::to_string(&serde_json::json!({
                "schemaVersion": 1,
                "id": "star",
                "label": "星星发卡",
                "slot": "head",
                "anchor": "clip",
                "previewViewBox": "-40 -40 80 80",
                "layers": [{ "type": "circle", "cx": 0, "cy": 0, "r": 24, "fill": "#FFD666" }]
            }))
            .unwrap(),
        )
        .unwrap();

        assert!(probe_plugin_entry(&plugin_dir).unwrap());
        let manifest = resolve_plugin_manifest_from_dir(&plugin_dir, "cute-pets")
            .expect("declarative manifest should resolve without dist/main.js");
        assert_eq!(manifest.runtime.runtime_type, "declarative");
        assert_eq!(manifest.runtime.entry, "plugin.json");
        assert_eq!(manifest.plugin_type, vec!["avatarType"]);

        let plan = build_plan_plugin(".", "cute-pets", &plugin_dir, &base).unwrap();
        assert!(plan.validation.is_installable, "errors: {:?}", plan.validation.errors);
        assert!(plan.validation.warnings.is_empty());

        let _ = fs::remove_dir_all(&base);
    }
}
