import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useCallback, useEffect, useState } from "react";
import type { AppPlatform } from "@/hooks/use-platform";

const PLUGIN_THEME_REGISTRY_KEY = "aipp-plugin-theme-registry";

function readStorage(key: string): string | null {
    try {
        const storage = typeof window !== "undefined" ? window.localStorage : undefined;
        return typeof storage?.getItem === "function" ? storage.getItem(key) : null;
    } catch {
        return null;
    }
}

function applyStoredTheme() {
    if (typeof document === "undefined" || typeof window === "undefined") return;
    const root = document.documentElement;
    const mode = readStorage("theme-mode") || "system";
    const themeName = readStorage("theme-name") || "default";
    const systemDark = window.matchMedia?.("(prefers-color-scheme: dark)").matches ?? false;
    const isDark = mode === "dark" || (mode === "system" && systemDark);
    root.classList.toggle("dark", isDark);
    [...root.classList].forEach(cls => {
        if (cls.startsWith("theme-")) root.classList.remove(cls);
    });
    if (themeName && themeName !== "default") {
        root.classList.add(`theme-${themeName}`);
        const styleId = `aipp-plugin-theme-preload-${themeName}`;
        if (!document.getElementById(styleId) && !document.getElementById(`aipp-plugin-theme-${themeName}`)) {
            try {
                const raw = readStorage(PLUGIN_THEME_REGISTRY_KEY);
                const registry = raw ? JSON.parse(raw) : null;
                const item = registry?.[themeName];
                if (item?.variables && typeof item.variables === "object") {
                    const decls = Object.entries(item.variables)
                        .map(([k, v]) => {
                            const name = String(k || "").trim();
                            const val = String(v ?? "").trim();
                            return name && val ? `${name.startsWith("--") ? name : `--${name}`}: ${val};` : "";
                        })
                        .filter(Boolean)
                        .join("\n");
                    if (decls) {
                        const base = `.theme-${themeName}`;
                        const sel = item.mode === "dark" ? `${base}.dark` : item.mode === "both" ? base : `${base}:not(.dark)`;
                        const style = document.createElement("style");
                        style.id = styleId;
                        style.textContent = `${sel} {\n${decls}\n}`;
                        document.head.appendChild(style);
                    }
                }
            } catch {
                // Ignore malformed plugin theme cache
            }
        }
    }
}

/**
 * Keeps lightweight CUA windows (`cua_bar`, `cua_overlay`) synced with the user's
 * active AIPP theme (light/dark/built-in/plugin themes) without requiring extra Tauri permissions.
 */
export function useCuaTheme() {
    useEffect(() => {
        applyStoredTheme();
        const media = window.matchMedia?.("(prefers-color-scheme: dark)");
        const onChange = () => applyStoredTheme();
        media?.addEventListener?.("change", onChange);
        window.addEventListener("storage", onChange);
        let disposed = false;
        const unlisteners: Promise<() => void>[] = [];
        try {
            unlisteners.push(listen("theme-changed", () => { if (!disposed) applyStoredTheme(); }));
            unlisteners.push(listen("feature_config_changed", () => { if (!disposed) applyStoredTheme(); }));
        } catch {
            // Non-Tauri test environments
        }
        return () => {
            disposed = true;
            media?.removeEventListener?.("change", onChange);
            window.removeEventListener("storage", onChange);
            for (const p of unlisteners) void p.then(off => off()).catch(() => undefined);
        };
    }, []);
}

export interface CuaCapabilities {
    available: boolean;
    reason: string;
}

export type CuaControlAction =
    | "next_screen"
    | "move_screen"
    | "clear_annotations"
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
    voiceStarting?: boolean;
    voiceAvailable?: boolean;
    transcript?: string;
    sourceId: string | null;
    sourceName?: string;
    screenCount?: number;
    notice?: string;
    message?: string;
    hasAnnotations?: boolean;
    taskPaused?: boolean;
    taskRunning?: boolean;
    queryRunning?: boolean;
    transcribing?: boolean;
    viewOnly?: boolean;
    foregroundAllowed?: boolean;
    foregroundNeeded?: boolean;
    stepCount?: number;
    visionCalls?: number;
    progress?: string;
    confirmPrompt?: string | null;
}

// Include both submitted instructions and independent overlay work.
export function cuaProcessing(state: CuaState) {
    return state.phase === "active" && Boolean(
        (state.voice && state.transcribing) || state.queryRunning || (state.taskRunning && !state.taskPaused)
    );
}

export interface Annotation extends CuaState {
    origin?: [number, number];
    scale?: number;
    first?: boolean;
    actionPulse?: boolean;
    regions?: [number,number,number,number][];
    primary: { targetId: string; x: number; y: number; travelMs?: number } | null;
    caption: string;
    shapes: {
        targetId: string;
        caption?: string;
        kind: "rect" | "ellipse" | "line" | "arrow" | "polyline" | "polygon" | "path" | "text";
        rect: [number, number, number, number];
        points?: [number, number][];
        text?: string;
        color?: string | null;
        fill?: string | null;
        width?: number;
        size?: number;
        opacity?: number;
        order?: number;
    }[];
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

