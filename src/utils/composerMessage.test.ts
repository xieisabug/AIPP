import { describe, expect, it } from "vitest";
import { AttachmentType } from "@/data/Conversation";
import { dropSavedComposerRows, newComposerMessage } from "./composerMessage";

describe("newComposerMessage attachments", () => {
    it("should leave attachment_list empty when nothing is attached", () => {
        expect(newComposerMessage(3, "hi").attachment_list).toBeUndefined();
        expect(newComposerMessage(3, "hi", []).attachment_list).toBeUndefined();
    });

    it("should skip an image without stored content instead of using its path as the image source", () => {
        const row = newComposerMessage(3, "看图", [
            { id: 1, name: "a.png", path: "C:/files/a.png", type: AttachmentType.Image },
            { id: 2, name: "notes.md", path: "C:/files/notes.md", type: AttachmentType.Text },
        ]);
        expect(row.attachment_list).toEqual([
            { id: 2, attachment_type: "Text", attachment_url: "C:/files/notes.md", attachment_content: undefined },
        ]);
    });

    it("should allocate optimistic IDs outside butlerTimeline synthetic ranges", () => {
        const row = newComposerMessage(3, "hi");
        expect(row.id).toBeLessThanOrEqual(-7_000_000_000_000);
    });
});

describe("dropSavedComposerRows", () => {
    it("should drop a saved send outside the open conversation so reopening it does not replay the send motion", () => {
        const left = newComposerMessage(3, "早就送达");
        const open = newComposerMessage(5, "等保存的行替换");
        const inFlight = newComposerMessage(3, "还在发送");
        const saved = new Set([left.clientRequestId!, open.clientRequestId!]);
        expect(dropSavedComposerRows([left, open, inFlight], saved, 5)).toEqual([open, inFlight]);
    });

    it("should keep the same array when nothing is dropped", () => {
        const rows = [newComposerMessage(3, "hi")];
        expect(dropSavedComposerRows(rows, new Set(), 5)).toBe(rows);
    });
});
