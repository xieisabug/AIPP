import { act, renderHook } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MCPToolCall } from "@/data/MCPToolCall";
import type { ConversationRuntimePhase, ShineTarget } from "@/data/Conversation";
import {
    shouldFlushStreamingMessageImmediately,
    useConversationEvents,
} from "@/hooks/useConversationEvents";
import {
    clearAllMockHandlers,
    mockInvokeHandler,
} from "@/__tests__/mocks/tauri";
import { holdForSendMotion } from "@/components/conversation/sendMotion";

const flushEffects = async () => {
    await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
    });
};

const advanceAndFlush = async (ms: number) => {
    await act(async () => {
        vi.advanceTimersByTime(ms);
        await Promise.resolve();
        await Promise.resolve();
    });
};

function createActiveCall(conversationId: number, callId: number): MCPToolCall {
    return {
        id: callId,
        conversation_id: conversationId,
        server_id: 1,
        server_name: "demo-server",
        tool_name: "demo-tool",
        parameters: "{\"query\":\"hello\"}",
        status: "executing",
        created_time: "2024-01-01T00:00:00.000Z",
    };
}

function createShineState(
    conversationId: number,
    revision: number,
    primaryTarget: ShineTarget,
    epoch = 1,
) {
    return {
        conversation_id: conversationId,
        epoch,
        revision,
        primary_target: primaryTarget,
    };
}

function createRuntimeState(
    conversationId: number,
    revision: number,
    phase: ConversationRuntimePhase,
    epoch = 1,
) {
    return {
        conversation_id: conversationId,
        is_running: phase !== "idle",
        phase,
        epoch,
        revision,
    };
}

describe("useConversationEvents MCP completion reconciliation", () => {
    beforeEach(() => {
        vi.useFakeTimers();
    });

    afterEach(() => {
        clearAllMockHandlers();
        vi.clearAllMocks();
        vi.clearAllTimers();
        vi.useRealTimers();
    });

    it("clears a stale MCP shine state after delayed backend sync", async () => {
        const conversationId = 7;
        const callId = 11;
        const activeCall = createActiveCall(conversationId, callId);

        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => [activeCall]);

        let shineSyncCount = 0;
        mockInvokeHandler("get_shine_state", () => {
            shineSyncCount += 1;
            if (shineSyncCount < 3) {
                return {
                    conversation_id: conversationId,
                    epoch: 1,
                    revision: 1,
                    primary_target: {
                        target_type: "mcp_call",
                        call_id: callId,
                        reason: "mcp_executing",
                    },
                };
            }
            return {
                conversation_id: conversationId,
                epoch: 1,
                revision: 2,
                primary_target: {
                    target_type: "none",
                },
            };
        });

        let runtimeSyncCount = 0;
        mockInvokeHandler("get_conversation_runtime_state", () => {
            runtimeSyncCount += 1;
            if (runtimeSyncCount < 3) {
                return {
                    conversation_id: conversationId,
                    is_running: true,
                    phase: "mcp_executing",
                    epoch: 1,
                    revision: 1,
                };
            }
            return {
                conversation_id: conversationId,
                is_running: false,
                phase: "idle",
                epoch: 1,
                revision: 2,
            };
        });

        const { result } = renderHook(() =>
            useConversationEvents({
                conversationId,
            }),
        );

        await flushEffects();
        await flushEffects();

        expect(result.current.shiningMcpCallId).toBe(callId);

        await act(async () => {
            await emit(`conversation_event_${conversationId}`, {
                type: "mcp_tool_call_update",
                data: {
                    call_id: callId,
                    conversation_id: conversationId,
                    status: "success",
                    result: "{\"ok\":true}",
                },
            });
        });

        await flushEffects();
        expect(result.current.shiningMcpCallId).toBe(callId);

        await advanceAndFlush(180);
        await flushEffects();

        expect(shineSyncCount).toBeGreaterThanOrEqual(3);
        expect(runtimeSyncCount).toBeGreaterThanOrEqual(3);
        expect(result.current.shiningMcpCallId).toBeNull();
    });

    it("allows delayed MCP reconciliation to hand off shine state to assistant streaming", async () => {
        const conversationId = 8;
        const callId = 12;
        const responseMessageId = 99;
        const activeCall = createActiveCall(conversationId, callId);

        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => [activeCall]);

        let shineSyncCount = 0;
        mockInvokeHandler("get_shine_state", () => {
            shineSyncCount += 1;
            if (shineSyncCount < 3) {
                return {
                    conversation_id: conversationId,
                    epoch: 2,
                    revision: 3,
                    primary_target: {
                        target_type: "mcp_call",
                        call_id: callId,
                        reason: "mcp_executing",
                    },
                };
            }
            return {
                conversation_id: conversationId,
                epoch: 2,
                revision: 4,
                primary_target: {
                    target_type: "message",
                    message_id: responseMessageId,
                    reason: "assistant_streaming",
                },
            };
        });

        mockInvokeHandler("get_conversation_runtime_state", () => ({
            conversation_id: conversationId,
            is_running: true,
            phase: shineSyncCount < 3 ? "mcp_executing" : "assistant_streaming",
            epoch: 2,
            revision: shineSyncCount < 3 ? 3 : 4,
        }));

        const { result } = renderHook(() =>
            useConversationEvents({
                conversationId,
            }),
        );

        await flushEffects();
        await flushEffects();

        expect(result.current.shiningMcpCallId).toBe(callId);
        expect(result.current.shiningMessageIds.size).toBe(0);

        await act(async () => {
            await emit(`conversation_event_${conversationId}`, {
                type: "mcp_tool_call_update",
                data: {
                    call_id: callId,
                    conversation_id: conversationId,
                    status: "success",
                    result: "{\"ok\":true}",
                },
            });
        });

        await flushEffects();
        await advanceAndFlush(180);
        await flushEffects();

        expect(result.current.shiningMcpCallId).toBeNull();
        expect(result.current.shiningMessageIds.has(responseMessageId)).toBe(true);
        expect(result.current.activityFocus).toEqual({
            focus_type: "assistant_streaming",
            message_id: responseMessageId,
        });
    });

    it("shows assistant streaming as running before any continuation token arrives", async () => {
        const conversationId = 18;
        const callId = 68;
        const responseMessageId = 109;
        let currentCalls = [createActiveCall(conversationId, callId)];
        let currentShine = createShineState(conversationId, 1, {
            target_type: "mcp_call",
            call_id: callId,
            reason: "mcp_executing",
        });
        let currentRuntime = createRuntimeState(conversationId, 1, "mcp_executing");

        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => currentCalls);
        mockInvokeHandler("get_shine_state", () => currentShine);
        mockInvokeHandler("get_conversation_runtime_state", () => currentRuntime);

        const { result } = renderHook(() =>
            useConversationEvents({
                conversationId,
            }),
        );

        await flushEffects();
        await flushEffects();

        expect(result.current.shiningMcpCallId).toBe(callId);
        expect(result.current.runtimeState?.phase).toBe("mcp_executing");

        currentCalls = [];
        currentShine = createShineState(conversationId, 2, {
            target_type: "message",
            message_id: responseMessageId,
            reason: "assistant_streaming",
        });
        currentRuntime = createRuntimeState(conversationId, 2, "assistant_streaming");

        await act(async () => {
            await emit(`conversation_event_${conversationId}`, {
                type: "mcp_tool_call_update",
                data: {
                    call_id: callId,
                    conversation_id: conversationId,
                    status: "success",
                    result: "{\"ok\":true}",
                },
            });
        });

        await flushEffects();

        expect(result.current.shiningMcpCallId).toBeNull();
        expect(result.current.shiningMessageIds.has(responseMessageId)).toBe(true);
        expect(result.current.activityFocus).toEqual({
            focus_type: "assistant_streaming",
            message_id: responseMessageId,
        });
        expect(result.current.runtimeState?.phase).toBe("assistant_streaming");
        expect(result.current.runtimeState?.is_running).toBe(true);
    });

    it("allows failed MCP continuation to hand off shine state to assistant streaming", async () => {
        const conversationId = 10;
        const callId = 13;
        const responseMessageId = 100;
        const activeCall = createActiveCall(conversationId, callId);

        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => [activeCall]);

        let shineSyncCount = 0;
        mockInvokeHandler("get_shine_state", () => {
            shineSyncCount += 1;
            if (shineSyncCount < 3) {
                return {
                    conversation_id: conversationId,
                    epoch: 4,
                    revision: 6,
                    primary_target: {
                        target_type: "mcp_call",
                        call_id: callId,
                        reason: "mcp_executing",
                    },
                };
            }
            return {
                conversation_id: conversationId,
                epoch: 4,
                revision: 7,
                primary_target: {
                    target_type: "message",
                    message_id: responseMessageId,
                    reason: "assistant_streaming",
                },
            };
        });

        mockInvokeHandler("get_conversation_runtime_state", () => ({
            conversation_id: conversationId,
            is_running: true,
            phase: shineSyncCount < 3 ? "mcp_executing" : "assistant_streaming",
            epoch: 4,
            revision: shineSyncCount < 3 ? 6 : 7,
        }));

        const { result } = renderHook(() =>
            useConversationEvents({
                conversationId,
            }),
        );

        await flushEffects();
        await flushEffects();

        expect(result.current.shiningMcpCallId).toBe(callId);

        await act(async () => {
            await emit(`conversation_event_${conversationId}`, {
                type: "mcp_tool_call_update",
                data: {
                    call_id: callId,
                    conversation_id: conversationId,
                    status: "failed",
                    error: "boom",
                },
            });
        });

        await flushEffects();
        await advanceAndFlush(180);
        await flushEffects();

        expect(result.current.shiningMcpCallId).toBeNull();
        expect(result.current.shiningMessageIds.has(responseMessageId)).toBe(true);
        expect(result.current.activityFocus).toEqual({
            focus_type: "assistant_streaming",
            message_id: responseMessageId,
        });
    });

    it("keeps backend-driven shine when temporary manual highlights are cleared", async () => {
        const conversationId = 9;
        const responseMessageId = 77;
        const manualHighlightMessageId = 123;

        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
        mockInvokeHandler("get_shine_state", () => ({
            conversation_id: conversationId,
            epoch: 3,
            revision: 5,
            primary_target: {
                target_type: "message",
                message_id: responseMessageId,
                reason: "assistant_streaming",
            },
        }));
        mockInvokeHandler("get_conversation_runtime_state", () => ({
            conversation_id: conversationId,
            is_running: true,
            phase: "assistant_streaming",
            epoch: 3,
            revision: 5,
        }));

        const { result } = renderHook(() =>
            useConversationEvents({
                conversationId,
            }),
        );

        await flushEffects();
        await flushEffects();

        expect(result.current.shiningMessageIds.has(responseMessageId)).toBe(true);

        await act(async () => {
            result.current.setShiningMessageIds(new Set([manualHighlightMessageId]));
        });

        expect(result.current.shiningMessageIds.has(responseMessageId)).toBe(true);
        expect(result.current.shiningMessageIds.has(manualHighlightMessageId)).toBe(true);

        await act(async () => {
            result.current.setShiningMessageIds(new Set());
        });

        expect(result.current.shiningMessageIds.has(responseMessageId)).toBe(true);
        expect(result.current.shiningMessageIds.has(manualHighlightMessageId)).toBe(false);
    });

    it("tracks the normal user to assistant to idle shine lifecycle without MCP", async () => {
        const conversationId = 14;
        const userMessageId = 201;
        const assistantMessageId = 202;

        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
        mockInvokeHandler("get_shine_state", () =>
            createShineState(conversationId, 0, { target_type: "none" }),
        );
        mockInvokeHandler("get_conversation_runtime_state", () =>
            createRuntimeState(conversationId, 0, "idle"),
        );

        const { result } = renderHook(() =>
            useConversationEvents({
                conversationId,
            }),
        );

        await flushEffects();
        await flushEffects();

        await act(async () => {
            await emit(`conversation_event_${conversationId}`, {
                type: "shine_state_snapshot",
                data: {
                    state: createShineState(conversationId, 1, {
                        target_type: "message",
                        message_id: userMessageId,
                        reason: "user_pending",
                    }),
                },
            });
            await emit(`conversation_event_${conversationId}`, {
                type: "runtime_state_snapshot",
                data: {
                    state: createRuntimeState(conversationId, 1, "user_pending"),
                },
            });
        });

        await flushEffects();

        expect(result.current.shiningMessageIds.has(userMessageId)).toBe(true);
        expect(result.current.activityFocus).toEqual({
            focus_type: "user_pending",
            message_id: userMessageId,
        });
        expect(result.current.runtimeState?.phase).toBe("user_pending");
        expect(result.current.runtimeState?.is_running).toBe(true);

        await act(async () => {
            await emit(`conversation_event_${conversationId}`, {
                type: "shine_state_snapshot",
                data: {
                    state: createShineState(conversationId, 2, {
                        target_type: "message",
                        message_id: assistantMessageId,
                        reason: "assistant_streaming",
                    }),
                },
            });
            await emit(`conversation_event_${conversationId}`, {
                type: "runtime_state_snapshot",
                data: {
                    state: createRuntimeState(conversationId, 2, "assistant_streaming"),
                },
            });
        });

        await flushEffects();

        expect(result.current.shiningMessageIds.has(userMessageId)).toBe(false);
        expect(result.current.shiningMessageIds.has(assistantMessageId)).toBe(true);
        expect(result.current.activityFocus).toEqual({
            focus_type: "assistant_streaming",
            message_id: assistantMessageId,
        });
        expect(result.current.runtimeState?.phase).toBe("assistant_streaming");
        expect(result.current.runtimeState?.is_running).toBe(true);

        await act(async () => {
            await emit(`conversation_event_${conversationId}`, {
                type: "shine_state_snapshot",
                data: {
                    state: createShineState(conversationId, 3, {
                        target_type: "none",
                    }),
                },
            });
            await emit(`conversation_event_${conversationId}`, {
                type: "runtime_state_snapshot",
                data: {
                    state: createRuntimeState(conversationId, 3, "idle"),
                },
            });
        });

        await flushEffects();

        expect(result.current.shiningMessageIds.size).toBe(0);
        expect(result.current.shiningMcpCallId).toBeNull();
        expect(result.current.activityFocus).toEqual({ focus_type: "none" });
        expect(result.current.runtimeState?.phase).toBe("idle");
        expect(result.current.runtimeState?.is_running).toBe(false);
    });

    it("ignores stale runtime and shine snapshots by epoch and revision", async () => {
        const conversationId = 15;
        const assistantMessageId = 303;

        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
        mockInvokeHandler("get_shine_state", () =>
            createShineState(conversationId, 5, {
                target_type: "message",
                message_id: assistantMessageId,
                reason: "assistant_streaming",
            }, 2),
        );
        mockInvokeHandler("get_conversation_runtime_state", () =>
            createRuntimeState(conversationId, 5, "assistant_streaming", 2),
        );

        const { result } = renderHook(() =>
            useConversationEvents({
                conversationId,
            }),
        );

        await flushEffects();
        await flushEffects();

        expect(result.current.shiningMessageIds.has(assistantMessageId)).toBe(true);
        expect(result.current.runtimeState?.phase).toBe("assistant_streaming");

        await act(async () => {
            await emit(`conversation_event_${conversationId}`, {
                type: "shine_state_snapshot",
                data: {
                    state: createShineState(conversationId, 4, {
                        target_type: "none",
                    }, 2),
                },
            });
            await emit(`conversation_event_${conversationId}`, {
                type: "runtime_state_snapshot",
                data: {
                    state: createRuntimeState(conversationId, 4, "idle", 2),
                },
            });
            await emit(`conversation_event_${conversationId}`, {
                type: "shine_state_snapshot",
                data: {
                    state: createShineState(conversationId, 10, {
                        target_type: "none",
                    }, 1),
                },
            });
            await emit(`conversation_event_${conversationId}`, {
                type: "runtime_state_snapshot",
                data: {
                    state: createRuntimeState(conversationId, 10, "idle", 1),
                },
            });
        });

        await flushEffects();

        expect(result.current.shiningMessageIds.has(assistantMessageId)).toBe(true);
        expect(result.current.shiningMessageIds.size).toBe(1);
        expect(result.current.activityFocus).toEqual({
            focus_type: "assistant_streaming",
            message_id: assistantMessageId,
        });
        expect(result.current.runtimeState?.phase).toBe("assistant_streaming");
        expect(result.current.runtimeState?.epoch).toBe(2);
        expect(result.current.runtimeState?.revision).toBe(5);
    });

    it("clears active shine and runtime state when conversation is cancelled", async () => {
        const conversationId = 16;
        const callId = 44;
        let currentCalls = [createActiveCall(conversationId, callId)];
        let currentShine = createShineState(conversationId, 1, {
            target_type: "mcp_call",
            call_id: callId,
            reason: "mcp_executing",
        });
        let currentRuntime = createRuntimeState(conversationId, 1, "mcp_executing");

        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => currentCalls);
        mockInvokeHandler("get_shine_state", () => currentShine);
        mockInvokeHandler("get_conversation_runtime_state", () => currentRuntime);

        const { result } = renderHook(() =>
            useConversationEvents({
                conversationId,
            }),
        );

        await flushEffects();
        await flushEffects();

        expect(result.current.shiningMcpCallId).toBe(callId);
        expect(result.current.activeMcpCallIds.has(callId)).toBe(true);
        expect(result.current.runtimeState?.phase).toBe("mcp_executing");

        currentCalls = [];
        currentShine = createShineState(conversationId, 2, { target_type: "none" });
        currentRuntime = createRuntimeState(conversationId, 2, "idle");

        await act(async () => {
            await emit(`conversation_event_${conversationId}`, {
                type: "conversation_cancel",
                data: {
                    conversation_id: conversationId,
                    cancelled_at: new Date("2024-01-01T00:00:00.000Z"),
                },
            });
        });

        await flushEffects();
        await flushEffects();

        expect(result.current.shiningMcpCallId).toBeNull();
        expect(result.current.shiningMessageIds.size).toBe(0);
        expect(result.current.activeMcpCallIds.size).toBe(0);
        expect(result.current.activityFocus).toEqual({ focus_type: "none" });
        expect(result.current.runtimeState?.phase).toBe("idle");
        expect(result.current.runtimeState?.is_running).toBe(false);
    });

    it("keeps pending MCP visible in state without promoting runtime or shine", async () => {
        const conversationId = 17;
        const callId = 55;
        const pendingCall: MCPToolCall = {
            ...createActiveCall(conversationId, callId),
            status: "pending",
        };

        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => [pendingCall]);
        mockInvokeHandler("get_shine_state", () =>
            createShineState(conversationId, 1, { target_type: "none" }),
        );
        mockInvokeHandler("get_conversation_runtime_state", () =>
            createRuntimeState(conversationId, 1, "idle"),
        );

        const { result } = renderHook(() =>
            useConversationEvents({
                conversationId,
            }),
        );

        await flushEffects();
        await flushEffects();

        expect(result.current.mcpToolCallStates.get(callId)?.status).toBe("pending");
        expect(result.current.activeMcpCallIds.has(callId)).toBe(true);
        expect(result.current.shiningMcpCallId).toBeNull();
        expect(result.current.shiningMessageIds.size).toBe(0);
        expect(result.current.activityFocus).toEqual({ focus_type: "none" });
        expect(result.current.runtimeState?.phase).toBe("idle");
        expect(result.current.runtimeState?.is_running).toBe(false);
    });

    it("clears user-message shine after a final stream error message arrives", async () => {
        const conversationId = 18;
        const userMessageId = 901;
        let runtimeSyncCount = 0;
        let shineSyncCount = 0;

        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
        mockInvokeHandler("get_shine_state", () => {
            shineSyncCount += 1;
            if (shineSyncCount === 1) {
                return createShineState(conversationId, 1, {
                    target_type: "message",
                    message_id: userMessageId,
                    reason: "user_pending",
                }, 5);
            }
            return createShineState(conversationId, 2, { target_type: "none" }, 5);
        });
        mockInvokeHandler("get_conversation_runtime_state", () => {
            runtimeSyncCount += 1;
            if (runtimeSyncCount === 1) {
                return createRuntimeState(conversationId, 1, "user_pending", 5);
            }
            return createRuntimeState(conversationId, 2, "idle", 5);
        });

        const { result } = renderHook(() =>
            useConversationEvents({
                conversationId,
            }),
        );

        await flushEffects();
        await flushEffects();

        expect(result.current.shiningMessageIds.has(userMessageId)).toBe(true);
        expect(result.current.runtimeState?.phase).toBe("user_pending");

        await act(async () => {
            await emit(`conversation_event_${conversationId}`, {
                type: "message_update",
                data: {
                    message_id: 999,
                    message_type: "error",
                    content: "AI stream failed after retries",
                    is_done: true,
                },
            });
        });

        await flushEffects();
        await flushEffects();

        expect(result.current.shiningMessageIds.size).toBe(0);
        expect(result.current.shiningMcpCallId).toBeNull();
        expect(result.current.activityFocus).toEqual({ focus_type: "none" });
        expect(result.current.runtimeState?.phase).toBe("idle");
        expect(result.current.runtimeState?.is_running).toBe(false);
    });

    it("delivers Butler error add and update events to message callbacks", async () => {
        const conversationId = 732;
        const errorMessageId = 9986;
        const onMessageAdd = vi.fn();
        const onMessageUpdate = vi.fn();
        const onError = vi.fn();

        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
        mockInvokeHandler("get_shine_state", () =>
            createShineState(conversationId, 1, { target_type: "none" }),
        );
        mockInvokeHandler("get_conversation_runtime_state", () =>
            createRuntimeState(conversationId, 1, "idle"),
        );

        renderHook(() =>
            useConversationEvents({
                conversationId,
                onMessageAdd,
                onMessageUpdate,
                onError,
            }),
        );

        await flushEffects();

        await act(async () => {
            await emit(`conversation_event_${conversationId}`, {
                type: "message_add",
                data: {
                    message_id: errorMessageId,
                    message_type: "error",
                },
            });
            await emit(`conversation_event_${conversationId}`, {
                type: "message_update",
                data: {
                    message_id: errorMessageId,
                    message_type: "error",
                    content: "No available providers",
                    is_done: true,
                },
            });
        });

        await flushEffects();

        expect(onMessageAdd).toHaveBeenCalledWith({
            message_id: errorMessageId,
            message_type: "error",
        });
        expect(onMessageUpdate).toHaveBeenCalledWith(expect.objectContaining({
            message_id: errorMessageId,
            message_type: "error",
            content: "No available providers",
            is_done: true,
        }));
        expect(onError).toHaveBeenCalledWith("No available providers");
    });

    it("should report an empty completion only when there is no response, reasoning or plan", async () => {
        const onEmptyResponse = vi.fn();
        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
        mockInvokeHandler("get_shine_state", () => createShineState(19, 1, { target_type: "none" }, 6));
        mockInvokeHandler("get_conversation_runtime_state", () => createRuntimeState(19, 1, "idle", 6));
        renderHook(() => useConversationEvents({ conversationId: 19, onEmptyResponse }));
        await flushEffects();
        const complete = async (flags: Record<string, boolean>) => {
            await act(async () => {
                await emit("conversation_event_19", {
                    type: "stream_complete",
                    data: { conversation_id: 19, has_response: false, has_reasoning: false, ...flags },
                });
            });
        };
        await complete({ has_plan: true });
        await complete({ has_reasoning: true });
        await complete({ has_response: true });
        expect(onEmptyResponse).not.toHaveBeenCalled();
        await complete({});
        expect(onEmptyResponse).toHaveBeenCalledTimes(1);
    });

    it("clears user-message shine when stream_complete syncs the final idle state", async () => {
        const conversationId = 19;
        const userMessageId = 902;
        let runtimeSyncCount = 0;
        let shineSyncCount = 0;

        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
        mockInvokeHandler("get_shine_state", () => {
            shineSyncCount += 1;
            if (shineSyncCount === 1) {
                return createShineState(conversationId, 1, {
                    target_type: "message",
                    message_id: userMessageId,
                    reason: "user_pending",
                }, 6);
            }
            return createShineState(conversationId, 2, { target_type: "none" }, 6);
        });
        mockInvokeHandler("get_conversation_runtime_state", () => {
            runtimeSyncCount += 1;
            if (runtimeSyncCount === 1) {
                return createRuntimeState(conversationId, 1, "user_pending", 6);
            }
            return createRuntimeState(conversationId, 2, "idle", 6);
        });

        const { result } = renderHook(() =>
            useConversationEvents({
                conversationId,
            }),
        );

        await flushEffects();
        await flushEffects();

        expect(result.current.shiningMessageIds.has(userMessageId)).toBe(true);
        expect(result.current.activityFocus).toEqual({
            focus_type: "user_pending",
            message_id: userMessageId,
        });

        await act(async () => {
            await emit(`conversation_event_${conversationId}`, {
                type: "stream_complete",
                data: {
                    conversation_id: conversationId,
                    response_message_id: 903,
                    reasoning_message_id: null,
                    has_response: true,
                    has_reasoning: false,
                    response_length: 0,
                    reasoning_length: 0,
                },
            });
        });

        await flushEffects();
        await flushEffects();

        expect(result.current.shiningMessageIds.size).toBe(0);
        expect(result.current.shiningMcpCallId).toBeNull();
        expect(result.current.activityFocus).toEqual({ focus_type: "none" });
        expect(result.current.runtimeState?.phase).toBe("idle");
        expect(result.current.runtimeState?.is_running).toBe(false);
    });

    it("clears optimistic regenerate manual shine when backend goes idle", async () => {
        const conversationId = 21;
        const regenerateMessageId = 910;

        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
        mockInvokeHandler("get_shine_state", () =>
            createShineState(conversationId, 1, { target_type: "none" }, 1),
        );
        mockInvokeHandler("get_conversation_runtime_state", () =>
            createRuntimeState(conversationId, 1, "idle", 1),
        );

        const { result } = renderHook(() =>
            useConversationEvents({
                conversationId,
            }),
        );

        await flushEffects();

        await act(async () => {
            result.current.setManualShineMessage(regenerateMessageId);
        });
        expect(result.current.shiningMessageIds.has(regenerateMessageId)).toBe(true);

        await act(async () => {
            await emit(`conversation_event_${conversationId}`, {
                type: "shine_state_snapshot",
                data: {
                    conversation_id: conversationId,
                    state: createShineState(conversationId, 2, { target_type: "none" }, 1),
                },
            });
        });

        await flushEffects();

        expect(result.current.shiningMessageIds.size).toBe(0);
        expect(result.current.shiningMcpCallId).toBeNull();
    });

    it("hands regenerate manual shine off to backend activity shine", async () => {
        const conversationId = 22;
        const regenerateMessageId = 911;
        const assistantMessageId = 912;

        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
        mockInvokeHandler("get_shine_state", () =>
            createShineState(conversationId, 1, { target_type: "none" }, 2),
        );
        mockInvokeHandler("get_conversation_runtime_state", () =>
            createRuntimeState(conversationId, 1, "idle", 2),
        );

        const { result } = renderHook(() =>
            useConversationEvents({
                conversationId,
            }),
        );

        await flushEffects();

        await act(async () => {
            result.current.setManualShineMessage(regenerateMessageId);
        });
        expect(result.current.shiningMessageIds.has(regenerateMessageId)).toBe(true);

        await act(async () => {
            await emit(`conversation_event_${conversationId}`, {
                type: "shine_state_snapshot",
                data: {
                    conversation_id: conversationId,
                    state: createShineState(
                        conversationId,
                        2,
                        {
                            target_type: "message",
                            message_id: assistantMessageId,
                            reason: "assistant_streaming",
                        },
                        2,
                    ),
                },
            });
        });

        await flushEffects();

        expect(result.current.shiningMessageIds.has(regenerateMessageId)).toBe(false);
        expect(result.current.shiningMessageIds.has(assistantMessageId)).toBe(true);
        expect(result.current.shiningMessageIds.size).toBe(1);
    });

    it("updateShiningMessages clears stuck local shine on error settle", async () => {
        const conversationId = 23;
        const regenerateMessageId = 913;

        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
        mockInvokeHandler("get_shine_state", () =>
            createShineState(conversationId, 1, {
                target_type: "message",
                message_id: regenerateMessageId,
                reason: "user_pending",
            }, 3),
        );
        mockInvokeHandler("get_conversation_runtime_state", () =>
            createRuntimeState(conversationId, 1, "user_pending", 3),
        );

        const { result } = renderHook(() =>
            useConversationEvents({
                conversationId,
            }),
        );

        await flushEffects();
        await flushEffects();

        expect(result.current.shiningMessageIds.has(regenerateMessageId)).toBe(true);

        await act(async () => {
            result.current.updateShiningMessages();
        });

        expect(result.current.shiningMessageIds.size).toBe(0);
        expect(result.current.shiningMcpCallId).toBeNull();
        expect(result.current.activityFocus).toEqual({ focus_type: "none" });
    });
});

describe("useConversationEvents streaming frame batching", () => {
    beforeEach(() => {
        vi.useFakeTimers();
    });

    afterEach(() => {
        clearAllMockHandlers();
        vi.clearAllMocks();
        vi.clearAllTimers();
        vi.useRealTimers();
    });

    it("should not let a queued older frame overwrite an immediate flush when both target one message", async () => {
        const conversationId = 61;
        const messageId = 6101;
        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
        mockInvokeHandler("get_shine_state", () =>
            createShineState(conversationId, 1, { target_type: "none" }));
        mockInvokeHandler("get_conversation_runtime_state", () =>
            createRuntimeState(conversationId, 1, "idle"));

        const { result } = renderHook(() => useConversationEvents({ conversationId }));
        await flushEffects();

        const previewContent =
            'older text\n<!-- MCP_TOOL_CALL_STREAMING:{"tool_name":"preview_code"} -->';

        await act(async () => {
            await emit(`conversation_event_${conversationId}`, {
                type: "message_update",
                data: { message_id: messageId, message_type: "response", content: "older text", is_done: false },
            });
            await emit(`conversation_event_${conversationId}`, {
                type: "message_update",
                data: { message_id: messageId, message_type: "response", content: previewContent, is_done: false },
            });
        });

        await advanceAndFlush(200);

        expect(result.current.streamingMessages.get(messageId)?.content).toBe(previewContent);
    });

    it("should flush batched frames by timer when animation frames are paused", async () => {
        const conversationId = 62;
        const messageId = 6201;
        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
        mockInvokeHandler("get_shine_state", () =>
            createShineState(conversationId, 1, { target_type: "none" }));
        mockInvokeHandler("get_conversation_runtime_state", () =>
            createRuntimeState(conversationId, 1, "idle"));
        vi.stubGlobal("requestAnimationFrame", () => 1);
        vi.stubGlobal("cancelAnimationFrame", () => undefined);

        try {
            const { result } = renderHook(() => useConversationEvents({ conversationId }));
            await flushEffects();

            await act(async () => {
                await emit(`conversation_event_${conversationId}`, {
                    type: "message_update",
                    data: { message_id: messageId, message_type: "response", content: "hidden window token", is_done: false },
                });
            });
            await advanceAndFlush(150);

            expect(result.current.streamingMessages.get(messageId)?.content).toBe("hidden window token");
        } finally {
            vi.unstubAllGlobals();
        }
    });
});

describe("useConversationEvents preview_code flush policy", () => {
    it("flushes preview_code streaming markers immediately", () => {
        expect(
            shouldFlushStreamingMessageImmediately(
                '<!-- MCP_TOOL_CALL_STREAMING:{"tool_name":"preview_code"} -->'
            )
        ).toBe(true);
    });

    it("keeps non-preview streaming markers on transition path", () => {
        expect(
            shouldFlushStreamingMessageImmediately(
                '<!-- MCP_TOOL_CALL_STREAMING:{"tool_name":"demo_tool"} -->'
            )
        ).toBe(false);
        expect(shouldFlushStreamingMessageImmediately("plain text")).toBe(false);
    });
});

describe("useConversationEvents streaming completion handoff (LeaderAI #149)", () => {
    beforeEach(() => {
        vi.useFakeTimers();
        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
        mockInvokeHandler("get_conversation_runtime_state", (args) => createRuntimeState(Number(args?.conversationId), 1, "idle"));
        mockInvokeHandler("get_shine_state", (args) => createShineState(Number(args?.conversationId), 1, { target_type: "none" }));
        mockInvokeHandler("get_acp_session_state", () => null);
    });

    afterEach(() => {
        clearAllMockHandlers();
        vi.clearAllMocks();
        vi.clearAllTimers();
        vi.useRealTimers();
    });

    it.each([false, true])("should hand off displayed response and reasoning when stream completes (same batch: %s)", async (sameBatch) => {
        const conversationId = 14903;
        const onMessageUpdate = vi.fn();
        const { result } = renderHook(() => useConversationEvents({ conversationId, onMessageUpdate }));
        await flushEffects();
        const complete = () => emit(`conversation_event_${conversationId}`, {
            type: "stream_complete",
            data: { conversation_id: conversationId, response_message_id: 31, reasoning_message_id: 32 },
        });
        for (const [messageId, messageType, content] of [[31, "response", "完整回复。"], [32, "reasoning", "完整思考。"]] as const) {
            await act(async () => {
                await emit(`conversation_event_${conversationId}`, {
                    type: "message_update",
                    data: { message_id: messageId, message_type: messageType, content, is_done: false },
                });
            });
        }
        await act(async () => {
            vi.advanceTimersByTime(120);
            if (sameBatch) await complete();
        });
        if (!sameBatch) {
            expect(result.current.streamingMessages.get(31)?.content).toBe("完整回复。");
            await act(async () => { await complete(); });
        }
        for (const [messageId, content] of [[31, "完整回复。"], [32, "完整思考。"]] as const) {
            expect(onMessageUpdate).toHaveBeenCalledWith(expect.objectContaining({ message_id: messageId, content, is_done: true }));
        }
        expect(result.current.streamingMessages.size).toBe(0);
    });

    it("should preserve a displayed short tail when the done event carries an older prefix", async () => {
        const conversationId = 14906;
        const onMessageUpdate = vi.fn();
        const { result } = renderHook(() => useConversationEvents({ conversationId, onMessageUpdate }));
        await flushEffects();
        await act(async () => {
            await emit(`conversation_event_${conversationId}`, {
                type: "message_update", data: { message_id: 61, message_type: "response", content: "Hello world!", is_done: false },
            });
        });
        await advanceAndFlush(120);
        await act(async () => {
            await emit(`conversation_event_${conversationId}`, {
                type: "message_update", data: { message_id: 61, message_type: "response", content: "Hello wor", is_done: true },
            });
        });
        expect(result.current.streamingMessages.get(61)?.content).toBe("Hello world!");
        expect(onMessageUpdate).toHaveBeenLastCalledWith(expect.objectContaining({ content: "Hello world!", is_done: true }));
    });

    it("should isolate consecutive replies and navigation when completion occurs around a conversation switch", async () => {
        const onMessageUpdate = vi.fn();
        const { result, rerender } = renderHook(({ conversationId }) => useConversationEvents({ conversationId, onMessageUpdate }), {
            initialProps: { conversationId: 14904 },
        });
        await flushEffects();
        for (const id of [41, 42]) {
            await act(async () => {
                await emit("conversation_event_14904", {
                    type: "message_update", data: { message_id: id, message_type: "response", content: `reply ${id}!`, is_done: false },
                });
            });
            await advanceAndFlush(120);
            await act(async () => {
                await emit("conversation_event_14904", { type: "stream_complete", data: { conversation_id: 14904, response_message_id: id } });
            });
            expect(onMessageUpdate).toHaveBeenCalledWith(expect.objectContaining({ message_id: id, content: `reply ${id}!`, is_done: true }));
        }
        await act(async () => {
            await emit("conversation_event_14904", {
                type: "message_update", data: { message_id: 43, message_type: "response", content: "old pending", is_done: false },
            });
        });
        rerender({ conversationId: 14905 });
        await flushEffects();
        onMessageUpdate.mockClear();
        await advanceAndFlush(120);
        await act(async () => {
            await emit("conversation_event_14904", { type: "stream_complete", data: { conversation_id: 14904 } });
            await emit("conversation_event_14905", { type: "stream_complete", data: { conversation_id: 14905 } });
        });
        expect(onMessageUpdate).not.toHaveBeenCalled();
        expect(result.current.streamingMessages.size).toBe(0);
    });

    it("consumes a short final pending throttle chunk when is_done arrives before rAF flush", async () => {
        const conversationId = 14901;
        const messageId = 149001;
        mockInvokeHandler("get_shine_state", () =>
            createShineState(conversationId, 1, { target_type: "none" }));
        mockInvokeHandler("get_conversation_runtime_state", () =>
            createRuntimeState(conversationId, 1, "idle"));

        const onMessageUpdate = vi.fn();
        const { result } = renderHook(() =>
            useConversationEvents({ conversationId, onMessageUpdate }),
        );
        await flushEffects();

        // Pause rAF so the short final chunk stays queued in the throttle map.
        vi.stubGlobal("requestAnimationFrame", () => 1);
        vi.stubGlobal("cancelAnimationFrame", () => undefined);

        try {
            await act(async () => {
                await emit(`conversation_event_${conversationId}`, {
                    type: "message_update",
                    data: {
                        message_id: messageId,
                        message_type: "response",
                        content: "Hello wor",
                        is_done: false,
                    },
                });
            });
            // Let the 100ms fallback flush the first frame.
            await advanceAndFlush(120);

            await act(async () => {
                await emit(`conversation_event_${conversationId}`, {
                    type: "message_update",
                    data: {
                        message_id: messageId,
                        message_type: "response",
                        content: "Hello world!",
                        is_done: false,
                    },
                });
            });
            // Do NOT advance timers — leave the short final chunk pending.

            await act(async () => {
                await emit(`conversation_event_${conversationId}`, {
                    type: "message_update",
                    data: {
                        message_id: messageId,
                        message_type: "response",
                        // Simulate a completion payload that raced without the short tail.
                        content: "Hello wor",
                        is_done: true,
                    },
                });
            });
            await flushEffects();

            expect(result.current.streamingMessages.get(messageId)?.content).toBe("Hello world!");
            expect(result.current.streamingMessages.get(messageId)?.is_done).toBe(true);
            expect(onMessageUpdate).toHaveBeenCalledWith(
                expect.objectContaining({
                    message_id: messageId,
                    content: "Hello world!",
                    is_done: true,
                }),
            );
        } finally {
            vi.unstubAllGlobals();
        }
    });

    it("flushes pending throttle frames into onMessageUpdate before stream_complete clears overlay", async () => {
        const conversationId = 14902;
        const messageId = 149002;
        mockInvokeHandler("get_shine_state", () =>
            createShineState(conversationId, 1, { target_type: "none" }));
        mockInvokeHandler("get_conversation_runtime_state", () =>
            createRuntimeState(conversationId, 1, "idle"));

        const onMessageUpdate = vi.fn();
        const { result } = renderHook(() =>
            useConversationEvents({ conversationId, onMessageUpdate }),
        );
        await flushEffects();

        vi.stubGlobal("requestAnimationFrame", () => 1);
        vi.stubGlobal("cancelAnimationFrame", () => undefined);

        try {
            await act(async () => {
                await emit(`conversation_event_${conversationId}`, {
                    type: "message_update",
                    data: {
                        message_id: messageId,
                        message_type: "response",
                        content: "partial answer",
                        is_done: false,
                    },
                });
            });
            await advanceAndFlush(120);

            await act(async () => {
                await emit(`conversation_event_${conversationId}`, {
                    type: "message_update",
                    data: {
                        message_id: messageId,
                        message_type: "response",
                        content: "partial answer!",
                        is_done: false,
                    },
                });
            });

            await act(async () => {
                await emit(`conversation_event_${conversationId}`, {
                    type: "stream_complete",
                    data: {
                        conversation_id: conversationId,
                        response_message_id: messageId,
                        reasoning_message_id: null,
                        has_response: true,
                        has_reasoning: false,
                        response_length: "partial answer!".length,
                        reasoning_length: 0,
                    },
                });
            });
            await flushEffects();

            expect(onMessageUpdate).toHaveBeenCalledWith(
                expect.objectContaining({
                    message_id: messageId,
                    content: "partial answer!",
                    is_done: true,
                }),
            );
            // Overlay is cleared after handoff when no MCP is active.
            expect(result.current.streamingMessages.size).toBe(0);
        } finally {
            vi.unstubAllGlobals();
        }
    });
});


describe("useConversationEvents send motion gate", () => {
    afterEach(() => {
        clearAllMockHandlers();
        vi.clearAllMocks();
    });

    const mockSyncState = (conversationId: number) => {
        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
        mockInvokeHandler("get_shine_state", () => createShineState(conversationId, 1, { target_type: "none" }));
        mockInvokeHandler("get_conversation_runtime_state", () => createRuntimeState(conversationId, 1, "idle"));
    };

    it("should replay events that arrive during the send motion in order once it ends", async () => {
        const conversationId = 841;
        mockSyncState(conversationId);
        const delivered: string[] = [];
        renderHook(() => useConversationEvents({
            conversationId,
            onMessageAdd: (data) => delivered.push(`add:${data.message_id}`),
            onMessageUpdate: (event) => delivered.push(`update:${event.message_id}`),
        }));
        await flushEffects();

        const release = holdForSendMotion();
        await act(async () => {
            await emit(`conversation_event_${conversationId}`, { type: "message_add", data: { message_id: 55, message_type: "user" } });
            await emit(`conversation_event_${conversationId}`, {
                type: "message_update", data: { message_id: 55, message_type: "user", content: "同一条", is_done: true },
            });
        });
        await flushEffects();
        expect(delivered).toEqual([]);

        release();
        await flushEffects();
        expect(delivered).toEqual(["add:55", "update:55"]);
    });

    it("should drop deferred events of a conversation that is no longer shown", async () => {
        mockSyncState(842);
        const onMessageAdd = vi.fn();
        const { rerender } = renderHook(({ conversationId }) => useConversationEvents({ conversationId, onMessageAdd }), {
            initialProps: { conversationId: 842 },
        });
        await flushEffects();

        const release = holdForSendMotion();
        await act(async () => {
            await emit("conversation_event_842", { type: "message_add", data: { message_id: 56, message_type: "user" } });
        });
        rerender({ conversationId: 843 });
        await flushEffects();
        release();
        await flushEffects();
        expect(onMessageAdd).not.toHaveBeenCalled();
    });
});
