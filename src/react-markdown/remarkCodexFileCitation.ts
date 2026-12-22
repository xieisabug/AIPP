import { visit } from "unist-util-visit";
import type { Node, Parent } from "unist";
import { parseLocalFileLink } from "./localFileLink";

interface TextNode extends Node {
    type: "text";
    value: string;
}

interface LinkNode extends Node {
    type: "link";
    url: string;
    title?: string | null;
    children: TextNode[];
}

interface VFileLike {
    value?: unknown;
}

export interface CodexFileCitation {
    path: string;
    label?: string;
    artifactKind?: string;
    purpose?: string;
    line?: string;
    attributes: Record<string, string>;
}

export interface MatchedCodexFileCitation {
    start: number;
    end: number;
    citation: CodexFileCitation;
}

const DIRECTIVE_PREFIX = ":codex-file-citation";
const ATTR_REGEX = /([A-Za-z_][A-Za-z0-9_-]*)\s*=\s*(?:"((?:\\.|[^"\\])*)"|'((?:\\.|[^'\\])*)'|([^\s"'}]+))/g;
const NON_PASSTHROUGH_SIBLING_TYPES = new Set(["code", "inlineCode", "break", "html"]);

const ARTIFACT_KIND_LABELS: Record<string, string> = {
    workbook: "表格",
    spreadsheet: "表格",
    document: "文档",
    presentation: "演示文稿",
    slide: "演示文稿",
    pdf: "PDF",
    image: "图片",
    audio: "音频",
    video: "视频",
    code: "代码",
    file: "文件",
};

const PURPOSE_LABELS: Record<string, string> = {
    source: "来源",
    reference: "参考",
    output: "产出",
    artifact: "制品",
    attachment: "附件",
};

function unescapeQuoted(value: string): string {
    return value.replace(/\\(["'\\])/g, "$1");
}

export function parseCodexCitationAttributes(raw: string): Record<string, string> {
    const attributes: Record<string, string> = {};
    ATTR_REGEX.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = ATTR_REGEX.exec(raw)) !== null) {
        const key = match[1].toLowerCase();
        const value =
            match[2] !== undefined
                ? unescapeQuoted(match[2])
                : match[3] !== undefined
                    ? unescapeQuoted(match[3])
                    : match[4] ?? "";
        attributes[key] = value;
    }
    return attributes;
}

function findClosingBrace(input: string, openBraceIndex: number): number {
    let quote: '"' | "'" | null = null;
    for (let i = openBraceIndex + 1; i < input.length; i += 1) {
        const ch = input[i];
        if (quote) {
            if (ch === "\\" && i + 1 < input.length) {
                i += 1;
                continue;
            }
            if (ch === quote) {
                quote = null;
            }
            continue;
        }
        if (ch === '"' || ch === "'") {
            quote = ch;
        } else if (ch === "}") {
            return i;
        }
    }
    return -1;
}

function filenameFromPath(rawPath: string): string {
    const trimmed = rawPath.trim();
    if (/^(?:https?|file):/i.test(trimmed)) {
        const withoutQuery = trimmed.split(/[?#]/, 1)[0].replace(/\/+$/, "");
        const last = withoutQuery.split("/").pop() || trimmed;
        try {
            return decodeURIComponent(last);
        } catch {
            return last;
        }
    }
    const normalized = trimmed
        .replace(/#L\d+(?:-L?\d+)?$/i, "")
        .replace(/\\/g, "/")
        .replace(/\/+$/, "");
    const segment = normalized.split("/").pop();
    return segment || trimmed;
}

function stripLineRangeSuffix(rawPath: string): string {
    return rawPath
        .replace(/#L\d+(?:-L?\d+)?$/i, "")
        .replace(/(\.[a-z\d]+):(\d+)(?::\d+|-\d+)?$/i, "$1");
}

/**
 * 解析 citation 的目标链接：
 * - 本地文件（含 Windows 路径、带空格/中文/百分号/# 的路径、相对路径、file://）编码为 rehypeSanitize 放行的路径；
 * - http/https 链接原样放行；
 * - 其余协议（如 javascript:/data:）拒绝，避免生成不安全链接。
 */
export function resolveCitationHref(rawPath: string): string | null {
    const trimmed = rawPath.trim();
    if (!trimmed) return null;

    if (/^https?:\/\//i.test(trimmed)) {
        try {
            return new URL(trimmed).href;
        } catch {
            return null;
        }
    }

    if (/^file:/i.test(trimmed)) {
        const fileLocal = parseLocalFileLink(stripLineRangeSuffix(trimmed));
        return fileLocal ? fileLocal.path.split("/").map(encodeURIComponent).join("/") : null;
    }

    const pathWithoutRange = stripLineRangeSuffix(trimmed);
    const slashNormalized = pathWithoutRange.replace(/\\/g, "/");
    if (/^[a-z][a-z\d+.-]*:/i.test(slashNormalized) && !/^[a-z]:\//i.test(slashNormalized)) {
        return null;
    }

    // 普通操作系统路径先按段编码再交给 parseLocalFileLink，避免文件名中的 `%`、`#`、`?` 被误解析。
    const encoded = slashNormalized.split("/").map(encodeURIComponent).join("/");
    const encodedLocal = parseLocalFileLink(encoded);
    if (encodedLocal) {
        return encodedLocal.path.split("/").map(encodeURIComponent).join("/");
    }

    const directLocal = parseLocalFileLink(pathWithoutRange);
    return directLocal ? directLocal.path.split("/").map(encodeURIComponent).join("/") : null;
}

export function resolveCitationLabel(citation: CodexFileCitation): string {
    const explicit = citation.label?.trim()
        || citation.attributes.label?.trim()
        || citation.attributes.display_name?.trim()
        || citation.attributes.title?.trim()
        || citation.attributes.name?.trim();
    if (explicit) return explicit;
    const base = filenameFromPath(citation.path);
    const hasLineSuffix = /:\d+(?::\d+|-\d+)?$/.test(citation.path.trim());
    return citation.line && !hasLineSuffix ? `${base}:${citation.line}` : base;
}

export function resolveCitationTitle(citation: CodexFileCitation): string {
    const normalizedPath = citation.path.replace(/\\/g, "/");
    const kindLabel = citation.artifactKind
        ? ARTIFACT_KIND_LABELS[citation.artifactKind.toLowerCase()] ?? citation.artifactKind
        : undefined;
    const purposeLabel = citation.purpose
        ? PURPOSE_LABELS[citation.purpose.toLowerCase()] ?? citation.purpose
        : undefined;
    const locationLabel = citation.attributes.sheet?.trim()
        || citation.attributes.slide?.trim()
        || citation.attributes.page?.trim()
        || undefined;
    const tags = [kindLabel, purposeLabel, locationLabel].filter(Boolean);
    return tags.length > 0 ? `${normalizedPath}（${tags.join(" · ")}）` : normalizedPath;
}

function buildCitation(
    attributes: Record<string, string>,
    bracketLabel?: string,
): CodexFileCitation | null {
    const path = attributes.path?.trim();
    if (!path) return null;
    const line = attributes.line?.trim()
        || (attributes.start_line?.trim()
            ? (attributes.end_line?.trim()
                ? `${attributes.start_line.trim()}-${attributes.end_line.trim()}`
                : attributes.start_line.trim())
            : undefined);
    return {
        path,
        label: bracketLabel?.trim() || undefined,
        artifactKind: attributes.artifact_kind?.trim() || undefined,
        purpose: attributes.purpose?.trim() || undefined,
        line,
        attributes,
    };
}

function parseDirectiveAt(input: string, start: number): MatchedCodexFileCitation | null {
    if (!input.startsWith(DIRECTIVE_PREFIX, start)) return null;
    let cursor = start + DIRECTIVE_PREFIX.length;
    let bracketLabel: string | undefined;

    if (input[cursor] === "[") {
        const closeBracket = input.indexOf("]", cursor + 1);
        if (closeBracket === -1) return null;
        bracketLabel = input.slice(cursor + 1, closeBracket);
        cursor = closeBracket + 1;
    }

    if (input[cursor] !== "{") return null;

    const closeBrace = findClosingBrace(input, cursor);
    if (closeBrace === -1) return null;

    const rawAttrs = input.slice(cursor + 1, closeBrace);
    const citation = buildCitation(parseCodexCitationAttributes(rawAttrs), bracketLabel);
    if (!citation) return null;

    return {
        start,
        end: closeBrace + 1,
        citation,
    };
}

export function findCodexFileCitations(input: string): MatchedCodexFileCitation[] {
    if (!input.includes(DIRECTIVE_PREFIX)) return [];
    const matches: MatchedCodexFileCitation[] = [];
    let searchFrom = 0;

    while (searchFrom < input.length) {
        const start = input.indexOf(DIRECTIVE_PREFIX, searchFrom);
        if (start === -1) break;
        const parsed = parseDirectiveAt(input, start);
        if (parsed) {
            matches.push(parsed);
            searchFrom = parsed.end;
        } else {
            searchFrom = start + DIRECTIVE_PREFIX.length;
        }
    }

    return matches;
}

function createCitationLinkNode(citation: CodexFileCitation): LinkNode | null {
    const href = resolveCitationHref(citation.path);
    if (!href) return null;
    return {
        type: "link",
        url: href,
        title: resolveCitationTitle(citation),
        children: [
            {
                type: "text",
                value: resolveCitationLabel(citation),
            },
        ],
    };
}

function findNthCharIndex(value: string, ch: string, nth: number): number {
    let seen = 0;
    for (let i = 0; i < value.length; i += 1) {
        if (value[i] === ch) {
            seen += 1;
            if (seen === nth) return i;
        }
    }
    return -1;
}

function extractTailFromEndText(
    endNode: TextNode,
    rawEndOffset: number,
    source: string,
): string {
    const startOffset = endNode.position?.start?.offset;
    const endOffset = endNode.position?.end?.offset;
    if (startOffset === undefined || endOffset === undefined) return "";
    if (rawEndOffset >= endOffset) return "";
    const rawNodeText = source.slice(startOffset, endOffset);
    if (rawNodeText === endNode.value) {
        return endNode.value.slice(rawEndOffset - startOffset);
    }
    const prefixRaw = source.slice(startOffset, rawEndOffset);
    const braceCount = (prefixRaw.match(/\}/g) || []).length;
    if (braceCount > 0) {
        const idx = findNthCharIndex(endNode.value, "}", braceCount);
        if (idx !== -1) {
            return endNode.value.slice(idx + 1);
        }
    }
    return source.slice(rawEndOffset, endOffset);
}

function processParentChildren(parent: Parent, source: string | null) {
    const children = parent.children;

    for (let i = 0; i < children.length; i += 1) {
        const child = children[i];
        if (child.type !== "text") continue;
        const textNode = child as TextNode;
        if (!textNode.value.includes(DIRECTIVE_PREFIX)) continue;

        const nodeStart = textNode.position?.start?.offset;
        const nodeEnd = textNode.position?.end?.offset;
        const rawSlice =
            source !== null && nodeStart !== undefined && nodeEnd !== undefined
                ? source.slice(nodeStart, nodeEnd)
                : null;

        const valueMatches = findCodexFileCitations(textNode.value);
        const rawMatches = rawSlice !== null ? findCodexFileCitations(rawSlice) : [];

        // 1. 优先替换完整落在当前 text 节点内的指令（优先用 rawSlice 保留 Windows 反斜杠）。
        if (valueMatches.length > 0) {
            const replacement: Node[] = [];
            let cursor = 0;
            let lastMatchedRawEnd: number | undefined;

            for (let m = 0; m < valueMatches.length; m += 1) {
                const valueMatch = valueMatches[m];
                const rawMatch = rawMatches.length === valueMatches.length ? rawMatches[m] : undefined;
                const citation = rawMatch ? rawMatch.citation : valueMatch.citation;
                const linkNode = createCitationLinkNode(citation);
                if (!linkNode) continue;

                if (valueMatch.start > cursor) {
                    replacement.push({
                        type: "text",
                        value: textNode.value.slice(cursor, valueMatch.start),
                    } as TextNode);
                }
                replacement.push(linkNode);
                cursor = valueMatch.end;
                if (rawMatch && nodeStart !== undefined) {
                    lastMatchedRawEnd = nodeStart + rawMatch.end;
                }
            }

            if (replacement.length > 0) {
                if (cursor < textNode.value.length) {
                    const tailNode: TextNode = {
                        type: "text",
                        value: textNode.value.slice(cursor),
                    };
                    if (lastMatchedRawEnd !== undefined && textNode.position) {
                        tailNode.position = {
                            start: { ...textNode.position.start, offset: lastMatchedRawEnd },
                            end: { ...textNode.position.end },
                        };
                    }
                    replacement.push(tailNode);
                }

                children.splice(i, 1, ...replacement);
                // 跳过刚生成的节点，保留尾部 textNode 给下一轮继续检查（可能含跨节点指令）。
                const hasTail = cursor < textNode.value.length;
                i += replacement.length - (hasTail ? 2 : 1);
                continue;
            }
        }

        // 2. 处理被 CommonMark/GFM 切分到多个兄弟节点中的指令（如 path 含 `_draft_` 或 `https://...`）。
        if (source === null || nodeStart === undefined || nodeEnd === undefined) continue;

        let searchFrom = nodeStart;
        while (searchFrom < nodeEnd) {
            const rawStart = source.indexOf(DIRECTIVE_PREFIX, searchFrom);
            if (rawStart === -1 || rawStart >= nodeEnd) break;

            const parsed = parseDirectiveAt(source, rawStart);
            if (!parsed) {
                searchFrom = rawStart + DIRECTIVE_PREFIX.length;
                continue;
            }

            const linkNode = createCitationLinkNode(parsed.citation);
            if (!linkNode) {
                searchFrom = parsed.end;
                continue;
            }

            const closeBraceOffset = parsed.end - 1;
            let endSiblingIndex = -1;
            let blocked = false;
            for (let j = i + 1; j < children.length; j += 1) {
                const sibling = children[j];
                const sibStart = sibling.position?.start?.offset;
                const sibEnd = sibling.position?.end?.offset;
                if (sibStart === undefined || sibEnd === undefined) {
                    blocked = true;
                    break;
                }
                if (sibStart <= closeBraceOffset && closeBraceOffset < sibEnd) {
                    if (sibling.type === "text") {
                        endSiblingIndex = j;
                    }
                    break;
                }
                if (NON_PASSTHROUGH_SIBLING_TYPES.has(sibling.type)) {
                    blocked = true;
                    break;
                }
            }

            if (blocked || endSiblingIndex === -1) {
                searchFrom = parsed.end;
                continue;
            }

            const valueDirectiveIdx = textNode.value.lastIndexOf(DIRECTIVE_PREFIX);
            const beforeText = valueDirectiveIdx > 0 ? textNode.value.slice(0, valueDirectiveIdx) : "";
            const endNode = children[endSiblingIndex] as TextNode;
            const afterText = extractTailFromEndText(endNode, parsed.end, source);

            const replacement: Node[] = [];
            if (beforeText) {
                replacement.push({ type: "text", value: beforeText } as TextNode);
            }
            replacement.push(linkNode);
            if (afterText) {
                const tailNode: TextNode = {
                    type: "text",
                    value: afterText,
                    ...(endNode.position
                        ? {
                            position: {
                                start: { ...endNode.position.start, offset: parsed.end },
                                end: { ...endNode.position.end },
                            },
                        }
                        : {}),
                };
                replacement.push(tailNode);
            }

            children.splice(i, endSiblingIndex - i + 1, ...replacement);
            i += replacement.length - (afterText ? 2 : 1);
            break;
        }
    }
}

/**
 * 在纯文本/非 AST 场景（例如 PDF 导出）中，将正文里的 `:codex-file-citation{...}`
 * 转为标准 Markdown 链接，同时跳过代码块与行内代码。
 */
export function replaceCodexFileCitationsWithMarkdownLinks(markdown: string): string {
    if (!markdown.includes(DIRECTIVE_PREFIX)) return markdown;

    const lines = markdown.split("\n");
    let fence: { char: string; length: number } | null = null;
    const outputLines: string[] = [];

    for (const line of lines) {
        if (fence) {
            outputLines.push(line);
            const closeMatch = /^\s*(`{3,}|~{3,})\s*$/.exec(line);
            if (closeMatch && closeMatch[1][0] === fence.char && closeMatch[1].length >= fence.length) {
                fence = null;
            }
            continue;
        }

        const openMatch = /^\s*(`{3,}|~{3,})/.exec(line);
        if (openMatch) {
            fence = { char: openMatch[1][0], length: openMatch[1].length };
            outputLines.push(line);
            continue;
        }

        outputLines.push(replaceInLineOutsideInlineCode(line));
    }

    return outputLines.join("\n");
}

function replaceInLineOutsideInlineCode(line: string): string {
    if (!line.includes(DIRECTIVE_PREFIX)) return line;
    let out = "";
    let i = 0;

    while (i < line.length) {
        if (line[i] === "`") {
            let ticks = 1;
            while (i + ticks < line.length && line[i + ticks] === "`") ticks += 1;
            const closer = line.indexOf("`".repeat(ticks), i + ticks);
            if (closer !== -1) {
                out += line.slice(i, closer + ticks);
                i = closer + ticks;
                continue;
            }
            out += line.slice(i, i + ticks);
            i += ticks;
            continue;
        }

        if (line.startsWith(DIRECTIVE_PREFIX, i)) {
            const parsed = parseDirectiveAt(line, i);
            if (parsed) {
                const href = resolveCitationHref(parsed.citation.path);
                if (href) {
                    const label = resolveCitationLabel(parsed.citation).replace(/([\[\]])/g, "\\$1");
                    const safeHref = href.replace(/\(/g, "%28").replace(/\)/g, "%29");
                    out += `[${label}](${safeHref})`;
                    i = parsed.end;
                    continue;
                }
            }
        }

        out += line[i];
        i += 1;
    }

    return out;
}

/**
 * 兼容 Codex 输出的 `:codex-file-citation{path="..." artifact_kind="..." purpose="..."}` 指令，
 * 将其转为标准 Markdown 链接节点，复用 AIPP 现有的 MarkdownLink 图标、本地文件预览与右键菜单。
 */
export default function remarkCodexFileCitation() {
    return (tree: Node, file?: VFileLike) => {
        const source = typeof file?.value === "string" ? file.value : null;
        visit(tree, (node: Node) => {
            if (node.type === "code" || node.type === "inlineCode" || node.type === "link") {
                return;
            }
            const parent = node as Partial<Parent>;
            if (!Array.isArray(parent.children) || parent.children.length === 0) {
                return;
            }
            processParentChildren(parent as Parent, source);
        });
    };
}
