import { createContext, useCallback, useContext, useSyncExternalStore } from "react";
import type { GroupReactionSummary, GroupReactionUpdate } from "@/data/ButlerGroup";

/** One subscription per group window. Updating an old post must not remount the transcript or move its scroll position. */
export function createGroupReactionStore(groupId: number) {
    const latest = new Map<number, GroupReactionSummary>();
    const subscribers = new Map<number, Set<() => void>>();
    return {
        apply(update: GroupReactionUpdate) {
            if (update.group_id !== groupId || (latest.get(update.seq)?.version ?? -1) >= update.reactions.version) return;
            latest.set(update.seq, update.reactions);
            subscribers.get(update.seq)?.forEach(notify => notify());
        },
        get(seq: number, page?: GroupReactionSummary) {
            const live = latest.get(seq);
            return live && live.version >= (page?.version ?? 0) ? live : page;
        },
        subscribe(seq: number, notify: () => void) {
            const listeners = subscribers.get(seq) ?? new Set();
            subscribers.set(seq, listeners);
            listeners.add(notify);
            return () => {
                listeners.delete(notify);
                if (!listeners.size) subscribers.delete(seq);
            };
        },
    };
}

export const GroupReactionContext = createContext<ReturnType<typeof createGroupReactionStore> | null>(null);

export function useGroupReactionSummary(seq: number, page?: GroupReactionSummary) {
    const store = useContext(GroupReactionContext);
    const subscribe = useCallback((notify: () => void) => store?.subscribe(seq, notify) ?? (() => {}), [seq, store]);
    return useSyncExternalStore(subscribe, () => store?.get(seq, page) ?? page);
}
