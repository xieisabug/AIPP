import { expect, it } from "vitest";
import { AttachmentType } from "@/data/Conversation";
import { createConversationDraftStore } from "@/hooks/useConversationDraft";
import { receiveAskDraft, type AskHandoff } from "./askHandoff";

const payload: AskHandoff = {
    key: "first", conversationId: "83", assistantId: 1,
    text: "请检查附件", files: [{ id: 37, name: "附件.txt", path: "附件.txt", type: AttachmentType.Text }],
    selections: [],
};

it("should transfer the draft only to the intended conversation", () => {
    const drafts = createConversationDraftStore();
    drafts.set("", "其他草稿");
    expect(receiveAskDraft(drafts, payload)).toBe(true);
    expect(drafts.get("83")).toBe(payload.text);
    expect(drafts.files("83").attachments.get()).toEqual(payload.files);
    expect(drafts.get("")).toBe("其他草稿");
    expect(drafts.files("").attachments.get()).toBeNull();
});

it("should keep an existing draft intact when the Ask window has unsent content", () => {
    const drafts = createConversationDraftStore();
    drafts.set("83", "尚未发出");
    expect(receiveAskDraft(drafts, payload)).toBe(false);
    expect(drafts.get("83")).toBe("尚未发出");
    expect(drafts.files("83").attachments.get()).toBeNull();
    expect(receiveAskDraft(drafts, { ...payload, text: "", files: [] })).toBe(true);
    expect(drafts.get("83")).toBe("尚未发出");
});
