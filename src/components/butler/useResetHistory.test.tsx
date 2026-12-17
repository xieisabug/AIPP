import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { Message } from "@/data/Conversation";
import { archivedTranscript, useResetHistory } from "./useResetHistory";

const load = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", async importActual => ({
    ...await importActual<typeof import("@tauri-apps/api/core")>(),
    invoke: (name: string, args: unknown) => name === "list_butler_reset_history" ? load(args) : Promise.resolve(null),
}));

function row(id: number, message_type = "user", content = "历史消息") {
    return { id, conversation_id: 8, message_type, content, created_time: new Date(id), finish_time: new Date(id) } as Message;
}
const page = { conversation_id: 8, boundary: true, next: null, messages: [row(1), row(2, "response", "答复")],
    calls: [], posts: [], interactions: [] };
afterEach(() => load.mockReset());

it("should show one notice per reset and only the public transcript when restoring older turns", () => {
    const messages = [row(1, "system"), row(2), row(3, "response", "过程"), row(4, "response", "最终答复"),
        row(5, "tool_result", "原始输出")];
    expect(archivedTranscript({ ...page, messages }).map(r => r.content)).toEqual(["历史消息", "最终答复", "已清空上下文"]);
    expect(archivedTranscript({ ...page, boundary: false }).map(r => r.id)).toEqual([1, 2]);
    expect(archivedTranscript({ ...page, messages: [] }).map(r => r.content)).toEqual(["已清空上下文"]);
});

it("should keep the previous screen during reset and discard late history when switching contacts", async () => {
    const scroller = { current: document.createElement("div") };
    let resolve!: (value: typeof page[]) => void;
    load.mockResolvedValueOnce([]).mockImplementationOnce(() => new Promise(done => { resolve = done; }))
        .mockResolvedValue([]);
    const { result, rerender } = renderHook(({ key, owner }) =>
        useResetHistory(key, owner, owner === 8 ? page.messages : [], scroller, null, true),
        { initialProps: { key: "contact:1", owner: 8 } });
    await waitFor(() => expect(load).toHaveBeenCalledTimes(1));
    rerender({ key: "contact:1", owner: 9 });
    expect(result.current.rows.map(r => r.content)).toEqual(["历史消息", "答复", "已清空上下文"]);
    await waitFor(() => expect(load).toHaveBeenCalledTimes(2));
    rerender({ key: "contact:2", owner: 10 });
    await act(async () => resolve([page]));
    expect(result.current.rows).toEqual([]);
});

it("should read more pages on demand and reach an older search hit when away from the top", async () => {
    const scroller = { current: document.createElement("div") };
    scroller.current.scrollTop = 1200;
    const next = { conversation_id: 8, before: 1 };
    load.mockResolvedValueOnce([{ ...page, next }]).mockResolvedValueOnce([{
        ...page, messages: [row(42)], boundary: false,
    }]);
    const { result, rerender } = renderHook(({ target }: { target: number | null }) =>
        useResetHistory("butler-main", 9, [], scroller, target, true), { initialProps: { target: null as number | null } });
    await act(async () => { await new Promise(requestAnimationFrame); });
    expect(load).not.toHaveBeenCalled();
    rerender({ target: 42 });
    await waitFor(() => expect(result.current.searching).toBe(false));
    expect(load).toHaveBeenLastCalledWith({ conversationId: 9, cursor: next });
    expect(result.current.rows.map(row => row.content)).toEqual(["历史消息", "历史消息", "答复", "已清空上下文"]);
});

it("should wait for a real scroll before prepending history to a long opening conversation", async () => {
    const scroller = { current: document.createElement("div") };
    const messages = Array.from({ length: 100 }, (_, i) => row(100 + i));
    load.mockResolvedValueOnce([page]);
    const { result } = renderHook(() => useResetHistory("butler-main", 9, messages, scroller, null, true));
    await act(async () => { await new Promise(requestAnimationFrame); });
    expect(load).not.toHaveBeenCalled();
    act(() => { scroller.current.dispatchEvent(new Event("scroll")); });
    await waitFor(() => expect(result.current.rows).toHaveLength(3));
});

it("should retain the last messages when resetting twice without sending another message", async () => {
    const scroller = { current: document.createElement("div") };
    const next = { conversation_id: 8, before: null };
    let finish!: (value: typeof page[]) => void;
    load.mockResolvedValueOnce([page])
        .mockResolvedValueOnce([{ ...page, conversation_id: 9, messages: [], next }])
        .mockImplementationOnce(() => new Promise(done => { finish = done; }));
    const { result, rerender } = renderHook(({ id }) =>
        useResetHistory("butler-main", id, [], scroller, null, true), { initialProps: { id: 9 } });
    await waitFor(() => expect(result.current.rows).toHaveLength(3));
    rerender({ id: 10 });
    const expected = ["历史消息", "答复", "已清空上下文", "已清空上下文"];
    await waitFor(() => expect(load).toHaveBeenCalledTimes(3));
    expect(result.current.rows.map(row => row.content)).toEqual(expected);
    await act(async () => finish([page]));
    expect(result.current.rows.map(row => row.content)).toEqual(expected);
});

it("should prefetch a single raw batch and wait to display it until near the top", async () => {
    const scroller = { current: document.createElement("div") };
    Object.defineProperty(scroller.current, "clientHeight", { value: 800 });
    scroller.current.scrollTop = 1450;
    load.mockResolvedValueOnce([{ ...page, conversation_id: 9, messages: [] }, page]);
    const { result } = renderHook(() => useResetHistory("butler-main", 10, [], scroller, null, true));
    await waitFor(() => expect(load).toHaveBeenCalledTimes(1));
    expect(result.current.rows).toHaveLength(0);
    act(() => {
        scroller.current.scrollTop = 500;
        scroller.current.dispatchEvent(new Event("scroll"));
    });
    await waitFor(() => expect(result.current.rows.map(row => row.content))
        .toEqual(["历史消息", "答复", "已清空上下文", "已清空上下文"]));
    expect(load).toHaveBeenCalledTimes(1);
});
