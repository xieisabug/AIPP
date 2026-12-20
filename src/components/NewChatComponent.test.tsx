import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { emit } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import NewChatComponent from "./NewChatComponent";
import { open } from "@tauri-apps/plugin-dialog";
import { navigateMobile, subscribeMobileConfigNavigation } from "../mobile/navigation";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
const layout = vi.hoisted(() => ({ isNarrow: false, isMobilePlatform: false }));

vi.mock("@tauri-apps/api/core", () => ({
    invoke: (...args: unknown[]) => invokeMock(...args),
}));

vi.mock("../hooks/use-mobile", () => ({
    useIsMobile: () => layout.isNarrow,
}));

vi.mock("../hooks/use-platform", async (importOriginal) => ({
    ...await importOriginal<typeof import("../hooks/use-platform")>(),
    useIsMobilePlatform: () => layout.isMobilePlatform,
}));

describe("NewChatComponent Agent Plan mode", () => {
    beforeEach(() => {
        invokeMock.mockReset();
        layout.isNarrow = false;
        layout.isMobilePlatform = false;
    });

    it("shows the primary workspace and extra count on the trigger until opened and retains explicit removals", async () => {
        const workspaces = ["app", "lib"].map((name, index) => ({
            slot_key: name, path: `E:/${name}`, repo_name: name, is_primary: index === 0,
            source: "assistant_workspace", exists: true, trusted: true,
        }));
        invokeMock.mockImplementation(async (command: string) => {
            if (command === "get_assistant_workspaces_preview") return { is_agent: true, multi_workspace: true, workspaces };
            if (command === "get_assistant") return { assistant: { assistant_type: 4 }, model: [], model_configs: [] };
            return [];
        });
        const onChange = vi.fn();
        render(<NewChatComponent selectedAssistant={1} setSelectedAssistant={vi.fn()}
            assistants={[{ id: 1, name: "Agent", assistant_type: 4 }]} selectedModel="" selectedEffort=""
            onAgentConfigChange={vi.fn()} onInitialWorkspacesChange={onChange} />);
        const trigger = await screen.findByRole("button", { name: "配置本次对话工作区" });
        expect(trigger).toHaveTextContent("app+1");
        expect(trigger).toHaveAttribute("aria-expanded", "false");
        expect(trigger).toHaveAttribute("title", "本次对话工作区：app 等 2 个目录");
        expect(screen.queryByTitle("移除工作区")).not.toBeInTheDocument();
        expect(screen.queryByText("本次对话工作区")).not.toBeInTheDocument();

        fireEvent.click(trigger);
        expect(trigger).toHaveAttribute("aria-expanded", "true");
        fireEvent.click(await screen.findByTitle("移除工作区"));
        expect(onChange).toHaveBeenLastCalledWith([
            expect.objectContaining({ slot_key: "app", is_primary: true }),
            expect.objectContaining({ slot_key: "lib", origin: "removed", trusted: false }),
        ]);
        expect(trigger).toHaveAttribute("title", "本次对话工作区：app（已调整）");
    });

    it("adds a mixed selection to the draft once and preserves its primary workspace", async () => {
        vi.mocked(open).mockResolvedValueOnce(["D:/PRIMARY/", "D:/repo", "D:/notes"]);
        invokeMock.mockImplementation(async (command, args) => {
            if (command === "get_assistant_workspaces_preview") return { multi_workspace: true, workspaces: [
                { path: "D:/primary", slot_key: "primary", is_primary: true, repo_name: "primary", exists: true, trusted: true },
            ] };
            if (command === "list_repo_worktrees") {
                if (args.repoPath === "D:/notes") throw new Error("not a Git repository");
                return { repo_root: "D:/repo", worktrees: [{ path: "D:/repo", branch: "main" }] };
            }
            if (command === "get_assistant") return { assistant: { assistant_type: 0 }, model: [], model_configs: [] };
            return [];
        });
        const onChange = vi.fn();
        const user = userEvent.setup();
        render(<NewChatComponent selectedAssistant={1} setSelectedAssistant={vi.fn()}
            assistants={[{ id: 1, name: "助手", assistant_type: 0 }]} selectedModel="" selectedEffort=""
            onAgentConfigChange={vi.fn()} onInitialWorkspacesChange={onChange} />);
        await user.click(await screen.findByRole("button", { name: "配置本次对话工作区" }));
        await user.click(await screen.findByRole("button", { name: "添加目录" }));
        await waitFor(() => expect(onChange).toHaveBeenLastCalledWith([
            expect.objectContaining({ path: "D:/primary", is_primary: true }),
            expect.objectContaining({ path: "D:/repo", origin: "added", sort_order: 1 }),
            expect.objectContaining({ path: "D:/notes", origin: "added", sort_order: 2 }),
        ]));
    });

    it("closes the workspace dialog when switching assistants", async () => {
        invokeMock.mockImplementation(async (command: string, args?: { assistantId?: number }) => {
            if (command === "get_assistant_workspaces_preview") {
                return { multi_workspace: true, workspaces: args?.assistantId === 1 ? [
                    { path: "E:/aipp", slot_key: "aipp", is_primary: true, repo_name: "aipp", exists: true, trusted: true },
                ] : [] };
            }
            if (command === "get_assistant") return { assistant: { assistant_type: 0 }, model: [], model_configs: [] };
            return [];
        });
        const assistants = [{ id: 1, name: "助手一", assistant_type: 0 }, { id: 2, name: "助手二", assistant_type: 0 }];
        const { rerender } = render(<NewChatComponent selectedAssistant={1} setSelectedAssistant={vi.fn()}
            assistants={assistants} selectedModel="" selectedEffort="" onAgentConfigChange={vi.fn()} />);
        fireEvent.click(await screen.findByRole("button", { name: "配置本次对话工作区" }));
        expect(await screen.findByText("本次对话工作区")).toBeVisible();

        rerender(<NewChatComponent selectedAssistant={2} setSelectedAssistant={vi.fn()}
            assistants={assistants} selectedModel="" selectedEffort="" onAgentConfigChange={vi.fn()} />);
        await waitFor(() => expect(screen.queryByText("本次对话工作区")).not.toBeInTheDocument());
        const trigger = await screen.findByRole("button", { name: "配置本次对话工作区" });
        expect(trigger).toHaveAttribute("title", "本次对话工作区（未添加）");
    });

    it("窄桌面保留模型和强度，切到没有强度的模型后清空该项，切回时恢复默认值", async () => {
        layout.isNarrow = true;
        const onChange = vi.fn();
        invokeMock.mockImplementation(async command => {
            if (command === "get_assistant") return { assistant: { assistant_type: 4 } };
            if (command === "get_agent_model_options") return [
                { code: "a%%3", name: "模型 A", efforts: ["low", "high"], default_effort: "high" },
                { code: "b%%3", name: "模型 B", efforts: [] },
            ];
            if (command === "get_assistant_workspaces_preview") return { multi_workspace: true, workspaces: [] };
            return [];
        });
        const user = userEvent.setup();
        const view = (model: string, effort: string) => (
            <NewChatComponent selectedAssistant={1} setSelectedAssistant={vi.fn()}
                assistants={[{ id: 1, name: "Agent", assistant_type: 4 }]} selectedModel={model} selectedEffort={effort}
                onAgentConfigChange={onChange} />
        );
        const { rerender } = render(view("a%%3", "high"));
        expect(await screen.findByRole("button", { name: "选择强度" })).toHaveTextContent("high");
        expect(screen.getByRole("button", { name: "配置本次对话工作区" })).toHaveTextContent("工作区");
        await user.click(screen.getByRole("button", { name: "选择模型" }));
        await user.click(screen.getByRole("button", { name: "模型 B" }));
        expect(onChange).toHaveBeenLastCalledWith("b%%3", "");
        rerender(view("b%%3", ""));
        expect(screen.queryByRole("button", { name: "选择强度" })).toBeNull();
        await user.click(screen.getByRole("button", { name: "选择模型" }));
        await user.click(screen.getByRole("button", { name: "模型 A" }));
        expect(onChange).toHaveBeenLastCalledWith("a%%3", "high");
        rerender(view("a%%3", "high"));
        expect(screen.getByRole("button", { name: "选择强度" })).toBeVisible();
    });

    it("updates the open Codex picker without resetting the chosen model or effort", async () => {
        const onChange = vi.fn();
        const options = ["Alpha", "Beta"].map(name => ({
            code: name + "%%3", name, provider_id: 3, efforts: ["low", "high"], default_effort: "low",
        }));
        let updated = false;
        invokeMock.mockImplementation(async (command: string) => {
            if (command === "get_assistant") return { assistant: { assistant_type: 4 }, model: [], model_configs: [] };
            if (command === "get_assistant_workspaces_preview") return { driver_id: "codex_app_server", workspaces: [] };
            if (command === "get_agent_model_options") return updated
                ? [...options, { ...options[0], name: "Gamma", code: "Gamma%%3" }] : options;
            return [];
        });
        const user = userEvent.setup();
        render(<NewChatComponent selectedAssistant={1} setSelectedAssistant={vi.fn()}
            assistants={[{ id: 1, name: "Agent", assistant_type: 4 }]} selectedModel="Beta%%3" selectedEffort="high"
            onAgentConfigChange={onChange} />);
        await waitFor(() => expect(onChange).toHaveBeenCalledWith("Alpha%%3", "low"));
        onChange.mockClear();
        await user.click(screen.getByRole("button", { name: "选择模型" }));
        expect(screen.queryByText("Gamma")).toBeNull();
        updated = true;
        await emit("codex-models-changed");
        expect(await screen.findByText("Gamma")).toBeVisible();
        expect(onChange).not.toHaveBeenCalled();
    });

    it.each([
        ["codex_app_server", "Codex"],
        ["claude_sdk", "Claude Code"],
    ])("keeps Plan out of the new-chat config row for %s", async () => {
        invokeMock.mockImplementation((command: string) => {
            if (command === "get_assistant") {
                return Promise.resolve({ assistant: { assistant_type: 4 }, model: [], model_configs: [] });
            }
            if (command === "get_agent_model_options") {
                return Promise.resolve([]);
            }
            if (command === "get_codex_agent_defaults") {
                return Promise.resolve(null);
            }
            return Promise.reject(new Error(`unexpected command: ${command}`));
        });

        render(
            <NewChatComponent
                selectedAssistant={1}
                setSelectedAssistant={vi.fn()}
                assistants={[{ id: 1, name: "Agent", assistant_type: 4 }]}
                selectedModel=""
                selectedEffort=""
                onAgentConfigChange={vi.fn()}
            />,
        );

        await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("get_assistant", { assistantId: 1 }));
        expect(screen.queryByRole("button", { name: "Plan" })).not.toBeInTheDocument();
    });
});

describe("NewChatComponent home hints", () => {
    it.each([
        { isNarrow: false, isMobilePlatform: false },
        { isNarrow: true, isMobilePlatform: false },
        { isNarrow: false, isMobilePlatform: true },
        { isNarrow: true, isMobilePlatform: true },
    ])("should offer platform hints when layout is $isNarrow and platform is $isMobilePlatform", async (scenario) => {
        Object.assign(layout, scenario);
        invokeMock.mockImplementation((command: string) => {
            if (command === "get_llm_providers") return Promise.resolve([{ id: 1 }]);
            if (command === "get_assistant") return Promise.resolve({ assistant: { assistant_type: 0 } });
            return Promise.reject(new Error(`unexpected command: ${command}`));
        });
        render(
            <NewChatComponent
                selectedAssistant={1}
                setSelectedAssistant={vi.fn()}
                assistants={[{ id: 1, name: "普通助手", assistant_type: 0 }]}
                selectedModel=""
                selectedEffort=""
                onAgentConfigChange={vi.fn()}
            />,
        );
        await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("get_llm_providers"));
        if (scenario.isMobilePlatform) {
            expect(screen.getByText(/添加文件或拍照/)).toBeVisible();
            expect(screen.queryByText("快捷命令")).not.toBeInTheDocument();
        } else {
            expect(screen.getByText("快捷命令")).toBeVisible();
            expect(screen.queryByRole("button", { name: "快捷命令" })).not.toBeInTheDocument();
        }
    });

    it("手机顶栏切换助手，不能选择本机 Agent，选完关闭底部面板", async () => {
        layout.isMobilePlatform = true;
        invokeMock.mockImplementation(async command => command === "get_assistant"
            ? { assistant: { assistant_type: 0 } } : []);
        const user = userEvent.setup();
        const setSelectedAssistant = vi.fn();
        const target = document.createElement("div");
        document.body.appendChild(target);
        try {
            render(<NewChatComponent mobileAssistantTarget={target} selectedAssistant={1}
                setSelectedAssistant={setSelectedAssistant}
                assistants={[{ id: 1, name: "普通助手" }, { id: 2, name: "Codex", assistant_type: 4 }, { id: 3, name: "翻译" }]}
                selectedModel="" selectedEffort="" onAgentConfigChange={vi.fn()} />);
            const trigger = screen.getByRole("button", { name: "普通助手" });
            expect(target).toContainElement(trigger);
            await user.click(trigger);
            expect(screen.getByRole("button", { name: /Codex/ })).toBeDisabled();
            await user.click(screen.getByRole("button", { name: "翻译" }));
            expect(setSelectedAssistant).toHaveBeenCalledWith(3);
            expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
        } finally {
            target.remove();
        }
    });
});

describe("NewChatComponent setup guide (#155)", () => {
    beforeEach(() => {
        invokeMock.mockReset();
        layout.isNarrow = false;
        layout.isMobilePlatform = true;
    });

    const renderWith = (assistantModel: { provider_id: number; model_code: string } | null, hasAssistant = true) => {
        invokeMock.mockImplementation((command: string) => {
            if (command === "get_llm_providers") return Promise.resolve([{ id: 1, is_enabled: true }]);
            if (command === "get_models_for_select") return Promise.resolve([{ code: "m1", llm_provider_id: 1 }]);
            if (command === "get_assistant") {
                return Promise.resolve({ assistant: { assistant_type: 0 }, model: assistantModel ? [assistantModel] : [], model_configs: [] });
            }
            return Promise.resolve(null);
        });
        render(
            <NewChatComponent
                selectedAssistant={hasAssistant ? 1 : -1}
                setSelectedAssistant={vi.fn()}
                assistants={hasAssistant ? [{ id: 1, name: "助手", assistant_type: 0 }] : []}
                selectedModel=""
                selectedEffort=""
                onAgentConfigChange={vi.fn()}
            />,
        );
    };

    it("guides to fix the assistant when its bound model is gone even though a provider exists", async () => {
        renderWith({ provider_id: 9, model_code: "deleted" });
        expect(await screen.findByText(/当前助手的模型不可用/)).toBeInTheDocument();
        expect(screen.getByRole("button", { name: "配置助手" })).toBeInTheDocument();
    });

    it("hides the guide when provider, model and assistant binding are all usable", async () => {
        renderWith({ provider_id: 1, model_code: "m1" });
        await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("get_models_for_select"));
        await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("get_assistant", { assistantId: 1 }));
        expect(document.querySelector('[data-aipp-slot="chat-new-conversation-setup-guide"]')).toBeNull();
        expect(screen.getByText(/添加文件或拍照/)).toBeInTheDocument();
    });

    it("should retain the assistant destination when settings has not mounted at click time", async () => {
        renderWith({ provider_id: 9, model_code: "deleted" });
        fireEvent.click(await screen.findByRole("button", { name: "配置助手" }));
        const receive = vi.fn();
        const unsubscribe = subscribeMobileConfigNavigation(receive);
        try {
            expect(receive).toHaveBeenCalledExactlyOnceWith({ menu: "assistant-config", subNav: undefined });
        } finally {
            unsubscribe();
            navigateMobile("chat_ui");
        }
    });

    it("should open the add action from the empty setup guide when mobile settings mounts", async () => {
        renderWith(null, false);
        fireEvent.click(await screen.findByRole("button", { name: "创建助手" }));
        const receive = vi.fn();
        const unsubscribe = subscribeMobileConfigNavigation(receive);
        try {
            expect(receive).toHaveBeenCalledExactlyOnceWith({ menu: "assistant-config", subNav: "create" });
        } finally {
            unsubscribe();
            navigateMobile("chat_ui");
        }
    });
});

describe("NewChatComponent setup guide placement on desktop", () => {
    beforeEach(() => {
        invokeMock.mockReset();
        layout.isNarrow = false;
        layout.isMobilePlatform = false;
    });

    const renderDesktop = (providers: Array<{ id: number; is_enabled: boolean }>, assistantModel: { provider_id: number; model_code: string }) => {
        invokeMock.mockImplementation((command: string) => {
            if (command === "get_llm_providers") return Promise.resolve(providers);
            if (command === "get_models_for_select") return Promise.resolve(providers.length ? [{ code: "m1", llm_provider_id: 1 }] : []);
            if (command === "get_assistant") {
                return Promise.resolve({ assistant: { assistant_type: 0 }, model: [assistantModel], model_configs: [] });
            }
            return Promise.resolve(null);
        });
        render(
            <NewChatComponent
                selectedAssistant={1}
                setSelectedAssistant={vi.fn()}
                assistants={[{ id: 1, name: "快速使用助手", assistant_type: 0 }]}
                selectedModel=""
                selectedEffort=""
                onAgentConfigChange={vi.fn()}
            />,
        );
    };

    it("attaches the notice below the assistant selector instead of inside the usage hints", async () => {
        renderDesktop([{ id: 1, is_enabled: true }], { provider_id: 9, model_code: "deleted" });
        const notice = (await screen.findByText(/当前助手的模型不可用/)).closest('[data-aipp-slot="chat-new-conversation-setup-guide"]');
        expect(notice).not.toBeNull();
        const hints = document.querySelector('[data-aipp-slot="chat-new-conversation-hint"]');
        const select = document.querySelector('[data-aipp-slot="chat-new-conversation-assistant-select"]');
        expect(hints?.contains(notice)).toBe(false);
        expect(select!.compareDocumentPosition(notice!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
        // 桌面不使用移动端的 44px 触控高度
        const assistantButton = screen.getByRole("button", { name: "配置助手" });
        expect(assistantButton.className).not.toContain("min-h-11");
        expect(screen.getByRole("button", { name: "配置模型提供商" })).toBeInTheDocument();
    });

    it("offers only the provider entry when no provider exists", async () => {
        renderDesktop([], { provider_id: 1, model_code: "m1" });
        expect(await screen.findByText(/还没有模型提供商/)).toBeInTheDocument();
        expect(screen.getByRole("button", { name: "配置模型提供商" })).toBeInTheDocument();
        expect(screen.queryByRole("button", { name: "配置助手" })).not.toBeInTheDocument();
        expect(screen.queryByRole("button", { name: "创建助手" })).not.toBeInTheDocument();
    });

    it("should open settings once and keep the current assistant when creating from the menu", async () => {
        const user = userEvent.setup();
        renderDesktop([{ id: 1, is_enabled: true }], { provider_id: 1, model_code: "m1" });
        const selector = screen.getByRole("button", { name: "快速使用助手" });
        selector.focus();
        await user.keyboard("{ArrowDown}");
        expect(screen.getByRole("menuitemradio", { name: "快速使用助手" })).toBeChecked();
        const create = screen.getByRole("menuitem", { name: "创建助手" });
        await user.keyboard("{End}");
        await waitFor(() => expect(create).toHaveFocus());
        await user.keyboard("{Enter}");
        expect(invokeMock.mock.calls.filter(([command]) => command === "open_config_window")).toEqual([
            ["open_config_window", { navigation: { menu: "assistant-config", subNav: "create" } }],
        ]);
        expect(selector).toHaveTextContent("快速使用助手");
        expect(screen.queryByRole("menu")).not.toBeInTheDocument();
    });
});
