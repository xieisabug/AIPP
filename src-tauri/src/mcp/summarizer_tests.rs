use super::{
    build_tool_prompt_entry, classify_provider_error, configured_summary_model,
    is_truncated_stop_reason, parse_summary_response, partition_tool_batches, read_progress,
    salvage_partial_tool_summaries, save_progress, MCPSummaryFailureDetail, MCPSummaryFailureKind,
    MCPSummaryProgressPayload, SummaryBudget,
};
use crate::db::{
    connection::Connection,
    mcp_db::{MCPDatabase, MCPServerTool},
    system_db::FeatureConfig,
};
use genai::chat::StopReason;
use std::collections::HashMap;

fn sample_tool(id: i64, name: &str, desc: &str, params: &str) -> MCPServerTool {
    MCPServerTool {
        id,
        server_id: 1,
        tool_name: name.into(),
        tool_description: Some(desc.into()),
        is_enabled: true,
        is_auto_run: false,
        parameters: Some(params.into()),
    }
}

#[test]
fn test_summary_progress_recovers_interrupted_and_completed_batch() {
    let db = MCPDatabase { conn: Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    assert!(read_progress(&db.conn, false).unwrap().is_none());
    let mut batch = MCPSummaryProgressPayload {
        phase: "progress".into(),
        total: 3,
        completed: 2,
        succeeded: 1,
        failed: 1,
        updated_at: Some("2026-11-15T01:01:01Z".into()),
        failures: vec!["Custom：模型请求超时".into()],
        failure_details: vec![],
        server_name: None,
        message: None,
    };
    save_progress(&db.conn, &batch).unwrap();
    assert_eq!(read_progress(&db.conn, true).unwrap().unwrap().phase, "progress");
    let stopped = read_progress(&db.conn, false).unwrap().unwrap();
    assert_eq!(stopped.phase, "interrupted");
    assert_eq!(stopped.completed, 2);
    batch.phase = "completed".into();
    batch.completed = 3;
    batch.succeeded = 2;
    save_progress(&db.conn, &batch).unwrap();
    let restored = read_progress(&db.conn, false).unwrap().unwrap();
    assert_eq!(restored.phase, "completed");
    assert_eq!((restored.succeeded, restored.failed), (2, 1));
    assert_eq!(restored.failures, batch.failures);
    assert_eq!(restored.updated_at, batch.updated_at);
}

#[test]
fn test_large_tool_schema_preserves_late_fields_without_truncation() {
    let huge_model_doc = "model capability matrix ".repeat(400); // ~9.6KB
    let params = serde_json::json!({
        "type": "object",
        "properties": {
            "model": { "type": "string", "description": huge_model_doc },
            "promptText": { "type": "string", "description": "Prompt text" },
            "duration": { "type": "number", "description": "Duration in seconds" },
            "startFrame": { "type": "object", "properties": { "url": { "type": "string" } } },
            "endFrame": { "type": "object", "properties": { "url": { "type": "string" } } },
            "referenceVideo": { "type": "object", "properties": { "url": { "type": "string" } } }
        },
        "required": ["promptText"]
    })
    .to_string();

    let tool = sample_tool(1, "generate_video", "Generate or edit video", &params);
    let entry = build_tool_prompt_entry(&tool, false);
    let rendered = entry.to_string();

    // Stripped parameter descriptions shrunk ~10KB down to <1KB while preserving every late field.
    assert!(rendered.len() < 1500, "expected compact structural schema, got {} chars", rendered.len());
    assert!(rendered.contains("duration"));
    assert!(rendered.contains("startFrame"));
    assert!(rendered.contains("endFrame"));
    assert!(rendered.contains("referenceVideo"));
}

#[test]
fn test_partition_tool_batches_respects_count_and_token_budget() {
    let tools: Vec<MCPServerTool> = (0..25)
        .map(|i| sample_tool(i, &format!("tool_{i}"), &"a".repeat(800), r#"{"type":"object"}"#))
        .collect();
    let budget = SummaryBudget {
        max_batch_input_tokens: 4_000,
        max_tools_per_batch: 10,
        max_output_tokens: 4_096,
    };
    let batches = partition_tool_batches(&tools, budget, 300);
    assert!(batches.len() >= 3);
    assert_eq!(batches.iter().map(Vec::len).sum::<usize>(), 25);
    assert!(batches.iter().all(|b| b.len() <= 10));
}

#[test]
fn test_salvage_partial_tool_summaries_rescues_completed_entries_from_truncated_json() {
    let truncated = r#"
    {
      "tool_summaries": [
        {"tool_name": "generate_video", "summary": "生成或编辑视频，支持时长和首尾帧控制"},
        {"tool_name": "generate_image", "summary": "根据文本或参考图生成图片"},
        {"tool_name": "generate_speech", "summary": "将文本转换为语音并输出 MP3，支持多种"#;

    assert!(parse_summary_response(truncated).is_none());
    let salvaged = salvage_partial_tool_summaries(truncated);
    assert_eq!(salvaged.get("generate_video"), Some("生成或编辑视频，支持时长和首尾帧控制"));
    assert_eq!(salvaged.get("generate_image"), Some("根据文本或参考图生成图片"));
    assert!(salvaged.get("generate_speech").is_none());
}

#[test]
fn test_parse_summary_response_handles_think_block_and_normalization_collisions() {
    let raw = r#"<think>分析工具 {a: 1}</think>
    {
      "tool_summaries": [
        {"tool_name": "v1_run", "summary": "执行 v1 下划线版"},
        {"tool_name": "v1-run", "summary": "执行 v1 短横线版"},
        {"tool_name": "GetUser", "summary": "查询用户信息"}
      ]
    }"#;

    let parsed = parse_summary_response(raw).expect("should parse despite think block");
    assert_eq!(parsed.get("v1_run"), Some("执行 v1 下划线版"));
    assert_eq!(parsed.get("v1-run"), Some("执行 v1 短横线版"));
    // Ambiguous normalized name `v1run` must not misassign to either collided tool.
    assert!(parsed.get("v1run").is_none());
    // Unambiguous normalized fallback still works.
    assert_eq!(parsed.get("get_user"), Some("查询用户信息"));
}

#[test]
fn test_configured_summary_model_works_without_global_dynamic_switch() {
    let mut cfg: HashMap<String, HashMap<String, FeatureConfig>> = HashMap::new();
    let mut exp = HashMap::new();
    exp.insert(
        "dynamic_mcp_loading_enabled".into(),
        FeatureConfig {
            id: None,
            feature_code: "experimental".into(),
            key: "dynamic_mcp_loading_enabled".into(),
            value: "false".into(),
            data_type: "string".into(),
            description: None,
        },
    );
    let mut conv = HashMap::new();
    conv.insert(
        "default_light_model".into(),
        FeatureConfig {
            id: None,
            feature_code: "conversation_summary".into(),
            key: "default_light_model".into(),
            value: "gemini-2.5-flash%%3".into(),
            data_type: "string".into(),
            description: None,
        },
    );
    cfg.insert("experimental".into(), exp);
    cfg.insert("conversation_summary".into(), conv);

    assert_eq!(
        configured_summary_model(&cfg),
        Some(("gemini-2.5-flash".into(), 3))
    );
}

#[test]
fn test_error_classification_and_diagnostic_formatting() {
    assert_eq!(
        classify_provider_error("HTTP 400: maximum context length exceeded (256000 tokens)"),
        MCPSummaryFailureKind::ContextOverflow
    );
    assert_eq!(
        classify_provider_error("401 Unauthorized: invalid_api_key"),
        MCPSummaryFailureKind::AuthOrModelError
    );
    assert!(is_truncated_stop_reason(Some(&StopReason::from("length".to_string()))));
    assert!(!is_truncated_stop_reason(Some(&StopReason::Completed("stop".into()))));

    let detail = MCPSummaryFailureDetail {
        server_id: 18,
        server_name: "Runway".into(),
        model_code: "qwen3-flash".into(),
        provider_id: 2,
        batch_index: 1,
        batch_total: 5,
        batch_tool_count: 12,
        server_total_tools: 60,
        succeeded_tools: 8,
        failure_kind: MCPSummaryFailureKind::OutputTruncated,
        estimated_input_tokens: 7200,
        prompt_tokens: Some(7450),
        completion_tokens: Some(4096),
        reasoning_tokens: Some(2100),
        total_tokens: Some(11546),
        stop_reason: Some("length".into()),
        missing_tools: vec!["generate_video".into(), "edit_video".into()],
        raw_error: "输出截断".into(),
    };
    let line = detail.format_summary_line();
    assert!(line.contains("批次 1/5"));
    assert!(line.contains("本批 12 工具"));
    assert!(line.contains("实际输入 7450 / 输出 4096(思考 2100)"));
    assert!(line.contains("stop_reason=length"));
    assert!(line.contains("generate_video"));
}
