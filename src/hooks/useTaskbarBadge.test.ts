import { act, renderHook, waitFor } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { updateTaskbarBadge } from "@/services/taskbarBadge";
import { useConversationListStatus } from "./useConversationListStatus";
import { countButlerUnread, useTaskbarSource } from "./useTaskbarBadge";
import { __resetPlatformCacheForTests } from "./use-platform";

vi.mock("@/services/taskbarBadge", () => ({ updateTaskbarBadge: vi.fn() }));

beforeEach(() => {
    __resetPlatformCacheForTests();
    mockInvokeHandler("get_platform", () => "windows");
    mockInvokeHandler("list_running_conversation_ids", () => []);
    mockInvokeHandler("list_pending_approval_conversations", () => []);
    vi.spyOn(document, "hidden", "get").mockReturnValue(false);
    vi.spyOn(document, "hasFocus").mockReturnValue(false);
});
afterEach(() => {
    vi.restoreAllMocks();
    vi.clearAllMocks();
    clearAllMockHandlers();
});

async function reply(id: number) {
    await act(async () => { await emit("normal_reply_received", id); });
}

it("should count each visible contact and unread group once when private replies are recovered", () => {
    const previews = [
        { assistantId: 0, conversationId: 1, unread: true },
        { assistantId: 5, conversationId: 2, unread: true,
            recovered: { conversationId: 7, title: "旧私聊", count: 4, messageId: 42 } },
        { assistantId: 6, conversationId: 3, unread: true },
    ];
    const groups = [{ unread: true }, { unread: false }];
    expect(countButlerUnread([{ id: 5 }], previews, groups, null)).toBe(3);
    expect(countButlerUnread([{ id: 5 }], previews, groups, 1)).toBe(2);
    expect(countButlerUnread([{ id: 5 }], previews, groups, 2)).toBe(3);
});

it("should merge Butler state at startup and clear only the conversation actually read", async () => {
    const butler = renderHook(count => useTaskbarSource("butler", count), { initialProps: 2 });
    await waitFor(() => expect(emit).toHaveBeenCalledWith("taskbar-butler-unread", 2));
    const chat = renderHook(id => useConversationListStatus(id), { initialProps: "4" });
    await waitFor(() => expect(updateTaskbarBadge).toHaveBeenLastCalledWith(2));
    await act(async () => {
        await emit("conversation_list_activity", { conversation_id: 81, kind: "stream_complete" });
    });
    expect(chat.result.current.getItemStatus(81)).toBe("idle");
    await reply(4);
    await reply(4);
    expect(chat.result.current.getItemStatus(4)).toBe("completed_unread");
    expect(updateTaskbarBadge).toHaveBeenLastCalledWith(3);
    await reply(8);
    chat.rerender("8");
    expect(updateTaskbarBadge).toHaveBeenLastCalledWith(4);
    vi.mocked(document.hasFocus).mockReturnValue(true);
    act(() => { window.dispatchEvent(new Event("focus")); });
    expect(updateTaskbarBadge).toHaveBeenLastCalledWith(3);
    expect(chat.result.current.getItemStatus(8)).toBe("idle");
    await reply(8);
    expect(chat.result.current.getItemStatus(8)).toBe("idle");
    await act(async () => { await emit("conversation_deleted", 4); });
    expect(updateTaskbarBadge).toHaveBeenLastCalledWith(2);
    butler.rerender(0);
    expect(updateTaskbarBadge).toHaveBeenLastCalledWith(0);
});

it("should ignore the focused Ask conversation and keep unread while minimized", async () => {
    vi.mocked(document.hasFocus).mockReturnValue(true);
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
    renderHook(() => useConversationListStatus("1"));
    renderHook(() => useTaskbarSource("ask", 9));
    await waitFor(() => expect(emit).toHaveBeenCalledWith("taskbar-ask-reading", 9));
    await reply(9);
    expect(updateTaskbarBadge).toHaveBeenLastCalledWith(0);
    hidden.mockReturnValue(true);
    act(() => { document.dispatchEvent(new Event("visibilitychange")); });
    await reply(9);
    await reply(1);
    expect(updateTaskbarBadge).toHaveBeenLastCalledWith(2);
    hidden.mockReturnValue(false);
    act(() => { document.dispatchEvent(new Event("visibilitychange")); });
    expect(updateTaskbarBadge).toHaveBeenLastCalledWith(0);
});

it("should leave taskbar APIs untouched on other platforms", async () => {
    mockInvokeHandler("get_platform", () => "android");
    renderHook(() => useConversationListStatus("1"));
    await act(async () => { await Promise.resolve(); });
    await reply(2);
    expect(updateTaskbarBadge).not.toHaveBeenCalled();
});
