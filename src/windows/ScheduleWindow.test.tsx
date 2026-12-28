import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import ScheduleWindow from "./ScheduleWindow";

vi.mock("@/hooks/useTheme", () => ({ useTheme: () => ({}) }));
vi.mock("@/components/window/WindowTitleBar", () => ({ WindowTopBar: () => null }));
vi.mock("@/hooks/useAssistantListListener", async () => {
    const { useEffect } = await import("react");
    return {
        useAssistantListListener: ({ onAssistantListChanged }: { onAssistantListChanged: (rows: unknown[]) => void }) => {
            useEffect(() => onAssistantListChanged([{ id: 1, name: "测试助手", assistant_type: 0 }]), [onAssistantListChanged]);
        },
    };
});

afterEach(clearAllMockHandlers);

it("should distinguish a failed task list from an empty one and retry", async () => {
    const load = vi.fn().mockRejectedValueOnce(new Error("读取失败")).mockResolvedValue([]);
    mockInvokeHandler("list_scheduled_tasks", load);
    render(<ScheduleWindow />);
    expect(await screen.findByRole("alert")).toHaveTextContent("读取失败");
    expect(screen.queryByText("还没有定时任务")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(await screen.findByText("还没有定时任务")).toBeVisible();
    expect(load).toHaveBeenCalledTimes(2);
});

it("should keep the draft and show a failed save in the editor", async () => {
    mockInvokeHandler("list_scheduled_tasks", () => []);
    mockInvokeHandler("preview_schedule", () => ({ scheduleText: "每天", upcomingText: ["明天"] }));
    mockInvokeHandler("create_scheduled_task", () => { throw new Error("名称已存在"); });
    render(<ScheduleWindow />);
    fireEvent.click(await screen.findByText("新建任务"));
    const name = await screen.findByPlaceholderText(/周四休息/);
    fireEvent.change(name, { target: { value: "喝水提醒" } });
    fireEvent.change(screen.getByPlaceholderText(/写清背景/), { target: { value: "提醒喝水" } });
    const submit = screen.getByRole("button", { name: "保存" });
    await waitFor(() => expect(submit).toBeEnabled());
    fireEvent.click(submit);
    expect(await screen.findByRole("alert")).toHaveTextContent("名称已存在");
    expect(name).toHaveValue("喝水提醒");
    expect(submit).toBeEnabled();
});
