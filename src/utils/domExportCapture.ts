import { domToCanvas } from "modern-screenshot";
import { isAndroid } from "@/services/mobileFileService";
import type { ExportColorScheme } from "./exportTheme";

export const EXPORT_FRAME_PADDING_X = 44;
export const EXPORT_FRAME_PADDING_Y = 40;
export const EXPORT_BUBBLE_MIN_WIDTH = 440;
export const EXPORT_BUBBLE_MAX_WIDTH = 860;

const cachedFontRuleByUrl = new Map<string, string>();

function clamp(value: number, min: number, max: number): number {
    return Math.min(max, Math.max(min, value));
}

/**
 * Guard against oversized PNG canvas allocations (mirrors existing safety limit).
 */
export function assertExportCanvasSize(width: number, height: number): void {
    if (width * 2 > 8192 || height * 2 > 8192 || width * height * 4 > 16_000_000) {
        throw new Error("内容超过 PNG 安全尺寸限制，请减少消息数量或改用 Markdown/Word；未生成截断图片");
    }
}

export async function waitForExportImages(container: HTMLElement): Promise<void> {
    await document.fonts?.ready;
    await Promise.all(
        Array.from(container.querySelectorAll("img")).map(async (image) => {
            image.loading = "eager";
            if (image.complete && image.naturalWidth > 0) {
                return;
            }
            let timeout: ReturnType<typeof setTimeout> | undefined;
            try {
                await Promise.race([
                    image.decode(),
                    new Promise<never>((_, reject) => {
                        timeout = setTimeout(
                            () => reject(new Error("导出图片加载超时，未生成缺图文件")),
                            10_000,
                        );
                    }),
                ]);
            } finally {
                if (timeout) clearTimeout(timeout);
            }
        }),
    );
}

/**
 * Locate the live rendered message bubble DOM node for a given message ID.
 * Returns null if the bubble is offscreen/unmounted, split into virtual segments,
 * or collapsed (e.g. a long user message truncated behind "展开").
 */
export function findLiveMessageBubble(messageId: number): HTMLElement | null {
    if (typeof document === "undefined" || !Number.isFinite(messageId)) {
        return null;
    }

    const idStr = String(messageId);
    const escapedId =
        typeof CSS !== "undefined" && typeof CSS.escape === "function"
            ? CSS.escape(idStr)
            : idStr.replace(/"/g, '\\"');
    let candidate = document.querySelector<HTMLElement>(`[data-bubble-entry-id="${escapedId}"]`);

    if (!candidate) {
        const grouped = document.querySelectorAll<HTMLElement>("[data-bubble-entry-members]");
        for (const el of grouped) {
            const members = (el.getAttribute("data-bubble-entry-members") || "")
                .split(",")
                .map((m) => m.trim());
            if (members.includes(idStr)) {
                candidate = el;
                break;
            }
        }
    }

    if (!candidate || !candidate.isConnected) {
        return null;
    }

    // Never clone a partial virtual segment of a tall merged bubble.
    if (candidate.closest("[data-merged-segment]")) {
        return null;
    }

    // If a long user message is collapsed behind an "展开" toggle, fall back to full uncollapsed render.
    const collapsedToggle = Array.from(
        candidate.querySelectorAll<HTMLButtonElement>('button[aria-expanded="false"]'),
    ).find((btn) => btn.textContent?.includes("展开"));
    if (collapsedToggle) {
        return null;
    }

    const rect = candidate.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) {
        return null;
    }

    return candidate;
}

/**
 * Clone a live message bubble and strip interactive-only chrome (hover toolbar,
 * animated shine border, floating code-block buttons) while keeping all theme
 * classes, prose formatting, syntax highlighting, icons, and plugin tags intact.
 */
export function prepareClonedBubbleForExport(
    liveBubble: HTMLElement,
    theme: ExportColorScheme,
): { element: HTMLElement; targetBubbleWidth: number } {
    const rect = liveBubble.getBoundingClientRect();
    const targetBubbleWidth = Math.round(
        clamp(rect.width, EXPORT_BUBBLE_MIN_WIDTH, EXPORT_BUBBLE_MAX_WIDTH),
    );

    const clone = liveBubble.cloneNode(true) as HTMLElement;

    // Remove floating/mobile message action toolbars
    clone.querySelectorAll('[data-aipp-slot="message-action-bar"], [data-aipp-slot="chat-table-tools"]').forEach((el) => el.remove());

    // Remove animated ShineBorder overlays
    clone.querySelectorAll('[class*="animate-shine"]').forEach((el) => el.remove());

    // Remove floating code-block copy/run toolbars (keep code content & filename/meta headers)
    clone.querySelectorAll(".aipp-sticky-code-toolbar").forEach((el) => el.remove());
    clone.querySelectorAll<HTMLButtonElement>('button[aria-label="复制代码"], button[title="复制代码"]').forEach((btn) => {
        const toolbar = btn.parentElement;
        if (toolbar && toolbar !== clone) {
            toolbar.remove();
        }
    });

    // Remove user-message collapse toggle button ("收起") if currently expanded
    clone.querySelectorAll<HTMLButtonElement>('button[aria-expanded="true"]').forEach((btn) => {
        if (btn.textContent?.includes("收起")) {
            btn.remove();
        }
    });

    // Expand horizontal scroll wrappers on tables so wide tables are not clipped
    clone.querySelectorAll<HTMLElement>(".aipp-markdown-table-scroll").forEach((wrapper) => {
        wrapper.style.overflowX = "visible";
    });

    // Ensure cloned bubble cleanly fills the framed export card with theme elevation shadow
    clone.style.display = "block";
    clone.style.width = "100%";
    clone.style.maxWidth = "none";
    clone.style.minWidth = "0";
    clone.style.margin = "0";
    clone.style.boxSizing = "border-box";
    clone.style.boxShadow = theme.backdrop.cardShadow;
    clone.style.transition = "none";
    clone.style.animation = "none";
    clone.style.transform = "none";

    return { element: clone, targetBubbleWidth };
}

/**
 * Create an offscreen host wrapper + an in-flow capture frame styled with the
 * theme-derived gradient backdrop. Keeping the capture frame itself positioned
 * normally (not fixed at -99999px) ensures modern-screenshot captures at (0, 0).
 */
export function createExportFrameHost(
    theme: ExportColorScheme,
    contentWidth: number,
    options?: { paddingX?: number; paddingY?: number },
): { host: HTMLDivElement; frame: HTMLDivElement; slot: HTMLDivElement } {
    const padX = options?.paddingX ?? EXPORT_FRAME_PADDING_X;
    const padY = options?.paddingY ?? EXPORT_FRAME_PADDING_Y;

    const host = document.createElement("div");
    host.setAttribute("data-aipp-export-host", "true");
    host.style.position = "fixed";
    host.style.left = "-100000px";
    host.style.top = "0";
    host.style.pointerEvents = "none";
    host.style.zIndex = "-1";
    host.style.opacity = "1";

    const frame = document.createElement("div");
    frame.setAttribute("data-aipp-export-frame", "true");
    frame.style.position = "relative";
    frame.style.width = `${contentWidth + padX * 2}px`;
    frame.style.padding = `${padY}px ${padX}px`;
    frame.style.backgroundColor = theme.backdrop.baseColor;
    frame.style.backgroundImage = theme.backdrop.backgroundImage;
    frame.style.boxSizing = "border-box";
    frame.style.fontFamily = theme.fontFamily;
    frame.style.color = theme.foreground;

    const slot = document.createElement("div");
    slot.style.width = `${contentWidth}px`;
    slot.style.boxSizing = "border-box";

    frame.appendChild(slot);
    host.appendChild(frame);

    return { host, frame, slot };
}

function arrayBufferToBase64(buffer: ArrayBuffer): string {
    const bytes = new Uint8Array(buffer);
    const chunkSize = 0x8000;
    let binary = "";
    for (let i = 0; i < bytes.length; i += chunkSize) {
        const chunk = bytes.subarray(i, i + chunkSize);
        binary += String.fromCharCode(...chunk);
    }
    return btoa(binary);
}

function collectUsedFontWeights(root: HTMLElement): Set<number> {
    const weights = new Set<number>([400]);
    const nodes: HTMLElement[] = [root, ...Array.from(root.querySelectorAll<HTMLElement>("*"))];
    for (const node of nodes) {
        const w = Number.parseInt(window.getComputedStyle(node).fontWeight, 10);
        if (Number.isFinite(w)) {
            weights.add(w);
        }
    }
    return weights;
}

function fontWeightRangeMatches(rangeText: string, usedWeights: Set<number>): boolean {
    const cleaned = rangeText.trim().toLowerCase();
    if (!cleaned || cleaned === "normal") {
        return usedWeights.has(400);
    }
    if (cleaned === "bold") {
        for (const w of usedWeights) {
            if (w >= 600) return true;
        }
        return false;
    }
    const parts = cleaned.split(/\s+/).map((p) => Number.parseInt(p, 10)).filter(Number.isFinite);
    if (parts.length === 1) {
        return usedWeights.has(parts[0]);
    }
    if (parts.length >= 2) {
        const [minW, maxW] = [Math.min(parts[0], parts[1]), Math.max(parts[0], parts[1])];
        for (const w of usedWeights) {
            if (w >= minW && w <= maxW) return true;
        }
        return false;
    }
    return true;
}

/**
 * Collect and cache embedded @font-face rules only for font weights actually used
 * in the captured subtree (avoiding redundant fetches and unused multi-MB weights).
 */
async function buildEmbeddedFontCss(root: HTMLElement): Promise<string> {
    const usedWeights = collectUsedFontWeights(root);
    const matchedRules: Array<{ family: string; weight: string; style: string; url: string; format: string }> = [];

    for (const sheet of Array.from(document.styleSheets)) {
        let rules: CSSRuleList;
        try {
            rules = sheet.cssRules;
        } catch {
            continue;
        }
        for (const rule of Array.from(rules)) {
            if (rule.type !== CSSRule.FONT_FACE_RULE) continue;
            const fontRule = rule as CSSFontFaceRule;
            const family = fontRule.style.getPropertyValue("font-family").trim();
            const src = fontRule.style.getPropertyValue("src").trim();
            const weight = fontRule.style.getPropertyValue("font-weight").trim() || "400";
            const style = fontRule.style.getPropertyValue("font-style").trim() || "normal";

            if (!family || !src) continue;
            if (!fontWeightRangeMatches(weight, usedWeights)) continue;

            const urlMatch = /url\((['"]?)([^)'"]+)\1\)(?:\s*format\((['"]?)([^)'"]+)\3\))?/i.exec(src);
            if (!urlMatch) continue;

            const rawUrl = urlMatch[2];
            const format = urlMatch[4] || "woff2";
            let resolvedUrl = rawUrl;
            if (!rawUrl.startsWith("data:")) {
                try {
                    const base = sheet.href || window.location.href;
                    resolvedUrl = new URL(rawUrl, base).href;
                } catch {
                    continue;
                }
            }
            matchedRules.push({ family, weight, style, url: resolvedUrl, format });
        }
    }

    const cssBlocks = await Promise.all(
        matchedRules.map(async ({ family, weight, style, url, format }) => {
            const cacheKey = `${family}|${weight}|${style}|${url}`;
            const cached = cachedFontRuleByUrl.get(cacheKey);
            if (cached) {
                return cached;
            }
            if (url.startsWith("data:")) {
                const block = `@font-face { font-family: ${family}; font-weight: ${weight}; font-style: ${style}; src: url("${url}") format("${format}"); }`;
                cachedFontRuleByUrl.set(cacheKey, block);
                return block;
            }
            try {
                const response = await fetch(url);
                if (!response.ok) return "";
                const buffer = await response.arrayBuffer();
                const mime = format === "woff2"
                    ? "font/woff2"
                    : format === "woff"
                        ? "font/woff"
                        : "font/ttf";
                const dataUri = `data:${mime};base64,${arrayBufferToBase64(buffer)}`;
                const block = `@font-face { font-family: ${family}; font-weight: ${weight}; font-style: ${style}; src: url("${dataUri}") format("${format}"); }`;
                cachedFontRuleByUrl.set(cacheKey, block);
                return block;
            } catch {
                return "";
            }
        }),
    );

    return cssBlocks.filter(Boolean).join("\n");
}

/**
 * Capture a mounted DOM frame into a crisp 2x HTMLCanvasElement using the browser's
 * real rendering engine via modern-screenshot (SVG foreignObject).
 */
export async function captureFrameToCanvas(
    frame: HTMLElement,
    theme: ExportColorScheme,
): Promise<HTMLCanvasElement> {
    await waitForExportImages(frame);
    // Let browser commit layout & paint before measuring
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));

    const width = Math.ceil(frame.scrollWidth || frame.getBoundingClientRect().width);
    const height = Math.ceil(frame.scrollHeight || frame.getBoundingClientRect().height);
    assertExportCanvasSize(width, height);

    const mobile = await isAndroid().catch(() => false);
    const embeddedFontCss = mobile ? "" : await buildEmbeddedFontCss(frame);

    const baseOptions = {
        scale: 2,
        width,
        height,
        backgroundColor: theme.backdrop.baseColor,
        maximumCanvasSize: 8192,
        features: {
            copyScrollbar: false,
            removeAbnormalAttributes: true,
            removeControlCharacter: true,
            fixSvgXmlDecode: true,
        },
    } as const;

    if (embeddedFontCss) {
        try {
            return await domToCanvas(frame, {
                ...baseOptions,
                font: { cssText: embeddedFontCss },
            });
        } catch (error) {
            console.warn("[export] Webfont-embedded capture failed, retrying with system fonts:", error);
        }
    }

    return await domToCanvas(frame, {
        ...baseOptions,
        font: false,
    });
}
