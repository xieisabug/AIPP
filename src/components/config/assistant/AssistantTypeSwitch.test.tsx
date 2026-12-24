import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { AssistantTypeSwitch } from "./AssistantTypeSwitch";

vi.mock("@/hooks/useFilteredModels", () => ({
    useFilteredModels: (type: number) => ({ loading: false, error: null, models: type === 0 ? [
        { id: 1, llm_provider_id: 7, code: "accounts/fireworks/routers/deepseek-v4p1-flash-1214-spot",
            name: "Fireworks API / accounts/fireworks/routers/deepseek-v4p1-flash-1214-spot" },
    ] : [
        { id: 0, llm_provider_id: 8, code: "acp", name: "Codex 默认模型" },
    ] }),
}));

beforeEach(clearAllMockHandlers);

it("should wrap a long model label and submit the complete model code when switching to chat", async () => {
    const code = "accounts/fireworks/routers/deepseek-v4p1-flash-1214-spot";
    mockInvokeHandler("preview_assistant_type_switch", () => ({ provider_id: 7, model_code: code, blockers: [], settings: [] }));
    const save = vi.fn();
    mockInvokeHandler("switch_assistant_type", save);
    render(<AssistantTypeSwitch assistantId={9} currentType={4} />);
    fireEvent.click(screen.getByRole("button", { name: "切换类型" }));
    await screen.findByText(`Fireworks API / ${code}`);
    const trigger = screen.getByRole("combobox", { name: "目标模型或提供商" });
    expect(trigger).toHaveClass("w-full", "whitespace-normal");
    fireEvent.click(screen.getByRole("button", { name: "确认切换" }));
    await waitFor(() => expect(save).toHaveBeenCalledWith({
        assistantId: 9, targetType: 0, providerId: 7, modelCode: code,
    }));
});

it("should restore the saved provider default and keep the assistant ID when switching", async () => {
    mockInvokeHandler("preview_assistant_type_switch", () => ({ provider_id: 8, model_code: "", blockers: [], settings: [] }));
    const save = vi.fn();
    mockInvokeHandler("switch_assistant_type", save);
    render(<AssistantTypeSwitch assistantId={9} currentType={0} />);
    fireEvent.click(screen.getByRole("button", { name: "切换类型" }));
    await screen.findByText("Codex 默认模型");
    const confirm = screen.getByRole("button", { name: "确认切换" });
    await waitFor(() => expect(confirm).toBeEnabled());
    fireEvent.click(confirm);
    await waitFor(() => expect(save).toHaveBeenCalledWith({
        assistantId: 9, targetType: 4, providerId: 8, modelCode: "",
    }));
});

it("should show the blocking task and recheck before allowing a switch", async () => {
    let blockers = ["请改派或停用定时任务「晨报」"];
    mockInvokeHandler("preview_assistant_type_switch", () => ({ provider_id: 8, model_code: "", blockers, settings: [] }));
    render(<AssistantTypeSwitch assistantId={9} currentType={0} />);
    fireEvent.click(screen.getByRole("button", { name: "切换类型" }));
    expect(await screen.findByText(blockers[0])).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "全部停止" })).toBeNull();
    expect(screen.getByRole("button", { name: "确认切换" })).toBeDisabled();
    blockers = [];
    fireEvent.click(screen.getByRole("button", { name: "重新检查" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "确认切换" })).toBeEnabled());
});

it("stops the selected assistant's work and rechecks without switching automatically", async () => {
    let blockers = ["旧任务 #1185", "旧任务 #1197"];
    mockInvokeHandler("preview_assistant_type_switch", () => ({
        provider_id: 8, model_code: "", blockers, settings: [], can_stop: blockers.length > 0,
    }));
    const stop = vi.fn(() => { blockers = []; return []; });
    const save = vi.fn();
    mockInvokeHandler("stop_assistant_type_switch_work", stop);
    mockInvokeHandler("switch_assistant_type", save);
    render(<AssistantTypeSwitch assistantId={9} currentType={0} />);
    fireEvent.click(screen.getByRole("button", { name: "切换类型" }));
    fireEvent.click(await screen.findByRole("button", { name: "全部停止" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "确认切换" })).toBeEnabled());
    expect(stop).toHaveBeenCalledWith({ assistantId: 9, targetType: 4 });
    expect(screen.queryByText("旧任务 #1185")).toBeNull();
    expect(save).not.toHaveBeenCalled();
});

it("keeps remaining blockers and shows per-item stop failures after the automatic check", async () => {
    let blockers = ["旧任务 #1185", "定时任务正在运行"];
    mockInvokeHandler("preview_assistant_type_switch", () => ({
        provider_id: 8, model_code: "", blockers, settings: [], can_stop: true,
    }));
    mockInvokeHandler("stop_assistant_type_switch_work", () => {
        blockers = ["定时任务正在运行"];
        return ["定时任务 #4：这次运行不在本机执行或已经结束，无法停止"];
    });
    render(<AssistantTypeSwitch assistantId={9} currentType={0} />);
    fireEvent.click(screen.getByRole("button", { name: "切换类型" }));
    fireEvent.click(await screen.findByRole("button", { name: "全部停止" }));
    await screen.findByText(/这次运行不在本机执行/);
    await screen.findByText("定时任务正在运行");
    expect(screen.queryByText("旧任务 #1185")).toBeNull();
    expect(screen.getByRole("button", { name: "确认切换" })).toBeDisabled();
});

it("disables repeated stop requests and waits for an active turn to finish", async () => {
    let windingDown = false;
    let checksAfterStop = 0;
    mockInvokeHandler("preview_assistant_type_switch", () => {
        const busy = !windingDown || ++checksAfterStop === 1;
        return { provider_id: 8, model_code: "", blockers: busy ? ["运行中的会话"] : [], settings: [], can_stop: busy };
    });
    let finish!: () => void;
    const pending = new Promise<void>(resolve => { finish = resolve; });
    const stop = vi.fn(async () => { await pending; windingDown = true; return []; });
    mockInvokeHandler("stop_assistant_type_switch_work", stop);
    render(<AssistantTypeSwitch assistantId={9} currentType={0} />);
    fireEvent.click(screen.getByRole("button", { name: "切换类型" }));
    const stopButton = await screen.findByRole("button", { name: "全部停止" });
    fireEvent.click(stopButton);
    expect(stopButton).toBeDisabled();
    fireEvent.click(stopButton);
    expect(stop).toHaveBeenCalledTimes(1);
    finish();
    await screen.findByText("已请求停止，仍有工作在收尾。");
    await waitFor(() => expect(screen.getByRole("button", { name: "确认切换" })).toBeEnabled(), { timeout: 3000 });
});
