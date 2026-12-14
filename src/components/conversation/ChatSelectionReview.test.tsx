import React, { useRef } from "react";
import { describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { ConversationDraftContext, createConversationDraftStore } from "@/hooks/useConversationDraft";
import { useChatSelectionReview, type ActiveTextSelection } from "./ChatSelectionReview";
import { ChatSelectionComposerContext } from "./chatSelectionContext";
import OfficeInlineReviewPane from "@/components/office/OfficeInlineReviewPane";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));

const inlinePaneControl: { props: Record<string, any> | null } = { props: null };
vi.mock("@/components/office/OfficePreviewPane", () => {
    const Pane = (props: Record<string, any>) => {
        inlinePaneControl.props = props;
        React.useEffect(() => {
            props.onViewerProtocol?.(2);
            props.onFileLoaded?.({ fileName: "季度报告.docx", format: "docx", sha256: "sha-inline", sizeBytes: 20 });
        }, []);
        return <div data-testid="fake-inline-office-pane" data-require-edit={String(props.requireEdit)} />;
    };
    return { default: Pane, OfficeFormatIcon: () => null };
});

function SelectionHarness({
    onDiscussInChat,
    withInlineOffice = false,
}: {
    onDiscussInChat: (active: ActiveTextSelection) => void;
    withInlineOffice?: boolean;
}) {
    const containerRef = useRef<HTMLDivElement>(null);
    const review = useChatSelectionReview({
        enabled: true,
        conversationKey: "conv-1",
        composerLabel: "当前对话",
        containerRef,
        resolveMeta: (el) => ({
            messageId: Number(el.dataset.messageId),
            role: el.dataset.messageType === "user" ? "user" : "assistant",
            speaker: el.dataset.messageType === "user" ? "我的消息" : "开发助手",
            assistantId: 12,
        }),
        onDiscussInChat,
    });

    return (
        <ChatSelectionComposerContext.Provider value={review.composerApi}>
            <div ref={containerRef}>
                <div data-message-item data-message-id="10" data-message-type="response">
                    <p data-testid="ai-text">这是一段 AI 回复，其中包含需要精简的表述。</p>
                </div>
                {withInlineOffice && (
                    <OfficeInlineReviewPane
                        title="季度报告.docx"
                        extension="docx"
                        source={{ attachmentId: 5 }}
                    />
                )}
            </div>
            <div>{review.selectionBar}</div>
            {review.overlays}
        </ChatSelectionComposerContext.Provider>
    );
}

function selectTextInNode(node: Node, start: number, end: number) {
    const range = document.createRange();
    range.setStart(node, start);
    range.setEnd(node, end);
    const sel = window.getSelection();
    sel?.removeAllRanges();
    sel?.addRange(range);
}

describe("ChatSelectionReview & OfficeInlineReviewPane", () => {
    it("centers the toolbar above mouseup and moves it below near the top edge", async () => {
        render(
            <ConversationDraftContext.Provider value={createConversationDraftStore()}>
                <SelectionHarness onDiscussInChat={vi.fn()} />
            </ConversationDraftContext.Provider>,
        );
        const text = screen.getByTestId("ai-text");
        selectTextInNode(text.firstChild!, 0, 10);
        const range = window.getSelection()!.getRangeAt(0);
        range.getClientRects = vi.fn().mockReturnValue([new DOMRect(40, 300, 100, 20)]);
        const selectAt = async (clientX: number, clientY: number) => {
            fireEvent.mouseUp(text, { clientX, clientY });
            await act(async () => { await new Promise(requestAnimationFrame); });
        };
        await selectAt(300, 134);
        const toolbar = screen.getByRole("toolbar");
        Object.defineProperties(toolbar, { offsetWidth: { value: 220 }, offsetHeight: { value: 38 } });
        fireEvent(window, new Event("resize"));
        expect(toolbar).toHaveStyle({ left: "190px", top: "86px" });
        await selectAt(window.innerWidth - 2, 14);
        expect(toolbar).toHaveStyle({ left: `${window.innerWidth - 232}px`, top: "24px" });
        fireEvent.keyUp(text, { key: "Shift" });
        await act(async () => { await new Promise(requestAnimationFrame); });
        expect(toolbar).toHaveStyle({ left: "12px", top: "252px" });
    });

    it("should show floating buttons on text selection, add/edit/remove suggestions, and trigger discuss in chat", async () => {
        const drafts = createConversationDraftStore();
        const onDiscuss = vi.fn();

        render(
            <ConversationDraftContext.Provider value={drafts}>
                <SelectionHarness onDiscussInChat={onDiscuss} />
            </ConversationDraftContext.Provider>,
        );

        const textNode = screen.getByTestId("ai-text").firstChild!;
        selectTextInNode(textNode, 0, 10);
        fireEvent.mouseUp(screen.getByTestId("ai-text"), { clientX: 200, clientY: 160 });

        // 等待 rAF 采样选区
        await act(async () => {
            await new Promise((r) => requestAnimationFrame(r));
        });

        // 浮出操作条，但不直接弹意见输入框（保证 Ctrl+C 复制不受打扰）
        expect(screen.getByTestId("chat-selection-toolbar")).toBeInTheDocument();
        expect(screen.queryByTestId("chat-selection-popover")).not.toBeInTheDocument();

        // 点击「提意见」后弹出意见输入框
        fireEvent.click(screen.getByTestId("chat-selection-suggest-btn"));
        expect(screen.getByTestId("chat-selection-popover")).toBeInTheDocument();
        fireEvent.change(screen.getByLabelText("修改意见"), { target: { value: "改得更直接一点" } });
        fireEvent.click(screen.getByRole("button", { name: "确定" }));

        // 徽章进入输入框区域，可点击重新编辑，也可删除
        const chip = screen.getByTestId("composer-selection-chip-1");
        expect(chip).toHaveTextContent("建议 1");
        expect(drafts.getSelections("conv-1")).toHaveLength(1);

        fireEvent.click(screen.getByRole("button", { name: "建议 1" }));
        expect(screen.getByLabelText("修改意见")).toHaveValue("改得更直接一点");
        fireEvent.change(screen.getByLabelText("修改意见"), { target: { value: "改成两句话" } });
        fireEvent.click(screen.getByRole("button", { name: "确定" }));
        expect(drafts.getSelections("conv-1")[0]).toMatchObject({ comment: "改成两句话" });

        // 再次选区并点击「在 Chat 界面讨论」
        selectTextInNode(textNode, 11, 20);
        fireEvent.mouseUp(screen.getByTestId("ai-text"), { clientX: 240, clientY: 180 });
        await act(async () => {
            await new Promise((r) => requestAnimationFrame(r));
        });
        fireEvent.click(screen.getByTestId("chat-selection-discuss-btn"));
        expect(onDiscuss).toHaveBeenCalledTimes(1);
        expect(onDiscuss.mock.calls[0][0]).toMatchObject({
            assistantId: 12,
            selection: expect.objectContaining({
                role: "assistant",
                speaker: "开发助手",
            }),
        });
    });

    it("should allow adding Office selection suggestions directly to chat composer from inline preview", () => {
        const drafts = createConversationDraftStore();
        render(
            <ConversationDraftContext.Provider value={drafts}>
                <SelectionHarness onDiscussInChat={vi.fn()} withInlineOffice />
            </ConversationDraftContext.Provider>,
        );

        expect(screen.getByTestId("fake-inline-office-pane")).toHaveAttribute("data-require-edit", "true");

        // 选中内联 Office 文本，先出按钮不强弹输入框
        act(() => {
            inlinePaneControl.props!.onSelectionChange(
                { format: "docx", selectedText: "季度营收增长", paragraphText: "本季度营收增长显著。" },
                { x: 160, y: 120 },
            );
        });
        expect(screen.getByTestId("inline-office-suggest-btn")).toBeInTheDocument();
        expect(screen.queryByTestId("inline-office-suggestion-popover")).not.toBeInTheDocument();

        // 点按钮 -> 写意见 -> 确定 -> 徽章直接出现在聊天输入框
        fireEvent.click(screen.getByTestId("inline-office-suggest-btn"));
        fireEvent.change(screen.getByLabelText("调整意见"), { target: { value: "补充同比百分比" } });
        fireEvent.click(screen.getByRole("button", { name: "确定" }));

        expect(screen.getByTestId("composer-selection-chip-1")).toHaveTextContent("建议 1 · 季度报告.docx");
        expect(drafts.getSelections("conv-1")).toHaveLength(1);
        expect(drafts.getSelections("conv-1")[0]).toMatchObject({
            kind: "office_suggestion",
            fileName: "季度报告.docx",
            comment: "补充同比百分比",
        });
    });
});
