//! Device-local, self-contained npm MCP packages. Only an explicit connect may install.
use super::{catalog::AppDefinition, db};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use std::{fs, path::{Path, PathBuf}, time::Duration};
use tauri::Manager;
use tokio::process::Command;

pub const PREFIX: &str = "local-mcp:";
const LIMIT: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub package: String,
    pub version: String,
    pub integrity: String,
    pub node_min: String,
    pub targets: Vec<String>,
}

fn part(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

impl Manifest {
    fn url(&self) -> String {
        let name = self.package.rsplit('/').next().unwrap_or_default();
        format!("https://registry.npmjs.org/{}/-/{name}-{}.tgz", self.package, self.version)
    }

    pub fn validate(&self) -> Result<(), String> {
        let valid = match self.package.split_once('/') {
            Some((scope, name)) => scope.strip_prefix('@').is_some_and(part) && part(name),
            None => part(&self.package),
        };
        if !valid || self.package.len() > 214 || semver::Version::parse(&self.version).is_err()
            || semver::Version::parse(&self.node_min).is_err() || self.targets.is_empty()
            || !self.integrity.strip_prefix("sha512-").and_then(|s| STANDARD.decode(s).ok()).is_some_and(|v| v.len() == 64) {
            return Err("本机 MCP 的包名、固定版本、平台或 SHA-512 摘要无效".into());
        }
        Ok(())
    }

    fn check_target(&self) -> Result<(), String> {
        self.validate()?;
        let target = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
        if cfg!(mobile) || !self.targets.contains(&target) {
            return Err(format!("此本机 MCP 不支持 {target}"));
        }
        Ok(())
    }

    fn verify(&self, bytes: &[u8]) -> Result<(), String> {
        if bytes.len() > LIMIT || format!("sha512-{}", STANDARD.encode(Sha512::digest(bytes))) != self.integrity {
            return Err("npm 包超出大小限制或 SHA-512 校验失败".into());
        }
        Ok(())
    }
}

fn recipe(app: &AppDefinition) -> Result<&Manifest, String> {
    super::catalog::validate_app(app)?;
    app.connection.local_mcp.as_ref().ok_or_else(|| "缺少本机 MCP 声明".into())
}

fn fingerprint(app: &AppDefinition) -> Result<String, String> {
    let manifest = recipe(app)?;
    let mut data = serde_json::to_vec(&(&app.id, &app.publisher, &app.version, manifest)).map_err(|e| e.to_string())?;
    if !app.fields.is_empty() {
        data.extend(serde_json::to_vec(&(&app.fields,&app.form)).map_err(|e| e.to_string())?);
    }
    Ok(hex::encode(Sha256::digest(data)))
}

async fn node(manifest: &Manifest) -> Result<(PathBuf, String), String> {
    manifest.check_target()?;
    let path = which::which("node").ok().filter(|p| p.is_absolute())
        .or_else(|| ["/opt/homebrew/bin/node", "/usr/local/bin/node"].into_iter()
            .map(PathBuf::from).find(|p| cfg!(target_os="macos") && p.is_file()))
        .ok_or("未检测到 Node.js，请安装 Node.js LTS 后重新检测")?;
    let mut cmd = Command::new(&path);
    crate::utils::background_process::hide_console(cmd.as_std_mut());
    let result = tokio::time::timeout(Duration::from_secs(5), cmd.arg("--version").kill_on_drop(true).output())
        .await.map_err(|_| "检测 Node.js 超时")?.map_err(|e| e.to_string())?;
    let version = String::from_utf8_lossy(&result.stdout).trim().trim_start_matches('v').to_string();
    if !result.status.success() || semver::Version::parse(&version).map_err(|_| "无法读取 Node.js 版本")?
        < semver::Version::parse(&manifest.node_min).map_err(|_| "Node.js 版本要求无效")? {
        return Err(format!("需要 Node.js {} 或更高版本", manifest.node_min));
    }
    Ok((path, version))
}

#[tauri::command]
pub async fn inspect_local_mcp(app_handle: tauri::AppHandle, id: String) -> Result<serde_json::Value, String> {
    let app = super::directory::detail(&app_handle, &id, None).await?;
    if app.id != id { return Err("本机 MCP 应用身份不匹配".into()); }
    let manifest = recipe(&app)?;
    let (path, version) = node(manifest).await?;
    let database = db(&app_handle)?;
    let servers = database.get_mcp_servers().map_err(|e| e.to_string())?;
    let mut related = std::collections::HashSet::new();
    let mut statement = database.conn.prepare("SELECT server_id, definition FROM app_connection").map_err(|e| e.to_string())?;
    let rows = statement.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))).map_err(|e| e.to_string())?;
    for row in rows {
        let (server_id, raw) = row.map_err(|e| e.to_string())?;
        if let Ok(other) = serde_json::from_str::<AppDefinition>(&raw) {
            if other.id == app.id || (app.plugin_source.is_some() && other.plugin_source == app.plugin_source)
                || other.connection.local_mcp.is_some_and(|m| m.package == manifest.package) {
                related.insert(server_id);
            }
        }
    }
    let binary = manifest.package.rsplit('/').next().unwrap_or_default();
    let matches: Vec<_> = servers.iter().filter(|s| s.transport_type == "stdio" && (related.contains(&s.id)
        || s.command.as_deref().is_some_and(|cmd| cmd.split_whitespace().any(|word| {
            let arg = word.trim_matches(['"', '\'']);
            arg == manifest.package || arg.strip_prefix(&manifest.package).is_some_and(|v| v.starts_with('@'))
                || Path::new(arg).file_stem().is_some_and(|name| name == binary)
        }))))
        .map(|s| serde_json::json!({"id":s.id,"name":s.name,"enabled":s.is_enabled})).collect();
    Ok(serde_json::json!({"node":path,"version":version,"confirmation":fingerprint(&app)?,
        "manifest":manifest,"matches":matches,"publisher":app.publisher}))
}

fn unpack(bytes: &[u8], root: &Path, manifest: &Manifest) -> Result<PathBuf, String> {
    manifest.verify(bytes)?;
    use std::io::Read;
    let decoded = flate2::read::GzDecoder::new(bytes).take(136 * 1024 * 1024);
    let mut archive = tar::Archive::new(decoded);
    let mut remaining = 128 * 1024 * 1024u64;
    for (i, entry) in archive.entries().map_err(|e| e.to_string())?.enumerate() {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let name = entry.path().map_err(|e| e.to_string())?.into_owned();
        if i >= 8192 || !entry.header().entry_type().is_file() || !name.starts_with("package")
            || name.to_string_lossy().contains([':', '\\'])
            || !name.components().all(|c| matches!(c, std::path::Component::Normal(_))) {
            return Err("npm 包包含不支持的文件或路径".into());
        }
        remaining = remaining.checked_sub(entry.size()).ok_or("npm 包解压超限")?;
        let dest = root.join(name);
        fs::create_dir_all(dest.parent().ok_or("无效的文件名")?).map_err(|e| e.to_string())?;
        let mut file = fs::File::create_new(dest).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut file).map_err(|e| e.to_string())?;
    }
    let meta: serde_json::Value = serde_json::from_slice(&fs::read(root.join("package/package.json")).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if meta["name"] != manifest.package || meta["version"] != manifest.version
        || ["dependencies","optionalDependencies","peerDependencies"].iter().any(|k| meta[*k].as_object().is_some_and(|v| !v.is_empty())) {
        return Err("包身份不符或需要额外安装依赖，仅支持自包含 npm 包".into());
    }
    let bin = meta["bin"].as_str().or_else(|| meta["bin"].as_object().filter(|o| o.len()==1)?.values().next()?.as_str())
        .ok_or("需要唯一的 Node.js 启动入口")?;
    let path = Path::new(bin.trim_start_matches("./"));
    if bin.contains([':', '\\']) || !path.components().all(|c| matches!(c, std::path::Component::Normal(_)))
        || !root.join("package").join(path).is_file() {
        return Err("无效的 Node.js 启动入口".into());
    }
    Ok(root.join("package").join(path))
}

fn location(handle: &tauri::AppHandle, token: &str) -> Result<PathBuf, String> {
    let id = uuid::Uuid::parse_str(token).map_err(|_| "本机 MCP 绑定无效")?;
    Ok(handle.path().app_local_data_dir().map_err(|e| e.to_string())?.join("local-mcp").join(id.to_string()))
}

fn launch(node: PathBuf, entry: PathBuf) -> Command {
    let mut cmd = Command::new(node);
    crate::utils::background_process::hide_console(cmd.as_std_mut());
    cmd.current_dir(entry.parent().unwrap()).arg(entry).kill_on_drop(true)
        .env_remove("NODE_OPTIONS").env_remove("NODE_PATH");
    cmd
}

async fn probe(command: Command) -> Result<Vec<rmcp::model::Tool>, String> {
    use rmcp::ServiceExt;
    let transport = rmcp::transport::TokioChildProcess::new(command).map_err(|e| e.to_string())?;
    let client = crate::mcp::util::client_config(None).serve(transport).await.map_err(|e| format!("MCP 初始化失败：{e}"))?;
    let tools = client.list_all_tools().await.map_err(|e| format!("获取工具列表失败：{e}"))?;
    let _ = client.cancel().await;
    if tools.is_empty() { return Err("本机 MCP 未返回工具".into()); }
    Ok(tools)
}

pub(super) async fn install(handle: &tauri::AppHandle, app: &AppDefinition, values: &std::collections::HashMap<String,String>)
    -> Result<(String,crate::mcp::registry_api::Discovery), String> {
    let confirmation = values.get("confirmation");
    let (mut config, secrets) = app.configuration(values)?;
    let redactor=crate::mcp::http_transport::ResponseRedactor::new(secrets.headers.values().cloned());
    config.extend(secrets.headers);
    let digest = fingerprint(app)?;
    if confirmation != Some(&digest) { return Err("安装内容已变化，请重新检测并确认".into()); }
    let manifest = recipe(app)?;
    let (program, _) = node(manifest).await?;
    let mut response = super::oauth::http()?.get(manifest.url()).send().await.map_err(|e| e.to_string())?
        .error_for_status().map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        if bytes.len()+chunk.len() > LIMIT { return Err("npm 包超过 32 MiB".into()); }
        bytes.extend_from_slice(&chunk);
    }
    let token = uuid::Uuid::new_v4().to_string();
    let dest = location(handle, &token)?;
    let parent = dest.parent().ok_or("安装目录无效")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let temp = tempfile::tempdir_in(parent).map_err(|e| e.to_string())?;
    let recipe = manifest.clone();
    let (temp, staging, entry) = tokio::task::spawn_blocking(move || {
        let staging = tempfile::tempdir_in(temp.path()).map_err(|e| e.to_string())?;
        let entry = unpack(&bytes, staging.path(), &recipe)?;
        fs::write(temp.path().join("verified.tgz"), bytes).map_err(|e| e.to_string())?;
        fs::write(temp.path().join("receipt"), digest).map_err(|e| e.to_string())?;
        Ok::<_, String>((temp, staging, entry))
    }).await.map_err(|e| e.to_string())??;
    let mut command = launch(program,entry);
    if let Some(form) = &app.form { form.apply_local(&mut command,&config); }
    let tools=tokio::time::timeout(Duration::from_secs(30), probe(command)).await.map_err(|_| "本机 MCP 连接超时")?
        .map_err(|e| if app.fields.iter().any(|f|f.secret) { "本机 MCP 验证失败，请检查凭据".to_owned() } else { e })?;
    drop(staging);
    fs::rename(temp.path(), dest).map_err(|e| e.to_string())?;
    let tools=tools.into_iter().map(|tool| crate::mcp::registry_api::SimpleTool::from_mcp(tool,&redactor)).collect();
    Ok((format!("{PREFIX}{token}"),(Some(tools),None,None)))
}

pub async fn prepare(handle: &tauri::AppHandle, server: &crate::db::mcp_db::MCPServer)
    -> Result<(Command, tempfile::TempDir, Vec<String>), String> {
    let binding = server.command.as_deref().ok_or("本机 MCP 缺少绑定")?;
    let root = location(handle, binding.strip_prefix(PREFIX).ok_or("本机 MCP 绑定无效")?)?;
    let (app,mut values,reference): (AppDefinition,std::collections::HashMap<String,String>,Option<String>) = {
        let db = db(handle)?;
        let (raw,config,reference): (String,String,Option<String>) = db.conn.query_row("SELECT definition,config,credential_ref FROM app_connection WHERE server_id=?1", [server.id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)))
            .map_err(|_| "本机 MCP 连接不存在")?;
        (serde_json::from_str(&raw).map_err(|e| e.to_string())?,serde_json::from_str(&config).map_err(|e|e.to_string())?,reference)
    };
    super::catalog::validate_app(&app)?;
    if fs::read_to_string(root.join("receipt")).ok() != Some(fingerprint(&app)?) {
        return Err("请在此设备重新确认并安装本机 MCP".into());
    }
    let manifest = recipe(&app)?.clone();
    let (program, _) = node(&manifest).await?;
    let (temp, entry) = tokio::task::spawn_blocking(move || {
        let temp = tempfile::tempdir_in(&root).map_err(|e| e.to_string())?;
        let bytes = fs::read(root.join("verified.tgz")).map_err(|e| e.to_string())?;
        let entry = unpack(&bytes, temp.path(), &manifest)?;
        Ok::<_, String>((temp, entry))
    }).await.map_err(|e| e.to_string())??;
    let current = db(handle)?.get_mcp_server(server.id).map_err(|e| e.to_string())?;
    if !current.is_enabled || current.command != server.command || current.transport_type != "stdio" { return Err("本机 MCP 已停用或重新配置".into()); }
    super::guard_enable(handle, server.id)?;
    if let Some(reference) = reference {
        let secrets = super::credentials::resolve(handle,&reference,&app.connection.url,server.id).await?;
        values.extend(secrets.headers);
    }
    let (mut config,secrets)=app.configuration(&values)?;
    let sensitive = secrets.headers.values().cloned().collect();
    config.extend(secrets.headers);
    let mut command=launch(program,entry);
    if let Some(form)=&app.form { form.apply_local(&mut command,&config); }
    Ok((command, temp, sensitive))
}

// Settings-only read check. No caller-selected command, tool or arguments.
#[tauri::command]
pub async fn check_jianying_drafts(app_handle: tauri::AppHandle, server_id: i64) -> Result<String, String> {
    use rmcp::ServiceExt;
    let server = {
        let database = db(&app_handle)?;
        let raw: String = database.conn.query_row(
            "SELECT definition FROM app_connection WHERE server_id=?1 AND app_id='jianying' AND status IN ('available','unchecked')",
            [server_id], |r| r.get(0)).map_err(|_| "请先测试剪映连接")?;
        let app: AppDefinition = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        if recipe(&app)?.package != "@capcut/jianying-mcp" { return Err("请检查剪映安装来源".into()); }
        let tools = database.get_mcp_server_tools(server_id).map_err(|e| e.to_string())?;
        if !tools.iter().any(|t| t.tool_name == "list_projects" && t.is_enabled) {
            return Err("请先在工具列表中启用 list_projects".into());
        }
        database.get_mcp_server(server_id).map_err(|e| e.to_string())?
    };
    tokio::time::timeout(Duration::from_secs(45), async {
        let (command, _files, sensitive) = prepare(&app_handle, &server).await?;
        if !sensitive.is_empty() { return Err("此快捷检查不支持带凭据的本机程序".into()); }
        let transport = rmcp::transport::TokioChildProcess::new(command).map_err(|e| e.to_string())?;
        let client = crate::mcp::util::client_config(None).serve(transport).await.map_err(|e| e.to_string())?;
        let result = client.call_tool(rmcp::model::CallToolRequestParams::new("list_projects").with_arguments(Default::default())).await.map_err(|e| e.to_string())?;
        let _ = client.cancel().await;
        let text = result.content.iter().filter_map(|c| c.as_text()).map(|t| t.text.as_str()).collect::<Vec<_>>().join("\n");
        if result.is_error.unwrap_or(false) { return Err(format!("剪映查询失败：{}", text.chars().take(350).collect::<String>())); }
        let data = result.structured_content.or_else(|| serde_json::from_str(&text).ok());
        let count = data.as_ref().and_then(|v| v.get("totalMatched").or_else(|| v.pointer("/data/totalMatched"))).and_then(|n| n.as_u64());
        Ok(count.map_or_else(|| "剪映已响应草稿查询".to_string(), |n| format!("草稿查询成功，共 {n} 个项目")))
    }).await.map_err(|_| "查询超时，请检查剪映电脑版是否正常启动")?
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Manifest {
        Manifest {
            package: "@capcut/jianying-mcp".into(), version: "0.8.116".into(),
            integrity: "sha512-bBCX6nuEd1u4X3aLqKMTWOplaC4wUJg0ZreaT9f9Yv4Amnlgu1zw/ssHLY+AIfCW9Ll4AoStDbHzOXv1dBrYjw==".into(),
            node_min: "18.17.0".into(), targets: vec!["windows-x86_64".into(),"macos-aarch64".into(),"macos-x86_64".into()],
        }
    }
    #[test]
    fn fixed_npm_source_only() {
        let mut spec = sample();
        assert!(spec.validate().is_ok());
        assert_eq!(spec.url(), "https://registry.npmjs.org/@capcut/jianying-mcp/-/jianying-mcp-0.8.116.tgz");
        assert!(spec.verify(b"modified").is_err());
        for name in ["../package","https://example.com","pkg;echo","@capcut/../file","-x","@/name"] {
            spec.package = name.into();
            assert!(spec.validate().is_err());
        }
        spec = sample();
        spec.version = "latest".into();
        assert!(spec.validate().is_err());
    }
    #[tokio::test]
    #[ignore = "Requires the pinned Jianying npm tarball and a supported desktop"]
    async fn real_jianying_discovery() {
        let spec = sample();
        let bytes = fs::read(std::env::var("AIPP_JIANYING_ARCHIVE").unwrap()).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let entry = unpack(&bytes, temp.path(), &spec).unwrap();
        let (program, _) = node(&spec).await.unwrap();
        let count = tokio::time::timeout(Duration::from_secs(40), probe(launch(program, entry))).await.unwrap().unwrap().len();
        println!("Jianying tools: {count}");
        assert!(count > 0);
    }
}
