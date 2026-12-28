use super::{
    build_chat_request_from_messages, native_tools_available, scoped_tool_config,
    select_tool_call_strategy,
};
use crate::api::assistant_api::{MCPServerWithTools, MCPToolInfo};
use crate::mcp::MCPInfoForAssistant;
use serde_json::json;

#[test]
fn test_missing_parameter_returns_native_error_and_keeps_tools_for_followup() {
    let mut info = MCPInfoForAssistant {
        use_native_toolcall: true,
        dynamic_loading_enabled: true,
        enabled_servers: vec![MCPServerWithTools {
            id: 1,
            name: "Agent".into(),
            summary: String::new(),
            command: Some("aipp:agent".into()),
            is_enabled: true,
            tools: vec![MCPToolInfo {
                id: 1,
                name: "call_mcp_tool".into(),
                description: String::new(),
                parameters: r#"{"type":"object"}"#.into(),
                is_enabled: true,
                is_auto_run: false,
            }],
        }],
    };
    let args = json!({
        "server_name": "操作工具", "tool_name": "write_file",
        "parameters": {"content": "hello"}
    });
    let call = json!({
        "server_name": "Agent", "tool_name": "call_mcp_tool",
        "llm_call_id": "call_write", "parameters": args.to_string()
    });
    let error = "工具执行失败: Missing required parameter: file_path";
    let result = format!("Tool execution completed:\n\nTool Call ID: call_write\nResult:\n{error}");
    let mut history = vec![
        ("user".into(), "写入 hello.txt".into(), vec![]),
        ("response".into(), format!("<!-- MCP_TOOL_CALL:{call} -->"), vec![]),
        ("tool_result".into(), result, vec![]),
    ];

    for followup in [false, true] {
        if followup {
            history.push(("user".into(), "继续".into(), vec![]));
        }
        let native = native_tools_available(&info);
        let config = scoped_tool_config(&info.enabled_servers, native);
        let request = build_chat_request_from_messages(
            &history,
            select_tool_call_strategy(native),
            Some(config),
        )
        .chat_request;
        let tools = request.tools.as_ref().expect("缺参后仍应发送原生工具定义");
        assert_eq!(tools[0].name.as_str(), "Agent__call_mcp_tool");
        let original = request.messages[1].content.tool_calls()[0];
        assert_eq!(original.fn_name, tools[0].name.as_str());
        assert_eq!(original.fn_arguments, args);
        let reply = request.messages[2].content.tool_responses()[0];
        assert_eq!(reply.call_id, original.call_id);
        assert_eq!(reply.content, error);
        if followup {
            assert_eq!(request.messages[3].content.first_text(), Some("继续"));
        }
    }

    info.use_native_toolcall = false;
    assert!(!native_tools_available(&info));
    info.use_native_toolcall = true;
    info.enabled_servers.clear();
    assert!(!native_tools_available(&info));
}
