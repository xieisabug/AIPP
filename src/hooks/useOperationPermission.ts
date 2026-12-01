import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import {
    OperationPermissionRequest,
    AcpPermissionRequest,
} from "@/components/OperationPermissionDialog";
import { getErrorMessage } from "@/utils/error";

interface UseOperationPermissionOptions {
    /** 当前会话 ID，用于过滤只处理当前会话的权限请求 */
    conversationId?: number;
    /** 当前窗口可处理的一组会话 ID */
    conversationIds?: number[];
    acceptBackgroundRequests?: boolean;
    inlineConversationIds?: readonly number[];
}

interface PermissionRequestBase {
    request_id: string;
    conversation_id?: number;
}

interface PermissionResolvedEvent {
    request_id: string;
    conversation_id?: number;
}

function isStaleAcpPermissionError(message: string) {
    return (
        message.includes("ACP permission request not found or already resolved") ||
        message.includes("ACP permission receiver dropped before resolution")
    );
}

function isStaleOperationPermissionError(message: string) {
    return (
        message.includes("Permission request not found or already resolved") ||
        message.includes("Permission request receiver dropped before resolution")
    );
}

function shouldHandleConversationRequest(
    requestConversationId: number | undefined,
    conversationId?: number,
    conversationIds?: number[]
) {
    if (requestConversationId === undefined) {
        return true;
    }
    if (conversationIds && conversationIds.length > 0) {
        return conversationIds.includes(requestConversationId);
    }
    if (conversationId !== undefined) {
        return requestConversationId === conversationId;
    }
    return true;
}

interface UsePermissionRequestQueueOptions extends UseOperationPermissionOptions {
    requestEventName: string;
    resolvedEventName: string;
}

function usePermissionRequestQueue<TRequest extends PermissionRequestBase>(
    options: UsePermissionRequestQueueOptions
) {
    const {
        conversationId,
        conversationIds,
        acceptBackgroundRequests,
        requestEventName,
        resolvedEventName,
    } = options;
    const [requestQueue, setRequestQueue] = useState<TRequest[]>([]);
    const inlineRequests = requestQueue.filter(request => request.conversation_id !== undefined
        && options.inlineConversationIds?.includes(request.conversation_id));
    // Leaving a group must not re-present its already visible card as a blocking background dialog.
    const shownInGroup = useRef(new Set<string>());
    useLayoutEffect(() => {
        const queued = new Set(requestQueue.map(request => request.request_id));
        for (const id of shownInGroup.current) if (!queued.has(id)) shownInGroup.current.delete(id);
        for (const request of inlineRequests) shownInGroup.current.add(request.request_id);
    }, [requestQueue, inlineRequests]);
    const pendingRequest = requestQueue.find(request => !shownInGroup.current.has(request.request_id)
        && (request.conversation_id === undefined || !options.inlineConversationIds?.includes(request.conversation_id))) ?? null;

    const removeRequestById = useCallback((requestId: string) => {
        setRequestQueue(previous => previous.some(item => item.request_id === requestId)
            ? previous.filter(item => item.request_id !== requestId) : previous);
    }, []);

    useEffect(() => {
        let active = true;
        const resolved = new Set<string>();
        const enqueue = (request: TRequest) => {
            if (!active || resolved.has(request.request_id)) return;
            if (
                !acceptBackgroundRequests && !shouldHandleConversationRequest(
                    request.conversation_id,
                    conversationId,
                    conversationIds
                )
            ) {
                return;
            }

            setRequestQueue((prev) => {
                if (prev.some((item) => item.request_id === request.request_id)) {
                    return prev;
                }
                return [...prev, request];
            });
        };
        const unsubscribe = listen<TRequest>(requestEventName, (event) => enqueue(event.payload));
        const ids = conversationIds?.length ? conversationIds : conversationId ? [conversationId] : [];
        const resolvedSubscription = listen<PermissionResolvedEvent>(resolvedEventName, (event) => {
            const id = event.payload?.request_id;
            if (!id || !active) return;
            resolved.add(id);
            removeRequestById(id);
        });
        if (ids.length > 0) {
            void Promise.all([unsubscribe, resolvedSubscription]).then(async () => {
                if (!active) return;
                const command = requestEventName === "acp-permission-request"
                    ? "list_presented_agent_permissions" : "list_pending_operation_permissions";
                const requests = await invoke<TRequest[]>(command, { conversationIds: ids });
                requests?.forEach(enqueue);
            }).catch((error) => console.warn("恢复待审批请求失败", error));
        }
        return () => {
            active = false;
            unsubscribe.then((f) => f());
            resolvedSubscription.then((f) => f());
        };
    }, [conversationId, conversationIds, acceptBackgroundRequests, requestEventName, resolvedEventName, removeRequestById]);

    return { pendingRequest, inlineRequests, removeRequestById };
}

export function useOperationPermission(options: UseOperationPermissionOptions = {}) {
    const queue = usePermissionRequestQueue<OperationPermissionRequest>({
        ...options,
        requestEventName: "operation-permission-request",
        resolvedEventName: "operation-permission-resolved",
    });
    const decision = useOperationDecision(queue.pendingRequest, queue.removeRequestById);
    return { ...queue, ...decision, isDialogOpen: !!queue.pendingRequest };
}

export function useOperationDecision(pendingRequest: OperationPermissionRequest | null, removeRequestById: (id: string) => void) {
    const [decisionError, setDecisionError] = useState<string | null>(null);
    const [isSubmitting, setIsSubmitting] = useState(false);
    useEffect(() => {
        setDecisionError(null);
        setIsSubmitting(false);
    }, [pendingRequest?.request_id]);

    const handleDecision = useCallback(
        async (
            requestId: string,
            decision:
                | "allow"
                | "allow_for_conversation"
                | "allow_for_assistant"
                | "allow_and_save"
                | "deny"
        ) => {
            if (
                !pendingRequest ||
                pendingRequest.request_id !== requestId ||
                isSubmitting
            ) {
                return;
            }
            setIsSubmitting(true);
            try {
                console.log("Sending permission decision:", { requestId, decision });
                await invoke("confirm_operation_permission", {
                    requestId,
                    decision,
                });
                setDecisionError(null);
                removeRequestById(requestId);
            } catch (error) {
                const message = getErrorMessage(error) || "提交权限决策失败";
                console.error("Failed to send permission decision:", message);
                if (isStaleOperationPermissionError(message)) {
                    removeRequestById(requestId);
                    setDecisionError(null);
                    return;
                }
                setDecisionError(message);
                setIsSubmitting(false);
            }
        },
        [
            isSubmitting,
            pendingRequest,
            removeRequestById,
            setDecisionError,
            setIsSubmitting,
        ]
    );

    return {
        decisionError,
        isSubmitting,
        handleDecision,
    };
}

export function useAcpPermission(options: UseOperationPermissionOptions = {}) {
    const queue = usePermissionRequestQueue<AcpPermissionRequest>({
        ...options,
        requestEventName: "acp-permission-request",
        resolvedEventName: "acp-permission-resolved",
    });
    const decision = useAcpDecision(queue.pendingRequest, queue.removeRequestById);
    return { ...queue, ...decision, isDialogOpen: !!queue.pendingRequest };
}

export function useAcpDecision(pendingRequest: AcpPermissionRequest | null, removeRequestById: (id: string) => void) {
    const [decisionError, setDecisionError] = useState<string | null>(null);
    const [isSubmitting, setIsSubmitting] = useState(false);
    useEffect(() => {
        setDecisionError(null);
        setIsSubmitting(false);
    }, [pendingRequest?.request_id]);

    const handleDecision = useCallback(
        async (requestId: string, optionId?: string, cancelled?: boolean) => {
            if (
                !pendingRequest ||
                pendingRequest.request_id !== requestId ||
                isSubmitting
            ) {
                return;
            }
            setIsSubmitting(true);
            try {
                console.log("Sending ACP permission decision:", { requestId, optionId, cancelled });
                await invoke(
                    pendingRequest.agent_kind === "codex_app_server"
                        ? "confirm_codex_permission"
                        : "confirm_acp_permission",
                    {
                    requestId,
                    optionId: optionId ?? null,
                    cancelled: cancelled ?? false,
                    }
                );
                setDecisionError(null);
                removeRequestById(requestId);
            } catch (error) {
                const message = getErrorMessage(error) || "提交 Agent 权限决策失败";
                console.error("Failed to send ACP permission decision:", message);
                if (isStaleAcpPermissionError(message)) {
                    removeRequestById(requestId);
                    setDecisionError(null);
                    return;
                }
                setDecisionError(message);
                setIsSubmitting(false);
            }
        },
        [
            isSubmitting,
            pendingRequest,
            removeRequestById,
            setDecisionError,
            setIsSubmitting,
        ]
    );

    return {
        decisionError,
        isSubmitting,
        handleDecision,
    };
}
