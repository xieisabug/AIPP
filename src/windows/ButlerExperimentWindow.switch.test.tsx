import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import userEvent from "@testing-library/user-event";
import { emit } from "@tauri-apps/api/event";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { noteToolReview } from "@/hooks/toolReviewStore";
import ButlerExperimentWindow from "./ButlerExperimentWindow";
import {
    clearConversationSnapshotCache,
    getConversationSnapshotEpoch,
    getCachedConversationSnapshot,
    prefetchConversation,
    setCachedConversationSnapshot,
} from "@/services/conversationSnapshotCache";
import type { ConversationWithMessages } from "@/data/Conversation";

const inTauri = vi.hoisted(() => vi.fn(() => false));
vi.mock("@tauri-apps/api/core", async () => ({ ...(await import("@/__tests__/mocks/tauri")), isTauri: inTauri }));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
    getCurrentWebviewWindow: () => ({ label: "butler_experiment", listen: async () => () => {} }),
}));
vi.mock("@/services/PluginRuntime", () => ({ pluginRuntime: { loadPlugins: async () => [] } }));
vi.mock("@/components/ConversationUI", () => ({
    default: ({ conversationId, renderHeader }: Pick<import("react").ComponentProps<typeof import("@/components/ConversationUI").default>, "conversationId" | "renderHeader">) =>
        <>{renderHeader?.({ showWindowControls: false })}<output aria-label="聊天视图">{conversationId}</output></>,
}));
vi.mock("@/components/butler/ButlerGroupChat", () => ({
    default: ({ groupId }: { groupId: number }) => <output aria-label="群聊视图">{groupId}</output>,
}));

afterEach(() => {
    vi.unstubAllEnvs();
    vi.unstubAllGlobals();
});

it.each([
    ["butler_reply_received", 20],
    ["scheduled_task_delivered", { conversationId: 20, runId: 1 }],
] as const)("should invalidate only the delivered conversation when %s arrives", async (event, payload) => {
    clearConversationSnapshotCache();
    const load = vi.fn(() => Promise.resolve({ messages: [] }));
    mockInvokeHandler("get_conversation_with_messages", load);
    render(<ButlerExperimentWindow />);
    await screen.findByText("10", { selector: "output" });

    const snapshot = { messages: [] } as unknown as ConversationWithMessages;
    setCachedConversationSnapshot(20, snapshot);
    setCachedConversationSnapshot(21, snapshot);
    setCachedConversationSnapshot(22, {
        messages: [{ metadata_json: "x".repeat(4_000_001) }],
    } as ConversationWithMessages);
    const epoch = getConversationSnapshotEpoch(20);
    await act(() => emit(event, payload));

    expect(getConversationSnapshotEpoch(20)).toBe(epoch + 1);
    expect(getCachedConversationSnapshot(20)).toBeUndefined();
    expect(getCachedConversationSnapshot(21)).toBe(snapshot);
    prefetchConversation(22);
    expect(load).not.toHaveBeenCalled();
    clearConversationSnapshotCache();
});

it("同步后跟随新的当前私聊，历史未读只在前台展示原文后逐条确认", async () => {
    const focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
    let current = 302;
    const pending = [
        { conversationId: 15, messageId: 101, title: "旧私聊" },
        { conversationId: 16, messageId: 102, title: "旧私聊2" },
    ];
    const mark = vi.fn(() => { pending.shift(); });
    mockInvokeHandler("mark_butler_replies_read", mark);
    mockInvokeHandler("list_butler_contact_previews", () => [{
        assistantId: 2, conversationId: current, unread: false, replyId: 100, preview: "当前",
        recovered: pending.length ? { ...pending[0], count: pending.length } : undefined,
    }]);
    mockInvokeHandler("get_message_preview", () => ({
        conversation_id: pending[0].conversationId, message_id: pending[0].messageId,
        content: "新闻" + pending[0].messageId, archived: true,
    }));
    try {
        render(<ButlerExperimentWindow />);
        fireEvent.click(await screen.findByRole("button", { name: /^测试联系人/ }));
        await screen.findByText("302", { selector: "output" });
        current = 20;
        await act(() => emit("conversation_data_changed"));
        await screen.findByText("20", { selector: "output" });
        expect(mark).not.toHaveBeenCalled();
        focus.mockReturnValue(false);
        fireEvent.blur(window);
        fireEvent.click(await screen.findByRole("button", { name: /其他会话.*2 条未读/ }));
        await screen.findByText("新闻101");
        await act(async () => { await new Promise(resolve => setTimeout(resolve, 300)); });
        expect(mark).not.toHaveBeenCalled();
        focus.mockReturnValue(true);
        fireEvent.focus(window);
        await waitFor(() => expect(mark).toHaveBeenCalledExactlyOnceWith({
            conversationId: 15, through: 101, group: false, visibleSeqs: [101],
        }));
        expect(screen.getByText("新闻101")).toBeInTheDocument();
        fireEvent.click(await screen.findByRole("button", { name: "下一条未读" }));
        await screen.findByText("新闻102");
        await waitFor(() => expect(mark).toHaveBeenLastCalledWith({
            conversationId: 16, through: 102, group: false, visibleSeqs: [102],
        }));
        fireEvent.click(screen.getByRole("button", { name: "查看原会话" }));
        await screen.findByText("16", { selector: "output" });
        fireEvent.click(screen.getByRole("button", { name: /返回测试联系人/ }));
        await screen.findByText("20", { selector: "output" });
        expect(screen.queryByText(/其他会话.*未读/)).toBeNull();
        expect(mark).toHaveBeenCalledTimes(2);
    } finally {
        focus.mockRestore();
    }
});

it("读取历史回复失败保留未读，重试时提前关闭不发回执", async () => {
    const mark = vi.fn();
    mockInvokeHandler("mark_butler_replies_read", mark);
    mockInvokeHandler("list_butler_contact_previews", () => [{
        assistantId: 2, conversationId: 20, preview: null,
        recovered: { conversationId: 5, messageId: 9, title: "旧私聊", count: 1 },
    }]);
    mockInvokeHandler("get_message_preview", () => { throw new Error("读取失败"); });
    render(<ButlerExperimentWindow />);
    fireEvent.click(await screen.findByRole("button", { name: /^测试联系人/ }));
    fireEvent.click(await screen.findByRole("button", { name: /其他会话.*未读/ }));
    expect(await screen.findByRole("alert")).toHaveTextContent("读取失败");
    let complete!: (result: unknown) => void;
    mockInvokeHandler("get_message_preview", () => new Promise(resolve => { complete = resolve; }));
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    fireEvent.click(screen.getByRole("button", { name: "关闭" }));
    await act(async () => complete({ conversation_id: 5, message_id: 9, archived: true, content: "迟到的正文" }));
    expect(mark).not.toHaveBeenCalled();
    expect(screen.getByText(/其他会话.*未读/)).toBeInTheDocument();
});

beforeEach(() => {
    inTauri.mockReturnValue(false);
    const storage = new Map<string, string>();
    vi.stubGlobal("localStorage", { getItem: (key: string) => storage.get(key) ?? null,
        setItem: (key: string, value: string) => storage.set(key, value), removeItem: (key: string) => storage.delete(key) });
    for (const command of ["list_butler_groups", "list_butler_contact_previews", "list_butler_contact_activity",
        "list_scheduled_tasks", "list_butler_contact_task_questions", "get_all_feature_config", "get_enabled_plugins",
        "list_presented_agent_permissions", "list_pending_operation_permissions", "list_acp_elicitation_requests",
        "list_pending_approval_conversations", "list_held_tool_calls", "vault_list_input_requests", "vault_list_use_requests",
        "get_mcp_tool_calls_by_conversation", "list_recoverable_butler_questions"]) {
        mockInvokeHandler(command, () => []);
    }
    mockInvokeHandler("get_assistants", () => [{ id: 2, name: "测试联系人", assistant_type: 4 }]);
    mockInvokeHandler("load_butler_main_conversation", () => ({ conversation: { id: 10 }, tasks: [] }));
    mockInvokeHandler("open_butler_contact", () => 20);
    mockInvokeHandler("take_notification_destination", () => null);
    mockInvokeHandler("get_platform", () => "windows");
    mockInvokeHandler("get_butler_proactive_config", () => ({ enabled: false }));
});

it("should show live assistance without the local test window in production", async () => {
    vi.stubEnv("DEV", false);
    vi.stubEnv("PROD", true);
    inTauri.mockReturnValue(true);
    mockInvokeHandler("cua_snapshot", () => ({ phase: "idle", seq: 0 }));
    mockInvokeHandler("cua_list_sources", () => ({
        sources: [
            { id: "screen", name: "主显示器", screen: true },
            { id: "local-test", name: "本地测试窗口" },
        ],
        visionModel: null,
    }));
    render(<ButlerExperimentWindow />);
    fireEvent.click(await screen.findByRole("button", { name: "实时协助" }));
    expect(await screen.findByRole("button", { name: /主显示器/ })).toBeDisabled();
    expect(screen.getByText("配置语音与视觉模型")).toBeVisible();
    expect(screen.queryByRole("button", { name: /本地测试窗口/ })).toBeNull();
});

it("should place the live assistance icon last in the sidebar footer only for current private chats", async () => {
    async function checkCuaEntry() {
        const entry = await screen.findByRole("button", {name: "实时协助"});
        expect(entry).toBeVisible();
        expect(entry).toHaveTextContent(/^$/);
        expect(entry.querySelector("svg")).toBeTruthy();
        const titleBar = document.querySelector('[data-aipp-slot="butler-rail-titlebar"]');
        expect(titleBar).not.toContainElement(entry);
        expect(titleBar?.firstElementChild).toHaveAccessibleName("搜索管家消息");
        const footer = document.querySelector('[data-aipp-slot="butler-rail-footer"]');
        expect(footer?.lastElementChild).toBe(entry);
        expect(entry.previousElementSibling).toHaveAccessibleName("定时任务");
    }
    inTauri.mockReturnValue(true);
    mockInvokeHandler("cua_snapshot", () => ({phase:"idle",seq:0}));
    mockInvokeHandler("list_butler_groups", () => [{id:7,name:"测试小组",members:[],typing:[],last_message:null}]);
    render(<ButlerExperimentWindow />);
    await screen.findByText("10", {selector:"output"});
    await checkCuaEntry();
    fireEvent.click(await screen.findByRole("button", {name:/^测试联系人/}));
    await screen.findByText("20", {selector:"output"});
    await checkCuaEntry();
    fireEvent.click(screen.getByRole("button",{name:"群聊"}));
    fireEvent.click(await screen.findByRole("button",{name:/^测试小组/}));
    await screen.findByLabelText("群聊视图");
    expect(screen.queryByTitle("实时协助")).toBeNull();
});

it("点击总管家设置时直接请求打开全局设置的总管家页", async () => {
    const user = userEvent.setup();
    const openSettings = vi.fn();
    mockInvokeHandler("open_config_window", openSettings);
    render(<ButlerExperimentWindow />);

    await screen.findByText("10", { selector: "output" });
    await user.click(screen.getByRole("button", { name: "总管家设置" }));

    expect(openSettings).toHaveBeenCalledExactlyOnceWith({ navigation: { menu: "butler-config" } });
    expect(screen.queryByRole("dialog")).toBeNull();
});

it("从设置窗口打开整理阶段后直接查看只读执行记录", async () => {
    inTauri.mockReturnValue(true);
    mockInvokeHandler("cua_snapshot", () => ({phase: "idle", seq: 0}));
    mockInvokeHandler("take_notification_destination", () => ({ kind: "proactive_run", id: 77, title: "管家主动整理" }));
    render(<ButlerExperimentWindow />);
    await screen.findByText("77", { selector: "output" });
    expect(screen.getByText("只读")).toBeInTheDocument();
    expect(screen.queryByTitle("实时协助")).toBeNull();
    expect(screen.getByTitle("返回简洁聊天")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "返回当前会话" }));
    await screen.findByText("10", { selector: "output" });
    expect(await screen.findByTitle("实时协助")).toBeVisible();
});

it("主动整理配置在设置窗口保存后更新工作台入口", async () => {
    let enabled = true;
    mockInvokeHandler("get_butler_proactive_config", () => ({ enabled }));
    render(<ButlerExperimentWindow />);

    await screen.findByRole("button", { name: "主动整理" });
    enabled = false;
    await act(() => emit("butler_proactive_config_changed"));
    await waitFor(() => expect(screen.queryByRole("button", { name: "主动整理" })).toBeNull());
});

it("在联系人列表中切换和返回时保留同一个聊天视图", async () => {
    render(<ButlerExperimentWindow />);
    const main = await screen.findByText("10", { selector: "output" });
    fireEvent.click(await screen.findByRole("button", { name: /测试联系人/ }));
    expect(await screen.findByText("20", { selector: "output" })).toBe(main);
    fireEvent.click(screen.getByRole("button", { name: "总管家" }));
    expect(await screen.findByText("10", { selector: "output" })).toBe(main);
});

it("should present a background ordinary assistant's tool approval without leaving the current private chat", async () => {
    const people = [{ id: 2, name: "开发助手", assistant_type: 0 }, { id: 3, name: "写作助手", assistant_type: 0 }];
    mockInvokeHandler("get_assistants", () => people);
    mockInvokeHandler("list_butler_contact_previews", () => people.map(({ id }) =>
        ({ assistantId: id, conversationId: id * 10, unread: false, preview: "" })));
    const execute = vi.fn();
    mockInvokeHandler("execute_mcp_tool_call", execute);
    mockInvokeHandler("shell_grant_preview", () => null);
    mockInvokeHandler("get_tool_review", () => ({ verdict: "risky", reason: "请确认工作目录" }));
    const call = { id: 720, conversation_id: 20, status: "pending", server_name: "aipp-operation",
        tool_name: "execute_bash", parameters: JSON.stringify({ command: "git status" }) };
    let held = false;
    noteToolReview(call.id, { phase: "reviewing", callId: call.id });
    const list = vi.fn((args?: Record<string, unknown>) =>
        held && (args?.conversationIds as number[]).includes(20) ? [call] : []);
    mockInvokeHandler("list_held_tool_calls", list);
    render(<ButlerExperimentWindow />);
    fireEvent.click(await screen.findByRole("button", { name: /开发助手/ }));
    await screen.findByText("20", { selector: "output" });
    fireEvent.click(screen.getByRole("button", { name: /写作助手/ }));
    await screen.findByText("30", { selector: "output" });
    await waitFor(() => expect(list).toHaveBeenLastCalledWith({ conversationIds: [10, 20] }));
    expect(screen.queryByRole("alertdialog")).toBeNull();

    held = true;
    await act(() => emit("approval_attention_changed", { conversation_id: 20 }));
    const dialog = await screen.findByRole("alertdialog");
    expect(dialog).toHaveTextContent("开发助手");
    expect(dialog).toHaveTextContent("git status");
    expect(await screen.findByText(/请确认工作目录/)).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "允许一次" }));
    expect(execute).toHaveBeenCalledExactlyOnceWith({ callId: 720, pendingOnly: true, triggerContinuation: true });
    held = false;
    await act(() => emit("approval_attention_changed", { conversation_id: 20 }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(screen.getByLabelText("聊天视图")).toHaveTextContent("30");
});

it("从群聊切到联系人时保留群聊直到目标私聊就绪", async () => {
    const group = { id: 7, name: "测试小组", members: [], typing: [], last_message: null };
    mockInvokeHandler("list_butler_groups", () => [group]);
    let openContact!: (id: number) => void;
    mockInvokeHandler("open_butler_contact", () => new Promise<number>(resolve => { openContact = resolve; }));
    render(<ButlerExperimentWindow />);
    fireEvent.click(await screen.findByRole("button", { name: "群聊" }));
    fireEvent.click(await screen.findByRole("button", { name: /^测试小组/ }));
    const groupView = await screen.findByLabelText("群聊视图");
    fireEvent.click(screen.getByRole("button", { name: "助手" }));
    fireEvent.click(await screen.findByRole("button", { name: /^测试联系人/ }));
    expect(groupView).toBeInTheDocument();
    expect(screen.queryByLabelText("聊天视图")).toBeNull();
    await act(async () => openContact(20));
    expect(await screen.findByLabelText("聊天视图")).toHaveTextContent("20");
});

it("从顶部编辑智能体的默认模型与审批人，保存后重新打开能读到两项设置", async () => {
    const user = userEvent.setup();
    let detail = {
        assistant: { id: 2, name: "测试联系人", description: "", assistant_type: 4 },
        model: [{ id: 5, assistant_id: 2, provider_id: 39, model_code: "small", alias: "保留别名" }],
        model_configs: [{ id: 8, assistant_id: 2, assistant_model_id: 5, name: "existing", value: "keep", value_type: "string" }],
        prompts: [], prompt_params: [], mcp_configs: [], mcp_tool_configs: [],
    };
    mockInvokeHandler("get_assistant", () => detail);
    mockInvokeHandler("get_filtered_providers", () => [{ id: 39, name: "Codex", api_type: "codex_app_server" }]);
    mockInvokeHandler("get_llm_provider_config", () => [{ name: "codex_approvals_reviewer", value: "user" }]);
    mockInvokeHandler("get_agent_model_options", () => ["small", "large"].map(code => ({
        code: code + "%%39", name: code, provider_id: 39, efforts: [],
    })));
    const save = vi.fn(args => { detail = args.assistantDetail; });
    mockInvokeHandler("save_assistant", save);
    mockInvokeHandler("save_feature_config", () => {});
    render(<ButlerExperimentWindow />);
    await user.click(await screen.findByRole("button", { name: /^测试联系人/ }));
    await screen.findByText("20", { selector: "output" });
    const edit = screen.getByRole("button", { name: "编辑助手" });
    await user.click(edit);
    const select = async (label: string, option: string) => {
        const field = await screen.findByRole("combobox", { name: label });
        await waitFor(() => expect(field).toBeEnabled());
        await user.click(field);
        await user.click(screen.getByRole("option", { name: option }));
    };
    await select("默认模型", "large");
    await select("审批人", "自动审核");
    await user.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(save).toHaveBeenCalledTimes(1);
    expect(detail.model[0]).toMatchObject({ model_code: "large", alias: "保留别名", provider_id: 39 });
    expect(detail.model_configs).toEqual([expect.objectContaining({ name: "existing", value: "keep" }),
        expect.objectContaining({ name: "codex_approvals_reviewer", value: "auto_review", assistant_model_id: 5 })]);
    await user.click(edit);
    expect(await screen.findByRole("combobox", { name: "默认模型" })).toHaveTextContent("large");
    expect(screen.getByRole("combobox", { name: "审批人" })).toHaveTextContent("自动审核");
    await select("审批人", "人工审批");
    await user.click(screen.getByRole("button", { name: "取消" }));
    expect(save).toHaveBeenCalledTimes(1);
});

it("已知联系人直接同步切换且不重复调用 open_butler_contact 和摘要查询", async () => {
    const openContact = vi.fn(() => 999);
    const previews = vi.fn(() => [
        { assistantId: 2, conversationId: 302, messageId: 50, replyId: 50, unread: false, preview: "最近消息" },
    ]);
    mockInvokeHandler("list_butler_contact_previews", previews);
    mockInvokeHandler("open_butler_contact", openContact);
    render(<ButlerExperimentWindow />);
    await screen.findByText("10", { selector: "output" });
    await waitFor(() => expect(previews).toHaveBeenCalledTimes(1));

    const button = await screen.findByRole("button", { name: /测试联系人/ });
    const t0 = performance.now();
    fireEvent.click(button);
    const dt = performance.now() - t0;

    expect(screen.getByText("302", { selector: "output" })).toBeInTheDocument();
    expect(openContact).not.toHaveBeenCalled();
    expect(previews).toHaveBeenCalledTimes(1);
    console.log(`[PERF-TEST] Butler known-contact click switch time: ${dt.toFixed(2)}ms`);
});

it("后台 30s 定时任务轮询内容未变时不重复刷新且隐藏时跳过轮询", async () => {
    const tasks = [{ id: 1, butlerMode: true, needsAttention: false }];
    const listTasks = vi.fn(() => tasks.map(item => ({ ...item })));
    mockInvokeHandler("list_scheduled_tasks", listTasks);
    const hiddenSpy = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
    render(<ButlerExperimentWindow />);
    await screen.findByText("10", { selector: "output" });
    await waitFor(() => expect(listTasks).toHaveBeenCalled());
    const baselineCalls = listTasks.mock.calls.length;

    vi.useFakeTimers();
    try {
        // 隐藏态 60 秒内跳过 30s 定时任务轮询
        hiddenSpy.mockReturnValue(true);
        await act(async () => { await vi.advanceTimersByTimeAsync(60_000); });
        expect(listTasks).toHaveBeenCalledTimes(baselineCalls);

        // 恢复可见后触发一次刷新
        hiddenSpy.mockReturnValue(false);
        await act(async () => {
            document.dispatchEvent(new Event("visibilitychange"));
            await Promise.resolve();
        });
        expect(listTasks).toHaveBeenCalledTimes(baselineCalls + 1);
    } finally {
        vi.useRealTimers();
        hiddenSpy.mockRestore();
    }
});
