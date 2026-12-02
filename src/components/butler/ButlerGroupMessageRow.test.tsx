import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ButlerGroupMessage } from "@/data/ButlerGroup";
import { AntiLeakageProvider } from "@/contexts/AntiLeakageContext";
import { ButlerQuoteContext, ButlerQuoteJumpContext, type ButlerQuoteState } from "./ButlerQuote";
import ButlerGroupMessageRow, { toChatMessage } from "./ButlerGroupMessageRow";
import { createGroupReactionStore, GroupReactionContext } from "./groupReactionStore";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";

// 只替换渲染成本高的叶子组件；MessageItem、右键菜单、悬浮操作与引用标签用真实实现。
vi.mock("@/components/UnifiedMarkdown", () => ({
    default: ({ children, onCodeRun }: { children: string; onCodeRun?: (lang: string, code: string) => void }) => <div>
        {children}
        {onCodeRun && <button type="button" onClick={() => onCodeRun("html", "<b>hi</b>")}>运行代码</button>}
    </div>,
}));
vi.mock("@/components/token-statistics", () => ({
    MessageTokenStatsDialog: ({ messageId }: { messageId: number }) => <div data-testid="token-dialog">{messageId}</div>,
    MessageTokenTooltip: () => null,
}));

const base = { group_id: 7, sender_member: null, sender_assistant: null, sender_name: "我", kind: "message" as const,
    reply_to: null, created_at: "2026-11-09 08:00:00", source_conversation_id: null, source_message_id: null };
const memberReply: ButlerGroupMessage = { ...base, seq: 3, sender_member: 2, sender_assistant: 12, sender_name: "写作助手",
    body: "初稿如下\n\n```html\n<b>hi</b>\n```", source_conversation_id: 502, source_message_id: 9001 };
const userReply: ButlerGroupMessage = { ...base, seq: 4, body: "第二段改短", reply_to: 3 };

function renderRow(message: ButlerGroupMessage, quoted?: ButlerGroupMessage) {
    const setQuote = vi.fn<ButlerQuoteState["setQuote"]>();
    // 管家窗口在外层提供防泄露上下文，这里同样提供。
    render(<AntiLeakageProvider enabled={false}><ButlerQuoteContext.Provider value={{ quote: null, setQuote }}>
        <GroupReactionContext.Provider value={createGroupReactionStore(7)}>
            <ButlerGroupMessageRow groupId={7} message={message} chatMessage={toChatMessage(7, message, quoted)} />
        </GroupReactionContext.Provider>
    </ButlerQuoteContext.Provider></AntiLeakageProvider>);
    return setQuote;
}

describe("ButlerGroupMessageRow", () => {
    beforeEach(() => vi.mocked(invoke).mockClear());

    it("should show who reacted and when from the badge and the message menu", async () => {
        const detail = (id: string, emoji: string, name: string) => ({id, emoji, name, assistant_id:12, mine:false, reacted_at:"2026-11-09T08:00:00Z"});
        mockInvokeHandler("list_butler_group_reactions", () => [detail("a", "👍", "甲"), detail("b","❤️","乙")]);
        renderRow({...memberReply, reactions:{version:2,items:[{emoji:"👍",count:1,mine:false},{emoji:"❤️",count:1,mine:false}]}});
        expect(invoke).not.toHaveBeenCalledWith("list_butler_group_reactions", expect.anything());
        fireEvent.contextMenu(screen.getByRole("button",{name:"👍 1 人回应"}));
        let dialog = await screen.findByRole("dialog");
        expect(await within(dialog).findByText("甲")).toBeInTheDocument();
        expect(dialog.querySelector("time")).toHaveAttribute("datetime","2026-11-09T08:00:00Z");
        expect(within(dialog).queryByText("乙")).toBeNull();
        fireEvent.keyDown(dialog,{key:"Escape"});
        fireEvent.contextMenu(screen.getByText(/初稿如下/));
        fireEvent.click(await screen.findByRole("menuitem",{name:"查看全部回应"}));
        dialog = await screen.findByRole("dialog",{name:"全部回应"});
        expect(await within(dialog).findByText("乙")).toBeInTheDocument();
        expect(invoke).toHaveBeenCalledWith("list_butler_group_reactions",{groupId:7,seq:3});
    });

    it("should add via the message menu and remove the last reaction on an attachment-only post", async () => {
        let version = 0;
        mockInvokeHandler("set_butler_group_reaction", args => ({
            group_id:7,seq:4,reactions:{version:++version,items:args?.active ? [{emoji:"🎉",count:1,mine:true}] : []},
        }));
        renderRow({...userReply, body:"", attachment_list:[{id:1,attachment_type:"PDF",attachment_url:"draft.pdf"}]});
        fireEvent.contextMenu(document.querySelector("[data-bubble-entry-id]")!);
        const picker = await screen.findByRole("group",{name:"选择表情"});
        expect(within(picker).getAllByRole("menuitemcheckbox")).toHaveLength(6);
        expect(screen.queryByRole("button",{name:"添加表情回应"})).toBeNull();
        fireEvent.click(within(picker).getByRole("menuitem",{name:"更多表情"}));
        for (const emoji of ["👌","💪","👂","🙄","😴","🤯","😨","😱","😭"]) {
            expect(within(picker).getByRole("menuitemcheckbox",{name:emoji})).toBeInTheDocument();
        }
        expect(within(picker).queryByRole("menuitemcheckbox",{name:"🐝"})).toBeNull();
        expect(within(picker).getAllByRole("menuitemcheckbox")).toHaveLength(15);
        expect(within(picker).queryByRole("menuitem", { name: "上传自定义表情" })).toBeNull();
        expect(picker.querySelector('input[type="file"]')).toBeNull();
        fireEvent.click(within(picker).getByRole("menuitem", { name: "收起表情" }));
        expect(within(picker).getAllByRole("menuitemcheckbox")).toHaveLength(6);
        fireEvent.click(within(picker).getByRole("menuitemcheckbox",{name:"🎉"}));
        const badge = await screen.findByRole("button",{name:"🎉 1 人回应"});
        expect(badge).toHaveAttribute("aria-pressed","true");
        fireEvent.click(badge);
        await waitFor(() => expect(screen.queryByRole("group",{name:"表情回应"})).toBeNull());
        expect(invoke).toHaveBeenCalledWith("set_butler_group_reaction",{groupId:7,seq:4,emoji:"🎉",active:false});
    });

    it("should apply a second click during a pending addition as a withdrawal", async () => {
        let finish!: () => void;
        const submitted: unknown[] = [];
        mockInvokeHandler("set_butler_group_reaction", async args => {
            submitted.push(args?.active);
            if (args?.active) await new Promise<void>(resolve => { finish = resolve; });
            return {group_id:7,seq:3,reactions:{version:submitted.length+1,items:[
                {emoji:"👍",count:args?.active ? 2 : 1,mine:!!args?.active},
            ]}};
        });
        renderRow({...memberReply, reactions:{version:1,items:[{emoji:"👍",count:1,mine:false}]}});
        const badge = screen.getByRole("button",{name:"👍 1 人回应"});
        fireEvent.click(badge);
        fireEvent.click(badge);
        expect(submitted).toEqual([true]);
        finish();
        await waitFor(() => expect(submitted).toEqual([true,false]));
        expect(await screen.findByRole("button",{name:"👍 1 人回应"})).toHaveAttribute("aria-pressed","false");
    });

    it("should point member replies at the real message in the member conversation", () => {
        const chat = toChatMessage(7, memberReply);
        expect(chat).toMatchObject({ id: 9001, conversation_id: 502, message_type: "response", content: memberReply.body });
        // 迁移前没有来源的旧消息不冒充会话消息，避免“消息信息”读到别的记录
        expect(toChatMessage(7, { ...memberReply, source_message_id: null, source_conversation_id: null }))
            .toMatchObject({ id: -3, conversation_id: 7, message_type: "assistant" });
        expect(toChatMessage(7, userReply, memberReply)).toMatchObject({
            id: -4, message_type: "user",
            metadata_json: JSON.stringify({ quote: { label: "写作助手：初稿如下 [代码]", kind: "message", id: 3 } }),
        });
    });

    it("should label a member reply that quotes the user and jump to the quoted message", () => {
        const question: ButlerGroupMessage = { ...base, seq: 2, body: "明天的评审几点开始？" };
        const answer: ButlerGroupMessage = { ...memberReply, seq: 5, body: "下午两点。", reply_to: 2 };
        expect(toChatMessage(7, answer, question)).toMatchObject({
            message_type: "response", metadata_json: null, reply_quote: { label: "我：明天的评审几点开始？", target: 2 },
        });
        const jump = vi.fn();
        render(<AntiLeakageProvider enabled={false}><ButlerQuoteJumpContext.Provider value={jump}>
            <ButlerGroupMessageRow groupId={7} message={answer} chatMessage={toChatMessage(7, answer, question)} />
        </ButlerQuoteJumpContext.Provider></AntiLeakageProvider>);
        const label = document.querySelector('[data-aipp-slot="butler-message-quote"]') as HTMLElement;
        expect(label).toHaveTextContent("我：明天的评审几点开始？");
        expect(label.className).toContain("justify-start");
        fireEvent.click(within(label).getByRole("button"));
        expect(jump).toHaveBeenCalledWith(2);
    });

    it("should open the same right-click menu as private chats on a member reply", async () => {
        const setQuote = renderRow(memberReply);
        fireEvent.contextMenu(screen.getByText(/初稿如下/), { clientX: 10, clientY: 10 });
        for (const label of ["复制消息", "消息信息", "导出消息"]) {
            expect(await screen.findByRole("menuitem", { name: label })).toBeInTheDocument();
        }
        // 引用回复与其他菜单项一致：图标 + 文字的菜单项，点击后收起菜单
        const quoteItem = await screen.findByRole("menuitem", { name: "引用回复" });
        expect(quoteItem).toHaveAttribute("data-aipp-slot", "butler-quote-reply");
        expect(quoteItem).toHaveTextContent("引用回复");
        expect(quoteItem.querySelector("svg")).not.toBeNull();
        fireEvent.click(quoteItem);
        expect(setQuote).toHaveBeenCalledWith({ kind: "message", id: 3, label: "写作助手", excerpt: "初稿如下 [代码]" });
        await waitFor(() => expect(document.querySelector('[data-aipp-slot="message-context-menu"]')).toBeNull());
    });

    it("should show token info of the source message from the menu", async () => {
        renderRow(memberReply);
        fireEvent.contextMenu(screen.getByText(/初稿如下/), { clientX: 10, clientY: 10 });
        fireEvent.click(await screen.findByRole("menuitem", { name: "消息信息" }));
        expect(await screen.findByTestId("token-dialog")).toHaveTextContent("9001");
    });

    it("should run code previews in the member conversation", async () => {
        renderRow(memberReply);
        fireEvent.click(screen.getByRole("button", { name: "运行代码" }));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("run_artifacts", { lang: "html", inputStr: "<b>hi</b>", conversationId: 502 }));
    });

    it("should show the member name above a full-width reply like private chats", () => {
        renderRow(memberReply);
        const row = document.querySelector('[data-aipp-slot="butler-group-member-message"]') as HTMLElement;
        const speaker = row.querySelector('[data-aipp-slot="butler-group-speaker"]') as HTMLElement;
        expect(speaker).toHaveTextContent("写作助手");
        // 发言人在上方单独一行，消息与私聊一样直接占整行，不再被左侧头像栏挤窄
        expect(row.firstElementChild).toBe(speaker);
        expect(row.querySelector(":scope > [data-message-item]")).not.toBeNull();
    });

    it("should label a quoted user message like private chats", () => {
        renderRow(userReply, memberReply);
        expect(document.querySelector('[data-aipp-slot="butler-message-quote"]')).toHaveTextContent("写作助手：初稿如下 [代码]");
        expect(screen.getByText("第二段改短")).toBeInTheDocument();
    });
});
