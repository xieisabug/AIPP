import React, { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "../ui/button";
import { FolderOpen, Plus, Star, Trash2 } from "lucide-react";
import {
    Dialog,
    CompactDialogContent,
    CompactDialogHeader,
    CompactDialogBody,
    DialogTrigger,
} from "../ui/dialog";
import { AssistantWorkspace } from "@/data/Assistant";
import { FolderPicker } from "./FolderPicker";

interface AssistantWorkspaceFieldDisplayProps {
    assistantId: number;
    onConfigChange?: () => void;
    /** `"normal"` for ordinary assistants; `"agent_additional"` for multi-workspace Agent drivers. */
    mode?: "normal" | "agent_additional";
    /** For Agent assistants, the primary working directory (excluded from duplicate display). */
    primaryPath?: string;
    /** Driver hint shown in agent_additional mode (e.g. Claude Code --add-dir / Codex writableRoots). */
    driverHint?: string;
}

const AssistantWorkspaceFieldDisplay: React.FC<AssistantWorkspaceFieldDisplayProps> = ({
    assistantId,
    onConfigChange,
    mode = "normal",
    primaryPath,
    driverHint,
}) => {
    const [workspaces, setWorkspaces] = useState<AssistantWorkspace[]>([]);
    const [loading, setLoading] = useState(true);
    const [error, setError] = useState<string | null>(null);
    const [dialogOpen, setDialogOpen] = useState(false);
    const [newPath, setNewPath] = useState("");

    const fetchWorkspaces = useCallback(async () => {
        try {
            setLoading(true);
            setError(null);
            const result = await invoke<AssistantWorkspace[]>("get_assistant_workspaces", {
                assistantId,
            });
            setWorkspaces(result);
        } catch (err) {
            console.error("Failed to fetch workspaces:", err);
            setError(err as string);
        } finally {
            setLoading(false);
        }
    }, [assistantId]);

    useEffect(() => {
        fetchWorkspaces();
    }, [fetchWorkspaces]);

    const handleAddWorkspace = useCallback(async () => {
        if (!newPath.trim()) return;

        try {
            await invoke("add_assistant_workspace", {
                assistantId,
                path: newPath.trim(),
            });
            setNewPath("");
            fetchWorkspaces();
            onConfigChange?.();
        } catch (err) {
            console.error("Failed to add workspace:", err);
            setError(String(err));
        }
    }, [assistantId, newPath, fetchWorkspaces, onConfigChange]);

    const handleRemoveWorkspace = useCallback(
        async (workspaceId: number) => {
            try {
                await invoke("remove_assistant_workspace", {
                    id: workspaceId,
                });
                fetchWorkspaces();
                onConfigChange?.();
            } catch (err) {
                console.error("Failed to remove workspace:", err);
                setError(String(err));
            }
        },
        [fetchWorkspaces, onConfigChange]
    );

    const handleSetPrimary = useCallback(
        async (workspaceId: number) => {
            try {
                await invoke("set_primary_assistant_workspace", {
                    assistantId,
                    workspaceId,
                });
                fetchWorkspaces();
                onConfigChange?.();
            } catch (err) {
                console.error("Failed to set primary workspace:", err);
                setError(String(err));
            }
        },
        [assistantId, fetchWorkspaces, onConfigChange]
    );

    const isAgentMode = mode === "agent_additional";
    const norm = (p: string) => p.trim().replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
    const visibleWorkspaces = isAgentMode && primaryPath?.trim()
        ? workspaces.filter((w) => norm(w.path) !== norm(primaryPath))
        : workspaces;

    const getSummaryText = () => {
        if (loading) return "加载中...";
        if (error) return "加载失败";
        if (visibleWorkspaces.length === 0) {
            return isAgentMode ? "暂无附加工作区" : "暂无工作区目录";
        }
        return isAgentMode
            ? `已配置 ${visibleWorkspaces.length} 个附加工作区`
            : `已配置 ${visibleWorkspaces.length} 个工作区目录`;
    };

    return (
        <div className="space-y-2">
            <div className="flex items-center justify-between gap-2">
                <div className="text-sm text-muted-foreground">{getSummaryText()}</div>
                <Dialog open={dialogOpen} onOpenChange={setDialogOpen}>
                    <DialogTrigger asChild>
                        <Button variant="outline" size="sm" disabled={loading}>
                            <FolderOpen className="h-4 w-4 mr-1" />
                            管理
                        </Button>
                    </DialogTrigger>
                    <CompactDialogContent className="sm:max-w-lg">
                        <CompactDialogHeader
                            icon={<FolderOpen className="h-4 w-4" />}
                            title={isAgentMode ? "附加工作区目录" : "助手工作区配置"}
                            subtitle={visibleWorkspaces.length > 0 ? `${visibleWorkspaces.length} 个目录` : undefined}
                            description={
                                isAgentMode
                                    ? driverHint || "与主工作区一起传入智能体，并支持在对话与群聊中按仓库切换工作树"
                                    : "配置助手的工作区目录：路径下文件操作自动放行，并支持在对话/群聊中查看 Git 状态与切换工作树"
                            }
                        />
                        <CompactDialogBody className="space-y-4">
                            {isAgentMode && primaryPath?.trim() ? (
                                <div className="rounded-lg border border-border bg-muted/30 px-3 py-2 text-xs">
                                    <span className="font-medium text-foreground">主工作区（cwd）：</span>
                                    <span className="break-all font-mono text-muted-foreground">{primaryPath}</span>
                                </div>
                            ) : (
                                <p className="text-xs text-muted-foreground">
                                    第 1 个目录默认作为主工作区；在此路径下的文件操作将自动放行，无需每次确认。
                                </p>
                            )}

                            {/* 添加新路径 */}
                            <div className="flex items-center gap-2">
                                <FolderPicker
                                    value={newPath}
                                    onChange={setNewPath}
                                    placeholder="选择或输入工作区目录"
                                />
                                <Button
                                    size="sm"
                                    onClick={handleAddWorkspace}
                                    disabled={!newPath.trim()}
                                >
                                    <Plus className="mr-1 h-4 w-4" />
                                    添加
                                </Button>
                            </div>

                            {/* 现有路径列表 */}
                            <div className="max-h-64 space-y-1.5 overflow-y-auto pr-0.5">
                                {visibleWorkspaces.length === 0 ? (
                                    <div className="rounded-lg border border-dashed border-border bg-muted/20 py-6 text-center text-sm text-muted-foreground">
                                        {isAgentMode ? "暂无附加工作区" : "暂无工作区目录"}
                                    </div>
                                ) : (
                                    visibleWorkspaces.map((workspace, idx) => {
                                        const isPrimary = !isAgentMode && (workspace.is_primary || idx === 0);
                                        return (
                                            <div
                                                key={workspace.id}
                                                className="flex items-center justify-between gap-2 rounded-lg border border-border bg-muted/40 px-3 py-2"
                                            >
                                                <div className="min-w-0 flex-1 space-y-0.5">
                                                    <div className="flex items-center gap-1.5">
                                                        {isPrimary ? (
                                                            <span className="rounded bg-primary/10 px-1.5 py-0.5 text-[10px] font-medium text-primary">
                                                                主工作区
                                                            </span>
                                                        ) : (
                                                            <span className="rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                                                                {isAgentMode ? "附加" : "工作区"}
                                                            </span>
                                                        )}
                                                    </div>
                                                    <div className="break-all font-mono text-xs">
                                                        {workspace.path}
                                                    </div>
                                                </div>
                                                <div className="flex shrink-0 items-center gap-1">
                                                    {!isPrimary ? (
                                                        <Button
                                                            type="button"
                                                            variant="ghost"
                                                            size="sm"
                                                            className="h-7 px-2 text-xs text-muted-foreground"
                                                            onClick={() => handleSetPrimary(workspace.id)}
                                                            title="设为主工作区"
                                                        >
                                                            <Star className="mr-1 h-3 w-3" />
                                                            设为主
                                                        </Button>
                                                    ) : null}
                                                    <Button
                                                        iconLabel="移除工作区"
                                                        variant="ghost"
                                                        size="icon"
                                                        onClick={() => handleRemoveWorkspace(workspace.id)}
                                                        className="h-7 w-7 shrink-0 text-muted-foreground hover:text-destructive"
                                                    >
                                                        <Trash2 className="h-3.5 w-3.5" />
                                                    </Button>
                                                </div>
                                            </div>
                                        );
                                    })
                                )}
                            </div>

                            {error && (
                                <p className="rounded-md border border-destructive/30 bg-destructive/5 px-3 py-2 text-xs text-destructive">{error}</p>
                            )}
                        </CompactDialogBody>
                    </CompactDialogContent>
                </Dialog>
            </div>
        </div>
    );
};

export default AssistantWorkspaceFieldDisplay;
