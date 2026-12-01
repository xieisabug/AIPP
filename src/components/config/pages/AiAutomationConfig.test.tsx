import { act, fireEvent, render, screen } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { beforeEach, expect, it, vi } from "vitest";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { AiAutomationConfig } from "./AiAutomationConfig";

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
