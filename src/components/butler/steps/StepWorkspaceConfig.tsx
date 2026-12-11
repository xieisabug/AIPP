import React, { useCallback, useState } from "react";
import { TrustedWorkspaceEditor } from "../TrustedWorkspaceEditor";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { FolderPicker } from "@/components/config/FolderPicker";
import {
    AlertDialog,
    AlertDialogAction,
    AlertDialogCancel,
    AlertDialogContent,
    AlertDialogDescription,
    AlertDialogFooter,
    AlertDialogHeader,
    AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { AlertTriangle, FolderOpen, ShieldAlert } from "lucide-react";
import {
    BUTLER_MAIN_WORKSPACE_DEFAULT_DESCRIPTION,
    type TrustedWorkspace,
} from "../butlerWorkspaceConfig";

interface StepWorkspaceConfigProps {
    mainWorkspacePath: string;
    mainWorkspaceDescription: string;
    trustedWorkspaces: TrustedWorkspace[];
    trustAllWorkspaces: boolean;
    onMainWorkspacePathChange: (path: string) => void;
    onMainWorkspaceDescriptionChange: (description: string) => void;
    onTrustAllChange: (trustAll: boolean) => void;
    onTrustedWorkspacesChange: (rows: TrustedWorkspace[]) => void;
}

export function MainWorkspaceFields({mainWorkspacePath, mainWorkspaceDescription, onMainWorkspacePathChange, onMainWorkspaceDescriptionChange, locked = false}:
    Pick<StepWorkspaceConfigProps, "mainWorkspacePath" | "mainWorkspaceDescription" | "onMainWorkspacePathChange" | "onMainWorkspaceDescriptionChange"> & {locked?: boolean}) {
    return (
                <div className="space-y-3 rounded-lg border border-primary/20 bg-background p-4">
                    <p className="text-sm font-medium">主工作区</p>
                    <p className="text-xs text-muted-foreground">
                        {locked ? "沿用已配置的主工作区。可在总管家设置中修改路径。" : "总管家会优先把任务组织到这里。未填写描述时使用默认说明。"}
                    </p>
                    <FolderPicker
                        disabled={locked}
                        value={mainWorkspacePath}
                        onChange={onMainWorkspacePathChange}
                        placeholder="选择或输入主工作区目录路径"
                    />
                    <Input
                        value={mainWorkspaceDescription}
                        onChange={(e) => onMainWorkspaceDescriptionChange(e.target.value)}
                        placeholder={BUTLER_MAIN_WORKSPACE_DEFAULT_DESCRIPTION}
                        className="text-sm"
                    />
                    {!mainWorkspacePath.trim() ? (
                        <p className="text-xs text-destructive">请先配置主工作区</p>
                    ) : null}
                </div>
    );
}

const StepWorkspaceConfig: React.FC<StepWorkspaceConfigProps> = ({
    mainWorkspacePath,
    mainWorkspaceDescription,
    trustedWorkspaces,
    trustAllWorkspaces,
    onMainWorkspacePathChange,
    onMainWorkspaceDescriptionChange,
    onTrustAllChange,
    onTrustedWorkspacesChange,
}) => {
    const [showTrustAllConfirm, setShowTrustAllConfirm] = useState(false);

    const handleTrustAllToggle = useCallback(
        (checked: boolean) => {
            if (checked) {
                setShowTrustAllConfirm(true);
            } else {
                onTrustAllChange(false);
            }
        },
        [onTrustAllChange]
    );

    return (
        <div className="space-y-6">
            <div className="space-y-2">
                <div className="flex items-center gap-2 text-primary">
                    <FolderOpen className="h-5 w-5" />
                    <h3 className="text-lg font-semibold">配置工作区</h3>
                </div>
                <p className="text-sm text-muted-foreground leading-relaxed">
                    工作区是总管家可以自动读写文件的目录范围。在可信工作区内，文件操作会自动放行，
                    不需要逐次确认权限。工作区的描述会注入到系统提示词中，帮助 AI 理解每个项目的用途。
                </p>
            </div>

            {/* Trust All toggle */}
            <div className="rounded-lg border border-destructive/30 bg-destructive/5 p-4">
                <div className="flex items-center justify-between gap-4">
                    <div className="space-y-1">
                        <div className="flex items-center gap-2">
                            <span className="text-sm font-medium">信任任何工作区</span>
                            <span className="inline-flex items-center gap-1 rounded-md bg-destructive/10 px-2 py-0.5 text-xs font-medium text-destructive">
                                <AlertTriangle className="h-3 w-3" />
                                危险
                            </span>
                        </div>
                        <p className="text-xs text-muted-foreground">
                            开启后总管家对所有路径的文件操作将自动放行，不再弹出任何权限确认弹窗。
                            仅建议在完全受信的个人开发环境下使用。
                        </p>
                    </div>
                    <Switch
                        checked={trustAllWorkspaces}
                        onCheckedChange={handleTrustAllToggle}
                    />
                </div>
            </div>

            <div className="space-y-3 rounded-lg border border-border/60 bg-muted/30 p-4">
                <MainWorkspaceFields mainWorkspacePath={mainWorkspacePath} mainWorkspaceDescription={mainWorkspaceDescription}
                    onMainWorkspacePathChange={onMainWorkspacePathChange} onMainWorkspaceDescriptionChange={onMainWorkspaceDescriptionChange} />

                {!trustAllWorkspaces && (
                    <>
                        <p className="text-sm font-medium text-muted-foreground">额外可信工作区</p>

                        <TrustedWorkspaceEditor mainPath={mainWorkspacePath} workspaces={trustedWorkspaces}
                            onChange={onTrustedWorkspacesChange} />
                    </>
                )}
            </div>

            {/* Trust-all confirmation dialog */}
            <AlertDialog open={showTrustAllConfirm} onOpenChange={setShowTrustAllConfirm}>
                <AlertDialogContent className="flex flex-col gap-0 overflow-hidden p-0 sm:max-w-md">
                    <AlertDialogHeader className="border-b border-border px-4 py-3 text-left sm:px-5">
                        <AlertDialogTitle className="flex items-center gap-2 text-base font-semibold">
                            <ShieldAlert className="h-4 w-4 text-destructive" />
                            确认信任所有工作区？
                        </AlertDialogTitle>
                    </AlertDialogHeader>
                    <div className="space-y-2.5 px-4 py-4 sm:px-5">
                        <AlertDialogDescription className="text-sm leading-relaxed text-muted-foreground">
                            开启此选项后，总管家将对<strong className="text-foreground">任意路径</strong>的文件操作自动放行，
                            包括读取、写入、删除等操作，不再弹出权限确认弹窗。
                        </AlertDialogDescription>
                        <p className="rounded-md border border-destructive/30 bg-destructive/5 px-3 py-2 text-xs font-medium text-destructive">
                            这意味着 AI 可以不经确认地修改你电脑上的任何文件，请确保你了解相关风险。
                        </p>
                    </div>
                    <AlertDialogFooter className="flex-row items-center justify-end gap-2 border-t border-border bg-background px-4 pt-2.5 pb-[calc(0.625rem+env(safe-area-inset-bottom))] sm:px-5">
                        <AlertDialogCancel className="min-h-11 px-4 sm:min-h-9">取消</AlertDialogCancel>
                        <AlertDialogAction
                            className="min-h-11 bg-destructive px-5 text-white hover:bg-destructive/90 sm:min-h-9"
                            onClick={() => onTrustAllChange(true)}
                        >
                            我了解风险，确认开启
                        </AlertDialogAction>
                    </AlertDialogFooter>
                </AlertDialogContent>
            </AlertDialog>
        </div>
    );
};

export default StepWorkspaceConfig;
