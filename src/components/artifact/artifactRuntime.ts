import consoleScript from "../../../src-tauri/artifacts/runtime/aipp-console.js?raw";

/** 预览器能渲染的类型；与后端 preview_router 发出的 `type` 一致。 */
export type ArtifactPreviewType =
    | "react"
    | "vue"
    | "mermaid"
    | "html"
    | "svg"
    | "xml"
    | "markdown"
    | "md"
    | "drawio"
    | "powershell"
    | "applescript"
    /** 多文件版本：按工程在浏览器内加载（见 ProjectFrame）。 */
    | "project";

const PREVIEW_TYPES: readonly ArtifactPreviewType[] = [
    "react",
    "vue",
    "mermaid",
    "html",
    "svg",
    "xml",
    "markdown",
    "md",
    "drawio",
    "powershell",
    "applescript",
    "project",
];

export function toPreviewType(value: string | undefined | null): ArtifactPreviewType | null {
    return value && (PREVIEW_TYPES as readonly string[]).includes(value) ? (value as ArtifactPreviewType) : null;
}

/** React/Vue 需要本机预览服务器，其余类型直接在窗口内渲染。 */
export function needsDevServer(type: ArtifactPreviewType | null): type is "react" | "vue" {
    return type === "react" || type === "vue";
}

/**
 * 某个窗口的 React/Vue 预览实例 ID。须与 Rust `shared_components::preview_instance_id` 一致：
 * 主预览窗口沿用 `react`/`vue`，其他窗口加后缀，互不关闭对方的服务器。
 */
export function previewInstanceId(kind: "react" | "vue", targetWindow: string): string {
    return targetWindow === "artifact_preview" ? kind : `${kind}-${targetWindow}`;
}

/** 运行时控制台条目：`build` 来自后端构建日志，`runtime` 来自预览页面里的诊断脚本。 */
export interface ArtifactConsoleEntry {
    level: "log" | "info" | "warn" | "error" | "debug" | "success";
    message: string;
    source: "build" | "runtime";
    time: number;
}

/** 预览页面里的诊断脚本通过 postMessage 发来的消息。 */
export function readRuntimeConsoleMessage(data: unknown): ArtifactConsoleEntry | null {
    if (!data || typeof data !== "object" || !(data as { __aippArtifactConsole?: unknown }).__aippArtifactConsole) {
        return null;
    }
    const entry = (data as { entry?: { level?: unknown; message?: unknown; time?: unknown } }).entry;
    if (!entry || typeof entry.message !== "string") return null;
    const level = typeof entry.level === "string" ? entry.level : "log";
    return {
        level: (["log", "info", "warn", "error", "debug"].includes(level) ? level : "log") as ArtifactConsoleEntry["level"],
        message: entry.message,
        source: "runtime",
        time: typeof entry.time === "number" ? entry.time : Date.now(),
    };
}

/** 去掉整行注释、压成一行，注入后页面报错的行号与原文一致。规则与 Rust `inline_console_script` 一致。 */
export function compactScript(source: string): string {
    return source
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter((line) => line && !line.startsWith("//"))
        .join(" ");
}

const INLINE_CONSOLE_SCRIPT = compactScript(consoleScript);

/** 压成一行的诊断脚本，供需要自行拼装文档的预览（工程运行时）使用。 */
export function inlineConsoleScript(): string {
    return INLINE_CONSOLE_SCRIPT;
}

/**
 * 把诊断脚本内联到 HTML 最前面（`<head>` 之后，否则 `<html>` 之后，否则文首），
 * 先于页面自身脚本运行。规则与 Rust `shared_components::inject_console_script` 一致。
 */
export function injectConsoleScript(html: string): string {
    const tag = `<script>${INLINE_CONSOLE_SCRIPT}</script>`;
    const insertAfter = (tagName: string): number | null => {
        const pattern = new RegExp(`<${tagName}(?=[\\s>])[^>]*>`, "i");
        const match = pattern.exec(html);
        return match ? match.index + match[0].length : null;
    };
    const index = insertAfter("head") ?? insertAfter("html");
    return index === null ? tag + html : html.slice(0, index) + tag + html.slice(index);
}

/** 代码视图高亮用的语言。 */
export function codeLanguageFor(type: ArtifactPreviewType | null): string {
    switch (type) {
        case "react":
            return "tsx";
        case "vue":
            return "vue";
        case "mermaid":
            return "mermaid";
        case "html":
            return "html";
        case "powershell":
        case "applescript":
            return type;
        case "svg":
        case "xml":
        case "drawio":
            return "xml";
        case "markdown":
        case "md":
            return "markdown";
        default:
            return "text";
    }
}

/** 按文件扩展名取代码高亮语言（多文件工程的代码视图）。 */
export function codeLanguageForFile(name: string): string {
    const ext = name.split(".").pop()?.toLowerCase() ?? "";
    const map: Record<string, string> = {
        ts: "typescript",
        tsx: "tsx",
        js: "javascript",
        jsx: "jsx",
        mjs: "javascript",
        vue: "vue",
        html: "html",
        htm: "html",
        css: "css",
        json: "json",
        md: "markdown",
        svg: "xml",
        xml: "xml",
        ps1: "powershell",
        applescript: "applescript",
    };
    return map[ext] ?? "text";
}

/** 「保存源文件」默认扩展名。 */
export function sourceFileExtension(type: ArtifactPreviewType): string {
    switch (type) {
        case "react":
            return "tsx";
        case "md":
            return "md";
        case "markdown":
            return "md";
        case "mermaid":
            return "mmd";
        case "powershell":
            return "ps1";
        case "project":
            return "txt";
        default:
            return type;
    }
}

const TYPE_LABELS: Record<ArtifactPreviewType, string> = {
    react: "React",
    vue: "Vue",
    mermaid: "Mermaid",
    html: "HTML",
    svg: "SVG",
    xml: "XML",
    markdown: "Markdown",
    md: "Markdown",
    drawio: "Draw.io",
    powershell: "PowerShell",
    applescript: "AppleScript",
    project: "多文件工程",
};

export function previewTypeLabel(type: ArtifactPreviewType): string {
    return TYPE_LABELS[type];
}

/** 交给 AI 修复的报告：只带错误，相同内容只保留一次，长度受限。 */
export function buildFixReport(options: {
    title?: string;
    type: ArtifactPreviewType | null;
    entries: ArtifactConsoleEntry[];
}): string | null {
    const errors: string[] = [];
    for (const entry of options.entries) {
        if (entry.level !== "error") continue;
        const text = entry.message.trim();
        if (text && !errors.includes(text)) errors.push(text);
    }
    if (errors.length === 0) return null;
    const MAX_CHARS = 6000;
    let body = "";
    let included = 0;
    for (const error of errors) {
        const next = body ? `${body}\n\n${error}` : error;
        if (included > 0 && next.length > MAX_CHARS) break;
        body = next.length > MAX_CHARS ? `${next.slice(0, MAX_CHARS)}…` : next;
        included += 1;
    }
    if (included < errors.length) {
        body += `\n\n……另有 ${errors.length - included} 条错误未列出`;
    }
    const name = options.title ? `「${options.title}」` : "";
    const kind = options.type ? `（${previewTypeLabel(options.type)}）` : "";
    const fence = body.includes("```") ? "~~~~" : "```";
    return `Artifact${name}${kind}预览时出现以下错误，请修复：\n\n${fence}\n${body}\n${fence}`;
}

/** 「选择元素修改」：预览页面里点中的元素（由诊断脚本的点选模式发来）。 */
export interface PickedElement {
    tag: string;
    selector: string;
    text: string;
    html: string;
    rect?: { x: number; y: number; width: number; height: number };
}

export type PickMessage = { state: "picked"; element: PickedElement } | { state: "cancelled" };

/** 能在页面里点选元素的预览类型（页面里有诊断脚本）。 */
export function supportsElementPick(type: ArtifactPreviewType | null): boolean {
    return type === "html" || type === "react" || type === "vue" || type === "project";
}

export function readPickMessage(data: unknown): PickMessage | null {
    if (!data || typeof data !== "object" || (data as { __aippArtifactPick?: unknown }).__aippArtifactPick !== 1) {
        return null;
    }
    const { state, element } = data as { state?: unknown; element?: Partial<PickedElement> | null };
    if (state === "cancelled") return { state };
    if (state !== "picked" || !element || typeof element.tag !== "string" || typeof element.selector !== "string") {
        return null;
    }
    return {
        state,
        element: {
            tag: element.tag,
            selector: element.selector,
            text: typeof element.text === "string" ? element.text : "",
            html: typeof element.html === "string" ? element.html : "",
            rect: element.rect,
        },
    };
}

/** 填进会话输入框的修改要求：说明改哪个 Artifact 的哪个元素，附上定位信息。 */
export function buildElementEditRequest(options: {
    title?: string;
    type: ArtifactPreviewType | null;
    version?: number | null;
    element: PickedElement;
    instruction: string;
    /** 是否附带了元素截图（作为输入框附件）。 */
    withScreenshot?: boolean;
}): string {
    const { element } = options;
    const name = options.title ? `「${options.title}」` : "";
    const kind = options.type ? `（${previewTypeLabel(options.type)}）` : "";
    const version = options.version ? ` v${options.version}` : "";
    const lines = [`请修改 Artifact${name}${kind}${version}里的这个元素：${options.instruction.trim()}`, "", `- 元素：\`<${element.tag}>\``];
    if (element.selector) lines.push(`- 位置：\`${element.selector}\``);
    if (element.text) lines.push(`- 文字：${element.text}`);
    if (options.withScreenshot) lines.push("- 截图：见附件");
    if (element.html) {
        const fence = element.html.includes("```") ? "~~~~" : "```";
        lines.push("", "页面中渲染出的 HTML（可能与源码写法不同）：", `${fence}html`, element.html, fence);
    }
    return lines.join("\n");
}
