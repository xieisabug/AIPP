use super::*;

fn setting(raw: &str) -> AssistantModelConfig {
    AssistantModelConfig {
        id: 1, assistant_id: 1, assistant_model_id: 1, name: "acp_additional_args".into(),
        value: Some(raw.into()), value_type: "string".into(),
    }
}

#[test]
fn test_launch_args_preserve_literal_argv_for_native_cli_drivers() {
    for driver in ["antigravity", "kiro", "pi", "opencode", "claude_sdk"] {
        let args = assistant_args(driver, &[setting(r#"--example "two words" --tag='a & b' ''"#)]).unwrap();
        assert_eq!(args, ["--example", "two words", "--tag=a & b", ""]);
        assert!(assistant_args(driver, &[setting("  ")]).unwrap().is_empty());
        assert!(assistant_args(driver, &[setting("--tag 'missing")]).unwrap_err().to_string().contains("引号"));
        assert!(assistant_args(driver, &[setting("x\0y")]).is_err());
    }
    assert!(assistant_args("cursor", &[setting("--flag")]).is_err());
    assert!(assistant_args("cursor", &[]).unwrap().is_empty());
}

#[test]
fn test_launch_args_reject_conflicts_before_startup() {
    for (driver, arg) in [
        ("antigravity", "--dangerously-skip-permissions=true"),
        ("antigravity", "-dangerously-skip-permissions"),
        ("antigravity", "-gemini_dir=other"),
        ("antigravity", "--add_dir /another"),
        ("kiro", "--agent-engine=v2"),
        ("kiro", "--auth-method other"),
        ("opencode", "--hostname=0.0.0.0"),
        ("opencode", "--port 1234"),
        ("pi", "--mode text"),
        ("pi", "-r"),
        ("claude_sdk", "--output-format=plain"),
        ("claude_sdk", "--permission-mode bypassPermissions"),
        ("claude_sdk", "--resume other"),
        ("claude_sdk", "--fallback-model other"),
        ("claude_sdk", "--allowedTools=Edit"),
    ] {
        let error = assistant_args(driver, &[setting(arg)]).unwrap_err().to_string();
        assert!(error.contains("冲突"), "{driver} {arg}: {error}");
    }
}
