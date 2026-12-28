import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { expect, it, vi } from "vitest";
import { sendNotification } from "@tauri-apps/plugin-notification";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { __resetPlatformCacheForTests } from "@/hooks/use-platform";
import GeneralAppearanceConfig from "./GeneralAppearanceConfig";

vi.mock("@tauri-apps/plugin-notification", () => ({
    isPermissionGranted: vi.fn(),
    requestPermission: vi.fn(),
    sendNotification: vi.fn(),
}));

it("opens the guide from settings and refreshes the entry when provider or assistant configuration changes", async () => {
    let canOpen = true;
    const openGuide = vi.fn();
    mockInvokeHandler("get_platform", () => "windows");
    mockInvokeHandler("get_all_feature_config", () => []);
    mockInvokeHandler("list_syntect_themes", () => []);
    mockInvokeHandler("get_autostart_state", () => false);
    mockInvokeHandler("get_onboarding_state", () => ({ canOpen }));
    mockInvokeHandler("open_onboarding_window", openGuide);
    render(<GeneralAppearanceConfig />);
    fireEvent.click(await screen.findByRole("button", { name: "打开引导" }));
    expect(openGuide).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("combobox", { name: "默认主页窗口" })).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "系统外观主题" })).toBeInTheDocument();

    canOpen = false;
    await act(() => emit("llm_provider_changed"));
    await waitFor(() => expect(screen.queryByText("首次使用引导")).not.toBeInTheDocument());
    canOpen = true;
    await act(() => emit("assistant_list_changed"));
    expect(await screen.findByRole("button", { name: "打开引导" })).toBeVisible();
});

it("sends the Android confirmation on the reply channel after the switch is saved", async () => {
    __resetPlatformCacheForTests();
    mockInvokeHandler("get_platform", () => "android");
    mockInvokeHandler("get_all_feature_config", () => []);
    mockInvokeHandler("list_syntect_themes", () => []);
    const granted = { status: "granted", notificationsEnabled: true, apiLevel: 33 };
    mockInvokeHandler("mobile_get_notification_permission_status", () => granted);
    mockInvokeHandler("mobile_request_notification_permission", () => granted);
    const save = vi.fn();
    mockInvokeHandler("save_feature_config", save);
    render(<GeneralAppearanceConfig />);
    fireEvent.click(await screen.findByRole("switch", { name: "消息或任务完成时通知" }));
    expect(screen.queryByText("默认主页窗口")).not.toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "系统外观主题" })).toBeInTheDocument();
    await waitFor(() => expect(sendNotification).toHaveBeenCalledWith(expect.objectContaining({
        channelId: "aipp_conversation_events",
    })));
    expect(save).toHaveBeenCalledWith(expect.objectContaining({
        config: expect.objectContaining({ notification_on_completion: "true" }),
    }));
});
