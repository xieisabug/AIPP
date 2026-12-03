import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { toast } from "sonner";
import { clearAllMockHandlers, invoke, mockInvokeHandler } from "../../__tests__/mocks/tauri";
import LLMProviderConfig from "./LLMProviderConfig";
import { ConfirmHost } from "@/components/common/ConfirmHost";

const platformState = vi.hoisted(() => ({ value: "windows" }));
vi.mock("sonner", () => ({ toast: { error: vi.fn(), success: vi.fn() } }));

vi.mock("@/hooks/use-platform", () => ({
    usePlatform: () => platformState.value,
    useIsMobilePlatform: () => platformState.value === "android" || platformState.value === "ios",
}));

// 详情表单与本测试无关，避免其加载配置的副作用
vi.mock("./LLMProviderConfigForm", () => ({
    default: ({ name, enabled, index, onToggleEnabled, onShare }: {
        name: string; enabled: boolean; index: number; onToggleEnabled: (index: number) => void; onShare: () => void;
    }) => <div data-testid="provider-form">{name}
        <button role="switch" aria-label="启用提供商" aria-checked={enabled} onClick={() => onToggleEnabled(index)} />
        <button onClick={onShare}>分享提供商</button>
    </div>,
}));

const openai = { id: 1, name: "OpenAI", api_type: "openai_api", description: "", is_official: true, is_enabled: true };

function mockBackend(initial: typeof openai[]) {
    let providers = [...initial];
    mockInvokeHandler("get_llm_providers", () => providers);
    mockInvokeHandler("vault_capability", () => ({ available: false }));
    mockInvokeHandler("add_llm_provider", (args) => {
        const created = { id: 7, name: String(args?.name), api_type: String(args?.apiType), description: "", is_official: false, is_enabled: false };
        providers = [...providers, created];
        return created.id;
    });
    mockInvokeHandler("update_llm_provider", (args) => {
        providers = providers.map((p) => p.id === args?.id ? { ...p, name: String(args?.name), is_enabled: Boolean(args?.isEnabled) } : p);
    });
}

describe("LLMProviderConfig new provider wizard", () => {
    beforeEach(() => {
        clearAllMockHandlers();
        invoke.mockClear();
        platformState.value = "windows";
    });

    it("should display the saved provider state when toggled", async () => {
        mockBackend([openai]);
        render(<LLMProviderConfig />);
        const toggle = await screen.findByRole("switch", { name: "启用提供商" });
        fireEvent.click(toggle);
        await waitFor(() => expect(toggle).not.toBeChecked());
        fireEvent.click(toggle);
        await waitFor(() => expect(toggle).toBeChecked());
    });

    it("should update the selected provider by numeric ID after switching in the dropdown", async () => {
        mockBackend([openai, { ...openai, id: 39, name: "Codex", api_type: "codex_app_server" }]);
        render(<LLMProviderConfig />);
        fireEvent.keyDown(await screen.findByRole("combobox"), { key: "Enter" });
        fireEvent.keyDown(await screen.findByRole("option", { name: /Codex/ }), { key: "Enter" });
        expect(screen.getByTestId("provider-form")).toHaveTextContent("Codex");
        fireEvent.click(screen.getByRole("switch", { name: "启用提供商" }));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_llm_provider", expect.objectContaining({ id: 39, isEnabled: false })));
    });

    it("should only show a share code after a completed export", async () => {
        mockBackend([openai]);
        const prompt = "分享提供商「OpenAI」时，将一并分享保险箱凭据。";
        const password = "abc123";
        const exportProvider = vi.fn((args?: Record<string, unknown>) => args?.confirmedPrompt === prompt
            ? { status: "done", value: "test-share-code" }
            : { status: "confirm", prompt });
        mockInvokeHandler("export_llm_provider", exportProvider);
        render(<><LLMProviderConfig /><ConfirmHost /></>);
        for (const completed of [false, true]) {
            fireEvent.click(await screen.findByRole("button", { name: "分享提供商" }));
            fireEvent.change(screen.getByLabelText(/设置密码/), { target: { value: password } });
            fireEvent.change(screen.getByLabelText(/确认密码/), { target: { value: password } });
            fireEvent.click(screen.getByRole("button", { name: "确认导出" }));
            // 确认文案显示在应用内确认框里，而不是系统原生对话框
            const dialog = await screen.findByRole("alertdialog");
            expect(dialog).toHaveTextContent(prompt);
            fireEvent.click(screen.getByRole("button", { name: completed ? "包含 API Key 并生成分享码" : "取消" }));
            await waitFor(() => expect(screen.queryByRole("button", { name: "确认导出" })).not.toBeInTheDocument());
            if (completed) {
                const message = screen.getByLabelText("分享消息") as HTMLTextAreaElement;
                expect(message.value).toContain("test-share-code");
                expect(message.value).toContain(`密码：${password}`);
                fireEvent.click(screen.getByRole("checkbox", { name: "消息里包含密码" }));
                expect(message.value).not.toContain(password);
            } else {
                expect(screen.queryByLabelText("分享消息")).not.toBeInTheDocument();
                expect(toast.success).not.toHaveBeenCalledWith("导出成功");
            }
        }
        // 取消：只询问一次；确认：询问后带原文案重试一次
        expect(exportProvider).toHaveBeenCalledTimes(3);
        expect(exportProvider).toHaveBeenLastCalledWith(expect.objectContaining({ providerId: 1, confirmedPrompt: prompt }));
    });

    it("should keep the saved state and explain the error when disabling fails", async () => {
        mockBackend([openai]);
        mockInvokeHandler("update_llm_provider", () => { throw new Error("写入失败"); });
        render(<LLMProviderConfig />);
        const toggle = await screen.findByRole("switch", { name: "启用提供商" });
        fireEvent.click(toggle);
        await waitFor(() => expect(toast.error).toHaveBeenCalledWith(expect.stringContaining("写入失败")));
        expect(toggle).toBeChecked();
    });

    it("should open the type grid from the add button", async () => {
        mockBackend([openai]);
        render(<LLMProviderConfig />);
        fireEvent.click(await screen.findByRole("button", { name: "添加提供商" }));
        expect(await screen.findByTestId("wizard-step")).toHaveTextContent("选择 API 类型");
        expect(screen.queryByRole("combobox")).not.toBeInTheDocument();
        expect(screen.getByRole("button", { name: /Claude Code/ })).toBeInTheDocument();
    });

    it("should keep the wizard open when its draft turns the empty page into a list", async () => {
        mockBackend([]);
        mockInvokeHandler("update_llm_provider_config", () => undefined);
        mockInvokeHandler("preview_model_list", () => ({ available_models: [], missing_models: [] }));
        render(<LLMProviderConfig />);
        fireEvent.click(await screen.findByRole("button", { name: /添加第一个提供商/ }));
        fireEvent.click(await screen.findByRole("button", { name: /DeepSeek/ }));
        fireEvent.click(await screen.findByRole("button", { name: "下一步" }));
        expect(await screen.findByText(/接口没有返回模型/)).toBeInTheDocument();

        // 后端广播变更：列表刷新后出现草稿，页面从空状态切到列表布局
        await act(async () => { await emit("llm_provider_changed"); });
        await waitFor(() => expect(screen.getByTestId("provider-form")).toHaveTextContent("DeepSeek API"));
        expect(screen.getByTestId("wizard-step")).toHaveTextContent("3/3");
        expect(invoke).not.toHaveBeenCalledWith("delete_llm_provider", expect.anything());

        fireEvent.change(screen.getByLabelText("自定义模型"), { target: { value: "deepseek-chat" } });
        mockInvokeHandler("add_llm_model", () => ({}));
        fireEvent.click(screen.getByRole("button", { name: "添加" }));
        fireEvent.click(screen.getByRole("button", { name: "完成" }));
        await waitFor(() => expect(screen.queryByTestId("wizard-step")).not.toBeInTheDocument());
        expect(invoke).toHaveBeenCalledWith("update_llm_provider", expect.objectContaining({ id: 7, isEnabled: true }));
        expect(invoke).not.toHaveBeenCalledWith("delete_llm_provider", expect.anything());
    });

    it("should hide local agent types on mobile", async () => {
        platformState.value = "android";
        mockBackend([openai]);
        render(<LLMProviderConfig />);
        fireEvent.click((await screen.findAllByRole("button", { name: "添加提供商" }))[0]);
        expect(await screen.findByRole("button", { name: /OpenAI API/ })).toBeInTheDocument();
        expect(screen.queryByRole("button", { name: /Claude Code/ })).not.toBeInTheDocument();
        expect(screen.queryByText("本地智能体")).not.toBeInTheDocument();
    });
});
