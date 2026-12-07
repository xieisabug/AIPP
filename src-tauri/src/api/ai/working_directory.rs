//! Configuration readback and process launch must resolve the same directory set.
use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};
use crate::db::{
    assistant_db::{AssistantDatabase, AssistantModelConfig},
    conversation_db::{ConversationDatabase, Repository},
    llm_db::{LLMDatabase, LLMProviderConfig},
    workspace_db::{self, normalize_slot_key},
};
use crate::errors::AppError;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResolvedWorkspaceSlot {
    pub slot_key: String,
    pub path: String,
    pub is_primary: bool,
    pub worktree_id: Option<i64>,
    /// `"conversation_override" | "conversation_added" | "assistant_workspace" | "assistant_config" | "provider_default" | "home_fallback"`
    pub source: String,
    pub trusted: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversationWorkspaces {
    pub primary: Option<PathBuf>,
    pub additional: Vec<PathBuf>,
    pub slots: Vec<ResolvedWorkspaceSlot>,
}

impl ConversationWorkspaces {
    pub(crate) fn replacement_is_primary(&self, slot_key: &str) -> bool {
        self.slots.iter().find(|slot| slot.slot_key == slot_key).is_none_or(|slot| slot.is_primary)
    }

    pub fn all_paths(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Some(primary) = &self.primary {
            out.push(primary.clone());
        }
        out.extend(self.additional.iter().cloned());
        out
    }

    pub fn additional_strings(&self) -> Vec<String> {
        self.additional.iter().map(|p| p.to_string_lossy().into_owned()).collect()
    }
}

/// Drivers that natively accept multiple workspace roots alongside the primary cwd.
pub(crate) fn driver_supports_multi_workspace(driver_id: &str) -> bool {
    matches!(driver_id, "claude_sdk" | "codex_app_server" | "cursor" | "kiro" | "antigravity" | "opencode")
}

/// Whether a provider `api_type` supports multiple workspaces on an Agent assistant.
pub(crate) fn provider_api_supports_multi_workspace(api_type: &str, configs: &[LLMProviderConfig]) -> bool {
    match crate::api::ai::agent_driver::session::AgentSessionKind::from_provider(api_type, configs) {
        Ok(crate::api::ai::agent_driver::session::AgentSessionKind::Claude)
        | Ok(crate::api::ai::agent_driver::session::AgentSessionKind::Codex) => true,
        _ => false,
    }
}

pub(crate) fn from_configs(
    models: &[AssistantModelConfig],
    providers: &[LLMProviderConfig],
    expand_tilde: bool,
) -> Result<PathBuf, AppError> {
    resolve(configured_path(models, providers), expand_tilde, dirs::home_dir)
}

fn configured_path<'a>(
    models: &'a [AssistantModelConfig],
    providers: &'a [LLMProviderConfig],
) -> Option<&'a str> {
    models.iter().find(|c| c.name == "acp_working_directory")
        .and_then(|c| c.value.as_deref()).map(str::trim).filter(|s| !s.is_empty())
        .or_else(|| providers.iter().find(|c| c.name == "acp_working_directory")
            .map(|c| c.value.trim()).filter(|s| !s.is_empty()))
}

/// Only a configured directory grants file access. The launch fallback to home does not.
pub(crate) fn configured_workspace(
    models: &[AssistantModelConfig],
    providers: &[LLMProviderConfig],
    expand_tilde: bool,
) -> Result<Option<PathBuf>, AppError> {
    configured_path(models, providers)
        .map(|path| resolve(Some(path), expand_tilde, dirs::home_dir))
        .transpose()
}

pub(crate) fn resolve_assistant_workspaces(
    assistant_db: &AssistantDatabase,
    llm_db: &LLMDatabase,
    assistant_id: i64,
    expand_tilde: bool,
) -> Result<ConversationWorkspaces, AppError> {
    let assistant = assistant_db
        .get_assistant(assistant_id)
        .map_err(|e| AppError::DatabaseError(format!("读取助手 {assistant_id} 失败：{e}")))?;
    let is_agent = assistant.assistant_type == Some(4);
    let stored = assistant_db
        .get_assistant_workspaces(assistant_id)
        .map_err(|e| AppError::DatabaseError(format!("读取助手 {assistant_id} 工作区失败：{e}")))?;

    let mut slots: Vec<ResolvedWorkspaceSlot> = Vec::new();
    let mut seen_keys = std::collections::HashSet::new();

    if is_agent {
        let model_configs = assistant_db
            .get_assistant_model_configs(assistant_id)
            .unwrap_or_default();
        let models = assistant_db
            .get_assistant_model(assistant_id)
            .unwrap_or_default();
        let provider_configs = crate::api::assistant_api::resolve_acp_provider_id(&models, &model_configs)
            .and_then(|pid| llm_db.get_llm_provider_config(pid).ok())
            .unwrap_or_default();

        // 1) Primary directory: explicit primary row in assistant_workspace, else configured acp_working_directory,
        // else first assistant_workspace row, else home fallback.
        let primary_entry: Option<(PathBuf, String)> = if let Some(pri) = stored.iter().find(|w| w.is_primary) {
            Some((resolve(Some(pri.path.as_str()), expand_tilde, dirs::home_dir)?, "assistant_workspace".to_string()))
        } else if let Some(cfg_path) = configured_path(&model_configs, &provider_configs) {
            let source = if model_configs.iter().any(|c| c.name == "acp_working_directory" && c.value.as_deref().map(str::trim).is_some_and(|v| !v.is_empty())) {
                "assistant_config"
            } else {
                "provider_default"
            };
            Some((resolve(Some(cfg_path), expand_tilde, dirs::home_dir)?, source.to_string()))
        } else if let Some(first) = stored.first() {
            Some((resolve(Some(first.path.as_str()), expand_tilde, dirs::home_dir)?, "assistant_workspace".to_string()))
        } else {
            Some((resolve(None, expand_tilde, dirs::home_dir)?, "home_fallback".to_string()))
        };

        if let Some((pri_path, source)) = primary_entry {
            let text = pri_path.to_string_lossy().into_owned();
            let key = normalize_slot_key(&text);
            seen_keys.insert(key.clone());
            slots.push(ResolvedWorkspaceSlot {
                slot_key: key,
                path: text,
                is_primary: true,
                worktree_id: None,
                trusted: source != "home_fallback",
                source,
            });
        }

        // 2) Additional workspaces from assistant_workspace (deduplicated against primary)
        for ws in &stored {
            let resolved = resolve(Some(ws.path.as_str()), expand_tilde, dirs::home_dir)?;
            let text = resolved.to_string_lossy().into_owned();
            let key = normalize_slot_key(&text);
            if key.is_empty() || !seen_keys.insert(key.clone()) {
                continue;
            }
            slots.push(ResolvedWorkspaceSlot {
                slot_key: key,
                path: text,
                is_primary: false,
                worktree_id: None,
                source: "assistant_workspace".to_string(),
                trusted: true,
            });
        }
    } else {
        for (idx, ws) in stored.iter().enumerate() {
            let resolved = resolve(Some(ws.path.as_str()), expand_tilde, dirs::home_dir)?;
            let text = resolved.to_string_lossy().into_owned();
            let key = normalize_slot_key(&text);
            if key.is_empty() || !seen_keys.insert(key.clone()) {
                continue;
            }
            slots.push(ResolvedWorkspaceSlot {
                slot_key: key,
                path: text,
                is_primary: idx == 0,
                worktree_id: None,
                source: "assistant_workspace".to_string(),
                trusted: true,
            });
        }
    }

    Ok(finalize_workspaces(slots))
}

pub(crate) fn apply_conversation_overrides(
    base: ConversationWorkspaces,
    overrides: &[workspace_db::ConversationWorkspaceRecord],
    expand_tilde: bool,
) -> Result<ConversationWorkspaces, AppError> {
    if overrides.is_empty() {
        return Ok(base);
    }

    let mut slots = base.slots;
    let mut removed_keys = std::collections::HashSet::new();
    for ov in overrides {
        if ov.origin == "removed" {
            removed_keys.insert(ov.slot_key.clone());
        }
    }
    slots.retain(|s| !removed_keys.contains(&s.slot_key));

    let has_explicit_primary = overrides
        .iter()
        .any(|o| o.origin != "removed" && o.is_primary);
    if has_explicit_primary {
        for slot in &mut slots {
            slot.is_primary = false;
        }
    }

    for ov in overrides {
        if ov.origin == "removed" {
            continue;
        }
        let resolved = resolve(Some(ov.path.as_str()), expand_tilde, dirs::home_dir)?;
        let path_str = resolved.to_string_lossy().into_owned();
        let source = if ov.origin == "added" {
            "conversation_added".to_string()
        } else {
            "conversation_override".to_string()
        };

        if let Some(existing) = slots.iter_mut().find(|s| s.slot_key == ov.slot_key) {
            existing.path = path_str;
            existing.worktree_id = ov.worktree_id;
            existing.source = source;
            existing.trusted = existing.trusted || ov.trusted;
            if ov.is_primary {
                existing.is_primary = true;
            }
        } else if ov.is_primary && ov.origin == "override" {
            // Override targeting primary slot when base slot key differed (e.g. home fallback)
            if let Some(first) = slots.first_mut() {
                first.slot_key = ov.slot_key.clone();
                first.path = path_str;
                first.worktree_id = ov.worktree_id;
                first.is_primary = true;
                first.source = source;
                first.trusted = first.trusted || ov.trusted;
            } else {
                slots.push(ResolvedWorkspaceSlot {
                    slot_key: ov.slot_key.clone(),
                    path: path_str,
                    is_primary: true,
                    worktree_id: ov.worktree_id,
                    source,
                    trusted: ov.trusted,
                });
            }
        } else {
            // Avoid duplicating an identical active path already in slots
            let path_key = normalize_slot_key(&path_str);
            if !slots.iter().any(|s| normalize_slot_key(&s.path) == path_key) {
                slots.push(ResolvedWorkspaceSlot {
                    slot_key: ov.slot_key.clone(),
                    path: path_str,
                    is_primary: ov.is_primary,
                    worktree_id: ov.worktree_id,
                    source,
                    trusted: ov.trusted,
                });
            }
        }
    }

    Ok(finalize_workspaces(slots))
}

fn finalize_workspaces(mut slots: Vec<ResolvedWorkspaceSlot>) -> ConversationWorkspaces {
    // Ensure primary is first if present; otherwise promote slot 0.
    if let Some(pos) = slots.iter().position(|s| s.is_primary) {
        if pos != 0 {
            let primary_slot = slots.remove(pos);
            slots.insert(0, primary_slot);
        }
        for (i, s) in slots.iter_mut().enumerate() {
            s.is_primary = i == 0;
        }
    } else if let Some(first) = slots.first_mut() {
        first.is_primary = true;
    }

    let primary = slots.first().map(|s| PathBuf::from(&s.path));
    let additional = slots
        .iter()
        .skip(1)
        .map(|s| PathBuf::from(&s.path))
        .collect();
    ConversationWorkspaces {
        primary,
        additional,
        slots,
    }
}

pub(crate) fn resolve_conversation_workspaces(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    expand_tilde: bool,
) -> Result<ConversationWorkspaces, AppError> {
    let conv_db = ConversationDatabase::new(app_handle)?;
    let conv = conv_db
        .conversation_repo()?
        .read(conversation_id)?
        .ok_or_else(|| AppError::UnknownError(format!("会话 {conversation_id} 不存在")))?;
    let base = if let Some(assistant_id) = conv.assistant_id {
        let assistant_db = AssistantDatabase::new(app_handle)?;
        let llm_db = LLMDatabase::new(app_handle)?;
        resolve_assistant_workspaces(&assistant_db, &llm_db, assistant_id, expand_tilde)?
    } else {
        ConversationWorkspaces::default()
    };
    let conn = conv_db.get_connection()?;
    let overrides = workspace_db::list_conversation_workspaces(&conn, conversation_id)
        .map_err(|e| AppError::DatabaseError(format!("读取会话工作区失败：{e}")))?;
    apply_conversation_overrides(base, &overrides, expand_tilde)
}

/// Unified entry point for all Agent drivers to resolve `(primary_cwd, additional_dirs)` for a conversation.
pub(crate) fn for_conversation(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    models: &[AssistantModelConfig],
    providers: &[LLMProviderConfig],
    expand_tilde: bool,
) -> Result<(PathBuf, Vec<PathBuf>), AppError> {
    if let Ok(resolved) = resolve_conversation_workspaces(app_handle, conversation_id, expand_tilde) {
        if let Some(primary) = resolved.primary {
            return Ok((primary, resolved.additional));
        }
    }
    let primary = from_configs(models, providers, expand_tilde)?;
    Ok((primary, Vec::new()))
}

/// Pre-turn workspace check for Agent drivers:
/// 1. Validates primary (and additional, if supported) directories exist on disk.
/// 2. Detects primary directory transitions vs last applied directory and clears incompatible native session IDs.
/// 3. Persists the newly applied workspace set.
pub(crate) fn verify_and_record_agent_workspaces(
    app_handle: &tauri::AppHandle,
    conversation_id: i64,
    driver_id: &str,
    primary: &Path,
    additional: &[PathBuf],
) -> Result<Vec<PathBuf>, AppError> {
    if !primary.is_dir() {
        return Err(AppError::ProviderError(format!(
            "会话工作目录不存在：{}。如果该工作树已被外部删除，请在工作区面板中重新创建或切回原目录。",
            primary.display()
        )));
    }
    let effective_additional = if driver_supports_multi_workspace(driver_id) {
        let mut directories = Vec::with_capacity(additional.len());
        for dir in additional {
            if !dir.is_dir() {
                return Err(AppError::ProviderError(format!(
                    "附加工作区目录不存在：{}。请检查目录是否已被移动或删除。",
                    dir.display()
                )));
            }
            directories.push(std::path::absolute(dir).map_err(|e| AppError::ProviderError(format!(
                "无法解析附加工作区目录 {}：{e}", dir.display()
            )))?);
        }
        directories
    } else {
        Vec::new()
    };

    let conv_db = ConversationDatabase::new(app_handle)?;
    let conn = conv_db.get_connection()?;
    let primary_str = primary.to_string_lossy().into_owned();
    let additional_strs: Vec<String> = effective_additional
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();

    if let Ok(Some(applied)) = workspace_db::get_applied_workspace(&conn, conversation_id) {
        let primary_changed = normalize_slot_key(&applied.primary_cwd) != normalize_slot_key(&primary_str);
        if primary_changed && driver_id != "codex_app_server" {
            // Native sessions for Claude Code / ACP / OpenCode / Kiro / Antigravity / Cursor / Pi
            // are bound to their original cwd. Clear the stored native session ID so the driver
            // opens a fresh session in the new directory instead of failing resume.
            let _ = conv_db.delete_agent_session_id(conversation_id, driver_id);
        }
    }
    let _ = workspace_db::set_applied_workspace(&conn, conversation_id, &primary_str, &additional_strs);
    Ok(effective_additional)
}

pub(crate) fn contains_file_path(workspace: &Path, target: &Path) -> bool {
    if !workspace.is_absolute() || !workspace.is_dir() || !target.is_absolute() {
        return false;
    }
    let Ok(root) = workspace.canonicalize() else { return false };
    // For a new file, resolve its closest existing ancestor, including junctions.
    // A dangling link or an unresolved ".." must not inherit trust from its parent.
    for ancestor in target.ancestors() {
        match ancestor.symlink_metadata() {
            Ok(_) => return ancestor.canonicalize().is_ok_and(|path| path.starts_with(&root)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && ancestor.file_name().is_some() => {}
            Err(_) => return false,
        }
    }
    false
}

fn resolve(
    configured: Option<&str>,
    expand_tilde: bool,
    home_dir: impl FnOnce() -> Option<PathBuf>,
) -> Result<PathBuf, AppError> {
    let missing_home = || AppError::ProviderError("无法解析 Agent 工作目录：系统未提供用户主目录，请配置明确的工作目录".into());
    let Some(path) = configured else { return home_dir().ok_or_else(missing_home); };
    // Codex keeps its existing literal-path semantics. No shell or environment
    // expansion is performed; the library handles path boundaries and encoding.
    if !expand_tilde { return Ok(PathBuf::from(path)); }
    let mut unavailable = false;
    let expanded = shellexpand::path::tilde_with_context(Path::new(path), || {
        let home = home_dir();
        unavailable = home.is_none();
        home
    });
    if unavailable { return Err(missing_home()); }
    Ok(expanded.into_owned())
}

#[cfg(test)]
#[path = "working_directory_tests.rs"]
mod tests;
