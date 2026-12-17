import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { InlineInteractionItem } from "@/components/ConversationUI";
import InlineChoicesCard from "./InlineChoicesCard";
export function useNativeChoices(conversationId: number, enabled: boolean, questionId?: number) {
    const ended = useRef(new Set<string>());
    const [items, setItems] = useState<{ cid: number; questionId?: number; items: InlineInteractionItem[] }>();
    useEffect(() => {
        if (!conversationId || !enabled) return;
        let live = true,
            revision = 0;
        async function refresh() {
            const ticket = ++revision;
            const rows = await invoke<[string, number | null][]>("list_native_choices", { conversationId });
            // 历史比选不应计作本轮交付。跨轮未决请求仍须能作答。
            const visible = questionId == null ? rows : await Promise.all(rows.map(async row => {
                const [requestId, anchor] = row;
                if (anchor != null && anchor >= questionId) return row;
                if (ended.current.has(requestId)) return null;
                try {
                    const result = await invoke<{ decision?: unknown; error?: string } | null>(
                        "get_present_choices", { conversationId, requestId });
                    if (result?.decision || result?.error) {
                        ended.current.add(requestId);
                        return null;
                    }
                } catch {
                    // 保留卡片，由原组件显示读取错误并允许重试。
                }
                return row;
            }));
            if (live && ticket === revision)
                setItems({
                    cid: conversationId, questionId,
                    items: visible.filter(row => row !== null).map(([id, messageId]) => ({
                        key: id,
                        requestId: id,
                        messageId,
                        content: <InlineChoicesCard key={id} conversationId={conversationId} requestId={id} />,
                    })),
                });
        }
        const off = listen<number>("present-choices-changed", (e) => {
            if (e.payload === conversationId) void refresh().catch(console.error);
        });
        void off.then(refresh).catch(console.error);
        return () => {
            live = false;
            void off.then((fn) => fn()).catch(console.error);
        };
    }, [conversationId, enabled, questionId]);
    return enabled && items?.cid === conversationId && items.questionId === questionId ? items.items : undefined;
}
