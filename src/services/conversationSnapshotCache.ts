import { invoke } from "@tauri-apps/api/core";
import type { ConversationWithMessages, QueuedConversationMessage } from "@/data/Conversation";
import type { MCPToolCall } from "@/data/MCPToolCall";
import type { InteractionRow } from "@/components/butler/butlerInteractions";
import type { PeerPost } from "@/components/butler/butlerTimeline";

const MAX_CACHED_CONVERSATIONS = 24;
const MAX_APPROX_CACHE_CHARS = 12_000_000;
const MAX_SINGLE_SNAPSHOT_CACHE_CHARS = 4_000_000;
const PREFETCH_FRESH_MS = 15_000;
const MAX_CONCURRENT_PREFETCHES = 2;
const EVICT_PREFETCH_COOLDOWN_MS = 10_000;
const MCP_INFLIGHT_DEDUPE_MS = 150;

interface CachedConversationEntry {
    snapshot?: ConversationWithMessages;
    snapshotAt: number;
    approxChars: number;
    mcpToolCalls?: MCPToolCall[];
    mcpToolCallsAt: number;
    butlerInteractions?: InteractionRow[];
    butlerInteractionsAt: number;
    butlerPeerPosts?: PeerPost[];
    butlerPeerPostsAt: number;
    queuedMessages?: QueuedConversationMessage[];
}

const cache = new Map<number, CachedConversationEntry>();
let totalApproxChars = 0;

type SnapshotAction = "heap" | "open" | "refresh" | "prefetch" | "skip_oversized" | "skip_throttled"
    | "hit" | "store" | "oversized" | "evict" | "invalidate" | "clear" | "failed" | "received" | "probe";

export interface WindowMemoryProbeMetrics {
    hidden: boolean;
    focused: boolean;
    domNodes: number;
    svgNodes: number;
    canvases: number;
    iframes: number;
    activeAvatars: number;
    alertingAvatars: number;
    pendingApprovals: number;
    inFlightSnapshots: number;
    inFlightPrefetches: number;
    oversizedConversations: number;
}

// Windows only. Never pass a snapshot or an exception across the diagnostics boundary.
const diagnostics = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window
    && /Windows NT/.test(navigator.userAgent);
let lastHit: { id: number; at: number } | undefined;

function recordSnapshot(
    action: SnapshotAction,
    conversationId?: number,
    snapshotChars?: number,
    elapsedMs?: number,
    probe?: WindowMemoryProbeMetrics,
) {
    if (!diagnostics) return;
    // Cache lookups also happen during render, sometimes on every stream update.
    if (action === "hit" && conversationId !== undefined) {
        const at = performance.now();
        if (lastHit?.id === conversationId && at - lastHit.at < 1000) return;
        lastHit = { id: conversationId, at };
    }
    const heap = (performance as Performance & {
        memory?: { usedJSHeapSize: number; jsHeapSizeLimit: number };
    }).memory;
    void invoke("record_snapshot_event", {
        event: {
            action, conversationId, snapshotChars, elapsedMs,
            entries: cache.size, cacheChars: totalApproxChars,
            heapUsed: heap?.usedJSHeapSize, heapLimit: heap?.jsHeapSizeLimit,
            ...(probe ? { probe } : {}),
        },
    }).catch(() => {});
}

export function collectWindowMemoryProbe(): WindowMemoryProbeMetrics {
    const doc = typeof document !== "undefined" ? document : undefined;
    return {
        hidden: doc ? doc.hidden : false,
        focused: doc && typeof doc.hasFocus === "function" ? doc.hasFocus() : false,
        domNodes: doc ? doc.getElementsByTagName("*").length : 0,
        svgNodes: doc ? doc.getElementsByTagName("svg").length : 0,
        canvases: doc ? doc.getElementsByTagName("canvas").length : 0,
        iframes: doc ? doc.getElementsByTagName("iframe").length : 0,
        activeAvatars: doc ? doc.querySelectorAll('[data-avatar-active="true"]').length : 0,
        alertingAvatars: doc ? doc.querySelectorAll('[data-avatar-state="alerting"]').length : 0,
        pendingApprovals: doc ? doc.querySelectorAll('[aria-label="待审批"]').length : 0,
        inFlightSnapshots: snapshotInFlight.size,
        inFlightPrefetches: prefetchInFlight.size,
        oversizedConversations: oversizedSnapshots.size,
    };
}

if (diagnostics) {
    const timer = "memory" in performance
        ? window.setInterval(() => recordSnapshot("heap"), 30_000)
        : null;
    let stopProbe: (() => void) | undefined;
    let disposed = false;
    void import("@tauri-apps/api/event")
        .then(({ listen }) => listen("memory-diagnostics-probe", () => {
            if (!disposed) {
                recordSnapshot("probe", undefined, undefined, undefined, collectWindowMemoryProbe());
            }
        }))
        .then((unlisten) => {
            if (disposed) unlisten();
            else stopProbe = unlisten;
        })
        .catch(() => {});
    import.meta.hot?.dispose(() => {
        disposed = true;
        if (timer !== null) window.clearInterval(timer);
        stopProbe?.();
    });
}

const snapshotInFlight = new Map<number, Promise<ConversationWithMessages>>();
const prefetchInFlight = new Set<number>();
const mcpInFlight = new Map<number, Promise<MCPToolCall[]>>();
const interactionsInFlight = new Map<number, Promise<InteractionRow[]>>();
const peerPostsInFlight = new Map<number, Promise<PeerPost[]>>();

const snapshotEpochs = new Map<number, number>();
/** Conversations whose last snapshot was too large to cache; background prefetch skips them until invalidated. */
const oversizedSnapshots = new Set<number>();
/** Conversations recently evicted under memory pressure; skip rapid re-prefetch to prevent hover thrashing. */
const recentlyEvicted = new Map<number, number>();
const mcpEpochs = new Map<number, number>();
const interactionsEpochs = new Map<number, number>();
const peerPostsEpochs = new Map<number, number>();

function estimateSnapshotChars(snapshot: ConversationWithMessages): number {
    let total = 256;
    for (const message of snapshot.messages) {
        total += (message.content?.length ?? 0)
            + (message.metadata_json?.length ?? 0)
            + (message.tool_calls_json?.length ?? 0);
        if (message.attachment_list) {
            for (const att of message.attachment_list) {
                total += (att.attachment_content?.length ?? 0) + (att.attachment_url?.length ?? 0);
            }
        }
    }
    return total;
}

function bumpEpoch(map: Map<number, number>, id?: number): number {
    if (id === undefined) {
        for (const [key, value] of map) {
            map.set(key, value + 1);
        }
        return 0;
    }
    const next = (map.get(id) ?? 0) + 1;
    map.set(id, next);
    return next;
}

function getOrCreateEntry(conversationId: number): CachedConversationEntry {
    const existing = cache.get(conversationId);
    if (existing) {
        // Refresh LRU recency
        cache.delete(conversationId);
        cache.set(conversationId, existing);
        return existing;
    }
    const entry: CachedConversationEntry = {
        snapshotAt: 0,
        approxChars: 0,
        mcpToolCallsAt: 0,
        butlerInteractionsAt: 0,
        butlerPeerPostsAt: 0,
    };
    cache.set(conversationId, entry);
    return entry;
}

function evictIfNeeded(protectedId?: number): void {
    for (const [id, entry] of cache) {
        if (cache.size <= MAX_CACHED_CONVERSATIONS && totalApproxChars <= MAX_APPROX_CACHE_CHARS) {
            break;
        }
        if (id === protectedId) {
            continue;
        }
        totalApproxChars = Math.max(0, totalApproxChars - entry.approxChars);
        cache.delete(id);
        recentlyEvicted.set(id, Date.now());
        recordSnapshot("evict", id, entry.approxChars);
    }
}

export function getCachedConversationSnapshot(
    conversationId: number,
): ConversationWithMessages | undefined {
    const entry = cache.get(conversationId);
    if (!entry?.snapshot) return undefined;
    // Touch LRU order
    cache.delete(conversationId);
    cache.set(conversationId, entry);
    recordSnapshot("hit", conversationId, entry.approxChars);
    return entry.snapshot;
}

export function setCachedConversationSnapshot(
    conversationId: number,
    snapshot: ConversationWithMessages,
): void {
    const approxChars = estimateSnapshotChars(snapshot);
    if (approxChars > MAX_SINGLE_SNAPSHOT_CACHE_CHARS) {
        // Keep RAM bounded for conversations with huge inline base64 attachments.
        const existing = cache.get(conversationId);
        if (existing) {
            totalApproxChars = Math.max(0, totalApproxChars - existing.approxChars);
            existing.snapshot = undefined;
            existing.snapshotAt = 0;
            existing.approxChars = 0;
        }
        oversizedSnapshots.add(conversationId);
        recordSnapshot("oversized", conversationId, approxChars);
        return;
    }
    oversizedSnapshots.delete(conversationId);
    recentlyEvicted.delete(conversationId);
    const entry = getOrCreateEntry(conversationId);
    totalApproxChars = Math.max(0, totalApproxChars - entry.approxChars) + approxChars;
    entry.snapshot = snapshot;
    entry.snapshotAt = Date.now();
    entry.approxChars = approxChars;
    evictIfNeeded(conversationId);
    recordSnapshot("store", conversationId, approxChars);
}

export function fetchConversationWithMessages(
    conversationId: number,
    options?: { force?: boolean; prefetch?: boolean },
): Promise<ConversationWithMessages> {
    if (!options?.force) {
        const existing = snapshotInFlight.get(conversationId);
        if (existing) return existing;
    }
    const epoch = snapshotEpochs.get(conversationId) ?? 0;
    const start = performance.now();
    const isPrefetch = Boolean(options?.prefetch);
    if (isPrefetch) prefetchInFlight.add(conversationId);
    recordSnapshot(isPrefetch ? "prefetch" : options?.force ? "refresh" : "open", conversationId);
    const request = invoke<ConversationWithMessages>("get_conversation_with_messages", {
        conversationId,
    })
        .then((result) => {
            recordSnapshot("received", conversationId, undefined, Math.round(performance.now() - start));
            if ((snapshotEpochs.get(conversationId) ?? 0) === epoch) {
                setCachedConversationSnapshot(conversationId, result);
            }
            return result;
        }, (error) => {
            recordSnapshot("failed", conversationId, undefined, Math.round(performance.now() - start));
            throw error;
        })
        .finally(() => {
            if (isPrefetch) prefetchInFlight.delete(conversationId);
            if (snapshotInFlight.get(conversationId) === request) {
                snapshotInFlight.delete(conversationId);
            }
        });
    snapshotInFlight.set(conversationId, request);
    return request;
}

export function getCachedMcpToolCalls(conversationId: number): MCPToolCall[] | undefined {
    return cache.get(conversationId)?.mcpToolCalls;
}

export function fetchMcpToolCallsByConversation(
    conversationId: number,
    options?: { force?: boolean },
): Promise<MCPToolCall[]> {
    const existing = mcpInFlight.get(conversationId);
    if (existing && !options?.force) {
        return existing;
    }
    // Even across sibling hooks mounting in the same commit (useConversationEvents,
    // useAskUserQuestion, usePreviewFile), share a freshly completed result within 150ms.
    const cached = cache.get(conversationId);
    if (!options?.force && cached?.mcpToolCalls && Date.now() - cached.mcpToolCallsAt < MCP_INFLIGHT_DEDUPE_MS) {
        return Promise.resolve(cached.mcpToolCalls);
    }
    const epoch = mcpEpochs.get(conversationId) ?? 0;
    const request = invoke<MCPToolCall[]>("get_mcp_tool_calls_by_conversation", {
        conversationId,
    })
        .then((calls) => {
            if ((mcpEpochs.get(conversationId) ?? 0) === epoch) {
                const entry = getOrCreateEntry(conversationId);
                entry.mcpToolCalls = calls;
                entry.mcpToolCallsAt = Date.now();
                evictIfNeeded(conversationId);
            }
            return calls;
        })
        .finally(() => {
            if (mcpInFlight.get(conversationId) === request) {
                mcpInFlight.delete(conversationId);
            }
        });
    mcpInFlight.set(conversationId, request);
    return request;
}

export function getCachedButlerInteractions(conversationId: number): InteractionRow[] | undefined {
    return cache.get(conversationId)?.butlerInteractions;
}

export function fetchButlerInteractions(
    conversationId: number,
    options?: { force?: boolean },
): Promise<InteractionRow[]> {
    if (!options?.force) {
        const existing = interactionsInFlight.get(conversationId);
        if (existing) return existing;
    }
    const epoch = interactionsEpochs.get(conversationId) ?? 0;
    const request = invoke<InteractionRow[]>("list_butler_interactions", {
        conversationId,
    })
        .then((rows) => {
            if ((interactionsEpochs.get(conversationId) ?? 0) === epoch) {
                const entry = getOrCreateEntry(conversationId);
                entry.butlerInteractions = rows;
                entry.butlerInteractionsAt = Date.now();
                evictIfNeeded(conversationId);
            }
            return rows;
        })
        .finally(() => {
            if (interactionsInFlight.get(conversationId) === request) {
                interactionsInFlight.delete(conversationId);
            }
        });
    interactionsInFlight.set(conversationId, request);
    return request;
}

export function getCachedButlerPeerPosts(conversationId: number): PeerPost[] | undefined {
    return cache.get(conversationId)?.butlerPeerPosts;
}

export function fetchButlerPeerPosts(
    conversationId: number,
    options?: { force?: boolean },
): Promise<PeerPost[]> {
    if (!options?.force) {
        const existing = peerPostsInFlight.get(conversationId);
        if (existing) return existing;
    }
    const epoch = peerPostsEpochs.get(conversationId) ?? 0;
    const request = invoke<PeerPost[]>("list_butler_peer_posts", {
        conversationId,
    })
        .then((posts) => {
            if ((peerPostsEpochs.get(conversationId) ?? 0) === epoch) {
                const entry = getOrCreateEntry(conversationId);
                entry.butlerPeerPosts = posts;
                entry.butlerPeerPostsAt = Date.now();
                evictIfNeeded(conversationId);
            }
            return posts;
        })
        .finally(() => {
            if (peerPostsInFlight.get(conversationId) === request) {
                peerPostsInFlight.delete(conversationId);
            }
        });
    peerPostsInFlight.set(conversationId, request);
    return request;
}

export function getCachedQueuedMessages(
    conversationId: number,
): QueuedConversationMessage[] | undefined {
    return cache.get(conversationId)?.queuedMessages;
}

export function setCachedQueuedMessages(
    conversationId: number,
    queued: QueuedConversationMessage[],
): void {
    const entry = getOrCreateEntry(conversationId);
    entry.queuedMessages = queued;
    evictIfNeeded(conversationId);
}

export function invalidateConversationMcpToolCalls(conversationId?: number): void {
    bumpEpoch(mcpEpochs, conversationId);
    if (conversationId === undefined) {
        mcpInFlight.clear();
        for (const entry of cache.values()) {
            entry.mcpToolCalls = undefined;
            entry.mcpToolCallsAt = 0;
        }
        return;
    }
    mcpInFlight.delete(conversationId);
    const entry = cache.get(conversationId);
    if (entry) {
        entry.mcpToolCalls = undefined;
        entry.mcpToolCallsAt = 0;
    }
}

export function invalidateConversationSnapshot(conversationId?: number): void {
    bumpEpoch(snapshotEpochs, conversationId);
    bumpEpoch(mcpEpochs, conversationId);
    bumpEpoch(interactionsEpochs, conversationId);
    bumpEpoch(peerPostsEpochs, conversationId);
    if (conversationId === undefined) {
        snapshotInFlight.clear();
        prefetchInFlight.clear();
        mcpInFlight.clear();
        interactionsInFlight.clear();
        peerPostsInFlight.clear();
        oversizedSnapshots.clear();
        recentlyEvicted.clear();
        cache.clear();
        totalApproxChars = 0;
        recordSnapshot("clear");
        return;
    }
    oversizedSnapshots.delete(conversationId);
    recentlyEvicted.delete(conversationId);
    snapshotInFlight.delete(conversationId);
    prefetchInFlight.delete(conversationId);
    mcpInFlight.delete(conversationId);
    interactionsInFlight.delete(conversationId);
    peerPostsInFlight.delete(conversationId);
    const entry = cache.get(conversationId);
    if (entry) {
        totalApproxChars = Math.max(0, totalApproxChars - entry.approxChars);
        cache.delete(conversationId);
    }
    recordSnapshot("invalidate", conversationId);
}

export function prefetchConversation(
    conversationId: number,
    options?: { butler?: boolean },
): void {
    if (!Number.isSafeInteger(conversationId) || conversationId <= 0) return;
    const now = Date.now();
    const entry = cache.get(conversationId);
    const evictedAt = recentlyEvicted.get(conversationId);
    if (evictedAt !== undefined) {
        if (now - evictedAt < EVICT_PREFETCH_COOLDOWN_MS) {
            recordSnapshot("skip_throttled", conversationId);
            return;
        }
        recentlyEvicted.delete(conversationId);
    }

    // A snapshot that was already too large to cache would only be pulled again and thrown away.
    const needsSnapshot = !entry?.snapshot || now - entry.snapshotAt > PREFETCH_FRESH_MS;
    if (oversizedSnapshots.has(conversationId)) {
        recordSnapshot("skip_oversized", conversationId);
    } else if (needsSnapshot) {
        if (!snapshotInFlight.has(conversationId) && prefetchInFlight.size >= MAX_CONCURRENT_PREFETCHES) {
            recordSnapshot("skip_throttled", conversationId);
            return;
        }
        void fetchConversationWithMessages(conversationId, { prefetch: true }).catch(() => {});
    }
    if (!entry?.mcpToolCalls || now - entry.mcpToolCallsAt > PREFETCH_FRESH_MS) {
        void fetchMcpToolCallsByConversation(conversationId).catch(() => {});
    }
    if (options?.butler) {
        if (!entry?.butlerInteractions || now - entry.butlerInteractionsAt > PREFETCH_FRESH_MS) {
            void fetchButlerInteractions(conversationId).catch(() => {});
        }
        if (!entry?.butlerPeerPosts || now - entry.butlerPeerPostsAt > PREFETCH_FRESH_MS) {
            void fetchButlerPeerPosts(conversationId).catch(() => {});
        }
    }
}

/** Invalidation version of one conversation's snapshot; changes whenever its cached content is dropped. */
export function getConversationSnapshotEpoch(conversationId: number): number {
    return snapshotEpochs.get(conversationId) ?? 0;
}

export function clearConversationSnapshotCache(): void {
    cache.clear();
    oversizedSnapshots.clear();
    recentlyEvicted.clear();
    totalApproxChars = 0;
    snapshotInFlight.clear();
    prefetchInFlight.clear();
    mcpInFlight.clear();
    interactionsInFlight.clear();
    peerPostsInFlight.clear();
    snapshotEpochs.clear();
    mcpEpochs.clear();
    interactionsEpochs.clear();
    peerPostsEpochs.clear();
}
