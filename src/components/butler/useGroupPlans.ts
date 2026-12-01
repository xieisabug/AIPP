import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { AcpConversationSessionState, AcpSessionStateSnapshotEvent } from "@/data/Conversation";
import { mapBackendTodo, type BackendTodoItem } from "@/hooks/useTodoList";
import type { TodoItem } from "@/components/chat-sidebar/types";

interface MemberPlan {
    todos: TodoItem[];
    error?: string;
}

function nativePlan(session?: AcpConversationSessionState | null) {
    return session?.plan?.map(item => mapBackendTodo({ ...item, active_form: "" }));
}

export function useGroupPlans(conversations: string) {
    const [plans, setPlans] = useState(new Map<number, MemberPlan>());
    useEffect(() => {
        let active = true;
        setPlans(new Map());
        const subscriptions: Promise<() => void>[] = [];
        for (const key of conversations.split(",").filter(Boolean)) {
            const conversationId = Number(key);
            let todos: TodoItem[] = [];
            let native: TodoItem[] | undefined;
            let todoRevision = 0;
            let nativeRevision = 0;
            const publish = (error?: string) => {
                if (active) setPlans(previous => new Map(previous).set(conversationId, { todos: native ?? todos, error }));
            };
            async function refresh() {
                const todoRead = ++todoRevision;
                const nativeRead = ++nativeRevision;
                try {
                    const [stored, session] = await Promise.all([
                        invoke<BackendTodoItem[]>("get_todos", { conversationId }),
                        invoke<AcpConversationSessionState | null>("get_acp_session_state", { conversationId }),
                    ]);
                    if (todoRead === todoRevision) todos = stored.map(mapBackendTodo);
                    if (nativeRead === nativeRevision) native = nativePlan(session);
                    publish();
                } catch (error) {
                    if (todoRead === todoRevision || nativeRead === nativeRevision) publish(String(error));
                }
            }
            const listeners = [
                listen<{ conversation_id: number; todos: BackendTodoItem[] }>("todo_update", ({ payload }) => {
                    if (payload.conversation_id !== conversationId) return;
                    ++todoRevision;
                    todos = payload.todos.map(mapBackendTodo);
                    publish();
                }),
                listen<{ type: string; data: AcpSessionStateSnapshotEvent }>(`conversation_event_${key}`, ({ payload }) => {
                    if (payload.type !== "acp_session_state_snapshot") return;
                    ++nativeRevision;
                    native = nativePlan(payload.data.state);
                    publish();
                }),
                listen("conversation_data_changed", refresh),
            ];
            subscriptions.push(...listeners);
            void Promise.all(listeners).then(() => { if (active) void refresh(); }).catch(error => publish(String(error)));
        }
        return () => {
            active = false;
            subscriptions.forEach(p => void p.then(off => off()).catch(console.error));
        };
    }, [conversations]);
    return plans;
}
