import type { ReactNode } from "react";
import { StrictMode, useState } from "react";
import { Controller, type UseFormReturn } from "react-hook-form";
import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import AssistantConfig from "./AssistantConfig";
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
vi.mock("./AddAssistantDialog", () => ({
    default: ({ open, onOpenChange, onAssistantAdded }: {
        open: boolean; onOpenChange: (open: boolean) => void; onAssistantAdded: (assistant: AssistantDetail) => void;
    }) => open ? <div role="dialog" aria-label="新增助手">
        <button onClick={() => onOpenChange(false)}>取消</button>
        <button onClick={() => { onAssistantAdded(detail(7)); onOpenChange(false); }}>完成</button>
    </div> : null,
}));
vi.mock("./assistant/AssistantDialogs", () => ({ AssistantDialogs: () => null }));
vi.mock("@/hooks/assistant/useAssistantFormConfig", () => ({
    useAssistantFormConfig: ({ pluginAssistantConfigValues }: { pluginAssistantConfigValues: Record<string, unknown> }) => ({ formConfig: pluginAssistantConfigValues }),
}));
vi.mock("./assistant/AssistantFormRenderer", () => ({
    // Mirror production Controller-driven inputs so reset()/setValue re-render the DOM.
    AssistantFormRenderer: ({ currentAssistant, form, formConfig, onCopy, onSave }: {
        currentAssistant: AssistantDetail; form: UseFormReturn; formConfig: Record<string, unknown>; onCopy?: () => void; onSave?: () => void;
    }) => <>
        <div data-testid="selected">{currentAssistant.assistant.id}</div>
        <Controller
            control={form.control}
            name="prompt"
            render={({ field }) => <input aria-label="prompt" {...field} value={field.value ?? ""} />}
        />
        <Controller
            control={form.control}
            name="plugin::8::note"
            render={({ field }) => <input aria-label="plugin" {...field} value={field.value ?? ""} />}
        />
        {/* Like production mcp_config/skills_config: registered but absent from reset() values. */}
        <Controller
            control={form.control}
            name="mcp_config"
            render={() => <span />}
        />
        <div data-testid="plugin-state">{String(formConfig["plugin::8::note"] ?? "")}</div>
        <button onClick={onCopy}>copy</button>
        <button type="button" onClick={() => { void onSave?.(); }}>保存配置</button>
    </>,
}));

const plugins = [{ pluginId: 8, code: "test", name: "test", pluginType: [],
    contributions: { assistantFormFields: [{ key: "note", type: "text", label: "note" }] },
}] as unknown as LoadedPlugin[];
const detail = (id: number): AssistantDetail => ({
    assistant: { id, name: "assistant-" + id, assistant_type: 0, description: null, is_addition: false, created_time: "now" },
    prompts: [{ id, assistant_id: id, prompt: "prompt-" + id, created_time: "now" }],
    model: [], model_configs: [], prompt_params: [], mcp_configs: [], mcp_tool_configs: [],
});
const config = (id: number) => [{ configId: id, pluginId: 8, assistantId: id, configKey: "note", configValue: "plugin-" + id }];

function setup(firstId = 1) {
    let ids = [firstId, 2, 3];
    let resolve!: (value: ReturnType<typeof config>) => void;
    const pending = new Promise<ReturnType<typeof config>>((done) => { resolve = done; });
    mockInvokeHandler("get_assistants", () => ids.map((id) => detail(id).assistant));
    mockInvokeHandler("get_assistant", (args) => detail(Number(args?.assistantId)));
    const readPlugin = vi.fn((args?: Record<string, unknown>) =>
        Number(args?.assistantId) === 2 ? pending : config(Number(args?.assistantId)));
    mockInvokeHandler("get_plugin_assistant_configs", readPlugin);
    render(<AssistantConfig pluginList={plugins} navigateTo={() => undefined} />);
    const waitForFallback = async () => {
        await waitFor(() => expect(readPlugin).toHaveBeenCalledWith({ assistantId: 2, pluginId: 8 }));
        expect(screen.getByTestId("selected")).toHaveTextContent(String(firstId));
        expect(screen.getByLabelText("prompt")).toHaveValue(`prompt-${firstId}`);
        expect(screen.getByLabelText("plugin")).toHaveValue(`plugin-${firstId}`);
    };
    return { removeFirst: () => { ids = [2, 3]; }, resolve, waitForFallback };
}

describe("AssistantConfig sync selection", () => {
    afterEach(() => { clearAllMockHandlers(); vi.clearAllMocks(); });

    it.each([{ ids: [] }, { ids: [1, 3] }])("should open add once and allow a later request with initial assistants $ids", async ({ ids }) => {
        mockInvokeHandler("get_assistants", () => ids.map(id => detail(id).assistant));
        mockInvokeHandler("get_assistant", args => detail(Number(args?.assistantId)));
        mockInvokeHandler("get_plugin_assistant_configs", () => []);
        function Harness() {
            const [target, setTarget] = useState<string | undefined>("create");
            return <>
                <button onClick={() => setTarget("create")}>再次请求添加</button>
                <AssistantConfig pluginList={plugins} navigateTo={() => undefined} subNav={target}
                    onSubNavConsumed={() => setTarget(undefined)} />
            </>;
        }
        render(<StrictMode><Harness /></StrictMode>);
        expect(await screen.findByRole("dialog", { name: "新增助手" })).toBeVisible();
        fireEvent.click(screen.getByRole("button", { name: "取消" }));
        await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
        fireEvent.click(screen.getByRole("button", { name: "再次请求添加" }));
        expect(await screen.findByRole("dialog", { name: "新增助手" })).toBeVisible();
        fireEvent.click(screen.getByRole("button", { name: "完成" }));
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-7"));
        expect(screen.getByTestId("selected")).toHaveTextContent("7");
    });

    it("selects the assistant requested when settings open", async () => {
        mockInvokeHandler("get_assistants", () => [1, 2, 3].map((id) => detail(id).assistant));
        mockInvokeHandler("get_assistant", (args) => detail(Number(args?.assistantId)));
        mockInvokeHandler("get_plugin_assistant_configs", (args) => config(Number(args?.assistantId)));
        const consumed = vi.fn();
        render(<AssistantConfig pluginList={plugins} navigateTo={() => undefined} subNav="2" onSubNavConsumed={consumed} />);
        await waitFor(() => expect(screen.getByTestId("selected")).toHaveTextContent("2"));
        expect(screen.getByLabelText("prompt")).toHaveValue("prompt-2");
        expect(consumed).toHaveBeenCalled();
    });

    it("still selects the requested assistant when effects replay and the parent clears subNav only after selection", async () => {
        const readList = vi.fn(() => [1, 2, 3].map(id => detail(id).assistant));
        const readDetail = vi.fn((args?: Record<string, unknown>) => detail(Number(args?.assistantId)));
        mockInvokeHandler("get_assistants", readList);
        mockInvokeHandler("get_assistant", readDetail);
        mockInvokeHandler("get_plugin_assistant_configs", (args) => config(Number(args?.assistantId)));
        function Harness() {
            const [subNav, setSubNav] = useState<string | undefined>("2");
            return <StrictMode>
                <AssistantConfig pluginList={plugins} navigateTo={() => undefined} subNav={subNav}
                    onSubNavConsumed={() => setSubNav(undefined)} />
            </StrictMode>;
        }
        render(<Harness />);
        await waitFor(() => expect(screen.getByTestId("selected")).toHaveTextContent("2"));
        expect(screen.getByLabelText("prompt")).toHaveValue("prompt-2");
        expect(readList).toHaveBeenCalledOnce();
        expect(readDetail).toHaveBeenCalledExactlyOnceWith({ assistantId: 2 });
    });

    it("switches to the requested assistant when settings is already open on another assistant", async () => {
        mockInvokeHandler("get_assistants", () => [1, 2, 3].map((id) => detail(id).assistant));
        mockInvokeHandler("get_assistant", (args) => detail(Number(args?.assistantId)));
        mockInvokeHandler("get_plugin_assistant_configs", (args) => config(Number(args?.assistantId)));
        const view = render(<AssistantConfig pluginList={plugins} navigateTo={() => undefined} />);
        await waitFor(() => expect(screen.getByTestId("selected")).toHaveTextContent("1"));
        view.rerender(<AssistantConfig pluginList={plugins} navigateTo={() => undefined} subNav="3" onSubNavConsumed={() => undefined} />);
        await waitFor(() => expect(screen.getByTestId("selected")).toHaveTextContent("3"));
        expect(screen.getByLabelText("prompt")).toHaveValue("prompt-3");
    });

    it("keeps a single placeholder until both the detail and plugin values are ready", async () => {
        let finishDetail!: () => void;
        let finishPlugin!: () => void;
        mockInvokeHandler("get_assistants", () => [detail(1).assistant]);
        mockInvokeHandler("get_assistant", () => new Promise(resolve => { finishDetail = () => resolve(detail(1)); }));
        mockInvokeHandler("get_plugin_assistant_configs", () => new Promise(resolve => {
            finishPlugin = () => resolve(config(1));
        }));
        render(<AssistantConfig pluginList={plugins} navigateTo={() => undefined} />);
        const placeholder = screen.getByText("正在加载助手配置…");
        await waitFor(() => {
            expect(finishDetail).toBeDefined();
            expect(finishPlugin).toBeDefined();
        });
        await act(async () => finishDetail());
        expect(placeholder).toBeInTheDocument();
        expect(screen.queryByLabelText("prompt")).toBeNull();
        await act(async () => finishPlugin());
        expect(screen.getByLabelText("prompt")).toHaveValue("prompt-1");
        expect(screen.getByLabelText("plugin")).toHaveValue("plugin-1");
        expect(placeholder).not.toBeInTheDocument();
    });

    it("preserves a dirty prompt on external refresh while allowing explicit selection", async () => {
        setup();
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-1"));
        fireEvent.change(screen.getByLabelText("prompt"), { target: { value: "unsaved" } });
        await act(async () => { await emit("mcp_state_changed"); });
        await act(async () => { await new Promise(resolve => setTimeout(resolve, 150)); });
        expect(screen.getByLabelText("prompt")).toHaveValue("unsaved");
        expect(screen.getByTestId("selected")).toHaveTextContent("1");
        fireEvent.click(screen.getByRole("button", { name: "assistant-3" }));
        // #157: dirty leave prompts save/discard instead of silently dropping edits
        await waitFor(() => expect(screen.getByText("有未保存的助手配置")).toBeInTheDocument());
        fireEvent.click(screen.getByRole("button", { name: "放弃" }));
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-3"));
    });

    it("should keep copied assistant form when an older refresh finishes", async () => {
        const state = setup(5);
        let finishCopy!: () => void;
        mockInvokeHandler("copy_assistant", () => new Promise(resolve => { finishCopy = () => resolve(detail(4)); }));
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-5"));
        fireEvent.click(screen.getByRole("button", { name: "copy" }));
        state.removeFirst();
        await act(async () => { await emit("assistant_list_changed"); });
        await state.waitForFallback();
        await act(async () => finishCopy());
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-4"));
        await act(async () => { state.resolve(config(2)); });
        expect(screen.getByTestId("selected")).toHaveTextContent("4");
        expect(screen.getByLabelText("prompt")).toHaveValue("prompt-4");
        expect(screen.getByLabelText("plugin")).toHaveValue("plugin-4");
    });

    it("should finish resetting fallback form when plugin values arrive after selection changes", async () => {
        const state = setup();
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-1"));
        state.removeFirst();
        await act(async () => { await emit("assistant_list_changed"); });
        await state.waitForFallback();
        await act(async () => { state.resolve(config(2)); });
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-2"));
        expect(screen.getByLabelText("plugin")).toHaveValue("plugin-2");
        expect(screen.getByTestId("plugin-state")).toHaveTextContent("plugin-2");
    });

    it("should discard delayed fallback values when user selects another assistant", async () => {
        const state = setup();
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-1"));
        state.removeFirst();
        await act(async () => { await emit("assistant_list_changed"); });
        await state.waitForFallback();
        fireEvent.click(screen.getByRole("button", { name: "assistant-3" }));
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-3"));
        await act(async () => { state.resolve(config(2)); });
        expect(screen.getByTestId("selected")).toHaveTextContent("3");
        expect(screen.getByLabelText("prompt")).toHaveValue("prompt-3");
        expect(screen.getByLabelText("plugin")).toHaveValue("plugin-3");
        expect(screen.getByTestId("plugin-state")).toHaveTextContent("plugin-3");
    });
});

describe("AssistantConfig leave guard", () => {
    afterEach(() => { clearAllMockHandlers(); vi.clearAllMocks(); });

    it("awaits async save before proceeding to another assistant", async () => {
        // Avoid setup()'s forever-pending plugin configs for id=2 so choose can finish.
        let ids = [1, 2, 3];
        mockInvokeHandler("get_assistants", () => ids.map((id) => detail(id).assistant));
        mockInvokeHandler("get_assistant", (args) => detail(Number(args?.assistantId)));
        mockInvokeHandler("get_plugin_assistant_configs", (args) => config(Number(args?.assistantId)));
        render(<AssistantConfig pluginList={plugins} navigateTo={() => undefined} />);
        let resolveSave!: () => void;
        const saveGate = new Promise<void>((done) => { resolveSave = done; });
        const saveCalls: unknown[] = [];
        mockInvokeHandler("save_assistant", async (args) => {
            saveCalls.push(args);
            await saveGate;
        });
        mockInvokeHandler("set_plugin_assistant_config", () => undefined);
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-1"));
        fireEvent.change(screen.getByLabelText("prompt"), { target: { value: "edited-before-leave" } });
        fireEvent.click(screen.getByRole("button", { name: "assistant-2" }));
        await waitFor(() => expect(screen.getByText("有未保存的助手配置")).toBeInTheDocument());
        expect(screen.getAllByText("有未保存的助手配置")).toHaveLength(1);
        fireEvent.click(screen.getByRole("button", { name: "保存" }));
        // Save kicked off but proceed must wait — still on assistant 1
        await waitFor(() => expect(saveCalls.length).toBe(1));
        expect(screen.getByTestId("selected")).toHaveTextContent("1");
        expect(screen.getByLabelText("prompt")).toHaveValue("edited-before-leave");
        await act(async () => { resolveSave(); });
        await waitFor(() => expect(screen.getByTestId("selected")).toHaveTextContent("2"));
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-2"));
    });

    it("resets dirty fields to the loaded snapshot on discard (keep-alive safe)", async () => {
        setup();
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-1"));
        fireEvent.change(screen.getByLabelText("prompt"), { target: { value: "unsaved-edit" } });
        expect(screen.getByLabelText("prompt")).toHaveValue("unsaved-edit");
        let left = false;
        act(() => {
            requestConfigLeave(() => { left = true; });
        });
        await waitFor(() => expect(screen.getByText("有未保存的助手配置")).toBeInTheDocument());
        expect(screen.getAllByRole("alertdialog")).toHaveLength(1);
        fireEvent.click(screen.getByRole("button", { name: "放弃" }));
        await waitFor(() => expect(left).toBe(true));
        // Snapshot restore — not empty useForm defaults
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-1"));
        expect(screen.getByTestId("selected")).toHaveTextContent("1");
    });

    it("should leave without prompting when an edit was reverted and an unreset field is registered", async () => {
        setup();
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-1"));
        fireEvent.change(screen.getByLabelText("prompt"), { target: { value: "temp" } });
        fireEvent.change(screen.getByLabelText("prompt"), { target: { value: "prompt-1" } });
        let left = false;
        act(() => {
            requestConfigLeave(() => { left = true; });
        });
        expect(left).toBe(true);
        expect(screen.queryByText("有未保存的助手配置")).toBeNull();
    });

    it("does not proceed when leave-save fails", async () => {
        setup();
        mockInvokeHandler("save_assistant", async () => {
            throw new Error("boom");
        });
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-1"));
        fireEvent.change(screen.getByLabelText("prompt"), { target: { value: "will-fail-save" } });
        fireEvent.click(screen.getByRole("button", { name: "assistant-3" }));
        await waitFor(() => expect(screen.getByText("有未保存的助手配置")).toBeInTheDocument());
        fireEvent.click(screen.getByRole("button", { name: "保存" }));
        await waitFor(() => expect(screen.getByText("有未保存的助手配置")).toBeInTheDocument());
        expect(screen.getByTestId("selected")).toHaveTextContent("1");
        expect(screen.getByLabelText("prompt")).toHaveValue("will-fail-save");
    });
});

describe("AssistantConfig concurrent save protection", () => {
    afterEach(() => { clearAllMockHandlers(); vi.clearAllMocks(); });

    function setupPendingSave() {
        setup();
        let resolveSave!: () => void;
        let rejectSave!: (reason: Error) => void;
        const gate = new Promise<void>((resolve, reject) => { resolveSave = resolve; rejectSave = reject; });
        const save = vi.fn((_args?: Record<string, unknown>) => gate);
        mockInvokeHandler("save_assistant", save);
        mockInvokeHandler("set_plugin_assistant_config", () => undefined);
        return { save, resolveSave, rejectSave };
    }

    it("should retain edits made during a save as dirty when the submitted snapshot completes", async () => {
        const state = setupPendingSave();
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-1"));
        fireEvent.change(screen.getByLabelText("prompt"), { target: { value: "submitted" } });
        fireEvent.click(screen.getByRole("button", { name: "保存配置" }));
        fireEvent.change(screen.getByLabelText("prompt"), { target: { value: "newer edit" } });
        await act(async () => { state.resolveSave(); });
        expect(state.save).toHaveBeenCalledTimes(1);
        expect((state.save.mock.calls[0][0]?.assistantDetail as AssistantDetail).prompts[0].prompt).toBe("submitted");
        expect(screen.getByLabelText("prompt")).toHaveValue("newer edit");
        const leave = vi.fn();
        act(() => requestConfigLeave(leave));
        expect(leave).not.toHaveBeenCalled();
        expect(screen.getByText("有未保存的助手配置")).toBeInTheDocument();
        fireEvent.click(screen.getByRole("button", { name: "放弃" }));
        expect(screen.getByLabelText("prompt")).toHaveValue("submitted");
    });

    it("should send only one request when save is invoked repeatedly before completion", async () => {
        const state = setupPendingSave();
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-1"));
        fireEvent.change(screen.getByLabelText("prompt"), { target: { value: "submitted" } });
        const saveButton = screen.getByRole("button", { name: "保存配置" });
        fireEvent.click(saveButton);
        fireEvent.click(saveButton);
        expect(state.save).toHaveBeenCalledTimes(1);
        await act(async () => { state.resolveSave(); });
    });

    it("should stay on the current assistant when newer edits exist after leave-save", async () => {
        const state = setupPendingSave();
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-1"));
        fireEvent.change(screen.getByLabelText("prompt"), { target: { value: "submitted" } });
        fireEvent.click(screen.getByRole("button", { name: "assistant-3" }));
        fireEvent.click(screen.getByRole("button", { name: "保存" }));
        fireEvent.change(screen.getByLabelText("prompt"), { target: { value: "newer edit" } });
        await act(async () => { state.resolveSave(); });
        expect(screen.getByTestId("selected")).toHaveTextContent("1");
        expect(screen.getByText("有未保存的助手配置")).toBeInTheDocument();
        expect(screen.getByLabelText("prompt")).toHaveValue("newer edit");
    });

    it("should cancel pending leave navigation when a slow save is still running", async () => {
        const state = setupPendingSave();
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-1"));
        fireEvent.change(screen.getByLabelText("prompt"), { target: { value: "submitted" } });
        const leave = vi.fn();
        act(() => requestConfigLeave(leave));
        fireEvent.click(screen.getByRole("button", { name: "保存" }));
        expect(state.save).toHaveBeenCalledTimes(1);
        fireEvent.click(screen.getByRole("button", { name: "取消" }));
        expect(screen.queryByText("有未保存的助手配置")).toBeNull();
        await act(async () => { state.resolveSave(); });
        expect(leave).not.toHaveBeenCalled();
        expect(screen.getByTestId("selected")).toHaveTextContent("1");
        expect(screen.getByLabelText("prompt")).toHaveValue("submitted");
    });

    it("should allow retry after a rejected save without dropping edits", async () => {
        const state = setupPendingSave();
        await waitFor(() => expect(screen.getByLabelText("prompt")).toHaveValue("prompt-1"));
        fireEvent.change(screen.getByLabelText("prompt"), { target: { value: "submitted" } });
        fireEvent.click(screen.getByRole("button", { name: "保存配置" }));
        await act(async () => { state.rejectSave(new Error("save failed")); });
        expect(screen.getByLabelText("prompt")).toHaveValue("submitted");
        const retry = vi.fn(() => undefined);
        mockInvokeHandler("save_assistant", retry);
        fireEvent.click(screen.getByRole("button", { name: "保存配置" }));
        await waitFor(() => expect(retry).toHaveBeenCalledTimes(1));
    });
});
