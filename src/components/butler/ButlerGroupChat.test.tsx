import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ButlerGroupDetail } from "@/data/ButlerGroup";
import { AntiLeakageProvider } from "@/contexts/AntiLeakageContext";
import { clearAllMockHandlers, invoke, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import ButlerGroupChat from "./ButlerGroupChat";
import { ButlerApprovalProvider, ButlerToolApprovalDialog } from "./ButlerToolApprovalDialog";
import ButlerContactList from "./ButlerContactList";
import { ConversationDraftContext, createConversationDraftStore } from "@/hooks/useConversationDraft";
import { emit } from "@tauri-apps/api/event";
import type { LoadedPlugin } from "@/services/PluginRuntime";
import { ConfirmHost } from "@/components/common/ConfirmHost";

// 群聊用的是通用输入框 InputArea：光标坐标依赖真实排版，测试环境里固定掉。
vi.mock("@/utils/caretCoordinates", () => ({ getCaretCoordinates: () => ({ cursorLeft: 0, cursorTop: 0 }) }));
// 群聊记录走与私聊相同的消息列表。显示设置打开“合并助手消息”，用来确认群里不同成员的发言不会被并成一个气泡。
const displayConfig = vi.hoisted(() => ({ theme: "default" }));
vi.mock("@/hooks/useDisplayConfig", () => ({
    useDisplayConfig: () => ({
        config: displayConfig, isLoading: false, error: null, isUserMessageMarkdownEnabled: false,
        isMergeAssistantMessages: true, isShowThinking: false, isPreviewCodeShowToolbar: false, refreshConfig: () => {},
    }),
}));
// 列表的跳转高亮用 ShineBorder 呈现，换成可查询的标记。
vi.mock("@/components/magicui/shine-border", () => ({ ShineBorder: () => <span data-testid="shine" /> }));

class ResizeObserverMock {
    observe() {}
    unobserve() {}
    disconnect() {}
}

const api = vi.hoisted(() => ({
    markRepliesRead: vi.fn().mockResolvedValue(undefined), getButlerGroup: vi.fn(), listOlderButlerGroupMessages: vi.fn(), listButlerGroupMessagesAround: vi.fn(), postButlerGroupMessage: vi.fn(),
    stopButlerGroupReplies: vi.fn(), addButlerGroupMembers: vi.fn(), removeButlerGroupMember: vi.fn(),
    renameButlerGroup: vi.fn(), deleteButlerGroup: vi.fn(), resetButlerGroupContext: vi.fn(), onButlerGroupChanged: vi.fn(),
    onGroupReactionsChanged: vi.fn().mockResolvedValue(() => {}),
    getGroupFeishu: vi.fn().mockResolvedValue({ bound: false, unavailable: null }), syncGroupToFeishu: vi.fn(), unbindGroupFeishu: vi.fn(),
}));
vi.mock("@/services/butlerGroupService", () => api);
vi.mock("@/services/butlerMemoryService", () => ({
    listButlerMemories: vi.fn().mockResolvedValue([]), updateButlerMemory: vi.fn(), deleteButlerMemory: vi.fn(),
    getButlerMemorySource: vi.fn(), onButlerMemoryChanged: vi.fn().mockResolvedValue(() => {}),
}));
const askUser = vi.hoisted(() => vi.fn((_: { conversationId: number }) => ({ isDialogOpen: false } as Record<string, unknown>)));
vi.mock("@/hooks/useInlineInteraction", async importOriginal => ({ ...await importOriginal<typeof import("@/hooks/useInlineInteraction")>(), useAskUserQuestion: (options: { conversationId: number }) => {
    const result = askUser(options);
    return { ...result, liveRequests: result.isDialogOpen && result.viewMode === "questionnaire" ? [result.pendingRequest] : [] };
} }));
vi.mock("@/components/InlineInteractionCards", async importOriginal => ({
    ...await importOriginal<typeof import("@/components/InlineInteractionCards")>(),
    AskUserQuestionCard: ({ request }: { request: { questions: { question: string }[] } }) => <section data-reminder-card="">{request.questions[0].question}</section>,
}));
const elicitation = vi.hoisted(() => vi.fn((_: { conversationId: number }) => ({ questionRequest: null, decisionError: null })));
vi.mock("@/hooks/useAcpElicitation", () => ({ useAcpElicitation: elicitation }));
vi.mock("@/components/UnifiedMarkdown", () => ({ default: ({ children }: { children: string }) => <div>{children}</div> }));

const members = [
    { id: 1, assistant_id: 11, name: "总管家", conversation_id: 101, is_chief: true },
    { id: 2, assistant_id: 12, name: "写作助手", conversation_id: 102, is_chief: false },
];

function detail(patch: Partial<ButlerGroupDetail> = {}): ButlerGroupDetail {
    return {
        id: 7, name: "周报小组", members, has_more: false, turns: [], routing: false,
        interaction_turns: [{ conversation_id: 102, input_id: 8999, trigger_seq: 2, reply_seq: 3 }],
        messages: [
            { group_id: 7, seq: 1, sender_member: null, sender_assistant: null, sender_name: "系统", kind: "notice", body: "你邀请 总管家、写作助手 加入了群聊", reply_to: null, created_at: "2026-11-09 08:00:00", source_conversation_id: null, source_message_id: null },
            { group_id: 7, seq: 2, sender_member: null, sender_assistant: null, sender_name: "我", kind: "message", body: "帮我写周报", reply_to: null, created_at: "2026-11-09 08:01:00", source_conversation_id: null, source_message_id: null },
            { group_id: 7, seq: 3, sender_member: 2, sender_assistant: 12, sender_name: "写作助手", kind: "message", body: "初稿如下", reply_to: null, created_at: "2026-11-09 08:02:00", source_conversation_id: 102, source_message_id: 9001 },
        ],
        ...patch,
    };
}

function chatView(open = true, withRail = false) {
    return <AntiLeakageProvider enabled={false}>
        <ButlerApprovalProvider conversationIds={[101, 102, 201]}>
            {withRail && <ButlerContactList chief="总管家" contacts={[]} ready previews={[]} plugins={[]} error=""
                onRefresh={vi.fn()} onSelect={vi.fn()} onSearch={vi.fn()} onOpenSettings={vi.fn()} onAssistantAction={vi.fn()}
                onSelectGroup={vi.fn()} onCreateGroup={vi.fn()} onDeleteGroup={vi.fn()}
                groups={[{ id: 7, name: "周报小组", members, typing: [1, 2], last_message: null, updated_at: "" }]}
                activity={{ visuals: new Map(), approvals: new Set(), error: "", acknowledge: undefined }} />}
            {open && <ButlerGroupChat groupId={7} approvalMembers={members} chiefName="总管家" assistants={[{ id: 12, name: "写作助手", assistant_type: 0 }]} onDeleted={() => {}} />}
            {withRail && <ButlerToolApprovalDialog visibleIds={open ? [101, 102] : [201]}
                assistantName={() => "写作助手 · 周报小组"} blocked={false} />}
        </ButlerApprovalProvider>
        <ConfirmHost />
    </AntiLeakageProvider>;
}

function renderChat() {
    return render(chatView());
}

/** 会话详情与私聊共用 ChatSidebar，有规划或 Artifact 时才自动展开。 */
async function detailsSidebar() {
    return within(await waitFor(() => {
        const content = document.querySelector('[data-aipp-slot="chat-inline-sidebar-content"]') as HTMLElement | null;
        expect(content).toBeTruthy();
        return content!;
    }));
}

/** 应用内确认框（confirmDialog）：点确认框里的按钮并等它关闭。 */
async function answerConfirm(button: string) {
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: button }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
}

function memoryStorage() {
    const items = new Map<string, string>();
    return {
        getItem: (key: string) => items.get(key) ?? null,
        setItem: (key: string, value: string) => void items.set(key, value),
        removeItem: (key: string) => void items.delete(key),
        clear: () => items.clear(),
    };
}

// 先卸载组件再恢复全局对象，避免卸载前的异步刷新写入未替换的 localStorage。
afterEach(() => {
    cleanup();
    vi.useRealTimers();
    vi.unstubAllGlobals();
});

beforeEach(() => {
    displayConfig.theme = "default";
    vi.clearAllMocks();
    clearAllMockHandlers();
    // 通用输入框加载的 ! / # / 斜杠 / 全部助手 补全源；群聊的 @ 只用本群成员，不能出现全部助手里的人。
    mockInvokeHandler("get_mcp_tool_calls_by_conversation", () => []);
    mockInvokeHandler("list_butler_interactions", () => []);
    mockInvokeHandler("get_todos", () => []);
    mockInvokeHandler("get_acp_session_state", () => null);
    mockInvokeHandler("get_bang_list", () => []);
    mockInvokeHandler("list_pending_approval_conversations", () => []);
    mockInvokeHandler("list_held_tool_calls", () => []);
    mockInvokeHandler("get_tool_review", () => null);
    mockInvokeHandler("tool_grant_context", () => null);
    mockInvokeHandler("shell_grant_preview", () => null);
    mockInvokeHandler("vault_list_use_requests", () => []);
    mockInvokeHandler("vault_list_input_requests", () => []);
    mockInvokeHandler("get_butler_progress_summary", () => null);
    mockInvokeHandler("get_assistants", () => [{ id: 99, name: "写作外包" }]);
    mockInvokeHandler("get_artifacts_for_completion", () => []);
    mockInvokeHandler("get_skills_for_slash_completion", () => []);
    askUser.mockImplementation(() => ({ isDialogOpen: false }));
    vi.stubGlobal("localStorage", memoryStorage());
    vi.stubGlobal("ResizeObserver", ResizeObserverMock);
    const posted: ButlerGroupDetail["messages"] = [];
    api.getButlerGroup.mockImplementation(async () => {
        const current = detail();
        return { ...current, messages: [...current.messages, ...posted] };
    });
    api.onButlerGroupChanged.mockResolvedValue(() => {});
    api.onGroupReactionsChanged.mockResolvedValue(() => {});
    api.postButlerGroupMessage.mockImplementation(async (_group: number, request_key: string, body: string, replyTo: number | null) => {
        const message = { request_key, group_id: 7, seq: 4 + posted.length, sender_member: null, sender_assistant: null, sender_name: "我",
            kind: "message" as const, body, reply_to: replyTo, created_at: "2026-11-09 08:03:00", source_conversation_id: null, source_message_id: null };
        posted.push(message);
        return message;
    });
    api.stopButlerGroupReplies.mockResolvedValue({ stopped: 1, errors: [] });
});

describe("ButlerGroupChat", () => {
    it("enables a group app, publishes a relay to selected members, and keeps a failed draft", async () => {
        let enabled = false;
        let attempts = 0;
        const create = vi.fn();
        mockInvokeHandler("list_group_apps", () => [{ id: 8, code: "sample-relay", enabled, records: [],
            app: { title: "群接龙", card: { createLabel: "发起接龙", topicLabel: "接龙问题", closeLabel: "结束接龙", choices: false } } }]);
        mockInvokeHandler("group_app_action", args => {
            expect(args?.groupId).toBe(7);
            expect(args?.pluginId).toBe(8);
            const action = args?.action as { type: string; enabled: boolean };
            if (action.type === "enable") enabled = action.enabled;
            if (action.type === "create") {
                create(action);
                if (++attempts === 1) throw new Error("发布失败");
            }
        });
        renderChat();
        fireEvent.click(await screen.findByTitle("群聊信息"));
        let dialog = within(screen.getByRole("dialog"));
        fireEvent.mouseDown(dialog.getByRole("tab", { name: "群应用" }), { button: 0 });
        fireEvent.click(await dialog.findByRole("switch", { name: "群接龙" }));
        await waitFor(() => expect(dialog.getByRole("switch")).toBeChecked());
        fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
        fireEvent.click(await screen.findByRole("button", { name: "发起接龙" }));
        dialog = within(screen.getByRole("dialog"));
        fireEvent.change(dialog.getByLabelText("接龙问题"), { target: { value: "本周的阻塞？" } });
        fireEvent.click(dialog.getByLabelText("写作助手"));
        fireEvent.click(dialog.getByRole("button", { name: "发布" }));
        expect(await dialog.findByRole("alert")).toHaveTextContent("发布失败");
        expect(dialog.getByLabelText("接龙问题")).toHaveValue("本周的阻塞？");
        fireEvent.click(dialog.getByRole("button", { name: "发布" }));
        await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
        expect(create.mock.calls[0][0]).toMatchObject({ topic: "本周的阻塞？", members: [1] });
        expect(create.mock.calls[1][0].key).toBe(create.mock.calls[0][0].key);
    });

    it("should update an old badge without fetching history or replacing either message", async () => {
        renderChat();
        const body = await screen.findByText("帮我写周报");
        const other = screen.getByText("初稿如下");
        const fetches = api.getButlerGroup.mock.calls.length;
        const update = api.onGroupReactionsChanged.mock.calls[0][0];
        const send = (group_id: number, version: number, count: number) => act(() =>
            update({group_id,seq:2,reactions:{version,items:[{emoji:"👍",count,mine:true}]}}));
        send(7, 2, 3);
        expect(await screen.findByLabelText("👍 3 人回应")).toHaveAttribute("aria-pressed","true");
        send(7, 1, 1);
        send(8, 3, 4);
        expect(screen.getByLabelText("👍 3 人回应")).toBeInTheDocument();
        expect(screen.getByText("帮我写周报")).toBe(body);
        expect(screen.getByText("初稿如下")).toBe(other);
        expect(api.getButlerGroup).toHaveBeenCalledTimes(fetches);
    });
    it.each([false, true])("should preserve the group reading position across sync (at bottom: %s)", async atBottom => {
        const base = detail();
        const edited = { ...base.messages[1], body: "同步后加长的旧消息" };
        const remote = { ...base.messages[1], seq: 4, body: "来自另一台设备" };
        api.getButlerGroup.mockResolvedValueOnce(base).mockResolvedValue(detail({
            messages: [base.messages[0], edited, base.messages[2], remote],
        }));
        renderChat();
        const anchor = (await screen.findByText("初稿如下")).closest<HTMLElement>("[data-message-item]")!;
        const viewport = screen.getByLabelText("群聊记录");
        // happy-dom 不做排版，模拟可见行上方的旧消息在同步编辑后增高 120px。
        const grew = () => viewport.textContent?.includes(edited.body);
        Object.defineProperties(viewport, {
            clientHeight: { value: 500 },
            scrollHeight: { get: () => grew() ? 1520 : 1400 },
        });
        vi.spyOn(viewport, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 600, 500));
        viewport.scrollTop = atBottom ? 900 : 400;
        vi.spyOn(anchor, "getBoundingClientRect").mockImplementation(() =>
            new DOMRect(0, 560 + (grew() ? 120 : 0) - viewport.scrollTop, 600, 60));
        if (!atBottom) fireEvent.wheel(viewport, { deltaY: -100 });
        const before = anchor.getBoundingClientRect().top;
        await act(() => emit("conversation_data_changed"));
        await screen.findByText(remote.body);
        if (atBottom) {
            expect(viewport.scrollTop + viewport.clientHeight).toBe(viewport.scrollHeight);
        } else {
            expect(anchor).toBeInTheDocument();
            expect(anchor.getBoundingClientRect().top).toBe(before);
        }
    });

    it("should animate a live group reply once and skip opened and synced history", async () => {
        const animation = await import("@/components/conversation/butlerBubbleAnimation");
        const play = vi.spyOn(animation, "playButlerBubbleAnimation");
        try {
            const base = detail();
            const synced = { ...base.messages[2], seq: 4, source_message_id: 9002, body: "历史补录" };
            const live = { ...synced, seq: 5, source_message_id: 9003, body: "成员刚刚回复" };
            api.getButlerGroup.mockResolvedValueOnce(base)
                .mockResolvedValueOnce(detail({ messages: [...base.messages, synced] }))
                .mockResolvedValue(detail({ messages: [...base.messages, synced, live] }));
            renderChat();
            await screen.findByText("初稿如下");
            await act(() => emit("conversation_data_changed"));
            await screen.findByText(synced.body);
            expect(play).not.toHaveBeenCalled();
            const notify = api.onButlerGroupChanged.mock.calls[0][0];
            act(() => notify(7));
            await screen.findByText(live.body);
            await waitFor(() => expect(play).toHaveBeenCalledTimes(1));
            expect(play.mock.calls[0][0].dataset.bubbleEntryId).toBe("9003");
            act(() => notify(7));
            await waitFor(() => expect(api.getButlerGroup).toHaveBeenCalledTimes(4));
            expect(play).toHaveBeenCalledTimes(1);
        } finally {
            play.mockRestore();
        }
    });

    it("should focus the input on opening and restore only that group's unsent text", async () => {
        const drafts = createConversationDraftStore();
        drafts.set("7", "私聊草稿");
        api.getButlerGroup.mockImplementation(async (id: number) => detail({ id }));
        const view = (id: number) => <ConversationDraftContext.Provider value={drafts}>
            <AntiLeakageProvider enabled={false}><ButlerGroupChat key={id} groupId={id}
                chiefName="总管家" assistants={[]} onDeleted={() => {}} /></AntiLeakageProvider>
        </ConversationDraftContext.Provider>;
        const mounted = render(view(7));
        let input = await screen.findByLabelText("群聊消息");
        expect(input).toHaveFocus();
        expect(input).toHaveValue("");
        fireEvent.change(input, { target: { value: "甲群草稿" } });
        mounted.rerender(view(8));
        input = await screen.findByLabelText("群聊消息");
        expect(input).toHaveFocus();
        expect(input).toHaveValue("");
        fireEvent.change(input, { target: { value: "乙群草稿" } });
        mounted.rerender(view(7));
        input = await screen.findByLabelText("群聊消息");
        expect(input).toHaveValue("甲群草稿");
        expect(input).toHaveFocus();
        expect(drafts.get("7")).toBe("私聊草稿");
        const header = screen.getByTitle("群聊信息");
        header.focus();
        await act(() => emit("conversation_data_changed"));
        await waitFor(() => expect(api.getButlerGroup).toHaveBeenCalledTimes(4));
        expect(header).toHaveFocus();
    });

    it("should defer a full sync during a reply and apply old edits and deletions once idle", async () => {
        const base = detail({ routing: true });
        api.getButlerGroup.mockResolvedValueOnce(base).mockResolvedValueOnce(detail())
            .mockResolvedValue(detail({ messages: [{ ...base.messages[2], body: "同步后的初稿" }] }));
        renderChat();
        await screen.findByText("初稿如下");
        await act(async () => {
            await emit("conversation_data_changed");
            await emit("conversation_data_changed");
            await new Promise(resolve => setTimeout(resolve, 150));
        });
        expect(api.getButlerGroup).toHaveBeenCalledTimes(1);
        act(() => api.onButlerGroupChanged.mock.calls[0][0](7));
        expect(await screen.findByText("同步后的初稿")).toBeInTheDocument();
        expect(screen.queryByText("帮我写周报")).toBeNull();
        expect(api.getButlerGroup).toHaveBeenCalledTimes(3);
    });

    it.each(["visual", "icon"] as const)("should apply the active send button %s to the group composer", async slot => {
        const plugin: LoadedPlugin = {
            pluginId: 1, code: "composer", name: "按钮", version: "1", pluginType: ["interfaceType"],
            contributions: { slots: [{ id: slot, location: `chat.input.send-button-${slot}` }] },
            instance: { onPluginLoad() {}, config: () => ({ name: "按钮", type: ["interfaceType"] }),
                renderSlot: (_, context) => context?.activeTheme === "leaf"
                    ? <span>{context.isResponding ? "折扇" : "叶子"}</span> : null },
        };
        displayConfig.theme = "leaf";
        const view = (plugins: LoadedPlugin[] | null) => <AntiLeakageProvider enabled={false}><ButlerGroupChat pluginList={plugins}
            groupId={7} chiefName="总管家" assistants={[]} onDeleted={() => {}} /></AntiLeakageProvider>;
        const mounted = render(view(null));
        await screen.findByLabelText("群聊消息");
        expect(screen.queryByRole("button", { name: "发送" })).toBeNull();
        mounted.rerender(view([plugin]));
        const send = await screen.findByRole("button", { name: "发送" });
        expect(within(send).getByText("叶子")).toBeInTheDocument();
        expect(send.hasAttribute("data-custom-visual")).toBe(slot === "visual");
        fireEvent.change(screen.getByLabelText("群聊消息"), { target: { value: "主题消息" } });
        fireEvent.click(send);
        await waitFor(() => expect(api.postButlerGroupMessage).toHaveBeenCalled());

        api.getButlerGroup.mockResolvedValue(detail({ routing: true }));
        act(() => api.onButlerGroupChanged.mock.calls[0][0](7));
        const stop = await screen.findByRole("button", { name: "停止" });
        expect(within(stop).getByText("折扇")).toBeInTheDocument();
        displayConfig.theme = "default";
        mounted.rerender(view([plugin]));
        expect(within(stop).queryByText("折扇")).toBeNull();
        expect(stop).not.toHaveAttribute("data-custom-visual");
    });

    it("should return focus to the draft when quoting from the message menu, even for the same message", async () => {
        const user = userEvent.setup();
        renderChat();
        const reply = await screen.findByText("初稿如下");
        const input = screen.getByLabelText("群聊消息");
        await user.type(input, "草稿");
        for (const word of ["甲", "乙"]) {
            fireEvent.contextMenu(reply, { clientX: 10, clientY: 10 });
            const quote = await screen.findByRole("menuitem", { name: "引用回复" });
            expect(input).not.toHaveFocus();
            await user.click(quote);
            expect(screen.queryByRole("menu")).toBeNull();
            expect(screen.getByLabelText("取消引用")).toBeInTheDocument();
            await waitFor(() => expect(input).toHaveFocus());
            await user.keyboard(word);
        }
        expect(input).toHaveValue("草稿甲乙");
        expect(api.postButlerGroupMessage).not.toHaveBeenCalled();
    });

    it("should run plugin actions beside quote with the member's source and group message identity", async () => {
        const clicked = vi.fn();
        const plugin: LoadedPlugin = {
            pluginId: 1, code: "sample", name: "测试", version: "1", pluginType: [],
            contributions: { actions: [{ id: "mark", location: "conversation.message-actions", title: "标记" }] },
            instance: { onPluginLoad() {}, config: () => ({ name: "测试", type: [] }),
                renderAction: (_, context) => <button onClick={() => clicked(context)}>标记</button> },
        };
        render(<AntiLeakageProvider enabled={false}><ButlerGroupChat pluginList={[plugin]}
            groupId={7} chiefName="总管家" assistants={[]} onDeleted={() => {}} /></AntiLeakageProvider>);
        fireEvent.contextMenu(await screen.findByText("初稿如下"), { clientX: 10, clientY: 10 });
        const menu = within(await screen.findByRole("menu"));
        expect(menu.getByRole("menuitem", { name: "引用回复" })).toBeInTheDocument();
        fireEvent.click(menu.getByText("标记"));
        expect(clicked).toHaveBeenCalledWith(expect.objectContaining({ conversationId: 102, messageId: 9001,
            messageContent: "初稿如下", groupId: 7, groupMessageSeq: 3 }));
    });

    it("should reset member contexts only after confirmation and keep group messages visible", async () => {
        api.resetButlerGroupContext.mockResolvedValue({ stopped: 0, errors: [] });
        renderChat();
        expect(await screen.findByText("初稿如下")).toBeInTheDocument();
        fireEvent.click(screen.getByTitle("群聊信息"));
        const dialog = screen.getByRole("dialog");
        expect(within(dialog).getByRole("tab", { name: "成员" })).toHaveAttribute("aria-selected", "true");
        fireEvent.mouseDown(within(dialog).getByRole("tab", { name: "设置" }), { button: 0 });
        expect(within(dialog).queryByText("群聊调度模型")).toBeNull();
        fireEvent.click(within(dialog).getByRole("button", { name: "解散" }));
        const dissolve = await screen.findByRole("alertdialog");
        expect(dissolve).toHaveTextContent("解散群聊「周报小组」？");
        expect(within(dissolve).getByRole("button", { name: "解散" })).toBeInTheDocument();
        await answerConfirm("取消");
        expect(api.deleteButlerGroup).not.toHaveBeenCalled();
        const resetContext = within(dialog).getByRole("button", { name: "重置" });
        fireEvent.click(resetContext);
        expect(await screen.findByRole("alertdialog")).toHaveTextContent("重置「周报小组」的成员上下文？");
        await answerConfirm("取消");
        expect(api.resetButlerGroupContext).not.toHaveBeenCalled();
        fireEvent.click(resetContext);
        await answerConfirm("重置");
        await waitFor(() => expect(api.resetButlerGroupContext).toHaveBeenCalled());
        await waitFor(() => expect(resetContext).toBeEnabled());
        expect(screen.getByText("初稿如下")).toBeInTheDocument();
        expect(api.resetButlerGroupContext).toHaveBeenCalledWith(7, [101, 102]);
        expect(api.deleteButlerGroup).not.toHaveBeenCalled();
        fireEvent.click(within(dialog).getByRole("button", { name: "关闭" }));
        expect(screen.getByLabelText("群聊消息")).toBeInTheDocument();
    });

    it("should cycle from an older mention to a live question and approval without acting on either", async () => {
        const base = detail();
        const mention = { ...base.messages[2], seq: 1, body: "@群主 请看这里", source_message_id: 111 };
        api.getButlerGroup.mockResolvedValue(detail({ messages: base.messages.slice(1), has_more: true }));
        api.listOlderButlerGroupMessages.mockResolvedValue([mention]);
        const submit = vi.fn();
        const approve = vi.fn();
        askUser.mockImplementation(({ conversationId }) => conversationId === 102
            ? { isDialogOpen: true, pendingRequest: { request_id: "q377", questions: [{ question: "确认哪一版？" }] },
                viewMode: "questionnaire", handleSubmit: submit } : { isDialogOpen: false });
        const view = (groupId: number) => <AntiLeakageProvider enabled={false}>
            <ButlerGroupChat key={groupId} groupId={groupId} chiefName="总管家" assistants={[]} onDeleted={() => {}}
                permissions={[{ key: "approve377", conversation: 101, content: <div data-reminder-card=""><button onClick={approve}>同意这次申请</button></div> }]} />
        </AntiLeakageProvider>;
        const mounted = render(view(7));
        const next = () => screen.getByRole("button", { name: /群主提醒/ });
        await screen.findByRole("button", { name: /群主提醒，3 条/ });
        fireEvent.click(next());
        const mentionBubble = screen.getByText("@群主 请看这里").closest("[data-bubble-entry-id]");
        expect(mentionBubble).toHaveAttribute("data-group-reminder-highlight");
        expect(next()).toHaveTextContent("2");
        fireEvent.click(next());
        expect(mentionBubble).not.toHaveAttribute("data-group-reminder-highlight");
        const question = screen.getByText("确认哪一版？");
        expect(within(question).getByTestId("shine")).toBeInTheDocument();
        fireEvent.click(next());
        const approval = screen.getByRole("button", { name: "同意这次申请" }).closest<HTMLElement>("[data-reminder-card]")!;
        expect(within(approval).getByTestId("shine")).toBeInTheDocument();
        expect(within(question).queryByTestId("shine")).toBeNull();
        fireEvent.click(next());
        expect(document.querySelector("[data-group-reminder-highlight]")).toHaveTextContent("确认哪一版");
        expect(next()).toHaveTextContent("2");
        expect(approve).not.toHaveBeenCalled();
        expect(submit).not.toHaveBeenCalled();
        expect(api.postButlerGroupMessage).not.toHaveBeenCalled();
        mounted.unmount();
        render(view(7));
        expect(await screen.findByRole("button", { name: /群主提醒，2 条/ })).toBeInTheDocument();
        expect(api.listOlderButlerGroupMessages).toHaveBeenCalledWith(7, 2, 200);
    });

    it("should show a reminder only for a tool call actually waiting for a human decision", async () => {
        const call = { id: 41, conversation_id: 102, message_id: 9000, server_name: "文件", tool_name: "read_file",
            parameters: "{}", status: "pending", created_time: "2026-11-09 08:01:20" };
        mockInvokeHandler("get_mcp_tool_calls_by_conversation", args => args?.conversationId === 102
            ? [call, { ...call, id: 42, tool_name: "write_file" }] : []);
        mockInvokeHandler("list_held_tool_calls", () => [call]);
        renderChat();
        const next = await screen.findByRole("button", { name: /群主提醒，1 条/ });
        fireEvent.click(next);
        expect(document.querySelector("[data-group-reminder-highlight]")).toHaveTextContent("read_file");
        expect(document.querySelector('[data-group-reminder="tool-42"]')).toBeNull();
        expect(next).toHaveTextContent("1");
        expect(invoke).not.toHaveBeenCalledWith("execute_mcp_tool_call", expect.anything());
    });

    it("should keep the decision available when loading the group fails and recovers", async () => {
        api.getButlerGroup.mockRejectedValueOnce(new Error("读取群详情失败")).mockResolvedValue(detail());
        const call = { id: 49, conversation_id: 102, status: "pending", server_name: "操作工具",
            tool_name: "execute_bash", parameters: "{}", created_time: "2026-11-09 08:04:00" };
        mockInvokeHandler("list_held_tool_calls", () => [call, { ...call, id: 50, conversation_id: 201 }]);
        renderChat();
        await screen.findByText(/读取群详情失败/);
        expect(await screen.findAllByText("允许一次")).toHaveLength(1);
        fireEvent.click(screen.getByText("重试"));
        await screen.findByTitle("群聊信息");
        expect(screen.getAllByText("允许一次")).toHaveLength(1);
        expect(document.querySelector('[data-group-reminder="tool-49"]')).toBeTruthy();
        expect(document.querySelector('[data-group-reminder="tool-50"]')).toBeNull();
    });

    it.each(["replied", "stopped"])("should keep group approvals visible when the latest known turn has %s", async previous => {
        const base = detail();
        api.getButlerGroup.mockResolvedValue(detail({
            turns: members.map(member => ({ member_id: member.id, state: "running", round: 1, rounds: 1 })),
            messages: [...base.messages, { ...base.messages[1], seq: 4, body: "继续你的工作", created_at: "2026-11-09 08:03:00" }],
            interaction_turns: previous === "replied" ? base.interaction_turns
                : [{ ...base.interaction_turns[0], reply_seq: null, ended_at: "2026-11-09 08:02:00" }],
        }));
        const call = { id: 71, conversation_id: 102, assistant_message_id: 9011, status: "pending",
            server_name: "操作工具", tool_name: "execute_bash", parameters: '{"command":"git status"}',
            created_time: "2026-11-09 08:04:00" };
        mockInvokeHandler("get_butler_progress_summary", args => args?.conversationId === 102
            ? { conversation_id: 102, epoch: 1, reports: [{ text: "我先核对工作目录。" }], helper: null } : null);
        let held = false;
        mockInvokeHandler("list_held_tool_calls", () => held ? [call] : []);
        mockInvokeHandler("list_pending_approval_conversations", () => held ? [102] : []);
        mockInvokeHandler("get_tool_review", () => ({ verdict: "risky", reason: "请核对命令" }));
        mockInvokeHandler("get_butler_contact_folders", () => ({ folders: [], stars: [] }));
        const reject = vi.fn();
        mockInvokeHandler("reject_mcp_tool_call", reject);
        localStorage.setItem("butler-contact-tab", "group");
        const view = render(chatView(true, true));
        const row = () => document.querySelector('[data-aipp-slot="butler-group-contact"]');
        const refresh = () => act(() => emit("approval_attention_changed", { conversation_id: 102 }));
        await screen.findByRole("status", { name: "写作助手 正在输入" });
        held = true;
        await refresh();
        await screen.findByText(/请核对命令/);
        expect(screen.getByTitle("群聊信息")).toHaveTextContent("写作助手 待审批");
        expect(screen.getAllByText("我先核对工作目录。")).toHaveLength(1);
        expect(row()).toHaveTextContent("写作助手 待审批");
        expect(row()).not.toHaveTextContent("正在输入");
        expect(screen.queryByRole("status", { name: "写作助手 正在输入" })).toBeNull();
        expect(screen.getByRole("status", { name: "总管家 正在输入" })).toBeInTheDocument();
        expect(screen.getByRole("button", { name: /群主提醒，1 条/ })).toBeInTheDocument();
        expect(screen.queryByRole("alertdialog")).toBeNull();
        view.rerender(chatView(false, true));
        expect(await screen.findByRole("alertdialog")).toHaveTextContent("git status");
        view.rerender(chatView(true, true));
        await screen.findByRole("group", { name: "待确认的工具调用 execute_bash" });
        expect(screen.queryByRole("alertdialog")).toBeNull();
        expect(document.querySelectorAll('[data-group-reminder="tool-71"]')).toHaveLength(1);
        fireEvent.click(screen.getByText("拒绝"));
        expect(reject).toHaveBeenCalledExactlyOnceWith({ callId: 71 });
        held = false;
        await refresh();
        expect(screen.queryByRole("button", { name: /群主提醒/ })).toBeNull();
        expect(screen.queryByText(/待审批/)).toBeNull();
        expect(screen.getByRole("status", { name: "写作助手 正在输入" })).toBeInTheDocument();
        expect(row()).toHaveTextContent("正在输入");
        expect(invoke).not.toHaveBeenCalledWith("execute_mcp_tool_call", expect.anything());
    });

    it("should show a plain chat stream without routing controls when opened", async () => {
        const focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
        renderChat();
        expect(await screen.findByText("初稿如下")).toBeInTheDocument();
        expect(screen.getByText("帮我写周报").closest("[data-aipp-slot='butler-group-user-message']")).not.toBeNull();
        expect(screen.getByText("初稿如下").closest("[data-aipp-slot='butler-group-member-message']")).not.toBeNull();
        expect(screen.getByText("你邀请 总管家、写作助手 加入了群聊")).toBeInTheDocument();
        // 没有选择接收人、顺序讨论之类的控件
        expect(screen.queryByText(/顺序征求意见|各自独立判断|仅引用资料/)).toBeNull();
        expect(screen.getByText("2 位成员")).toBeInTheDocument();
        expect(api.markRepliesRead).not.toHaveBeenCalled();
        const viewport = screen.getByLabelText("群聊记录");
        const bubble = screen.getByText("初稿如下").closest<HTMLElement>("[data-group-reply-seq]")!;
        vi.spyOn(viewport, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 500, 300));
        const rect = vi.spyOn(bubble, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 400, 400, 90));
        fireEvent.scroll(viewport);
        await act(async () => { await new Promise(requestAnimationFrame); });
        expect(api.markRepliesRead).not.toHaveBeenCalled();
        rect.mockReturnValue(new DOMRect(0, 20, 400, 90));
        fireEvent.scroll(viewport);
        await waitFor(() => expect(api.markRepliesRead).toHaveBeenCalledWith(7, 3, true, [3]));
        focus.mockRestore();
    });

    it("should send the typed text with a stable request key when pressing Enter", async () => {
        renderChat();
        const input = await screen.findByLabelText("群聊消息");
        fireEvent.change(input, { target: { value: "再精简一点" } });
        fireEvent.keyDown(input, { key: "Enter" });
        await waitFor(() => expect(api.postButlerGroupMessage).toHaveBeenCalledWith(7, expect.any(String), "再精简一点", null, []));
        expect(await screen.findByText("再精简一点")).toBeInTheDocument();
        await waitFor(() => expect((input as HTMLTextAreaElement).value).toBe(""));
    });

    it("should confirm a pending group bubble in place and keep a later draft", async () => {
        let accept!: () => void;
        const persist = api.postButlerGroupMessage.getMockImplementation()!;
        api.postButlerGroupMessage.mockImplementationOnce(async (...args) => {
            await new Promise<void>(resolve => { accept = resolve; });
            return { ...await persist(...args), request_key: args[1] };
        });
        renderChat();
        const input = await screen.findByLabelText("群聊消息");
        const sent = vi.fn();
        input.closest('[data-theme-slot="input-area"]')!.addEventListener("aipp:input-sent", sent);
        fireEvent.change(input, { target: { value: "确认这一条" } });
        fireEvent.keyDown(input, { key: "Enter" });
        const row = screen.getByText("确认这一条").closest("[data-message-item]");
        expect(row).toHaveTextContent("发送中");
        fireEvent.change(input, { target: { value: "下一条" } });
        expect(sent).not.toHaveBeenCalled();
        await act(async () => accept());
        expect(sent).toHaveBeenCalledTimes(1);
        await waitFor(() => expect(row).not.toHaveTextContent("发送中"));
        expect(screen.getByText("确认这一条").closest("[data-message-item]")).toBe(row);
        expect(input).toHaveValue("下一条");
    });

    it("should not send when Enter confirms an IME composition", async () => {
        renderChat();
        const input = await screen.findByLabelText("群聊消息");
        fireEvent.change(input, { target: { value: "zhoubao" } });
        fireEvent.keyDown(input, { key: "Enter", isComposing: true });
        expect(api.postButlerGroupMessage).not.toHaveBeenCalled();
    });

    it("should jump to and highlight the user message a member reply quotes", async () => {
        const base = detail();
        api.getButlerGroup.mockResolvedValue({ ...base, messages: [...base.messages, {
            group_id: 7, seq: 4, sender_member: 1, sender_assistant: 11, sender_name: "总管家", kind: "message", body: "周报我来汇总",
            reply_to: 2, created_at: "2026-11-09 08:04:00", source_conversation_id: 101, source_message_id: 9002,
        }] });
        const scrolled = vi.fn();
        const original = HTMLElement.prototype.scrollIntoView;
        HTMLElement.prototype.scrollIntoView = function (this: HTMLElement) { scrolled(this.dataset.messageId); };
        try {
            renderChat();
            const reply = await screen.findByText("周报我来汇总");
            const label = within(reply.closest("[data-aipp-slot='butler-group-member-message']") as HTMLElement)
                .getByTitle("查看被引用的消息");
            expect(label).toHaveTextContent("我：帮我写周报");
            fireEvent.click(label);
            // 走与私聊相同的跳转链路：滚到被引用的那条（用户发言在列表里的 id 是 -序号）并闪烁高亮
            await waitFor(() => expect(scrolled).toHaveBeenCalledWith("-2"));
            const quotedRow = screen.getByText("帮我写周报").closest("[data-aipp-slot='butler-group-user-message']") as HTMLElement;
            await waitFor(() => expect(within(quotedRow).getByTestId("shine")).toBeInTheDocument());
        } finally {
            HTMLElement.prototype.scrollIntoView = original;
        }
    });

    it("should keep each member reply in its own bubble when merge display is on", async () => {
        const base = detail();
        api.getButlerGroup.mockResolvedValue({ ...base, messages: [...base.messages, {
            group_id: 7, seq: 4, sender_member: 1, sender_assistant: 11, sender_name: "总管家", kind: "message", body: "我补充数据",
            reply_to: null, created_at: "2026-11-09 08:02:30", source_conversation_id: 101, source_message_id: 9003,
        }] });
        renderChat();
        await screen.findByText("我补充数据");
        const rows = document.querySelectorAll("[data-aipp-slot='butler-group-member-message']");
        expect(rows).toHaveLength(2);
        expect(within(rows[0] as HTMLElement).getByText("写作助手")).toBeInTheDocument();
        expect(within(rows[1] as HTMLElement).getByText("总管家")).toBeInTheDocument();
    });

    it("should show the latest page and input before backfilling older messages", async () => {
        const base = detail({ has_more: true });
        api.getButlerGroup.mockResolvedValue(base);
        let finish!: (page: ButlerGroupDetail["messages"]) => void;
        api.listOlderButlerGroupMessages.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
        renderChat();
        expect(await screen.findByLabelText("群聊消息")).toBeEnabled();
        expect(screen.getByText("初稿如下")).toBeInTheDocument();
        expect(api.listButlerGroupMessagesAround).not.toHaveBeenCalled();
        await act(async () => finish([
            { group_id: 7, seq: 0, sender_member: null, sender_assistant: null, sender_name: "我", kind: "message", body: "很早以前的话",
                reply_to: null, created_at: "2026-11-08 08:00:00", source_conversation_id: null, source_message_id: null },
        ]));
        expect(await screen.findByText("很早以前的话")).toBeInTheDocument();
        expect(api.listOlderButlerGroupMessages).toHaveBeenCalledWith(7, 1, 200);
        expect(screen.queryByText("查看更早的消息")).toBeNull();
    });

    it("should request the first unread reply directly when it precedes the tail page", async () => {
        const base = detail();
        api.getButlerGroup.mockResolvedValue(detail({ has_more: true, first_unread_seq: 12345,
            messages: [{ ...base.messages[2], seq: 999999 }] }));
        api.listButlerGroupMessagesAround.mockResolvedValue([{ ...base.messages[2],
            seq: 12345, source_message_id: 123, body: "较早的未读发言" }]);
        let finish!: () => void;
        api.listOlderButlerGroupMessages.mockImplementationOnce(() => new Promise(resolve => { finish = () => resolve([]); }));
        renderChat();
        expect(await screen.findByText("较早的未读发言")).toBeInTheDocument();
        expect(api.listButlerGroupMessagesAround).toHaveBeenCalledWith(7, 12345);
        expect(screen.getByLabelText("群聊消息")).toBeEnabled();
        expect(api.markRepliesRead).not.toHaveBeenCalled();
        await act(async () => finish());
    });

    it("should post one continuation when double-clicking send in an idle group with an empty draft", async () => {
        renderChat();
        await screen.findByText("初稿如下");
        const button = screen.getByLabelText("发送");
        await act(async () => { fireEvent.click(button); });
        expect(api.postButlerGroupMessage).toHaveBeenCalledWith(7, expect.any(String), "继续你的工作", null, []);
        await act(async () => { fireEvent.click(button); });
        expect(api.postButlerGroupMessage).toHaveBeenCalledOnce();
        expect(api.stopButlerGroupReplies).not.toHaveBeenCalled();
    });

    it("should page past 200 older messages and keep the loaded history when the group refreshes", async () => {
        const base = detail();
        const make = (seq: number) => ({ ...base.messages[0], seq, body: `历史 ${seq}` });
        api.getButlerGroup.mockResolvedValueOnce(detail({messages:[make(204)], has_more:true}))
            .mockResolvedValue(detail({messages:[make(205)], has_more:true}));
        api.listOlderButlerGroupMessages.mockImplementation(async (_id, before, limit) => {
            const first = Math.max(1, before - limit);
            return Array.from({length:before - first}, (_, i) => make(first + i));
        });
        renderChat();
        await waitFor(() => expect(api.listOlderButlerGroupMessages.mock.calls).toEqual([[7,204,200], [7,4,200]]));
        const refresh = api.onButlerGroupChanged.mock.calls[0][0];
        refresh(7);
        await waitFor(() => expect(api.getButlerGroup).toHaveBeenCalledTimes(2));
        expect(api.listOlderButlerGroupMessages).toHaveBeenCalledTimes(2);
    });

    it("should keep an importing attachment and quote in their group across switches and a failed send", async () => {
        const drafts = createConversationDraftStore();
        const group = (id: number) => <ConversationDraftContext.Provider value={drafts}>
            <AntiLeakageProvider enabled={false}><ButlerGroupChat key={id} groupId={id} chiefName="总管家"
                assistants={[]} onDeleted={() => {}} /></AntiLeakageProvider>
        </ConversationDraftContext.Provider>;
        api.getButlerGroup.mockImplementation(async (id: number) => detail({ id }));
        let imported!: (file: unknown) => void;
        mockInvokeHandler("add_attachment", () => new Promise(resolve => { imported = resolve; }));
        const view = render(group(7));
        const reply = await screen.findByText("初稿如下");
        fireEvent.click(within(reply.closest("[data-aipp-slot='butler-group-member-message']") as HTMLElement).getByLabelText("引用回复"));
        fireEvent.paste(screen.getByLabelText("群聊消息"), { clipboardData: { files: [new File(["image"], "封面.png", { type: "image/png" })] } });
        await waitFor(() => expect(imported).toBeDefined());
        view.rerender(group(8));
        await screen.findByLabelText("群聊消息");
        await act(async () => imported({ attachment_id: 42, attachment_type: 1, path: "封面.png" }));
        expect(screen.queryByLabelText("移除 封面.png")).toBeNull();
        expect(screen.queryByLabelText("取消引用")).toBeNull();

        let reject!: (error: Error) => void;
        api.postButlerGroupMessage.mockImplementationOnce(() => new Promise((_resolve, fail) => { reject = fail; }));
        view.rerender(group(7));
        expect(await screen.findByLabelText("移除 封面.png")).toBeVisible();
        expect(screen.getByLabelText("取消引用")).toBeVisible();
        fireEvent.click(screen.getByLabelText("发送"));
        expect(api.postButlerGroupMessage).toHaveBeenCalledWith(7, expect.any(String), "", 3, [42]);
        view.rerender(group(8));
        await screen.findByLabelText("群聊消息");
        await act(async () => reject(new Error("连接中断")));
        expect(screen.queryByLabelText("取消引用")).toBeNull();
        expect(screen.queryByLabelText("移除 封面.png")).toBeNull();
        view.rerender(group(7));
        expect(await screen.findByLabelText("移除 封面.png")).toBeVisible();
        expect(screen.getByLabelText("取消引用")).toBeVisible();
        fireEvent.click(screen.getByLabelText("发送"));
        await waitFor(() => expect(api.postButlerGroupMessage).toHaveBeenCalledTimes(2));
        expect(api.postButlerGroupMessage.mock.calls[1]).toEqual(api.postButlerGroupMessage.mock.calls[0]);
        view.rerender(group(8));
        await screen.findByLabelText("群聊消息");
        view.rerender(group(7));
        await screen.findByLabelText("群聊消息");
        expect(screen.queryByLabelText("移除 封面.png")).toBeNull();
        expect(screen.queryByLabelText("取消引用")).toBeNull();
    });

    it("should keep a failed group reply and its retry identity separate from a new draft", async () => {
        let reject!: (error: Error) => void;
        api.postButlerGroupMessage.mockImplementationOnce(() => new Promise((_resolve, fail) => { reject = fail; }));
        renderChat();
        const reply = await screen.findByText("初稿如下");
        fireEvent.click(within(reply.closest("[data-aipp-slot='butler-group-member-message']") as HTMLElement).getByLabelText("引用回复"));
        const input = screen.getByLabelText("群聊消息");
        fireEvent.change(input, { target: { value: "改短" } });
        fireEvent.click(screen.getByLabelText("发送"));
        fireEvent.change(input, { target: { value: "新问题" } });
        await act(async () => reject(new Error("连接中断")));
        expect(input).toHaveValue("新问题");
        expect(screen.queryByLabelText("取消引用")).toBeNull();
        fireEvent.click(screen.getByText("发送失败 · 切换草稿"));
        expect(input).toHaveValue("改短");
        expect(screen.getByLabelText("取消引用")).toBeVisible();
        fireEvent.click(screen.getByLabelText("发送"));
        expect(api.postButlerGroupMessage.mock.calls[1]).toEqual(api.postButlerGroupMessage.mock.calls[0]);
    });

    it("should quote a member reply with the private chat quote button and chip", async () => {
        let reject!: (error: Error) => void;
        api.postButlerGroupMessage.mockImplementationOnce(() => new Promise((_resolve, fail) => { reject = fail; }));
        renderChat();
        const reply = await screen.findByText("初稿如下");
        fireEvent.click(within(reply.closest("[data-aipp-slot='butler-group-member-message']") as HTMLElement).getByLabelText("引用回复"));
        expect(document.querySelector('[data-aipp-slot="butler-quote-chip"]')).toHaveTextContent("写作助手初稿如下");
        fireEvent.change(screen.getByLabelText("群聊消息"), { target: { value: "第二段改短" } });
        fireEvent.click(screen.getByLabelText("发送"));
        expect(api.postButlerGroupMessage).toHaveBeenCalledWith(7, expect.any(String), "第二段改短", 3, []);
        expect(document.querySelector('[data-aipp-slot="butler-message-quote"]')).toHaveTextContent("写作助手：初稿如下");
        expect(document.querySelector('[data-aipp-slot="butler-quote-chip"]')).toBeNull();
        await act(async () => reject(new Error("连接中断")));
        expect(document.querySelector('[data-aipp-slot="butler-quote-chip"]')).toHaveTextContent("写作助手初稿如下");
        fireEvent.click(screen.getByLabelText("发送"));
        expect(api.postButlerGroupMessage.mock.calls[1]).toEqual(api.postButlerGroupMessage.mock.calls[0]);
        await waitFor(() => expect(screen.queryByText("发送中")).toBeNull());
    });

    it("should insert a member name when choosing an @ suggestion", async () => {
        renderChat();
        const input = await screen.findByLabelText("群聊消息") as HTMLTextAreaElement;
        fireEvent.change(input, { target: { value: "@写", selectionStart: 2 } });
        const option = await screen.findByRole("option", { name: /写作助手/ });
        // 候选只来自本群成员，不是全部助手
        expect(screen.queryByRole("option", { name: /写作外包/ })).toBeNull();
        fireEvent.click(option);
        expect(input.value).toBe("@写作助手 ");
    });

    it("orders group @ suggestions by assistant order between chief and everyone", async () => {
        const translator = { id: 3, assistant_id: 19, name: "翻译助手", conversation_id: 103, is_chief: false };
        api.getButlerGroup.mockResolvedValue(detail({ members: [...members, translator] }));
        render(<AntiLeakageProvider enabled={false}>
            <ButlerGroupChat groupId={7} chiefName="总管家" assistants={[
                { id: 19, name: "翻译助手", assistant_type: 0 },
                { id: 12, name: "写作助手", assistant_type: 0 },
            ]} onDeleted={() => {}} />
        </AntiLeakageProvider>);
        const input = await screen.findByLabelText("群聊消息");
        fireEvent.change(input, { target: { value: "@", selectionStart: 1 } });
        const list = await screen.findByRole("listbox");
        const names = within(list).getAllByRole("option")
            .map(option => option.querySelector(".assistant-completion-name")?.textContent);
        expect(names).toEqual(["总管家", "翻译助手", "写作助手", "所有人"]);
    });

    it("should paste, remove and retry an attachment-only post while members are replying", async () => {
        api.getButlerGroup.mockResolvedValue(detail({ turns: [{ member_id: 2, state: "running", round: 1, rounds: 1 }] }));
        mockInvokeHandler("get_platform", () => "windows");
        mockInvokeHandler("add_attachment", () => ({
            attachment_id: 41, attachment_type: 1, path: "shot.png", thumbnail: "data:image/png;base64,AA==",
        }));
        renderChat();
        const input = await screen.findByLabelText("群聊消息");
        expect(screen.getByLabelText("添加附件")).toBeInTheDocument();
        const paste = () => fireEvent.paste(input, { clipboardData: { files: [new File(["image"], "shot.png", { type: "image/png" })] } });
        paste();
        fireEvent.click(await screen.findByLabelText("移除 shot.png"));
        expect(screen.getByLabelText("停止")).toBeInTheDocument();
        paste();
        await screen.findByLabelText("预览 shot.png");
        api.postButlerGroupMessage.mockRejectedValueOnce(new Error("连接中断"));
        fireEvent.click(screen.getByLabelText("发送"));
        await screen.findByLabelText("移除 shot.png");
        fireEvent.keyDown(input, { key: "Enter" });
        await waitFor(() => expect(api.postButlerGroupMessage).toHaveBeenCalledTimes(2));
        const [first, retry] = api.postButlerGroupMessage.mock.calls;
        expect(first).toEqual([7, expect.any(String), "", null, [41]]);
        expect(retry).toEqual(first);
        expect(api.stopButlerGroupReplies).not.toHaveBeenCalled();
    });

    it("should open a saved screenshot and show a file card after reopening group history", async () => {
        const screenshot = "data:image/png;base64,AA==";
        const stored = detail();
        stored.messages.push({ ...stored.messages[1], seq: 6, body: "", attachment_list: [
            { id: 73, attachment_type: "Image", attachment_url: "/screens/shot.png", attachment_content: screenshot },
            { id: 74, attachment_type: "PDF", attachment_url: "/files/report.pdf" },
        ] });
        api.getButlerGroup.mockResolvedValue(stored);
        const first = renderChat();
        await screen.findByRole("link", { name: /^report\.pdf\s+PDF 文件.*打开预览$/ });
        first.unmount();
        renderChat();
        fireEvent.click(await screen.findByRole("button", { name: "点击使用系统默认程序打开图片" }));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("open_image", {
            imageData: screenshot, conversationId: "7", messageId: "73",
        }));
        expect(screen.getByRole("link", { name: /^report\.pdf\s+PDF 文件.*打开预览$/ })).toBeInTheDocument();
    });

    it("should show who is typing and offer stop when members are replying", async () => {
        api.getButlerGroup.mockResolvedValue(detail({ turns: [
            { member_id: 2, state: "running", round: 1, rounds: 1 }, { member_id: 1, state: "running", round: 1, rounds: 1 },
        ] }));
        renderChat();
        // 两位成员同时回复
        expect(await screen.findByRole("status", { name: "写作助手 正在输入" })).toBeInTheDocument();
        expect(await screen.findByRole("status", { name: "总管家 正在输入" })).toBeInTheDocument();
        expect(screen.getByText("总管家、写作助手 正在输入…")).toBeInTheDocument();
        // 与私聊同一个发送键：输入为空时是停止
        fireEvent.click(screen.getByLabelText("停止"));
        await waitFor(() => expect(api.stopButlerGroupReplies).toHaveBeenCalledWith(7));
    });

    it("should send instead of stopping when typing while members are replying", async () => {
        api.getButlerGroup.mockResolvedValue(detail({ turns: [{ member_id: 2, state: "running", round: 1, rounds: 1 }] }));
        renderChat();
        const input = await screen.findByLabelText("群聊消息");
        await screen.findByRole("status", { name: "写作助手 正在输入" });
        fireEvent.change(input, { target: { value: "先停一下，改成三段" } });
        fireEvent.keyDown(input, { key: "Enter" });
        await waitFor(() => expect(api.postButlerGroupMessage).toHaveBeenCalledWith(7, expect.any(String), "先停一下，改成三段", null, []));
        expect(api.stopButlerGroupReplies).not.toHaveBeenCalled();
    });

    it("should restore the reporting member's words when opening an active group", async () => {
        vi.useFakeTimers({ toFake: ["Date"] });
        const now = Date.now();
        api.getButlerGroup.mockResolvedValue(detail({ turns: [
            { member_id: 1, state: "running", round: 1, rounds: 1 },
            { member_id: 2, state: "running", round: 1, rounds: 1 },
        ] }));
        mockInvokeHandler("get_butler_progress_summary", args => args?.conversationId === 102
            ? { conversation_id: 102, epoch: 1, reports: [{ text: "我先整理本周的交付。", anchor: 12, request_id: "report-1" }], helper: { text: "正在核对交付记录", steps: [], turn_started_at_ms: now - 17_000 } }
            : { conversation_id: 101, epoch: 1, reports: [], helper: { text: "正在查看任务安排", steps: [], turn_started_at_ms: now - 62_000 } });
        renderChat();
        const writer = await screen.findByRole("status", { name: "写作助手 正在输入" });
        expect(await within(writer).findByText("我先整理本周的交付。")).toBeInTheDocument();
        expect(screen.getAllByText("我先整理本周的交付。")).toHaveLength(1);
        const chief = screen.getByRole("status", { name: "总管家 正在输入" });
        for (const [member, name, text] of [[writer, "写作助手", "正在核对交付记录· 17s"], [chief, "总管家", "正在查看任务安排· 1m 2s"]] as const) {
            const summary = await within(member).findByRole("status");
            expect(summary).toHaveClass("justify-start");
            expect(summary).toHaveTextContent(`${name}·${text}`);
        }
    });

    it("should show discussion progress when members are discussing in rounds", async () => {
        api.getButlerGroup.mockResolvedValue(detail({ turns: [{ member_id: 2, state: "queued", round: 2, rounds: 3 }] }));
        renderChat();
        expect(await screen.findByText("讨论中 · 第 2/3 轮")).toBeInTheDocument();
    });

    it.each(["mcp", "native", "both"])("opens the %s publication from the group card and sidebar at its published version", async source => {
        const publication = { artifact_key: "brief", title: "周报预览", version: 2, conversation_id: 104 };
        const artifact = { id: 22, conversation_id: 102, message_id: 9000, status: "success", tool_name: "show_artifact",
            result: JSON.stringify(publication) };
        mockInvokeHandler("get_mcp_tool_calls_by_conversation", args => args?.conversationId === 102 && source !== "native" ? [artifact] : []);
        mockInvokeHandler("list_butler_interactions", args => args?.conversationId === 102 && source !== "mcp" ? [{
            id: 14, anchor: 9000, occurred_ms: Date.parse("2026-11-09T08:01:30Z"), kind: "artifact", request_id: "published", request: publication,
        }] : []);
        mockInvokeHandler("get_todos", args => args?.conversationId === 101 ? [{ content: "汇总", status: "pending" }] : []);
        mockInvokeHandler("get_acp_session_state", args => args?.conversationId === 102 ? { plan: [{ content: "校对", status: "completed" }] } : null);
        mockInvokeHandler("run_artifacts", () => undefined);
        renderChat();
        const target = expect.objectContaining({ conversationId: 104, artifactKey: "brief", version: 2 });
        const sidebar = await detailsSidebar();
        expect(await sidebar.findByText("汇总")).toBeInTheDocument();
        expect(sidebar.getByText("校对")).toBeInTheDocument();
        fireEvent.click(await sidebar.findByRole("button", { name: "周报预览 写作助手" }));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("run_artifacts", target));
        const card = await screen.findByTestId("artifact-card");
        expect(card).toHaveTextContent("周报预览");
        fireEvent.click(await within(card).findByText("打开", { selector: "button" }));
        await waitFor(() => expect(vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "run_artifacts")).toEqual([
            ["run_artifacts", target], ["run_artifacts", target],
        ]));
    });

    it("should keep the name editable after a failed save and preserve the chat draft when leaving group info", async () => {
        api.renameButlerGroup.mockRejectedValueOnce(new Error("名称同步失败"));
        renderChat();
        const composer = await screen.findByLabelText("群聊消息");
        fireEvent.change(composer, { target: { value: "尚未发送的消息" } });
        fireEvent.click(screen.getByTitle("群聊信息"));
        const dialog = within(screen.getByRole("dialog"));
        fireEvent.click(dialog.getByRole("button", { name: "修改群名" }));
        const input = dialog.getByRole("textbox", { name: "群聊名称" });
        fireEvent.change(input, { target: { value: "新群名" } });
        fireEvent.submit(input.closest("form")!);
        expect(await dialog.findByRole("alert")).toHaveTextContent("名称同步失败");
        expect(input).toHaveValue("新群名");
        // 改名时 Esc 只取消改名，弹框仍在
        fireEvent.keyDown(input, { key: "Escape" });
        expect(dialog.queryByRole("textbox", { name: "群聊名称" })).toBeNull();
        expect(screen.getByRole("dialog")).toBeInTheDocument();
        fireEvent.click(dialog.getByRole("button", { name: "关闭" }));
        expect(composer).toHaveValue("尚未发送的消息");
    });

    it("should remove a member only after confirmation", async () => {
        api.removeButlerGroupMember.mockResolvedValue(undefined);
        renderChat();
        await screen.findByText("初稿如下");
        fireEvent.click(screen.getByTitle("群聊信息"));
        const dialog = within(screen.getByRole("dialog"));
        const remove = dialog.getByRole("button", { name: "将 写作助手 移出群聊" });
        fireEvent.click(remove);
        expect(await screen.findByRole("alertdialog")).toHaveTextContent("将 写作助手 移出群聊？");
        await answerConfirm("取消");
        expect(api.removeButlerGroupMember).not.toHaveBeenCalled();
        fireEvent.click(remove);
        await answerConfirm("移出");
        await waitFor(() => expect(api.removeButlerGroupMember).toHaveBeenCalledWith(7, 2));
        await waitFor(() => expect(remove).toBeEnabled());
    });

    it("should preview and locate same-named files by their member conversation and group reply", async () => {
        const first = detail().messages[2];
        const next = { ...first, seq: 4, sender_member: 1, sender_name: "总管家", sender_assistant: 11, source_conversation_id: 101, source_message_id: 9010 };
        api.getButlerGroup.mockResolvedValue(detail({ messages: [...detail().messages, next], interaction_turns: [
            ...detail().interaction_turns, { conversation_id: 101, input_id: 9002, trigger_seq: 2, reply_seq: 4 },
        ] }));
        mockInvokeHandler("list_butler_interactions", args => [{
            kind: "file", request_id: "file-" + args?.conversationId, anchor: args?.conversationId === 101 ? 9003 : 9000,
            occurred_ms: 0, request: { title: "周报.md", count: 1 },
        }]);
        mockInvokeHandler("prepare_butler_file_preview", args => ({ request_id: args?.requestId,
            files: [{ title: "周报.md", type: "text", content: "文件来自 " + args?.conversationId }] }));
        renderChat();
        fireEvent.click(await screen.findByRole("button", { name: "展开会话详情" }));
        const sidebar = await detailsSidebar();
        const delivery = await sidebar.findByRole("button", { name: "周报.md 写作助手" });
        expect(sidebar.getByRole("button", { name: "周报.md 总管家" })).toBeInTheDocument();
        fireEvent.click(delivery);
        const dialog = screen.getByRole("dialog");
        expect(await within(dialog).findByText("文件来自 102")).toBeInTheDocument();
        fireEvent.click(within(dialog).getByRole("button", { name: "定位到消息" }));
        await waitFor(() => expect(document.querySelector('[data-group-message-seq="3"]')).toContainElement(screen.getByTestId("shine")));
        expect(screen.queryByRole("dialog")).toBeNull();
    });

    it("should display a group member's file result next to their reply", async () => {
        const call = { id: 121, conversation_id: 102, message_id: 9000, status: "success", tool_name: "preview_file",
            parameters: JSON.stringify({ files: [{ type: "text", title: "初稿.txt", content: "群里的文件内容" }] }) };
        mockInvokeHandler("get_mcp_tool_calls_by_conversation", args => args?.conversationId === 102 ? [call] : []);
        mockInvokeHandler("get_mcp_tool_call", () => call);
        mockInvokeHandler("prepare_preview_file_request_for_ui", args => args?.request);
        renderChat();
        const draft = await screen.findByText("群里的文件内容");
        expect(draft.closest('[data-message-type="ui_interaction_preview_file"]')).toBeTruthy();
        expect(draft.compareDocumentPosition(screen.getByText("初稿如下")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
        expect(screen.queryByText("preview_file")).toBeNull();
    });

    it.each(["live", "saved"])("attributes suggestions on a %s report to its author, not the adjacent speaker", async source => {
        const text = "我先整理本周的交付。";
        const base = detail();
        const reply = { ...base.messages[2], sender_member: 1, sender_assistant: 11, sender_name: "总管家", source_conversation_id: 101 };
        api.getButlerGroup.mockResolvedValue(detail({
            messages: [...base.messages.slice(0, 2), reply],
            turns: source === "live" ? [{ member_id: 2, state: "running", round: 1, rounds: 1 }] : [],
            interaction_turns: [{ conversation_id: 102, input_id: 8900, trigger_seq: 2, reply_seq: null }],
        }));
        const report = { text, request_id: "progress", anchor: 9000 };
        mockInvokeHandler("get_butler_progress_summary", args => args?.conversationId === 102 && source === "live"
            ? { conversation_id: 102, epoch: 1, reports: [report], helper: null } : null);
        mockInvokeHandler("list_butler_interactions", args => args?.conversationId === 102 && source === "saved" ? [
            { ...report, kind: "report", id: 1, occurred_ms: Date.parse("2026-11-09T08:01:20Z"), request: { text } },
        ] : []);
        renderChat();
        const bubble = await screen.findByText(text);
        const range = document.createRange();
        range.setStart(bubble.firstChild!, 2);
        range.setEnd(bubble.firstChild!, 6);
        window.getSelection()!.removeAllRanges();
        window.getSelection()!.addRange(range);
        fireEvent.mouseUp(bubble);
        const toolbar = within(await screen.findByRole("toolbar", { name: "选区操作" }));
        expect(toolbar.getByRole("button", { name: "在 Chat 界面讨论" })).toBeInTheDocument();
        fireEvent.click(toolbar.getByRole("button", { name: "提意见" }));
        fireEvent.change(screen.getByLabelText("修改意见"), { target: { value: "也要看上周" } });
        fireEvent.click(toolbar.getByRole("button", { name: "确定" }));
        expect(screen.getByText("建议 1")).toBeInTheDocument();
        expect(screen.getByLabelText("群聊消息")).toHaveFocus();
        fireEvent.click(screen.getByLabelText("发送"));
        await waitFor(() => expect(api.postButlerGroupMessage).toHaveBeenCalledOnce());
        const body = api.postButlerGroupMessage.mock.calls[0][2];
        expect(body).toContain("建议 1：也要看上周");
        expect(body).toContain('role="assistant" speaker="写作助手" excerpt="整理本周"');
        expect(body).toContain("选区前文：我先");
        expect(body).toContain("选区后文：的交付。");
        expect(body).not.toMatch(/groupseq=|messageid=/);
    });

    it("should keep a member's open questionnaire between their report and another member's reply", async () => {
        const base = detail();
        const reply = { ...base.messages[2], sender_member:1, sender_assistant:11, sender_name:"总管家", source_conversation_id:101 };
        api.getButlerGroup.mockResolvedValue(detail({messages:[...base.messages.slice(0, 2), reply],
            interaction_turns:[{conversation_id:102,input_id:8900,trigger_seq:2,reply_seq:null}]}));
        const at = Date.parse("2026-11-09T08:01:20Z");
        mockInvokeHandler("list_butler_interactions", args => args?.conversationId === 102 ? [
            { kind:"report", request_id:"r", id:1, anchor:9000, occurred_ms:at, request:{ text:"正在核对" } },
            { kind:"question", request_id:"q", id:2, anchor:9000, occurred_ms:at+1,
                request:{ request_id:"q", questions:[{question:"要哪一版？"}] }, answers:null },
        ] : []);
        askUser.mockImplementation(({conversationId}) => conversationId === 102
            ? { isDialogOpen:true, pendingRequest:{request_id:"q", questions:[{question:"要哪一版？"}]}, viewMode:"questionnaire", messageId:9000 }
            : { isDialogOpen:false });
        renderChat();
        const report = await screen.findByText("正在核对");
        const question = screen.getByText("要哪一版？");
        expect(report.compareDocumentPosition(question) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
        expect(question.compareDocumentPosition(screen.getByText("初稿如下")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
        expect(screen.getAllByText("要哪一版？")).toHaveLength(1);
    });

    it("should show a member question while other members keep replying after @everyone", async () => {
        api.getButlerGroup.mockResolvedValue(detail({ turns: [
            { member_id: 1, state: "running", round: 1, rounds: 1 }, { member_id: 2, state: "running", round: 1, rounds: 1 },
        ] }));
        askUser.mockImplementation(({ conversationId }) => conversationId === 102
            ? { isDialogOpen: true, pendingRequest: { request_id: "q1", questions: [{ question: "周报发给谁？" }] }, viewMode: "questionnaire" }
            : { isDialogOpen: false });
        renderChat();
        expect(await screen.findByText("写作助手 想问你")).toBeInTheDocument();
        expect(screen.getByText("周报发给谁？")).toBeInTheDocument();
        expect(await screen.findByRole("status", { name: "总管家 正在输入" })).toBeInTheDocument();
        expect(screen.queryByText("总管家 想问你")).toBeNull();
    });

    it("should listen for native questions from every member execution", async () => {
        renderChat();
        await screen.findByText("初稿如下");
        expect(elicitation).toHaveBeenCalledWith({ conversationId: 101 });
        expect(elicitation).toHaveBeenCalledWith({ conversationId: 102 });
    });

    it("should retain progress sent before a stopped turn and discard its late events", async () => {
        const base = detail();
        api.getButlerGroup.mockResolvedValue(detail({messages:base.messages.slice(0, 2),
            interaction_turns:[{conversation_id:102,input_id:8999,trigger_seq:2,reply_seq:null,ended_at:"2026-11-09 08:01:20.500"}]}));
        const before = Date.parse("2026-11-09T08:01:20.200Z");
        mockInvokeHandler("list_butler_interactions", args => args?.conversationId === 102 ? [
            {kind:"report", id:1, request_id:"r1", anchor:9000, occurred_ms:before, request:{text:"停止前的进度"}},
            {kind:"report", id:2, request_id:"r2", anchor:9000, occurred_ms:before+800, request:{text:"迟到的进度"}},
        ] : []);
        renderChat();
        expect(await screen.findByText("停止前的进度")).toBeInTheDocument();
        expect(screen.queryByText("迟到的进度")).toBeNull();
    });
});


describe("group Vault card placement", () => {
    it("should pin cards to their messages, wait for unloaded targets, and remove resolved cards", async () => {
        const { listen } = await import("@tauri-apps/api/event");
        const { default: Transcript } = await import("./ButlerGroupTranscript");
        const original = vi.mocked(listen).getMockImplementation();
        const handlers = new Map<string, (event: { payload: unknown }) => void>();
        vi.mocked(listen).mockImplementation(async (name, handler) => {
            handlers.set(name, handler as (event: { payload: unknown }) => void);
            return () => { handlers.delete(name); };
        });
        const use = { requestId: "use-317", conversationId: 102, messageId: 9999, groupAnchor: { groupId: 7, seq: 2 },
            assistantName: "写作助手", entries: [{ id: "synthetic", key: "fake_key", name: "测试凭据" }], tool: "synthetic",
            destination: { kind: "local", label: "本机测试", origin: null, insecure: false }, preview: "<vault:fake_key>",
            previewKind: "command", canAlways: false, canAllowConversation: true, createdAt: 1 };
        const input = { requestId: "input-317", conversationId: 101, messageId: 9998, groupAnchor: { groupId: 7, seq: 3 },
            assistantName: "总管家", purpose: "合成测试", fields: [{ key: "other_key", name: "测试填写", description: "" }], createdAt: 2 };
        mockInvokeHandler("vault_list_use_requests", () => [use, use]);
        mockInvokeHandler("vault_list_input_requests", () => [input]);
        mockInvokeHandler("list_butler_interactions", args => args?.conversationId === 102 ? [{
            kind: "report", id: 317, request_id: "report-317", anchor: 9000,
            occurred_ms: Date.parse("2026-11-09T08:01:20Z"), request: { text: "凭据请求期间的进度" },
        }] : []);
        const base = detail().messages;
        const { useGroupResults } = await import("./butlerGroupResults");
        const speakers = new Map(members.map(member => [member.conversation_id, member]));
        function MemberTranscript({ messages }: Pick<ButlerGroupDetail, "messages">) {
            const results = useGroupResults("101,102");
            return <Transcript groupId={7} historyLoaded messages={messages} members={members} running={[]}
                turns={detail().interaction_turns} results={results} speakers={speakers} />;
        }
        const view = (messages: ButlerGroupDetail["messages"]) => <AntiLeakageProvider enabled={false}>
            <MemberTranscript messages={messages} />
        </AntiLeakageProvider>;
        try {
            const mounted = render(view(base.filter(message => message.seq !== 2)));
            await waitFor(() => expect(document.querySelector('[data-vault-request-id="input-317"]')).not.toBeNull());
            expect(document.querySelector('[data-vault-request-id="use-317"]')).toBeNull();
            expect(document.querySelector('[data-aipp-slot="butler-group-vault-pending"]')).toHaveTextContent("1 个凭据请求");
            mounted.rerender(view(base));
            await waitFor(() => expect(document.querySelector('[data-vault-request-id="use-317"]')).not.toBeNull());
            const anchored = (id: string) => document.querySelector(`[data-vault-request-id="${id}"]`)?.closest("[data-group-message-seq]")?.getAttribute("data-group-message-seq");
            expect(anchored("use-317")).toBe("2");
            expect(anchored("input-317")).toBe("3");
            const report = await screen.findByText("凭据请求期间的进度");
            expect(report.compareDocumentPosition(screen.getByText("初稿如下")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
            expect(screen.getAllByText("凭据请求期间的进度")).toHaveLength(1);
            expect(document.querySelectorAll('[data-vault-request-id="use-317"]')).toHaveLength(1);
            mounted.rerender(view([...base, { ...base[2], seq: 4, source_message_id: 9002, body: "新的成员消息" }]));
            expect(anchored("use-317")).toBe("2");
            expect(anchored("input-317")).toBe("3");
            act(() => {
                handlers.get("vault-use-resolved")?.({ payload: { requestId: use.requestId, conversationId: 102 } });
                handlers.get("vault-input-resolved")?.({ payload: { requestId: input.requestId, conversationId: 101 } });
            });
            await waitFor(() => expect(document.querySelectorAll('[data-aipp-slot="butler-group-vault"]')).toHaveLength(0));
            act(() => handlers.get("vault-use-request")?.({ payload: use }));
            expect(document.querySelectorAll('[data-aipp-slot="butler-group-vault"]')).toHaveLength(0);
            mounted.unmount();
        } finally {
            if (original) vi.mocked(listen).mockImplementation(original);
        }
    });

    it("should mark the empty side columns of the group header as drag regions on Windows", async () => {
        const { __resetPlatformCacheForTests } = await import("@/hooks/use-platform");
        __resetPlatformCacheForTests();
        mockInvokeHandler("get_platform", () => "windows");
        renderChat();

        const header = await waitFor(() => {
            const el = document.querySelector('[data-aipp-slot="butler-group-header"]') as HTMLElement | null;
            expect(el).toBeTruthy();
            expect(el).toHaveAttribute("data-tauri-drag-region");
            return el!;
        });
        const [leftSpacer, centerButton, rightColumn] = Array.from(header.children) as HTMLElement[];
        expect(leftSpacer).toHaveAttribute("data-tauri-drag-region");
        expect(centerButton).not.toHaveAttribute("data-tauri-drag-region");
        expect(rightColumn).toHaveAttribute("data-tauri-drag-region");
    });
});
