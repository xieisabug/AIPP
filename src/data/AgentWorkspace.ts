/** Agent 会话工作目录的 Git 状态（后端 `src-tauri/src/api/agent_workspace_api.rs`）。 */
export interface AgentGitDiffStat {
    /** 对比基准：上游分支名（如 origin/main）或 HEAD；还没有任何提交时为 null */
    base: string | null;
    files_changed: number;
    insertions: number;
    deletions: number;
    untracked_files: number;
}

export interface AgentGitStatus {
    working_directory: string;
    is_repo: boolean;
    branch: string | null;
    detached: boolean;
    upstream: string | null;
    ahead: number;
    behind: number;
    has_remote: boolean;
    has_uncommitted_changes: boolean;
    diff: AgentGitDiffStat;
}

export interface AgentGitBranch {
    /** 短名，如 main、origin/main */
    name: string;
    full_ref: string;
    is_remote: boolean;
    is_current: boolean;
    upstream: string | null;
    committed_at: number | null;
}

export interface AgentGitChangedFile {
    path: string;
    original_path: string | null;
    /** modified | added | deleted | renamed | copied | untracked | conflicted | type_changed */
    status: string;
    insertions: number;
    deletions: number;
    binary: boolean;
}

export interface AgentGitCommitResult {
    commit: string;
    summary: string;
    pushed: boolean;
    push_error: string | null;
    status: AgentGitStatus;
}

/** 全局 Git 工作树设置（后端 `src-tauri/src/api/worktree_api.rs`）。 */
export interface WorktreeSettings {
    location_template: string;
    branch_prefix: string;
    start_from_remote: boolean;
    copy_ignored: boolean;
}

export interface RepoWorktreeItem {
    path: string;
    branch: string | null;
    detached: boolean;
    is_main: boolean;
    is_managed: boolean;
    worktree_id: number | null;
    exists: boolean;
    dirty_files: number;
    ahead: number;
    behind: number;
    in_use_conversation_ids: number[];
}

export interface RepoWorktreeList {
    repo_root: string;
    repo_name: string;
    worktrees: RepoWorktreeItem[];
}

export interface WorktreePathPreview {
    repo_root: string;
    target_path: string;
    branch: string;
    include_files: string[];
}

export interface WorktreeMemberAssignment {
    member_id: number;
    mode: "replace_slot" | "add_additional";
    source_slot_key?: string | null;
    trust_for_conversation?: boolean;
}

export interface CreateWorktreeRequest {
    repo_path: string;
    branch: string;
    base_ref?: string | null;
    start_from_remote?: boolean | null;
    use_existing_branch?: boolean;
    created_in?: string;
    created_in_id?: number;
    group_assignments?: WorktreeMemberAssignment[];
    bind_conversation_id?: number | null;
    bind_slot_key?: string | null;
    bind_as_primary?: boolean | null;
}

export interface GitWorktreeRecord {
    id: number;
    repo_root: string;
    path: string;
    branch: string;
    base_ref: string | null;
    created_branch: boolean;
    created_in: string;
    created_in_id: number;
    created_at: string;
}

export interface CreateWorktreeResult {
    worktree: GitWorktreeRecord;
    copied_files: string[];
    fetched_remote: boolean;
    fetch_note: string | null;
}

export interface ConversationWorkspaceInput {
    slot_key?: string | null;
    path: string;
    worktree_id?: number | null;
    is_primary?: boolean;
    sort_order?: number;
    origin?: "override" | "added" | "removed" | string | null;
    trusted?: boolean;
}

export interface WorkspaceEntryInfo {
    slot_key: string;
    path: string;
    is_primary: boolean;
    worktree_id: number | null;
    is_worktree: boolean;
    is_repo: boolean;
    repo_root: string | null;
    repo_name: string;
    branch: string | null;
    exists: boolean;
    trusted: boolean;
    source: string;
    pending_next_turn: boolean;
}

export interface ConversationWorkspacesInfo {
    conversation_id: number;
    assistant_id: number | null;
    is_agent: boolean;
    driver_id: string | null;
    multi_workspace: boolean;
    has_started: boolean;
    primary_locked: boolean;
    workspaces: WorkspaceEntryInfo[];
}

export interface AssistantWorkspacesPreview {
    assistant_id: number;
    is_agent: boolean;
    driver_id: string | null;
    multi_workspace: boolean;
    workspaces: WorkspaceEntryInfo[];
}

export interface GroupMemberChip {
    member_id: number;
    assistant_id: number;
    conversation_id: number;
    name: string;
    is_agent: boolean;
    driver_id: string | null;
    multi_workspace: boolean;
    slot_key: string;
    is_primary: boolean;
    total_workspaces: number;
    is_running: boolean;
    pending_next_turn: boolean;
}

export interface GroupWorktreeCard {
    path: string;
    branch: string | null;
    is_main: boolean;
    is_managed: boolean;
    worktree_id: number | null;
    exists: boolean;
    dirty_files: number;
    ahead: number;
    behind: number;
    members: GroupMemberChip[];
}

export interface GroupRepoSection {
    repo_root: string;
    repo_name: string;
    is_git_repo: boolean;
    cards: GroupWorktreeCard[];
    unmanaged_worktrees: GroupWorktreeCard[];
}

export interface GroupWorkspaceMemberSummary {
    member_id: number;
    assistant_id: number;
    conversation_id: number;
    name: string;
    is_agent: boolean;
    driver_id: string | null;
    multi_workspace: boolean;
    is_running: boolean;
    workspace_paths: string[];
}

export interface GroupWorkspaceOverview {
    group_id: number;
    repos: GroupRepoSection[];
    members: GroupWorkspaceMemberSummary[];
}
