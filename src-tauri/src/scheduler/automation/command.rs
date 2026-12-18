//! Only execute the argv the user reviewed. No shell or PATH lookup at launch.
use super::*;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: String,
}

fn local_path(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(std::path::Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return Err("仅支持本机磁盘路径".into());
    }
    if path.to_str().is_none() {
        return Err("路径无法完整显示".into());
    }
    Ok(())
}

fn file(path: &Path) -> Result<Value, String> {
    let real = path.canonicalize().map_err(|_| "文件不存在或无法访问")?;
    local_path(&real)?;
    if !real.is_file() {
        return Err("请选择普通文件".into());
    }
    let mut handle = std::fs::File::open(&real).map_err(|_| "无法读取文件")?;
    let mut digest = Sha256::new();
    std::io::copy(&mut handle, &mut digest).map_err(|_| "无法校验文件内容")?;
    Ok(json!({"path":real,"sha256":format!("{:x}",digest.finalize())}))
}

fn program_path(program: &str) -> Result<PathBuf, String> {
    if Path::new(program).is_absolute() {
        return Ok(program.into());
    }
    if program.contains(['/', '\\']) {
        return Err("程序请填写绝对路径或程序名".into());
    }
    #[cfg(desktop)]
    return which::which(program).map_err(|_| "找不到程序，请填写完整路径".to_string());
    #[cfg(mobile)]
    Err("MOBILE_UNSUPPORTED: 本地命令仅支持桌面端".into())
}

pub fn fingerprint(spec: &CommandSpec, stdin: bool) -> Result<Value, String> {
    desktop()?;
    clean(&json!(spec))?;
    if [&spec.program, &spec.cwd].into_iter().chain(spec.args.iter()).any(|arg| {
        arg.chars().any(|ch| {
            ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    }) {
        return Err("命令包含控制字符或不可见方向标记".into());
    }
    #[cfg(windows)]
    if [&spec.program, &spec.cwd]
        .into_iter()
        .chain(spec.args.iter())
        .any(|v| v.starts_with(r"\\") || v.starts_with("//"))
    {
        return Err("只支持本机路径".into());
    }
    let cwd = Path::new(&spec.cwd);
    if !cwd.is_absolute() || !cwd.is_dir() {
        return Err("工作目录必须是存在的绝对路径".into());
    }
    let cwd = cwd.canonicalize().map_err(|_| "工作目录不可用")?;
    local_path(&cwd)?;
    let path = program_path(&spec.program)?;
    #[cfg(windows)]
    if !path.extension().is_some_and(|s| s.eq_ignore_ascii_case("exe")) {
        return Err("请选择 exe 程序，脚本请使用解释器和文件参数".into());
    }
    let program = file(&path)?;
    let name = Path::new(program["path"].as_str().ok_or("无效程序路径")?)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let args = &spec.args;
    let line = format!("{} {}", spec.program, args.join(" "));
    if crate::mcp::builtin_mcp::contains_manual_review_command_keyword(&line)
        || crate::mcp::builtin_mcp::contains_manual_review_command_keyword(&name)
        || [
            "sh",
            "dash",
            "zsh",
            "bash",
            "fish",
            "cmd",
            "wscript",
            "cscript",
            "env",
            "wsl",
            "busybox",
            "sudo",
            "su",
            "runas",
            "xargs",
            "eval",
            "iex",
            "perl",
            "ruby",
            "deno",
            "bun",
            "php",
            "lua",
            "osascript",
            "mshta",
            "rundll32",
            "pwsh-preview",
            "py",
            "pyw",
            "regsvr32",
            "msbuild",
            "schtasks",
            "forfiles",
            "shellexecute",
            "wt",
            "explorer",
            "open",
            "xdg-open",
            "npm",
            "npx",
            "pnpm",
            "yarn",
            "pypy",
            "pypy3",
            "tclsh",
            "awk",
            "gawk",
            "ksh",
            "csh",
            "tcsh",
        ]
        .contains(&name.as_str())
        || args.iter().any(|s| {
            s.contains(['\n', '\r', '\0', '|', ';', '&', '<', '>', '\u{60}'])
                || s.contains("$(")
                || matches!(
                    s.to_lowercase().as_str(),
                    "-c" | "-e" | "-command" | "-encodedcommand" | "--eval" | "--command" | "/c"
                )
        })
    {
        return Err("不支持删除、内联代码、Shell 或组合命令，请分步配置".into());
    }
    let entry = if name.starts_with("python")
        || name == "node"
        || name.starts_with("powershell")
        || name == "pwsh"
    {
        let (ext, options): (&str, &[&str]) = if name == "node" {
            ("js", &[])
        } else if name.starts_with("python") {
            ("py", &["-I", "-B", "-u", "-S", "-E"])
        } else {
            ("ps1", &["-NoProfile", "-NonInteractive", "-File"])
        };
        let index = if ext == "ps1" {
            args.iter()
                .position(|a| a == "-File")
                .filter(|i| args[..*i].iter().any(|a| a == "-NoProfile"))
                .filter(|i| args[..*i].iter().all(|a| options.contains(&a.as_str())))
                .ok_or("PowerShell 必须使用 -NoProfile -File 加脚本路径")?
                + 1
        } else {
            args.iter().take_while(|a| options.contains(&a.as_str())).count()
        };
        let arg = args.get(index).ok_or("解释器需要指定脚本文件")?;
        if arg.starts_with('-') || (ext == "ps1" && !args[..index].iter().any(|s| s == "-File")) {
            return Err("请指定脚本文件，PowerShell 使用 -File".into());
        }
        let path = cwd.join(arg);
        let suffix = path.extension().and_then(|s| s.to_str()).unwrap_or("");
        if !suffix.eq_ignore_ascii_case(ext) && !(ext == "js" && matches!(suffix, "mjs" | "cjs")) {
            return Err("无法识别脚本文件类型".into());
        }
        Some(file(&path)?)
    } else {
        None
    };
    if stdin && entry.is_none() && !matches!(name.as_str(), "sort" | "wc" | "cat" | "findstr") {
        return Err("该程序不支持引用标准输入，请改用明确的数据处理脚本".into());
    }
    Ok(json!({"program":program,"entry":entry,"cwd":cwd,"spec":spec}))
}

const LIMIT: u64 = 1024 * 1024;
async fn read(stream: impl tokio::io::AsyncRead + Unpin) -> Result<String, String> {
    let mut bytes = vec![];
    stream.take(LIMIT + 1).read_to_end(&mut bytes).await.map_err(|_| "读取命令输出失败")?;
    if bytes.len() as u64 > LIMIT {
        return Err("输出超过 1 MiB，不能继续传递".into());
    }
    String::from_utf8(bytes).map_err(|_| "输出并非 UTF-8，无法校验".into())
}

pub async fn run_guarded(
    spec: &CommandSpec,
    expected: &Value,
    input: Option<String>,
    before_spawn: impl FnOnce() -> Result<(), String>,
) -> Result<Value, String> {
    use std::process::Stdio;
    let current = fingerprint(spec, input.is_some()).map_err(|e| format!("{e}，请重新授权"))?;
    if &current != expected {
        return Err("程序或脚本已变化，需重新授权".into());
    }
    let mut cmd =
        tokio::process::Command::new(expected["program"]["path"].as_str().ok_or("程序路径无效")?);
    cmd.current_dir(expected["cwd"].as_str().ok_or("工作目录无效")?)
        .args(&spec.args)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    for key in std::env::vars_os().map(|(key, _)| key) {
        let name = key.to_string_lossy().to_ascii_uppercase();
        if name.starts_with("AIPP_")
            || name.starts_with("DYLD_")
            || matches!(
                name.as_str(),
                "NODE_OPTIONS"
                    | "NODE_PATH"
                    | "PYTHONSTARTUP"
                    | "PYTHONPATH"
                    | "PYTHONHOME"
                    | "BASH_ENV"
                    | "LD_PRELOAD"
                    | "LD_LIBRARY_PATH"
            )
        {
            cmd.env_remove(key);
        }
    }
    before_spawn()?;
    let mut child = cmd.spawn().map_err(|e| format!("启动失败：{}", e.kind()))?;
    let mut stdin = child.stdin.take().ok_or("标准输入不可用")?;
    let out = child.stdout.take().ok_or("标准输出不可用")?;
    let err = child.stderr.take().ok_or("标准错误不可用")?;
    let write = async move {
        if let Some(data) = input {
            stdin.write_all(data.as_bytes()).await.map_err(|_| "标准输入失败".to_string())?;
        }
        Ok::<_, String>(())
    };
    let (_, stdout, stderr, status) = tokio::try_join!(write, read(out), read(err), async {
        child.wait().await.map_err(|_| "无法确认进程状态".to_string())
    })?;
    if !status.success() {
        return Err(format!("进程退出码 {}，请检查命令", status.code().unwrap_or(-1)));
    }
    let data = serde_json::from_str::<Value>(&stdout).ok();
    Ok(json!({"stdout":stdout,"stderr":stderr,"exitCode":0,"json":data}))
}
