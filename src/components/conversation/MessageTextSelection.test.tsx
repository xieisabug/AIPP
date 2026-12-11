import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import RawTextRenderer from "@/components/RawTextRenderer";
import { buildChatSelectionTag } from "@/utils/chatSelection";
import { ChatSelectionJumpContext } from "./MessageTextSelection";

describe("MessageTextSelection", () => {
    it("should render a compact selection card in RawTextRenderer without exposing raw XML or full context", () => {
        const onJump = vi.fn();
        const content = `建议 1：精简表述\n\n${buildChatSelectionTag({
            messageId: 88,
            role: "assistant",
            speaker: "代码助手",
            selectedText: "第一段的核心结论",
            contextBefore: "只给模型看的前文",
        })}`;

        render(
            <ChatSelectionJumpContext.Provider value={onJump}>
                <RawTextRenderer content={content} />
            </ChatSelectionJumpContext.Provider>,
        );

        expect(screen.queryByText(/<messageselection/i)).not.toBeInTheDocument();
        expect(screen.queryByText(/只给模型看的前文/)).not.toBeInTheDocument();

        const card = screen.getByTestId("message-text-selection");
        expect(card).toHaveTextContent("代码助手");
        expect(card).toHaveTextContent("第一段的核心结论");

        fireEvent.click(card);
        expect(onJump).toHaveBeenCalledWith({ messageId: 88, groupSeq: undefined });
    });

    it("should render non-clickable card when selection is detached across conversations", () => {
        const onJump = vi.fn();
        const content = buildChatSelectionTag({
            role: "user",
            speaker: "我的消息",
            selectedText: "新窗口讨论引用的内容",
        });

        render(
            <ChatSelectionJumpContext.Provider value={onJump}>
                <RawTextRenderer content={content} />
            </ChatSelectionJumpContext.Provider>,
        );

        const card = screen.getByTestId("message-text-selection");
        expect(card).not.toHaveAttribute("role", "button");
        fireEvent.click(card);
        expect(onJump).not.toHaveBeenCalled();
    });
});
