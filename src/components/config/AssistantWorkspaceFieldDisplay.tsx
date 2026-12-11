import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { FolderOpen, Star } from "lucide-react";
import { Button } from "../ui/button";
import { Dialog, CompactDialogContent, CompactDialogHeader, CompactDialogBody, DialogTrigger } from "../ui/dialog";
import type { AssistantWorkspace } from "@/data/Assistant";
import { FolderPicker } from "./FolderPicker";
import { WorkspaceDirectoryEditor, WorkspaceDirectoryRow, type WorkspaceAddFailure } from "./WorkspaceDirectoryEditor";
import { getErrorMessage } from "@/utils/error";
import { workspacePathKey } from "@/utils/workspaceDirectories";

interface AssistantWorkspaceFieldDisplayProps {
    assistantId: number;
    agent?: {
        primaryPath: string;
        inheritedPath?: string;
        onPrimaryChange: (path: string) => void;
        additionalHint?: string;
    };
}

export default function AssistantWorkspaceFieldDisplay({ assistantId, agent }: AssistantWorkspaceFieldDisplayProps) {
    const [workspaces, setWorkspaces] = useState<AssistantWorkspace[]>([]);
    const [loading, setLoading] = useState(true);
    const [loadError, setLoadError] = useState("");
    const [actionError, setActionError] = useState("");
    const [open, setOpen] = useState(false);
    const supportsAdditional = !agent || Boolean(agent.additionalHint);
    const storedPrimary = workspaces.find(row => row.is_primary)?.path;
    const fallbackPrimary = storedPrimary || agent?.inheritedPath?.trim() || workspaces[0]?.path;
    const effectivePrimary = agent ? agent.primaryPath.trim() || fallbackPrimary || "" : "";
    const read = useCallback(async () => {
        return invoke<AssistantWorkspace[]>("get_assistant_workspaces", { assistantId });
    }, [assistantId]);
    const refresh = useCallback(async () => {
        try {
            setWorkspaces(await read());
            setLoadError("");
        } catch (error) {
            setLoadError(getErrorMessage(error));
        }
    }, [read]);

    useEffect(() => {
        let active = true;
        setLoading(true);
        read().then(rows => {
            if (active) { setWorkspaces(rows); setLoadError(""); }
        }).catch(error => {
            if (active) setLoadError(getErrorMessage(error));
        }).finally(() => { if (active) setLoading(false); });
        return () => { active = false; };
    }, [read]);

    const add = async (paths: string[]) => {
        setActionError("");
        const failures: WorkspaceAddFailure[] = [];
        for (const path of paths) {
            try {
                await invoke("add_assistant_workspace", { assistantId, path });
            } catch (error) {
                failures.push({ path, error: getErrorMessage(error) });
            }
        }
        await refresh();
        return failures;
    };
    const changeWorkspace = async (workspace: AssistantWorkspace, makePrimary: boolean) => {
        setActionError("");
        try {
            if (makePrimary && agent) {
                agent.onPrimaryChange(workspace.path);
                return;
            }
            if (makePrimary) {
                await invoke("set_primary_assistant_workspace", { assistantId, workspaceId: workspace.id });
            } else {
                await invoke("remove_assistant_workspace", { id: workspace.id });
            }
            await refresh();
        } catch (error) {
            setActionError(getErrorMessage(error));
        }
    };

    const visible = workspaces.filter(row => !effectivePrimary || workspacePathKey(row.path) !== workspacePathKey(effectivePrimary));
    const count = (supportsAdditional ? visible.length : 0) + (effectivePrimary ? 1 : 0);
    const summary = loading ? "加载中…" : loadError ? "工作区读取失败" : count ? `已配置 ${count} 个工作区目录` : "暂无工作区目录";
    return (
        <div className="flex items-center justify-between gap-2">
            <span className="text-sm text-muted-foreground">{summary}</span>
            <Dialog open={open} onOpenChange={setOpen}>
                <DialogTrigger asChild>
                    <Button type="button" variant="outline" size="sm" disabled={loading}>
                        <FolderOpen className="h-4 w-4" />管理
                    </Button>
                </DialogTrigger>
                <CompactDialogContent className="sm:max-w-xl">
                    <CompactDialogHeader icon={<FolderOpen className="h-4 w-4" />} title="助手工作区配置"
                        subtitle={count ? `${count} 个目录` : undefined} description="管理助手使用的工作区目录" />
                    <CompactDialogBody className="space-y-4">
                        {agent ? (
                            <div className="space-y-1.5">
                                <div className="text-sm font-medium">主工作区</div>
                                <FolderPicker value={agent.primaryPath} onChange={agent.onPrimaryChange}
                                    placeholder={fallbackPrimary ? `默认目录 · ${fallbackPrimary}` : "使用默认工作目录"} />
                                <p className="text-xs text-muted-foreground">修改主目录后，在助手设置中保存配置。</p>
                            </div>
                        ) : (
                            <p className="text-xs text-muted-foreground">第 1 个目录默认作为主工作区，工作区内的文件操作将自动放行。</p>
                        )}
                        {agent?.additionalHint && <div className="space-y-1">
                            <div className="text-sm font-medium">附加工作区</div>
                            <p className="text-xs text-muted-foreground">{agent.additionalHint}</p>
                        </div>}
                        {loadError && <div role="alert" className="text-xs text-destructive">
                            {loadError} <Button type="button" size="sm" variant="ghost" onClick={refresh}>重新读取</Button>
                        </div>}
                        {supportsAdditional && <WorkspaceDirectoryEditor disabled={Boolean(loadError)}
                            existingPaths={[...workspaces.map(row => row.path), effectivePrimary]} onAdd={add}>
                            {!loadError && !visible.length && <p className="rounded-lg border border-dashed py-5 text-center text-sm text-muted-foreground">
                                {agent ? "暂无附加工作区" : "暂无工作区目录"}
                            </p>}
                            {visible.map((workspace, index) => {
                                const primary = !agent && (workspace.is_primary || index === 0);
                                return <WorkspaceDirectoryRow key={workspace.id} path={workspace.path} primary={primary}
                                    label={primary ? "主工作区" : "附加工作区"}
                                    onRemove={() => void changeWorkspace(workspace, false)}
                                    action={!primary && <Button type="button" variant="ghost" size="sm" className="h-7 px-2 text-xs"
                                        onClick={() => void changeWorkspace(workspace, true)}>
                                        <Star className="h-3 w-3" />设为主
                                    </Button>} />;
                            })}
                        </WorkspaceDirectoryEditor>}
                        {actionError && <p role="alert" className="text-xs text-destructive">{actionError}</p>}
                    </CompactDialogBody>
                </CompactDialogContent>
            </Dialog>
        </div>
    );
}
