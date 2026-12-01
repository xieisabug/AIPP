use crate::api::ai::config::{calculate_retry_delay, get_retry_attempts_from_config, parse_combined_model_selection};
use crate::api::ai::context_manager::token_estimator::estimate_by_content;
use crate::api::ai::light_model::{LightClient, Reply};
use crate::db::connection::{Connection, OptionalExtension};
use crate::db::llm_db::LLMDatabase;
use crate::db::mcp_db::{MCPDatabase, MCPServer, MCPServerTool};
use crate::db::system_db::{FeatureConfig, SystemDatabase};
use crate::errors::AppError;
use crate::mcp::schema_view::{extract_first_paragraph, format_parameters_for_summary};
use genai::chat::{ChatOptions, StopReason};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use tauri::{Emitter, Manager};
use tokio::time::{sleep, Duration};
use tracing::{debug, info, warn};

static MCP_SUMMARY_RUNNING: AtomicBool = AtomicBool::new(false);

const DEFAULT_MODEL_CONTEXT_TOKENS: usize = 32_000;
const DEFAULT_MODEL_OUTPUT_TOKENS: u32 = 4_096;
const MIN_BATCH_INPUT_TOKENS: usize = 4_000;
const MAX_BATCH_INPUT_TOKENS: usize = 14_000;
const LOCAL_MAX_BATCH_INPUT_TOKENS: usize = 10_000;
const MAX_TOOLS_PER_BATCH: usize = 12;
const MIN_TOOLS_PER_BATCH: usize = 1;
const ESTIMATED_TOKENS_PER_TOOL_SUMMARY: usize = 140;
const MAX_BACKFILL_ROUNDS: usize = 2;

pub fn is_mcp_summary_running() -> bool {
    MCP_SUMMARY_RUNNING.load(Ordering::SeqCst)
}

fn server_summary_lock(server_id: i64) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<StdMutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let map = LOCKS.get_or_init(|| StdMutex::new(HashMap::new()));
    let mut guard = match map.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard
        .entry(server_id)
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

const MCP_COMBINED_SUMMARIZER_SYSTEM_PROMPT: &str = r#"
你是 MCP 工具目录摘要助手。你的摘要将被 AI 助手用来判断"是否需要加载此工具集/工具"。

核心原则：摘要必须让 AI 仅凭阅读就能判断该工具是否适合当前任务。

要求：
1. server_summary：用一到两句话概括该服务器覆盖的领域和核心能力，中文，50-80字。
   - 说明服务器能做什么类别的事（如"文件系统操作""视频与音频生成""数据库管理"等）
   - 列出最具代表性的 2-3 个能力关键词
2. tool_summaries：数组，必须完整覆盖输入中 tools 列表里的每一个工具，一项都不能漏；每项包含 tool_name 与 summary。
   - 每个 summary 用中文描述工具的用途和关键能力，30-70字
   - 必须包含：做什么操作、操作的对象是什么，以及参数中体现的关键能力特征（如时长、首尾帧、参考视频/音频、分辨率、批量、格式等）
3. tool_name 必须与输入里的 tool_name 完全一致，不要修改大小写或拼写
4. 只输出 JSON，不要 Markdown 代码块，不要额外解释。

输出格式：
{
  "server_summary": "...",
  "tool_summaries": [
    {"tool_name":"...","summary":"..."}
  ]
}
"#;

const MCP_TOOLS_ONLY_SYSTEM_PROMPT: &str = r#"
你是 MCP 工具目录摘要助手。你的摘要将被 AI 助手用来判断"是否需要加载此工具"。

核心原则：摘要必须让 AI 仅凭阅读就能判断该工具是否适合当前任务。

要求：
1. tool_summaries：数组，必须完整覆盖输入中 tools 列表里的每一个工具（数量与顺序保持一致，一项都不能漏）；每项包含 tool_name 与 summary。
   - 每个 summary 用中文描述工具的用途和关键能力，30-70字
   - 必须包含：做什么操作、操作的对象是什么，以及参数中体现的关键能力特征（如时长、首尾帧、参考视频/音频、分辨率、批量、格式等）
2. tool_name 必须与输入里的 tool_name 完全一致，不要修改大小写或拼写
3. 只输出 JSON，不要 Markdown 代码块，不要额外解释。

输出格式：
{
  "tool_summaries": [
    {"tool_name":"...","summary":"..."}
  ]
}
"#;

const MCP_SERVER_ONLY_SYSTEM_PROMPT: &str = r#"
你是 MCP 工具目录摘要助手。请根据给出的 MCP 服务器名称、描述和其全部工具的中文摘要，生成该服务器的一段总览摘要。

要求：
1. server_summary：用一到两句话概括该服务器覆盖的领域和核心能力，中文，50-80字。
   - 说明服务器能做什么类别的事
   - 列出最具代表性的 2-4 个核心能力关键词
2. 只输出 JSON，不要 Markdown 代码块，不要额外解释。

输出格式：
{
  "server_summary": "..."
}
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MCPSummaryFailureKind {
    ContextOverflow,
    OutputTruncated,
    ParseError,
    IncompleteTools,
    AuthOrModelError,
    Timeout,
    ProviderError,
}

impl MCPSummaryFailureKind {
    fn label_zh(self) -> &'static str {
        match self {
            Self::ContextOverflow => "上下文或请求体超限",
            Self::OutputTruncated => "输出被截断",
            Self::ParseError => "JSON 解析失败",
            Self::IncompleteTools => "部分工具未返回摘要",
            Self::AuthOrModelError => "模型或鉴权错误",
            Self::Timeout => "请求超时",
            Self::ProviderError => "模型接口报错",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MCPSummaryFailureDetail {
    pub server_id: i64,
    pub server_name: String,
    pub model_code: String,
    pub provider_id: i64,
    pub batch_index: usize,
    pub batch_total: usize,
    pub batch_tool_count: usize,
    pub server_total_tools: usize,
    pub succeeded_tools: usize,
    pub failure_kind: MCPSummaryFailureKind,
    pub estimated_input_tokens: usize,
    pub prompt_tokens: Option<i32>,
    pub completion_tokens: Option<i32>,
    pub reasoning_tokens: Option<i32>,
    pub total_tokens: Option<i32>,
    pub stop_reason: Option<String>,
    #[serde(default)]
    pub missing_tools: Vec<String>,
    pub raw_error: String,
}

impl MCPSummaryFailureDetail {
    pub fn format_summary_line(&self) -> String {
        let mut meta = vec![
            format!("批次 {}/{}", self.batch_index, self.batch_total.max(1)),
            format!("本批 {} 工具", self.batch_tool_count),
            format!("模型 {}", self.model_code),
            format!("估算输入 ~{} tok", self.estimated_input_tokens),
        ];
        if let Some(pt) = self.prompt_tokens {
            let mut usage_part = format!("实际输入 {pt}");
            if let Some(ct) = self.completion_tokens {
                usage_part.push_str(&format!(" / 输出 {ct}"));
                if let Some(rt) = self.reasoning_tokens.filter(|&r| r > 0) {
                    usage_part.push_str(&format!("(思考 {rt})"));
                }
            }
            meta.push(usage_part);
        }
        if let Some(sr) = self.stop_reason.as_deref().filter(|s| !s.is_empty()) {
            meta.push(format!("stop_reason={sr}"));
        }
        let missing_hint = if !self.missing_tools.is_empty() {
            let preview: Vec<&str> = self.missing_tools.iter().take(5).map(String::as_str).collect();
            let more = if self.missing_tools.len() > 5 {
                format!(" 等 {} 个", self.missing_tools.len())
            } else {
                String::new()
            };
            format!("；缺失：{}{}", preview.join(", "), more)
        } else {
            String::new()
        };
        format!(
            "{} [{}]：{}（已保存 {}/{}）{} — {}",
            self.server_name,
            meta.join("，"),
            self.failure_kind.label_zh(),
            self.succeeded_tools,
            self.server_total_tools,
            missing_hint,
            self.raw_error
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MCPSummaryProgressPayload {
    phase: String,
    total: usize,
    completed: usize,
    succeeded: usize,
    failed: usize,
    updated_at: Option<String>,
    #[serde(default)]
    failures: Vec<String>,
    #[serde(default)]
    failure_details: Vec<MCPSummaryFailureDetail>,
    server_name: Option<String>,
    message: Option<String>,
}

pub fn last_progress(app: &tauri::AppHandle) -> Result<Option<MCPSummaryProgressPayload>, String> {
    let db = MCPDatabase::new(app).map_err(|e| e.to_string())?;
    read_progress(&db.conn, is_mcp_summary_running())
}

fn read_progress(conn: &Connection, running: bool) -> Result<Option<MCPSummaryProgressPayload>, String> {
    let raw: Option<String> = conn
        .query_row("SELECT payload FROM mcp_summary_progress WHERE id=1", [], |row| row.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    let mut progress: Option<MCPSummaryProgressPayload> = raw
        .map(|raw| serde_json::from_str(&raw))
        .transpose()
        .map_err(|e| format!("读取 MCP 总结进度失败：{e}"))?;
    if let Some(p) = progress.as_mut() {
        if !matches!(p.phase.as_str(), "completed" | "failed") && !running {
            p.phase = "interrupted".into();
            p.message = Some(format!("上次任务中断，已处理 {}/{}", p.completed, p.total));
        }
    }
    Ok(progress)
}

fn save_progress(conn: &Connection, payload: &MCPSummaryProgressPayload) -> rusqlite::Result<usize> {
    conn.execute(
        "INSERT INTO mcp_summary_progress(id,payload) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET payload=excluded.payload",
        [serde_json::json!(payload).to_string()],
    )
}

fn emit_summary_progress(app_handle: &tauri::AppHandle, mut payload: MCPSummaryProgressPayload) {
    payload.updated_at = Some(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true));
    let saved = MCPDatabase::new(app_handle).and_then(|db| save_progress(&db.conn, &payload));
    if let Err(error) = saved {
        warn!(%error, "Persist MCP summary progress failed");
    }
    let _ = app_handle.emit("mcp-summary-progress", payload);
}

#[derive(Debug, Clone, Copy)]
struct SummaryBudget {
    max_batch_input_tokens: usize,
    max_tools_per_batch: usize,
    max_output_tokens: u32,
}

fn resolve_summary_budget(
    app_handle: &tauri::AppHandle,
    api_type: &str,
    model_code: &str,
    is_local: bool,
) -> SummaryBudget {
    let (context_tokens, output_tokens) = SystemDatabase::new(app_handle)
        .ok()
        .map(|sys_db| {
            let ctx = crate::onboarding::preset::selected_budget(&sys_db, api_type, model_code)
                .map(|b| (b.context as usize).saturating_mul(2))
                .unwrap_or(DEFAULT_MODEL_CONTEXT_TOKENS);
            let out = crate::onboarding::preset::assistant_output_limit(&sys_db, api_type, model_code)
                .unwrap_or(DEFAULT_MODEL_OUTPUT_TOKENS);
            (ctx, out)
        })
        .unwrap_or((DEFAULT_MODEL_CONTEXT_TOKENS, DEFAULT_MODEL_OUTPUT_TOKENS));

    let input_cap = if is_local {
        LOCAL_MAX_BATCH_INPUT_TOKENS
    } else {
        MAX_BATCH_INPUT_TOKENS
    };
    let max_batch_input_tokens = (context_tokens / 2).clamp(MIN_BATCH_INPUT_TOKENS, input_cap);
    let effective_output = output_tokens.clamp(2_048, 16_384);
    let output_based_tools = ((effective_output as usize) * 6 / 10) / ESTIMATED_TOKENS_PER_TOOL_SUMMARY;
    let max_tools_per_batch = output_based_tools.clamp(MIN_TOOLS_PER_BATCH, MAX_TOOLS_PER_BATCH);

    SummaryBudget {
        max_batch_input_tokens,
        max_tools_per_batch,
        max_output_tokens: effective_output,
    }
}

fn build_tool_prompt_entry(tool: &MCPServerTool, ultra_compact: bool) -> serde_json::Value {
    let raw_desc = tool.tool_description.as_deref().unwrap_or("");
    let description = if ultra_compact {
        let lead = extract_first_paragraph(raw_desc);
        if lead.is_empty() {
            raw_desc.to_string()
        } else {
            lead
        }
    } else {
        raw_desc.to_string()
    };
    let params = format_parameters_for_summary(tool.parameters.as_deref().unwrap_or("{}"), ultra_compact);
    serde_json::json!({
        "tool_name": tool.tool_name,
        "description": description,
        "parameters": params,
    })
}

fn build_tools_user_prompt(
    server: &MCPServer,
    tools: &[MCPServerTool],
    include_server_summary: bool,
    ultra_compact: bool,
) -> String {
    let tool_entries: Vec<serde_json::Value> = tools
        .iter()
        .map(|tool| build_tool_prompt_entry(tool, ultra_compact))
        .collect();
    let expected_names: Vec<&str> = tools.iter().map(|t| t.tool_name.as_str()).collect();

    if include_server_summary {
        serde_json::json!({
            "server_name": server.name,
            "server_description": server.description,
            "expected_tool_count": tools.len(),
            "expected_tool_names": expected_names,
            "tools": tool_entries
        })
        .to_string()
    } else {
        serde_json::json!({
            "server_name": server.name,
            "expected_tool_count": tools.len(),
            "expected_tool_names": expected_names,
            "tools": tool_entries
        })
        .to_string()
    }
}

fn build_server_only_user_prompt(server: &MCPServer, tool_summaries: &[(String, String)]) -> String {
    let tools: Vec<serde_json::Value> = tool_summaries
        .iter()
        .map(|(name, summary)| serde_json::json!({ "tool_name": name, "summary": summary }))
        .collect();
    serde_json::json!({
        "server_name": server.name,
        "server_description": server.description,
        "tool_count": tools.len(),
        "tool_summaries": tools,
    })
    .to_string()
}

/// Partition tools into batches respecting both input token budget and per-batch tool count limit.
/// Zero character truncation: every tool keeps its full lossless prompt entry.
fn partition_tool_batches(
    tools: &[MCPServerTool],
    budget: SummaryBudget,
    system_prompt_tokens: usize,
) -> Vec<Vec<MCPServerTool>> {
    if tools.is_empty() {
        return Vec::new();
    }
    let overhead_tokens = system_prompt_tokens + 200;
    let available_tokens = budget.max_batch_input_tokens.saturating_sub(overhead_tokens).max(1_500);
    let max_count = budget.max_tools_per_batch.max(1);

    let mut batches: Vec<Vec<MCPServerTool>> = Vec::new();
    let mut current: Vec<MCPServerTool> = Vec::new();
    let mut current_tokens = 0usize;

    for tool in tools {
        let entry_str = build_tool_prompt_entry(tool, false).to_string();
        let entry_tokens = estimate_by_content(&entry_str) + 16;

        let would_exceed_count = current.len() >= max_count;
        let would_exceed_tokens = !current.is_empty() && (current_tokens + entry_tokens > available_tokens);

        if would_exceed_count || would_exceed_tokens {
            batches.push(std::mem::take(&mut current));
            current_tokens = 0;
        }
        current.push(tool.clone());
        current_tokens += entry_tokens;
    }
    if !current.is_empty() {
        batches.push(current);
    }
    batches
}

fn strip_think_blocks(raw: &str) -> String {
    let mut out = raw.to_string();
    while let Some(start) = out.find("<think>") {
        if let Some(end_rel) = out[start..].find("</think>") {
            let end = start + end_rel + "</think>".len();
            out.replace_range(start..end, "");
        } else {
            // Unclosed think block — keep tail after tag only if nothing precedes it.
            break;
        }
    }
    out
}

fn strip_code_fences(raw: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.starts_with("```") {
        return trimmed.to_string();
    }
    let mut lines: Vec<&str> = trimmed.lines().collect();
    if !lines.is_empty() {
        lines.remove(0);
    }
    if lines.last().is_some_and(|line| line.trim().starts_with("```")) {
        lines.pop();
    }
    lines.join("\n")
}

fn extract_json_payload(raw: &str) -> Option<String> {
    let cleaned = strip_think_blocks(raw);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_fence = strip_code_fences(trimmed);
    if serde_json::from_str::<serde_json::Value>(&without_fence).is_ok() {
        return Some(without_fence);
    }

    // Try scanning balanced top-level summary `{ ... }` objects so stray braces in prose don't break parsing,
    // while ignoring inner array elements when the outer object itself was truncated.
    let bytes = without_fence.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            let mut stream =
                serde_json::Deserializer::from_str(&without_fence[i..]).into_iter::<serde_json::Value>();
            if let Some(Ok(val)) = stream.next() {
                let consumed = stream.byte_offset();
                let is_summary_root = val.as_object().is_some_and(|obj| {
                    obj.contains_key("tool_summaries")
                        || obj.contains_key("tools")
                        || obj.contains_key("server_summary")
                });
                if is_summary_root && consumed > 0 {
                    return Some(without_fence[i..i + consumed].to_string());
                }
            }
        }
        i += 1;
    }

    let start = without_fence.find('{')?;
    let end = without_fence.rfind('}')?;
    if end < start {
        return None;
    }
    Some(without_fence[start..=end].to_string())
}

/// 归一化工具名：转小写、去除非字母数字字符
fn normalize_tool_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[derive(Debug, Default)]
struct ParsedSummaryMap {
    server_summary: Option<String>,
    /// Exact lowercase tool_name -> summary
    exact: HashMap<String, String>,
    /// Normalized tool_name -> Some(summary) if unambiguous, None if collided
    normalized: HashMap<String, Option<String>>,
}

impl ParsedSummaryMap {
    fn insert_tool(&mut self, tool_name: &str, summary: String) {
        let lower = tool_name.trim().to_lowercase();
        let norm = normalize_tool_name(tool_name);
        if lower.is_empty() || summary.is_empty() {
            return;
        }
        self.exact.insert(lower, summary.clone());
        if !norm.is_empty() {
            match self.normalized.get(&norm) {
                None => {
                    self.normalized.insert(norm, Some(summary));
                }
                Some(Some(existing)) if existing == &summary => {}
                Some(_) => {
                    // Two distinct tools normalized to the same key -> mark ambiguous so we never misassign.
                    self.normalized.insert(norm, None);
                }
            }
        }
    }

    fn get(&self, tool_name: &str) -> Option<&str> {
        let lower = tool_name.to_lowercase();
        if let Some(s) = self.exact.get(&lower) {
            return Some(s.as_str());
        }
        let norm = normalize_tool_name(tool_name);
        self.normalized.get(&norm).and_then(|opt| opt.as_deref())
    }

    fn is_empty(&self) -> bool {
        self.server_summary.is_none() && self.exact.is_empty()
    }
}

fn parse_summary_response(raw: &str) -> Option<ParsedSummaryMap> {
    let payload = extract_json_payload(raw)?;
    let value = serde_json::from_str::<serde_json::Value>(&payload).ok()?;

    let mut parsed = ParsedSummaryMap::default();
    parsed.server_summary = value
        .get("server_summary")
        .and_then(|v| v.as_str())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());

    if let Some(items) = value
        .get("tool_summaries")
        .or_else(|| value.get("tools"))
        .and_then(|v| v.as_array())
    {
        for item in items {
            let tool_name = item
                .get("tool_name")
                .or_else(|| item.get("name"))
                .and_then(|v| v.as_str())
                .map(|v| v.trim());
            let summary = item
                .get("summary")
                .and_then(|v| v.as_str())
                .map(|v| v.trim().to_string());
            if let (Some(tool_name), Some(summary)) = (tool_name, summary) {
                if !tool_name.is_empty() && !summary.is_empty() {
                    parsed.insert_tool(tool_name, summary);
                }
            }
        }
    }

    Some(parsed)
}

/// Salvage any completely closed `{"tool_name": ..., "summary": ...}` objects from a truncated
/// or partially malformed JSON response so valid summaries are persisted before splitting.
fn salvage_partial_tool_summaries(raw: &str) -> ParsedSummaryMap {
    let cleaned = strip_code_fences(&strip_think_blocks(raw));
    let mut parsed = ParsedSummaryMap::default();
    let bytes = cleaned.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'{' {
            let mut stream =
                serde_json::Deserializer::from_str(&cleaned[i..]).into_iter::<serde_json::Value>();
            if let Some(Ok(val)) = stream.next() {
                let consumed = stream.byte_offset();
                if let Some(obj) = val.as_object() {
                    if let Some(ss) = obj
                        .get("server_summary")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                    {
                        parsed.server_summary = Some(ss);
                    }
                    let tool_name = obj
                        .get("tool_name")
                        .or_else(|| obj.get("name"))
                        .and_then(|v| v.as_str())
                        .map(str::trim);
                    let summary = obj
                        .get("summary")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string());
                    if let (Some(tn), Some(sm)) = (tool_name, summary) {
                        if !tn.is_empty() && !sm.is_empty() {
                            parsed.insert_tool(tn, sm);
                        }
                    }
                    // Also handle if this object itself contained a complete tool_summaries array
                    if let Some(items) = obj
                        .get("tool_summaries")
                        .or_else(|| obj.get("tools"))
                        .and_then(|v| v.as_array())
                    {
                        for item in items {
                            let tn = item
                                .get("tool_name")
                                .or_else(|| item.get("name"))
                                .and_then(|v| v.as_str())
                                .map(str::trim);
                            let sm = item
                                .get("summary")
                                .and_then(|v| v.as_str())
                                .map(|s| s.trim().to_string());
                            if let (Some(tn), Some(sm)) = (tn, sm) {
                                if !tn.is_empty() && !sm.is_empty() {
                                    parsed.insert_tool(tn, sm);
                                }
                            }
                        }
                    }
                }
                if consumed > 0 {
                    i += consumed;
                    continue;
                }
            }
        }
        i += 1;
    }
    parsed
}

fn is_truncated_stop_reason(reason: Option<&StopReason>) -> bool {
    let Some(reason) = reason else {
        return false;
    };
    if matches!(reason, StopReason::Completed(_) | StopReason::StopSequence(_)) {
        return false;
    }
    let raw = reason.raw().to_ascii_lowercase();
    raw.contains("length") || raw.contains("max_token") || raw.contains("token_limit")
}

fn stop_reason_text(reason: Option<&StopReason>) -> Option<String> {
    reason.map(|r| r.raw().to_string())
}

fn classify_provider_error(err: &str) -> MCPSummaryFailureKind {
    let lower = err.to_ascii_lowercase();
    if lower.contains("413")
        || lower.contains("context_length")
        || lower.contains("context length")
        || lower.contains("maximum context")
        || lower.contains("too many tokens")
        || lower.contains("prompt is too long")
        || lower.contains("input is too long")
        || lower.contains("exceeds the context")
        || lower.contains("request too large")
        || lower.contains("payload too large")
        || lower.contains("token limit")
    {
        return MCPSummaryFailureKind::ContextOverflow;
    }
    if lower.contains("401")
        || lower.contains("403")
        || lower.contains("invalid api key")
        || lower.contains("invalid_api_key")
        || lower.contains("authentication")
        || lower.contains("unauthorized")
        || lower.contains("model_not_found")
        || lower.contains("model not found")
        || lower.contains("does not exist")
        || lower.contains("insufficient_quota")
        || lower.contains("insufficient balance")
        || lower.contains("account_deactivated")
    {
        return MCPSummaryFailureKind::AuthOrModelError;
    }
    if lower.contains("timed out") || lower.contains("timeout") || lower.contains("超过") {
        return MCPSummaryFailureKind::Timeout;
    }
    MCPSummaryFailureKind::ProviderError
}

/// Resolve the configured MCP summary model (explicit `experimental.mcp_summarizer_model_id`
/// or fallback `conversation_summary.default_light_model`).
/// Decoupled from the legacy global `dynamic_mcp_loading_enabled` switch because Agent assistants,
/// Butler, Proactive runs, and connected apps all use MCP summaries independently.
pub(crate) fn configured_summary_model(
    config_map: &HashMap<String, HashMap<String, FeatureConfig>>,
) -> Option<(String, i64)> {
    let raw = config_map
        .get("experimental")
        .and_then(|exp| exp.get("mcp_summarizer_model_id"))
        .map(|c| c.value.trim().to_string())
        .unwrap_or_default();
    if raw.is_empty() {
        return crate::api::ai::config::resolve_default_light_model(config_map);
    }

    parse_combined_model_selection(&raw)
}

async fn get_feature_config_map(
    app_handle: &tauri::AppHandle,
) -> Result<HashMap<String, HashMap<String, FeatureConfig>>, AppError> {
    let feature_state = app_handle
        .try_state::<crate::FeatureConfigState>()
        .ok_or_else(|| AppError::UnknownError("无法获取功能配置状态".to_string()))?;
    let config_map = feature_state.config_feature_map.lock().await.clone();
    Ok(config_map)
}

#[tauri::command]
pub async fn summarize_all_mcp_catalogs(app_handle: tauri::AppHandle) -> Result<(), String> {
    if MCP_SUMMARY_RUNNING.swap(true, Ordering::SeqCst) {
        return Err("MCP 总结任务正在进行中，请稍后重试".to_string());
    }
    run_claimed_summary(app_handle, None).await
}

async fn run_claimed_summary(app_handle: tauri::AppHandle, model: Option<(String, i64)>) -> Result<(), String> {
    struct ResetRunning;
    impl Drop for ResetRunning {
        fn drop(&mut self) {
            MCP_SUMMARY_RUNNING.store(false, Ordering::SeqCst);
        }
    }
    let _reset = ResetRunning;

    let result = run_batch(&app_handle, model).await;
    if let Err(error) = &result {
        emit_summary_progress(
            &app_handle,
            MCPSummaryProgressPayload {
                phase: "failed".into(),
                total: 0,
                completed: 0,
                succeeded: 0,
                failed: 0,
                server_name: None,
                message: Some(error.clone()),
                failures: vec![],
                failure_details: vec![],
                updated_at: None,
            },
        );
    }
    result
}

async fn run_batch(app_handle: &tauri::AppHandle, model: Option<(String, i64)>) -> Result<(), String> {
    let servers = {
        let db = MCPDatabase::new(app_handle).map_err(|e| e.to_string())?;
        db.rebuild_dynamic_mcp_catalog().map_err(|e| e.to_string())?;
        db.enabled_summary_servers().map_err(|e| e.to_string())?
    };
    let model = if model.is_none() && !servers.is_empty() {
        let config = get_feature_config_map(app_handle).await.map_err(|e| e.to_string())?;
        Some(configured_summary_model(&config).ok_or("请先配置默认轻量模型或 MCP 摘要模型")?)
    } else {
        model
    };
    let mut failures = Vec::new();
    let mut failure_details = Vec::new();
    let total = servers.len();
    let mut completed = 0usize;
    let mut succeeded = 0usize;
    let mut failed = 0usize;

    emit_summary_progress(
        app_handle,
        MCPSummaryProgressPayload {
            phase: "started".to_string(),
            total,
            completed,
            succeeded,
            failed,
            updated_at: None,
            failures: failures.clone(),
            failure_details: failure_details.clone(),
            server_name: None,
            message: Some("开始总结 MCP 目录".to_string()),
        },
    );

    let mut aborted_auth_error: Option<String> = None;

    for server in servers {
        if let Some(auth_err) = &aborted_auth_error {
            completed += 1;
            failed += 1;
            failures.push(format!("{}：已跳过（前序服务发生模型/鉴权错误：{auth_err}）", server.name));
            continue;
        }

        emit_summary_progress(
            app_handle,
            MCPSummaryProgressPayload {
                phase: "processing".to_string(),
                total,
                completed,
                succeeded,
                failed,
                updated_at: None,
                failures: failures.clone(),
                failure_details: failure_details.clone(),
                server_name: Some(server.name.clone()),
                message: Some("正在总结".to_string()),
            },
        );

        let result = generate_mcp_catalog_summary_inner(app_handle, server.id, false, model.as_ref()).await;
        completed += 1;
        match result {
            Ok(outcome) => {
                succeeded += 1;
                let msg = if outcome.total_tools == 0 {
                    "无需更新".to_string()
                } else {
                    format!("总结完成（{} 个工具，{} 批）", outcome.updated_tools, outcome.batches_run)
                };
                emit_summary_progress(
                    app_handle,
                    MCPSummaryProgressPayload {
                        phase: "progress".to_string(),
                        total,
                        completed,
                        succeeded,
                        failed,
                        updated_at: None,
                        failures: failures.clone(),
                        failure_details: failure_details.clone(),
                        server_name: Some(server.name.clone()),
                        message: Some(msg),
                    },
                );
            }
            Err(ServerSummaryError::Diagnostic(detail)) => {
                failed += 1;
                let line = detail.format_summary_line();
                if detail.failure_kind == MCPSummaryFailureKind::AuthOrModelError {
                    aborted_auth_error = Some(detail.raw_error.clone());
                }
                warn!(
                    server_id = detail.server_id,
                    server_name = %detail.server_name,
                    model = %detail.model_code,
                    failure_kind = ?detail.failure_kind,
                    batch_index = detail.batch_index,
                    batch_total = detail.batch_total,
                    batch_tool_count = detail.batch_tool_count,
                    estimated_input_tokens = detail.estimated_input_tokens,
                    prompt_tokens = ?detail.prompt_tokens,
                    completion_tokens = ?detail.completion_tokens,
                    reasoning_tokens = ?detail.reasoning_tokens,
                    stop_reason = ?detail.stop_reason,
                    error = %detail.raw_error,
                    "MCP summary failed with diagnostics"
                );
                failures.push(line.clone());
                failure_details.push(detail);
                emit_summary_progress(
                    app_handle,
                    MCPSummaryProgressPayload {
                        phase: "progress".to_string(),
                        total,
                        completed,
                        succeeded,
                        failed,
                        updated_at: None,
                        failures: failures.clone(),
                        failure_details: failure_details.clone(),
                        server_name: Some(server.name.clone()),
                        message: Some(format!("总结失败: {line}")),
                    },
                );
            }
            Err(ServerSummaryError::Fatal(err)) => {
                failed += 1;
                let line = format!("{}：{}", server.name, err);
                failures.push(line.clone());
                warn!(server_id = server.id, server_name = %server.name, error = %err, "MCP summary failed");
                emit_summary_progress(
                    app_handle,
                    MCPSummaryProgressPayload {
                        phase: "progress".to_string(),
                        total,
                        completed,
                        succeeded,
                        failed,
                        updated_at: None,
                        failures: failures.clone(),
                        failure_details: failure_details.clone(),
                        server_name: Some(server.name.clone()),
                        message: Some(format!("总结失败: {err}")),
                    },
                );
            }
        }
    }

    emit_summary_progress(
        app_handle,
        MCPSummaryProgressPayload {
            phase: "completed".to_string(),
            total,
            completed,
            succeeded,
            failed,
            updated_at: None,
            failures,
            failure_details,
            server_name: None,
            message: Some("MCP 总结任务完成".to_string()),
        },
    );

    Ok(())
}

pub async fn start_mcp_summary_generation(app_handle: tauri::AppHandle, model: Option<String>) -> Result<bool, String> {
    let model = model.as_deref().map(|value| {
        parse_combined_model_selection(value).ok_or("请选择有效的 MCP 摘要模型")
    }).transpose()?;
    if MCP_SUMMARY_RUNNING.swap(true, Ordering::SeqCst) {
        return Ok(false);
    }
    tauri::async_runtime::spawn(async move {
        if let Err(err) = run_claimed_summary(app_handle, model).await {
            warn!(error = %err, "MCP summary background task failed");
        }
    });

    Ok(true)
}

pub fn trigger_mcp_catalog_summary_generation(app_handle: tauri::AppHandle, server_id: i64) {
    tauri::async_runtime::spawn(async move {
        if let Err(err) = generate_mcp_catalog_summary_inner(&app_handle, server_id, true, None).await {
            warn!(server_id, error = %err, "MCP summary generation failed");
        }
    });
}

pub fn trigger_pending_app_summaries(app: &tauri::AppHandle) {
    match MCPDatabase::new(app).and_then(|db| db.pending_app_summary_server_ids()) {
        Ok(ids) => {
            for id in ids {
                trigger_mcp_catalog_summary_generation(app.clone(), id);
            }
        }
        Err(error) => warn!(%error, "Could not schedule missing app tool summaries"),
    }
}

pub fn trigger_pending_mcp_catalog_summary_generation(app_handle: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        if let Err(err) = summarize_pending_mcp_catalogs(&app_handle).await {
            warn!(error = %err, "Pending MCP summary check failed on startup");
        }
    });
}

async fn summarize_pending_mcp_catalogs(app_handle: &tauri::AppHandle) -> Result<(), AppError> {
    let config_map = get_feature_config_map(app_handle).await?;
    if configured_summary_model(&config_map).is_none() {
        debug!("MCP summarizer model not configured, skip startup summary check");
        return Ok(());
    }

    let pending = {
        let db = MCPDatabase::new(app_handle)?;
        let _ = db.rebuild_dynamic_mcp_catalog();

        let eligible_servers: HashSet<i64> = db
            .enabled_summary_servers()?
            .into_iter()
            .map(|server| server.id)
            .collect();

        if eligible_servers.is_empty() {
            return Ok(());
        }

        let mut pending_server_ids = db.pending_app_summary_server_ids()?;
        for server in db.list_server_capability_catalog()? {
            if server.summary_generated_at.is_none() && eligible_servers.contains(&server.server_id) {
                pending_server_ids.insert(server.server_id);
            }
        }
        for tool in db.list_tool_catalog(None)? {
            if !tool.has_generated_summary()
                && tool.server_enabled
                && tool.tool_enabled
                && eligible_servers.contains(&tool.server_id)
            {
                pending_server_ids.insert(tool.server_id);
            }
        }

        if pending_server_ids.is_empty() {
            debug!("No pending MCP catalog summaries on startup");
            return Ok(());
        }

        let mut pending = pending_server_ids.into_iter().collect::<Vec<_>>();
        pending.sort_unstable();
        pending
    };
    info!(count = pending.len(), "Found pending MCP catalog summaries on startup");
    for server_id in pending {
        if let Err(err) = generate_mcp_catalog_summary_inner(app_handle, server_id, true, None).await {
            warn!(server_id, error = %err, "Startup MCP summary generation failed");
        }
    }

    Ok(())
}

struct ServerSummaryOutcome {
    updated_tools: usize,
    total_tools: usize,
    batches_run: usize,
}

enum ServerSummaryError {
    Diagnostic(MCPSummaryFailureDetail),
    Fatal(AppError),
}

impl std::fmt::Display for ServerSummaryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Diagnostic(d) => f.write_str(&d.format_summary_line()),
            Self::Fatal(e) => write!(f, "{e}"),
        }
    }
}

impl From<AppError> for ServerSummaryError {
    fn from(value: AppError) -> Self {
        Self::Fatal(value)
    }
}

impl From<crate::db::connection::DbError> for ServerSummaryError {
    fn from(value: crate::db::connection::DbError) -> Self {
        Self::Fatal(AppError::from(value))
    }
}

struct BatchContext<'a> {
    app_handle: &'a tauri::AppHandle,
    client: &'a LightClient,
    server: &'a MCPServer,
    managed: bool,
    pending_app_hashes: &'a HashMap<i64, String>,
    model_code: &'a str,
    provider_id: i64,
    max_retry_attempts: u32,
    budget: SummaryBudget,
    server_total_tools: usize,
    succeeded_tools: usize,
    batches_run: usize,
    generated_server_summary: Option<String>,
}

struct CallTelemetry {
    estimated_input_tokens: usize,
    prompt_tokens: Option<i32>,
    completion_tokens: Option<i32>,
    reasoning_tokens: Option<i32>,
    total_tokens: Option<i32>,
    stop_reason: Option<String>,
}

impl CallTelemetry {
    fn from_reply(estimated_input_tokens: usize, reply: &Reply) -> Self {
        Self {
            estimated_input_tokens,
            prompt_tokens: reply.usage.prompt_tokens,
            completion_tokens: reply.usage.completion_tokens,
            reasoning_tokens: reply
                .usage
                .completion_tokens_details
                .as_ref()
                .and_then(|d| d.reasoning_tokens),
            total_tokens: reply.usage.total_tokens,
            stop_reason: stop_reason_text(reply.stop_reason.as_ref()),
        }
    }

    fn from_error(estimated_input_tokens: usize) -> Self {
        Self {
            estimated_input_tokens,
            prompt_tokens: None,
            completion_tokens: None,
            reasoning_tokens: None,
            total_tokens: None,
            stop_reason: None,
        }
    }
}

impl<'a> BatchContext<'a> {
    fn build_diagnostic(
        &self,
        batch_index: usize,
        batch_total: usize,
        batch_tool_count: usize,
        failure_kind: MCPSummaryFailureKind,
        telemetry: CallTelemetry,
        missing_tools: Vec<String>,
        raw_error: String,
    ) -> MCPSummaryFailureDetail {
        MCPSummaryFailureDetail {
            server_id: self.server.id,
            server_name: self.server.name.clone(),
            model_code: self.model_code.to_string(),
            provider_id: self.provider_id,
            batch_index,
            batch_total,
            batch_tool_count,
            server_total_tools: self.server_total_tools,
            succeeded_tools: self.succeeded_tools,
            failure_kind,
            estimated_input_tokens: telemetry.estimated_input_tokens,
            prompt_tokens: telemetry.prompt_tokens,
            completion_tokens: telemetry.completion_tokens,
            reasoning_tokens: telemetry.reasoning_tokens,
            total_tokens: telemetry.total_tokens,
            stop_reason: telemetry.stop_reason,
            missing_tools,
            raw_error,
        }
    }

    fn persist_matched_tools(
        &mut self,
        tools: &[MCPServerTool],
        parsed: &ParsedSummaryMap,
    ) -> Result<Vec<MCPServerTool>, ServerSummaryError> {
        let mcp_db = MCPDatabase::new(self.app_handle)?;
        if !self.managed && self.generated_server_summary.is_none() {
            if let Some(ss) = parsed.server_summary.clone() {
                mcp_db.update_server_catalog_summary(self.server.id, &ss)?;
                self.generated_server_summary = Some(ss);
            }
        }

        let mut remaining = Vec::new();
        for tool in tools {
            if let Some(summary) = parsed.get(&tool.tool_name) {
                if let Some(hash) = self.pending_app_hashes.get(&tool.id) {
                    let rows = mcp_db.save_missing_app_tool_summary(tool.id, hash, summary)?;
                    if rows > 0 {
                        self.succeeded_tools += 1;
                    } else {
                        debug!(
                            server_id = self.server.id,
                            tool_id = tool.id,
                            tool_name = %tool.tool_name,
                            "Skipped late managed app summary due to schema or helper update"
                        );
                        self.succeeded_tools += 1;
                    }
                } else {
                    mcp_db.update_tool_catalog_summary(tool.id, summary)?;
                    self.succeeded_tools += 1;
                }
            } else {
                remaining.push(tool.clone());
            }
        }
        Ok(remaining)
    }

    async fn call_llm(
        &self,
        system_prompt: &str,
        user_prompt: &str,
        max_tokens: u32,
    ) -> Result<(Reply, usize), (MCPSummaryFailureKind, String, usize)> {
        let estimated_input = estimate_by_content(system_prompt) + estimate_by_content(user_prompt);
        let message_list: Vec<(String, String, Vec<crate::db::conversation_db::MessageAttachment>)> = vec![
            ("system".to_string(), system_prompt.to_string(), Vec::new()),
            ("user".to_string(), user_prompt.to_string(), Vec::new()),
        ];
        let chat_request = crate::api::ai::conversation::build_chat_request_from_messages(
            &message_list,
            crate::api::ai::conversation::ToolCallStrategy::NonNative,
            None,
        )
        .chat_request;

        let options = ChatOptions::default()
            .with_capture_usage(true)
            .with_max_tokens(max_tokens.min(self.budget.max_output_tokens));

        let mut attempts = 0u32;
        loop {
            match self
                .client
                .complete_with_options(chat_request.clone(), Some(&options))
                .await
            {
                Ok(reply) => return Ok((reply, estimated_input)),
                Err(e) => {
                    let kind = classify_provider_error(&e);
                    // Never blindly retry context overflow or auth/model errors!
                    if matches!(
                        kind,
                        MCPSummaryFailureKind::ContextOverflow | MCPSummaryFailureKind::AuthOrModelError
                    ) {
                        return Err((kind, e, estimated_input));
                    }
                    attempts += 1;
                    if attempts >= self.max_retry_attempts {
                        return Err((kind, e, estimated_input));
                    }
                    sleep(Duration::from_millis(calculate_retry_delay(attempts))).await;
                }
            }
        }
    }

    async fn process_tool_batch(
        &mut self,
        tools: Vec<MCPServerTool>,
        include_server_summary: bool,
        batch_index: usize,
        batch_total: usize,
        ultra_compact: bool,
    ) -> Result<(), ServerSummaryError> {
        let mut queue: Vec<(Vec<MCPServerTool>, bool, usize, bool)> =
            vec![(tools, include_server_summary, 0, ultra_compact)];

        while let Some((batch, want_server_summary, backfill_round, use_ultra_compact)) = queue.pop() {
            if batch.is_empty() {
                continue;
            }
            self.batches_run += 1;
            let system_prompt = if want_server_summary {
                MCP_COMBINED_SUMMARIZER_SYSTEM_PROMPT
            } else {
                MCP_TOOLS_ONLY_SYSTEM_PROMPT
            };
            let user_prompt =
                build_tools_user_prompt(self.server, &batch, want_server_summary, use_ultra_compact);
            let max_tokens = ((batch.len() as u32) * 220 + 768)
                .clamp(2_048, self.budget.max_output_tokens);

            match self.call_llm(system_prompt, &user_prompt, max_tokens).await {
                Err((MCPSummaryFailureKind::ContextOverflow, err_msg, est_in)) => {
                    if batch.len() > 1 {
                        let mid = batch.len() / 2;
                        let right = batch[mid..].to_vec();
                        let left = batch[..mid].to_vec();
                        info!(
                            server_id = self.server.id,
                            batch_len = batch.len(),
                            estimated_input_tokens = est_in,
                            "Context overflow during MCP summary, splitting batch in half"
                        );
                        queue.push((right, false, 0, use_ultra_compact));
                        queue.push((left, false, 0, use_ultra_compact));
                        continue;
                    }
                    if !use_ultra_compact {
                        info!(
                            server_id = self.server.id,
                            tool_name = %batch[0].tool_name,
                            "Single tool context overflow, retrying with ultra-compact signature"
                        );
                        queue.push((batch, false, 0, true));
                        continue;
                    }
                    return Err(ServerSummaryError::Diagnostic(self.build_diagnostic(
                        batch_index,
                        batch_total,
                        batch.len(),
                        MCPSummaryFailureKind::ContextOverflow,
                        CallTelemetry::from_error(est_in),
                        batch.iter().map(|t| t.tool_name.clone()).collect(),
                        err_msg,
                    )));
                }
                Err((kind, err_msg, est_in)) => {
                    return Err(ServerSummaryError::Diagnostic(self.build_diagnostic(
                        batch_index,
                        batch_total,
                        batch.len(),
                        kind,
                        CallTelemetry::from_error(est_in),
                        batch.iter().map(|t| t.tool_name.clone()).collect(),
                        err_msg,
                    )));
                }
                Ok((reply, est_in)) => {
                    let telemetry = CallTelemetry::from_reply(est_in, &reply);
                    let truncated = is_truncated_stop_reason(reply.stop_reason.as_ref());

                    if let Some(parsed) = parse_summary_response(&reply.text) {
                        let remaining = self.persist_matched_tools(&batch, &parsed)?;
                        if remaining.is_empty() {
                            continue;
                        }
                        if truncated && remaining.len() > 1 {
                            let mid = remaining.len() / 2;
                            queue.push((remaining[mid..].to_vec(), false, 0, use_ultra_compact));
                            queue.push((remaining[..mid].to_vec(), false, 0, use_ultra_compact));
                            continue;
                        }
                        if backfill_round < MAX_BACKFILL_ROUNDS {
                            let made_progress = remaining.len() < batch.len();
                            if !made_progress && remaining.len() > 1 {
                                let mid = remaining.len() / 2;
                                queue.push((
                                    remaining[mid..].to_vec(),
                                    false,
                                    backfill_round + 1,
                                    use_ultra_compact,
                                ));
                                queue.push((
                                    remaining[..mid].to_vec(),
                                    false,
                                    backfill_round + 1,
                                    use_ultra_compact,
                                ));
                            } else {
                                queue.push((
                                    remaining,
                                    false,
                                    backfill_round + 1,
                                    use_ultra_compact,
                                ));
                            }
                            continue;
                        }
                        let kind = if truncated {
                            MCPSummaryFailureKind::OutputTruncated
                        } else {
                            MCPSummaryFailureKind::IncompleteTools
                        };
                        let missing_names: Vec<String> =
                            remaining.iter().map(|t| t.tool_name.clone()).collect();
                        return Err(ServerSummaryError::Diagnostic(self.build_diagnostic(
                            batch_index,
                            batch_total,
                            batch.len(),
                            kind,
                            telemetry,
                            missing_names,
                            format!(
                                "本批期望 {} 个工具，补齐后仍缺失 {} 个",
                                batch.len(),
                                remaining.len()
                            ),
                        )));
                    }

                    // Full JSON parse failed — salvage any complete entries before deciding whether to split.
                    let salvaged = salvage_partial_tool_summaries(&reply.text);
                    let remaining = if !salvaged.is_empty() {
                        self.persist_matched_tools(&batch, &salvaged)?
                    } else {
                        batch.clone()
                    };
                    if remaining.is_empty() {
                        continue;
                    }

                    if remaining.len() > 1 {
                        let mid = remaining.len() / 2;
                        info!(
                            server_id = self.server.id,
                            remaining = remaining.len(),
                            truncated,
                            "MCP summary parse failed/truncated; salvaged partial results and splitting remaining batch"
                        );
                        queue.push((remaining[mid..].to_vec(), false, 0, use_ultra_compact));
                        queue.push((remaining[..mid].to_vec(), false, 0, use_ultra_compact));
                        continue;
                    }

                    // Single tool failed to parse: retry once before failing.
                    if backfill_round == 0 {
                        queue.push((remaining, false, 1, use_ultra_compact));
                        continue;
                    }

                    let kind = if truncated {
                        MCPSummaryFailureKind::OutputTruncated
                    } else {
                        MCPSummaryFailureKind::ParseError
                    };
                    return Err(ServerSummaryError::Diagnostic(self.build_diagnostic(
                        batch_index,
                        batch_total,
                        batch.len(),
                        kind,
                        telemetry,
                        remaining.iter().map(|t| t.tool_name.clone()).collect(),
                        "模型返回的内容无法解析为有效 JSON 摘要".to_string(),
                    )));
                }
            }
        }
        Ok(())
    }

    async fn generate_server_summary_from_tools(&mut self) -> Result<(), ServerSummaryError> {
        let pairs: Vec<(String, String)> = {
            let mcp_db = MCPDatabase::new(self.app_handle)?;
            mcp_db
                .list_tool_catalog(Some(self.server.id))?
                .into_iter()
                .filter(|entry| entry.tool_enabled && !entry.summary.trim().is_empty())
                .map(|entry| (entry.tool_name, entry.summary))
                .collect()
        };
        if pairs.is_empty() {
            return Ok(());
        }
        let user_prompt = build_server_only_user_prompt(self.server, &pairs);
        match self
            .call_llm(MCP_SERVER_ONLY_SYSTEM_PROMPT, &user_prompt, 1_024)
            .await
        {
            Ok((reply, est_in)) => {
                let telemetry = CallTelemetry::from_reply(est_in, &reply);
                let parsed = parse_summary_response(&reply.text)
                    .or_else(|| {
                        let s = salvage_partial_tool_summaries(&reply.text);
                        (!s.is_empty()).then_some(s)
                    });
                if let Some(ss) = parsed.and_then(|p| p.server_summary) {
                    let mcp_db = MCPDatabase::new(self.app_handle)?;
                    mcp_db.update_server_catalog_summary(self.server.id, &ss)?;
                    self.generated_server_summary = Some(ss);
                    return Ok(());
                }
                Err(ServerSummaryError::Diagnostic(self.build_diagnostic(
                    1,
                    1,
                    pairs.len(),
                    MCPSummaryFailureKind::ParseError,
                    telemetry,
                    Vec::new(),
                    "模型未返回有效的 server_summary".to_string(),
                )))
            }
            Err((kind, err_msg, est_in)) => Err(ServerSummaryError::Diagnostic(
                self.build_diagnostic(
                    1,
                    1,
                    pairs.len(),
                    kind,
                    CallTelemetry::from_error(est_in),
                    Vec::new(),
                    err_msg,
                ),
            )),
        }
    }
}

async fn generate_mcp_catalog_summary_inner(
    app_handle: &tauri::AppHandle,
    server_id: i64,
    incremental_only: bool,
    model: Option<&(String, i64)>,
) -> Result<ServerSummaryOutcome, ServerSummaryError> {
    // Per-server single-flight mutex prevents startup, refresh, and manual triggers from colliding.
    let lock = server_summary_lock(server_id);
    let _guard = lock.lock().await;

    let (server, managed, pending_app_hashes, tools, need_server_summary) = {
        let mcp_db = MCPDatabase::new(app_handle)?;
        let server = mcp_db.get_mcp_server(server_id)?;
        if !server.is_enabled || server.is_builtin {
            return Ok(ServerSummaryOutcome {
                updated_tools: 0,
                total_tools: 0,
                batches_run: 0,
            });
        }

        let managed = mcp_db.app_connection_status(server_id)?.is_some();
        let pending_app_hashes = mcp_db.pending_app_tool_summaries(server_id)?;
        let all_enabled_tools: Vec<MCPServerTool> = mcp_db
            .get_mcp_server_tools(server_id)?
            .into_iter()
            .filter(|tool| tool.is_enabled)
            .collect();

        if all_enabled_tools.is_empty() {
            return Ok(ServerSummaryOutcome {
                updated_tools: 0,
                total_tools: 0,
                batches_run: 0,
            });
        }

        let existing_summarized_ids: HashSet<i64> = if !managed && incremental_only {
            mcp_db
                .list_tool_catalog(Some(server_id))?
                .into_iter()
                .filter(|entry| entry.has_generated_summary())
                .map(|entry| entry.tool_id)
                .collect()
        } else {
            HashSet::new()
        };

        let server_summary_exists = if !managed && incremental_only {
            mcp_db
                .list_server_capability_catalog()?
                .into_iter()
                .find(|s| s.server_id == server_id)
                .is_some_and(|s| s.summary_generated_at.is_some() && !s.summary.trim().is_empty())
        } else {
            false
        };

        let tools: Vec<MCPServerTool> = all_enabled_tools
            .into_iter()
            .filter(|tool| {
                if managed {
                    pending_app_hashes.contains_key(&tool.id)
                } else if incremental_only {
                    !existing_summarized_ids.contains(&tool.id)
                } else {
                    true
                }
            })
            .collect();

        let need_server_summary = !managed && !server_summary_exists;
        (server, managed, pending_app_hashes, tools, need_server_summary)
    };

    if tools.is_empty() && !need_server_summary {
        return Ok(ServerSummaryOutcome {
            updated_tools: 0,
            total_tools: 0,
            batches_run: 0,
        });
    }

    let config_map = get_feature_config_map(app_handle).await?;
    let Some((model_code, provider_id)) = model.cloned().or_else(|| configured_summary_model(&config_map)) else {
        debug!(server_id, "MCP summarizer model not configured, skip generation");
        return Ok(ServerSummaryOutcome {
            updated_tools: 0,
            total_tools: 0,
            batches_run: 0,
        });
    };

    let model_detail = {
        let llm_db = LLMDatabase::new(app_handle)?;
        match llm_db.get_light_model(&provider_id, &model_code) {
            Ok(model) => model,
            Err(e) => {
                return Err(ServerSummaryError::Fatal(AppError::DatabaseError(format!(
                    "获取 MCP 总结模型失败: {e}"
                ))));
            }
        }
    };

    let session = crate::api::opencode_go::BackgroundSession::McpSummary
        .for_provider(app_handle, &model_detail.provider.api_type)?;
    let client = LightClient::new(app_handle, session, &model_detail, &config_map).await?;
    let budget = resolve_summary_budget(
        app_handle,
        &model_detail.provider.api_type,
        &model_code,
        client.is_local(),
    );
    let max_retry_attempts = client.attempts(get_retry_attempts_from_config(&config_map).max(1));

    let system_prompt_tokens = estimate_by_content(MCP_TOOLS_ONLY_SYSTEM_PROMPT);
    let batches = partition_tool_batches(&tools, budget, system_prompt_tokens);
    let batch_total = batches.len();
    let single_batch_combined = batch_total == 1 && need_server_summary && !managed;

    let mut ctx = BatchContext {
        app_handle,
        client: &client,
        server: &server,
        managed,
        pending_app_hashes: &pending_app_hashes,
        model_code: &model_code,
        provider_id,
        max_retry_attempts,
        budget,
        server_total_tools: tools.len(),
        succeeded_tools: 0,
        batches_run: 0,
        generated_server_summary: None,
    };

    for (idx, batch) in batches.into_iter().enumerate() {
        let res = ctx
            .process_tool_batch(batch, single_batch_combined, idx + 1, batch_total, false)
            .await;
        if let Err(err) = res {
            if managed && ctx.succeeded_tools > 0 {
                let _ = app_handle.emit("mcp_state_changed", ());
            }
            return Err(err);
        }
    }

    if need_server_summary && ctx.generated_server_summary.is_none() {
        ctx.generate_server_summary_from_tools().await?;
    }

    if managed && ctx.succeeded_tools > 0 {
        let _ = app_handle.emit("mcp_state_changed", ());
    }

    info!(
        server_id,
        updated_tools = ctx.succeeded_tools,
        total_tools = tools.len(),
        batches_run = ctx.batches_run,
        "MCP catalog summaries updated"
    );

    Ok(ServerSummaryOutcome {
        updated_tools: ctx.succeeded_tools,
        total_tools: tools.len(),
        batches_run: ctx.batches_run,
    })
}

#[cfg(test)]
#[path = "summarizer_tests.rs"]
mod summarizer_tests;
