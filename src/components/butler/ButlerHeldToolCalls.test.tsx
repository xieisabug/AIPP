import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";

import type { MCPToolCallUpdateEvent } from "@/data/Conversation";
import { noteToolReview, resetToolReviewsForTests } from "@/hooks/toolReviewStore";
import { emit } from "@tauri-apps/api/event";
import ButlerHeldToolCalls, { describeHold, summarizeParameters } from "./ButlerHeldToolCalls";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(() => Promise.resolve(null)) }));
vi.mock("sonner", () => ({ toast: { error: vi.fn() } }));
const antiLeakage = { enabled: false, isRevealed: false };
vi.mock("@/contexts/AntiLeakageContext", () => ({ useAntiLeakage: () => antiLeakage }));
vi.mock("@/hooks/use-platform", () => ({ useIsMobilePlatform: () => false }));

const call = (call_id: number, status: MCPToolCallUpdateEvent["status"], conversation_id = 7, parameters = "{}"): MCPToolCallUpdateEvent => ({
    call_id, conversation_id, status, server_name: "aipp-operation", tool_name: `tool_${call_id}`, parameters,
});
const states = (...calls: MCPToolCallUpdateEvent[]) => new Map(calls.map((c) => [c.call_id, c]));
const heldNames = () => screen.queryAllByRole("group", { name: /^待确认的工具调用/ }).map((el) => el.getAttribute("aria-label"));
let held: number[];
const refresh = async (ids: number[]) => {
    held = ids;
    await act(async () => { await emit("approval_attention_changed", { conversation_id: 7 }); });
};

describe("ButlerHeldToolCalls", () => {
    beforeEach(() => {
        vi.useFakeTimers();
        resetToolReviewsForTests();
        held = [];
        vi.mocked(invoke).mockReset().mockImplementation(async (command, args) =>
            command === "list_held_tool_call_ids" && args && "conversationId" in args && args.conversationId === 7 ? held : null);
        vi.mocked(toast.error).mockReset();
        antiLeakage.enabled = false;
    });
    afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });

    it("shows only explicit holds in a slow mixed native batch, even when events arrive separately", async () => {
        noteToolReview(2, { phase: "reviewing", callId: 2 });
        noteToolReview(3, { phase: "done", callId: 3, verdict: "safe", reason: "" });
        noteToolReview(4, { phase: "done", callId: 4, verdict: "risky", reason: "删除文件" });
        held = [4, 5, 6];
        render(<ButlerHeldToolCalls conversationId={7}
            mcpToolCallStates={states(call(1, "pending"), call(2, "pending"), call(3, "pending"), call(4, "pending"),
                call(5, "executing"), call(6, "pending", 8))} />);
        await act(async () => { vi.advanceTimersByTime(30000); });
        expect(heldNames()).toEqual(["待确认的工具调用 tool_4"]);
        expect(screen.getByText("自动审核认为有风险")).toBeTruthy();
        expect(screen.getByText("：删除文件")).toBeTruthy();
        expect(vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "list_held_tool_call_ids")).toHaveLength(1);
        act(() => noteToolReview(2, { phase: "done", callId: 2, verdict: "error", reason: "超时" }));
        expect(heldNames()).toEqual(["待确认的工具调用 tool_4"]);
        await refresh([2]);
        expect(heldNames()).toEqual(["待确认的工具调用 tool_2"]);
        expect(screen.getByText("自动审核失败，需要你确认")).toBeTruthy();
        await refresh([]);
        expect(heldNames()).toEqual([]);
    });

    it("restores a manual approval without a review log and drops it on execution", async () => {
        held = [1];
        const { rerender } = render(<ButlerHeldToolCalls conversationId={7} mcpToolCallStates={states(call(1, "pending"))} />);
        await act(async () => {});
        expect(screen.getByText("需要你确认后执行")).toBeTruthy();
        rerender(<ButlerHeldToolCalls conversationId={7} mcpToolCallStates={states(call(1, "executing"))} />);
        expect(heldNames()).toEqual([]);
    });

    it("ignores a late held snapshot after a newer release", async () => {
        let resolve!: (ids: number[]) => void;
        const first = new Promise<number[]>(done => { resolve = done; });
        let requested = false;
        vi.mocked(invoke).mockImplementation(command => {
            if (command !== "list_held_tool_call_ids") return Promise.resolve(null);
            if (requested) return Promise.resolve([]);
            requested = true;
            return first;
        });
        render(<ButlerHeldToolCalls conversationId={7} mcpToolCallStates={states(call(1, "pending"))} />);
        await act(async () => {});
        await refresh([]);
        await act(async () => resolve([1]));
        expect(heldNames()).toEqual([]);
    });

    it("keeps auto-approved calls hidden and isolates conversation switches", async () => {
        const { rerender } = render(<ButlerHeldToolCalls conversationId={7} mcpToolCallStates={states(call(1, "pending"))} />);
        await act(async () => { vi.advanceTimersByTime(6000); });
        expect(heldNames()).toEqual([]);
        act(() => noteToolReview(1, { phase: "done", callId: 1, verdict: "safe", reason: "" }));
        expect(heldNames()).toEqual([]);
        await refresh([2]);
        rerender(<ButlerHeldToolCalls conversationId={8} mcpToolCallStates={states(call(2, "pending", 8))} />);
        await act(async () => {});
        expect(heldNames()).toEqual([]);
    });

    it("should execute or reject the call when the user clicks the action buttons", async () => {
        render(<ButlerHeldToolCalls conversationId={7} mcpToolCallStates={states(call(1, "pending"), call(2, "pending"))} />);
        await refresh([1, 2]);
        await act(async () => { fireEvent.click(screen.getAllByText("允许一次")[0]); });
        expect(invoke).toHaveBeenCalledWith("execute_mcp_tool_call", { callId: 1, triggerContinuation: true, pendingOnly: true });
        await act(async () => { fireEvent.click(screen.getAllByText("拒绝")[1]); });
        expect(invoke).toHaveBeenCalledWith("reject_mcp_tool_call", { callId: 2 });
    });

    it("should disable actions while a decision is in flight and toast the concrete error on failure", async () => {
        let fail: (reason: unknown) => void = () => undefined;
        render(<ButlerHeldToolCalls conversationId={7} mcpToolCallStates={states(call(1, "pending"))} />);
        await refresh([1]);
        vi.mocked(invoke).mockImplementation(() => new Promise((_, reject) => { fail = reject; }));
        fireEvent.click(screen.getByText("允许一次"));
        const buttons = screen.getByRole("group", { name: "审批操作" }).querySelectorAll<HTMLButtonElement>("button:disabled");
        expect(buttons.length).toBe(2);
        fireEvent.click(screen.getByText("拒绝"));
        const decisions = vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "execute_mcp_tool_call" || cmd === "reject_mcp_tool_call");
        expect(decisions.map(([cmd]) => cmd)).toEqual(["execute_mcp_tool_call"]);
        await act(async () => { fail("MCP 服务未连接"); });
        expect(toast.error).toHaveBeenCalledWith("执行工具 tool_1 失败（调用 #1）：MCP 服务未连接");
        expect(screen.getByText("允许一次").closest("button")!.disabled).toBe(false);
    });

    it("should summarize parameters when collapsed and show labeled fields with the original request when expanded", async () => {
        render(<ButlerHeldToolCalls conversationId={7}
            mcpToolCallStates={states(call(1, "pending", 7, '{"path":"/tmp/a","recursive":true}'))} />);
        await refresh([1]);
        expect(screen.getByText("path: /tmp/a · recursive: true")).toBeTruthy();
        fireEvent.click(screen.getByText("参数"));
        expect(screen.getByText("收起参数")).toBeTruthy();
        expect(screen.getByText("包含子目录")).toBeVisible();
        expect(screen.getByText("是")).toBeVisible();
        fireEvent.click(screen.getByText("请求详情"));
        expect(screen.getByText(/"recursive":true/)).toBeVisible();
    });

    it("should mask tool name and parameters when anti-leakage is enabled", async () => {
        antiLeakage.enabled = true;
        render(<ButlerHeldToolCalls conversationId={7}
            mcpToolCallStates={states(call(1, "pending", 7, '{"secret":"abc"}'))} />);
        await refresh([1]);
        expect(screen.queryByText(/abc/)).toBeNull();
        expect(screen.queryByText("tool_1")).toBeNull();
    });

    it("should dock above the floating desktop input capsule instead of sitting under it", async () => {
        vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
        const rect = (left: number, top: number, right: number, bottom: number) =>
            ({ left, top, right, bottom, width: right - left, height: bottom - top, x: left, y: top, toJSON: () => ({}) }) as DOMRect;
        const { container } = render(
            <div data-testid="column">
                <ButlerHeldToolCalls conversationId={7} mcpToolCallStates={states(call(1, "pending"))} floating />
                <div data-aipp-slot="chat-input-area-container" />
            </div>,
        );
        const panel = container.querySelector<HTMLElement>('[data-aipp-slot="butler-held-tool-calls"]')!;
        const anchor = panel.parentElement!;
        const capsule = container.querySelector<HTMLElement>('[data-aipp-slot="chat-input-area-container"]')!;
        anchor.getBoundingClientRect = () => rect(0, 800, 1000, 800);
        capsule.getBoundingClientRect = () => rect(100, 700, 830, 755);
        act(() => { window.dispatchEvent(new Event("resize")); });
        expect(panel.style.left).toBe("100px");
        expect(panel.style.right).toBe("170px");
        expect(panel.style.bottom).toBe("108px");
        await refresh([1]);
        expect(panel.querySelector('[data-aipp-slot="butler-held-tool-call"]')).toBeTruthy();
    });
});

describe("held tool call helpers", () => {
    it("should describe why a call is held based on the review verdict", () => {
        expect(describeHold(null)).toEqual({ title: "需要你确认后执行", reason: "" });
        expect(describeHold({ phase: "done", callId: 1, verdict: "risky", reason: " 目标不明确 " }))
            .toEqual({ title: "自动审核认为有风险", reason: "目标不明确" });
        expect(describeHold({ phase: "done", callId: 1, verdict: "error", reason: "超时" }).title).toBe("自动审核失败，需要你确认");
    });

    it("should truncate long values and fall back to raw text when parameters are not JSON", () => {
        expect(summarizeParameters(JSON.stringify({ text: "x".repeat(60) }))).toBe(`text: ${"x".repeat(40)}…`);
        expect(summarizeParameters("not json")).toBe("not json");
        expect(summarizeParameters("{}")).toBe("");
    });
});
