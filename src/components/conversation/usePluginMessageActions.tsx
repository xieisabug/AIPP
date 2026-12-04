import { Fragment, useMemo, type ReactNode } from "react";
import type { Message } from "@/data/Conversation";
import type { LoadedPlugin } from "@/services/PluginRuntime";

export function usePluginMessageActions(plugins: LoadedPlugin[]) {
    return useMemo(() => {
        const actions = plugins.flatMap(plugin => (plugin.contributions?.actions ?? [])
            .filter(action => action.location === "conversation.message-actions")
            .map(action => ({ plugin, action })))
            .sort((a, b) => (a.action.order ?? 100) - (b.action.order ?? 100));
        const cache = new Map<string, { type: string; content: string; rendered: ReactNode }>();
        return (message: Message, group?: { groupId: number; groupMessageSeq: number; messageUid?: string; sourceMessageId: number | null }) => {
            if (!actions.length) return null;
            const messageId = group?.sourceMessageId ?? message.id;
            const key = JSON.stringify([message.conversation_id, messageId, group?.groupId, group?.groupMessageSeq, group?.messageUid]);
            const cached = cache.get(key);
            if (cached && cached.type === message.message_type && cached.content === message.content) return cached.rendered;
            const context = {
                ...group, conversationId: message.conversation_id, messageId,
                messageType: message.message_type, messageContent: message.content,
            };
            const rendered = actions.map(({ plugin, action }) => {
                const instance = plugin.instance;
                if (!instance || !("renderAction" in instance) || typeof instance.renderAction !== "function") return null;
                try {
                    const node = instance.renderAction(action.id, context);
                    return node ? <Fragment key={`${plugin.code}:${action.id}:${key}`}>{node}</Fragment> : null;
                } catch (error) {
                    console.error(`Failed to render message action '${action.id}' from '${plugin.code}'`, error);
                    return null;
                }
            });
            cache.delete(key);
            cache.set(key, { type: message.message_type, content: message.content, rendered });
            if (cache.size > 500) cache.delete(cache.keys().next().value!);
            return rendered;
        };
    }, [plugins]);
}
