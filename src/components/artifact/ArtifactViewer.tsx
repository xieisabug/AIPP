import { Fragment, ReactNode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { save } from "@tauri-apps/plugin-dialog";
import { writeFile } from "@tauri-apps/plugin-fs";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { toast } from "sonner";
import {
    AlertTriangle,
    ChevronDown,
    Copy,
    Download,
    ExternalLink,
    Loader2,
    Maximize2,
    Minimize2,
    Monitor,
    MoreHorizontal,
    MousePointerClick,
    PanelTopOpen,
    RotateCw,
    Smartphone,
    Wand2,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Textarea } from "@/components/ui/textarea";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import ArtifactPreviewCodeBlock from "@/components/ArtifactPreviewCodeBlock";
import { ChoiceSegmented, type SegmentOption } from "@/components/choices/ChoiceControls";
import {
    MAC_TRAFFIC_LIGHTS_SAFE_LEFT,
    WindowControls,
    dragRegionProps,
    useCustomWindowControls,
    useFramelessTitleBar,
    useMacOverlayTitleBar,
} from "@/components/window/WindowTitleBar";
import { useArtifactStorage, type StorageTarget } from "@/hooks/useArtifactStorage";
import { useArtifactBridge } from "@/hooks/useArtifactBridge";
import type { LogLine } from "@/hooks/useArtifactEvents";
import type { ArtifactBridgeConfig, ArtifactVersionRef } from "@/data/ArtifactCollection";
import { DesktopMarkupPreview, ReadOnlyDrawioPreview } from "@/components/choices/ChoicePreview";
import type { ArtifactProjectBuild } from "@/hooks/useArtifactVersionBuild";
import { cn } from "@/utils/utils";
import MermaidPreview from "./MermaidPreview";
import MarkdownPreview from "./MarkdownPreview";
import DrawioEditor, { DrawioHistory, type DrawioGuard } from "./DrawioEditor";
import ProjectFrame, { readProjectFile, type ProjectFiles } from "./ProjectFrame";
import { countChanges, diffLines } from "./lineDiff";
import {
    ArtifactConsoleEntry,
    ArtifactPreviewType,
    PickedElement,
    buildElementEditRequest,
    buildFixReport,
    codeLanguageFor,
    codeLanguageForFile,
    injectConsoleScript,
    needsDevServer,
    previewTypeLabel,
    readPickMessage,
    readRuntimeConsoleMessage,
    sourceFileExtension,
    supportsElementPick,
} from "./artifactRuntime";

export type ArtifactViewerView = "preview" | "code" | "console";
type ConsoleFilter = "all" | "error" | "build" | "runtime";

const VIEWPORT_OPTIONS: SegmentOption<"desktop" | "phone">[] = [
    { value: "desktop", label: "桌面宽度", icon: <Monitor /> },
    { value: "phone", label: "手机宽度", icon: <Smartphone /> },
];

export interface ArtifactViewerProps {
    type: ArtifactPreviewType | null;
    code: string;
    /** React/Vue 的本机预览地址；为空表示服务器还在启动。 */
    previewUrl?: string | null;
    /** 每次载入新内容时变化：重建预览并清空运行时控制台。 */
    contentKey: string | number;
    title?: string;
    /** 标题左侧的轻量图标标识（收藏窗口、预览窗口可选）。 */
    icon?: ReactNode;
    /** 独立窗口模式：工具栏兼任统一桌面标题栏（支持拖动、macOS 红黄绿留位与 Windows 窗口按钮）。 */
    windowHeader?: boolean;
    /** 后端构建/启动日志。 */
    buildLogs: LogLine[];
    bridgeConfig?: ArtifactBridgeConfig;
    storageTarget?: StorageTarget;
    previewVersion?: ArtifactVersionRef;
    readOnly?: boolean;
    /** 侧栏等窄空间：工具栏只留图标。 */
    compact?: boolean;
    /** 宿主专属按钮（保存、临时配置等），放在工具栏右侧。 */
    actions?: ReactNode;
    /** 工具栏最末尾（视图切换之后）：关闭面板、窗口按钮等。 */
    toolbarEnd?: ReactNode;
    /** 替代默认预览（比选快照等引用型内容）。 */
    previewOverride?: ReactNode;
    /** 加载中界面顶部的内容（收藏项的图标与名称）。 */
    loadingHeader?: ReactNode;
    /** 把报错或「选择元素修改」的要求填进原会话输入框；返回 false 表示没有界面接收。不传则不显示这两个操作。 */
    onFixWithAI?: (report: string, attachments?: string[]) => Promise<boolean>;
    /**
     * 「选择元素修改」时在后台截取选中元素，返回本机图片路径，随修改要求一起加进输入框。
     * 不传则只附带元素定位（收藏、旧版本等没有可截图的工作区文件）。
     */
    onCaptureElement?: (selector: string, size: { width: number; height: number }) => Promise<string>;
    /** 在独立窗口打开（侧栏使用）。 */
    onOpenInWindow?: () => void;
    /** Draw.io 编辑后的最新内容。 */
    onCodeChange?: (code: string) => void;
    drawioGuard?: React.RefObject<DrawioGuard | null>;
    drawioWindow?: string;
    onDrawioSaved?: (version: number | null, xml: string) => void;
    /** 多文件版本的全部文件（`type === "project"` 时使用）与入口。 */
    projectFiles?: ProjectFiles | null;
    /** 多文件版本的 Bun 构建（会话 Artifact 才有）：构建过则预览构建输出，否则带 package.json 时提供构建入口。 */
    projectBuild?: ArtifactProjectBuild;
    entryFile?: string;
    /** 会话 Artifact 的版本：多于一个时工具栏可切换。 */
    versions?: { version: number; created_at: string }[];
    currentVersion?: number;
    onSelectVersion?: (version: number) => void;
    /** 读取某个版本的文件；提供后代码视图可「与上一版对比」。 */
    loadVersionFiles?: (version: number) => Promise<{ entryFile: string; files: ProjectFiles } | null>;
}

function formatVersionTime(value: string): string {
    const date = new Date(value);
    if (Number.isNaN(date.getTime())) return value;
    return date.toLocaleString(undefined, { month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" });
}

const MAX_RUNTIME_ENTRIES = 500;
/** 提交修改要求时最多等元素截图多久（React/Vue 截图要启动一次后台预览）。 */
const CAPTURE_WAIT_MS = 20_000;

function buildLogLevel(type: LogLine["type"]): ArtifactConsoleEntry["level"] {
    return type === "error" ? "error" : type === "success" ? "success" : "log";
}

/**
 * Artifact 统一查看器：预览窗口、侧栏与收藏窗口共用。
 * 负责渲染各类型内容、代码视图、控制台（构建日志 + 页面运行时输出）与报错交给 AI。
 */
export default function ArtifactViewer({
    type,
    code,
    previewUrl,
    contentKey,
    title,
    icon,
    windowHeader = false,
    buildLogs,
    bridgeConfig,
    storageTarget,
    previewVersion,
    readOnly: readOnlyAtOpen,
    compact = false,
    actions,
    toolbarEnd,
    previewOverride,
    loadingHeader,
    onFixWithAI: requestFix,
    onCaptureElement,
    onOpenInWindow,
    onCodeChange,
    drawioGuard,
    drawioWindow,
    onDrawioSaved,
    projectFiles,
    projectBuild,
    entryFile,
    versions = [],
    currentVersion,
    onSelectVersion,
    loadVersionFiles,
}: ArtifactViewerProps) {
    const rootRef = useRef<HTMLDivElement | null>(null);
    const previewAreaRef = useRef<HTMLDivElement | null>(null);
    const urlIframeRef = useRef<HTMLIFrameElement | null>(null);
    const macOverlay = useMacOverlayTitleBar();
    const customWindowControls = useCustomWindowControls();
    const framelessTitleBar = useFramelessTitleBar();
    const drag = windowHeader ? dragRegionProps(framelessTitleBar) : {};
    const [selectedView, setView] = useState<ArtifactViewerView>("preview");
    const [drawioToolbar, setDrawioToolbar] = useState<HTMLDivElement | null>(null);
    const [viewport, setViewport] = useState<"desktop" | "phone">("desktop");
    const [consoleFilter, setConsoleFilter] = useState<ConsoleFilter>("all");
    const sourceOnly = type === "powershell" || type === "applescript";
    const view = sourceOnly ? "code" : selectedView;
    const [runtimeEntries, setRuntimeEntries] = useState<ArtifactConsoleEntry[]>([]);
    const [reloadNonce, setReloadNonce] = useState(0);
    const [isFullscreen, setIsFullscreen] = useState(false);
    const [mermaidSvg, setMermaidSvg] = useState<string | null>(null);
    const [isSendingFix, setIsSendingFix] = useState(false);
    const [codeFile, setCodeFile] = useState<string | null>(null);
    const [buildOutputDir, setBuildOutputDir] = useState("dist");
    // 与上一版对比：上一版的文件（按版本缓存一份）与是否显示对比
    const [comparing, setComparing] = useState(false);
    const [previousFiles, setPreviousFiles] = useState<{ version: number; entryFile: string; files: ProjectFiles } | null>(null);
    const [compareError, setCompareError] = useState("");
    // 选择元素修改：picking = 页面处于点选模式；picked = 已点中、等待填写修改要求的元素
    const [picking, setPicking] = useState(false);
    const [picked, setPicked] = useState<PickedElement | null>(null);
    const [editInstruction, setEditInstruction] = useState("");
    const [isSendingEdit, setIsSendingEdit] = useState(false);
    // 选中元素的截图：点中后就在后台开始，提交时等它（最多 CAPTURE_WAIT_MS）
    const [captureState, setCaptureState] = useState<"idle" | "capturing" | "done" | "failed">("idle");
    const captureRef = useRef<Promise<string | null> | null>(null);
    const onCaptureElementRef = useRef(onCaptureElement);
    onCaptureElementRef.current = onCaptureElement;

    const readOnly = readOnlyAtOpen ?? (currentVersion !== undefined && versions.length > 0 && currentVersion < versions[0].version);
    const onFixWithAI = readOnly ? undefined : requestFix;
    const dbTarget: StorageTarget | undefined = type === "react" || type === "vue"
        ? storageTarget ?? (previewVersion ? { kind: "version", ...previewVersion } : undefined)
        : undefined;
    const storage = useArtifactStorage(dbTarget);
    const effectiveConfig = { ...bridgeConfig, db_id: storage?.binding?.db_id ?? undefined,
        read_only: readOnly || storage?.binding?.read_only };
    const { sendConfig } = useArtifactBridge({
        iframeRef: urlIframeRef,
        config: effectiveConfig,
        storageTarget: dbTarget,
        previewVersion,
        allowedOrigins: ["http://localhost", "http://127.0.0.1"],
    });

    useEffect(() => {
        sendConfig();
    }, [sendConfig, effectiveConfig.db_id, bridgeConfig?.assistant_id, readOnly]);

    // 新内容：回到预览、清空运行时输出
    useEffect(() => {
        setRuntimeEntries([]);
        setMermaidSvg(null);
        setView("preview");
        setViewport("desktop");
        setConsoleFilter("all");
        setCodeFile(null);
        setPicking(false);
        setPicked(null);
        setComparing(false);
        setCompareError("");
        captureRef.current = null;
        setCaptureState("idle");
    }, [contentKey]);

    const startElementCapture = (selector: string) => {
        const capture = onCaptureElementRef.current;
        if (!capture || !selector) {
            captureRef.current = null;
            setCaptureState("idle");
            return;
        }
        const area = previewAreaRef.current?.getBoundingClientRect();
        const size = { width: Math.round(area?.width || 1024), height: Math.round(area?.height || 768) };
        setCaptureState("capturing");
        const pending: Promise<string | null> = capture(selector, size).then(
            (path) => {
                if (captureRef.current === pending) setCaptureState("done");
                return path;
            },
            (error) => {
                console.warn("[ArtifactViewer] element screenshot failed", error);
                if (captureRef.current === pending) setCaptureState("failed");
                return null;
            },
        );
        captureRef.current = pending;
    };

    // 只接收本查看器内 iframe 里的诊断脚本消息
    useEffect(() => {
        const handleMessage = (event: MessageEvent) => {
            const entry = readRuntimeConsoleMessage(event.data);
            const pick = entry ? null : readPickMessage(event.data);
            if (!entry && !pick) return;
            const frames = previewAreaRef.current?.querySelectorAll("iframe") ?? [];
            const fromOwnFrame = Array.from(frames).some((frame) => frame.contentWindow === event.source);
            if (!fromOwnFrame) return;
            if (pick) {
                setPicking(false);
                if (pick.state === "picked") {
                    setPicked(pick.element);
                    setEditInstruction("");
                    startElementCapture(pick.element.selector);
                }
                return;
            }
            if (!entry) return;
            setRuntimeEntries((prev) =>
                prev.length >= MAX_RUNTIME_ENTRIES ? [...prev.slice(1), entry] : [...prev, entry],
            );
        };
        window.addEventListener("message", handleMessage);
        return () => window.removeEventListener("message", handleMessage);
    }, []);

    useEffect(() => {
        const handleChange = () => setIsFullscreen(document.fullscreenElement === rootRef.current);
        document.addEventListener("fullscreenchange", handleChange);
        return () => document.removeEventListener("fullscreenchange", handleChange);
    }, []);

    const consoleEntries = useMemo<ArtifactConsoleEntry[]>(
        () => [
            ...buildLogs.map((log, index) => ({
                level: buildLogLevel(log.type),
                message: log.message,
                source: "build" as const,
                time: index,
            })),
            ...runtimeEntries,
        ],
        [buildLogs, runtimeEntries],
    );
    const errorCount = useMemo(() => consoleEntries.filter((entry) => entry.level === "error").length, [consoleEntries]);
    const runtimeErrorCount = useMemo(
        () => runtimeEntries.filter((entry) => entry.level === "error").length,
        [runtimeEntries],
    );

    const htmlDocument = useMemo(
        () => (type === "html" || type === "svg" || type === "xml" ? injectConsoleScript(code) : ""),
        [type, code],
    );

    const isWaitingForServer = needsDevServer(type) && !previewUrl;
    const isWaitingForFiles = type === "project" && !projectFiles;
    const isReady = type !== null && !isWaitingForServer && !isWaitingForFiles;
    const projectFileNames = useMemo(() => (projectFiles ? Object.keys(projectFiles).sort() : []), [projectFiles]);
    const shownCodeFile = codeFile ?? entryFile ?? projectFileNames[0] ?? null;

    const reload = useCallback(() => {
        setRuntimeEntries([]);
        setPicking(false);
        setReloadNonce((n) => n + 1);
    }, []);

    /** 通知预览页面进入/退出点选模式（页面里的诊断脚本只认父窗口发来的指令）。 */
    const postPickCommand = useCallback((command: "start" | "stop") => {
        const frames = previewAreaRef.current?.querySelectorAll("iframe") ?? [];
        for (const frame of Array.from(frames)) {
            try {
                frame.contentWindow?.postMessage({ __aippArtifactPick: command }, "*");
            } catch {
                // 页面已卸载
            }
        }
    }, []);

    const canPickElement = Boolean(onFixWithAI) && supportsElementPick(type) && isReady && !previewOverride;

    const togglePicking = useCallback(() => {
        if (picking) {
            postPickCommand("stop");
            setPicking(false);
            return;
        }
        setPicked(null);
        setView("preview");
        setPicking(true);
        postPickCommand("start");
    }, [picking, postPickCommand]);

    // 离开预览时退出点选模式
    useEffect(() => {
        if (view !== "preview" && picking) {
            postPickCommand("stop");
            setPicking(false);
        }
    }, [view, picking, postPickCommand]);

    // 点了工具栏按钮后焦点还在宿主页面，页面里收不到 Esc：宿主这边也接 Esc
    useEffect(() => {
        if (!picking) return;
        const handleKey = (event: KeyboardEvent) => {
            if (event.key !== "Escape") return;
            event.preventDefault();
            postPickCommand("stop");
            setPicking(false);
        };
        window.addEventListener("keydown", handleKey, true);
        return () => window.removeEventListener("keydown", handleKey, true);
    }, [picking, postPickCommand]);

    const sendElementEdit = useCallback(async () => {
        if (!onFixWithAI || !picked || !editInstruction.trim()) return;
        setIsSendingEdit(true);
        try {
            const pending = captureRef.current;
            const screenshot = pending
                ? await Promise.race([pending, new Promise<null>((resolve) => setTimeout(() => resolve(null), CAPTURE_WAIT_MS))])
                : null;
            const delivered = await onFixWithAI(
                buildElementEditRequest({
                    title,
                    type,
                    version: currentVersion,
                    element: picked,
                    instruction: editInstruction,
                    withScreenshot: Boolean(screenshot),
                }),
                screenshot ? [screenshot] : undefined,
            );
            if (delivered) {
                toast.success("已把修改要求填入会话输入框");
                setPicked(null);
                setEditInstruction("");
            } else {
                toast.error("没有打开该 Artifact 所在的会话，请先打开原会话再试");
            }
        } finally {
            setIsSendingEdit(false);
        }
    }, [onFixWithAI, picked, editInstruction, title, type, currentVersion]);

    // 上一版：版本列表按新到旧排列，取当前版本的下一项
    const currentIndex = currentVersion === undefined ? -1 : versions.findIndex((item) => item.version === currentVersion);
    const previousVersion = currentIndex >= 0 ? versions[currentIndex + 1]?.version : undefined;
    const canCompare = Boolean(loadVersionFiles) && previousVersion !== undefined;

    const toggleCompare = useCallback(async () => {
        if (comparing) {
            setComparing(false);
            return;
        }
        setComparing(true);
        if (!loadVersionFiles || previousVersion === undefined || previousFiles?.version === previousVersion) return;
        setCompareError("");
        try {
            const loaded = await loadVersionFiles(previousVersion);
            if (loaded) setPreviousFiles({ version: previousVersion, ...loaded });
            else setCompareError(`v${previousVersion} 已不存在`);
        } catch (error) {
            setCompareError(`读取 v${previousVersion} 失败：${String(error)}`);
        }
    }, [comparing, loadVersionFiles, previousVersion, previousFiles]);

    const toggleFullscreen = useCallback(async () => {
        try {
            if (document.fullscreenElement) {
                await document.exitFullscreen();
            } else {
                await rootRef.current?.requestFullscreen();
            }
        } catch (error) {
            toast.error(`无法切换全屏：${String(error)}`);
        }
    }, []);

    const copyCode = useCallback(async () => {
        try {
            await writeText(code);
            toast.success("代码已复制");
        } catch (error) {
            toast.error(`复制失败：${String(error)}`);
        }
    }, [code]);

    const saveToFile = useCallback(
        async (content: string, extension: string, label: string) => {
            try {
                const baseName = (title || "artifact").replace(/[\\/:*?"<>|]/g, "_").slice(0, 80) || "artifact";
                const filePath = await save({
                    defaultPath: `${baseName}.${extension}`,
                    filters: [{ name: label, extensions: [extension] }],
                });
                if (!filePath) return;
                await writeFile(filePath, new TextEncoder().encode(content));
                toast.success(`已保存到 ${filePath}`);
            } catch (error) {
                toast.error(`保存失败：${String(error)}`);
            }
        },
        [title],
    );

    const fixReport = useMemo(
        () => buildFixReport({ title, type, entries: consoleEntries }),
        [title, type, consoleEntries],
    );

    const sendFix = useCallback(async () => {
        if (!onFixWithAI || !fixReport) return;
        setIsSendingFix(true);
        try {
            const delivered = await onFixWithAI(fixReport);
            if (delivered) {
                toast.success("已把报错填入会话输入框");
            } else {
                toast.error("没有打开该 Artifact 所在的会话，请先打开原会话再试");
            }
        } finally {
            setIsSendingFix(false);
        }
    }, [onFixWithAI, fixReport]);

    const renderLoading = () => {
        const recent = buildLogs.slice(-6);
        const lastError = [...buildLogs].reverse().find((log) => log.type === "error");
        return (
            <div className="flex-1 flex flex-col items-center justify-center gap-4 p-6 text-center">
                {loadingHeader}
                {lastError ? (
                    <AlertTriangle className="h-6 w-6 text-destructive" />
                ) : (
                    <Loader2 className="h-6 w-6 animate-spin text-muted-foreground" />
                )}
                <div className="w-full max-w-xl space-y-1 text-sm">
                    {recent.length === 0 ? (
                        <p className="text-muted-foreground">{type === null ? "等待预览数据…" : "正在启动预览…"}</p>
                    ) : (
                        recent.map((log, index) => (
                            <p
                                key={index}
                                className={cn(
                                    "break-words",
                                    log.type === "error" ? "text-destructive" : "text-muted-foreground",
                                    index === recent.length - 1 && log.type !== "error" && "text-foreground",
                                )}
                            >
                                {log.message}
                            </p>
                        ))
                    )}
                </div>
                {buildLogs.length > recent.length && (
                    <Button variant="ghost" size="sm" onClick={() => setView("console")}>
                        查看完整日志
                    </Button>
                )}
            </div>
        );
    };

    const renderPreview = () => {
        if (previewOverride) return <Fragment key={reloadNonce}>{previewOverride}</Fragment>;
        if (!isReady) return renderLoading();
        switch (type) {
            case "mermaid":
                return (
                    <MermaidPreview
                        key={contentKey}
                        code={code}
                        onRendered={(result) => {
                            if ("svg" in result) {
                                setMermaidSvg(result.svg);
                            } else {
                                setMermaidSvg(null);
                                setRuntimeEntries((prev) => [
                                    ...prev,
                                    { level: "error", message: result.error, source: "runtime", time: Date.now() },
                                ]);
                            }
                        }}
                    />
                );
            case "markdown":
            case "md":
                return <MarkdownPreview code={code} />;
            case "drawio": {
                const props = {
                    xml: code, version: previewVersion, latest: versions[0]?.version,
                    onSelect: onSelectVersion, onExport: (xml: string) => void saveToFile(xml, "drawio", "Draw.io"),
                };
                if (readOnly) return (
                    <>
                        <DrawioHistory key={contentKey} {...props} />
                        <ReadOnlyDrawioPreview key={`history-${contentKey}`} title={title || "Draw.io"} content={code} fill />
                    </>
                );
                return (
                    <DrawioEditor
                        key={contentKey}
                        {...props}
                        guard={drawioGuard}
                        toolbar={drawioToolbar}
                        windowName={drawioWindow}
                        collectionId={storageTarget?.kind === "collection" ? storageTarget.id : undefined}
                        onChange={onCodeChange}
                        onSaved={onDrawioSaved}
                    />
                );
            }
            case "html":
                return (
                    <DesktopMarkupPreview
                        key={`${contentKey}-${reloadNonce}`}
                        code={htmlDocument}
                        conversationId={previewVersion?.conversation_id}
                        scripts
                        fill
                        title={title || "Artifact"}
                    />
                );
            case "svg":
            case "xml":
                return (
                    <iframe
                        key={`${contentKey}-${reloadNonce}`}
                        srcDoc={htmlDocument}
                        className="flex-1 w-full min-h-0 border-0 bg-white"
                        sandbox="allow-scripts allow-same-origin allow-forms allow-popups"
                        title={title || "Artifact"}
                    />
                );
            case "project":
                if (projectBuild?.url) {
                    return (
                        <iframe
                            key={`${contentKey}-${reloadNonce}-build`}
                            src={projectBuild.url}
                            className="flex-1 w-full min-h-0 border-0 bg-white"
                            sandbox="allow-scripts"
                            referrerPolicy="no-referrer"
                            title={title || "Artifact"}
                            data-aipp-slot="artifact-viewer-build-frame"
                        />
                    );
                }
                return (
                    <ProjectFrame
                        key={`${contentKey}-${reloadNonce}`}
                        title={title || "Artifact"}
                        files={projectFiles!}
                        conversationId={previewVersion?.conversation_id}
                        entry={entryFile ?? projectFileNames[0] ?? ""}
                    />
                );
            case "react":
            case "vue":
                if (dbTarget && !storage?.binding) {
                    return storage?.error ? <div className="space-y-2 p-4"><p role="alert">{storage.error}</p><Button size="sm" variant="outline" onClick={storage.retry}>重试</Button></div> : renderLoading();
                }
                return (
                    <iframe
                        key={`${contentKey}-${reloadNonce}-${effectiveConfig.db_id ?? ""}`}
                        ref={urlIframeRef}
                        src={previewUrl ?? undefined}
                        className="flex-1 w-full min-h-0 border-0 bg-white"
                        sandbox="allow-scripts allow-same-origin allow-forms allow-popups"
                        title={title || "Artifact"}
                        onLoad={() => setTimeout(sendConfig, 100)}
                    />
                );
            default:
                return renderLoading();
        }
    };

    const renderConsole = () => {
        const filteredEntries = consoleEntries.filter((entry) => {
            if (consoleFilter === "error") return entry.level === "error";
            if (consoleFilter === "build") return entry.source === "build";
            if (consoleFilter === "runtime") return entry.source !== "build";
            return true;
        });
        const filterItems: { key: ConsoleFilter; label: string; count: number }[] = [
            { key: "all", label: "全部", count: consoleEntries.length },
            { key: "error", label: "错误", count: errorCount },
            { key: "build", label: "构建", count: buildLogs.length },
            { key: "runtime", label: "页面", count: runtimeEntries.length },
        ];
        return (
            <div className="flex flex-1 flex-col min-h-0 bg-background">
                <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border/60 bg-muted/25 px-3 py-1.5 text-xs text-muted-foreground">
                    <div className="inline-flex items-center gap-0.5 rounded-md bg-muted/60 p-0.5" role="group" aria-label="日志筛选">
                        {filterItems.map((item) => {
                            const active = consoleFilter === item.key;
                            return (
                                <button
                                    key={item.key}
                                    type="button"
                                    aria-pressed={active}
                                    onClick={() => setConsoleFilter(item.key)}
                                    className={cn(
                                        "inline-flex h-6 items-center gap-1 rounded-[4px] px-2 text-xs transition-colors",
                                        active
                                            ? "bg-background font-medium text-foreground shadow-2xs"
                                            : "text-muted-foreground hover:text-foreground",
                                    )}
                                >
                                    <span>{item.label}</span>
                                    <span className={cn("text-[11px] tabular-nums", item.key === "error" && item.count > 0 ? "text-destructive" : "text-muted-foreground")}>
                                        {item.count}
                                    </span>
                                </button>
                            );
                        })}
                    </div>
                    <div className="flex items-center gap-1.5">
                        {onFixWithAI && fixReport && (
                            <Button variant="outline" size="sm" className="h-7 gap-1.5 px-2.5 text-xs" onClick={() => void sendFix()} disabled={isSendingFix}>
                                <Wand2 className="h-3.5 w-3.5" />
                                让 AI 修复
                            </Button>
                        )}
                        <Button
                            variant="ghost"
                            size="sm"
                            className="h-7 px-2 text-xs text-muted-foreground hover:text-foreground"
                            onClick={() => setRuntimeEntries([])}
                            disabled={runtimeEntries.length === 0}
                        >
                            清空运行输出
                        </Button>
                    </div>
                </div>
                <div className="flex-1 overflow-auto px-3 py-2 font-mono text-xs leading-5">
                    {filteredEntries.length === 0 ? (
                        <p className="py-6 text-center font-sans text-xs text-muted-foreground">暂无输出</p>
                    ) : (
                        filteredEntries.map((entry, index) => (
                            <div
                                key={index}
                                className={cn(
                                    "flex items-baseline gap-2.5 border-b border-border/50 px-1.5 py-1.5 whitespace-pre-wrap break-words last:border-b-0",
                                    entry.level === "error" && "text-destructive",
                                    entry.level === "warn" && "font-medium text-foreground",
                                    (entry.level === "debug" || entry.level === "log" || entry.level === "info") &&
                                        entry.source === "build" &&
                                        "text-muted-foreground",
                                )}
                            >
                                <span
                                    className={cn(
                                        "inline-flex w-10 shrink-0 justify-center rounded px-1 py-px font-sans text-[10.5px] select-none",
                                        entry.level === "error"
                                            ? "bg-destructive/10 text-destructive"
                                            : entry.level === "warn"
                                              ? "bg-amber-500/10 text-amber-600 dark:text-amber-400"
                                              : "bg-muted text-muted-foreground",
                                    )}
                                >
                                    {entry.level === "error"
                                        ? "错误"
                                        : entry.source === "build"
                                          ? "构建"
                                          : entry.level === "warn"
                                            ? "警告"
                                            : "页面"}
                                </span>
                                <span className="min-w-0 flex-1">{entry.message}</span>
                            </div>
                        ))
                    )}
                </div>
            </div>
        );
    };

    const renderDiff = (current: string, fileName: string | null) => {
        if (compareError) return <p className="p-3 text-xs text-destructive">{compareError}</p>;
        if (!previousFiles || previousFiles.version !== previousVersion) {
            return <p className="p-3 text-xs text-muted-foreground">正在读取 v{previousVersion}…</p>;
        }
        const name = fileName ?? previousFiles.entryFile;
        const before = previousFiles.files[name] !== undefined ? readProjectFile(previousFiles.files, name) : "";
        const lines = diffLines(before, current);
        const { added, removed } = countChanges(lines);
        return (
            <div className="flex-1 overflow-auto min-h-0" data-aipp-slot="artifact-viewer-diff">
                <p className="sticky top-0 border-b border-border/60 bg-muted/30 px-3 py-1.5 text-xs text-muted-foreground backdrop-blur-xs">
                    {added === 0 && removed === 0
                        ? `与 v${previousVersion} 相同`
                        : `相比 v${previousVersion}：+${added} 行，-${removed} 行`}
                    {previousFiles.files[name] === undefined && "（上一版没有这个文件）"}
                </p>
                <pre className="m-0 py-2 font-mono text-xs leading-5">
                    {lines.map((line, index) => (
                        <div
                            key={index}
                            className={cn(
                                "flex whitespace-pre-wrap break-all px-3 py-px",
                                line.kind === "add" && "bg-emerald-500/10 text-foreground",
                                line.kind === "del" && "bg-destructive/10 text-muted-foreground line-through decoration-muted-foreground/40",
                            )}
                        >
                            <span
                                className={cn(
                                    "w-4 shrink-0 select-none",
                                    line.kind === "add"
                                        ? "text-emerald-600 dark:text-emerald-400"
                                        : line.kind === "del"
                                          ? "text-destructive"
                                          : "text-muted-foreground",
                                )}
                            >
                                {line.kind === "add" ? "+" : line.kind === "del" ? "-" : ""}
                            </span>
                            <span className="min-w-0 flex-1">{line.text || " "}</span>
                        </div>
                    ))}
                </pre>
            </div>
        );
    };

    const renderCode = () => {
        const projectFile = projectFiles && shownCodeFile ? shownCodeFile : null;
        const currentText = projectFile ? readProjectFile(projectFiles!, projectFile) : code;
        return (
            <div className="flex flex-1 flex-col min-h-0 bg-background">
                <div className="flex items-center gap-2 border-b border-border/60 bg-muted/25 px-3 py-1.5 text-xs text-muted-foreground">
                    {projectFiles ? (
                        <>
                            <span>文件</span>
                            <Select value={shownCodeFile ?? ""} onValueChange={setCodeFile}>
                                <SelectTrigger aria-label="工程文件" size="sm" className="min-w-0 max-w-full bg-background px-2 text-xs data-[size=sm]:h-7">
                                    <SelectValue />
                                </SelectTrigger>
                                <SelectContent>
                                    {projectFileNames.map((name) => (
                                        <SelectItem key={name} value={name}>
                                            {name === entryFile ? `${name}（入口）` : name}
                                        </SelectItem>
                                    ))}
                                </SelectContent>
                            </Select>
                            <span className="shrink-0 tabular-nums">共 {projectFileNames.length} 个</span>
                        </>
                    ) : (
                        <span className="truncate font-mono text-[11.5px] text-muted-foreground">
                            {type ? `${previewTypeLabel(type)} 源码` : "源码"}
                        </span>
                    )}
                    <div className="ml-auto flex shrink-0 items-center gap-1">
                        {canCompare && (
                            <Button
                                variant="ghost"
                                size="sm"
                                className="h-7 px-2 text-xs aria-pressed:bg-background aria-pressed:text-foreground aria-pressed:shadow-2xs"
                                aria-pressed={comparing}
                                onClick={() => void toggleCompare()}
                            >
                                对比 v{previousVersion}
                            </Button>
                        )}
                        {currentText && (
                            <Button
                                variant="ghost"
                                size="sm"
                                className="h-7 gap-1 px-2 text-xs text-muted-foreground hover:text-foreground"
                                onClick={() =>
                                    void writeText(currentText)
                                        .then(() => toast.success("代码已复制"))
                                        .catch((error) => toast.error(`复制失败：${String(error)}`))
                                }
                            >
                                <Copy className="size-3.5" />
                                复制
                            </Button>
                        )}
                    </div>
                </div>
                {comparing && canCompare ? (
                    renderDiff(currentText, projectFile)
                ) : (
                    <div className="flex-1 overflow-auto min-h-0 p-4">
                        <div className="w-full [&_pre]:!overflow-visible [&_pre]:!m-0 [&_pre]:!p-0 [&_pre]:!bg-transparent">
                            <ArtifactPreviewCodeBlock
                                language={projectFile ? codeLanguageForFile(projectFile) : codeLanguageFor(type)}
                                className="bg-transparent"
                            >
                                {currentText}
                            </ArtifactPreviewCodeBlock>
                        </div>
                    </div>
                )}
            </div>
        );
    };

    const iconSize = "size-3.5";
    const compactBtnClass = "size-7 text-muted-foreground hover:bg-muted/70 hover:text-foreground";
    const canExportSvg = type === "mermaid" ? Boolean(mermaidSvg) : type === "svg";
    // 多文件工程导出入口文件，扩展名跟随入口
    const exportExtension =
        type === "project" ? entryFile?.split(".").pop() || "txt" : type ? sourceFileExtension(type) : "txt";
    const supportsViewport =
        !compact &&
        isReady &&
        !sourceOnly &&
        !previewOverride &&
        (type === "html" || type === "react" || type === "vue" || type === "project");
    const canOpenInBrowser = Boolean(previewUrl && needsDevServer(type) && !compact && !readOnly);
    const hasOverflowMenu = Boolean((type && code) || canOpenInBrowser || !onOpenInWindow);

    return (
        <div ref={rootRef} className={cn("flex flex-1 flex-col min-h-0 bg-background", type === "drawio" && "@container/diagram")} data-aipp-slot="artifact-viewer">
            <div
                {...drag}
                className={cn(
                    "flex flex-shrink-0 select-none items-center gap-2 border-b border-border/60 bg-background",
                    windowHeader ? "h-12 pr-3" : compact ? "h-10 px-2" : "h-11 px-3",
                    type === "drawio" && "@max-[530px]/diagram:h-auto @max-[530px]/diagram:flex-wrap @max-[530px]/diagram:gap-y-1 @max-[530px]/diagram:py-1",
                )}
                style={
                    windowHeader
                        ? { paddingLeft: macOverlay ? MAC_TRAFFIC_LIGHTS_SAFE_LEFT : 14 }
                        : undefined
                }
                data-aipp-slot="artifact-viewer-toolbar"
            >
                <div className="flex min-w-0 flex-1 items-center gap-2" {...drag}>
                    {icon && (
                        <span
                            className="flex size-6 shrink-0 items-center justify-center overflow-hidden rounded-md border border-border/60 bg-muted/60 text-sm [&>svg]:pointer-events-none [&>svg]:size-3.5"
                            {...drag}
                        >
                            {icon}
                        </span>
                    )}
                    <div className={cn("flex min-w-0 items-center gap-1.5", type === "drawio" && "@max-[600px]/diagram:hidden")} title={title} {...drag}>
                        {title && (
                            <span className="truncate text-sm font-medium text-foreground" {...drag}>
                                {title}
                            </span>
                        )}
                        {type && (
                            <span
                                className="shrink-0 rounded border border-border/80 px-1.5 py-px text-[10px] leading-4 text-muted-foreground"
                                {...drag}
                            >
                                {previewTypeLabel(type)}
                            </span>
                        )}
                    </div>
                    {versions.length > 1 && currentVersion !== undefined && onSelectVersion && (
                        <DropdownMenu>
                            <DropdownMenuTrigger asChild>
                                <Button
                                    variant="ghost"
                                    size="sm"
                                    className="h-6 shrink-0 gap-1 rounded-md bg-muted/60 px-2 text-xs text-muted-foreground hover:bg-muted hover:text-foreground"
                                    aria-label="切换版本"
                                >
                                    v{currentVersion}
                                    {readOnly && <span className={cn("text-muted-foreground", type === "drawio" && "@max-[540px]/diagram:hidden")}>（旧版只读）</span>}
                                    <ChevronDown className="size-3" />
                                </Button>
                            </DropdownMenuTrigger>
                            <DropdownMenuContent align="start" className="max-h-80 overflow-auto">
                                {versions.map((item, index) => (
                                    <DropdownMenuItem
                                        key={item.version}
                                        onSelect={() => onSelectVersion(item.version)}
                                        className={cn("justify-between gap-4", item.version === currentVersion && "font-medium")}
                                    >
                                        <span>v{item.version}</span>
                                        <span className="text-xs text-muted-foreground">
                                            {formatVersionTime(item.created_at)}
                                            {index === 0 && " · 最新"}
                                        </span>
                                    </DropdownMenuItem>
                                ))}
                            </DropdownMenuContent>
                        </DropdownMenu>
                    )}
                    {readOnly && versions.length < 2 && (
                        <span
                            className="shrink-0 rounded-md border border-amber-500/35 bg-amber-500/10 px-1.5 py-0.5 text-[11px] leading-none text-amber-700 dark:text-amber-400"
                            {...drag}
                        >
                            旧版只读
                        </span>
                    )}
                    <div className="min-w-2 flex-1 self-stretch" {...drag} />
                </div>

                {!sourceOnly && (
                    <Tabs value={view} onValueChange={(value) => setView(value as ArtifactViewerView)}
                        className={cn("shrink-0", type === "drawio" && "@max-[530px]/diagram:order-last @max-[530px]/diagram:w-full")}>
                        <TabsList className="h-7 gap-0.5 rounded-md bg-muted/55 p-0.5">
                            <TabsTrigger
                                value="preview"
                                className="h-6 rounded-[4px] px-2.5 text-xs text-muted-foreground data-[state=active]:bg-background data-[state=active]:text-foreground data-[state=active]:shadow-2xs"
                            >
                                预览
                            </TabsTrigger>
                            <TabsTrigger
                                value="code"
                                disabled={!code && !projectFiles}
                                className="h-6 rounded-[4px] px-2.5 text-xs text-muted-foreground data-[state=active]:bg-background data-[state=active]:text-foreground data-[state=active]:shadow-2xs"
                            >
                                代码
                            </TabsTrigger>
                            <TabsTrigger
                                value="console"
                                className="h-6 rounded-[4px] px-2.5 text-xs text-muted-foreground data-[state=active]:bg-background data-[state=active]:text-foreground data-[state=active]:shadow-2xs"
                            >
                                控制台
                                {errorCount > 0 && (
                                    <span className="ml-1 rounded-full bg-destructive px-1.5 text-[10px] leading-4 text-destructive-foreground">
                                        {errorCount}
                                    </span>
                                )}
                            </TabsTrigger>
                        </TabsList>
                    </Tabs>
                )}

                <div className="flex shrink-0 items-center gap-1">
                    {supportsViewport && view === "preview" && (
                        <ChoiceSegmented
                            label="预览宽度"
                            value={viewport}
                            options={VIEWPORT_OPTIONS}
                            onChange={setViewport}
                        />
                    )}
                    {canPickElement && (
                        <Button
                            variant="ghost"
                            size="icon"
                            iconLabel={picking ? "退出选择元素" : "选择元素修改"}
                            aria-pressed={picking}
                            className={cn(compactBtnClass, "aria-pressed:bg-muted aria-pressed:text-foreground")}
                            onClick={togglePicking}
                        >
                            <MousePointerClick className={iconSize} />
                        </Button>
                    )}
                    {isReady && (type === "html" || type === "svg" || type === "xml" || type === "project" || needsDevServer(type)) && (
                        <Button variant="ghost" size="icon" iconLabel="重新加载" className={compactBtnClass} onClick={reload}>
                            <RotateCw className={iconSize} />
                        </Button>
                    )}
                    {type === "drawio" && !readOnly && <div ref={setDrawioToolbar} className="flex items-center gap-2 empty:hidden" />}
                    {actions}
                    {onOpenInWindow && (
                        <Button
                            variant="ghost"
                            size="icon"
                            iconLabel="在预览窗口打开"
                            className={compactBtnClass}
                            onClick={onOpenInWindow}
                            disabled={!type && buildLogs.length === 0}
                        >
                            <PanelTopOpen className={iconSize} />
                        </Button>
                    )}
                    {hasOverflowMenu && (
                        <DropdownMenu>
                            <DropdownMenuTrigger asChild>
                                <Button variant="ghost" size="icon" iconLabel="更多操作" className={compactBtnClass}>
                                    <MoreHorizontal className={iconSize} />
                                </Button>
                            </DropdownMenuTrigger>
                            <DropdownMenuContent align="end" className="w-48">
                                {type && code && (
                                    <>
                                        <DropdownMenuItem onSelect={() => void copyCode()}>
                                            <Copy className="size-3.5" />
                                            复制代码
                                        </DropdownMenuItem>
                                        <DropdownMenuItem
                                            onSelect={() =>
                                                void saveToFile(code, exportExtension, previewTypeLabel(type))
                                            }
                                        >
                                            <Download className="size-3.5" />
                                            保存源文件（.{exportExtension}）
                                        </DropdownMenuItem>
                                        {canExportSvg && (
                                            <DropdownMenuItem
                                                onSelect={() => void saveToFile(type === "svg" ? code : mermaidSvg ?? "", "svg", "SVG")}
                                            >
                                                <Download className="size-3.5" />
                                                导出 SVG 图片
                                            </DropdownMenuItem>
                                        )}
                                    </>
                                )}
                                {canOpenInBrowser && (
                                    <DropdownMenuItem onSelect={() => void openUrl(previewUrl!)}>
                                        <ExternalLink className="size-3.5" />
                                        在浏览器中打开
                                    </DropdownMenuItem>
                                )}
                                {!onOpenInWindow && (
                                    <>
                                        {(Boolean(type && code) || canOpenInBrowser) && <DropdownMenuSeparator />}
                                        <DropdownMenuItem onSelect={() => void toggleFullscreen()}>
                                            {isFullscreen ? <Minimize2 className="size-3.5" /> : <Maximize2 className="size-3.5" />}
                                            {isFullscreen ? "退出全屏" : "全屏预览"}
                                        </DropdownMenuItem>
                                    </>
                                )}
                            </DropdownMenuContent>
                        </DropdownMenu>
                    )}
                    {toolbarEnd}
                    {windowHeader && customWindowControls && (
                        <>
                            <span className="mx-1 h-4 w-px bg-border/70" aria-hidden="true" />
                            <WindowControls />
                        </>
                    )}
                </div>
            </div>

            <div ref={previewAreaRef} className="relative flex flex-1 flex-col min-h-0">
                {view === "preview" && type === "project" && !readOnly && projectBuild && !projectBuild.url && projectFiles?.["package.json"] && (
                    <form
                        className="flex flex-shrink-0 flex-wrap items-center gap-2 border-b border-border/60 bg-muted/25 px-3 py-1.5 text-xs text-muted-foreground"
                        data-aipp-slot="artifact-viewer-build"
                        onSubmit={(event) => {
                            event.preventDefault();
                            void projectBuild.build(buildOutputDir.trim());
                        }}
                    >
                        <span>工程带 package.json，需要 npm 依赖时可本机构建</span>
                        <label className="ml-auto flex items-center gap-1.5">
                            输出目录
                            <input
                                className="h-7 w-20 rounded-md border border-border bg-background px-2 text-foreground"
                                value={buildOutputDir}
                                onChange={(event) => setBuildOutputDir(event.target.value)}
                                aria-label="构建输出目录"
                            />
                        </label>
                        <Button type="submit" variant="outline" size="sm" className="h-7 px-2.5 text-xs" disabled={projectBuild.building || !buildOutputDir.trim()}>
                            {projectBuild.building ? "正在构建…" : "用 Bun 安装依赖并构建"}
                        </Button>
                        {projectBuild.error && (
                            <p role="alert" className="w-full whitespace-pre-wrap text-destructive">
                                {projectBuild.error}
                            </p>
                        )}
                    </form>
                )}
                {/* 预览始终挂载，切到代码/控制台不重载页面、不丢运行状态 */}
                {!sourceOnly && (
                    <div
                        className={cn(
                            "flex flex-1 flex-col min-h-0",
                            view !== "preview" && "hidden",
                            supportsViewport && viewport === "phone" && "items-center bg-muted/30 p-4",
                        )}
                    >
                        <div
                            className={cn(
                                "flex flex-1 flex-col min-h-0 w-full",
                                supportsViewport &&
                                    viewport === "phone" &&
                                    "max-w-[390px] overflow-hidden rounded-lg border border-border/70 bg-background shadow-2xs",
                            )}
                        >
                            {renderPreview()}
                        </div>
                    </div>
                )}
                {view === "code" && renderCode()}
                {view === "console" && renderConsole()}

                {view === "preview" && picking && (
                    <div
                        className="flex flex-shrink-0 items-center gap-2 border-t border-border/60 bg-muted/30 px-3 py-2 text-xs text-muted-foreground"
                        data-aipp-slot="artifact-viewer-pick-hint"
                    >
                        <MousePointerClick className="size-3.5 text-foreground" />
                        <span>点击页面中想修改的元素，按 Esc 取消</span>
                        <Button variant="ghost" size="sm" className="ml-auto h-6 px-2 text-xs" onClick={togglePicking}>
                            取消
                        </Button>
                    </div>
                )}

                {view === "preview" && picked && (
                    <form
                        className="flex flex-shrink-0 flex-col gap-2 border-t border-border/60 bg-card px-3 py-2.5"
                        data-aipp-slot="artifact-viewer-pick-edit"
                        onSubmit={(event) => {
                            event.preventDefault();
                            void sendElementEdit();
                        }}
                    >
                        <div className="flex min-w-0 items-baseline gap-2 text-xs">
                            <code className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-foreground">&lt;{picked.tag}&gt;</code>
                            <span className="min-w-0 truncate font-mono text-muted-foreground" title={picked.selector}>
                                {picked.selector}
                            </span>
                        </div>
                        {captureState !== "idle" && (
                            <p className="text-xs text-muted-foreground" data-aipp-slot="artifact-viewer-pick-capture">
                                {captureState === "capturing"
                                    ? "正在截取元素截图…"
                                    : captureState === "done"
                                      ? "已截取元素截图，会一起加进输入框"
                                      : "元素截图失败，只附带元素定位"}
                            </p>
                        )}
                        {picked.text && (
                            <p className="truncate text-xs text-muted-foreground" title={picked.text}>
                                {picked.text}
                            </p>
                        )}
                        <Textarea
                            autoFocus
                            rows={2}
                            value={editInstruction}
                            onChange={(event) => setEditInstruction(event.target.value)}
                            onKeyDown={(event) => {
                                if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                                    event.preventDefault();
                                    void sendElementEdit();
                                } else if (event.key === "Escape") {
                                    setPicked(null);
                                }
                            }}
                            placeholder="想怎么改这个元素？例如：改成圆角按钮，文字换成「开始」"
                            className="min-h-0 resize-none text-sm"
                            aria-label="修改要求"
                        />
                        <div className="flex items-center justify-end gap-1.5">
                            <Button type="button" variant="ghost" size="sm" className="h-7 px-2.5 text-xs" onClick={togglePicking}>
                                重新选择
                            </Button>
                            <Button type="button" variant="ghost" size="sm" className="h-7 px-2.5 text-xs" onClick={() => setPicked(null)}>
                                取消
                            </Button>
                            <Button type="submit" size="sm" className="h-7 px-3 text-xs" disabled={!editInstruction.trim() || isSendingEdit}>
                                填入会话
                            </Button>
                        </div>
                    </form>
                )}

                {view === "preview" && runtimeErrorCount > 0 && (
                    <div className="flex flex-shrink-0 items-center gap-2 border-t border-destructive/20 bg-destructive/5 px-3 py-1.5 text-xs">
                        <AlertTriangle className="size-3.5 text-destructive" />
                        <span className="font-medium text-destructive">页面运行出现 {runtimeErrorCount} 个错误</span>
                        <div className="ml-auto flex items-center gap-1.5">
                            <Button variant="ghost" size="sm" className="h-7 px-2 text-xs" onClick={() => setView("console")}>
                                查看
                            </Button>
                            {onFixWithAI && (
                                <Button variant="outline" size="sm" className="h-7 gap-1.5 px-2.5 text-xs" onClick={() => void sendFix()} disabled={isSendingFix}>
                                    <Wand2 className="size-3.5" />
                                    让 AI 修复
                                </Button>
                            )}
                        </div>
                    </div>
                )}
            </div>
        </div>
    );
}
