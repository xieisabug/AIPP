import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { clearAllMockHandlers, invoke, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { LocalReviewDefault, useChatReviewMode } from "./ChatReviewMode";

function Composer({ id = 11 }: { id?: number }) {
    const review = useChatReviewMode(7, id);
    return <>{review.control}<output>{review.initial}</output></>;
}

describe("ordinary chat review", () => {
    let state = { mode: "auto_model", persistent: false, butler: false };
    beforeEach(() => {
        vi.clearAllMocks();
        clearAllMockHandlers();
        state = { mode: "auto_model", persistent: false, butler: false };
        mockInvokeHandler("chat_review_state", () => ({ ...state }));
        mockInvokeHandler("set_chat_review_mode", (args: any) => {
            state.mode = args.mode;
            state.persistent = args.persistent && args.mode === "always";
        });
    });
    it("should require confirmation only for danger and never decide a pending call on switch", async () => {
        const user = userEvent.setup();
        render(<Composer />);
        const pill = await screen.findByRole("button", { name: /模型自动审核/ });
        await user.click(pill);
        expect(screen.getAllByRole("menuitemradio")).toHaveLength(3);
        expect(screen.queryByRole("dialog")).toBeNull();
        await user.click(screen.getByRole("menuitemradio", { name: /一直允许/ }));
        await user.click(screen.getByText("取消"));
        expect(invoke).not.toHaveBeenCalledWith("set_chat_review_mode", expect.anything());
        await user.click(pill);
        await user.click(screen.getByRole("menuitemradio", { name: /一直允许/ }));
        await user.click(screen.getByText("为本会话开启"));
        await waitFor(() => expect(pill).toHaveAttribute("data-risk", "high"));
        expect(invoke).toHaveBeenCalledWith("set_chat_review_mode", { assistantId: 7, conversationId: 11, mode: "always", persistent: false });
        await user.click(pill);
        await user.click(screen.getByRole("menuitemradio", { name: /人工审核/ }));
        await waitFor(() => expect(pill).toHaveTextContent("人工审核"));
        expect(screen.queryByRole("dialog")).toBeNull();
        expect(invoke).not.toHaveBeenCalledWith("execute_mcp_tool_call", expect.anything());
    });
    it("should persist danger only after the default option and confirmation are both selected", async () => {
        const user = userEvent.setup();
        render(<Composer />);
        await user.click(await screen.findByRole("button", { name: /模型自动审核/ }));
        await user.click(screen.getByRole("menuitemradio", { name: /一直允许/ }));
        await user.click(screen.getByRole("checkbox"));
        expect(invoke).not.toHaveBeenCalledWith("set_chat_review_mode", expect.anything());
        await user.click(screen.getByText("开启并设为默认"));
        expect(invoke).toHaveBeenCalledWith("set_chat_review_mode", {
            assistantId: 7, conversationId: 11, mode: "always", persistent: true,
        });
        expect(await screen.findByText(/· 助手默认/)).toBeVisible();
    });
    it("should isolate an unsent session choice from other chats", async () => {
        const user = userEvent.setup();
        const view = render(<Composer id={0} />);
        await user.click(await screen.findByRole("button", { name: /模型自动审核/ }));
        await user.click(screen.getByRole("menuitemradio", { name: /一直允许/ }));
        await user.click(screen.getByText("为本会话开启"));
        expect(screen.getByRole("status")).toHaveTextContent("always");
        expect(invoke).not.toHaveBeenCalledWith("set_chat_review_mode", expect.anything());
        view.rerender(<Composer id={22} />);
        expect(await screen.findByRole("button", { name: /模型自动审核/ })).toBeEnabled();
        expect(screen.getByRole("status")).toBeEmptyDOMElement();
    });
    it("should confirm the local default separately and preserve the regular option on cancellation", async () => {
        const user = userEvent.setup();
        const change = vi.fn();
        render(<LocalReviewDefault assistantId={7} value="auto_model" onChange={change}>审核模型提示</LocalReviewDefault>);
        const select = await screen.findByRole("combobox", { name: "审核方式" });
        await screen.findByText("审核模型提示");
        await user.click(select);
        expect(screen.getAllByRole("option")).toHaveLength(3);
        await user.click(screen.getByRole("option", { name: /一直允许/ }));
        await user.click(screen.getByText("取消"));
        expect(select).toHaveTextContent("模型自动审核");
        expect(invoke).not.toHaveBeenCalledWith("set_chat_review_mode", expect.anything());
        await user.click(select);
        await user.click(screen.getByRole("option", { name: /一直允许/ }));
        await user.click(screen.getByText("开启并设为默认"));
        await waitFor(() => expect(select).toHaveTextContent("一直允许"));
        expect(invoke).toHaveBeenCalledWith("set_chat_review_mode", { assistantId: 7, conversationId: 0, mode: "always", persistent: true });
        expect(change).not.toHaveBeenCalled();
        expect(screen.queryByText("审核模型提示")).toBeNull();
        await user.click(select);
        await user.click(screen.getByRole("option", { name: "人工审核" }));
        expect(invoke).toHaveBeenCalledWith("set_chat_review_mode", {assistantId: 7, conversationId: 0, mode: "off", persistent: true});
        expect(change).toHaveBeenCalledExactlyOnceWith("off");
    });
    it("should show the saved grant after a read retry and keep it if revoking fails", async () => {
        const user = userEvent.setup();
        const change = vi.fn();
        mockInvokeHandler("chat_review_state", () => { throw Error("read failed"); });
        render(<LocalReviewDefault assistantId={7} value="off" onChange={change} />);
        const retry = await screen.findByRole("button", { name: "重新读取" });
        const select = screen.getByRole("combobox");
        expect(select).toBeDisabled();
        mockInvokeHandler("chat_review_state", () => ({ mode: "always", persistent: true, butler: false }));
        await user.click(retry);
        await waitFor(() => expect(select).toHaveTextContent("一直允许"));
        mockInvokeHandler("set_chat_review_mode", () => { throw Error("write failed"); });
        await user.click(select);
        await user.click(screen.getByRole("option", { name: "模型自动审核" }));
        expect(select).toHaveTextContent("一直允许");
        expect(change).not.toHaveBeenCalled();
    });
    it("should keep Butler overrides conversation-only", async () => {
        state.butler = true;
        const user = userEvent.setup();
        render(<Composer />);
        await user.click(await screen.findByRole("button", {name: /模型自动审核/}));
        await user.click(screen.getByRole("menuitemradio", {name: /一直允许/}));
        expect(screen.getByText("为本会话开启")).toBeVisible();
        expect(screen.queryByRole("checkbox")).toBeNull();
    });
});
