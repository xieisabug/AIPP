import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import IconButton from "./IconButton";
import InteractivePowerShellButton from "./InteractivePowerShellButton";
import { Copy, Check, SquareTerminal } from "lucide-react";
import { buildHighlightCacheKey, getCachedRustHighlight, useRustHighlight } from "@/hooks/highlight/useRustHighlight";
import { useCodeTheme } from "@/hooks/useCodeTheme";
import { useFeatureAvailableOnPlatform } from "@/lib/mobileUnsupported";
import type { CodeBlockMetaInfo } from "@/react-markdown/remarkCodeBlockMeta";
import { useIsMobilePlatform } from "@/hooks/use-platform";
import { previewMobile } from "@/mobile/navigation";
import { STATIC_PREVIEW_TYPES } from "@/mobile/previewDocument";

interface RustCodeBlockProps {
    language: string;
    children: React.ReactNode; // code string
    onCodeRun?: (lang: string, code: string) => void;
    className?: string;
    // 是否处于大模型流式输出中（用于首次阈值超限时自动折叠）
    isStreaming?: boolean;
    meta?: CodeBlockMetaInfo | null;
    disableCollapse?: boolean;
}

const COLLAPSED_MAX_HEIGHT = 320;
const INITIAL_COLLAPSE_WRAP_CHARS = 96;
const INITIAL_COLLAPSE_LINE_THRESHOLD = 18;
const COLLAPSED_PREVIEW_MAX_LINES = 120;
const COLLAPSED_PREVIEW_MAX_CHARS = 8000;
const PLAIN_TEXT_LANGUAGES = new Set(["", "text", "txt", "plain", "plaintext"]);

function shouldStartCollapsed(code: string): boolean {
    const visualLineCount = code.split(/\r?\n/).reduce((total, line) => {
        return total + Math.max(1, Math.ceil(line.length / INITIAL_COLLAPSE_WRAP_CHARS));
    }, 0);

    return visualLineCount > INITIAL_COLLAPSE_LINE_THRESHOLD;
}

function getCollapsedPreviewCode(code: string): { code: string; truncated: boolean } {
    const lines = code.split(/\r?\n/);
    const lineLimited = lines.length > COLLAPSED_PREVIEW_MAX_LINES;
    let preview = lineLimited
        ? lines.slice(0, COLLAPSED_PREVIEW_MAX_LINES).join("\n")
        : code;

    const charLimited = preview.length > COLLAPSED_PREVIEW_MAX_CHARS;
    if (charLimited) {
        preview = preview.slice(0, COLLAPSED_PREVIEW_MAX_CHARS);
    }

    return {
        code: preview,
        truncated: lineLimited || charLimited || preview.length < code.length,
    };
}

function isPlainTextLanguage(language: string): boolean {
    return PLAIN_TEXT_LANGUAGES.has(language.trim().toLowerCase());
}

const RustCodeBlock: React.FC<RustCodeBlockProps> = ({
    language,
    children,
    onCodeRun,
    className = "",
    isStreaming = false,
    meta = null,
    disableCollapse = false,
}) => {
    const code = useMemo(() => (typeof children === "string" ? children : String(children)), [children]);
    // 脚本执行依赖 shell 环境，移动端不支持，隐藏"运行"按钮
    const codeRunAvailable = useFeatureAvailableOnPlatform("script_execution");
    const mobile = useIsMobilePlatform();
    const mobilePreviewAvailable = mobile && (STATIC_PREVIEW_TYPES.has(language.toLowerCase()) || ["react", "jsx", "vue"].includes(language.toLowerCase()));
    const [highlighted, setHighlighted] = useState<{ key: string; html: string } | null>(null);
    const [copyState, setCopyState] = useState<"copy" | "ok">("copy");
    const [isSticky, setIsSticky] = useState(false);
    const containerRef = useRef<HTMLDivElement | null>(null);
    const codeRef = useRef<HTMLDivElement | null>(null);
    const headerSentinelRef = useRef<HTMLDivElement | null>(null);
    const { currentTheme, resolvedTheme } = useCodeTheme();
    const rustHighlight = useRustHighlight();
    const shouldUsePlainText = isPlainTextLanguage(language);

    // 折叠逻辑相关
    const shouldCollapseInitially = useMemo(() => shouldStartCollapsed(code), [code]);
    const [isCollapsed, setIsCollapsed] = useState(
        () => !disableCollapse && shouldCollapseInitially,
    );
    const [isOverflow, setIsOverflow] = useState(false);
    const userToggledRef = useRef(false);
    const streamingAutoCollapsedOnceRef = useRef(false);
    const hasInitialDecisionRef = useRef(false); // 非流式时仅在首次渲染做一次自动判断
    const collapsedPreview = useMemo(() => getCollapsedPreviewCode(code), [code]);
    const renderCode = !disableCollapse && isCollapsed ? collapsedPreview.code : code;
    const highlightKey = useMemo(
        () => buildHighlightCacheKey(language, renderCode, resolvedTheme === "dark", currentTheme),
        [language, renderCode, resolvedTheme, currentTheme],
    );
    const cachedHtml = useMemo(
        () => shouldUsePlainText ? undefined : getCachedRustHighlight(language, renderCode, resolvedTheme === "dark", currentTheme),
        [language, renderCode, resolvedTheme, currentTheme, shouldUsePlainText],
    );
    const html = shouldUsePlainText ? "" : cachedHtml
        ?? (highlighted?.key === highlightKey ? highlighted.html : "");
    const isPreviewTruncated = !disableCollapse && isCollapsed && collapsedPreview.truncated;
    const canCollapse = !disableCollapse && (isOverflow || isPreviewTruncated || shouldCollapseInitially);
    const metaLabel = useMemo(() => {
        if (!meta) return null;
        const title = meta.title || meta.filename;
        const parts = [];
        if (title) parts.push(title);
        if (meta.line) parts.push(`line ${meta.line}`);
        if (meta.highlight) parts.push(`highlight ${meta.highlight}`);
        return parts.length ? parts.join(" · ") : null;
    }, [meta]);

    useEffect(() => {
        if (shouldUsePlainText) {
            return;
        }

        if (cachedHtml !== undefined) return;

        let cancelled = false;
        const runHighlight = () => {
            void (async () => {
                try {
                    const result = await rustHighlight(language, renderCode, resolvedTheme === "dark", currentTheme);
                    if (!cancelled) setHighlighted({ key: highlightKey, html: result });
                } catch (e) {
                    console.warn("[RustCodeBlock] highlight failed, fallback to plain text", e);
                    if (!cancelled) setHighlighted(null);
                }
            })();
        };

        if (!isStreaming) {
            runHighlight();
            return () => {
                cancelled = true;
            };
        }

        // 结果只在 key 完全一致时展示，流式中途的高亮会被下一个 token 作废，所以等输出停顿再高亮。
        const timer = window.setTimeout(runHighlight, 150);
        return () => {
            cancelled = true;
            window.clearTimeout(timer);
        };
    }, [language, renderCode, resolvedTheme, currentTheme, shouldUsePlainText, rustHighlight, cachedHtml, highlightKey, isStreaming]);

    // 计算是否超出折叠阈值，并在需要时进行自动折叠
    useEffect(() => {
        if (disableCollapse) {
            setIsCollapsed(false);
            setIsOverflow(false);
            return;
        }

        const el = codeRef.current;
        if (!el) return;

        const measure = (contentHeight: number) => {
            const overflow = contentHeight > COLLAPSED_MAX_HEIGHT + 4 || shouldCollapseInitially; // 允许少量误差
            setIsOverflow(overflow);

            // 用户手动切换后，不再自动改变折叠状态
            if (userToggledRef.current) return;

            if (isStreaming) {
                // 流式场景：仅在第一次超过阈值时自动收起
                if (overflow && !streamingAutoCollapsedOnceRef.current) {
                    setIsCollapsed(true);
                    streamingAutoCollapsedOnceRef.current = true;
                    // 一旦在流式阶段自动折叠，视为已完成初始决策，避免流结束时状态闪烁
                    hasInitialDecisionRef.current = true;
                }
            } else {
                // 如果在流式阶段已经自动折叠过，则保持当前状态，不再自动调整
                if (streamingAutoCollapsedOnceRef.current) {
                    return;
                }
                // 非流式场景：首次渲染时根据是否溢出设定初始折叠状态
                if (!hasInitialDecisionRef.current) {
                    setIsCollapsed(overflow);
                    hasInitialDecisionRef.current = true;
                }
            }
        };

        // The inner code element is not height-clamped (its parent is). Observe
        // its laid-out border box instead of forcing layout with scrollHeight in
        // every code block's passive effect after each highlight result.
        const observer = new ResizeObserver((entries) => {
            const entry = entries[0];
            if (entry) {
                measure(entry.borderBoxSize[0]?.blockSize ?? entry.contentRect.height);
            }
        });
        observer.observe(el, { box: "border-box" });
        return () => {
            observer.disconnect();
        };
        // 依赖 html 与 code，在代码或高亮结果变化时重新测量
    }, [html, code, renderCode, isStreaming, disableCollapse, shouldCollapseInitially]);

    // 用 IntersectionObserver 判断是否需要 sticky 工具栏，避免 mouseenter/leave 改 state 触发重渲染清掉选区。
    // 只看 sentinel 不够：sentinel 滚出后不会再回调，代码块整体滚走时工具栏会残留在屏幕上。
    // 因此同时观察容器，并且仅在「sentinel 已滚出、容器仍可见」期间监听滚动做几何判断。
    useEffect(() => {
        const sentinel = headerSentinelRef.current;
        const container = containerRef.current;
        if (!sentinel || !container) return;

        let sentinelVisible = true;
        let containerVisible = false;
        let frame = 0;

        const update = () => {
            frame = 0;
            const rect = container.getBoundingClientRect();
            const shouldStick = !sentinelVisible && containerVisible && rect.top < 80 && rect.bottom > 124;
            setIsSticky((prev) => (prev === shouldStick ? prev : shouldStick));
        };
        const onScroll = () => {
            if (!frame) frame = window.requestAnimationFrame(update);
        };
        let listening = false;
        const syncScrollListener = () => {
            const shouldListen = !sentinelVisible && containerVisible;
            if (shouldListen === listening) return;
            listening = shouldListen;
            if (shouldListen) {
                window.addEventListener("scroll", onScroll, { capture: true, passive: true });
            } else {
                window.removeEventListener("scroll", onScroll, { capture: true });
            }
        };

        const observer = new IntersectionObserver(
            (entries) => {
                for (const entry of entries) {
                    if (entry.target === sentinel) sentinelVisible = entry.isIntersecting;
                    else if (entry.target === container) containerVisible = entry.isIntersecting;
                }
                syncScrollListener();
                update();
            },
            { root: null, rootMargin: "0px", threshold: [0, 1] },
        );
        observer.observe(sentinel);
        observer.observe(container);
        return () => {
            observer.disconnect();
            window.removeEventListener("scroll", onScroll, { capture: true });
            if (frame) window.cancelAnimationFrame(frame);
        };
    }, []);

    const handleCopy = useCallback(() => {
        writeText(code);
        setCopyState("ok");
        setTimeout(() => setCopyState("copy"), 1500);
    }, [code]);

    const toggleCollapse = useCallback(() => {
        // 标记用户手动切换
        userToggledRef.current = true;
        setIsCollapsed((prev) => !prev);
    }, []);

    const toolbarVisibilityClass = isSticky
        ? "pointer-events-auto shadow-md opacity-100"
        : mobile
            ? "pointer-events-auto shadow-sm opacity-100"
            : "pointer-events-none opacity-0 shadow-sm group-hover/codeblock:pointer-events-auto group-hover/codeblock:opacity-100 focus-within:pointer-events-auto focus-within:opacity-100";

    return (
        <div
            ref={containerRef}
            className={`group/codeblock relative overflow-x-clip bg-transparent ${className}`}
            data-meta={meta?.meta}
            data-title={meta?.title}
            data-filename={meta?.filename}
            data-line={meta?.line}
            data-highlight={meta?.highlight}
        >
            {/* 顶部 sentinel：滚出视口后保持工具栏可见；不参与布局 */}
            <div ref={headerSentinelRef} className="h-0 w-full" aria-hidden />
            {/* Toolbar：使用零高度 sticky 锚点替代 position:fixed，并避免 backdrop-blur / will-change-opacity /
                opacity transition，防止 macOS WKWebView 在滚动或悬停超长气泡时丢失合成层导致闪屏/白屏。
                mousedown preventDefault 避免点复制时抢走选区。 */}
            <div className="aipp-sticky-code-toolbar sticky top-0 z-10 flex h-0 justify-end overflow-visible pointer-events-none">
                <div
                    className={`
                        mr-2 mt-2 h-fit
                        flex items-center gap-1
                        rounded-md border border-border/60 bg-background/95 p-1
                        ${toolbarVisibilityClass}
                    `}
                    data-sticky={isSticky ? "true" : "false"}
                    onMouseDown={(event) => {
                        event.preventDefault();
                    }}
                >
                    <IconButton
                        icon={copyState === "copy" ? <Copy size={16} className="text-icon" /> : <Check size={16} className="text-icon" />}
                        onClick={handleCopy}
                        title="复制代码"
                        className={mobile ? "min-h-11 min-w-11" : undefined}
                    />
                    {mobilePreviewAvailable && <IconButton title="预览 Artifact" className="min-h-11 min-w-11" icon={<SquareTerminal size={16} className="text-icon" />} onClick={() => previewMobile({ language, code })} />}
                    {codeRunAvailable && (
                        <IconButton title="运行代码" icon={<SquareTerminal size={16} className="text-icon" />} onClick={() => onCodeRun?.(language, code)} />
                    )}
                    {codeRunAvailable && onCodeRun && language === "powershell" && <InteractivePowerShellButton code={code} />}
                </div>
            </div>

            {metaLabel && (
                <div
                    className="px-3 pt-2 text-xs text-muted-foreground font-mono truncate pr-12"
                    title={metaLabel}
                >
                    {metaLabel}
                </div>
            )}

            {/* Code content with collapsible container */}
            <div
                className="relative"
                style={{
                    maxHeight: !disableCollapse && isCollapsed ? COLLAPSED_MAX_HEIGHT : undefined,
                    overflow: !disableCollapse && isCollapsed ? 'hidden' : 'auto',
                }}
            >
                {html ? (
                    <div
                        ref={codeRef}
                        className="aipp-code-content text-sm font-mono leading-5"
                        dangerouslySetInnerHTML={{ __html: html }}
                    />
                ) : (
                    <div ref={codeRef} className="aipp-code-content text-sm font-mono leading-5">
                        <pre><code>{renderCode}</code></pre>
                    </div>
                )}
                {/* Gradient overlay when collapsed */}
                {!disableCollapse && isCollapsed && canCollapse && (
                    <div className="absolute inset-x-0 bottom-0 h-16 bg-gradient-to-t from-muted to-transparent pointer-events-none" />
                )}
            </div>

            {/* Expand/Collapse control */}
            {canCollapse && (
                <div className="flex justify-center pt-2 pb-1 bg-muted">
                    <button
                        type="button"
                        className={`px-3 py-1 text-xs text-foreground/70 hover:text-foreground transition-colors cursor-pointer ${mobile ? "min-h-11 min-w-11" : ""}`}
                        onClick={toggleCollapse}
                        aria-label={isCollapsed ? '展开代码' : '收起代码'}
                    >
                        {isCollapsed ? '展开' : '收起'}
                    </button>
                </div>
            )}
        </div>
    );
};

export default React.memo(RustCodeBlock);
