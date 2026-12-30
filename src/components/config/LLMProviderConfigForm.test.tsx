import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { emit } from "@tauri-apps/api/event";
import LLMProviderConfigForm from "./LLMProviderConfigForm";

const mocks = vi.hoisted(() => ({ cliEnvironment: vi.fn(() => ({})), invoke: vi.fn(), refresh: null as null | ((current: () => boolean) => Promise<void>), error: vi.fn(), proxy: "" }));
vi.mock("@/hooks/feature/useFeatureConfig", () => ({
    useFeatureConfig: () => ({ getConfigValue: () => mocks.proxy, loading: false }),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("sonner", () => ({ toast: { error: mocks.error, success: vi.fn() } }));
vi.mock("@/hooks/useDataRefresh", () => ({
    useDataRefresh: (options: { events?: string[]; refresh: typeof mocks.refresh }) => {
        if (options.events?.includes("llm_provider_changed")) {
            mocks.refresh = options.refresh;
        }
        return vi.fn();
    },
}));
vi.mock("@/hooks/useCopilot", () => ({ useCopilot: () => ({ authInfo: {} }) }));
vi.mock("@/hooks/feature/useAcpEnvironment", () => ({ useAcpEnvironment: mocks.cliEnvironment }));
vi.mock("./TagInputContainer", () => ({ default: () => null }));
vi.mock("./ModelSelectionDialog", () => ({ default: () => null }));
vi.mock("./ReadOnlyModelList", () => ({ default: () => null }));
vi.mock("../ConfigForm", async () => {
    const { Controller } = await import("react-hook-form");
    return { default: ({ useFormReturn, config }: { useFormReturn: any; config: any[] }) => {
        const apiKey = config.find(item => item.key === "api_key")?.config;
        const endpoint = config.find(item => item.key === "endpoint")?.config;
        const quota = config.find(item => item.key === "subscription_quota")?.config;
        return <div data-testid="mock-config-form" data-field-keys={config.map(item => item.key).join(",")}>
            {config.filter(item => item.key.startsWith("agent_dir_")).map(({ key }) => (
                <div key={key}>
                    <input aria-label={key} {...useFormReturn.register(key)} />
                    <span>{useFormReturn.formState.errors[key]?.message}</span>
                </div>
            ))}
            {config.find(item => item.key === "acp_cli_command")?.config.options?.map((option: { value: string; label: string }) => (
                <span key={option.value}>{option.label}</span>
            ))}
            {config.find(item => item.key === "vertex_connection")?.config.customRender()}
            {endpoint?.customRender
                ? <Controller control={useFormReturn.control} name="endpoint" render={({ field }) => endpoint.customRender(field)} />
                : <input aria-label="endpoint" {...useFormReturn.register("endpoint")} />}
            {/* API Key 走真实的 customRender（保险箱引用字段），与 ConfigForm 的 custom 类型一致 */}
            <Controller control={useFormReturn.control} name="api_key" render={({ field }) => apiKey?.customRender(field)} />
            {config.find(item => item.key === "deepseek_capabilities")?.config.customRender()}
            <span>{quota?.label}</span>
            {quota?.customRender?.()}
            {config.find(item => item.key === "advanced_config")?.config.customRender()}
            <span>{useFormReturn.formState.errors.endpoint?.message}</span><span>{config.find(item => item.key === "endpoint")?.config.hint}</span><span>{apiKey?.hint}</span>
        </div>;
    } };
});

const refresh = async () => { await act(async () => { await mocks.refresh!(() => true); }); };
const waitDebounce = async () => { await act(async () => { await new Promise(resolve => setTimeout(resolve, 80)); }); };

describe("LLM provider field autosave", () => {
    beforeEach(() => {
        mocks.invoke.mockReset(); mocks.error.mockReset();
        mocks.invoke.mockImplementation((command: string) => {
            if (command === "get_llm_provider_config") return Promise.resolve([{ name: "endpoint", value: "remote" }, { name: "api_key", value: "old" }]);
            if (command === "get_llm_models") return Promise.resolve([]);
            return Promise.resolve();
        });
    });
    it.each([
        ["codex_app_server", "订阅额度"], ["opencode_go", "订阅额度"], ["cursor", "订阅额度"],
        ["opencode", null], ["antigravity", "本机 Antigravity CLI 额度"],
    ] as const)("should show the subscription quota field only for supported providers when opening %s", async (apiType, expected) => {
        render(<LLMProviderConfigForm id={1} index={0} apiType={apiType} name="test" description=""
            isOffical={false} enabled onDelete={() => {}} onToggleEnabled={() => {}} />);
        await refresh();
        expect(screen.queryByText(/^(订阅额度|本机 Antigravity CLI 额度)$/)?.textContent ?? null).toBe(expected);
        const keys = screen.getByTestId("mock-config-form").getAttribute("data-field-keys")?.split(",") ?? [];
        if (expected) {
            expect(keys.indexOf("subscription_quota")).toBeGreaterThan(0);
            expect(keys.indexOf("subscription_quota")).toBeLessThan(keys.indexOf("advanced_config"));
        }
    });
    it("should show a directory save error and allow restoring defaults by clearing the field", async () => {
        mocks.invoke.mockImplementation(async (cmd, args) => {
            if (cmd === "get_llm_provider_config") return [{ name: "agent_dir_CODEX_HOME", value: "/work" }];
            if (cmd === "update_llm_provider_config" && args.value === "missing") throw "目录不存在";
            return [];
        });
        render(<LLMProviderConfigForm id={7} index={0} apiType="codex_app_server" name="test" description=""
            isOffical={false} enabled onDelete={() => {}} onToggleEnabled={() => {}} />);
        await refresh();
        const input = screen.getByLabelText("agent_dir_CODEX_HOME");
        expect(input).toHaveValue("/work");
        fireEvent.change(input, { target: { value: "missing" } });
        await screen.findByText(/目录未保存.*目录不存在/);
        fireEvent.change(input, { target: { value: "" } });
        await waitFor(() => expect(screen.queryByText(/目录未保存/)).toBeNull());
        expect(mocks.invoke).toHaveBeenCalledWith("update_llm_provider_config", {
            llmProviderId: 7, name: "agent_dir_CODEX_HOME", value: "",
        });
    });

    it("should retain the Gemini CLI selection on an existing ACP provider", async () => {
        mocks.invoke.mockImplementation(async cmd => cmd === "get_llm_provider_config"
            ? [{ name: "acp_cli_command", value: "gemini" }] : []);
        render(<LLMProviderConfigForm id={7} index={0} apiType="acp" name="old" description=""
            isOffical={false} enabled onDelete={() => {}} onToggleEnabled={() => {}} />);
        await refresh();
        expect(screen.getByText("Gemini CLI（旧版）")).toBeInTheDocument();
    });

    it("should restore and update the Google Cloud project and region when editing Vertex", async () => {
        mocks.invoke.mockImplementation(async command => command === "get_llm_provider_config" ? [
            { name: "endpoint", value: "https://us-east5-aiplatform.googleapis.com/v1/projects/demo-project/locations/us-east5/" },
            { name: "api_key", value: "fixture" },
        ] : []);
        render(<LLMProviderConfigForm id={9} index={0} apiType="vertex" name="Vertex" description=""
            isOffical={false} enabled onDelete={() => {}} onToggleEnabled={() => {}} />);
        await refresh();
        expect(screen.getByLabelText("Google Cloud 项目 ID")).toHaveValue("demo-project");
        expect(screen.getByLabelText("OAuth 访问令牌")).toHaveValue("fixture");
        expect(screen.getByLabelText("区域")).toHaveValue("us-east5");
        fireEvent.change(screen.getByLabelText("区域"), { target: { value: "global" } });
        fireEvent.click(screen.getByRole("button", { name: "保存连接" }));
        await waitDebounce();
        expect(mocks.invoke).toHaveBeenCalledWith("update_llm_provider_config", {
            llmProviderId: 9, name: "vertex_connection", value: JSON.stringify({
                auth: "oauth", endpoint: "https://aiplatform.googleapis.com/v1/projects/demo-project/locations/global/", api_key: "fixture",
            }),
        });
    });
    it("should keep the saved Express key when an authentication change is cancelled", async () => {
        mocks.invoke.mockImplementation(async command => command === "get_llm_provider_config" ? [
            { name: "vertex_auth", value: "api_key" },
            { name: "endpoint", value: "https://aiplatform.googleapis.com/v1/publishers/google/" },
            { name: "api_key", value: "fixture-key" },
        ] : []);
        render(<LLMProviderConfigForm id={9} index={0} apiType="vertex" name="Vertex" description=""
            isOffical={false} enabled onDelete={() => {}} onToggleEnabled={() => {}} />);
        await refresh();
        expect(screen.getByLabelText("API Key")).toHaveValue("fixture-key");
        expect(screen.queryByLabelText("区域")).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: "OAuth" }));
        expect(screen.getByLabelText("OAuth 访问令牌")).toHaveValue("");
        expect(screen.queryByRole("alert")).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: "保存连接" }));
        expect(screen.getByText("请填写 Google Cloud 项目 ID")).toBeVisible();
        expect(screen.getByText("请填写 OAuth 访问令牌")).toBeVisible();
        fireEvent.click(screen.getByRole("button", { name: "取消" }));
        expect(screen.getByLabelText("API Key")).toHaveValue("fixture-key");
        expect(mocks.invoke).not.toHaveBeenCalledWith("update_llm_provider_config", expect.anything());
    });

    it("should restore the vault selection without writing or validating an untouched auth tab", async () => {
        const ref = "11111111-1111-4111-8111-111111111111";
        mocks.invoke.mockImplementation(async command => {
            if (command === "get_llm_provider_config") return [
                { name: "vertex_auth", value: "api_key" },
                { name: "endpoint", value: "https://aiplatform.googleapis.com/v1/publishers/google/" },
                { name: "api_key", value: "vault://" + ref },
            ];
            if (command === "vault_capability") return { available: true };
            if (command === "vault_list") return [{ id: ref, name: "我的 Vertex Key", key: "vertex" }];
            return [];
        });
        render(<LLMProviderConfigForm id={9} index={0} apiType="vertex" name="Vertex" description=""
            isOffical={false} enabled onDelete={() => {}} onToggleEnabled={() => {}} />);
        await refresh();
        expect(await screen.findByText("我的 Vertex Key")).toBeVisible();
        fireEvent.click(screen.getByRole("button", { name: "OAuth" }));
        expect(screen.queryByRole("alert")).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: "服务账号 JSON" }));
        expect(screen.queryByRole("alert")).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: "API Key" }));
        expect(screen.getByText("我的 Vertex Key")).toBeVisible();
        expect(screen.queryByRole("button", { name: "保存连接" })).toBeNull();
        expect(mocks.invoke).not.toHaveBeenCalledWith("update_llm_provider_config", expect.anything());
    });

    it("persists the subscription quota show-in-chat switch", async () => {
        mocks.invoke.mockImplementation((command: string) => {
            if (command === "get_llm_provider_config") {
                return Promise.resolve([
                    { name: "api_key", value: "sk-go" },
                    { name: "show_quota_in_chat", value: "false" },
                ]);
            }
            if (command === "get_llm_models") return Promise.resolve([]);
            if (command === "get_provider_quota") {
                return Promise.resolve({
                    checkedAt: Date.now(),
                    expiresAt: Date.now() + 15 * 60_000,
                    windows: [{ label: "5 小时", remainingPercent: 80, resetsAt: null }],
                });
            }
            return Promise.resolve();
        });
        render(<LLMProviderConfigForm id={9} index={0} apiType="opencode_go" name="OpenCode Go" description="" isOffical={false} enabled onDelete={() => {}} onToggleEnabled={() => {}} />);
        await refresh();
        fireEvent.click(await screen.findByRole("switch", { name: "在聊天窗口展示订阅额度" }));
        await waitFor(() => expect(mocks.invoke).toHaveBeenCalledWith("update_llm_provider_config", {
            llmProviderId: 9,
            name: "show_quota_in_chat",
            value: "true",
        }));
    });
    it.each([
        ["codex_app_server", "codex", "codex_cli_command"],
        ["claude_sdk", "claude", "claude_cli_command"],
        ["claude_sdk", "claude", "acp_cli_command"],
    ])("should detect the configured executable when %s loads %s from %s", async (apiType, command, key) => {
        mocks.cliEnvironment.mockClear();
        const path = `C:/Tools/Local Agent/${command}.exe`;
        mocks.invoke.mockImplementation(async (op: string) =>
            op === "get_llm_provider_config" ? [{ name: key, value: path }, { name: "acp_env_vars", value: "PATH=C:/Local Agent" }] : []);
        render(<LLMProviderConfigForm id={1} index={0} apiType={apiType} name="Agent" description=""
            isOffical={false} enabled onDelete={() => {}} onToggleEnabled={() => {}} />);
        await refresh();
        expect(mocks.cliEnvironment).toHaveBeenCalledWith(command, path, expect.objectContaining({ acp_env_vars: "PATH=C:/Local Agent" }));
        expect(mocks.cliEnvironment).not.toHaveBeenCalledWith(command, command, expect.anything());
    });
    it.each(["pi", "cursor", "opencode", "kiro", "antigravity", "codex_app_server", "claude_sdk"])(
        "should persist the proxy switch when editing a %s provider", async apiType => {
            mocks.proxy = "http://127.0.0.1:7890";
            render(<LLMProviderConfigForm id={1} index={0} apiType={apiType} name="Agent" description="" isOffical={false} enabled onDelete={() => {}} onToggleEnabled={() => {}} />);
            await refresh();
            fireEvent.click(screen.getByRole("button", { name: "高级配置" }));
            fireEvent.click(screen.getByRole("switch", { name: "使用网络代理进行请求" }));
            await waitFor(() => expect(mocks.invoke).toHaveBeenCalledWith("update_llm_provider_config", {
                llmProviderId: 1, name: "proxy_enabled", value: "true",
            }));
        },
    );
    function mount() {
        render(<LLMProviderConfigForm id={1} index={0} apiType="openai_api" name="test" description="" isOffical={false} enabled onDelete={() => {}} onToggleEnabled={() => {}} />);
    }
    it("should disable a previously enabled switch and link to network settings when the global proxy is blank", async () => {
        mocks.proxy = "   ";
        mocks.invoke.mockImplementation(async (command: string) =>
            command === "get_llm_provider_config" ? [{ name: "proxy_enabled", value: "true" }] : []);
        mount();
        await refresh();
        fireEvent.click(screen.getByRole("button", { name: "高级配置" }));
        const toggle = screen.getByRole("switch", { name: "使用网络代理进行请求" });
        expect(toggle).toBeDisabled();
        expect(toggle).not.toBeChecked();
        fireEvent.click(toggle);
        fireEvent.click(screen.getByRole("button", { name: "前往配置代理" }));
        expect(emit).toHaveBeenCalledWith("config-navigate-to", { menu: "feature-assistant-config", subNav: "network_config" });
        expect(mocks.invoke).not.toHaveBeenCalledWith("update_llm_provider_config", expect.anything());
    });
    it("should show loading instead of an empty form when provider config has not loaded", async () => {
        mount();
        expect(screen.getByRole("status", { name: "正在读取设置" })).toBeInTheDocument();
        expect(screen.queryByLabelText("endpoint")).not.toBeInTheDocument();
        await refresh();
        expect(mocks.invoke).toHaveBeenCalledWith("get_llm_provider_config", { id: 1 });
        expect(mocks.invoke).toHaveBeenCalledWith("get_llm_models", { llmProviderId: "1" });
        expect(screen.queryByRole("status", { name: "正在读取设置" })).not.toBeInTheDocument();
        expect(screen.getByLabelText("endpoint")).toHaveValue("remote");
    });
    it("should leave loading when provider config read fails", async () => {
        mocks.invoke.mockImplementation((command: string) => command === "get_llm_provider_config" ? Promise.reject("db locked") : Promise.resolve([]));
        mount();
        await act(async () => { await expect(mocks.refresh!(() => true)).rejects.toBe("db locked"); });
        expect(screen.queryByText("加载中...")).not.toBeInTheDocument();
    });
    it("should show only errors when the endpoint changes", async () => {
        mocks.invoke.mockImplementation((command: string) => command === "get_llm_provider_config" || command === "get_llm_models" ? Promise.resolve([]) : Promise.resolve());
        mount(); await refresh();
        expect(screen.queryByText(/未填写|请求基址/)).not.toBeInTheDocument();
        expect(screen.queryByRole("alert")).not.toBeInTheDocument();
        const input = screen.getByLabelText("endpoint");
        fireEvent.change(input, { target: { value: "bad" } });
        expect(await screen.findByText(/接口地址无效/)).toBeInTheDocument();
        expect(screen.queryByText(/api.openai.com/)).not.toBeInTheDocument();
        fireEvent.change(input, { target: { value: "http://127.0.0.1:8080/v1" } });
        await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());
        expect(screen.queryByText(/请求基址/)).not.toBeInTheDocument();
        expect(screen.queryByText(/接口地址无效/)).not.toBeInTheDocument();
        await waitDebounce();
    });
    it("saves the latest value for each field edited inside the debounce window", async () => {
        mount(); await refresh();
        fireEvent.change(screen.getByLabelText("endpoint"), { target: { value: "first" } });
        fireEvent.change(screen.getByLabelText("endpoint"), { target: { value: "latest" } });
        fireEvent.change(screen.getByLabelText("API Key"), { target: { value: "secret" } });
        await waitDebounce();
        const calls = mocks.invoke.mock.calls.filter(([command]) => command === "update_llm_provider_config");
        expect(calls).toHaveLength(2);
        expect(calls).toContainEqual(["update_llm_provider_config", { llmProviderId: 1, name: "endpoint", value: "latest" }]);
        expect(calls).toContainEqual(["update_llm_provider_config", { llmProviderId: 1, name: "api_key", value: "secret" }]);
    });
    it("preserves pending and failed input across refresh and accepts refresh after successful retry", async () => {
        let fail = true;
        mocks.invoke.mockImplementation((command: string) => {
            if (command === "get_llm_provider_config") return Promise.resolve([{ name: "endpoint", value: "remote" }]);
            if (command === "get_llm_models") return Promise.resolve([]);
            return fail ? Promise.reject("database unavailable") : Promise.resolve();
        });
        mount(); await refresh();
        const input = screen.getByLabelText("endpoint");
        fireEvent.change(input, { target: { value: "local" } });
        await refresh(); expect(input).toHaveValue("local");
        await waitDebounce();
        await waitFor(() => expect(mocks.error).toHaveBeenCalledWith(expect.stringContaining("database unavailable")));
        await refresh(); expect(input).toHaveValue("local");
        fail = false; fireEvent.change(input, { target: { value: "retry" } });
        await waitDebounce(); await refresh(); expect(input).toHaveValue("remote");
    });
    it("preserves a pending edit when its save completes before an older refresh returns", async () => {
        let resolveRead!: (value: { name: string; value: string }[]) => void;
        let delayed = false;
        mocks.invoke.mockImplementation((command: string) => {
            if (command === "get_llm_provider_config") {
                if (delayed) return new Promise(resolve => { resolveRead = resolve; });
                return Promise.resolve([{ name: "endpoint", value: "old" }]);
            }
            return command === "get_llm_models" ? Promise.resolve([]) : Promise.resolve();
        });
        mount(); await refresh();
        const input = screen.getByLabelText("endpoint");
        fireEvent.change(input, { target: { value: "new" } });
        delayed = true;
        let refreshPromise!: Promise<void>;
        act(() => { refreshPromise = mocks.refresh!(() => true); });
        await waitDebounce();
        expect(mocks.invoke).toHaveBeenCalledWith("update_llm_provider_config", { llmProviderId: 1, name: "endpoint", value: "new" });
        await act(async () => { resolveRead([{ name: "endpoint", value: "old" }]); await refreshPromise; });
        expect(input).toHaveValue("new");
    });
    it("persists the DeepSeek show-balance-in-chat switch", async () => {
        mocks.invoke.mockImplementation((command: string) => {
            if (command === "get_llm_provider_config") {
                return Promise.resolve([
                    { name: "endpoint", value: "https://api.deepseek.com/" },
                    { name: "api_key", value: "sk-deepseek" },
                    { name: "deepseek_show_balance_in_chat", value: "false" },
                ]);
            }
            if (command === "get_llm_models") return Promise.resolve([]);
            if (command === "get_mcp_servers") return Promise.resolve([]);
            if (command === "get_deepseek_balance") return Promise.resolve({ available: true, currency: "CNY", total: "19.00" });
            return Promise.resolve();
        });
        render(<LLMProviderConfigForm id={7} index={0} apiType="deepseek" name="DeepSeek" description="" isOffical={false} enabled onDelete={() => {}} onToggleEnabled={() => {}} />);
        await refresh();
        fireEvent.click(await screen.findByRole("switch", { name: "在聊天窗口展示余额" }));
        await waitFor(() => expect(mocks.invoke).toHaveBeenCalledWith("update_llm_provider_config", {
            llmProviderId: 7,
            name: "deepseek_show_balance_in_chat",
            value: "true",
        }));
    });
});

describe("LLM provider API key from the vault", () => {
    const vaultId = "0f8e2a52-6c1d-4b8a-9d3e-1a2b3c4d5e6f";
    beforeEach(() => {
        mocks.invoke.mockReset(); mocks.error.mockReset();
        mocks.invoke.mockImplementation((command: string) => {
            if (command === "get_llm_provider_config") return Promise.resolve([{ name: "endpoint", value: "https://api.example.com/v1" }, { name: "api_key", value: "sk-old" }]);
            if (command === "get_llm_models") return Promise.resolve([]);
            if (command === "vault_capability") return Promise.resolve({ available: true });
            if (command === "vault_list") return Promise.resolve([{
                id: vaultId, key: "openai_key", name: "OpenAI Key", description: "", allowedSites: [], syncEnabled: true,
                status: "ready", createdAt: 1, updatedAt: 1, lastUsedAt: null,
            }]);
            return Promise.resolve();
        });
    });

    it("autosaves the chosen reference instead of a value and explains where it is sent", async () => {
        render(<LLMProviderConfigForm id={1} index={0} apiType="anthropic" name="test" description="" isOffical={false} enabled onDelete={() => {}} onToggleEnabled={() => {}} />);
        await refresh();
        fireEvent.click(await screen.findByRole("button", { name: "从凭据保险箱选择" }));
        expect(screen.getByText("保存配置后，这个值将被确认用于 https://api.example.com")).toBeInTheDocument();
        await act(async () => { fireEvent.click(screen.getByRole("button", { name: "确认" })); });
        await waitDebounce();
        expect(mocks.invoke).toHaveBeenCalledWith("update_llm_provider_config", { llmProviderId: 1, name: "api_key", value: `vault://${vaultId}` });
        expect(screen.getByText("OpenAI Key")).toBeInTheDocument();
        expect(screen.getByText(/只会发往已确认的网站；Claude Code 助手不能使用保险箱中的 Key/)).toBeInTheDocument();
    });
});
