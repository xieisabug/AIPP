import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import RawTextRenderer from "@/components/RawTextRenderer";
import { buildChatSelectionTag, buildComposerSelectionPrompt } from "@/utils/chatSelection";
import { AntiLeakageProvider } from "@/contexts/AntiLeakageContext";
import type { Message } from "@/data/Conversation";
import MessageItem from "@/components/MessageItem";
import { ChatSelectionJumpContext } from "./MessageTextSelection";

function renderSent(content: string) {
    const jump = vi.fn();
    const message: Message = {
        id: 9, conversation_id: 1, message_type: "user", content, attachment_list: [],
        llm_model_id: null, created_time: new Date(), start_time: null, finish_time: null,
        token_count: 0, input_token_count: 0, output_token_count: 0, regenerate: null,
    };
    render(
        <AntiLeakageProvider enabled={false}>
            <ChatSelectionJumpContext.Provider value={jump}>
                <MessageItem message={message} />
            </ChatSelectionJumpContext.Provider>
        </AntiLeakageProvider>,
    );
    return jump;
}

const selection = {
    speaker: "写作助手",
    role: "assistant" as const,
    selectedText: "第一段的核心结论",
    contextBefore: "只给模型看的前文",
    contextAfter: "只给模型看的后文",
};

describe("MessageTextSelection", () => {
    it("keeps the suggestion number and shows the full selection and comment only in read-only details", async () => {
        const user = userEvent.setup();
        const selectedText = "一段文字".repeat(40) + "最后一句";
        const jump = renderSent(buildComposerSelectionPrompt("帮我改一下", [{
            id: 3, kind: "chat_suggestion", selection: { ...selection, selectedText, groupSeq: 12 }, comment: "这个我觉得最好",
        }]));

        expect(screen.getByText("帮我改一下")).toBeVisible();
        const chip = screen.getByRole("button", { name: "建议 3" });
        expect(screen.queryByText(/这个我觉得最好|最后一句|写作助手|<messageselection/)).toBeNull();
        expect(screen.queryByRole("button", { name: /删除/ })).toBeNull();

        await user.click(chip);
        const details = within(screen.getByRole("dialog"));
        expect(details.getByText("写作助手")).toBeVisible();
        expect(details.getByText(selectedText)).toBeVisible();
        expect(details.getByText("这个我觉得最好")).toBeVisible();
        expect(screen.queryByText(/只给模型看的/)).toBeNull();
        expect(screen.queryByRole("textbox")).toBeNull();
        expect(jump).not.toHaveBeenCalled();
        await user.click(details.getByText("查看原消息"));
        expect(jump).toHaveBeenCalledWith({ groupSeq: 12, messageId: undefined });
        expect(screen.queryByRole("dialog")).toBeNull();
    });

    it("previews on hover, pins on click and dismisses with Escape", async () => {
        const user = userEvent.setup();
        const jump = renderSent(buildComposerSelectionPrompt("", [{
            id: 1, kind: "chat_quote", selection, comment: "看看这里",
        }]));
        const chip = screen.getByRole("button", { name: "选择文本 · 第一段的核心结论" });
        await user.hover(chip);
        expect(await screen.findByText("看看这里")).toBeVisible();
        expect(screen.queryByText("查看原消息")).toBeNull();
        await user.click(chip);
        await user.unhover(chip);
        expect(screen.getByRole("dialog")).toBeVisible();
        await user.keyboard("{Escape}");
        expect(screen.queryByRole("dialog")).toBeNull();
        expect(jump).not.toHaveBeenCalled();
    });

    it("keeps the original private chat target for a standalone tag without rendering its context", () => {
        const jump = vi.fn();
        render(
            <ChatSelectionJumpContext.Provider value={jump}>
                <RawTextRenderer content={buildChatSelectionTag({ ...selection, messageId: 88 })} />
            </ChatSelectionJumpContext.Provider>,
        );
        fireEvent.click(screen.getByTestId("message-text-selection"));
        expect(screen.queryByText(/只给模型看的|<messageselection/)).toBeNull();
        fireEvent.click(screen.getByText("查看原消息"));
        expect(jump).toHaveBeenCalledWith({ messageId: 88, groupSeq: undefined });
    });
});
