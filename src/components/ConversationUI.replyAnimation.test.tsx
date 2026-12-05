import { act, render, screen } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { expect, it, vi } from "vitest";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import ConversationUI from "./ConversationUI";
import { playButlerBubbleAnimation } from "./conversation/butlerBubbleAnimation";

vi.mock("@tauri-apps/api/core", async () => ({ ...(await import("@/__tests__/mocks/tauri")), isTauri: () => false }));
vi.mock("@/contexts/AntiLeakageContext", () => ({ useAntiLeakage: () => ({ resetReveal: vi.fn() }) }));
vi.mock("./conversation/InputArea", () => ({ default: () => null }));
vi.mock("./conversation/butlerBubbleAnimation", async original => ({
    ...(await original<typeof import("./conversation/butlerBubbleAnimation")>()),
    playButlerBubbleAnimation: vi.fn(() => () => {}),
}));

it("should animate only the new reply when switching away from a streaming Butler contact", async () => {
    for (const command of ["list_butler_interactions", "list_butler_peer_posts", "list_queued_conversation_messages",
        "get_mcp_tool_calls_by_conversation", "get_conversation_loaded_mcp_tools", "get_todos", "list_conversation_artifacts"]) {
        mockInvokeHandler(command, () => []);
    }
    mockInvokeHandler("get_assistant", () => ({ assistant: { assistant_type: 0 }, model: [] }));
    mockInvokeHandler("get_platform", () => "windows");
    mockInvokeHandler("get_selected_text_api", () => "");
    mockInvokeHandler("get_acp_session_state", () => null);
    mockInvokeHandler("get_shine_state", () => ({ primary_target: { target_type: "none" } }));

    const source = 20;
    const target = 21;
    const row = (conversation_id: number, id: number, message_type: string, content: string) => ({
        conversation_id, id, message_type, content, created_time: new Date(id), finish_time: new Date(id),
    });
    const targetHistory = [
        row(target, 31, "user", "历史问题"),
        row(target, 32, "response", "读过的回复"),
    ];
    mockInvokeHandler("get_conversation_with_messages", args => ({
        conversation: { id: args?.conversationId, conversation_kind: "butler_contact", assistant_id: 2 },
        messages: args?.conversationId === target ? targetHistory : [row(source, 30, "user", "正在处理的问题")],
    }));
    let resolveTargetRuntime!: () => void;
    const targetRuntimeReady = new Promise<void>(resolve => { resolveTargetRuntime = resolve; });
    mockInvokeHandler("get_conversation_runtime_state", async args => {
        if (args?.conversationId === target) await targetRuntimeReady;
        return { conversation_id: args?.conversationId, is_running: args?.conversationId === source, epoch: 1, revision: 1 };
    });

    const props = { windowLabel: "butler_experiment", onChangeConversationId: vi.fn(), pluginList: [], hideHeader: true, hideSidebar: true };
    const view = render(<ConversationUI {...props} conversationId={String(source)} />);
    await screen.findByText("正在处理的问题");
    await act(() => emit(`conversation_event_${source}`, { type: "message_update", data: {
        conversation_id: source, message_id: 33, message_type: "response", content: "正在回复", is_done: false,
    } }));

    view.rerender(<ConversationUI {...props} conversationId={String(target)} />);
    expect(screen.queryByText("投递中")).not.toBeInTheDocument();
    await screen.findByText("历史问题");
    expect(screen.queryByText("投递中")).not.toBeInTheDocument();
    expect(screen.getByText("读过的回复")).toBeInTheDocument();
    await act(async () => resolveTargetRuntime());
    expect(screen.queryByText("投递中")).not.toBeInTheDocument();
    expect(playButlerBubbleAnimation).not.toHaveBeenCalled();

    for (const message of [row(target, 34, "user", "新问题"), row(target, 35, "response", "刚收到的回复")]) {
        await act(() => emit(`conversation_event_${target}`, { type: "message_add", data: {
            message, message_id: message.id, message_type: message.message_type,
        } }));
    }
    await screen.findByText("刚收到的回复");
    expect(vi.mocked(playButlerBubbleAnimation).mock.calls.map(([bubble]) => bubble.dataset.bubbleEntryId)).toEqual(["35"]);
});
