import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, expect, it } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import ButlerConfigCenter from "./ButlerConfigCenter";

beforeEach(() => {
    clearAllMockHandlers();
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
