import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { invoke, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { noteToolReview, resetToolReviewsForTests } from "@/hooks/toolReviewStore";
import { emit } from "@tauri-apps/api/event";
import { AskWorkspace } from "./AskWorkspace";
import type { ComponentProps } from "react";
import type { MCPToolCallUpdateEvent, Message } from "@/data/Conversation";
import { ToolErrorContinueProvider } from "../McpToolCall";

const display = { isShowThinking: true };
vi.mock("@/hooks/useDisplayConfig", () => ({ useDisplayConfig: () => display }));
vi.mock("@/contexts/AntiLeakageContext", () => ({ useAntiLeakage: () => ({ enabled: false }) }));

function props(): ComponentProps<typeof AskWorkspace> {
    return {
        children: null, assistantId: 1, conversationId: "83", tasks: [], messages: [], running: true, creating: false,
        calls: new Map(), streams: new Map(), activities: new Map(), queue: [], promote: vi.fn(), sendNow: vi.fn(),
        cancelQueued: vi.fn(), regenerate: vi.fn(), hasDelivery: false, turn: { rows: [], answer: [], questionId: 10 },
    };
}
function call(id: number): MCPToolCallUpdateEvent {
    return { call_id: id, message_id: 11, status: "pending", conversation_id: 83, tool_name: "工具" + id };
}

beforeEach(() => {
    vi.useFakeTimers();
    display.isShowThinking = true;
    mockInvokeHandler("list_held_tool_call_ids", () => []);
    resetToolReviewsForTests();
    vi.mocked(invoke).mockClear();
    for (const name of ["stop_mcp_tool_call", "get_tool_review", "tool_grant_context", "reject_mcp_tool_call", "continue_with_error"]) {
        mockInvokeHandler(name, () => null);
    }
});
afterEach(() => { vi.useRealTimers(); });

it("should keep one actionable request and preserve a form when an unanchored tool waits for approval", async () => {
    const state = props();
    mockInvokeHandler("list_held_tool_call_ids", () => [1]);
    state.tasks = [{ key: "form", label: "需要你回答", content: <input aria-label="选项" /> }];
    state.calls.set(1, call(1));
    state.calls.set(2, { ...call(2), conversation_id: 84 });
    const { rerender } = render(<AskWorkspace {...state} />);
    fireEvent.change(screen.getByLabelText("选项"), { target: { value: "PDF" } });
    await act(async () => { vi.advanceTimersByTime(1600); });
    expect(screen.getByText("1 / 2")).toBeVisible();
    expect(screen.queryByRole("button", { name: "允许一次" })).toBeNull();
    fireEvent.click(screen.getByLabelText("切换请求"));
    expect(screen.getByText("工具1").closest("[inert]")).toBeTruthy();
    act(() => vi.advanceTimersByTime(450));
    expect(screen.getByText("工具1").closest("[inert]")).toBeNull();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "拒绝" })); });
    expect(invoke).toHaveBeenCalledWith("reject_mcp_tool_call", { callId: 1 });
    rerender(<AskWorkspace {...state} calls={new Map()} />);
    act(() => vi.advanceTimersByTime(450));
    expect(screen.getByLabelText("选项")).toHaveValue("PDF");
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.getByLabelText("选项")).not.toBeVisible();
    fireEvent.click(screen.getByText("需要你回答"));
    expect(screen.getByLabelText("选项")).toHaveValue("PDF");
});

it("should distinguish auto review from a held call and remove resolved approvals", async () => {
    const state = props();
    state.calls.set(3, call(3));
    noteToolReview(3, { callId: 3, phase: "reviewing" });
    const { rerender } = render(<AskWorkspace {...state} />);
    await act(async () => { vi.advanceTimersByTime(1600); });
    expect(screen.getByText("正在审核工具")).toBeVisible();
    expect(screen.queryByText("允许一次")).toBeNull();
    act(() => noteToolReview(3, { callId: 3, phase: "done", verdict: "risky", reason: "写入外部目录" }));
    expect(screen.queryByText("允许一次")).toBeNull();
    mockInvokeHandler("list_held_tool_call_ids", () => [3]);
    await act(async () => { await emit("approval_attention_changed", { conversation_id: 83 }); });
    expect(screen.getByText(/写入外部目录/)).toBeVisible();
    rerender(<AskWorkspace {...state} calls={new Map([[3, { ...call(3), status: "executing" }]])} />);
    expect(screen.queryByText("允许一次")).toBeNull();
});

it("only opens an in-flight review when the user explicitly takes over in the process view", async () => {
    const state = props();
    state.calls.set(6, call(6));
    noteToolReview(6, { callId: 6, phase: "reviewing" });
    render(<AskWorkspace {...state} />);
    fireEvent.click(screen.getByText("正在审核工具"));
    expect(screen.queryByText("允许一次")).toBeNull();
    fireEvent.click(screen.getByText("手动处理"));
    expect(screen.getByRole("button", { name: "允许一次" })).toBeVisible();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "拒绝" })); });
    expect(invoke).toHaveBeenCalledWith("reject_mcp_tool_call", { callId: 6 });
});

it("should stop only the executing tool selected in the process view", async () => {
    const state = props();
    state.calls.set(4, { ...call(4), status: "executing" });
    render(<AskWorkspace {...state} />);
    fireEvent.click(screen.getByText(/正在执行 工具4/));
    await act(async () => { fireEvent.click(screen.getByText("停止工具")); });
    expect(invoke).toHaveBeenCalledWith("stop_mcp_tool_call", { callId: 4 });
    expect(screen.getByText("正在停止")).toBeDisabled();
});

it("should offer regeneration for a reasoning-only completion without showing hidden reasoning", () => {
    const state = props();
    display.isShowThinking = false;
    state.turn!.rows = [{ id: 11, message_type: "reasoning", content: "内部过程", finish_time: null } as Message];
    const { rerender } = render(<AskWorkspace {...state} />);
    expect(screen.getByText(/正在思考/)).toBeVisible();
    expect(screen.queryByText("内部过程")).toBeNull();
    rerender(<AskWorkspace {...state} running={false} outcome="complete" />);
    fireEvent.click(screen.getByText("重新生成"));
    expect(state.regenerate).toHaveBeenCalledWith(10);
    rerender(<AskWorkspace {...state} running={false} outcome="complete" hasDelivery />);
    expect(screen.queryByText("重新生成")).toBeNull();
});

it("should open queue actions without rendering the user's text", () => {
    const state = props();
    state.queue.push({ id: 12, created_time: new Date(), conversation_id: 83, assistant_id: 1, status: "queued",
        queue_kind: "normal", prompt: "私密提问", updated_time: new Date(), request_json: '{"attachment_list":[17]}' });
    const { rerender } = render(<AskWorkspace {...state} />);
    fireEvent.click(screen.getByText("1 条排队中"));
    expect(screen.queryByText("私密提问")).toBeNull();
    expect(screen.getByText(/1 个附件/)).toBeVisible();
    fireEvent.click(screen.getByText("插队"));
    expect(state.promote).toHaveBeenCalledWith(12);
    expect(screen.queryByText("立即发送")).toBeNull();
    rerender(<AskWorkspace {...state} running={false} />);
    expect(screen.queryByText("插队")).toBeNull();
    fireEvent.click(screen.getByText("立即发送"));
    expect(state.sendNow).toHaveBeenCalledWith(12);
});

it("should let the user continue a failed tool exactly once when automatic continuation is disabled", async () => {
    const state = props();
    state.turn!.rows = [{ id: 11, message_type: "response", content: "" } as Message];
    state.calls.set(7, { ...call(7), status: "failed", error: "连接超时" });
    render(<ToolErrorContinueProvider value={false}><AskWorkspace {...state} /></ToolErrorContinueProvider>);
    const panel = screen.getByRole("region", { name: "待处理请求" });
    expect(within(panel).getByText("连接超时")).toBeVisible();
    await act(async () => { fireEvent.click(within(panel).getByText("以错误继续")); });
    expect(invoke).toHaveBeenCalledWith("continue_with_error", { callId: 7, errorMessage: "连接超时" });
    expect(screen.queryByText("以错误继续")).toBeNull();
});

it.each(["用户拒绝执行：文件外发", "Stopped by user"])("should not offer retry for %s", error => {
    const state = props();
    state.turn!.rows = [{ id: 11, message_type: "response", content: "" } as Message];
    state.calls.set(7, { ...call(7), status: "failed", error });
    render(<ToolErrorContinueProvider value={false}><AskWorkspace {...state} running={false}
        regenerateButton={<button>重新生成</button>} outcome="complete" /></ToolErrorContinueProvider>);
    expect(screen.queryByText("以错误继续")).toBeNull();
    expect(screen.queryByText("重试")).toBeNull();
    expect(screen.getAllByText("重新生成")).toHaveLength(1);
    expect(screen.getByText(error.startsWith("用户") ? "工具已拒绝" : "工具已停止")).toBeVisible();
});
