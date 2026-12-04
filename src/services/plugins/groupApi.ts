import { createElement } from "react";
import { createRoot } from "react-dom/client";
import { GroupPluginForm } from "@/components/plugin/GroupPluginForm";

type Invoke = <T>(command: string, args: Record<string, unknown>) => Promise<T>;

export function groupPluginApi(pluginId: number, invoke: Invoke) {
    const run = <T>(groupId: number, action: object) => invoke<T>("group_app_action", { groupId, pluginId, action });
    return {
        messages: { byUid: (groupId: number, uids: string[]) => run<{ messageUid: string; seq: number; body: string; speaker: string; createdAt: string }[]>(groupId, { type: "messages", uids }) },
        get: (groupId: number) => run<PluginGroupContext>(groupId, { type: "context" }),
        records: {
            list: (groupId: number, collection: string) => run<PluginGroupRecord[]>(groupId, { type: "list", collection }),
            put: (groupId: number, collection: string, key: string, data: unknown, options?: { messageUid?: string }) =>
                run<void>(groupId, { type: "put", collection, key, data, uid: options?.messageUid }),
            remove: (groupId: number, collection: string, key: string) => run<void>(groupId, { type: "remove", collection, key }),
        },
        locate: async (groupId: number, messageUid: string) => {
            const position = await run<number>(groupId, { type: "locate", uid: messageUid });
            window.dispatchEvent(new CustomEvent("butler-proactive-open", { detail: { conversation: groupId, position } }));
        },
        receipts: async (groupId: number, message: string | number) => {
            const seq = typeof message === "string" ? await run<number>(groupId, { type: "locate", uid: message }) : message;
            return run<{ name: string; confirmed: boolean }[]>(groupId, { type: "receipts", seq });
        },
        postCard: (groupId: number, card: PluginGroupCardInput) => run<{ seq: number }>(groupId, "cardType" in card ? { ...card, type: "publish" } : {
            type: "create", key: card.key, topic: card.topic, members: card.members, options: card.options ?? [],
        }),
    };
}

export function showPluginForm(schema: PluginFormSchema) {
    if (!schema?.title || !Array.isArray(schema.fields) || schema.fields.length > 32 ||
        new Set(schema.fields.map(f => f.key)).size !== schema.fields.length ||
        schema.fields.some(f => !f.label || !f.key || !["text","textarea","date","select","members","list"].includes(f.type))) {
        return Promise.reject(new Error("插件表单定义无效"));
    }
    const node = document.createElement("div");
    document.body.append(node);
    const root = createRoot(node);
    return new Promise<Record<string, string | string[]> | null>(resolve => {
        root.render(createElement(GroupPluginForm, { schema, finish: result => {
            resolve(result);
            queueMicrotask(() => { root.unmount(); node.remove(); });
        }}));
    });
}
