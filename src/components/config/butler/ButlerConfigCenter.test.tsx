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
    render(<ButlerConfigCenter embedded />);
    if (enabled) {
        fireEvent.mouseDown(await screen.findByRole("tab", { name: "飞书接入" }), { button: 0 });
    } else {
        expect(await screen.findByText("总管家模式尚未启用")).toBeVisible();
    }
    expect(await screen.findByRole("button", { name: "扫码创建机器人" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "使用已有应用" }));
    expect(screen.getByLabelText("App ID")).toBeVisible();
});

it("should keep raw Feishu IDs under advanced settings and surface the Open ID only when the app requires one", async () => {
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
    expect(screen.queryByText("允许的用户 Open ID")).toBeNull();
    expect(screen.queryByText("App ID ·", { exact: false })).toBeNull();
    fireEvent.click(screen.getByText("高级设置"));
    expect(await screen.findByText("允许的用户 Open ID")).toBeVisible();
    expect(screen.queryByText("允许的群 Chat ID")).toBeNull();
    unmount();

    mockInvokeHandler("get_all_feature_config", () => feishu(true));
    render(<ButlerConfigCenter subNav="feishu" />);
    expect(await screen.findByText("还差一步：填写你的 Open ID")).toBeVisible();
});
