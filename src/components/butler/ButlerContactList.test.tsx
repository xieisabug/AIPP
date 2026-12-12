import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import ButlerContactList, { ButlerAppActions } from "./ButlerContactList";
import { __resetPlatformCacheForTests } from "@/hooks/use-platform";
import { ConversationDraftContext, createConversationDraftStore } from "@/hooks/useConversationDraft";

import { mockInvokeHandler } from "@/__tests__/mocks/tauri";

describe("ButlerContactList", () => {
    beforeEach(() => {
        __resetPlatformCacheForTests();
        // 平台未确认时保持单行顶栏（设置在左上角）；桌面统一布局见下方用例
        mockInvokeHandler("get_platform", () => "unknown");
        mockInvokeHandler("get_butler_contact_order", () => []);
    });

    it.each(["macos", "windows", "linux"])("should put list actions in the %s title-bar row and leave settings to the rail footer", async (platform) => {
        mockInvokeHandler("get_platform", () => platform);
        render(<ButlerContactList
            chief="总管家"
            contacts={[]}
            ready
            previews={[]}
            plugins={[]}
            error=""
            onRefresh={() => {}}
            onSelect={() => {}}
            onSearch={() => {}}
            onOpenSettings={() => {}}
            onAssistantAction={() => {}}
            groups={[]}
            onSelectGroup={() => {}}
            onCreateGroup={() => {}}
            onDeleteGroup={() => {}}
            activity={{ visuals: new Map(), approvals: new Set(), error: "", acknowledge: undefined }}
        />);

        const titleBar = await waitFor(() => {
            const el = document.querySelector('[data-aipp-slot="butler-rail-titlebar"]');
            expect(el).toBeTruthy();
            return el as HTMLElement;
        });
        expect(titleBar).toHaveAttribute("data-tauri-drag-region");
        expect(titleBar).toContainElement(screen.getByRole("button", { name: "搜索管家消息" }));
        expect(titleBar).toContainElement(screen.getByRole("button", { name: "添加助手" }));
        expect(screen.queryByRole("button", { name: "总管家设置" })).toBeNull();
    });
    it("should open the schedule window from a footer button and flag tasks that need attention", async () => {
        mockInvokeHandler("get_platform", () => "windows");
        const onOpenSchedule = vi.fn();
        const { rerender } = render(<ButlerAppActions ready onOpenSettings={() => {}} onOpenSchedule={onOpenSchedule} />);
        fireEvent.click(await screen.findByRole("button", { name: "定时任务" }));
        expect(onOpenSchedule).toHaveBeenCalledOnce();
        expect(document.querySelector('[data-aipp-slot="butler-open-schedule-attention"]')).toBeNull();

        rerender(<ButlerAppActions ready onOpenSettings={() => {}} onOpenSchedule={onOpenSchedule} scheduleAttention />);
        expect(screen.getByRole("button", { name: "定时任务（有任务需要处理）" })).toBeInTheDocument();
        expect(document.querySelector('[data-aipp-slot="butler-open-schedule-attention"]')).toBeTruthy();
    });

    it("should offer the shared artifact quick panel in the footer actions", async () => {
        mockInvokeHandler("get_platform", () => "windows");
        mockInvokeHandler("get_artifacts_collection", () => []);
        render(<ButlerAppActions ready onOpenSettings={() => {}} />);
        fireEvent.click(await screen.findByRole("button", { name: "Artifact" }));
        expect(await screen.findByText("还没有保存的 Artifact")).toBeInTheDocument();
        expect(screen.getByRole("button", { name: /管理/ })).toBeInTheDocument();
    });

    it("should open settings and show a downloading update beside it in the contact list", async () => {
        const onOpenSettings = vi.fn();
        mockInvokeHandler("get_app_update_status", () => ({ revision: 1, version: "2.0", phase: "downloading" }));
        render(<ButlerContactList
            chief="总管家"
            contacts={[]}
            ready
            previews={[]}
            plugins={[]}
            error=""
            onRefresh={() => {}}
            onSelect={() => {}}
            onSearch={() => {}}
            onOpenSettings={onOpenSettings}
            onAssistantAction={() => {}}
            groups={[]}
            onSelectGroup={() => {}}
            onCreateGroup={() => {}}
            onDeleteGroup={() => {}}
            activity={{ visuals: new Map(), approvals: new Set(), error: "", acknowledge: undefined }}
        />);

        const settings = screen.getByRole("button", { name: "总管家设置" });
        const update = await screen.findByRole("button", { name: /正在下载/ });
        expect(settings.nextElementSibling).toBe(update);
        const search = screen.getByRole("button", { name: "搜索管家消息" });
        expect(settings.compareDocumentPosition(search) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
        expect(settings).not.toBeDisabled();

        fireEvent.click(settings);
        expect(onOpenSettings).toHaveBeenCalledOnce();
    });

    it("should keep an assistant with an unread reply in the work section until the reply is read", async () => {
        const onSelect = vi.fn();
        const list = (unread: boolean) => <ButlerContactList
            chief="总管家"
            contacts={[{ id: 8, name: "写作助手", assistant_type: 0 }]}
            ready
            previews={[]}
            plugins={[]}
            error=""
            onRefresh={() => {}}
            onSelect={onSelect}
            onSearch={() => {}}
            onOpenSettings={() => {}}
            onAssistantAction={() => {}}
            groups={[{
                id: 3,
                name: "协作群",
                members: [
                    { id: 1, assistant_id: 0, name: "总管家", conversation_id: 10, is_chief: true },
                    { id: 2, assistant_id: 8, name: "写作助手", conversation_id: 11, is_chief: false },
                ],
                last_message: null,
                updated_at: "2026-11-16T00:00:00Z",
                typing: [],
            }]}
            onSelectGroup={() => {}}
            onCreateGroup={() => {}}
            onDeleteGroup={() => {}}
            activity={{
                visuals: new Map([[0, { state: "alerting", label: "有未读消息" }], [8, unread
                    ? { state: "alerting", label: "有未读消息" }
                    : { state: "finished", label: "已完成" }]]),
                approvals: new Set(), unread: new Set(unread ? [8] : []), error: "", acknowledge: undefined,
            }}
        />;
        const { container, rerender } = render(list(true));

        const chiefAvatar = container.querySelector('[data-avatar-shape="aipp"]') as HTMLElement;
        expect(chiefAvatar).toHaveAttribute("data-avatar-state", "alerting");
        expect(chiefAvatar).toHaveStyle({ width: "50px", height: "50px" });
        expect(chiefAvatar.querySelector("svg")).toHaveAttribute("viewBox", "-12 -12 534 534");

        await waitFor(() => expect(container.querySelector('[data-aipp-slot="butler-group-avatar"]')).toBeTruthy());
        const groupAvatar = container.querySelector('[data-aipp-slot="butler-group-avatar"]') as HTMLElement;
        expect(groupAvatar).toHaveStyle({ width: "36px", height: "36px" });

        const contactButton = screen.getByRole("button", { name: /^写作助手/ });
        const contactAvatar = contactButton.querySelector('[data-avatar-shape="pebble"]') as HTMLElement;
        expect(contactButton.querySelectorAll('[aria-label="未读"]')).toHaveLength(1);
        expect(contactAvatar).toHaveAttribute("data-avatar-state", "alerting");
        expect(contactAvatar).toHaveStyle({ width: "36px", height: "36px" });
        expect(contactAvatar.querySelector("svg")).toHaveAttribute("viewBox", "-12 -12 534 534");
        const summary = container.querySelector('[data-aipp-slot="butler-active-summary"]');
        expect(summary).toHaveTextContent("1 位有未读回复");
        expect(summary).not.toHaveTextContent("工作中");
        expect(container.querySelector('[data-butler-active-id="assistant:8"]')).toContainElement(contactButton);
        expect(container.querySelector('[data-butler-sort-id="assistant:8"]')).toBeNull();

        fireEvent.click(contactButton);
        expect(onSelect).toHaveBeenCalledWith(expect.objectContaining({ id: 8 }));
        rerender(list(false));
        await waitFor(() => expect(container.querySelector('[data-aipp-slot="butler-active-section"]')).toBeNull());
        expect(container.querySelector('[data-butler-sort-id="assistant:8"]')).toHaveTextContent("写作助手");
    });

    it("should preview independent drafts for the chief, contact and group and restore their subtitles on clear", async () => {
        const drafts = createConversationDraftStore();
        render(<ConversationDraftContext.Provider value={drafts}>
            <ButlerContactList chief="总管家" mainConversationId="1" ready
                contacts={[{ id: 8, name: "写作助手", assistant_type: 0 }]}
                previews={[{ assistantId: 8, conversationId: 3, messageId: 4, preview: "上一条消息" }]}
                groups={[{ id: 3, name: "协作群", members: [], typing: [], last_message: null, updated_at: "" }]}
                plugins={[]} error="" activity={{ visuals: new Map(), approvals: new Set(), error: "", acknowledge: undefined }}
                onRefresh={vi.fn()} onSelect={vi.fn()} onSearch={vi.fn()} onOpenSettings={vi.fn()}
                onAssistantAction={vi.fn()} onSelectGroup={vi.fn()} onCreateGroup={vi.fn()} onDeleteGroup={vi.fn()} />
        </ConversationDraftContext.Provider>);
        const chief = screen.getByText("总管家").closest("button")!;
        const contact = (await screen.findByText("写作助手")).closest("button")!;
        const group = screen.getByText("协作群").closest("button")!;
        act(() => {
            drafts.set("1", "给总管家");
            drafts.set("3", "给联系人");
            drafts.set("butler-group-3", "发到群里");
        });
        expect(chief).toHaveTextContent("未发送草稿：给总管家");
        expect(contact).toHaveTextContent("未发送草稿：给联系人");
        expect(group).toHaveTextContent("未发送草稿：发到群里");
        act(() => {
            drafts.set("1", "");
            drafts.set("3", "");
            drafts.set("butler-group-3", "");
        });
        expect(chief).not.toHaveTextContent("未发送草稿");
        expect(contact).toHaveTextContent("上一条消息");
        expect(group).toHaveTextContent("尚无消息");
    });

    it("should pin active assistants and typing groups into the top summary and active section with quick jump", async () => {
        const onSelect = vi.fn();
        const onSelectGroup = vi.fn();
        const contacts = [
            { id: 8, name: "代码助手", assistant_type: 0 },
            { id: 9, name: "翻译助手", assistant_type: 0 },
        ];
        const group = {
            id: 3,
            name: "研发群",
            members: [
                { id: 1, assistant_id: 0, name: "总管家", conversation_id: 10, is_chief: true },
                { id: 2, assistant_id: 8, name: "代码助手", conversation_id: 11, is_chief: false },
            ],
            last_message: null,
            updated_at: "2026-11-16T00:00:00Z",
            typing: [2],
        };
        const list = (translationUnread: boolean) => <ButlerContactList
            chief="总管家"
            contacts={contacts}
            ready
            previews={[]}
            plugins={[]}
            error=""
            onRefresh={() => {}}
            onSelect={onSelect}
            onSearch={() => {}}
            onOpenSettings={() => {}}
            onAssistantAction={() => {}}
            groups={[group]}
            onSelectGroup={onSelectGroup}
            onCreateGroup={() => {}}
            onDeleteGroup={() => {}}
            activity={{
                visuals: new Map([[8, { state: "coding", label: "编程中" }]]),
                approvals: new Set(),
                unread: new Set(translationUnread ? [8, 9] : [8]),
                error: "",
                acknowledge: undefined,
            }}
        />;
        const { container, rerender } = render(list(false));

        const summary = container.querySelector('[data-aipp-slot="butler-active-summary"]') as HTMLElement;
        expect(summary).toBeTruthy();
        expect(summary).toHaveTextContent("2 位工作中");

        const activeSection = container.querySelector('[data-aipp-slot="butler-active-section"]') as HTMLElement;
        expect(activeSection).toBeTruthy();
        expect(activeSection.querySelector('[data-butler-active-id="assistant:8"]')).toBeTruthy();
        expect(activeSection.querySelector('[data-butler-active-id="group:3"]')).toBeTruthy();
        expect(activeSection.querySelector(".butler-avatar-ring")).toBeNull();

        // 活跃项只在顶部进行中区显示，不在下方排序区重复渲染；空闲项留在下方。
        expect(container.querySelector('[data-butler-sort-id="assistant:8"]')).toBeNull();
        expect(container.querySelector('[data-butler-sort-id="group:3"]')).toBeNull();
        await waitFor(() => expect(container.querySelector('[data-butler-sort-id="assistant:9"]')).toBeTruthy());

        // 干活且有未读时仍保留未读蓝点。
        const activeAssistantRow = activeSection.querySelector('[data-butler-active-id="assistant:8"]') as HTMLElement;
        expect(activeAssistantRow.querySelector('[aria-label="未读"]')).toBeTruthy();

        // 群头像里正在输入的成员同步进入动画态。
        const groupAvatar = activeSection.querySelector('[data-aipp-slot="butler-group-avatar"]') as HTMLElement;
        expect(groupAvatar.querySelector('[data-avatar-state="streaming"]')).toBeTruthy();

        // 点击顶部汇总条里的快速跳转小头像可直接切换。
        fireEvent.click(screen.getByRole("button", { name: "切换到 代码助手" }));
        expect(onSelect).toHaveBeenCalledWith(contacts[0]);
        fireEvent.click(screen.getByRole("button", { name: "切换到 研发群" }));
        expect(onSelectGroup).toHaveBeenCalledWith(group);

        // 工作区已有联系人时，新未读行和快捷头像在计数更新的同一次渲染中可见。
        rerender(list(true));
        expect(summary).toHaveTextContent("2 位工作中 · 1 位有未读回复");
        const unreadRow = activeSection.querySelector<HTMLElement>('[data-butler-active-id="assistant:9"]');
        expect(unreadRow).toBeVisible();
        expect(unreadRow).toHaveTextContent("翻译助手");
        const shortcut = screen.getByRole("button", { name: "切换到 翻译助手" });
        expect(shortcut).toBeVisible();
        fireEvent.click(shortcut);
        expect(onSelect).toHaveBeenLastCalledWith(contacts[1]);
        rerender(list(false));
        expect(activeSection).not.toContainElement(unreadRow);
        expect(summary).not.toHaveTextContent("未读回复");
    });
});
