use crate::api::assistant_api::{resolve_acp_provider_id, AssistantDetail};
use crate::db::assistant_db::AssistantModelConfig;
use crate::errors::AppError;
use std::borrow::Cow;

/// A per-turn model selection can point to a different CLI. Keep that
/// provider's own defaults, without forwarding the bound CLI's arguments.
pub(super) fn configs_for_provider(
    assistant: &AssistantDetail,
    provider_id: i64,
) -> Cow<'_, [AssistantModelConfig]> {
    let configs = &assistant.model_configs;
    if resolve_acp_provider_id(&assistant.model, configs) == Some(provider_id)
        || !configs.iter().any(|c| c.name == "acp_additional_args")
    {
        return Cow::Borrowed(configs);
    }
    Cow::Owned(configs.iter().filter(|c| c.name != "acp_additional_args").cloned().collect())
}

/// Only conversation launches use these arguments. Probes, login and updates
/// do not run with an assistant's command-line options.
pub(crate) fn assistant_args(
    driver: &str,
    models: &[AssistantModelConfig],
) -> Result<Vec<String>, AppError> {
    let Some(raw) = models.iter().find(|c| c.name == "acp_additional_args")
        .and_then(|c| c.value.as_deref()).map(str::trim).filter(|s| !s.is_empty())
    else {
        return Ok(Vec::new());
    };
    let (name, reserved): (&str, &[&str]) = match driver {
        "antigravity" => ("Antigravity", &[
            "--dangerously-skip-permissions", "--add-dir", "--login", "--worker", "--stdio", "--uid",
            "--app-data-dir", "--cli-dir-name", "--gemini-dir",
        ]),
        "kiro" => ("Kiro", &["--agent-engine", "--auth-method", "--autopilot", "--trust-all-tools"]),
        "pi" => ("Pi", &[
            "--mode", "--print", "-p", "--continue", "-c", "--resume", "-r", "--session",
            "--session-id", "--fork", "--no-session", "--model", "--provider",
        ]),
        "opencode" => ("OpenCode", &["--hostname", "--port", "--mdns", "--cors"]),
        "claude_sdk" => ("Claude Code", &[
            "--input-format", "--output-format", "--print", "-p", "--permission-prompt-tool",
            "--permission-prompts", "--permission-mode", "--dangerously-skip-permissions",
            "--allow-dangerously-skip-permissions", "--resume", "-r", "--continue", "-c",
            "--session-id", "--fork-session", "--no-session-persistence", "--mcp-config",
            "--add-dir", "--worktree", "-w", "--model", "--fallback-model", "--effort",
            "--from-pr", "--teleport", "--cloud", "--desktop", "--background", "--bg",
            "--allowed-tools", "--allowedTools",
        ]),
        "cursor" => return Err(AppError::ProviderError("Cursor SDK 不支持附加启动参数".into())),
        // Codex and generic ACP have their own legacy argument handling.
        _ => return Ok(Vec::new()),
    };
    let args = crate::mcp::stdio_args::split_checked(raw)
        .map_err(|reason| AppError::ProviderError(format!("{name} 附加启动参数无效：{reason}")))?;
    for arg in &args {
        if !arg.starts_with('-') {
            continue;
        }
        let flag = arg.split_once('=').map_or(arg.as_str(), |(key, _)| key);
        let mut normalized = flag.replace('_', "-");
        // agy acp accepts both -flag and --flag, including permission flags.
        if driver == "antigravity" && !normalized.starts_with("--") && normalized.len() > 1 {
            normalized.insert(0, '-');
        }
        if normalized == "--" || reserved.contains(&normalized.as_str()) {
            return Err(AppError::ProviderError(format!(
                "{name} 附加启动参数与 AIPP 管理的启动选项冲突，请从「附加启动参数」移除 {flag}"
            )));
        }
    }
    Ok(args)
}

#[cfg(test)]
#[path = "launch_args_tests.rs"]
mod tests;
