import { useEffect, useEffectEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";

type Destination =
    | { kind: "chat"; id: number | null }
    | { kind: "main" | "history" | "proactive_run"; id: number; title: string }
    | { kind: "group"; id: number }
    | { kind: "contact"; id: number; assistant: number };

/** Register first, then check for a click that arrived while the window was loading. */
export function useNotificationDestination(ready: boolean, open: (target: Destination) => void) {
    const openTarget = useEffectEvent(open);
    useEffect(() => {
        if (!ready) return;
        let disposed = false;
        let reads = Promise.resolve();
        const read = () => {
            reads = reads.then(async () => {
                if (disposed) return;
                const target = await invoke<Destination | null>("take_notification_destination");
                if (!disposed && target) openTarget(target);
            }).catch(error => console.warn("读取通知来源失败", error));
        };
        const listener = getCurrentWebviewWindow().listen("notification-destination-ready", read);
        void listener.then(read).catch(console.warn);
        return () => {
            disposed = true;
            void listener.then(stop => stop()).catch(console.warn);
        };
    }, [ready]);
}
