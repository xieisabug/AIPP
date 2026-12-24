use super::*;
use crate::db::assistant_db::{Assistant, AssistantModel, AssistantModelConfig};
use serde_json::json;
use std::cell::Cell;

// These fixtures call the same selection, native config extraction and MCP
// signature finalization as prepare_config. Only provider reads/tool payload
// inputs are supplied; no Wry runtime, file database or native CLI is started.
struct Fixture {
    assistant: AssistantDetail,
    override_model_id: Option<String>,
    overrides: Option<HashMap<String, serde_json::Value>>,
    features: HashMap<String, HashMap<String, FeatureConfig>>,
}

impl Fixture {
    fn new() -> Self {
        Self {
            assistant: AssistantDetail {
                type_revision: None,
                assistant: Assistant {
                    id: 7, name: "test agent".into(), description: None,
                    assistant_type: Some(4), is_addition: false, created_time: String::new(),
                },
                model: vec![AssistantModel {
                    id: 11, assistant_id: 7, provider_id: 1,
                    model_code: "configured-model".into(), alias: String::new(),
                }],
                model_configs: Vec::new(), prompts: Vec::new(), prompt_params: Vec::new(),
                mcp_configs: Vec::new(), mcp_tool_configs: Vec::new(),
            },
            override_model_id: None, overrides: None, features: HashMap::new(),
        }
    }

    fn request(&self) -> AgentTurnRequest<'_> {
        AgentTurnRequest { source_message_id: None, native_butler_role: None,
            assistant: &self.assistant, conversation_id: 42,
            prompt: "runtime".into(), display_prompt: "display".into(),
            override_model_id: self.override_model_id.clone(), overrides: &self.overrides,
            feature_configs: &self.features, messages: &[],
        }
    }

    fn overrides(&mut self, values: &[(&str, &str)]) {
        self.overrides = Some(values.iter().map(|(key, value)| ((*key).into(), json!(value))).collect());
    }

    fn prepare(&self, api_type: &str, configs: Vec<LLMProviderConfig>) -> Result<PreparedAgentSession, AppError> {
        let selected = load_agent_provider(&self.assistant, self.override_model_id.as_deref(), |_| {
            Ok((api_type.into(), configs))
        })?;
        prepare_selected_config(&self.request(), &selected, Vec::new())
    }
}

fn provider_config(name: &str, value: &str) -> LLMProviderConfig {
    LLMProviderConfig {
        id: 1, llm_provider_id: 2, name: name.into(), value: value.into(),
        append_location: String::new(), is_addition: false,
    }
}

fn model_config(name: &str, value: &str) -> AssistantModelConfig {
    AssistantModelConfig {
        id: 1, assistant_id: 7, assistant_model_id: 11,
        name: name.into(), value: Some(value.into()), value_type: "string".into(),
    }
}

fn provider_configs() -> Vec<LLMProviderConfig> {
    vec![provider_config("acp_cli_command", "test-acp")]
}

#[test]
fn test_butler_context_native_preparation_keeps_role_separate_from_user_input() {
    let fixture = Fixture::new();
    for api in ["codex_app_server", "anthropic", "acp"] {
        let selected = load_agent_provider(&fixture.assistant, None, |_| Ok((api.into(), provider_configs()))).unwrap();
        let mut request = fixture.request();
        for role in [None, Some("管家角色约定")] {
            request.native_butler_role = role.map(str::to_owned);
            let prepared = prepare_selected_config(&request, &selected, vec![]).unwrap();
            let instructions = match prepared {
                PreparedAgentSession::Codex(c) => c.developer_instructions,
                PreparedAgentSession::Claude(c) => c.butler_instructions,
                PreparedAgentSession::Acp(c) => c.butler_instructions,
            };
            assert_eq!(instructions.as_deref(), role);
            assert_eq!(request.prompt, "runtime");
        }
    }
}

fn signature(config: &PreparedAgentSession) -> &str {
    match config {
        PreparedAgentSession::Acp(config) => &config.session_signature,
        PreparedAgentSession::Codex(config) => &config.session_signature,
        PreparedAgentSession::Claude(config) => &config.session_signature,
    }
}

#[test]
fn test_launch_args_per_turn_selection_keeps_arguments_on_the_bound_provider() {
    let mut fixture = Fixture::new();
    fixture.assistant.model_configs.push(model_config("acp_additional_args", "--example value"));
    for (provider, expected) in [(1, vec!["--example", "value"]), (2, vec![])] {
        fixture.override_model_id = Some(format!("other-model%%{provider}"));
        for api in ["claude_sdk", "codex_app_server", "acp"] {
            let actual = match fixture.prepare(api, provider_configs()).unwrap() {
                PreparedAgentSession::Claude(config) => config.additional_args,
                PreparedAgentSession::Codex(config) => config.additional_args,
                PreparedAgentSession::Acp(config) => config.additional_args,
            };
            assert_eq!(actual, expected, "{api} provider {provider}");
        }
    }
}

#[test]
fn test_launch_args_claude_native_and_legacy_change_session_identity() {
    for api in ["claude_sdk", "acp"] {
        let mut fixture = Fixture::new();
        let providers = vec![provider_config("acp_cli_command", "claude")];
        let mut initial = fixture.prepare(api, providers.clone()).unwrap();
        initial.finalize_mcp_tools("[]".into());
        fixture.assistant.model_configs.push(model_config("acp_additional_args", r#"--debug-file "my folder/debug.log""#));
        let mut changed = fixture.prepare(api, providers).unwrap();
        changed.finalize_mcp_tools("[]".into());
        assert_ne!(signature(&initial), signature(&changed));
        let PreparedAgentSession::Claude(config) = changed else { panic!("expected native Claude") };
        assert_eq!(config.additional_args, ["--debug-file", "my folder/debug.log"]);
    }
}

fn model(config: &PreparedAgentSession) -> Option<&str> {
    match config {
        PreparedAgentSession::Acp(config) => config.model.as_deref(),
        PreparedAgentSession::Codex(config) => config.model.as_deref(),
        PreparedAgentSession::Claude(config) => config.model.as_deref(),
    }
}

#[test]
fn test_prepare_override_selects_provider_and_model_for_each_driver() {
    for (api_type, expected) in [
        ("acp", AgentSessionKind::Acp),
        ("codex_app_server", AgentSessionKind::Codex),
        ("anthropic", AgentSessionKind::Claude),
    ] {
        let mut fixture = Fixture::new();
        fixture.override_model_id = Some(" override-model %%2".into());
        let calls = Cell::new(0);
        let selected = load_agent_provider(&fixture.assistant, fixture.override_model_id.as_deref(), |id| {
            calls.set(calls.get() + 1);
            assert_eq!(id, 2, "must not read the configured default provider 1");
            Ok((api_type.into(), provider_configs()))
        }).unwrap();
        assert_eq!(calls.get(), 1);
        assert_eq!(selected.provider_id, 2);
        assert_eq!(selected.kind, expected);
        let prepared = prepare_selected_config(&fixture.request(), &selected, Vec::new()).unwrap();
        assert_eq!(prepared.kind(), expected);
        assert_eq!(model(&prepared), Some("override-model"));
    }
}

#[test]
fn test_prepare_invalid_override_fails_before_provider_lookup() {
    let fixture = Fixture::new();
    for invalid in ["bad", "model%%0", "model%%-1", "%%2", "  %%2", "model%%x", "model%%2%%3"] {
        let calls = Cell::new(0);
        let error = load_agent_provider(&fixture.assistant, Some(invalid), |_| {
            calls.set(calls.get() + 1);
            Ok(("codex_app_server".into(), Vec::new()))
        }).err().unwrap().to_string();
        assert!(error.contains(invalid));
        assert!(error.contains("格式无效"));
        assert!(error.contains("未回退"));
        assert_eq!(calls.get(), 0, "invalid selection must fail before database/MCP/actor work");
    }
}

#[test]
fn test_prepare_absent_or_blank_override_preserves_default_selection() {
    let fixture = Fixture::new();
    for override_id in [None, Some(""), Some("  ")] {
        let selected = load_agent_provider(&fixture.assistant, override_id, |id| {
            assert_eq!(id, 1);
            Ok(("codex_app_server".into(), Vec::new()))
        }).unwrap();
        assert_eq!(selected.model_override, None);
        let prepared = prepare_selected_config(&fixture.request(), &selected, Vec::new()).unwrap();
        assert_eq!(model(&prepared), Some("configured-model"));
    }
}

#[test]
fn test_prepare_provider_selection_preserves_legacy_config_precedence() {
    let mut fixture = Fixture::new();
    fixture.assistant.model_configs.push(model_config("acp_provider", "3"));
    for (model_provider_id, expected) in [(1, 1), (0, 3)] {
        fixture.assistant.model[0].provider_id = model_provider_id;
        let selected = load_agent_provider(&fixture.assistant, None, |id| {
            assert_eq!(id, expected);
            Ok(("acp".into(), provider_configs()))
        }).unwrap();
        assert_eq!(selected.provider_id, expected);
    }
}

#[test]
fn test_prepare_missing_provider_fails_without_lookup() {
    let mut fixture = Fixture::new();
    fixture.assistant.model.clear();
    let error = load_agent_provider(&fixture.assistant, None, |_| {
        panic!("an unconfigured assistant must not look up another provider")
    }).err().unwrap().to_string();
    assert!(error.contains("尚未配置模型提供商"));
}

#[test]
fn test_prepare_provider_read_failure_preserves_error_without_default_retry() {
    let fixture = Fixture::new();
    let calls = Cell::new(0);
    let error = load_agent_provider(&fixture.assistant, Some("override-model%%99"), |id| {
        calls.set(calls.get() + 1);
        assert_eq!(id, 99);
        Err(AppError::ProviderError("provider 99 config read failed: SQLite test failure".into()))
    }).err().unwrap();
    assert!(matches!(error, AppError::ProviderError(ref reason) if reason == "provider 99 config read failed: SQLite test failure"));
    assert_eq!(calls.get(), 1);
}

#[test]
fn test_prepare_unsupported_provider_never_uses_default_driver() {
    let fixture = Fixture::new();
    let error = load_agent_provider(&fixture.assistant, Some("override-model%%2"), |id| {
        assert_eq!(id, 2);
        Ok(("openai".into(), provider_configs()))
    }).err().unwrap().to_string();
    assert!(error.contains("unsupported provider API type 'openai'"));
    assert!(error.contains("no fallback"));
}

#[test]
fn test_prepare_codex_applies_supported_turn_overrides() {
    for (key, supported) in [
        ("approval_policy", CODEX_APPROVAL_POLICIES),
        ("sandbox", CODEX_SANDBOX_MODES),
        ("collaboration_mode", &["default", "plan"][..]),
    ] {
        for value in supported {
            let mut fixture = Fixture::new();
            fixture.overrides(&[(key, value), ("reasoning_effort", "high")]);
            let PreparedAgentSession::Codex(config) = fixture.prepare("codex_app_server", Vec::new()).unwrap() else {
                panic!("expected Codex");
            };
            let actual = match key {
                "approval_policy" => config.approval_policy.as_deref(),
                "sandbox" => config.sandbox.as_deref(),
                _ => config.collaboration_mode.as_deref(),
            };
            assert_eq!(actual, Some(*value));
            assert_eq!(config.reasoning_effort.as_deref(), Some("high"));
        }
    }
}

#[test]
fn test_prepare_codex_rejects_invalid_turn_modes_and_permissions() {
    for (key, reason) in [
        ("approval_policy", "审批策略"), ("sandbox", "沙箱模式"), ("collaboration_mode", "协作模式"),
    ] {
        let mut fixture = Fixture::new();
        fixture.overrides(&[(key, "unsupported")]);
        let error = fixture.prepare("codex_app_server", Vec::new()).err().unwrap().to_string();
        assert!(error.contains(reason));
        assert!(error.contains("unsupported"));
    }
}

#[test]
fn test_claude_permission_mode_validates_turn_overrides() {
    let mut fixture = Fixture::new();
    for mode in ["default", "acceptEdits", "auto", "bypassPermissions", "dontAsk", "plan"] {
        fixture.overrides(&[("permission_mode", mode), ("claude_effort", "high")]);
        let PreparedAgentSession::Claude(config) = fixture.prepare("claude_sdk", Vec::new()).unwrap() else {
            panic!("expected Claude");
        };
        assert_eq!(config.turn_permission_mode.as_deref(), Some(mode));
        assert_eq!(config.effort.as_deref(), Some("high"));
    }
    fixture.overrides(&[("permission_mode", "unknown")]);
    let error = fixture.prepare("claude_sdk", Vec::new()).err().unwrap().to_string();
    assert!(error.contains("Claude Code 不支持权限模式：unknown"));
}

#[test]
fn test_prepare_claude_default_sentinels_clear_model_and_effort() {
    for from_override in [false, true] {
        let mut fixture = Fixture::new();
        fixture.assistant.model_configs.push(model_config("claude_effort", "high"));
        if from_override {
            fixture.override_model_id = Some(format!("{CLAUDE_CODE_DEFAULT_MODEL}%%2"));
        } else {
            fixture.assistant.model[0].model_code = CLAUDE_CODE_DEFAULT_MODEL.into();
        }
        fixture.overrides(&[("claude_effort", "default")]);
        let selected = load_agent_provider(&fixture.assistant, fixture.override_model_id.as_deref(), |_| {
            Ok(("claude_sdk".into(), Vec::new()))
        }).unwrap();
        let choices = vec![AcpSessionConfigChoicePayload {
            value: "listed-model".into(), name: "Listed model".into(),
            description: Some("provider choice".into()), group_name: None,
        }];
        let PreparedAgentSession::Claude(config) = prepare_selected_config(&fixture.request(), &selected, choices).unwrap() else {
            panic!("expected Claude");
        };
        assert_eq!(config.model, None);
        assert_eq!(config.effort, None);
        assert_eq!(config.model_choices.len(), 1);
        assert_eq!(config.model_choices[0].value, "listed-model");
        assert_eq!(config.model_choices[0].description.as_deref(), Some("provider choice"));
    }
}

#[test]
fn test_prepare_provider_config_and_assistant_environment_are_preserved() {
    for api_type in ["acp", "codex_app_server", "claude_sdk"] {
        let mut fixture = Fixture::new();
        fixture.assistant.model_configs = vec![
            model_config("acp_env_vars", "SHARED=assistant\nASSISTANT_ONLY=kept"),
            model_config("acp_working_directory", "/test/assistant"),
        ];
        let mut configs = provider_configs();
        configs.extend([
            provider_config("acp_env_vars", "SHARED=provider\nPROVIDER_ONLY=kept"),
            provider_config("acp_working_directory", "/test/provider"),
        ]);
        let prepared = fixture.prepare(api_type, configs).unwrap();
        let (env, cwd) = match &prepared {
            PreparedAgentSession::Acp(config) => (&config.env_vars, &config.working_directory),
            PreparedAgentSession::Codex(config) => (&config.env_vars, &config.working_directory),
            PreparedAgentSession::Claude(config) => (&config.env_vars, &config.working_directory),
        };
        assert_eq!(env.get("SHARED").map(String::as_str), Some("assistant"));
        assert_eq!(env.get("PROVIDER_ONLY").map(String::as_str), Some("kept"));
        assert_eq!(env.get("ASSISTANT_ONLY").map(String::as_str), Some("kept"));
        assert_eq!(cwd, &std::path::PathBuf::from("/test/assistant"));
    }
}

#[test]
fn test_native_agent_proxy_applies_when_enabled_and_preserves_acp_effort() {
    let mut fixture = Fixture::new();
    fixture.overrides(&[("reasoning_effort", " high ")]);
    fixture.features.insert("network_config".into(), HashMap::from([("network_proxy".into(), FeatureConfig {
        id: None, feature_code: "network_config".into(), key: "network_proxy".into(),
        value: "http://proxy.test:8080".into(), data_type: "string".into(), description: None,
    })]));
    for enabled in [false, true] {
        let mut configs = provider_configs();
        configs.push(provider_config("proxy_enabled", if enabled { "true" } else { "false" }));
        for driver in ["codex_app_server", "claude_sdk"] {
            let prepared = fixture.prepare(driver, configs.clone()).unwrap();
            let env = match prepared {
                PreparedAgentSession::Codex(config) => config.env_vars,
                PreparedAgentSession::Claude(config) => config.env_vars,
                _ => panic!("unexpected driver"),
            };
            assert_eq!(env.get("HTTPS_PROXY").map(String::as_str), enabled.then_some("http://proxy.test:8080"));
        }
        let PreparedAgentSession::Acp(config) = fixture.prepare("acp", configs).unwrap() else {
            panic!("expected ACP");
        };
        assert_eq!(config.thought_level.as_deref(), Some("high"));
        assert_eq!(config.env_vars.get("HTTP_PROXY").map(String::as_str), enabled.then_some("http://proxy.test:8080"));
    }
}

#[test]
fn test_prepare_missing_acp_cli_is_an_error_without_driver_fallback() {
    let error = Fixture::new().prepare("acp", Vec::new()).err().unwrap().to_string();
    assert!(error.contains("没有拿到有效的 provider CLI 配置"));
}

#[test]
fn test_codex_composer_choices_survive_omitted_followup_but_not_a_changed_configuration() {
    let prepare = |fixture: &Fixture, tools: &str| {
        let mut prepared = fixture.prepare("codex_app_server", vec![]).unwrap();
        prepared.finalize_mcp_tools(tools.into());
        let PreparedAgentSession::Codex(config) = prepared else { panic!("expected Codex") };
        config
    };
    let mut first = Fixture::new();
    first.overrides(&[("approval_policy", "never"), ("sandbox", "read-only"), ("collaboration_mode", "plan")]);
    let launch = prepare(&first, "[]");
    let continuation = launch.continuation_signature();
    let accepts = |next: &CodexAppServerConfig| next.matches_session(&launch.session_signature, continuation.as_deref());
    let mut followup = Fixture::new();
    assert!(accepts(&prepare(&followup, "[]")));
    assert!(!accepts(&prepare(&followup, "[1]")));
    followup.assistant.model_configs.push(model_config("codex_sandbox", "read-only"));
    assert!(!accepts(&prepare(&followup, "[]")));
    let mut explicit = Fixture::new();
    explicit.overrides(&[("approval_policy", "on-request")]);
    assert!(!accepts(&prepare(&explicit, "[]")));
}

#[test]
fn test_prepare_mcp_finalization_refreshes_each_native_signature_after_overrides() {
    let payload = r#"[{"server_id":7,"tools":[{"tool_name":"read"}]}]"#;
    for api_type in ["acp", "codex_app_server", "claude_sdk"] {
        let mut fixture = Fixture::new();
        fixture.override_model_id = Some("override-model%%2".into());
        fixture.overrides(&[
            ("reasoning_effort", "high"), ("claude_effort", "high"),
            ("approval_policy", "never"), ("sandbox", "read-only"),
            ("collaboration_mode", "plan"), ("permission_mode", "plan"),
        ]);
        let mut prepared = fixture.prepare(api_type, provider_configs()).unwrap();
        let initial = signature(&prepared).to_string();
        prepared.finalize_mcp_tools(payload.into());
        let finalized = signature(&prepared).to_string();
        assert_ne!(finalized, initial);
        assert!(finalized.contains("override-model"));
        assert!(finalized.contains("high"));
        match &prepared {
            PreparedAgentSession::Codex(config) => {
                assert_eq!(config.selected_mcp_tools_payload, payload);
                let signed: serde_json::Value = serde_json::from_str(&finalized).unwrap();
                assert_eq!(signed["selected_mcp"], payload);
                assert_eq!(signed["approval"], "never");
                assert_eq!(signed["sandbox"], "read-only");
                assert_eq!(signed["collaboration_mode"], "plan");
            }
            PreparedAgentSession::Claude(config) => {
                assert_eq!(config.selected_mcp_tools_payload, payload);
                let signed: serde_json::Value = serde_json::from_str(&finalized).unwrap();
                assert_eq!(signed["selected_mcp"], payload);
                assert!(signed.get("permission_mode").is_none());
                assert_eq!(config.turn_permission_mode.as_deref(), Some("plan"));
            }
            PreparedAgentSession::Acp(config) => {
                assert_eq!(config.selected_mcp_tools_payload, payload);
                assert!(finalized.contains(payload));
            }
        }
        prepared.finalize_mcp_tools(payload.into());
        assert_eq!(signature(&prepared), finalized);
        prepared.finalize_mcp_tools("[]".into());
        assert_ne!(signature(&prepared), finalized);
    }
}

#[test]
fn test_prepare_builtin_schema_preserves_normalized_persisted_modes() {
    let config = Fixture::new().prepare("codex_app_server", vec![
        provider_config("codex_approval_policy", " on-request "),
        provider_config("codex_sandbox", " read-only "),
    ]).unwrap();
    let PreparedAgentSession::Codex(config) = config else { panic!("expected Codex"); };
    assert_eq!(config.approval_policy.as_deref(), Some("on-request"));
    assert_eq!(config.sandbox.as_deref(), Some("read-only"));
}

#[test]
fn test_prepare_builtin_schema_validates_effective_assistant_override_not_provider_default() {
    let mut fixture = Fixture::new();
    fixture.assistant.model_configs.extend([
        model_config("codex_approval_policy", " on-request "),
        model_config("codex_sandbox", " read-only "),
    ]);
    let config = fixture.prepare("codex_app_server", vec![
        provider_config("codex_approval_policy", "invalid-old-default"),
        provider_config("codex_sandbox", "invalid-old-default"),
    ]).unwrap();
    let PreparedAgentSession::Codex(config) = config else { panic!("expected Codex"); };
    assert_eq!(config.approval_policy.as_deref(), Some("on-request"));
    assert_eq!(config.sandbox.as_deref(), Some("read-only"));
}

#[test]
fn test_prepare_native_signature_isolates_identical_config_provider_instances() {
    for api_type in ["acp", "codex_app_server", "claude_sdk"] {
        let mut fixture = Fixture::new();
        let mut first = fixture.prepare(api_type, provider_configs()).unwrap();
        first.finalize_mcp_tools("[]".into());
        fixture.override_model_id = Some("configured-model%%2".into());
        let mut second = fixture.prepare(api_type, provider_configs()).unwrap();
        second.finalize_mcp_tools("[]".into());
        assert_ne!(signature(&first), signature(&second));
    }
}
