import { emit } from "@tauri-apps/api/event";
import { afterEach, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { subscribeConversationIdle } from "./subscribeConversationIdle";

afterEach(() => {
    vi.useRealTimers();
    clearAllMockHandlers();
});

it("should ignore late snapshots, cancel interrupted idle periods and stop on unmount", async () => {
    vi.useFakeTimers();
    let finish!: (value: { is_running: boolean }) => void;
    const initial = new Promise(resolve => { finish = resolve; });
    mockInvokeHandler("get_conversation_runtime_state", () => initial);
    const refresh = vi.fn();
    const stop = subscribeConversationIdle(37, 100, refresh);
    const running = (is_running: boolean) => emit("conversation_event_37", {
        type: "runtime_state_snapshot", data: { state: { is_running } },
    });
    await running(false);
    finish({ is_running: true });
    await vi.advanceTimersByTimeAsync(1);
    await running(false);
    await vi.advanceTimersByTimeAsync(100);
    expect(refresh).not.toHaveBeenCalled();
    await running(true);
    await running(false);
    await running(true);
    await vi.advanceTimersByTimeAsync(100);
    expect(refresh).not.toHaveBeenCalled();
    await running(false);
    await vi.advanceTimersByTimeAsync(100);
    expect(refresh).toHaveBeenCalledTimes(1);
    await running(true);
    await running(false);
    stop();
    await vi.advanceTimersByTimeAsync(100);
    expect(refresh).toHaveBeenCalledTimes(1);
});
