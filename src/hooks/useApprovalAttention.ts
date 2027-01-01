import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

/** 后端 `approval_attention::APPROVAL_ATTENTION_EVENT`：某个会话的待审批状态可能变化。 */
export const APPROVAL_ATTENTION_EVENT = "approval_attention_changed";

function sameIds(a: Set<number>, b: Set<number>) {
    return a.size === b.size && [...a].every((id) => b.has(id));
}

// 同一会话的输入区、工具详情和专用卡片共用一次订阅。pending 也可能是排队、免审或自动审核。
function watchHeldCalls(conversationId: number) {
    let ids = new Set<number>();
    const listeners = new Set<() => void>();
    let request = 0;
    const refresh = async () => {
        const current = ++request;
        try {
            const list = await invoke<number[]>("list_held_tool_call_ids", { conversationId });
            if (request !== current || !Array.isArray(list)) return;
            const next = new Set(list);
            if (sameIds(ids, next)) return;
            ids = next;
            listeners.forEach(listener => listener());
        } catch (error) {
            console.warn("[approval attention] 读取待确认工具失败", error);
        }
    };
    const subscription = listen<{ conversation_id: number }>(APPROVAL_ATTENTION_EVENT, event => {
        if (event.payload.conversation_id === conversationId) void refresh();
    });
    // 先注册监听再取快照，避免进入会话时错过已经转人工的调用。
    void subscription.catch(error => console.warn("[approval attention] 订阅失败", error))
        .then(() => { if (listeners.size) void refresh(); });
    window.addEventListener("focus", refresh);
    return {
        has: (id: number) => ids.has(id),
        subscribe(listener: () => void) {
            listeners.add(listener);
            return () => {
                listeners.delete(listener);
                if (listeners.size) return;
                ++request;
                heldCalls.delete(conversationId);
                window.removeEventListener("focus", refresh);
                void subscription.then(off => off()).catch(() => {});
            };
        },
    };
}

const heldCalls = new Map<number, ReturnType<typeof watchHeldCalls>>();

export function useIsToolCallHeld(conversationId?: number, callId?: number | null) {
    const owner = callId ? conversationId : undefined;
    const subscribe = useCallback((listener: () => void) => {
        if (!owner) return () => {};
        const store = heldCalls.get(owner) ?? watchHeldCalls(owner);
        heldCalls.set(owner, store);
        return store.subscribe(listener);
    }, [owner]);
    const snapshot = () => Boolean(owner && callId && heldCalls.get(owner)?.has(callId));
    return useSyncExternalStore(subscribe, snapshot, snapshot);
}

const validIds = (ids: readonly number[]) => ids.filter((id) => Number.isFinite(id) && id > 0);

/**
 * 等待用户审批的会话：操作/Agent 权限请求，以及没有自动执行、停下来等确认的工具调用
 * （未开启自动审核或自动审核未通过）。会话列表的待审批黄点从这里读。
 */
export function usePendingApprovalConversations(): Set<number> {
    const [ids, setIds] = useState<Set<number>>(() => new Set());
    useEffect(() => {
        let disposed = false;
        let request = 0;
        const refresh = () => {
            const current = ++request;
            invoke<number[]>("list_pending_approval_conversations")
                .then((list) => {
                    if (disposed || current !== request) return;
                    const next = new Set(list ?? []);
                    setIds((prev) => (sameIds(prev, next) ? prev : next));
                })
                .catch((error) => console.warn("[approval attention] 读取待审批会话失败", error));
        };
        const unlisteners = [APPROVAL_ATTENTION_EVENT, "conversation_deleted"].map((name) => listen(name, refresh));
        // 进入窗口时先完成订阅，避免初次读取和事件监听之间漏掉审批或撤销。
        void Promise.all(unlisteners.map(promise => promise.catch(error => console.warn("[approval attention] 订阅失败", error))))
            .then(() => { if (!disposed) refresh(); });
        window.addEventListener("focus", refresh);
        return () => {
            disposed = true;
            window.removeEventListener("focus", refresh);
            unlisteners.forEach((promise) => void promise.then((off) => off()).catch(() => {}));
        };
    }, []);
    return ids;
}

/**
 * 告诉后端本窗口正在展示哪些会话的审批：聚焦窗口里已经看得到的审批不再弹系统通知。
 * - `conversationIds`：消息流正在显示的会话（工具调用确认卡片在这里）；
 * - `permissionConversationIds`：本窗口会弹出审批弹窗的会话，缺省与 `conversationIds` 相同。
 */
export function useApprovalSurface(conversationIds: readonly number[], permissionConversationIds?: readonly number[]) {
    // 调用方每次渲染都可能传新数组，按内容比较，避免重复上报。
    const key = JSON.stringify([validIds(conversationIds), permissionConversationIds ? validIds(permissionConversationIds) : null]);
    useEffect(() => {
        const [conversations, permissions] = JSON.parse(key) as [number[], number[] | null];
        invoke("set_approval_surface", { conversationIds: conversations, permissionConversationIds: permissions })
            .catch((error) => console.warn("[approval attention] 上报审批展示范围失败", error));
    }, [key]);
    useEffect(() => () => {
        invoke("set_approval_surface", { conversationIds: [], permissionConversationIds: null }).catch(() => {});
    }, []);
}
