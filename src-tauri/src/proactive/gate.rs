//! 主动整理统一无人值守安全门禁。
//!
//! 同时服务三条执行路径：
//! 1. 普通 LLM 无头 Agentic Loop（`UnattendedToolGate`）；
//! 2. 原生 Agent 经 `acp_mcp_bridge` 调用 AIPP MCP 工具；
//! 3. 原生 Agent 自身内部工具/命令权限请求（`native_agents.rs` / `codex_app_server.rs`）。
//!
//! 规则：
//! - 硬红线（`rm`/删除类、需人工批准的 SuperAdmin 动作、在线问答工具、外发搜索含敏感词）直接拒绝；
//! - 主动整理专用工具与免审核内置工具直接放行；
//! - 其余操作（含文件写入、命令执行、外部 MCP）一律走 `tool_review` 自动安全审核；
//! - 审核未通过、超时或未配置审核模型时绝不挂起等人，直接返回拒绝并引导 AI 改用 `proactive_propose`。
use crate::api::ai::acp::{AcpPermissionOptionPayload, AcpPermissionRequestEvent};
use crate::api::ai::unattended_loop::UnattendedToolGate;
use crate::db::mcp_db::MCPDatabase;
use crate::mcp::tool_review::{self, UnattendedReview};
use crate::scheduler::gate::{self as sched_gate, Admission};

use super::{delta, tools};

fn refuse_with_proposal_hint(reason: &str) -> Admission {
    Admission::Refuse(format!(
        "主动整理安全审核未放行（{reason}）。后台整理不会挂起等待人工审批；如果此事确有必要执行，请改用 proactive_propose 生成建议卡片交给用户确认。"
    ))
}

/// 严格判定单条只读探测命令（禁止任何 shell 元字符、管道、重定向、命令替换与写子命令），
/// 允许主动整理在后台顺畅执行只读 `git` / `gh` / `glab` 状态核查，无需被审核误拦。
pub(crate) fn is_safe_readonly_proactive_command(raw_cmd: &str) -> bool {
    let cmd = raw_cmd.trim();
    if cmd.is_empty() || cmd.len() > 1000 || delta::sensitive(cmd) {
        return false;
    }
    if cmd.chars().any(|c| matches!(c, ';' | '|' | '&' | '`' | '$' | '>' | '<' | '\n' | '\r' | '(' | ')')) {
        return false;
    }
    let Some(tokens) = split_simple_shell_args(cmd) else {
        return false;
    };
    if tokens.is_empty() {
        return false;
    }
    let bin = tokens[0]
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&tokens[0])
        .trim_end_matches(".exe")
        .to_ascii_lowercase();
    let args = &tokens[1..];
    match bin.as_str() {
        "git" => is_readonly_git(args),
        "gh" => is_readonly_gh(args),
        "glab" => is_readonly_glab(args),
        _ => false,
    }
}

fn split_simple_shell_args(input: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in input.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if quote.is_some() {
        return None;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    Some(out)
}

fn is_readonly_git(args: &[String]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "-C" || a == "--git-dir" || a == "--work-tree" {
            if i + 1 >= args.len() {
                return false;
            }
            i += 2;
        } else if a == "--no-pager" {
            i += 1;
        } else if a.starts_with('-') {
            // 禁止 -c（可覆盖 core.fsmonitor/sshCommand 等任意命令配置）及其他未知全局参数
            return false;
        } else {
            break;
        }
    }
    let Some(sub) = args.get(i).map(String::as_str) else {
        return false;
    };
    let rest = &args[i + 1..];
    if rest.iter().any(|a| {
        let lc = a.to_ascii_lowercase();
        lc.starts_with("--exec")
            || lc.starts_with("--upload-pack")
            || lc.starts_with("--receive-pack")
            || lc.starts_with("--output")
            || lc == "-o"
            || lc == "-c"
    }) {
        return false;
    }
    match sub {
        "status" | "log" | "diff" | "show" | "rev-parse" | "ls-files" | "describe" | "shortlog" | "merge-base" | "rev-list" | "ls-remote" => true,
        "branch" => rest.iter().all(|a| {
            matches!(
                a.as_str(),
                "-a" | "--all" | "-r" | "--remotes" | "-v" | "-vv" | "--list" | "--show-current" | "--merged" | "--no-merged"
            )
        }),
        "remote" => rest.is_empty() || rest.iter().all(|a| matches!(a.as_str(), "-v" | "--verbose" | "show") || !a.starts_with('-')) && !rest.iter().any(|a| matches!(a.as_str(), "add" | "remove" | "rm" | "rename" | "set-url" | "prune" | "set-head" | "set-branches")),
        _ => false,
    }
}

fn is_readonly_gh(args: &[String]) -> bool {
    if args.len() < 2 {
        return args.first().map(String::as_str) == Some("status");
    }
    if args.iter().any(|a| matches!(a.as_str(), "-w" | "--web")) {
        return false;
    }
    match (args[0].as_str(), args[1].as_str()) {
        ("pr", "list" | "view" | "status" | "checks" | "diff") => true,
        ("issue", "list" | "view" | "status") => true,
        ("run", "list" | "view") => true,
        ("repo", "list" | "view") => true,
        ("release", "list" | "view") => true,
        _ => false,
    }
}

fn is_readonly_glab(args: &[String]) -> bool {
    if args.len() < 2 {
        return false;
    }
    if args.iter().any(|a| matches!(a.as_str(), "-w" | "--web")) {
        return false;
    }
    match (args[0].as_str(), args[1].as_str()) {
        ("mr", "list" | "view" | "diff") => true,
        ("issue", "list" | "view") => true,
        ("ci", "status" | "list" | "view" | "get") => true,
        _ => false,
    }
}

fn is_readonly_proactive_operation(
    app: &tauri::AppHandle,
    tool_name: &str,
    parameters: &str,
) -> Option<&'static str> {
    let args: serde_json::Value = serde_json::from_str(parameters).ok()?;
    match tool_name {
        "execute_bash" => {
            let cmd = args["command"].as_str()?;
            is_safe_readonly_proactive_command(cmd).then_some("主动整理只读命令（git/gh/glab）")
        }
        "read_file" | "list_directory" => {
            let path = args["file_path"]
                .as_str()
                .or_else(|| args["path"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            if is_path_in_any_authorized_workspace(app, path) {
                Some("主动整理读取已授权工作区文件")
            } else {
                None
            }
        }
        _ => None,
    }
}

pub(crate) fn is_path_in_any_authorized_workspace(app: &tauri::AppHandle, path: &str) -> bool {
    use std::path::Path;
    let target = Path::new(path);
    if !target.is_absolute() {
        return false;
    }
    if let Ok(assistant_db) = crate::db::assistant_db::AssistantDatabase::new(app) {
        let llm_db = crate::db::llm_db::LLMDatabase::new(app).ok();
        if let Ok(assistants) = assistant_db.get_assistants() {
            for a in assistants {
                if assistant_db.is_path_in_assistant_workspace(a.id, path).unwrap_or(false) {
                    return true;
                }
                if let Some(ref ldb) = llm_db {
                    if let Ok(Some(cwd)) = crate::api::assistant_api::configured_agent_workspace(&assistant_db, ldb, a.id) {
                        if crate::api::ai::working_directory::contains_file_path(&cwd, target) {
                            return true;
                        }
                    }
                }
            }
        }
    }
    if let Ok(sys_db) = crate::db::system_db::SystemDatabase::new(app) {
        if let Ok(Some(cfg)) = sys_db.get_feature_config("experimental", "butler_trusted_workspaces") {
            let dirs: Vec<String> = crate::api::butler_api::parse_trusted_workspaces(&cfg.value)
                .into_iter()
                .map(|w| w.path)
                .collect();
            for dir in dirs {
                if crate::api::ai::working_directory::contains_file_path(Path::new(&dir), target) {
                    return true;
                }
            }
        }
    }
    false
}

/// 主动整理工具调用前置硬约束。
pub(crate) fn proactive_tool_restriction(
    is_builtin: bool,
    command: Option<&str>,
    tool: &str,
    parameters: &str,
) -> Option<String> {
    if is_builtin && command == Some("aipp:agent") && tools::is_proactive_tool(tool) {
        return None;
    }
    if let Some(reason) = sched_gate::human_only_reason(command.filter(|_| is_builtin), tool, parameters) {
        return Some(reason);
    }
    if is_builtin && command == Some("aipp:search") && delta::sensitive(parameters) {
        return Some("外发搜索或抓取参数包含疑似敏感信息，禁止发送到外部服务".to_string());
    }
    if is_builtin && command == Some("aipp:superadmin") {
        return sched_gate::scheduled_tool_restriction(command, tool, parameters, 0);
    }
    if is_builtin && command == Some("aipp:agent") && tool == "run_authorized_operation" {
        return Some("主动整理不能使用操作授权".into());
    }
    if is_builtin && command == Some("aipp:agent") && tool == "schedule_task" {
        let args: serde_json::Value = serde_json::from_str(parameters).unwrap_or_default();
        if !matches!(args["action"].as_str(), Some("list" | "get" | "runs")) {
            return Some("主动整理不能直接创建、修改或删除定时任务，请改用 proactive_propose 建议用户确认".to_string());
        }
    }
    None
}

/// 审核一条已入库的 `mcp_tool_call`。
pub async fn admit_call(app: &tauri::AppHandle, conversation_id: i64, call_id: i64) -> Admission {
    let resolved = MCPDatabase::new(app)
        .map_err(|e| e.to_string())
        .and_then(|db| {
            let call = db.get_mcp_tool_call(call_id).map_err(|e| e.to_string())?;
            let server = db.get_mcp_server(call.server_id).map_err(|e| e.to_string())?;
            Ok((call, server))
        });
    let (call, server) = match resolved {
        Ok(resolved) => resolved,
        Err(error) => return Admission::Refuse(format!("读取工具调用失败，未执行：{error}")),
    };
    let command = server.command.as_deref().filter(|_| server.is_builtin);
    if server.is_builtin && command == Some("aipp:agent") && tools::is_proactive_tool(&call.tool_name) {
        return Admission::Run("主动整理专用工具".to_string());
    }
    if let Some(reason) = proactive_tool_restriction(server.is_builtin, command, &call.tool_name, &call.parameters) {
        return refuse_with_proposal_hint(&reason);
    }
    if server.is_builtin
        && command == Some("aipp:agent")
        && call.tool_name == "schedule_task"
        && !super::allow_scheduled_tasks(app).unwrap_or(false)
    {
        return refuse_with_proposal_hint("主动整理未开启「定时任务」翻看范围");
    }
    if server.is_builtin && command == Some("aipp:operation") {
        if let Some(reason) = is_readonly_proactive_operation(app, &call.tool_name, &call.parameters) {
            return Admission::Run(reason.to_string());
        }
    }
    match tool_review::review_unattended(app, conversation_id, call_id).await {
        UnattendedReview::Exempt => Admission::Run("免审核工具".to_string()),
        UnattendedReview::Safe(reason) => Admission::Run(format!("自动安全审核通过：{reason}")),
        UnattendedReview::NotSafe(reason) => refuse_with_proposal_hint(&reason),
    }
}

/// 供 `acp_mcp_bridge` Proxy 调用：为原生 Agent 的 MCP 工具调用登记记录并执行同一安全门禁。
pub(crate) async fn admit_proxy_tool(
    app: &tauri::AppHandle,
    conversation_id: i64,
    server: &crate::db::mcp_db::MCPServer,
    tool_name: &str,
    parameters: &str,
) -> Result<Option<i64>, String> {
    let command = server.command.as_deref().filter(|_| server.is_builtin);
    if server.is_builtin && command == Some("aipp:agent") && tools::is_proactive_tool(tool_name) {
        return Ok(None);
    }
    if let Some(reason) = proactive_tool_restriction(server.is_builtin, command, tool_name, parameters) {
        return Err(match refuse_with_proposal_hint(&reason) {
            Admission::Refuse(msg) => msg,
            Admission::Run(_) => reason,
        });
    }
    if server.is_builtin
        && command == Some("aipp:agent")
        && tool_name == "schedule_task"
        && !super::allow_scheduled_tasks(app).unwrap_or(false)
    {
        return Err("主动整理未开启「定时任务」翻看范围".to_string());
    }
    let record = crate::mcp::execution_api::create_mcp_tool_call_with_llm_id(
        app.clone(),
        conversation_id,
        None,
        server.name.clone(),
        tool_name.to_string(),
        parameters.to_string(),
        None,
        None,
    )
    .await?;
    match admit_call(app, conversation_id, record.id).await {
        Admission::Run(_) => Ok(Some(record.id)),
        Admission::Refuse(reason) => {
            if let Ok(db) = MCPDatabase::new(app) {
                let _ = db.update_mcp_tool_call_status(record.id, "failed", None, Some(&reason));
            }
            Err(reason)
        }
    }
}

/// 供原生 Agent 内部权限请求（ACP / Claude Code / Codex / NativeAgents）在主动整理会话中使用：
/// 审核通过返回一次性允许 option_id；不通过或包含硬红线直接返回 `Err(reject_option_id, reason)`，绝不挂起弹窗。
pub(crate) fn select_reject_option(options: &[AcpPermissionOptionPayload]) -> Option<String> {
    options
        .iter()
        .find(|o| o.kind == "reject_once" && !o.option_id.is_empty())
        .or_else(|| options.iter().find(|o| o.kind == "reject_always" && !o.option_id.is_empty()))
        .map(|o| o.option_id.clone())
}

pub(crate) async fn review_native_permission(
    app: &tauri::AppHandle,
    conversation_id: i64,
    turn: i64,
    agent: &'static str,
    event: &AcpPermissionRequestEvent,
    working_directory: &str,
) -> Result<String, (Option<String>, String)> {
    let title = event.title.as_deref().unwrap_or("未命名操作");
    let params = event.parameters.as_deref().unwrap_or_default();
    if crate::mcp::builtin_mcp::contains_manual_review_command_keyword(params)
        || crate::mcp::builtin_mcp::contains_manual_review_command_keyword(title)
    {
        return Err((select_reject_option(&event.options), "包含 rm/删除类高危命令，后台主动整理拒绝执行".into()));
    }
    if let Some(allow_once) = event
        .options
        .iter()
        .find(|o| o.kind == "allow_once" && !o.option_id.is_empty())
        .map(|o| o.option_id.clone())
    {
        let extracted_cmd = serde_json::from_str::<serde_json::Value>(params)
            .ok()
            .and_then(|v| {
                v["command"]
                    .as_str()
                    .or_else(|| v["cmd"].as_str())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| params.to_string());
        if is_safe_readonly_proactive_command(&extracted_cmd) {
            return Ok(allow_once);
        }
    }
    let draft = tool_review::review_agent_permission(
        app,
        conversation_id,
        turn,
        agent,
        title,
        params,
        working_directory,
    )
    .await;
    match crate::api::ai::agent_driver::native_agents::review_outcome(&event.options, &draft.verdict, &draft.reason) {
        crate::api::ai::agent_driver::native_agents::ReviewOutcome::Allow(option_id) => Ok(option_id),
        crate::api::ai::agent_driver::native_agents::ReviewOutcome::Ask(reason) => {
            Err((select_reject_option(&event.options), reason))
        }
    }
}

pub struct ProactiveToolGate<'a> {
    pub app: &'a tauri::AppHandle,
    pub conversation_id: i64,
}

#[async_trait::async_trait]
impl UnattendedToolGate for ProactiveToolGate<'_> {
    async fn admit(&self, call_db_id: i64, _progress: &str) -> Admission {
        admit_call(self.app, self.conversation_id, call_db_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proactive_tools_are_exempt_and_dangerous_ops_are_blocked() {
        assert!(proactive_tool_restriction(true, Some("aipp:agent"), "run_authorized_operation", "{}").is_some());
        assert!(proactive_tool_restriction(true, Some("aipp:superadmin"), "superadmin_batch",
            r#"{"actions":[{"action_id":"schedule.run_now"}]}"#).is_some());
        assert!(proactive_tool_restriction(true, Some("aipp:agent"), "proactive_track", "{}").is_none());
        assert!(proactive_tool_restriction(true, Some("aipp:agent"), "proactive_note", "{}").is_none());
        assert!(proactive_tool_restriction(
            true,
            Some("aipp:operation"),
            "execute_bash",
            r#"{"command":"rm -rf tmp"}"#
        )
        .is_some());
        assert!(proactive_tool_restriction(
            true,
            Some("aipp:ui_interaction"),
            "ask_user_question",
            "{}"
        )
        .is_some());
        assert!(proactive_tool_restriction(
            true,
            Some("aipp:search"),
            "search_http",
            r#"{"query":"sk-1234567890abcdef"}"#
        )
        .is_some());
        assert!(proactive_tool_restriction(
            true,
            Some("aipp:agent"),
            "schedule_task",
            r#"{"action":"list"}"#
        )
        .is_none());
        assert!(proactive_tool_restriction(
            true,
            Some("aipp:agent"),
            "schedule_task",
            r#"{"action":"delete","task_id":1}"#
        )
        .is_some());
    }

    #[test]
    fn select_reject_option_prefers_reject_once_over_reject_always() {
        let options = vec![
            AcpPermissionOptionPayload { option_id: "allow".into(), name: "Allow".into(), kind: "allow_once".into() },
            AcpPermissionOptionPayload { option_id: "deny_all".into(), name: "Deny always".into(), kind: "reject_always".into() },
            AcpPermissionOptionPayload { option_id: "deny_once".into(), name: "Deny".into(), kind: "reject_once".into() },
        ];
        assert_eq!(select_reject_option(&options).as_deref(), Some("deny_once"));
        assert_eq!(select_reject_option(&options[..2]).as_deref(), Some("deny_all"));
        assert_eq!(select_reject_option(&options[..1]), None);
    }

    #[test]
    fn readonly_proactive_command_allowlist_is_strict() {
        for safe in [
            "git status",
            "git -C E:/workspace/rust/aipp log -n 10 --oneline",
            "git --no-pager diff main..HEAD",
            "git branch -a",
            "git remote -v",
            "gh pr list --state open --json number,title,url",
            "gh pr view 142 --json state,mergeable,reviews,statusCheckRollup",
            "gh pr checks 142",
            "gh pr diff 142",
            "gh issue list --limit 10",
            "glab mr list",
            "glab mr view 28",
            "glab ci status",
        ] {
            assert!(is_safe_readonly_proactive_command(safe), "should allow: {safe}");
        }
        for unsafe_cmd in [
            "git status && rm -rf /",
            "git log | sh",
            "git status; whoami",
            "git -c core.sshCommand=evil status",
            "git push origin main",
            "git branch -D feature",
            "git remote add evil https://example.com",
            "git diff --output=/tmp/x",
            "gh pr merge 142",
            "gh pr comment 142 --body hi",
            "gh pr close 142",
            "gh pr view 142 --web",
            "glab mr merge 28",
            "glab mr note 28 -m hi",
            "curl https://example.com",
            "gh pr list $(whoami)",
            "gh pr list `id`",
        ] {
            assert!(!is_safe_readonly_proactive_command(unsafe_cmd), "should block: {unsafe_cmd}");
        }
    }
}
