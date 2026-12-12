import type { ReactNode } from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import AssistantConfig from "./AssistantConfig";
import { buildAssistantFormValues, buildAssistantSaveDetail } from "./assistant/assistantEditorModel";
import type { AssistantDetail } from "@/data/Assistant";
import type { LoadedPlugin } from "@/services/PluginRuntime";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { requestConfigLeave } from "@/lib/configLeaveGuard";

vi.mock("@/components/common", () => ({
    ConfigPageLayout: ({ sidebar, content }: { sidebar: ReactNode; content: ReactNode }) => <>{sidebar}{content}</>,
    SidebarList: ({ children }: { children: ReactNode }) => <>{children}</>,
    ListItemButton: ({ children, onClick }: { children: ReactNode; onClick: () => void }) => <button onClick={onClick}>{children}</button>,
    EmptyState: () => <div>empty</div>,
    ConfigPageLoading: () => <div>loading</div>,
}));
vi.mock("./AddAssistantDialog", () => ({ default: () => null }));
vi.mock("./assistant/AssistantDialogs", () => ({ AssistantDialogs: () => null }));
vi.mock("@/hooks/use-platform", () => ({ useIsMobilePlatform: () => false, usePlatform: () => "windows" }));
vi.mock("./AssistantMCPFieldDisplay", () => ({ default: () => <span>MCP</span> }));
vi.mock("./AssistantSkillsFieldDisplay", () => ({ default: () => <span>Skills</span> }));
vi.mock("./AssistantWorkspaceFieldDisplay", () => ({ default: () => <span>Workspace</span> }));
// A plugin with async settings makes the gap between detail and form loading observable.
const plugins = [{ pluginId: 1, code: "test", name: "test", pluginType: [],
    contributions: { assistantFormFields: [
        { key: "enabled", label: "启用插件", type: "checkbox", defaultValue: false },
        { key: "role", label: "注入角色", type: "select", defaultValue: "system",
            options: [{ value: "system", label: "System" }, { value: "user", label: "User" }] },
    ] },
}] as unknown as LoadedPlugin[];
const detail = (id: number): AssistantDetail => ({
    assistant: { id, name: "assistant-" + id, assistant_type: 0, description: null, is_addition: false, created_time: "now" },
    prompts: [{ id, assistant_id: id, prompt: "prompt-" + id, created_time: "now" }],
    model: [{ id, assistant_id: id, model_code: id === 1 ? "test" : "", provider_id: id === 1 ? 1 : 0, alias: "" }],
    model_configs: Object.entries({ ...(id === 1 ? { tool_review_mode: ["auto_model", "string"] } : {}), dynamic_mcp_loading_enabled: ["true", "boolean"], max_tokens: ["32000", "number"], reasoning_effort: [id === 1 ? "medium" : "", "string"], stream: ["true", "boolean"], temperature: ["", "float"], top_p: ["", "float"], use_native_toolcall: ["true", "boolean"] }).map(([name, [value, value_type]], index) => ({ id: index, assistant_id: id, assistant_model_id: id, name, value, value_type })),
    prompt_params: [], mcp_configs: [], mcp_tool_configs: [],
});
describe("AssistantConfig real form initialization", () => {
    afterEach(() => { clearAllMockHandlers(); vi.clearAllMocks(); });
    it("should preserve inherited agent review when saving unrelated edits and persist an explicit manual choice", () => {
        const agent = detail(2);
        agent.assistant.assistant_type = 4;
        const values = buildAssistantFormValues(agent, [], {});
        const save = (edits: Record<string, string>) => buildAssistantSaveDetail(agent, { ...values, ...edits }, [])
            .model_configs.find(c => c.name === "tool_review_mode");
        expect(save({ prompt: "updated" })).toBeUndefined();
        expect(save({ tool_review_mode: "off" })?.value).toBe("off");
    });
    it("mounts secondary settings on first use and drops the previous assistant's panels when switching", async () => {
        mockInvokeHandler("get_assistants", () => [detail(1).assistant, detail(2).assistant]);
        mockInvokeHandler("get_assistant", args => detail(Number(args?.assistantId)));
        mockInvokeHandler("get_filtered_models_for_select", () => []);
        render(<AssistantConfig pluginList={[]} navigateTo={() => undefined} />);
        await screen.findByDisplayValue("prompt-1");
        expect(screen.queryByText("Skills")).toBeNull();
        expect(screen.queryByText("Workspace")).toBeNull();
        fireEvent.mouseDown(screen.getByRole("tab", { name: /能力与工具/ }), { button: 0 });
        const skills = await screen.findByText("Skills");
        fireEvent.mouseDown(screen.getByRole("tab", { name: /权限与工作区/ }), { button: 0 });
        expect(await screen.findByText("Workspace")).toBeVisible();
        expect(skills).toBeInTheDocument();
        fireEvent.click(screen.getByRole("button", { name: "assistant-2" }));
        await screen.findByDisplayValue("prompt-2");
        expect(screen.getByRole("tab", { name: /角色与模型/ })).toHaveAttribute("aria-selected", "true");
        expect(screen.queryByText("Skills")).toBeNull();
        expect(screen.queryByText("Workspace")).toBeNull();
    });
    it("should remain clean when opening and expanding an untouched assistant", async () => {
        mockInvokeHandler("get_assistants", () => [detail(1).assistant, detail(2).assistant]);
        const readDetail = vi.fn((args?: Record<string, unknown>) => detail(Number(args?.assistantId)));
        mockInvokeHandler("get_assistant", readDetail);
        let resolvePlugin!: (value: unknown[]) => void;
        const pendingPlugin = new Promise<unknown[]>(resolve => { resolvePlugin = resolve; });
        mockInvokeHandler("get_plugin_assistant_configs", args => Number(args?.assistantId) === 2 ? pendingPlugin : []);
        const readFeatures = vi.fn(() => [{ id: 1, feature_code: "experimental", key: "dynamic_mcp_loading_enabled", value: "true" }]);
        mockInvokeHandler("get_all_feature_config", readFeatures);
        mockInvokeHandler("get_filtered_models_for_select", () => [{ id: 1, name: "Test", code: "test", llm_provider_id: 1 }]);
        render(<AssistantConfig pluginList={plugins} navigateTo={() => undefined} />);
        await screen.findByRole("tab", { name: /参数与高级/ });
        await act(async () => { await new Promise(resolve => setTimeout(resolve, 100)); });
        expect(screen.queryByText("未保存")).toBeNull();
        fireEvent.mouseDown(screen.getByRole("tab", { name: /参数与高级/ }), { button: 0 });
        fireEvent.mouseDown(screen.getByRole("tab", { name: /权限与工作区/ }), { button: 0 });
        const card = screen.getByRole("heading", { name: "assistant-1" }).closest("[data-aipp-config-section]");
        const tab = screen.getByRole("tab", { name: /参数与高级/ });
        expect(readFeatures).toHaveBeenCalledOnce();
        fireEvent.click(screen.getByRole("button", { name: "assistant-2" }));
        await waitFor(() => expect(card).toHaveAttribute("aria-busy", "true"));
        expect(card).toHaveAttribute("inert");
        expect(tab).toBeVisible();
        expect(screen.queryByText("正在加载助手配置…")).toBeNull();
        expect(screen.getByDisplayValue("prompt-1")).toBeInTheDocument();
        fireEvent.click(screen.getByRole("button", { name: "assistant-2" }));
        expect(readDetail).toHaveBeenCalledTimes(2);
        await act(async () => { resolvePlugin([]); });
        expect(card).not.toHaveAttribute("inert");
        expect(screen.getByRole("heading", { name: "assistant-2" })).toBeVisible();
        await screen.findByRole("button", { name: /编辑资料与形象/ });
        fireEvent.mouseDown(screen.getByRole("tab", { name: /权限与工作区/ }), { button: 0 });
        expect(screen.getByText("人工审核")).toBeInTheDocument();
        await act(async () => { await new Promise(resolve => setTimeout(resolve, 100)); });
        const proceed = vi.fn();
        act(() => { requestConfigLeave(proceed); });
        expect(proceed).toHaveBeenCalledOnce();
        expect(screen.queryByText("有未保存的助手配置")).toBeNull();
        fireEvent.mouseDown(screen.getByRole("tab", { name: /角色与模型/ }), { button: 0 });
        fireEvent.change(screen.getByDisplayValue("prompt-2"), { target: { value: "edited" } });
        const leaveAfterEdit = vi.fn();
        act(() => { requestConfigLeave(leaveAfterEdit); });
        expect(leaveAfterEdit).not.toHaveBeenCalled();
        expect(screen.getByText("有未保存的助手配置")).toBeInTheDocument();
    });
});
