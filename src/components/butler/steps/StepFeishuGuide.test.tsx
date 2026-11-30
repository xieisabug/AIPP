import { act, render, screen } from "@testing-library/react";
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
    render(<StepFeishuGuide feishuEnabled feishuAppId="" feishuAppSecret="" feishuBaseUrl="https://open.feishu.cn"
        onEnabledChange={vi.fn()} onAppIdChange={vi.fn()} onAppSecretChange={vi.fn()} onBaseUrlChange={vi.fn()} />);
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
