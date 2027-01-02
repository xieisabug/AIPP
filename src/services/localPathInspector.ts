import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

export type LocalPathStatus = "file" | "directory" | "missing";

interface CacheEntry {
    status: LocalPathStatus;
    expiresAt: number;
}

const EXISTING_TTL_MS = 60_000;
const MISSING_TTL_MS = 15_000;
const MAX_CACHE_ENTRIES = 1000;
const BATCH_DELAY_MS = 16;
const MAX_PATHS_PER_REQUEST = 64;

const cache = new Map<string, CacheEntry>();
const pendingBatches = new Map<
    string,
    {
        conversationId?: number;
        paths: Map<string, Array<(status: LocalPathStatus) => void>>;
        timer: ReturnType<typeof setTimeout> | null;
    }
>();
const inFlight = new Map<string, Array<(status: LocalPathStatus) => void>>();

function cacheKey(conversationId: number | undefined, path: string): string {
    return `${conversationId ?? "global"}::${path}`;
}

function batchKey(conversationId: number | undefined): string {
    return conversationId === undefined ? "global" : String(conversationId);
}

function isValidStatus(value: unknown): value is LocalPathStatus {
    return value === "file" || value === "directory" || value === "missing";
}

function readCached(key: string): LocalPathStatus | null {
    const entry = cache.get(key);
    if (!entry) return null;
    if (Date.now() > entry.expiresAt) {
        cache.delete(key);
        return null;
    }
    return entry.status;
}

function writeCached(key: string, status: LocalPathStatus): void {
    if (cache.size >= MAX_CACHE_ENTRIES) {
        const oldestKey = cache.keys().next().value;
        if (oldestKey !== undefined) {
            cache.delete(oldestKey);
        }
    }
    const ttl = status === "missing" ? MISSING_TTL_MS : EXISTING_TTL_MS;
    cache.set(key, { status, expiresAt: Date.now() + ttl });
}

function flushBatch(bKey: string): void {
    const batch = pendingBatches.get(bKey);
    if (!batch) return;
    pendingBatches.delete(bKey);

    const paths = Array.from(batch.paths.keys());
    if (paths.length === 0) return;

    for (const [path, listeners] of batch.paths.entries()) {
        const key = cacheKey(batch.conversationId, path);
        const existing = inFlight.get(key);
        if (existing) {
            existing.push(...listeners);
        } else {
            inFlight.set(key, [...listeners]);
        }
    }

    for (let offset = 0; offset < paths.length; offset += MAX_PATHS_PER_REQUEST) {
        const chunk = paths.slice(offset, offset + MAX_PATHS_PER_REQUEST);
        void invoke<Record<string, string>>("inspect_chat_file_paths", {
            paths: chunk,
            conversationId: batch.conversationId,
        })
            .then((result) => {
                const record =
                    result && typeof result === "object" && !Array.isArray(result)
                        ? result
                        : null;
                for (const path of chunk) {
                    const key = cacheKey(batch.conversationId, path);
                    const rawStatus = record?.[path];
                    const status: LocalPathStatus = isValidStatus(rawStatus) ? rawStatus : "missing";
                    // 仅当返回了合法结果对象时缓存，避免单测全局 mock 污染缓存
                    if (record) {
                        writeCached(key, status);
                    }
                    const listeners = inFlight.get(key);
                    inFlight.delete(key);
                    listeners?.forEach((notify) => notify(status));
                }
            })
            .catch(() => {
                for (const path of chunk) {
                    const key = cacheKey(batch.conversationId, path);
                    const listeners = inFlight.get(key);
                    inFlight.delete(key);
                    listeners?.forEach((notify) => notify("missing"));
                }
            });
    }
}

function requestLocalPathStatus(
    path: string,
    conversationId: number | undefined,
    onResult: (status: LocalPathStatus) => void,
): () => void {
    const key = cacheKey(conversationId, path);
    const cached = readCached(key);
    if (cached !== null) {
        onResult(cached);
        return () => {};
    }

    let cancelled = false;
    const listener = (status: LocalPathStatus) => {
        if (!cancelled) {
            onResult(status);
        }
    };

    const existingInFlight = inFlight.get(key);
    if (existingInFlight) {
        existingInFlight.push(listener);
        return () => {
            cancelled = true;
        };
    }

    const bKey = batchKey(conversationId);
    let batch = pendingBatches.get(bKey);
    if (!batch) {
        batch = {
            conversationId,
            paths: new Map(),
            timer: null,
        };
        pendingBatches.set(bKey, batch);
    }
    const pathListeners = batch.paths.get(path);
    if (pathListeners) {
        pathListeners.push(listener);
    } else {
        batch.paths.set(path, [listener]);
    }
    if (batch.timer === null) {
        batch.timer = setTimeout(() => flushBatch(bKey), BATCH_DELAY_MS);
    }

    return () => {
        cancelled = true;
    };
}

/** 供单元测试清理缓存与待发送批次。 */
export function resetLocalPathInspectorCache(): void {
    cache.clear();
    inFlight.clear();
    for (const batch of pendingBatches.values()) {
        if (batch.timer !== null) {
            clearTimeout(batch.timer);
        }
    }
    pendingBatches.clear();
}

export function useLocalPathStatus(
    path: string | null,
    conversationId: number | undefined,
    enabled: boolean,
): LocalPathStatus | null {
    const key = path ? cacheKey(conversationId, path) : null;
    const [status, setStatus] = useState<LocalPathStatus | null>(() =>
        enabled && key ? readCached(key) : null,
    );

    useEffect(() => {
        if (!enabled || !path || !key) {
            setStatus(null);
            return;
        }
        const cached = readCached(key);
        if (cached !== null) {
            setStatus(cached);
            return;
        }
        setStatus(null);
        return requestLocalPathStatus(path, conversationId, setStatus);
    }, [enabled, path, conversationId, key]);

    return status;
}
