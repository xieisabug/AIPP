import { afterEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import type { LoadedPlugin } from "@/services/PluginRuntime";
import type { ButlerGroupMessage } from "@/data/ButlerGroup";
import { GroupAppComposer, GroupAppMessageFooter, GroupAppsProvider, GroupReceiptCounts } from "./groupApps";

afterEach(() => { cleanup(); clearAllMockHandlers(); });

const message: ButlerGroupMessage = {
    group_id: 7, seq: 3, message_uid: "msg-3", kind: "message", body: "活动公告",
    sender_member: null, sender_assistant: null, sender_name: "我", reply_to: null,
    created_at: "2026-12-04 12:00:00", source_conversation_id: null, source_message_id: null,
};

it("dispatches a plugin-defined composer command and renders its custom card with the referenced record", async () => {
    const onCommand = vi.fn();
    const renderView = vi.fn(() => <span>活动详情</span>);
    const plugin = {
        pluginId: 42, code: "events", instance: { onCommand, renderView },
        contributions: {
            actions: [{ id: "create", title: "发起活动", command: "open-event-form", location: "group.composer-actions" }],
            views: [{ id: "event", title: "活动", location: "group.card" }],
        },
    } as unknown as LoadedPlugin;
    const entries = [
        { collection: "@customCards", key: "card", seq: 3, messageUid: "msg-3", data: {cardType: "event", collection: "events", key: "abc"} },
        { collection: "events", key: "abc", seq: null, messageUid: null, data: {phase: "open"} },
    ];
    mockInvokeHandler("list_group_apps", () => [{ id: 42, code: "events", enabled: true, app: { title: "活动" }, records: entries }]);
    render(<GroupAppsProvider groupId={7} plugins={[plugin]}><GroupAppComposer members={[]} /><GroupAppMessageFooter message={message}/></GroupAppsProvider>);
    fireEvent.click(await screen.findByRole("button", { name: "发起活动" }));
    await waitFor(() => expect(onCommand).toHaveBeenCalledWith("open-event-form", expect.objectContaining({groupId: 7})));
    expect(await screen.findByText("活动详情")).toBeInTheDocument();
    expect(renderView).toHaveBeenCalledWith("event", expect.objectContaining({
        cardType: "event", messageUid: "msg-3", records: expect.arrayContaining([expect.objectContaining({collection:"events", data:{phase:"open"}})]),
    }));
});

it("opens a message's original audience from its read count", async () => {
    mockInvokeHandler("list_group_apps", () => [{ id: 9, code: "reads", enabled: true, app: { title: "已读", receipts: "查看已读" }, records: [] }]);
    mockInvokeHandler("group_app_action", (args) => {
        const action = args?.action as { type: string; seqs?: number[]; seq?: number };
        if (action.type === "receiptTotals") {
            expect(action.seqs).toEqual([3]);
            return {3:[1,2]};
        }
        expect(action).toEqual({type:"receipts",seq:3});
        return [{name:"研发",confirmed:true},{name:"测试",confirmed:false}];
    });
    render(<GroupAppsProvider groupId={7}><GroupReceiptCounts messages={[message]}><GroupAppMessageFooter message={message}/></GroupReceiptCounts></GroupAppsProvider>);
    fireEvent.click(await screen.findByRole("button",{name:"已读 1/2"}));
    expect(await screen.findByText("研发")).toBeInTheDocument();
    expect(screen.getByRole("heading",{name:"未确认已读 · 1"})).toBeInTheDocument();
    expect(screen.getByText("测试")).toBeInTheDocument();
});
