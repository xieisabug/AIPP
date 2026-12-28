import { createContext, useCallback, useContext, useLayoutEffect, useRef, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { confirmDialog } from "../common/ConfirmHost";
import { invalidateConversationSnapshot } from "@/services/conversationSnapshotCache";

type DeleteMessage = (messageId: number, type: string) => Promise<void>;
const MessageDeletion = createContext<DeleteMessage | null>(null);

interface Props {
    children: ReactNode;
    conversationId: number;
    kind?: string;
    windowLabel: string;
    assistantType?: number | null;
    busy: boolean;
    readOnly: boolean;
}

export function MessageDeletionProvider({ children, conversationId, kind, windowLabel, assistantType, busy, readOnly }: Props) {
    const enabled = windowLabel === "chat_ui" && conversationId > 0 && kind === "normal"
        && assistantType === 0 && !readOnly && !busy;
    const pending = useRef(false);
    const current = useRef(0);
    useLayoutEffect(() => {
        current.current = enabled ? conversationId : 0;
        return () => { current.current = 0; };
    }, [conversationId, enabled]);
    const remove = useCallback<DeleteMessage>(async (messageId, type) => {
        if (pending.current || current.current !== conversationId) return;
        pending.current = true;
        try {
            const user = type === "user";
            const confirmed = await confirmDialog({
                title: user ? "删除这条消息？" : "删除这条回复？",
                description: user
                    ? "这条消息和随附的附件记录将一并删除，保留助手回复和原文件。删除后无法撤销。"
                    : "将删除这条回复的所有版本，包括思考、工具调用记录、工具结果和附件记录。已执行的操作不会撤销，原文件会保留。",
                destructive: true,
                confirmText: "删除",
            });
            if (!confirmed || current.current !== conversationId) return;
            await invoke("delete_chat_message", { conversationId, messageId });
            // conversation_data_changed reloads the active view and the conversation list.
            invalidateConversationSnapshot(conversationId);
        } catch (error) {
            toast.error("删除消息失败", { description: String(error) });
        } finally {
            pending.current = false;
        }
    }, [conversationId]);
    return <MessageDeletion.Provider value={enabled ? remove : null}>{children}</MessageDeletion.Provider>;
}

export function useDeleteMessage(messageId: number, type: string) {
    const remove = useContext(MessageDeletion);
    if (!remove || messageId <= 0 || !["user", "response", "assistant"].includes(type)) return undefined;
    return () => void remove(messageId, type);
}
