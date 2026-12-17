import { describeToolCall, isRecord, type ToolCallView } from "./toolCallView";

type Fields = Record<string, unknown>;
const acpKinds = new Map(Object.entries({
    edit: "编辑内容", read: "读取数据", delete: "删除数据", move: "移动或重命名",
    search: "搜索", execute: "运行命令", fetch: "获取外部数据", switch_mode: "切换模式",
}));

function list(value: unknown): unknown[] {
    if (value == null) return [];
    return Array.isArray(value) ? value : [value];
}

function show(value: unknown): string {
    return typeof value === "string" ? value : JSON.stringify(value, null, 2);
}

function locationText(value: unknown) {
    if (!isRecord(value) || typeof value.path !== "string") return show(value);
    return value.line == null ? value.path : `${value.path} · 第 ${value.line} 行`;
}

function contentText(value: unknown) {
    if (!isRecord(value)) return show(value);
    if (value.type === "content" && isRecord(value.content) && value.content.type === "text") return show(value.content.text);
    if (value.type === "terminal" && typeof value.terminalId === "string") return `终端 ${value.terminalId}`;
    return show(value);
}

// ACP 的 diff 可能是唯一的编辑信息。只有协议中的 diff 允许省略 oldText（新文件）。
// 同时给出工具实参时，必须能核对为同一次修改，不能用预览覆盖其他操作。
function contentEdits(diffs: Fields[], input: unknown) {
    const files = [];
    for (const diff of diffs) {
        if (typeof diff.path !== "string" || typeof diff.newText !== "string"
            || (diff.oldText != null && typeof diff.oldText !== "string")) return;
        files.push({ path: diff.path, oldText: diff.oldText ?? "", newText: diff.newText });
    }
    if (input != null) {
        if (!isRecord(input)) return;
        if (Object.keys(input).length) {
            const file = files[0];
            if (files.length !== 1 || input.path !== file.path) return;
            if (Object.keys(input).some(key => !Object.hasOwn(file, key) || input[key] !== file[key as keyof typeof file])) return;
        }
    }
    return { files };
}

export function acpToolView(title: string, data: Fields): ToolCallView | undefined {
    if (!("rawInput" in data || "locations" in data || "content" in data)
        || Object.keys(data).some(key => !["kind", "rawInput", "locations", "content"].includes(key))) return;
    const kind = typeof data.kind === "string" ? data.kind.toLowerCase() : "";
    const content = list(data.content);
    const diffs = content.filter((item): item is Fields => isRecord(item) && item.type === "diff");
    const canEdit = !kind || kind === "edit" || kind === "other";
    const edits = canEdit && diffs.length ? contentEdits(diffs, data.rawInput) : undefined;
    const name = title || kind;
    const view = describeToolCall(name, data.rawInput ?? undefined);
    const context: [string, string][] = [];
    if (diffs.length) {
        view.changes = edits && describeToolCall("edit", edits).changes;
    } else if (!canEdit) {
        view.changes = undefined;
    } else if (kind === "edit" && !view.changes && !name.startsWith("File ")) {
        view.changes = describeToolCall("edit", data.rawInput).changes;
    }
    const locations = list(data.locations);
    if (view.changes && locations.some(item => !isRecord(item) || typeof item.path !== "string" || !view.changes?.paths.has(item.path))) {
        // 不把只覆盖一部分位置的对照展示成完整的批量修改。
        view.changes = undefined;
    }
    if (view.changes) {
        if (title && title.toLowerCase() !== "edit") context.push(["操作", title]);
        const created = diffs.filter(item => item.oldText == null);
        if (created.length) context.push(["新建文件", created.map(item => item.path).join("\n")]);
    } else if (acpKinds.has(kind)) {
        view.label = acpKinds.get(kind);
    }
    const positions = locations.filter(item => !view.changes || !isRecord(item) || item.line != null);
    if (positions.length) context.push(["涉及位置", positions.map(locationText).join("\n")]);
    const extra = view.changes ? content.filter(item => !isRecord(item) || item.type !== "diff") : content;
    if (extra.length) context.push(["请求内容", extra.map(contentText).join("\n")]);
    view.context = context;
    return view;
}

export function openCodeToolView(title: string, data: Fields): ToolCallView | undefined {
    // 已验证的 MCP 调用直接传入工具实参，只解包 OpenCode 自身的 permission.asked。
    if (data.permission !== title || !title || typeof data.id !== "string" || typeof data.sessionID !== "string"
        || !Array.isArray(data.patterns)) return;
    const { id, sessionID, permission, tool, patterns, always, metadata, ...extra } = data;
    const view = describeToolCall(title, metadata ?? undefined);
    const context: [string, string][] = [];
    const repeatsCommand = patterns.length === 1 && isRecord(metadata) && typeof metadata.command === "string" && patterns[0] === metadata.command;
    if (patterns.length && !repeatsCommand) context.push(["本次范围", patterns.map(show).join("\n")]);
    if (list(always).length) context.push(["记住规则的范围", list(always).map(show).join("\n")]);
    if (Object.keys(extra).length) context.push(["其他参数", show(extra)]);
    view.context = context;
    return view;
}
