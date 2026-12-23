//! Each profile owns all business databases and its own outbox and device ID.
//! Keep the process pinned to one directory; only a restart applies a selection.
use super::*;
use crate::utils::consent::{approved, Consent};
use std::path::Path;
use std::sync::OnceLock;

const DEFAULT: &str = "default";
static ACTIVE: OnceLock<Result<String, String>> = OnceLock::new();

fn validate(value: &str) -> Result<String, String> {
    if value == DEFAULT {
        return Ok(value.into());
    }
    let id = Uuid::parse_str(value).map_err(|_| "资料目录标识无效")?;
    if id.to_string() != value {
        return Err("资料标识无效".into());
    }
    Ok(id.to_string())
}

fn selection(root: &Path) -> Result<String, String> {
    ACTIVE
        .get_or_init(|| match std::fs::read_to_string(root.join("active-sync-profile")) {
            Ok(id) => {
                let id = validate(id.trim())?;
                if id != DEFAULT && !root.join("sync-profiles").join(&id).join("name").is_file() {
                    return Err("找不到当前资料目录，请检查本机存储".into());
                }
                Ok(id)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(DEFAULT.into()),
            Err(e) => Err(e.to_string()),
        })
        .clone()
}

pub(crate) fn directory(root: &Path) -> Result<PathBuf, String> {
    let id = selection(root)?;
    if id == DEFAULT {
        Ok(root.join("db"))
    } else {
        Ok(root.join("sync-profiles").join(id).join("db"))
    }
}

#[derive(Serialize)]
pub struct Profiles {
    active: String,
    items: Vec<(String, String)>,
}

fn config(window: &tauri::WebviewWindow) -> Result<(), String> {
    if window.label() != "config" {
        return Err("仅可在设置窗口管理资料".into());
    }
    Ok(())
}

#[tauri::command]
pub fn list_sync_profiles(
    window: tauri::WebviewWindow,
    app_handle: AppHandle,
) -> Result<Profiles, String> {
    config(&window)?;
    let root = app_handle.path().app_data_dir().map_err(|e| e.to_string())?;
    let mut items = vec![(DEFAULT.to_string(), "默认资料".to_string())];
    if let Ok(entries) = std::fs::read_dir(root.join("sync-profiles")) {
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Ok(id) = validate(&entry.file_name().to_string_lossy()) else {
                continue;
            };
            if let Ok(name) = std::fs::read_to_string(entry.path().join("name")) {
                items.push((id, name));
            }
        }
    }
    Ok(Profiles { active: selection(&root)?, items })
}

#[tauri::command]
pub async fn switch_sync_profile(
    window: tauri::WebviewWindow,
    app_handle: AppHandle,
    id: Option<String>,
    name: Option<String>,
    confirmed_prompt: Option<String>,
) -> Result<Consent<()>, String> {
    config(&window)?;
    let root = app_handle.path().app_data_dir().map_err(|e| e.to_string())?;
    let profiles = list_sync_profiles(window, app_handle.clone())?;
    let (id, title, new) = if let Some(id) = id {
        let (_, title) =
            profiles.items.iter().find(|(key, _)| key == &id).ok_or("没有找到目标资料")?;
        if id == profiles.active {
            return Ok(Consent::Done { value: () });
        }
        (validate(&id)?, title.clone(), false)
    } else {
        let name = name.unwrap_or_default().trim().to_string();
        if name.is_empty()
            || name.chars().count() > 40
            || name.chars().any(char::is_control)
            || profiles.items.iter().any(|(_, v)| v == &name)
        {
            return Err("请输入未使用的资料名称，最多 40 个字符".into());
        }
        (Uuid::new_v4().to_string(), name, true)
    };
    let prompt = format!("将重启 AIPP 并打开「{title}」。未保存的输入和正在执行的任务会中断，原资料和未上传的编辑保留在本机。");
    if !approved(&prompt, confirmed_prompt.as_deref()) {
        return Ok(Consent::Confirm { prompt });
    }
    if new {
        let path = root.join("sync-profiles").join(&id);
        std::fs::create_dir_all(path.join("db")).map_err(|e| e.to_string())?;
        std::fs::write(path.join("name"), title).map_err(|e| e.to_string())?;
    }
    let tmp = tempfile::NamedTempFile::new_in(&root).map_err(|e| e.to_string())?;
    std::fs::write(tmp.path(), id).map_err(|e| e.to_string())?;
    tmp.as_file().sync_all().map_err(|e| e.to_string())?;
    tmp.persist(root.join("active-sync-profile")).map_err(|e| e.to_string())?;
    app_handle.request_restart();
    Ok(Consent::Done { value: () })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_sync_profile_only_accepts_canonical_directory_ids() {
        let id = Uuid::new_v4().to_string();
        assert_eq!(validate(&id).unwrap(), id);
        for value in ["", "../db", "../default", "C:\\", "default/other"] {
            assert!(validate(value).is_err());
        }
    }
}
