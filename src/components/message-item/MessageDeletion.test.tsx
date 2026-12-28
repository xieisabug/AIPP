import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { ConfirmHost } from "../common/ConfirmHost";
import MessageActionButtons from "./MessageActionButtons";
import { MessageDeletionProvider } from "./MessageDeletion";

const platform = vi.hoisted(() => ({ mobile: false }));
vi.mock("../../hooks/use-platform", () => ({ useIsMobilePlatform: () => platform.mobile }));
vi.mock("../token-statistics", () => ({ MessageTokenTooltip: () => null, MessageTokenStatsDialog: () => null }));
vi.mock("./MessageExportDialog", () => ({ default: () => null }));

function toolbar(type: string, options = {}) {
    const props = { conversationId: 12, kind: "normal", windowLabel: "chat_ui", assistantType: 0, busy: false, readOnly: false, ...options };
    return <><ConfirmHost /><MessageDeletionProvider {...props}>
        <MessageActionButtons messageId={21} messageType={type} isUserMessage={type === "user"} copyIconState="copy" onCopy={vi.fn()} />
    </MessageDeletionProvider></>;
}

describe("message deletion", () => {
    afterEach(() => {
        clearAllMockHandlers();
        platform.mobile = false;
        vi.unstubAllGlobals();
    });
    it("should only delete after confirmation and keep the request scoped to the chat", async () => {
        const remove = vi.fn();
        mockInvokeHandler("delete_chat_message", remove);
        render(toolbar("user"));
        fireEvent.click(screen.getByTitle("删除消息"));
        expect(await screen.findByText(/附件/)).toBeInTheDocument();
        fireEvent.click(screen.getByText("取消"));
        await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
        expect(remove).not.toHaveBeenCalled();
        fireEvent.click(screen.getByTitle("删除消息"));
        fireEvent.click(await screen.findByText("删除"));
        await waitFor(() => expect(remove).toHaveBeenCalledWith({ conversationId: 12, messageId: 21 }));
    });
    it("should keep deletion in the mobile overflow and describe the complete reply", async () => {
        platform.mobile = true;
        vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
        render(toolbar("response"));
        fireEvent.click(screen.getByTitle("更多操作"));
        fireEvent.click(await screen.findByText("删除消息"));
        expect(await screen.findByText(/思考.*工具调用/)).toBeInTheDocument();
        fireEvent.click(screen.getByText("取消"));
    });
    it("should discard a pending confirmation after switching conversations", async () => {
        const remove = vi.fn();
        mockInvokeHandler("delete_chat_message", remove);
        const view = render(toolbar("response"));
        fireEvent.click(screen.getByTitle("删除消息"));
        const confirm = await screen.findByRole("button", { name: "删除" });
        view.rerender(toolbar("response", { conversationId: 13 }));
        fireEvent.click(confirm);
        await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
        expect(remove).not.toHaveBeenCalled();
    });
    it.each([{ kind: "butler_contact" }, { kind: "normal_archive" }, { windowLabel: "ask" },
        { assistantType: 4 }, { assistantType: undefined }, { busy: true }, { readOnly: true }, { conversationId: 0 }])(
        "should hide deletion outside idle normal chats %j", options => {
            render(toolbar("response", options));
            expect(screen.queryByTitle("删除消息")).toBeNull();
        },
    );
    it.each(["system", "tool_result", "reasoning"])("should hide deletion for %s", type => {
        render(toolbar(type));
        expect(screen.queryByTitle("删除消息")).toBeNull();
    });
});
