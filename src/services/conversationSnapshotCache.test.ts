import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import {
    clearConversationSnapshotCache,
    fetchButlerInteractions,
    fetchButlerPeerPosts,
    fetchConversationWithMessages,
    fetchMcpToolCallsByConversation,
    getCachedButlerInteractions,
    getCachedButlerPeerPosts,
    getCachedConversationSnapshot,
    getCachedMcpToolCalls,
    invalidateConversationMcpToolCalls,
    invalidateConversationSnapshot,
    getConversationSnapshotEpoch,
    prefetchConversation,
} from "./conversationSnapshotCache";
import type { ConversationWithMessages } from "@/data/Conversation";

function makeSnapshot(id: number, text: string): ConversationWithMessages {
    return {
        conversation: {
            id,
            name: `Chat ${id}`,
            assistant_id: 1,
            assistant_name: "助手",
            created_time: new Date(),
            updated_time: new Date(),
            conversation_kind: "butler_contact",
        } as ConversationWithMessages["conversation"],
        messages: [
            {
                id: id * 100 + 1,
                conversation_id: id,
                message_type: "user",
                content: text,
                llm_model_id: null,
                created_time: new Date(),
                start_time: null,
                finish_time: new Date(),
                token_count: 0,
                input_token_count: 0,
                output_token_count: 0,
                generation_group_id: null,
                parent_group_id: null,
                regenerate: null,
            },
        ],
    };
}

describe("conversationSnapshotCache", () => {
    beforeEach(() => {
        clearConversationSnapshotCache();
        vi.mocked(invoke).mockClear();
    });

    it("skips background prefetch of a snapshot too large to cache until it is invalidated", async () => {
        const huge = makeSnapshot(20, "x".repeat(4_000_001));
        const handler = vi.fn(() => Promise.resolve(huge));
        mockInvokeHandler("get_conversation_with_messages", handler);
        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => Promise.resolve([]));

        await fetchConversationWithMessages(20);
        expect(getCachedConversationSnapshot(20)).toBeUndefined();
        prefetchConversation(20);
        await Promise.resolve();
        expect(handler).toHaveBeenCalledTimes(1);

        const epoch = getConversationSnapshotEpoch(20);
        invalidateConversationSnapshot(20);
        expect(getConversationSnapshotEpoch(20)).toBe(epoch + 1);
        prefetchConversation(20);
        await vi.waitFor(() => expect(handler).toHaveBeenCalledTimes(2));
    });

    it("deduplicates concurrent get_conversation_with_messages and caches result", async () => {
        let resolveFetch!: (value: ConversationWithMessages) => void;
        const handler = vi.fn(() => new Promise<ConversationWithMessages>((r) => { resolveFetch = r; }));
        mockInvokeHandler("get_conversation_with_messages", handler);

        const p1 = fetchConversationWithMessages(10);
        const p2 = fetchConversationWithMessages(10);
        expect(handler).toHaveBeenCalledTimes(1);

        const snap = makeSnapshot(10, "hello");
        resolveFetch(snap);
        expect(await p1).toBe(snap);
        expect(await p2).toBe(snap);
        expect(getCachedConversationSnapshot(10)).toBe(snap);
    });

    it("deduplicates concurrent and freshly completed get_mcp_tool_calls_by_conversation calls", async () => {
        const calls = [{ id: 1, conversation_id: 20, tool_name: "search", status: "success" }];
        const handler = vi.fn(() => Promise.resolve(calls));
        mockInvokeHandler("get_mcp_tool_calls_by_conversation", handler);

        const [a, b, c] = await Promise.all([
            fetchMcpToolCallsByConversation(20),
            fetchMcpToolCallsByConversation(20),
            fetchMcpToolCallsByConversation(20),
        ]);
        expect(handler).toHaveBeenCalledTimes(1);
        expect(a).toBe(calls);
        expect(b).toBe(calls);
        expect(c).toBe(calls);
        expect(getCachedMcpToolCalls(20)).toBe(calls);

        // Immediate sibling read within dedupe window reuses fresh result without extra IPC.
        const d = await fetchMcpToolCallsByConversation(20);
        expect(d).toBe(calls);
        expect(handler).toHaveBeenCalledTimes(1);

        invalidateConversationMcpToolCalls(20);
        expect(getCachedMcpToolCalls(20)).toBeUndefined();
        await fetchMcpToolCallsByConversation(20);
        expect(handler).toHaveBeenCalledTimes(2);
    });

    it("drops stale in-flight response if conversation was invalidated before completion", async () => {
        let resolveFirst!: (value: ConversationWithMessages) => void;
        mockInvokeHandler("get_conversation_with_messages", () => new Promise<ConversationWithMessages>((r) => {
            resolveFirst = r;
        }));

        const firstPromise = fetchConversationWithMessages(30);
        invalidateConversationSnapshot(30);
        resolveFirst(makeSnapshot(30, "stale"));
        await firstPromise;

        expect(getCachedConversationSnapshot(30)).toBeUndefined();
    });

    it("prefetches messages, MCP calls, and Butler timeline data in parallel", async () => {
        const snap = makeSnapshot(40, "prefetched");
        mockInvokeHandler("get_conversation_with_messages", () => snap);
        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
        mockInvokeHandler("list_butler_interactions", () => []);
        mockInvokeHandler("list_butler_peer_posts", () => []);

        prefetchConversation(40, { butler: true });
        await vi.waitFor(() => {
            expect(getCachedConversationSnapshot(40)).toBe(snap);
            expect(getCachedMcpToolCalls(40)).toEqual([]);
            expect(getCachedButlerInteractions(40)).toEqual([]);
            expect(getCachedButlerPeerPosts(40)).toEqual([]);
        });
    });

    it("deduplicates concurrent butler interactions and peer post fetches", async () => {
        const intHandler = vi.fn(() => Promise.resolve([]));
        const peerHandler = vi.fn(() => Promise.resolve([]));
        mockInvokeHandler("list_butler_interactions", intHandler);
        mockInvokeHandler("list_butler_peer_posts", peerHandler);

        await Promise.all([
            fetchButlerInteractions(50),
            fetchButlerInteractions(50),
            fetchButlerPeerPosts(50),
            fetchButlerPeerPosts(50),
        ]);
        expect(intHandler).toHaveBeenCalledTimes(1);
        expect(peerHandler).toHaveBeenCalledTimes(1);
    });
});
