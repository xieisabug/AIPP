//! Lossless structural views of MCP tool JSON Schemas and progressive detail extraction.
//!
//! Shared by:
//! - `summarizer.rs` (zero-truncation tool summarization inputs)
//! - `builtin_mcp/mod.rs` (progressive `load_mcp_server` / `load_mcp_tool` views)
//! - `builtin_mcp/dynamic_search.rs` (top-level parameter name indexing)

use serde_json::{Map, Value};
use std::collections::HashSet;

/// Raw parameter schema size threshold below which we keep parameter descriptions untouched
/// when summarizing tools.
pub(crate) const SUMMARIZER_RAW_PARAMS_THRESHOLD: usize = 1_500;

/// Combined `description + parameters` size threshold below which `load_mcp_tool(detail="auto")`
/// returns the 100% raw definition without requiring a follow-up inspection call.
pub(crate) const PROGRESSIVE_TOOL_AUTO_FULL_THRESHOLD: usize = 4_000;

/// Tool description threshold above which `detail="auto"` returns the opening paragraph(s)
/// instead of multi-kilobyte billing/policy appendices (full text remains available via `detail="full"`).
pub(crate) const PROGRESSIVE_DESCRIPTION_BRIEF_THRESHOLD: usize = 2_500;

/// Minimum description length inside a property subtree to list it in `documented_fields`.
const DOCUMENTED_FIELD_MIN_CHARS: usize = 60;

const SCHEMA_META_KEYS: [&str; 4] = ["description", "title", "examples", "$schema"];
const SCHEMA_MAP_CONTAINERS: [&str; 5] = [
    "properties",
    "$defs",
    "definitions",
    "patternProperties",
    "dependentSchemas",
];

/// Strip prose metadata (`description`, `title`, `examples`, `$schema`) from a JSON Schema
/// while preserving 100% of structural definitions (all property keys—even properties literally
/// named `"title"` or `"description"`—types, `required`, `enum`, `const`, `items`, `anyOf`/`oneOf`,
/// `$defs`, numeric/array bounds, etc.).
pub(crate) fn strip_schema_descriptions(node: &Value) -> Value {
    match node {
        Value::Array(items) => Value::Array(items.iter().map(strip_schema_descriptions).collect()),
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                if SCHEMA_META_KEYS.contains(&k.as_str()) {
                    continue;
                }
                if SCHEMA_MAP_CONTAINERS.contains(&k.as_str()) {
                    if let Value::Object(entries) = v {
                        let mut container = Map::with_capacity(entries.len());
                        for (entry_key, entry_schema) in entries {
                            // Never strip property/def names themselves—only metadata inside each schema.
                            container.insert(
                                entry_key.clone(),
                                strip_schema_descriptions(entry_schema),
                            );
                        }
                        out.insert(k.clone(), Value::Object(container));
                        continue;
                    }
                }
                out.insert(k.clone(), strip_schema_descriptions(v));
            }
            Value::Object(out)
        }
        _ => node.clone(),
    }
}

/// Produce an ultra-compact, lossless structural signature for a JSON Schema (no descriptions,
/// no JSON Schema boilerplate). Preserves every property name, required marker `*`, type, and enum.
pub(crate) fn compact_schema_signature(schema: &Value) -> String {
    let defs = schema
        .get("$defs")
        .or_else(|| schema.get("definitions"))
        .and_then(Value::as_object);
    let mut seen = HashSet::new();
    format_schema_signature(schema, defs, 0, &mut seen)
}

fn format_schema_signature(
    schema: &Value,
    defs: Option<&Map<String, Value>>,
    depth: usize,
    seen: &mut HashSet<String>,
) -> String {
    let Some(obj) = schema.as_object() else {
        return "any".to_string();
    };

    if let Some(ref_str) = obj.get("$ref").and_then(Value::as_str) {
        let name = ref_str.rsplit('/').next().unwrap_or(ref_str);
        if depth >= 4 || seen.contains(name) {
            return name.to_string();
        }
        if let Some(target) = defs.and_then(|d| d.get(name)) {
            seen.insert(name.to_string());
            let formatted = format_schema_signature(target, defs, depth + 1, seen);
            seen.remove(name);
            return formatted;
        }
        return name.to_string();
    }

    if let Some(c) = obj.get("const") {
        return c.to_string();
    }

    if let Some(enum_vals) = obj.get("enum").and_then(Value::as_array) {
        let joined: Vec<String> = enum_vals.iter().map(Value::to_string).collect();
        return format!("enum({})", joined.join("|"));
    }

    if let Some(branches) = obj
        .get("anyOf")
        .or_else(|| obj.get("oneOf"))
        .and_then(Value::as_array)
    {
        let mut parts = Vec::new();
        for branch in branches {
            if branch.get("type").and_then(Value::as_str) == Some("null") {
                continue;
            }
            let rendered = format_schema_signature(branch, defs, depth + 1, seen);
            if !parts.contains(&rendered) {
                parts.push(rendered);
            }
        }
        if !parts.is_empty() {
            return parts.join(" | ");
        }
    }

    if obj.get("type").and_then(Value::as_str) == Some("array") {
        let item_sig = obj
            .get("items")
            .map(|items| format_schema_signature(items, defs, depth + 1, seen))
            .unwrap_or_else(|| "any".to_string());
        return format!("[{item_sig}]");
    }

    if obj.get("type").and_then(Value::as_str) == Some("object") || obj.contains_key("properties") {
        let required: HashSet<&str> = obj
            .get("required")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let Some(props) = obj.get("properties").and_then(Value::as_object) else {
            return "object".to_string();
        };
        if props.is_empty() {
            return "object".to_string();
        }
        if depth >= 3 {
            let names: Vec<String> = props
                .keys()
                .map(|k| {
                    if required.contains(k.as_str()) {
                        format!("{k}*")
                    } else {
                        k.clone()
                    }
                })
                .collect();
            return format!("{{{}}}", names.join(", "));
        }
        let entries: Vec<String> = props
            .iter()
            .map(|(k, v)| {
                let star = if required.contains(k.as_str()) { "*" } else { "" };
                let ty = format_schema_signature(v, defs, depth + 1, seen);
                format!("{k}{star}:{ty}")
            })
            .collect();
        return format!("{{{}}}", entries.join(", "));
    }

    match obj.get("type") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("|"),
        _ => "any".to_string(),
    }
}

/// Extract top-level parameter names (with `*` suffix for required fields).
pub(crate) fn top_level_param_names(parameters_json: &str) -> Vec<String> {
    let Ok(parsed) = serde_json::from_str::<Value>(parameters_json) else {
        return Vec::new();
    };
    let required: HashSet<&str> = parsed
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let Some(props) = parsed.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    props
        .keys()
        .map(|key| {
            if required.contains(key.as_str()) {
                format!("{key}*")
            } else {
                key.clone()
            }
        })
        .collect()
}

/// Extract plain top-level parameter keys (without `*`) for search indexing.
pub(crate) fn top_level_param_keys(parameters_json: &str) -> Vec<String> {
    let Ok(parsed) = serde_json::from_str::<Value>(parameters_json) else {
        return Vec::new();
    };
    parsed
        .get("properties")
        .and_then(Value::as_object)
        .map(|props| props.keys().cloned().collect())
        .unwrap_or_default()
}

/// Extract the semantic opening paragraph(s) of a description without mid-word truncation.
///
/// Splits on blank lines (`\n\n`). If the first paragraph is only a short heading or title
/// (< 40 chars) and a second paragraph exists, includes the second paragraph too.
pub(crate) fn extract_first_paragraph(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n");
    let mut paragraphs = Vec::new();
    let mut current = Vec::new();

    for line in normalized.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !current.is_empty() {
                paragraphs.push(current.join(" "));
                current.clear();
            }
        } else {
            current.push(trimmed);
        }
    }
    if !current.is_empty() {
        paragraphs.push(current.join(" "));
    }

    if paragraphs.is_empty() {
        return String::new();
    }

    let first = &paragraphs[0];
    let is_complete_sentence = first
        .chars()
        .last()
        .is_some_and(|c| matches!(c, '.' | '。' | '!' | '！' | '?' | '？'));
    if first.chars().count() < 40 && !is_complete_sentence && paragraphs.len() > 1 {
        format!("{first} {}", paragraphs[1])
    } else {
        first.clone()
    }
}

/// Format parameters for MCP tool summarization with zero character truncation:
/// - Small schemas (`<= SUMMARIZER_RAW_PARAMS_THRESHOLD`) are passed verbatim (including descriptions).
/// - Larger schemas strip parameter-level `description` prose while keeping 100% of structural fields.
/// - When `ultra_compact` is true (fallback for extreme single-tool overflow), emits the compact signature.
pub(crate) fn format_parameters_for_summary(raw_parameters: &str, ultra_compact: bool) -> Value {
    let trimmed = raw_parameters.trim();
    if trimmed.is_empty() {
        return Value::Object(Map::new());
    }
    let Ok(parsed) = serde_json::from_str::<Value>(trimmed) else {
        return Value::String(trimmed.to_string());
    };
    if ultra_compact {
        return Value::String(compact_schema_signature(&parsed));
    }
    if trimmed.len() <= SUMMARIZER_RAW_PARAMS_THRESHOLD {
        return parsed;
    }
    strip_schema_descriptions(&parsed)
}

fn subtree_description_chars(node: &Value) -> usize {
    match node {
        Value::Array(arr) => arr.iter().map(subtree_description_chars).sum(),
        Value::Object(map) => {
            let mut total = 0usize;
            for (k, v) in map {
                if k == "description" {
                    if let Some(s) = v.as_str() {
                        total += s.chars().count();
                    }
                } else if SCHEMA_MAP_CONTAINERS.contains(&k.as_str()) {
                    if let Value::Object(entries) = v {
                        for entry_schema in entries.values() {
                            total += subtree_description_chars(entry_schema);
                        }
                    }
                } else {
                    total += subtree_description_chars(v);
                }
            }
            total
        }
        _ => 0,
    }
}

/// Return top-level fields that carry substantial documentation, sorted by doc size descending.
pub(crate) fn extract_documented_fields(schema: &Value) -> Vec<(String, usize)> {
    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut fields: Vec<(String, usize)> = props
        .iter()
        .filter_map(|(name, prop_schema)| {
            let chars = subtree_description_chars(prop_schema);
            (chars >= DOCUMENTED_FIELD_MIN_CHARS).then(|| (name.clone(), chars))
        })
        .collect();
    fields.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    fields
}

pub(crate) fn format_char_size(chars: usize) -> String {
    if chars >= 1000 {
        format!("{:.1}K chars", (chars as f64) / 1000.0)
    } else {
        format!("{chars} chars")
    }
}

fn collect_refs(node: &Value, out: &mut HashSet<String>) {
    match node {
        Value::Array(arr) => {
            for item in arr {
                collect_refs(item, out);
            }
        }
        Value::Object(map) => {
            if let Some(ref_str) = map.get("$ref").and_then(Value::as_str) {
                if let Some(name) = ref_str.rsplit('/').next() {
                    out.insert(name.to_string());
                }
            }
            for v in map.values() {
                collect_refs(v, out);
            }
        }
        _ => {}
    }
}

/// Extract 100% untruncated definitions for specific requested parameter field names (or dot-paths).
/// Returns `(matched_fields_map, missing_field_names, referenced_defs_map)`.
pub(crate) fn extract_field_definitions(
    schema: &Value,
    requested_fields: &[String],
) -> (Map<String, Value>, Vec<String>, Map<String, Value>) {
    let mut matched = Map::new();
    let mut missing = Vec::new();
    let mut refs = HashSet::new();

    for raw_field in requested_fields {
        let field = raw_field.trim();
        if field.is_empty() {
            continue;
        }
        if let Some((resolved_key, value)) = resolve_field_path(schema, field) {
            collect_refs(value, &mut refs);
            matched.insert(resolved_key, value.clone());
        } else {
            missing.push(field.to_string());
        }
    }

    // Transitively include any referenced `$defs` / `definitions` so field definitions stay self-contained.
    let mut included_defs = Map::new();
    if let Some(defs) = schema
        .get("$defs")
        .or_else(|| schema.get("definitions"))
        .and_then(Value::as_object)
    {
        let mut queue: Vec<String> = refs.into_iter().collect();
        let mut visited = HashSet::new();
        while let Some(name) = queue.pop() {
            if !visited.insert(name.clone()) {
                continue;
            }
            if let Some(def_val) = defs.get(&name) {
                let mut nested = HashSet::new();
                collect_refs(def_val, &mut nested);
                for n in nested {
                    if !visited.contains(&n) {
                        queue.push(n);
                    }
                }
                included_defs.insert(name, def_val.clone());
            }
        }
    }

    (matched, missing, included_defs)
}

fn resolve_field_path<'a>(schema: &'a Value, path: &str) -> Option<(String, &'a Value)> {
    let segments: Vec<&str> = path.split('.').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return None;
    }
    let mut current = schema;
    let mut resolved_parts = Vec::with_capacity(segments.len());

    for segment in segments {
        let props = current
            .get("properties")
            .or_else(|| current.get("items").and_then(|i| i.get("properties")))
            .and_then(Value::as_object)?;
        if let Some((k, v)) = props.get_key_value(segment) {
            resolved_parts.push(k.clone());
            current = v;
        } else if let Some((k, v)) = props
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(segment))
        {
            resolved_parts.push(k.clone());
            current = v;
        } else {
            return None;
        }
    }
    Some((resolved_parts.join("."), current))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolDetailMode {
    Auto,
    Full,
}

impl ToolDetailMode {
    pub(crate) fn parse(raw: Option<&str>) -> Self {
        match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("full") => Self::Full,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ProgressiveToolPayload {
    pub item: Value,
    pub is_compact: bool,
}

/// Build the progressive JSON item returned by `load_mcp_tool` for one tool.
pub(crate) fn build_progressive_tool_payload(
    server_name: &str,
    tool_name: &str,
    resolved_description: &str,
    raw_parameters: &str,
    mode: ToolDetailMode,
    requested_fields: &[String],
) -> ProgressiveToolPayload {
    let parsed_schema = serde_json::from_str::<Value>(raw_parameters).unwrap_or_else(|_| {
        serde_json::json!({
            "type": "object",
            "additionalProperties": true
        })
    });

    // Mode 1: Field-level inspection (`fields=[...]`) -> return 100% untruncated definitions of those fields.
    if !requested_fields.is_empty() {
        let (matched, missing, defs) = extract_field_definitions(&parsed_schema, requested_fields);
        let available_fields = top_level_param_names(raw_parameters);
        let mut obj = serde_json::json!({
            "server": server_name,
            "tool": tool_name,
            "detail_mode": "fields",
            "field_definitions": matched,
        });
        if !defs.is_empty() {
            obj["$defs"] = Value::Object(defs);
        }
        if !missing.is_empty() {
            obj["missing_fields"] = serde_json::json!(missing);
            obj["available_fields"] = serde_json::json!(available_fields);
        }
        return ProgressiveToolPayload {
            item: obj,
            is_compact: true,
        };
    }

    let raw_total_chars = resolved_description.chars().count() + raw_parameters.chars().count();
    let documented = extract_documented_fields(&parsed_schema);
    let should_compact = mode == ToolDetailMode::Auto
        && raw_total_chars > PROGRESSIVE_TOOL_AUTO_FULL_THRESHOLD
        && (!documented.is_empty()
            || resolved_description.chars().count() > PROGRESSIVE_DESCRIPTION_BRIEF_THRESHOLD);

    if !should_compact {
        return ProgressiveToolPayload {
            item: serde_json::json!({
                "server": server_name,
                "tool": tool_name,
                "description": resolved_description,
                "parameters": parsed_schema,
            }),
            is_compact: false,
        };
    }

    // Compact lossless structural view for oversized tools (e.g. Runway generate_video 60KB -> ~2KB).
    let compact_schema = strip_schema_descriptions(&parsed_schema);
    let desc_chars = resolved_description.chars().count();
    let (display_desc, has_full_description) = if desc_chars > PROGRESSIVE_DESCRIPTION_BRIEF_THRESHOLD {
        let lead = extract_first_paragraph(resolved_description);
        if !lead.is_empty() && lead.chars().count() < desc_chars {
            (lead, true)
        } else {
            (resolved_description.to_string(), false)
        }
    } else {
        (resolved_description.to_string(), false)
    };

    let mut doc_index = Map::new();
    for (field, chars) in &documented {
        doc_index.insert(field.clone(), Value::String(format_char_size(*chars)));
    }

    let sample_fields: Vec<&str> = documented.iter().take(3).map(|(k, _)| k.as_str()).collect();
    let fields_example = if sample_fields.is_empty() {
        String::new()
    } else {
        format!(
            "可调用 load_mcp_tool(names=[\"{server_name}::{tool_name}\"], fields={:?}) 查看对应参数的完整文档；",
            sample_fields
        )
    };
    let hint = format!(
        "该工具原始定义较大（约 {}），当前已返回完整参数结构（不含各参数详细说明）。{}如需完整原始说明与全部参数文档，传 detail=\"full\"。",
        format_char_size(raw_total_chars),
        fields_example
    );

    let mut item = serde_json::json!({
        "server": server_name,
        "tool": tool_name,
        "detail_mode": "compact",
        "description": display_desc,
        "parameters": compact_schema,
        "hint": hint,
    });
    if has_full_description {
        item["has_full_description"] = Value::Bool(true);
    }
    if !doc_index.is_empty() {
        item["documented_fields"] = Value::Object(doc_index);
    }

    ProgressiveToolPayload {
        item,
        is_compact: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_schema_descriptions_preserves_properties_named_title_or_description() {
        let schema = serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "title": "CreateIssueInput",
            "description": "Root doc",
            "properties": {
                "title": { "type": "string", "description": "Issue title doc" },
                "description": { "type": "string", "description": "Issue body doc" },
                "mode": { "type": "string", "enum": ["edit", "extend"], "description": "Very long mode doc" }
            },
            "required": ["title"]
        });
        let stripped = strip_schema_descriptions(&schema);
        assert!(stripped.get("description").is_none());
        assert!(stripped.get("$schema").is_none());
        let props = stripped["properties"].as_object().unwrap();
        assert!(props.contains_key("title"));
        assert!(props.contains_key("description"));
        assert!(props.contains_key("mode"));
        assert!(props["title"].get("description").is_none());
        assert_eq!(props["mode"]["enum"], serde_json::json!(["edit", "extend"]));
    }

    #[test]
    fn progressive_view_returns_full_for_small_tools_and_compact_for_giant_tools() {
        let small = build_progressive_tool_payload(
            "Search",
            "web_fetch",
            "Fetch a web page",
            r#"{"type":"object","properties":{"url":{"type":"string","description":"Target URL"}},"required":["url"]}"#,
            ToolDetailMode::Auto,
            &[],
        );
        assert!(!small.is_compact);
        assert_eq!(small.item["parameters"]["properties"]["url"]["description"], "Target URL");

        let huge_model_doc = "m".repeat(5000);
        let giant_schema = serde_json::json!({
            "type": "object",
            "properties": {
                "model": { "type": "string", "description": huge_model_doc },
                "duration": { "type": "number", "description": "Video duration in seconds. ".repeat(10) },
                "endFrame": { "type": "object", "properties": { "url": { "type": "string" } } }
            },
            "required": ["model"]
        })
        .to_string();

        let compact = build_progressive_tool_payload(
            "Runway",
            "generate_video",
            "Generate video",
            &giant_schema,
            ToolDetailMode::Auto,
            &[],
        );
        assert!(compact.is_compact);
        assert_eq!(compact.item["detail_mode"], "compact");
        assert!(compact.item["parameters"]["properties"]["model"].get("description").is_none());
        assert!(compact.item["parameters"]["properties"].get("endFrame").is_some());
        assert!(compact.item["documented_fields"].get("model").is_some());

        // Inspect specific field returns 100% untruncated description
        let field_view = build_progressive_tool_payload(
            "Runway",
            "generate_video",
            "Generate video",
            &giant_schema,
            ToolDetailMode::Auto,
            &["model".to_string()],
        );
        assert_eq!(
            field_view.item["field_definitions"]["model"]["description"]
                .as_str()
                .unwrap()
                .len(),
            5000
        );

        // Full detail mode returns 100% raw schema
        let full_view = build_progressive_tool_payload(
            "Runway",
            "generate_video",
            "Generate video",
            &giant_schema,
            ToolDetailMode::Full,
            &[],
        );
        assert!(!full_view.is_compact);
        assert_eq!(
            full_view.item["parameters"]["properties"]["model"]["description"]
                .as_str()
                .unwrap()
                .len(),
            5000
        );
    }

    #[test]
    fn extract_first_paragraph_keeps_complete_semantic_lead() {
        let text = "Turn text into spoken audio and return an MP3.\n\nCOST: 1 credit per 50 chars...";
        assert_eq!(
            extract_first_paragraph(text),
            "Turn text into spoken audio and return an MP3."
        );
    }
}
