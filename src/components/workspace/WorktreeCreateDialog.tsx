import { OptionSelect } from "@/components/ui/OptionSelect";
import React, { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { GitBranch, Loader2 } from "lucide-react";
import {
    Dialog,
    CompactDialogContent,
    CompactDialogHeader,
    CompactDialogBody,
    CompactDialogFooter,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Checkbox } from "@/components/ui/checkbox";
import type {
    CreateWorktreeResult,
    GroupWorkspaceMemberSummary,
    WorktreeMemberAssignment,
    WorktreePathPreview,
    WorktreeSettings,
} from "@/data/AgentWorkspace";

interface WorktreeCreateDialogProps {
    open: boolean;
    onOpenChange: (open: boolean) => void;
    repoPath: string;
    repoName?: string;
    defaultBranchSlug?: string;
    createdIn: "group" | "conversation";
    createdInId?: number;
    /** Optional group members to assign immediately after creation. */
    groupMembers?: GroupWorkspaceMemberSummary[];
    preselectedMemberIds?: number[];
    /** Optional single conversation to bind immediately after creation. */
    bindConversationId?: number;
    bindSlotKey?: string;
    bindAsPrimary?: boolean;
    onCreated: (result: CreateWorktreeResult) => void;
}

const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));

export const WorktreeCreateDialog: React.FC<WorktreeCreateDialogProps> = ({
    open,
    onOpenChange,
    repoPath,
    repoName,
    defaultBranchSlug = "task",
    createdIn,
    createdInId = 0,
    groupMembers,
    preselectedMemberIds,
    bindConversationId,
    bindSlotKey,
    bindAsPrimary = true,
    onCreated,
}) => {
    const [baseRef, setBaseRef] = useState("main");
    const [startFromRemote, setStartFromRemote] = useState(true);
    const [branch, setBranch] = useState("");
    const [preview, setPreview] = useState<WorktreePathPreview | null>(null);
    const [previewError, setPreviewError] = useState<string | null>(null);
    const [creating, setCreating] = useState(false);

    // Group member assignment state: member_id -> { checked, mode }
    const [memberModes, setMemberModes] = useState<
        Record<number, { checked: boolean; mode: "replace_slot" | "add_additional" }>
    >({});

    useEffect(() => {
        if (!open) return;
        let active = true;
        invoke<WorktreeSettings>("get_worktree_settings")
            .then((settings) => {
                if (!active) return;
                setStartFromRemote(settings.start_from_remote);
                const prefix = settings.branch_prefix || "aipp/";
                const cleanSlug = defaultBranchSlug
                    .toLowerCase()
                    .replace(/[^a-z0-9-_]+/g, "-")
                    .replace(/^-+|-+$/g, "") || "task";
                setBranch(`${prefix}${cleanSlug}`);
            })
            .catch(() => {
                if (active) setBranch(`aipp/${defaultBranchSlug || "task"}`);
            });
        if (groupMembers) {
            const pre = new Set(preselectedMemberIds ?? []);
            const next: Record<number, { checked: boolean; mode: "replace_slot" | "add_additional" }> = {};
            for (const m of groupMembers) {
                next[m.member_id] = {
                    checked: pre.has(m.member_id),
                    mode: "replace_slot",
                };
            }
            setMemberModes(next);
        }
        return () => {
            active = false;
        };
    }, [open, defaultBranchSlug, groupMembers, preselectedMemberIds]);

    useEffect(() => {
        if (!open || !repoPath.trim() || !branch.trim()) {
            setPreview(null);
            return;
        }
        let active = true;
        const timer = window.setTimeout(() => {
            invoke<WorktreePathPreview>("preview_worktree_path", {
                repoPath,
                branch: branch.trim(),
            })
                .then((res) => {
                    if (active) {
                        setPreview(res);
                        setPreviewError(null);
                    }
                })
                .catch((err) => {
                    if (active) {
                        setPreview(null);
                        setPreviewError(errorText(err));
                    }
                });
        }, 180);
        return () => {
            active = false;
            window.clearTimeout(timer);
        };
    }, [open, repoPath, branch]);

    const handleCreate = async () => {
        if (!branch.trim()) {
            toast.error("请输入分支名");
            return;
        }
        setCreating(true);
        try {
            const groupAssignments: WorktreeMemberAssignment[] = groupMembers
                ? groupMembers
                      .filter((m) => memberModes[m.member_id]?.checked)
                      .map((m) => ({
                          member_id: m.member_id,
                          mode: m.multi_workspace
                              ? memberModes[m.member_id]?.mode ?? "replace_slot"
                              : "replace_slot",
                          trust_for_conversation: true,
                      }))
                : [];

            const result = await invoke<CreateWorktreeResult>("create_git_worktree", {
                request: {
                    repo_path: repoPath,
                    branch: branch.trim(),
                    base_ref: baseRef.trim() || null,
                    start_from_remote: startFromRemote,
                    use_existing_branch: false,
                    created_in: createdIn,
                    created_in_id: createdInId,
                    group_assignments: groupAssignments,
                    bind_conversation_id: bindConversationId ?? null,
                    bind_slot_key: bindSlotKey ?? null,
                    bind_as_primary: bindAsPrimary,
                },
            });
            toast.success(`已创建工作树 ${result.worktree.branch}`, {
                description: result.fetch_note ?? result.worktree.path,
            });
            onCreated(result);
            onOpenChange(false);
        } catch (err) {
            toast.error("创建工作树失败", { description: errorText(err) });
        } finally {
            setCreating(false);
        }
    };

    const displayRepo = repoName || repoPath.split(/[/\\]/).filter(Boolean).pop() || repoPath;

    return (
        <Dialog open={open} onOpenChange={onOpenChange}>
            <CompactDialogContent className="sm:max-w-lg">
                <CompactDialogHeader
                    icon={<GitBranch className="h-4 w-4" />}
                    title={`新建工作树 · ${displayRepo}`}
                    description="创建独立分支与工作目录；任一步失败会自动回滚，不影响现有工作区。"
                />
                <CompactDialogBody className="space-y-3.5">
                    <div className="space-y-1.5">
                        <label className="text-xs font-medium text-muted-foreground">起点分支</label>
                        <div className="flex items-center gap-2">
                            <Input
                                className="flex-1 font-mono text-xs"
                                value={baseRef}
                                onChange={(e) => setBaseRef(e.target.value)}
                                placeholder="main"
                                disabled={creating}
                            />
                            <div className="inline-flex shrink-0 overflow-hidden rounded-md border border-border text-xs">
                                <button
                                    type="button"
                                    disabled={creating}
                                    onClick={() => setStartFromRemote(true)}
                                    className={`px-2.5 py-1.5 transition-colors ${startFromRemote ? "bg-muted font-medium text-foreground" : "text-muted-foreground hover:text-foreground"}`}
                                >
                                    远程最新
                                </button>
                                <button
                                    type="button"
                                    disabled={creating}
                                    onClick={() => setStartFromRemote(false)}
                                    className={`px-2.5 py-1.5 transition-colors ${!startFromRemote ? "bg-muted font-medium text-foreground" : "text-muted-foreground hover:text-foreground"}`}
                                >
                                    本地
                                </button>
                            </div>
                        </div>
                    </div>

                    <div className="space-y-1.5">
                        <label className="text-xs font-medium text-muted-foreground">新分支名</label>
                        <Input
                            className="font-mono text-xs"
                            value={branch}
                            onChange={(e) => setBranch(e.target.value)}
                            placeholder="aipp/feature-name"
                            disabled={creating}
                        />
                    </div>

                    {groupMembers && groupMembers.length > 0 ? (
                        <div className="space-y-1.5">
                            <label className="text-xs font-medium text-muted-foreground">同时分配给群成员</label>
                            <div className="max-h-40 space-y-1.5 overflow-y-auto rounded-lg border border-border p-2">
                                {groupMembers.map((m) => {
                                    const state = memberModes[m.member_id] ?? { checked: false, mode: "replace_slot" as const };
                                    return (
                                        <div key={m.member_id} className="flex items-center justify-between gap-2 text-xs">
                                            <label className="flex min-w-0 cursor-pointer items-center gap-2">
                                                <Checkbox
                                                    checked={state.checked}
                                                    disabled={creating}
                                                    onCheckedChange={(checked) =>
                                                        setMemberModes((prev) => ({
                                                            ...prev,
                                                            [m.member_id]: { ...state, checked: checked === true },
                                                        }))
                                                    }
                                                />
                                                <span className="truncate font-medium">{m.name}</span>
                                                {!m.multi_workspace ? (
                                                    <span className="shrink-0 text-[10px] text-muted-foreground">单目录</span>
                                                ) : null}
                                            </label>
                                            {state.checked && m.multi_workspace ? (
                                                <OptionSelect aria-label="工作区加入方式"
                                                    className="rounded border border-border bg-background px-1.5 py-0.5 text-[11px]"
                                                    value={state.mode}
                                                    disabled={creating}
                                                    onValueChange={value =>
                                                        setMemberModes((prev) => ({
                                                            ...prev,
                                                            [m.member_id]: {
                                                                ...state,
                                                                mode: value as "replace_slot" | "add_additional",
                                                            },
                                                        }))
                                                    }
                                                    options={[
                                                        { value: "replace_slot", label: "替换该仓库目录" },
                                                        { value: "add_additional", label: "作为附加工作区加入" },
                                                    ]}
                                                />
                                            ) : null}
                                        </div>
                                    );
                                })}
                            </div>
                        </div>
                    ) : null}

                    {preview ? (
                        <div className="space-y-1 rounded-lg bg-muted/60 px-3 py-2 font-mono text-[11px]">
                            <div className="flex gap-2">
                                <span className="w-14 shrink-0 text-muted-foreground">位置</span>
                                <span className="break-all text-foreground">{preview.target_path}</span>
                            </div>
                            <div className="flex gap-2">
                                <span className="w-14 shrink-0 text-muted-foreground">分支</span>
                                <span className="text-foreground">
                                    新建 {preview.branch} ← {startFromRemote ? `origin/${baseRef || "main"}` : baseRef || "HEAD"}
                                </span>
                            </div>
                            {preview.include_files.length > 0 ? (
                                <div className="flex gap-2">
                                    <span className="w-14 shrink-0 text-muted-foreground">复制文件</span>
                                    <span className="text-foreground">
                                        {preview.include_files.join("、")}（来自 .worktreeinclude）
                                    </span>
                                </div>
                            ) : null}
                        </div>
                    ) : previewError ? (
                        <p className="rounded-md border border-destructive/30 bg-destructive/5 px-2.5 py-1.5 text-xs text-destructive">
                            {previewError}
                        </p>
                    ) : null}
                </CompactDialogBody>
                <CompactDialogFooter>
                    <Button type="button" variant="outline" size="sm" disabled={creating} onClick={() => onOpenChange(false)}>
                        取消
                    </Button>
                    <Button type="button" size="sm" disabled={creating || !branch.trim()} onClick={() => void handleCreate()}>
                        {creating ? <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" /> : null}
                        {creating ? "创建中…" : "创建工作树"}
                    </Button>
                </CompactDialogFooter>
            </CompactDialogContent>
        </Dialog>
    );
};

export default WorktreeCreateDialog;
