import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { ArtifactVersionRef } from "@/data/ArtifactCollection";

export type StorageTarget =
    | ({ kind: "version" } & ArtifactVersionRef)
    | { kind: "collection"; id: number }
    | { kind: "preview"; key: string };

export interface StorageBinding {
    db_id: string | null;
    private_id: string | null;
    read_only: boolean;
    title?: string | null;
}

export function useArtifactStorage(target?: StorageTarget) {
    const key = target && JSON.stringify(target);
    const [response, setResponse] = useState<{ key: string; binding?: StorageBinding; error?: string }>();
    const [revision, setRevision] = useState(0);
    const retry = useCallback(() => setRevision(value => value + 1), []);
    useEffect(() => {
        if (!key) return;
        let active = true;
        let request = 0;
        const refresh = async () => {
            const sequence = ++request;
            try {
                const binding = await invoke<StorageBinding>("artifact_storage_binding", { target: JSON.parse(key) });
                if (active && sequence === request) setResponse({ key, binding });
            } catch (error) {
                if (active && sequence === request) setResponse({ key, error: String(error) });
            }
        };
        const subscription = listen("artifact-storage-changed", refresh);
        void subscription.then(refresh, refresh);
        return () => {
            active = false;
            void subscription.then(stop => stop()).catch(() => {});
        };
    }, [key, revision]);
    const current = response?.key === key ? response : undefined;
    return { binding: current?.binding, error: current?.error, retry };
}
