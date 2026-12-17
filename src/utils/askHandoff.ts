import { invoke } from "@tauri-apps/api/core";
import { emitTo, listen, once } from "@tauri-apps/api/event";
import type { FileInfo } from "@/data/Conversation";
import type { createConversationDraftStore } from "@/hooks/useConversationDraft";
import type { ComposerSelectionItem } from "./chatSelection";

type Drafts = ReturnType<typeof createConversationDraftStore>;
export const ASK_HANDOFF = "ask-handoff";
export const ASK_RECEIVED = "ask-handoff-received";

export interface AskHandoff {
    key: string;
    conversationId: string;
    assistantId: number;
    text: string;
    files: FileInfo[];
    selections: ComposerSelectionItem[];
}

export function hasChatDraft(drafts: Drafts, id: string) {
    return Boolean(drafts.get(id) || drafts.files(id).attachments.get()?.length || drafts.getSelections(id).length);
}

export function receiveAskDraft(drafts: Drafts, payload: AskHandoff) {
    const { conversationId: id, text, files, selections } = payload;
    if (!text && !files.length && !selections.length) return true;
    // 两份草稿可能针对不同的文件，不自动拼在一起发送。
    if (hasChatDraft(drafts, id)) {
        return false;
    }
    drafts.set(id, text);
    if (files.length) drafts.files(id).attachments.set(files);
    if (selections.length) drafts.setSelections(id, selections);
    return true;
}

export async function openAskInChat(drafts: Drafts, conversationId: string, assistantId: number) {
    const snapshot = drafts.files(conversationId).attachments.get();
    const attachments = snapshot ?? [];
    const files = attachments.filter((file): file is FileInfo => !("pending" in file));
    if (files.length !== attachments.length) throw new Error("附件正在导入，请稍后再展开");
    const payload: AskHandoff = {
        key: crypto.randomUUID(), conversationId, assistantId, files,
        text: drafts.get(conversationId), selections: drafts.getSelections(conversationId),
    };
    // 窗口可能已预热，也可能还在启动。只在目标窗口确认收到后清空 Ask。
    let resolve!: (received: boolean | null) => void;
    const received = new Promise<boolean | null>(done => { resolve = done; });
    const stop = await listen<{ key: string; accepted: boolean }>(ASK_RECEIVED, event => {
        if (event.payload.key === payload.key) resolve(event.payload.accepted);
    });
    const send = () => emitTo("chat_ui", ASK_HANDOFF, payload);
    let onLoad: (() => void) | undefined;
    let timer: number | undefined;
    try {
        onLoad = await once("chat-ui-window-load", () => void send().catch(() => resolve(null)));
        await invoke("open_chat_ui_window");
        await send();
        timer = window.setTimeout(() => resolve(null), 10000);
        const accepted = await received;
        if (accepted === null) throw new Error("聊天窗口未确认接收，已保留快捷提问，请重试");
        // 窗口启动期间用户可能重新打开 Ask 并编辑，不能清掉新内容。
        return accepted && drafts.get(conversationId) === payload.text
            && drafts.files(conversationId).attachments.get() === snapshot
            && drafts.getSelections(conversationId) === payload.selections;
    } finally {
        window.clearTimeout(timer);
        stop();
        onLoad?.();
    }
}
