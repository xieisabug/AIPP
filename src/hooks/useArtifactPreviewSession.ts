import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useArtifactEvents, type ArtifactData, type EnvironmentCheckData } from "@/hooks/useArtifactEvents";
import { toPreviewType, type ArtifactPreviewType } from "@/components/artifact/artifactRuntime";
import type { ProjectFiles } from "@/components/artifact/ProjectFrame";
import type { ArtifactVersionRef } from "@/data/ArtifactCollection";
import type { DrawioGuard } from "@/components/artifact/DrawioEditor";

/** 后端 `list_artifact_versions` 的一项。 */
export interface ArtifactVersionSummary {
    version: number;
    title: string;
    language: string;
    preview_type: string;
    entry_file: string;
    multi_file: boolean;
    file_count: number;
    created_at: string;
}

export interface ArtifactPreviewContent {
    type: ArtifactPreviewType;
    code: string;
    /** 每次收到新内容递增，用于让查看器重建预览。 */
    key: number;
    data: ArtifactData;
}

export interface UseArtifactPreviewSessionOptions {
    /** 'preview'：artifact_preview 与侧栏；'artifact'：收藏窗口。 */
    windowType: "preview" | "artifact";
    /** preview 类窗口的 ready 信号后缀：'artifact_preview' | 'sidebar'。 */
    readyWindow?: string;
    /** 安装环境后重试时交给后端的来源窗口。 */
    sourceWindow?: string;
    /** 结束当前 React/Vue 预览服务器（各窗口的实例 ID 不同）。 */
    closeRuntime: (kind: "react" | "vue", data: ArtifactData | null) => Promise<unknown>;
    /** 环境安装完成后的重试；默认 retry_preview_after_install。 */
    retryAfterInstall?: (lang: string, inputStr: string) => Promise<unknown>;
    /** 收到新内容后的宿主处理（缓存、绑定配置等）。 */
    onData?: (data: ArtifactData) => void;
    /** 当前会话的 Artifact 被重新发布时，重新加载本窗口缓存的预览。 */
    followManifestUpdates?: boolean;
    /**
     * 窗口关闭时结束预览服务器（默认开启）。注意 Tauri 的 `onCloseRequested` 处理完会销毁窗口，
     * 嵌在聊天窗口这类「关闭即隐藏」的窗口里必须关掉，只在卸载时结束。
     */
    stopOnWindowClose?: boolean;
}

/**
 * 预览窗口的会话状态：接收后端事件、记录构建日志、处理环境安装与预览服务器的结束。
 * 渲染交给 ArtifactViewer；三个预览入口（预览窗口、侧栏、收藏窗口）共用。
 */
export function useArtifactPreviewSession(options: UseArtifactPreviewSessionOptions) {
    const { windowType, readyWindow, sourceWindow, followManifestUpdates = false, stopOnWindowClose = true } = options;
    const optionsRef = useRef(options);
    optionsRef.current = options;

    const [content, setContent] = useState<ArtifactPreviewContent | null>(null);
    const [previewUrl, setPreviewUrl] = useState<string | null>(null);
    const contentRef = useRef<ArtifactPreviewContent | null>(null);
    contentRef.current = content;
    const keyRef = useRef(0);
    const drawioGuard = useRef<DrawioGuard | null>(null);
    const beforeLeave = useCallback((next: () => void) => {
        if (drawioGuard.current) drawioGuard.current.beforeLeave(next);
        else next();
    }, []);

    const [environment, setEnvironment] = useState<{ tool: string; message: string; open: boolean }>({
        tool: "",
        message: "",
        open: false,
    });
    const pendingInstallRef = useRef<{ lang: string; inputStr: string; installing: boolean }>({
        lang: "",
        inputStr: "",
        installing: false,
    });

    const stopRuntime = useCallback(async (current: ArtifactPreviewContent | null) => {
        if (!current || (current.type !== "react" && current.type !== "vue")) return;
        try {
            await optionsRef.current.closeRuntime(current.type, current.data);
        } catch (error) {
            console.warn("[ArtifactPreviewSession] failed to stop preview runtime", error);
        }
    }, []);

    const handleArtifactData = useCallback((data: ArtifactData) => {
        const type = toPreviewType(data.type);
        if (!type || typeof data.original_code !== "string") return;
        keyRef.current += 1;
        setPreviewUrl(null);
        setContent({ type, code: data.original_code, key: keyRef.current, data });
        optionsRef.current.onData?.(data);
    }, []);

    const handleRedirect = useCallback((url: string) => {
        setPreviewUrl(url);
    }, []);

    const handleEnvironmentCheck = useCallback((data: EnvironmentCheckData) => {
        pendingInstallRef.current = { lang: data.lang, inputStr: data.input_str, installing: false };
        setEnvironment({ tool: data.tool, message: data.message, open: true });
    }, []);

    const handleInstallStarted = useCallback((data: { tool: string; lang: string; input_str: string }) => {
        pendingInstallRef.current = { lang: data.lang, inputStr: data.input_str, installing: true };
        setEnvironment((prev) => ({ ...prev, open: false }));
    }, []);

    const handleReset = useCallback(() => {
        void stopRuntime(contentRef.current);
        pendingInstallRef.current = { lang: "", inputStr: "", installing: false };
        setEnvironment((prev) => prev.open ? { ...prev, open: false } : prev);
        setContent(null);
        setPreviewUrl(null);
    }, [stopRuntime]);

    // 安装完成回调需要 addLog，而 addLog 来自下面的 useArtifactEvents；经 ref 转一次。
    const finishInstallRef = useRef<(tool: string, success: boolean) => void>(() => {});
    const handleBunFinished = useCallback((success: boolean) => finishInstallRef.current("Bun", success), []);
    const handleUvFinished = useCallback((success: boolean) => finishInstallRef.current("uv", success), []);

    const events = useArtifactEvents({
        windowType,
        readyWindow,
        onArtifactData: handleArtifactData,
        onRedirect: handleRedirect,
        onEnvironmentCheck: handleEnvironmentCheck,
        onEnvironmentInstallStarted: handleInstallStarted,
        onBunInstallFinished: handleBunFinished,
        onUvInstallFinished: handleUvFinished,
        onReset: handleReset,
    });
    const { addLog } = events;

    finishInstallRef.current = (tool: string, success: boolean) => {
        const pending = pendingInstallRef.current;
        if (!success) {
            addLog("error", `${tool} 安装失败`);
            pending.installing = false;
            return;
        }
        if (!pending.installing) return;
        addLog("success", `${tool} 安装成功，正在重新启动预览…`);
        const retry =
            optionsRef.current.retryAfterInstall ??
            ((lang: string, inputStr: string) =>
                invoke("retry_preview_after_install", { lang, inputStr, sourceWindow }));
        retry(pending.lang, pending.inputStr)
            .catch((error) => addLog("error", `重新启动预览失败: ${error}`))
            .finally(() => {
                pending.installing = false;
            });
    };

    const respondEnvironment = useCallback(
        async (confirmed: boolean) => {
            const pending = pendingInstallRef.current;
            try {
                await invoke("confirm_environment_install", {
                    tool: environment.tool,
                    confirmed,
                    lang: pending.lang,
                    inputStr: pending.inputStr,
                });
                if (!confirmed) setEnvironment((prev) => ({ ...prev, open: false }));
            } catch (error) {
                addLog("error", `${confirmed ? "确认" : "取消"}安装失败: ${error}`);
            }
        },
        [environment.tool, addLog],
    );

    // 同一会话的 Artifact 被重新发布：让后端按本窗口缓存重新推送
    const conversationId = typeof content?.data.conversation_id === "number" ? content.data.conversation_id : undefined;
    const artifactKey = content?.data.artifact_key;
    const currentVersion = content?.data.version;
    const previewVersion: ArtifactVersionRef | undefined = conversationId !== undefined && artifactKey && currentVersion !== undefined
        ? { conversation_id: conversationId, artifact_key: artifactKey, version: currentVersion }
        : undefined;

    // 版本列表：打开的是会话 Artifact 时读取，重新发布后刷新
    const [versions, setVersions] = useState<ArtifactVersionSummary[]>([]);
    const loadVersions = useCallback(() => {
        if (conversationId === undefined || !artifactKey) {
            setVersions([]);
            return;
        }
        invoke<ArtifactVersionSummary[]>("list_artifact_versions", { conversationId, artifactKey })
            .then(setVersions)
            .catch((error) => {
                console.warn("[ArtifactPreviewSession] failed to list versions", error);
                setVersions([]);
            });
    }, [conversationId, artifactKey]);
    useEffect(() => {
        loadVersions();
        if (conversationId === undefined || !artifactKey) return;
        const subscription = listen<{ conversation_id: number }>("artifact-manifest-updated", (event) => {
            if (event.payload.conversation_id === conversationId) loadVersions();
        });
        return () => {
            void subscription.then((unlisten) => unlisten());
        };
    }, [loadVersions, conversationId, artifactKey]);

    // 多文件版本：读取该版本的全部文件交给工程运行时
    const [projectFiles, setProjectFiles] = useState<ProjectFiles | null>(null);
    const isProject = content?.type === "project" || content?.data.multi_file === true;
    useEffect(() => {
        setProjectFiles(null);
        if (!isProject || conversationId === undefined || !artifactKey) return;
        let active = true;
        invoke<{ files: ProjectFiles } | null>("get_artifact_version", {
            conversationId,
            artifactKey,
            version: currentVersion ?? null,
        })
            .then((detail) => {
                if (!active) return;
                if (detail) setProjectFiles(detail.files);
                else addLog("error", "该版本已不存在");
            })
            .catch((error) => {
                if (active) addLog("error", `读取工程文件失败：${error}`);
            });
        return () => {
            active = false;
        };
    }, [isProject, conversationId, artifactKey, currentVersion, addLog]);

    /** 读取某个版本的全部文件（「与上一版对比」）。 */
    const loadVersionFiles = useCallback(
        async (version: number): Promise<{ entryFile: string; files: ProjectFiles } | null> => {
            if (conversationId === undefined || !artifactKey) return null;
            const detail = await invoke<{ entry_file: string; files: ProjectFiles } | null>("get_artifact_version", {
                conversationId,
                artifactKey,
                version,
            });
            return detail ? { entryFile: detail.entry_file, files: detail.files } : null;
        },
        [conversationId, artifactKey],
    );

    /** 切换到某个历史版本：后端按版本快照重新推送（React/Vue 会重启预览服务）。 */
    const selectVersion = useCallback(
        (version: number) => {
            const data = contentRef.current?.data;
            if (!data || conversationId === undefined || !artifactKey) return;
            invoke("run_artifacts", {
                lang: data.language ?? data.type,
                inputStr: "",
                sourceWindow,
                conversationId,
                artifactKey,
                entryFile: data.entry_file,
                version,
            }).catch((error) => addLog("error", `切换版本失败：${error}`));
        },
        [conversationId, artifactKey, sourceWindow, addLog],
    );
    useEffect(() => {
        if (!followManifestUpdates || conversationId === undefined) return;
        const subscription = listen<{ conversation_id: number }>("artifact-manifest-updated", (event) => {
            const displayed = contentRef.current?.data;
            if (!displayed || displayed.conversation_id !== event.payload.conversation_id || displayed.read_only) return;
            // 图表编辑器自行切换保存后的版本。自动重载会丢失撤销栈或覆盖并发编辑的草稿。
            if (contentRef.current?.type === "drawio") return;
            invoke("restore_artifact_preview", { sourceWindow: readyWindow ?? sourceWindow, followLatest: true }).catch((error) =>
                console.warn("[ArtifactPreviewSession] refresh after manifest update failed", error),
            );
        });
        return () => {
            void subscription.then((unlisten) => unlisten());
        };
    }, [followManifestUpdates, conversationId, readyWindow, sourceWindow]);

    // 关闭窗口或卸载时结束预览服务器
    useEffect(() => {
        let unlisten: (() => void) | null = null;
        let disposed = false;
        if (stopOnWindowClose) {
            getCurrentWebviewWindow()
                .onCloseRequested((event) => {
                    if (drawioGuard.current?.dirty()) {
                        event.preventDefault();
                        beforeLeave(() => void getCurrentWebviewWindow().close());
                        return;
                    }
                    return stopRuntime(contentRef.current);
                })
                .then((fn) => {
                    if (disposed) fn();
                    else unlisten = fn;
                })
                .catch(() => {});
        }
        return () => {
            disposed = true;
            unlisten?.();
            void stopRuntime(contentRef.current);
        };
    }, [stopRuntime, stopOnWindowClose, beforeLeave]);

    return {
        content,
        previewUrl,
        conversationId,
        artifactKey,
        currentVersion,
        previewVersion,
        drawioGuard,
        beforeLeave,
        drawioWindow: readyWindow ?? windowType,
        onDrawioSaved: (version: number | null, xml: string) => {
            if (contentRef.current?.key !== content?.key) return;
            setContent((prev) => !prev || prev.key !== content?.key ? prev : {
                ...prev, data: { ...prev.data, version: version ?? undefined, original_code: xml },
            });
            if (version != null) loadVersions();
        },
        readOnly: content?.data.read_only === true,
        versions,
        selectVersion,
        loadVersionFiles,
        projectFiles,
        logs: events.logs,
        addLog,
        hasReceivedData: events.hasReceivedData,
        /** 清空当前内容并结束预览服务（窗口隐藏后复用时用），不重新发 ready。 */
        clear: useCallback(() => {
            handleReset();
            events.reset();
        }, [handleReset, events.reset]),
        /** 本地编辑（Draw.io）后更新内容但不重建预览。 */
        updateCode: useCallback((code: string) => {
            setContent((prev) => (prev ? { ...prev, code } : prev));
        }, []),
        environmentDialog: {
            tool: environment.tool,
            message: environment.message,
            isOpen: environment.open,
            onConfirm: () => void respondEnvironment(true),
            onCancel: () => void respondEnvironment(false),
        },
    };
}
