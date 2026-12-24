import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { emit } from "@tauri-apps/api/event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import type { AssistantDetail } from "@/data/Assistant";
import type { LoadedPlugin } from "@/services/PluginRuntime";
import AssistantConfig from "./AssistantConfig";

// Exercise the actual editor, field registration, change handlers, footer and save flow.
// These independent dialogs and panels manage their own data.
vi.mock("./AddAssistantDialog", () => ({ default: () => null }));
vi.mock("./assistant/AssistantDialogs", () => ({ AssistantDialogs: () => null }));
vi.mock("./AssistantMCPFieldDisplay", () => ({ default: () => null }));
vi.mock("./AssistantSkillsFieldDisplay", () => ({ default: () => null }));
vi.mock("./AssistantWorkspaceFieldDisplay", () => ({ default: () => null }));
vi.mock("@/hooks/feature/useFeatureConfig", () => ({
    useFeatureConfig: () => ({ featureConfig: new Map(), getConfigValue: () => "" }),
}));
vi.mock("@/hooks/useFilteredModels", () => ({
    useFilteredModels: () => ({
        models: ["Alpha", "Beta"].map(code => ({ code, name: code, llm_provider_id: 3 })),
        loading: false, error: null,
    }),
}));

function assistant(id: number): AssistantDetail {
    return {
        assistant: { id, name: `助手 ${id}`, assistant_type: 0, description: null, is_addition: false, created_time: "" },
        prompts: [{ id, assistant_id: id, prompt: `提示词 ${id}`, created_time: "" }],
        model: [{ id, assistant_id: id, model_code: "Alpha", provider_id: 3, alias: "" }],
        model_configs: [], prompt_params: [], mcp_configs: [], mcp_tool_configs: [],
    };
}

async function openEditor(first = assistant(1), plugins: LoadedPlugin[] = []) {
    vi.stubGlobal("innerWidth", 1440);
    const records = new Map([[1, first], [2, assistant(2)]]);
    const save = vi.fn(async (detail: AssistantDetail) => { records.set(detail.assistant.id, detail); });
    mockInvokeHandler("get_assistants", () => Array.from(records.values(), detail => detail.assistant));
    mockInvokeHandler("get_assistant", args => structuredClone(records.get(Number(args?.assistantId))));
    mockInvokeHandler("save_assistant", args => save(args?.assistantDetail as AssistantDetail));
    const user = userEvent.setup();
    render(<AssistantConfig pluginList={plugins} navigateTo={() => undefined} />);
    const prompt = await screen.findByDisplayValue("提示词 1");
    const button = screen.getByRole("button", { name: "保存配置" });
    expect(button).toBeDisabled();
    return { prompt, button, save, user };
}

async function chooseOption(trigger: HTMLElement, name: string) {
    fireEvent.keyDown(trigger, { key: "Enter" });
    fireEvent.keyDown(await screen.findByRole("option", { name }), { key: "Enter" });
}

describe("assistant configuration save button", () => {
    afterEach(() => { clearAllMockHandlers(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

    it("should stay disabled when browsing tabs or focusing an unchanged field", async () => {
        const { prompt, button, user, save } = await openEditor();
        await user.click(prompt);
        await user.click(screen.getByRole("tab", { name: "参数与高级" }));
        await user.click(screen.getByRole("tab", { name: "角色与模型" }));
        expect(button).toBeDisabled();
        await user.click(button);
        expect(save).not.toHaveBeenCalled();
    });

    it("should track a model selection and persist the selected model", async () => {
        const { button, save } = await openEditor();
        const role = screen.getByRole("tabpanel", { name: "角色与模型" });
        const model = within(role).getByText("Alpha").closest("button")!;
        await chooseOption(model, "Beta");
        await waitFor(() => expect(button).toBeEnabled());
        await chooseOption(model, "Alpha");
        await waitFor(() => expect(button).toBeDisabled());
        await chooseOption(model, "Beta");
        await waitFor(() => expect(button).toBeEnabled());
        fireEvent.click(button);
        await waitFor(() => expect(save).toHaveBeenCalledOnce());
        expect(save.mock.calls[0][0].model[0]).toMatchObject({ model_code: "Beta", provider_id: 3 });
        expect(save.mock.calls[0][0].model_configs.map(config => config.name)).not.toContain("use_native_toolcall");
        await waitFor(() => expect(button).toBeDisabled());
    });

    it("should stay enabled until both the prompt and a default-off tool switch are restored", async () => {
        const { prompt, button, user } = await openEditor();
        await user.type(prompt, "!");
        expect(button).toBeEnabled();
        await user.click(screen.getByRole("tab", { name: "能力与工具" }));
        const toggle = within(screen.getByRole("tabpanel", { name: "能力与工具" })).getByRole("switch");
        expect(toggle).not.toBeChecked();
        await user.click(toggle);
        await user.click(screen.getByRole("tab", { name: "角色与模型" }));
        fireEvent.change(prompt, { target: { value: "提示词 1" } });
        await user.click(screen.getByRole("tab", { name: "能力与工具" }));
        expect(button).toBeEnabled();
        await user.click(toggle);
        expect(toggle).not.toBeChecked();
        expect(button).toBeDisabled();
    });

    it("should discard edits and track the selected assistant's own saved prompt", async () => {
        const { prompt, button, user, save } = await openEditor();
        await user.clear(prompt);
        expect(button).toBeEnabled();
        await user.click(screen.getByRole("button", { name: "放弃更改" }));
        expect(prompt).toHaveValue("提示词 1");
        expect(button).toBeDisabled();
        await user.click(screen.getByRole("button", { name: "助手 2" }));
        const next = await screen.findByDisplayValue("提示词 2");
        const nextSave = screen.getByRole("button", { name: "保存配置" });
        expect(nextSave).toBeDisabled();
        fireEvent.change(next, { target: { value: "提示词 1" } });
        await waitFor(() => expect(nextSave).toBeEnabled());
        expect(save).not.toHaveBeenCalled();
    });

    it("should track a plugin field independently and save its edited value for the current assistant", async () => {
        const plugin = {
            pluginId: 8, code: "notes", name: "Notes", pluginType: [],
            contributions: { assistantFormFields: [{ key: "note", type: "text", label: "备注" }] },
        } as unknown as LoadedPlugin;
        let persisted = "原备注";
        mockInvokeHandler("get_plugin_assistant_configs", () => [{ configKey: "note", configValue: persisted }]);
        const write = vi.fn(args => { persisted = args.value; });
        mockInvokeHandler("set_plugin_assistant_config", write);
        const { user, button } = await openEditor(assistant(1), [plugin]);
        await user.click(screen.getByRole("tab", { name: "参数与高级" }));
        const note = screen.getByDisplayValue("原备注");
        await user.type(note, "!");
        expect(button).toBeEnabled();
        await user.keyboard("{Backspace}");
        expect(button).toBeDisabled();
        await user.type(note, "?");
        await user.click(button);
        expect(write).toHaveBeenCalledWith({ assistantId: 1, pluginId: 8, key: "note", value: "原备注?" });
        await waitFor(() => expect(button).toBeDisabled());
    });

    it.each([
        ["antigravity", "", true],
        ["kiro", "", true],
        ["pi", "", true],
        ["opencode", "", true],
        ["claude_sdk", "", true],
        ["cursor", "", false],
        ["codex_app_server", "", true],
        ["acp", "claude.exe", true],
        ["acp", "claude-code-acp", true],
    ] as const)("should show launch argument support above editable environment variables for %s %s", async (apiType, command, editable) => {
        const agent = assistant(1);
        agent.assistant.assistant_type = 4;
        mockInvokeHandler("get_assistants", () => [agent.assistant]);
        mockInvokeHandler("get_assistant", () => structuredClone(agent));
        mockInvokeHandler("get_filtered_providers", () => [{ id: 3, name: "Provider", api_type: apiType }]);
        mockInvokeHandler("get_llm_provider_config", () => [{ name: "acp_cli_command", value: command }]);
        mockInvokeHandler("get_agent_runtime_info", () => ({ agent_kind: apiType }));
        mockInvokeHandler("get_agent_model_options", () => []);
        const save = vi.fn();
        mockInvokeHandler("save_assistant", save);
        const user = userEvent.setup();
        render(<AssistantConfig pluginList={[]} navigateTo={() => undefined} />);
        await screen.findByText("Provider");
        await user.click(screen.getByRole("tab", { name: "参数与高级" }));
        const args = screen.getByText("附加启动参数").closest('[data-slot="form-item"]')!;
        const env = screen.getByText("环境变量").closest('[data-slot="form-item"]')!;
        expect(args).toHaveClass("col-span-full");
        expect(env).toHaveClass("col-span-full");
        expect(args.nextElementSibling).toBe(env);
        expect(screen.getByRole("button", { name: "保存配置" })).toBeDisabled();
        if (editable) {
            await user.type(screen.getByRole("textbox", { name: /附加启动参数/ }), "--profile work");
        } else {
            expect(args).toHaveTextContent("该类型的助手无法设置附加启动参数");
            expect(args.querySelector("input")).toBeNull();
        }
        await user.click(screen.getByRole("button", { name: "纯文本" }));
        await user.type(screen.getByLabelText("智能体环境变量"), "LANG=test");
        await user.click(screen.getByRole("button", { name: "保存配置" }));
        await waitFor(() => expect(save).toHaveBeenCalledOnce());
        const configs = (save.mock.calls[0][0].assistantDetail as AssistantDetail).model_configs;
        expect(configs.find(item => item.name === "acp_env_vars")?.value).toBe("LANG=test");
        const launchArgs = configs.find(item => item.name === "acp_additional_args");
        if (editable) expect(launchArgs?.value).toBe("--profile work");
        else expect(launchArgs).toBeUndefined();
    });

    it("should keep launch drafts separate until saving a provider change to Cursor", async () => {
        const agent = assistant(1);
        agent.assistant.assistant_type = 4;
        agent.model_configs = [{
            id: 7, assistant_id: 1, assistant_model_id: 1, name: "acp_additional_args",
            value: "--disable-telemetry", value_type: "string",
        }];
        mockInvokeHandler("get_assistants", () => [agent.assistant]);
        mockInvokeHandler("get_assistant", () => structuredClone(agent));
        mockInvokeHandler("get_filtered_providers", () => [
            { id: 3, name: "Antigravity", api_type: "antigravity" },
            { id: 4, name: "Cursor", api_type: "cursor" },
            { id: 5, name: "Pi", api_type: "pi" },
        ]);
        mockInvokeHandler("get_llm_provider_config", () => []);
        mockInvokeHandler("get_agent_runtime_info", () => ({ agent_kind: "antigravity" }));
        mockInvokeHandler("get_agent_model_options", () => []);
        const save = vi.fn();
        mockInvokeHandler("save_assistant", save);
        const user = userEvent.setup();
        render(<AssistantConfig pluginList={[]} navigateTo={() => undefined} />);
        const switchProvider = async (from: string, to: string) => {
            await user.click(screen.getByRole("tab", { name: "角色与模型" }));
            await chooseOption((await screen.findByText(from)).closest("button")!, to);
            await user.click(screen.getByRole("tab", { name: "参数与高级" }));
        };
        await screen.findByText("Antigravity");
        await user.click(screen.getByRole("tab", { name: "参数与高级" }));
        await user.type(screen.getByDisplayValue("--disable-telemetry"), " --verbose");
        await switchProvider("Antigravity", "Pi");
        expect(screen.getByRole("textbox", { name: /附加启动参数/ })).toHaveValue("");
        await switchProvider("Pi", "Cursor");
        expect(screen.getByText("该类型的助手无法设置附加启动参数")).toBeVisible();
        await switchProvider("Cursor", "Antigravity");
        expect(screen.getByDisplayValue("--disable-telemetry --verbose")).toBeVisible();
        await switchProvider("Antigravity", "Cursor");
        await user.click(screen.getByRole("button", { name: "放弃更改" }));
        expect(await screen.findByDisplayValue("--disable-telemetry")).toBeVisible();
        await switchProvider("Antigravity", "Cursor");
        await user.click(screen.getByRole("button", { name: "保存配置" }));
        await waitFor(() => expect(save).toHaveBeenCalledOnce());
        expect(save.mock.calls[0][0].assistantDetail.model_configs).toContainEqual(
            expect.objectContaining({ id: 7, name: "acp_additional_args", value: "" }),
        );
    });

    it("refreshes Codex options without committing or overwriting unsaved edits", async () => {
        const agent = assistant(1);
        agent.assistant.assistant_type = 4;
        mockInvokeHandler("get_agent_runtime_info", () => ({ agent_kind: "codex_app_server" }));
        mockInvokeHandler("get_filtered_providers", () => [{ id: 3, name: "Codex", api_type: "codex_app_server" }]);
        mockInvokeHandler("get_llm_provider_config", () => []);
        const names = ["Alpha", "Beta"];
        const read = vi.fn(() => names.map(name => ({ name, code: name + "%%3", provider_id: 3, efforts: [] })));
        mockInvokeHandler("get_agent_model_options", read);
        mockInvokeHandler("get_assistants", () => [agent.assistant]);
        mockInvokeHandler("get_assistant", () => structuredClone(agent));
        render(<AssistantConfig pluginList={[]} navigateTo={() => undefined} />);
        const select = (await screen.findByText("Alpha")).closest("button")!;
        const button = screen.getByRole("button", { name: "保存配置" });
        expect(button).toBeDisabled();
        await chooseOption(select, "Beta");
        await waitFor(() => expect(button).toBeEnabled());
        names.push("Gamma");
        await emit("codex-models-changed");
        await waitFor(() => expect(read).toHaveBeenCalledTimes(2));
        expect(select).toHaveTextContent("Beta");
        expect(button).toBeEnabled();
        await chooseOption(select, "Gamma");
        expect(select).toHaveTextContent("Gamma");
    });

    it("shows the editor while Agent models load and keeps a later assistant selection", async () => {
        const agent = assistant(1);
        agent.assistant.assistant_type = 4;
        mockInvokeHandler("get_agent_runtime_info", () => ({ agent_kind: "codex_app_server" }));
        mockInvokeHandler("get_filtered_providers", () => [{ id: 3, name: "Codex", api_type: "codex_app_server" }]);
        mockInvokeHandler("get_llm_provider_config", () => []);
        let finishModels!: () => void;
        mockInvokeHandler("get_agent_model_options", () => new Promise(resolve => {
            finishModels = () => resolve([{ code: "Beta%%3", name: "Beta", provider_id: 3, is_default: true, efforts: [] }]);
        }));
        vi.stubGlobal("innerWidth", 1440);
        const records = [agent, assistant(2)];
        mockInvokeHandler("get_assistants", () => records.map(record => record.assistant));
        mockInvokeHandler("get_assistant", args => structuredClone(records[Number(args?.assistantId) - 1]));
        const user = userEvent.setup();
        render(<AssistantConfig pluginList={[]} navigateTo={() => undefined} />);
        await waitFor(() => expect(finishModels).toBeDefined());
        expect(await screen.findByRole("tab", { name: "角色与模型" })).toBeVisible();
        expect(screen.getByRole("button", { name: "保存配置" })).toBeDisabled();
        await user.click(screen.getByRole("button", { name: "助手 2" }));
        const prompt = await screen.findByDisplayValue("提示词 2");
        await user.type(prompt, "已编辑");
        await act(async () => finishModels());
        expect(prompt).toHaveValue("提示词 2已编辑");
        expect(screen.getByRole("button", { name: "保存配置" })).toBeEnabled();
    });

    it("should save the Antigravity model's advertised effort from the role and model tab", async () => {
        const agent = assistant(1);
        agent.assistant.assistant_type = 4;
        mockInvokeHandler("get_agent_runtime_info", () => ({ agent_kind: "antigravity" }));
        mockInvokeHandler("get_filtered_providers", () => [{ id: 3, name: "Antigravity", api_type: "antigravity" }]);
        mockInvokeHandler("get_llm_provider_config", () => []);
        mockInvokeHandler("get_agent_model_options", () => [{ code: "Alpha%%3", name: "Alpha", provider_id: 3, efforts: [] }]);
        mockInvokeHandler("get_antigravity_effort_options", () => [{ value: "high", label: "High" }]);
        mockInvokeHandler("get_assistants", () => [agent.assistant]);
        mockInvokeHandler("get_assistant", () => structuredClone(agent));
        const save = vi.fn(async (_detail: AssistantDetail) => {});
        mockInvokeHandler("save_assistant", args => save(args?.assistantDetail as AssistantDetail));
        const user = userEvent.setup();
        render(<AssistantConfig pluginList={[]} navigateTo={() => undefined} />);
        const button = await screen.findByRole("button", { name: "保存配置" });
        const effort = await screen.findByRole("combobox", { name: "默认思考强度" });
        await waitFor(() => expect(effort).toBeEnabled());
        await chooseOption(effort, "高");
        await chooseOption(effort, "跟随模型");
        await waitFor(() => expect(button).toBeDisabled());
        await chooseOption(effort, "高");
        await user.click(button);
        await waitFor(() => expect(save).toHaveBeenCalledOnce());
        expect(save.mock.calls[0][0].model_configs).toContainEqual(expect.objectContaining({ name: "antigravity_effort", value: "high" }));
    });

    it("should persist a legacy agent's first opt-out from dynamic MCP loading", async () => {
        const agent = assistant(1);
        agent.assistant.assistant_type = 4;
        const save = vi.fn(async (_detail: AssistantDetail) => {});
        mockInvokeHandler("get_assistants", () => [agent.assistant]);
        mockInvokeHandler("get_assistant", () => agent);
        mockInvokeHandler("get_agent_runtime_info", () => ({ agent_kind: "antigravity" }));
        mockInvokeHandler("get_filtered_providers", () => [{ id: 3, name: "Antigravity", api_type: "antigravity" }]);
        mockInvokeHandler("get_agent_model_options", () => []);
        mockInvokeHandler("get_llm_provider_config", () => []);
        mockInvokeHandler("save_assistant", args => save(args?.assistantDetail as AssistantDetail));
        const user = userEvent.setup();
        render(<AssistantConfig pluginList={[]} navigateTo={() => undefined} />);
        const button = await screen.findByRole("button", { name: "保存配置" });
        await user.click(screen.getByRole("tab", { name: "能力与工具" }));
        const panel = screen.getByRole("tabpanel", { name: "能力与工具" });
        await user.click(within(panel).getByRole("switch", { checked: true }));
        await user.click(button);
        await waitFor(() => expect(save).toHaveBeenCalledOnce());
        expect(save.mock.calls[0][0].model_configs).toContainEqual(expect.objectContaining({
            name: "dynamic_mcp_loading_enabled", value_type: "boolean", value: "false",
        }));
    });

    it("should restore both tool switches to their displayed defaults when edits are discarded", async () => {
        const first = assistant(1);
        first.model_configs.push({
            id: 1, assistant_id: 1, assistant_model_id: 1,
            name: "mcp_loading_mode_explicit", value_type: "boolean", value: "true",
        });
        const { user, button } = await openEditor(first);
        await user.click(screen.getByRole("tab", { name: "能力与工具" }));
        const panel = screen.getByRole("tabpanel", { name: "能力与工具" });
        const dynamic = within(panel).getByRole("switch", { checked: true });
        const native = within(panel).getByRole("switch", { checked: false });
        await user.click(dynamic);
        expect(button).toBeEnabled();
        await user.click(dynamic);
        expect(button).toBeDisabled();
        await user.click(native);
        await user.click(dynamic);
        await user.click(screen.getByRole("button", { name: "放弃更改" }));
        expect(native).not.toBeChecked();
        expect(dynamic).toBeChecked();
        expect(button).toBeDisabled();
    });

    it("should enable retry after a failed save and disable after a successful retry", async () => {
        const { prompt, button, user, save } = await openEditor();
        save.mockRejectedValueOnce(new Error("保存失败"));
        await user.type(prompt, "!");
        await user.click(button);
        expect(save).toHaveBeenCalledTimes(1);
        expect(prompt).toHaveValue("提示词 1!");
        expect(button).toBeEnabled();
        await user.click(button);
        await waitFor(() => expect(button).toBeDisabled());
        expect(save).toHaveBeenCalledTimes(2);
        expect(save.mock.calls[1][0].prompts[0].prompt).toBe("提示词 1!");
    });

    it.each([
        ["沙箱模式", "工作区可写", "只读"],
        ["审批策略", "按需询问", "只读免审"],
        ["审批人", "自动审核", "人工审批"],
    ])("should stay clean after loading Agent defaults and restoring inherited %s", async (_field, providerValue, override) => {
        const agent = assistant(1);
        agent.assistant.assistant_type = 4;
        agent.model[0].model_code = "";
        mockInvokeHandler("get_assistants", () => [agent.assistant]);
        mockInvokeHandler("get_assistant", () => agent);
        mockInvokeHandler("get_agent_runtime_info", () => ({ agent_kind: "codex_app_server" }));
        mockInvokeHandler("get_filtered_providers", () => [{ id: 3, name: "Codex", api_type: "codex_app_server" }]);
        mockInvokeHandler("get_llm_provider_config", args => {
            if (args?.id !== 3) throw new Error("expected integer provider ID 3");
            return [{ name: "codex_approvals_reviewer", value: "auto_review" }];
        });
        mockInvokeHandler("get_agent_model_options", () => [{
            code: "Alpha%%3", name: "Alpha", provider_id: 3, is_default: true,
            efforts: ["medium", "high"], default_effort: "medium",
        }]);
        render(<AssistantConfig pluginList={[]} navigateTo={() => undefined} />);
        await screen.findByText("Alpha");
        const button = screen.getByRole("button", { name: "保存配置" });
        expect(button).toBeDisabled();
        await userEvent.setup().click(screen.getByRole("tab", { name: "权限与工作区" }));
        const inherited = `跟随提供商（当前：${providerValue}）`;
        const select = (await screen.findByText(inherited)).closest("button")!;
        await chooseOption(select, override);
        await waitFor(() => expect(button).toBeEnabled());
        await chooseOption(select, inherited);
        await waitFor(() => expect(button).toBeDisabled());
        expect(select).toHaveTextContent(inherited);
    });

    it("should load provider defaults for a legacy acp_provider binding", async () => {
        const agent = assistant(1);
        agent.assistant.assistant_type = 4;
        agent.model[0].provider_id = 0;
        agent.model_configs.push({ id: 1, assistant_id: 1, assistant_model_id: 1, name: "acp_provider", value: "3", value_type: "string" });
        mockInvokeHandler("get_assistants", () => [agent.assistant]);
        mockInvokeHandler("get_assistant", () => agent);
        mockInvokeHandler("get_filtered_providers", () => [{ id: 3, name: "Codex", api_type: "codex_app_server" }]);
        const readDefaults = vi.fn(() => [{ name: "codex_approvals_reviewer", value: "auto_review" }]);
        mockInvokeHandler("get_llm_provider_config", readDefaults);
        render(<AssistantConfig pluginList={[]} navigateTo={() => undefined} />);
        await userEvent.setup().click(await screen.findByRole("tab", { name: "权限与工作区" }));
        expect(await screen.findByText("跟随提供商（当前：自动审核）")).toBeInTheDocument();
        expect(readDefaults).toHaveBeenCalledWith({ id: 3 });
    });

    it("should preserve edits made during a pending save and compare against the submitted prompt", async () => {
        const { prompt, button, user, save } = await openEditor();
        let finish!: () => void;
        save.mockImplementationOnce(() => new Promise<void>(resolve => { finish = resolve; }));
        await user.type(prompt, "!");
        await user.click(button);
        expect(screen.getByRole("button", { name: "保存中…" })).toBeDisabled();
        await user.type(prompt, "?");
        await user.click(button);
        expect(save).toHaveBeenCalledOnce();
        await act(async () => finish());
        expect(prompt).toHaveValue("提示词 1!?");
        expect(button).toBeEnabled();
        fireEvent.change(prompt, { target: { value: "提示词 1!" } });
        await waitFor(() => expect(button).toBeDisabled());
    });
});
