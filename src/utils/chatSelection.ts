/**
 * 聊天消息选区提意见与跨窗讨论：
 * - `<messageselection>` 块附在用户消息里，模型读完整选区原文与前后文，气泡只显示紧凑卡片。
 * - 同时支持在输入框里混放聊天文字建议、跨窗引用的「选择文本」以及内联 Office 预览选区建议。
 */
import type { ModernOfficeExtension, OfficePreviewSource } from "@/utils/officeFile";
import { officeSourceKey } from "@/utils/officeFile";
import {
    buildOfficeSelectionTag,
    describeSelectionLocation,
    selectionExcerpt,
    type OfficeSelection,
} from "@/utils/officeSelection";

export const CHAT_SELECTION_TAG = "messageselection";
export const MAX_CHAT_SELECTION_TEXT = 4000;
export const MAX_CHAT_SELECTION_CONTEXT = 120;

export interface ChatTextSelection {
    /** 当前会话内的原消息 ID（同会话可点击卡片跳回原消息；跨窗讨论时省略）。 */
    messageId?: number;
    /** 管家群聊内的群消息序号（同群可点击卡片跳回原消息；跨窗讨论时省略）。 */
    groupSeq?: number;
    /** 选区来源角色。 */
    role: "user" | "assistant";
    /** 来源展示名，例如「我的消息」「AI 的回复」或具体助手名。 */
    speaker: string;
    /** 选中的原文。 */
    selectedText: string;
    /** 选中文字前文片段，用于模型精确定位。 */
    contextBefore?: string;
    /** 选中文字后文片段，用于模型精确定位。 */
    contextAfter?: string;
}

export interface ChatSuggestionItem {
    id: number;
    kind: "chat_suggestion";
    selection: ChatTextSelection;
    comment: string;
}

export interface ChatQuoteItem {
    id: number;
    kind: "chat_quote";
    selection: ChatTextSelection;
    comment?: string;
}

export interface InlineOfficeSuggestionItem {
    id: number;
    kind: "office_suggestion";
    source: OfficePreviewSource;
    fileName: string;
    format: ModernOfficeExtension;
    sha256: string;
    selection: OfficeSelection;
    comment: string;
}

export type ComposerSelectionItem =
    | ChatSuggestionItem
    | ChatQuoteItem
    | InlineOfficeSuggestionItem;

export interface RegisteredOfficeSelectionRef {
    refId: string;
    fileName: string;
    format: ModernOfficeExtension;
}

function flat(text: string): string {
    return text.replace(/\s+/g, " ").trim();
}

export function chatSelectionExcerpt(selection: Pick<ChatTextSelection, "selectedText">, max = 80): string {
    const f = flat(selection.selectedText);
    return f.length > max ? `${f.slice(0, max)}…` : f;
}

export function describeChatSelectionSource(selection: Pick<ChatTextSelection, "role" | "speaker">): string {
    const speaker = selection.speaker.trim();
    if (speaker) return speaker;
    return selection.role === "user" ? "我的消息" : "AI 的回复";
}

export function clipChatSelectionText(text: string, max = MAX_CHAT_SELECTION_TEXT): string {
    if (text.length <= max) return text;
    return `${text.slice(0, max)}…`;
}

function escapeAttr(value: string): string {
    return value
        .replace(/&/g, "&amp;")
        .replace(/"/g, "&quot;")
        .replace(/</g, "&lt;")
        .replace(/>/g, "&gt;");
}

function unescapeAttr(value: string): string {
    return value
        .replace(/&lt;/g, "<")
        .replace(/&gt;/g, ">")
        .replace(/&quot;/g, '"')
        .replace(/&amp;/g, "&");
}

function safeBody(text: string): string {
    return text.replace(/<\/?messageselection/gi, (m) => m.replace("<", "＜"));
}

export function buildChatSelectionTag(selection: ChatTextSelection): string {
    const speaker = describeChatSelectionSource(selection);
    const excerpt = chatSelectionExcerpt(selection, 100);
    const attrs = [
        `role="${selection.role}"`,
        `speaker="${escapeAttr(speaker)}"`,
        ...(selection.messageId != null && selection.messageId > 0 ? [`messageid="${selection.messageId}"`] : []),
        ...(selection.groupSeq != null && selection.groupSeq > 0 ? [`groupseq="${selection.groupSeq}"`] : []),
        `excerpt="${escapeAttr(excerpt)}"`,
    ].join(" ");

    const bodyLines = [
        `来源：${speaker}`,
        "选中的文字：",
        clipChatSelectionText(selection.selectedText),
    ];
    if (selection.contextBefore?.trim()) {
        bodyLines.push("", `选区前文：${selection.contextBefore.trim()}`);
    }
    if (selection.contextAfter?.trim()) {
        bodyLines.push(`选区后文：${selection.contextAfter.trim()}`);
    }

    return `<${CHAT_SELECTION_TAG} ${attrs}>\n${safeBody(bodyLines.join("\n"))}\n</${CHAT_SELECTION_TAG}>`;
}

export interface ChatSelectionTagAttrs {
    role: string;
    speaker: string;
    messageid: string;
    groupseq: string;
    excerpt: string;
}

export function parseChatSelectionAttrs(raw: string): ChatSelectionTagAttrs {
    const get = (name: string) => {
        const m = new RegExp(`\\b${name}="([^"]*)"`).exec(raw);
        return m ? unescapeAttr(m[1]) : "";
    };
    return {
        role: get("role"),
        speaker: get("speaker"),
        messageid: get("messageid"),
        groupseq: get("groupseq"),
        excerpt: get("excerpt"),
    };
}

/** 选区预览文字（用于浮窗预览、徽章悬停提示）。 */
export function composerSelectionPreviewText(item: ComposerSelectionItem): string {
    if (item.kind === "office_suggestion") {
        switch (item.selection.format) {
            case "docx":
                return item.selection.selectedText;
            case "xlsx": {
                const text = item.selection.cells.map((row) => row.join("\t")).join("\n");
                return (text.trim() ? text : "（选区内没有显示值）") + (item.selection.truncated ? "\n…" : "");
            }
            case "pptx":
                return item.selection.selectedText || item.selection.shapeText || "（这张幻灯片没有文字）";
        }
    }
    return item.selection.selectedText;
}

export function composerSelectionChipLabel(item: ComposerSelectionItem): string {
    if (item.kind === "chat_quote") {
        const excerpt = chatSelectionExcerpt(item.selection, 16);
        return excerpt ? `选择文本 · ${excerpt}` : "选择文本";
    }
    if (item.kind === "office_suggestion") {
        return `建议 ${item.id} · ${item.fileName}`;
    }
    return `建议 ${item.id}`;
}

export function composerSelectionTitle(item: ComposerSelectionItem): string {
    if (item.kind === "office_suggestion") {
        const loc = describeSelectionLocation(item.selection);
        const excerpt = selectionExcerpt(item.selection, 48);
        return `${item.fileName}（${loc}）${excerpt ? `「${excerpt}」` : ""}\n意见：${item.comment}`;
    }
    const source = describeChatSelectionSource(item.selection);
    const excerpt = chatSelectionExcerpt(item.selection, 60);
    const comment = item.comment?.trim();
    return comment
        ? `${source}「${excerpt}」\n意见：${comment}`
        : `${source}「${excerpt}」`;
}

/**
 * 将主输入框正文与所有已添加的选区/建议组装为一条发送给 AI 的消息。
 * - 聊天文字建议与引用文本使用 `<messageselection>` 块。
 * - 内联 Office 选区建议复用 `<officeselection>` 块，按文件共享 `refId`。
 */
export function buildComposerSelectionPrompt(
    generalText: string,
    items: readonly ComposerSelectionItem[],
    resolvedOfficeRefs: ReadonlyMap<string, RegisteredOfficeSelectionRef> = new Map(),
): string {
    const blocks: string[] = [];
    const trimmedGeneral = generalText.trim();
    if (trimmedGeneral) {
        blocks.push(trimmedGeneral);
    }

    const officeMentionedFiles = new Set<string>();
    const hasSuggestions = items.some((item) => item.kind !== "chat_quote");

    for (const item of items) {
        if (item.kind === "chat_quote") {
            const note = item.comment?.trim();
            if (note) {
                blocks.push(`引用说明：${note}`, buildChatSelectionTag(item.selection));
            } else {
                blocks.push(buildChatSelectionTag(item.selection));
            }
            continue;
        }
        if (item.kind === "chat_suggestion") {
            blocks.push(`建议 ${item.id}：${item.comment.trim()}`, buildChatSelectionTag(item.selection));
            continue;
        }
        const key = officeSourceKey(item.source);
        const ref = resolvedOfficeRefs.get(key);
        if (!ref) {
            throw new Error(`未登记 Office 文件「${item.fileName}」的选区引用`);
        }
        const tag = buildOfficeSelectionTag({
            refId: ref.refId,
            fileName: ref.fileName,
            format: ref.format,
            selection: item.selection,
        });
        const firstForFile = !officeMentionedFiles.has(key);
        officeMentionedFiles.add(key);
        const prefix = firstForFile && items.filter((i) => i.kind === "office_suggestion" && officeSourceKey(i.source) === key).length > 1
            ? `建议 ${item.id}（请合并对「${ref.fileName}」的修改为一次 office_edit，ref="${ref.refId}"）：${item.comment.trim()}`
            : `建议 ${item.id}：${item.comment.trim()}`;
        blocks.push(prefix, tag);
    }

    if (hasSuggestions && !trimmedGeneral && items.some((i) => i.kind === "chat_suggestion")) {
        blocks.push("请结合以上标注的各处具体修改意见，给出精准的调整或修改结果。");
    }

    return blocks.join("\n\n");
}
