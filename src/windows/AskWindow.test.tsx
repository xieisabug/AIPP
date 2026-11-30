import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { expect, it, vi } from "vitest";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import AskWindow from "./AskWindow";

vi.mock("@tauri-apps/api/webviewWindow", () => ({
    getCurrentWebviewWindow: () => ({ onFocusChanged: async () => () => {} }),
}));
vi.mock("@/hooks/useTheme", () => ({ useTheme: vi.fn() }));
vi.mock("@/hooks/useAppShortcuts", () => ({ useAppShortcuts: vi.fn() }));
vi.mock("@/services/PluginRuntime", () => ({ pluginRuntime: { loadPlugins: vi.fn() } }));
vi.mock("@/hooks/useFileManagement", () => ({ default: () => ({ fileInfoList: [] }) }));
vi.mock("@/components/conversation/InputArea", () => ({
    default: ({ handleSend, permissionConversationIds }: { handleSend: (text: string) => void; permissionConversationIds: number }) =>
        <button onClick={() => handleSend("测试")}>发送到 {permissionConversationIds}</button>,
}));
vi.mock("@/components/UnifiedMarkdown", () => ({ default: () => null }));

it("binds the Ask window to the new conversation before the agent returns and ignores a late result after hiding", async () => {
    mockInvokeHandler("get_selected_text_api", () => "");
    mockInvokeHandler("get_llm_providers", () => []);
    mockInvokeHandler("get_assistant", () => ({ assistant: { assistant_type: 4 }, model: [] }));
    let complete!: (value: { conversation_id: number }) => void;
    const result = new Promise<{ conversation_id: number }>(resolve => { complete = resolve; });
    let request: { assistant_id: number; client_request_id: string } | undefined;
    mockInvokeHandler("ask_ai", args => {
        request = args?.request as typeof request;
        return result;
    });
    render(<AskWindow />);
    fireEvent.click(screen.getByRole("button", { name: "发送到 0" }));
    await waitFor(() => expect(request?.assistant_id).toBe(1));
    expect(request?.client_request_id).toBeTruthy();
    await act(() => emit("composer_conversation_created", { client_request_id: "another", conversation_id: 19 }));
    expect(screen.getByRole("button", { name: "发送到 0" })).toBeVisible();
    await act(() => emit("composer_conversation_created", { client_request_id: request!.client_request_id, conversation_id: 20 }));
    expect(screen.getByRole("button", { name: "发送到 20" })).toBeVisible();
    await act(() => emit("ask-window-hidden"));
    await act(async () => { complete({ conversation_id: 20 }); });
    expect(screen.getByRole("button", { name: "发送到 0" })).toBeVisible();
});
