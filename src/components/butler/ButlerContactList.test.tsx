import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import ButlerContactList, { ButlerAppActions } from "./ButlerContactList";
import type { ContactVisual } from "@/components/avatar/contactActivity";
import { __resetPlatformCacheForTests } from "@/hooks/use-platform";
import { ConversationDraftContext, createConversationDraftStore } from "@/hooks/useConversationDraft";

import { mockInvokeHandler } from "@/__tests__/mocks/tauri";

describe("ButlerContactList", () => {
    beforeEach(() => {
        __resetPlatformCacheForTests();
        const storage = new Map<string, string>();
        vi.stubGlobal("localStorage", { getItem: (key: string) => storage.get(key) ?? null,
            setItem: (key: string, value: string) => storage.set(key, value), removeItem: (key: string) => storage.delete(key) });
        mockInvokeHandler("get_butler_contact_folders", () => ({ folders: [], stars: [] }));
        mockInvokeHandler("list_pending_approval_conversations", () => []);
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

    it("should show a downloading update beside settings in the desktop rail footer", async () => {
        mockInvokeHandler("get_platform", () => "windows");
        mockInvokeHandler("get_app_update_status", () => ({ revision: 1, version: "2.0", phase: "downloading" }));
        const onOpenSettings = vi.fn();
        render(<ButlerAppActions ready onOpenSettings={onOpenSettings} />);

        const update = await screen.findByRole("button", { name: /正在下载/ });
        const settings = screen.getByRole("button", { name: "总管家设置" });
        expect(settings.nextElementSibling).toBe(update);
        fireEvent.click(settings);
        expect(onOpenSettings).toHaveBeenCalledOnce();
    });

    it("should keep settings before search and hide update progress when the platform is unknown", async () => {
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

        // 等待平台查询和后续 effect 完成，避免只检查首帧。
        await act(async () => {});
        const settings = screen.getByRole("button", { name: "总管家设置" });
        expect(settings).toBeEnabled();
        expect(screen.queryByRole("button", { name: /正在下载/ })).toBeNull();
        const search = screen.getByRole("button", { name: "搜索管家消息" });
        expect(settings.compareDocumentPosition(search) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

        fireEvent.click(settings);
        expect(onOpenSettings).toHaveBeenCalledOnce();
    });

    it("should keep an assistant with an unread reply in the work section until the reply is read", async () => {
        const onSelect = vi.fn();
        const list = (unread: boolean) => <ButlerContactList
            chief="总管家"
            contacts={[{ id: 8, name: "写作助手", assistant_type: 0 }]}
            ready
            previews={[{ assistantId: 8, conversationId: 8, messageId: 9, replyId: 9, preview: "写完了" }]}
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

        fireEvent.click(screen.getByRole("button", { name: "群聊" }));
        await waitFor(() => expect(container.querySelector('[data-aipp-slot="butler-group-avatar"]')).toBeTruthy());
        const groupAvatar = container.querySelector('[data-aipp-slot="butler-group-avatar"]') as HTMLElement;
        expect(groupAvatar).toHaveStyle({ width: "36px", height: "36px" });

        fireEvent.click(screen.getByRole("button", { name: "助手" }));
        const contactButton = await screen.findByRole("button", { name: /^写作助手/ });
        const contactAvatar = contactButton.querySelector('[data-avatar-shape="pebble"]') as HTMLElement;
        expect(contactButton.querySelectorAll('[aria-label="未读"]')).toHaveLength(1);
        expect(contactAvatar).toHaveAttribute("data-avatar-state", "alerting");
        expect(contactAvatar).toHaveStyle({ width: "36px", height: "36px" });
        expect(contactAvatar.querySelector("svg")).toHaveAttribute("viewBox", "-12 -12 534 534");
        const summary = container.querySelector('[data-aipp-slot="butler-active-summary"]');
        expect(summary).toHaveTextContent("1 已完成");
        expect(summary).not.toHaveTextContent("工作中");
        expect(container.querySelector('[data-butler-active-id="assistant:8"]')).toHaveTextContent("已完成");
        expect(container.querySelector('[data-butler-sort-id="assistant:8"]')).toContainElement(contactButton);

        fireEvent.click(contactButton);
        expect(onSelect).toHaveBeenCalledWith(expect.objectContaining({ id: 8 }));
        rerender(list(false));
        await waitFor(() => expect(container.querySelector('[data-aipp-slot="butler-active-section"]')).toBeNull());
        expect(container.querySelector('[data-butler-sort-id="assistant:8"]')).toHaveTextContent("写作助手");
    });

    it("opens an unread reply immediately and moves the existing contact from the completed shortcut", async () => {
        const acknowledge = vi.fn();
        function List() {
            const [selected, setSelected] = useState<number>();
            return <ButlerContactList chief="总管家" ready selected={selected}
                contacts={[{ id: 8, name: "写作助手", assistant_type: 0 }]}
                previews={[{ assistantId: 8, conversationId: 11, messageId: 4, replyId: 4, preview: "完成稿" }]}
                groups={[]} plugins={[]} error="" onRefresh={vi.fn()} onSelect={assistant => setSelected(assistant?.id)}
                onSearch={vi.fn()} onOpenSettings={vi.fn()} onAssistantAction={vi.fn()}
                onSelectGroup={vi.fn()} onCreateGroup={vi.fn()} onDeleteGroup={vi.fn()}
                activity={{ visuals: new Map(), approvals: new Set(), unread: new Set(selected ? [] : [8]), error: "", acknowledge }}/>;
        }
        render(<List />);
        const source = screen.getByRole("button", { name: "切换到 写作助手" });
        const contact = await screen.findByRole("button", { name: /^写作助手/ });
        const row = contact.closest<HTMLElement>("[data-butler-sort-id]")!;
        const directory = row.closest<HTMLElement>("[data-contact-directory]")!;
        source.getBoundingClientRect = () => new DOMRect(12, 202, 240, 36);
        directory.getBoundingClientRect = () => new DOMRect(8, source.isConnected ? 248 : 170, 248, 500);
        contact.getBoundingClientRect = () => new DOMRect(8, 355, 248, 50);
        const move = { cancel: vi.fn(), onfinish: vi.fn() };
        contact.animate = vi.fn(() => move as unknown as Animation);
        directory.animate = vi.fn(() => ({ cancel: vi.fn() }) as unknown as Animation);
        for (const child of contact.querySelectorAll("span")) {
            child.animate = vi.fn(() => ({ cancel: vi.fn() }) as unknown as Animation);
        }

        fireEvent.click(source);
        expect(acknowledge).toHaveBeenCalledExactlyOnceWith(8);
        expect(contact).toHaveAttribute("aria-pressed", "true");
        expect(source).not.toBeInTheDocument();
        expect(row).toHaveAttribute("data-contact-flight");
        // 起点中心 220，目标中心 380，目录还要上移 78。
        expect(contact.animate).toHaveBeenCalledWith([
            expect.objectContaining({ transform: "translate(4px, -238px)" }),
            expect.objectContaining({ transform: "translate(0, 0)" }),
        ], expect.anything());
        move.onfinish();
        expect(row).not.toHaveAttribute("data-contact-flight");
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

        act(() => {
            drafts.set("1", "给总管家");
            drafts.set("3", "给联系人");
            drafts.set("butler-group-3", "发到群里");
        });
        expect(chief).toHaveTextContent("未发送草稿：给总管家");
        expect(contact).toHaveTextContent("未发送草稿：给联系人");
        fireEvent.click(screen.getByRole("button", { name: "群聊" }));
        const group = (await screen.findByText("协作群")).closest("button")!;
        expect(group).toHaveTextContent("未发送草稿：发到群里");
        act(() => {
            drafts.set("1", "");
            drafts.set("3", "");
            drafts.set("butler-group-3", "");
        });
        expect(chief).not.toHaveTextContent("未发送草稿");
        fireEvent.click(screen.getByRole("button", { name: "助手" }));
        expect((await screen.findByText("写作助手")).closest("button")).toHaveTextContent("上一条消息");
        expect(group).toHaveTextContent("尚无消息");
    });

    function workList(visual: ContactVisual, previews: React.ComponentProps<typeof ButlerContactList>["previews"], selected?: number) {
        const unread = previews.some(row => row.unread) ? new Set([2]) : new Set<number>();
        return <ButlerContactList chief="总管家" ready focused selected={selected}
            contacts={["开发", "写作", "运维"].map((name, index) => ({ name, id: index + 1, assistant_type: 0 }))}
            groups={[]} plugins={[]} previews={previews} error="" onRefresh={vi.fn()} onSelect={vi.fn()}
            onSearch={vi.fn()} onOpenSettings={vi.fn()} onAssistantAction={vi.fn()}
            onSelectGroup={vi.fn()} onCreateGroup={vi.fn()} onDeleteGroup={vi.fn()}
            activity={{ visuals: new Map<number, ContactVisual>([[1, { state: "coding", label: "编程中" }], [2, visual]]),
                approvals: new Set([3]), unread, error: "", acknowledge: undefined }}/>;
    }

    it("should keep the working row mounted until the final reply arrives and move it below approvals", async () => {
        localStorage.setItem("butler-work-expanded", "true");
        const previews = [{ assistantId: 2, conversationId: 12, messageId: 4, replyId: 4, unread: false, preview: "旧回复" }];
        const finished = { state: "finished", label: "已完成", completion: true } as const;
        const { container, rerender } = render(workList({ state: "streaming", label: "回复中" }, previews));
        const rows = () => Array.from(container.querySelectorAll("[data-butler-active-id]"));
        const [approval, coding, writing] = rows();
        expect(writing).toHaveTextContent("写作工作中");
        rerender(workList(finished, previews));
        expect(rows()[2]).toBe(writing);
        expect(writing).not.toHaveTextContent("已完成");
        rerender(workList(finished, [{ ...previews[0], unread: true, replyId: 5, messageId: 5 }]));
        expect(rows()[0]).toBe(approval);
        expect(rows()[1]).toBe(writing);
        expect(rows()[2]).toBe(coding);
        await waitFor(() => expect(writing).toHaveTextContent(/^写作已完成$/));
        rerender(workList(finished, [{ ...previews[0], replyId: 5, messageId: 5 }], 2));
        expect(writing).not.toBeInTheDocument();
    });

    it("should release a held row if refreshed previews have no unread final reply", () => {
        localStorage.setItem("butler-work-expanded", "true");
        const previews = [{ assistantId: 2, conversationId: 12, messageId: 4, preview: "进度" }];
        const finished = { state: "celebrate", label: "全部完成", completion: true } as const;
        const { rerender } = render(workList({ state: "celebrate", label: "正在做最后检查" }, previews));
        const row = screen.getByRole("button", { name: "切换到 写作" });
        rerender(workList(finished, previews));
        expect(row).toHaveTextContent("工作中");
        rerender(workList(finished, [{ ...previews[0], unread: true }]));
        expect(row).not.toBeInTheDocument();
    });

    it("工作出错后保留原行，收起列表和头像动画结束后仍可点击查看", async () => {
        localStorage.setItem("butler-work-expanded", "true");
        const { container, rerender } = render(workList({ state: "working", label: "工作中" }, []));
        const row = screen.getByRole("button", { name: "切换到 写作" });
        rerender(workList({ state: "failed", label: "执行出错", failure: true }, []));
        await waitFor(() => expect(row).toHaveTextContent(/^写作执行出错$/));
        fireEvent.click(screen.getByTitle("收起工作中的会话"));
        const view = workList({ state: "idle", label: "执行出错", failure: true },
            [{ assistantId: 2, conversationId: 12, messageId: 6, replyId: 5, unread: true, preview: "旧回复" }]);
        const acknowledge = vi.fn();
        const onSelect = vi.fn();
        rerender(<ButlerContactList {...view.props} onSelect={onSelect} activity={{ ...view.props.activity, acknowledge }} />);
        const summary = container.querySelector('[data-aipp-slot="butler-active-summary"]')!;
        expect(summary).toHaveTextContent("1 出错");
        expect(summary).not.toHaveTextContent("已完成");
        expect(summary.querySelectorAll("[data-butler-active-id]")[1]).toBe(row);
        expect(row).toHaveTextContent("执行出错");
        fireEvent.click(row);
        expect(acknowledge).toHaveBeenCalledWith(2);
        expect(onSelect).toHaveBeenCalledWith(expect.objectContaining({ id: 2 }));
        rerender(workList({ state: "idle", label: "" }, [], 2));
        expect(row).not.toBeInTheDocument();
    });

    it.each(["blocked", "idle"] as const)("should not retain a working row after %s", state => {
        localStorage.setItem("butler-work-expanded", "true");
        const { rerender } = render(workList({ state: "working", label: "执行中" }, []));
        const row = screen.getByRole("button", { name: "切换到 写作" });
        rerender(workList({ state, label: "" }, []));
        expect(row).not.toBeInTheDocument();
    });

    it("should keep approvals and final replies above working rows when collapsing and switching tabs", async () => {
        const onSelectGroup = vi.fn();
        const list = (waiting: boolean) => <ButlerContactList chief="总管家" ready
            contacts={["开发", "编导", "测试", "其他"].map((name, id) => ({ name, id: id + 1, assistant_type: 0 }))}
            plugins={[]} error="" onRefresh={vi.fn()} onSelect={vi.fn()} onAssistantAction={vi.fn()}
            onSearch={vi.fn()} onOpenSettings={vi.fn()} onSelectGroup={onSelectGroup} onCreateGroup={vi.fn()} onDeleteGroup={vi.fn()}
            previews={[{ assistantId: 2, conversationId: 2, messageId: 4, replyId: 4, preview: "分镜" }]}
            activity={{ visuals: new Map([[1, { state: "coding", label: "编程中" }]]), approvals: new Set([3]),
                unread: new Set([2, 4]), error: "", acknowledge: undefined }}
            groups={[{ id: 1, name: "研发群", members: [], typing: [], last_message: null, updated_at: "", waiting_answer: waiting }]}/>;
        const { container, rerender } = render(list(false));
        const active = () => Array.from(container.querySelectorAll("[data-butler-active-id]"), el => el.getAttribute("data-butler-active-id"));
        expect(active()).toEqual(["assistant:3", "assistant:2"]);
        fireEvent.click(screen.getByTitle("展开工作中的会话"));
        expect(active()).toEqual(["assistant:3", "assistant:2", "assistant:1"]);
        fireEvent.click(screen.getByTitle("收起工作中的会话"));
        expect(active()).toEqual(["assistant:3", "assistant:2"]);
        await waitFor(() => expect(container.querySelector('[data-butler-sort-id="assistant:1"]')).toBeTruthy());
        expect(container.querySelector('[data-butler-sort-id="assistant:4"] [aria-label="未读"]')).toBeTruthy();
        rerender(list(true));
        fireEvent.click(screen.getByRole("button", { name: "切换到 研发群" }));
        expect(onSelectGroup).toHaveBeenCalledOnce();
        await waitFor(() => expect(screen.getByRole("button", { name: "群聊" })).toHaveAttribute("aria-pressed", "true"));
        expect(active()).toContain("group:1");
    });

    it("debounces pointer hover prefetch and cancels when pointer leaves quickly", async () => {
        const onPrefetch = vi.fn();
        render(<ButlerContactList chief="总管家" ready
            contacts={[
                { id: 1, name: "助手A", assistant_type: 0 },
                { id: 2, name: "助手B", assistant_type: 0 },
            ]}
            previews={[]} groups={[]} plugins={[]} error=""
            onRefresh={vi.fn()} onSelect={vi.fn()} onPrefetch={onPrefetch}
            onSearch={vi.fn()} onOpenSettings={vi.fn()} onAssistantAction={vi.fn()}
            onSelectGroup={vi.fn()} onCreateGroup={vi.fn()} onDeleteGroup={vi.fn()}
            activity={{ visuals: new Map(), approvals: new Set(), error: "", acknowledge: undefined }} />);

        const btnA = await screen.findByRole("button", { name: /^助手A/ });
        const btnB = await screen.findByRole("button", { name: /^助手B/ });

        vi.useFakeTimers();
        try {
            // Fast pointer sweep across A -> leave cancels A's pending prefetch.
            fireEvent.pointerEnter(btnA);
            act(() => { vi.advanceTimersByTime(100); });
            fireEvent.pointerLeave(btnA);
            act(() => { vi.advanceTimersByTime(300); });
            expect(onPrefetch).not.toHaveBeenCalled();

            // Resting on B for 200ms fires prefetch once.
            fireEvent.pointerEnter(btnB);
            act(() => { vi.advanceTimersByTime(200); });
            expect(onPrefetch).toHaveBeenCalledTimes(1);
            expect(onPrefetch).toHaveBeenCalledWith(expect.objectContaining({ id: 2 }));

            // PointerDown fires immediately without waiting for hover debounce.
            fireEvent.pointerDown(btnA);
            expect(onPrefetch).toHaveBeenCalledTimes(2);
            expect(onPrefetch).toHaveBeenLastCalledWith(expect.objectContaining({ id: 1 }));
        } finally {
            vi.useRealTimers();
        }
    });
});
