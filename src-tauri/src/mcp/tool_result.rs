//! 模型只接收有限的文本。原文保留在当前会话的工具结果消息中，包含执行器已做的脱敏。
use crate::db::conversation_db::ConversationDatabase;
use rusqlite::{Connection, OptionalExtension};
use crate::mcp::builtin_mcp::operation::{text, types::{ReadFileRequest, ReadFileResponse, TEXT_PAGE_SIZE}};
use std::borrow::Cow;
use std::collections::HashMap;
use crate::api::ai::{context_manager::MessageTuple, conversation::extract_tool_call_id};
use genai::chat::{ChatRequest, ChatRole, ContentPart, MessageContent};

const PREVIEW_THRESHOLD: usize = 8_000;
const EDGE: usize = 2_000;

const PREFIX: &str = "aipp://tool-output/";

pub(crate) fn output_id(path: &str) -> Option<i64> {
    let value = path.strip_prefix(PREFIX)?;
    let id = value.parse::<i64>().ok()?;
    (id > 0 && id.to_string() == value).then_some(id)
}

// MCP 把纯文本包装成一个内容块。还原真实换行，其他结构按原文保留。
fn output_text(raw: &str) -> Cow<'_, str> {
    if raw.starts_with("[{") {
        if let Ok(mut blocks) = serde_json::from_str::<Vec<serde_json::Value>>(raw) {
            if let [block] = blocks.as_mut_slice() {
                if block["type"] == "text" && block.as_object().is_some_and(|obj| obj.len() == 2) {
                    if let serde_json::Value::String(text) = block["text"].take() {
                        return Cow::Owned(text);
                    }
                }
            }
        }
    }
    Cow::Borrowed(raw)
}

pub(crate) fn read(app: &tauri::AppHandle, cid: i64, request: &ReadFileRequest) -> Result<ReadFileResponse, String> {
    let db = ConversationDatabase::new(app).map_err(|e| e.to_string())?;
    let conn = db.get_connection().map_err(|e| e.to_string())?;
    read_page(&conn, cid, request)
}

fn read_page(conn: &Connection, cid: i64, request: &ReadFileRequest) -> Result<ReadFileResponse, String> {
    request.validate()?;
    let result_id = output_id(&request.file_path).ok_or("无效的 AIPP 工具输出地址")?;
    let message: String = conn.query_row(
        "SELECT content FROM message WHERE id=?1 AND conversation_id=?2 AND message_type='tool_result'",
        [result_id, cid], |row| row.get(0),
    ).optional().map_err(|e| format!("读取工具结果 {result_id} 失败：{e}"))?
        .ok_or("当前会话中没有这条工具结果")?;
    let (_, raw) = message.split_once("\nResult:\n").ok_or("工具结果缺少正文")?;
    let text = output_text(raw);
    text::read_page(std::io::Cursor::new(text.as_bytes()), request)
}

pub(crate) fn enabled(info: &crate::mcp::MCPInfoForAssistant) -> bool {
    info.enabled_servers.iter().any(|server| {
        server.is_enabled && server.command.as_deref() == Some("aipp:operation")
            && server.tools.iter().any(|tool| tool.is_enabled && tool.name == "read_file")
    })
}

pub(crate) fn context_overflow(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    ["context_length_exceeded", "maximum context length", "context window exceeded", "prompt is too long"]
        .iter().any(|s| lower.contains(s))
}

struct Entry {
    id: i64,
    total: usize,
    body_hash: u64,
}

// XML 协议将工具结果降为 user 文本。不能仅依据相同的调用编号替换用户粘贴的其他内容。
fn body_hash(body: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    // build_user_message_with_attachments 会裁掉文本末尾的空白。
    body.trim_end().hash(&mut hash);
    hash.finish()
}

impl Entry {
    fn pointer(&self) -> String {
        format!("全文 {} 字符，用 read_file 读取 file_path={PREFIX}{}。", self.total, self.id)
    }
}

/// 只跟踪当前请求可回读的结果。索引使用工具调用 ID，适应分支过滤、压缩和配对重排。
#[derive(Default)]
pub(crate) struct ResultWindow {
    entries: HashMap<String, Entry>,
}

impl ResultWindow {
    pub(crate) fn prepare(&mut self, message: &mut String, id: i64) {
        if id <= 0 {
            return;
        }
        self.prepare_output(message, Some(id));
    }

    /// 未保存的结果仍可在本轮展示，但不能生成回读地址或作为后续压缩候选。
    pub(crate) fn prepare_output(&mut self, message: &mut String, saved_id: Option<i64>) {
        let Some((header, raw)) = message.split_once("\nResult:\n") else { return };
        let Some(call) = extract_tool_call_id(header) else { return };
        let text = output_text(raw);
        let total = text.chars().count();
        let body_start = message.len() - raw.len();
        if total > PREVIEW_THRESHOLD {
            let head: String = text.chars().take(EDGE).collect();
            let tail: Vec<_> = text.chars().rev().take(EDGE).collect();
            let tail: String = tail.into_iter().rev().collect();
            message.truncate(body_start);
            let hint = match saved_id {
                Some(id) => format!(
                    "用内置 read_file 读取 file_path={PREFIX}{id}，用 unit=\"char\", offset={} 续读，可用 query 查找。按需加载该工具。",
                    EDGE + 1,
                ),
                None => "无法回读全文，需要更多内容时请换用范围更小的只读查询。".to_string(),
            };
            message.push_str(&format!("全文 {total} 字符，以下为首尾预览。{hint}\n{head}\n…\n{tail}"));
            message.shrink_to_fit();
        }
        if let Some(id) = saved_id {
            self.entries.insert(call, Entry { id, total, body_hash: body_hash(&message[body_start..]) });
        }
    }

    pub(crate) fn history(&mut self, messages: &mut [MessageTuple], ids: &[i64]) {
        if messages.len() != ids.len() {
            return;
        }
        for ((kind, content, _), &id) in messages.iter_mut().zip(ids) {
            if kind == "tool_result" {
                self.prepare(content, id);
            }
        }
    }

    // 仅在明确报上下文超限后调用。优先保留最近一页，短于地址的正文不替换。
    fn shorten(&self, call: &str, body: &str, budget: &mut usize) -> Option<String> {
        let entry = self.entries.get(call).or_else(|| {
            call.strip_prefix("mcp_tool_call_").and_then(|id| self.entries.get(id))
        })?;
        if entry.body_hash != body_hash(body) {
            return None;
        }
        let size = body.chars().count();
        if size <= *budget {
            *budget -= size;
            return None;
        }
        *budget = 0;
        let pointer = entry.pointer();
        (pointer.chars().count() < size).then_some(pointer)
    }

    fn shorten_text(&self, text: &mut String, budget: &mut usize) -> bool {
        let Some((header, body)) = text.split_once("\nResult:\n") else { return false };
        let Some(call) = extract_tool_call_id(header) else { return false };
        let Some(pointer) = self.shorten(&call, body, budget) else { return false };
        text.truncate(text.len() - body.len());
        text.push_str(&pointer);
        true
    }

    pub(crate) fn trim(&self, messages: &mut [MessageTuple]) -> bool {
        let mut budget = TEXT_PAGE_SIZE;
        let mut changed = false;
        for (kind, text, _) in messages.iter_mut().rev() {
            if kind == "tool_result" {
                changed |= self.shorten_text(text, &mut budget);
            }
        }
        changed
    }

    /// 只改已构建的请求副本，保留提供商参数、图片、工具调用及配对 ID。
    pub(crate) fn reduced(&self, request: &ChatRequest) -> Option<ChatRequest> {
        if self.entries.is_empty() {
            return None;
        }
        let mut copy = request.clone();
        let mut changed = false;
        let mut budget = TEXT_PAGE_SIZE;
        for message in copy.messages.iter_mut().rev() {
            let mut parts = std::mem::take(&mut message.content).into_parts();
            for part in parts.iter_mut().rev() {
                match part {
                    ContentPart::ToolResponse(response) => {
                        if let Some(pointer) = self.shorten(&response.call_id, &response.content, &mut budget) {
                            response.content = pointer;
                            changed = true;
                        }
                    }
                    // XML 工具协议会把结果包装为 user 文本。
                    ContentPart::Text(text) if matches!(message.role, ChatRole::User)
                        && text.starts_with("Tool execution completed:\n\nTool Call ID: ") => {
                        changed |= self.shorten_text(text, &mut budget);
                    }
                    _ => {}
                }
            }
            message.content = MessageContent::from_parts(parts);
        }
        changed.then_some(copy)
    }
}

#[cfg(test)]
#[path = "tool_result_tests.rs"]
mod tests;
