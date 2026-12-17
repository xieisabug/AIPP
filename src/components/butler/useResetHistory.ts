import { invoke } from "@tauri-apps/api/core";
import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { toast } from "sonner";
import type { AgentActivityEvent, Message } from "@/data/Conversation";
import type { MCPToolCall } from "@/data/MCPToolCall";
import { savedCallEvent } from "@/utils/savedCallEvent";
import type { InteractionRow } from "./butlerInteractions";
import { withPeerTimeline, type PeerPost } from "./butlerTimeline";
import { reportedProgressByMessage } from "./reportedProgress";
import { afterSendMotion } from "../conversation/sendMotion";

const persistedAgentActivitiesCache = new WeakMap<Message, AgentActivityEvent[]>();

export function readPersistedAgentActivities(message: Message): AgentActivityEvent[] {
    const cached = persistedAgentActivitiesCache.get(message);
    if (cached) {
        return cached;
    }
    let activities: AgentActivityEvent[] = [];
    if (message.metadata_json) {
        try {
            const metadata = JSON.parse(message.metadata_json) as {
                agent_activities?: AgentActivityEvent[];
            };
            activities = (metadata.agent_activities ?? []).filter(
                (activity) => activity?.item_id && activity.agent_kind,
            );
        } catch {
            activities = [];
        }
    }
    persistedAgentActivitiesCache.set(message, activities);
    return activities;
}

interface Cursor {
    conversation_id: number;
    before: number | null;
}

interface HistoryPage {
    conversation_id: number;
    boundary: boolean;
    messages: Message[];
    calls: MCPToolCall[];
    posts: PeerPost[];
    interactions: InteractionRow[];
    next: Cursor | null;
}

function resetNotice(id: number): Message {
    return {
        id: -8_000_000_000_000 - id, conversation_id: id, message_type: "butler_reset",
        content: "已清空上下文", created_time: new Date(0), llm_model_id: null,
        start_time: null, finish_time: null, token_count: 0, input_token_count: 0,
        output_token_count: 0, regenerate: null, butler_archive: true,
    };
}

export function archivedTranscript(page: HistoryPage): Message[] {
    const id = page.conversation_id;
    const calls = new Map(page.calls.map(call => [call.id, savedCallEvent(call)]));
    const messages = page.messages.filter(row => row.message_type !== "system" && row.message_type !== "tool_result");
    const activities = messages.flatMap(readPersistedAgentActivities);
    const reports = reportedProgressByMessage(id, activities, calls.values(), page.interactions);
    const rows = withPeerTimeline(messages, new Set(), page.posts, id, page.interactions, [],
        calls, reports, activities).map(row => ({ ...row, butler_archive: true }));
    return page.boundary ? [...rows, resetNotice(id)] : rows;
}

interface History {
    owner: number;
    rows: Message[];
    next?: Cursor | null;
    depth: number;
    reload?: boolean;
    failed?: boolean;
}

const empty: Message[] = [];

/** Only the rendered transcript sees archive rows. The live snapshot, draft, sidebar,
 * costs and model input stay scoped to the new execution conversation. */
export function useResetHistory(thread: string | undefined, owner: number, live: Message[],
    scroller: RefObject<HTMLDivElement | null>, target: number | null, ready: boolean) {
    const longLiveList = live.length > 80;
    const [history, setHistory] = useState<History>({ owner, rows: empty, depth: 0 });
    const previous = useRef<{ thread?: string; owner: number; rows: Message[] } | null>(null);
    if (!Object.is(history.owner, owner)) {
        // Keep the last screen while validating the new link. Never carry pending
        // approvals or queued bubbles across a reset.
        const old = previous.current;
        const resetting = thread && old?.thread === thread && old.owner !== owner;
        const rows = resetting ? [...history.rows, ...old.rows
            .filter(row => !row.butler_live_item_key && row.message_type !== "butler_processing" && !row.sendStatus)
            .map(row => ({ ...row, butler_archive: true })), resetNotice(old.owner)].slice(-40) : empty;
        setHistory({ owner, rows, depth: 0 });
    }
    useLayoutEffect(() => {
        previous.current = { thread, owner, rows: live };
    }, [thread, owner, live]);

    const rows = thread && history.owner === owner ? history.rows : empty;
    const searching = !!thread && target !== null && !history.failed && history.next !== null &&
        !rows.some(row => row.id === target) && !live.some(row => row.id === target);
    useEffect(() => {
        const container = scroller.current;
        if (!thread || !container || !owner || history.owner !== owner || history.failed) return;
        if (!history.reload && history.next === null) return;
        let stopped = false;
        let busy = false;
        let frame = 0;
        // A virtualized thread can report scrollTop=0 while it still measures its
        // first rows. Only its actual scroll events can request the first page.
        const waitForScroll = longLiveList && !searching && !history.reload &&
            history.next === undefined && history.rows.length === 0;
        // One raw batch per effect. A switch, sync or cursor change discards it.
        // Nothing is projected, highlighted or rendered until the reader gets close.
        let prefetched: HistoryPage[] | undefined;
        let lastTop = container.scrollTop;
        let lastTime = performance.now();
        let lead = 0;
        const load = async () => {
            if (busy || stopped || !ready) return;
            const first = history.next === undefined || history.reload;
            if (longLiveList && first && !searching && container.querySelector('[data-aipp-initial-bottom-positioning="true"]')) {
                cancelAnimationFrame(frame);
                frame = requestAnimationFrame(load);
                return;
            }
            const now = performance.now();
            const top = container.scrollTop;
            if (top !== lastTop) {
                lead = Math.max(0, lastTop - top) * 300 / Math.max(8, now - lastTime);
                lastTop = top;
                lastTime = now;
            }
            const height = container.clientHeight;
            const needed = () => searching || (first && history.rows.length > 0) ||
                container.scrollTop <= Math.max(350, height * 0.8);
            const prefetchDistance = Math.min(height * 4, height * 2 + lead);
            if (!needed() && (prefetched || top > prefetchDistance)) return;
            busy = true;
            try {
                let next = first ? null : history.next;
                const pages: Message[][] = [];
                const count = history.reload ? Math.max(1, history.depth) : first
                    ? Math.max(1, history.rows.filter(row => row.message_type === "butler_reset").length)
                    : 1;
                do {
                    const batch: HistoryPage[] = prefetched ?? await invoke<HistoryPage[]>("list_butler_reset_history", {
                        conversationId: owner, cursor: next,
                    });
                    if (stopped) return;
                    if (!pages.length && !needed()) {
                        prefetched = batch;
                        busy = false;
                        return;
                    }
                    prefetched = undefined;
                    next = batch.at(-1)?.next ?? null;
                    for (const page of batch) pages.push(archivedTranscript(page));
                } while (next && pages.length < count);
                const older = pages.reverse().flat();
                afterSendMotion(() => {
                    if (stopped) return;
                    setHistory({
                        owner, rows: first ? older : [...older, ...history.rows],
                        next, depth: (first ? 0 : history.depth) + pages.length,
                    });
                });
            } catch (error) {
                if (stopped) return;
                if (!needed()) {
                    busy = false;
                    return;
                }
                setHistory({ ...history, failed: true });
                toast.error("读取重置前的消息失败，" + String(error), {
                    action: { label: "重试", onClick: () => setHistory(current =>
                        current.owner === owner ? { ...current, failed: false } : current) },
                });
            }
        };
        const observer = new ResizeObserver(() => void load());
        if (!waitForScroll) {
            frame = requestAnimationFrame(load);
            observer.observe(container);
        }
        container.addEventListener("scroll", load, { passive: true });
        return () => {
            stopped = true;
            cancelAnimationFrame(frame);
            observer.disconnect();
            container.removeEventListener("scroll", load);
        };
    }, [thread, scroller, owner, history, searching, ready, longLiveList]);

    const invalidate = () => {
        if (thread) setHistory(old => ({ ...old, reload: true, failed: false }));
    };
    return { rows, searching, invalidate };
}
