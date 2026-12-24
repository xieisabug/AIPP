use std::sync::Arc;
use std::process::Stdio;
use tauri::AppHandle;
use tokio::io::{AsyncRead, AsyncReadExt};
use crate::utils::background_process::background_command;
use tokio::process::Command;
use tokio::time::{timeout, Duration};
use tracing::{debug, error, info, warn};
use uuid::Uuid;

use super::state::OperationState;
use super::types::*;
use crate::db::mcp_db::MCPDatabase;
use crate::mcp::http_transport::ResponseRedactor;
use crate::utils::shell_utils::{decode_process_output, resolve_shell, ShellCommand, ShellKind};
use crate::vault::placeholder::ShellVault;

/// Vault values for a command: environment variables for the child and a redactor for its output.
type VaultEnv = Option<Arc<ShellVault>>;

/// Bash 操作实现
pub struct BashOperations;

impl BashOperations {
    /// 默认超时时间（毫秒）
    const DEFAULT_TIMEOUT_MS: u64 = 60000;
    /// 最大输出长度（字符）
    const MAX_OUTPUT_LENGTH: usize = 30000;

    pub(crate) fn resolve_timeout_ms(timeout: Option<u64>) -> u64 {
        timeout.unwrap_or(Self::DEFAULT_TIMEOUT_MS)
    }

    fn get_configured_default_shell(app_handle: Option<&AppHandle>) -> Option<String> {
        let app_handle = app_handle?;
        let db = MCPDatabase::new(app_handle).ok()?;
        let env_text = db
            .conn
            .prepare("SELECT environment_variables FROM mcp_server WHERE command = ? AND is_builtin = 1 LIMIT 1")
            .and_then(|mut stmt| stmt.query_row(["aipp:operation"], |row| row.get::<_, Option<String>>(0)))
            .ok()
            .flatten()?;

        for raw_line in env_text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }

            let Some((key, value)) = line.split_once('=') else {
                continue;
            };

            if key.trim() == "DEFAULT_SHELL" {
                return Some(value.trim().to_string());
            }
        }

        None
    }

    /// Placeholders become references to environment variables (as with 1Password `op run`): the
    /// value never enters the command text, so shell metacharacters in it are not interpreted.
    pub(crate) fn get_shell_command(app_handle: Option<&AppHandle>, command: &str, vault: Option<&ShellVault>) -> Result<ShellCommand, String> {
        let preferred_shell = Self::get_configured_default_shell(app_handle);
        let shell = resolve_shell(preferred_shell.as_deref())?;
        let command = match vault {
            Some(vault) => vault.rewrite(command, matches!(shell, ShellKind::Pwsh | ShellKind::WindowsPowerShell))?,
            None => command.to_string(),
        };
        Ok(shell.into_command(&command))
    }

    fn apply_vault(cmd: &mut Command, vault: &VaultEnv) {
        if let Some(vault) = vault {
            cmd.envs(vault.env().iter().map(|(name, value)| (name.as_str(), value.as_str())));
        }
    }

    /// 执行 Bash 命令
    pub async fn execute_bash(
        app_handle: Option<&AppHandle>,
        state: &OperationState,
        request: ExecuteBashRequest,
    ) -> Result<ExecuteBashResponse, String> {
        // 移动端无可用 shell 环境；aipp:operation 其它轻量工具仍可走内置路径
        if cfg!(mobile) {
            return Err(crate::api::system_api::mobile_unsupported_error(
                "脚本执行（execute_bash）",
            ));
        }

        let command = &request.command;
        let run_in_background = request.run_in_background.unwrap_or(false);
        let timeout_ms = Self::resolve_timeout_ms(request.timeout);
        let vault = crate::vault::placeholder::current_shell();
        let shell_command = Self::get_shell_command(app_handle, command, vault.as_deref())?;

        info!(
            shell = %shell_command.program,
            command = %command,
            background = run_in_background,
            timeout_ms = timeout_ms,
            "Executing bash command"
        );

        if run_in_background {
            // 后台执行
            Self::execute_background(state, &shell_command, command, &vault).await
        } else {
            // 前台执行（等待完成）；在截断之前遮盖保险箱的值
            Self::execute_foreground(&shell_command, timeout_ms, &vault).await
        }
    }

    /// 前台执行命令
    async fn execute_foreground(
        shell_command: &ShellCommand,
        timeout_ms: u64,
        vault: &VaultEnv,
    ) -> Result<ExecuteBashResponse, String> {
        let mut cmd = Command::from(background_command(&shell_command.program));
        cmd.args(&shell_command.args).stdout(Stdio::piped()).stderr(Stdio::piped());
        Self::apply_vault(&mut cmd, vault);

        let child = cmd.spawn().map_err(|e| format!("Failed to spawn command: {}", e))?;

        // 等待命令完成，带超时
        let result = timeout(Duration::from_millis(timeout_ms), child.wait_with_output()).await;

        match result {
            Ok(Ok(output)) => {
                // Redact the complete streams before adding labels or truncating: either
                // transformation could otherwise cut a credential into unmatchable pieces.
                let redactor = vault.as_ref().map(|vault| vault.redactor());
                let truncated = Self::foreground_output(
                    &output.stdout, &output.stderr, redactor.as_deref(),
                );

                let exit_code = output.status.code();

                Ok(ExecuteBashResponse {
                    bash_id: None,
                    output: Some(truncated),
                    exit_code,
                    message: format!("Command completed with exit code {:?}", exit_code),
                })
            }
            Ok(Err(e)) => Err(format!("Command execution failed: {}", e)),
            Err(_) => Err(format!(
                "Command timed out after {} ms. Consider using run_in_background=true for long-running commands.",
                timeout_ms
            )),
        }
    }

    pub(super) fn foreground_output(
        stdout: &[u8],
        stderr: &[u8],
        redactor: Option<&ResponseRedactor>,
    ) -> String {
        let clean = |bytes: &[u8]| {
            let decoded = decode_process_output(bytes);
            match redactor {
                Some(redactor) => redactor.clean(&decoded),
                None => decoded,
            }
        };
        let mut output = clean(stdout);
        if !stderr.is_empty() {
            output.push_str("\n[stderr]\n");
            output.push_str(&clean(stderr));
        }
        // The advertised limit is characters, not bytes. Never slice inside UTF-8.
        if let Some((end, _)) = output.char_indices().nth(Self::MAX_OUTPUT_LENGTH) {
            output.truncate(end);
            output.push_str(&format!(
                "...\n[Output truncated at {} characters]", Self::MAX_OUTPUT_LENGTH,
            ));
        }
        output
    }

    /// 后台执行命令
    async fn execute_background(
        state: &OperationState,
        shell_command: &ShellCommand,
        command: &str,
        vault: &VaultEnv,
    ) -> Result<ExecuteBashResponse, String> {
        let bash_id = Uuid::new_v4().to_string();

        info!(
            bash_id = %bash_id,
            shell = %shell_command.program,
            shell_args = ?shell_command.args,
            command = %command,
            "Spawning background command"
        );

        let mut cmd = Command::from(background_command(&shell_command.program));
        cmd.args(&shell_command.args).stdout(Stdio::piped()).stderr(Stdio::piped());
        Self::apply_vault(&mut cmd, vault);

        let mut child = cmd.spawn().map_err(|e| {
            error!(error = %e, command = %command, "Failed to spawn background command");
            format!("Failed to spawn command: {}", e)
        })?;

        info!(bash_id = %bash_id, "Background process spawned successfully");

        // 获取输出流
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        // 存储进程
        state.store_bash_process(bash_id.clone(), child).await;

        // 启动后台任务读取输出
        let state_clone = state.clone();
        let bash_id_clone = bash_id.clone();
        let command_clone = command.to_string();
        // Later get_bash_output calls run without the vault step; clean before storage.
        let redactor = vault.as_ref().map(|vault| vault.redactor());

        tokio::spawn(async move {
            Self::read_output_streams(&state_clone, &bash_id_clone, &command_clone, stdout, stderr, redactor)
                .await;
        });

        info!(bash_id = %bash_id, "Command started in background");

        Ok(ExecuteBashResponse {
            bash_id: Some(bash_id.clone()),
            output: None,
            exit_code: None,
            message: format!(
                "Command started in background. Use get_bash_output with bash_id='{}' to check output.",
                bash_id
            ),
        })
    }

    /// 读取输出流
    async fn read_output_streams(
        state: &OperationState,
        bash_id: &str,
        command: &str,
        stdout: Option<tokio::process::ChildStdout>,
        stderr: Option<tokio::process::ChildStderr>,
        redactor: Option<Arc<ResponseRedactor>>,
    ) {
        info!(bash_id = %bash_id, command = %command, "Starting to read output streams");

        if stdout.is_none() && stderr.is_none() {
            warn!(bash_id = %bash_id, "Both stdout and stderr are None, nothing to read");
            state.mark_bash_completed(bash_id, Some(0)).await;
            return;
        }

        let state = Arc::new(state.clone());
        let mut tasks = Vec::new();

        if let Some(stdout) = stdout {
            let state = Arc::clone(&state);
            let bash_id = bash_id.to_string();
            let redactor = redactor.clone();
            tasks.push(tokio::spawn(async move {
                Self::read_single_stream(state, bash_id, stdout, false, redactor).await;
            }));
        }

        if let Some(stderr) = stderr {
            let state = Arc::clone(&state);
            let bash_id = bash_id.to_string();
            let redactor = redactor.clone();
            tasks.push(tokio::spawn(async move {
                Self::read_single_stream(state, bash_id, stderr, true, redactor).await;
            }));
        }

        for task in tasks {
            if let Err(e) = task.await {
                error!(bash_id = %bash_id, error = %e, "Output stream task failed");
            }
        }

        // 输出读完不代表进程已退出，短暂等待拿到真实退出码
        let exit_code = state.wait_bash_exit_code(bash_id, std::time::Duration::from_secs(5)).await;
        info!(bash_id = %bash_id, exit_code = ?exit_code, command = %command, "Background process completed");

        // 标记进程已完成
        state.mark_bash_completed(bash_id, exit_code).await;
    }

    pub(super) async fn read_single_stream<R>(
        state: Arc<OperationState>,
        bash_id: String,
        mut reader: R,
        is_stderr: bool,
        redactor: Option<Arc<ResponseRedactor>>,
    ) where
        R: AsyncRead + Unpin,
    {
        let mut buffer = [0u8; 4096];
        let mut pending = Vec::new();
        let mut safe_lines = String::new();
        let mut stream = redactor.as_ref().map(|redactor| redactor.stream());

        loop {
            match reader.read(&mut buffer).await {
                Ok(0) => {
                    if !pending.is_empty() {
                        let decoded = decode_process_output(&pending);
                        let safe = match stream.as_mut() {
                            Some(stream) => stream.push(&decoded),
                            None => decoded,
                        };
                        safe_lines.push_str(&safe);
                    }
                    if let Some(stream) = stream.as_mut() {
                        safe_lines.push_str(&stream.finish());
                    }
                    Self::append_safe_lines(&state, &bash_id, &mut safe_lines, is_stderr, true).await;
                    break;
                }
                Ok(read) => {
                    pending.extend_from_slice(&buffer[..read]);
                    // Decode complete byte lines using the existing platform decoder, not
                    // individual reads (which may split UTF-8/GBK characters). Keep CR/LF
                    // intact for matching multiline secrets across decoding frames.
                    while let Some(newline_index) = pending.iter().position(|byte| *byte == b'\n') {
                        let bytes = pending.drain(..=newline_index).collect::<Vec<_>>();
                        let decoded = decode_process_output(&bytes);
                        let safe = match stream.as_mut() {
                            Some(stream) => stream.push(&decoded),
                            None => decoded,
                        };
                        safe_lines.push_str(&safe);
                        Self::append_safe_lines(&state, &bash_id, &mut safe_lines, is_stderr, false).await;
                    }
                }
                Err(e) => {
                    // This is not EOF: discard undecoded bytes and hide any held secret
                    // prefix rather than exposing a partial credential on read failure.
                    if let Some(stream) = stream.as_mut() {
                        safe_lines.push_str(&stream.finish_truncated());
                    }
                    Self::append_safe_lines(&state, &bash_id, &mut safe_lines, is_stderr, true).await;
                    let label = if is_stderr { "stderr" } else { "stdout" };
                    let message = format!("[error reading {}: {}]", label, e);
                    let message = match redactor.as_ref() {
                        Some(redactor) => redactor.clean(&message),
                        None => message,
                    };
                    error!(bash_id = %bash_id, error = %message, stream = %label, "Error reading process output");
                    state.append_bash_output(&bash_id, &format!("{}\n", message)).await;
                    break;
                }
            }
        }
    }

    /// Only sanitized text may reach line formatting, tracing, or OperationState.
    async fn append_safe_lines(
        state: &OperationState,
        bash_id: &str,
        pending: &mut String,
        is_stderr: bool,
        finished: bool,
    ) {
        while let Some(newline_index) = pending.find('\n') {
            let line = pending.drain(..=newline_index).collect::<String>();
            Self::append_safe_line(state, bash_id, &line, is_stderr).await;
        }
        if finished && !pending.is_empty() {
            let line = std::mem::take(pending);
            Self::append_safe_line(state, bash_id, &line, is_stderr).await;
        }
    }

    async fn append_safe_line(state: &OperationState, bash_id: &str, line: &str, is_stderr: bool) {
        let line = line.trim_end_matches(&['\r', '\n'][..]);
        debug!(bash_id = %bash_id, line = %line, is_stderr, "Process output line");
        let formatted = if is_stderr {
            format!("[stderr] {}\n", line)
        } else {
            format!("{}\n", line)
        };
        state.append_bash_output(bash_id, &formatted).await;
    }

    /// 获取 Bash 输出
    pub async fn get_bash_output(
        state: &OperationState,
        request: GetBashOutputRequest,
    ) -> Result<GetBashOutputResponse, String> {
        let bash_id = &request.bash_id;

        // 检查进程是否存在
        if !state.bash_process_exists(bash_id).await {
            return Err(format!("Bash process not found: {}", bash_id));
        }

        // 获取增量输出
        let (output, completed, exit_code) = state
            .get_bash_incremental_output(bash_id)
            .await
            .ok_or_else(|| format!("Failed to get output for bash_id: {}", bash_id))?;

        // 可选的正则过滤
        let filtered_output = if let Some(filter) = &request.filter {
            match regex::Regex::new(filter) {
                Ok(re) => {
                    output.lines().filter(|line| re.is_match(line)).collect::<Vec<_>>().join("\n")
                }
                Err(e) => {
                    warn!(error = %e, filter = %filter, "Invalid regex filter, returning unfiltered output");
                    output
                }
            }
        } else {
            output
        };

        let status = if completed {
            if exit_code == Some(0) {
                BashProcessStatus::Completed
            } else {
                BashProcessStatus::Error
            }
        } else {
            BashProcessStatus::Running
        };

        Ok(GetBashOutputResponse {
            bash_id: bash_id.clone(),
            status,
            output: filtered_output,
            exit_code,
        })
    }
}

impl Clone for OperationState {
    fn clone(&self) -> Self {
        Self {
            read_files: self.read_files.clone(),
            written_files: self.written_files.clone(),
            bash_processes: self.bash_processes.clone(),
            pending_permissions: self.pending_permissions.clone(),
            conversation_trusted_paths: self.conversation_trusted_paths.clone(),
        }
    }
}
