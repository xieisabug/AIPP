import { SavedChoicePreview, readPreviewReference } from "@/components/choices/ChoicePreview";
import { useArtifactVersionBuild } from "@/hooks/useArtifactVersionBuild";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import EnvironmentInstallDialog from "@/components/EnvironmentInstallDialog";
import ArtifactViewer from "@/components/artifact/ArtifactViewer";
import { previewInstanceId } from "@/components/artifact/artifactRuntime";
import { useArtifactPreviewSession } from "@/hooks/useArtifactPreviewSession";
import { requestArtifactFix } from "@/utils/artifactFixRequest";
import { elementCapture } from "@/components/artifact/elementCapture";
import { Button } from "@/components/ui/button";
import { X } from "lucide-react";
import type { ReactNode } from "react";
import { cn } from "@/utils/utils";

interface EmbeddedArtifactPreviewProps {
    className?: string;
    /** 所在窗口标签：侧栏窗口 `sidebar`，聊天窗口分栏 `chat_ui`。后端按它投递预览、区分 React/Vue 预览实例。 */
    windowLabel?: string;
    /** 当前内容已在独立窗口打开后通知宿主。 */
    onPoppedOut?: () => void;
    /** 关闭面板（聊天窗口分栏）。 */
    onClose?: () => void;
    /** 工具栏最右侧的额外内容（聊天窗口分栏放 Windows 窗口按钮）。 */
    trailing?: ReactNode;
    /** 见 useArtifactPreviewSession 的同名选项；聊天窗口分栏传 false。 */
    stopOnWindowClose?: boolean;
}

/** 嵌在窗口里的 Artifact 预览（侧栏窗口、聊天窗口分栏）；使用自己的 React/Vue 预览实例，与预览窗口互不影响。 */
export default function EmbeddedArtifactPreview({
    className,
    windowLabel = "sidebar",
    onPoppedOut,
    onClose,
    trailing,
    stopOnWindowClose,
}: EmbeddedArtifactPreviewProps) {
    const session = useArtifactPreviewSession({
        windowType: "preview",
        readyWindow: windowLabel,
        sourceWindow: windowLabel,
        closeRuntime: (kind) =>
            invoke(kind === "vue" ? "close_vue_preview" : "close_react_preview", {
                previewId: previewInstanceId(kind, windowLabel),
            }),
        followManifestUpdates: true,
        stopOnWindowClose,
    });
    const { content, conversationId } = session;
    const choiceReference = content && content.type === "html" ? readPreviewReference(content.code) : null;
    const bridgeConfig = content ? { db_id: content.data.db_id, assistant_id: content.data.assistant_id } : undefined;

    const popOut = async () => {
        try {
            const result = await invoke<string | null>("pop_out_artifact_preview", {
                sourceWindow: windowLabel,
                previewVersion: session.drawioGuard.current?.version() ?? session.previewVersion,
            });
            if (result === null) {
                toast.error("未找到当前预览，请重新打开后再试");
                return;
            }
            onPoppedOut?.();
        } catch (error) {
            toast.error(`在预览窗口打开失败：${String(error)}`);
        }
    };
    // 多文件版本的 Bun 构建（只在看多文件版本时打开）
    const projectBuild = useArtifactVersionBuild({
        conversationId: session.conversationId,
        artifactKey: session.artifactKey,
        version: session.currentVersion,
        enabled: session.content?.type === "project",
    });
    return (
        <div className={cn("flex flex-col min-h-0", className)}>
            <ArtifactViewer
                compact
                type={content?.type ?? null}
                code={content?.code ?? ""}
                previewUrl={session.previewUrl}
                contentKey={content?.key ?? 0}
                title={content?.data.name}
                buildLogs={session.logs}
                bridgeConfig={bridgeConfig}
                storageTarget={content?.data.storage_target}
                previewVersion={session.previewVersion}
                readOnly={session.readOnly}
                previewOverride={choiceReference ? <SavedChoicePreview reference={choiceReference} readOnly={session.readOnly} /> : undefined}
                onOpenInWindow={() => session.beforeLeave(popOut)}
                toolbarEnd={
                    onClose || trailing ? (
                        <>
                            {onClose && (
                                <Button variant="ghost" size="icon" iconLabel="关闭预览" onClick={() => session.beforeLeave(onClose)}>
                                    <X className="h-4 w-4" />
                                </Button>
                            )}
                            {trailing}
                        </>
                    ) : undefined
                }
                onFixWithAI={
                    conversationId !== undefined
                        ? (report, attachments) => requestArtifactFix(conversationId, report, attachments)
                        : undefined
                }
                onCaptureElement={elementCapture(conversationId, session)}
                onCodeChange={session.updateCode}
                drawioGuard={session.drawioGuard}
                drawioWindow={session.drawioWindow}
                onDrawioSaved={session.onDrawioSaved}
                projectFiles={session.projectFiles}
                projectBuild={projectBuild}
                entryFile={content?.data.entry_file}
                versions={session.versions}
                currentVersion={session.currentVersion}
                onSelectVersion={(v) => session.beforeLeave(() => session.selectVersion(v))}
                loadVersionFiles={session.loadVersionFiles}
            />
            <EnvironmentInstallDialog {...session.environmentDialog} />
        </div>
    );
}
