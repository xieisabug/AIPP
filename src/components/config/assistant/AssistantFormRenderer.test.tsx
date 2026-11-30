import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useForm } from "react-hook-form";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { AssistantFormRenderer, classifyAssistantFieldTab } from "./AssistantFormRenderer";

const isMobile = vi.hoisted(() => vi.fn(() => true));
vi.mock("@/hooks/use-platform", () => ({ useIsMobilePlatform: isMobile }));
vi.mock("@/hooks/useFilteredModels", () => ({
    useFilteredModels: () => ({ models: [], loading: false, error: null }),
}));
vi.mock("@/hooks/useFilteredProviders", () => ({
    useFilteredProviders: () => ({ providers: [], loading: false, error: null }),
}));
vi.mock("@/hooks/useMcpServers", () => ({
    useMcpServers: () => ({ mcpServers: [], loading: false, error: null }),
}));

function Wrapper(props: Omit<React.ComponentProps<typeof AssistantFormRenderer>, "form">) {
    const form = useForm();
    return <AssistantFormRenderer {...props} form={form} />;
}

const baseProps = {
    butlerEnabled: false,
    currentAssistant: {
        assistant: { id: 5, name: "Test assistant", description: "saved", assistant_type: 2 },
        model: [],
        model_configs: [],
        prompts: [],
    },
    formConfig: [],
    isDirty: false,
    assistantConfigApi: { clearFieldValue: vi.fn(), changeFieldValue: vi.fn() },
    onSave: vi.fn(),
} as unknown as Omit<React.ComponentProps<typeof AssistantFormRenderer>, "form">;

describe("AssistantFormRenderer 5-tab classification and mobile capability", () => {
    beforeEach(() => {
        clearAllMockHandlers();
        isMobile.mockReturnValue(true);
    });

    it.each([
        [1, 0, false, "切换为智能体助手", false],
        [1, 4, false, "切换为普通对话助手", false],
        [5, 2, false, "目前仅支持普通对话助手与智能体助手互相切换", true],
        [5, 0, true, "请先保存或放弃当前修改，再切换类型", true],
        [5, 0, false, "切换为智能体助手", false],
        [5, 4, false, "切换为普通对话助手", false],
    ] as const)("shows the desktop switch hint for assistant %s, type %s, dirty %s", async (id, type, dirty, hint, disabled) => {
        isMobile.mockReturnValue(false);
        mockInvokeHandler("get_default_new_chat_assistant", () => id);
        const detail = baseProps.currentAssistant!;
        const onEdit = vi.fn();
        render(<Wrapper {...baseProps} currentAssistant={{ ...detail, assistant: { ...detail.assistant, id, assistant_type: type } }}
            isDirty={dirty} onEdit={onEdit} />);
        const trigger = screen.getByRole("button", { name: "切换类型" });
        expect(trigger).toHaveAttribute("title", hint);
        expect(trigger).toHaveTextContent(/^$/);
        expect(trigger).toHaveProperty("disabled", disabled);
        const edit = screen.getByRole("button", { name: "编辑资料与形象" });
        expect(edit).toHaveAttribute("title", "编辑资料与形象");
        expect(edit).toHaveTextContent(/^$/);
        fireEvent.click(edit);
        expect(onEdit).toHaveBeenCalledOnce();
        expect(await screen.findByRole("button", { name: "当前新对话默认助手" })).toBeDisabled();
    });

    it("should enable saving only when the assistant has unsaved changes and no save is pending", async () => {
        mockInvokeHandler("get_assistant_execution_capability", () => ({ available: true, issues: [] }));
        const view = render(<Wrapper {...baseProps} />);
        const save = await screen.findByRole("button", { name: "保存配置" });
        expect(save).toBeDisabled();

        view.rerender(<Wrapper {...baseProps} isDirty />);
        expect(save).toBeEnabled();
        view.rerender(<Wrapper {...baseProps} isDirty isSaving />);
        expect(save).toBeDisabled();
        view.rerender(<Wrapper {...baseProps} />);
        expect(save).toBeDisabled();
    });

    it("classifies assistant fields into role, tools, permissions, and advanced tabs", () => {
        expect(classifyAssistantFieldTab({ key: "prompt", config: { type: "textarea", label: "Prompt" } })).toBe("role");
        expect(classifyAssistantFieldTab({ key: "mcp_config", config: { type: "custom", label: "MCP" } })).toBe("tools");
        expect(classifyAssistantFieldTab({ key: "skills_config", config: { type: "custom", label: "Skills" } })).toBe("tools");
        expect(classifyAssistantFieldTab({ key: "workspace_config", config: { type: "custom", label: "Workspace" } })).toBe("permissions");
        expect(classifyAssistantFieldTab({ key: "tool_review_mode", config: { type: "select", label: "Review" } })).toBe("permissions");
        expect(classifyAssistantFieldTab({ key: "temperature", config: { type: "input", label: "Temp" } })).toBe("advanced");
        expect(
            classifyAssistantFieldTab({
                key: "plugin::1::enabled",
                section: "extension",
                config: { type: "checkbox", label: "Plugin" },
            })
        ).toBe("advanced");
    });

    it.each([0, 4])("renders the 5-tab layout for compatible assistant type %s", async (assistantType) => {
        mockInvokeHandler("get_assistant_execution_capability", () => ({ available: true, issues: [] }));
        render(
            <Wrapper
                {...baseProps}
                currentAssistant={{
                    ...baseProps.currentAssistant!,
                    assistant: { ...baseProps.currentAssistant!.assistant, assistant_type: assistantType },
                }}
                formConfig={[
                    { key: "mcp_config", config: { type: "custom", label: "MCP", customRender: () => <div>mcp</div> } },
                    { key: "skills_config", config: { type: "custom", label: "Skills", customRender: () => <div>skills</div> } },
                    { key: "plugin::1::enabled", section: "extension", config: { type: "checkbox", label: "Plugin" } },
                ]}
            />
        );
        expect(await screen.findByRole("tab", { name: /角色与模型/ })).toBeTruthy();
        expect(screen.getByRole("tab", { name: /能力与工具/ })).toBeTruthy();
        expect(screen.getByRole("tab", { name: /权限与工作区/ })).toBeTruthy();
        expect(screen.getByRole("tab", { name: /参数与高级/ })).toBeTruthy();
        expect(screen.getByRole("tab", { name: /记忆/ })).toBeTruthy();
    });

    it("keeps an incompatible assistant read-only", async () => {
        mockInvokeHandler("get_assistant_execution_capability", () => ({
            available: false,
            issues: [{ capability: "local_cli_agent", reason: "desktop only" }],
        }));
        render(<Wrapper {...baseProps} />);
        expect(await screen.findByText("desktop only")).toBeTruthy();
        expect(screen.getByText(/移动端只读/)).toBeTruthy();
        expect(screen.queryByRole("tab", { name: /角色与模型/ })).toBeNull();
    });

    it("shows the failure and keeps the form read-only if capability lookup fails", async () => {
        mockInvokeHandler("get_assistant_execution_capability", () => {
            throw new Error("capability offline");
        });
        render(<Wrapper {...baseProps} />);
        expect(await screen.findByText(/能力校验失败.*capability offline/)).toBeTruthy();
        expect(screen.getByText(/移动端只读/)).toBeTruthy();
        expect(screen.queryByRole("tab", { name: /角色与模型/ })).toBeNull();
    });
});
