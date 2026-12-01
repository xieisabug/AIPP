import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { FeishuRuntimeStatus } from "@/hooks/useFeishuRuntimeStatus";
import StepFeishuGuide from "./StepFeishuGuide";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

it("shows handshake errors and keeps the recovered idle connection when an older read finishes", async () => {
    let emit!: (payload: Partial<FeishuRuntimeStatus>) => void;
    vi.mocked(listen).mockImplementation(async (_name, handler) => {
        emit = payload => handler({ event: "butler_feishu_status_changed", id: 1, payload } as Parameters<typeof handler>[0]);
        return () => {};
    });
    let finishRead!: (value: Partial<FeishuRuntimeStatus>) => void;
    vi.mocked(invoke).mockReturnValue(new Promise(resolve => { finishRead = resolve; }));
    render(<StepFeishuGuide />);
    await act(async () => {});
    act(() => emit({ status_text: "飞书连接失败，准备重连", last_error: "WebSocket 握手失败：HTTP 403",
        last_status_at: "2026-11-30T01:00:01+00:00" }));
    expect(screen.getByRole("alert").textContent).toContain("HTTP 403");
    act(() => emit({ connected: true, status_text: "飞书机器人已连接，等待消息",
        last_status_at: "2026-11-30T01:00:02+00:00" }));
    await act(async () => finishRead({ status_text: "正在连接飞书长连接", last_status_at: "2026-11-30T01:00:00+00:00" }));
    expect(screen.getByText("飞书机器人已连接，等待消息")).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
});

it("requests group mentions only on selection and never applies a late registration after cancellation", async () => {
    vi.mocked(listen).mockResolvedValue(() => {});
    let finishPoll!: (value: unknown) => void;
    vi.mocked(invoke).mockImplementation(async command => {
        if (command === "get_butler_feishu_runtime_status") return { status_text: "未配置" };
        if (command === "begin_feishu_registration") return { url: "https://open.feishu.cn/", svg: "<svg/>", interval: 0 };
        if (command === "poll_feishu_registration") return new Promise(resolve => { finishPoll = resolve; });
    });
    render(<StepFeishuGuide />);
    await screen.findByText("未配置");
    const group = screen.getByRole("checkbox", { name: /群内/ });
    expect(group.getAttribute("aria-checked")).toBe("false");
    fireEvent.click(group);
    fireEvent.click(screen.getByRole("button", { name: "扫码创建机器人" }));
    await screen.findByText("等待飞书确认");
    await waitFor(() => expect(finishPoll).toBeTypeOf("function"));
    expect(invoke).toHaveBeenCalledWith("begin_feishu_registration", { id: expect.any(String), groupMentions: true });
    fireEvent.click(screen.getByRole("button", { name: "取消接入" }));
    await act(async () => finishPoll({ state: "ready", app_id: "cli_other", owner_known: true }));
    expect(invoke).not.toHaveBeenCalledWith("apply_feishu_registration", expect.anything());
});

it("keeps credential acquisition, connection, and verified private replies distinct", async () => {
    let emit!: (payload: Partial<FeishuRuntimeStatus>) => void;
    vi.mocked(listen).mockImplementation(async (_name, handler) => {
        emit = payload => handler({ event: "butler_feishu_status_changed", id: 1, payload } as Parameters<typeof handler>[0]);
        return () => {};
    });
    const saved = { configured: true, enabled: true, butler_enabled: true, app_id: "cli_new", bot_name: "我的管家" };
    let persisted = false;
    vi.mocked(invoke).mockImplementation(async command => {
        if (command === "get_butler_feishu_runtime_status") return persisted ? saved : { configured: false };
        if (command === "begin_feishu_registration") return { url: "https://open.feishu.cn/", svg: "<svg/>", interval: 0 };
        if (command === "poll_feishu_registration") return { state: "ready", app_id: "cli_new", owner_known: true };
        if (command === "apply_feishu_registration") persisted = true;
    });
    render(<StepFeishuGuide />);
    const start = screen.getByRole("button", { name: "扫码创建机器人" });
    await waitFor(() => expect(start).not.toBeDisabled());
    fireEvent.click(start);
    await screen.findByText("我的管家");
    expect(screen.queryByText("消息收发已验证")).toBeNull();
    act(() => emit({ ...saved, connected: true, last_event_at: "2026-11-30T10:00:00Z" }));
    expect(screen.getByRole("button", { name: "打开机器人对话" })).toBeTruthy();
    expect(screen.queryByText("消息收发已验证")).toBeNull();
    act(() => emit({ ...saved, connected: true, messaging_verified: true }));
    expect(screen.getByText("消息收发已验证")).toBeTruthy();
});
