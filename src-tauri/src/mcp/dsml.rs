//! Recover a textual DeepSeek call at the end of an assistant response.
//! Only protocol tokens are whitespace tolerant. Names and values remain literal.
use crate::api::ai_api::ToolNameMapping;
use genai::chat::ToolCall;
use pulldown_cmark::{Event, Parser, Tag};
use regex::Regex;
use serde_json::{Map, Value};
use std::sync::LazyLock;

const MARKER: &str = r"[|｜](?:\s*[|｜])?\s*D\s*S\s*M\s*L\s*[|｜](?:\s*[|｜])?";
static OPEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"<\s*{MARKER}\s*((?:t\s*o\s*o\s*l\s*_\s*)?c\s*a\s*l\s*l\s*s)\s*>")).unwrap()
});
static TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"^<\s*(/?)\s*{MARKER}\s*((?:t\s*o\s*o\s*l\s*_\s*)?c\s*a\s*l\s*l\s*s|i\s*n\s*v\s*o\s*k\s*e|p\s*a\s*r\s*a\s*m\s*e\s*t\s*e\s*r)\s*([^<>]*)>"
    )).unwrap()
});
static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^(n\s*a\s*m\s*e|s\s*t\s*r\s*i\s*n\s*g)\s*=\s*(?:"([^"]*)"|'([^']*)')\s*"#).unwrap()
});
static NAMES_OPEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^<\s*names\s*>").unwrap());
static NAMES_CLOSE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<\s*/\s*names\s*>").unwrap());

struct Header<'a> {
    closing: bool,
    kind: String,
    name: Option<&'a str>,
    string: Option<&'a str>,
}

fn header<'a>(input: &mut &'a str) -> Option<Header<'a>> {
    let cap = TAG.captures(input)?;
    let mut tag = Header {
        closing: &cap[1] == "/",
        kind: cap[2].split_whitespace().collect(),
        name: None,
        string: None,
    };
    let mut attrs = cap.get(3)?.as_str().trim();
    while !attrs.is_empty() {
        let attr = ATTRIBUTE.captures(attrs)?;
        let slot = if attr[1].starts_with('n') { &mut tag.name } else { &mut tag.string };
        if tag.closing || slot.replace(attr.get(2).or_else(|| attr.get(3))?.as_str()).is_some() {
            return None;
        }
        attrs = &attrs[attr.get(0)?.end()..];
    }
    *input = &input[cap.get(0)?.end()..];
    Some(tag)
}

fn parameter_value<'a>(input: &mut &'a str) -> Option<&'a str> {
    for (pos, _) in input.match_indices('<') {
        let mut tail = &input[pos..];
        if let Some(tag) = header(&mut tail) {
            // Don't swallow the next parameter or invoke as part of an unclosed string.
            if !tag.closing || tag.kind != "parameter" { return None; }
            let value = &input[..pos];
            *input = tail;
            return Some(value);
        }
    }
    None
}

// Keep argument values out of user-facing error messages.
fn identifier(value: &str) -> &str {
    if !value.is_empty() && value.len() <= 96 &&
        value.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        value
    } else {
        "（名称异常）"
    }
}

fn expected(input: &str, what: &str) -> String {
    if input.trim().is_empty() { return format!("回复已结束，缺少{what}"); }
    let mut cursor = input;
    if let Some(tag) = header(&mut cursor) {
        let slash = if tag.closing { "/" } else { "" };
        return format!("需要{what}，读到 DSML {slash}{}", tag.kind);
    }
    if let Some(rest) = input.strip_prefix('<') {
        let name = rest.trim_start().split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or("");
        if !name.is_empty() { return format!("需要{what}，读到 XML 标签 <{}>", identifier(name)); }
        return format!("需要{what}，标签格式无法识别");
    }
    format!("需要{what}，读到标签外的正文")
}

fn arguments(input: &mut &str, tool: &str) -> Result<Value, String> {
    let mut values = Map::new();
    loop {
        *input = input.trim_start();
        // Older Flash output used the XML field directly for the loader's JSON array.
        if let Some(open) = NAMES_OPEN.find(input).filter(|_| tool == "load_mcp_tool") {
            let after = &input[open.end()..];
            let end = NAMES_CLOSE.find(after).ok_or("names 缺少结束标签")?;
            let names: Vec<String> = serde_json::from_str(&after[..end.start()])
                .map_err(|_| "names 需要 JSON 字符串数组")?;
            if values.insert("names".into(), Value::from(names)).is_some() { return Err("重复参数 names".into()); }
            *input = &after[end.end()..];
            continue;
        }
        let start = *input;
        let tag = header(input).ok_or_else(|| expected(start, "参数标签或 invoke 结束标签"))?;
        if tag.closing && tag.kind == "invoke" { return Ok(Value::Object(values)); }
        if tag.closing || tag.kind != "parameter" { return Err(expected(start, "参数标签或 invoke 结束标签")); }
        let name = tag.name.ok_or("parameter 缺少 name 属性")?;
        let label = identifier(name);
        let kind = tag.string.ok_or_else(|| format!("参数 {label} 缺少 string 类型标记"))?;
        let raw = parameter_value(input).ok_or_else(|| format!("参数 {label} 缺少 parameter 结束标签"))?;
        let value = match kind {
            "true" => Value::String(raw.to_owned()),
            "false" => serde_json::from_str(raw).map_err(|e| format!("参数 {label} 的 JSON 无效（第 {} 行，第 {} 列）", e.line(), e.column()))?,
            _ => return Err(format!("参数 {label} 的 string 属性需要 true 或 false")),
        };
        if values.insert(name.to_owned(), value).is_some() { return Err(format!("重复参数 {label}")); }
    }
}

fn tool_key<'a>(name: &str, mapping: &'a ToolNameMapping) -> Result<&'a str, String> {
    let mut keys = mapping.iter().filter(|(key, (_, tool))| key.as_str() == name || tool == name);
    let (key, _) = keys.next().ok_or_else(|| format!("当前回合没有可直接调用的工具 {}", identifier(name)))?;
    if keys.next().is_some() { return Err(format!("工具名 {} 对应多个工具集", identifier(name))); }
    Ok(key)
}

pub(crate) fn correction(reason: &str) -> String {
    format!("本次工具调用未执行。{reason}。请从当前步骤继续，按本轮系统指令的 mcp_tool_call 格式重新发出调用，包含 server_name、tool_name 和 JSON 对象 parameters。已成功的工具无需重复调用。")
}

/// A compact index alongside the verbatim model response.
pub(crate) fn diagnostic_tags(text: &str) -> Vec<String> {
    static HEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(
        r"<\s*/?\s*{MARKER}\s*[A-Za-z_][A-Za-z0-9_.-]{{0,63}}"
    )).unwrap());
    let Some(root) = opening_outside_examples(text) else { return Vec::new(); };
    HEAD.find_iter(&text[root.get(0).unwrap().start()..]).take(32)
        .map(|tag| tag.as_str().chars().take(96).collect()).collect()
}

fn opening_outside_examples(text: &str) -> Option<regex::Captures<'_>> {
    let mut openings = OPEN.captures_iter(text).peekable();
    openings.peek()?;
    let mut examples = Parser::new(text).into_offset_iter().filter_map(|(event, range)| {
        matches!(event, Event::Code(_) | Event::Html(_) |
            Event::Start(Tag::CodeBlock(_) | Tag::BlockQuote(_) | Tag::HtmlBlock)).then_some(range)
    }).peekable();
    openings.find(|cap| {
        let pos = cap.get(0).unwrap().start();
        let line = text[..pos].rsplit('\n').next().unwrap_or_default();
        while examples.next_if(|range| range.end <= pos).is_some() {}
        line.trim().is_empty() && !examples.peek().is_some_and(|range| range.contains(&pos))
    })
}

pub(crate) fn failure_metadata(original: &str, reason: &str) -> Map<String, Value> {
    Map::from_iter([
        ("dsml_error_tags".into(), Value::from(diagnostic_tags(original))),
        ("dsml_error_response".into(), Value::String(original.to_owned())),
        ("dsml_error_reason".into(), Value::String(reason.to_owned())),
    ])
}

/// Validate the complete suffix before registering any call, including for multi-invoke blocks.
pub(crate) fn recover(
    text: &mut String, calls: &mut Vec<ToolCall>, mapping: &ToolNameMapping,
) -> Result<(), String> {
    if !calls.is_empty() || !text.contains(['｜', '|']) { return Ok(()); }
    let Some(cap) = opening_outside_examples(text) else { return Ok(()); };
    let open = cap.get(0).unwrap();
    let root: String = cap[1].split_whitespace().collect();
    let mut input = &text[open.end()..];
    let mut pending = Vec::new();
    loop {
        input = input.trim_start();
        let start = input;
        let tag = header(&mut input).ok_or_else(|| expected(start, "invoke 标签或调用块结束标签"))?;
        if tag.closing && tag.kind == root {
            // An example followed by explanatory text is ordinary prose.
            if !input.trim().is_empty() { return Ok(()); }
            break;
        }
        if tag.closing || tag.kind != "invoke" || tag.string.is_some() {
            return Err(expected(start, "invoke 标签或调用块结束标签"));
        }
        let name = tag.name.ok_or("DSML invoke 缺少工具名")?;
        let args = arguments(&mut input, name).map_err(|e| format!("{} 的 DSML 调用无法解析：{e}", identifier(name)))?;
        pending.push((name, args));
    }
    if pending.is_empty() { return Err("DSML 调用块里没有 invoke 标签".into()); }
    let resolved = pending.into_iter().map(|(name, args)| {
        Ok(ToolCall {
            call_id: uuid::Uuid::new_v4().to_string(),
            fn_name: tool_key(name, mapping)?.to_owned(),
            fn_arguments: args,
            thought_signatures: None,
        })
    }).collect::<Result<Vec<_>, String>>()?;
    text.truncate(open.start());
    calls.extend(resolved);
    Ok(())
}

#[cfg(test)]
#[path = "dsml_tests.rs"]
mod tests;
