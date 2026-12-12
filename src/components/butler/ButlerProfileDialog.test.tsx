import { fireEvent, render, screen, waitFor, cleanup } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import userEvent from "@testing-library/user-event";
import { emit } from "@tauri-apps/api/event";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { invoke } from "@tauri-apps/api/core";
import ButlerProfileDialog from "./ButlerProfileDialog";
import { parseAppearance } from "./butlerAppearance";

const memoryApi = vi.hoisted(() => ({
    listButlerMemories: vi.fn(), updateButlerMemory: vi.fn(), deleteButlerMemory: vi.fn(),
    getButlerMemorySource: vi.fn(), onButlerMemoryChanged: vi.fn(),
}));
vi.mock("@/services/butlerMemoryService", () => memoryApi);
const chatModels = [{ name: "Old model", code: "old", llm_provider_id: 1, id: 1 }, { name: "New model", code: "new", llm_provider_id: 2, id: 2 }];
const modelList = vi.hoisted(() => ({ current: { models: [] as unknown[], loading: false, error: null as string | null } }));
vi.mock("@/hooks/useFilteredModels", () => ({ useFilteredModels: () => modelList.current }));

describe("Butler profile editor", () => {
    beforeEach(() => {
        modelList.current = { models: chatModels, loading: false, error: null };
        memoryApi.listButlerMemories.mockReset();
        memoryApi.onButlerMemoryChanged.mockReset();
    });
    afterEach(cleanup);

    it.each([["米AIPP", "mochi"], ["兔AIPP", "lop"], ["鸟AIPP", "chick"]])(
        "should save %s as an optional shape and keep its palette on reload", async (label, id) => {
            const onSave = vi.fn().mockResolvedValue(undefined);
            render(<ButlerProfileDialog appearanceOnly name="小A" onClose={vi.fn()} onSave={onSave} />);
            expect(screen.getByRole("button", { name: "AIPP" })).toHaveAttribute("aria-pressed", "true");
            fireEvent.click(screen.getByRole("button", { name: label }));
            fireEvent.click(screen.getByRole("button", { name: "海盐" }));
            fireEvent.click(screen.getByRole("button", { name: "保存" }));
            await waitFor(() => expect(onSave).toHaveBeenCalled());
            const saved = parseAppearance(JSON.stringify(onSave.mock.calls[0][1]));
            expect(saved).toMatchObject({ shape: id, colors: { primary: "#EAF6FF", secondary: "#86AED4" }, accessories: { eyes: null, head: null } });
        },
    );

    it("should edit description and model like the add form while keeping the type read-only", async () => {
        const user = userEvent.setup();
        const onSave = vi.fn().mockResolvedValue(undefined);
        render(<ButlerProfileDialog name="小A" description="写作" model={{ assistantType: 0, typeName: "普通对话助手", current: { modelCode: "old", providerId: 1 } }}
            onSave={onSave} onClose={vi.fn()} />);
        expect(screen.queryByRole("tab")).toBeNull();
        expect(screen.getByLabelText("类型")).toHaveValue("普通对话助手");
        expect(screen.getByLabelText("类型")).toBeDisabled();
        fireEvent.change(screen.getByLabelText("描述（选填）"), { target: { value: "写周报" } });
        await user.click(screen.getByRole("combobox", { name: "模型" }));
        await user.click(screen.getByRole("option", { name: "New model" }));
        await user.click(screen.getByRole("button", { name: "保存" }));
        await waitFor(() => expect(onSave).toHaveBeenCalledWith("小A", expect.objectContaining({ motion: true }), "写周报", { modelCode: "new", providerId: 2 }));
    });

    it("should show the current model when the model list finishes loading after the dialog opens", () => {
        modelList.current = { models: [], loading: true, error: null };
        const model = { assistantType: 0, typeName: "普通对话助手", current: { modelCode: "new", providerId: 2 } };
        const { rerender } = render(<ButlerProfileDialog name="小A" description="" model={model} onSave={vi.fn()} onClose={vi.fn()} />);
        expect(screen.getByRole("combobox", { name: "模型" })).toHaveTextContent("加载模型中…");
        modelList.current = { models: chatModels, loading: false, error: null };
        rerender(<ButlerProfileDialog name="小A" description="" model={model} onSave={vi.fn()} onClose={vi.fn()} />);
        expect(screen.getByRole("combobox", { name: "模型" })).toHaveTextContent("New model");
        expect(screen.queryByText(/已不可用/)).toBeNull();
    });

    it("updates Codex models in the open profile without changing the saved choice", async () => {
        const user = userEvent.setup();
        mockInvokeHandler("get_filtered_providers", () => [{ id: 39, name: "Codex", api_type: "codex_app_server" }]);
        mockInvokeHandler("get_llm_provider_config", () => []);
        const names = ["Alpha"];
        const read = vi.fn(() => names.map(name => ({ name, code: name + "%%39", provider_id: 39, efforts: [] })));
        mockInvokeHandler("get_agent_model_options", read);
        render(<ButlerProfileDialog butler assistantId={9} name="小B" description="" onSave={vi.fn()} onClose={vi.fn()}
            model={{ assistantType: 4, typeName: "智能体助手", current: { modelCode: "Alpha", providerId: 39 } }} />);
        const select = await screen.findByRole("combobox", { name: "默认模型" });
        await waitFor(() => expect(select).toBeEnabled());
        names.push("Beta");
        await emit("codex-models-changed");
        await waitFor(() => expect(read).toHaveBeenCalledTimes(2));
        expect(select).toHaveTextContent("Alpha");
        await user.click(select);
        expect(await screen.findByRole("option", { name: "Beta" })).toBeVisible();
    });

    it("should keep the saved model on discovery failure, retry, and ignore the previous provider's late response", async () => {
        const user = userEvent.setup();
        const onSave = vi.fn().mockResolvedValue(undefined);
        mockInvokeHandler("get_filtered_providers", () => [
            { id: 39, name: "Codex", api_type: "codex_app_server" }, { id: 40, name: "Claude Code", api_type: "claude_sdk" },
        ]);
        mockInvokeHandler("get_llm_provider_config", () => []);
        let finishCodex!: (rows: unknown[]) => void;
        let fail = true;
        mockInvokeHandler("get_agent_model_options", args => {
            if (args?.providerId === 39) return new Promise(resolve => { finishCodex = resolve; });
            if (fail) { fail = false; throw new Error("模型服务尚未连接"); }
            return [{ code: "sonnet%%40", name: "Sonnet", provider_id: 40, efforts: [] },
                { code: "api%%78", name: "其他提供商模型", provider_id: 78, efforts: [] }];
        });
        render(<ButlerProfileDialog butler assistantId={9} name="小B" description="" onSave={onSave} onClose={vi.fn()}
            model={{ assistantType: 4, typeName: "智能体助手", current: { modelCode: "gpt-current", providerId: 39 } }} />);
        expect(await screen.findByRole("combobox", { name: "默认模型" })).toHaveTextContent("gpt-current");
        expect(invoke).toHaveBeenCalledWith("get_llm_provider_config", { id: 39 });
        await user.click(screen.getByRole("combobox", { name: "智能体提供商" }));
        await user.click(screen.getByRole("option", { name: "Claude Code" }));
        expect(await screen.findByRole("alert")).toHaveTextContent("模型服务尚未连接");
        await user.click(screen.getByRole("button", { name: "重新读取" }));
        await waitFor(() => expect(screen.getByRole("combobox", { name: "默认模型" })).toBeEnabled());
        finishCodex([{ code: "old%%39", name: "旧候选", provider_id: 39, efforts: [] }]);
        await user.click(screen.getByRole("combobox", { name: "默认模型" }));
        expect(screen.queryByRole("option", { name: "其他提供商模型" })).toBeNull();
        expect(screen.queryByRole("option", { name: "旧候选" })).toBeNull();
        await user.click(screen.getByRole("option", { name: "Sonnet" }));
        await user.click(screen.getByRole("combobox", { name: "权限模式" }));
        await user.click(screen.getByRole("option", { name: "自动接受编辑" }));
        await user.click(screen.getByRole("button", { name: "保存" }));
        expect(onSave).toHaveBeenCalledWith("小B", expect.anything(), "", { modelCode: "sonnet", providerId: 40 },
            { claude_permission_mode: "acceptEdits" });
    });

    it("should show one inherited native model and preserve its saved binding after reverting", async () => {
        const user = userEvent.setup();
        const onSave = vi.fn().mockResolvedValue(undefined);
        mockInvokeHandler("get_filtered_providers", () => [{ id: 42, name: "Pi", api_type: "pi" }]);
        mockInvokeHandler("get_agent_model_options", () => [
            { code: "__agent_default__%%42", name: "使用智能体本机默认模型", provider_id: 42, efforts: [], is_default: true },
            { code: "other%%42", name: "其他模型", provider_id: 42, efforts: [] },
        ]);
        render(<ButlerProfileDialog butler assistantId={9} name="小B" onSave={onSave} onClose={vi.fn()}
            model={{ assistantType: 4, typeName: "智能体助手", current: { modelCode: "__agent_default__", providerId: 42 } }} />);
        const model = await screen.findByRole("combobox", { name: "默认模型" });
        await waitFor(() => expect(model).toBeEnabled());
        await user.click(model);
        expect(screen.getAllByRole("option")).toHaveLength(2);
        await user.click(screen.getByRole("option", { name: "其他模型" }));
        await user.click(model);
        await user.click(screen.getByRole("option", { name: "跟随智能体默认模型" }));
        await user.click(screen.getByRole("button", { name: "保存" }));
        expect(onSave).toHaveBeenCalledWith("小B", expect.anything(), "", undefined, {});
    });

    it("should clear a saved Antigravity effort when switching to a fixed-effort model", async () => {
        const user = userEvent.setup();
        const onSave = vi.fn().mockResolvedValue(undefined);
        mockInvokeHandler("get_filtered_providers", () => [{ id: 42, name: "Antigravity", api_type: "antigravity" }]);
        mockInvokeHandler("get_agent_model_options", () => ["A", "B"].map(name => ({ code: name + "%%42", name, provider_id: 42, efforts: [] })));
        mockInvokeHandler("get_antigravity_effort_options", args => args?.modelCode === "A" ? [{ value: "high", label: "High" }] : []);
        render(<ButlerProfileDialog butler assistantId={9} name="小B" onSave={onSave} onClose={vi.fn()}
            model={{ assistantType: 4, typeName: "智能体助手", current: { modelCode: "A", providerId: 42 }, configs: { antigravity_effort: "high" } }} />);
        const level = await screen.findByRole("combobox", { name: "默认思考强度" });
        await waitFor(() => expect(level).toBeEnabled());
        expect(level).toHaveTextContent("高");
        await user.click(screen.getByRole("combobox", { name: "默认模型" }));
        await user.click(screen.getByRole("option", { name: "B" }));
        await waitFor(() => expect(screen.getByRole("combobox", { name: "默认思考强度" })).toHaveTextContent("该模型使用固定强度"));
        await user.click(screen.getByRole("button", { name: "保存" }));
        expect(onSave).toHaveBeenCalledWith("小B", expect.anything(), "", { modelCode: "B", providerId: 42 }, { antigravity_effort: "" });
    });

    it("should leave the model untouched when the selection is unchanged", async () => {
        const user = userEvent.setup();
        const onSave = vi.fn().mockResolvedValue(undefined);
        render(<ButlerProfileDialog name="小A" description="" onSave={onSave} onClose={vi.fn()}
            model={{ assistantType: 0, typeName: "普通对话助手", current: { modelCode: "old", providerId: 1 } }} />);
        await user.click(screen.getByRole("combobox", { name: "模型" }));
        await user.click(screen.getByRole("option", { name: "New model" }));
        await user.click(screen.getByRole("combobox", { name: "模型" }));
        await user.click(screen.getByRole("option", { name: "Old model" }));
        await user.click(screen.getByRole("button", { name: "保存" }));
        await waitFor(() => expect(onSave).toHaveBeenCalledWith("小A", expect.anything(), "", undefined));
    });

    it("should list the assistant's memories in a separate tab when a conversation is given", async () => {
        memoryApi.listButlerMemories.mockResolvedValue([{ id: 5, content: "用户希望回答先给结论", scope_type: "assistant", scope_id: 2,
            author_assistant_id: 2, source_message_id: 9, source_group_id: null, source_group_seq: null, revision: 1, created_at: 0, updated_at: 0 }]);
        memoryApi.onButlerMemoryChanged.mockResolvedValue(() => {});
        render(<ButlerProfileDialog name="小A" memoryConversationId={20} onSave={vi.fn()} onClose={vi.fn()} />);
        expect(screen.getByRole("tab", { name: "资料" })).toHaveAttribute("data-state", "active");
        expect(screen.getByRole("tab", { name: "形象" })).toBeInTheDocument();
        expect(memoryApi.listButlerMemories).not.toHaveBeenCalled();
        fireEvent.mouseDown(screen.getByRole("tab", { name: "记忆" }), { button: 0 });
        expect(await screen.findByText("用户希望回答先给结论")).toBeInTheDocument();
        expect(screen.queryByRole("button", { name: "保存" })).toBeNull();
        expect(memoryApi.listButlerMemories).toHaveBeenCalledWith(20);
    });

    it("should keep profile fields and appearance on separate tabs and save both together", async () => {
        const user = userEvent.setup();
        const onSave = vi.fn().mockResolvedValue(undefined);
        render(<ButlerProfileDialog butler name="小A" description="写作"
            model={{ assistantType: 0, typeName: "普通对话助手", current: { modelCode: "old", providerId: 1 } }}
            onSave={onSave} onClose={vi.fn()} />);
        expect(screen.getByLabelText("名称")).toBeInTheDocument();
        expect(screen.getByLabelText("类型")).toHaveValue("普通对话助手");
        expect(screen.queryByRole("button", { name: "像素仔" })).toBeNull();
        fireEvent.change(screen.getByLabelText("名称"), { target: { value: "小B" } });
        fireEvent.mouseDown(screen.getByRole("tab", { name: "形象" }), { button: 0 });
        expect(screen.queryByLabelText("名称")).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: "像素仔" }));
        await user.click(screen.getByRole("button", { name: "保存" }));
        await waitFor(() => expect(onSave).toHaveBeenCalledWith("小B", expect.objectContaining({ shape: "pixel", motion: true }), "写作", undefined));
    });

    it("should open assistant settings for the current assistant from the bottom of the profile tab", async () => {
        render(<ButlerProfileDialog butler assistantId={7} name="小A" description="写作"
            model={{ assistantType: 0, typeName: "普通对话助手", current: { modelCode: "old", providerId: 1 } }}
            onSave={vi.fn()} onClose={vi.fn()} />);
        fireEvent.click(screen.getByRole("button", { name: "打开完整配置（提示词 / 工具 / 权限）" }));
        await waitFor(() => expect(emit).toHaveBeenCalledWith("config-navigate-to", { menu: "assistant-config", subNav: "7" }));
        expect(invoke).not.toHaveBeenCalledWith("open_config_window");
        await emit("config-assistant-ready", { assistantId: 7 });
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("open_config_window"));
        fireEvent.mouseDown(screen.getByRole("tab", { name: "形象" }), { button: 0 });
        expect(screen.queryByRole("button", { name: "打开完整配置（提示词 / 工具 / 权限）" })).toBeNull();
    });

    it("should explain that memory is unavailable before the first private chat", () => {
        render(<ButlerProfileDialog butler name="总管家" onSave={vi.fn()} onClose={vi.fn()} />);
        expect(screen.getByLabelText("名称")).toHaveValue("总管家");
        expect(screen.queryByRole("button", { name: "打开完整配置（提示词 / 工具 / 权限）" })).toBeNull();
        expect(screen.queryByLabelText("描述（选填）")).toBeNull();
        fireEvent.mouseDown(screen.getByRole("tab", { name: "记忆" }), { button: 0 });
        expect(screen.getByText(/还没有私聊/)).toBeInTheDocument();
        expect(memoryApi.listButlerMemories).not.toHaveBeenCalled();
    });

    it("should save trimmed name and independent colors when confirming the preview", async () => {
        const onSave = vi.fn().mockResolvedValue(undefined);
        const onClose = vi.fn();
        render(<ButlerProfileDialog name="总管家" onSave={onSave} onClose={onClose} />);
        fireEvent.change(screen.getByLabelText("名称"), { target: { value: " 小管家 " } });
        fireEvent.click(screen.getByRole("button", { name: "左侧：薄荷绿" }));
        fireEvent.click(screen.getByRole("button", { name: "右侧：海军蓝" }));
        expect(onSave).not.toHaveBeenCalled();
        fireEvent.click(screen.getByRole("button", { name: "保存" }));
        await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
        expect(onSave).toHaveBeenCalledWith("小管家", {
            version: 2, shape: "aipp", colors: { primary: "#CEF3DF", secondary: "#193B68" },
            accessories: { eyes: null, head: null }, motion: true,
        });
    });

    it("should accept any custom color and label palettes by area only", async () => {
        const onSave = vi.fn().mockResolvedValue(undefined);
        render(<ButlerProfileDialog name="助手" onSave={onSave} onClose={vi.fn()} />);
        expect(screen.getByText("左侧", { selector: "legend" })).toBeInTheDocument();
        expect(screen.getByText("右侧", { selector: "legend" })).toBeInTheDocument();
        expect(screen.queryByText(/亮色|深色/)).toBeNull();
        // 自定义色块打开应用内取色器，在其中的十六进制输入框里填色。
        const setCustomColor = (area: string, hex: string) => {
            const hexInput = `${area}：自定义颜色：十六进制`;
            if (!screen.queryByLabelText(hexInput)) fireEvent.click(screen.getByRole("button", { name: `${area}：自定义颜色` }));
            fireEvent.change(screen.getByLabelText(hexInput), { target: { value: hex } });
        };
        setCustomColor("左侧", "#12ab34");
        setCustomColor("右侧", "#f0e0d0");
        // 自定义颜色不落在预设上时，所有预设都不显示选中，由自定义色块标记当前色。
        expect(screen.queryAllByRole("button", { pressed: true, name: /^(左侧|右侧)：/ })).toHaveLength(0);
        expect(screen.getByRole("button", { name: "左侧：自定义颜色" })).toHaveAttribute("data-custom");
        fireEvent.click(screen.getByRole("button", { name: "右侧：纯黑" }));
        expect(screen.getByRole("button", { name: "右侧：自定义颜色" })).not.toHaveAttribute("data-custom");
        setCustomColor("右侧", "#f0e0d0");
        fireEvent.click(screen.getByRole("button", { name: "保存" }));
        await waitFor(() => expect(onSave).toHaveBeenCalledWith("助手", expect.objectContaining({
            colors: { primary: "#12AB34", secondary: "#F0E0D0" },
        })));
    });

    it("should discard edits when cancelled and reject blank names", () => {
        const onSave = vi.fn();
        const onClose = vi.fn();
        render(<ButlerProfileDialog name="总管家" onSave={onSave} onClose={onClose} />);
        fireEvent.change(screen.getByLabelText("名称"), { target: { value: "  " } });
        expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
        fireEvent.click(screen.getByRole("button", { name: "取消" }));
        expect(onSave).not.toHaveBeenCalled();
        expect(onClose).toHaveBeenCalledOnce();
    });

    it("should preserve draft and show the underlying error when saving fails", async () => {
        const onClose = vi.fn();
        render(<ButlerProfileDialog name="总管家" onSave={vi.fn().mockRejectedValue(new Error("配置写入失败：database is locked"))} onClose={onClose} />);
        fireEvent.click(screen.getByRole("button", { name: "保存" }));
        expect(await screen.findByRole("alert")).toHaveTextContent("database is locked");
        expect(screen.getByLabelText("名称")).toHaveValue("总管家");
        expect(onClose).not.toHaveBeenCalled();
    });

    it("should offer one body palette and keep decorations when saving the pixel shape", async () => {
        const onSave = vi.fn().mockResolvedValue(undefined);
        render(<ButlerProfileDialog name="助手" onSave={onSave} onClose={vi.fn()} />);
        const click = (name: string) => fireEvent.click(screen.getByRole("button", { name }));
        click("脸部：腮红");
        click("头部：小花");
        click("像素仔");
        expect(screen.getAllByLabelText(/：自定义颜色$/)).toHaveLength(1);
        expect(screen.getByRole("button", { name: "身体：纯黑" })).toHaveAttribute("aria-pressed", "true");
        click("身体：陶橘");
        for (const [shape, area] of [["圆团", "外圈"], ["AIPP", "右侧"], ["像素仔", "身体"]]) {
            click(shape);
            expect(screen.getByRole("button", { name: `${area}：陶橘` })).toHaveAttribute("aria-pressed", "true");
        }
        click("恢复黑色");
        expect(document.querySelectorAll('[data-aipp-slot="assistant-profile-preview"] path[fill="#FFFFFF"][stroke="#000000"]')).toHaveLength(2);
        click("保存");
        await waitFor(() => expect(onSave).toHaveBeenCalledWith("助手", expect.objectContaining({
            shape: "pixel", colors: { primary: "#FFFFFF", secondary: "#000000" },
            accessories: { eyes: "blush", head: "flower" },
        })));
    });

    it.each([["棒球帽", "baseball-cap"], ["反向棒球帽", "baseball-cap-left"], ["皇冠", "crown"], ["头戴式耳机", "headphones"], ["竹蜻蜓", "rotor"], ["嫩芽", "sprout"], ["睡帽", "nightcap"]])("should retain %s when changing shape and restoring colors", async (label, id) => {
        const onSave = vi.fn().mockResolvedValue(undefined);
        render(<ButlerProfileDialog name="助手" onSave={onSave} onClose={vi.fn()} />);
        fireEvent.click(screen.getByRole("button", { name: "脸部：圆框眼镜" }));
        fireEvent.click(screen.getByRole("button", { name: `头部：${label}` }));
        fireEvent.click(screen.getByRole("button", { name: "圆团" }));
        fireEvent.click(screen.getByRole("button", { name: "内圈：蜜桃" }));
        fireEvent.click(screen.getByRole("button", { name: "恢复黑白配色" }));
        fireEvent.click(screen.getByRole("button", { name: "保存" }));
        await waitFor(() => expect(onSave).toHaveBeenCalledWith("助手", {
            version: 2, shape: "pebble", colors: { primary: "#FFFFFF", secondary: "#000000" },
            accessories: { eyes: "round-glasses", head: id }, motion: true,
        }));
    });

    it.each([["墨镜", "sunglasses"], ["粗眉毛", "thick-brows"], ["卷翘小胡子", "mustache"], ["鼻梁创可贴", "bandage"], ["海盗眼罩", "eyepatch"]])("should save %s with an independent head decoration", async (label, eyes) => {
        const onSave = vi.fn().mockResolvedValue(undefined);
        render(<ButlerProfileDialog name="助手" appearance={{ version: 2, shape: "aipp", colors: { primary: "#FAD4E4", secondary: "#000000" },
            accessories: { eyes: null, head: null }, motion: false }} onSave={onSave} onClose={vi.fn()} />);
        expect(screen.queryByRole("checkbox")).toBeNull();
        expect(screen.queryByRole("combobox")).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: `脸部：${label}` }));
        fireEvent.click(screen.getByRole("button", { name: "头部：铃铛蝴蝶结" }));
        expect(screen.getByRole("button", { name: "头部：铃铛蝴蝶结" })).toHaveAttribute("aria-pressed", "true");
        fireEvent.click(screen.getByRole("button", { name: "保存" }));
        await waitFor(() => expect(onSave).toHaveBeenCalledWith("助手", {
            version: 2, shape: "aipp", colors: { primary: "#FAD4E4", secondary: "#000000" },
            accessories: { eyes, head: "bow-bell" }, motion: true,
        }));
    });
});
