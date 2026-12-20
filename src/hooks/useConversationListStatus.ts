import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import type {
    ConversationListActivityEvent,
    ConversationListItemStatus,
} from "@/data/Conversation";
import { usePendingApprovalConversations } from "@/hooks/useApprovalAttention";
import { useFocusedWindow } from "@/hooks/useFocusedWindow";
import { usePlatform } from "@/hooks/use-platform";
import { useTaskbarBadge } from "@/hooks/useTaskbarBadge";

function updateIds(prev: Set<number>, id: number, include: boolean): Set<number> {
    if (prev.has(id) === include) return prev;
    const next = new Set(prev);
    if (include) next.add(id);
    else next.delete(id);
    return next;
}

export function useConversationListStatus(activeConversationId: string) {
    const [runningIds, setRunningIds] = useState<Set<number>>(() => new Set());
    const [unreadIds, setUnreadIds] = useState<Set<number>>(() => new Set());
    const pendingApprovalIds = usePendingApprovalConversations();
    const activeConversationIdRef = useRef(activeConversationId);
    const platform = usePlatform();
    const windows = platform === "windows";
    const focused = useFocusedWindow();
    const markRead = useCallback((id: number) => {
        setUnreadIds(prev => updateIds(prev, id, false));
    }, []);
    const askId = useTaskbarBadge(windows, unreadIds.size, markRead);

    useEffect(() => {
        activeConversationIdRef.current = activeConversationId;
    }, [activeConversationId]);

    useEffect(() => {
        const activeId = Number(activeConversationId);
        if (!Number.isFinite(activeId) || activeId <= 0 || (windows && !focused)) {
            return;
        }

        markRead(activeId);
    }, [activeConversationId, windows, focused, markRead]);

    useEffect(() => {
        if (!windows) return;
        const subscription = listen<number>("normal_reply_received", ({ payload: id }) => {
            if (id <= 0 || id === askId.current) return;
            if (id === Number(activeConversationIdRef.current) && !document.hidden && document.hasFocus()) return;
            setUnreadIds(prev => updateIds(prev, id, true));
        }, { target: "chat_ui" });
        return () => { void subscription.then(off => off()).catch(console.warn); };
    }, [windows, askId]);

    useEffect(() => {
        if (!platform) return;
        let disposed = false;

        const unlistenListActivity = listen<ConversationListActivityEvent>(
            "conversation_list_activity",
            ({ payload }) => {
                const id = payload?.conversation_id;
                if (!id) return;
                if (payload.kind === "runtime_state") {
                    const running = payload.is_running === true;
                    setRunningIds(prev => updateIds(prev, id, running));
                    if (running && !windows) markRead(id);
                    return;
                }

                // Windows 用后端区分过来源的完成事件，通用流事件还包含群成员等隐藏执行。
                if (!windows && payload.kind === "stream_complete" && id !== Number(activeConversationIdRef.current)) {
                    setUnreadIds(prev => updateIds(prev, id, true));
                }
            },
        );
        const unlistenDeleted = listen<number>("conversation_deleted", ({ payload: id }) => {
            if (!id) return;
            setRunningIds(prev => updateIds(prev, id, false));
            markRead(id);
        });

        void invoke<number[]>("list_running_conversation_ids").then(ids => {
            if (!disposed) setRunningIds(new Set(ids));
        }).catch(error => console.error("读取正在运行的会话失败", error));

        return () => {
            disposed = true;
            void unlistenListActivity.then(off => off()).catch(console.warn);
            void unlistenDeleted.then(off => off()).catch(console.warn);
        };
    }, [platform, windows, markRead]);

    const getItemStatus = useCallback(
        (conversationId: number): ConversationListItemStatus => {
            // 等待审批时会话虽在运行，但卡在用户这里，提示优先于“回复中”。
            if (pendingApprovalIds.has(conversationId)) {
                return "pending_approval";
            }
            if (runningIds.has(conversationId)) {
                return "responding";
            }
            if (unreadIds.has(conversationId)) {
                return "completed_unread";
            }
            return "idle";
        },
        [pendingApprovalIds, runningIds, unreadIds],
    );

    return { getItemStatus };
}
