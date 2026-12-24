import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { emit } from "@tauri-apps/api/event";
import { useForm } from "react-hook-form";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";

import { DataFolderConfigForm } from "./DataFolderConfigForm";

const platformState = vi.hoisted(() => ({ value: "windows" }));

vi.mock("@/hooks/use-platform", () => ({
    usePlatform: () => platformState.value,
    useIsMobilePlatform: () => platformState.value === "android" || platformState.value === "ios",
}));

vi.mock("sonner", () => ({
    toast: { success: vi.fn(), error: vi.fn(), warning: vi.fn() },
}));

function status(overrides: Record<string, unknown> = {}) {
    return {
        mode: "self_hosted",
        server_url: "https://sync.example.com",
        token_configured: true,
        connected: true,
        running: true,
        syncing: false,
        paused: false,
        last_sync_at: null,
        last_error: null,
        pending_outbox_count: 0,
        pushing_outbox_count: 0,
        failed_outbox_count: 0,
        dead_letter_count: 0,
        needs_reset: false,
        conflict_resolved_count: 0,
        server_cursor: 12,
        dangling_fk_count: 0,
        secret_sync_state: "needs_passphrase",
        secret_sync_message: "需要输入同步口令才能同步 API Key",
        secret_pending_count: 1,
        duplicate_provider_conflicts: [],
        ...overrides,
    };
}

function Harness({ mode = "self_hosted" }: { mode?: string }) {
    const form = useForm({ defaultValues: { mode, server_url: "", token: "" } });
    return <DataFolderConfigForm form={form} />;
}

function setViewport(width: number, platform: string) {
    platformState.value = platform;
    window.innerWidth = width;
    window.dispatchEvent(new Event("resize"));
}

async function renderWith(initial: Record<string, unknown>) {
    mockInvokeHandler("get_sync_status", () => status(initial));
    render(<Harness />);
    await screen.findByText(String(status(initial).secret_sync_message));
}

function setPassphraseCalls() {
    return vi.mocked(invoke).mock.calls.filter(([command]) => command === "set_sync_passphrase");
}

const viewports = [
    { name: "desktop", width: 1400, platform: "windows" },
    { name: "mobile", width: 390, platform: "android" },
];

describe.each(viewports)("DataFolderConfigForm encrypted API Key sync ($name)", ({ width, platform }) => {
    beforeEach(() => setViewport(width, platform));

    afterEach(() => {
        clearAllMockHandlers();
        vi.clearAllMocks();
        setViewport(1024, "windows");
    });

    it("shows the API Key sync row in self-hosted mode", async () => {
        await renderWith({});
        expect(screen.getByTestId("secret-sync-status").closest(".hidden")).toBeNull();
    });

    it("shows resumed transfer progress without opening details and clears it when stopped", async () => {
        const transfer = {
            phase: "upload_parts", done: 6_000_000, resumed: 4_000_000, total: 10_000_000,
            elapsed_ms: 4000, idle_ms: 0, rows: 0, batch_bytes: 0, attempt: 1,
        };
        await renderWith({ syncing: true, pending_outbox_count: 1126, transfer });
        expect(screen.getByText(/待推送 1,126 条/)).toBeInTheDocument();
        expect(screen.getByRole("progressbar", { name: "上传当前记录" })).toHaveAttribute("aria-valuenow", "60");
        expect(screen.getByText("平均 500.0 KB/s")).toBeInTheDocument();
        expect(screen.getByText("预计还需 8 秒")).toBeInTheDocument();
        await act(async () => {
            await emit("sync_transfer_progress", { ...transfer, phase: "download_parts", done: 4_000_000, attempt: 2 });
        });
        expect(screen.getByRole("progressbar", { name: "下载当前记录" })).toHaveAttribute("aria-valuenow", "40");
        expect(screen.queryByText(/待推送 1,126 条/)).not.toBeInTheDocument();
        expect(screen.getByText("第 2 次尝试")).toBeInTheDocument();
        expect(screen.queryByText(/预计还需/)).not.toBeInTheDocument();
        await act(async () => {
            await emit("sync_status_changed", status({ syncing: false }));
            await emit("sync_transfer_progress", transfer);
        });
        expect(screen.queryByRole("progressbar")).not.toBeInTheDocument();
    });

    it("does not estimate unknown totals or show a stale speed while waiting", async () => {
        const transfer = {
            phase: "download", done: 800_000, resumed: 0, total: null,
            elapsed_ms: 1000, idle_ms: 0, rows: 0, batch_bytes: 0, attempt: 1,
        };
        await renderWith({ syncing: true, transfer });
        expect(screen.getByText("平均 800.0 KB/s")).toBeInTheDocument();
        expect(screen.queryByRole("progressbar")).not.toBeInTheDocument();
        expect(screen.queryByText(/预计还需/)).not.toBeInTheDocument();
        await act(async () => {
            await emit("sync_transfer_progress", {
                ...transfer, phase: "upload", batch_bytes: 2_000_000, rows: 20, idle_ms: 18000, elapsed_ms: 19000,
            });
        });
        expect(screen.getByText(/已确认 20 条/)).toBeInTheDocument();
        expect(screen.getByText(/等待确认.*18 秒/)).toBeInTheDocument();
        expect(screen.queryByText(/平均 .*\/s/)).not.toBeInTheDocument();
    });

    it("should keep the latest event status when an older resume read finishes", async () => {
        await renderWith({});
        let resolveRead: (value: unknown) => void = () => {};
        mockInvokeHandler("get_sync_status", () => new Promise(resolve => { resolveRead = resolve; }));
        fireEvent(window, new Event("online"));
        await act(async () => { await emit("sync_status_changed", status({ secret_sync_message: "恢复后的最新状态" })); });
        await screen.findByText("恢复后的最新状态");
        await act(async () => { resolveRead(status({ secret_sync_message: "断网前的旧状态" })); });
        expect(screen.getByText("恢复后的最新状态")).toBeInTheDocument();
        expect(screen.queryByText("断网前的旧状态")).not.toBeInTheDocument();
    });

    it("should initialize saved settings when a status event beats the first read", async () => {
        let resolveRead: (value: unknown) => void = () => {};
        mockInvokeHandler("get_sync_status", () => new Promise(resolve => { resolveRead = resolve; }));
        render(<Harness mode="local" />);
        await act(async () => { await emit("sync_status_changed", status({ server_url: "https://fresh.example.com", secret_sync_message: "首次事件状态" })); });
        expect(await screen.findByDisplayValue("https://fresh.example.com")).toBeInTheDocument();
        await act(async () => { resolveRead(status({ mode: "local", server_url: "" })); });
        expect(screen.getByDisplayValue("https://fresh.example.com")).toBeInTheDocument();
    });

    it("should ignore stale read errors when a newer status event has recovered", async () => {
        await renderWith({});
        let rejectRead: (reason: unknown) => void = () => {};
        mockInvokeHandler("get_sync_status", () => new Promise((_, reject) => { rejectRead = reject; }));
        fireEvent(window, new Event("online"));
        await act(async () => { await emit("sync_status_changed", status({ secret_sync_message: "已恢复连接" })); });
        await act(async () => { rejectRead(new Error("stale-network-failure")); });
        expect(screen.getByText("已恢复连接")).toBeInTheDocument();
        expect(screen.queryByText(/stale-network-failure/)).not.toBeInTheDocument();
    });

    it("has a single save button that validates locally, then saves", async () => {
        await renderWith({});
        expect(screen.getByText("需要输入同步口令才能同步 API Key")).toBeTruthy();
        const save = screen.getByRole("button", { name: "保存口令" });
        expect((save as HTMLButtonElement).disabled).toBe(true);
        for (const gone of ["验证口令", "更换口令", "清除本机口令", "合并重复供应商"]) {
            expect(screen.queryByRole("button", { name: gone })).toBeNull();
        }

        const input = screen.getByLabelText("同步口令") as HTMLInputElement;
        expect(input.type).toBe("password");
        expect(input.className).toContain("w-full");
        fireEvent.change(input, { target: { value: "short" } });
        expect(screen.getByLabelText("同步口令")).toBe(input); // not remounted while typing
        fireEvent.click(screen.getByRole("button", { name: "保存口令" }));
        expect(await screen.findByText("同步口令至少需要 8 个字符")).toBeTruthy();
        expect(setPassphraseCalls()).toHaveLength(0);

        mockInvokeHandler("set_sync_passphrase", () =>
            status({ secret_sync_state: "ready", secret_sync_message: "API Key 已加密同步" }),
        );
        fireEvent.change(screen.getByLabelText("同步口令"), { target: { value: "shared passphrase" } });
        await act(async () => {
            fireEvent.click(screen.getByRole("button", { name: "保存口令" }));
        });
        await screen.findByText("API Key 已加密同步");
        expect(setPassphraseCalls()).toHaveLength(1);
        expect(setPassphraseCalls()[0][1]).toEqual({
            request: { passphrase: "shared passphrase", replace_existing: false },
        });
        expect((screen.getByLabelText("同步口令") as HTMLInputElement).value).toBe("");
        expect(screen.getByRole("button", { name: "保存口令" })).toBeTruthy();
    });

    it("asks before replacing when the passphrase does not match, and replaces only on confirm", async () => {
        await renderWith({ secret_sync_state: "mismatch", secret_sync_message: "同步口令已在其他设备更换，请输入新口令" });
        mockInvokeHandler("set_sync_passphrase", (args: unknown) => {
            const { request } = args as { request: { replace_existing: boolean } };
            if (!request.replace_existing) {
                throw "SYNC_PASSPHRASE_MISMATCH: 输入的口令与已有同步口令不一致";
            }
            return status({ secret_sync_state: "ready", secret_sync_message: "API Key 已加密同步" });
        });
        fireEvent.change(screen.getByLabelText("同步口令"), { target: { value: "brand new passphrase" } });
        await act(async () => {
            fireEvent.click(screen.getByRole("button", { name: "保存口令" }));
        });
        expect(await screen.findByText("输入的口令与已有同步口令不一致。继续将更换所有设备的同步口令，其他设备需要重新输入新口令。")).toBeTruthy();
        expect(screen.queryByText(/SYNC_PASSPHRASE_MISMATCH/)).toBeNull();
        expect(setPassphraseCalls()).toHaveLength(1);

        await act(async () => {
            fireEvent.click(await screen.findByRole("button", { name: "确认" }));
        });
        await waitFor(() => expect(setPassphraseCalls()).toHaveLength(2));
        expect(setPassphraseCalls()[1][1]).toEqual({
            request: { passphrase: "brand new passphrase", replace_existing: true },
        });
        await screen.findByText("API Key 已加密同步");
    });

    it("cancelling the mismatch dialog changes nothing", async () => {
        await renderWith({ secret_sync_state: "needs_passphrase" });
        mockInvokeHandler("set_sync_passphrase", () => {
            throw "SYNC_PASSPHRASE_MISMATCH: 输入的口令与已有同步口令不一致";
        });
        fireEvent.change(screen.getByLabelText("同步口令"), { target: { value: "typo passphrase" } });
        await act(async () => {
            fireEvent.click(screen.getByRole("button", { name: "保存口令" }));
        });
        await act(async () => {
            fireEvent.click(await screen.findByRole("button", { name: "取消" }));
        });
        expect(setPassphraseCalls()).toHaveLength(1);
        expect(screen.getByText("需要输入同步口令才能同步 API Key")).toBeTruthy();
    });

    it("names same-name providers whose keys conflict, without any merge button", async () => {
        await renderWith({ secret_sync_state: "ready", secret_sync_message: "API Key 已加密同步", duplicate_provider_conflicts: ["Relay"] });
        expect(screen.getByTestId("provider-conflict-status").textContent).toBe("同名供应商「Relay」的 API Key 不一致，未自动合并");
        expect(screen.queryByRole("button", { name: "合并重复供应商" })).toBeNull();
    });

    it("shows no conflict line when there is none", async () => {
        await renderWith({ secret_sync_state: "not_configured", secret_sync_message: "未设置口令，API Key 不同步" });
        expect(screen.queryByTestId("provider-conflict-status")).toBeNull();
    });

    it("hides the API Key sync controls in local mode", async () => {
        mockInvokeHandler("get_sync_status", () => status({ mode: "local" }));
        render(<Harness mode="local" />);
        await waitFor(() => expect(vi.mocked(invoke).mock.calls.some(([command]) => command === "get_sync_status")).toBe(true));
        // ConfigForm keeps hidden rows mounted with the `hidden` class.
        const row = await screen.findByTestId("secret-sync-status");
        expect(row.closest(".hidden")).not.toBeNull();
    });
});

describe("DataFolderConfigForm server changes", () => {
    beforeEach(() => {
        setViewport(1400, "windows");
        mockInvokeHandler("begin_sync_server_switch", () => ({ id:"switch", old_url:"https://sync.example.com", has_sync_state:true }));
        mockInvokeHandler("cancel_sync_server_switch", () => undefined);
    });
    afterEach(() => { clearAllMockHandlers(); vi.clearAllMocks(); });
    it("should open the choice dialog only on save when the address changes", async () => {
        await renderWith({});
        fireEvent.change(screen.getByDisplayValue("https://sync.example.com"), { target:{value:"https://new.example.com"} });
        expect(screen.queryByRole("dialog")).toBeNull();
        fireEvent.click(screen.getAllByRole("button", { name:"保存配置" })[0]);
        await screen.findByRole("dialog");
        expect(screen.getByRole("button", { name:"下一步" })).toBeDisabled();
        expect(vi.mocked(invoke).mock.calls.some(([command]) => command === "save_sync_settings")).toBe(false);
        fireEvent.click(screen.getByRole("button", { name:"取消" }));
        await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    });
    it("should save a verified token without asking for a migration choice when the account is unchanged", async () => {
        mockInvokeHandler("inspect_sync_server_switch", () => ({ mode:"migration" }));
        mockInvokeHandler("commit_sync_server_switch", () => status());
        await renderWith({});
        fireEvent.change(screen.getByPlaceholderText("留空则沿用已保存 token"), { target:{value:"rotated-token"} });
        fireEvent.click(screen.getAllByRole("button", { name:"保存配置" })[0]);
        await waitFor(() => expect(vi.mocked(invoke).mock.calls.some(([command]) => command === "commit_sync_server_switch")).toBe(true));
        expect(screen.queryByRole("dialog")).toBeNull();
    });
    it("should ask for a connection choice when the new token belongs to another account", async () => {
        mockInvokeHandler("inspect_sync_server_switch", () => ({ mode:null, needs_choice:true }));
        await renderWith({});
        fireEvent.change(screen.getByPlaceholderText("留空则沿用已保存 token"), { target:{value:"other-token"} });
        fireEvent.click(screen.getAllByRole("button", { name:"保存配置" })[0]);
        await screen.findByRole("dialog");
        expect(screen.getByRole("button", { name:"下一步" })).toBeDisabled();
        expect(vi.mocked(invoke).mock.calls.some(([command]) => command === "commit_sync_server_switch")).toBe(false);
        fireEvent.click(screen.getByRole("button", { name:"取消" }));
        await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    });
});
