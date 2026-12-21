use regex::Regex;
use serde_json::Value;
use std::{borrow::Cow, sync::LazyLock};

// Match a JSON string as one unit, including escaped quotes and backslashes.
// A file argument may itself contain "-->" or even a complete tool marker.
// Keep in sync with src/utils/mcpToolComments.ts.
pub const PATTERN: &str =
    r#"<!--\s*MCP_TOOL_CALL(_STREAMING)?\s*:((?:"(?:\\[\s\S]|[^"\\])*"|[^"])*?)-->"#;

pub static COMMENTS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(PATTERN).expect("valid MCP tool comment pattern"));

/// Streaming placeholders can be displayed but must never be replayed as calls.
pub fn calls(content: &str) -> impl Iterator<Item = Value> + '_ {
    COMMENTS.captures_iter(content).filter_map(|capture| {
        if capture.get(1).is_some() {
            return None;
        }
        serde_json::from_str(&capture[2]).ok()
    })
}

pub fn strip(content: &str) -> Cow<'_, str> {
    COMMENTS.replace_all(content, "")
}
