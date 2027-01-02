import { SKIP, visit } from "unist-util-visit";
import type { Node, Parent } from "unist";
import { findBareLocalPaths, type MatchedBareLocalPath } from "./localPathDetection";

interface TextNode extends Node {
    type: "text";
    value: string;
}

interface VFileLike {
    value?: unknown;
}

const SKIP_NODE_TYPES = new Set([
    "code",
    "inlineCode",
    "link",
    "linkReference",
    "definition",
    "html",
    "autoLocalPath",
]);
const BACKSLASH_PATH_HINT_REGEX = /(?:[A-Za-z]:|~|\.\.?)\\/;
const COMMONMARK_ESCAPE_REGEX = /\\([!"#$%&'()*+,\-./:;<=>?@[\\\]^_`{|}~])/g;

function unescapeCommonMarkText(raw: string): string {
    return raw.replace(COMMONMARK_ESCAPE_REGEX, "$1");
}

function createAutoLocalPathNode(match: MatchedBareLocalPath): Node {
    return {
        type: "autoLocalPath",
        data: {
            hName: "autolocalpath",
            hProperties: {
                "data-path": match.path,
                "data-relative": match.isRelative ? "true" : "false",
            },
        },
        children: [
            {
                type: "text",
                value: match.raw,
            } as TextNode,
        ],
    } as Node;
}

function processParentChildren(parent: Parent, source: string | null) {
    const children = parent.children;

    for (let i = 0; i < children.length; i += 1) {
        const child = children[i];
        if (child.type !== "text") continue;
        const textNode = child as TextNode;

        const nodeStart = textNode.position?.start?.offset;
        const nodeEnd = textNode.position?.end?.offset;
        const rawSlice =
            source !== null && nodeStart !== undefined && nodeEnd !== undefined
                ? source.slice(nodeStart, nodeEnd)
                : null;

        // 优先用原始 Markdown 文本段匹配反斜杠路径（保留可能被 CommonMark 转义的 `\_`、`\-` 等反斜杠）。
        const useRawSlice = rawSlice !== null && BACKSLASH_PATH_HINT_REGEX.test(rawSlice);
        const textBasis = useRawSlice ? rawSlice : textNode.value;
        const matches = findBareLocalPaths(textBasis);

        if (matches.length === 0) continue;

        const replacement: Node[] = [];
        let cursor = 0;

        for (const match of matches) {
            if (match.start > cursor) {
                const segment = textBasis.slice(cursor, match.start);
                replacement.push({
                    type: "text",
                    value: useRawSlice ? unescapeCommonMarkText(segment) : segment,
                } as TextNode);
            }
            replacement.push(createAutoLocalPathNode(match));
            cursor = match.end;
        }

        if (cursor < textBasis.length) {
            const tail = textBasis.slice(cursor);
            replacement.push({
                type: "text",
                value: useRawSlice ? unescapeCommonMarkText(tail) : tail,
            } as TextNode);
        }

        children.splice(i, 1, ...replacement);
        i += replacement.length - 1;
    }
}

/**
 * 识别普通正文里的裸本地文件/文件夹路径并包装为 `<autolocalpath>` 节点。
 * 节点在前端经 `inspect_chat_file_paths` 确认本机存在后升级为 `MarkdownLink`，否则保持原文本。
 */
export default function remarkAutoLocalPaths() {
    return (tree: Node, file?: VFileLike) => {
        const source = typeof file?.value === "string" ? file.value : null;
        visit(tree, (node: Node) => {
            if (SKIP_NODE_TYPES.has(node.type)) {
                return SKIP;
            }
            const parent = node as Partial<Parent>;
            if (!Array.isArray(parent.children) || parent.children.length === 0) {
                return;
            }
            processParentChildren(parent as Parent, source);
        });
    };
}
