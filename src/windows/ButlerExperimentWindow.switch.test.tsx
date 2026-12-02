import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import ButlerExperimentWindow from "./ButlerExperimentWindow";

vi.mock("@tauri-apps/api/core", async () => ({ ...(await import("@/__tests__/mocks/tauri")), isTauri: () => false }));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
    getCurrentWebviewWindow: () => ({ label: "butler_experiment", listen: async () => () => {} }),
}));
vi.mock("@/services/PluginRuntime", () => ({ pluginRuntime: { loadPlugins: async () => [] } }));
vi.mock("@/components/ConversationUI", () => ({
    default: ({ conversationId }: { conversationId: string }) => <output aria-label="聊天视图">{conversationId}</output>,
}));
vi.mock("@/components/butler/ButlerGroupChat", () => ({
    default: ({ groupId }: { groupId: number }) => <output aria-label="群聊视图">{groupId}</output>,
}));

afterEach(() => vi.unstubAllGlobals());

beforeEach(() => {
    const storage = new Map<string, string>();
    vi.stubGlobal("localStorage", { getItem: (key: string) => storage.get(key) ?? null,
        setItem: (key: string, value: string) => storage.set(key, value), removeItem: (key: string) => storage.delete(key) });
    for (const command of ["list_butler_groups", "list_butler_contact_previews", "list_butler_contact_activity",
        "list_scheduled_tasks", "list_butler_contact_task_questions", "get_all_feature_config", "get_enabled_plugins",
        "list_presented_agent_permissions", "list_pending_operation_permissions", "list_acp_elicitation_requests",
        "list_pending_approval_conversations", "vault_list_input_requests", "vault_list_use_requests",
        "get_mcp_tool_calls_by_conversation", "list_recoverable_butler_questions"]) {
        mockInvokeHandler(command, () => []);
    }
    mockInvokeHandler("get_assistants", () => [{ id: 2, name: "测试联系人", assistant_type: 4 }]);
    mockInvokeHandler("load_butler_main_conversation", () => ({ conversation: { id: 10 }, tasks: [] }));
    mockInvokeHandler("open_butler_contact", () => 20);
    mockInvokeHandler("take_notification_destination", () => null);
    mockInvokeHandler("get_platform", () => "windows");
});

it("在联系人列表中切换和返回时保留同一个聊天视图", async () => {
    render(<ButlerExperimentWindow />);
    const main = await screen.findByText("10", { selector: "output" });
    fireEvent.click(await screen.findByRole("button", { name: /测试联系人/ }));
    expect(await screen.findByText("20", { selector: "output" })).toBe(main);
    fireEvent.click(screen.getByRole("button", { name: "总管家" }));
    expect(await screen.findByText("10", { selector: "output" })).toBe(main);
});

it("从群聊切到联系人时保留群聊直到目标私聊就绪", async () => {
    const group = { id: 7, name: "测试小组", members: [], typing: [], last_message: null };
    mockInvokeHandler("list_butler_groups", () => [group]);
    let openContact!: (id: number) => void;
    mockInvokeHandler("open_butler_contact", () => new Promise<number>(resolve => { openContact = resolve; }));
    render(<ButlerExperimentWindow />);
    fireEvent.click(await screen.findByRole("button", { name: /^测试小组/ }));
    const groupView = await screen.findByLabelText("群聊视图");
    fireEvent.click(screen.getByRole("button", { name: /^测试联系人/ }));
    expect(groupView).toBeInTheDocument();
    expect(screen.queryByLabelText("聊天视图")).toBeNull();
    await act(async () => openContact(20));
    expect(await screen.findByLabelText("聊天视图")).toHaveTextContent("20");
});
