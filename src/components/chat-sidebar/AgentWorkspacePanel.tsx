import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { newWorkspaceDirectories, selectWorkspaceDirectories, workspaceAddMessage } from "@/utils/workspaceDirectories";
import { toast } from "sonner";
import {
    AlertTriangle,
    ArrowLeftRight,
    Check,
    FoldVertical,
    FolderGit2,
    FolderOpen,
    GitBranch,
    GitCommitHorizontal,
    GitFork,
    Loader2,
    Lock,
    Plus,
    RotateCcw,
    Sparkles,
    Upload,
    X,
} from "lucide-react";

import { cn } from "@/utils/utils";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { CollapsibleSection } from "./ChatSidebarContent";
import { Textarea } from "@/components/ui/textarea";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Command, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList } from "@/components/ui/command";
import {
    Dialog,
    CompactDialogContent,
    CompactDialogHeader,
    CompactDialogBody,
    CompactDialogFooter,
} from "@/components/ui/dialog";
import { WorktreeCreateDialog } from "@/components/workspace/WorktreeCreateDialog";
import type {
    AgentGitBranch,
    AgentGitChangedFile,
    AgentGitCommitResult,
    AgentGitStatus,
    ConversationWorkspaceInput,
    ConversationWorkspacesInfo,
    RepoWorktreeItem,
    RepoWorktreeList,
} from "@/data/AgentWorkspace";
import { extractCommitMessage, filterBranches, formatLineCount } from "@/utils/agentWorkspace";

export interface AgentWorkspacePanelProps {
    conversationId: string;
    /** 当前 Agent 是否支持手动压缩上下文 */
    compactSupported: boolean;
    /** Agent 正在回复：切换分支、提交、压缩都暂不可用 */
    busy: boolean;
    /** 发送压缩指令（开始一轮压缩）；失败时抛出带原因的错误 */
    onCompact: () => Promise<void>;
    /** 在工作树中开启新对话（Fork）后的跳转回调 */
    onForkConversation?: (newConversationId: number) => void;
    mobile?: boolean;
}

const STATUS_LETTER: Record<string, string> = {
    modified: "M",
    added: "A",
    deleted: "D",
    renamed: "R",
    copied: "C",
    untracked: "U",
    conflicted: "!",
    type_changed: "T",
};

const errorText = (error: unknown) => (error instanceof Error ? error.message : String(error));
const VISIBLE_STATUS_INTERVAL_MS = 8000;

function splitPath(path: string): { name: string; dir: string } {
    const index = path.lastIndexOf("/");
    return index < 0 ? { name: path, dir: "" } : { name: path.slice(index + 1), dir: path.slice(0, index) };
}

/** +增 −删；为 0 的一侧省略（showZero 时两侧都显示，用于汇总行）。 */
const LineCounts: React.FC<{ insertions: number; deletions: number; showZero?: boolean }> = ({ insertions, deletions, showZero = false }) => (
    <span className="shrink-0 text-xs tabular-nums">
        {showZero || insertions > 0 ? (
            <span className="text-emerald-600 dark:text-emerald-400">+{formatLineCount(insertions)}</span>
        ) : null}
        {(showZero || insertions > 0) && (showZero || deletions > 0) ? " " : null}
        {showZero || deletions > 0 ? (
            <span className="text-red-600 dark:text-red-400">−{formatLineCount(deletions)}</span>
        ) : null}
    </span>
);

/** 工作区独立收放，切换展开状态时保留当前目录和提交草稿。 */
const AgentWorkspacePanel: React.FC<AgentWorkspacePanelProps> = ({
    conversationId,
    compactSupported,
    busy,
    onCompact,
    onForkConversation,
    mobile = false,
}) => {
    const conversationIdNum = Number(conversationId);
    const [manualOpen, setManualOpen] = useState<boolean>();
    // undefined 表示首次读取中，null 表示读取失败，仍可手动展开重试。
    const [wsInfo, setWsInfo] = useState<ConversationWorkspacesInfo | null>();
    // Agent 未配置目录时仍会返回用户主目录。仅在有无工作区发生变化时重设展开状态。
    const workspaceCount = wsInfo?.workspaces.filter(ws => ws.source !== "home_fallback").length ?? 0;
    const hasWorkspace = workspaceCount > 0;
    const expanded = manualOpen ?? hasWorkspace;
    useEffect(() => {
        setManualOpen(undefined);
    }, [hasWorkspace]);
    const [activeSlotKey, setActiveSlotKey] = useState<string | null>(null);
    const [workspacePopoverOpen, setWorkspacePopoverOpen] = useState(false);
    const [slotWorktrees, setSlotWorktrees] = useState<RepoWorktreeItem[] | null>(null);
    const [loadingSlotWorktrees, setLoadingSlotWorktrees] = useState(false);
    const [savingWorkspace, setSavingWorkspace] = useState(false);
    const [createDialogOpen, setCreateDialogOpen] = useState(false);
    const [createDialogTarget, setCreateDialogTarget] = useState<{
        repoPath: string;
        repoName: string;
        slotKey: string;
        asPrimary: boolean;
        forFork?: boolean;
    } | null>(null);

    // Fork dialog state (for started Agent conversations whose primary cwd is locked)
    const [forkDialogOpen, setForkDialogOpen] = useState(false);
    const [forkWorktrees, setForkWorktrees] = useState<RepoWorktreeItem[]>([]);
    const [loadingForkWorktrees, setLoadingForkWorktrees] = useState(false);
    const [selectedForkWorktreePath, setSelectedForkWorktreePath] = useState<string>("");
    const [forkIncludeSummary, setForkIncludeSummary] = useState(true);
    const [forking, setForking] = useState(false);

    const [status, setStatus] = useState<AgentGitStatus | null>(null);
    const [statusError, setStatusError] = useState<string | null>(null);
    const requestIdRef = useRef(0);
    const pendingStatusRead = useRef(false);
    const workspaceRequestId = useRef(0);

    const activeWorkspace = useMemo(() => {
        if (!wsInfo || wsInfo.workspaces.length === 0) return null;
        if (activeSlotKey) {
            const found = wsInfo.workspaces.find((w) => w.slot_key === activeSlotKey);
            if (found) return found;
        }
        return wsInfo.workspaces.find((w) => w.is_primary) ?? wsInfo.workspaces[0];
    }, [wsInfo, activeSlotKey]);

    // Only pass workspacePath when explicitly inspecting a non-default / secondary workspace
    // so single-workspace invocations keep the canonical `{ conversationId }` payload.
    const explicitWorkspacePath = useMemo(() => {
        if (!wsInfo || !activeWorkspace) return undefined;
        const primary = wsInfo.workspaces.find((w) => w.is_primary) ?? wsInfo.workspaces[0];
        if (primary && activeWorkspace.slot_key !== primary.slot_key) {
            return activeWorkspace.path;
        }
        return undefined;
    }, [wsInfo, activeWorkspace]);

    const buildGitArgs = useCallback(
        <T extends Record<string, unknown>>(extra?: T): Record<string, unknown> => {
            const base: Record<string, unknown> = { conversationId: conversationIdNum };
            if (explicitWorkspacePath) {
                base.workspacePath = explicitWorkspacePath;
            }
            return extra ? { ...base, ...extra } : base;
        },
        [conversationIdNum, explicitWorkspacePath],
    );

    const loadWorkspacesInfo = useCallback(async () => {
        if (!conversationIdNum) return;
        const requestId = ++workspaceRequestId.current;
        try {
            const info = await invoke<ConversationWorkspacesInfo>("get_conversation_workspaces_info", {
                conversationId: conversationIdNum,
            });
            if (requestId === workspaceRequestId.current) setWsInfo(info);
        } catch {
            // 初次读取失败沿用默认目录，后续读取失败保留已选工作区和正在编辑的提交说明。
            if (requestId === workspaceRequestId.current) setWsInfo(current => current ?? null);
        }
    }, [conversationIdNum]);

    const refreshStatus = useCallback(async () => {
        if (!conversationIdNum) return;
        const requestId = ++requestIdRef.current;
        pendingStatusRead.current = true;
        try {
            const next = await invoke<AgentGitStatus>("get_agent_git_status", buildGitArgs());
            if (requestId !== requestIdRef.current) return;
            setStatus(next);
            setStatusError(null);
        } catch (error) {
            if (requestId !== requestIdRef.current) return;
            setStatus(null);
            setStatusError(errorText(error));
        } finally {
            if (requestId === requestIdRef.current) pendingStatusRead.current = false;
        }
    }, [conversationIdNum, buildGitArgs]);

    // Git 写操作已返回最新状态，丢弃此前启动的后台读取结果。
    const applyMutationStatus = useCallback((next: AgentGitStatus) => {
        requestIdRef.current += 1;
        pendingStatusRead.current = false;
        setStatus(next);
        setStatusError(null);
    }, []);

    // 切换会话：清空旧状态再拉取
    React.useLayoutEffect(() => {
        setActiveSlotKey(null);
        setWorkspacePopoverOpen(false);
        setSlotWorktrees(null);
        setForkDialogOpen(false);
        setManualOpen(undefined);
        setWsInfo(undefined);
        void loadWorkspacesInfo();
    }, [conversationIdNum, loadWorkspacesInfo]);

    useEffect(() => {
        setStatus(null);
        setStatusError(null);
        void refreshStatus();
    }, [refreshStatus]);

    // Agent 一轮结束（可能改了文件、切了分支）后刷新；窗口回到前台也刷新
    const wasBusyRef = useRef(busy);
    useEffect(() => {
        if (wasBusyRef.current && !busy) {
            void loadWorkspacesInfo();
            if (expanded) void refreshStatus();
        }
        wasBusyRef.current = busy;
    }, [expanded, busy, loadWorkspacesInfo, refreshStatus]);
    useEffect(() => {
        const onFocus = () => {
            void loadWorkspacesInfo();
            if (expanded) void refreshStatus();
        };
        window.addEventListener("focus", onFocus);
        return () => window.removeEventListener("focus", onFocus);
    }, [expanded, loadWorkspacesInfo, refreshStatus]);

    // ---------------- 工作区 / 工作树操作 ----------------
    const loadSlotWorktrees = useCallback(async (repoRoot: string) => {
        setLoadingSlotWorktrees(true);
        try {
            const list = await invoke<RepoWorktreeList>("list_repo_worktrees", { repoPath: repoRoot });
            setSlotWorktrees(list.worktrees);
        } catch {
            setSlotWorktrees([]);
        } finally {
            setLoadingSlotWorktrees(false);
        }
    }, []);

    useEffect(() => {
        if (!workspacePopoverOpen) return;
        if (activeWorkspace?.is_repo && activeWorkspace.repo_root) {
            void loadSlotWorktrees(activeWorkspace.repo_root);
        } else {
            setSlotWorktrees(null);
        }
    }, [workspacePopoverOpen, activeWorkspace, loadSlotWorktrees]);

    const persistConversationWorkspaces = useCallback(
        async (nextInputs: ConversationWorkspaceInput[], successMsg?: string) => {
            setSavingWorkspace(true);
            try {
                const updated = await invoke<ConversationWorkspacesInfo>("update_conversation_workspaces", {
                    conversationId: conversationIdNum,
                    entries: nextInputs,
                });
                workspaceRequestId.current += 1;
                setWsInfo(updated);
                if (successMsg) toast.success(successMsg);
                await refreshStatus();
            } catch (error) {
                toast.error("更新工作区失败", { description: errorText(error) });
            } finally {
                setSavingWorkspace(false);
            }
        },
        [conversationIdNum, refreshStatus],
    );

    const toWorkspaceInputs = useCallback(
        (info: ConversationWorkspacesInfo): ConversationWorkspaceInput[] =>
            info.workspaces.map((w, idx) => ({
                slot_key: w.slot_key,
                path: w.path,
                worktree_id: w.worktree_id ?? null,
                is_primary: w.is_primary,
                sort_order: idx,
                origin: w.source === "conversation_added" ? "added" : "override",
                trusted: w.trusted,
            })),
        [],
    );

    const handleSwitchSlotWorktree = useCallback(
        async (targetPath: string, worktreeId: number | null, label: string) => {
            if (!wsInfo || !activeWorkspace) return;
            const inputs = toWorkspaceInputs(wsInfo).map((item) =>
                item.slot_key === activeWorkspace.slot_key
                    ? { ...item, path: targetPath, worktree_id: worktreeId, origin: "override", trusted: true }
                    : item,
            );
            await persistConversationWorkspaces(inputs, `已切换到 ${label}`);
            setWorkspacePopoverOpen(false);
        },
        [wsInfo, activeWorkspace, toWorkspaceInputs, persistConversationWorkspaces],
    );

    const handleAddExtraDirectory = useCallback(async () => {
        if (!wsInfo) return;
        try {
            const selected = await selectWorkspaceDirectories("添加附加工作区目录");
            if (!selected.length) return;
            const inputs = toWorkspaceInputs(wsInfo);
            const { paths, skipped } = newWorkspaceDirectories(selected, inputs.map(item => item.path));
            if (!paths.length) {
                toast.info(workspaceAddMessage(0, skipped));
                return;
            }
            for (const path of paths) {
                inputs.push({
                    slot_key: path, path, worktree_id: null, is_primary: inputs.length === 0,
                    sort_order: inputs.length, origin: "added", trusted: true,
                });
            }
            await persistConversationWorkspaces(inputs, workspaceAddMessage(paths.length, skipped));
        } catch (error) {
            toast.error("选择工作区失败", { description: errorText(error) });
        }
    }, [wsInfo, toWorkspaceInputs, persistConversationWorkspaces]);

    const handleRemoveExtraWorkspace = useCallback(
        async (slotKey: string) => {
            if (!wsInfo) return;
            const target = wsInfo.workspaces.find((w) => w.slot_key === slotKey);
            const remaining = toWorkspaceInputs(wsInfo).filter((w) => w.slot_key !== slotKey);
            if (remaining.length === 0) return;
            if (!remaining.some((w) => w.is_primary)) {
                remaining[0].is_primary = true;
            }
            // Keep a removed tombstone when removing an assistant-default slot
            if (target && target.source !== "conversation_added") {
                remaining.push({
                    slot_key: target.slot_key,
                    path: target.path,
                    worktree_id: null,
                    is_primary: false,
                    sort_order: remaining.length,
                    origin: "removed",
                    trusted: false,
                });
            }
            if (activeSlotKey === slotKey) {
                setActiveSlotKey(null);
            }
            await persistConversationWorkspaces(remaining, "已移除附加工作区");
        },
        [wsInfo, activeSlotKey, toWorkspaceInputs, persistConversationWorkspaces],
    );

    const handleRecoverMissingWorkspace = useCallback(async () => {
        if (!wsInfo || !activeWorkspace) return;
        const fallbackPath = activeWorkspace.repo_root;
        if (fallbackPath && fallbackPath !== activeWorkspace.path) {
            const inputs = toWorkspaceInputs(wsInfo).map((item) =>
                item.slot_key === activeWorkspace.slot_key
                    ? { ...item, path: fallbackPath, worktree_id: null, origin: "override", trusted: true }
                    : item,
            );
            await persistConversationWorkspaces(inputs, "已恢复到原仓库目录");
            return;
        }
        // Fallback: drop the broken override so assistant default takes effect
        const remaining = toWorkspaceInputs(wsInfo).filter((item) => item.slot_key !== activeWorkspace.slot_key);
        await persistConversationWorkspaces(remaining, "已恢复默认工作区");
    }, [wsInfo, activeWorkspace, toWorkspaceInputs, persistConversationWorkspaces]);

    const openForkDialog = useCallback(async () => {
        const primary = wsInfo?.workspaces.find((w) => w.is_primary) ?? activeWorkspace;
        const repoRoot = primary?.repo_root;
        setForkDialogOpen(true);
        setWorkspacePopoverOpen(false);
        setForkIncludeSummary(true);
        setSelectedForkWorktreePath("");
        if (!repoRoot) {
            setForkWorktrees([]);
            return;
        }
        setLoadingForkWorktrees(true);
        try {
            const list = await invoke<RepoWorktreeList>("list_repo_worktrees", { repoPath: repoRoot });
            setForkWorktrees(list.worktrees);
            const firstOther = list.worktrees.find(
                (w) => w.path.replace(/\\/g, "/").toLowerCase() !== primary?.path.replace(/\\/g, "/").toLowerCase(),
            );
            setSelectedForkWorktreePath(firstOther?.path ?? list.worktrees[0]?.path ?? "");
        } catch {
            setForkWorktrees([]);
        } finally {
            setLoadingForkWorktrees(false);
        }
    }, [wsInfo, activeWorkspace]);

    const handleConfirmFork = useCallback(async () => {
        if (!selectedForkWorktreePath) return;
        const matched = forkWorktrees.find((w) => w.path === selectedForkWorktreePath);
        setForking(true);
        try {
            const newId = await invoke<number>("fork_conversation_with_worktree", {
                sourceConversationId: conversationIdNum,
                primaryPath: selectedForkWorktreePath,
                worktreeId: matched?.worktree_id ?? null,
                includeSummary: forkIncludeSummary,
            });
            setForkDialogOpen(false);
            toast.success("已在新工作树中开启新对话");
            onForkConversation?.(newId);
        } catch (error) {
            toast.error("开启新对话失败", { description: errorText(error) });
        } finally {
            setForking(false);
        }
    }, [selectedForkWorktreePath, forkWorktrees, conversationIdNum, forkIncludeSummary, onForkConversation]);

    // ---------------- 分支 ----------------
    const [branchOpen, setBranchOpen] = useState(false);
    const [branches, setBranches] = useState<AgentGitBranch[] | null>(null);
    const [branchError, setBranchError] = useState<string | null>(null);
    const [branchQuery, setBranchQuery] = useState("");
    const [switchingBranch, setSwitchingBranch] = useState<string | null>(null);

    const handleBranchOpenChange = useCallback((open: boolean) => {
        setBranchOpen(open);
        if (!open) {
            setBranchQuery("");
            return;
        }
        setBranches(null);
        setBranchError(null);
        invoke<AgentGitBranch[]>("list_agent_git_branches", buildGitArgs())
            .then(setBranches)
            .catch((error) => setBranchError(errorText(error)));
    }, [buildGitArgs]);

    const handleSwitchBranch = useCallback(async (branch: AgentGitBranch) => {
        if (branch.is_current) {
            setBranchOpen(false);
            return;
        }
        setSwitchingBranch(branch.name);
        try {
            const next = await invoke<AgentGitStatus>("switch_agent_git_branch", buildGitArgs({
                branch: branch.name,
                isRemote: branch.is_remote,
            }));
            applyMutationStatus(next);
            setBranchOpen(false);
            toast.success(`已切换到 ${next.branch ?? branch.name}`);
            void loadWorkspacesInfo();
        } catch (error) {
            const msg = errorText(error);
            if (/already used by worktree|already checked out/i.test(msg)) {
                toast.error("切换分支失败", {
                    description: `${msg}（该分支已在其他工作树检出，可在上方工作区菜单切换或开启新对话）`,
                });
            } else {
                toast.error("切换分支失败", { description: msg });
            }
        } finally {
            setSwitchingBranch(null);
        }
    }, [applyMutationStatus, buildGitArgs, loadWorkspacesInfo]);

    const visibleBranches = useMemo(() => filterBranches(branches ?? [], branchQuery), [branches, branchQuery]);
    const localBranches = visibleBranches.filter((branch) => !branch.is_remote);
    const remoteBranches = visibleBranches.filter((branch) => branch.is_remote);

    // ---------------- 提交 ----------------
    const [commitOpen, setCommitOpen] = useState(false);
    const [changes, setChanges] = useState<AgentGitChangedFile[] | null>(null);
    const [changesError, setChangesError] = useState<string | null>(null);
    const [message, setMessage] = useState("");
    const [generating, setGenerating] = useState(false);
    const [committing, setCommitting] = useState<"commit" | "push" | null>(null);
    const generationIdRef = useRef(0);
    const pendingChangesRead = useRef(false);

    useEffect(() => {
        setCommitOpen(false);
        setChanges(null);
        setMessage("");
        setGenerating(false);
        return () => { generationIdRef.current += 1; };
    }, [conversationIdNum, activeWorkspace?.path, status?.branch]);

    // 展开时以及状态刷新后（Agent 又改了文件）同步文件列表
    useEffect(() => {
        if (!commitOpen || !status?.has_uncommitted_changes) return;
        let current = true;
        pendingChangesRead.current = true;
        setChangesError(null);
        invoke<AgentGitChangedFile[]>("list_agent_git_changes", buildGitArgs())
            .then((files) => { if (current) setChanges(files); })
            .catch((error) => { if (current) setChangesError(errorText(error)); })
            .finally(() => { if (current) pendingChangesRead.current = false; });
        return () => {
            current = false;
            pendingChangesRead.current = false;
        };
    }, [commitOpen, status, buildGitArgs]);

    const handleGenerateMessage = useCallback(async () => {
        const generationId = ++generationIdRef.current;
        setGenerating(true);
        try {
            const reply = await invoke<string>("generate_workspace_commit_message", buildGitArgs());
            if (generationId !== generationIdRef.current) return;
            const text = extractCommitMessage(reply);
            if (!text) throw new Error("辅助模型返回的提交信息为空，请重试或手动填写");
            setMessage(text);
        } catch (error) {
            if (generationId !== generationIdRef.current) return;
            toast.error("生成提交信息失败", { description: errorText(error) });
        } finally {
            if (generationId === generationIdRef.current) setGenerating(false);
        }
    }, [buildGitArgs]);

    const handleCancelGenerate = useCallback(() => {
        generationIdRef.current += 1;
        setGenerating(false);
    }, []);

    const handleCommit = useCallback(async (push: boolean) => {
        setCommitting(push ? "push" : "commit");
        try {
            const result = await invoke<AgentGitCommitResult>("commit_agent_git_changes", buildGitArgs({
                message,
                push,
            }));
            applyMutationStatus(result.status);
            setMessage("");
            setCommitOpen(false);
            if (push && !result.pushed) {
                toast.error(`已提交 ${result.commit}，但推送失败`, { description: result.push_error ?? "没有返回失败原因" });
            } else {
                toast.success(`${result.pushed ? "已提交并推送" : "已提交"} ${result.commit}`, { description: result.summary });
            }
        } catch (error) {
            toast.error(push ? "提交并推送失败" : "提交失败", { description: errorText(error) });
        } finally {
            setCommitting(null);
        }
    }, [applyMutationStatus, buildGitArgs, message]);

    const [pushing, setPushing] = useState(false);
    // 工作区收起、窗口隐藏或读写未结束时暂停轮询。
    useEffect(() => {
        if (!expanded || !status?.is_repo || switchingBranch || committing || pushing || savingWorkspace) return;
        const timer = window.setInterval(() => {
            if (!document.hidden && !pendingStatusRead.current && !pendingChangesRead.current) void refreshStatus();
        }, VISIBLE_STATUS_INTERVAL_MS);
        return () => window.clearInterval(timer);
    }, [expanded, status?.is_repo, switchingBranch, committing, pushing, savingWorkspace, refreshStatus]);
    const handlePush = useCallback(async () => {
        setPushing(true);
        try {
            const next = await invoke<AgentGitStatus>("push_agent_git_branch", buildGitArgs());
            applyMutationStatus(next);
            toast.success(`已推送到 ${next.upstream ?? "远程仓库"}`);
        } catch (error) {
            toast.error("推送失败", { description: errorText(error) });
        } finally {
            setPushing(false);
        }
    }, [applyMutationStatus, buildGitArgs]);

    // ---------------- 压缩 ----------------
    const [compactPending, setCompactPending] = useState(false);
    useEffect(() => {
        if (!busy) setCompactPending(false);
    }, [busy]);
    const handleCompact = useCallback(async () => {
        setCompactPending(true);
        try {
            await onCompact();
        } catch (error) {
            setCompactPending(false);
            toast.error("压缩上下文失败", { description: errorText(error) });
        }
    }, [onCompact]);

    // ---------------- 渲染 ----------------
    const iconClass = "h-4 w-4 shrink-0 text-muted-foreground";
    const busyTitle = "Agent 回复中，结束后再操作";
    // 面包屑里的可点段：只在悬停时显出底色，不画边框，避免一列"菜单行"的观感
    const segmentClass = cn(
        "flex min-w-0 items-center gap-1.5 rounded-md px-1.5 text-left text-sm transition-colors hover:bg-muted/60 disabled:cursor-not-allowed disabled:opacity-60 disabled:hover:bg-transparent",
        mobile ? "min-h-11" : "h-8",
    );
    const smallActionClass = cn("shrink-0 px-2 text-xs", mobile ? "h-9" : "h-6");

    const isRepo = Boolean(status?.is_repo);
    const hasChanges = Boolean(status?.has_uncommitted_changes);
    const ahead = status?.ahead ?? 0;
    const behind = status?.behind ?? 0;
    const diff = status?.diff;
    const branchLabel = status?.detached ? "分离 HEAD" : status?.branch ?? "（无分支）";
    const canPush = !hasChanges && ahead > 0 && Boolean(status?.has_remote);
    // 没有任何改动、也没有待推送的提交时整行不出现
    const showChangesRow = isRepo && (hasChanges || canPush);

    const renderBranchItem = (branch: AgentGitBranch) => (
        <CommandItem
            key={branch.full_ref}
            value={branch.full_ref}
            onSelect={() => void handleSwitchBranch(branch)}
            disabled={Boolean(switchingBranch)}
            className="gap-2"
        >
            {switchingBranch === branch.name ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
                <Check className={cn("h-3.5 w-3.5", branch.is_current ? "opacity-100" : "opacity-0")} />
            )}
            <span className="min-w-0 flex-1 truncate">{branch.name}</span>
        </CommandItem>
    );

    const activePrimaryLocked = Boolean(wsInfo?.primary_locked && activeWorkspace?.is_primary);
    const showCompactAction = wsInfo ? wsInfo.is_agent : true;
    const WorkspaceIcon = activeWorkspace?.is_worktree ? GitFork : activeWorkspace?.is_repo ? FolderGit2 : FolderOpen;
    const hasWorkspaceSegment = Boolean(wsInfo && activeWorkspace);
    const hasBranchSegment = isRepo && Boolean(status);

    const handleExpandedChange = (open: boolean) => {
        setManualOpen(open);
        if (open) {
            void loadWorkspacesInfo();
            void refreshStatus();
        } else {
            setWorkspacePopoverOpen(false);
            handleBranchOpenChange(false);
        }
    };

    // 等默认状态确定后再挂载，避免先显示收起的标题再旋转箭头。
    if (wsInfo === undefined && conversationIdNum) return null;

    const workspaceContent = (
        <div className={cn("@container select-none", mobile ? "px-3" : "px-1")} data-aipp-slot="chat-sidebar-agent-workspace">
            {/* 位置：仓库 / 分支 面包屑，两段各自打开原来的选择浮层 */}
            {hasWorkspaceSegment || hasBranchSegment ? (
                <div className="flex min-w-0 flex-col @3xs:flex-row @3xs:items-center" data-aipp-slot="chat-sidebar-agent-location">
                    {wsInfo && activeWorkspace ? (
                        <Popover open={workspacePopoverOpen} onOpenChange={setWorkspacePopoverOpen}>
                            <PopoverTrigger asChild>
                                <button
                                    type="button"
                                    className={cn(segmentClass, hasBranchSegment ? "@3xs:max-w-[50%] shrink-0" : "@3xs:flex-1")}
                                    disabled={busy || savingWorkspace}
                                    title={activeWorkspace.path}
                                    data-aipp-slot="chat-sidebar-workspace-selector"
                                >
                                    <WorkspaceIcon className={iconClass} />
                                    <span className="min-w-0 truncate font-medium">{activeWorkspace.repo_name}</span>
                                    {!activeWorkspace.exists ? (
                                        <AlertTriangle className="h-3.5 w-3.5 shrink-0 text-destructive" />
                                    ) : null}
                                    {!activeWorkspace.is_primary ? (
                                        <span className="shrink-0 text-xs text-muted-foreground">附加</span>
                                    ) : null}
                                    <ArrowLeftRight className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
                                </button>
                            </PopoverTrigger>
                            <PopoverContent align="start" side={mobile ? "bottom" : "left"} className="w-80 cursor-default select-none p-2 space-y-2">
                                <div className="space-y-1">
                                    <div className="flex items-center justify-between px-1">
                                        <span className="text-[11px] font-medium text-muted-foreground">
                                            会话工作区（{wsInfo.workspaces.length}）
                                        </span>
                                        {!wsInfo.multi_workspace && wsInfo.is_agent ? (
                                            <span className="text-[10px] text-muted-foreground">单工作区</span>
                                        ) : null}
                                    </div>
                                    <div className="space-y-0.5">
                                        {wsInfo.workspaces.map((ws) => {
                                            const selected = ws.slot_key === activeWorkspace.slot_key;
                                            return (
                                                <div
                                                    key={ws.slot_key}
                                                    className={cn(
                                                        "flex items-center gap-1.5 rounded-md px-2 py-1.5 text-xs transition-colors",
                                                        selected ? "bg-muted" : "hover:bg-muted/60",
                                                    )}
                                                >
                                                    <button
                                                        type="button"
                                                        className="flex min-w-0 flex-1 flex-col text-left"
                                                        onClick={() => setActiveSlotKey(ws.slot_key)}
                                                    >
                                                        <span className="flex items-center gap-1.5">
                                                            <span className="truncate font-medium">{ws.repo_name}</span>
                                                            {wsInfo.workspaces.length > 1 ? (
                                                                <span className="shrink-0 text-[10px] text-muted-foreground">
                                                                    {ws.is_primary ? "主" : "附加"}
                                                                </span>
                                                            ) : null}
                                                            {ws.is_worktree ? (
                                                                <span className="shrink-0 text-[10px] text-muted-foreground">工作树</span>
                                                            ) : null}
                                                            {ws.is_primary && wsInfo.primary_locked ? (
                                                                <Lock className="h-3 w-3 shrink-0 text-muted-foreground" />
                                                            ) : null}
                                                            {!ws.exists ? (
                                                                <AlertTriangle className="h-3 w-3 shrink-0 text-destructive" />
                                                            ) : null}
                                                        </span>
                                                        <span className="truncate font-mono text-[10px] text-muted-foreground">
                                                            {ws.path}
                                                        </span>
                                                    </button>
                                                    {wsInfo.multi_workspace && !ws.is_primary ? (
                                                        <button
                                                            type="button"
                                                            className="rounded p-1 text-muted-foreground hover:bg-background hover:text-destructive"
                                                            title="移除附加工作区"
                                                            onClick={() => void handleRemoveExtraWorkspace(ws.slot_key)}
                                                            disabled={savingWorkspace}
                                                        >
                                                            <X className="h-3 w-3" />
                                                        </button>
                                                    ) : null}
                                                </div>
                                            );
                                        })}
                                    </div>
                                </div>

                                {!activeWorkspace.exists ? (
                                    <div className="rounded-md border border-destructive/30 bg-destructive/10 p-2 text-xs space-y-1.5">
                                        <div className="flex items-center gap-1.5 font-medium text-destructive">
                                            <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
                                            目录不存在或已被外部删除
                                        </div>
                                        <Button
                                            type="button"
                                            size="sm"
                                            variant="outline"
                                            className="h-7 w-full text-xs"
                                            onClick={() => void handleRecoverMissingWorkspace()}
                                            disabled={savingWorkspace}
                                        >
                                            <RotateCcw className="h-3 w-3 mr-1" />回到原仓库目录
                                        </Button>
                                    </div>
                                ) : activePrimaryLocked ? (
                                    <div className="space-y-1.5 border-t pt-2">
                                        <p className="px-1 text-[11px] text-muted-foreground leading-relaxed">
                                            对话已开始，主工作区已锁定。要切换到其他工作树，可基于当前会话开启新对话。
                                        </p>
                                        {activeWorkspace.is_repo && activeWorkspace.repo_root ? (
                                            <Button
                                                type="button"
                                                size="sm"
                                                variant="outline"
                                                className="h-7 w-full justify-start text-xs"
                                                onClick={() => void openForkDialog()}
                                            >
                                                <GitFork className="h-3.5 w-3.5 mr-1.5" />
                                                在工作树中开新对话…
                                            </Button>
                                        ) : null}
                                    </div>
                                ) : activeWorkspace.is_repo && activeWorkspace.repo_root ? (
                                    <div className="space-y-1 border-t pt-2">
                                        <div className="px-1 text-[11px] font-medium text-muted-foreground">
                                            切换工作树（{activeWorkspace.repo_name}）
                                        </div>
                                        {loadingSlotWorktrees ? (
                                            <div className="flex items-center gap-1.5 px-2 py-2 text-xs text-muted-foreground">
                                                <Loader2 className="h-3 w-3 animate-spin" />
                                                加载工作树…
                                            </div>
                                        ) : (
                                            <div className="max-h-40 space-y-0.5 overflow-y-auto">
                                                {(slotWorktrees ?? []).map((wt) => {
                                                    const isCurrent =
                                                        wt.path.replace(/\\/g, "/").toLowerCase() ===
                                                        activeWorkspace.path.replace(/\\/g, "/").toLowerCase();
                                                    return (
                                                        <button
                                                            key={wt.path}
                                                            type="button"
                                                            className={cn(
                                                                "flex w-full items-center gap-1.5 rounded px-2 py-1 text-left text-xs hover:bg-muted",
                                                                isCurrent && "bg-muted font-medium",
                                                            )}
                                                            disabled={savingWorkspace}
                                                            onClick={() =>
                                                                void handleSwitchSlotWorktree(
                                                                    wt.path,
                                                                    wt.worktree_id ?? null,
                                                                    wt.branch || (wt.is_main ? "主仓库" : wt.path),
                                                                )
                                                            }
                                                        >
                                                            <Check className={cn("h-3 w-3 shrink-0", isCurrent ? "opacity-100" : "opacity-0")} />
                                                            <span className="truncate flex-1">
                                                                {wt.branch || (wt.is_main ? "主仓库" : "分离 HEAD")}
                                                            </span>
                                                            {wt.is_main ? (
                                                                <span className="text-[10px] text-muted-foreground">主</span>
                                                            ) : null}
                                                        </button>
                                                    );
                                                })}
                                            </div>
                                        )}
                                        <Button
                                            type="button"
                                            size="sm"
                                            variant="ghost"
                                            className="h-7 w-full justify-start text-xs"
                                            onClick={() => {
                                                setWorkspacePopoverOpen(false);
                                                setCreateDialogTarget({
                                                    repoPath: activeWorkspace.repo_root!,
                                                    repoName: activeWorkspace.repo_name,
                                                    slotKey: activeWorkspace.slot_key,
                                                    asPrimary: activeWorkspace.is_primary,
                                                });
                                                setCreateDialogOpen(true);
                                            }}
                                        >
                                            <Plus className="h-3.5 w-3.5 mr-1" />新建工作树…
                                        </Button>
                                    </div>
                                ) : null}

                                {wsInfo.multi_workspace ? (
                                    <div className="border-t pt-1.5">
                                        <Button
                                            type="button"
                                            size="sm"
                                            variant="ghost"
                                            className="h-7 w-full justify-start text-xs"
                                            onClick={() => void handleAddExtraDirectory()}
                                            disabled={savingWorkspace}
                                        >
                                            <Plus className="h-3.5 w-3.5 mr-1" />添加附加工作区目录…
                                        </Button>
                                    </div>
                                ) : null}
                            </PopoverContent>
                        </Popover>
                    ) : null}

                    {hasWorkspaceSegment && hasBranchSegment ? (
                        <span className="hidden shrink-0 px-0.5 text-sm text-muted-foreground/60 @3xs:inline" aria-hidden>/</span>
                    ) : null}

                    {status && hasBranchSegment ? (
                        <Popover open={branchOpen} onOpenChange={handleBranchOpenChange}>
                            <PopoverTrigger asChild>
                                <button
                                    type="button"
                                    className={cn(segmentClass, "shrink")}
                                    disabled={busy}
                                    title={busy ? busyTitle : status.upstream ? `切换分支（跟踪 ${status.upstream}）` : "切换分支"}
                                    data-aipp-slot="chat-sidebar-agent-branch"
                                >
                                    <GitBranch className={iconClass} />
                                    <span className="min-w-0 truncate">{branchLabel}</span>
                                    {ahead > 0 || behind > 0 ? (
                                        <span className="shrink-0 text-xs tabular-nums text-muted-foreground"
                                            title={`相对 ${status.upstream}：领先 ${ahead} 个提交，落后 ${behind} 个提交`}>
                                            {ahead > 0 ? `↑${ahead}` : ""}{ahead > 0 && behind > 0 ? " " : ""}{behind > 0 ? `↓${behind}` : ""}
                                        </span>
                                    ) : null}
                                </button>
                            </PopoverTrigger>
                            <PopoverContent align="start" side={mobile ? "bottom" : "left"} className="w-72 cursor-default select-none p-0">
                                <Command shouldFilter={false}>
                                    <CommandInput
                                        className="cursor-text select-text"
                                        placeholder="筛选分支…"
                                        value={branchQuery}
                                        onValueChange={setBranchQuery}
                                    />
                                    <CommandList>
                                        {branchError ? (
                                            <div className="px-3 py-4 text-xs text-muted-foreground break-all">读取分支失败：{branchError}</div>
                                        ) : branches === null ? (
                                            <div className="flex items-center justify-center gap-2 py-6 text-xs text-muted-foreground">
                                                <Loader2 className="h-3.5 w-3.5 animate-spin" />读取分支…
                                            </div>
                                        ) : (
                                            <>
                                                <CommandEmpty>没有匹配的分支</CommandEmpty>
                                                {localBranches.length > 0 ? (
                                                    <CommandGroup heading="本地">{localBranches.map(renderBranchItem)}</CommandGroup>
                                                ) : null}
                                                {remoteBranches.length > 0 ? (
                                                    <CommandGroup heading="远程">{remoteBranches.map(renderBranchItem)}</CommandGroup>
                                                ) : null}
                                            </>
                                        )}
                                    </CommandList>
                                </Command>
                            </PopoverContent>
                        </Popover>
                    ) : null}
                </div>
            ) : null}

            {statusError ? (
                <div
                    className={cn("flex min-w-0 items-center gap-2 px-1.5 text-xs text-muted-foreground", mobile ? "min-h-11" : "h-8")}
                    title={statusError}
                >
                    <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
                    <span className="min-w-0 flex-1 truncate">Git 状态读取失败：{statusError}</span>
                    <button
                        title="重试读取 Git 状态"
                        type="button"
                        className="aipp-icon-button shrink-0 rounded px-1.5 py-0.5 hover:bg-muted hover:text-foreground"
                        onClick={() => void refreshStatus()}
                        aria-label="重试读取 Git 状态"
                    >
                        重试
                    </button>
                </div>
            ) : null}

            {/* 待提交文件按 HEAD 统计；仅剩待推送提交时只显示推送操作。 */}
            {status && diff && showChangesRow ? (
                <div
                    className={cn("flex min-w-0 items-center gap-2 pl-1.5 pr-0.5", mobile ? "min-h-11" : "min-h-8")}
                    title={hasChanges ? `${diff.base ? `对比 ${diff.base}` : "全部文件（还没有提交）"}：${diff.files_changed} 个文件，+${diff.insertions} −${diff.deletions}${diff.untracked_files > 0 ? `（含 ${diff.untracked_files} 个未跟踪文件）` : ""}` : undefined}
                    data-aipp-slot="chat-sidebar-agent-changes"
                >
                    {hasChanges && <div className="flex min-w-0 flex-col @3xs:flex-row @3xs:items-center @3xs:gap-2">
                        <span className="min-w-0 truncate text-xs text-muted-foreground">
                            {diff.files_changed} 个文件待提交
                        </span>
                        <LineCounts insertions={diff.insertions} deletions={diff.deletions} />
                    </div>}
                    <span className="flex-1" />
                    {hasChanges ? (
                        commitOpen ? null : (
                            <Button
                                type="button"
                                variant="outline"
                                size="sm"
                                className={smallActionClass}
                                onClick={() => setCommitOpen(true)}
                                aria-expanded={commitOpen}
                                data-aipp-slot="chat-sidebar-agent-commit"
                            >
                                <GitCommitHorizontal className="h-3.5 w-3.5" />
                                提交
                            </Button>
                        )
                    ) : canPush ? (
                        <Button
                            type="button"
                            variant="outline"
                            size="sm"
                            className={smallActionClass}
                            onClick={() => void handlePush()}
                            disabled={pushing || busy}
                            title={busy ? busyTitle : `推送到 ${status.upstream ?? "远程仓库"}`}
                            data-aipp-slot="chat-sidebar-agent-commit"
                        >
                            {pushing ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Upload className="h-3.5 w-3.5" />}
                            推送 {ahead} 个提交
                        </Button>
                    ) : null}
                </div>
            ) : null}

            {hasChanges && commitOpen ? (
                <div className="mt-1 space-y-2 rounded-md border bg-muted/30 p-2" data-aipp-slot="chat-sidebar-agent-commit-form">
                    <div className="flex min-w-0 items-center justify-end gap-2 text-xs text-muted-foreground">
                        {generating ? (
                            <span className="flex shrink-0 items-center gap-1.5">
                                <Loader2 className="h-3.5 w-3.5 animate-spin" />
                                正在生成提交信息…
                                <button type="button" className="underline-offset-2 hover:underline" onClick={handleCancelGenerate}>
                                    不等了
                                </button>
                            </span>
                        ) : (
                            <Button
                                type="button"
                                variant="ghost"
                                size="sm"
                                className="-mr-1 h-6 shrink-0 px-2 text-xs"
                                onClick={() => void handleGenerateMessage()}
                                disabled={Boolean(committing)}
                                title="使用小型辅助模型，根据当前工作区的待提交改动生成提交信息"
                            >
                                <Sparkles className="h-3.5 w-3.5" />生成提交信息
                            </Button>
                        )}
                    </div>
                    {changesError ? (
                        <div className="text-xs text-muted-foreground break-all">读取改动失败：{changesError}</div>
                    ) : changes === null ? (
                        <div className="flex items-center gap-2 text-xs text-muted-foreground">
                            <Loader2 className="h-3.5 w-3.5 animate-spin" />读取改动…
                        </div>
                    ) : (
                        <ul className="max-h-36 space-y-0.5 overflow-y-auto text-xs" aria-label="待提交的文件">
                            {changes.map((file) => {
                                const { name, dir } = splitPath(file.path);
                                return (
                                    <li key={file.path} className="flex min-w-0 items-center gap-1.5" title={file.original_path ? `${file.original_path} → ${file.path}` : file.path}>
                                        <span className="w-3 shrink-0 text-center font-mono text-muted-foreground">{STATUS_LETTER[file.status] ?? "M"}</span>
                                        <span className="shrink-0 truncate">{name}</span>
                                        <span className="min-w-0 flex-1 truncate text-muted-foreground">{dir}</span>
                                        {file.binary ? (
                                            <span className="shrink-0 text-muted-foreground">二进制</span>
                                        ) : (
                                            <LineCounts insertions={file.insertions} deletions={file.deletions} />
                                        )}
                                    </li>
                                );
                            })}
                        </ul>
                    )}
                    <Textarea
                        value={message}
                        onChange={(event) => setMessage(event.target.value)}
                        placeholder="提交信息"
                        aria-label="提交信息"
                        rows={3}
                        className="min-h-16 cursor-text select-text resize-none bg-background text-sm"
                        disabled={generating}
                    />
                    <div className="flex items-center justify-end gap-1.5">
                        <Button
                            type="button"
                            variant="ghost"
                            size="sm"
                            className="mr-auto h-7 px-2 text-xs text-muted-foreground"
                            onClick={() => {
                                handleCancelGenerate();
                                setCommitOpen(false);
                            }}
                            disabled={Boolean(committing)}
                        >
                            取消
                        </Button>
                        <Button
                            type="button"
                            variant="outline"
                            size="sm"
                            className="h-7 px-2.5 text-xs"
                            onClick={() => void handleCommit(false)}
                            disabled={!message.trim() || busy || generating || Boolean(committing)}
                        >
                            {committing === "commit" ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : null}提交
                        </Button>
                        {status?.has_remote ? (
                            <Button
                                type="button"
                                size="sm"
                                className="h-7 px-2.5 text-xs"
                                onClick={() => void handleCommit(true)}
                                disabled={!message.trim() || busy || generating || Boolean(committing)}
                            >
                                {committing === "push" ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : null}提交并推送
                            </Button>
                        ) : null}
                    </div>
                </div>
            ) : null}

            {showCompactAction ? (
                <button
                    type="button"
                    className={cn(
                        "aipp-icon-button mb-1 ml-auto flex items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-muted/60 hover:text-foreground disabled:cursor-not-allowed disabled:opacity-50",
                        mobile ? "h-11 w-11" : "h-7 w-7",
                    )}
                    onClick={() => void handleCompact()}
                    disabled={!compactSupported || busy || compactPending}
                    aria-label="压缩上下文"
                    title={
                        !compactSupported
                            ? "当前 Agent 暂不支持手动压缩"
                            : compactPending
                                ? "正在压缩上下文…"
                                : busy
                                    ? busyTitle
                                    : "压缩上下文"
                    }
                    data-aipp-slot="chat-sidebar-agent-compact"
                >
                    {compactPending ? <Loader2 className="h-4 w-4 animate-spin" /> : <FoldVertical className="h-4 w-4" />}
                </button>
            ) : null}
        </div>
    );

    return (
        <CollapsibleSection
            id="workspace"
            title="工作区"
            count={workspaceCount}
            isOpen={expanded}
            mobile={mobile}
            onOpenChange={handleExpandedChange}
        >
            {workspaceContent}

            {/* 新建工作树弹框 */}
            {createDialogTarget ? (
                <WorktreeCreateDialog
                    open={createDialogOpen}
                    onOpenChange={(open) => {
                        setCreateDialogOpen(open);
                        if (!open) setCreateDialogTarget(null);
                    }}
                    repoPath={createDialogTarget.repoPath}
                    repoName={createDialogTarget.repoName}
                    createdIn="conversation"
                    createdInId={conversationIdNum}
                    bindConversationId={createDialogTarget.forFork ? undefined : conversationIdNum}
                    bindSlotKey={createDialogTarget.forFork ? undefined : createDialogTarget.slotKey}
                    bindAsPrimary={createDialogTarget.asPrimary}
                    onCreated={(result) => {
                        if (createDialogTarget.forFork) {
                            setForkWorktrees((prev) => [
                                ...prev,
                                {
                                    path: result.worktree.path,
                                    branch: result.worktree.branch,
                                    detached: false,
                                    is_main: false,
                                    is_managed: true,
                                    worktree_id: result.worktree.id,
                                    exists: true,
                                    dirty_files: 0,
                                    ahead: 0,
                                    behind: 0,
                                    in_use_conversation_ids: [],
                                },
                            ]);
                            setSelectedForkWorktreePath(result.worktree.path);
                        } else {
                            void loadWorkspacesInfo();
                            void refreshStatus();
                        }
                    }}
                />
            ) : null}

            {/* 在工作树中开启新对话（Fork）弹框 */}
            <Dialog open={forkDialogOpen} onOpenChange={setForkDialogOpen}>
                <CompactDialogContent className="sm:max-w-[460px]">
                    <CompactDialogHeader
                        title="在工作树中开新对话"
                        description="原对话保持不变，新对话将在所选工作树目录中启动"
                    />
                    <CompactDialogBody className="space-y-3">
                        <div className="space-y-1.5">
                            <div className="flex items-center justify-between">
                                <span className="text-xs font-medium">选择目标工作树</span>
                                {activeWorkspace?.repo_root ? (
                                    <Button
                                        type="button"
                                        variant="ghost"
                                        size="sm"
                                        className="h-6 px-2 text-xs text-primary"
                                        onClick={() => {
                                            setCreateDialogTarget({
                                                repoPath: activeWorkspace.repo_root!,
                                                repoName: activeWorkspace.repo_name,
                                                slotKey: activeWorkspace.slot_key,
                                                asPrimary: true,
                                                forFork: true,
                                            });
                                            setCreateDialogOpen(true);
                                        }}
                                    >
                                        <Plus className="h-3 w-3 mr-1" />新建工作树…
                                    </Button>
                                ) : null}
                            </div>
                            {loadingForkWorktrees ? (
                                <div className="flex items-center gap-2 py-4 text-xs text-muted-foreground">
                                    <Loader2 className="h-3.5 w-3.5 animate-spin" />
                                    正在读取工作树列表…
                                </div>
                            ) : forkWorktrees.length === 0 ? (
                                <p className="text-xs text-muted-foreground py-2">暂无可用工作树，请先新建一个。</p>
                            ) : (
                                <div className="max-h-44 space-y-1 overflow-y-auto rounded-md border p-1.5">
                                    {forkWorktrees.map((wt) => (
                                        <label
                                            key={wt.path}
                                            className={cn(
                                                "flex items-start gap-2 rounded px-2 py-1.5 text-xs cursor-pointer hover:bg-muted/60",
                                                selectedForkWorktreePath === wt.path && "bg-muted",
                                            )}
                                        >
                                            <input
                                                type="radio"
                                                name="fork-worktree"
                                                className="mt-0.5"
                                                checked={selectedForkWorktreePath === wt.path}
                                                onChange={() => setSelectedForkWorktreePath(wt.path)}
                                            />
                                            <span className="min-w-0 flex-1">
                                                <span className="flex items-center gap-1.5 font-medium">
                                                    <span className="truncate">{wt.branch || (wt.is_main ? "主仓库" : "分离 HEAD")}</span>
                                                    {wt.is_main ? (
                                                        <Badge variant="outline" className="h-4 px-1 text-[10px]">主</Badge>
                                                    ) : null}
                                                </span>
                                                <span className="block truncate font-mono text-[10px] text-muted-foreground">
                                                    {wt.path}
                                                </span>
                                            </span>
                                        </label>
                                    ))}
                                </div>
                            )}
                        </div>

                        <div className="space-y-1.5">
                            <span className="text-xs font-medium">新对话上下文</span>
                            <div className="grid grid-cols-2 gap-2">
                                <button
                                    type="button"
                                    className={cn(
                                        "rounded-md border px-2.5 py-2 text-left text-xs transition-colors",
                                        forkIncludeSummary ? "border-primary bg-primary/5" : "hover:bg-muted/50",
                                    )}
                                    onClick={() => setForkIncludeSummary(true)}
                                >
                                    <div className="font-medium">带入当前对话摘要</div>
                                    <div className="text-[11px] text-muted-foreground mt-0.5">保留近期讨论背景</div>
                                </button>
                                <button
                                    type="button"
                                    className={cn(
                                        "rounded-md border px-2.5 py-2 text-left text-xs transition-colors",
                                        !forkIncludeSummary ? "border-primary bg-primary/5" : "hover:bg-muted/50",
                                    )}
                                    onClick={() => setForkIncludeSummary(false)}
                                >
                                    <div className="font-medium">空白开始</div>
                                    <div className="text-[11px] text-muted-foreground mt-0.5">仅复用助手与新工作树</div>
                                </button>
                            </div>
                        </div>
                    </CompactDialogBody>
                    <CompactDialogFooter>
                        <Button type="button" variant="outline" size="sm" onClick={() => setForkDialogOpen(false)} disabled={forking}>
                            取消
                        </Button>
                        <Button
                            type="button"
                            size="sm"
                            onClick={() => void handleConfirmFork()}
                            disabled={!selectedForkWorktreePath || forking}
                        >
                            {forking ? <Loader2 className="h-3.5 w-3.5 mr-1 animate-spin" /> : null}
                            开启新对话
                        </Button>
                    </CompactDialogFooter>
                </CompactDialogContent>
            </Dialog>
        </CollapsibleSection>
    );
};

export default React.memo(AgentWorkspacePanel);
