//! The tool review and the file operation must agree on the executing conversation.
use super::workspace::{workspace_path, ARTIFACTS_DIR_NAME};
use serde_json::Value;
use std::fs;
use std::path::{Component, Path, PathBuf};
use tauri::{AppHandle, Manager};

pub(crate) struct ArtifactFiles {
    workspace: PathBuf,
}

impl ArtifactFiles {
    pub(crate) fn for_conversation(app: &AppHandle, cid: i64) -> Result<Self, String> {
        let data = app.path().app_data_dir().map_err(|e| format!("获取应用数据目录失败：{e}"))?;
        Ok(Self::new(&data, cid))
    }

    pub(crate) fn new(data: &Path, cid: i64) -> Self {
        Self { workspace: workspace_path(data, cid) }
    }

    /// Only the dedicated tool accepts a relative path. Never take a conversation
    /// or an operation name from the caller to dispatch arbitrary file tools.
    pub(crate) fn resolve(&self, args: &Value) -> Result<(&'static str, PathBuf), String> {
        if args.get("conversation_id").is_some() {
            return Err("artifact_file 只能操作当前会话，不能指定 conversation_id".into());
        }
        let operation = match args["action"].as_str() {
            Some("read") => "read_file",
            Some("write") => "write_file",
            Some("edit") => "edit_file",
            _ => return Err("artifact_file 的 action 必须是 read、write 或 edit".into()),
        };
        let name = args["file_path"].as_str().ok_or("artifact_file 缺少 file_path")?;
        // Match show_artifact's handling of Windows-style project paths on every host.
        let name = name.replace('\\', "/");
        if Path::new(&name).components().any(|part| !matches!(part, Component::Normal(_))) {
            return Err("请使用相对 artifacts_dir 的工程文件路径".into());
        }
        let path = self.workspace.join(ARTIFACTS_DIR_NAME).join(name);
        self.check(&path)?;
        Ok((operation, path))
    }

    pub(crate) fn contains_directory(&self, path: &Path) -> bool {
        path.is_dir() && crate::utils::path_utils::is_path_under_trusted(path, &self.workspace)
    }

    pub(crate) fn exempts(&self, command: Option<&str>, tool: &str, args: &Value) -> bool {
        match (command, tool) {
            (Some("aipp:artifact"), "artifact_file") => {
                matches!(args["action"].as_str(), Some("write" | "edit"))
                    && self.resolve(args).is_ok()
            }
            (Some("aipp:operation"), "write_file" | "edit_file") => {
                args["file_path"].as_str().is_some_and(|path| self.check(Path::new(path)).is_ok())
            }
            _ => false,
        }
    }

    pub(crate) fn check(&self, path: &Path) -> Result<(), String> {
        let base = self.workspace.join(ARTIFACTS_DIR_NAME);
        let relative =
            path.strip_prefix(&base).map_err(|_| "文件必须位于当前会话的 artifacts_dir 内")?;
        if !path.is_absolute() || relative.components().count() < 2 {
            return Err("file_path 应包含工程名和文件名，例如 demo/index.html".into());
        }
        for part in relative.components() {
            let Component::Normal(name) = part else {
                return Err("Artifact 文件路径不能包含上级目录".into());
            };
            let name = name.to_str().ok_or("Artifact 文件名无效")?;
            if name.eq_ignore_ascii_case(".aipp")
                || name.contains([':', '\0', '<', '>'])
                || name.ends_with(['.', ' '])
            {
                return Err(format!("无效的 Artifact 路径段：{name}"));
            }
            #[cfg(windows)]
            if is_device_name(name) {
                return Err(format!("Artifact 文件不能使用设备名：{name}"));
            }
        }

        // First writes commonly have several missing parents. Inspect every existing
        // component, including the workspace itself and dangling links.
        let data = self.workspace.ancestors().nth(2).ok_or("缺少应用数据目录")?;
        let mut current = data.to_owned();
        let suffix = path.strip_prefix(data).map_err(|_| "Artifact 文件路径无效")?;
        for part in suffix.components() {
            current.push(part);
            let metadata = match fs::symlink_metadata(&current) {
                Ok(meta) => meta,
                Err(e)
                    if e.kind() == std::io::ErrorKind::NotFound && current.starts_with(&base) =>
                {
                    return Ok(());
                }
                Err(e) => {
                    return Err(format!(
                        "检查 Artifact 路径 {} 失败，请先获取工作区：{e}",
                        current.display()
                    ))
                }
            };
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if metadata.file_attributes() & 0x400 != 0 {
                    return Err(format!("Artifact 路径不能包含重解析点：{}", current.display()));
                }
            }
            if current == path {
                if !metadata.is_file() || !single_link(path, &metadata) {
                    return Err("Artifact 目标必须是无链接的普通文件".into());
                }
            } else if !metadata.is_dir() {
                return Err(format!("Artifact 路径必须是普通目录：{}", current.display()));
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "NUL" | "CON" | "PRN" | "AUX" | "CONIN$" | "CONOUT$")
        || stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT")).is_some_and(|n| {
            matches!(n, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        })
}

#[cfg(windows)]
fn single_link(path: &Path, _: &fs::Metadata) -> bool {
    fs::File::open(path)
        .and_then(|file| winapi_util::file::information(&file))
        .is_ok_and(|info| info.number_of_links() == 1)
}

#[cfg(unix)]
fn single_link(_: &Path, meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.nlink() == 1
}

#[cfg(test)]
#[path = "files_tests.rs"]
mod tests;
