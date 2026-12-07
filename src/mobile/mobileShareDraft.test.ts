import { describe, expect, it } from "vitest";
import { mergeSharedTextIntoDraft } from "./mobileShareDraft";

describe("mergeSharedTextIntoDraft", () => {
    it("should set incoming text when existing draft is empty", () => {
        expect(mergeSharedTextIntoDraft("", { text: "https://example.com" })).toBe(
            "https://example.com",
        );
    });

    it("should prepend subject when subject is not already contained in text", () => {
        expect(
            mergeSharedTextIntoDraft("", {
                subject: "文章标题",
                text: "https://example.com/post",
            }),
        ).toBe("文章标题\nhttps://example.com/post");
    });

    it("should append to existing unsent draft without overwriting it on repeated share", () => {
        const first = mergeSharedTextIntoDraft("我本来写到一半的草稿", {
            text: "https://a.example.com",
        });
        expect(first).toBe("我本来写到一半的草稿\n\nhttps://a.example.com");

        const second = mergeSharedTextIntoDraft(first, {
            text: "https://b.example.com",
        });
        expect(second).toBe(
            "我本来写到一半的草稿\n\nhttps://a.example.com\n\nhttps://b.example.com",
        );
    });

    it("should keep existing draft untouched when incoming share has no text", () => {
        expect(mergeSharedTextIntoDraft("保留原文", { text: "   ", subject: "" })).toBe(
            "保留原文",
        );
    });
});
