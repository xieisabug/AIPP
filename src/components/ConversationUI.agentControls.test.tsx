import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { emit, listen } from "@tauri-apps/api/event";
import { toast } from "sonner";
import { beforeEach, expect, it, vi } from "vitest";
import { invoke, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import ConversationUI from "./ConversationUI";
import { ButlerQuoteButton, ButlerQuoteContext, useButlerQuoteDraft } from "./butler/ButlerQuote";
import { ConversationDraftContext, createConversationDraftStore } from "@/hooks/useConversationDraft";

vi.mock("@tauri-apps/api/core", async () => ({ ...(await import("@/__tests__/mocks/tauri")), isTauri: () => false }));
vi.mock("@/contexts/AntiLeakageContext", () => ({ useAntiLeakage: () => ({ resetReveal: vi.fn() }) }));
vi.mock("./conversation/ConversationContent", () => ({ default: () => null }));

const props = { conversationId: "20", pluginList: [], windowLabel: "butler_experiment",
    hideSidebar: true, hideHeader: true, onChangeConversationId: vi.fn() };

beforeEach(() => {
    vi.mocked(invoke).mockClear();
    for (const command of ["get_all_feature_config", "get_conversation_loaded_mcp_tools", "get_mcp_tool_calls_by_conversation",
        "get_todos", "list_butler_interactions", "list_butler_peer_posts", "list_conversation_artifacts",
        "get_artifacts_for_completion", "get_bang_list", "get_skills_for_slash_completion",
        "list_queued_conversation_messages", "list_native_choices"]) mockInvokeHandler(command, () => []);
    mockInvokeHandler("get_assistants", () => [{ id: 2, name: "Codex", assistant_type: 4 }, { id: 3, name: "普通", assistant_type: 0 }]);
    mockInvokeHandler("get_default_new_chat_assistant", () => 2);
    mockInvokeHandler("get_assistant", args => ({ assistant: { id: args?.assistantId, assistant_type: args?.assistantId === 3 ? 0 : 4 }, model: [] }));
    mockInvokeHandler("get_platform", () => "windows");
    mockInvokeHandler("get_selected_text_api", () => "");
    mockInvokeHandler("get_acp_session_state", () => null);
    mockInvokeHandler("ensure_acp_session_connected", () => null);
    mockInvokeHandler("get_agent_runtime_info", () => ({ agent_kind: "codex_app_server", working_directory: "." }));
    mockInvokeHandler("get_codex_agent_defaults", () => ({ approval_policy: "untrusted", sandbox: "read-only" }));
    mockInvokeHandler("get_conversation_runtime_state", () => ({ is_running: false }));
    mockInvokeHandler("chat_review_state", () => ({ mode: "auto_model", persistent: false, butler: false }));
    mockInvokeHandler("get_shine_state", () => ({ primary_target: { target_type: "none" } }));
    mockInvokeHandler("get_conversation_with_messages", args => ({
        conversation: { id: args?.conversationId, assistant_id: args?.conversationId === 30 ? 3 : 2, name: "会话" }, messages: [],
    }));
    mockInvokeHandler("ask_ai", () => ({ conversation_id: 20 }));
});

it.each(["chat_ui", "butler_experiment"])("%s 恢复会话和重新连接时保持静默，仍提醒无法恢复的会话", async windowLabel => {
    const success = vi.spyOn(toast, "success");
    const info = vi.spyOn(toast, "info");
    try {
        render(<ConversationUI {...props} windowLabel={windowLabel} />);
        await screen.findByRole("button", { name: /权限模式/ });
        const snapshot = (state: Record<string, unknown>) => act(() => emit("conversation_event_20", {
            type: "acp_session_state_snapshot",
            data: { state: { conversation_id: 20, session_id: "original", config_options: [], ...state } },
        }));
        for (const agent_kind of ["codex_app_server", "claude_sdk"]) {
            for (const run of [1, 2]) {
                await snapshot({
                    agent_kind,
                    restored_session_method: "resume",
                    connection_event_id: `${windowLabel}:${agent_kind}:${run}`,
                });
            }
        }
        await snapshot({ agent_kind: "acp", restored_session_method: "resume" });
        await snapshot({ agent_kind: "acp", restored_session_method: "load" });
        expect(success).not.toHaveBeenCalled();
        expect(info).not.toHaveBeenCalled();

        await snapshot({ agent_kind: "acp", load_session_supported: false, session_resume_supported: false });
        expect(info).toHaveBeenCalledWith("该 Agent 不支持恢复原会话");
    } finally {
        success.mockRestore();
        info.mockRestore();
    }
});

it("Agent 工作目录只显示在工作区，未读取目录时上下文为空", async () => {
    const path = "E:/workspace/app";
    mockInvokeHandler("get_agent_runtime_info", () => ({ agent_kind: "codex_app_server", working_directory: path }));
    mockInvokeHandler("get_conversation_workspaces_info", () => ({
        is_agent: true, multi_workspace: false,
        workspaces: [{ slot_key: "app", path, repo_name: "app", is_primary: true, exists: true, is_repo: false }],
    }));
    mockInvokeHandler("get_agent_git_status", () => ({ is_repo: false }));
    render(<ConversationUI {...props} hideSidebar={false} />);
    await screen.findByRole("button", { name: /权限模式/ });
    const expand = screen.queryByRole("button", { name: "展开会话详情" });
    if (expand) fireEvent.click(expand);
    expect(await screen.findByRole("button", { name: "app" })).toHaveAttribute("title", path);
    fireEvent.click(screen.getByRole("button", { name: "上下文" }));
    expect(await screen.findByText("暂无上下文")).toBeVisible();
});

function privateChatFixture() {
    const drafts = createConversationDraftStore();
    function Chat({ id }: { id: string }) {
        const quote = useButlerQuoteDraft(drafts.butlerComposer(id));
        return <ConversationDraftContext.Provider value={drafts}><ButlerQuoteContext.Provider value={quote}>
            <ButlerQuoteButton target={{ kind: "message", id: 53, label: "原始发言", excerpt: "请核对" }} />
            <ConversationUI {...props} conversationId={id} />
        </ButlerQuoteContext.Provider></ConversationDraftContext.Provider>;
    }
    return Chat;
}

it.each(["chat_ui", "butler_experiment"])("%s 在保存回执后仅向当前输入区发送无正文的通知", async windowLabel => {
    let accept!: () => void;
    mockInvokeHandler("ask_ai", () => new Promise(resolve => {
        accept = () => resolve({ conversation_id: 20, user_message_id: 631 });
    }));
    const { container } = render(<ConversationUI {...props} windowLabel={windowLabel} />);
    const sent = vi.fn();
    container.addEventListener("aipp:input-sent", sent);
    const input = await screen.findByRole("textbox");
    await screen.findByRole("button", { name: /权限模式/ });
    fireEvent.change(input, { target: { value: "这段文字不进入事件" } });
    fireEvent.click(container.querySelector('[data-aipp-slot="chat-input-send-button"]')!);
    await waitFor(() => expect(accept).toBeDefined());
    expect(sent).not.toHaveBeenCalled();
    await act(async () => accept());
    expect(sent).toHaveBeenCalledTimes(1);
    expect(sent.mock.calls[0][0].target).toBe(input.closest('[data-theme-slot="input-area"]'));
    expect(sent.mock.calls[0][0].detail).toBeUndefined();
});

it("管家私聊发送失败时保留独立的新草稿，附件和引用只跟随原消息", async () => {
    const Chat = privateChatFixture();
    const view = render(<Chat id="20" />);
    const sent = vi.fn();
    view.container.addEventListener("aipp:input-sent", sent);
    mockInvokeHandler("add_attachment", () => ({ attachment_id: 74, attachment_type: 1, path: "封面.png" }));
    let reject!: (error: Error) => void;
    mockInvokeHandler("ask_ai", () => new Promise((_resolve, fail) => { reject = fail; }));
    const input = await screen.findByRole("textbox");
    fireEvent.change(input, { target: { value: "请看附件" } });
    fireEvent.paste(input, { clipboardData: { files: [new File(["image"], "封面.png", { type: "image/png" })] } });
    await screen.findByLabelText("预览 封面.png");
    fireEvent.click(screen.getByLabelText("引用回复"));
    await screen.findByRole("button", { name: "权限模式：只读免审 · 只读" });
    fireEvent.click(view.container.querySelector('[data-aipp-slot="chat-input-send-button"]')!);
    await waitFor(() => expect(reject).toBeDefined());
    fireEvent.change(input, { target: { value: "新问题" } });
    await act(async () => reject(new Error("未发送")));
    expect(sent).not.toHaveBeenCalled();
    expect(input).toHaveValue("新问题");
    expect(screen.queryByLabelText("取消引用")).toBeNull();
    expect(screen.queryByLabelText("移除 封面.png")).toBeNull();
    fireEvent.click(screen.getByText("发送失败 · 切换草稿"));
    expect(input).toHaveValue("请看附件");
    expect(screen.getByLabelText("取消引用")).toBeVisible();
    expect(screen.getByLabelText("移除 封面.png")).toBeVisible();
});

it("私聊切换后恢复原会话附件和引用，迟到的发送失败也只回到原会话", async () => {
    const Chat = privateChatFixture();
    const view = render(<Chat id="20" />);
    mockInvokeHandler("add_attachment", () => ({ attachment_id: 74, attachment_type: 1, path: "封面.png" }));
    let reject!: (error: Error) => void;
    mockInvokeHandler("ask_ai", () => new Promise((_resolve, fail) => { reject = fail; }));
    const input = await screen.findByRole("textbox");
    fireEvent.change(input, { target: { value: "请看附件" } });
    fireEvent.paste(input, { clipboardData: { files: [new File(["image"], "封面.png", { type: "image/png" })] } });
    await screen.findByLabelText("预览 封面.png");
    fireEvent.click(screen.getByLabelText("引用回复"));
    view.rerender(<Chat id="30" />);
    expect(screen.queryByLabelText("取消引用")).toBeNull();
    expect(screen.queryByLabelText("移除 封面.png")).toBeNull();
    view.rerender(<Chat id="20" />);
    expect(await screen.findByLabelText("取消引用")).toBeVisible();
    expect(screen.getByLabelText("移除 封面.png")).toBeVisible();
    await screen.findByRole("button", { name: "权限模式：只读免审 · 只读" });
    fireEvent.click(view.container.querySelector('[data-aipp-slot="chat-input-send-button"]')!);
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("ask_ai", expect.objectContaining({
        request: expect.objectContaining({ conversation_id: "20", attachment_list: [74], quote: { kind: "message", id: 53 } }),
    })));
    view.rerender(<Chat id="30" />);
    await act(async () => reject(new Error("未发送")));
    expect(screen.queryByLabelText("取消引用")).toBeNull();
    expect(screen.queryByLabelText("移除 封面.png")).toBeNull();
    view.rerender(<Chat id="20" />);
    expect(await screen.findByLabelText("移除 封面.png")).toBeVisible();
    expect(screen.getByLabelText("取消引用")).toBeVisible();
    fireEvent.click(screen.getByLabelText("移除 封面.png"));
    fireEvent.click(screen.getByLabelText("取消引用"));
    view.rerender(<Chat id="30" />);
    view.rerender(<Chat id="20" />);
    expect(screen.queryByLabelText("取消引用")).toBeNull();
    expect(screen.queryByLabelText("移除 封面.png")).toBeNull();
});

it("从总管家切到普通助手后，迟到的助手配置不能覆盖普通审核菜单", async () => {
    let finish!: (defaults: { approval_policy: string; sandbox: string }) => void;
    mockInvokeHandler("get_assistants", () => [{ id: 3, name: "普通", assistant_type: 0 }]);
    mockInvokeHandler("get_codex_agent_defaults", () => new Promise(resolve => { finish = resolve; }));
    const view = render(<ConversationUI {...props} />);
    await waitFor(() => expect(finish).toBeDefined());
    view.rerender(<ConversationUI {...props} conversationId="30" />);
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("get_conversation_with_messages", { conversationId: 30 }));
    await act(async () => finish({ approval_policy: "never", sandbox: "read-only" }));
    expect(await screen.findByRole("button", { name: "权限模式：模型自动审核" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: /不问询|Plan 模式/ })).toBeNull();
});

it.each(["20", ""])("首次发送前采用助手默认值，发送用户实际选择的字段，入口 %s", async id => {
    const user = userEvent.setup();
    const { container } = render(<ConversationUI {...props} conversationId={id} />);
    const pill = await screen.findByRole("button", { name: "权限模式：只读免审 · 只读" });
    await user.click(pill);
    await user.click(screen.getByRole("menuitemradio", { name: /按需询问/ }));
    await user.click(screen.getByRole("button", { name: "Plan 模式" }));
    fireEvent.click(container.querySelector('[data-aipp-slot="chat-input-send-button"]')!);
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("ask_ai", expect.objectContaining({
        request: expect.objectContaining({ assistant_id: 2, conversation_id: id }),
        overrideModelConfig: { approval_policy: "on-request", collaboration_mode: "plan" },
    })));
});

it("直接打开 Claude Code 私聊时读取助手的权限模式，首次发送即可进入规划", async () => {
    mockInvokeHandler("get_agent_runtime_info", () => ({
        agent_kind: "claude_sdk", claude_permission_mode: "acceptEdits", working_directory: ".",
    }));
    const view = render(<ConversationUI {...props} />);
    expect(await screen.findByRole("button", { name: "权限模式：自动接受编辑" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "Plan 模式" }));
    fireEvent.click(view.container.querySelector('[data-aipp-slot="chat-input-send-button"]')!);
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("ask_ai", expect.objectContaining({
        request: expect.objectContaining({ assistant_id: 2, conversation_id: "20" }),
        overrideModelConfig: { permission_mode: "plan" },
    })));
});

it("切换后会话仍在读取时，发送操作保留草稿，不能创建其他对话", async () => {
    const view = render(<ConversationUI {...props} />);
    await screen.findByRole("button", { name: /权限模式/ });
    mockInvokeHandler("get_conversation_with_messages", () => new Promise(() => {}));
    view.rerender(<ConversationUI {...props} conversationId="21" />);
    const composer = screen.getByRole("textbox");
    fireEvent.change(composer, { target: { value: "给第二段会话" } });
    fireEvent.click(view.container.querySelector('[data-aipp-slot="chat-input-send-button"]')!);
    await act(async () => {});
    expect(invoke.mock.calls.some(([command]) => command === "ask_ai")).toBe(false);
    expect(composer).toHaveValue("给第二段会话");
});

it("同一助手的另一个会话独立显示默认值，连接后显示会话值，普通助手显示自己的审核菜单", async () => {
    const user = userEvent.setup();
    const view = render(<ConversationUI {...props} />);
    const plan = await screen.findByRole("button", { name: "Plan 模式" });
    const composer = screen.getByRole("textbox");
    fireEvent.change(composer, { target: { value: "第一段会话的草稿" } });
    await user.click(plan);
    await user.click(await screen.findByRole("button", { name: /权限模式/ }));
    await user.click(screen.getByRole("menuitemradio", { name: /工作区可写/ }));
    view.rerender(<ConversationUI {...props} conversationId="21" />);
    expect(await screen.findByRole("button", { name: "权限模式：只读免审 · 只读" })).toBeVisible();
    expect(screen.getByRole("button", { name: "Plan 模式" })).toHaveAttribute("aria-pressed", "false");
    expect(screen.getByRole("textbox")).toBe(composer);
    expect(composer).toHaveValue("");
    await act(() => emit("conversation_event_21", { type: "acp_session_state_snapshot", data: { state: {
        conversation_id: 21, session_id: "connected", agent_kind: "codex_app_server", config_options: [{
            id: "approval_policy", name: "审批策略", category: "approval", current_value: "never",
            options: [{ value: "never", name: "不问询" }],
        }],
    } } }));
    expect(await screen.findByRole("button", { name: "权限模式：不问询" })).toBeVisible();
    expect(screen.queryByRole("button", { name: "Plan 模式" })).toBeNull();
    view.rerender(<ConversationUI {...props} conversationId="30" />);
    expect(await screen.findByRole("button", { name: "权限模式：模型自动审核" })).toBeVisible();
    expect(screen.queryByRole("button", { name: /不问询|Plan 模式/ })).toBeNull();
});

it("会话连接返回前收到更新的快照，迟到的连接结果不能覆盖在线权限", async () => {
    let finish!: () => void;
    mockInvokeHandler("ensure_acp_session_connected", () => new Promise(resolve => {
        finish = () => resolve({ conversation_id: 20, session_id: "older", agent_kind: "codex_app_server", config_options: [] });
    }));
    render(<ConversationUI {...props} />);
    await screen.findByRole("button", { name: "权限模式：只读免审 · 只读" });
    await act(() => emit("conversation_event_20", { type: "acp_session_state_snapshot", data: { state: {
        conversation_id: 20, session_id: "hot", agent_kind: "codex_app_server", config_options: [{
            id: "sandbox", name: "沙箱模式", category: "sandbox", current_value: "workspace-write",
            options: [{ value: "workspace-write", name: "工作区可写" }],
        }],
    } } }));
    expect(await screen.findByRole("button", { name: "权限模式：工作区可写" })).toBeVisible();
    await act(async () => finish());
    expect(screen.getByRole("button", { name: "权限模式：工作区可写" })).toBeVisible();
});

it.each(["antigravity", "cursor", "opencode", "claude_sdk"])("%s 在回复中更新步骤时，规划侧栏和独立窗口同步显示进度", async (driver) => {
    mockInvokeHandler("get_agent_runtime_info", () => ({ agent_kind: driver, working_directory: "." }));
    mockInvokeHandler("get_conversation_workspaces_info", () => ({ workspaces: [] }));
    mockInvokeHandler("get_agent_git_status", () => null);
    render(<ConversationUI {...props} hideSidebar={false} />);
    await screen.findByRole("textbox");
    const update = (statuses: string[]) => act(() => emit("conversation_event_20", {
        type: "acp_session_state_snapshot", data: { state: {
            conversation_id: 20, session_id: "test-session", agent_kind: driver, is_busy: true,
            plan: statuses.map((status, i) => ({ content: ["Count", "Report"][i], status, priority: "medium" })),
        } },
    }));
    await update(["in_progress", "pending"]);
    expect(await screen.findByText("0/2")).toBeVisible();
    expect(screen.getByText("Count")).toBeVisible();
    await update(["completed", "in_progress"]);
    expect(await screen.findByText("1/2")).toBeVisible();
    expect(screen.getByText("Count")).toHaveClass("line-through");
    expect(screen.getByText("Report").parentElement).toHaveTextContent("正在执行");

    const synced = vi.fn();
    const off = await listen("sidebar-data-sync", ({ payload }) => synced(payload));
    try {
        await act(() => emit("sidebar-window-opened"));
        expect(synced).toHaveBeenLastCalledWith(expect.objectContaining({ todos: [
            expect.objectContaining({ content: "Count", status: "completed" }),
            expect.objectContaining({ content: "Report", status: "in_progress" }),
        ] }));
        await update(["completed", "completed"]);
        expect(synced).toHaveBeenLastCalledWith(expect.objectContaining({ todos: [
            expect.objectContaining({ content: "Count", status: "completed" }),
            expect.objectContaining({ content: "Report", status: "completed" }),
        ] }));
        await act(() => emit("sidebar-window-closed"));
        expect(await screen.findByText("2/2")).toBeVisible();
        if (driver === "cursor" || driver === "opencode") {
            await update(["completed", "cancelled"]);
            expect(await screen.findByText("1/1")).toBeVisible();
            expect(screen.getByRole("img", { name: "已取消" })).toBeVisible();
        }
    } finally { off(); }
});

it("should change ordinary tool review while streaming without stopping or sending another message", async () => {
    const user = userEvent.setup();
    mockInvokeHandler("get_conversation_runtime_state", () => ({
        conversation_id: 30, epoch: 1, revision: 1, is_running: true, phase: "assistant_streaming",
    }));
    let mode = "auto_model";
    mockInvokeHandler("chat_review_state", () => ({ mode, persistent: false, butler: false }));
    mockInvokeHandler("set_chat_review_mode", args => { mode = String(args?.mode); });
    render(<ConversationUI {...props} windowLabel="chat_ui" conversationId="30" />);
    await screen.findByRole("button", { name: "停止" });
    await user.click(await screen.findByRole("button", { name: "权限模式：模型自动审核" }));
    expect(screen.getAllByRole("menuitemradio")).toHaveLength(3);
    await user.click(screen.getByRole("menuitemradio", { name: /一直允许/ }));
    await user.click(screen.getByText("为本会话开启"));
    expect(await screen.findByRole("button", {name: "权限模式：一直允许"})).toHaveAttribute("data-risk", "high");
    expect(screen.getByRole("button", { name: "停止" })).toBeVisible();
    expect(invoke).toHaveBeenCalledWith("set_chat_review_mode", {
        assistantId: 3, conversationId: 30, mode: "always", persistent: false,
    });
    expect(invoke).not.toHaveBeenCalledWith("ask_ai", expect.anything());
});

it("should queue the file without stopping a running ordinary chat when only an attachment is sent", async () => {
    mockInvokeHandler("get_conversation_runtime_state", () => ({
        conversation_id: 30, epoch: 1, revision: 1, is_running: true, phase: "assistant_streaming",
    }));
    mockInvokeHandler("add_attachment", () => ({ attachment_id: 37, attachment_type: 2, path: "附件.txt" }));
    let confirmQueue!: (receipt: unknown) => void;
    const queue = vi.fn((_args: unknown) => new Promise(resolve => { confirmQueue = resolve; }));
    mockInvokeHandler("enqueue_conversation_message", queue);
    const { container } = render(<ConversationUI {...props} windowLabel="chat_ui" conversationId="30" />);
    const sent = vi.fn();
    container.addEventListener("aipp:input-sent", sent);
    await screen.findByRole("button", { name: "停止" });
    const input = screen.getByRole("textbox");
    fireEvent.paste(input, {
        clipboardData: { files: [new File(["data"], "附件.txt", { type: "text/plain" })] },
    });
    await waitFor(() => expect(screen.getByRole("button", { name: "发送" })).toBeEnabled());
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(queue).toHaveBeenCalledWith(expect.objectContaining({
        request: expect.objectContaining({ conversation_id: "30", prompt: "", attachment_list: [37] }),
        queueKind: "normal",
    })));
    expect(sent).not.toHaveBeenCalled();
    const { request } = queue.mock.calls[0][0] as { request: { client_request_id: string } };
    const receipt = { id: 21, conversation_id: 30, request_json: JSON.stringify(request), prompt: "", attachment_list: [] };
    await act(() => emit("conversation_event_30", { type: "queued_message_add", data: receipt }));
    await waitFor(() => expect(sent).toHaveBeenCalledOnce());
    await act(async () => confirmQueue(receipt));
    expect(sent).toHaveBeenCalledOnce();
    expect(invoke).not.toHaveBeenCalledWith("cancel_ai", expect.anything());
});
