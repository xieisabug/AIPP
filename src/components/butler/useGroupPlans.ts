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

/** 每个成员执行会话一份：内置待办与原生 Agent 计划各自带版本号，较早发出的读取不会覆盖事件推来的新值。 */
interface PlanSource {
    todos: TodoItem[];
    native?: TodoItem[];
    todoRevision: number;
    nativeRevision: number;
}

/** 群成员各自执行会话的规划（与私聊同源：get_todos / 原生 Agent 计划），`conversations` 是逗号分隔的会话 ID。 */
export function useGroupPlans(conversations: string) {
    const [plans, setPlans] = useState(new Map<number, MemberPlan>());
    useEffect(() => {
        let active = true;
        setPlans(new Map());
        const ids = conversations.split(",").filter(Boolean).map(Number);
        if (!ids.length) return;
        const sources = new Map<number, PlanSource>(ids.map(id => [id, { todos: [], todoRevision: 0, nativeRevision: 0 }]));
        const publish = (conversationId: number, error?: string) => {
            const source = sources.get(conversationId);
            if (active && source) setPlans(previous => new Map(previous).set(conversationId, { todos: source.native ?? source.todos, error }));
        };
        const refresh = async (conversationId: number) => {
            const source = sources.get(conversationId)!;
            const todoRead = ++source.todoRevision;
            const nativeRead = ++source.nativeRevision;
            try {
                const [stored, session] = await Promise.all([
                    invoke<BackendTodoItem[]>("get_todos", { conversationId }),
                    invoke<AcpConversationSessionState | null>("get_acp_session_state", { conversationId }),
                ]);
                if (todoRead === source.todoRevision) source.todos = stored.map(mapBackendTodo);
                if (nativeRead === source.nativeRevision) source.native = nativePlan(session);
                publish(conversationId);
            } catch (error) {
                if (todoRead === source.todoRevision || nativeRead === source.nativeRevision) publish(conversationId, String(error));
            }
        };
        const refreshAll = () => ids.forEach(id => void refresh(id));
        const subscriptions = [
            listen<{ conversation_id: number; todos: BackendTodoItem[] }>("todo_update", ({ payload }) => {
                const source = sources.get(payload.conversation_id);
                if (!source) return;
                ++source.todoRevision;
                source.todos = payload.todos.map(mapBackendTodo);
                publish(payload.conversation_id);
            }),
            listen("conversation_data_changed", refreshAll),
            ...ids.map(conversationId => listen<{ type: string; data: AcpSessionStateSnapshotEvent }>(`conversation_event_${conversationId}`, ({ payload }) => {
                if (payload.type !== "acp_session_state_snapshot") return;
                const source = sources.get(conversationId)!;
                ++source.nativeRevision;
                source.native = nativePlan(payload.data.state);
                publish(conversationId);
            })),
        ];
        // 先订阅再首读，订阅期间推来的更新不会丢。
        void Promise.all(subscriptions).then(() => { if (active) refreshAll(); })
            .catch(error => ids.forEach(id => publish(id, String(error))));
        return () => {
            active = false;
            subscriptions.forEach(p => void p.then(off => off()).catch(console.error));
        };
    }, [conversations]);
    return plans;
}
