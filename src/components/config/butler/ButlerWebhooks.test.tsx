import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { ButlerWebhooks } from "./ButlerWebhooks";

beforeEach(clearAllMockHandlers);
const assistants = [{ key: "local", name: "开发助手" }];
const hook = { id: "h", local: true, enabled: true, assistant: "local", url: "https://example.org/hooks/test",
    prompt: "", events: [{ id: "a", status: "delivery_failed", created: 1 }] };

it("should create with only the assistant and keep credentials out of the form", async () => {
    const user = userEvent.setup();
    let created = false;
    const handle = vi.fn((args?: Record<string, unknown>) => {
        if (args?.action === "create") { created = true; return hook; }
        if (args?.action === "list") return { assistants, hooks: created ? [hook] : [] };
        return null;
    });
    mockInvokeHandler("butler_webhooks", handle);
    render(<ButlerWebhooks onLogin={vi.fn()} />);
    expect(await screen.findByRole("button", { name: "生成 Webhook" })).toBeDisabled();
    await user.click(screen.getByRole("combobox", { name: "执行助手" }));
    await user.click(await screen.findByRole("option", { name: "开发助手" }));
    await user.click(screen.getByText("生成 Webhook"));
    expect(await screen.findByText(hook.url)).toBeVisible();
    expect(handle).toHaveBeenCalledWith({ action: "create", assistant: "local", prompt: "" });
    await user.click(screen.getByText("复制验证密钥"));
    expect(handle).toHaveBeenCalledWith({ action: "secret", id: "h" });
    expect(screen.queryByRole("combobox")).toBeNull();
});

it("should edit the prompt and retry only the failed delivery", async () => {
    const handle = vi.fn(() => ({ assistants, hooks: [hook] }));
    mockInvokeHandler("butler_webhooks", handle);
    render(<ButlerWebhooks onLogin={vi.fn()} />);
    fireEvent.click(await screen.findByText("开发助手"));
    fireEvent.click(await screen.findByText("预处理提示词与接入说明"));
    fireEvent.change(screen.getByLabelText("开发助手的预处理提示词"), { target: { value: "只通知失败" } });
    fireEvent.click(screen.getByText("保存提示词"));
    expect(handle).toHaveBeenCalledWith({ action: "prompt", id: "h", prompt: "只通知失败" });
    fireEvent.click(screen.getByText("调用记录"));
    await waitFor(() => expect(screen.getByText("仅重发结果")).toBeEnabled());
    fireEvent.click(screen.getByText("仅重发结果"));
    expect(handle).toHaveBeenCalledWith({ action: "retry", id: "h", event: "a" });
});

it("should let users pause a missing assistant's hook without exposing its credentials", async () => {
    mockInvokeHandler("butler_webhooks", () => ({ assistants: [], hooks: [hook] }));
    render(<ButlerWebhooks onLogin={vi.fn()} />);
    fireEvent.click(await screen.findByText("本机找不到执行助手"));
    expect(await screen.findByText("暂停")).toBeEnabled();
    expect(screen.getByText(/事件无法执行/)).toBeVisible();
    expect(screen.queryByText("复制验证密钥")).toBeNull();
    expect(screen.getByText("仅重发结果")).toBeDisabled();
});

it("should offer sign in and recover on retry", async () => {
    const login = vi.fn();
    mockInvokeHandler("butler_webhooks", () => { throw new Error("请先登录"); });
    render(<ButlerWebhooks onLogin={login} />);
    fireEvent.click(await screen.findByText("前往数据与同步"));
    expect(login).toHaveBeenCalledOnce();
    mockInvokeHandler("butler_webhooks", () => ({ assistants, hooks: [] }));
    fireEvent.click(screen.getByText("重试"));
    expect(await screen.findByText("生成 Webhook")).toBeVisible();
    expect(screen.queryByRole("alert")).toBeNull();
});

it("should collapse existing entries and warn when the shared account has used 80 percent", async () => {
    const quota = { hooks: 3, paid: false, monthly: 1000, used: 800 };
    const hooks = [hook, { ...hook, id: "2", assistant: "other", enabled: false }, { ...hook, id: "3", local: false, assistant: "remote" }];
    mockInvokeHandler("butler_webhooks", () => ({ quota, hooks, assistants: [...assistants,
        { key: "other", name: "运营助手" }, { key: "new", name: "总管家" }] }));
    render(<ButlerWebhooks onLogin={vi.fn()} />);
    expect(await screen.findByText("本月已调用 800 / 1,000 次")).toBeVisible();
    expect(screen.getByRole("status")).toHaveTextContent("80%");
    expect(screen.getByText("新增")).toBeDisabled();
    expect(screen.queryByText(hook.url)).toBeNull();
    fireEvent.click(screen.getByText("开发助手"));
    expect(screen.getByText("暂停")).toBeEnabled();
    fireEvent.click(screen.getByText("运营助手"));
    expect(screen.getByText("启用")).toBeEnabled();
    expect(screen.queryByText("暂停")).toBeNull();
    expect(screen.getByText("在其他设备管理").closest("button")).toBeDisabled();
});

it("should preserve the active slots and show monthly exhaustion after downgrade", async () => {
    mockInvokeHandler("butler_webhooks", () => ({
        quota: { hooks: 1, paid: false, monthly: 1000, used: 1200 },
        assistants: [...assistants, { key: "second", name: "运营助手" }],
        hooks: [hook, { ...hook, id: "2", assistant: "second", enabled: false }],
    }));
    render(<ButlerWebhooks onLogin={vi.fn()} />);
    expect(await screen.findByRole("status")).toHaveTextContent("本月额度已用完");
    expect(screen.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "100");
    fireEvent.click(screen.getByText("运营助手"));
    expect(screen.getByText("启用")).toBeDisabled();
});

it("should stay idle and refresh once for a burst of Webhook notifications", async () => {
    const handle = vi.fn(() => ({ assistants, hooks: [hook] }));
    mockInvokeHandler("butler_webhooks", handle);
    render(<ButlerWebhooks onLogin={vi.fn()} />);
    fireEvent.click(await screen.findByText("开发助手"));
    vi.useFakeTimers();
    try {
        await act(async () => { await vi.advanceTimersByTimeAsync(65000); });
        expect(handle).toHaveBeenCalledTimes(1);
        await act(async () => {
            await emit("butler-webhook-changed", null);
            await emit("butler-webhook-changed", null);
            await vi.advanceTimersByTimeAsync(450);
        });
        expect(handle).toHaveBeenCalledTimes(2);
        expect(screen.getByText("复制验证密钥")).toBeVisible();
    } finally {
        vi.useRealTimers();
    }
});
