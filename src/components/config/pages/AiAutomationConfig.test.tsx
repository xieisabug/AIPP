import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { beforeEach, expect, it, vi } from "vitest";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { AiAutomationConfig } from "./AiAutomationConfig";
import { requestConfigLeave } from "@/lib/configLeaveGuard";

const idle = { mcp_running: false, conversation_running: false, conversation_running_count: 0 };
const failures = ["文件服务：模型请求超时", "搜索服务：模型未返回 MCP 服务摘要"];
const completed = { phase: "completed", total: 3, completed: 3, succeeded: 1, failed: 2, failures };

beforeEach(() => {
    mockInvokeHandler("get_all_feature_config", () => [
        { feature_code: "experimental", key: "dynamic_mcp_loading_enabled", value: "true" },
        { feature_code: "experimental", key: "mcp_summarizer_model_id", value: "test%%1" },
    ]);
    mockInvokeHandler("get_models_for_select", () => []);
    mockInvokeHandler("get_filtered_models_for_select", () => []);
    mockInvokeHandler("get_experimental_summary_task_status", () => idle);
});

it("uses a legacy review model when no global choice exists and preserves it on unrelated edits", async () => {
    mockInvokeHandler("get_all_feature_config", () => [
        { feature_code: "conversation_summary", key: "auto_review_model", value: "audit" },
        { feature_code: "conversation_summary", key: "auto_review_provider_id", value: "7" },
        { feature_code: "conversation_summary", key: "title_summary_enabled", value: "false" },
        { feature_code: "experimental", key: "butler_group_dispatch_model_id", value: "old-group%%8" },
    ]);
    mockInvokeHandler("get_models_for_select", () => [
        { id: 7, llm_provider_id: 7, code: "audit", name: "Test / Audit", is_decision: true },
    ]);
    const save = vi.fn();
    mockInvokeHandler("save_feature_config", save);
    render(<AiAutomationConfig />);
    expect(await screen.findByText("Test / Audit [决策]")).toBeVisible();
    fireEvent.click(screen.getByRole("switch", { name: "工具错误后继续对话" }));
    fireEvent.click(screen.getByRole("button", { name: "保存配置" }));
    await waitFor(() => expect(save).toHaveBeenCalledTimes(3));
    for (const [args] of save.mock.calls) {
        expect(args.config).not.toHaveProperty("default_decision_model");
        expect(args.config).not.toHaveProperty("auto_review_model");
        expect(args.config).not.toHaveProperty("butler_group_dispatch_model_id");
    }
});

it("should save unrelated settings when the shared helper was cleared in Butler", async () => {
    mockInvokeHandler("get_all_feature_config", () => [
        { feature_code: "conversation_summary", key: "default_light_model", value: "" },
        { feature_code: "conversation_summary", key: "title_summary_enabled", value: "true" },
        { feature_code: "experimental", key: "conversation_summary_enabled", value: "true" },
        { feature_code: "experimental", key: "butler_helper_model_id", value: "old%%1" },
    ]);
    const save = vi.fn();
    mockInvokeHandler("save_feature_config", save);
    render(<AiAutomationConfig />);
    expect(await screen.findByRole("combobox", { name: "小型辅助模型" })).toHaveTextContent("未设置");
    fireEvent.click(screen.getByRole("switch", { name: "工具错误后继续对话" }));
    fireEvent.click(screen.getByRole("button", { name: "保存配置" }));
    await waitFor(() => expect(save).toHaveBeenCalledTimes(3));
    for (const [args] of save.mock.calls) {
        expect(args.config).not.toHaveProperty("default_light_model");
        expect(args.config).not.toHaveProperty("butler_helper_model_id");
    }
});

it("shows each service error during a manual run and keeps the reasons after completion", async () => {
    const start = vi.fn(() => ({ started: true, message: "已启动" }));
    mockInvokeHandler("trigger_mcp_summary_generation", start);
    render(<AiAutomationConfig />);
    fireEvent.click(await screen.findByRole("button", { name: "立即生成 MCP 摘要" }));
    expect(start).toHaveBeenCalledOnce();
    await act(() => emit("mcp-summary-progress", {
        ...completed, phase: "progress", server_name: "文件服务", completed: 1,
        succeeded: 0, failed: 1, failures: failures.slice(0, 1),
    }));
    expect(screen.getByText(failures[0])).toBeVisible();
    await act(() => emit("mcp-summary-progress", completed));
    expect(screen.getByText("上次完成：成功 1，失败 2")).toBeVisible();
    for (const reason of failures) expect(screen.getByText(reason)).toBeVisible();
    await act(() => emit("mcp-summary-progress", { ...completed, phase: "started", completed: 0, failed: 0, succeeded: 0, failures: [] }));
    expect(screen.queryByRole("list", { name: "MCP 摘要失败原因" })).toBeNull();
});

it("shows the saved failure details when reopening settings", async () => {
    mockInvokeHandler("get_experimental_summary_task_status", () => ({ ...idle, mcp_progress: completed }));
    render(<AiAutomationConfig />);
    for (const reason of failures) expect(await screen.findByText(reason)).toBeVisible();
});

it("preserves edits across a config refresh and prompts only while values differ", async () => {
    let enabled = "true";
    const read = vi.fn(() => [
        { feature_code: "conversation_summary", key: "title_summary_enabled", value: "false" },
        { feature_code: "tool_error_continue", key: "enabled", value: enabled },
    ]);
    mockInvokeHandler("get_all_feature_config", read);
    mockInvokeHandler("save_feature_config", args => {
        if (args?.featureCode === "tool_error_continue") enabled = (args.config as { enabled: string }).enabled;
    });
    render(<AiAutomationConfig />);
    const save = await screen.findByRole("button", { name: "保存配置" });
    const toggle = screen.getByRole("switch", { name: "工具错误后继续对话" });
    const leave = vi.fn();
    expect(save).toBeDisabled();
    fireEvent.click(toggle);
    expect(save).toBeEnabled();
    fireEvent.click(toggle);
    expect(save).toBeDisabled();
    act(() => requestConfigLeave(leave));
    expect(leave).toHaveBeenCalledOnce();

    fireEvent.click(toggle);
    read.mockClear();
    await act(() => emit("feature_config_changed"));
    await waitFor(() => expect(read).toHaveBeenCalled());
    expect(toggle).not.toBeChecked();
    expect(save).toBeEnabled();
    act(() => requestConfigLeave(leave));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "留在此页" }));
    expect(leave).toHaveBeenCalledOnce();
    expect(save).toBeEnabled();
    fireEvent.click(save);
    await waitFor(() => expect(enabled).toBe("false"));
    expect(await screen.findByRole("button", { name: "保存配置" })).toBeDisabled();
    expect(toggle).not.toBeChecked();
    act(() => requestConfigLeave(leave));
    expect(leave).toHaveBeenCalledTimes(2);
});

it.each(["explicit", "inherited"])("generates with the unsaved %s model and provider", async (selection) => {
    mockInvokeHandler("get_all_feature_config", () => [
        { feature_code: "experimental", key: "mcp_summarizer_model_id", value: "flash%%1" },
        { feature_code: "conversation_summary", key: "default_light_model", value: "flash%%1" },
    ]);
    mockInvokeHandler("get_models_for_select", () => [
        { id: 10, llm_provider_id: 1, code: "flash", name: "OpenCode Go / Flash" },
        { id: 20, llm_provider_id: 2, code: "flash", name: "DeepSeek API / Flash" },
    ]);
    const start = vi.fn(() => ({ started: true, message: "已启动" }));
    const save = vi.fn();
    mockInvokeHandler("trigger_mcp_summary_generation", start);
    mockInvokeHandler("save_feature_config", save);
    render(<AiAutomationConfig />);

    async function choose(label: string, option: string) {
        fireEvent.keyDown(await screen.findByRole("combobox", { name: label }), { key: "Enter" });
        fireEvent.keyDown(await screen.findByRole("option", { name: option }), { key: "Enter" });
    }
    if (selection === "inherited") {
        await choose("小型辅助模型", "DeepSeek API / Flash");
        await choose("MCP 摘要模型", "沿用小型辅助模型（DeepSeek API / Flash）");
    } else {
        await choose("MCP 摘要模型", "DeepSeek API / Flash");
    }
    fireEvent.click(screen.getByRole("button", { name: "立即生成 MCP 摘要" }));
    expect(start).toHaveBeenCalledWith({ model: "flash%%2" });
    expect(save).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "保存配置" })).toBeEnabled();
});

it("keeps edits after a failed save on leave and allows an explicit discard", async () => {
    mockInvokeHandler("get_all_feature_config", () => [
        { feature_code: "conversation_summary", key: "title_summary_enabled", value: "false" },
    ]);
    const save = vi.fn(() => { throw new Error("写入失败"); });
    mockInvokeHandler("save_feature_config", save);
    render(<AiAutomationConfig />);
    const toggle = await screen.findByRole("switch", { name: "工具错误后继续对话" });
    fireEvent.click(toggle);
    const leave = vi.fn();
    act(() => requestConfigLeave(leave));
    const dialog = within(screen.getByRole("alertdialog"));
    await act(async () => fireEvent.click(dialog.getByRole("button", { name: "保存并离开" })));
    expect(save).toHaveBeenCalledOnce();
    expect(leave).not.toHaveBeenCalled();
    expect(toggle).not.toBeChecked();
    fireEvent.click(dialog.getByRole("button", { name: "放弃更改" }));
    expect(leave).toHaveBeenCalledOnce();
    expect(toggle).toBeChecked();
    expect(screen.getByRole("button", { name: "保存配置" })).toBeDisabled();
});

it("shows an interrupted task's saved message even when it includes the last server name", async () => {
    const message = "上次任务中断，已处理 1/3";
    mockInvokeHandler("get_experimental_summary_task_status", () => ({
        ...idle, mcp_progress: { phase: "interrupted", server_name: "文件服务", message, completed: 1, total: 3, succeeded: 1, failed: 0 },
    }));
    render(<AiAutomationConfig />);
    expect(await screen.findByText(message)).toBeVisible();
});

it("keeps MCP summary controls visible when global dynamic switch is off", async () => {
    mockInvokeHandler("get_all_feature_config", () => [
        { feature_code: "experimental", key: "dynamic_mcp_loading_enabled", value: "false" },
        { feature_code: "conversation_summary", key: "default_light_model", value: "flash%%1" },
    ]);
    render(<AiAutomationConfig />);
    const button = await screen.findByRole("button", { name: "立即生成 MCP 摘要" });
    expect(button).toBeVisible();
    expect(button).not.toBeDisabled();
});

it("renders structured failure_details with batch, token usage, stop_reason, and missing tools", async () => {
    const detailed = {
        phase: "completed",
        total: 1,
        completed: 1,
        succeeded: 0,
        failed: 1,
        failures: ["Runway：输出被截断"],
        failure_details: [
            {
                server_id: 18,
                server_name: "Runway",
                model_code: "qwen3-flash",
                provider_id: 2,
                batch_index: 1,
                batch_total: 5,
                batch_tool_count: 12,
                server_total_tools: 60,
                succeeded_tools: 8,
                failure_kind: "output_truncated",
                estimated_input_tokens: 7200,
                prompt_tokens: 7450,
                completion_tokens: 4096,
                reasoning_tokens: 2100,
                total_tokens: 11546,
                stop_reason: "length",
                missing_tools: ["generate_video", "edit_video"],
                raw_error: "本批期望 12 个工具，补齐后仍缺失 4 个",
            },
        ],
    };
    mockInvokeHandler("get_experimental_summary_task_status", () => ({ ...idle, mcp_progress: detailed }));
    render(<AiAutomationConfig />);
    expect(await screen.findByText(/Runway · output_truncated（批次 1\/5，本批 12 工具，已保存 8\/60）/)).toBeVisible();
    expect(screen.getByText(/实际输入 7450 \/ 输出 4096（思考 2100） · stop_reason=length/)).toBeVisible();
    expect(screen.getByText(/缺失工具：generate_video, edit_video/)).toBeVisible();
    expect(screen.getByRole("button", { name: "复制诊断" })).toBeVisible();
});
