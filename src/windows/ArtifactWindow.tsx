import { CollectedChoicePreview, archivePrefix } from "@/components/choices/ChoicePreview";
import { useCallback, useEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { invoke } from "@tauri-apps/api/core";
import "../styles/ArtifactPreviewWIndow.css";
import EnvironmentInstallDialog from "../components/EnvironmentInstallDialog";
import ArtifactViewer from "@/components/artifact/ArtifactViewer";
import { useTheme } from "../hooks/useTheme";
import { useArtifactPreviewSession } from "@/hooks/useArtifactPreviewSession";
import type { ArtifactData } from "../hooks/useArtifactEvents";
import { formatIconDisplay } from "@/utils/emojiUtils";
import { requestArtifactFixOpening } from "@/utils/artifactFixRequest";

/** 结束收藏项的 React/Vue 预览服务器（后端按收藏 ID 登记）。 */
function stopCollectionRuntime(kind: "react" | "vue", artifactId: number | undefined) {
    if (typeof artifactId !== "number") return Promise.resolve();
    return invoke(kind === "vue" ? "close_vue_artifact" : "close_react_artifact", { artifactId });
}

/**
 * 「artifact」窗口：打开收藏的 Artifact。窗口关闭时只隐藏（打开 Artifact 浮层时还会预热），
 * 再次打开直接推送内容；隐藏时结束预览服务并清空，打开另一项时结束上一项的预览服务。
 */
export default function ArtifactWindow() {
    useTheme("artifact");

    const runningRef = useRef<{ id: number; type: "react" | "vue" } | null>(null);
    const lastIdRef = useRef<number | null>(null);
    const handleData = useCallback((data: ArtifactData) => {
        const previous = runningRef.current;
        if (previous && previous.id !== data.id) {
            void stopCollectionRuntime(previous.type, previous.id).catch(() => {});
        }
        runningRef.current =
            typeof data.id === "number" && (data.type === "react" || data.type === "vue")
                ? { id: data.id, type: data.type }
                : null;
        lastIdRef.current = typeof data.id === "number" ? data.id : null;
    }, []);

    const session = useArtifactPreviewSession({
        windowType: "artifact",
        closeRuntime: (kind, data) => stopCollectionRuntime(kind, data?.id),
        // 安装好环境后按收藏 ID 重新打开，沿用收藏里的代码与绑定
        retryAfterInstall: () =>
            lastIdRef.current !== null
                ? invoke("open_artifact_window", { artifactId: lastIdRef.current })
                : Promise.resolve(),
        onData: handleData,
        // onCloseRequested 处理完会销毁窗口，与「关闭即隐藏」冲突；改为监听后端的隐藏事件
        stopOnWindowClose: false,
    });
    const { content, clear, beforeLeave } = session;

    useEffect(() => {
        const hidden = () => {
            clear();
            runningRef.current = null;
        };
        const subscription = listen("artifact-window-hidden", hidden, { target: "artifact" });
        const close = listen("artifact-drawio-close", () => {
            beforeLeave(() => void getCurrentWebviewWindow().hide().then(hidden));
        }, { target: "artifact" });
        return () => {
            void subscription.then((unlisten) => unlisten()).catch(() => {});
            void close.then((unlisten) => unlisten()).catch(() => {});
        };
    }, [clear, beforeLeave]);

    const editing = content?.type === "drawio" && content.code !== content.data.original_code;
    useEffect(() => {
        if (!editing) return;
        const window = getCurrentWebviewWindow();
        void window.emitTo("artifact", "artifact-drawio-dirty", true);
        return () => { void window.emitTo("artifact", "artifact-drawio-dirty", false); };
    }, [editing]);
    const info = content?.data;

    const iconDisplay = info?.icon ? formatIconDisplay(info.icon) : null;
    const headerIcon = iconDisplay ? (
        iconDisplay.isImage ? (
            <img src={iconDisplay.display} alt="" className="size-full object-cover" />
        ) : (
            <span className="leading-none">{iconDisplay.display}</span>
        )
    ) : undefined;

    const loadingHeader = info ? (
        <div className="flex flex-col items-center gap-3">
            {iconDisplay && (
                <div className="flex size-14 items-center justify-center overflow-hidden rounded-xl border border-border/70 bg-muted/60 text-2xl">
                    {iconDisplay.isImage ? (
                        <img src={iconDisplay.display} alt="" className="size-10 rounded-lg object-cover" />
                    ) : (
                        iconDisplay.display
                    )}
                </div>
            )}
            <div className="text-center">
                <h1 className="text-base font-semibold tracking-tight text-foreground">{info.name}</h1>
                {info.description && <p className="mt-1 max-w-md text-xs text-muted-foreground">{info.description}</p>}
            </div>
        </div>
    ) : null;

    // 从会话收藏的小工具：报错与「选择元素修改」交回原会话继续改（会话没打开时先打开）
    const sourceConversationId = typeof info?.source_conversation_id === "number" ? info.source_conversation_id : null;

    const archivedChoiceId =
        content?.type === "html" && content.code.startsWith(archivePrefix) && typeof info?.id === "number" ? info.id : null;

    return (
        <div className="flex h-screen flex-col bg-background overflow-hidden" data-aipp-window="artifact" data-aipp-slot="window-root">
            <div className="flex min-h-0 flex-1 flex-col overflow-hidden" data-aipp-slot="artifact-main">
                <ArtifactViewer
                    windowHeader
                    icon={headerIcon}
                    type={content?.type ?? null}
                    code={archivedChoiceId !== null ? "" : content?.code ?? ""}
                    previewUrl={session.previewUrl}
                    contentKey={content?.key ?? 0}
                    title={info?.name}
                    buildLogs={session.logs}
                    storageTarget={info?.id !== undefined ? { kind: "collection", id: info.id } : undefined}
                    bridgeConfig={info ? { db_id: info.db_id, assistant_id: info.assistant_id } : undefined}
                    loadingHeader={loadingHeader}
                    previewOverride={
                        archivedChoiceId !== null ? (
                            <CollectedChoicePreview key={archivedChoiceId} collectionId={archivedChoiceId} />
                        ) : undefined
                    }
                    onCodeChange={session.updateCode}
                    drawioGuard={session.drawioGuard}
                    drawioWindow={session.drawioWindow}
                    onDrawioSaved={session.onDrawioSaved}
                    onFixWithAI={
                        sourceConversationId !== null
                            ? (text, attachments) => requestArtifactFixOpening(sourceConversationId, text, attachments)
                            : undefined
                    }
                    currentVersion={info?.source_version}
                />
            </div>
            <EnvironmentInstallDialog {...session.environmentDialog} />
        </div>
    );
}
