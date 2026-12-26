import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useCallback, useEffect, useState } from "react";
import type { AppPlatform } from "@/hooks/use-platform";

export interface CuaCapabilities {
    available: boolean;
    reason: string;
}

export type CuaControlAction =
    | "pause"
    | "resume"
    | "allow_foreground"
    | "revoke_foreground"
    | "confirm_action"
    | "skip_action";

export interface CuaState {
    phase: "idle" | "connecting" | "active" | "disconnected" | "ending";
    conversationId: number | null;
    sessionId: string;
    scopeEpoch: number;
    turnRev: number;
    seq: number;
    voice: boolean;
    voiceAvailable?: boolean;
    transcript?: string;
    sourceId: string | null;
    sourceName?: string;
    notice?: string;
    message?: string;
    taskPaused?: boolean;
    taskRunning?: boolean;
    viewOnly?: boolean;
    foregroundAllowed?: boolean;
    foregroundNeeded?: boolean;
    stepCount?: number;
    visionCalls?: number;
    progress?: string;
    confirmPrompt?: string | null;
}

export interface Annotation extends CuaState {
    origin?: [number, number];
    scale?: number;
    first?: boolean;
    actionPulse?: boolean;
    regions?: [number,number,number,number][];
    primary: { targetId: string; x: number; y: number } | null;
    caption: string;
    shapes: { targetId: string; caption?: string; kind: "rect" | "ellipse"; rect: [number, number, number, number] }[];
}

export function expected({sessionId, scopeEpoch, turnRev}: CuaState) {
    return { sessionId, scopeEpoch, turnRev };
}

const UNAVAILABLE: CuaCapabilities = { available: false, reason: "" };
const WINDOWS_AVAILABLE: CuaCapabilities = { available: true, reason: "" };

/**
 * Desktop CUA availability gate:
 * - Windows is immediately available without an extra round trip.
 * - macOS and Linux query `cua_capabilities` and only expose UI when `available` is true.
 * - Mobile (`android` / `ios`) and non-desktop environments never invoke `cua_capabilities`.
 */
export function useCuaCapabilities(platform: AppPlatform | null, enabled: boolean): CuaCapabilities {
    const [detected, setDetected] = useState<{ platform: AppPlatform; result: CuaCapabilities } | null>(null);

    useEffect(() => {
        if (!enabled || (platform !== "macos" && platform !== "linux")) return;
        let cancelled = false;
        void invoke<CuaCapabilities>("cua_capabilities")
            .then(result => {
                if (cancelled) return;
                setDetected({
                    platform,
                    result: {
                        available: Boolean(result?.available),
                        reason: typeof result?.reason === "string" ? result.reason : "",
                    },
                });
            })
            .catch(() => {
                if (!cancelled) setDetected({ platform, result: UNAVAILABLE });
            });
        return () => { cancelled = true; };
    }, [enabled, platform]);

    if (!enabled) return UNAVAILABLE;
    if (platform === "windows") return WINDOWS_AVAILABLE;
    if (platform === "macos" || platform === "linux") {
        return detected?.platform === platform ? detected.result : UNAVAILABLE;
    }
    return UNAVAILABLE;
}

export function useCua<T extends CuaState = CuaState>(event: "cua:state" | "cua:annotation" = "cua:state") {
    const [state, setState] = useState<T>();
    const [error, setError] = useState("");
    const [revision, setRevision] = useState(0);
    const accept = useCallback((next: T) => {
        // seq never resets, including reconnect and end. The snapshot can lag behind the listener.
        setState(previous => !previous || next.seq > previous.seq ? next : previous);
    }, []);

    useEffect(() => {
        let disposed = false;
        let off: (() => void) | undefined;
        async function connect() {
            const unlisten = await getCurrentWebviewWindow().listen<T>(event, ({payload}) => {
                if (!disposed) accept(payload);
            });
            if (disposed) return unlisten();
            off = unlisten;
            const snapshot = await invoke<T>("cua_snapshot");
            if (!disposed) accept(snapshot);
        }
        connect().catch(reason => {
            if (!disposed) setError(String(reason));
        });
        return () => { disposed = true; off?.(); };
    }, [accept, event, revision]);

    function retry() {
        setError("");
        setRevision(value => value + 1);
    }
    return { state, accept, error, setError, retry };
}

