import { createContext, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { toast } from "sonner";
import type { MCPToolCall } from "@/data/MCPToolCall";
import { APPROVAL_ATTENTION_EVENT, usePendingApprovalConversations } from "@/hooks/useApprovalAttention";
import { useToolReview } from "@/hooks/toolReviewStore";
import { savedCallEvent } from "@/utils/savedCallEvent";
import { HeldToolCallCard } from "./ButlerHeldToolCalls";

const ButlerApprovals = createContext<{ queue: MCPToolCall[]; pending: ReadonlySet<number> }>({
    queue: [], pending: new Set(),
});

export const useButlerApprovals = () => useContext(ButlerApprovals);

/** 群内卡片与后台弹窗共用同一条队列。当前私聊仍由输入区管理。 */
export function ButlerApprovalProvider({ conversationIds, privateId, children }: {
    conversationIds: number[];
    privateId?: number;
    children: ReactNode;
}) {
    const pending = usePendingApprovalConversations();
    const [queue, setQueue] = useState<MCPToolCall[]>([]);
    const scope = conversationIds.filter(id => id > 0 && id !== privateId).sort((a, b) => a - b).join(",");
    useEffect(() => {
        if (!scope) {
            setQueue([]);
            return;
        }
        const ids = scope.split(",").map(Number);
        let active = true;
        let revision = 0;
        const refresh = async () => {
            if (!active) return;
            const current = ++revision;
            try {
                const calls = await invoke<MCPToolCall[]>("list_held_tool_calls", { conversationIds: ids });
                if (!active || current !== revision) return;
                // 并发审核可能乱序结束。已显示的请求保持在队首，避免点击时换成另一条。
                setQueue(previous => {
                    const pending = new Map(calls.map(call => [call.id, call]));
                    const next: MCPToolCall[] = [];
                    for (const old of previous) {
                        const call = pending.get(old.id);
                        if (call) next.push(call);
                        pending.delete(old.id);
                    }
                    return next.concat([...pending.values()]);
                });
            } catch (error) {
                if (active && current === revision) toast.error("读取工具审批失败", {
                    description: String(error), id: "butler-tool-approval", action: { label: "重试", onClick: refresh },
                });
            }
        };
        const subscription = listen<{ conversation_id: number }>(APPROVAL_ATTENTION_EVENT, event => {
            if (ids.includes(event.payload.conversation_id)) void refresh();
        });
        void subscription.catch(error => console.warn("订阅后台工具审批失败", error)).then(refresh);
        window.addEventListener("focus", refresh);
        return () => {
            active = false;
            window.removeEventListener("focus", refresh);
            void subscription.then(off => off()).catch(() => {});
        };
    }, [scope]);

    const value = useMemo(() => {
        const ids = new Set(scope.split(",").map(Number));
        const calls = queue.filter(call => ids.has(call.conversation_id));
        // 会话列表还包括原生权限和凭据审批。工具详情先返回时也要同步显示待审批。
        const conversations = new Set(pending);
        for (const call of calls) conversations.add(call.conversation_id);
        return { queue: calls, pending: conversations };
    }, [scope, pending, queue]);
    return <ButlerApprovals.Provider value={value}>{children}</ButlerApprovals.Provider>;
}

export function GroupToolApprovalCard({ call }: { call: MCPToolCall }) {
    const review = useToolReview(call.id, true);
    return <HeldToolCallCard call={savedCallEvent(call)} review={review} />;
}

export function ButlerToolApprovalDialog({ visibleIds, assistantName, blocked }: {
    visibleIds: number[];
    assistantName: (conversationId: number) => string;
    blocked: boolean;
}) {
    const { queue } = useButlerApprovals();
    const call = queue.find(item => !visibleIds.includes(item.conversation_id));
    const review = useToolReview(call?.id, true);
    if (!call || blocked) return null;
    return <HeldToolCallCard key={call.id} call={savedCallEvent(call)} review={review}
        dialogAssistant={assistantName(call.conversation_id)} />;
}
