import React, { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import {
    AlertTriangle,
    ChevronDown,
    ChevronRight,
    FolderGit2,
    GitBranch,
    GripVertical,
    Loader2,
    MoreHorizontal,
    Plus,
    RefreshCw,
    RotateCcw,
    Trash2,
    UserPlus,
    X,
} from "lucide-react";
import { cn } from "@/utils/utils";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { Checkbox } from "@/components/ui/checkbox";
import {
    Dialog,
    CompactDialogContent,
    CompactDialogHeader,
    CompactDialogBody,
    CompactDialogFooter,
} from "@/components/ui/dialog";
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { WorktreeCreateDialog } from "@/components/workspace/WorktreeCreateDialog";
import ConfirmDialog from "@/components/ConfirmDialog";
import type {
    GroupMemberChip,
    GroupRepoSection,
    GroupWorkspaceMemberSummary,
    GroupWorkspaceOverview,
    GroupWorktreeCard,
} from "@/data/AgentWorkspace";

interface ButlerGroupWorkspaceTabProps {
    groupId: number;
}

interface DragPayload {
    memberId: number;
    assistantId: number;
    memberName: string;
    sourceRepoRoot: string;
    sourceCardPath: string;
    sourceSlotKey: string;
    isPrimary: boolean;
    multiWorkspace: boolean;
    isAgent: boolean;
    isClaudeCode: boolean;
    isRunning: boolean;
}

interface DropConfirmState {
    drag: DragPayload;
    targetRepoRoot: string;
    targetRepoName: string;
    targetPath: string;
    targetBranch: string | null;
    targetWorktreeId: number | null;
    isCrossRepo: boolean;
    mode: "replace_slot" | "add_additional";
    trustForConversation: boolean;
}

interface DeleteConfirmState {
    card: GroupWorktreeCard;
    title: string;
    description: string;
    force: boolean;
}

const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));

const normalizePathKey = (p: string) => p.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();

export const ButlerGroupWorkspaceTab: React.FC<ButlerGroupWorkspaceTabProps> = ({ groupId }) => {
    const [overview, setOverview] = useState<GroupWorkspaceOverview | null>(null);
    const [loading, setLoading] = useState(true);
    const [error, setError] = useState<string | null>(null);
    const [expandedUnmanaged, setExpandedUnmanaged] = useState<Record<string, boolean>>({});
    const [dragOverCardKey, setDragOverCardKey] = useState<string | null>(null);
    const [dragOverNewRepo, setDragOverNewRepo] = useState<string | null>(null);
    const [activeDrag, setActiveDrag] = useState<DragPayload | null>(null);

    // Drop confirmation modal
    const [dropConfirm, setDropConfirm] = useState<DropConfirmState | null>(null);
    const [assigning, setAssigning] = useState(false);

    // Delete worktree confirmation modal
    const [deleteConfirm, setDeleteConfirm] = useState<DeleteConfirmState | null>(null);
    const [deleting, setDeleting] = useState(false);

    // Create worktree modal
    const [createTarget, setCreateTarget] = useState<{
        repoPath: string;
        repoName: string;
        preselectedMemberIds?: number[];
    } | null>(null);

    // Quick-add member popover per card
    const [addPopoverKey, setAddPopoverKey] = useState<string | null>(null);

    const loadOverview = useCallback(async () => {
        setLoading(true);
        setError(null);
        try {
            const data = await invoke<GroupWorkspaceOverview>("get_group_workspace_overview", { groupId });
            setOverview(data);
        } catch (err) {
            setError(errorText(err));
        } finally {
            setLoading(false);
        }
    }, [groupId]);

    useEffect(() => {
        void loadOverview();
    }, [loadOverview]);

    const unconfiguredMembers = useMemo(() => {
        if (!overview) return [];
        const assignedIds = new Set<number>();
        for (const repo of overview.repos) {
            for (const card of [...repo.cards, ...repo.unmanaged_worktrees]) {
                for (const chip of card.members) {
                    assignedIds.add(chip.member_id);
                }
            }
        }
        return overview.members.filter((m) => !assignedIds.has(m.member_id));
    }, [overview]);

    const findMemberSummary = useCallback(
        (memberId: number): GroupWorkspaceMemberSummary | undefined =>
            overview?.members.find((m) => m.member_id === memberId),
        [overview],
    );

    const openDropConfirmation = useCallback(
        (
            drag: DragPayload,
            targetRepo: GroupRepoSection,
            targetPath: string,
            targetBranch: string | null,
            targetWorktreeId: number | null,
        ) => {
            if (normalizePathKey(drag.sourceCardPath) === normalizePathKey(targetPath)) {
                return;
            }
            const isCrossRepo =
                Boolean(drag.sourceRepoRoot) &&
                normalizePathKey(drag.sourceRepoRoot) !== normalizePathKey(targetRepo.repo_root);
            const defaultMode: "replace_slot" | "add_additional" =
                isCrossRepo && drag.multiWorkspace ? "add_additional" : "replace_slot";
            setDropConfirm({
                drag,
                targetRepoRoot: targetRepo.repo_root,
                targetRepoName: targetRepo.repo_name,
                targetPath,
                targetBranch,
                targetWorktreeId,
                isCrossRepo,
                mode: defaultMode,
                trustForConversation: true,
            });
        },
        [],
    );

    const executeAssign = useCallback(async () => {
        if (!dropConfirm) return;
        setAssigning(true);
        try {
            const updated = await invoke<GroupWorkspaceOverview>("assign_group_member_workspace", {
                groupId,
                memberId: dropConfirm.drag.memberId,
                mode: dropConfirm.mode,
                targetPath: dropConfirm.targetPath,
                worktreeId: dropConfirm.targetWorktreeId,
                sourceSlotKey: dropConfirm.drag.sourceSlotKey || null,
                trustForConversation: dropConfirm.trustForConversation,
            });
            setOverview(updated);
            if (dropConfirm.drag.isRunning) {
                toast.success(`已为 ${dropConfirm.drag.memberName} 安排工作区，将在下一轮生效`);
            } else {
                toast.success(`已更新 ${dropConfirm.drag.memberName} 的工作区`);
            }
            setDropConfirm(null);
        } catch (err) {
            toast.error("分配工作区失败", { description: errorText(err) });
        } finally {
            setAssigning(false);
        }
    }, [dropConfirm, groupId]);

    const handleRemoveMemberAdditionalSlot = useCallback(
        async (chip: GroupMemberChip) => {
            try {
                const updated = await invoke<GroupWorkspaceOverview>("assign_group_member_workspace", {
                    groupId,
                    memberId: chip.member_id,
                    mode: "remove_slot",
                    targetPath: "",
                    worktreeId: null,
                    sourceSlotKey: chip.slot_key,
                    trustForConversation: true,
                });
                setOverview(updated);
                toast.success(`已移出 ${chip.name} 的附加工作区`);
            } catch (err) {
                toast.error("移出失败", { description: errorText(err) });
            }
        },
        [groupId],
    );

    const handleResetMemberSlot = useCallback(
        async (chip: GroupMemberChip) => {
            try {
                const updated = await invoke<GroupWorkspaceOverview>("assign_group_member_workspace", {
                    groupId,
                    memberId: chip.member_id,
                    mode: "reset_slot",
                    targetPath: "",
                    worktreeId: null,
                    sourceSlotKey: chip.slot_key,
                    trustForConversation: true,
                });
                setOverview(updated);
                toast.success(`已将 ${chip.name} 恢复为默认目录`);
            } catch (err) {
                toast.error("恢复默认目录失败", { description: errorText(err) });
            }
        },
        [groupId],
    );

    const handleQuickAddMemberToCard = useCallback(
        (member: GroupWorkspaceMemberSummary, repo: GroupRepoSection, card: GroupWorktreeCard) => {
            setAddPopoverKey(null);
            const hasExisting = member.workspace_paths.length > 0;
            const drag: DragPayload = {
                memberId: member.member_id,
                assistantId: member.assistant_id,
                memberName: member.name,
                sourceRepoRoot: "",
                sourceCardPath: "",
                sourceSlotKey: repo.repo_root,
                isPrimary: !hasExisting,
                multiWorkspace: member.multi_workspace,
                isAgent: member.is_agent,
                isClaudeCode: member.driver_id === "claude_sdk",
                isRunning: member.is_running,
            };
            const defaultMode: "replace_slot" | "add_additional" =
                member.multi_workspace && hasExisting ? "add_additional" : "replace_slot";
            setDropConfirm({
                drag,
                targetRepoRoot: repo.repo_root,
                targetRepoName: repo.repo_name,
                targetPath: card.path,
                targetBranch: card.branch,
                targetWorktreeId: card.worktree_id ?? null,
                isCrossRepo: hasExisting,
                mode: defaultMode,
                trustForConversation: true,
            });
        },
        [],
    );

    const requestDeleteWorktree = useCallback((card: GroupWorktreeCard) => {
        const warnings: string[] = [];
        if (card.dirty_files > 0) {
            warnings.push(`有 ${card.dirty_files} 个未提交改动`);
        }
        if (card.members.length > 0) {
            warnings.push(`${card.members.length} 位成员正使用该工作树（移除后将自动回到原仓库目录）`);
        }
        setDeleteConfirm({
            card,
            title: `移除工作树「${card.branch || card.path}」？`,
            description:
                warnings.length > 0
                    ? `${warnings.join("；")}。分支本身会被保留，仅删除工作树目录。`
                    : "分支本身会被保留，仅删除工作树目录并解除本群绑定。",
            force: card.dirty_files > 0,
        });
    }, []);

    const confirmDeleteWorktree = useCallback(async () => {
        if (!deleteConfirm) return;
        setDeleting(true);
        try {
            await invoke("remove_git_worktree", {
                worktreeId: deleteConfirm.card.worktree_id ?? null,
                path: deleteConfirm.card.path,
                force: deleteConfirm.force,
            });
            toast.success("已移除工作树");
            setDeleteConfirm(null);
            await loadOverview();
        } catch (err) {
            toast.error("移除工作树失败", { description: errorText(err) });
        } finally {
            setDeleting(false);
        }
    }, [deleteConfirm, loadOverview]);

    const handleCreateDrop = useCallback((repo: GroupRepoSection, event: React.DragEvent) => {
        event.preventDefault();
        setDragOverNewRepo(null);
        const raw = event.dataTransfer.getData("application/x-aipp-member-slot");
        if (!raw) return;
        try {
            const payload = JSON.parse(raw) as DragPayload;
            setCreateTarget({
                repoPath: repo.repo_root,
                repoName: repo.repo_name,
                preselectedMemberIds: [payload.memberId],
            });
        } catch {
            // ignore malformed drag payload
        }
    }, []);

    if (loading) {
        return (
            <div className="flex items-center justify-center gap-2 py-12 text-xs text-muted-foreground">
                <Loader2 className="h-4 w-4 animate-spin" />
                正在扫描群成员工作区与 Git 工作树…
            </div>
        );
    }

    if (error) {
        return (
            <div className="rounded-lg border border-destructive/30 bg-destructive/5 p-4 text-xs space-y-2">
                <div className="flex items-center gap-2 font-medium text-destructive">
                    <AlertTriangle className="h-4 w-4 shrink-0" />
                    加载群工作区失败
                </div>
                <p className="text-muted-foreground break-all">{error}</p>
                <Button type="button" size="sm" variant="outline" onClick={() => void loadOverview()}>
                    <RefreshCw className="h-3.5 w-3.5 mr-1" />重试
                </Button>
            </div>
        );
    }

    if (!overview || (overview.repos.length === 0 && unconfiguredMembers.length === 0)) {
        return (
            <div className="py-10 text-center text-xs text-muted-foreground space-y-2">
                <FolderGit2 className="h-7 w-7 mx-auto opacity-50" />
                <p>本群成员暂未配置 Git 仓库工作区。</p>
                <p>请先在助手设置中为成员配置工作目录。</p>
            </div>
        );
    }

    return (
        <div className="space-y-4">
            <div className="flex items-center justify-between gap-2">
                <p className="text-xs text-muted-foreground">
                    拖动成员卡片可在本群切换工作树或加入附加工作区；仅作用于当前群，不影响其他群与私聊。
                </p>
                <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    className="h-7 shrink-0 px-2 text-xs"
                    onClick={() => void loadOverview()}
                >
                    <RefreshCw className="h-3.5 w-3.5 mr-1" />刷新
                </Button>
            </div>

            {overview.repos.length === 0 ? (
                <div className="rounded-lg border border-dashed p-4 text-center text-xs text-muted-foreground">
                    当前群成员的工作目录均不是 Git 仓库，无法创建工作树。
                </div>
            ) : null}

            {overview.repos.map((repo) => {
                const showUnmanaged = Boolean(expandedUnmanaged[repo.repo_root]);
                const allCards: GroupWorktreeCard[] = [
                    ...repo.cards,
                    ...(showUnmanaged ? repo.unmanaged_worktrees : []),
                ];

                return (
                    <section key={repo.repo_root} className="rounded-lg border bg-card/50 p-3 space-y-2.5">
                        <div className="flex items-center justify-between gap-2">
                            <div className="min-w-0">
                                <div className="flex items-center gap-1.5 text-sm font-medium">
                                    <FolderGit2 className="h-4 w-4 shrink-0 text-muted-foreground" />
                                    <span className="truncate">{repo.repo_name}</span>
                                    <Badge variant="outline" className="h-4 px-1.5 text-[10px]">
                                        {repo.cards.length + repo.unmanaged_worktrees.length} 个目录
                                    </Badge>
                                </div>
                                <div className="truncate font-mono text-[11px] text-muted-foreground">
                                    {repo.repo_root}
                                </div>
                            </div>
                            {repo.is_git_repo ? (
                                <Button
                                    type="button"
                                    size="sm"
                                    variant="outline"
                                    className="h-7 shrink-0 px-2.5 text-xs"
                                    onClick={() =>
                                        setCreateTarget({
                                            repoPath: repo.repo_root,
                                            repoName: repo.repo_name,
                                        })
                                    }
                                >
                                    <Plus className="h-3.5 w-3.5 mr-1" />新建工作树
                                </Button>
                            ) : null}
                        </div>

                        <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                            {allCards.map((card) => {
                                const cardKey = `${repo.repo_root}::${card.path}`;
                                const isDragOver = dragOverCardKey === cardKey;
                                const cardMemberIds = new Set(card.members.map((m) => m.member_id));
                                const attachableMembers = overview.members.filter(
                                    (m) => !cardMemberIds.has(m.member_id),
                                );

                                return (
                                    <div
                                        key={cardKey}
                                        data-testid="group-worktree-card"
                                        onDragOver={(e) => {
                                            e.preventDefault();
                                            if (dragOverCardKey !== cardKey) setDragOverCardKey(cardKey);
                                        }}
                                        onDragLeave={() => {
                                            if (dragOverCardKey === cardKey) setDragOverCardKey(null);
                                        }}
                                        onDrop={(e) => {
                                            e.preventDefault();
                                            setDragOverCardKey(null);
                                            const raw = e.dataTransfer.getData("application/x-aipp-member-slot");
                                            if (!raw) return;
                                            try {
                                                const payload = JSON.parse(raw) as DragPayload;
                                                openDropConfirmation(
                                                    payload,
                                                    repo,
                                                    card.path,
                                                    card.branch,
                                                    card.worktree_id ?? null,
                                                );
                                            } catch {
                                                // ignore malformed drag payload
                                            }
                                        }}
                                        className={cn(
                                            "rounded-md border bg-background p-2.5 space-y-2 transition-colors",
                                            isDragOver && "border-primary bg-primary/5 ring-1 ring-primary/40",
                                        )}
                                    >
                                        <div className="flex items-start justify-between gap-1.5">
                                            <div className="min-w-0 flex-1">
                                                <div className="flex items-center gap-1.5 flex-wrap">
                                                    <GitBranch className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
                                                    <span className="truncate text-xs font-medium">
                                                        {card.branch || (card.is_main ? "主仓库" : "分离 HEAD")}
                                                    </span>
                                                    {card.is_main ? (
                                                        <Badge variant="outline" className="h-4 px-1 text-[10px]">
                                                            原仓库
                                                        </Badge>
                                                    ) : card.is_managed ? (
                                                        <Badge variant="secondary" className="h-4 px-1 text-[10px]">
                                                            工作树
                                                        </Badge>
                                                    ) : (
                                                        <Badge variant="outline" className="h-4 px-1 text-[10px] text-muted-foreground">
                                                            外部
                                                        </Badge>
                                                    )}
                                                </div>
                                                <div
                                                    className="truncate font-mono text-[10px] text-muted-foreground mt-0.5"
                                                    title={card.path}
                                                >
                                                    {card.path}
                                                </div>
                                            </div>
                                            <div className="flex items-center gap-0.5 shrink-0">
                                                <Popover
                                                    open={addPopoverKey === cardKey}
                                                    onOpenChange={(open) => setAddPopoverKey(open ? cardKey : null)}
                                                >
                                                    <PopoverTrigger asChild>
                                                        <Button
                                                            type="button"
                                                            variant="ghost"
                                                            size="icon"
                                                            className="h-6 w-6 text-muted-foreground"
                                                            title="将成员加入此目录"
                                                            disabled={attachableMembers.length === 0}
                                                        >
                                                            <UserPlus className="h-3.5 w-3.5" />
                                                        </Button>
                                                    </PopoverTrigger>
                                                    <PopoverContent align="end" className="w-52 p-1.5 space-y-0.5">
                                                        <div className="px-2 py-1 text-[11px] font-medium text-muted-foreground">
                                                            加入成员到此目录
                                                        </div>
                                                        {attachableMembers.map((m) => (
                                                            <button
                                                                key={m.member_id}
                                                                type="button"
                                                                className="flex w-full items-center justify-between rounded px-2 py-1.5 text-left text-xs hover:bg-muted"
                                                                onClick={() => handleQuickAddMemberToCard(m, repo, card)}
                                                            >
                                                                <span className="truncate">{m.name}</span>
                                                                {m.multi_workspace ? (
                                                                    <span className="text-[10px] text-muted-foreground">多工作区</span>
                                                                ) : null}
                                                            </button>
                                                        ))}
                                                    </PopoverContent>
                                                </Popover>

                                                {!card.is_main ? (
                                                    <DropdownMenu>
                                                        <DropdownMenuTrigger asChild>
                                                            <Button
                                                                type="button"
                                                                variant="ghost"
                                                                size="icon"
                                                                className="h-6 w-6 text-muted-foreground"
                                                                title="工作树操作"
                                                            >
                                                                <MoreHorizontal className="h-3.5 w-3.5" />
                                                            </Button>
                                                        </DropdownMenuTrigger>
                                                        <DropdownMenuContent align="end">
                                                            <DropdownMenuItem
                                                                className="text-destructive focus:text-destructive"
                                                                onClick={() => requestDeleteWorktree(card)}
                                                            >
                                                                <Trash2 className="h-3.5 w-3.5 mr-1.5" />
                                                                移除工作树…
                                                            </DropdownMenuItem>
                                                        </DropdownMenuContent>
                                                    </DropdownMenu>
                                                ) : null}
                                            </div>
                                        </div>

                                        {(card.dirty_files > 0 || card.ahead > 0 || card.behind > 0 || !card.exists) ? (
                                            <div className="flex flex-wrap items-center gap-1.5 text-[10px] text-muted-foreground">
                                                {!card.exists ? (
                                                    <span className="text-destructive flex items-center gap-0.5">
                                                        <AlertTriangle className="h-3 w-3" />目录缺失
                                                    </span>
                                                ) : null}
                                                {card.dirty_files > 0 ? (
                                                    <span className="text-amber-600 dark:text-amber-400">
                                                        {card.dirty_files} 项未提交
                                                    </span>
                                                ) : null}
                                                {card.ahead > 0 ? <span>↑{card.ahead}</span> : null}
                                                {card.behind > 0 ? <span>↓{card.behind}</span> : null}
                                            </div>
                                        ) : null}

                                        <div className="flex flex-wrap gap-1.5 min-h-6">
                                            {card.members.length === 0 ? (
                                                <span className="text-[11px] text-muted-foreground/70">
                                                    暂无成员（可拖入成员）
                                                </span>
                                            ) : (
                                                card.members.map((chip) => {
                                                    const summary = findMemberSummary(chip.member_id);
                                                    const dragPayload: DragPayload = {
                                                        memberId: chip.member_id,
                                                        assistantId: chip.assistant_id,
                                                        memberName: chip.name,
                                                        sourceRepoRoot: repo.repo_root,
                                                        sourceCardPath: card.path,
                                                        sourceSlotKey: chip.slot_key,
                                                        isPrimary: chip.is_primary,
                                                        multiWorkspace: chip.multi_workspace,
                                                        isAgent: chip.is_agent,
                                                        isClaudeCode: chip.driver_id === "claude_sdk",
                                                        isRunning: chip.is_running,
                                                    };

                                                    return (
                                                        <div
                                                            key={`${chip.member_id}:${chip.slot_key}`}
                                                            draggable
                                                            onDragStart={(e) => {
                                                                setActiveDrag(dragPayload);
                                                                e.dataTransfer.setData(
                                                                    "application/x-aipp-member-slot",
                                                                    JSON.stringify(dragPayload),
                                                                );
                                                                e.dataTransfer.effectAllowed = "move";
                                                            }}
                                                            onDragEnd={() => {
                                                                setActiveDrag(null);
                                                                setDragOverCardKey(null);
                                                                setDragOverNewRepo(null);
                                                            }}
                                                            className="inline-flex items-center gap-1 rounded-full border bg-muted/60 pl-1.5 pr-1 py-0.5 text-xs cursor-grab active:cursor-grabbing hover:bg-muted"
                                                            title={`拖动 ${chip.name} 到其他工作树卡片${summary ? `（共 ${summary.workspace_paths.length} 个工作区）` : ""}`}
                                                        >
                                                            <GripVertical className="h-3 w-3 text-muted-foreground/70 shrink-0" />
                                                            {chip.is_running ? (
                                                                <span
                                                                    className="h-1.5 w-1.5 rounded-full bg-emerald-500 animate-pulse shrink-0"
                                                                    title="正在回复中，切换后下一轮生效"
                                                                />
                                                            ) : null}
                                                            <span className="max-w-28 truncate">{chip.name}</span>
                                                            {chip.total_workspaces > 1 ? (
                                                                <span className="rounded bg-background px-1 text-[10px] text-muted-foreground">
                                                                    {chip.is_primary ? "主" : "附"}
                                                                </span>
                                                            ) : null}
                                                            {chip.pending_next_turn ? (
                                                                <span className="rounded bg-amber-500/15 px-1 text-[10px] text-amber-700 dark:text-amber-300">
                                                                    下一轮
                                                                </span>
                                                            ) : null}
                                                            <DropdownMenu>
                                                                <DropdownMenuTrigger asChild>
                                                                    <button
                                                                        type="button"
                                                                        className="rounded-full p-0.5 text-muted-foreground hover:bg-background hover:text-foreground"
                                                                        title="操作"
                                                                        onClick={(e) => e.stopPropagation()}
                                                                    >
                                                                        <MoreHorizontal className="h-3 w-3" />
                                                                    </button>
                                                                </DropdownMenuTrigger>
                                                                <DropdownMenuContent align="end" className="w-48">
                                                                    {repo.cards
                                                                        .filter((other) => other.path !== card.path)
                                                                        .map((other) => (
                                                                            <DropdownMenuItem
                                                                                key={other.path}
                                                                                onClick={() =>
                                                                                    openDropConfirmation(
                                                                                        dragPayload,
                                                                                        repo,
                                                                                        other.path,
                                                                                        other.branch,
                                                                                        other.worktree_id ?? null,
                                                                                    )
                                                                                }
                                                                            >
                                                                                移到 {other.branch || (other.is_main ? "原仓库" : other.path)}
                                                                            </DropdownMenuItem>
                                                                        ))}
                                                                    {!card.is_main ? (
                                                                        <>
                                                                            <DropdownMenuSeparator />
                                                                            <DropdownMenuItem
                                                                                onClick={() => void handleResetMemberSlot(chip)}
                                                                            >
                                                                                <RotateCcw className="h-3.5 w-3.5 mr-1.5" />
                                                                                恢复默认目录
                                                                            </DropdownMenuItem>
                                                                        </>
                                                                    ) : null}
                                                                    {!chip.is_primary ? (
                                                                        <>
                                                                            <DropdownMenuSeparator />
                                                                            <DropdownMenuItem
                                                                                className="text-destructive focus:text-destructive"
                                                                                onClick={() => void handleRemoveMemberAdditionalSlot(chip)}
                                                                            >
                                                                                <X className="h-3.5 w-3.5 mr-1.5" />
                                                                                移出此附加工作区
                                                                            </DropdownMenuItem>
                                                                        </>
                                                                    ) : null}
                                                                </DropdownMenuContent>
                                                            </DropdownMenu>
                                                        </div>
                                                    );
                                                })
                                            )}
                                        </div>
                                    </div>
                                );
                            })}

                            {/* 拖到此处直接新建工作树 */}
                            {repo.is_git_repo ? (
                                <button
                                    type="button"
                                    onDragOver={(e) => {
                                        e.preventDefault();
                                        if (dragOverNewRepo !== repo.repo_root) setDragOverNewRepo(repo.repo_root);
                                    }}
                                    onDragLeave={() => {
                                        if (dragOverNewRepo === repo.repo_root) setDragOverNewRepo(null);
                                    }}
                                    onDrop={(e) => handleCreateDrop(repo, e)}
                                    onClick={() =>
                                        setCreateTarget({
                                            repoPath: repo.repo_root,
                                            repoName: repo.repo_name,
                                        })
                                    }
                                    className={cn(
                                        "flex flex-col items-center justify-center gap-1 rounded-md border border-dashed p-3 text-xs text-muted-foreground transition-colors hover:border-primary/50 hover:text-foreground",
                                        dragOverNewRepo === repo.repo_root && "border-primary bg-primary/5 text-primary",
                                    )}
                                >
                                    <Plus className="h-4 w-4" />
                                    <span>{activeDrag ? "松开以新建工作树并移入" : "新建工作树"}</span>
                                </button>
                            ) : null}
                        </div>

                        {repo.unmanaged_worktrees.length > 0 ? (
                            <button
                                type="button"
                                className="flex items-center gap-1 text-xs text-muted-foreground hover:text-foreground"
                                onClick={() =>
                                    setExpandedUnmanaged((prev) => ({
                                        ...prev,
                                        [repo.repo_root]: !prev[repo.repo_root],
                                    }))
                                }
                            >
                                {showUnmanaged ? (
                                    <ChevronDown className="h-3.5 w-3.5" />
                                ) : (
                                    <ChevronRight className="h-3.5 w-3.5" />
                                )}
                                仓库里还有 {repo.unmanaged_worktrees.length} 个非 AIPP 创建的工作树 ·{" "}
                                {showUnmanaged ? "收起" : "显示"}
                            </button>
                        ) : null}
                    </section>
                );
            })}

            {unconfiguredMembers.length > 0 ? (
                <section className="rounded-lg border border-dashed p-3 space-y-1.5">
                    <div className="text-xs font-medium text-muted-foreground">未配置 Git 仓库的成员</div>
                    <div className="flex flex-wrap gap-1.5">
                        {unconfiguredMembers.map((m) => (
                            <Badge key={m.member_id} variant="outline" className="text-xs font-normal">
                                {m.name}
                            </Badge>
                        ))}
                    </div>
                </section>
            ) : null}

            {/* 新建工作树弹框 */}
            {createTarget ? (
                <WorktreeCreateDialog
                    open={Boolean(createTarget)}
                    onOpenChange={(open) => {
                        if (!open) setCreateTarget(null);
                    }}
                    repoPath={createTarget.repoPath}
                    repoName={createTarget.repoName}
                    createdIn="group"
                    createdInId={groupId}
                    groupMembers={overview.members}
                    preselectedMemberIds={createTarget.preselectedMemberIds}
                    onCreated={() => {
                        void loadOverview();
                    }}
                />
            ) : null}

            {/* 移除工作树确认弹框 */}
            <ConfirmDialog
                isOpen={Boolean(deleteConfirm)}
                title={deleteConfirm?.title ?? ""}
                confirmText={deleteConfirm?.description ?? ""}
                confirmLabel={deleteConfirm?.force ? "强制移除" : "移除工作树"}
                busy={deleting}
                onConfirm={() => void confirmDeleteWorktree()}
                onCancel={() => {
                    if (!deleting) setDeleteConfirm(null);
                }}
            />

            {/* 拖拽/分配工作区确认弹框 */}
            <Dialog open={Boolean(dropConfirm)} onOpenChange={(open) => { if (!open && !assigning) setDropConfirm(null); }}>
                <CompactDialogContent className="sm:max-w-[460px]">
                    <CompactDialogHeader
                        title="确认调整成员工作区"
                        description="仅对当前群聊生效，不影响其他群聊、私聊或助手默认配置"
                    />
                    {dropConfirm ? (
                        <CompactDialogBody className="space-y-3 text-xs">
                            <div className="rounded-md border bg-muted/30 p-2.5 space-y-1">
                                <div>
                                    <span className="text-muted-foreground">成员：</span>
                                    <span className="font-medium">{dropConfirm.drag.memberName}</span>
                                </div>
                                {dropConfirm.drag.sourceCardPath ? (
                                    <div className="truncate font-mono text-[11px]">
                                        <span className="text-muted-foreground font-sans">当前：</span>
                                        {dropConfirm.drag.sourceCardPath}
                                    </div>
                                ) : null}
                                <div className="truncate font-mono text-[11px]">
                                    <span className="text-muted-foreground font-sans">目标：</span>
                                    {dropConfirm.targetPath}
                                    {dropConfirm.targetBranch ? ` (${dropConfirm.targetBranch})` : ""}
                                </div>
                            </div>

                            {dropConfirm.isCrossRepo ? (
                                <div className="space-y-1.5">
                                    <div className="font-medium">操作方式</div>
                                    {dropConfirm.drag.multiWorkspace ? (
                                        <div className="space-y-1.5">
                                            <label className="flex items-start gap-2 rounded-md border p-2 cursor-pointer hover:bg-muted/40">
                                                <input
                                                    type="radio"
                                                    name="drop-mode"
                                                    className="mt-0.5"
                                                    checked={dropConfirm.mode === "add_additional"}
                                                    onChange={() =>
                                                        setDropConfirm({ ...dropConfirm, mode: "add_additional" })
                                                    }
                                                />
                                                <span>
                                                    <span className="font-medium block">作为附加工作区加入（推荐）</span>
                                                    <span className="text-muted-foreground">
                                                        保留原有工作区，新增此仓库作为附加目录
                                                    </span>
                                                </span>
                                            </label>
                                            <label className="flex items-start gap-2 rounded-md border p-2 cursor-pointer hover:bg-muted/40">
                                                <input
                                                    type="radio"
                                                    name="drop-mode"
                                                    className="mt-0.5"
                                                    checked={dropConfirm.mode === "replace_slot"}
                                                    onChange={() =>
                                                        setDropConfirm({ ...dropConfirm, mode: "replace_slot" })
                                                    }
                                                />
                                                <span>
                                                    <span className="font-medium block">替换当前工作区槽位</span>
                                                    <span className="text-muted-foreground">
                                                        用目标目录替换该成员原来的工作区槽位
                                                    </span>
                                                </span>
                                            </label>
                                        </div>
                                    ) : (
                                        <div className="rounded-md border border-amber-500/30 bg-amber-500/5 p-2 text-amber-700 dark:text-amber-300">
                                            该成员当前驱动仅支持单工作区，确认后将替换其主工作目录。
                                        </div>
                                    )}
                                </div>
                            ) : null}

                            {dropConfirm.drag.isRunning ? (
                                <div className="rounded-md border border-amber-500/30 bg-amber-500/5 p-2 text-amber-700 dark:text-amber-300">
                                    该成员正在回复当前轮次，不会中途打断；调整会在下一轮回复时生效。
                                </div>
                            ) : null}

                            {dropConfirm.drag.isClaudeCode &&
                            dropConfirm.mode === "replace_slot" &&
                            dropConfirm.drag.isPrimary ? (
                                <div className="rounded-md border bg-muted/40 p-2 text-muted-foreground">
                                    Claude Code 更换主工作目录后将启用新的原生会话上下文（本群可见消息记录保持不变）。
                                </div>
                            ) : null}

                            {!dropConfirm.drag.isAgent ? (
                                <label className="flex items-center gap-2 cursor-pointer">
                                    <Checkbox
                                        checked={dropConfirm.trustForConversation}
                                        onCheckedChange={(checked) =>
                                            setDropConfirm({ ...dropConfirm, trustForConversation: checked === true })
                                        }
                                    />
                                    <span>本群会话信任该工作树目录（允许文件与命令工具免额外审批访问）</span>
                                </label>
                            ) : null}
                        </CompactDialogBody>
                    ) : null}
                    <CompactDialogFooter>
                        <Button
                            type="button"
                            variant="outline"
                            size="sm"
                            onClick={() => setDropConfirm(null)}
                            disabled={assigning}
                        >
                            取消
                        </Button>
                        <Button type="button" size="sm" onClick={() => void executeAssign()} disabled={assigning}>
                            {assigning ? <Loader2 className="h-3.5 w-3.5 mr-1 animate-spin" /> : null}
                            确认应用
                        </Button>
                    </CompactDialogFooter>
                </CompactDialogContent>
            </Dialog>
        </div>
    );
};

export default ButlerGroupWorkspaceTab;
