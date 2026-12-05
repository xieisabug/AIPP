import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
    fetchButlerPeerPosts,
    getCachedButlerPeerPosts,
} from "@/services/conversationSnapshotCache";
import type { PeerPost } from "./butlerTimeline";

export function useButlerPeerTimeline(id: number, enabled: boolean) {
    const [snapshot, setSnapshot] = useState<{ id: number; posts: PeerPost[]; error?: string }>();
    useEffect(() => {
        if (!enabled || !id) return;
        let active = true;
        let revision = 0;
        const cached = getCachedButlerPeerPosts(id);
        if (cached) {
            setSnapshot({ id, posts: cached });
        }
        const refresh = async (force = false) => {
            const request = ++revision;
            try {
                const posts = await fetchButlerPeerPosts(id, { force });
                if (active && request === revision) setSnapshot({ id, posts });
            } catch (e) {
                console.error("[Butler] timeline refresh", { conversationId: id, error: e });
                if (active && request === revision) setSnapshot(last => ({ id, posts: last?.id === id ? last.posts : [], error: String(e) }));
            }
        };
        const refreshForced = () => { void refresh(true); };
        const subscriptions = ["butler_peer_changed", "butler_task_created", "butler_task_updated", "butler_task_completed"]
            .map(event => listen(event, refreshForced));
        void refresh(Boolean(cached));
        window.addEventListener("focus", refreshForced);
        return () => {
            active = false;
            window.removeEventListener("focus", refreshForced);
            subscriptions.forEach(subscription => void subscription.then(stop => stop()).catch(console.warn));
        };
    }, [id, enabled]);
    if (!enabled || !id) return undefined;
    if (snapshot?.id === id) return snapshot;
    const cached = getCachedButlerPeerPosts(id);
    return cached ? { id, posts: cached } : undefined;
}
