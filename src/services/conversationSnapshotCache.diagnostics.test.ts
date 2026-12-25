import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { invoke, mockInvokeHandler } from "@/__tests__/mocks/tauri";

// The shared test setup imports the cache before the platform is stubbed.
beforeEach(() => vi.resetModules());

afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.resetModules();
    invoke.mockClear();
});

it("should record only cache statistics when a Windows snapshot is prefetched", async () => {
    vi.useFakeTimers();
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    vi.stubGlobal("navigator", { userAgent: "Windows NT 10.0" });
    const snapshot = { messages: [{ content: "private text", metadata_json: "private activity" }] };
    mockInvokeHandler("get_conversation_with_messages", () => snapshot);
    mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
    mockInvokeHandler("record_snapshot_event", () => { throw new Error("diagnostics unavailable"); });
    const cache = await import("./conversationSnapshotCache");
    cache.prefetchConversation(17);
    expect(await cache.fetchConversationWithMessages(17)).toBe(snapshot);
    expect(cache.getCachedConversationSnapshot(17)).toBe(snapshot);
    cache.invalidateConversationSnapshot(17);

    const events = invoke.mock.calls.filter(([cmd]) => cmd === "record_snapshot_event")
        .map(([, args]) => args!.event as { action: string });
    expect(events.map(event => event.action)).toEqual(["prefetch", "received", "store", "hit", "invalidate"]);
    expect(events[2]).toMatchObject({ conversationId: 17, entries: 1, cacheChars: 284, snapshotChars: 284 });
    expect(events[4]).toMatchObject({ entries: 0, cacheChars: 0 });
    expect(JSON.stringify(events)).not.toContain("private");
});

it("should skip the Windows diagnostic command on Android", async () => {
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    vi.stubGlobal("navigator", { userAgent: "Android" });
    const cache = await import("./conversationSnapshotCache");
    cache.invalidateConversationSnapshot(17);
    expect(invoke).not.toHaveBeenCalled();
});

it("should report structured numeric probe metrics on memory-diagnostics-probe", async () => {
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    vi.stubGlobal("navigator", { userAgent: "Windows NT 10.0" });
    const { emit } = await import("@tauri-apps/api/event");
    mockInvokeHandler("record_snapshot_event", () => undefined);
    await import("./conversationSnapshotCache");
    // Let lazy listen() registration resolve.
    await vi.waitFor(async () => {
        await emit("memory-diagnostics-probe", { reason: "spike", pid: 1234, privateBytes: 2_000_000_000 });
        const probeCalls = invoke.mock.calls.filter(
            ([cmd, args]) => cmd === "record_snapshot_event" && (args?.event as { action?: string })?.action === "probe",
        );
        expect(probeCalls.length).toBeGreaterThanOrEqual(1);
        const event = probeCalls[0][1]!.event as { probe: Record<string, unknown> };
        expect(event.probe).toMatchObject({
            hidden: expect.any(Boolean),
            focused: expect.any(Boolean),
            domNodes: expect.any(Number),
            svgNodes: expect.any(Number),
            canvases: expect.any(Number),
            iframes: expect.any(Number),
            activeAvatars: expect.any(Number),
            alertingAvatars: expect.any(Number),
            pendingApprovals: expect.any(Number),
            inFlightSnapshots: expect.any(Number),
            inFlightPrefetches: expect.any(Number),
            oversizedConversations: expect.any(Number),
        });
    });
});
