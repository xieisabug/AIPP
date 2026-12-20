import { useEffect, useRef, useState } from "react";
import { emit, listen } from "@tauri-apps/api/event";
import { usePlatform } from "@/hooks/use-platform";
import { useFocusedWindow } from "@/hooks/useFocusedWindow";
import { updateTaskbarBadge } from "@/services/taskbarBadge";
import type { ContactPreview } from "@/components/butler/ButlerContactList";
import type { ButlerGroupSummary } from "@/data/ButlerGroup";

const requestState = "taskbar-request-state";
const butlerUnread = "taskbar-butler-unread";
const askReading = "taskbar-ask-reading";

// 恢复的私聊需逐条查看，和当前私聊合计只占一个联系人。群聊沿用可见发言的回执。
export function countButlerUnread(
    assistants: readonly { id: number }[],
    previews: readonly Pick<ContactPreview, "assistantId" | "conversationId" | "unread" | "recovered">[],
    groups: readonly Pick<ButlerGroupSummary, "unread">[],
    readingConversation: number | null,
) {
    const contacts = new Set(assistants.map(assistant => assistant.id));
    contacts.add(0);
    const unread = new Set<number>();
    for (const row of previews) {
        if (!contacts.has(row.assistantId)) continue;
        if (row.recovered || (row.unread && row.conversationId !== readingConversation)) {
            unread.add(row.assistantId);
        }
    }
    return unread.size + groups.filter(group => group.unread).length;
}

// 三个窗口各自加载。先启动的窗口在普通聊天订阅完成后重新发送当前值。
export function useTaskbarSource(source: "ask" | "butler", value: number) {
    const platform = usePlatform();
    const focused = useFocusedWindow();
    const event = source === "ask" ? askReading : butlerUnread;
    const current = source === "ask" && !focused ? 0 : value;
    const latest = useRef(current);
    useEffect(() => {
        if (platform !== "windows") return;
        const subscription = listen(requestState, () => void emit(event, latest.current).catch(console.warn));
        return () => {
            void subscription.then(off => off()).catch(console.warn);
            void emit(event, 0).catch(console.warn);
        };
    }, [platform, event]);
    useEffect(() => {
        latest.current = current;
        if (platform === "windows") void emit(event, current).catch(console.warn);
    }, [platform, event, current]);
    useEffect(() => {
        if (platform === "windows" && focused) void emit("taskbar-window-shown").catch(console.warn);
    }, [platform, focused]);
}

export function useTaskbarBadge(windows: boolean, normalCount: number, markRead: (id: number) => void) {
    const askId = useRef(0);
    const [butlerCount, setButlerCount] = useState(0);
    const [refresh, setRefresh] = useState(0);
    useEffect(() => {
        if (!windows) return;
        let disposed = false;
        const restore = () => setRefresh(value => value + 1);
        const subscriptions = [
            listen<number>(butlerUnread, ({ payload }) => setButlerCount(payload)),
            listen<number>(askReading, ({ payload }) => {
                askId.current = payload;
                if (payload > 0) markRead(payload);
            }),
            listen("taskbar-window-shown", restore),
        ];
        void Promise.all(subscriptions).then(() => {
            if (!disposed) return emit(requestState);
        }).catch(console.warn);
        window.addEventListener("focus", restore);
        return () => {
            disposed = true;
            window.removeEventListener("focus", restore);
            subscriptions.forEach(subscription => void subscription.then(off => off()).catch(console.warn));
        };
    }, [windows, markRead]);
    useEffect(() => {
        if (windows) void updateTaskbarBadge(normalCount + butlerCount);
    }, [windows, normalCount, butlerCount, refresh]);
    return askId;
}
