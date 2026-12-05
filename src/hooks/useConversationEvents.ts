import { useCallback, useEffect, useMemo, useRef, useState, startTransition } from "react";
import type { Dispatch, SetStateAction } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { afterSendMotion } from "@/components/conversation/sendMotion";
import {
    StreamEvent,
    ConversationEvent,
    MessageAddEvent,
    MessageUpdateEvent,
    MessageTypeEndEvent,
    GroupMergeEvent,
    MCPToolCallUpdateEvent,
    AgentActivityEvent,
    ConversationCancelEvent,
    StreamCompleteEvent,
    ActivityFocusChangeEvent,
    ActivityFocus,
    ConversationRuntimeState,
    RuntimeStateSnapshotEvent,
    ConversationShineState,
    ShineStateSnapshotEvent,
    AcpConversationSessionState,
    AcpSessionStateSnapshotEvent,
    QueuedConversationMessage,
} from "../data/Conversation";
import { MCPToolCall } from "@/data/MCPToolCall";
import { parseDatabaseTime } from "@/utils/messageOrdering";
import { messageContainsPreviewCode } from "@/utils/previewCodeDetection";
import { noteToolReview } from "@/hooks/toolReviewStore";
import { invalidateMcpToolCall } from "@/services/conversationResourceCache";
import {
    fetchMcpToolCallsByConversation,
    getCachedMcpToolCalls,
    invalidateConversationMcpToolCalls,
} from "@/services/conversationSnapshotCache";
import { useMobileResume } from "./useMobileResume";
import { finalizeStreamingEventWithPending } from "@/utils/streamingOverlayHandoff";

export interface UseConversationEventsOptions {
    conversationId: string | number;
    onMessageAdd?: (messageData: MessageAddEvent) => void;
    onMessageUpdate?: (streamEvent: StreamEvent) => void;
    onGroupMerge?: (groupMergeData: GroupMergeEvent) => void;
    onMCPToolCallUpdate?: (mcpUpdateData: MCPToolCallUpdateEvent) => void;
    onConversationCancel?: (
        cancelData: ConversationCancelEvent,
        streamingSnapshot: ReadonlyMap<number, StreamEvent>
    ) => void;
    onAiResponseStart?: () => void;
    onAiResponseComplete?: () => void;
    onError?: (errorMessage: string) => void;
    onQueuedMessageAdd?: (message: QueuedConversationMessage) => void;
    onQueuedMessageUpdate?: (message: QueuedConversationMessage) => void;
    onQueuedMessageRemove?: (payload: { id: number; conversation_id: number }) => void;
}

const MCP_POLL_BASE_INTERVAL_MS = 1200;
const MCP_POLL_RETRY_INTERVAL_MS = 2000;
const MCP_POLL_MAX_INTERVAL_MS = 3000;

type McpRefreshResult = "success" | "failed" | "stale";

export function shouldFlushStreamingMessageImmediately(content: string): boolean {
    return content.includes("MCP_TOOL_CALL_STREAMING")
        && messageContainsPreviewCode(content);
}

export function normalizeAcpSessionState(state: any): AcpConversationSessionState | null {
    if (!state) {
        return null;
    }

    const promptCapabilities = state.prompt_capabilities ?? state.promptCapabilities ?? {};
    const configOptions = state.config_options ?? state.configOptions ?? [];
    const availableCommands = state.available_commands ?? state.availableCommands ?? [];

    return {
        ...state,
        conversation_id: state.conversation_id ?? state.conversationId,
        agent_kind: state.agent_kind ?? state.agentKind ?? "acp",
        agent_capabilities: state.agent_capabilities ?? state.agentCapabilities ?? null,
        session_id: state.session_id ?? state.sessionId ?? null,
        updated_at: state.updated_at ?? state.updatedAt ?? null,
        load_session_supported: state.load_session_supported ?? state.loadSessionSupported,
        session_resume_supported: state.session_resume_supported ?? state.sessionResumeSupported,
        restored_session_method: state.restored_session_method ?? state.restoredSessionMethod ?? null,
        connection_event_id: state.connection_event_id ?? state.connectionEventId ?? null,
        permission_mode: state.permission_mode ?? state.permissionMode ?? null,
        collaboration_mode: state.collaboration_mode ?? state.collaborationMode ?? null,
        prompt_capabilities: {
            image: Boolean(promptCapabilities.image),
            audio: Boolean(promptCapabilities.audio),
            embedded_context: Boolean(
                promptCapabilities.embedded_context ?? promptCapabilities.embeddedContext
            ),
        },
        current_mode_id: state.current_mode_id ?? state.currentModeId ?? null,
        modes: state.modes ?? [],
        config_options: configOptions.map((option: any) => ({
            ...option,
            current_value: option.current_value ?? option.currentValue ?? "",
            options: (option.options ?? []).map((choice: any) => ({
                ...choice,
                group_name: choice.group_name ?? choice.groupName ?? null,
            })),
        })),
        plan: state.plan ?? [],
        plan_explanation: state.plan_explanation ?? state.planExplanation ?? null,
        available_commands: availableCommands.map((command: any) => ({
            ...command,
            input_hint: command.input_hint ?? command.inputHint ?? null,
        })),
        has_active_prompt: state.has_active_prompt ?? state.hasActivePrompt ?? state.is_busy ?? false,
        context_tokens_used: state.context_tokens_used ?? state.contextTokensUsed ?? null,
        context_window_size: state.context_window_size ?? state.contextWindowSize ?? null,
        session_cost_amount: state.session_cost_amount ?? state.sessionCostAmount ?? null,
        session_cost_currency: state.session_cost_currency ?? state.sessionCostCurrency ?? null,
    };
}

export function useConversationEvents(options: UseConversationEventsOptions) {
    // 流式消息状态管理，存储正在流式传输的消息
    const [streamingMessages, setStreamingMessages] = useState<
        Map<number, StreamEvent>
    >(new Map());

    // ShineBorder 动画状态管理
    const [activityShiningMessageIds, setActivityShiningMessageIds] = useState<Set<number>>(
        new Set(),
    );
    const [manualShiningMessageIds, setManualShiningMessageIds] = useState<Set<number>>(
        new Set(),
    );

    // MCP工具调用状态管理
    const [mcpToolCallStates, setMCPToolCallStates] = useState<
        Map<number, MCPToolCallUpdateEvent>
    >(new Map());
    const [agentActivities, setAgentActivities] = useState<Map<string, AgentActivityEvent>>(new Map());

    useEffect(() => {
        setAgentActivities(new Map());
    }, [options.conversationId]);

    // 活跃的 MCP 工具调用 ID 集合（正在执行的）
    const [activeMcpCallIds, setActiveMcpCallIds] = useState<Set<number>>(
        new Set(),
    );

    // 正在输出的 assistant 消息 ID 集合
    const [streamingAssistantMessageIds, setStreamingAssistantMessageIds] = useState<Set<number>>(
        new Set(),
    );

    // 等待回复的用户消息 ID（只有一个）
    const [pendingUserMessageId, setPendingUserMessageId] = useState<number | null>(null);

    // 活动焦点状态 - 由后端统一管理，优先使用这个状态来控制闪亮边框
    const [activityFocus, setActivityFocus] = useState<ActivityFocus>({ focus_type: 'none' });
    const [runtimeState, setRuntimeState] = useState<ConversationRuntimeState | null>(null);
    const [shineState, setShineState] = useState<ConversationShineState | null>(null);
    const [acpSessionState, setAcpSessionState] = useState<AcpConversationSessionState | null>(null);
    const [shiningMcpCallId, setShiningMcpCallId] = useState<number | null>(null);
    const streamingMessagesRef = useRef<Map<number, StreamEvent>>(new Map());

    const shiningMessageIds = useMemo(() => {
        if (manualShiningMessageIds.size === 0) {
            return activityShiningMessageIds;
        }
        if (activityShiningMessageIds.size === 0) {
            return manualShiningMessageIds;
        }
        return new Set([...activityShiningMessageIds, ...manualShiningMessageIds]);
    }, [activityShiningMessageIds, manualShiningMessageIds]);

    // 事件监听取消订阅引用
    const unsubscribeRef = useRef<Promise<() => void> | null>(null);
    const hasUnsubscribedRef = useRef<boolean>(false);
    const runtimeSyncRequestIdRef = useRef<number>(0);
    const runtimeVersionRef = useRef<{ epoch: number; revision: number }>({
        epoch: -1,
        revision: -1,
    });
    const shineSyncRequestIdRef = useRef<number>(0);
    const acpSessionSyncRequestIdRef = useRef<number>(0);
    const shineVersionRef = useRef<{ epoch: number; revision: number }>({
        epoch: -1,
        revision: -1,
    });
    const hasSyncedAfterMessageAddRef = useRef<boolean>(false);
    const mcpPollTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
    const mcpPollGenerationRef = useRef<number>(0);
    const mcpPollInFlightRef = useRef<boolean>(false);
    const mcpPollBackoffMsRef = useRef<number>(MCP_POLL_BASE_INTERVAL_MS);
    const activeMcpCallIdsRef = useRef<Set<number>>(new Set());
    const mcpCompletionSyncTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
    const idleStateCleanupTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
    const isUnmountedRef = useRef<boolean>(false);

    // 使用 ref 存储最新的回调函数，避免依赖项变化
    const callbacksRef = useRef(options);
    /** Events deferred past a send motion run with the latest handler, for the conversation still listened to. */
    const handleConversationEventRef = useRef<(event: any) => void>(() => {});
    const listeningConversationRef = useRef<number | null>(null);

    // 使用 ref 存储最新的 functionMap，避免频繁变化
    const functionMapRef = useRef<Map<number, any>>(new Map());

    // 更新 ref 中的回调函数
    useEffect(() => {
        callbacksRef.current = options;
    }, [options]);

    const updateStreamingMessagesState = useCallback(
        (
            nextState:
                | Map<number, StreamEvent>
                | ((prev: Map<number, StreamEvent>) => Map<number, StreamEvent>)
        ) => {
            // Event handlers must see the latest frame even before React commits a
            // transition. stream_complete can arrive in the same event batch.
            const resolvedState = typeof nextState === "function"
                ? nextState(streamingMessagesRef.current)
                : nextState;
            streamingMessagesRef.current = resolvedState;
            setStreamingMessages(resolvedState);
        },
        []
    );
    const pendingStreamingFramesRef = useRef<Map<number, StreamEvent>>(new Map());
    const streamingFrameRef = useRef<number | null>(null);
    const streamingFallbackTimerRef = useRef<number | null>(null);
    const streamingEpochRef = useRef(0);

    const cancelScheduledStreamingFlush = useCallback(() => {
        if (streamingFrameRef.current !== null) {
            cancelAnimationFrame(streamingFrameRef.current);
            streamingFrameRef.current = null;
        }
        if (streamingFallbackTimerRef.current !== null) {
            window.clearTimeout(streamingFallbackTimerRef.current);
            streamingFallbackTimerRef.current = null;
        }
    }, []);

    const discardPendingStreamingUpdates = useCallback(() => {
        streamingEpochRef.current += 1;
        pendingStreamingFramesRef.current.clear();
        cancelScheduledStreamingFlush();
    }, [cancelScheduledStreamingFlush]);

    useEffect(() => discardPendingStreamingUpdates, [discardPendingStreamingUpdates]);

    const scheduleStreamingUpdate = useCallback((streamEvent: StreamEvent) => {
        pendingStreamingFramesRef.current.set(streamEvent.message_id, streamEvent);
        if (streamingFrameRef.current !== null || streamingFallbackTimerRef.current !== null) {
            return;
        }
        const epoch = streamingEpochRef.current;
        const flush = () => {
            cancelScheduledStreamingFlush();
            if (epoch !== streamingEpochRef.current) {
                return;
            }
            const events = Array.from(pendingStreamingFramesRef.current.values());
            pendingStreamingFramesRef.current.clear();
            if (events.length === 0) {
                return;
            }
            startTransition(() => {
                updateStreamingMessagesState((prev) => {
                    let changed = false;
                    const next = new Map(prev);
                    for (const event of events) {
                        const current = next.get(event.message_id);
                        if (current?.is_done) {
                            continue;
                        }
                        if (current?.content === event.content && current.is_done === event.is_done && current.message_type === event.message_type) {
                            continue;
                        }
                        next.set(event.message_id, event);
                        changed = true;
                    }
                    return changed ? next : prev;
                });
            });
        };
        streamingFrameRef.current = requestAnimationFrame(flush);
        // 窗口隐藏时 rAF 会暂停，定时器兜底，避免后台窗口的流式内容冻结。
        streamingFallbackTimerRef.current = window.setTimeout(flush, 100);
    }, [cancelScheduledStreamingFlush, updateStreamingMessagesState]);

    const stopMcpCompensationPolling = useCallback((reason: string) => {
        if (mcpPollTimerRef.current) {
            clearTimeout(mcpPollTimerRef.current);
            mcpPollTimerRef.current = null;
        }
        mcpPollInFlightRef.current = false;
        mcpPollBackoffMsRef.current = MCP_POLL_BASE_INTERVAL_MS;
        console.log(`[MCP] stop compensation polling: ${reason}`);
    }, []);

    const stopMcpCompletionSync = useCallback((reason: string) => {
        if (mcpCompletionSyncTimerRef.current) {
            clearTimeout(mcpCompletionSyncTimerRef.current);
            mcpCompletionSyncTimerRef.current = null;
        }
        console.log(`[MCP] stop completion sync: ${reason}`);
    }, []);

    const invalidateMcpCompensationPolling = useCallback((reason: string) => {
        mcpPollGenerationRef.current += 1;
        stopMcpCompensationPolling(reason);
        stopMcpCompletionSync(reason);
    }, [stopMcpCompensationPolling, stopMcpCompletionSync]);

    const cancelIdleTransientReset = useCallback(() => {
        if (idleStateCleanupTimerRef.current) {
            clearTimeout(idleStateCleanupTimerRef.current);
            idleStateCleanupTimerRef.current = null;
        }
    }, []);

    const deriveActivityFocusFromShine = useCallback(
        (state: ConversationShineState): ActivityFocus => {
            const target = state.primary_target;
            switch (target.target_type) {
                case "message":
                    if (target.reason === "user_pending") {
                        return { focus_type: "user_pending", message_id: target.message_id };
                    }
                    return { focus_type: "assistant_streaming", message_id: target.message_id };
                case "mcp_call":
                    return { focus_type: "mcp_executing", call_id: target.call_id };
                case "none":
                default:
                    return { focus_type: "none" };
            }
        },
        []
    );

    const applyRuntimeState = useCallback((state: ConversationRuntimeState) => {
        const current = runtimeVersionRef.current;
        const isStale =
            state.epoch < current.epoch ||
            (state.epoch === current.epoch && state.revision <= current.revision);
        if (isStale) {
            return;
        }

        runtimeVersionRef.current = { epoch: state.epoch, revision: state.revision };
        setRuntimeState(state);
    }, []);

    const resetIdleTransientState = useCallback(
        (reason: string, expectedVersion: { epoch: number; revision: number }) => {
            cancelIdleTransientReset();
            idleStateCleanupTimerRef.current = setTimeout(() => {
                idleStateCleanupTimerRef.current = null;
                if (isUnmountedRef.current) {
                    return;
                }

                const currentVersion = shineVersionRef.current;
                if (
                    currentVersion.epoch !== expectedVersion.epoch ||
                    currentVersion.revision !== expectedVersion.revision
                ) {
                    return;
                }

                stopMcpCompensationPolling(reason);
                const clearedActiveSet = new Set<number>();
                activeMcpCallIdsRef.current = clearedActiveSet;
                setActiveMcpCallIds(clearedActiveSet);
                setPendingUserMessageId(null);
                setStreamingAssistantMessageIds(new Set());
            }, 400);
        },
        [cancelIdleTransientReset, stopMcpCompensationPolling]
    );

    const applyShineState = useCallback(
        (state: ConversationShineState) => {
            const current = shineVersionRef.current;
            const isStale =
                state.epoch < current.epoch ||
                (state.epoch === current.epoch && state.revision <= current.revision);
            if (isStale) {
                return;
            }

            shineVersionRef.current = { epoch: state.epoch, revision: state.revision };
            setShineState(state);
            setActivityFocus(deriveActivityFocusFromShine(state));

            switch (state.primary_target.target_type) {
                case "message":
                    cancelIdleTransientReset();
                    // Backend activity took over — drop optimistic regenerate / scroll manual shine.
                    setManualShiningMessageIds(new Set());
                    setActivityShiningMessageIds(new Set([state.primary_target.message_id]));
                    setShiningMcpCallId(null);
                    break;
                case "mcp_call":
                    cancelIdleTransientReset();
                    setManualShiningMessageIds(new Set());
                    setActivityShiningMessageIds(new Set());
                    setShiningMcpCallId(state.primary_target.call_id);
                    break;
                case "none":
                default:
                    // Generation stopped: never leave optimistic manual shine behind.
                    setManualShiningMessageIds(new Set());
                    setActivityShiningMessageIds(new Set());
                    setShiningMcpCallId(null);
                    resetIdleTransientState("shine state is none", {
                        epoch: state.epoch,
                        revision: state.revision,
                    });
                    break;
            }
        },
        [deriveActivityFocusFromShine, resetIdleTransientState, cancelIdleTransientReset]
    );

    const setShiningMessageIds = useCallback<Dispatch<SetStateAction<Set<number>>>>(
        (nextState) => {
            setManualShiningMessageIds((prev) => {
                const resolvedState =
                    typeof nextState === "function"
                        ? nextState(prev)
                        : nextState;
                return new Set(resolvedState);
            });
        },
        []
    );

    useEffect(() => {
        activeMcpCallIdsRef.current = activeMcpCallIds;
    }, [activeMcpCallIds]);

    // 主动从后端同步当前闪亮状态，避免在监听尚未建立时丢失状态
    const syncShineState = useCallback((conversationIdNum: number) => {
        if (!conversationIdNum || Number.isNaN(conversationIdNum)) {
            return;
        }

        const requestId = shineSyncRequestIdRef.current + 1;
        shineSyncRequestIdRef.current = requestId;

        invoke<ConversationShineState>("get_shine_state", { conversationId: conversationIdNum })
            .then((state) => {
                if (shineSyncRequestIdRef.current !== requestId) return;
                console.log("[ShineState] Synced state from backend:", state);
                applyShineState(state);
            })
            .catch((error) => {
                if (shineSyncRequestIdRef.current !== requestId) return;
                console.warn("[ShineState] Failed to sync state", error);
            });
    }, [applyShineState]);

    // 主动从后端同步当前运行状态，避免在监听尚未建立时丢失状态
    const syncRuntimeState = useCallback((conversationIdNum: number) => {
        if (!conversationIdNum || Number.isNaN(conversationIdNum)) {
            return;
        }

        const requestId = runtimeSyncRequestIdRef.current + 1;
        runtimeSyncRequestIdRef.current = requestId;

        invoke<ConversationRuntimeState>("get_conversation_runtime_state", { conversationId: conversationIdNum })
            .then((state) => {
                if (runtimeSyncRequestIdRef.current !== requestId) return;
                console.log("[RuntimeState] Synced state from backend:", state);
                applyRuntimeState(state);
            })
            .catch((error) => {
                if (runtimeSyncRequestIdRef.current !== requestId) return;
                console.warn("[RuntimeState] Failed to sync state", error);
            });
    }, [applyRuntimeState]);

    const syncAcpSessionState = useCallback((conversationIdNum: number) => {
        if (!conversationIdNum || Number.isNaN(conversationIdNum)) {
            return;
        }

        const requestId = acpSessionSyncRequestIdRef.current + 1;
        acpSessionSyncRequestIdRef.current = requestId;

        invoke<AcpConversationSessionState | null>("get_acp_session_state", {
            conversationId: conversationIdNum,
        })
            .then((state) => {
                if (acpSessionSyncRequestIdRef.current !== requestId) return;
                setAcpSessionState(normalizeAcpSessionState(state));
            })
            .catch((error) => {
                if (acpSessionSyncRequestIdRef.current !== requestId) return;
                console.warn("[ACP] Failed to sync session state", error);
                setAcpSessionState(null);
            });
    }, []);

    const applyMcpToolCalls = useCallback((calls: MCPToolCall[]) => {
        const stateMap = new Map<number, MCPToolCallUpdateEvent>();
        const activeSet = new Set<number>();

        calls.forEach((call) => {
            const update: MCPToolCallUpdateEvent = {
                call_id: call.id,
                conversation_id: call.conversation_id,
                message_id: call.assistant_message_id ?? call.message_id,
                status: call.status,
                llm_call_id: call.llm_call_id,
                server_name: call.server_name,
                tool_name: call.tool_name,
                parameters: call.parameters,
                result: call.result,
                error: call.error,
                started_time: call.started_time || call.created_time ? parseDatabaseTime(call.started_time || call.created_time) : undefined,
                finished_time: call.finished_time ? parseDatabaseTime(call.finished_time) : undefined,
            };
            stateMap.set(call.id, update);
            if (call.status === "executing" || call.status === "pending") {
                activeSet.add(call.id);
            }
        });

        console.log(
            `[MCP] applyMcpToolCalls -> total=${calls.length}, active=${activeSet.size}`,
            { ids: calls.map((c) => c.id) },
        );
        activeMcpCallIdsRef.current = activeSet;
        setMCPToolCallStates(stateMap);
        setActiveMcpCallIds(activeSet);
    }, []);

    const refreshMcpToolCalls = useCallback(
        async (
            cancelRef?: { cancelled: boolean },
            conversationIdOverride?: number,
            generationGuard?: number,
        ): Promise<McpRefreshResult> => {
            const conversationIdNum = conversationIdOverride ?? Number(options.conversationId);
            if (!conversationIdNum || Number.isNaN(conversationIdNum)) {
                return "stale";
            }

            try {
                const calls = await fetchMcpToolCallsByConversation(conversationIdNum, {
                    force: generationGuard !== undefined,
                });

                if (
                    cancelRef?.cancelled ||
                    isUnmountedRef.current ||
                    (generationGuard !== undefined &&
                        generationGuard !== mcpPollGenerationRef.current)
                ) {
                    return "stale";
                }

                console.log(
                    `[MCP] refreshMcpToolCalls success for conversation ${conversationIdNum}`,
                    { callIds: calls.map((c) => c.id), statuses: calls.map((c) => c.status) },
                );
                applyMcpToolCalls(calls);
                return "success";
            } catch (error) {
                if (
                    cancelRef?.cancelled ||
                    isUnmountedRef.current ||
                    (generationGuard !== undefined &&
                        generationGuard !== mcpPollGenerationRef.current)
                ) {
                    return "stale";
                }
                console.warn("Failed to preload MCP tool calls", error);
                return "failed";
            }
        },
        [options.conversationId, applyMcpToolCalls],
    );

    const scheduleMcpCompletionSync = useCallback(
        (conversationIdNum: number, attempt = 0, generation = mcpPollGenerationRef.current) => {
            if (
                !conversationIdNum ||
                Number.isNaN(conversationIdNum) ||
                isUnmountedRef.current ||
                generation !== mcpPollGenerationRef.current
            ) {
                return;
            }

            if (mcpCompletionSyncTimerRef.current) {
                clearTimeout(mcpCompletionSyncTimerRef.current);
            }

            const delayMs = attempt === 0 ? 180 : attempt === 1 ? 500 : 1200;
            mcpCompletionSyncTimerRef.current = setTimeout(() => {
                mcpCompletionSyncTimerRef.current = null;

                if (
                    isUnmountedRef.current ||
                    generation !== mcpPollGenerationRef.current
                ) {
                    return;
                }

                syncRuntimeState(conversationIdNum);
                syncShineState(conversationIdNum);

                if (attempt < 2) {
                    scheduleMcpCompletionSync(conversationIdNum, attempt + 1, generation);
                }
            }, delayMs);
        },
        [syncRuntimeState, syncShineState],
    );

    const scheduleMcpCompensationPoll = useCallback(
        (delayMs: number, conversationIdNum: number, generation: number) => {
            if (isUnmountedRef.current || generation !== mcpPollGenerationRef.current) {
                return;
            }

            if (mcpPollTimerRef.current) {
                clearTimeout(mcpPollTimerRef.current);
            }

            mcpPollTimerRef.current = setTimeout(() => {
                void (async () => {
                    mcpPollTimerRef.current = null;

                    if (isUnmountedRef.current || generation !== mcpPollGenerationRef.current) {
                        return;
                    }

                    if (mcpPollInFlightRef.current) {
                        scheduleMcpCompensationPoll(delayMs, conversationIdNum, generation);
                        return;
                    }

                    mcpPollInFlightRef.current = true;
                    const refreshResult = await refreshMcpToolCalls(
                        undefined,
                        conversationIdNum,
                        generation,
                    );
                    mcpPollInFlightRef.current = false;

                    if (isUnmountedRef.current || generation !== mcpPollGenerationRef.current) {
                        return;
                    }
                    if (refreshResult === "stale") {
                        return;
                    }

                    if (activeMcpCallIdsRef.current.size === 0) {
                        scheduleMcpCompletionSync(conversationIdNum, 0, generation);
                        stopMcpCompensationPolling("all active calls completed");
                        return;
                    }

                    const nextDelay = refreshResult === "success"
                        ? MCP_POLL_BASE_INTERVAL_MS
                        : mcpPollBackoffMsRef.current <= MCP_POLL_BASE_INTERVAL_MS
                            ? MCP_POLL_RETRY_INTERVAL_MS
                            : MCP_POLL_MAX_INTERVAL_MS;
                    mcpPollBackoffMsRef.current = nextDelay;
                    scheduleMcpCompensationPoll(nextDelay, conversationIdNum, generation);
                })();
            }, delayMs);
        },
        [refreshMcpToolCalls, scheduleMcpCompletionSync, stopMcpCompensationPolling],
    );

    useEffect(() => {
        const conversationIdNum = Number(options.conversationId);
        if (!conversationIdNum || Number.isNaN(conversationIdNum)) {
            stopMcpCompensationPolling("invalid conversation for polling");
            return;
        }

        if (activeMcpCallIds.size === 0) {
            stopMcpCompensationPolling("no active MCP calls");
            return;
        }

        if (mcpPollTimerRef.current || mcpPollInFlightRef.current) {
            return;
        }

        const generation = mcpPollGenerationRef.current;
        mcpPollBackoffMsRef.current = MCP_POLL_BASE_INTERVAL_MS;
        scheduleMcpCompensationPoll(MCP_POLL_BASE_INTERVAL_MS, conversationIdNum, generation);
    }, [
        options.conversationId,
        activeMcpCallIds.size,
        scheduleMcpCompensationPoll,
        stopMcpCompensationPolling,
    ]);

    // 统一的事件处理函数
    const handleConversationEvent = useCallback(
        (event: any) => {
            const conversationEvent = event.payload as ConversationEvent;

            if (conversationEvent.type === "message_add") {
                // 处理消息添加事件
                const messageAddData = conversationEvent.data as MessageAddEvent;

                // 如果是用户消息，设置为等待回复的消息，而不是直接设置边框
                if (messageAddData.message_type === "user") {
                    setPendingUserMessageId(messageAddData.message_id);
                }

                if (!hasSyncedAfterMessageAddRef.current) {
                    const conversationIdNum = Number(callbacksRef.current.conversationId);
                    if (!Number.isNaN(conversationIdNum)) {
                        syncRuntimeState(conversationIdNum);
                        syncShineState(conversationIdNum);
                        hasSyncedAfterMessageAddRef.current = true;
                    }
                }

                // 调用外部的消息添加处理函数
                callbacksRef.current.onMessageAdd?.(messageAddData);
            } else if (conversationEvent.type === "message_metadata_update") {
                const metadataUpdateData = conversationEvent.data as { message_id: number };
                callbacksRef.current.onMessageAdd?.({
                    message_id: metadataUpdateData.message_id,
                    message_type: "metadata_update",
                });
            } else if (conversationEvent.type === "queued_message_add") {
                callbacksRef.current.onQueuedMessageAdd?.(
                    conversationEvent.data as QueuedConversationMessage,
                );
            } else if (conversationEvent.type === "queued_message_update") {
                callbacksRef.current.onQueuedMessageUpdate?.(
                    conversationEvent.data as QueuedConversationMessage,
                );
            } else if (conversationEvent.type === "queued_message_remove") {
                callbacksRef.current.onQueuedMessageRemove?.(
                    conversationEvent.data as { id: number; conversation_id: number },
                );
            } else if (conversationEvent.type === "message_update") {
                const messageUpdateData =
                    conversationEvent.data as MessageUpdateEvent;

                let streamEvent: StreamEvent = {
                    message_id: messageUpdateData.message_id,
                    message_type: messageUpdateData.message_type as any,
                    content: messageUpdateData.content,
                    is_done: messageUpdateData.is_done,
                    end_reason: messageUpdateData.end_reason,
                    // 如果事件中包含 Token 计数，则添加到 StreamEvent 中
                    token_count: messageUpdateData.token_count,
                    input_token_count: messageUpdateData.input_token_count,
                    output_token_count: messageUpdateData.output_token_count,
                    // 性能指标
                    ttft_ms: messageUpdateData.ttft_ms,
                    tps: messageUpdateData.tps,
                };

                // BUG-02 / LeaderAI #149: 完成时先消费节流队列中的最后一帧，避免短尾块被丢弃。
                if (messageUpdateData.is_done) {
                    const pending = pendingStreamingFramesRef.current.get(streamEvent.message_id);
                    pendingStreamingFramesRef.current.delete(streamEvent.message_id);
                    streamEvent = finalizeStreamingEventWithPending(streamEvent, pending);
                    streamEvent = finalizeStreamingEventWithPending(
                        streamEvent,
                        streamingMessagesRef.current.get(streamEvent.message_id),
                    );
                }

                // 检查是否是错误消息
                if (messageUpdateData.message_type === "error") {
                    // 对于错误消息，立即触发错误处理和状态清理
                    console.error("Received error message:", messageUpdateData.content);
                    handleError(messageUpdateData.content);

                    const conversationIdNum = Number(callbacksRef.current.conversationId);
                    if (!Number.isNaN(conversationIdNum)) {
                        syncRuntimeState(conversationIdNum);
                        syncShineState(conversationIdNum);
                    }

                    // 对于错误消息，处理完成状态并延长显示时间
                    if (messageUpdateData.is_done) {
                        updateStreamingMessagesState((prev) => {
                            const newMap = new Map(prev);
                            const completedEvent = {
                                ...streamEvent,
                                is_done: true,
                            };
                            newMap.set(streamEvent.message_id, completedEvent);
                            return newMap;
                        });

                        // 错误消息保留更长时间，让用户能看到完整的错误信息
                        setTimeout(() => {
                            updateStreamingMessagesState((prev) => {
                                const newMap = new Map(prev);
                                newMap.delete(streamEvent.message_id);
                                return newMap;
                            });
                        }, 8000); // 8秒后清理错误消息，给用户更多时间阅读
                    }
                } else {
                    // 正常消息处理逻辑

                    // 处理 assistant 消息的流式输出边框
                    if (messageUpdateData.message_type === "response" || messageUpdateData.message_type === "assistant") {
                        if (messageUpdateData.is_done) {
                            setStreamingAssistantMessageIds((prev) => {
                                if (!prev.has(messageUpdateData.message_id)) {
                                    return prev;
                                }
                                const newSet = new Set(prev);
                                newSet.delete(messageUpdateData.message_id);
                                return newSet;
                            });
                        } else if (messageUpdateData.content) {
                            setPendingUserMessageId(null);
                            setStreamingAssistantMessageIds((prev) => {
                                if (prev.has(messageUpdateData.message_id)) {
                                    return prev;
                                }
                                const newSet = new Set(prev);
                                newSet.add(messageUpdateData.message_id);
                                return newSet;
                            });
                        }
                    }

                    // 当开始收到新的AI响应时（不是is_done时），清除用户消息的shine-border
                    if (
                        !messageUpdateData.is_done &&
                        messageUpdateData.content
                    ) {
                        if (messageUpdateData.message_type !== "user") {
                            // 不直接清空，而是移除用户消息的边框，通过 updateShiningMessages 来智能控制
                            callbacksRef.current.onAiResponseStart?.();
                        }
                    }

                    if (messageUpdateData.is_done) {
                        if (messageUpdateData.message_type === "response") {
                            callbacksRef.current.onAiResponseComplete?.();
                        }

                        // 标记流式消息为完成状态，但不立即删除，让消息能正常显示
                        updateStreamingMessagesState((prev) => {
                            const newMap = new Map(prev);
                            const completedEvent = {
                                ...streamEvent,
                                is_done: true,
                            };
                            newMap.set(streamEvent.message_id, completedEvent);
                            return newMap;
                        });

                        // 延迟清理已完成的流式消息，给足够时间让消息保存到 messages 中
                        setTimeout(() => {
                            updateStreamingMessagesState((prev) => {
                                const newMap = new Map(prev);
                                newMap.delete(streamEvent.message_id);
                                return newMap;
                            });
                        }, 1000); // 1秒后清理
                    } else {
                        const applyStreamingUpdate = () => {
                            // 排队中的旧帧不能在之后覆盖这次立即写入的新内容
                            pendingStreamingFramesRef.current.delete(streamEvent.message_id);
                            updateStreamingMessagesState((prev) => {
                                const newMap = new Map(prev);
                                newMap.set(streamEvent.message_id, streamEvent);
                                return newMap;
                            });
                        };
                        if (shouldFlushStreamingMessageImmediately(messageUpdateData.content)) {
                            applyStreamingUpdate();
                        } else {
                            scheduleStreamingUpdate(streamEvent);
                        }
                    }
                }

                // 处理插件兼容性
                const functionMap = functionMapRef.current;
                const streamMessageListener = functionMap.get(
                    streamEvent.message_id,
                )?.onStreamMessageListener;
                if (streamMessageListener) {
                    streamMessageListener(
                        streamEvent.content,
                        { conversation_id: +callbacksRef.current.conversationId, request_prompt_result_with_context: "" },
                        () => { }, // 空的 setAiIsResponsing 函数，实际应该从外部传入
                    );
                }

                // 调用外部的消息更新处理函数
                callbacksRef.current.onMessageUpdate?.(streamEvent);
            } else if (conversationEvent.type === "group_merge") {
                // 处理组合并事件
                const groupMergeData =
                    conversationEvent.data as GroupMergeEvent;
                // 调用外部的组合并处理函数
                callbacksRef.current.onGroupMerge?.(groupMergeData);
            } else if (conversationEvent.type === "message_type_end") {
                const typeEndData = conversationEvent.data as MessageTypeEndEvent;
                if (
                    typeEndData.message_type === "response" ||
                    typeEndData.message_type === "reasoning"
                ) {
                    void refreshMcpToolCalls();
                }
            } else if (conversationEvent.type === "tool_review_update") {
                const reviewUpdate = conversationEvent.data as {
                    call_id?: number;
                    phase?: string;
                    verdict?: string;
                    reason?: string;
                };
                if (typeof reviewUpdate?.call_id === "number") {
                    if (reviewUpdate.phase === "reviewing") {
                        noteToolReview(reviewUpdate.call_id, {
                            phase: "reviewing",
                            callId: reviewUpdate.call_id,
                        });
                    } else if (reviewUpdate.phase === "done" && reviewUpdate.verdict) {
                        noteToolReview(reviewUpdate.call_id, {
                            phase: "done",
                            callId: reviewUpdate.call_id,
                            verdict: reviewUpdate.verdict,
                            reason: reviewUpdate.reason?.trim() || "",
                        });
                    }
                }
            } else if (conversationEvent.type === "mcp_tool_call_update") {
                // 处理MCP工具调用状态更新事件
                const mcpUpdateData = conversationEvent.data as MCPToolCallUpdateEvent;
                console.log("Received mcp_tool_call_update event:", mcpUpdateData);
                console.log(
                    `[MCP] current map size=${mcpToolCallStates.size}, active=${activeMcpCallIds.size}`,
                );

                invalidateMcpToolCall(mcpUpdateData.call_id);

                // 更新MCP工具调用状态
                invalidateConversationMcpToolCalls(mcpUpdateData.conversation_id);
                setMCPToolCallStates((prev) => {
                    const newMap = new Map(prev);
                    const existing = newMap.get(mcpUpdateData.call_id);
                    const merged: MCPToolCallUpdateEvent = {
                        ...(existing || mcpUpdateData),
                        ...mcpUpdateData,
                        llm_call_id: mcpUpdateData.llm_call_id ?? existing?.llm_call_id,
                        message_id: mcpUpdateData.message_id ?? existing?.message_id,
                        server_name: mcpUpdateData.server_name ?? existing?.server_name,
                        tool_name: mcpUpdateData.tool_name ?? existing?.tool_name,
                        parameters: mcpUpdateData.parameters ?? existing?.parameters,
                        result: mcpUpdateData.result ?? existing?.result,
                        error: mcpUpdateData.error ?? existing?.error,
                        started_time: mcpUpdateData.started_time ?? existing?.started_time,
                        finished_time: mcpUpdateData.finished_time ?? existing?.finished_time,
                    };
                    newMap.set(mcpUpdateData.call_id, merged);
                    return newMap;
                });

                // 更新活跃的 MCP 调用状态，并在全部完成后同步焦点
                setActiveMcpCallIds((prev) => {
                    const newSet = new Set(prev);
                    const mergedStatus = mcpUpdateData.status;

                    if (mergedStatus === "executing" || mergedStatus === "pending") {
                        stopMcpCompletionSync("MCP call became active");
                        newSet.add(mcpUpdateData.call_id);
                    } else if (mergedStatus === "success" || mergedStatus === "failed") {
                        newSet.delete(mcpUpdateData.call_id);
                    } else {
                        console.log(`[MCP] Treating status '${mergedStatus}' as inactive for call ${mcpUpdateData.call_id}`);
                        newSet.delete(mcpUpdateData.call_id);
                    }

                    if (newSet.size === 0) {
                        syncRuntimeState(mcpUpdateData.conversation_id);
                        syncShineState(mcpUpdateData.conversation_id);
                        scheduleMcpCompletionSync(mcpUpdateData.conversation_id);
                    }

                    // 立即同步 ref，避免 stream_complete 紧随其后时读取到旧值
                    activeMcpCallIdsRef.current = newSet;
                    return newSet;
                });

                // 调用外部的MCP状态更新处理函数
                callbacksRef.current.onMCPToolCallUpdate?.(mcpUpdateData);
            } else if (conversationEvent.type === "agent_activity") {
                const activity = conversationEvent.data as AgentActivityEvent;
                const key = `${activity.agent_kind}:${activity.session_id ?? ""}:${activity.item_id}`;
                setAgentActivities((previous) => {
                    const existing = previous.get(key);
                    if (existing && existing.sequence >= activity.sequence) return previous;
                    const next = new Map(previous);
                    next.set(key, { ...existing, ...activity });
                    return next;
                });
            } else if (conversationEvent.type === "conversation_cancel") {
                // 处理对话取消事件
                const cancelData = conversationEvent.data as ConversationCancelEvent;
                invalidateMcpCompensationPolling("conversation cancelled");
                const streamingSnapshot = new Map(streamingMessagesRef.current);

                // 在清理流式状态前，将最后一帧内容交给外部物化到持久消息状态
                callbacksRef.current.onConversationCancel?.(cancelData, streamingSnapshot);

                // 立即清理所有流式状态，停止显示闪亮边框和思考计时器
                discardPendingStreamingUpdates();
                updateStreamingMessagesState(new Map());
                setPendingUserMessageId(null);
                setStreamingAssistantMessageIds(new Set());
                const clearedActiveSet = new Set<number>();
                activeMcpCallIdsRef.current = clearedActiveSet;
                setActiveMcpCallIds(clearedActiveSet);
                // 保留已完成的 MCP 工具调用状态（搜索结果等），仅移除进行中的
                invalidateConversationMcpToolCalls(cancelData.conversation_id);
                setMCPToolCallStates((prev) => {
                    const kept = new Map<number, MCPToolCallUpdateEvent>();
                    prev.forEach((state, callId) => {
                        if (state.status === 'success' || state.status === 'failed') {
                            kept.set(callId, state);
                        }
                    });
                    return kept;
                });

                // 调用 AI 响应完成回调，确保状态重置
                callbacksRef.current.onAiResponseComplete?.();

                // 从 DB 刷新 MCP 工具调用状态，确保取消后状态与 DB 一致
                void refreshMcpToolCalls();
                syncRuntimeState(cancelData.conversation_id);
                syncShineState(cancelData.conversation_id);
            } else if (conversationEvent.type === "stream_complete") {
                // 处理流式完成事件（包括空响应场景）
                const completionData = conversationEvent.data as StreamCompleteEvent;
                console.log("Received stream_complete event:", completionData);

                // Both displayed and queued frames need a final handoff. A frame
                // already consumed by rAF is no longer in the pending queue.
                const finalEvents = new Map(streamingMessagesRef.current);
                pendingStreamingFramesRef.current.forEach((event, messageId) => {
                    finalEvents.set(messageId, event);
                });
                pendingStreamingFramesRef.current.clear();
                cancelScheduledStreamingFlush();
                if (finalEvents.size > 0) {
                    for (const event of finalEvents.values()) {
                        const current = streamingMessagesRef.current.get(event.message_id);
                        if (current?.is_done) {
                            continue;
                        }
                        const finalized = finalizeStreamingEventWithPending(
                            {
                                ...(current ?? event),
                                is_done: true,
                            },
                            event,
                        );
                        updateStreamingMessagesState((prev) => {
                            const next = new Map(prev);
                            next.set(finalized.message_id, finalized);
                            return next;
                        });
                        callbacksRef.current.onMessageUpdate?.(finalized);
                    }
                }

                const hasActiveMcpCall = activeMcpCallIdsRef.current.size > 0;
                if (!hasActiveMcpCall) {
                    stopMcpCompensationPolling("stream completed with no active MCP calls");
                    // 没有活跃 MCP 调用时，清理流式状态避免 UI 卡在接收中
                    updateStreamingMessagesState(new Map());
                } else {
                    console.log("[MCP] stream_complete received while MCP still active, keep tool-call placeholder visible");
                }

                // 清理流式与闪烁状态（保留流式消息以承载进行中的 MCP 工具卡片）
                setStreamingAssistantMessageIds(new Set());
                setPendingUserMessageId(null);
                // 保持 MCP 工具调用状态，避免执行中的边框被清空
                syncRuntimeState(completionData.conversation_id);
                syncShineState(completionData.conversation_id);

                // 通知外部响应已完成（即便没有 response chunk）
                callbacksRef.current.onAiResponseComplete?.();
            } else if (conversationEvent.type === "shine_state_snapshot") {
                const snapshotEvent = conversationEvent.data as ShineStateSnapshotEvent;
                if (snapshotEvent?.state) {
                    applyShineState(snapshotEvent.state);
                }
            } else if (conversationEvent.type === "runtime_state_snapshot") {
                const runtimeSnapshotEvent = conversationEvent.data as RuntimeStateSnapshotEvent;
                if (runtimeSnapshotEvent?.state) {
                    applyRuntimeState(runtimeSnapshotEvent.state);
                }
            } else if (conversationEvent.type === "acp_session_state_snapshot") {
                const snapshotEvent = conversationEvent.data as AcpSessionStateSnapshotEvent;
                acpSessionSyncRequestIdRef.current += 1;
                setAcpSessionState(normalizeAcpSessionState(snapshotEvent?.state));
            } else if (conversationEvent.type === "activity_focus_change") {
                // 处理活动焦点变化事件 - 由后端统一管理闪亮边框状态
                const focusEvent = conversationEvent.data as ActivityFocusChangeEvent;
                setActivityFocus(focusEvent.focus);
            }
        },
        [
            applyRuntimeState,
            applyShineState,
            refreshMcpToolCalls,
            invalidateMcpCompensationPolling,
            stopMcpCompensationPolling,
            stopMcpCompletionSync,
            scheduleMcpCompletionSync,
            syncRuntimeState,
            syncShineState,
            scheduleStreamingUpdate,
            cancelScheduledStreamingFlush,
            updateStreamingMessagesState,
        ],
    );
    handleConversationEventRef.current = handleConversationEvent;

    // 设置和清理事件监听
    useEffect(() => {
        invalidateMcpCompensationPolling("conversation changed");
        cancelIdleTransientReset();
        discardPendingStreamingUpdates();
        updateStreamingMessagesState(new Map());
        setStreamingAssistantMessageIds(new Set());
        setPendingUserMessageId(null);

        if (!options.conversationId) {
            // 清理状态
            runtimeSyncRequestIdRef.current += 1;
            shineSyncRequestIdRef.current += 1; // 使之前的同步请求失效
            acpSessionSyncRequestIdRef.current += 1;
            discardPendingStreamingUpdates();
            updateStreamingMessagesState(new Map());
            setActivityShiningMessageIds(new Set());
            setManualShiningMessageIds(new Set());
            setShiningMcpCallId(null);
            setMCPToolCallStates(new Map());
            setAgentActivities(new Map());
            const clearedActiveSet = new Set<number>();
            activeMcpCallIdsRef.current = clearedActiveSet;
            setActiveMcpCallIds(clearedActiveSet);
            setStreamingAssistantMessageIds(new Set());
            setPendingUserMessageId(null);
            setActivityFocus({ focus_type: 'none' });
            setRuntimeState(null);
            setShineState(null);
            setAcpSessionState(null);
            runtimeVersionRef.current = { epoch: -1, revision: -1 };
            shineVersionRef.current = { epoch: -1, revision: -1 };
            hasSyncedAfterMessageAddRef.current = false;
            return;
        }

        const conversationIdNum = Number(options.conversationId);
        if (Number.isNaN(conversationIdNum)) {
            runtimeSyncRequestIdRef.current += 1; // 避免旧同步影响
            shineSyncRequestIdRef.current += 1; // 避免旧同步影响
            acpSessionSyncRequestIdRef.current += 1;
            setRuntimeState(null);
            setShineState(null);
            setAcpSessionState(null);
            setActivityShiningMessageIds(new Set());
            setManualShiningMessageIds(new Set());
            setShiningMcpCallId(null);
            const clearedActiveSet = new Set<number>();
            activeMcpCallIdsRef.current = clearedActiveSet;
            setActiveMcpCallIds(clearedActiveSet);
            runtimeVersionRef.current = { epoch: -1, revision: -1 };
            shineVersionRef.current = { epoch: -1, revision: -1 };
            console.warn("[ActivityFocus] Invalid conversationId for event subscription:", options.conversationId);
            return;
        }

        hasSyncedAfterMessageAddRef.current = false;
        setRuntimeState(null);
        setShineState(null);
        setAcpSessionState(null);
        setActivityShiningMessageIds(new Set());
        setManualShiningMessageIds(new Set());
        setShiningMcpCallId(null);
        const clearedActiveSet = new Set<number>();
        activeMcpCallIdsRef.current = clearedActiveSet;
        setActiveMcpCallIds(clearedActiveSet);
        runtimeVersionRef.current = { epoch: -1, revision: -1 };
        shineVersionRef.current = { epoch: -1, revision: -1 };

        const eventName = `conversation_event_${conversationIdNum}`;
        console.log(
            `[ACP DEBUG] Setting up conversation event listener for: ${eventName}`,
        );

        // 取消之前的事件监听（只执行一次）
        if (unsubscribeRef.current && !hasUnsubscribedRef.current) {
            console.log("Unsubscribing from previous event listener");
            const p = unsubscribeRef.current;
            unsubscribeRef.current = null;
            hasUnsubscribedRef.current = true;
            p.then((f) => {
                try { f(); } catch (e) { console.warn('unlisten failed (previous):', e); }
            }).catch((e) => console.warn('unlisten rejected (previous):', e));
        }

        // 设置新的事件监听
        hasUnsubscribedRef.current = false;
        console.log(`[ACP DEBUG] Listening to event: ${eventName}`);
        let subscriptionActive = true;
        listeningConversationRef.current = conversationIdNum;
        unsubscribeRef.current = listen(
            eventName,
            (event) => {
                if (!subscriptionActive) return;
                // A send motion is running for a few hundred ms. Replay events in order once it
                // ends, so the resulting re-render does not drop frames of the motion.
                afterSendMotion(() => {
                    if (listeningConversationRef.current === conversationIdNum) {
                        handleConversationEventRef.current(event);
                    }
                });
            },
        );

        // 主动同步一次当前闪亮状态，避免在订阅前发生的事件导致闪烁状态缺失
        syncRuntimeState(conversationIdNum);
        syncShineState(conversationIdNum);
        syncAcpSessionState(conversationIdNum);

        return () => {
            subscriptionActive = false;
            if (listeningConversationRef.current === conversationIdNum) listeningConversationRef.current = null;
            if (unsubscribeRef.current && !hasUnsubscribedRef.current) {
                console.log("[ACP DEBUG] Unsubscribing from events");
                const p = unsubscribeRef.current;
                unsubscribeRef.current = null;
                hasUnsubscribedRef.current = true;
                p.then((f) => {
                    try { f(); } catch (e) { console.warn('unlisten failed (cleanup):', e); }
                }).catch((e) => console.warn('unlisten rejected (cleanup):', e));
            }
            stopMcpCompensationPolling("conversation listener cleanup");
            stopMcpCompletionSync("conversation listener cleanup");
        };
    }, [options.conversationId, syncRuntimeState, syncShineState, syncAcpSessionState, handleConversationEvent, stopMcpCompensationPolling, stopMcpCompletionSync, updateStreamingMessagesState, discardPendingStreamingUpdates]); // 只依赖 conversationId

    // 初始化获取已存在的 MCP 调用状态
    useMobileResume(() => {
        const id = Number(options.conversationId);
        if (!id) return;
        syncRuntimeState(id);
        syncShineState(id);
        void refreshMcpToolCalls();
    }, options.conversationId);

    useEffect(() => {
        if (!options.conversationId) {
            return;
        }

        const cancelRef = { cancelled: false };
        const conversationIdNum = Number(options.conversationId);
        const cachedCalls = conversationIdNum && !Number.isNaN(conversationIdNum)
            ? getCachedMcpToolCalls(conversationIdNum)
            : undefined;
        if (cachedCalls) {
            applyMcpToolCalls(cachedCalls);
        }
        void refreshMcpToolCalls(cancelRef);

        return () => {
            cancelRef.cancelled = true;
        };
    }, [options.conversationId, refreshMcpToolCalls, applyMcpToolCalls]);

    useEffect(() => {
        // Reset on (re-)mount — critical for React StrictMode double-mount cycle
        isUnmountedRef.current = false;
        return () => {
            isUnmountedRef.current = true;
            cancelIdleTransientReset();
            invalidateMcpCompensationPolling("useConversationEvents unmount");
        };
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, []);

    // 清理函数
    const clearStreamingMessages = useCallback(() => {
        discardPendingStreamingUpdates();
        updateStreamingMessagesState(new Map());
    }, [discardPendingStreamingUpdates, updateStreamingMessagesState]);

    const clearShiningMessages = useCallback(() => {
        console.log("[DEBUG] Clearing shining/MCP state (manual reset)");
        cancelIdleTransientReset();
        invalidateMcpCompensationPolling("manual state clear");
        setActivityShiningMessageIds(new Set());
        setManualShiningMessageIds(new Set());
        setShiningMcpCallId(null);
        setStreamingAssistantMessageIds(new Set());
        setPendingUserMessageId(null);
        const clearedActiveSet = new Set<number>();
        activeMcpCallIdsRef.current = clearedActiveSet;
        setActiveMcpCallIds(clearedActiveSet);
        // 保留已完成的 MCP 工具调用状态（搜索结果等），仅移除进行中的
        setMCPToolCallStates((prev) => {
            const kept = new Map<number, MCPToolCallUpdateEvent>();
            prev.forEach((state, callId) => {
                if (state.status === 'success' || state.status === 'failed') {
                    kept.set(callId, state);
                }
            });
            return kept;
        });
        setActivityFocus({ focus_type: 'none' });
        setShineState(null);
        shineVersionRef.current = { epoch: -1, revision: -1 };
    }, [cancelIdleTransientReset, invalidateMcpCompensationPolling]);

    // Legacy alias used by regenerate / send / error-notification catch paths.
    // After shine v2 these must clear local shine; a no-op left borders stuck forever.
    const updateShiningMessages = clearShiningMessages;

    const setPendingUserMessage = useCallback((messageId: number | null) => {
        setPendingUserMessageId(messageId);
    }, []);

    const setManualShineMessage = useCallback((messageId: number | null) => {
        setManualShiningMessageIds(messageId === null ? new Set() : new Set([messageId]));
    }, []);

    const handleError = useCallback((errorMessage: string) => {
        console.error("Global error handler called:", errorMessage);
        cancelIdleTransientReset();
        invalidateMcpCompensationPolling("global error");
        const conversationIdNum = Number(callbacksRef.current.conversationId);
        const hasConversationId = !Number.isNaN(conversationIdNum) && conversationIdNum > 0;
        const currentRuntimeVersion = runtimeVersionRef.current;
        const currentShineVersion = shineVersionRef.current;

        // 清理所有流式消息状态
        discardPendingStreamingUpdates();
        updateStreamingMessagesState(new Map());
        setActivityShiningMessageIds(new Set());
        setManualShiningMessageIds(new Set());
        setShiningMcpCallId(null);
        // 保留已完成的 MCP 工具调用状态（搜索结果等），仅移除进行中的
        setMCPToolCallStates((prev) => {
            const kept = new Map<number, MCPToolCallUpdateEvent>();
            prev.forEach((state, callId) => {
                if (state.status === 'success' || state.status === 'failed') {
                    kept.set(callId, state);
                }
            });
            return kept;
        });
        const clearedActiveSet = new Set<number>();
        activeMcpCallIdsRef.current = clearedActiveSet;
        setActiveMcpCallIds(clearedActiveSet);
        setStreamingAssistantMessageIds(new Set());
        setPendingUserMessageId(null); // 清理等待回复的用户消息
        setActivityFocus({ focus_type: 'none' });
        if (hasConversationId && currentRuntimeVersion.epoch >= 0) {
            setRuntimeState({
                conversation_id: conversationIdNum,
                is_running: false,
                phase: "idle",
                epoch: currentRuntimeVersion.epoch,
                revision: currentRuntimeVersion.revision,
            });
        } else {
            setRuntimeState(null);
        }
        if (hasConversationId && currentShineVersion.epoch >= 0) {
            setShineState({
                conversation_id: conversationIdNum,
                epoch: currentShineVersion.epoch,
                revision: currentShineVersion.revision,
                primary_target: { target_type: "none" },
            });
        } else {
            setShineState(null);
        }

        // 调用外部错误处理，确保状态重置
        callbacksRef.current.onError?.(errorMessage);
        callbacksRef.current.onAiResponseComplete?.();
    }, [cancelIdleTransientReset, discardPendingStreamingUpdates, invalidateMcpCompensationPolling, updateStreamingMessagesState]);

    // 提供稳定的 functionMap 更新接口
    const updateFunctionMap = useCallback((functionMap: Map<number, any>) => {
        functionMapRef.current = functionMap;
    }, []);

    const applyAcpSessionState = useCallback((state: AcpConversationSessionState | null, expectedRevision?: number) => {
        if (expectedRevision !== undefined && acpSessionSyncRequestIdRef.current !== expectedRevision) return;
        acpSessionSyncRequestIdRef.current += 1;
        setAcpSessionState(normalizeAcpSessionState(state));
    }, []);

    return {
        streamingMessages,
        shiningMessageIds,
        setShiningMessageIds,
        setManualShineMessage,
        mcpToolCallStates,
        agentActivities,
        activeMcpCallIds, // 导出活跃的 MCP 调用状态
        shiningMcpCallId,
        shineState,
        pendingUserMessageId,
        streamingAssistantMessageIds, // 导出正在流式输出的 assistant 消息状态
        activityFocus, // 导出活动焦点状态（后端驱动）
        runtimeState, // 导出后端语义化运行态（发送按钮等）
        acpSessionState,
        applyAcpSessionState,
        acpSessionRevision: acpSessionSyncRequestIdRef,
        clearStreamingMessages,
        clearShiningMessages,
        handleError,
        updateShiningMessages, // 导出智能边框更新函数
        updateFunctionMap, // 导出 functionMap 更新函数
        setPendingUserMessage,
    };
}
