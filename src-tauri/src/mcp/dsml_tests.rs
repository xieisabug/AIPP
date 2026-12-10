use super::*;
use serde_json::json;

fn mapping() -> ToolNameMapping {
    ["get_assistant_details", "call_mcp_tool", "load_mcp_tool", "butler_memory"].into_iter()
        .map(|name| (format!("agent__{name}"), ("Agent 工具".into(), name.into())))
        .collect()
}

fn block(marker: &str, name: &str, parameters: &str) -> String {
    format!("<{marker} calls>\n<{marker} invoke name=\"{name}\">\n{parameters}\n</{marker} invoke>\n</{marker} calls>")
}

const DETAILS: &str = r#"<｜DSML｜ parameter name="assistant_id" string="false">60</｜DSML｜ parameter>
<｜DSML｜ parameter name="sections" string="false">["tools"]</｜DSML｜ parameter>"#;

#[test]
fn recovers_all_four_local_shapes_preserving_values() {
    let cases = [
        ("｜DSML｜", "get_assistant_details", DETAILS, json!({"assistant_id":60,"sections":["tools"]})),
        ("｜DSML｜", "call_mcp_tool", r#"<｜DSML｜ parameter name="server_name" string="true">操作工具</｜DSML｜ parameter>
<｜DSML｜ parameter name="tool_name" string="true">write_file</｜DSML｜ parameter>
<｜DSML｜ parameter name="parameters" string="false">{"file_path":"C:\\Example Files\\test.py","content":"line 1\nline <x>"}</｜DSML｜ parameter>"#,
            json!({"server_name":"操作工具","tool_name":"write_file","parameters":{"file_path":r"C:\Example Files\test.py","content":"line 1\nline <x>"}})),
        ("｜｜DSML｜｜", "load_mcp_tool", r#"<names>["操作工具::read_file","操作工具::list_directory"]</names>"#,
            json!({"names":["操作工具::read_file","操作工具::list_directory"]})),
        ("｜｜DSML｜｜", "butler_memory", r#"<｜｜DSML｜｜ parameter name="action" string="true">remember</｜｜DSML｜｜ parameter>
<｜｜DSML｜｜ parameter name="content" string="true">  New York
第二行  </｜｜DSML｜｜ parameter>"#, json!({"action":"remember","content":"  New York\n第二行  "})),
    ];
    for (marker, name, params, expected) in cases {
        let mut text = format!("正在查询。\n\n{}", block(marker, name, params));
        let mut calls = Vec::new();
        recover(&mut text, &mut calls, &mapping()).unwrap();
        assert_eq!(text, "正在查询。\n\n");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].fn_name, format!("agent__{name}"));
        assert_eq!(calls[0].fn_arguments, expected);
    }
}

#[test]
fn prompt_mode_resolves_only_enabled_tools_without_sending_schemas() {
    use crate::api::ai::conversation::{build_chat_request_from_messages, ToolCallStrategy};
    use crate::api::ai_api::scoped_tool_config;
    use crate::api::assistant_api::{MCPServerWithTools, MCPToolInfo};

    let tool = MCPToolInfo {
        id: 1, name: "get_assistant_details".into(), is_enabled: true, is_auto_run: false,
        description: String::new(), parameters: r#"{"type":"object"}"#.into(),
    };
    let disabled = MCPToolInfo { id: 2, name: "hidden".into(), is_enabled: false, ..tool.clone() };
    let server = MCPServerWithTools {
        id: 1, name: "Agent 工具".into(), command: Some("aipp:agent".into()),
        summary: String::new(), is_enabled: true, tools: vec![tool, disabled],
    };
    let config = scoped_tool_config(&[server], false);
    let request = build_chat_request_from_messages(&[], ToolCallStrategy::NonNative, Some(config));
    assert!(request.chat_request.tools.is_none());
    let mut calls = Vec::new();
    recover(&mut block("｜DSML｜", "get_assistant_details", DETAILS), &mut calls, &request.tool_name_mapping).unwrap();
    assert_eq!(calls.len(), 1);
    assert!(!request.tool_name_mapping.values().any(|(_, name)| name == "hidden"));
}

#[test]
fn variations_in_tag_spacing_and_pipe_width_are_local_to_syntax() {
    let original = block("｜DSML｜", "get_assistant_details", DETAILS);
    let variants = [
        original.replace("｜ ", "｜").replace("calls>", "tool_calls>"),
        original.replace("｜DSML｜", " | D S M L |　").replace("invoke", "i n v o k e")
            .replace("parameter", "p a r a m e t e r").replace("name=", "n a m e=")
            .replace("string=", "s t r i n g=").replace("=", " \n =\t")
            .replace("</", "<  / ").replace("calls>", "c a l l s　>"),
        original.replace("｜DSML｜", "| | DSML | |").replace('"', "'")
            .replace("['tools']", "[\"tools\"]"),
    ];
    for mut text in variants {
        let mut calls = Vec::new();
        recover(&mut text, &mut calls, &mapping()).unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].fn_arguments, json!({"assistant_id":60,"sections":["tools"]}));
    }
}

#[test]
fn examples_and_native_calls_do_not_execute_again() {
    let source = block("｜DSML｜", "get_assistant_details", DETAILS);
    for mut text in [
        format!("~~~text\n{source}\n~~~"),
        format!("\x60\x60\x60\n{source}"),
        format!("\x60{source}\x60"),
        source.lines().map(|s| format!("> {s}\n")).collect(),
        format!("{source}\n这是一个格式示例。"),
    ] {
        let original = text.clone();
        let mut calls = Vec::new();
        recover(&mut text, &mut calls, &mapping()).unwrap();
        assert!(calls.is_empty());
        assert_eq!(text, original);
    }
    let mut calls = Vec::new();
    recover(&mut source.clone(), &mut calls, &mapping()).unwrap();
    recover(&mut source.clone(), &mut calls, &mapping()).unwrap();
    assert_eq!(calls.len(), 1);
}

#[test]
fn validates_the_entire_block_and_scopes_before_dispatch() {
    let original = block("｜DSML｜", "get_assistant_details", DETAILS);
    let multiple = original.replace("</｜DSML｜ calls>", "<｜DSML｜ invoke name='load_mcp_tool'><names>[\"abc\"]</names></｜DSML｜ invoke></｜DSML｜ calls>");
    let mut calls = Vec::new();
    recover(&mut multiple.clone(), &mut calls, &mapping()).unwrap();
    assert_eq!(calls.len(), 2);
    assert_ne!(calls[0].call_id, calls[1].call_id);
    let mut ambiguous = mapping();
    ambiguous.insert("other__load_mcp_tool".into(), ("Other".into(), "load_mcp_tool".into()));
    for (mut bad, allowed) in [
        (multiple.clone(), ambiguous),
        (multiple.replace("load_mcp_tool", "unavailable"), mapping()),
        (original.replace(">60<", ">broken-json<"), mapping()),
        (original.replace("</｜DSML｜ calls>", ""), mapping()),
        (original.replace("sections", "assistant_id"), mapping()),
    ] {
        let before = bad.clone();
        let mut calls = Vec::new();
        assert!(recover(&mut bad, &mut calls, &allowed).is_err());
        assert!(calls.is_empty());
        assert_eq!(bad, before);
    }
}

#[test]
fn dsml_failure_locates_unexecuted_step_without_echoing_values() {
    let name = "superadmin_catalog";
    let key = [("admin__catalog".into(), ("SuperAdmin".into(), name.into()))].into();
    for (body, detail) in [
        ("<query>private text</query>", "读到 XML 标签 <query>"),
        ("<｜DSML｜ parameter name='limit' string='false'>private text</｜DSML｜ parameter>", "参数 limit 的 JSON 无效"),
        ("<｜DSML｜ parameter name='limit'>25</｜DSML｜ parameter>", "参数 limit 缺少 string 类型标记"),
        ("<｜DSML｜ parameter name='query' string='true'>private text", "参数 query 缺少 parameter 结束标签"),
        ("<｜DSML｜ parameter name='query' string='true'>private text<｜DSML｜ parameter name='limit' string='false'>25</｜DSML｜ parameter>", "参数 query 缺少 parameter 结束标签"),
    ] {
        let mut calls = Vec::new();
        let mut text = block("｜DSML｜", name, body);
        let reason = recover(&mut text, &mut calls, &key).unwrap_err();
        assert!(reason.contains(name) && reason.contains(detail), "{reason}");
        assert!(!reason.contains("private text"));
        let tags = diagnostic_tags(&text);
        assert_eq!(tags.first().unwrap(), "<｜DSML｜ calls");
        assert!(tags.iter().all(|tag| !tag.contains("private") && !tag.contains("name=")));
        assert!(calls.is_empty());
    }
    let mut corrected = block("｜DSML｜", name, "<｜DSML｜ parameter name='limit' string='false'>25</｜DSML｜ parameter>");
    let mut calls = Vec::new();
    recover(&mut corrected, &mut calls, &key).unwrap();
    assert_eq!(calls[0].fn_arguments, json!({"limit":25}));
}
