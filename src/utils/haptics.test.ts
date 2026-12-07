import { beforeEach, describe, expect, it, vi } from "vitest";
import {
    isMobileHapticsEnabled,
    setMobileHapticsEnabled,
    triggerHaptic,
} from "./haptics";

const { invokeMock } = vi.hoisted(() => ({
    invokeMock: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
    invoke: invokeMock,
}));

function createMemoryStorage(): Storage {
    const store = new Map<string, string>();
    return {
        get length() {
            return store.size;
        },
        clear() {
            store.clear();
        },
        getItem(key: string) {
            return store.has(key) ? store.get(key)! : null;
        },
        key(index: number) {
            return Array.from(store.keys())[index] ?? null;
        },
        removeItem(key: string) {
            store.delete(key);
        },
        setItem(key: string, value: string) {
            store.set(key, String(value));
        },
    };
}

describe("haptics", () => {
    beforeEach(() => {
        invokeMock.mockReset();
        const storage = createMemoryStorage();
        Object.defineProperty(window, "localStorage", {
            value: storage,
            configurable: true,
        });
        setMobileHapticsEnabled(true);
    });

    it("should persist user haptics toggle preference", () => {
        expect(isMobileHapticsEnabled()).toBe(true);
        setMobileHapticsEnabled(false);
        expect(isMobileHapticsEnabled()).toBe(false);
        expect(window.localStorage.getItem("aipp:mobile-haptics-enabled")).toBe("false");
    });

    it("should not invoke native haptic command when disabled", async () => {
        setMobileHapticsEnabled(false);
        triggerHaptic("send");
        await Promise.resolve();
        expect(invokeMock).not.toHaveBeenCalled();
    });
});
