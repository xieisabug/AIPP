import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { __resetPlatformCacheForTests } from "@/hooks/use-platform";
import ButlerConfigCenter from "./ButlerConfigCenter";
import { AiAutomationConfig } from "../pages/AiAutomationConfig";

beforeEach(() => {
    __resetPlatformCacheForTests();
    clearAllMockHandlers();
    mockInvokeHandler("get_platform", () => "windows");
    mockInvokeHandler("cua_capabilities", () => ({ available: false, reason: "" }));
    mockInvokeHandler("get_voice_models_for_select", () => []);
    mockInvokeHandler("get_vision_models_for_select", () => []);
    mockInvokeHandler("get_butler_feishu_runtime_status", () => ({ configured: false }));
    mockInvokeHandler("get_butler_proactive_status", () => null);
    mockInvokeHandler("get_butler_proactive_config", () => null);
    mockInvokeHandler("get_filtered_models_for_select", () => []);
    mockInvokeHandler("get_models_for_select", () => []);
});

it.each([false, true])("opens Feishu onboarding from Butler settings with Butler enabled=%s", async enabled => {
    mockInvokeHandler("get_all_feature_config", () => [
        { feature_code: "experimental", key: "butler_experiment_enabled", value: String(enabled) },
    ]);
    render(<ButlerConfigCenter />);
    if (enabled) {
        fireEvent.mouseDown(await screen.findByRole("tab", { name: "外部接入" }), { button: 0 });
    } else {
        expect(await screen.findByText("总管家模式尚未启用")).toBeVisible();
    }
    expect(await screen.findByRole("button", { name: "扫码创建机器人" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "使用已有应用" }));
    expect(screen.getByLabelText("App ID")).toBeVisible();
});

it.each([false, true])("should allow Webhook only when Butler is enabled=%s", async enabled => {
    mockInvokeHandler("get_all_feature_config", () => [
        { feature_code: "experimental", key: "butler_experiment_enabled", value: String(enabled) },
    ]);
    mockInvokeHandler("butler_webhooks", () => ({ hooks: [], assistants: [{ key: "main", name: "总管家" }] }));
    render(<ButlerConfigCenter subNav="webhook#butler-webhook" />);
    if (enabled) {
        expect(await screen.findByRole("combobox", { name: "执行助手" })).toBeVisible();
        expect(screen.getByRole("tab", { name: "外部接入" })).toHaveAttribute("aria-selected", "true");
    } else {
        await screen.findByText("总管家模式尚未启用");
        expect(screen.queryByRole("tab", { name: "Webhook" })).toBeNull();
    }
});

it("connects the active settings tab to its panel", async () => {
    mockInvokeHandler("get_all_feature_config", () => [
        { feature_code: "experimental", key: "butler_experiment_enabled", value: "true" },
    ]);
    render(<ButlerConfigCenter />);

    const workspaces = await screen.findByRole("tab", { name: "工作区与权限" });
    fireEvent.mouseDown(workspaces, { button: 0 });

    const panel = await screen.findByRole("tabpanel", { name: "工作区与权限" });
    expect(workspaces).toHaveAttribute("aria-selected", "true");
    expect(workspaces).toHaveAttribute("aria-controls", panel.id);
});

it("keeps manual Open ID entry in advanced settings even when an app needs account confirmation", async () => {
    const feishu = (ownerRequired: boolean) => [
        { feature_code: "experimental", key: "butler_experiment_enabled", value: "true" },
        { feature_code: "experimental", key: "butler_feishu_app_id", value: "cli_test" },
        { feature_code: "experimental", key: "butler_feishu_owner_required", value: String(ownerRequired) },
        { feature_code: "experimental", key: "butler_feishu_allowed_open_ids", value: ownerRequired ? "" : "ou_owner" },
        { feature_code: "experimental", key: "butler_feishu_receive_group", value: "false" },
    ];
    mockInvokeHandler("get_butler_feishu_runtime_status", () => ({
        configured: true, enabled: true, butler_enabled: true, connected: true, app_id: "cli_test", status_text: "已连接",
    }));
    mockInvokeHandler("get_all_feature_config", () => feishu(false));
    const { unmount } = render(<ButlerConfigCenter subNav="feishu" />);
    expect(await screen.findByText("接入设置")).toBeVisible();
    // A bound group's attachment access is independent of replies in unbound groups.
    expect(screen.getByRole("button", { name: "检查附件权限" })).toBeEnabled();
    expect(screen.queryByText("允许的用户 Open ID")).toBeNull();
    expect(screen.queryByText("App ID ·", { exact: false })).toBeNull();
    fireEvent.click(screen.getByText("高级设置"));
    expect(await screen.findByText("允许的用户 Open ID")).toBeVisible();
    expect(screen.getByText("允许的群 Chat ID")).toBeVisible();
    unmount();

    mockInvokeHandler("get_all_feature_config", () => feishu(true));
    render(<ButlerConfigCenter subNav="feishu" />);
    expect(await screen.findByText("给机器人发一句「你好」")).toBeVisible();
    expect(screen.queryByText("允许的用户 Open ID")).toBeNull();
});

it("should share the helper model in both directions and keep it cleared despite an old Butler choice", async () => {
    let selection = "fast%%1";
    mockInvokeHandler("get_all_feature_config", () => [
        { feature_code: "experimental", key: "butler_experiment_enabled", value: "true" },
        { feature_code: "experimental", key: "butler_helper_model_id", value: "old%%3" },
        { feature_code: "conversation_summary", key: "default_light_model", value: selection },
    ]);
    mockInvokeHandler("get_models_for_select", () => [
        { id: 1, llm_provider_id: 1, code: "fast", name: "API / Fast" },
    ]);
    mockInvokeHandler("get_filtered_models_for_select", args => args?.assistantType === 4 ? [
        { id: 0, llm_provider_id: 2, code: "acp", name: "通道默认模型" },
        { id: 7, llm_provider_id: 2, code: "local", name: "Codex / Local" },
    ] : []);
    mockInvokeHandler("get_experimental_summary_task_status", () => ({ mcp_running: false }));
    const save = vi.fn(args => { selection = args.config.default_light_model; });
    mockInvokeHandler("save_feature_config", save);
    const view = render(<ButlerConfigCenter />);
    const picker = () => screen.getByRole("combobox", { name: "小型辅助模型" });
    async function chooseAndSave(current: string, next: string, expected: string) {
        await waitFor(() => expect(picker()).toHaveTextContent(current));
        fireEvent.keyDown(picker(), { key: "Enter" });
        const option = await screen.findByRole("option", { name: next });
        expect(screen.queryByRole("option", { name: "通道默认模型" })).toBeNull();
        fireEvent.keyDown(option, { key: "Enter" });
        fireEvent.click(screen.getByRole("button", { name: "保存配置" }));
        await waitFor(() => expect(selection).toBe(expected));
        expect(save.mock.calls.at(-1)?.[0]).toMatchObject({
            featureCode: "conversation_summary", partial: true,
            config: { default_light_model: expected },
        });
        expect(Object.keys(save.mock.calls.at(-1)?.[0].config)).toEqual(["default_light_model"]);
    }
    await chooseAndSave("API / Fast", "Codex / Local", "local%%2");
    view.rerender(<AiAutomationConfig />);
    await chooseAndSave("Codex / Local", "API / Fast", "fast%%1");
    view.rerender(<ButlerConfigCenter />);
    await chooseAndSave("API / Fast", "未设置", "");
    view.rerender(<AiAutomationConfig />);
    await waitFor(() => expect(picker()).toHaveTextContent("未设置"));
    expect(save).toHaveBeenCalledTimes(3);
});

it("should show the saved voice and vision models directly below the helper model", async () => {
    mockInvokeHandler("get_all_feature_config", () => [
        { feature_code: "experimental", key: "butler_experiment_enabled", value: "true" },
        { feature_code: "experimental", key: "butler_duplex_model_id", value: "whisper-1%%2" },
        { feature_code: "experimental", key: "butler_cua_vision_model_id", value: "deepseek-vl%%7" },
    ]);
    mockInvokeHandler("get_voice_models_for_select", () => [
        { name: "工作 / whisper-1", llm_provider_id: 1, code: "whisper-1" },
        { name: "个人 / whisper-1", llm_provider_id: 2, code: "whisper-1" },
    ]);
    mockInvokeHandler("get_vision_models_for_select", () => [
        { name: "DeepSeek / deepseek-vl", llm_provider_id: 7, code: "deepseek-vl" },
    ]);
    render(<ButlerConfigCenter />);
    const row = await screen.findByRole("combobox", { name: "语音模型" });
    const visionRow = await screen.findByRole("combobox", { name: "实时协助视觉模型" });
    expect(await screen.findByText("个人 / whisper-1")).toBeVisible();
    expect(await screen.findByText("DeepSeek / deepseek-vl")).toBeVisible();
    const helper = screen.getByRole("combobox", { name: "小型辅助模型" });
    const selects = screen.getAllByRole("combobox");
    expect(selects[selects.indexOf(helper) + 1]).toBe(row);
    expect(selects[selects.indexOf(row) + 1]).toBe(visionRow);
});

it("should save DeepseekASR for the selected account and require reselection when it disappears", async () => {
    const settings = {
        butler_experiment_enabled: "true",
        butler_model_id: "main%%1",
        butler_main_workspace_path: "C:/work",
        butler_duplex_model_id: "",
    };
    mockInvokeHandler("get_all_feature_config", () => Object.entries(settings).map(([key, value]) =>
        ({ feature_code: "experimental", key, value })));
    mockInvokeHandler("butler_channel_change_required", () => false);
    mockInvokeHandler("save_feature_config", args => Object.assign(settings, args?.config));
    mockInvokeHandler("refresh_butler_feishu_runtime_command", () => ({ configured: false }));
    const accounts = [
        { name: "个人 / DeepseekASR", code: "DeepseekASR", llm_provider_id: 2 },
        { name: "工作 / DeepseekASR", code: "DeepseekASR", llm_provider_id: 3 },
    ];
    mockInvokeHandler("get_voice_models_for_select", () => [...accounts]);
    const view = render(<ButlerConfigCenter />);
    const voice = () => screen.getByRole("combobox", { name: "语音模型" });
    await waitFor(() => expect(voice()).toBeEnabled());
    fireEvent.keyDown(voice(), { key: "Enter" });
    fireEvent.keyDown(await screen.findByRole("option", { name: "工作 / DeepseekASR" }), { key: "Enter" });
    fireEvent.click(screen.getByRole("button", { name: "保存配置" }));
    await waitFor(() => expect(settings.butler_duplex_model_id).toBe("DeepseekASR%%3"));
    view.unmount();
    render(<ButlerConfigCenter />);
    await waitFor(() => expect(voice()).toHaveTextContent("工作 / DeepseekASR"));
    accounts.pop();
    await (await import("@tauri-apps/api/event")).emit("llm_provider_changed");
    await waitFor(() => expect(voice()).toHaveTextContent("请重新选择语音模型"));
    expect(settings.butler_duplex_model_id).toBe("DeepseekASR%%3");
});

it("should link to providers when there are no voice or vision models", async () => {
    mockInvokeHandler("get_all_feature_config", () => [
        { feature_code: "experimental", key: "butler_experiment_enabled", value: "true" },
    ]);
    render(<ButlerConfigCenter />);
    expect(await screen.findByText("在模型提供商中添加语音模型")).toBeVisible();
    expect(screen.getByRole("combobox", { name: "语音模型" })).toBeDisabled();
    expect(await screen.findByText("添加支持图片输入的模型")).toBeVisible();
    expect(screen.getByRole("combobox", { name: "实时协助视觉模型" })).toBeDisabled();
});

it("should expose voice and vision model rows on macOS only when cua_capabilities is available and keep mobile unaffected", async () => {
    mockInvokeHandler("get_all_feature_config", () => [
        { feature_code: "experimental", key: "butler_experiment_enabled", value: "true" },
    ]);
    mockInvokeHandler("get_platform", () => "macos");
    const cap = vi.fn(() => ({ available: true, reason: "" }));
    mockInvokeHandler("cua_capabilities", cap);
    const { unmount } = render(<ButlerConfigCenter />);
    expect(await screen.findByRole("combobox", { name: "语音模型" })).toBeVisible();
    expect(await screen.findByRole("combobox", { name: "实时协助视觉模型" })).toBeVisible();
    expect(cap).toHaveBeenCalledTimes(1);
    unmount();

    __resetPlatformCacheForTests();
    mockInvokeHandler("get_platform", () => "android");
    const mobileCap = vi.fn(() => ({ available: true, reason: "" }));
    mockInvokeHandler("cua_capabilities", mobileCap);
    render(<ButlerConfigCenter />);
    await screen.findByRole("combobox", { name: "小型辅助模型" });
    await waitFor(() => expect(screen.queryByRole("combobox", { name: "语音模型" })).toBeNull());
    expect(screen.queryByRole("combobox", { name: "实时协助视觉模型" })).toBeNull();
    expect(mobileCap).not.toHaveBeenCalled();
});

it("should update only the selected account and refresh the vision list after saving", async () => {
    mockInvokeHandler("get_all_feature_config", () => [
        { feature_code: "experimental", key:"butler_experiment_enabled", value:"true" },
    ]);
    const row = {id:99, providerId:8, provider:"工作", name:"DeepSeek", code:"ds-v", vision:false, audio:false};
    mockInvokeHandler("cua_model_inputs", () => [row, {...row, id:100, provider:"个人", providerId:9}]);
    let enabled = false;
    mockInvokeHandler("get_vision_models_for_select", () => enabled ? [
        {llm_provider_id:8, name:"工作 / DeepSeek", code:row.code},
    ] : []);
    const save = vi.fn(async () => {
        enabled = true;
        await (await import("@tauri-apps/api/event")).emit("llm_provider_changed");
    });
    mockInvokeHandler("cua_set_model_input", save);
    render(<ButlerConfigCenter />);
    fireEvent.click(await screen.findByText("管理模型输入能力"));
    fireEvent.change(await screen.findByLabelText("搜索模型"), {target:{value:"ds-v"}});
    const toggle = await screen.findByRole("switch", {name:"工作 ds-v 视觉输入"});
    fireEvent.click(toggle);
    await waitFor(() => expect(toggle).toBeChecked());
    expect(save).toHaveBeenCalledExactlyOnceWith({id:99, providerId:8, code:"ds-v", kind:"vision", enabled:true});
    expect(screen.getByRole("switch", {name:"个人 ds-v 视觉输入"})).not.toBeChecked();
    fireEvent.keyDown(document, {key:"Escape"});
    await waitFor(() => expect(screen.getByRole("combobox", {name:"实时协助视觉模型"})).toBeEnabled());
});

it("should keep audio input disabled after a failed save and allow retry", async () => {
    mockInvokeHandler("get_all_feature_config", () => [
        { feature_code: "experimental", key: "butler_experiment_enabled", value: "true" },
    ]);
    mockInvokeHandler("cua_model_inputs", () => [{
        id: 19, providerId: 5, provider: "工作", name: "语音", code: "audio-test", vision: false, audio: false,
    }]);
    const save = vi.fn().mockRejectedValueOnce("写入失败").mockResolvedValueOnce(undefined);
    mockInvokeHandler("cua_set_model_input", save);
    render(<ButlerConfigCenter />);
    fireEvent.click(await screen.findByText("管理模型输入能力"));
    const audio = await screen.findByRole("switch", {name: "工作 audio-test 音频输入"});
    fireEvent.click(audio);
    expect(await screen.findByText(/更改未保存/)).toBeVisible();
    expect(audio).not.toBeChecked();
    fireEvent.click(audio);
    await waitFor(() => expect(audio).toBeChecked());
    expect(screen.queryByText(/更改未保存/)).toBeNull();
    expect(save).toHaveBeenLastCalledWith({id: 19, providerId: 5, code: "audio-test", kind: "audio", enabled: true});
});

it("should refresh the open input settings after a catalog update without writing an override", async () => {
    mockInvokeHandler("get_all_feature_config", () => [
        { feature_code: "experimental", key: "butler_experiment_enabled", value: "true" },
    ]);
    let vision = false;
    mockInvokeHandler("cua_model_inputs", () => [{
        id: 25, providerId: 5, provider: "工作", name: "Flash", code: "deepseek-flash", vision, audio: false,
    }]);
    const save = vi.fn();
    mockInvokeHandler("cua_set_model_input", save);
    render(<ButlerConfigCenter />);
    fireEvent.click(await screen.findByText("管理模型输入能力"));
    const toggle = await screen.findByRole("switch", { name: "工作 deepseek-flash 视觉输入" });
    expect(toggle).not.toBeChecked();
    vision = true;
    await (await import("@tauri-apps/api/event")).emit("llm_provider_changed");
    await waitFor(() => expect(toggle).toBeChecked());
    expect(save).not.toHaveBeenCalled();
});
