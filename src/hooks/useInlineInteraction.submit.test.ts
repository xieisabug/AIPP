import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { toast } from "sonner";
import { emit } from "@tauri-apps/api/event";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import type { MCPToolCall } from "@/data/MCPToolCall";
import { useAskUserQuestion } from "./useInlineInteraction";

vi.mock("sonner", () => ({ toast: { error: vi.fn(), success: vi.fn() } }));

const QUESTIONS = [{
    header: "哑铃重量",
    question: "你家里的哑铃是什么重量规格？",
    multiSelect: false,
    options: [{ label: "2-5kg", description: "" }, { label: "6-10kg", description: "" }],
}];

// 应用重启后：原提问调用仍停在 executing，管家问题以稳定 ID 恢复出来。
const orphanedCall: MCPToolCall = {
    id: 506, conversation_id: 1522, message_id: 25575, server_id: 1, server_name: "UI交互工具",
    tool_name: "ask_user_question", parameters: JSON.stringify({ questions: QUESTIONS }),
    status: "executing", created_time: "2026-11-11 09:10:00",
};
const recovered = { request_id: "7565f194", conversation_id: 1522, questions: QUESTIONS };

describe("useAskUserQuestion submit", () => {
    beforeEach(() => {
        vi.mocked(toast.error).mockClear();
        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => [orphanedCall]);
        mockInvokeHandler("list_recoverable_butler_questions", () => [recovered]);
    });
    afterEach(() => clearAllMockHandlers());

    it("should keep the current member's questions in order when a prior conversation snapshot arrives late", async () => {
        let resolveOld!: (requests: typeof recovered[]) => void;
        const oldSnapshot = new Promise<typeof recovered[]>(resolve => { resolveOld = resolve; });
        const first = { ...recovered, conversation_id: 1523, request_id: "first" };
        const next = { ...first, request_id: "next" };
        const snapshot = vi.fn(args => args?.conversationId === 1522 ? oldSnapshot : [first]);
        mockInvokeHandler("list_recoverable_butler_questions", snapshot);
        mockInvokeHandler("submit_ask_user_question_response", () => null);
        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
        const { result, rerender } = renderHook(({ id }) => useAskUserQuestion({ conversationId:id }), { initialProps: {id:1522} });
        await waitFor(() => expect(snapshot).toHaveBeenCalledWith({ conversationId:1522 }));
        rerender({ id:1523 });
        await waitFor(() => expect(result.current.pendingRequest?.request_id).toBe("first"));
        await act(async () => {
            await emit("ask-user-question-request", first);
            await emit("ask-user-question-request", next);
            resolveOld([recovered]);
        });
        await act(() => result.current.handleSubmit("first", { 规格:"回答" }));
        expect(result.current.pendingRequest?.request_id).toBe("next");
        expect(result.current.viewMode).toBe("questionnaire");
    });

    it("should discard a closed group question even when its recovery snapshot arrives later", async () => {
        let finish!: (value: typeof recovered[]) => void;
        const snapshot = vi.fn(() => new Promise<typeof recovered[]>(resolve => { finish = resolve; }));
        mockInvokeHandler("list_recoverable_butler_questions", snapshot);
        const { result } = renderHook(() => useAskUserQuestion({ conversationId: 1522 }));
        await waitFor(() => expect(snapshot).toHaveBeenCalled());
        await act(async () => {
            await emit("ask-user-question-request", recovered);
            await emit("ask-user-question-resolved", [1522, recovered.request_id]);
            finish([recovered]);
        });
        expect(result.current.liveRequests).toEqual([]);
    });

    it("should deliver the selected group's second question to its own request", async () => {
        const second = { ...recovered, request_id: "second" };
        mockInvokeHandler("list_recoverable_butler_questions", () => [recovered, second]);
        const submit = vi.fn();
        mockInvokeHandler("submit_ask_user_question_response", submit);
        const { result } = renderHook(() => useAskUserQuestion({ conversationId: 1522 }));
        await waitFor(() => expect(result.current.liveRequests).toHaveLength(2));
        await act(() => result.current.handleSubmit("second", { 规格: "2-5kg" }));
        expect(submit).toHaveBeenCalledWith({ requestId: "second", answers: { 规格: "2-5kg" }, cancelled: false });
        expect(result.current.liveRequests.map(request => request.request_id)).toEqual([recovered.request_id]);
    });

    it("should keep the questionnaire and show the error when the answer is not delivered", async () => {
        mockInvokeHandler("submit_ask_user_question_response", () => {
            throw "当前会话仍在运行，请稍后再回答恢复的问题";
        });
        const { result } = renderHook(() => useAskUserQuestion({ conversationId: 1522 }));
        await waitFor(() => expect(result.current.pendingRequest?.request_id).toBe("7565f194"));

        await act(() => result.current.handleSubmit("7565f194", { 哑铃重量: "2-5kg" }));

        expect(toast.error).toHaveBeenCalledWith("回答没有送达", {
            description: "当前会话仍在运行，请稍后再回答恢复的问题",
        });
        expect(result.current.pendingRequest?.request_id).toBe("7565f194");
        expect(result.current.viewMode).toBe("questionnaire");
        expect(result.current.readOnly).toBe(false);
    });

    it("should tell the user when a persisted questionnaire has no live request", async () => {
        mockInvokeHandler("list_recoverable_butler_questions", () => []);
        const submit = vi.fn();
        mockInvokeHandler("submit_ask_user_question_response", submit);
        const { result } = renderHook(() => useAskUserQuestion({ conversationId: 1522 }));
        await waitFor(() => expect(result.current.pendingRequest?.request_id).toBe("persisted-ask-506"));

        await act(() => result.current.handleSubmit("persisted-ask-506", { 哑铃重量: "2-5kg" }));

        expect(submit).not.toHaveBeenCalled();
        expect(toast.error).toHaveBeenCalledWith("回答没有送达", expect.objectContaining({
            description: expect.stringContaining("没有等待中的请求"),
        }));
    });

    it("should keep a live question answerable when cancellation fails", async () => {
        mockInvokeHandler("submit_ask_user_question_response", () => { throw "执行仍在等待"; });
        const { result } = renderHook(() => useAskUserQuestion({ conversationId:1522 }));
        await waitFor(() => expect(result.current.pendingRequest?.request_id).toBe(recovered.request_id));
        await act(() => result.current.handleCancel(recovered.request_id));
        expect(result.current.pendingRequest?.request_id).toBe(recovered.request_id);
        expect(toast.error).toHaveBeenCalledWith("未能取消提问", { description:"执行仍在等待" });
    });
});
