//! Resolve the wire protocol before creating any MCP record. A native call is never
//! an instruction to execute when we only advertised the XML prompt protocol.
use crate::api::ai_api::ToolNameMapping;
use crate::mcp::{detection, dsml};
use genai::chat::{ChatOptions, ChatRequest, StopReason, ToolCall, Usage};
use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

pub(super) const NATIVE_IN_XML: &str = "当前会话使用 XML 工具调用格式，收到的原生工具调用未执行";
pub(super) const NO_TOOLS: &str = "本轮未提供工具，收到的原生工具调用未执行";

pub(super) fn native_enabled(request: &ChatRequest) -> bool {
    request.tools.as_ref().is_some_and(|tools| !tools.is_empty())
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub(crate) enum ReplyFailure {
    #[error("{NATIVE_IN_XML}")]
    UnexpectedNative,
    #[error("{NO_TOOLS}")]
    NoTools,
    #[error("模型再次返回了原生工具调用，已停止纠错，工具未执行。请检查助手的工具调用设置")]
    RepeatedNative,
    #[error("{0}")]
    Dsml(String),
    #[error("{0}")]
    Other(String),
}

impl ReplyFailure {
    pub(super) fn correction_prompt(&self) -> Option<String> {
        match self {
            Self::UnexpectedNative => Some(format!("{self}。请保留原调用意图和参数，按系统指令在正文末尾重新输出一个裸 XML mcp_tool_call，包含 server_name、tool_name 和 JSON 对象 parameters。不要调用原生工具，不要重复已成功的步骤。")),
            Self::Dsml(reason) => Some(dsml::correction(reason)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReplyMode {
    Native,
    Xml,
    Correcting,
}

impl ReplyMode {
    pub(super) fn new(native: bool, correcting: bool) -> Self {
        if native { Self::Native } else if correcting { Self::Correcting } else { Self::Xml }
    }
}

#[derive(Default)]
pub(super) struct ReplyCheck {
    pub metadata: Map<String, Value>,
    pub failure: Option<ReplyFailure>,
}

impl ReplyCheck {
    pub fn inspect(
        text: &mut String, calls: &mut Vec<ToolCall>, mapping: &ToolNameMapping,
        mode: ReplyMode, chunks: usize,
    ) -> Self {
        let mut check = Self::default();
        if mode == ReplyMode::Correcting {
            check.metadata.insert("tool_format_retry".into(), Value::Bool(true));
        }
        if mode != ReplyMode::Native && (chunks > 0 || !calls.is_empty()) {
            let xml = !mapping.is_empty() && detection::has_valid_prompt_call(text);
            let names: Vec<_> = calls.iter().map(|call| {
                // Only emit identifiers from the tool list, never arbitrary provider strings.
                mapping.get(&call.fn_name).map(|(_, name)| name.as_str()).unwrap_or("[unknown]")
            }).collect();
            check.metadata.insert("unexpected_native_call".into(), json!({
                "chunks": chunks, "calls": names, "xml_preferred": xml,
                "reason": if mapping.is_empty() { NO_TOOLS } else { NATIVE_IN_XML },
            }));
            calls.clear();
            if !xml {
                let failure = if mapping.is_empty() {
                    ReplyFailure::NoTools
                } else if mode == ReplyMode::Correcting {
                    ReplyFailure::RepeatedNative
                } else {
                    ReplyFailure::UnexpectedNative
                };
                if let Some(errors) = detection::prompt_failure_details(text) {
                    check.metadata.extend(errors);
                }
                check.metadata.insert("local_reply_notice".into(), json!({
                    "source": "aipp", "kind": "unexpected_native_tool_call"
                }));
                *text = format!("{failure}。");
                check.failure = Some(failure);
            }
        } else if chunks == 0 {
            if let Err(reason) = dsml::recover(text, calls, mapping) {
                check.metadata.extend(dsml::failure_metadata(text, &reason));
                *text = format!("工具调用未执行：{reason}");
                check.failure = Some(ReplyFailure::Dsml(reason));
            }
        }
        check
    }

    pub fn needs_diagnostics(&self, empty: bool) -> bool {
        empty || self.failure.is_some() || self.metadata.contains_key("unexpected_native_call")
    }

    pub fn diagnose(&mut self, stop: Option<&StopReason>, usage: Option<&Usage>, raw: Value) {
        let reason = match stop {
            Some(StopReason::Other(_)) => "other",
            Some(reason) => reason.raw(),
            None => "unknown",
        };
        self.metadata.insert("reply_diagnostic".into(), json!({
            "stop_reason": reason, "usage": usage, "redacted_response": raw,
        }));
    }

    pub fn into_metadata(self) -> Option<String> {
        (!self.metadata.is_empty()).then(|| Value::Object(self.metadata).to_string())
    }
}

// The metadata travels with the message. Never persist raw provider strings, even
// inside split argument deltas, reasoning, opaque signatures or custom fields.
// Keep the protocol envelope and the lengths of redacted values for diagnosis.
pub(super) fn redact_response(value: &Value) -> Value {
    match value {
        Value::Object(fields) => {
            let mut result = Map::new();
            for (key, field) in fields {
                match key.as_str() {
                    "choices" | "delta" | "message" | "content" | "tool_calls" | "function_call"
                    | "function" | "usage" | "output" | "item" | "candidates" | "parts"
                    | "functionCall" | "content_block" | "completion_tokens_details"
                    | "prompt_tokens_details" => {
                        result.insert(key.clone(), redact_response(field));
                    }
                    "type" | "finish_reason" | "stop_reason" | "finishReason" | "role" => {
                        let safe = match field.as_str() {
                            Some("tool_calls" | "tool_use" | "function" | "function_call" | "stop"
                                | "length" | "end_turn" | "max_tokens" | "content_filter" | "assistant"
                                | "text" | "thinking" | "input_json_delta" | "text_delta" | "message_delta"
                                | "content_block_start" | "content_block_delta" | "STOP" | "MAX_TOKENS") => field.clone(),
                            _ => redact_response(field),
                        };
                        result.insert(key.clone(), safe);
                    }
                    "index" | "prompt_tokens" | "completion_tokens" | "total_tokens" | "reasoning_tokens"
                    | "input_tokens" | "output_tokens" | "cached_tokens" if field.is_number() => {
                        result.insert(key.clone(), field.clone());
                    }
                    "id" | "name" | "reasoning" | "reasoning_content" | "reasoning_details" | "thinking"
                    | "text" | "arguments" | "input" | "args" | "partial_json" | "refusal" => {
                        let masked = match field {
                            Value::String(_) | Value::Null => redact_response(field),
                            _ => json!("[redacted]"),
                        };
                        result.insert(key.clone(), masked);
                    }
                    _ => {}
                }
            }
            Value::Object(result)
        }
        Value::Array(items) => Value::Array(items.iter().map(redact_response).collect()),
        Value::String(text) => json!({"redacted_bytes": text.len()}),
        Value::Null => Value::Null,
        _ => json!("[redacted]"),
    }
}

// Retain a bounded tail per request attempt. Parse and redact only on anomalies.
#[derive(Default)]
pub(super) struct FrameTail {
    frames: VecDeque<String>,
    bytes: usize,
    omitted: usize,
}

impl FrameTail {
    pub fn attach(options: ChatOptions) -> (ChatOptions, Arc<Mutex<Self>>) {
        let tail = Arc::new(Mutex::new(Self::default()));
        let capture = tail.clone();
        let previous = options.raw_frame_sink.clone();
        let options = options.with_raw_frame_fn(move |ctx, frame| {
            if let Some(sink) = &previous { sink.on_frame(ctx, frame); }
            if let Ok(mut trace) = capture.lock() { trace.push(frame.data); }
        });
        (options, tail)
    }

    fn push(&mut self, data: &str) {
        const MAX_BYTES: usize = 128 * 1024;
        if data.len() > MAX_BYTES {
            self.omitted += 1;
            return;
        }
        while self.bytes + data.len() > MAX_BYTES || self.frames.len() >= 512 {
            let Some(old) = self.frames.pop_front() else { break };
            self.bytes -= old.len();
            self.omitted += 1;
        }
        self.bytes += data.len();
        self.frames.push_back(data.to_owned());
    }

    pub fn diagnostic(&self) -> Value {
        let frames: Vec<_> = self.frames.iter().map(|data| {
            if data == "[DONE]" { return json!("[DONE]"); }
            match serde_json::from_str(data) {
                Ok(value) => redact_response(&value),
                Err(_) => json!({"unparsed_bytes":data.len()}),
            }
        }).collect();
        json!({"frames":frames, "omitted": self.omitted})
    }
}

#[cfg(test)]
#[path = "reply_protocol_tests.rs"]
mod tests;
