import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { emit } from "@tauri-apps/api/event";
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import McpToolCall, { ToolErrorContinueProvider } from "@/components/McpToolCall";
import type { MCPToolCallUpdateEvent } from "@/data/Conversation";
import { clearAllMockHandlers, invoke, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { noteToolReview, resetToolReviewsForTests } from "@/hooks/toolReviewStore";

vi.mock("@/contexts/AntiLeakageContext", () => ({
    useAntiLeakage: () => ({
        enabled: false,
        isRevealed: true,
    }),
}));

const platformState = vi.hoisted(() => ({ mobile: false }));
vi.mock("@/hooks/use-platform", async (importOriginal) => ({
    ...(await importOriginal<typeof import("@/hooks/use-platform")>()),
    useIsMobilePlatform: () => platformState.mobile,
}));

vi.mock("@/components/magicui/shine-border", () => ({
    ShineBorder: () => <div data-testid="shine-border" />,
}));

const flushEffects = async () => {
    await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
    });
};

describe("McpToolCall call_id binding", () => {
    const originalResizeObserver = globalThis.ResizeObserver;

    beforeAll(() => {
        class MockResizeObserver implements ResizeObserver {
            observe(): void { }
            unobserve(): void { }
            disconnect(): void { }
        }

        globalThis.ResizeObserver = MockResizeObserver;
    });

    afterAll(() => {
        globalThis.ResizeObserver = originalResizeObserver;
    });

    beforeEach(() => {
        mockInvokeHandler("list_held_tool_call_ids", () => []);
    });

    afterEach(() => {
        clearAllMockHandlers();
        resetToolReviewsForTests();
        vi.clearAllMocks();
    });

    it("does not guess an existing tool call when streamed call_id is still missing", async () => {
        const conversationId = 7;
        const guessedCallId = 41;

        mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => [
            {
                id: guessedCallId,
                conversation_id: conversationId,
                message_id: 10,
                server_id: 1,
                server_name: "demo-server",
                tool_name: "demo-tool",
                parameters: "{\"query\":\"hello\"}",
                status: "executing",
                created_time: "2024-01-01T00:00:00.000Z",
            },
        ]);

        const mcpToolCallStates = new Map<number, MCPToolCallUpdateEvent>([
            [guessedCallId, {
                call_id: guessedCallId,
                conversation_id: conversationId,
                status: "executing",
                server_name: "demo-server",
                tool_name: "demo-tool",
                parameters: "{\"query\":\"hello\"}",
            }],
        ]);

        render(
            <McpToolCall
                conversationId={conversationId}
                messageId={10}
                serverName="demo-server"
                toolName="demo-tool"
                parameters='{"query":"hello"}'
                mcpToolCallStates={mcpToolCallStates}
                shiningMcpCallId={guessedCallId}
            />
        );

        await flushEffects();

        expect(invoke).not.toHaveBeenCalledWith(
            "get_mcp_tool_calls_by_conversation",
            { conversationId }
        );
        expect(screen.queryByText("执行中")).not.toBeInTheDocument();
        expect(screen.queryByTestId("shine-border")).not.toBeInTheDocument();
    });

    it("renders pending state without showing a shine border", async () => {
        const conversationId = 8;
        const callId = 52;

        mockInvokeHandler("get_mcp_tool_call", () => ({
            id: callId,
            conversation_id: conversationId,
            message_id: 12,
            server_id: 1,
            server_name: "demo-server",
            tool_name: "demo-tool",
            parameters: "{\"query\":\"hello\"}",
            status: "pending",
            created_time: "2024-01-01T00:00:00.000Z",
        }));

        const mcpToolCallStates = new Map<number, MCPToolCallUpdateEvent>([
            [callId, {
                call_id: callId,
                conversation_id: conversationId,
                status: "pending",
                server_name: "demo-server",
                tool_name: "demo-tool",
                parameters: "{\"query\":\"hello\"}",
            }],
        ]);

        render(
            <McpToolCall
                conversationId={conversationId}
                messageId={12}
                callId={callId}
                serverName="demo-server"
                toolName="demo-tool"
                parameters='{"query":"hello"}'
                mcpToolCallStates={mcpToolCallStates}
                shiningMcpCallId={null}
            />
        );

        await flushEffects();

        expect(screen.getByText("待执行")).toBeInTheDocument();
        expect(screen.queryByRole("button", { name: "允许一次" })).toBeNull();
        expect(screen.queryByRole("button", { name: "拒绝" })).toBeNull();
        expect(screen.queryByTestId("shine-border")).not.toBeInTheDocument();
    });

    it("should request a round completion check when a non-last tool is executed", async () => {
        const user = userEvent.setup();
        mockInvokeHandler("list_held_tool_call_ids", () => [52]);
        mockInvokeHandler("get_mcp_tool_call", () => ({ id: 52, status: "pending" }));
        mockInvokeHandler("execute_mcp_tool_call", () => ({ id: 52, status: "success", result: "ok" }));
        render(<McpToolCall conversationId={8} messageId={12} callId={52}
            serverName="demo-server" toolName="demo-tool" parameters="{}" isLastCall={false} />);
        await flushEffects();
        await user.click(await screen.findByRole("button", { name: "允许一次" }));
        expect(invoke).toHaveBeenCalledWith("execute_mcp_tool_call", {
            callId: 52, triggerContinuation: true, pendingOnly: true,
        });
    });

    it("should show the image summary without base64 when a file read returns an image", async () => {
        const result = JSON.stringify([
            { type: "text", text: "已读取图片，原图 320×240，附图 image/png。" },
            { type: "image", mimeType: "image/png", data: "iVBORw0KGgo" },
        ]);
        mockInvokeHandler("get_mcp_tool_call", () => ({ id: 153, status: "success", result }));
        render(<McpToolCall conversationId={18} messageId={22} callId={153}
            serverName="operation" toolName="read_file" parameters='{"file_path":"/image.png"}'
            mcpToolCallStates={new Map([[153, {
                call_id: 153, conversation_id: 18, status: "success", server_name: "operation",
                tool_name: "read_file", parameters: "{}", result,
            }]])} shiningMcpCallId={null} />);
        await flushEffects();
        await userEvent.click(screen.getByTitle("展开详情"));
        expect(screen.getByText(/已读取图片，原图 320×240/)).toBeInTheDocument();
        expect(screen.queryByText(/iVBORw0KGgo/)).not.toBeInTheDocument();
    });

    it("keeps a successful result when a later success update omits result", async () => {
        const conversationId = 18;
        const callId = 152;
        const resultText = "{\"items\":[\"search-result\"]}";

        mockInvokeHandler("get_mcp_tool_call", () => ({
            id: callId,
            conversation_id: conversationId,
            message_id: 22,
            server_id: 1,
            server_name: "search",
            tool_name: "search_web",
            parameters: "{\"query\":\"hello\"}",
            status: "success",
            result: resultText,
            created_time: "2024-01-01T00:00:00.000Z",
        }));

        const firstState = new Map<number, MCPToolCallUpdateEvent>([
            [callId, {
                call_id: callId,
                conversation_id: conversationId,
                status: "success",
                server_name: "search",
                tool_name: "search_web",
                parameters: "{\"query\":\"hello\"}",
                result: resultText,
            }],
        ]);

        const { rerender } = render(
            <McpToolCall
                conversationId={conversationId}
                messageId={22}
                callId={callId}
                serverName="search"
                toolName="search_web"
                parameters='{"query":"hello"}'
                mcpToolCallStates={firstState}
                shiningMcpCallId={null}
            />
        );

        await flushEffects();
        expect(screen.queryByText(/search-result/)).not.toBeInTheDocument();
        await userEvent.click(screen.getByTitle("展开详情"));
        expect(screen.getByText(/search-result/)).toBeInTheDocument();
        await userEvent.click(screen.getByTitle("收起详情"));
        expect(screen.queryByText(/search-result/)).not.toBeInTheDocument();

        const laterState = new Map<number, MCPToolCallUpdateEvent>([
            [callId, {
                call_id: callId,
                conversation_id: conversationId,
                status: "success",
                server_name: "search",
                tool_name: "search_web",
                parameters: "{\"query\":\"hello\"}",
            }],
        ]);

        rerender(
            <McpToolCall
                conversationId={conversationId}
                messageId={22}
                callId={callId}
                serverName="search"
                toolName="search_web"
                parameters='{"query":"hello"}'
                mcpToolCallStates={laterState}
                shiningMcpCallId={null}
            />
        );

        await flushEffects();
        expect(screen.queryByText(/search-result/)).not.toBeInTheDocument();
        await userEvent.click(screen.getByTitle("展开详情"));
        expect(screen.getByText(/search-result/)).toBeInTheDocument();
    });

    it("renders streaming state with '生成中' badge and shine border", async () => {
        const conversationId = 9;

        render(
            <McpToolCall
                conversationId={conversationId}
                messageId={14}
                serverName="demo-server"
                toolName="demo-tool"
                parameters='{"partial":"args"}'
                mcpToolCallStates={new Map()}
                shiningMcpCallId={null}
                isStreaming={true}
            />
        );

        await flushEffects();

        // Should show "生成中" badge
        expect(screen.getByText("生成中")).toBeInTheDocument();
        // Streaming state should show shine border
        expect(screen.getByTestId("shine-border")).toBeInTheDocument();
        // Should display server and tool name
        expect(screen.getByText("demo-server")).toBeInTheDocument();
        expect(screen.getByText("demo-tool")).toBeInTheDocument();
    });

    it("does not show execute button in streaming state", async () => {
        const conversationId = 10;

        render(
            <McpToolCall
                conversationId={conversationId}
                messageId={15}
                serverName="demo-server"
                toolName="demo-tool"
                parameters='{}'
                mcpToolCallStates={new Map()}
                shiningMcpCallId={null}
                isStreaming={true}
            />
        );

        await flushEffects();

        // No execute/play button should be visible
        expect(screen.queryByTitle("执行")).not.toBeInTheDocument();
        expect(screen.queryByTitle("重新执行")).not.toBeInTheDocument();
        expect(screen.queryByTitle("停止")).not.toBeInTheDocument();
    });

    it("binds a streaming placeholder to MCP state via llm_call_id", async () => {
        const conversationId = 11;
        const callId = 88;
        const llmCallId = "call_stream_88";

        const mcpToolCallStates = new Map<number, MCPToolCallUpdateEvent>([
            [callId, {
                call_id: callId,
                conversation_id: conversationId,
                status: "executing",
                llm_call_id: llmCallId,
                server_name: "demo-server",
                tool_name: "demo-tool",
                parameters: "{\"query\":\"bound-from-state\"}",
            }],
        ]);

        render(
            <McpToolCall
                conversationId={conversationId}
                messageId={16}
                serverName="demo-server"
                toolName="demo-tool"
                parameters='{"query":"partial"}'
                llmCallId={llmCallId}
                mcpToolCallStates={mcpToolCallStates}
                shiningMcpCallId={callId}
                isStreaming={true}
            />
        );

        await flushEffects();

        expect(screen.getByText("执行中")).toBeInTheDocument();
        expect(screen.getByTestId("shine-border")).toBeInTheDocument();
        expect(screen.getByText(/bound-from-state/)).toBeInTheDocument();
    });

    it("auto-collapses failed calls and hides failed actions when tool error continuation is enabled", async () => {
        const conversationId = 19;
        const callId = 162;
        mockInvokeHandler("get_mcp_tool_call", () => ({
            id: callId,
            conversation_id: conversationId,
            message_id: 23,
            server_id: 1,
            server_name: "demo-server",
            tool_name: "demo-tool",
            parameters: "{\"query\":\"hello\"}",
            status: "failed",
            error: "boom",
            created_time: "2024-01-01T00:00:00.000Z",
        }));

        const mcpToolCallStates = new Map<number, MCPToolCallUpdateEvent>([
            [callId, {
                call_id: callId,
                conversation_id: conversationId,
                status: "failed",
                server_name: "demo-server",
                tool_name: "demo-tool",
                parameters: "{\"query\":\"hello\"}",
                error: "boom",
            }],
        ]);

        render(
            <McpToolCall
                conversationId={conversationId}
                messageId={23}
                callId={callId}
                serverName="demo-server"
                toolName="demo-tool"
                parameters='{"query":"hello"}'
                mcpToolCallStates={mcpToolCallStates}
                shiningMcpCallId={null}
            />
        );

        await flushEffects();

        expect(screen.getByText("失败")).toBeInTheDocument();
        expect(screen.getByTitle("展开详情")).toBeInTheDocument();
        expect(screen.queryByTitle("重新执行")).not.toBeInTheDocument();
        expect(screen.queryByTitle("以错误继续对话")).not.toBeInTheDocument();
        expect(screen.queryByText("重新执行")).not.toBeInTheDocument();
        expect(screen.queryByText("以错误继续")).not.toBeInTheDocument();
    });

    it("does not auto-collapse a failed call after the user manually expands it", async () => {
        const user = userEvent.setup();
        const conversationId = 21;
        const callId = 182;
        mockInvokeHandler("get_mcp_tool_call", () => ({
            id: callId,
            conversation_id: conversationId,
            message_id: 25,
            server_id: 1,
            server_name: "demo-server",
            tool_name: "demo-tool",
            parameters: "{\"query\":\"hello\"}",
            status: "failed",
            error: "boom",
            created_time: "2024-01-01T00:00:00.000Z",
        }));

        const failedState = new Map<number, MCPToolCallUpdateEvent>([
            [callId, {
                call_id: callId,
                conversation_id: conversationId,
                status: "failed",
                server_name: "demo-server",
                tool_name: "demo-tool",
                parameters: "{\"query\":\"hello\"}",
                error: "boom",
            }],
        ]);

        const { rerender } = render(
            <McpToolCall
                conversationId={conversationId}
                messageId={25}
                callId={callId}
                serverName="demo-server"
                toolName="demo-tool"
                parameters='{"query":"hello"}'
                mcpToolCallStates={failedState}
                shiningMcpCallId={null}
            />
        );

        await flushEffects();

        expect(screen.getByTitle("展开详情")).toBeInTheDocument();
        await user.click(screen.getByTitle("展开详情"));
        expect(screen.getByTitle("收起详情")).toBeInTheDocument();
        expect(screen.getByText(/boom/)).toBeInTheDocument();

        const repeatedFailedState = new Map<number, MCPToolCallUpdateEvent>([
            [callId, {
                call_id: callId,
                conversation_id: conversationId,
                status: "failed",
                server_name: "demo-server",
                tool_name: "demo-tool",
                parameters: "{\"query\":\"hello\"}",
                error: "boom",
            }],
        ]);

        rerender(
            <McpToolCall
                conversationId={conversationId}
                messageId={25}
                callId={callId}
                serverName="demo-server"
                toolName="demo-tool"
                parameters='{"query":"hello"}'
                mcpToolCallStates={repeatedFailedState}
                shiningMcpCallId={null}
            />
        );

        await flushEffects();

        expect(screen.getByTitle("收起详情")).toBeInTheDocument();
        expect(screen.getByText(/boom/)).toBeInTheDocument();
    });

    it("keeps failed calls expanded with failed actions when tool error continuation is disabled", async () => {
        const conversationId = 20;
        const callId = 172;
        mockInvokeHandler("get_mcp_tool_call", () => ({
            id: callId,
            conversation_id: conversationId,
            message_id: 24,
            server_id: 1,
            server_name: "demo-server",
            tool_name: "demo-tool",
            parameters: "{\"query\":\"hello\"}",
            status: "failed",
            error: "boom",
            created_time: "2024-01-01T00:00:00.000Z",
        }));

        const mcpToolCallStates = new Map<number, MCPToolCallUpdateEvent>([
            [callId, {
                call_id: callId,
                conversation_id: conversationId,
                status: "failed",
                server_name: "demo-server",
                tool_name: "demo-tool",
                parameters: "{\"query\":\"hello\"}",
                error: "boom",
            }],
        ]);

        render(
            <ToolErrorContinueProvider value={false}>
                <McpToolCall
                    conversationId={conversationId}
                    messageId={24}
                    callId={callId}
                    serverName="demo-server"
                    toolName="demo-tool"
                    parameters='{"query":"hello"}'
                    mcpToolCallStates={mcpToolCallStates}
                    shiningMcpCallId={null}
                />
            </ToolErrorContinueProvider>
        );

        await flushEffects();

        expect(screen.getByText("失败")).toBeInTheDocument();
        expect(screen.getByTitle("收起详情")).toBeInTheDocument();
        expect(screen.getByText("重新执行")).toBeInTheDocument();
        expect(screen.getByText("以错误继续")).toBeInTheDocument();
    });

    it.each([["用户拒绝执行：目标位置", "已拒绝"], ["Stopped by user", "已停止"]])(
        "does not retry a user decision: %s", async (error, label) => {
            const call = { call_id: 72, conversation_id: 20, status: "failed" as const, error };
            render(<ToolErrorContinueProvider value={false}>
                <McpToolCall conversationId={20} messageId={24} callId={72} status="failed" error={error}
                    mcpToolCallStates={new Map([[72, call]])} />
            </ToolErrorContinueProvider>);
            await flushEffects();
            expect(screen.getByText(label)).toBeInTheDocument();
            expect(screen.queryByText("重新执行")).toBeNull();
            expect(screen.queryByText("以错误继续")).toBeNull();
        }
    );

    it("renders protocol-level failures without execution actions when no call_id exists", async () => {
        render(
            <McpToolCall
                conversationId={31}
                messageId={41}
                serverName="default"
                toolName="load_skill"
                parameters='{"command":"skill-creator"}'
                llmCallId="call_setup_failed"
                status="failed"
                error="服务器 'default' 未找到或已禁用"
                mcpToolCallStates={new Map()}
                shiningMcpCallId={null}
            />
        );

        await flushEffects();

        expect(screen.getByText("失败")).toBeInTheDocument();
        expect(screen.getByText(/服务器 'default' 未找到或已禁用/)).toBeInTheDocument();
        expect(screen.getByTitle("收起详情")).toBeInTheDocument();
        expect(screen.queryByTitle("执行")).not.toBeInTheDocument();
        expect(screen.queryByTitle("重新执行")).not.toBeInTheDocument();
        expect(screen.queryByTitle("以错误继续对话")).not.toBeInTheDocument();
        expect(screen.queryByText("重新执行")).not.toBeInTheDocument();
        expect(screen.queryByText("以错误继续")).not.toBeInTheDocument();
    });

    it("should show the review reason and reject button when the review is risky", async () => {
        const user = userEvent.setup();
        mockInvokeHandler("list_held_tool_call_ids", () => [52]);
        mockInvokeHandler("get_tool_review", () => ({
            id: 1,
            conversation_id: 8,
            mcp_tool_call_id: 52,
            verdict: "risky",
            reason: "会删除文件",
            user_decision: null,
        }));
        mockInvokeHandler("reject_mcp_tool_call", () => undefined);

        render(
            <McpToolCall
                conversationId={8}
                messageId={12}
                callId={52}
                serverName="demo-server"
                toolName="bash"
                parameters='{"cmd":"rm"}'
                status="pending"
                mcpToolCallStates={new Map([
                    [52, {
                        call_id: 52,
                        conversation_id: 8,
                        status: "pending",
                        server_name: "demo-server",
                        tool_name: "bash",
                        parameters: "{\"cmd\":\"rm\"}",
                    }],
                ])}
            />
        );

        expect(await screen.findByText(/会删除文件/)).toBeInTheDocument();
        expect(screen.getByText("审核认为有风险")).toBeInTheDocument();
        await user.click(screen.getByRole("button", { name: "拒绝" }));
        expect(invoke).toHaveBeenCalledWith("reject_mcp_tool_call", { callId: 52 });
    });

    it("should show the failure reason when automatic review errors", async () => {
        mockInvokeHandler("list_held_tool_call_ids", () => [53]);
        mockInvokeHandler("get_tool_review", () => ({
            id: 2,
            conversation_id: 8,
            mcp_tool_call_id: 53,
            verdict: "error",
            reason: "自动审核模型超时（20秒）",
            user_decision: null,
        }));

        render(
            <McpToolCall
                conversationId={8}
                messageId={12}
                callId={53}
                serverName="demo-server"
                toolName="bash"
                parameters="{}"
                status="pending"
                mcpToolCallStates={new Map([
                    [53, {
                        call_id: 53,
                        conversation_id: 8,
                        status: "pending",
                        server_name: "demo-server",
                        tool_name: "bash",
                        parameters: "{}",
                    }],
                ])}
            />
        );

        expect(await screen.findByText("自动审核失败")).toBeInTheDocument();
        expect(screen.getByText(/自动审核模型超时（20秒）/)).toBeInTheDocument();
        expect(screen.getByRole("button", { name: "拒绝" })).toBeInTheDocument();
        expect(screen.getByRole("button", { name: "允许一次" })).toBeInTheDocument();
    });

    it("should show the approval reason when automatic review passes", async () => {
        mockInvokeHandler("get_tool_review", () => ({
            id: 3,
            conversation_id: 8,
            mcp_tool_call_id: 54,
            verdict: "safe",
            reason: "只读查询",
            user_decision: null,
        }));

        render(
            <McpToolCall
                conversationId={8}
                messageId={12}
                callId={54}
                serverName="demo-server"
                toolName="search_web"
                parameters='{"query":"大连"}'
                status="success"
                mcpToolCallStates={new Map([
                    [54, {
                        call_id: 54,
                        conversation_id: 8,
                        status: "success",
                        server_name: "demo-server",
                        tool_name: "search_web",
                        parameters: "{\"query\":\"大连\"}",
                    }],
                ])}
            />
        );

        expect(screen.queryByText("审核通过")).not.toBeInTheDocument();
        await userEvent.setup().click(screen.getByTitle("展开详情"));
        expect(await screen.findByText("审核通过")).toBeInTheDocument();
        expect(screen.getByText(/只读查询/)).toBeInTheDocument();
    });

    it("should show automatic review progress without approval controls", async () => {
        noteToolReview(55, { phase: "reviewing", callId: 55 });

        render(
            <McpToolCall
                conversationId={8}
                messageId={12}
                callId={55}
                serverName="demo-server"
                toolName="bash"
                parameters="{}"
                status="pending"
                mcpToolCallStates={new Map([
                    [55, {
                        call_id: 55,
                        conversation_id: 8,
                        status: "pending",
                        server_name: "demo-server",
                        tool_name: "bash",
                        parameters: "{}",
                    }],
                ])}
            />
        );

        expect(await screen.findByText("自动审核中")).toBeInTheDocument();
        expect(screen.queryByRole("button", { name: "允许一次" })).toBeNull();
        expect(screen.queryByRole("button", { name: "拒绝" })).toBeNull();
        act(() => noteToolReview(55, { phase: "done", callId: 55, verdict: "safe", reason: "" }));
        expect(screen.queryByRole("button", { name: "允许一次" })).toBeNull();
    });

    it("should cancel the in-flight auto-review notice when the user manually executes", async () => {
        mockInvokeHandler("execute_mcp_tool_call", () => ({ id: 55, status: "success", result: "ok" }));
        noteToolReview(55, { phase: "reviewing", callId: 55 });
        render(
            <McpToolCall manualReview
                conversationId={8}
                messageId={12}
                callId={55}
                serverName="demo-server"
                toolName="bash"
                parameters="{}"
                status="pending"
                mcpToolCallStates={new Map([
                    [55, {
                        call_id: 55,
                        conversation_id: 8,
                        status: "pending",
                        server_name: "demo-server",
                        tool_name: "bash",
                        parameters: "{}",
                    }],
                ])}
            />
        );
        expect(await screen.findByText("自动审核中")).toBeInTheDocument();
        await userEvent.setup().click(screen.getByRole("button", { name: "允许一次" }));
        expect(invoke).toHaveBeenCalledWith("execute_mcp_tool_call", {
            callId: 55,
            triggerContinuation: true, pendingOnly: true,
        });
        expect(screen.queryByText("自动审核中")).not.toBeInTheDocument();
    });

    it.each(["risky", "error"])("should update both actions when a live %s review finishes while the call stays pending", async (verdict) => {
        const user = userEvent.setup();
        mockInvokeHandler("get_tool_review", () => null);
        mockInvokeHandler("reject_mcp_tool_call", () => undefined);
        noteToolReview(56, { phase: "reviewing", callId: 56 });
        render(<McpToolCall callId={56} conversationId={8} status="pending" />);
        await user.click(screen.getByTitle("展开详情"));
        expect(screen.getByText("自动审核中")).toBeInTheDocument();
        await act(async () => {
            noteToolReview(56, { phase: "done", callId: 56, verdict, reason: "需要人工判断" });
            mockInvokeHandler("list_held_tool_call_ids", () => [56]);
            await emit("approval_attention_changed", { conversation_id: 8 });
        });
        expect(screen.getByRole("button", { name: "允许一次" })).toBeInTheDocument();
        expect(screen.getByRole("button", { name: "拒绝" })).toBeInTheDocument();
        await user.click(screen.getByTitle("收起详情"));
        expect(screen.getByText("允许一次", { selector: "button" })).toBeVisible();
        await user.click(screen.getByRole("button", { name: "拒绝" }));
        expect(invoke).toHaveBeenCalledWith("reject_mcp_tool_call", { callId: 56 });
        expect(invoke).not.toHaveBeenCalledWith("execute_mcp_tool_call", expect.anything());
        expect(screen.queryByRole("button", { name: "拒绝" })).not.toBeInTheDocument();
    });

    it("should preserve a live decision when the earlier history request returns no review", async () => {
        let resolveHistory!: (value: null) => void;
        mockInvokeHandler("get_tool_review", () => new Promise((resolve) => { resolveHistory = resolve; }));
        mockInvokeHandler("list_held_tool_call_ids", () => [57]);
        render(<McpToolCall callId={57} conversationId={8} status="pending" />);
        await flushEffects();
        await act(async () => {
            noteToolReview(57, { phase: "done", callId: 57, verdict: "error", reason: "模型返回无效 JSON" });
            resolveHistory(null);
        });
        await userEvent.setup().click(screen.getByTitle("展开详情"));
        expect(screen.getByText(/模型返回无效 JSON/)).toBeInTheDocument();
        expect(screen.getByRole("button", { name: "允许一次" })).toBeInTheDocument();
        expect(screen.getByRole("button", { name: "拒绝" })).toBeInTheDocument();
    });

    it("should keep the same approval buttons visible when expanding on mobile", async () => {
        platformState.mobile = true;
        try {
            mockInvokeHandler("get_tool_review", () => null);
            mockInvokeHandler("list_held_tool_call_ids", () => [59]);
            render(<McpToolCall callId={59} conversationId={8} status="pending" />);
            const deny = await screen.findByRole("button", { name: "拒绝" });
            expect(screen.getByRole("group", { name: "审批操作" })).toContainElement(deny);
            expect(screen.getByRole("button", { name: "允许一次" })).toBeInTheDocument();
            await userEvent.setup().click(screen.getByTitle("展开详情"));
            expect(screen.getByRole("button", { name: "允许一次" })).toBeInTheDocument();
            expect(screen.getByRole("button", { name: "拒绝" })).toBe(deny);
        } finally {
            platformState.mobile = false;
        }
    });

    it("should allow rejection when a pending manual call has no review record", async () => {
        mockInvokeHandler("get_tool_review", () => null);
        mockInvokeHandler("list_held_tool_call_ids", () => [58]);
        render(<McpToolCall callId={58} conversationId={8} status="pending" />);
        await flushEffects();
        expect(screen.getByRole("button", { name: "拒绝" })).toBeInTheDocument();
        await userEvent.setup().click(screen.getByTitle("展开详情"));
        expect(screen.getByRole("button", { name: "拒绝" })).toBeInTheDocument();
    });
});
