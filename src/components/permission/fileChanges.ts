import { countChanges, diffLines, type DiffLine } from "../artifact/lineDiff";

type Params = Record<string, unknown>;
export interface EditBlock {
    path: string;
    line?: number;
    all: boolean;
    lines: DiffLine[];
}
export interface FileChanges {
    blocks: EditBlock[];
    paths: Map<string, number[]>;
    added: number;
    removed: number;
    replaceAll: boolean;
}

const editTools = new Set(["Edit", "MultiEdit", "edit", "edit_file", "replace_file_content", "multi_replace_file_content"]);
const pairs = [
    ["Target", "Replacement"], ["old_string", "new_string"], ["oldText", "newText"],
    ["oldString", "newString"], ["TargetContent", "ReplacementContent"], ["before", "after"],
];
const pathFields = ["Path", "path", "file_path", "filePath", "TargetFile"];
const editFields = new Set([...pathFields, ...pairs.flat(), "line", "StartLine", "EndLine", "startLine",
    "replace_all", "replaceAll", "AllowMultiple", "edits", "ReplacementChunks", "files"]);

function record(value: unknown): value is Params {
    return value !== null && typeof value === "object" && !Array.isArray(value);
}

function text(value: unknown) {
    if (typeof value === "string") return value;
    if (Array.isArray(value) && value.every(line => typeof line === "string")) return value.join("\n");
}

// 只保留变更两侧各一行上下文，原始请求仍可展开核对。
function splitChanges(lines: DiffLine[], path: string, start: number | undefined, all: boolean): EditBlock[] {
    const blocks: EditBlock[] = [];
    let offset = 0;
    let i = 0;
    while (i < lines.length) {
        if (lines[i].kind === "same") {
            offset++;
            i++;
            continue;
        }
        const from = i;
        const line = start === undefined ? undefined : start + offset;
        while (i < lines.length && lines[i].kind !== "same") {
            if (lines[i].kind === "del") offset++;
            i++;
        }
        blocks.push({ path, line, all, lines: lines.slice(Math.max(0, from - 1), i + 1) });
    }
    return blocks;
}

/** 只展示能完整还原的变更。批次不完整或参数有歧义时，整批保留原参数。 */
export function fileChanges(name: string, input: Params): FileChanges | undefined {
    if (!editTools.has(name) && !/^File(?:\s|$)/.test(name)) return;
    const blocks: EditBlock[] = [];
    const paths = new Map<string, number[]>();
    let added = 0, removed = 0;
    function collect(item: unknown, inheritedPath = "", depth = 0): boolean {
        if (!record(item) || depth > 2 || Object.keys(item).some(k => !editFields.has(k))) return false;
        const keys = pathFields.filter(k => k in item);
        const path = keys.length ? item[keys[0]] : inheritedPath;
        if (keys.length > 1 || typeof path !== "string" || (inheritedPath && inheritedPath !== path)) return false;
        const batches = ["files", "edits", "ReplacementChunks"].filter(k => k in item);
        const matches = pairs.filter(([a, b]) => a in item || b in item);
        if (batches.length + matches.length !== 1) return false;
        if (batches.length) {
            if (Object.keys(item).some(k => !keys.includes(k) && k !== batches[0])) return false;
            const batch = item[batches[0]];
            return Array.isArray(batch) && batch.length > 0 && batch.every(entry => collect(entry, path, depth + 1));
        }
        if (!path.trim()) return false;
        if (name.startsWith("File ") && name.slice(5).replaceAll("\\", "/") !== path.replaceAll("\\", "/")) return false;
        const [a, b] = matches[0];
        const before = text(item[a]), after = text(item[b]);
        if (before === undefined || after === undefined) return false;
        const start = item.line ?? item.StartLine ?? item.startLine;
        if (start !== undefined && (typeof start !== "number" || !Number.isSafeInteger(start) || start < 1)) return false;
        if (item.EndLine !== undefined && (typeof item.EndLine !== "number" || !Number.isSafeInteger(item.EndLine))) return false;
        const flags = [item.replace_all, item.replaceAll, item.AllowMultiple];
        if (flags.some(flag => flag !== undefined && typeof flag !== "boolean")) return false;
        const lines = diffLines(before, after);
        const counts = countChanges(lines);
        if (!counts.added && !counts.removed) return false;
        added += counts.added;
        removed += counts.removed;
        const indexes = paths.get(path) ?? [];
        for (const block of splitChanges(lines, path, start, flags.includes(true))) {
            indexes.push(blocks.length);
            blocks.push(block);
        }
        paths.set(path, indexes);
        return true;
    }
    if (!collect(input)) return;
    return { blocks, paths, added, removed, replaceAll: blocks.some(block => block.all) };
}
