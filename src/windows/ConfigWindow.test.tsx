import { StrictMode } from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { emit, listen } from "@tauri-apps/api/event";
import { afterEach, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { registerConfigBeforeLeave } from "@/lib/configLeaveGuard";
import ConfigWindow from "./ConfigWindow";

vi.mock("@tauri-apps/api/webviewWindow", () => ({
    getCurrentWebviewWindow: () => ({
        label: "config", listen,
        onCloseRequested: (handler: (event: { preventDefault: () => void }) => void) =>
            listen<{ preventDefault: () => void }>("test-close-requested", event => handler(event.payload)),
    }),
}));
vi.mock("@/hooks/useTheme", () => ({ useTheme: () => {} }));
vi.mock("@/hooks/use-mobile", () => ({ useIsMobile: () => false }));
vi.mock("@/hooks/use-platform", () => ({ usePlatform: () => "linux", useIsMobilePlatform: () => false }));
vi.mock("@/services/PluginRuntime", () => ({ pluginRuntime: { loadPlugins: async () => [] } }));
vi.mock("@/components/config/SettingsSearch", () => ({ default: () => null }));
vi.mock("@/components/config/LLMProviderConfig", () => ({ default: () => null }));
vi.mock("@/components/config/capabilities/CapabilitiesConfig", () => ({
    default: ({ subNav }: { subNav?: string }) => <div>{subNav}</div>,
}));
vi.mock("@/components/config/AssistantConfig", () => ({
    default: ({ subNav, onSubNavConsumed }: { subNav?: string; onSubNavConsumed: () => void }) =>
        <button onClick={onSubNavConsumed}>{subNav ?? "助手列表"}</button>,
}));

afterEach(clearAllMockHandlers);

it("should route legacy desktop settings requests to the matching capability tabs", async () => {
    let pending: { menu: string } | null = { menu: "skills-config" };
    mockInvokeHandler("take_config_navigation", () => {
        const target = pending;
        pending = null;
        return target;
    });
    render(<ConfigWindow />);
    expect(await screen.findByText("installed-skills")).toBeVisible();
    expect(screen.getByRole("button", { name: "能力" })).toHaveAttribute("aria-current", "page");
    pending = { menu: "mcp-config" };
    await act(() => emit("config-navigation-pending"));
    expect(await screen.findByText("discover-apps")).toBeVisible();
});

it.each([true, false])("selects the Butler menu when settings navigation arrives before mount: %s", async beforeMount => {
    const destination = { menu: "butler-config", showRequestId: "first" };
    let pending: typeof destination | null = beforeMount ? destination : null;
    const ready = vi.fn(() => ({
        selected: document.querySelector('[aria-current="page"]')?.textContent,
        form: screen.queryByRole("switch", { name: "启用总管家模式" }) !== null,
    }));
    mockInvokeHandler("config_navigation_ready", ready);
    let finishLoad!: () => void;
    const config = new Promise<never[]>(resolve => { finishLoad = () => resolve([]); });
    const load = vi.fn(() => config);
    mockInvokeHandler("get_all_feature_config", load);
    mockInvokeHandler("take_config_navigation", () => {
        const target = pending;
        pending = null;
        return target;
    });
    mockInvokeHandler("get_butler_proactive_config", () => ({ enabled: false }));
    mockInvokeHandler("get_butler_feishu_runtime_status", () => ({ configured: false }));
    mockInvokeHandler("get_filtered_models_for_select", () => []);
    mockInvokeHandler("get_models_for_select", () => []);
    render(<ConfigWindow />);

    if (!beforeMount) {
        expect(screen.getByRole("button", { name: "模型与提供商" })).toHaveAttribute("aria-current", "page");
        pending = destination;
        await act(() => emit("config-navigation-pending"));
    }

    await waitFor(() => expect(load).toHaveBeenCalled(), { timeout: 5000 });
    expect(screen.getByRole("heading", { name: "总管家" })).toBeVisible();
    expect(screen.queryByRole("switch", { name: "启用总管家模式" })).not.toBeInTheDocument();
    expect(ready).not.toHaveBeenCalled();
    await act(async () => finishLoad());
    expect(await screen.findByRole("heading", { name: "总管家" }, { timeout: 5000 })).toBeVisible();
    expect(screen.getByRole("button", { name: "总管家" })).toHaveAttribute("aria-current", "page");
    await waitFor(() => expect(ready).toHaveBeenCalledExactlyOnceWith({ requestId: "first" }));
    expect(ready).toHaveReturnedWith({ selected: "总管家", form: true });

    pending = { ...destination, showRequestId: "already-open" };
    await act(() => emit("config-navigation-pending"));
    await waitFor(() => expect(ready).toHaveBeenLastCalledWith({ requestId: "already-open" }));

    mockInvokeHandler("hide_config_window", () => undefined);
    await act(() => emit("test-close-requested", { preventDefault: vi.fn() }));
    await waitFor(() => expect(screen.getByRole("button", { name: "模型与提供商" })).toHaveAttribute("aria-current", "page"));
    pending = { ...destination, showRequestId: "reopen" };
    await act(() => emit("config-navigation-pending"));
    await waitFor(() => expect(ready).toHaveBeenLastCalledWith({ requestId: "reopen" }));
    expect(ready).toHaveLastReturnedWith({ selected: "总管家", form: true });
});

it("shows the leave prompt instead of waiting for a Butler form blocked by unsaved edits", async () => {
    let pending: { menu: string; showRequestId: string } | null = null;
    mockInvokeHandler("take_config_navigation", () => pending);
    const ready = vi.fn();
    mockInvokeHandler("config_navigation_ready", ready);
    render(<ConfigWindow />);
    await act(async () => {});
    const guard = vi.fn<(proceed: () => void) => void>();
    const unregister = registerConfigBeforeLeave(guard);
    try {
        pending = { menu: "butler-config", showRequestId: "dirty" };
        await act(() => emit("config-navigation-pending"));
        expect(guard).toHaveBeenCalledOnce();
        expect(ready).toHaveBeenCalledExactlyOnceWith({ requestId: "dirty" });
        expect(screen.getByRole("button", { name: "模型与提供商" })).toHaveAttribute("aria-current", "page");
        act(() => guard.mock.calls[0][0]());
        expect(screen.getByRole("button", { name: "总管家" })).toHaveAttribute("aria-current", "page");
    } finally {
        unregister();
    }
});

it("keeps the desktop settings window open until the leave guard allows closing", async () => {
    mockInvokeHandler("take_config_navigation", () => null);
    const hide = vi.fn();
    mockInvokeHandler("hide_config_window", hide);
    render(<ConfigWindow />);
    const guard = vi.fn<(proceed: () => void) => void>();
    const unregister = registerConfigBeforeLeave(guard);
    try {
        const preventDefault = vi.fn();
        await act(() => emit("test-close-requested", { preventDefault }));
        expect(preventDefault).toHaveBeenCalledOnce();
        expect(hide).not.toHaveBeenCalled();
        await act(async () => guard.mock.calls[0][0]());
        expect(hide).toHaveBeenCalledOnce();
    } finally {
        unregister();
    }
});

it("should deliver creation requests on startup and while open through the settings leave guard", async () => {
    const create = { menu: "assistant-config", subNav: "create" };
    let pending: typeof create | null = create;
    mockInvokeHandler("take_config_navigation", () => {
        const target = pending;
        pending = null;
        return target;
    });
    render(<StrictMode><ConfigWindow /></StrictMode>);
    fireEvent.click(await screen.findByRole("button", { name: "create" }));
    expect(screen.getByRole("button", { name: "助手列表" })).toBeVisible();

    const leaveGuard = vi.fn<(proceed: () => void) => void>();
    const unregister = registerConfigBeforeLeave(leaveGuard);
    try {
        pending = create;
        await act(async () => { await emit("config-navigation-pending"); });
        await waitFor(() => expect(leaveGuard).toHaveBeenCalledTimes(1));
        expect(screen.queryByRole("button", { name: "create" })).toBeNull();
        act(() => leaveGuard.mock.calls[0][0]());
        fireEvent.click(screen.getByRole("button", { name: "create" }));
        await act(async () => { await emit("config-navigation-pending"); });
        expect(leaveGuard).toHaveBeenCalledTimes(1);
        expect(screen.getByRole("button", { name: "助手列表" })).toBeVisible();
    } finally {
        unregister();
    }
});
