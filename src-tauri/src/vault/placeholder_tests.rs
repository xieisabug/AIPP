use super::*;
use crate::mcp::builtin_mcp::operation::bash_ops::BashOperations;
use crate::mcp::builtin_mcp::operation::state::OperationState;
use crate::mcp::builtin_mcp::operation::types::{BashProcessStatus, ExecuteBashRequest, GetBashOutputRequest};
use serde_json::json;

const TOKEN: &str = "aipp-fake-token-7f3a91";

fn server(transport: &str, command: Option<&str>, url: Option<&str>) -> MCPServer {
    MCPServer {
        id: 1, name: "测试服务".into(), description: String::new(), transport_type: transport.into(),
        command: command.map(str::to_owned), environment_variables: None, headers: None, url: url.map(str::to_owned),
        timeout: None, is_long_running: false, is_enabled: true, is_builtin: false, is_deletable: true,
        proxy_enabled: false, created_time: String::new(),
    }
}

fn vault_server() -> MCPServer { server("stdio", Some(super::super::tool::COMMAND), None) }

#[test]
fn test_keys_found_anywhere_in_the_arguments() {
    let args = json!({
        "headers": {"Authorization": "Bearer <vault:github_token>"},
        "body": {"people": [{"id": "<vault:id_card>", "phone": "<vault:phone> / <vault:id_card>"}]},
        "count": 3,
    });
    let keys: Vec<String> = keys_in(&args).unwrap().into_iter().collect();
    assert_eq!(keys, vec!["github_token", "id_card", "phone"]);
    assert!(keys_in(&json!({"text": "no placeholders"})).unwrap().is_empty());
    // A typo is never sent literally.
    assert_eq!(keys_in(&json!({"x": "<vault:ID_Card>"})).unwrap_err().code, "invalid_placeholder");
    assert_eq!(keys_in(&json!({"x": "<vault:id_card"})).unwrap_err().code, "invalid_placeholder");
}

#[test]
fn test_instructions_keep_literal_references_only_for_builtin_routes() {
    let memory = json!({"action": "remember", "content": "发布时使用 <vault:deploy_key>"});
    let question = json!({"questions": [{"question": "使用 <vault:deploy_key> 吗？"}]});
    for (command, tool, args) in [
        ("aipp:agent", "butler_memory", memory),
        ("aipp:ui_interaction", "ask_user_question", question),
        ("aipp:agent", "message_bot", json!({"message":"使用 <vault:deploy_key>"})),
        ("aipp:agent", "spawn_task_conversation", json!({"goal":"使用 <vault:deploy_key>"})),
        ("aipp:agent", "task_conversation_operation", json!({"action":"reply_prompt","prompt":"使用 <vault:deploy_key>"})),
        ("aipp:agent", "continue_work", json!({"instruction":"使用 <vault:deploy_key>"})),
        ("aipp:agent", "schedule_task", json!({"action":"create","prompt":"使用 <vault:deploy_key>"})),
        ("aipp:superadmin", "superadmin_execute", json!({"action_id":"schedule.update","args":{"task_prompt":"使用 <vault:deploy_key>"}})),
    ] {
        for transport in ["stdio", "builtin"] {
            let builtin = server(transport, Some(command), None);
            assert!(expandable_arguments(&builtin, tool, &mut args.clone()).is_empty());
            assert_eq!(expandable_arguments(&builtin, "another_tool", &mut args.clone()), vec![&args]);
        }
        let external = server("stdio", Some("external-mcp"), None);
        assert_eq!(expandable_arguments(&external, tool, &mut args.clone()), vec![&args]);
        let remote = server("http", Some(command), Some("https://example.org"));
        assert_eq!(expandable_arguments(&remote, tool, &mut args.clone()), vec![&args]);
    }
}

#[test]
fn test_batch_keeps_task_references_when_another_step_uses_the_same_key() {
    let builtin = server("stdio", Some("aipp:superadmin"), None);
    let reference = "<vault:deploy_key>";
    let mut args = json!({"actions":[
        {"action_id":"schedule.create","args":{"prompt":reference}},
        {"action_id":"task.spawn","args":{"goal":"<vault:future_key>"}},
        {"action_id":"config.set","args":{"value":reference}}
    ]});
    let values = BTreeMap::from([("deploy_key".to_owned(), TOKEN.to_owned())]);
    let mut keys = BTreeSet::new();
    for field in expandable_arguments(&builtin, "superadmin_batch", &mut args) {
        keys.extend(keys_in(field).unwrap());
        substitute_value(field, &values);
    }
    assert_eq!(keys, BTreeSet::from(["deploy_key".to_owned()]));
    assert_eq!(args["actions"][0]["args"]["prompt"], reference);
    assert_eq!(args["actions"][1]["args"]["goal"], "<vault:future_key>");
    assert_eq!(args["actions"][2]["args"]["value"], TOKEN);
}

#[test]
fn test_substitution_keeps_json_valid() {
    let mut args = json!({"note": "a <vault:quote> b", "list": ["<vault:quote>"]});
    let values = BTreeMap::from([("quote".to_string(), "say \"hi\"\nnext".to_string())]);
    substitute_value(&mut args, &values);
    let text = args.to_string();
    let reparsed: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(reparsed["note"], "a say \"hi\"\nnext b");
    assert_eq!(reparsed["list"][0], "say \"hi\"\nnext");
}

#[test]
fn test_prepared_final_result_cleanup_preserves_mcp_content_schema() {
    for secret in ["text", "type", "image", "resource", "t", "ab", "123", "密"] {
        let prepared = test_prepared(&[secret]);
        let raw = json!([{"type":"text", "text":secret}]).to_string();
        // Verify both initial cleanup and the final defense after transport-level cleanup.
        let output = prepared.clean_result(prepared.clean_result(raw));
        let content: Vec<rmcp::model::ContentBlock> = serde_json::from_str(&output).unwrap();
        assert_eq!(content[0].as_text().unwrap().text, "[REDACTED]");
        assert_eq!(prepared.clean(format!("failed: {secret}")), "failed: [REDACTED]");
    }
}

#[test]
fn test_destination_for_each_kind_of_tool() {
    let http = destination(&vault_server(), super::super::tool::REQUEST_TOOL,
        &json!({"method": "post", "url": "https://kyfw.12306.cn/passenger/add?x=<vault:id_card>"})).unwrap();
    assert_eq!(http.kind, "site");
    assert_eq!(http.origin.as_deref(), Some("https://kyfw.12306.cn"));
    assert_eq!(http.label, "网页请求 POST https://kyfw.12306.cn/passenger/add");
    assert!(!http.insecure);
    let plain = destination(&vault_server(), super::super::tool::REQUEST_TOOL, &json!({"url": "http://192.168.1.2:8080/"})).unwrap();
    assert!(plain.insecure);
    // The host must be known when the user approves.
    let hidden = destination(&vault_server(), super::super::tool::REQUEST_TOOL, &json!({"url": "https://<vault:host>/x"}));
    assert_eq!(hidden.unwrap_err().code, "invalid_placeholder");
    assert!(destination(&vault_server(), super::super::tool::LIST_TOOL, &json!({})).is_err());

    let mcp = destination(&server("http", None, Some("https://mcp.example.com/mcp")), "create_issue", &json!({})).unwrap();
    assert_eq!((mcp.kind, mcp.origin.as_deref()), ("site", Some("https://mcp.example.com")));
    assert_eq!(mcp.label, "MCP「测试服务」· https://mcp.example.com");
    let stdio = destination(&server("stdio", Some("npx -y some-server"), None), "run", &json!({})).unwrap();
    assert_eq!((stdio.kind, stdio.label.as_str()), ("local", "本机程序「测试服务」"));
    let shell = destination(&server("stdio", Some("aipp:operation"), None), "execute_bash", &json!({})).unwrap();
    assert_eq!((shell.kind, shell.label.as_str()), ("local", "本机命令"));
    let file = destination(&server("stdio", Some("aipp:operation"), None), "write_file", &json!({})).unwrap();
    assert_eq!(file.label, "本机文件");
}

#[test]
fn test_shell_placeholders_become_environment_references() {
    let vars = BTreeMap::from([("gh".to_string(), env_var("gh"))]);
    let command = r#"curl -H "Authorization: Bearer <vault:gh>" https://api.github.com/user"#;
    assert_eq!(rewrite_command(command, false, &vars).unwrap(),
        r#"curl -H "Authorization: Bearer ${AIPP_VAULT_GH}" https://api.github.com/user"#);
    assert_eq!(rewrite_command(command, true, &vars).unwrap(),
        r#"curl -H "Authorization: Bearer ${env:AIPP_VAULT_GH}" https://api.github.com/user"#);
    assert_eq!(rewrite_command("export T=<vault:gh>", false, &vars).unwrap(), "export T=${AIPP_VAULT_GH}");
    // Single quotes never expand variables.
    assert!(rewrite_command("echo '<vault:gh>'", false, &vars).is_err());
    assert!(rewrite_command("echo 'it''s <vault:gh>'", true, &vars).is_err());
    // An escaped quote does not open a quoted section.
    assert!(rewrite_command(r"echo \'<vault:gh>", false, &vars).is_ok());
    assert!(rewrite_command("echo `'<vault:gh>", true, &vars).is_ok());
    assert!(rewrite_command(r#"echo "it's <vault:gh>""#, false, &vars).is_ok(), "a single quote inside double quotes is literal");
}

#[test]
fn test_command_grant_only_covers_approved_entries_in_the_same_attended_shell_conversation() {
    let mut caller = Caller { assistant_id: Some(1), assistant_name: None, attended: true };
    let shell = server("stdio", Some(OPERATION), None);
    let scope = CommandScope::for_call(Some(77), &caller, &shell, BASH_TOOL).unwrap();
    let item = "command-scope-test";
    scope.grant([(item.into(), 10)].into_iter()).unwrap();
    assert!(scope.allows(item, 10));
    assert!(scope.allows(item, 10), "later calls reuse the grant");
    assert!(!scope.allows("another-entry", 10));
    assert!(!scope.allows(item, 11));
    assert!(!CommandScope::for_call(Some(78), &caller, &shell, BASH_TOOL).unwrap().allows(item, 10));
    assert!(CommandScope::for_call(None, &caller, &shell, BASH_TOOL).is_none());
    assert!(CommandScope::for_call(Some(77), &caller, &shell, "write_file").is_none());
    let stdio = server("stdio", Some("custom-mcp"), None);
    assert!(CommandScope::for_call(Some(77), &caller, &stdio, BASH_TOOL).is_none());
    let http = server("http", Some(OPERATION), Some("https://example.org"));
    assert!(CommandScope::for_call(Some(77), &caller, &http, BASH_TOOL).is_none());
    caller.attended = false;
    assert!(CommandScope::for_call(Some(77), &caller, &shell, BASH_TOOL).is_none());
}

#[test]
fn test_value_typed_by_the_user_is_used_once_without_asking() {
    let item = "00000000-0000-4000-8000-0000000000aa";
    assert!(!take_once(Some(42), item));
    grant_once(42, item);
    assert!(!take_once(Some(43), item), "only in the conversation it was typed for");
    assert!(!take_once(None, item));
    assert!(take_once(Some(42), item));
    assert!(!take_once(Some(42), item), "checking and consuming are one atomic operation");
}

/// Simultaneous calls cannot both skip approval for one freshly entered value.
#[test]
fn test_one_time_grant_has_exactly_one_concurrent_consumer() {
    let item = "00000000-0000-4000-8000-0000000000ab";
    const CALLS: usize = 32;
    let start = Arc::new(std::sync::Barrier::new(CALLS + 1));
    grant_once(44, item);
    let workers: Vec<_> = (0..CALLS).map(|_| {
        let start = start.clone();
        std::thread::spawn(move || {
            start.wait();
            take_once(Some(44), item)
        })
    }).collect();
    start.wait();
    let winners: usize = workers.into_iter().map(|worker| usize::from(worker.join().unwrap())).sum();
    assert_eq!(winners, 1);
    assert!(!take_once(Some(44), item));
}

#[test]
fn test_one_time_grant_expiration_and_other_entries_fail_closed() {
    let item = "00000000-0000-4000-8000-0000000000ac";
    ONCE.lock().unwrap().insert((45, item.into()), Instant::now() - ONCE_TTL);
    assert!(!take_once(Some(45), item));
    assert!(!ONCE.lock().unwrap().contains_key(&(45, item.into())), "expired grants are removed");
    grant_once(45, item);
    assert!(!take_once(Some(45), "another-entry"));
    assert!(take_once(Some(45), item));
    assert!(!take_once(Some(45), item));
    grant_once(45, item);
    assert!(take_once(Some(45), item), "a newly entered value receives its own grant");
}

#[tokio::test]
async fn test_no_placeholder_is_a_passthrough() {
    let prepared = Prepared::default();
    assert_eq!(prepared.parameters("{\"a\":1}"), "{\"a\":1}");
    assert_eq!(prepared.clean(format!("x {TOKEN}")), format!("x {TOKEN}"));
}

fn echo_command() -> &'static str {
    // Without an app handle the operation tool uses the platform default shell.
    if cfg!(target_os = "windows") { r#"Write-Output "value=<vault:gh>""# } else { r#"echo "value=<vault:gh>""# }
}

#[tokio::test]
async fn test_shell_receives_the_value_as_an_environment_variable() {
    let state = OperationState::new();
    let request = ExecuteBashRequest { command: echo_command().into(), description: None, timeout: Some(30_000), run_in_background: Some(false) };
    let response = with_shell(test_shell(&[("gh", TOKEN)]), BashOperations::execute_bash(None, &state, request)).await.unwrap();
    let output = response.output.unwrap();
    // The child receives the value, but foreground output is redacted before truncation.
    assert!(output.contains("value=[REDACTED]"), "{output}");
    assert!(!output.contains(TOKEN));
}

#[tokio::test]
async fn test_background_output_is_redacted_as_it_arrives() {
    let state = OperationState::new();
    let request = ExecuteBashRequest { command: echo_command().into(), description: None, timeout: None, run_in_background: Some(true) };
    let response = with_shell(test_shell(&[("gh", TOKEN)]), BashOperations::execute_bash(None, &state, request)).await.unwrap();
    let bash_id = response.bash_id.unwrap();
    let mut collected = String::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let output = BashOperations::get_bash_output(&state, GetBashOutputRequest { bash_id: bash_id.clone(), filter: None }).await.unwrap();
        collected.push_str(&output.output);
        if output.status != BashProcessStatus::Running || std::time::Instant::now() > deadline { break; }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(collected.contains("value=[REDACTED]"), "{collected}");
    assert!(!collected.contains(TOKEN));
}

#[tokio::test]
async fn test_prepared_redactor_is_scoped_to_invocation() {
    let prepared = Prepared {
        redactor: Some(Arc::new(super::super::executor::redactor_for([TOKEN.to_owned()]))),
        ..Default::default()
    };
    assert!(current_redactor().is_none());
    prepared.run(async {
        assert_eq!(current_redactor().unwrap().clean(TOKEN), "[REDACTED]");
        // A separate, unapproved invocation must not inherit another invocation's secret set.
        Prepared::default().run(async { assert!(current_redactor().is_none()); }).await;
        assert!(current_redactor().is_some());
    }).await;
    assert!(current_redactor().is_none());
}
