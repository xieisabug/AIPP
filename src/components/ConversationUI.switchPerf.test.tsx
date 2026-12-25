import { act, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import ConversationUI from "./ConversationUI";
import * as messageProcessing from "@/hooks/useMessageProcessing";
import {
    clearConversationSnapshotCache,
    prefetchConversation,
    setCachedConversationSnapshot,
} from "@/services/conversationSnapshotCache";
import type { ConversationWithMessages } from "@/data/Conversation";

vi.mock("@tauri-apps/api/core", async () => ({ ...(await import("@/__tests__/mocks/tauri")), isTauri: () => false }));
vi.mock("@/contexts/AntiLeakageContext", () => ({ useAntiLeakage: () => ({ resetReveal: vi.fn() }) }));
vi.mock("./conversation/InputArea", () => ({ default: () => null }));

function makeConversationSnapshot(id: number, count: number): ConversationWithMessages {
    const base = Date.now() - count * 1000;
    const messages = Array.from({ length: count }, (_, idx) => ({
        id: id * 1000 + idx + 1,
        conversation_id: id,
        message_type: idx % 2 === 0 ? "user" : "response",
        content: idx === count - 1 ? `最新消息-${id}` : `消息内容 ${id}-${idx}`,
        llm_model_id: null,
        created_time: new Date(base + idx * 1000),
        start_time: new Date(base + idx * 1000),
        finish_time: new Date(base + idx * 1000 + 200),
        token_count: 10,
        input_token_count: 5,
        output_token_count: 5,
        generation_group_id: null,
        parent_group_id: null,
        regenerate: null,
    }));
    return {
        conversation: {
            id,
            name: `会话 ${id}`,
            assistant_id: 2,
            assistant_name: "测试助手",
            created_time: new Date(base),
            updated_time: new Date(),
            conversation_kind: "butler_contact",
        } as ConversationWithMessages["conversation"],
        messages,
    };
}

describe("ConversationUI instant switching & loading overlay", () => {
    beforeEach(() => {
        clearConversationSnapshotCache();
        vi.mocked(invoke).mockClear();
        for (const cmd of [
            "get_all_feature_config",
            "get_conversation_loaded_mcp_tools",
            "get_mcp_tool_calls_by_conversation",
            "get_todos",
            "list_butler_interactions",
            "list_butler_peer_posts",
            "list_conversation_artifacts",
            "list_queued_conversation_messages",
            "list_native_choices",
        ]) {
            mockInvokeHandler(cmd, () => []);
        }
        mockInvokeHandler("get_assistant", () => ({ assistant: { assistant_type: 0 }, model: [] }));
        mockInvokeHandler("get_platform", () => "windows");
        mockInvokeHandler("get_selected_text_api", () => "");
        mockInvokeHandler("get_acp_session_state", () => null);
        mockInvokeHandler("get_conversation_runtime_state", args => ({
            conversation_id: args?.conversationId,
            is_running: false,
            epoch: 1,
            revision: 1,
        }));
        mockInvokeHandler("get_shine_state", () => ({ primary_target: { target_type: "none" } }));
    });

    it.each([
        { windowLabel: "chat_ui", empty: false },
        { windowLabel: "chat_ui", empty: true },
        { windowLabel: "ask", empty: false },
        { windowLabel: "ask", empty: true },
    ])("should wait for the assistant list before suggesting creation in $windowLabel (empty=$empty)", async ({ windowLabel, empty }) => {
        const assistant = { id: 1, name: "快速使用助手", assistant_type: 0 };
        let finish!: (list: typeof assistant[]) => void;
        const pending = new Promise<typeof assistant[]>(resolve => { finish = resolve; });
        mockInvokeHandler("get_assistants", () => pending);
        mockInvokeHandler("get_default_new_chat_assistant", () => 1);
        mockInvokeHandler("get_llm_providers", () => [{ id: 1, is_enabled: true, api_type: "ollama" }]);
        const models = [{ code: "m1", llm_provider_id: 1 }];
        mockInvokeHandler("get_models_for_select", () => models);
        mockInvokeHandler("get_filtered_models_for_select", () => models);
        mockInvokeHandler("onboarding_provider_endpoints", () => ({}));
        mockInvokeHandler("get_assistant", () => ({ assistant, model: [{ provider_id: 1, model_code: "m1" }] }));
        mockInvokeHandler("get_assistant_workspaces_preview", () => ({ workspaces: [] }));

        await act(async () => {
            render(<ConversationUI windowLabel={windowLabel} conversationId="" onChangeConversationId={vi.fn()}
                pluginList={[]} hideHeader hideSidebar />);
        });
        expect(screen.queryByText("还没有可用的助手")).toBeNull();

        await act(async () => finish(empty ? [] : [assistant]));
        if (empty) {
            expect(screen.getByRole("button", { name: "创建助手" })).toBeVisible();
        } else {
            expect(screen.getByRole("button", { name: assistant.name })).toBeVisible();
            expect(screen.queryByText("还没有可用的助手")).toBeNull();
        }
    });

    it.each([false, true])("should isolate every render of a switch when execution details are %s", async (showExecutionDetails) => {
        const first = makeConversationSnapshot(401, 4);
        const cached = makeConversationSnapshot(402, 4);
        const slow = makeConversationSnapshot(403, 4);
        let finish!: (snapshot: ConversationWithMessages) => void;
        const pending = new Promise<ConversationWithMessages>(resolve => { finish = resolve; });
        mockInvokeHandler("get_conversation_with_messages", args => {
            if (args?.conversationId === 403) return pending;
            return args?.conversationId === 402 ? cached : first;
        });
        const contact = (id: number) => <ConversationUI windowLabel="butler_experiment"
            conversationId={String(id)} onChangeConversationId={vi.fn()} pluginList={[]}
            showExecutionDetails={showExecutionDetails} hideHeader hideSidebar />;
        const view = render(contact(401));
        await screen.findByText("最新消息-401");
        setCachedConversationSnapshot(402, cached);

        // React retries render-phase updates before painting. The discarded pass can still
        // supply memoized callbacks that keep the previous conversation's messages alive.
        const processing = vi.spyOn(messageProcessing, "useMessageProcessing");
        try {
            const switchTo = (id: number, expected: ConversationWithMessages | undefined) => {
                processing.mockClear();
                view.rerender(contact(id));
                expect(processing).toHaveBeenCalled();
                for (const [input] of processing.mock.calls) {
                    expect(input.conversation?.id).toBe(expected?.conversation.id);
                    expect(input.messages.map(row => row.id)).toEqual(expected?.messages.map(row => row.id) ?? []);
                }
            };
            switchTo(402, cached);
            switchTo(403, undefined);
            switchTo(401, first);
            await act(async () => finish(slow));
            expect(screen.getByText("最新消息-401")).toBeInTheDocument();
            expect(screen.queryByText("最新消息-403")).toBeNull();
        } finally {
            processing.mockRestore();
        }
    });

    it("renders prefetched/cached conversation synchronously with zero loading overlay", async () => {
        const snapA = makeConversationSnapshot(101, 20);
        const snapB = makeConversationSnapshot(102, 20);
        mockInvokeHandler("get_conversation_with_messages", (args) =>
            args?.conversationId === 101 ? snapA : snapB,
        );

        const props = {
            windowLabel: "butler_experiment",
            onChangeConversationId: vi.fn(),
            pluginList: [],
            hideHeader: true,
            hideSidebar: true,
        };
        const view = render(<ConversationUI {...props} conversationId="101" />);
        await screen.findByText("最新消息-101");

        // Simulate hover/pointerdown prefetch on contact B before click.
        prefetchConversation(102, { butler: true });
        await vi.waitFor(() => {
            expect(vi.mocked(invoke)).toHaveBeenCalledWith("get_conversation_with_messages", { conversationId: 102 });
        });

        // Switch to 102: must appear synchronously in the exact same render with NO loading overlay!
        const t0 = performance.now();
        view.rerender(<ConversationUI {...props} conversationId="102" />);
        const switchMs = performance.now() - t0;

        expect(screen.getByText("最新消息-102")).toBeInTheDocument();
        expect(document.querySelector("[data-aipp-slot='chat-loading-overlay']")).toBeNull();
        expect(document.querySelector("[data-aipp-initial-bottom-positioning='true']")).toBeNull();
        console.log(`[PERF-TEST] Cached/prefetched ConversationUI switch time: ${switchMs.toFixed(2)}ms`);

        // Switching BACK to 101 is also synchronous with zero overlay!
        const t1 = performance.now();
        view.rerender(<ConversationUI {...props} conversationId="101" />);
        const switchBackMs = performance.now() - t1;
        expect(screen.getByText("最新消息-101")).toBeInTheDocument();
        expect(document.querySelector("[data-aipp-slot='chat-loading-overlay']")).toBeNull();
        console.log(`[PERF-TEST] Revisit cached ConversationUI switch time: ${switchBackMs.toFixed(2)}ms`);
    });

    it("waits for the contact's messages before showing prefetched progress reports", async () => {
        const target = makeConversationSnapshot(302, 8);
        const last = target.messages.at(-1)!;
        let finish!: (snapshot: ConversationWithMessages) => void;
        const pending = new Promise<ConversationWithMessages>(resolve => { finish = resolve; });
        mockInvokeHandler("get_conversation_with_messages", args =>
            args?.conversationId === 302 ? pending : makeConversationSnapshot(301, 4));
        mockInvokeHandler("list_butler_interactions", args => args?.conversationId === 302 ? [{
            id: 1, kind: "report", anchor: last.id, request_id: "report-302",
            occurred_ms: new Date(last.created_time).getTime(), request: { text: "正在核对附件" },
        }] : []);
        const contact = (id: number) => <ConversationUI windowLabel="butler_experiment"
            conversationId={String(id)} onChangeConversationId={vi.fn()} pluginList={[]} hideHeader hideSidebar />;
        const view = render(contact(301));
        await screen.findByText("最新消息-301");
        await act(async () => { prefetchConversation(302, { butler: true }); });
        view.rerender(contact(302));
        expect(screen.queryByText("最新消息-301")).toBeNull();
        expect(screen.queryByText("正在核对附件")).toBeNull();

        await act(async () => finish(target));
        expect(screen.getByText("最新消息-302")).toBeInTheDocument();
        expect(screen.getByText("正在核对附件")).toBeInTheDocument();
    });

    it("does not flash loading overlay on fast cold miss, but shows it when slow (>120ms)", async () => {
        vi.useFakeTimers();
        try {
            let resolveSlow!: (snap: ConversationWithMessages) => void;
            const snapFast = makeConversationSnapshot(201, 10);
            const snapSlow = makeConversationSnapshot(202, 10);
            mockInvokeHandler("get_conversation_with_messages", (args) => {
                if (args?.conversationId === 201) return Promise.resolve(snapFast);
                return new Promise<ConversationWithMessages>((r) => { resolveSlow = r; });
            });

            const props = {
                onChangeConversationId: vi.fn(),
                pluginList: [],
                hideHeader: true,
                hideSidebar: true,
            };
            const view = render(<ConversationUI {...props} conversationId="201" />);
            // Before 120ms threshold: no loading overlay flash!
            expect(document.querySelector("[data-aipp-slot='chat-loading-overlay']")).toBeNull();
            await act(async () => { await Promise.resolve(); });
            expect(screen.getByText("最新消息-201")).toBeInTheDocument();
            expect(document.querySelector("[data-aipp-slot='chat-loading-overlay']")).toBeNull();

            // Switch to slow uncached conversation 202
            view.rerender(<ConversationUI {...props} conversationId="202" />);
            expect(document.querySelector("[data-aipp-slot='chat-loading-overlay']")).toBeNull();

            // After 130ms of waiting, loading overlay appears so the user gets feedback
            await act(async () => { vi.advanceTimersByTime(130); });
            expect(document.querySelector("[data-aipp-slot='chat-loading-overlay']")).not.toBeNull();
            expect(screen.getByText("正在读取对话…")).toBeInTheDocument();

            // Once slow response resolves, overlay clears and message renders
            await act(async () => { resolveSlow(snapSlow); });
            expect(screen.getByText("最新消息-202")).toBeInTheDocument();
            expect(document.querySelector("[data-aipp-slot='chat-loading-overlay']")).toBeNull();
            view.unmount();
        } finally {
            vi.useRealTimers();
        }
    });

    it("does not re-query conversationSnapshotCache on ordinary non-switching re-renders", async () => {
        const snap = makeConversationSnapshot(501, 5);
        mockInvokeHandler("get_conversation_with_messages", () => Promise.resolve(snap));
        const cacheMod = await import("@/services/conversationSnapshotCache");
        cacheMod.setCachedConversationSnapshot(501, snap);
        const hitSpy = vi.spyOn(cacheMod, "getCachedConversationSnapshot");

        const props = {
            windowLabel: "butler_experiment",
            onChangeConversationId: vi.fn(),
            pluginList: [],
            hideHeader: true,
            hideSidebar: true,
        };
        const view = render(<ConversationUI {...props} conversationId="501" />);
        await screen.findByText("最新消息-501");
        const callsAfterMount = hitSpy.mock.calls.length;

        // Re-rendering with the SAME conversationId must NOT hit the snapshot cache again.
        view.rerender(<ConversationUI {...props} conversationId="501" showExecutionDetails={false} />);
        view.rerender(<ConversationUI {...props} conversationId="501" showExecutionDetails={false} />);
        expect(hitSpy).toHaveBeenCalledTimes(callsAfterMount);
        hitSpy.mockRestore();
        view.unmount();
    });
});
