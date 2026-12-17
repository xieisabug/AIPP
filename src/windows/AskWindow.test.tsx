import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { beforeEach, expect, it, vi } from "vitest";
import { invoke, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import AskWindow from "./AskWindow";

const hide = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/webviewWindow", () => ({
    getCurrentWebviewWindow: () => ({ label: "ask", hide, onFocusChanged: async () => () => {} }),
}));
vi.mock("@/hooks/useTheme", () => ({ useTheme: vi.fn() }));
vi.mock("@/services/PluginRuntime", () => ({ pluginRuntime: { loadPlugins: async () => [], renderSendButtonSlot: () => undefined } }));
vi.mock("@/components/conversation/ConversationContent", () => ({ default: () => null }));

beforeEach(() => {
    vi.mocked(invoke).mockClear();
    hide.mockClear();
    for (const command of ["list_acp_elicitation_requests", "list_recoverable_butler_questions", "list_native_choices",
        "vault_list_input_requests", "vault_list_use_requests", "set_approval_surface", "get_bang_list", "get_skills_for_slash_completion", "get_artifacts_for_completion",
        "get_conversation_loaded_mcp_tools", "get_todos", "list_conversation_artifacts", "list_queued_conversation_messages",
        "list_pending_operation_permissions", "list_presented_agent_permissions", "get_mcp_tool_calls_by_conversation"]) {
        mockInvokeHandler(command, () => []);
    }
    mockInvokeHandler("get_platform", () => "windows");
    mockInvokeHandler("get_selected_text_api", () => "");
    mockInvokeHandler("get_assistants", () => [{ id: 2, name: "默认助手", assistant_type: 0 }, { id: 1, name: "快捷助手", assistant_type: 0 }]);
    mockInvokeHandler("get_default_new_chat_assistant", () => 2);
    mockInvokeHandler("get_assistant", () => ({ assistant: { id: 1, assistant_type: 0 }, model: [] }));
    mockInvokeHandler("get_acp_session_state", () => null);
    mockInvokeHandler("get_shine_state", () => ({ primary_target: { target_type: "none" } }));
    mockInvokeHandler("get_conversation_with_messages", () => ({
        conversation: { id: 20, assistant_id: 1, assistant_name: "快捷助手" }, messages: [],
    }));
    mockInvokeHandler("get_conversation_runtime_state", () => ({
        conversation_id: 20, epoch: 1, revision: 1, is_running: true, phase: "assistant_streaming",
    }));
    mockInvokeHandler("add_attachment", () => ({ attachment_id: 37, attachment_type: 2, path: "附件.txt" }));
});

function send(text: string) {
    const input = screen.getByRole("textbox");
    fireEvent.change(input, { target: { value: text } });
    fireEvent.keyDown(input, { key: "Enter" });
}

it("should bind to the created conversation early, queue follow-ups and ignore late results after closing", async () => {
    let complete!: (value: { conversation_id: number }) => void;
    const result = new Promise<{ conversation_id: number }>(resolve => { complete = resolve; });
    let request: { assistant_id: number; client_request_id: string } | undefined;
    mockInvokeHandler("ask_ai", args => {
        request = args?.request as typeof request;
        return result;
    });
    const queue = vi.fn(() => new Promise(() => {}));
    mockInvokeHandler("enqueue_conversation_message", queue);
    render(<AskWindow />);
    send("问题");
    await waitFor(() => expect(request?.assistant_id).toBe(1));
    expect(request?.client_request_id).toBeTruthy();
    expect(screen.getByRole("textbox")).toHaveValue("");
    await act(() => emit("composer_conversation_created", { client_request_id: "another", conversation_id: 19 }));
    expect(invoke).not.toHaveBeenCalledWith("get_conversation_with_messages", { conversationId: 19 });
    await act(() => emit("composer_conversation_created", { client_request_id: request!.client_request_id, conversation_id: 20 }));
    expect(await screen.findByText("快捷助手")).toBeVisible();
    await screen.findByRole("button", { name: "停止" });
    send("补充");
    await waitFor(() => expect(queue).toHaveBeenCalledWith(expect.objectContaining({
        request: expect.objectContaining({ prompt: "补充", conversation_id: "20" }), queueKind: "normal",
    })));
    expect(invoke).not.toHaveBeenCalledWith("cancel_ai", expect.anything());
    await act(() => emit("ask-window-hidden"));
    await act(async () => { complete({ conversation_id: 20 }); });
    expect(screen.queryByText("快捷助手")).toBeNull();
});

async function paste() {
    fireEvent.paste(screen.getByRole("textbox"), {
        clipboardData: { files: [new File(["data"], "附件.txt", { type: "text/plain" })] },
    });
    await screen.findByLabelText("移除 附件.txt");
    await waitFor(() => expect(screen.getByRole("button", { name: "发送" })).toBeEnabled());
}

it.each(["enter", "click"])("should send only the attached file via %s", async method => {
    const ask = vi.fn(() => new Promise(() => {}));
    mockInvokeHandler("ask_ai", ask);
    render(<AskWindow />);
    await paste();
    if (method === "enter") send("");
    else fireEvent.click(screen.getByRole("button", { name: "发送" }));
    await waitFor(() => expect(ask).toHaveBeenCalledWith(expect.objectContaining({
        request: expect.objectContaining({ prompt: "", attachment_list: [37] }),
    })));
    expect(screen.queryByLabelText("移除 附件.txt")).toBeNull();
});

it("should isolate a new question from the previous draft, including attachments", async () => {
    const ask = vi.fn(() => new Promise(() => {}));
    mockInvokeHandler("ask_ai", ask);
    render(<AskWindow />);
    await paste();
    fireEvent.click(screen.getByTitle("新建对话"));
    expect(screen.queryByLabelText("移除 附件.txt")).toBeNull();
    send("下一问");
    await waitFor(() => expect(ask).toHaveBeenCalledWith(expect.objectContaining({
        request: expect.objectContaining({ prompt: "下一问", attachment_list: undefined }),
    })));
});

it("should keep the quick assistant when the default chat assistant changes", async () => {
    const ask = vi.fn(() => new Promise(() => {}));
    mockInvokeHandler("ask_ai", ask);
    render(<AskWindow />);
    await act(() => emit("default-new-chat-assistant-changed", 2));
    send("检查当前助手");
    await waitFor(() => expect(ask).toHaveBeenCalledWith(expect.objectContaining({
        request: expect.objectContaining({ assistant_id: 1 }),
    })));
});

it("should keep a failed attachment separate from a newer Ask draft", async () => {
    let reject!: (error: Error) => void;
    mockInvokeHandler("ask_ai", () => new Promise((_resolve, fail) => { reject = fail; }));
    render(<AskWindow />);
    await paste();
    send("失败的提问");
    await waitFor(() => expect(reject).toBeDefined());
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "新草稿" } });
    await act(async () => reject(new Error("发送失败")));
    expect(screen.getByRole("textbox")).toHaveValue("新草稿");
    expect(screen.queryByLabelText("移除 附件.txt")).toBeNull();
    fireEvent.click(await screen.findByText("发送失败 · 切换草稿"));
    expect(screen.getByRole("textbox")).toHaveValue("失败的提问");
    expect(screen.getByLabelText("移除 附件.txt")).toBeVisible();
    fireEvent.click(screen.getByText("切换草稿"));
    expect(screen.getByRole("textbox")).toHaveValue("新草稿");
    expect(screen.queryByLabelText("移除 附件.txt")).toBeNull();
});
