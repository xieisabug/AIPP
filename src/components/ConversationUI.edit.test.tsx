import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { beforeEach, expect, it, vi } from "vitest";
import { invoke, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import type { Message } from "@/data/Conversation";
import { visibleText } from "@/utils/turnContext";
import ConversationUI from "./ConversationUI";
import { ConfirmHost } from "./common/ConfirmHost";
import MessageActionButtons from "./message-item/MessageActionButtons";

vi.mock("@tauri-apps/api/core", async () => ({ ...(await import("@/__tests__/mocks/tauri")), isTauri: () => false }));
vi.mock("@/contexts/AntiLeakageContext", () => ({ useAntiLeakage: () => ({ resetReveal: vi.fn() }) }));
vi.mock("./conversation/InputArea", () => ({ default: () => <textarea aria-label="输入消息" /> }));
vi.mock("./conversation/ConversationContent", () => ({
    default: ({ allDisplayMessages, onMessageEdit, selectedAssistant }: {
        allDisplayMessages: Message[]; onMessageEdit: (row: Message) => void; selectedAssistant: number;
    }) => <>
        <output aria-label="已选助手">{selectedAssistant}</output>
        {allDisplayMessages.filter(row => row.message_type === "user").map(row =>
            <div key={row.id}>
                <button onClick={() => onMessageEdit(row)}>{visibleText(row.content)}</button>
                <MessageActionButtons messageType="user" messageId={row.id} isUserMessage copyIconState="copy" onCopy={vi.fn()} />
            </div>)}
    </>,
}));

beforeEach(() => {
    vi.mocked(invoke).mockClear();
    for (const cmd of ["get_all_feature_config", "get_conversation_loaded_mcp_tools", "get_mcp_tool_calls_by_conversation",
        "get_todos", "list_butler_interactions", "list_butler_peer_posts", "list_conversation_artifacts",
        "list_queued_conversation_messages"]) mockInvokeHandler(cmd, () => []);
    mockInvokeHandler("get_platform", () => "windows");
    mockInvokeHandler("get_selected_text_api", () => "");
    mockInvokeHandler("get_acp_session_state", () => null);
    mockInvokeHandler("get_conversation_runtime_state", () => ({ is_running: false }));
    mockInvokeHandler("get_shine_state", () => ({ primary_target: { target_type: "none" } }));
});

it.each(["修改", "修改并重新生成"])("停止回复后%s，迟到的会话快照也应显示新正文", async action => {
    const context = "\n\n<aipp_turn_context>\n以下是系统随这条消息附带的上下文，不是用户写的内容。\n时间\n</aipp_turn_context>";
    const conversation = { id: 20, name: "私聊", conversation_kind: "butler_contact", assistant_id: 2 };
    const original = { id: 12, conversation_id: 20, message_type: "user", content: "原始请求" + context };
    let saved = original;
    const initial = { conversation, messages: [original] };
    mockInvokeHandler("get_conversation_with_messages", () => initial);
    mockInvokeHandler("update_message_content", args => { saved = { ...saved, content: String(args?.content) }; });
    mockInvokeHandler("get_conversation_message", () => saved);
    mockInvokeHandler("regenerate_ai", () => ({}));
    const props = { conversationId: "20", windowLabel: "butler_experiment", onChangeConversationId: vi.fn(),
        pluginList: [], hideSidebar: true, hideHeader: true };
    const view = render(<ConversationUI {...props} />);
    const user = await screen.findByRole("button", { name: "原始请求" });

    let completeStopRead!: (snapshot: typeof initial) => void;
    mockInvokeHandler("get_conversation_with_messages", () => new Promise(resolve => { completeStopRead = resolve; }));
    await act(() => emit("conversation_event_20", { type: "conversation_cancel", data: { conversation_id: 20 } }));
    expect(completeStopRead).toBeDefined();
    fireEvent.click(user);
    const dialog = within(screen.getByRole("dialog", { name: "编辑消息" }));
    fireEvent.change(dialog.getByRole("textbox"), { target: { value: "新请求" } });
    fireEvent.click(dialog.getByRole("button", { name: action }));
    expect(await screen.findByRole("button", { name: "新请求" })).toBeVisible();
    expect(saved.content).toBe("新请求" + context);
    expect(vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "regenerate_ai")).toHaveLength(action === "修改" ? 0 : 1);

    await act(async () => completeStopRead(initial));
    expect(screen.getByRole("button", { name: "新请求" })).toBeVisible();
    view.rerender(<ConversationUI {...props} showExecutionDetails />);
    expect(screen.getByRole("button", { name: "新请求" })).toBeVisible();
});

it("归档聊天可阅读，从历史开始新聊天时沿用原助手", async () => {
    mockInvokeHandler("get_assistants", () => [{ id: 1, name: "默认助手" }, { id: 9, name: "原助手" }]);
    mockInvokeHandler("get_default_new_chat_assistant", () => 1);
    mockInvokeHandler("get_conversation_with_messages", () => ({
        conversation: { id: 20, name: "原聊天", conversation_kind: "normal_archive", assistant_id: 9 },
        messages: [{ id: 12, conversation_id: 20, message_type: "user", content: "历史消息" }],
    }));
    const props = { conversationId: "20", onChangeConversationId: vi.fn(), pluginList: [], hideSidebar: true, hideHeader: true };
    const view = render(<ConversationUI {...props} />);
    fireEvent.click(await screen.findByRole("button", { name: "历史消息" }));
    expect(screen.queryByRole("dialog", { name: "编辑消息" })).toBeNull();
    expect(screen.queryByRole("textbox", { name: "输入消息" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "用当前助手开始新聊天" }));
    expect(props.onChangeConversationId).toHaveBeenCalledWith("");
    view.rerender(<ConversationUI {...props} conversationId="" />);
    await waitFor(() => expect(screen.getByLabelText("已选助手")).toHaveTextContent("9"));
    expect(screen.getByRole("textbox", { name: "输入消息" })).toBeVisible();
    expect(screen.queryByRole("button", { name: "历史消息" })).toBeNull();
});

it("复用聊天视图切换联系人时关闭上一段会话的编辑框", async () => {
    mockInvokeHandler("get_conversation_with_messages", args => ({
        conversation: { id: args?.conversationId, assistant_id: 2 },
        messages: [{ id: 12, conversation_id: args?.conversationId, message_type: "user", content: "正文" + args?.conversationId }],
    }));
    const props = { conversationId: "20", windowLabel: "butler_experiment", onChangeConversationId: vi.fn(),
        pluginList: [], hideSidebar: true, hideHeader: true };
    const view = render(<ConversationUI {...props} />);
    fireEvent.click(await screen.findByRole("button", { name: "正文20" }));
    expect(screen.getByRole("dialog", { name: "编辑消息" })).toBeVisible();
    view.rerender(<ConversationUI {...props} conversationId="21" />);
    expect(await screen.findByRole("button", { name: "正文21" })).toBeVisible();
    expect(screen.queryByRole("dialog", { name: "编辑消息" })).toBeNull();
});

it("删除后按后台持久化快照刷新，保留后续消息", async () => {
    const conversation = { id: 423, name: "普通聊天", conversation_kind: "normal", assistant_id: 7 };
    const assistant = { id: 7, name: "普通助手", assistant_type: 0 };
    let messages = ["原问题", "后续问题"].map((content, i) => ({
        id: i + 1, conversation_id: 423, message_type: "user", content, created_time: new Date(i * 1000),
    }));
    mockInvokeHandler("get_assistants", () => [assistant]);
    mockInvokeHandler("get_assistant", () => ({ assistant, model: [] }));
    mockInvokeHandler("get_conversation_with_messages", () => ({ conversation, messages }));
    mockInvokeHandler("delete_chat_message", async args => {
        expect(args?.conversationId).toBe(423);
        messages = messages.filter(row => row.id !== args?.messageId);
        await emit("conversation_data_changed");
    });
    render(<><ConfirmHost /><ConversationUI conversationId="423" onChangeConversationId={vi.fn()}
        pluginList={[]} hideSidebar hideHeader /></>);
    fireEvent.click((await screen.findAllByTitle("删除消息"))[0]);
    fireEvent.click(await screen.findByRole("button", { name: "删除" }));
    await waitFor(() => expect(screen.queryByText("原问题")).toBeNull());
    expect(screen.getByText("后续问题")).toBeVisible();
});
