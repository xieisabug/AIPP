import { act, renderHook, waitFor } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { useContactAvatarActivity } from "./useContactAvatarActivity";
import type { ContactActivity } from "./contactActivity";

const row = (status: string | null = null): ContactActivity => ({ assistant_id: 8, conversation_id: 3, status,
    permission: false, question: false, waiting_peer: false,
    runtime: { conversation_id: 3, is_running: false, phase: "idle", epoch: 1, revision: 1 } });
describe("contact activity subscriptions", () => {
    afterEach(() => { clearAllMockHandlers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
    it("should show a Pi contact reaching out while its native collaboration tool executes", async () => {
        let now = 1000;
        vi.spyOn(Date, "now").mockImplementation(() => now);
        const running = { ...row(), runtime: { ...row().runtime, is_running: true, phase: "assistant_streaming" } };
        mockInvokeHandler("list_butler_contact_activity", () => [running]);
        const { result } = renderHook(() => useContactAvatarActivity("1", []));
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("streaming"));
        now += 1500;
        await act(async () => { await emit("conversation_event_3", { type: "agent_activity",
            data: { item_id: "42:send", kind: "tool", metadata: { tool: "aipp_t7_message_bot" }, status: "executing" } }); });
        expect(result.current.visuals.get(8)).toEqual({ state: "sending", label: "联络助手" });
        now += 1500;
        await act(async () => { await emit("conversation_event_3", { type: "agent_activity",
            data: { item_id: "42:send", status: "success" } }); });
        expect(result.current.visuals.get(8)?.state).toBe("streaming");
    });
    it("should baseline historical results and animate new task completion only once", async () => {
        let now = 1000;
        vi.spyOn(Date, "now").mockImplementation(() => now);
        let rows = [row("failed")];
        mockInvokeHandler("list_butler_contact_activity", () => rows);
        const { result } = renderHook(() => useContactAvatarActivity("1", []));
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("idle"));
        rows = [row("running")];
        await act(async () => { await emit("butler_task_updated", {}); });
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("working"));
        rows = [row("succeeded")];
        await act(async () => { await emit("butler_task_updated", {}); });
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("finished"));
        now += 6000;
        await act(async () => { await emit("butler_task_updated", {}); });
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("idle"));
    });
    it("should hold a running state across the brief idle gap between tool rounds", async () => {
        let now = 1000;
        vi.spyOn(Date, "now").mockImplementation(() => now);
        let rows = [row("running")];
        mockInvokeHandler("list_butler_contact_activity", () => rows);
        const { result } = renderHook(() => useContactAvatarActivity("1", []));
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("working"));
        rows = [row()];
        now += 100;
        await act(async () => { await emit("butler_task_updated", {}); });
        expect(result.current.visuals.get(8)?.state).toBe("working");
        now += 1300;
        await act(async () => { await emit("butler_task_updated", {}); });
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("idle"));
    });
    it("should show the current run's progress summary but never over an approval", async () => {
        const running = { ...row(), runtime: { ...row().runtime, is_running: true, phase: "mcp_executing" as const, epoch: 2 } };
        let rows = [running];
        mockInvokeHandler("list_butler_contact_activity", () => rows);
        const { result } = renderHook(() => useContactAvatarActivity("1", []));
        await waitFor(() => expect(result.current.visuals.get(8)?.label).toBe("执行中"));
        await act(async () => { await emit("butler_progress_summary", { conversation_id: 3, epoch: 1, text: "上一轮", steps: [] }); });
        expect(result.current.visuals.get(8)?.label).toBe("执行中");
        await act(async () => { await emit("butler_progress_summary", { conversation_id: 3, epoch: 2, text: "正在对比报价", steps: [] }); });
        expect(result.current.visuals.get(8)?.label).toBe("正在对比报价");
        rows = [{ ...running, permission: true }];
        await act(async () => { await emit("butler_task_updated", {}); });
        await waitFor(() => expect(result.current.visuals.get(8)?.label).toBe("待审批"));
    });
    it("should not celebrate cancelled or failed private conversations", async () => {
        mockInvokeHandler("list_butler_contact_activity", () => [row()]);
        const { result } = renderHook(() => useContactAvatarActivity("1", []));
        await waitFor(() => expect(result.current.visuals.has(8)).toBe(true));
        await act(async () => {
            await emit("conversation_event_3", { type: "conversation_cancel", data: {} });
            await emit("conversation_event_3", { type: "stream_complete", data: { has_response: true } });
        });
        expect(result.current.visuals.get(8)?.state).toBe("idle");
        await act(async () => {
            await emit("conversation_event_3", { type: "runtime_state_snapshot", data: { state: { ...row().runtime, epoch: 2, is_running: true, phase: "user_pending" } } });
            await emit("conversation_event_3", { type: "message_add", data: { message_type: "error" } });
            await emit("conversation_event_3", { type: "stream_complete", data: { has_response: true } });
        });
        expect(result.current.visuals.get(8)?.state).toBe("failed");
        act(() => result.current.acknowledge?.(8));
        expect(result.current.visuals.get(8)?.label).not.toBe("执行出错");
    });
    it("保留新出现的失败，直到打开联系人，旧未读和轮询都不能覆盖或重放它", async () => {
        let now = 1000;
        vi.spyOn(Date, "now").mockImplementation(() => now);
        let rows = [row("running")];
        mockInvokeHandler("list_butler_contact_activity", () => rows);
        const previews = [{ assistantId: 8, conversationId: 3, messageId: 6, replyId: 5, unread: true, preview: "旧回复" }];
        const { result, rerender } = renderHook((selected: number) => useContactAvatarActivity("1", previews, selected),
            { initialProps: 0 });
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("working"));
        rows = [row("failed")];
        await act(() => emit("butler_task_updated", {}));
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("failed"));
        now += 6000;
        await act(() => emit("butler_task_updated", {}));
        await waitFor(() => expect(result.current.visuals.get(8)).toEqual({ state: "idle", label: "执行出错", failure: true }));
        expect(result.current.unread.has(8)).toBe(true);
        rerender(8);
        expect(result.current.visuals.get(8)?.failure).toBeUndefined();
        rerender(0);
        await act(() => emit("butler_task_updated", {}));
        expect(result.current.visuals.get(8)?.state).toBe("alerting");
    });

    it("同一助手接到新任务时清除上次失败，即使新任务还没开始输出", async () => {
        let rows = [row("running")];
        mockInvokeHandler("list_butler_contact_activity", () => rows);
        const { result } = renderHook(() => useContactAvatarActivity("1", []));
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("working"));
        rows = [row("failed")];
        await act(() => emit("butler_task_updated", {}));
        await waitFor(() => expect(result.current.visuals.get(8)?.failure).toBe(true));
        rows = [row("failed"), { ...row("accepted"), conversation_id: 4 }];
        await act(() => emit("butler_task_updated", {}));
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("receiving"));
    });

    it("should follow the executing tool and hold each action for a minimum dwell", async () => {
        let now = 1000;
        vi.spyOn(Date, "now").mockImplementation(() => now);
        const executing = { ...row(), runtime: { ...row().runtime, is_running: true, phase: "mcp_executing" as const, epoch: 2 } };
        mockInvokeHandler("list_butler_contact_activity", () => [executing]);
        const { result } = renderHook(() => useContactAvatarActivity("1", []));
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("working"));
        now += 2000;
        await act(async () => { await emit("conversation_event_3", { type: "mcp_tool_call_update", data: { call_id: 1, status: "executing", tool_name: "read_file", parameters: "{\"file_path\":\"a.md\"}" } }); });
        expect(result.current.visuals.get(8)?.state).toBe("reading");
        now += 100;
        await act(async () => {
            await emit("conversation_event_3", { type: "mcp_tool_call_update", data: { call_id: 1, status: "success" } });
            await emit("conversation_event_3", { type: "mcp_tool_call_update", data: { call_id: 2, status: "executing", tool_name: "search_web" } });
        });
        expect(result.current.visuals.get(8)?.state).toBe("reading");
        now += 1200;
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("searching"), { timeout: 2500 });
        await act(async () => { await emit("conversation_event_3", { type: "tool_review_update", data: { call_id: 2, phase: "reviewing" } }); });
        now += 1300;
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("suspicious"), { timeout: 2500 });
    });
    it("should celebrate a finished run whose todo list was fully checked off", async () => {
        mockInvokeHandler("list_butler_contact_activity", () => [row()]);
        const { result } = renderHook(() => useContactAvatarActivity("1", []));
        await waitFor(() => expect(result.current.visuals.has(8)).toBe(true));
        const todos = JSON.stringify({ todos: [{ content: "a", status: "completed" }, { content: "b", status: "completed" }] });
        await act(async () => {
            await emit("conversation_event_3", { type: "mcp_tool_call_update", data: { call_id: 5, status: "success", tool_name: "todo_write", parameters: todos } });
            await emit("conversation_event_3", { type: "stream_complete", data: { has_response: true } });
        });
        expect(result.current.visuals.get(8)?.state).toBe("celebrate");
    });
    it("should show a one-shot interruption when a task is interrupted", async () => {
        let rows = [row("running")];
        mockInvokeHandler("list_butler_contact_activity", () => rows);
        const { result } = renderHook(() => useContactAvatarActivity("1", []));
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("working"));
        rows = [row("interrupted")];
        await act(async () => { await emit("butler_task_updated", {}); });
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("blocked"));
    });
    it("should keep the alert morph for existing unread replies until their conversation is read", async () => {
        mockInvokeHandler("list_butler_contact_activity", () => [row()]);
        const previews = [{ assistantId: 8, conversationId: 3, messageId: 10, replyId: 10, unread: true, preview: "消息" }];
        const { result, rerender } = renderHook(({ selected }) => useContactAvatarActivity("1", previews, selected), { initialProps: { selected: -1 } });
        expect(result.current.visuals.get(8)).toEqual({ state: "alerting", label: "有未读消息" });
        rerender({ selected: 8 });
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("idle"));
        previews[0].unread = false;
        rerender({ selected: -1 });
        expect(result.current.visuals.get(8)?.state).toBe("idle");
    });
    it("should flag assistants awaiting approval and refresh as soon as an approval changes", async () => {
        let rows = [row()];
        mockInvokeHandler("list_butler_contact_activity", () => rows);
        const { result } = renderHook(() => useContactAvatarActivity("1", []));
        await waitFor(() => expect(result.current.visuals.has(8)).toBe(true));
        expect(result.current.approvals.has(8)).toBe(false);
        rows = [{ ...row(), permission: true }];
        await act(async () => { await emit("approval_attention_changed", { conversation_id: 3 }); });
        await waitFor(() => expect(result.current.approvals.has(8)).toBe(true));
        expect(result.current.visuals.get(8)).toEqual({ state: "alerting", label: "待审批" });
        rows = [row()];
        await act(async () => { await emit("approval_attention_changed", { conversation_id: 3 }); });
        await waitFor(() => expect(result.current.approvals.has(8)).toBe(false));
    });
    it("should keep a busy assistant's working state even when unread replies exist", async () => {
        const running = { ...row(), runtime: { ...row().runtime, is_running: true, phase: "assistant_streaming" as const } };
        mockInvokeHandler("list_butler_contact_activity", () => [running]);
        const previews = [{ assistantId: 8, conversationId: 3, messageId: 10, replyId: 10, unread: true, preview: "进度" }];
        const { result } = renderHook(() => useContactAvatarActivity("1", previews, -1));
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("streaming"));
        expect(result.current.unread.has(8)).toBe(true);
    });
    it("should temporarily play a Summary AI mood and return to the rule-driven work state when it expires", async () => {
        let now = 10_000;
        vi.spyOn(Date, "now").mockImplementation(() => now);
        const running = { ...row(), runtime: { ...row().runtime, is_running: true, phase: "mcp_executing" as const, epoch: 2 } };
        let rows = [running];
        mockInvokeHandler("list_butler_contact_activity", () => rows);
        const { result } = renderHook(() => useContactAvatarActivity("1", []));
        await waitFor(() => expect(result.current.visuals.get(8)?.state).toBe("working"));
        await act(async () => {
            await emit("butler_progress_summary", {
                source: "helper_summary", conversation_id: 3, epoch: 2,
                text: "测试报错，正在排查原因", mood: "confused", steps: [],
            });
        });
        expect(result.current.visuals.get(8)).toEqual({ state: "confused", label: "测试报错，正在排查原因" });
        // 待审批优先级高于情绪插播
        rows = [{ ...running, permission: true }];
        await act(async () => { await emit("butler_task_updated", {}); });
        await waitFor(() => expect(result.current.visuals.get(8)).toEqual({ state: "alerting", label: "待审批" }));
        // 审批解除且情绪过期后自动回到规则做事态
        now += 7000;
        rows = [running];
        await act(async () => { await emit("butler_task_updated", {}); });
        await waitFor(() => expect(result.current.visuals.get(8)).toEqual({ state: "working", label: "测试报错，正在排查原因" }));
    });

    it("throttles idle background polling when unfocused and skips polling when hidden", async () => {
        vi.useFakeTimers();
        const hiddenSpy = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
        const focusSpy = vi.spyOn(document, "hasFocus").mockReturnValue(false);
        const handler = vi.fn(() => [row()]);
        mockInvokeHandler("list_butler_contact_activity", handler);
        try {
            const { unmount } = renderHook(() => useContactAvatarActivity("1", []));
            await act(async () => { await Promise.resolve(); });
            expect(handler).toHaveBeenCalledTimes(1);

            // Unfocused & idle: 8 seconds (4 x 2s ticks) stay throttled; 10th second (5th tick) polls once.
            await act(async () => { await vi.advanceTimersByTimeAsync(8_000); });
            expect(handler).toHaveBeenCalledTimes(1);
            await act(async () => { await vi.advanceTimersByTimeAsync(2_000); });
            expect(handler).toHaveBeenCalledTimes(2);

            // When hidden: 20 seconds passes with zero background polls.
            hiddenSpy.mockReturnValue(true);
            await act(async () => { await vi.advanceTimersByTimeAsync(20_000); });
            expect(handler).toHaveBeenCalledTimes(2);

            // Returning to focus refreshes immediately.
            hiddenSpy.mockReturnValue(false);
            focusSpy.mockReturnValue(true);
            await act(async () => {
                window.dispatchEvent(new Event("focus"));
                await Promise.resolve();
            });
            expect(handler).toHaveBeenCalledTimes(3);
            unmount();
        } finally {
            vi.useRealTimers();
        }
    });
});
