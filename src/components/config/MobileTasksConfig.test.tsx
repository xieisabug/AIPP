import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { invoke } from "@tauri-apps/api/core";
import MobileTasksConfig from "./MobileTasksConfig";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn().mockResolvedValue(() => {}) }));
vi.mock("@/hooks/useMobileResume", () => ({ useMobileResume: vi.fn() }));

describe("mobile task controls", () => {
    beforeEach(() => {
        vi.clearAllMocks();
        vi.mocked(invoke).mockImplementation(async command => {
            if (command === "get_mobile_butler_overview") return { main_conversation_id: 1, tasks: [{ task_conversation_id: 2, title: "同步任务", status: "running", is_running: false }], local_permissions: [] };
            if (command === "list_scheduled_tasks") return [{ id: 3, name: "计划任务", enabled: true, prompt: "检查状态", scheduleText: "每天 09:00", upcomingText: [] }];
            if (command === "get_butler_feishu_runtime_status") return { configured: false, running: false, connected: false, status_text: "未配置" };
            if (command === "get_assistants") return [{ id: 4, name: "API 助手", assistant_type: 0 }];
            if (command === "get_assistant_execution_capability") return { available: true, issues: [] };
            if (command === "list_scheduled_task_runs") return [{ runId: "remote-1", status: "running", localRunning: false }, { runId: "missed-1", status: "missed", localRunning: false }];
            throw new Error(`unexpected command: ${command}`);
        });
    });
    it.each([["允许一次", "allow"], ["拒绝", "deny"]])("should submit the local permission when clicking %s", async (label, decision) => {
        const original = vi.mocked(invoke).getMockImplementation()!;
        vi.mocked(invoke).mockImplementation(async (command, args) => {
            if (command === "get_mobile_butler_overview") return {
                main_conversation_id: 1, tasks: [],
                local_permissions: [{ event: { request_id: "local-1", operation: "write_file", path: "/demo" } }],
            };
            if (command === "confirm_operation_permission") return;
            return original(command, args);
        });
        render(<MobileTasksConfig />);
        fireEvent.click(await screen.findByRole("button", { name: label }));
        expect(invoke).toHaveBeenCalledWith("confirm_operation_permission", { requestId: "local-1", decision });
    });

    it("should omit progress cards and their control queries when tasks are loaded", async () => {
        render(<MobileTasksConfig />);
        await screen.findByText("同步任务");
        expect(screen.queryByRole("region", { name: /工作进展/ })).toBeNull();
        expect(screen.queryByText("下一步：", { exact: false })).toBeNull();
        expect(screen.getByText("查看详情")).toBeTruthy();
        expect(invoke).not.toHaveBeenCalledWith("get_butler_task_control", expect.anything());
    });
    it("should show remote running records as unknown without control when no local runtime exists", async () => {
        render(<MobileTasksConfig />);
        await screen.findByText("同步任务");
        expect(screen.queryByText("取消本机执行")).toBeNull();
        fireEvent.click(screen.getByText("查看运行记录"));
        await screen.findByText("结果未知（本机没有运行实例）");
        expect(screen.getByText("已错过，未执行")).toBeTruthy();
        expect(screen.queryByText("停止本机运行")).toBeNull();
        expect(invoke).not.toHaveBeenCalledWith("load_butler_main_conversation", expect.anything());
        expect(invoke).not.toHaveBeenCalledWith("run_scheduled_task_now", expect.anything());
    });
    it("should preserve task input and reject duplicate clicks when dispatch fails", async () => {
        const original = vi.mocked(invoke).getMockImplementation()!;
        let rejectDispatch: (reason: unknown) => void = () => {};
        vi.mocked(invoke).mockImplementation((command, args) => command === "spawn_butler_task_conversation" ? new Promise((_, reject) => { rejectDispatch = reject; }) : original(command, args));
        render(<MobileTasksConfig />);
        const user = userEvent.setup();
        await user.click(await screen.findByRole("combobox", { name: "执行助手" }));
        await user.click(await screen.findByRole("option", { name: "API 助手" }));
        fireEvent.change(screen.getByLabelText("任务标题"), { target: { value: "测试任务" } });
        fireEvent.change(screen.getByLabelText("任务目标"), { target: { value: "保留内容" } });
        await waitFor(() => expect(screen.getByText("在本机派发")).toBeEnabled());
        fireEvent.click(screen.getByText("在本机派发"));
        fireEvent.click(screen.getByText("在本机派发"));
        expect(vi.mocked(invoke).mock.calls.filter(([name]) => name === "spawn_butler_task_conversation")).toHaveLength(1);
        rejectDispatch(new Error("MOBILE_UNSUPPORTED: assistant_id=4; CLI"));
        await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("assistant_id=4"));
        expect((screen.getByLabelText("任务目标") as HTMLTextAreaElement).value).toBe("保留内容");
    });
    it("should explain incompatible assistants without dispatching or changing the selection when capability fails", async () => {
        const original = vi.mocked(invoke).getMockImplementation()!;
        vi.mocked(invoke).mockImplementation((command, args) => {
            if (command === "get_assistants") return Promise.resolve([{ id: 8, name: "桌面助手", assistant_type: 4 }]);
            if (command === "get_assistant_execution_capability") return Promise.resolve({ available: false, issues: [{ reason: "本地 CLI 需要桌面进程" }] });
            return original(command, args);
        });
        render(<MobileTasksConfig />);
        const user = userEvent.setup();
        await user.click(await screen.findByRole("combobox", { name: "执行助手" }));
        await user.click(await screen.findByRole("option", { name: "桌面助手" }));
        fireEvent.change(screen.getByLabelText("任务标题"), { target: { value: "测试任务" } });
        fireEvent.change(screen.getByLabelText("任务目标"), { target: { value: "保留目标" } });
        await screen.findByText(/此助手无法在本机执行.*本地 CLI/);
        expect(screen.getByRole("combobox", { name: "执行助手" })).toHaveTextContent("桌面助手");
        expect(screen.getByText("在本机派发")).toBeDisabled();
        expect(vi.mocked(invoke).mock.calls.some(([command]) => command === "spawn_butler_task_conversation")).toBe(false);
    });
    it("should discard old run records when another task is selected during refresh", async () => {
        const original = vi.mocked(invoke).getMockImplementation()!;
        let readsA = 0;
        let resolveOld: (value: unknown) => void = () => {};
        vi.mocked(invoke).mockImplementation((command, args: any) => {
            if (command === "list_scheduled_tasks") return Promise.resolve([
                { id: 3, name: "任务A", enabled: true, prompt: "A", scheduleText: "每天 09:00", upcomingText: [] },
                { id: 5, name: "任务B", enabled: true, prompt: "B", scheduleText: "每天 09:00", upcomingText: [] },
            ]);
            if (command === "list_scheduled_task_runs") {
                if (args.taskId === 3 && ++readsA > 1) return new Promise(resolve => { resolveOld = resolve; });
                return Promise.resolve([{ runId: args.taskId === 3 ? "run-A" : "run-B", status: "running", localRunning: true }]);
            }
            return original(command, args);
        });
        render(<MobileTasksConfig />);
        await screen.findByText("任务A");
        fireEvent.click(screen.getAllByText("查看运行记录")[0]);
        await screen.findByText("run-A");
        await waitFor(() => expect(screen.getAllByText("查看运行记录")[1]).not.toBeDisabled());
        fireEvent.click(screen.getByText("刷新本机状态"));
        await waitFor(() => expect(readsA).toBeGreaterThan(1));
        fireEvent.click(screen.getAllByText("查看运行记录")[1]);
        await screen.findByText("run-B");
        await act(async () => { resolveOld([{ runId: "stale-A", status: "running", localRunning: true }]); });
        expect(screen.queryByText("stale-A")).toBeNull();
        expect(screen.getByText("run-B")).toBeTruthy();
    });
    it("should expose stop for a manual run without opening records first", async () => {
        const original = vi.mocked(invoke).getMockImplementation()!;
        let running = false;
        vi.mocked(invoke).mockImplementation((command, args) => {
            if (command === "run_scheduled_task_now") {
                running = true;
                return Promise.resolve("local-run");
            }
            if (command === "list_scheduled_task_runs") return Promise.resolve([{ runId: "local-run", status: running ? "running" : "cancelled", localRunning: running }]);
            if (command === "stop_scheduled_task_run") {
                running = false;
                return Promise.resolve(true);
            }
            return original(command, args);
        });
        render(<MobileTasksConfig />);
        fireEvent.click(await screen.findByText("在本机运行一次"));
        const stop = await screen.findByText("停止本机运行");
        expect(stop).not.toBeDisabled();
        fireEvent.click(stop);
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("stop_scheduled_task_run", { taskId: 3, runId: "local-run" }));
        await waitFor(() => expect(screen.queryByText("停止本机运行")).toBeNull());
    });
});
