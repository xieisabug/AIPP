mod install;
pub mod login;
mod manifest;
mod platform;
pub use manifest::Manifest;

use super::{catalog::AppDefinition, directory};
use crate::db::mcp_db::MCPServer;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tauri::Manager;
use tokio::{io::AsyncReadExt, process::Command};

fn root(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_data_dir().map_err(|e| e.to_string())?.join("managed-cli"))
}

#[derive(Serialize, Deserialize)]
struct Installation {
    app_id: String,
    recipe: Manifest,
    program: PathBuf,
    reuse: bool,
}

fn folder(app: &tauri::AppHandle, binding: &str) -> Result<PathBuf, String> {
    let id = uuid::Uuid::parse_str(binding).map_err(|_| "CLI 连接标识无效")?;
    Ok(root(app)?.join("connections").join(id.to_string()))
}

fn read(app: &tauri::AppHandle, binding: &str) -> Result<Installation, String> {
    let raw = fs::read(folder(app, binding)?.join("install.json"))
        .map_err(|_| "请先在本设备安装或选择 CLI")?;
    serde_json::from_slice(&raw).map_err(|e| format!("CLI 安装记录无效：{e}"))
}

#[derive(Serialize)]
pub struct Detection {
    local_tools: Vec<String>,
    login_unavailable: Option<String>,
    target: String,
    compatible: Option<String>,
    mismatch: Option<String>,
}

#[tauri::command]
pub async fn inspect_managed_cli(
    app_handle: tauri::AppHandle,
    id: String,
) -> Result<Detection, String> {
    let def = directory::detail(&app_handle, &id, None).await?;
    let recipe = def.connection.managed_cli.ok_or("应用没有 CLI 定义")?;
    recipe.validate()?;
    let login_unavailable = recipe.platform()?.login_unavailable.clone();
    let os = match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "macOS",
        "linux" => "Linux",
        other => other,
    };
    let arch = match platform::host_arch()? {
        "x86_64" => "x64",
        "aarch64" => "ARM64",
        other => other,
    };
    let target = format!("{os} · {arch}");
    let local_tools = recipe.tools.iter().filter(|tool| tool.local).map(|tool| tool.description.clone()).collect();
    let (compatible, mismatch) = tokio::task::spawn_blocking(move || {
        let mut reason = None;
        for path in install::candidates(&recipe) {
            match install::verify_host_binary(&path, &recipe) {
                Ok(()) => return (Some(path.display().to_string()), None),
                Err(e) => {
                    reason = Some(e);
                }
            }
        }
        (None, reason)
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(Detection { target, compatible, mismatch, login_unavailable, local_tools })
}

#[derive(Serialize)]
pub struct Resume {
    binding: String,
    reuse: bool,
    setup_ready: bool,
    local_tools: bool,
}

#[tauri::command]
pub fn resume_managed_cli(
    app_handle: tauri::AppHandle,
    id: String,
    binding: Option<String>,
    server_id: Option<i64>,
) -> Result<Option<Resume>, String> {
    let binding = match server_id {
        Some(server) => super::db(&app_handle)?
            .conn
            .query_row(
                "SELECT request_id FROM app_connection WHERE server_id=?1 AND app_id=?2",
                rusqlite::params![server, id],
                |r| r.get::<_, String>(0),
            )
            .ok(),
        None => binding,
    };
    let Some(binding) = binding else {
        return Ok(None);
    };
    let Some(record) = read(&app_handle, &binding).ok().filter(|r| r.app_id == id) else {
        return Ok(None);
    };
    let setup_ready = folder(&app_handle, &binding)?.join("setup-complete").is_file();
    Ok(Some(Resume { binding, reuse: record.reuse, setup_ready,
        local_tools: record.recipe.tools.iter().any(|tool| tool.local) }))
}

#[tauri::command]
pub async fn install_managed_cli(
    app_handle: tauri::AppHandle,
    id: String,
    reuse: bool,
) -> Result<String, String> {
    let def = directory::detail(&app_handle, &id, None).await?;
    let recipe = def.connection.managed_cli.ok_or("应用没有 CLI 定义")?;
    recipe.validate()?;
    static INSTALL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = INSTALL_LOCK.lock().await;
    let root = root(&app_handle)?;
    let existing = if reuse {
        Some(install::existing(&recipe).ok_or("已有 CLI 与审核版本不一致")?)
    } else {
        None
    };
    let package = install::package(&root, &recipe, existing.as_deref()).await?;
    let binding = uuid::Uuid::new_v4().to_string();
    let folder = folder(&app_handle, &binding)?;
    fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).map_err(|e|e.to_string())?;
    }
    let name = recipe.program_name()?;
    let program = existing.unwrap_or_else(|| package.join("bin").join(name));
    let record = Installation { app_id: id, recipe, program, reuse };
    fs::write(folder.join("install.json"), serde_json::to_vec(&record).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    crate::api::skill_api::scan_skills(app_handle).await?;
    Ok(binding)
}

impl Installation {
    fn command(&self, folder: &Path, argv: &[String]) -> Result<Command, String> {
        install::verify_host_binary(&self.program, &self.recipe)?;
        let mut cmd = Command::new(&self.program);
        cmd.args(argv)
            .current_dir(folder)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        if !self.reuse {
            for (name, _) in std::env::vars_os() {
                if name
                    .to_string_lossy()
                    .to_ascii_uppercase()
                    .starts_with(&self.recipe.environment_prefix)
                {
                    cmd.env_remove(name);
                }
            }
            for key in &self.recipe.private_dirs {
                let private = folder.join(key);
                fs::create_dir_all(&private).map_err(|e| e.to_string())?;
                cmd.env(key, private);
            }
        }
        for (key, url) in &self.recipe.platform()?.update_endpoints {
            cmd.env(key, url);
        }
        Ok(cmd)
    }

    async fn output(&self, folder: &Path, argv: &[String]) -> Result<(std::process::ExitStatus, Vec<u8>), String> {
        let mut child =
            self.command(folder, argv)?.spawn().map_err(|e| format!("启动 CLI 失败：{e}"))?;
        tokio::time::timeout(Duration::from_secs(120), async {
            let mut output = Vec::new();
            child
                .stdout
                .take()
                .ok_or("CLI 没有输出通道")?
                .take(4 * 1024 * 1024 + 1)
                .read_to_end(&mut output)
                .await
                .map_err(|e| e.to_string())?;
            if output.len() > 4 * 1024 * 1024 {
                return Err("CLI 输出过大".into());
            }
            let status = child.wait().await.map_err(|e| e.to_string())?;
            Ok((status, output))
        })
        .await
        .map_err(|_| "CLI 操作超时，请核对授权或网络")?
    }

    async fn run(&self, folder: &Path, argv: &[String]) -> Result<Value, String> {
        let (status, output) = self.output(folder, argv).await?;
        let json: Value = serde_json::from_slice(&output)
            .map_err(|_| "CLI 未返回结构化结果，请检查登录与应用配置")?;
        let format = &self.recipe.result;
        if !status.success()
            || format.success.as_ref().is_some_and(|p| json.pointer(p) == Some(&Value::Bool(false)))
        {
            let hint = format.error_code.as_ref()
                .and_then(|p| json.pointer(p))
                .and_then(Value::as_str)
                .and_then(|code| format.recovery.get(code))
                .map(String::as_str)
                .unwrap_or("请检查账号授权和网络后重试");
            return Err(format!("CLI 操作失败，{hint}"));
        }
        Ok(json)
    }

    async fn run_tool(&self, folder: &Path, tool: &manifest::Tool, argv: &[String]) -> Result<String, String> {
        match tool.output {
            Some(manifest::ToolOutput::Text) => {
                let (status, bytes) = self.output(folder, argv).await?;
                if !status.success() { return Err(format!("CLI 执行失败（{status}）")); }
                String::from_utf8(bytes).map_err(|_| "CLI 输出不是有效的 UTF-8 文本".to_owned())
            }
            None => Ok(self.run(folder, argv).await?.to_string()),
        }
    }
}

fn pointer(value: &Value, paths: &[String]) -> Option<String> {
    paths.iter().filter_map(|p| value.pointer(p)).find_map(|v| {
        if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
            Some(s.to_owned())
        } else {
            v.as_u64().map(|n| n.to_string())
        }
    })
}

#[derive(Serialize)]
pub struct Account {
    id: String,
    label: Option<String>,
}

fn account_label(value: &Value, paths: &[String], id: &str) -> Option<String> {
    paths.iter().filter_map(|p| value.pointer(p)?.as_str()).map(str::trim)
        .find(|s| !s.is_empty() && *s != id)
        .map(str::to_owned)
}

async fn account(record: &Installation, dir: &Path) -> Result<Account, String> {
    let check = &record.recipe.identity;
    let value = record.run(dir, &check.argv).await?;
    identify(check, &value)
}

fn identify(check: &manifest::Identity, value: &Value) -> Result<Account, String> {
    if check.required.iter().any(|(p, want)| value.pointer(p) != Some(want)) {
        return Err("当前登录身份未通过用户身份验证".into());
    }
    let id = pointer(value, &check.ids).ok_or("未能确认当前用户的账号标识")?;
    Ok(Account { label: account_label(value, &check.labels, &id), id })
}

pub(super) async fn confirm(
    app: &tauri::AppHandle,
    def: &AppDefinition,
    binding: &str,
    expected: Option<&str>,
) -> Result<Option<String>, String> {
    let record = read(app, binding)?;
    if record.app_id != def.id || record.recipe.version != def.version {
        return Err("CLI 安装记录与应用不符".into());
    }
    let current = def.connection.managed_cli.as_ref().ok_or("缺少 CLI 工具定义")?;
    let dir = folder(app, binding)?;
    if let Some(expected) = expected {
        if expected.is_empty() || account(&record, &dir).await?.id != expected {
            return Err("当前账号已变化，请重新确认".into());
        }
    } else if !current.tools.iter().any(|tool| tool.local) {
        return Err("此应用未声明免登录工具".into());
    }
    if current.program_name()? != record.recipe.program_name()? || current.platform()?.binary_sha256 != record.recipe.platform()?.binary_sha256 {
        return Err("工具定义依赖其他 CLI 程序，请重新安装".into());
    }
    save_toolset(&dir, &record.recipe, current)
}

fn save_toolset(dir: &Path, installed: &Manifest, current: &Manifest) -> Result<Option<String>, String> {
    let snapshot = |recipe: &Manifest| serde_json::to_vec(&(&recipe.tools, &recipe.probe_tool)).map_err(|e| e.to_string());
    let bytes = snapshot(current)?;
    if bytes == snapshot(installed)? { return Ok(None); }
    // Keep the old binding usable until the connection transaction selects this exact snapshot.
    let digest = install::hash(&bytes);
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    std::io::Write::write_all(file.as_file_mut(), &bytes).map_err(|e| e.to_string())?;
    file.persist(dir.join(format!("tools-{digest}.json"))).map_err(|e| e.to_string())?;
    Ok(Some(digest))
}

fn load_toolset(dir: &Path, digest: &str, recipe: &mut Manifest) -> Result<(), String> {
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("CLI 工具清单标识无效".into());
    }
    let bytes = fs::read(dir.join(format!("tools-{digest}.json"))).map_err(|_| "请在本机重新配置工具")?;
    if install::hash(&bytes) != digest { return Err("本地工具清单已变化，请重新配置".into()); }
    (recipe.tools, recipe.probe_tool) = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    Ok(())
}

async fn connected(
    app: &tauri::AppHandle,
    server: &MCPServer,
) -> Result<(Installation, PathBuf), String> {
    let (id,binding,config): (String,String,String) = super::db(app)?.conn.query_row(
        "SELECT app_id,request_id,config FROM app_connection WHERE server_id=?1 AND status!='disconnected'",[server.id],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(|_|"CLI 应用已断开")?;
    let config: Value = serde_json::from_str(&config).map_err(|e| e.to_string())?;
    if server.command.as_deref() != Some(&binding) {
        return Err("CLI 连接已变更，请重新选择工具".into());
    }
    let mut rec = read(app, &binding)?;
    let dir = folder(app, &binding)?;
    if rec.app_id != id {
        return Err("CLI 安装记录与应用不符".into());
    }
    if let Some(digest) = config.get("toolset").and_then(Value::as_str) {
        load_toolset(&dir, digest, &mut rec.recipe)?;
    }
    if config["mode"].as_str() == Some("local") {
        select_local_tools(&mut rec.recipe)?;
        // Even a reused executable runs local tools with a private configuration directory.
        rec.reuse = false;
    } else if config["account_id"].as_str() != Some(account(&rec, &dir).await?.id.as_str()) {
        return Err("当前账号与连接不一致，请重新连接".into());
    }
    Ok((rec, dir))
}

fn select_local_tools(recipe: &mut Manifest) -> Result<(), String> {
    recipe.tools.retain(|tool| tool.local);
    if recipe.tools.is_empty() { return Err("此应用未声明免登录工具".into()); }
    recipe.probe_tool = recipe.tools.iter().find(|tool| tool.parameters.is_empty()).map(|t| t.name.clone());
    Ok(())
}

pub async fn probe(
    app: &tauri::AppHandle,
    server: &MCPServer,
) -> Result<Vec<manifest::Tool>, String> {
    let (record, dir) = connected(app, server).await?;
    if let Some(name) = &record.recipe.probe_tool {
        let tool =
            record.recipe.tools.iter().find(|t| &t.name == name).ok_or("连接验证工具缺失")?;
        record.run_tool(&dir, tool, &tool.argv).await?;
    }
    Ok(record.recipe.tools)
}

pub async fn execute(
    app: &tauri::AppHandle,
    server: &MCPServer,
    name: &str,
    parameters: &str,
    conversation: Option<i64>,
) -> Result<String, String> {
    let args =
        crate::mcp::execution_api::parse_tool_arguments(parameters).map_err(|e| e.to_string())?;
    super::access::validate_execution(app, server, name, conversation)?;
    let (rec, dir) = connected(app, server).await?;
    let tool = rec.recipe.tools.iter().find(|t| t.name == name).ok_or("未注册此 CLI 工具")?;
    let argv = tool.arguments(&args)?;
    super::access::validate_execution(app, server, name, conversation)?;
    rec.run_tool(&dir, tool, &argv).await
}

pub(crate) fn skill_program(data: &Path, skill_file: &Path) -> Option<PathBuf> {
    let packages = data.join("managed-cli/packages");
    let package = skill_file.ancestors().find(|p| p.parent() == Some(packages.as_path()))?;
    let (program, digest): (PathBuf, String) =
        serde_json::from_slice(&fs::read(package.join("runtime.json")).ok()?).ok()?;
    install::verify_binary(&program, std::env::consts::OS, platform::host_arch().ok()?, &digest)
        .ok()?;
    Some(program)
}

// Installed packages record the executable. The local helper catalog also has the
// application name, including for packages installed before displaying these groups.
fn cached_cli_names(data: &Path) -> rusqlite::Result<std::collections::HashMap<String, String>> {
    let db = rusqlite::Connection::open_with_flags(
        crate::sync::profiles::directory(data).map_err(|_|rusqlite::Error::InvalidPath(data.to_path_buf()))?.join("mcp.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let mut query = db.prepare(
        "SELECT json_extract(payload, '$.connection.managed_cli.executable'), json_extract(payload, '$.name')
         FROM app_directory_detail WHERE json_extract(payload, '$.connection.transport') = 'managed_cli'",
    )?;
    let names = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    names.collect()
}

/// Keep each application's skill identifiers stable across reviewed upgrades.
pub(crate) fn skill_sources(data: &Path) -> Vec<crate::skills::types::SkillSourceConfig> {
    use crate::skills::types::{SkillSourceConfig, SkillSourceType};
    let mut newest = std::collections::BTreeMap::new();
    let Ok(entries) = fs::read_dir(data.join("managed-cli/packages")) else {
        return vec![];
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().len() != 64 {
            continue;
        }
        let path = entry.path();
        let Some((exe, version)) = fs::read(path.join("version.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<(String, String)>(&b).ok())
        else {
            continue;
        };
        let Ok(version) = semver::Version::parse(&version) else {
            continue;
        };
        let slot = newest.entry(exe).or_insert_with(|| (version.clone(), path.clone()));
        if slot.0 < version || (slot.0 == version && slot.1 < path) {
            *slot = (version, path);
        }
    }
    let names = cached_cli_names(data).unwrap_or_default();
    newest
        .into_iter()
        .map(|(exe, (_, dir))| SkillSourceConfig {
            source_type: SkillSourceType::Custom(format!("managed_cli_{exe}")),
            display_name: format!("应用 · {}", names.get(&exe).map(String::as_str)
                .unwrap_or_else(|| exe.strip_suffix(".exe").unwrap_or(&exe))),
            paths: vec![dir.join("skills").display().to_string()],
            file_pattern: "SKILL.md".into(),
            is_enabled: true,
            is_builtin: true,
        })
        .collect()
}
