import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import ConversationList from "./ConversationList";
import { AntiLeakageProvider } from "@/contexts/AntiLeakageContext";
import { ConversationDraftContext, createConversationDraftStore } from "@/hooks/useConversationDraft";
import { clearAllMockHandlers, invoke, mockInvokeHandler } from "@/__tests__/mocks/tauri";

const listStatus = vi.hoisted(() => ({ of: (_id: number): string => "idle" }));
vi.mock("@/hooks/useConversationListStatus", () => ({
    useConversationListStatus: () => ({ getItemStatus: (id: number) => listStatus.of(id) }),
}));
vi.mock("./ConversationTitleEditDialog", () => ({ default: () => null }));
vi.mock("./ConfirmDialog", () => ({ default: () => null }));

const row = (id: number, name = `Chat ${id}`) => ({ id, name, assistant_name: "Assistant" });
const show = (conversationId = "1") => {
    const onSelectConversation = vi.fn();
    const rendered = render(<AntiLeakageProvider enabled={false}>
        <ConversationList conversationId={conversationId} onSelectConversation={onSelectConversation} />
    </AntiLeakageProvider>);
    return { ...rendered, onSelectConversation };
};
const sync = () => act(async () => { await emit("conversation_data_changed"); });

beforeEach(() => {
    clearAllMockHandlers(); vi.clearAllMocks(); mockInvokeHandler("get_all_feature_config", () => []);
    listStatus.of = () => "idle";
});

describe("ConversationList status markers", () => {
    it("should preview only the matching draft and conceal it when privacy mode is enabled", async () => {
        const drafts = createConversationDraftStore();
        mockInvokeHandler("list_conversations", () => [row(1), row(2)]);
        const list = (masked: boolean) => <AntiLeakageProvider enabled={masked}>
            <ConversationDraftContext.Provider value={drafts}>
                <ConversationList conversationId="1" onSelectConversation={vi.fn()} />
            </ConversationDraftContext.Provider>
        </AntiLeakageProvider>;
        const { rerender } = render(list(false));
        const target = (await screen.findByText("Chat 2")).closest("li")!;
        act(() => drafts.set("2", "还没写完"));
        expect(target).toHaveTextContent("未发送草稿：还没写完");
        expect(screen.getByText("Chat 1").closest("li")).toHaveTextContent("Assistant");
        rerender(list(true));
        expect(target).toHaveTextContent("未发送草稿：*****");
        expect(target).not.toHaveTextContent("还没写完");
        act(() => drafts.set("2", "  \n "));
        expect(target).not.toHaveTextContent("未发送草稿");
    });
    it("should show the approval dot instead of the unread marker when the conversation awaits approval", async () => {
        listStatus.of = (id) => (id === 2 ? "pending_approval" : "completed_unread");
        mockInvokeHandler("list_conversations", () => [row(1), row(2)]);
        show();
        const waiting = (await screen.findByText("Chat 2")).closest("li")!;
        const unread = screen.getByText("Chat 1").closest("li")!;
        expect(waiting.querySelector('[data-aipp-slot="chat-conversation-item-status-pending-approval"]')).not.toBeNull();
        expect(waiting.querySelector('[data-aipp-slot="chat-conversation-item-status-completed-unread"]')).toBeNull();
        expect(unread.querySelector('[data-aipp-slot="chat-conversation-item-status-pending-approval"]')).toBeNull();
        expect(screen.getAllByLabelText("待审批")).toHaveLength(1);
    });
});

describe("ConversationList remote invalidation", () => {
    it("should open the shared actions without selecting a conversation when right-clicked", async () => {
        mockInvokeHandler("list_conversations", () => [row(1)]);
        const { onSelectConversation } = show();
        fireEvent.contextMenu(await screen.findByText("Chat 1"));
        expect(await screen.findByRole("menuitem", { name: "修改标题" })).toBeInTheDocument();
        expect(screen.getByRole("menuitem", { name: "删除" })).toBeInTheDocument();
        expect(onSelectConversation).not.toHaveBeenCalled();
    });
    it("should refresh additions and titles without changing the selection when synced", async () => {
        let rows = [row(1, "Before")];
        mockInvokeHandler("list_conversations", () => rows);
        const { onSelectConversation } = show();
        await screen.findByText("Before");
        rows = [row(2, "New chat"), row(1, "Renamed")];
        await sync();
        await screen.findByText("Renamed");
        expect(screen.getByText("New chat")).toBeInTheDocument();
        expect(screen.queryByText("Before")).not.toBeInTheDocument();
        expect(onSelectConversation).not.toHaveBeenCalled();
    });

    it("should select the first remaining chat when the selected chat was deleted remotely", async () => {
        let rows = [row(1), row(2)];
        mockInvokeHandler("list_conversations", () => rows);
        mockInvokeHandler("conversation_exists", () => false);
        const { onSelectConversation } = show();
        await screen.findByText("Chat 1");
        rows = [row(2)];
        await sync();
        await waitFor(() => expect(onSelectConversation).toHaveBeenCalledWith("2"));
        expect(screen.queryByText("Chat 1")).not.toBeInTheDocument();
    });

    it("should open an empty chat when all conversations were removed remotely", async () => {
        let rows = [row(1)];
        mockInvokeHandler("list_conversations", () => rows);
        mockInvokeHandler("conversation_exists", () => false);
        const { onSelectConversation } = show();
        await screen.findByText("Chat 1");
        rows = [];
        await sync();
        await waitFor(() => expect(onSelectConversation).toHaveBeenCalledWith(""));
    });

    it("should keep a selected search result when it exists outside the loaded range", async () => {
        mockInvokeHandler("list_conversations", () => [row(1)]);
        mockInvokeHandler("conversation_exists", () => true);
        const { onSelectConversation } = show("999");
        await screen.findByText("Chat 1");
        await sync();
        await waitFor(() => expect(invoke.mock.calls.filter(([command]) => command === "conversation_exists")).toHaveLength(2));
        expect(onSelectConversation).not.toHaveBeenCalled();
    });

    it("should refresh every loaded page without duplicate rows when sync changes the ordering", async () => {
        let rows = Array.from({ length: 250 }, (_, index) => row(index + 1));
        mockInvokeHandler("list_conversations", (args) => rows.slice(0, Number(args?.pageSize)));
        const { container } = show();
        await screen.findByText("Chat 100");
        const list = container.querySelector('[data-aipp-slot="chat-conversation-list"]') as HTMLElement;
        Object.defineProperties(list, {
            scrollTop: { value: 900, writable: true }, scrollHeight: { value: 1000 }, clientHeight: { value: 100 },
        });
        fireEvent.scroll(list);
        await screen.findByText("Chat 200");
        rows = [row(999, "New first"), ...rows.filter((item) => item.id !== 2)];
        await sync();
        await screen.findByText("New first");
        expect(screen.queryByText("Chat 2")).not.toBeInTheDocument();
        expect(screen.getAllByText("Chat 100")).toHaveLength(1);
        expect(container.querySelectorAll('[data-aipp-slot="chat-conversation-list-item"]')).toHaveLength(200);
        const listRequests = vi.mocked(invoke).mock.calls.filter(([command]) => command === "list_conversations");
        expect(listRequests.at(-1)).toEqual(["list_conversations", { page: 1, pageSize: 200 }]);
    });
});

describe("ConversationList touch menu trigger", () => {
    const trigger = async () => {
        mockInvokeHandler("list_conversations", () => [row(1)]);
        const rendered = show();
        const li = (await screen.findByText("Chat 1")).closest("li")!;
        const button = li.querySelector<HTMLButtonElement>('[data-aipp-slot="chat-conversation-item-menu-trigger"]')!;
        return { ...rendered, li, button };
    };

    it("should open the menu on release rather than on touch down", async () => {
        const { button, onSelectConversation } = await trigger();
        fireEvent.pointerDown(button, { pointerType: "touch", button: 0 });
        expect(screen.queryByRole("menuitem", { name: "删除" })).toBeNull();
        fireEvent.click(button);
        expect(await screen.findByRole("menuitem", { name: "删除" })).toBeInTheDocument();
        expect(onSelectConversation).not.toHaveBeenCalled();
    });

    it("should only close the menu when tapping another conversation while it is open", async () => {
        mockInvokeHandler("list_conversations", () => [row(1), row(2)]);
        const { onSelectConversation } = show();
        const first = (await screen.findByText("Chat 1")).closest("li")!;
        const button = first.querySelector<HTMLButtonElement>('[data-aipp-slot="chat-conversation-item-menu-trigger"]')!;
        fireEvent.pointerDown(button, { pointerType: "touch", button: 0 });
        fireEvent.click(button);
        expect(await screen.findByRole("menuitem", { name: "删除" })).toBeInTheDocument();
        // Radix 在下一拍才开始监听外部按下
        await act(async () => { await new Promise((resolve) => setTimeout(resolve, 0)); });

        const other = screen.getByText("Chat 2");
        fireEvent.pointerDown(other, { pointerType: "touch", button: 0 });
        fireEvent.click(other);
        await waitFor(() => expect(screen.queryByRole("menuitem", { name: "删除" })).toBeNull());
        expect(onSelectConversation).not.toHaveBeenCalled();

        // 菜单关闭后的下一次点按正常打开会话
        fireEvent.pointerDown(other, { pointerType: "touch", button: 0 });
        fireEvent.click(other);
        expect(onSelectConversation).toHaveBeenCalledWith("2");
    });

    it("should not open the menu when a swipe starts on the menu button", async () => {
        vi.stubGlobal("innerWidth", 400);
        try {
            const { li, button } = await trigger();
            fireEvent.pointerDown(button, { pointerType: "touch", button: 0 });
            fireEvent.touchStart(li, { touches: [{ clientX: 300, clientY: 20 }] });
            fireEvent.touchMove(li, { touches: [{ clientX: 240, clientY: 22 }] });
            fireEvent.touchEnd(li, { touches: [] });
            fireEvent.click(button);
            expect(screen.queryByRole("menuitem", { name: "删除" })).toBeNull();
        } finally {
            vi.unstubAllGlobals();
        }
    });
});
