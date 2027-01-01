import { act, fireEvent, render, screen } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { beforeEach, expect, it, vi } from "vitest";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { AntiLeakageProvider } from "@/contexts/AntiLeakageContext";
import { ButlerApprovalProvider, ButlerToolApprovalDialog } from "./ButlerToolApprovalDialog";

const call = (id: number, owner = 20) => ({
    id, conversation_id: owner, status: "pending", server_name: "test",
    tool_name: "test_tool", parameters: JSON.stringify({ path: `record-${id}` }),
});
const view = (visible = 30, blocked = false, privateMode = false) =>
    <AntiLeakageProvider enabled={privateMode}>
        <ButlerApprovalProvider conversationIds={[20, 30]}>
            <ButlerToolApprovalDialog visibleIds={[visible]}
                assistantName={id => `助手${id}`} blocked={blocked} />
        </ButlerApprovalProvider>
    </AntiLeakageProvider>;
const refresh = () => act(() => emit("approval_attention_changed", { conversation_id: 20 }));

beforeEach(() => {
    mockInvokeHandler("list_pending_approval_conversations", () => []);
    mockInvokeHandler("get_tool_review", () => null);
    mockInvokeHandler("tool_grant_context", () => null);
});

it("should keep the current decision stable when a lower call ID finishes review later", async () => {
    let calls = [call(2)];
    mockInvokeHandler("list_held_tool_calls", () => calls);
    const reject = vi.fn().mockRejectedValueOnce(new Error("暂时不可用")).mockResolvedValue(undefined);
    mockInvokeHandler("reject_mcp_tool_call", reject);
    render(view());
    expect(await screen.findByRole("alertdialog")).toHaveTextContent("record-2");
    calls = [call(1), call(2)];
    await refresh();
    expect(screen.getAllByRole("alertdialog")).toHaveLength(1);
    fireEvent.click(screen.getByText("拒绝"));
    expect(await screen.findByRole("alert")).toHaveTextContent("暂时不可用");
    fireEvent.click(screen.getByText("拒绝"));
    expect(reject.mock.calls).toEqual([[{ callId: 2 }], [{ callId: 2 }]]);
    calls = [call(1)];
    await refresh();
    expect(screen.getByRole("alertdialog")).toHaveTextContent("record-1");
    expect(screen.queryByRole("alert")).toBeNull();
    calls = [];
    await refresh();
    expect(screen.queryByRole("alertdialog")).toBeNull();
});

it("should defer to existing dialogs, protect private details and hide immediately in the owning chat", async () => {
    mockInvokeHandler("list_held_tool_calls", () => [call(4)]);
    const { rerender } = render(view(30, true, true));
    await refresh();
    expect(screen.queryByRole("alertdialog")).toBeNull();
    rerender(view(30, false, true));
    expect(await screen.findByRole("alertdialog")).not.toHaveTextContent("record-4");
    expect(screen.queryByText("允许一次")).toBeNull();
    fireEvent.click(screen.getByText("临时显示详情并处理"));
    expect(screen.getByRole("alertdialog")).toHaveTextContent("record-4");
    rerender(view(20));
    expect(screen.queryByRole("alertdialog")).toBeNull();
});

it("should ignore a late startup snapshot after a decision from another window", async () => {
    let finish!: (calls: unknown[]) => void;
    const first = new Promise<unknown[]>(resolve => { finish = resolve; });
    const list = vi.fn().mockReturnValueOnce(first).mockReturnValue([]);
    mockInvokeHandler("list_held_tool_calls", list);
    render(view());
    await act(async () => {});
    expect(list).toHaveBeenCalledOnce();
    await refresh();
    await act(async () => finish([call(8)]));
    expect(screen.queryByRole("alertdialog")).toBeNull();
});
