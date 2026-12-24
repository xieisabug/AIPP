import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { toast } from "sonner";
import type { MCPToolCall } from "@/data/MCPToolCall";
import { APPROVAL_ATTENTION_EVENT } from "@/hooks/useApprovalAttention";
import { useToolReview } from "@/hooks/toolReviewStore";
import { savedCallEvent } from "@/utils/savedCallEvent";
import { HeldToolCallCard } from "./ButlerHeldToolCalls";

interface Props {
    conversationIds: number[];
    visibleIds: number[];
    assistantName: (conversationId: number) => string;
    blocked: boolean;
}

/** 管家窗口的后台工具审批。只读取转人工的调用，当前私聊与打开的群仍使用原来的卡片。 */
export function ButlerToolApprovalDialog({ conversationIds, visibleIds, assistantName, blocked }: Props) {
    const [queue, setQueue] = useState<MCPToolCall[]>([]);
    const scope = conversationIds.filter(id => id > 0 && !visibleIds.includes(id)).sort((a, b) => a - b).join(",");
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
                if (active && current === revision) toast.error("读取后台工具审批失败", {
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

    const call = queue.find(item => conversationIds.includes(item.conversation_id) && !visibleIds.includes(item.conversation_id));
    const review = useToolReview(call?.id, true);
    if (!call || blocked) return null;
    return <HeldToolCallCard key={call.id} call={savedCallEvent(call)} review={review}
        dialogAssistant={assistantName(call.conversation_id)} />;
}
