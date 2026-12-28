import { renderHook } from "@testing-library/react";
import { it, expect } from "vitest";
import type { McpToolComponentToolCall } from "@/services/mcpToolComponentRegistry";
import { useToolCallState } from "./ToolCallStatus";

it("should prefer explicit and newly created call IDs over earlier model matches", () => {
    const states = new Map<number, McpToolComponentToolCall>([
        [1, { call_id: 1, conversation_id: 8, llm_call_id: "old", status: "failed" }],
        [2, { call_id: 2, conversation_id: 8, status: "executing" }],
        [3, { call_id: 3, conversation_id: 8, status: "success" }],
    ]);
    const initialProps: { callId?: number; created: number | null } = { created: null };
    const { result, rerender } = renderHook(
        ({ callId, created }: typeof initialProps) =>
            useToolCallState({ callId, llmCallId: "old", mcpToolCallStates: states }, created),
        { initialProps },
    );
    expect(result.current.stateOverride?.status).toBe("failed");
    rerender({ created: 2 });
    expect(result.current.stateOverride?.status).toBe("executing");
    rerender({ callId: 3, created: 2 });
    expect(result.current.stateOverride?.status).toBe("success");
});
