import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

/** Refresh once after a running turn stays idle. A live event supersedes a late initial snapshot. */
export function subscribeConversationIdle(conversationId: number, settleDelayMs: number, onSettled: () => void) {
    let disposed = false;
    let wasRunning = false;
    let sawSnapshot = false;
    let settleTimer: ReturnType<typeof setTimeout> | null = null;

    const clearSettleTimer = () => {
        if (settleTimer !== null) {
            clearTimeout(settleTimer);
            settleTimer = null;
        }
    };

    const handleRunningChange = (isRunning: boolean) => {
        if (isRunning) {
            wasRunning = true;
            clearSettleTimer();
            return;
        }
        if (wasRunning) {
            wasRunning = false;
            clearSettleTimer();
            settleTimer = setTimeout(() => {
                settleTimer = null;
                if (!disposed) {
                    onSettled();
                }
            }, settleDelayMs);
        }
    };

    void invoke<{ is_running?: boolean }>("get_conversation_runtime_state", {
        conversationId,
    })
        .then((runtime) => {
            if (!disposed && !sawSnapshot && runtime?.is_running === true) {
                wasRunning = true;
            }
        })
        .catch(() => {});

    const unlistenPromise = listen<{
        type?: string;
        data?: { state?: { is_running?: boolean } };
    }>(`conversation_event_${conversationId}`, (event) => {
        if (disposed || event.payload?.type !== "runtime_state_snapshot") return;
        const isRunning = event.payload.data?.state?.is_running;
        if (typeof isRunning !== "boolean") return;
        sawSnapshot = true;
        handleRunningChange(isRunning);
    });

    return () => {
        disposed = true;
        clearSettleTimer();
        void unlistenPromise.then((stop) => stop()).catch(() => {});
    };
}
