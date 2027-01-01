import { SavedChoicePreview, readPreviewReference } from "@/components/choices/ChoicePreview";
import { useArtifactVersionBuild } from "@/hooks/useArtifactVersionBuild";
import { useCallback, useEffect, useRef, useState, type ComponentProps } from "react";
import { invoke } from "@tauri-apps/api/core";
import { BookmarkPlus, Bot, Settings2 } from "lucide-react";
import "../styles/ArtifactPreviewWIndow.css";
import EnvironmentInstallDialog from "../components/EnvironmentInstallDialog";
import SaveArtifactDialog from "../components/SaveArtifactDialog";
import ArtifactViewer from "@/components/artifact/ArtifactViewer";
import { previewInstanceId } from "@/components/artifact/artifactRuntime";
import { useTheme } from "../hooks/useTheme";
import { useArtifactPreviewSession } from "@/hooks/useArtifactPreviewSession";
import type { ArtifactData } from "../hooks/useArtifactEvents";
import { elementCapture } from "@/components/artifact/elementCapture";
import { requestArtifactFix } from "@/utils/artifactFixRequest";
import { Button } from "@/components/ui/button";
import { useArtifactStorage } from "@/hooks/useArtifactStorage";
import { ArtifactStorageSetting } from "@/components/artifact/ArtifactStorageSetting";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { useArtifactAssistants } from "@/hooks/useArtifactAssistants";
import {
    loadArtifactRuntimeConfig,
    persistArtifactRuntimeConfig,
} from "@/utils/artifactConfig";

// localStorage 键名：记录窗口刷新前是否在预览，刷新后据此请求后端恢复
const ARTIFACT_CACHE_KEY = "artifact_preview_cache";
const CACHE_EXPIRY_MS = 24 * 60 * 60 * 1000;
const WINDOW_LABEL = "artifact_preview";

type RuntimeConfig = { db_id?: string; assistant_id?: number };
type ArtifactToSave = Omit<ComponentProps<typeof SaveArtifactDialog>, "isOpen" | "onClose">;

/** 「artifact_preview」窗口：聊天里点开的 Artifact 在这里预览。 */
export default function ArtifactPreviewWindow() {
    useTheme(WINDOW_LABEL);

    const [runtimeConfig, setRuntimeConfig] = useState<RuntimeConfig>({});
    const assistants = useArtifactAssistants();
    const [artifactToSave, setArtifactToSave] = useState<ArtifactToSave | null>(null);

    const handleData = useCallback((data: ArtifactData) => {
        try {
            localStorage.setItem(ARTIFACT_CACHE_KEY, JSON.stringify({ type: data.type, timestamp: Date.now() }));
        } catch {
            /* 存储不可用时只是无法在刷新后恢复 */
        }
        const convId = typeof data.conversation_id === "number" ? data.conversation_id : undefined;
        if (data.read_only) {
            setRuntimeConfig({ db_id: data.db_id ?? undefined, assistant_id: data.assistant_id ?? undefined });
            return;
        }
        const sessionConfig = loadArtifactRuntimeConfig(convId);
        const next = { db_id: data.db_id, assistant_id: data.assistant_id ?? sessionConfig.assistant_id };
        setRuntimeConfig(next);
        if (data.assistant_id != null) persistArtifactRuntimeConfig(next, convId);
    }, []);

    const session = useArtifactPreviewSession({
        windowType: "preview",
        readyWindow: WINDOW_LABEL,
        closeRuntime: (kind) =>
            invoke(kind === "vue" ? "close_vue_preview" : "close_react_preview", {
                previewId: previewInstanceId(kind, WINDOW_LABEL),
            }),
        onData: handleData,
        followManifestUpdates: true,
    });
    const { content } = session;
    const hasDataRef = useRef(false);
    hasDataRef.current = session.hasReceivedData || content !== null;

    // 窗口刷新后：若刷新前在预览且还没收到新数据，请后端按缓存重新推送
    const triedRestoreRef = useRef(false);
    useEffect(() => {
        if (triedRestoreRef.current) return;
        triedRestoreRef.current = true;
        const timer = setTimeout(() => {
            if (hasDataRef.current) return;
            try {
                const cached = JSON.parse(localStorage.getItem(ARTIFACT_CACHE_KEY) || "null");
                if (!cached || Date.now() - cached.timestamp > CACHE_EXPIRY_MS) {
                    localStorage.removeItem(ARTIFACT_CACHE_KEY);
                    return;
                }
            } catch {
                return;
            }
            invoke<string | null>("restore_artifact_preview", { sourceWindow: WINDOW_LABEL })
                .then((result) => {
                    if (result) session.addLog("log", "正在恢复上次的预览…");
                })
                .catch((error) => console.warn("[ArtifactPreviewWindow] restore failed", error));
        }, 300);
        return () => clearTimeout(timer);
        // 只在首次挂载时尝试一次
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, []);

    const updateRuntimeConfig = (patch: Partial<RuntimeConfig>) => {
        setRuntimeConfig((prev) => {
            const next = { ...prev, ...patch };
            persistArtifactRuntimeConfig(next, session.conversationId);
            return next;
        });
    };

    const choiceReference = content && content.type === "html" ? readPreviewReference(content.code) : null;
    // 多文件版本按完整工程收藏（后端打包），其余按入口代码收藏
    const canSave =
        content !== null && ["vue", "react", "html", "svg", "markdown", "md", "mermaid", "drawio", "project"].includes(content.type);
    const conversationId = session.conversationId;

    const storageTarget = content?.type === "react" || content?.type === "vue"
        ? session.previewVersion ? { kind: "version" as const, ...session.previewVersion } : content.data.storage_target
        : undefined;
    const storage = useArtifactStorage(storageTarget);
    const hasRuntimeBinding = Boolean(storage.binding?.db_id || runtimeConfig.assistant_id);

    const actions = content && (
        <>
            {!session.readOnly && <Popover>
                <PopoverTrigger asChild>
                    <Button
                        variant="ghost"
                        size="icon"
                        iconLabel="数据库与助手绑定"
                        className="relative size-7 text-muted-foreground hover:bg-muted/70 hover:text-foreground"
                    >
                        <Settings2 className="size-3.5" />
                        {hasRuntimeBinding && (
                            <span
                                aria-hidden="true"
                                className="absolute right-1 top-1 size-1.5 rounded-full bg-emerald-500"
                            />
                        )}
                    </Button>
                </PopoverTrigger>
                <PopoverContent align="end" className="w-80 rounded-xl p-4">
                    <div className="space-y-4">
                        <div className="text-sm font-medium text-foreground">运行时绑定</div>
                        {storageTarget && <ArtifactStorageSetting key={JSON.stringify(storageTarget)}
                            target={storageTarget} legacyId={loadArtifactRuntimeConfig(conversationId).db_id} />}
                        <div className="space-y-1.5">
                            <Label className="flex items-center gap-1.5 text-xs text-muted-foreground">
                                <Bot className="size-3.5" />
                                关联助手
                            </Label>
                            <Select
                                value={runtimeConfig.assistant_id ? String(runtimeConfig.assistant_id) : "none"}
                                onValueChange={(value) =>
                                    updateRuntimeConfig({
                                        assistant_id: value && value !== "none" ? parseInt(value, 10) : undefined,
                                    })
                                }
                            >
                                <SelectTrigger className="h-8 w-full text-xs">
                                    <SelectValue placeholder="选择一个助手（可选）" />
                                </SelectTrigger>
                                <SelectContent>
                                    <SelectItem value="none">不关联助手</SelectItem>
                                    {assistants.map((assistant) => (
                                        <SelectItem key={assistant.id} value={String(assistant.id)}>
                                            <span className="flex items-center gap-2">
                                                <span>{assistant.icon}</span>
                                                <span>{assistant.name}</span>
                                            </span>
                                        </SelectItem>
                                    ))}
                                </SelectContent>
                            </Select>
                        </div>
                    </div>
                </PopoverContent>
            </Popover>}
            {canSave && (
                <Button
                    variant="outline"
                    size="sm"
                    className="h-7 gap-1.5 px-2.5 text-xs"
                    onClick={() => setArtifactToSave({
                        artifactType: content.type === "drawio" ? "xml" : content.type === "md" ? "markdown" : content.type === "project" ? "html" : content.type,
                        code: content.code,
                        choiceReference,
                        initialDbId: storageTarget ? storage.binding?.db_id ?? undefined : runtimeConfig.db_id,
                        initialAssistantId: runtimeConfig.assistant_id,
                        source: content.type === "drawio" && content.code !== content.data.original_code ? undefined : session.previewVersion,
                        storageTarget,
                    })}
                >
                    <BookmarkPlus className="size-3.5" />
                    收藏
                </Button>
            )}
        </>
    );


    // 多文件版本的 Bun 构建（只在看多文件版本时打开）
    const projectBuild = useArtifactVersionBuild({
        conversationId: session.conversationId,
        artifactKey: session.artifactKey,
        version: session.currentVersion,
        enabled: session.content?.type === "project",
    });
    return (
        <div className="flex h-screen flex-col bg-background overflow-hidden" data-aipp-window={WINDOW_LABEL} data-aipp-slot="window-root">
            <div
                className="flex min-h-0 flex-1 flex-col bg-background overflow-hidden"
                data-aipp-slot="artifact-preview-main"
            >
                <ArtifactViewer
                    windowHeader
                    type={content?.type ?? null}
                    code={content?.code ?? ""}
                    previewUrl={session.previewUrl}
                    contentKey={content?.key ?? 0}
                    title={content?.data.name}
                    buildLogs={session.logs}
                    bridgeConfig={runtimeConfig}
                    storageTarget={storageTarget}
                    previewVersion={session.previewVersion}
                    readOnly={session.readOnly}
                    actions={actions}
                    previewOverride={choiceReference ? <SavedChoicePreview reference={choiceReference} readOnly={session.readOnly} /> : undefined}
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
            </div>

            <EnvironmentInstallDialog {...session.environmentDialog} />

            {artifactToSave && (
                <SaveArtifactDialog {...artifactToSave} isOpen onClose={() => setArtifactToSave(null)} />
            )}
        </div>
    );
}
