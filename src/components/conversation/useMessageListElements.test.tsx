import { butlerTranscript } from "../butler/butlerTranscript";
import { withPeerTimeline } from "../butler/butlerTimeline";
import { useIsLatestMessageTurn } from "./messageTurnContext";
import { mockInvokeHandler, clearAllMockHandlers } from "@/__tests__/mocks/tauri";
import { ButlerResultsOnlyContext } from "../butler/ButlerPresentationContext";
import { render, renderHook, screen, fireEvent } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
    findFirstLiveSuffixIndex,
    groupUnmergedRetryEntries,
    readMcpCallRefs,
    useMessageListElements,
    type UseMessageListElementsProps,
} from "./useMessageListElements";
import type { Message, MCPToolCallUpdateEvent } from "@/data/Conversation";

const mockDisplayConfig = {
    isUserMessageMarkdownEnabled: true,
    isMergeAssistantMessages: true,
    isShowThinking: true,
    isPreviewCodeShowToolbar: true,
};

vi.mock("@/hooks/useDisplayConfig", () => ({
    useDisplayConfig: () => ({
        config: null,
        isLoading: false,
        error: null,
        ...mockDisplayConfig,
        refreshConfig: vi.fn(),
    }),
}));

vi.mock("@/hooks/useFeishuDebugResend", () => ({
    useFeishuDebugResend: () => ({
        pendingMessageId: null,
        resendMessageToFeishuDebug: vi.fn(),
    }),
}));

vi.mock("../MessageItem", () => ({
    default: ({
        message,
        isLastMessage = false,
        mergedMode = false,
    }: {
        message: Message;
        isLastMessage?: boolean;
        mergedMode?: boolean;
    }) => (
        <div
            data-testid={`message-${message.id}`}
            data-last-message={isLastMessage ? "true" : "false"}
            data-error-superseded={message.isSupersededError ? "true" : "false"}
            data-merged-mode={mergedMode ? "true" : "false"}
        >
            {message.content}
        </div>
    ),
}));

vi.mock("../VersionPagination", () => ({
    default: () => null,
}));

vi.mock("../magicui/shine-border", () => ({
    ShineBorder: () => null,
}));

vi.mock("../message-item/MessageActionButtons", () => ({
    default: () => null,
}));

function makeMessage(overrides: Partial<Message>): Message {
    return {
        id: 1,
        conversation_id: 1,
        message_type: "response",
        content: "message",
        llm_model_id: null,
        token_count: 0,
        input_token_count: 0,
        output_token_count: 0,
        created_at: "2024-01-01T00:00:00Z",
        finish_time: "2024-01-01T00:00:01Z",
        attachment_list: [],
        is_context_edge: null,
        generation_group_id: null,
        generation_index: null,
        ...overrides,
    } as Message;
}

function Harness({ messages }: { messages: Message[] }) {
    const { messageElements } = useMessageListElements({
        ...makeHookProps(messages),
    });

    return (
        <>
            {messageElements.map(({ messageId, messageElement }) => (
                <div key={messageId}>{messageElement}</div>
            ))}
        </>
    );
}

function makeHookProps(
    messages: Message[],
): UseMessageListElementsProps {
    return {
        allDisplayMessages: messages,
        streamingMessages: new Map<number, never>(),
        shiningMessageIds: new Set<number>(),
        shiningMcpCallId: null,
        reasoningExpandStates: new Map<number, boolean>(),
        mcpToolCallStates: new Map<number, never>(),
        generationGroups: new Map<string, never>(),
        selectedVersions: new Map<string, number>(),
        getGenerationGroupControl: () => null,
        handleGenerationVersionChange: () => undefined,
        onCodeRun: () => undefined,
        onMessageRegenerate: () => undefined,
        onMessageEdit: () => undefined,
        onMessageFork: () => undefined,
        onToggleReasoningExpand: () => undefined,
    };
}

describe("useMessageListElements merged assistant preview state", () => {
    afterEach(() => {
        clearAllMockHandlers();
        vi.clearAllMocks();
    });

    it.each([true, false])("omits a failed preview bubble and keeps both results open until the next user input (merge=%s)", async merge => {
        mockInvokeHandler("list_preview_code_requests_for_conversation", () => []);
        const at = (id: number) => new Date(2026, 0, 1, 0, id);
        const row = (id: number, content: string, message_type = "response") =>
            makeMessage({ id, content, message_type, created_time: at(id), finish_time: at(id) });
        const parameters = JSON.stringify({ renderer: "html", title: "演示", code: "<div>示例</div>" });
        const call: MCPToolCallUpdateEvent = { call_id: 7, conversation_id: 1, message_id: 2,
            tool_name: "preview_code", status: "failed", started_time: at(2) };
        const retry: MCPToolCallUpdateEvent = { ...call, call_id: 8, message_id: 3, status: "success", parameters, started_time: at(3) };
        mockInvokeHandler("get_mcp_tool_call", () => ({ ...retry, id: 8 }));
        const history = [
            row(1, "对比两种做法", "user"),
            row(2, '先看演示<!-- MCP_TOOL_CALL:{"tool_name":"preview_code","call_id":7} -->'),
            row(3, '<!-- MCP_TOOL_CALL:{"tool_name":"preview_code","call_id":8} -->'),
        ];
        const cards = withPeerTimeline(history, new Set(), [], 1, [{
            kind: "code", id: 1, anchor: 3, request_id: "native", occurred_ms: at(4).getTime(),
            request: { parameters, status: "submitted" },
        }], [], new Map([[7, call], [8, retry]]));
        expect(cards.map(m => m.message_type)).toEqual(["user", "butler_interaction", "butler_interaction"]);

        function List({ messages }: { messages: Message[] }) {
            const { renderItems } = useMessageListElements({ ...makeHookProps(messages), mergeAssistantMessages: merge });
            return <>{renderItems.map(item => <div key={item.key}>{item.element}</div>)}</>;
        }
        const timeline = [...cards, row(5, "说明"), row(6, "Tool execution results:\n完成", "user"), row(7, "总结")];
        const view = render(<List messages={cards} />);
        expect(await screen.findAllByRole("button", { name: "收起" })).toHaveLength(2);
        view.rerender(<List messages={timeline} />);
        expect(screen.queryByText("点击展开预览")).toBeNull();
        view.unmount();
        const reopened = render(<List messages={timeline} />);
        expect(await screen.findAllByRole("button", { name: "收起" })).toHaveLength(2);
        reopened.rerender(<List messages={[...timeline, row(8, "下一句", "user")]} />);
        expect(await screen.findAllByText("点击展开预览")).toHaveLength(2);
    });

    it("keeps group results before the next user row in the previous turn", () => {
        function Result() {
            return <span>{useIsLatestMessageTurn() ? "本轮" : "上轮"}</span>;
        }
        const { result } = renderHook(() => useMessageListElements({
            ...makeHookProps([makeMessage({ id: 1, message_type: "user" }), makeMessage({ id: 2 }),
                makeMessage({ id: 3, message_type: "user" }), makeMessage({ id: 4 })]),
            mergeAssistantMessages: false,
            renderMessageRow: () => <Result />,
        }));
        const { container } = render(<>{result.current.renderItems.map(item => <div key={item.key}>{item.element}</div>)}</>);
        expect(container.textContent).toBe("上轮上轮上轮本轮");
    });

    it("should render each external delivery with its own full message card when merging is on", () => {
        const trigger = { message_type: "user", metadata_json: '{"origin":"scheduled_task","role":"trigger"}' };
        const delivery = { metadata_json: '{"origin":"scheduled_task","role":"result"}' };
        const messages = [
            makeMessage({ id: 1 }), makeMessage({ id: 2 }),
            makeMessage({ id: 3, ...trigger }), makeMessage({ id: 4, ...delivery }),
            makeMessage({ id: 6, metadata_json: '{"origin":"butler_proactive","role":"result"}' }),
            makeMessage({ id: 7, message_type: "user" }), makeMessage({ id: 8 }),
        ];
        const { result } = renderHook(() => useMessageListElements(makeHookProps(butlerTranscript(messages))));
        expect(result.current.messageElements.map(entry => entry.messageIds ?? [entry.messageId])).toEqual([[2], [4], [6], [7], [8]]);
        render(<Harness messages={butlerTranscript(messages)} />);
        for (const id of [4, 6]) expect(screen.getByTestId(`message-${id}`)).toHaveAttribute("data-merged-mode", "false");
    });

    it("treats every message in the trailing merged assistant group as the last message", () => {
        render(
            <Harness
                messages={[
                    makeMessage({ id: 1, message_type: "user", content: "user" }),
                    makeMessage({ id: 2, message_type: "response", content: "response" }),
                    makeMessage({ id: 3, message_type: "tool_result", content: "tool_result" }),
                ]}
            />
        );

        expect(screen.getByTestId("message-1")).toHaveAttribute("data-last-message", "false");
        expect(screen.getByTestId("message-2")).toHaveAttribute("data-last-message", "true");
        expect(screen.getByTestId("message-2")).toHaveAttribute("data-merged-mode", "true");
        expect(screen.getByTestId("message-3")).toHaveAttribute("data-last-message", "true");
        expect(screen.getByTestId("message-3")).toHaveAttribute("data-merged-mode", "true");
    });

    it("stops treating a merged assistant group as last after a following user message arrives", () => {
        render(
            <Harness
                messages={[
                    makeMessage({ id: 1, message_type: "user", content: "user-1" }),
                    makeMessage({ id: 2, message_type: "response", content: "response" }),
                    makeMessage({ id: 3, message_type: "tool_result", content: "tool_result" }),
                    makeMessage({ id: 4, message_type: "user", content: "user-2" }),
                ]}
            />
        );

        expect(screen.getByTestId("message-2")).toHaveAttribute("data-last-message", "false");
        expect(screen.getByTestId("message-3")).toHaveAttribute("data-last-message", "false");
        expect(screen.getByTestId("message-4")).toHaveAttribute("data-last-message", "true");
    });

    it("should render the chat when a peer contacts an assistant before any human message", () => {
        const posts = [{ id: 7, anchor: 10, occurred_at: "2026-11-04T12:00:00Z", outgoing: false,
            peer: "研究助手", peer_assistant: 2, peer_conversation: 20, text: "请审核", status: "delivered", error: null }];
        const { result } = renderHook(() => useMessageListElements(makeHookProps([
            makeMessage({id: -7, message_type: "butler_exchange", butler_posts: posts}),
            makeMessage({id: 11, content: "已审核"}),
        ])));
        expect(result.current.renderItems.map(item => item.messageId)).toEqual([-7, 11, null]);
        // 桌面端输入框悬浮于列表上，没有用户消息时也要保留底部空间
        expect(result.current.renderItems.at(-1)?.key).toBe("chat-bottom-spacer");
    });

    it("omits the bottom spacer on mobile where the input has its own layout space", () => {
        const posts = [{ id: 7, anchor: 10, occurred_at: "2026-11-04T12:00:00Z", outgoing: false,
            peer: "研究助手", peer_assistant: 2, peer_conversation: 20, text: "请审核", status: "delivered", error: null }];
        const { result } = renderHook(() => useMessageListElements({
            ...makeHookProps([makeMessage({id: -7, message_type: "butler_exchange", butler_posts: posts})]),
            isMobile: true,
        }));
        expect(result.current.renderItems.map(item => item.key)).not.toContain("chat-bottom-spacer");
    });

    it("should start a separate bubble when Claude wakes in a merged conversation", () => {
        const { result } = renderHook(() => useMessageListElements(makeHookProps([
            makeMessage({ id: 1, message_type: "user", content: "查一下" }),
            makeMessage({ id: 2, content: "正在等截图" }),
            makeMessage({ id: 3, content: "截图已完成", parent_id: 2, metadata_json: '{"origin":"claude_background_wake"}' }),
        ])));
        expect(result.current.messageElements.map(entry => entry.messageIds ?? [entry.messageId])).toEqual([[1], [2], [3]]);
    });

    it("should keep consecutive replies apart when the host turns merging off", () => {
        const { result } = renderHook(() => useMessageListElements({
            ...makeHookProps([
                makeMessage({ id: 1, message_type: "user", content: "大家看看" }),
                makeMessage({ id: 2, content: "成员甲" }),
                makeMessage({ id: 3, content: "成员乙" }),
            ]),
            mergeAssistantMessages: false,
        }));
        // 显示设置是合并，但宿主（群聊）要求逐条，不能出现合并组
        expect(result.current.messageElements.map(entry => entry.messageIds ?? [entry.messageId])).toEqual([[1], [2], [3]]);
    });

    it("should render custom rows as boundaries when merging consecutive replies", () => {
        const { result } = renderHook(() => useMessageListElements({
            ...makeHookProps([
                makeMessage({ id: 1, message_type: "user", content: "问题" }),
                makeMessage({ id: 2, content: "回复一" }),
                makeMessage({ id: 3, message_type: "notice", content: "系统提示" }),
                makeMessage({ id: 4, content: "回复二" }),
            ]),
            renderMessageRow: message => message.message_type === "notice"
                ? <div data-testid="custom-notice">{message.content}</div>
                : null,
        }));
        // 自定义行单独成行，前后的回复不会跨过它并进同一个气泡
        expect(result.current.messageElements.map(entry => entry.messageIds ?? [entry.messageId])).toEqual([[1], [2], [3], [4]]);
        render(<>{result.current.messageElements.map(entry => <div key={entry.messageId}>{entry.messageElement}</div>)}</>);
        expect(screen.getByTestId("custom-notice")).toHaveTextContent("系统提示");
    });

    it("renders a Butler user message followed by an error message", () => {
        render(
            <Harness
                messages={[
                    makeMessage({ id: 9985, message_type: "user", content: "你好" }),
                    makeMessage({
                        id: 9986,
                        message_type: "error",
                        content: "No available providers",
                    }),
                ]}
            />
        );

        expect(screen.getByTestId("message-9985")).toHaveTextContent("你好");
        expect(screen.getByTestId("message-9986")).toHaveTextContent("No available providers");
    });

    it("uses the whole merged group to estimate historical row height", () => {
        const mergedMessages = [
            makeMessage({ id: 1, message_type: "user", content: "user-1" }),
            makeMessage({
                id: 2,
                message_type: "response",
                content: Array.from({ length: 12 }, () => "a very long assistant response line").join("\n"),
            }),
            makeMessage({ id: 3, message_type: "tool_result", content: "ok" }),
            makeMessage({ id: 4, message_type: "user", content: "user-2" }),
        ];
        const singleMessageGroup = [
            makeMessage({ id: 1, message_type: "user", content: "user-1" }),
            makeMessage({ id: 3, message_type: "tool_result", content: "ok" }),
            makeMessage({ id: 4, message_type: "user", content: "user-2" }),
        ];

        const { result: mergedResult } = renderHook(() =>
            useMessageListElements(makeHookProps(mergedMessages)),
        );
        const { result: singleResult } = renderHook(() =>
            useMessageListElements(makeHookProps(singleMessageGroup)),
        );

        const mergedGroupItem = mergedResult.current.renderItems.find(
            (item) => item.key === "merged-2",
        );
        const singleItem = singleResult.current.renderItems.find(
            (item) => item.key === "merged-3",
        );

        expect(mergedGroupItem?.messageIds).toEqual([2, 3]);
        expect(mergedGroupItem?.estimatedHeight ?? 0).toBeGreaterThan(
            singleItem?.estimatedHeight ?? 0,
        );
    });

    it("should split tall historical merged groups into joined segment rows", () => {
        const longResponse = Array.from({ length: 40 }, () => "a very long assistant response line").join("\n\n");
        const messages = [
            makeMessage({ id: 1, message_type: "user", content: "user-1" }),
            makeMessage({ id: 2, message_type: "response", content: longResponse }),
            makeMessage({ id: 3, message_type: "response", content: longResponse }),
            makeMessage({ id: 4, message_type: "response", content: "done" }),
            makeMessage({ id: 5, message_type: "user", content: "user-2" }),
            makeMessage({ id: 6, message_type: "response", content: longResponse }),
            makeMessage({ id: 7, message_type: "response", content: longResponse }),
        ];

        const { result } = renderHook(() => useMessageListElements(makeHookProps(messages)));
        const items = result.current.renderItems;
        const segmentItems = items.filter((item) => item.key.includes(":segment-"));

        expect(segmentItems.length).toBeGreaterThan(1);
        expect(segmentItems.flatMap((item) => item.messageIds)).toEqual([2, 3, 4]);
        expect(segmentItems.map((item) => item.joinsNext ?? false)).toEqual([
            ...segmentItems.slice(0, -1).map(() => true),
            false,
        ]);
        // 尾部组不拆段，整体留在最后一轮（live）中
        const lastTurn = items.filter((item) => item.lastTurn);
        expect(lastTurn.every((item) => item.virtualizationMode === "live")).toBe(true);
        expect(lastTurn.some((item) => item.key.includes(":segment-"))).toBe(false);
        // All nested message IDs must remain addressable by virtualized scrolling,
        // including replies hidden inside a collapsed retry/merged group.
        expect(lastTurn.flatMap((item) => item.messageIds ?? [])).toEqual([5, 6, 7]);
    });

    it("caps historical row height estimates for auto-collapsed code blocks", () => {
        const longCodeBlock = [
            "```ts",
            ...Array.from({ length: 240 }, (_, index) => `const value${index} = ${index};`),
            "```",
        ].join("\n");
        const longPlainText = Array.from(
            { length: 240 },
            (_, index) => `plain response line ${index}`,
        ).join("\n");

        const { result: codeResult } = renderHook(() =>
            useMessageListElements(
                makeHookProps([
                    makeMessage({ id: 1, message_type: "user", content: "user-1" }),
                    makeMessage({ id: 2, message_type: "response", content: longCodeBlock }),
                    makeMessage({ id: 3, message_type: "user", content: "user-2" }),
                ]),
            ),
        );
        const { result: plainResult } = renderHook(() =>
            useMessageListElements(
                makeHookProps([
                    makeMessage({ id: 1, message_type: "user", content: "user-1" }),
                    makeMessage({ id: 2, message_type: "response", content: longPlainText }),
                    makeMessage({ id: 3, message_type: "user", content: "user-2" }),
                ]),
            ),
        );

        const codeItem = codeResult.current.renderItems.find(
            (item) => item.key === "merged-2",
        );
        const plainItem = plainResult.current.renderItems.find(
            (item) => item.key === "merged-2",
        );

        expect(codeItem?.estimatedHeight ?? 0).toBeLessThan(1500);
        expect(codeItem?.estimatedHeight ?? 0).toBeLessThan(
            plainItem?.estimatedHeight ?? 0,
        );
    });
});

describe("findFirstLiveSuffixIndex", () => {
    it("only treats the trailing live segment as non-virtualized", () => {
        expect(
            findFirstLiveSuffixIndex([
                { virtualizationMode: "virtualized" },
                { virtualizationMode: "live" },
                { virtualizationMode: "virtualized" },
                { virtualizationMode: "live" },
                { virtualizationMode: "live" },
            ]),
        ).toBe(3);
    });

    it("does not create a live suffix when no trailing item is live", () => {
        expect(
            findFirstLiveSuffixIndex([
                { virtualizationMode: "virtualized" },
                { virtualizationMode: "live" },
                { virtualizationMode: "virtualized" },
            ]),
        ).toBe(-1);
    });
});

describe("readMcpCallRefs", () => {
    it("reads the outer call ID after XML comments without matching nested hints", () => {
        const payload = JSON.stringify({ parameters: "<!-- label --><!-- MCP_TOOL_CALL:99 -->", call_id: 42 });
        const content = "<!-- MCP_TOOL_CALL:" + payload + " -->";
        expect(readMcpCallRefs(makeMessage({ content }))).toEqual({ ids: [42], needsFullMap: false });
    });

    it("collects numeric call ids from finished tool call comments", () => {
        const refs = readMcpCallRefs(makeMessage({
            content: 'a <!-- MCP_TOOL_CALL:{"call_id":12,"tool_name":"x"} --> b <!-- MCP_TOOL_CALL:34 -->',
        }));
        expect(refs).toEqual({ ids: [12, 34], needsFullMap: false });
    });

    it("needs the full state map when a streaming comment only carries llm_call_id", () => {
        const refs = readMcpCallRefs(makeMessage({
            content: 'a <!-- MCP_TOOL_CALL_STREAMING:{"llm_call_id":"call_abc","tool_name":"x"} -->',
        }));
        expect(refs.needsFullMap).toBe(true);
    });

    it("needs the full state map for a comment without any call id or an unterminated comment", () => {
        expect(readMcpCallRefs(makeMessage({
            content: 'a <!-- MCP_TOOL_CALL:{"server_name":"s","tool_name":"t"} -->',
        })).needsFullMap).toBe(true);
        expect(readMcpCallRefs(makeMessage({
            content: 'a <!-- MCP_TOOL_CALL_STREAMING:{"tool_name":"t","param',
        })).needsFullMap).toBe(true);
    });

    it("returns no refs for plain messages", () => {
        expect(readMcpCallRefs(makeMessage({ content: "plain" }))).toEqual({
            ids: [],
            needsFullMap: false,
        });
    });
});

it("should refresh a merged error when its folded state changes", () => {
    const error = makeMessage({ id: 2, message_type: "error", content: "未配置模型" });
    const reply = makeMessage({ id: 3, message_type: "response", content: "新的回复" });
    const { rerender } = render(<Harness messages={[error, reply]} />);
    expect(screen.getByTestId("message-2")).toHaveAttribute("data-error-superseded", "false");
    rerender(<Harness messages={[{ ...error, isSupersededError: true }, reply]} />);
    expect(screen.getByTestId("message-2")).toHaveAttribute("data-error-superseded", "true");
});


describe("unmerged retry attempts", () => {
    afterEach(() => {
        mockDisplayConfig.isMergeAssistantMessages = true;
        vi.clearAllMocks();
    });

    const retry = (id: number, attempt: number, status = "interrupted", session = "retry-session") => makeMessage({
        id, content: `answer-${id}`,
        metadata_json: JSON.stringify({ stream_retry: {
            session_id: session, attempt, status,
            ...(status === "interrupted" ? { error: `full diagnostic ${id} ` + "detail ".repeat(50) } : {}),
        } }),
    });

    it("should show attempts and copy full diagnostics when assistant bubbles are not merged", () => {
        mockDisplayConfig.isMergeAssistantMessages = false;
        const writeText = vi.fn().mockResolvedValue(undefined);
        Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
        const messages = [retry(1, 1), retry(2, 2, "completed")];
        render(<Harness messages={messages} />);
        expect(screen.getByText("尝试 1")).toBeVisible();
        expect(screen.getByText("尝试 2")).toBeVisible();
        expect(screen.queryByTestId("message-1")).not.toBeInTheDocument();
        expect(screen.getByTestId("message-2")).toHaveAttribute("data-merged-mode", "false");
        fireEvent.click(screen.getByText("尝试 1"));
        expect(screen.getByTestId("message-1")).toHaveTextContent("answer-1");
        fireEvent.click(screen.getByRole("button", { name: "复制中断原因" }));
        expect(writeText).toHaveBeenCalledWith(JSON.parse(messages[0].metadata_json!).stream_retry.error.trim());
    });

    it("should keep every retry message addressable in the live reply row when bubbles are not merged", () => {
        mockDisplayConfig.isMergeAssistantMessages = false;
        const messages = [makeMessage({ id: 1, message_type: "user" }), retry(2, 1), retry(3, 2, "completed")];
        const { result } = renderHook(() => useMessageListElements(makeHookProps(messages)));
        const lastTurn = result.current.renderItems.filter(item => item.lastTurn);
        expect(lastTurn.flatMap(item => item.messageIds ?? [])).toEqual([1, 2, 3]);
        expect(lastTurn.filter(item => item.messageId !== null).at(-1)?.messageId).toBe(3);
    });

    it("should retain every failed attempt after reopening when all retries fail", () => {
        mockDisplayConfig.isMergeAssistantMessages = false;
        const messages = [retry(1, 1), retry(2, 2), retry(3, 3)];
        const first = render(<Harness messages={messages} />);
        expect(screen.getByTestId("message-3")).toBeVisible();
        first.unmount();
        render(<Harness messages={messages} />);
        for (const id of [1, 2]) {
            fireEvent.click(screen.getByText(`尝试 ${id}`));
            expect(screen.getByTestId(`message-${id}`)).toBeVisible();
        }
        expect(screen.getByTestId("message-3")).toBeVisible();
        expect(screen.getAllByText("已中断")).toHaveLength(3);
    });

    it("should keep legacy history and Butler compact output flat when grouping is not applicable", () => {
        mockDisplayConfig.isMergeAssistantMessages = false;
        const legacy = render(<Harness messages={[makeMessage({id: 1}), makeMessage({id: 2})]} />);
        expect(screen.queryByText(/尝试/)).not.toBeInTheDocument();
        expect(screen.getByTestId("message-1")).toBeVisible();
        expect(screen.getByTestId("message-2")).toBeVisible();
        legacy.unmount();
        render(<ButlerResultsOnlyContext.Provider value={true}>
            <Harness messages={[retry(3, 1), retry(4, 2, "completed")]} />
        </ButlerResultsOnlyContext.Provider>);
        expect(screen.queryByText(/尝试/)).not.toBeInTheDocument();
        expect(screen.queryByText(/full diagnostic/)).not.toBeInTheDocument();
        expect(screen.getByTestId("message-3")).toBeVisible();
        expect(screen.getByTestId("message-4")).toBeVisible();
    });

    it("should group one retry session across distinct generation IDs while retaining real boundaries", () => {
        const messages = [
            { ...retry(1, 1), generation_group_id: "generation-a" },
            { ...retry(2, 2, "completed"), generation_group_id: "generation-b" },
            makeMessage({ id: 3, message_type: "agent_plan" }),
            retry(4, 3),
            { ...retry(5, 4), conversation_id: 2 },
            retry(6, 1, "interrupted", "another-session"),
        ];
        const rows = messages.map(message => ({ messageId: message.id, estimatedHeight: 20,
            messageElement: <div key={message.id}>{message.content}</div>, groupControl: null }));
        const grouped = groupUnmergedRetryEntries(messages, rows);
        expect(grouped.map(row => row.messageIds ?? [row.messageId])).toEqual([[1, 2], [3], [4], [5], [6]]);
        expect(grouped[1]).toBe(rows[2]);
        render(<>{grouped.map(row => row.messageElement)}</>);
        expect(screen.queryByText("answer-1")).not.toBeInTheDocument();
        expect(screen.getByText("answer-2")).toBeVisible();
        fireEvent.click(screen.getAllByText("尝试 1")[0]);
        expect(screen.getByText("answer-1")).toBeVisible();
    });

    it("should preserve row identity and boundaries when sessions or user turns differ", () => {
        const messages = [retry(1, 1), retry(2, 2, "completed"),
            makeMessage({ id: 3, message_type: "user" }), retry(4, 1, "interrupted", "other"),
            makeMessage({ id: 5, content: "legacy" })];
        const rows = messages.map(message => ({ messageId: message.id, estimatedHeight: 20,
            messageElement: <div key={message.id}>{message.content}</div>, groupControl: null }));
        const grouped = groupUnmergedRetryEntries(messages, rows);
        expect(grouped.map(row => row.messageId)).toEqual([2, 3, 4, 5]);
        expect(grouped[0].messageIds).toEqual([1, 2]);
        expect(grouped[0].estimatedHeight).toBe(40);
        expect(grouped[1]).toBe(rows[2]);
        expect(grouped[3]).toBe(rows[4]);
    });
});

describe("turn-stable render items", () => {
    const firstTurn = [
        makeMessage({ id: 1, message_type: "user", content: "问题一" }),
        makeMessage({ id: 2, message_type: "reasoning", content: "思考" }),
        makeMessage({ id: 3, message_type: "response", content: "回答一" }),
    ];

    it("should keep the previous turn's row keys when the next user turn is appended", () => {
        const { result, rerender } = renderHook(
            ({ messages }) => useMessageListElements(makeHookProps(messages)),
            { initialProps: { messages: firstTurn } },
        );
        // Message rows only: the trailing spacer always follows the newest turn.
        const before = result.current.renderItems.filter((item) => item.turnKey === "user-1" && item.messageId !== null);
        expect(before.every((item) => item.lastTurn)).toBe(true);

        rerender({ messages: [...firstTurn, makeMessage({ id: 4, message_type: "user", content: "问题二" })] });

        const after = result.current.renderItems;
        const previousTurn = after.filter((item) => item.turnKey === "user-1" && item.messageId !== null);
        expect(previousTurn.map((item) => item.key)).toEqual(before.map((item) => item.key));
        expect(previousTurn.some((item) => item.lastTurn)).toBe(false);
        expect(after.filter((item) => item.lastTurn).map((item) => item.turnKey)).toEqual(["user-4", "user-4"]);
    });

    it("should keep the merged bubble key while streamed replies join the group", () => {
        const { result, rerender } = renderHook(
            ({ messages }) => useMessageListElements(makeHookProps(messages)),
            { initialProps: { messages: firstTurn.slice(0, 2) } },
        );
        const keyBefore = result.current.renderItems.find((item) => item.messageIds?.includes(2))?.key;

        rerender({ messages: firstTurn });

        const merged = result.current.renderItems.find((item) => item.messageIds?.includes(3));
        expect(merged?.messageIds).toEqual([2, 3]);
        expect(merged?.key).toBe(keyBefore);
    });

    it("should keep the previous live bubble whole when it becomes history", () => {
        const longResponse = Array.from({ length: 40 }, () => "a very long assistant response line").join("\n\n");
        const firstTurn = [
            makeMessage({ id: 1, message_type: "user", content: "user-1" }),
            makeMessage({ id: 2, message_type: "response", content: longResponse }),
            makeMessage({ id: 3, message_type: "response", content: longResponse }),
        ];
        const { result, rerender } = renderHook(
            ({ messages }) => useMessageListElements(makeHookProps(messages)),
            { initialProps: { messages: firstTurn } },
        );
        expect(result.current.renderItems.find((item) => item.key === "merged-2")?.lastTurn).toBe(true);

        rerender({ messages: [...firstTurn, makeMessage({ id: 4, message_type: "user", content: "user-2" })] });

        // Same row (no segment re-split), so the bubble is not remounted by the send.
        expect(result.current.renderItems.some((item) => item.key.includes(":segment-"))).toBe(false);
        expect(result.current.renderItems.find((item) => item.key === "merged-2")?.messageIds).toEqual([2, 3]);
    });
});

it.each([true, false])("should render Ask text directly with no bubble or bottom spacer (merge=%s)", merge => {
    const props = makeHookProps([makeMessage({ id: 5, content: "第一段" }), makeMessage({ id: 6, content: "第二段" })]);
    const { result } = renderHook(() => useMessageListElements({
        ...props, answerOnly: true, mergeAssistantMessages: merge,
    }));
    const { container } = render(<>{result.current.renderItems.map(row => <div key={row.key}>{row.element}</div>)}</>);
    expect(screen.getByText("第一段")).toHaveAttribute("data-merged-mode", "true");
    expect(screen.getByText("第二段")).toHaveAttribute("data-merged-mode", "true");
    expect(container.querySelector('[data-message-type="merged"], [data-aipp-slot="chat-bottom-spacer"]')).toBeNull();
});

it("keeps two replies separately actionable after a middle question was deleted", () => {
    const props = makeHookProps([
        makeMessage({ id: 1, message_type: "user" }),
        makeMessage({ id: 2, content: "上一条回复" }),
        makeMessage({ id: 4, content: "下一条回复", metadata_json: '{"starts_reply_after_deletion":true}' }),
        makeMessage({ id: 5, content: "补充内容" }),
    ]);
    const { result } = renderHook(() => useMessageListElements({ ...props, mergeAssistantMessages: true }));
    expect(result.current.renderItems.find(row => row.key === "merged-2")?.messageIds).toEqual([2]);
    expect(result.current.renderItems.find(row => row.key === "merged-4")?.messageIds).toEqual([4, 5]);
});
