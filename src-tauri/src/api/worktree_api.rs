//! Git worktree & multi-workspace management API (379 + 394).
//!
//! Serves:
//! - Global worktree settings (`feature_config` feature_code = `"worktree"`)
//! - Listing / previewing / creating (with lock + `.worktreeinclude` + rollback) / removing Git worktrees
//! - Pre-chat assistant workspace previews & in-conversation multi-workspace management
//! - Forking a locked Agent conversation into a new conversation bound to a worktree
//! - Butler group workspace overview & member workspace drag/attach/reset mutations
use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{Emitter, State};
use tracing::{info, warn};

use crate::api::agent_workspace_api::{
    exec_git, find_repo_root, git_status_for_dir, run_git, validate_branch_name, GitKind,
};
use crate::api::ai::working_directory::{
    apply_conversation_overrides, driver_supports_multi_workspace, provider_api_supports_multi_workspace,
    resolve_assistant_workspaces, resolve_conversation_workspaces,
};
use crate::api::ai::claude_sdk::{is_claude_code_provider, CLAUDE_SDK_API_TYPE};
use crate::api::assistant_api::resolve_acp_provider_id;
use crate::db::assistant_db::AssistantDatabase;
use crate::db::butler_group;
use crate::db::conversation_db::{Conversation, ConversationDatabase, Message, Repository};
use crate::db::llm_db::LLMDatabase;
use crate::db::system_db::{FeatureConfig, SystemDatabase};
use crate::db::workspace_db::{
    self, normalize_slot_key, ConversationWorkspaceInput, GitWorktreeRecord,
};
use crate::state::activity_state::ConversationActivityManager;
use crate::FeatureConfigState;

pub const WORKTREE_FEATURE_CODE: &str = "worktree";
pub const DEFAULT_LOCATION_TEMPLATE: &str = "{repo_parent}/{repo}.worktrees/{branch}";
pub const DEFAULT_BRANCH_PREFIX: &str = "aipp/";
const MAX_BRANCH_SLUG_CHARS: usize = 48;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeSettings {
    pub location_template: String,
    pub branch_prefix: String,
    pub start_from_remote: bool,
    pub copy_ignored: bool,
}

impl Default for WorktreeSettings {
    fn default() -> Self {
        Self {
            location_template: DEFAULT_LOCATION_TEMPLATE.to_string(),
            branch_prefix: DEFAULT_BRANCH_PREFIX.to_string(),
            start_from_remote: true,
            copy_ignored: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ParsedGitWorktree {
    pub path: String,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub detached: bool,
    pub bare: bool,
    pub locked: bool,
    pub prunable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoWorktreeItem {
    pub path: String,
    pub branch: Option<String>,
    pub detached: bool,
    pub is_main: bool,
    pub is_managed: bool,
    pub worktree_id: Option<i64>,
    pub exists: bool,
    pub dirty_files: u32,
    pub ahead: u32,
    pub behind: u32,
    pub in_use_conversation_ids: Vec<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoWorktreeList {
    pub repo_root: String,
    pub repo_name: String,
    pub worktrees: Vec<RepoWorktreeItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreePathPreview {
    pub repo_root: String,
    pub target_path: String,
    pub branch: String,
    pub include_files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreeMemberAssignment {
    pub member_id: i64,
    /// `"replace_slot"` or `"add_additional"`
    pub mode: String,
    pub source_slot_key: Option<String>,
    #[serde(default = "default_true")]
    pub trust_for_conversation: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateWorktreeRequest {
    pub repo_path: String,
    pub branch: String,
    pub base_ref: Option<String>,
    #[serde(default)]
    pub start_from_remote: Option<bool>,
    #[serde(default)]
    pub use_existing_branch: bool,
    #[serde(default = "default_created_in")]
    pub created_in: String,
    #[serde(default)]
    pub created_in_id: i64,
    #[serde(default)]
    pub group_assignments: Vec<WorktreeMemberAssignment>,
    #[serde(default)]
    pub bind_conversation_id: Option<i64>,
    #[serde(default)]
    pub bind_slot_key: Option<String>,
    #[serde(default)]
    pub bind_as_primary: Option<bool>,
}

fn default_created_in() -> String {
    "conversation".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateWorktreeResult {
    pub worktree: GitWorktreeRecord,
    pub copied_files: Vec<String>,
    pub fetched_remote: bool,
    pub fetch_note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceEntryInfo {
    pub slot_key: String,
    pub path: String,
    pub is_primary: bool,
    pub worktree_id: Option<i64>,
    pub is_worktree: bool,
    pub is_repo: bool,
    pub repo_root: Option<String>,
    pub repo_name: String,
    pub branch: Option<String>,
    pub exists: bool,
    pub trusted: bool,
    pub source: String,
    pub pending_next_turn: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversationWorkspacesInfo {
    pub conversation_id: i64,
    pub assistant_id: Option<i64>,
    pub is_agent: bool,
    pub driver_id: Option<String>,
    pub multi_workspace: bool,
    pub has_started: bool,
    pub primary_locked: bool,
    pub workspaces: Vec<WorkspaceEntryInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssistantWorkspacesPreview {
    pub assistant_id: i64,
    pub is_agent: bool,
    pub driver_id: Option<String>,
    pub multi_workspace: bool,
    pub workspaces: Vec<WorkspaceEntryInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupMemberChip {
    pub member_id: i64,
    pub assistant_id: i64,
    pub conversation_id: i64,
    pub name: String,
    pub is_agent: bool,
    pub driver_id: Option<String>,
    pub multi_workspace: bool,
    pub slot_key: String,
    pub is_primary: bool,
    pub total_workspaces: usize,
    pub is_running: bool,
    pub pending_next_turn: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupWorktreeCard {
    pub path: String,
    pub branch: Option<String>,
    pub is_main: bool,
    pub is_managed: bool,
    pub worktree_id: Option<i64>,
    pub exists: bool,
    pub dirty_files: u32,
    pub ahead: u32,
    pub behind: u32,
    pub members: Vec<GroupMemberChip>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupRepoSection {
    pub repo_root: String,
    pub repo_name: String,
    pub is_git_repo: bool,
    pub cards: Vec<GroupWorktreeCard>,
    pub unmanaged_worktrees: Vec<GroupWorktreeCard>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupWorkspaceMemberSummary {
    pub member_id: i64,
    pub assistant_id: i64,
    pub conversation_id: i64,
    pub name: String,
    pub is_agent: bool,
    pub driver_id: Option<String>,
    pub multi_workspace: bool,
    pub is_running: bool,
    pub workspace_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupWorkspaceOverview {
    pub group_id: i64,
    pub repos: Vec<GroupRepoSection>,
    pub members: Vec<GroupWorkspaceMemberSummary>,
}

// ---------------------------------------------------------------------------
// Global settings helpers & commands
// ---------------------------------------------------------------------------

pub(crate) fn load_worktree_settings(app_handle: &tauri::AppHandle) -> WorktreeSettings {
    let mut settings = WorktreeSettings::default();
    let Ok(db) = SystemDatabase::new(app_handle) else {
        return settings;
    };
    if let Ok(Some(item)) = db.get_feature_config(WORKTREE_FEATURE_CODE, "location_template") {
        let v = item.value.trim();
        if !v.is_empty() {
            settings.location_template = v.to_string();
        }
    }
    if let Ok(Some(item)) = db.get_feature_config(WORKTREE_FEATURE_CODE, "branch_prefix") {
        settings.branch_prefix = item.value.trim().to_string();
    }
    if let Ok(Some(item)) = db.get_feature_config(WORKTREE_FEATURE_CODE, "start_from_remote") {
        settings.start_from_remote = item.value.trim() != "false";
    }
    if let Ok(Some(item)) = db.get_feature_config(WORKTREE_FEATURE_CODE, "copy_ignored") {
        settings.copy_ignored = item.value.trim() != "false";
    }
    settings
}

#[tauri::command]
pub async fn get_worktree_settings(app_handle: tauri::AppHandle) -> Result<WorktreeSettings, String> {
    Ok(load_worktree_settings(&app_handle))
}

#[tauri::command]
pub async fn save_worktree_settings(
    app_handle: tauri::AppHandle,
    feature_config_state: State<'_, FeatureConfigState>,
    settings: WorktreeSettings,
) -> Result<WorktreeSettings, String> {
    let template = settings.location_template.trim();
    if template.is_empty() {
        return Err("默认位置模板不能为空".to_string());
    }
    let normalized = WorktreeSettings {
        location_template: template.to_string(),
        branch_prefix: settings.branch_prefix.trim().to_string(),
        start_from_remote: settings.start_from_remote,
        copy_ignored: settings.copy_ignored,
    };
    let map = {
        let db = SystemDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let _ = db.delete_feature_config_by_feature_code(WORKTREE_FEATURE_CODE);
        let pairs = [
            ("location_template", normalized.location_template.clone(), "string"),
            ("branch_prefix", normalized.branch_prefix.clone(), "string"),
            ("start_from_remote", normalized.start_from_remote.to_string(), "boolean"),
            ("copy_ignored", normalized.copy_ignored.to_string(), "boolean"),
        ];
        let mut map = HashMap::new();
        for (key, value, data_type) in pairs {
            let cfg = FeatureConfig {
                id: None,
                feature_code: WORKTREE_FEATURE_CODE.to_string(),
                key: key.to_string(),
                value,
                data_type: data_type.to_string(),
                description: None,
            };
            db.add_feature_config(&cfg).map_err(|e| e.to_string())?;
            map.insert(key.to_string(), cfg);
        }
        map
    };
    {
        let mut guard = feature_config_state.config_feature_map.lock().await;
        guard.insert(WORKTREE_FEATURE_CODE.to_string(), map);
    }
    let _ = app_handle.emit("feature_config_changed", WORKTREE_FEATURE_CODE);
    Ok(normalized)
}

// ---------------------------------------------------------------------------
// Pure Git worktree helpers (unit-testable without Tauri AppHandle)
// ---------------------------------------------------------------------------

pub(crate) fn sanitize_branch_slug(branch: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in branch.trim().chars() {
        let mapped = match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | ' ' | '\t' => '-',
            c if c.is_control() => '-',
            c => c,
        };
        if mapped == '-' {
            if !last_dash && !slug.is_empty() {
                slug.push('-');
                last_dash = true;
            }
        } else {
            slug.push(mapped);
            last_dash = false;
        }
    }
    let trimmed = slug.trim_matches(['-', '.']);
    let mut out: String = trimmed.chars().take(MAX_BRANCH_SLUG_CHARS).collect();
    out = out.trim_end_matches(['-', '.']).to_string();
    if out.is_empty() {
        "worktree".to_string()
    } else {
        out
    }
}

pub(crate) fn compute_worktree_target_path(
    repo_root: &Path,
    branch: &str,
    template: &str,
) -> Result<PathBuf, String> {
    let repo_name = repo_root
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("无法从仓库路径提取目录名：{}", repo_root.display()))?;
    let repo_parent = repo_root
        .parent()
        .ok_or_else(|| format!("仓库目录缺少上级目录：{}", repo_root.display()))?;
    let slug = sanitize_branch_slug(branch);
    let rendered = template
        .replace("{repo_parent}", &repo_parent.to_string_lossy())
        .replace("{repo}", repo_name)
        .replace("{branch}", &slug);
    let base_candidate = PathBuf::from(rendered);
    if !base_candidate.exists() {
        return Ok(base_candidate);
    }
    for n in 2..=999 {
        let mut os = base_candidate.as_os_str().to_os_string();
        os.push(format!("-{n}"));
        let candidate = PathBuf::from(os);
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(format!("工作树目标路径冲突过多：{}", base_candidate.display()))
}

pub(crate) fn parse_worktree_list_porcelain_z(output: &str) -> Vec<ParsedGitWorktree> {
    let mut items = Vec::new();
    let mut current: Option<ParsedGitWorktree> = None;

    for token in output.split('\0') {
        if token.is_empty() {
            if let Some(wt) = current.take() {
                items.push(wt);
            }
            continue;
        }
        if let Some(path) = token.strip_prefix("worktree ") {
            if let Some(wt) = current.take() {
                items.push(wt);
            }
            current = Some(ParsedGitWorktree {
                path: path.to_string(),
                head: None,
                branch: None,
                detached: false,
                bare: false,
                locked: false,
                prunable: false,
            });
        } else if let Some(wt) = current.as_mut() {
            if let Some(head) = token.strip_prefix("HEAD ") {
                wt.head = Some(head.to_string());
            } else if let Some(branch_ref) = token.strip_prefix("branch ") {
                let short = branch_ref
                    .strip_prefix("refs/heads/")
                    .unwrap_or(branch_ref)
                    .to_string();
                wt.branch = Some(short);
            } else if token == "detached" {
                wt.detached = true;
            } else if token == "bare" {
                wt.bare = true;
            } else if token == "locked" || token.starts_with("locked ") {
                wt.locked = true;
            } else if token == "prunable" || token.starts_with("prunable ") {
                wt.prunable = true;
            }
        }
    }
    if let Some(wt) = current.take() {
        items.push(wt);
    }
    items
}

/// Resolve the main worktree root for any path inside a repo or linked worktree.
pub(crate) async fn find_main_repo_root(directory: &Path) -> Result<Option<PathBuf>, String> {
    let Some(top) = find_repo_root(directory).await? else {
        return Ok(None);
    };
    let output = exec_git(&top, &["worktree", "list", "--porcelain", "-z"], GitKind::Read, None).await?;
    if output.status.success() {
        let parsed = parse_worktree_list_porcelain_z(&String::from_utf8_lossy(&output.stdout));
        if let Some(first) = parsed.first() {
            return Ok(Some(PathBuf::from(&first.path)));
        }
    }
    Ok(Some(top))
}

/// Read `.worktreeinclude` lines from repo root, returning safe relative paths that currently exist.
pub(crate) fn collect_worktree_include_files(repo_root: &Path) -> Vec<String> {
    let include_path = repo_root.join(".worktreeinclude");
    let Ok(content) = std::fs::read_to_string(&include_path) else {
        return Vec::new();
    };
    let mut results = Vec::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let rel = Path::new(line);
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        {
            continue;
        }
        let full = repo_root.join(rel);
        if full.exists() {
            results.push(line.to_string());
        }
    }
    results
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path)?;
        } else if ty.is_file() {
            std::fs::copy(entry.path(), dst_path)?;
        }
    }
    Ok(())
}

pub(crate) fn copy_worktree_include_files(repo_root: &Path, target_root: &Path) -> Result<Vec<String>, String> {
    let files = collect_worktree_include_files(repo_root);
    let mut copied = Vec::new();
    for rel in files {
        let src = repo_root.join(&rel);
        let dst = target_root.join(&rel);
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("创建目录 {} 失败：{e}", parent.display()))?;
        }
        if src.is_dir() {
            copy_dir_recursive(&src, &dst)
                .map_err(|e| format!("复制目录 {rel} 失败：{e}"))?;
        } else if src.is_file() {
            std::fs::copy(&src, &dst)
                .map_err(|e| format!("复制文件 {rel} 失败：{e}"))?;
        }
        copied.push(rel);
    }
    Ok(copied)
}

pub(crate) async fn create_worktree_on_disk(
    repo_root: &Path,
    branch: &str,
    base_ref: Option<&str>,
    start_from_remote: bool,
    use_existing_branch: bool,
    copy_ignored: bool,
    template: &str,
) -> Result<(PathBuf, bool, Vec<String>, bool, Option<String>), String> {
    let branch = branch.trim();
    validate_branch_name(branch)?;
    if branch.starts_with('-') {
        return Err("分支名不能以 '-' 开头".to_string());
    }
    let check_ref = exec_git(repo_root, &["check-ref-format", "--branch", branch], GitKind::Read, None).await?;
    if !check_ref.status.success() {
        return Err(format!("分支名「{branch}」不符合 Git 命名规则"));
    }

    let target_path = compute_worktree_target_path(repo_root, branch, template)?;
    if let Some(parent) = target_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("创建工作树父目录 {} 失败：{e}", parent.display()))?;
    }

    let base = base_ref.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("HEAD");
    let mut fetched_remote = false;
    let mut fetch_note = None;
    let mut start_point = base.to_string();

    if !use_existing_branch && start_from_remote && base != "HEAD" {
        let remote_branch = base.strip_prefix("origin/").unwrap_or(base);
        let fetch_out = exec_git(repo_root, &["fetch", "origin", remote_branch], GitKind::Push, None).await;
        match fetch_out {
            Ok(out) if out.status.success() => {
                let candidate = format!("origin/{remote_branch}");
                let verify = exec_git(repo_root, &["rev-parse", "--verify", &candidate], GitKind::Read, None).await;
                if verify.is_ok_and(|o| o.status.success()) {
                    start_point = candidate;
                    fetched_remote = true;
                }
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                fetch_note = Some(format!("拉取远程失败，已改用本地 {base}（{stderr}）"));
            }
            Err(err) => {
                fetch_note = Some(format!("拉取远程失败，已改用本地 {base}（{err}）"));
            }
        }
    }

    let branch_exists = exec_git(
        repo_root,
        &["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")],
        GitKind::Read,
        None,
    )
    .await?
    .status
    .success();

    let created_branch = if use_existing_branch {
        if !branch_exists {
            return Err(format!("本地分支「{branch}」不存在"));
        }
        false
    } else if branch_exists {
        return Err(format!("本地分支「{branch}」已存在，请更换分支名或选择检出已有分支"));
    } else {
        run_git(repo_root, &["branch", "--", branch, &start_point], GitKind::Write).await?;
        true
    };

    let target_str = target_path.to_string_lossy().into_owned();
    let add_res = run_git(
        repo_root,
        &["worktree", "add", "--lock", "--reason", "aipp-create", "--", &target_str, branch],
        GitKind::Write,
    )
    .await;

    if let Err(err) = add_res {
        if created_branch {
            let _ = exec_git(repo_root, &["branch", "-D", "--", branch], GitKind::Write, None).await;
        }
        return Err(err);
    }

    let copied_files = if copy_ignored {
        match copy_worktree_include_files(repo_root, &target_path) {
            Ok(files) => files,
            Err(err) => {
                rollback_worktree_on_disk(repo_root, &target_path, branch, created_branch).await;
                return Err(err);
            }
        }
    } else {
        Vec::new()
    };

    if let Err(err) = run_git(repo_root, &["worktree", "unlock", "--", &target_str], GitKind::Write).await {
        rollback_worktree_on_disk(repo_root, &target_path, branch, created_branch).await;
        return Err(err);
    }

    Ok((target_path, created_branch, copied_files, fetched_remote, fetch_note))
}

async fn rollback_worktree_on_disk(repo_root: &Path, target_path: &Path, branch: &str, created_branch: bool) {
    let target_str = target_path.to_string_lossy().into_owned();
    let _ = exec_git(repo_root, &["worktree", "unlock", "--", &target_str], GitKind::Write, None).await;
    let _ = exec_git(repo_root, &["worktree", "remove", "--force", "--", &target_str], GitKind::Write, None).await;
    if created_branch {
        let _ = exec_git(repo_root, &["branch", "-D", "--", branch], GitKind::Write, None).await;
    }
}

// ---------------------------------------------------------------------------
// Assistant / driver helpers
// ---------------------------------------------------------------------------

fn inspect_assistant_driver(
    assistant_db: &AssistantDatabase,
    llm_db: &LLMDatabase,
    assistant_id: i64,
) -> Result<(bool, Option<String>, bool), String> {
    let assistant = assistant_db.get_assistant(assistant_id).map_err(|e| e.to_string())?;
    let is_agent = assistant.assistant_type == Some(4);
    if !is_agent {
        return Ok((false, None, true));
    }
    let models = assistant_db.get_assistant_model(assistant_id).unwrap_or_default();
    let model_configs = assistant_db.get_assistant_model_configs(assistant_id).unwrap_or_default();
    let Some(provider_id) = resolve_acp_provider_id(&models, &model_configs) else {
        return Ok((true, None, false));
    };
    let Ok(provider) = llm_db.get_llm_provider(provider_id) else {
        return Ok((true, None, false));
    };
    let provider_configs = llm_db.get_llm_provider_config(provider_id).unwrap_or_default();
    let driver_id = if is_claude_code_provider(&provider.api_type, &provider_configs) {
        CLAUDE_SDK_API_TYPE.to_string()
    } else {
        provider.api_type.clone()
    };
    let multi = driver_supports_multi_workspace(&driver_id)
        || provider_api_supports_multi_workspace(&provider.api_type, &provider_configs);
    Ok((true, Some(driver_id), multi))
}

async fn build_workspace_entry_info(
    slot: &crate::api::ai::working_directory::ResolvedWorkspaceSlot,
    pending_next_turn: bool,
) -> WorkspaceEntryInfo {
    let path_buf = PathBuf::from(&slot.path);
    let exists = path_buf.is_dir();
    let (is_repo, repo_root, branch) = if exists {
        match find_main_repo_root(&path_buf).await {
            Ok(Some(main_root)) => {
                let branch = git_status_for_dir(&path_buf).await.ok().and_then(|s| s.branch);
                (true, Some(main_root.to_string_lossy().into_owned()), branch)
            }
            _ => (false, None, None),
        }
    } else {
        (false, None, None)
    };
    let repo_name = repo_root
        .as_deref()
        .and_then(|r| Path::new(r).file_name())
        .or_else(|| path_buf.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or(&slot.path)
        .to_string();
    let is_worktree = slot.worktree_id.is_some()
        || repo_root
            .as_deref()
            .is_some_and(|r| normalize_slot_key(r) != normalize_slot_key(&slot.path));
    WorkspaceEntryInfo {
        slot_key: slot.slot_key.clone(),
        path: slot.path.clone(),
        is_primary: slot.is_primary,
        worktree_id: slot.worktree_id,
        is_worktree,
        is_repo,
        repo_root,
        repo_name,
        branch,
        exists,
        trusted: slot.trusted,
        source: slot.source.clone(),
        pending_next_turn,
    }
}

// ---------------------------------------------------------------------------
// Tauri Commands: Worktree CRUD
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_repo_worktrees(
    app_handle: tauri::AppHandle,
    repo_path: String,
) -> Result<RepoWorktreeList, String> {
    let dir = PathBuf::from(repo_path.trim());
    if !dir.is_dir() {
        return Err(format!("目录不存在：{}", dir.display()));
    }
    let main_root = find_main_repo_root(&dir)
        .await?
        .ok_or_else(|| format!("{} 不是 Git 仓库", dir.display()))?;
    let main_root_str = main_root.to_string_lossy().into_owned();
    let main_key = normalize_slot_key(&main_root_str);

    let porcelain = run_git(&main_root, &["worktree", "list", "--porcelain", "-z"], GitKind::Read).await?;
    let parsed = parse_worktree_list_porcelain_z(&porcelain);

    let (managed_by_key, usage_by_path): (HashMap<String, GitWorktreeRecord>, HashMap<String, Vec<i64>>) = {
        let conv_db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let conn = conv_db.get_connection().map_err(|e| e.to_string())?;
        let managed_records = workspace_db::list_worktrees_for_repo(&conn, &main_root_str)
            .map_err(|e| e.to_string())?;
        let mut usage = HashMap::new();
        for item in &parsed {
            if !item.bare {
                let ids = workspace_db::list_conversations_using_path(&conn, &item.path).unwrap_or_default();
                usage.insert(normalize_slot_key(&item.path), ids);
            }
        }
        let map = managed_records
            .into_iter()
            .map(|r| (normalize_slot_key(&r.path), r))
            .collect();
        (map, usage)
    };

    let mut worktrees = Vec::new();
    for item in parsed {
        if item.bare {
            continue;
        }
        let key = normalize_slot_key(&item.path);
        let is_main = key == main_key;
        let managed = managed_by_key.get(&key);
        let exists = Path::new(&item.path).is_dir();
        let (dirty_files, ahead, behind) = if exists {
            match git_status_for_dir(Path::new(&item.path)).await {
                Ok(st) => (st.diff.files_changed, st.ahead, st.behind),
                Err(_) => (0, 0, 0),
            }
        } else {
            (0, 0, 0)
        };
        let in_use_conversation_ids = usage_by_path.get(&key).cloned().unwrap_or_default();
        worktrees.push(RepoWorktreeItem {
            path: item.path,
            branch: item.branch,
            detached: item.detached,
            is_main,
            is_managed: managed.is_some(),
            worktree_id: managed.map(|m| m.id),
            exists,
            dirty_files,
            ahead,
            behind,
            in_use_conversation_ids,
        });
    }

    let repo_name = main_root
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&main_root_str)
        .to_string();

    Ok(RepoWorktreeList {
        repo_root: main_root_str,
        repo_name,
        worktrees,
    })
}

#[tauri::command]
pub async fn preview_worktree_path(
    app_handle: tauri::AppHandle,
    repo_path: String,
    branch: String,
) -> Result<WorktreePathPreview, String> {
    let dir = PathBuf::from(repo_path.trim());
    let main_root = find_main_repo_root(&dir)
        .await?
        .ok_or_else(|| format!("{} 不是 Git 仓库", dir.display()))?;
    let settings = load_worktree_settings(&app_handle);
    let target = compute_worktree_target_path(&main_root, &branch, &settings.location_template)?;
    let include_files = if settings.copy_ignored {
        collect_worktree_include_files(&main_root)
    } else {
        Vec::new()
    };
    Ok(WorktreePathPreview {
        repo_root: main_root.to_string_lossy().into_owned(),
        target_path: target.to_string_lossy().into_owned(),
        branch: branch.trim().to_string(),
        include_files,
    })
}

#[tauri::command]
pub async fn create_git_worktree(
    app_handle: tauri::AppHandle,
    request: CreateWorktreeRequest,
) -> Result<CreateWorktreeResult, String> {
    let dir = PathBuf::from(request.repo_path.trim());
    let main_root = find_main_repo_root(&dir)
        .await?
        .ok_or_else(|| format!("{} 不是 Git 仓库", dir.display()))?;
    let main_root_str = main_root.to_string_lossy().into_owned();
    let settings = load_worktree_settings(&app_handle);
    let start_from_remote = request.start_from_remote.unwrap_or(settings.start_from_remote);

    let (target_path, created_branch, copied_files, fetched_remote, fetch_note) =
        create_worktree_on_disk(
            &main_root,
            &request.branch,
            request.base_ref.as_deref(),
            start_from_remote,
            request.use_existing_branch,
            settings.copy_ignored,
            &settings.location_template,
        )
        .await?;

    let target_str = target_path.to_string_lossy().into_owned();
    let persist_result: Result<GitWorktreeRecord, String> = (|| {
        let conv_db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let mut conn = conv_db.get_connection().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;

        let worktree = workspace_db::insert_worktree(
            &tx,
            &main_root_str,
            &target_str,
            request.branch.trim(),
            request.base_ref.as_deref(),
            created_branch,
            &request.created_in,
            request.created_in_id,
        )
        .map_err(|err| format!("保存工作树记录失败：{err}"))?;

        if let Some(cid) = request.bind_conversation_id {
            let slot_key = request
                .bind_slot_key
                .as_deref()
                .map(normalize_slot_key)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| normalize_slot_key(&main_root_str));
            let is_primary = request.bind_as_primary.unwrap_or(true);
            workspace_db::upsert_conversation_workspace(
                &tx,
                cid,
                &slot_key,
                &target_str,
                Some(worktree.id),
                is_primary,
                0,
                "override",
                true,
            )
            .map_err(|err| format!("绑定会话工作树失败：{err}"))?;
        }

        for assign in &request.group_assignments {
            let member = butler_group::member(&tx, assign.member_id)
                .map_err(|err| format!("读取群成员 #{} 失败：{err}", assign.member_id))?;
            let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
            let llm_db = LLMDatabase::new(&app_handle).map_err(|e| e.to_string())?;
            let is_add = match assign.mode.as_str() {
                "replace_slot" => false,
                "add_additional" => {
                    let (_, _, multi) = inspect_assistant_driver(&assistant_db, &llm_db, member.assistant_id)?;
                    if !multi {
                        return Err(format!("{} 仅支持单个工作目录，无法追加附加工作区", member.name));
                    }
                    true
                }
                mode => return Err(format!("未知的工作区分配方式：{mode}")),
            };
            let slot_key = if is_add {
                normalize_slot_key(&target_str)
            } else {
                assign
                    .source_slot_key
                    .as_deref()
                    .map(normalize_slot_key)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| normalize_slot_key(&main_root_str))
            };
            let base = resolve_assistant_workspaces(&assistant_db, &llm_db, member.assistant_id, true)
                .map_err(|e| e.to_string())?;
            let overrides = workspace_db::list_conversation_workspaces(&tx, member.conversation_id)
                .map_err(|e| e.to_string())?;
            let resolved = apply_conversation_overrides(base, &overrides, true).map_err(|e| e.to_string())?;
            let is_primary = !is_add && resolved.replacement_is_primary(&slot_key);
            workspace_db::upsert_conversation_workspace(
                &tx,
                member.conversation_id,
                &slot_key,
                &target_str,
                Some(worktree.id),
                is_primary,
                if is_primary { 0 } else { 10 },
                if is_add { "added" } else { "override" },
                assign.trust_for_conversation,
            )
            .map_err(|err| format!("分配群成员工作树失败：{err}"))?;
        }

        tx.commit().map_err(|err| format!("提交工作树事务失败：{err}"))?;
        Ok(worktree)
    })();

    let worktree = match persist_result {
        Ok(wt) => wt,
        Err(err) => {
            rollback_worktree_on_disk(&main_root, &target_path, request.branch.trim(), created_branch).await;
            return Err(err);
        }
    };

    info!(worktree_id = worktree.id, path = %worktree.path, branch = %worktree.branch, "Created git worktree");
    Ok(CreateWorktreeResult {
        worktree,
        copied_files,
        fetched_remote,
        fetch_note,
    })
}

#[tauri::command]
pub async fn remove_git_worktree(
    app_handle: tauri::AppHandle,
    worktree_id: Option<i64>,
    path: String,
    force: bool,
) -> Result<(), String> {
    let target = PathBuf::from(path.trim());
    let record = {
        let conv_db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let conn = conv_db.get_connection().map_err(|e| e.to_string())?;
        match worktree_id {
            Some(id) => workspace_db::get_worktree(&conn, id).map_err(|e| e.to_string())?,
            None => workspace_db::find_worktree_by_path(&conn, &path).map_err(|e| e.to_string())?,
        }
    };

    let repo_root = if let Some(rec) = &record {
        PathBuf::from(&rec.repo_root)
    } else if target.is_dir() {
        find_main_repo_root(&target)
            .await?
            .ok_or_else(|| format!("无法确定 {} 所属的 Git 仓库", target.display()))?
    } else {
        return Err("目录已不存在且没有对应的工作树记录".to_string());
    };

    if target.exists() {
        let target_str = target.to_string_lossy().into_owned();
        let args: Vec<&str> = if force {
            vec!["worktree", "remove", "--force", "--", &target_str]
        } else {
            vec!["worktree", "remove", "--", &target_str]
        };
        run_git(&repo_root, &args, GitKind::Write).await?;
    } else {
        let _ = exec_git(&repo_root, &["worktree", "prune"], GitKind::Write, None).await;
    }

    if let Some(rec) = record {
        let conv_db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let conn = conv_db.get_connection().map_err(|e| e.to_string())?;
        workspace_db::delete_worktree_record(&conn, rec.id).map_err(|e| e.to_string())?;
    }
    info!(path = %path, force, "Removed git worktree");
    Ok(())
}

// ---------------------------------------------------------------------------
// Tauri Commands: Conversation & Assistant workspaces
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_assistant_workspaces_preview(
    app_handle: tauri::AppHandle,
    assistant_id: i64,
) -> Result<AssistantWorkspacesPreview, String> {
    let (is_agent, driver_id, multi_workspace, resolved) = {
        let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let llm_db = LLMDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let (is_agent, driver_id, multi_workspace) =
            inspect_assistant_driver(&assistant_db, &llm_db, assistant_id)?;
        let expand_tilde = driver_id.as_deref() != Some("codex_app_server");
        let resolved = resolve_assistant_workspaces(&assistant_db, &llm_db, assistant_id, expand_tilde)
            .map_err(|e| e.to_string())?;
        (is_agent, driver_id, multi_workspace, resolved)
    };
    let mut workspaces = Vec::with_capacity(resolved.slots.len());
    for slot in &resolved.slots {
        workspaces.push(build_workspace_entry_info(slot, false).await);
    }
    Ok(AssistantWorkspacesPreview {
        assistant_id,
        is_agent,
        driver_id,
        multi_workspace,
        workspaces,
    })
}

#[tauri::command]
pub async fn get_conversation_workspaces_info(
    app_handle: tauri::AppHandle,
    conversation_id: i64,
) -> Result<ConversationWorkspacesInfo, String> {
    let (assistant_id, has_started, is_agent, driver_id, multi_workspace, resolved, pending_primary) = {
        let conv_db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let conv = conv_db
            .conversation_repo()
            .map_err(|e| e.to_string())?
            .read(conversation_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("会话 {conversation_id} 不存在"))?;
        let conn = conv_db.get_connection().map_err(|e| e.to_string())?;
        let msg_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM message WHERE conversation_id = ?1 AND message_type IN ('user', 'assistant', 'response')",
                [conversation_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let has_started = msg_count > 0;

        let (is_agent, driver_id, multi_workspace) = if let Some(aid) = conv.assistant_id {
            let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
            let llm_db = LLMDatabase::new(&app_handle).map_err(|e| e.to_string())?;
            inspect_assistant_driver(&assistant_db, &llm_db, aid)?
        } else {
            (false, None, true)
        };

        let expand_tilde = driver_id.as_deref() != Some("codex_app_server");
        let resolved = resolve_conversation_workspaces(&app_handle, conversation_id, expand_tilde)
            .map_err(|e| e.to_string())?;
        let applied = workspace_db::get_applied_workspace(&conn, conversation_id).ok().flatten();
        let pending_primary = applied.as_ref().is_some_and(|a| {
            resolved
                .primary
                .as_ref()
                .is_some_and(|p| normalize_slot_key(&a.primary_cwd) != normalize_slot_key(&p.to_string_lossy()))
        });
        (conv.assistant_id, has_started, is_agent, driver_id, multi_workspace, resolved, pending_primary)
    };

    let mut workspaces = Vec::with_capacity(resolved.slots.len());
    for slot in &resolved.slots {
        let pending = slot.is_primary && pending_primary;
        workspaces.push(build_workspace_entry_info(slot, pending).await);
    }

    Ok(ConversationWorkspacesInfo {
        conversation_id,
        assistant_id,
        is_agent,
        driver_id,
        multi_workspace,
        has_started,
        primary_locked: is_agent && has_started,
        workspaces,
    })
}

#[tauri::command]
pub async fn update_conversation_workspaces(
    app_handle: tauri::AppHandle,
    conversation_id: i64,
    entries: Vec<ConversationWorkspaceInput>,
) -> Result<ConversationWorkspacesInfo, String> {
    let current = get_conversation_workspaces_info(app_handle.clone(), conversation_id).await?;
    let active_entries: Vec<&ConversationWorkspaceInput> = entries
        .iter()
        .filter(|e| e.origin.as_deref() != Some("removed"))
        .collect();

    if current.is_agent && !current.multi_workspace && active_entries.len() > 1 {
        return Err("当前 Agent 驱动仅支持单个工作目录，不支持添加附加工作区".to_string());
    }

    if current.primary_locked {
        let old_primary = current.workspaces.iter().find(|w| w.is_primary);
        let new_primary = active_entries
            .iter()
            .find(|e| e.is_primary)
            .or_else(|| active_entries.first());
        if let (Some(old), Some(new)) = (old_primary, new_primary) {
            let changed = normalize_slot_key(&old.path) != normalize_slot_key(&new.path);
            if changed && old.exists {
                return Err(
                    "该 Agent 对话已开始，主工作区已锁定。请使用「在工作树中开新对话」继续工作。".to_string(),
                );
            }
        }
    }

    {
        let conv_db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let mut conn = conv_db.get_connection().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        workspace_db::replace_conversation_workspaces(&tx, conversation_id, &entries)
            .map_err(|e| format!("保存会话工作区失败：{e}"))?;
        tx.commit().map_err(|e| e.to_string())?;
    }

    get_conversation_workspaces_info(app_handle, conversation_id).await
}

#[tauri::command]
pub async fn fork_conversation_with_worktree(
    app_handle: tauri::AppHandle,
    source_conversation_id: i64,
    primary_path: String,
    worktree_id: Option<i64>,
    include_summary: bool,
) -> Result<i64, String> {
    let primary_trimmed = primary_path.trim().to_string();
    if primary_trimmed.is_empty() || !Path::new(&primary_trimmed).is_dir() {
        return Err(format!("目标工作区目录不存在：{primary_trimmed}"));
    }

    let branch_label = git_status_for_dir(Path::new(&primary_trimmed))
        .await
        .ok()
        .and_then(|s| s.branch)
        .unwrap_or_else(|| {
            Path::new(&primary_trimmed)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("worktree")
                .to_string()
        });

    let created_id = {
        let conv_db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let source = conv_db
            .conversation_repo()
            .map_err(|e| e.to_string())?
            .read(source_conversation_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("原会话 {source_conversation_id} 不存在"))?;

        let now = chrono::Utc::now();
        let new_conv = Conversation {
            id: 0,
            name: format!("{} · {}", source.name, branch_label),
            assistant_id: source.assistant_id,
            created_time: now,
            updated_time: now,
            conversation_kind: "normal".to_string(),
            parent_butler_conversation_id: None,
            source_task_title: None,
            is_hidden_from_normal_chat_list: false,
            channel_source: None,
            butler_task_status: None,
            butler_task_summary: None,
            butler_task_finalized_at: None,
        };
        let created = conv_db
            .conversation_repo()
            .map_err(|e| e.to_string())?
            .create(&new_conv)
            .map_err(|e| format!("创建新会话失败：{e}"))?;

        let source_ws = resolve_conversation_workspaces(&app_handle, source_conversation_id, true)
            .unwrap_or_default();
        let mut entries = vec![ConversationWorkspaceInput {
            slot_key: source_ws.slots.first().map(|s| s.slot_key.clone()),
            path: primary_trimmed.clone(),
            worktree_id,
            is_primary: true,
            sort_order: 0,
            origin: Some("override".to_string()),
            trusted: true,
        }];
        for (idx, slot) in source_ws.slots.iter().skip(1).enumerate() {
            if normalize_slot_key(&slot.path) == normalize_slot_key(&primary_trimmed) {
                continue;
            }
            entries.push(ConversationWorkspaceInput {
                slot_key: Some(slot.slot_key.clone()),
                path: slot.path.clone(),
                worktree_id: slot.worktree_id,
                is_primary: false,
                sort_order: (idx + 1) as i64,
                origin: Some("added".to_string()),
                trusted: slot.trusted,
            });
        }

        {
            let mut conn = conv_db.get_connection().map_err(|e| e.to_string())?;
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            workspace_db::replace_conversation_workspaces(&tx, created.id, &entries)
                .map_err(|e| format!("写入新会话工作区失败：{e}"))?;
            tx.commit().map_err(|e| e.to_string())?;
        }

        if include_summary {
            let msgs = conv_db
                .message_repo()
                .map_err(|e| e.to_string())?
                .list_by_conversation_id(source_conversation_id)
                .unwrap_or_default();
            let recent: Vec<String> = msgs
                .iter()
                .filter(|(m, _)| matches!(m.message_type.as_str(), "user" | "assistant" | "response"))
                .rev()
                .take(6)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(|(m, _)| {
                    let role = if m.message_type == "user" { "用户" } else { "助手" };
                    let visible = crate::utils::turn_context::visible(&m.content);
                    let excerpt: String = visible.trim().chars().take(400).collect();
                    format!("- **{role}**：{excerpt}")
                })
                .collect();
            if !recent.is_empty() {
                let handoff_text = format!(
                    "已从对话「{}」切换到工作树 `{}` 继续工作。以下是前序对话要点：\n\n{}",
                    source.name,
                    primary_trimmed,
                    recent.join("\n")
                );
                let msg = Message {
                    id: 0,
                    parent_id: None,
                    conversation_id: created.id,
                    message_type: "system".to_string(),
                    content: handoff_text,
                    llm_model_id: None,
                    llm_model_name: None,
                    created_time: chrono::Utc::now(),
                    start_time: None,
                    finish_time: None,
                    token_count: 0,
                    input_token_count: 0,
                    output_token_count: 0,
                    generation_group_id: None,
                    parent_group_id: None,
                    tool_calls_json: None,
                    metadata_json: None,
                    first_token_time: None,
                    ttft_ms: None,
                };
                if let Ok(repo) = conv_db.message_repo() {
                    let _ = repo.create(&msg);
                }
            }
        }
        created.id
    };

    info!(
        source_conversation_id,
        new_conversation_id = created_id,
        primary_path = %primary_trimmed,
        include_summary,
        "Forked conversation into worktree"
    );
    Ok(created_id)
}

// ---------------------------------------------------------------------------
// Tauri Commands: Butler Group Workspace Overview & Assignment
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_group_workspace_overview(
    app_handle: tauri::AppHandle,
    activity_manager: State<'_, ConversationActivityManager>,
    group_id: i64,
) -> Result<GroupWorkspaceOverview, String> {
    struct MemberSnapshot {
        member_id: i64,
        assistant_id: i64,
        conversation_id: i64,
        name: String,
        is_agent: bool,
        driver_id: Option<String>,
        multi_workspace: bool,
        resolved: crate::api::ai::working_directory::ConversationWorkspaces,
        pending_primary: bool,
        wt_repo_fallback: HashMap<i64, String>,
    }

    let snapshots: Vec<MemberSnapshot> = {
        let conv_db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let conn = conv_db.get_connection().map_err(|e| e.to_string())?;
        let members = butler_group::active_members(&conn, group_id).map_err(|e| e.to_string())?;
        let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let llm_db = LLMDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let mut out = Vec::with_capacity(members.len());
        for member in members {
            let (is_agent, driver_id, multi_workspace) =
                inspect_assistant_driver(&assistant_db, &llm_db, member.assistant_id)
                    .unwrap_or((false, None, true));
            let expand_tilde = driver_id.as_deref() != Some("codex_app_server");
            let resolved = resolve_conversation_workspaces(&app_handle, member.conversation_id, expand_tilde)
                .unwrap_or_default();
            let applied = workspace_db::get_applied_workspace(&conn, member.conversation_id)
                .ok()
                .flatten();
            let pending_primary = applied.as_ref().is_some_and(|a| {
                resolved
                    .primary
                    .as_ref()
                    .is_some_and(|p| normalize_slot_key(&a.primary_cwd) != normalize_slot_key(&p.to_string_lossy()))
            });
            let mut wt_repo_fallback = HashMap::new();
            for slot in &resolved.slots {
                if let Some(wid) = slot.worktree_id {
                    if let Ok(Some(wt)) = workspace_db::get_worktree(&conn, wid) {
                        wt_repo_fallback.insert(wid, wt.repo_root);
                    }
                }
            }
            out.push(MemberSnapshot {
                member_id: member.id,
                assistant_id: member.assistant_id,
                conversation_id: member.conversation_id,
                name: member.name,
                is_agent,
                driver_id,
                multi_workspace,
                resolved,
                pending_primary,
                wt_repo_fallback,
            });
        }
        out
    };

    struct RepoBucket {
        repo_root: String,
        is_git_repo: bool,
        members_by_path: HashMap<String, (String, Vec<GroupMemberChip>)>,
    }
    let mut buckets: BTreeMap<String, RepoBucket> = BTreeMap::new();
    let mut member_summaries = Vec::with_capacity(snapshots.len());

    for snap in &snapshots {
        let is_running = activity_manager.get_runtime_state(snap.conversation_id).await.is_running;
        let total_workspaces = snap.resolved.slots.len();
        member_summaries.push(GroupWorkspaceMemberSummary {
            member_id: snap.member_id,
            assistant_id: snap.assistant_id,
            conversation_id: snap.conversation_id,
            name: snap.name.clone(),
            is_agent: snap.is_agent,
            driver_id: snap.driver_id.clone(),
            multi_workspace: snap.multi_workspace,
            is_running,
            workspace_paths: snap.resolved.slots.iter().map(|s| s.path.clone()).collect(),
        });

        for slot in &snap.resolved.slots {
            let path_buf = PathBuf::from(&slot.path);
            let main_repo = if path_buf.is_dir() {
                find_main_repo_root(&path_buf).await.ok().flatten()
            } else {
                slot.worktree_id
                    .and_then(|wid| snap.wt_repo_fallback.get(&wid))
                    .map(PathBuf::from)
            };
            let (bucket_key, repo_root, is_git_repo) = match main_repo {
                Some(root) => {
                    let s = root.to_string_lossy().into_owned();
                    (normalize_slot_key(&s), s, true)
                }
                None => ("__non_git__".to_string(), "其他目录".to_string(), false),
            };
            let bucket = buckets.entry(bucket_key).or_insert_with(|| RepoBucket {
                repo_root,
                is_git_repo,
                members_by_path: HashMap::new(),
            });
            let path_key = normalize_slot_key(&slot.path);
            let entry = bucket
                .members_by_path
                .entry(path_key)
                .or_insert_with(|| (slot.path.clone(), Vec::new()));
            entry.1.push(GroupMemberChip {
                member_id: snap.member_id,
                assistant_id: snap.assistant_id,
                conversation_id: snap.conversation_id,
                name: snap.name.clone(),
                is_agent: snap.is_agent,
                driver_id: snap.driver_id.clone(),
                multi_workspace: snap.multi_workspace,
                slot_key: slot.slot_key.clone(),
                is_primary: slot.is_primary,
                total_workspaces,
                is_running,
                pending_next_turn: slot.is_primary && snap.pending_primary,
            });
        }
    }

    let mut repos = Vec::new();
    for (_key, mut bucket) in buckets {
        if bucket.is_git_repo {
            let listed = list_repo_worktrees(app_handle.clone(), bucket.repo_root.clone()).await;
            let mut cards = Vec::new();
            let mut unmanaged_worktrees = Vec::new();
            match listed {
                Ok(list) => {
                    for wt in list.worktrees {
                        let pk = normalize_slot_key(&wt.path);
                        let chips = bucket
                            .members_by_path
                            .remove(&pk)
                            .map(|(_, c)| c)
                            .unwrap_or_default();
                        let card = GroupWorktreeCard {
                            path: wt.path,
                            branch: wt.branch,
                            is_main: wt.is_main,
                            is_managed: wt.is_managed,
                            worktree_id: wt.worktree_id,
                            exists: wt.exists,
                            dirty_files: wt.dirty_files,
                            ahead: wt.ahead,
                            behind: wt.behind,
                            members: chips,
                        };
                        if card.is_main || card.is_managed || !card.members.is_empty() {
                            cards.push(card);
                        } else {
                            unmanaged_worktrees.push(card);
                        }
                    }
                }
                Err(err) => {
                    warn!(repo = %bucket.repo_root, error = %err, "Failed to list repo worktrees for group overview");
                }
            }
            // Any remaining paths (e.g. deleted worktrees still assigned to a member)
            for (_, (path, chips)) in bucket.members_by_path {
                cards.push(GroupWorktreeCard {
                    path: path.clone(),
                    branch: None,
                    is_main: false,
                    is_managed: false,
                    worktree_id: None,
                    exists: Path::new(&path).is_dir(),
                    dirty_files: 0,
                    ahead: 0,
                    behind: 0,
                    members: chips,
                });
            }
            let repo_name = Path::new(&bucket.repo_root)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&bucket.repo_root)
                .to_string();
            repos.push(GroupRepoSection {
                repo_root: bucket.repo_root,
                repo_name,
                is_git_repo: true,
                cards,
                unmanaged_worktrees,
            });
        } else {
            let cards = bucket
                .members_by_path
                .into_values()
                .map(|(path, chips)| GroupWorktreeCard {
                    path: path.clone(),
                    branch: None,
                    is_main: true,
                    is_managed: false,
                    worktree_id: None,
                    exists: Path::new(&path).is_dir(),
                    dirty_files: 0,
                    ahead: 0,
                    behind: 0,
                    members: chips,
                })
                .collect();
            repos.push(GroupRepoSection {
                repo_root: bucket.repo_root.clone(),
                repo_name: bucket.repo_root,
                is_git_repo: false,
                cards,
                unmanaged_worktrees: Vec::new(),
            });
        }
    }

    Ok(GroupWorkspaceOverview {
        group_id,
        repos,
        members: member_summaries,
    })
}

#[tauri::command]
pub async fn assign_group_member_workspace(
    app_handle: tauri::AppHandle,
    activity_manager: State<'_, ConversationActivityManager>,
    group_id: i64,
    member_id: i64,
    mode: String,
    target_path: String,
    worktree_id: Option<i64>,
    source_slot_key: Option<String>,
    trust_for_conversation: bool,
) -> Result<GroupWorkspaceOverview, String> {
    {
        let conv_db = ConversationDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let conn = conv_db.get_connection().map_err(|e| e.to_string())?;
        let member = butler_group::member(&conn, member_id).map_err(|e| e.to_string())?;
        if member.group_id != group_id {
            return Err("指定成员不属于当前群聊".to_string());
        }

        let assistant_db = AssistantDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let llm_db = LLMDatabase::new(&app_handle).map_err(|e| e.to_string())?;
        let (_is_agent, _driver_id, multi_workspace) =
            inspect_assistant_driver(&assistant_db, &llm_db, member.assistant_id)?;

        let resolved = resolve_conversation_workspaces(&app_handle, member.conversation_id, true)
            .map_err(|e| e.to_string())?;

        match mode.as_str() {
            "replace_slot" => {
                let trimmed = target_path.trim();
                if trimmed.is_empty() || !Path::new(trimmed).is_dir() {
                    return Err(format!("目标目录不存在：{trimmed}"));
                }
                let slot_key = source_slot_key
                    .as_deref()
                    .map(normalize_slot_key)
                    .filter(|s| !s.is_empty())
                    .or_else(|| resolved.slots.first().map(|s| s.slot_key.clone()))
                    .unwrap_or_else(|| normalize_slot_key(trimmed));
                let is_primary = resolved.replacement_is_primary(&slot_key);
                let sort_order = if is_primary { 0 } else { 10 };
                let resolved_wt_id = worktree_id.or_else(|| {
                    workspace_db::find_worktree_by_path(&conn, trimmed)
                        .ok()
                        .flatten()
                        .map(|w| w.id)
                });
                workspace_db::upsert_conversation_workspace(
                    &conn,
                    member.conversation_id,
                    &slot_key,
                    trimmed,
                    resolved_wt_id,
                    is_primary,
                    sort_order,
                    "override",
                    trust_for_conversation,
                )
                .map_err(|e| e.to_string())?;
            }
            "add_additional" => {
                if !multi_workspace {
                    return Err(format!("{} 仅支持单个工作目录，无法追加附加工作区", member.name));
                }
                let trimmed = target_path.trim();
                if trimmed.is_empty() || !Path::new(trimmed).is_dir() {
                    return Err(format!("目标目录不存在：{trimmed}"));
                }
                let slot_key = normalize_slot_key(trimmed);
                let resolved_wt_id = worktree_id.or_else(|| {
                    workspace_db::find_worktree_by_path(&conn, trimmed)
                        .ok()
                        .flatten()
                        .map(|w| w.id)
                });
                workspace_db::upsert_conversation_workspace(
                    &conn,
                    member.conversation_id,
                    &slot_key,
                    trimmed,
                    resolved_wt_id,
                    false,
                    (resolved.slots.len() as i64) + 1,
                    "added",
                    trust_for_conversation,
                )
                .map_err(|e| e.to_string())?;
            }
            "remove_slot" => {
                let slot_key = source_slot_key
                    .as_deref()
                    .map(normalize_slot_key)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "缺少要移除的工作区槽位".to_string())?;
                let existing = workspace_db::list_conversation_workspaces(&conn, member.conversation_id)
                    .map_err(|e| e.to_string())?;
                if existing.iter().any(|r| r.slot_key == slot_key && r.origin == "added") {
                    workspace_db::delete_conversation_workspace_slot(&conn, member.conversation_id, &slot_key)
                        .map_err(|e| e.to_string())?;
                } else {
                    workspace_db::upsert_conversation_workspace(
                        &conn,
                        member.conversation_id,
                        &slot_key,
                        "",
                        None,
                        false,
                        99,
                        "removed",
                        false,
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
            "reset_slot" => {
                if let Some(sk) = source_slot_key.as_deref().map(normalize_slot_key).filter(|s| !s.is_empty()) {
                    workspace_db::delete_conversation_workspace_slot(&conn, member.conversation_id, &sk)
                        .map_err(|e| e.to_string())?;
                } else {
                    workspace_db::clear_conversation_workspaces(&conn, member.conversation_id)
                        .map_err(|e| e.to_string())?;
                }
            }
            other => return Err(format!("不支持的操作类型：{other}")),
        }
    }

    get_group_workspace_overview(app_handle, activity_manager, group_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_porcelain_z_worktree_list() {
        let raw = "worktree /repo/aipp\0HEAD abc123\0branch refs/heads/main\0\0\
                   worktree /repo/aipp.worktrees/feat-1\0HEAD def456\0branch refs/heads/aipp/feat-1\0locked reason\0\0\
                   worktree /repo/aipp.worktrees/detached\0HEAD 999999\0detached\0\0";
        let list = parse_worktree_list_porcelain_z(raw);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].branch.as_deref(), Some("main"));
        assert!(!list[0].locked);
        assert_eq!(list[1].branch.as_deref(), Some("aipp/feat-1"));
        assert!(list[1].locked);
        assert!(list[2].detached);
        assert!(list[2].branch.is_none());
    }

    #[test]
    fn sanitizes_branch_and_handles_collisions() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("myrepo");
        std::fs::create_dir_all(&repo).unwrap();
        let p1 = compute_worktree_target_path(&repo, "aipp/feat:379/test", DEFAULT_LOCATION_TEMPLATE).unwrap();
        assert!(p1.to_string_lossy().ends_with("myrepo.worktrees\\aipp-feat-379-test")
            || p1.to_string_lossy().ends_with("myrepo.worktrees/aipp-feat-379-test"));
        std::fs::create_dir_all(&p1).unwrap();
        let p2 = compute_worktree_target_path(&repo, "aipp/feat:379/test", DEFAULT_LOCATION_TEMPLATE).unwrap();
        assert!(p2.to_string_lossy().ends_with("-2"));
    }

    #[test]
    fn copies_worktreeinclude_and_blocks_traversal() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let wt = tmp.path().join("wt");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(repo.join(".env"), "SECRET=1").unwrap();
        std::fs::write(tmp.path().join("outside.txt"), "NOPE").unwrap();
        std::fs::write(repo.join(".worktreeinclude"), "# comment\n.env\n../outside.txt\nmissing.txt\n").unwrap();

        let copied = copy_worktree_include_files(&repo, &wt).unwrap();
        assert_eq!(copied, vec![".env".to_string()]);
        assert_eq!(std::fs::read_to_string(wt.join(".env")).unwrap(), "SECRET=1");
        assert!(!wt.join("outside.txt").exists());
    }

    #[tokio::test]
    async fn creates_and_removes_real_git_worktree_with_include_file() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("demo");
        std::fs::create_dir_all(&repo).unwrap();

        run_git(&repo, &["init", "-b", "main"], GitKind::Write).await.unwrap();
        run_git(&repo, &["config", "user.email", "test@example.com"], GitKind::Write).await.unwrap();
        run_git(&repo, &["config", "user.name", "Test"], GitKind::Write).await.unwrap();
        std::fs::write(repo.join("README.md"), "hello").unwrap();
        std::fs::write(repo.join(".env"), "TOKEN=abc").unwrap();
        std::fs::write(repo.join(".gitignore"), ".env\n").unwrap();
        std::fs::write(repo.join(".worktreeinclude"), ".env\n").unwrap();
        run_git(&repo, &["add", "README.md", ".gitignore", ".worktreeinclude"], GitKind::Write).await.unwrap();
        run_git(&repo, &["commit", "-m", "init"], GitKind::Write).await.unwrap();

        let (wt_path, created_branch, copied, _, _) = create_worktree_on_disk(
            &repo,
            "aipp/test-wt",
            Some("main"),
            false,
            false,
            true,
            DEFAULT_LOCATION_TEMPLATE,
        )
        .await
        .unwrap();

        assert!(created_branch);
        assert!(wt_path.is_dir());
        assert_eq!(copied, vec![".env".to_string()]);
        assert_eq!(std::fs::read_to_string(wt_path.join(".env")).unwrap(), "TOKEN=abc");

        // Remove worktree; branch must remain intact.
        let wt_str = wt_path.to_string_lossy().into_owned();
        run_git(&repo, &["worktree", "remove", "--force", "--", &wt_str], GitKind::Write).await.unwrap();
        assert!(!wt_path.exists());
        let branch_still_exists = exec_git(&repo, &["show-ref", "--verify", "--quiet", "refs/heads/aipp/test-wt"], GitKind::Read, None)
            .await
            .unwrap()
            .status
            .success();
        assert!(branch_still_exists);
    }
}
