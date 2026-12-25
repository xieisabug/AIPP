import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useCallback, useEffect, useState } from "react";

export interface CuaState {
    phase: "idle" | "connecting" | "active" | "disconnected" | "ending";
    conversationId: number | null;
    sessionId: string;
    scopeEpoch: number;
    turnRev: number;
    seq: number;
    voice: boolean;
    sourceId: string | null;
    sourceName?: string;
    notice?: string;
    message?: string;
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

