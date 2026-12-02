import { useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState } from "react";
import { randomNonce, staticPreviewDocument } from "@/mobile/previewDocument";
import { acquireChoiceBuild, type BuildView } from "./choiceBuildViews";
import { projectHtml, projectImage } from "./projectHtml";
import mermaidUrl from "mermaid/dist/mermaid.min.js?url";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import ReactMarkdown from "react-markdown";
import { renderToStaticMarkup } from "react-dom/server";
import remarkGfm from "remark-gfm";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton";
import PreviewExternalResourcesDialog from "@/components/PreviewExternalResourcesDialog";
import type { PreviewCodeRequestEvent } from "@/utils/previewCode";
import { hasActionablePreviewResources } from "@/utils/previewExternalResources";
import type { Candidate, ChoiceCard } from "@/utils/presentChoices";
import { useIsMobilePlatform } from "@/hooks/use-platform";
import runtimeUrl from "./projectRuntime.ts?worker&url";
import { Code, Eye, Globe, Loader2 } from "lucide-react";
import { cn } from "@/utils/utils";
import { PROJECT_BUILD_CONFIRM, withConsent, type Consent } from "@/utils/consent";
import { ChoiceSegmented, type SegmentOption } from "./ChoiceControls";
import { FitFrame, FRAME_HEIGHT_SCRIPT } from "./FitFrame";

const PREVIEW_FRAME_HEIGHT = "h-[min(75vh,max(24rem,70vh))]";

const MARKDOWN_PREVIEW_STYLE = `<style>
:root { color-scheme: light; }
* { box-sizing: border-box; }
body {
  margin: 0;
  padding: 14px 18px;
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", sans-serif;
  font-size: 14px;
  line-height: 1.65;
  color: #1f2328;
  background: #ffffff;
  word-wrap: break-word;
}
body > :first-child { margin-top: 0; }
body > :last-child { margin-bottom: 0; }
h1, h2, h3, h4, h5, h6 { margin: 1.2em 0 0.5em; font-weight: 600; line-height: 1.35; }
h1 { font-size: 1.4em; }
h2 { font-size: 1.2em; }
h3 { font-size: 1.05em; }
p, ul, ol, blockquote, pre, table { margin: 0.75em 0; }
ul, ol { padding-left: 1.5em; }
li + li { margin-top: 0.25em; }
blockquote { margin-left: 0; padding: 0.1em 0.9em; color: #57606a; border-left: 3px solid #d0d7de; }
code { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 0.88em; background: #f6f8fa; padding: 0.15em 0.35em; border-radius: 4px; }
pre { padding: 10px 12px; overflow: auto; background: #f6f8fa; border-radius: 6px; }
pre code { padding: 0; background: transparent; }
table { border-collapse: collapse; width: 100%; font-size: 0.92em; }
th, td { border: 1px solid #d8dee4; padding: 6px 10px; text-align: left; }
th { background: #f6f8fa; font-weight: 600; }
hr { border: 0; border-top: 1px solid #d8dee4; margin: 1.25em 0; }
img { max-width: 100%; height: auto; border-radius: 6px; }
</style>`;

function PreviewAlert({ message }: { message: string }) {
    return (
        <div role="alert" className="bg-destructive/5 px-3 py-2 text-xs leading-5 text-destructive">
            {message}
        </div>
    );
}

function PreviewLoading({ label, fill = false, className }: { label: string; fill?: boolean; className?: string }) {
    return (
        <div
            role="status"
            aria-live="polite"
            aria-label={label}
            className={cn(
                "relative flex w-full flex-col overflow-hidden bg-muted/15 p-5",
                fill ? "min-h-48 flex-1" : PREVIEW_FRAME_HEIGHT,
                className
            )}
        >
            <div aria-hidden="true" className="flex flex-1 flex-col gap-4 opacity-60">
                <div className="flex items-center justify-between gap-4">
                    <Skeleton className="h-6 w-1/3 max-w-56" />
                    <div className="flex items-center gap-2">
                        <Skeleton className="h-6 w-14" />
                        <Skeleton className="h-6 w-14" />
                    </div>
                </div>
                <Skeleton className="h-36 w-full rounded-lg" />
                <div className="space-y-2.5">
                    <Skeleton className="h-4 w-5/6" />
                    <Skeleton className="h-4 w-2/3" />
                    <Skeleton className="h-4 w-3/4" />
                </div>
                <div className="mt-auto grid grid-cols-2 gap-3 pt-2">
                    <Skeleton className="h-24 w-full rounded-lg" />
                    <Skeleton className="h-24 w-full rounded-lg" />
                </div>
            </div>
            <div className="pointer-events-none absolute inset-0 flex items-center justify-center">
                <div className="inline-flex items-center gap-2 rounded-full border bg-background/90 px-4 py-2 text-sm text-muted-foreground shadow-sm backdrop-blur-xs">
                    <Loader2 className="size-4 animate-spin" />
                    <span>{label}</span>
                </div>
            </div>
        </div>
    );
}

const PROJECT_VIEWS: SegmentOption<"preview" | "source">[] = [
    { value: "preview", label: "预览", icon: <Eye /> },
    { value: "source", label: "工程源码", icon: <Code /> },
];

export type ChoiceRef = { conversationId: number; requestId: string; candidateId: string };
type CollectionRef = { collectionId: number; conversationId?: never; requestId?: never; candidateId?: never };
export type PreviewRef = (ChoiceRef & { collectionId?: never }) | CollectionRef;
export const archivePrefix = "AIPP_CHOICE_ARCHIVE_V1\n";
type Files = Record<string, string>;
const marker = "AIPP_CHOICE_PREVIEW_V1\n";
export function previewReference(ref: ChoiceRef) {
    return marker + JSON.stringify(ref);
}
export function readPreviewReference(code: string): ChoiceRef | null {
    if (!code.startsWith(marker)) return null;
    try {
        const ref = JSON.parse(code.slice(marker.length));
        return Number.isSafeInteger(ref.conversationId) &&
            typeof ref.requestId === "string" &&
            typeof ref.candidateId === "string"
            ? ref
            : null;
    } catch {
        return null;
    }
}
export function SavedChoicePreview({ reference, readOnly }: { reference: ChoiceRef; readOnly?: boolean }) {
    const [candidate, setCandidate] = useState<Candidate>();
    const [error, setError] = useState("");
    useEffect(() => {
        let active = true;
        setCandidate(undefined);
        setError("");
        invoke<ChoiceCard>("get_present_choices", {
            conversationId: reference.conversationId,
            requestId: reference.requestId,
        })
            .then((r) => {
                const c = r?.request.candidates.find((item) => item.id === reference.candidateId);
                if (!c) throw Error("候选快照不存在");
                if (active) setCandidate(c);
            })
            .catch((e) => {
                if (active) setError(String(e));
            });
        return () => {
            active = false;
        };
    }, [reference.conversationId, reference.requestId, reference.candidateId]);
    return error ? (
        <PreviewAlert message={error} />
    ) : candidate ? (
        <ChoicePreview candidate={candidate} reference={reference} readOnly={readOnly} />
    ) : (
        <PreviewLoading label="正在读取快照…" />
    );
}
export function CollectedChoicePreview({ collectionId }: { collectionId: number }) {
    const [snapshot, setSnapshot] = useState<{ candidate: Candidate; files: Files | null }>();
    const [error, setError] = useState("");
    useEffect(() => {
        let active = true;
        setSnapshot(undefined);
        setError("");
        void invoke<{ candidate: Candidate; files: Files | null }>("get_collected_choice", { collectionId })
            .then(value => { if (active) setSnapshot(value); })
            .catch(reason => { if (active) setError(String(reason)); });
        return () => { active = false; };
    }, [collectionId]);
    if (error) return <PreviewAlert message={error} />;
    if (!snapshot) return <PreviewLoading label="正在读取收藏快照…" />;
    return <ChoicePreview candidate={snapshot.candidate} reference={{ collectionId }} projectFiles={snapshot.files ?? undefined} />;
}
export type PreviewSizing = "inline" | "grow" | "fill";
const GROW_FRAME_MAX_HEIGHT = "max-h-[2400px]";

export function PreparedFrame({ ready, scripts, title, fill = false, unbounded = false }: {
    ready: Pick<PreviewCodeRequestEvent,"code"|"externalResources">; scripts: boolean; title: string; fill?: boolean; unbounded?: boolean;
}) {
    const [src, setSrc] = useState(""),
        [frameReady, setFrameReady] = useState(false),
        [error, setError] = useState("");
    useEffect(() => {
        let active = true,
            token: string | undefined;
        const close = (id: string) => void invoke("close_choice_document", { token: id }).catch(console.error);
        const allowed = ready.externalResources?.resources.filter((r) => r.status === "allowed") ?? [];
        const code = ready.code.replace(/aipp-preview:\/\/localhost\/([0-9a-f]{64})/g, (_, id: string) =>
            convertFileSrc(id, "aipp-preview")
        );
        setSrc("");
        setFrameReady(false);
        setError("");
        void invoke<string>("create_choice_document", { html: code, allowed, scripts })
            .then((id) => {
                if (active) {
                    token = id;
                    setSrc(convertFileSrc(id, "aipp-choice"));
                } else close(id);
            })
            .catch((e) => {
                if (active) setError(String(e));
            });
        return () => {
            active = false;
            if (token) close(token);
        };
    }, [ready, scripts]);
    if (error) return <PreviewAlert message={error} />;
    if (!src) return <PreviewLoading label="正在准备预览…" fill={fill} />;
    if (fill) return <iframe title={title} className="min-h-0 w-full flex-1 border-0 bg-white" sandbox="allow-scripts" referrerPolicy="no-referrer" src={src}/>;
    return (
        <div className="relative flex w-full flex-auto flex-col bg-white">
            {/* 文档 CSP（document.rs）决定哪些脚本可运行：不允许脚本的候选只运行测高脚本。 */}
            <FitFrame
                title={title}
                className={cn(PREVIEW_FRAME_HEIGHT, unbounded && GROW_FRAME_MAX_HEIGHT, "bg-white", !frameReady && "opacity-0")}
                sandbox="allow-scripts"
                referrerPolicy="no-referrer"
                src={src}
                onLoad={() => setFrameReady(true)}
                onHeightChange={() => setFrameReady(true)}
            />
            {!frameReady && <PreviewLoading label="正在准备预览…" className="absolute inset-0 h-full" />}
        </div>
    );
}
function MarkupPreview({ candidate, reference, files, sizing = "inline" }: { candidate: Candidate; reference: PreviewRef; files?: Files; sizing?: PreviewSizing }) {
    const mobile = useIsMobilePlatform();
    const fill = sizing === "fill";
    const unbounded = sizing === "grow";
    const code = useMemo(() => {
        if (candidate.type !== "markdown") return candidate.content || " ";
        const entry = candidate.entry_file;
        // 补齐 doctype：怪异模式下 <html> 撑满视口，预览框只能变高不能变矮。
        return `<!doctype html><html><head><meta charset="utf-8">${MARKDOWN_PREVIEW_STYLE}</head><body>` + renderToStaticMarkup(
            <ReactMarkdown
                remarkPlugins={[remarkGfm]}
                skipHtml
                components={files && entry ? {
                    img: ({ src, alt, title }) => <img loading="lazy" alt={alt} title={title}
                        src={typeof src === "string" ? projectImage(files, entry, src) : undefined} />,
                } : undefined}
            >
                {candidate.content}
            </ReactMarkdown>
        ) + "</body></html>";
    }, [candidate.content, candidate.type, candidate.entry_file, files]);
    const mobileDocument = useMemo(() => mobile ? staticPreviewDocument(code, FRAME_HEIGHT_SCRIPT) : "", [mobile, code]);
    if (mobile) {
        if (fill) {
            return <iframe title={candidate.title} sandbox="allow-scripts" referrerPolicy="no-referrer"
                className="min-h-0 w-full flex-1 border-0 bg-white" srcDoc={mobileDocument} />;
        }
        return <FitFrame title={candidate.title} sandbox="allow-scripts" referrerPolicy="no-referrer"
            className={cn(PREVIEW_FRAME_HEIGHT, unbounded && GROW_FRAME_MAX_HEIGHT, "bg-white")} srcDoc={mobileDocument} />;
    }
    return <DesktopMarkupPreview code={code} title={candidate.title} scripts={candidate.type !== "markdown"} conversationId={reference.conversationId} fill={fill} unbounded={unbounded} />;
}

/** 桌面 HTML 预览在独立文档中运行脚本，外部资源沿用预览授权。 */
export function DesktopMarkupPreview({ code, title, scripts, conversationId, fill, unbounded }: {
    code: string; title: string; scripts: boolean; conversationId?: number; fill?: boolean; unbounded?: boolean;
}) {
    const [ready, setReady] = useState<PreviewCodeRequestEvent>();
    const [error, setError] = useState("");
    const [auth, setAuth] = useState(false);
    const getTitle = useEffectEvent(() => title);
    useEffect(() => {
        let active = true;
        setReady(undefined);
        setError("");
        invoke<PreviewCodeRequestEvent>("prepare_preview_code_request_for_ui", {
            conversationId,
            request: { title: getTitle(), renderer: "html", code: code.trim() ? code : "<!doctype html>" },
        })
            .then((r) => {
                if (active) setReady(r);
            })
            .catch((e) => {
                if (active) setError(String(e));
            });
        return () => {
            active = false;
        };
    }, [code, conversationId]);
    if (error) return <PreviewAlert message={error} />;
    if (!ready) return <PreviewLoading label="正在准备预览…" fill={fill} />;
    return (
        <>
            {hasActionablePreviewResources(ready.externalResources) && (
                <div className="flex shrink-0 items-center justify-end border-b border-border/60 bg-muted/20 px-2 py-1">
                    <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        className="h-6 gap-1 px-2 text-xs text-muted-foreground hover:text-foreground"
                        onClick={() => setAuth(true)}
                    >
                        <Globe className="size-3.5" />
                        加载外部资源
                    </Button>
                </div>
            )}
            <PreviewExternalResourcesDialog<PreviewCodeRequestEvent, unknown>
                open={auth}
                onOpenChange={setAuth}
                externalResources={ready.externalResources}
                onAuthorized={(r) => {
                    if (r.previewCode) setReady(r.previewCode);
                }}
            />
            <PreparedFrame ready={ready} scripts={scripts} title={title} fill={fill} unbounded={unbounded} />
        </>
    );
}
function source(files: Files, name: string) {
    return new TextDecoder().decode(Uint8Array.from(atob(files[name]), (c) => c.charCodeAt(0)));
}
export function ReadOnlyDrawioPreview({ title, content, fill = false }: { title: string; content?: string | null; fill?: boolean }) {
    const [allowed, setAllowed] = useState(false);
    const frame = useRef<HTMLIFrameElement>(null);
    useEffect(() => {
        if (!allowed) return;
        function message(event: MessageEvent) {
            if (event.source !== frame.current?.contentWindow || event.origin !== "https://embed.diagrams.net")
                return;
            try {
                if (JSON.parse(event.data).event === "init") {
                    frame.current.contentWindow?.postMessage(
                        JSON.stringify({ action: "load", xml: content }),
                        event.origin
                    );
                }
            } catch {
                /* Ignore unrelated viewer messages. */
            }
        }
        window.addEventListener("message", message);
        return () => window.removeEventListener("message", message);
    }, [allowed, content]);
    return allowed ? (
        <iframe
            ref={frame}
            title={title}
            sandbox="allow-scripts allow-same-origin"
            referrerPolicy="no-referrer"
            className={fill ? "min-h-0 w-full flex-1 border-0" : "h-96 w-full border-0"}
            src="https://embed.diagrams.net/?embed=1&ui=min&proto=json&noSaveBtn=1&noExitBtn=1"
        />
    ) : (
        <div className={cn("flex items-center justify-center bg-muted/20 p-6", fill && "min-h-0 flex-1")}>
            <Button size="sm" variant="outline" onClick={() => setAllowed(true)}>
                允许将此图交给 diagrams.net 预览
            </Button>
        </div>
    );
}
function ProjectRuntimeFrame({ title, doc, files, entry, sizing = "inline" }: { title: string; doc: string; files: Files; entry: string; sizing?: PreviewSizing }) {
    const frame = useRef<HTMLIFrameElement>(null);
    const delivered = useRef(false);
    const [error, setError] = useState("");
    useLayoutEffect(() => {
        if (delivered.current) return;
        const timer = setTimeout(() => setError("工程预览运行时未响应，请重新打开预览。"), 15000);
        function ready(event: MessageEvent) {
            const target = frame.current?.contentWindow;
            if (!target || event.source !== target || event.data?.type !== "aipp-choice-project-ready" || delivered.current) return;
            delivered.current = true;
            clearTimeout(timer);
            setError("");
            target.postMessage({ type: "aipp-choice-project", files, entry }, "*");
        }
        window.addEventListener("message", ready);
        return () => {
            clearTimeout(timer);
            window.removeEventListener("message", ready);
        };
    }, [entry, files]);
    return <>
        {error && <PreviewAlert message={error} />}
        {sizing === "fill" ? (
            <iframe
                ref={frame}
                title={title}
                className="min-h-0 w-full flex-1 border-0 bg-white"
                sandbox="allow-scripts"
                referrerPolicy="no-referrer"
                srcDoc={doc}
            />
        ) : (
            <FitFrame frameRef={frame} title={title} className={cn(PREVIEW_FRAME_HEIGHT, sizing === "grow" && GROW_FRAME_MAX_HEIGHT, "bg-white")}
                sandbox="allow-scripts" referrerPolicy="no-referrer" srcDoc={doc} />
        )}
    </>;
}
function ProjectPreview({ candidate, reference, projectFiles, readOnly, sizing = "inline" }: { candidate: Candidate; reference: PreviewRef; projectFiles?: Files; readOnly?: boolean; sizing?: PreviewSizing }) {
    const [loadedFiles, setFiles] = useState<Files>();
    const files = projectFiles ?? loadedFiles;
    const [error, setError] = useState("");
    const [showSource, setShowSource] = useState(false);
    const [file, setFile] = useState(candidate.entry_file || "");
    const mobile = useIsMobilePlatform();
    const [buildView, setBuildView] = useState<BuildView | null>(null);
    const [building, setBuilding] = useState(false);
    const [buildError, setBuildError] = useState("");
    const [output, setOutput] = useState("dist");
    const [generation, setGeneration] = useState(0);
    const [nonce] = useState(randomNonce);
    useEffect(() => {
        if (mobile) return;
        let active = true;
        setBuildView(null);
        setBuildError("");
        const view = acquireChoiceBuild(reference, generation > 0);
        void view.ready.then((result) => {
            if (active) setBuildView(result);
        }).catch((e) => {
            if (active) setBuildError(String(e));
        });
        return () => {
            active = false;
            view.release();
        };
    }, [reference.conversationId, reference.requestId, reference.candidateId, reference.collectionId, generation, mobile]);
    useEffect(() => {
        let active = true;
        if (reference.collectionId !== undefined) return;
        invoke<Files>("get_choice_project", reference)
            .then((r) => {
                if (active) setFiles(r);
            })
            .catch((e) => {
                if (active) setError(String(e));
            });
        return () => {
            active = false;
        };
    }, [reference.conversationId, reference.requestId, reference.candidateId, reference.collectionId]);
    const html = useMemo(() => {
        if (files && candidate.entry_file && /\.html?$/i.test(candidate.entry_file)) {
            try {
                return projectHtml(files, candidate.entry_file);
            } catch {
                return undefined;
            }
        }
    }, [files, candidate.entry_file]);
    const fill = sizing === "fill";
    const unbounded = sizing === "grow";
    if (error) return <PreviewAlert message={error} />;
    if (!files) return <PreviewLoading label="正在读取工程…" fill={fill} />;
    const url = new URL(runtimeUrl, window.location.href).href;
    const diagram = /\.(?:mmd|mermaid)$/i.test(candidate.entry_file || "")
        ? new URL(mermaidUrl, window.location.href).href
        : "";
    const doc = `<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src ${url} ${diagram} 'nonce-${nonce}' 'unsafe-eval'; img-src data: blob:; style-src 'unsafe-inline'; font-src data:; form-action 'none'; base-uri 'none'"><div id="root"></div><pre id="error" role="alert"></pre>${diagram ? `<script src="${diagram}"></script>` : ""}<script src="${url}"></script><script nonce="${nonce}">${FRAME_HEIGHT_SCRIPT}</script>`;
    return (
        <div className={cn("flex min-w-0 flex-col", fill ? "min-h-0 flex-1" : "flex-auto")}>
            <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border/60 bg-muted/20 px-3 py-1.5 text-xs">
                <ChoiceSegmented
                    label="工程视图"
                    value={showSource ? "source" : "preview"}
                    options={PROJECT_VIEWS}
                    onChange={(view) => setShowSource(view === "source")}
                />
                {showSource && (
                    <Select value={file} onValueChange={setFile}>
                        <SelectTrigger
                            aria-label="工程文件"
                            size={mobile ? "default" : "sm"}
                            className={cn(
                                "max-w-full border-border/70 bg-background px-2 text-xs shadow-none",
                                mobile ? "data-[size=default]:h-11 text-sm" : "data-[size=sm]:h-6",
                            )}
                        >
                            <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                            {Object.keys(files).map((p) => (
                                <SelectItem key={p} value={p}>
                                    {p}
                                </SelectItem>
                            ))}
                        </SelectContent>
                    </Select>
                )}
            </div>
            {!mobile && !readOnly && !buildView && files["package.json"] && (
                <details className="shrink-0 border-b border-border/60 bg-muted/15 px-3 py-1.5 text-xs text-muted-foreground">
                    <summary className="cursor-pointer select-none font-medium text-foreground/80 hover:text-foreground">
                        工程构建
                    </summary>
                    <div className="mt-2 flex flex-wrap items-center gap-2">
                        <label className="inline-flex items-center gap-1.5">
                            <span>构建输出目录</span>
                            <Input
                                aria-label="构建输出目录"
                                className="inline-flex h-7 w-32 bg-background text-xs"
                                value={output}
                                onChange={(e) => setOutput(e.target.value)}
                            />
                        </label>
                        <Button
                            size="sm"
                            variant="outline"
                            className="h-7 text-xs"
                            disabled={building || !output.trim()}
                            onClick={async () => {
                                setBuilding(true);
                                setBuildError("");
                                try {
                                    const built = await withConsent(
                                        (confirmedPrompt) => invoke<Consent<null>>(
                                            reference.collectionId !== undefined ? "build_collected_choice" : "build_choice_project",
                                            { ...reference, outputDir: output, confirmedPrompt },
                                        ),
                                        PROJECT_BUILD_CONFIRM,
                                    );
                                    if (!built) return;
                                    setGeneration((v) => v + 1);
                                    setShowSource(false);
                                } catch (e) {
                                    setBuildError(String(e));
                                } finally {
                                    setBuilding(false);
                                }
                            }}
                        >
                            {building ? "正在构建…" : "用 Bun 安装依赖并构建"}
                        </Button>
                    </div>
                </details>
            )}
            {buildError && <PreviewAlert message={buildError} />}
            {showSource ? (
                <div className={cn("overflow-auto bg-muted/30 px-3 py-2.5 font-mono text-xs leading-5 whitespace-pre-wrap break-words text-foreground", fill ? "min-h-0 flex-1" : unbounded ? "flex-auto" : "flex-auto max-h-96")}>
                    {files[file] !== undefined ? source(files, file) : ""}
                </div>
            ) : buildView ? (
                fill ? (
                    <iframe
                        title={candidate.title}
                        sandbox="allow-scripts"
                        referrerPolicy="no-referrer"
                        src={buildView.url}
                        className="min-h-0 w-full flex-1 border-0 bg-white"
                    />
                ) : (
                    <FitFrame
                        title={candidate.title}
                        sandbox="allow-scripts"
                        referrerPolicy="no-referrer"
                        src={buildView.url}
                        className={cn(PREVIEW_FRAME_HEIGHT, unbounded && GROW_FRAME_MAX_HEIGHT, "bg-white")}
                    />
                )
            ) : html !== undefined ? (
                <MarkupPreview candidate={{ ...candidate, type: "html", content: html }} reference={reference} files={files} sizing={sizing} />
            ) : /\.drawio$/i.test(candidate.entry_file || "") ? (
                mobile ? (
                    <div className="px-3 py-3 text-xs leading-5 text-muted-foreground">
                        此 Drawio 工程可在桌面端授权预览，也可切换到源码视图查看文件。
                    </div>
                ) : (
                    <ReadOnlyDrawioPreview title={candidate.title} content={candidate.content} fill={fill} />
                )
            ) : /\.(md|markdown)$/i.test(candidate.entry_file || "") ? (
                <MarkupPreview candidate={{ ...candidate, type: "markdown" }} reference={reference} files={files} sizing={sizing} />
            ) : !/\.(?:html?|[cm]?[jt]sx?|vue|svg|mmd|mermaid|txt)$/i.test(candidate.entry_file || "") ? (
                <div className={cn("overflow-auto bg-muted/30 px-3 py-2.5 font-mono text-xs leading-5 whitespace-pre-wrap break-words text-foreground", fill ? "min-h-0 flex-1" : unbounded ? "flex-auto" : "flex-auto max-h-96")}>
                    {candidate.content}
                </div>
            ) : (
                <ProjectRuntimeFrame title={candidate.title} doc={doc} files={files} entry={candidate.entry_file!} sizing={sizing} />
            )}
        </div>
    );
}
export function ChoicePreview({ candidate, reference, projectFiles, readOnly, fill = false, sizing: sizingProp }: { candidate: Candidate; reference: PreviewRef; projectFiles?: Files; readOnly?: boolean; fill?: boolean; sizing?: PreviewSizing }) {
    const [error, setError] = useState("");
    const [busy, setBusy] = useState(false);
    const sizing: PreviewSizing = sizingProp ?? (fill ? "fill" : "inline");
    if (reference.collectionId !== undefined && candidate.content == null) return <PreviewAlert message="收藏缺少候选内容。" />;
    if (candidate.url && candidate.content == null)
        return (
            <div className="flex-auto space-y-2 px-3 py-3 text-xs">
                <div className="break-all text-muted-foreground">{candidate.url}</div>
                <Button
                    size="sm"
                    variant="outline"
                    disabled={busy || readOnly}
                    onClick={async () => {
                        setBusy(true);
                        try {
                            await invoke("authorize_choice_source", reference);
                        } catch (e) {
                            setError(String(e));
                        } finally {
                            setBusy(false);
                        }
                    }}
                >
                    允许读取此来源
                </Button>
                {error && <PreviewAlert message={error} />}
            </div>
        );
    if (candidate.type === "artifact") return <ProjectPreview key={JSON.stringify(reference)} candidate={candidate} reference={reference} projectFiles={projectFiles} readOnly={readOnly} sizing={sizing} />;
    if (candidate.type === "image")
        return (
            <div className={cn("flex items-center justify-center bg-muted/30 p-2", sizing === "fill" ? "h-full min-h-0 flex-1" : "flex-auto")}>
                <img
                    className={cn(
                        "my-0! max-w-full rounded-md object-contain",
                        sizing === "fill" ? "max-h-full" : sizing === "grow" ? "max-h-[85vh]" : "max-h-[75vh]",
                    )}
                    alt={candidate.title}
                    src={candidate.content?.startsWith("data:image/") ? candidate.content : undefined}
                />
            </div>
        );
    if (candidate.type === "html" || candidate.type === "markdown")
        return <MarkupPreview key={candidate.content} candidate={candidate} reference={reference} sizing={sizing} />;
    return (
        <div
            className={cn(
                "overflow-auto px-3 py-2.5 whitespace-pre-wrap break-words text-foreground",
                sizing === "fill" ? "min-h-0 flex-1" : sizing === "grow" ? "flex-auto" : "flex-auto max-h-[75vh]",
                candidate.language ? "bg-muted/30 font-mono text-xs leading-5" : "text-sm leading-6",
            )}
        >
            {candidate.content}
        </div>
    );
}
