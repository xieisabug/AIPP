import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useAvatarPerformance } from "./useAvatarPerformance";

describe("useAvatarPerformance throttling and dirty-write suppression", () => {
    afterEach(() => {
        vi.restoreAllMocks();
        vi.unstubAllGlobals();
    });

    it("caps 240Hz rAF callbacks to targetFps and skips unchanged morph motion values", () => {
        const callbacks: FrameRequestCallback[] = [];
        let nextId = 1;
        vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
            callbacks.push(cb);
            return nextId++;
        });
        vi.stubGlobal("cancelAnimationFrame", vi.fn());

        const { result } = renderHook(
            ({ fps }) => useAvatarPerformance("idle", true, false, "seed-1", fps),
            { initialProps: { fps: 30 } },
        );

        let timeChanges = 0;
        let morphAmountChanges = 0;
        const offTime = result.current.time.on("change", () => { timeChanges += 1; });
        const offMorph = result.current.morph.amount.on("change", () => { morphAmountChanges += 1; });

        // Simulate 1 second of 240Hz frames (240 frames, 4.167ms apart)
        act(() => {
            for (let i = 0; i < 240; i++) {
                const cb = callbacks.shift();
                cb?.(i * (1000 / 240));
            }
        });

        // At 30fps over 1s, at most ~31 frames should advance time (first frame has time=0 unchanged, then ~30 updates)
        expect(timeChanges).toBeGreaterThanOrEqual(25);
        expect(timeChanges).toBeLessThanOrEqual(32);
        // Idle state keeps morph.amount === 0 throughout, so epsilon check suppresses all morph writes
        expect(morphAmountChanges).toBe(0);

        offTime();
        offMorph();
    });

    it("throttles even further when unfocused targetFps is 15", () => {
        const callbacks: FrameRequestCallback[] = [];
        let nextId = 1;
        vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
            callbacks.push(cb);
            return nextId++;
        });
        vi.stubGlobal("cancelAnimationFrame", vi.fn());

        const { result } = renderHook(() => useAvatarPerformance("working", true, false, "seed-2", 15));
        let timeChanges = 0;
        const off = result.current.time.on("change", () => { timeChanges += 1; });

        act(() => {
            for (let i = 0; i < 240; i++) {
                const cb = callbacks.shift();
                cb?.(i * (1000 / 240));
            }
        });

        expect(timeChanges).toBeGreaterThanOrEqual(12);
        expect(timeChanges).toBeLessThanOrEqual(17);
        off();
    });
});
