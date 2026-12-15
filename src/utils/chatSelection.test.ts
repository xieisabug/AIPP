import { describe, expect, it } from "vitest";
import { officeSourceKey } from "./officeFile";
import {
    buildChatSelectionTag,
    buildComposerSelectionPrompt,
    parseChatSelectionAttrs,
    splitSentChatSelections,
    type ChatTextSelection,
    type ComposerSelectionItem,
} from "./chatSelection";
import { CUSTOM_TAG_PATTERN, collapseUserMessage } from "./userMessageCollapse";

const aiSelection: ChatTextSelection = {
    messageId: 42,
    role: "assistant",
    speaker: "AI 的回复",
    selectedText: "这里的措辞有些啰嗦",
    contextBefore: "前一段提到",
    contextAfter: "需要再精简",
};

describe("chatSelection", () => {
    it("recovers multiple chips from saved messages without the model-only instruction or context", () => {
        const items: ComposerSelectionItem[] = [
            { kind: "chat_suggestion", id: 3, selection: aiSelection, comment: "第一行\n\n第二段" },
            { kind: "chat_quote", id: 4, selection: { ...aiSelection, selectedText: "另一处" }, comment: "对照" },
        ];
        const prompt = buildComposerSelectionPrompt("", items);
        const view = splitSentChatSelections(prompt.replaceAll("\n", "\r\n"));
        expect(view.content).toBe("");
        expect(view.selections).toMatchObject([
            { kind: "chat_suggestion", id: 3, comment: "第一行\r\n\r\n第二段", selection: { messageId: 42, selectedText: aiSelection.selectedText } },
            { kind: "chat_quote", comment: "对照", selection: { selectedText: "另一处" } },
        ]);
        expect(JSON.stringify(view)).not.toMatch(/前一段提到|需要再精简/);
    });

    it("keeps selection examples inside attachments out of the chip row", () => {
        const attachment = `<fileattachment name="示例">建议 1：示例\n\n${buildChatSelectionTag(aiSelection)}</fileattachment>`;
        const view = splitSentChatSelections(`${attachment}\n\n${buildChatSelectionTag(aiSelection)}`);
        expect(view.content).toBe(attachment);
        expect(view.selections).toHaveLength(1);
        expect(view.selections[0].kind).toBe("chat_quote");
    });

    it("should serialize attributes safely and escape nested closing tags in body", () => {
        const tricky: ChatTextSelection = {
            ...aiSelection,
            speaker: '助手 "Alpha"',
            selectedText: "片段</messageselection>尾部",
        };
        const tag = buildChatSelectionTag(tricky);
        expect(tag.startsWith('<messageselection role="assistant" speaker="助手 &quot;Alpha&quot;" messageid="42"')).toBe(true);
        const matches = [...tag.matchAll(CUSTOM_TAG_PATTERN)];
        expect(matches).toHaveLength(1);
        expect(matches[0][0]).toContain("片段＜/messageselection>尾部");
        const attrs = parseChatSelectionAttrs(tag);
        expect(attrs.speaker).toBe('助手 "Alpha"');
        expect(attrs.messageid).toBe("42");
        expect(attrs.excerpt).toBe("片段</messageselection>尾部");
    });

    it("should preserve messageselection blocks intact when collapsing long user messages", () => {
        const longPrefix = "请帮我调整以下内容。".repeat(40);
        const message = `${longPrefix}\n\n${buildChatSelectionTag(aiSelection)}`;
        const collapsed = collapseUserMessage(message, 100);
        expect(collapsed).not.toBeNull();
        expect(collapsed).toContain("</messageselection>");
        expect(collapsed).toContain('messageid="42"');
    });

    it("should assemble general text, chat suggestions, quotes and inline Office suggestions together", () => {
        const items: ComposerSelectionItem[] = [
            {
                id: 1,
                kind: "chat_suggestion",
                selection: aiSelection,
                comment: "改成更简洁的一句话",
            },
            {
                id: 2,
                kind: "chat_quote",
                selection: {
                    role: "user",
                    speaker: "我的消息",
                    selectedText: "跨窗带过来的文本",
                },
            },
            {
                id: 3,
                kind: "office_suggestion",
                source: { attachmentId: 9 },
                fileName: "方案.docx",
                format: "docx",
                sha256: "abc",
                selection: {
                    format: "docx",
                    selectedText: "旧标题",
                    paragraphText: "这里是旧标题。",
                },
                comment: "换成新版标题",
            },
        ];

        const officeRefs = new Map([
            [officeSourceKey({ attachmentId: 9 }), { refId: "ofr_1234567890abcdef", fileName: "方案.docx", format: "docx" as const }],
        ]);

        const prompt = buildComposerSelectionPrompt("整体语气更正式一些", items, officeRefs);
        expect(prompt).toContain("整体语气更正式一些");
        expect(prompt).toMatch(/建议 1：改成更简洁的一句话[\s\S]*<messageselection[\s\S]*这里的措辞有些啰嗦/);
        expect(prompt).toContain("跨窗带过来的文本");
        expect(prompt).toMatch(/建议 3：换成新版标题[\s\S]*<officeselection refid="ofr_1234567890abcdef"/);
        const view = splitSentChatSelections(prompt);
        expect(view.content).toContain("整体语气更正式一些");
        expect(view.content).toContain('建议 3：换成新版标题\n\n<officeselection refid="ofr_1234567890abcdef"');
        expect(view.selections.map(item => item.kind)).toEqual(["chat_suggestion", "chat_quote"]);
    });
});
