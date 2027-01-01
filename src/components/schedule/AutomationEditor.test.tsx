import { useState } from "react";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { clearAllMockHandlers, invoke, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { AutomationEditor } from "./AutomationEditor";
import ScheduleTaskEditor from "./ScheduleTaskEditor";
import { PlanReview } from "./PlanReview";
import { CommandRules } from "./CommandRules";
import { ScheduleResult, taskFromResult } from "./ScheduleResult";
import { parseCommand, type Revision, type Step } from "./automation";
import type { ScheduledTask } from "./scheduleTypes";

const spec = { program: "python", cwd: "D:\\数据", args: ["-I", "D:\\数据\\有 空格.py"] };
const command: Step = {
    kind: "command",
    id: "a",
    seconds: 150,
    name: "同步",
    command: spec,
    contains: ["OK", "latest"],
};
const draft: Revision = {
    plan: { ai: false, steps: [command] },
    proof: [],
    task: {
        name: "更新",
        task_prompt: "自动化任务",
        schedule_expr: "every 1h",
        butler_mode: true,
        assistant_id: 1,
        deliver_to: "owner_chat",
        deliver_policy: "if_needed",
        missed_policy: "skip",
    },
};
const task: ScheduledTask = {
    id: 2,
    name: "更新",
    operations: { stamp: "new", draft, original: false },
    enabled: false,
    schedule: "every 1h",
    scheduleText: "每小时",
    upcoming: [],
    upcomingText: [],
    assistantId: 1,
    assistantName: "助手",
    prompt: "自动化任务",
    deliverPolicy: "if_needed",
    deliverTo: "owner_chat",
    deliverTargetText: "私聊",
    butlerMode: true,
    runCount: 0,
    missedPolicy: "skip",
    consecutiveFailures: 0,
    createdTime: "",
    updatedTime: "",
    needsAttention: true,
};

beforeEach(() => {
    vi.clearAllMocks();
    mockInvokeHandler("review_schedule_plan", () => ({
        revision: draft,
        token: "checked",
        preview: { scheduleText: "每小时", upcomingText: ["12:55"] },
        owner: "助手",
        target: "私聊",
    }));
});
afterEach(clearAllMockHandlers);

it("keeps quoted paths as a single argument and never splits shell pipelines into grants", () => {
    expect(parseCommand("python -I 'D:\\数据\\有 空格.py'")).toEqual({ ...spec, cwd: "" });
    expect(parseCommand("echo test | python")).toBeUndefined();
    expect(parseCommand("python 'broken")).toBeUndefined();
});

it("identifies a saved task only from structured tool results", () => {
    expect(taskFromResult(JSON.stringify([{ text: JSON.stringify({ created: { task_id: 42 } }) }]))).toBe(42);
    expect(taskFromResult(JSON.stringify({ updated: { task_id: 7 } }))).toBe(7);
    expect(taskFromResult("已创建 task_id=42")).toBeUndefined();
});

it("invalidates references after reordering and uses the tool definition for fixed parameters", async () => {
    mockInvokeHandler("tool_grant_catalog", () => ({
        servers: [
            {
                id: 8,
                name: "报表",
                tools: [
                    {
                        name: "send",
                        fields: ["room", "text"],
                        schema: {
                            properties: { room: { type: "string" }, text: { type: "string" } },
                            required: ["room"],
                        },
                    },
                ],
            },
        ],
    }));
    function Editor() {
        const [steps, setSteps] = useState<Step[]>([
            command,
            {
                kind: "mcp",
                name: "通知",
                seconds: 120,
                id: "b",
                serverId: 8,
                tool: "send",
                input: { step: "a", pointer: "/stdout", field: "text" },
            },
        ]);
        return <AutomationEditor steps={steps} ai={false} onChange={setSteps} />;
    }
    render(<Editor />);
    const room = await screen.findByLabelText("room（必填）");
    fireEvent.change(room, { target: { value: "工作群" } });
    expect(room).toHaveValue("工作群");
    expect(screen.queryByRole("alert")).toBeNull();
    fireEvent.click(screen.getAllByTitle("上移")[1]);
    expect(screen.getByRole("alert")).toHaveTextContent("引用已失效");
    fireEvent.click(screen.getAllByTitle("下移")[0]);
    expect(screen.queryByRole("alert")).toBeNull();
    fireEvent.click(screen.getAllByTitle("删除步骤")[0]);
    expect(screen.getByRole("alert")).toHaveTextContent("引用已失效");
});

it("opens the saved draft without granting, and rejects a stale confirmation", async () => {
    mockInvokeHandler("confirm_schedule_plan", () => {
        throw new Error("方案已变化");
    });
    render(<PlanReview autoReview task={task} onEdit={() => {}} />);
    const enable = await screen.findByText("授权并启用");
    expect(invoke).not.toHaveBeenCalledWith("confirm_schedule_plan", expect.anything());
    fireEvent.click(enable);
    expect(invoke).toHaveBeenCalledWith("confirm_schedule_plan", {
        taskId: 2,
        stamp: "new",
        token: "checked",
        expires: null,
        enable: true,
    });
    expect(await screen.findByRole("alert")).toHaveTextContent("方案已变化");
    expect(screen.queryByText("授权并启用")).toBeNull();
    fireEvent.click(screen.getByText("重新检查"));
    expect(await screen.findByText("授权并启用")).toBeEnabled();
    await userEvent.setup().click(screen.getByRole("button", { name: "更多操作" }));
    expect(await screen.findByText("授权并保持暂停")).toBeVisible();
});

it("checks the same draft again after closing and reopening from chat", async () => {
    const view = render(<PlanReview autoReview task={task} onEdit={() => {}} />);
    fireEvent.click(await screen.findByText("取消"));
    view.rerender(<PlanReview autoReview={false} task={task} onEdit={() => {}} />);
    const expired = { ...task, operations: { ...task.operations!, expires: new Date(2001, 0, 1, 12).getTime() / 1000 } };
    view.rerender(<PlanReview autoReview task={expired} onEdit={() => {}} />);
    expect(await screen.findByText("授权并启用")).toBeEnabled();
    expect(vi.mocked(invoke).mock.calls.filter(([name]) => name === "review_schedule_plan")).toHaveLength(2);
    fireEvent.click(screen.getByRole("button", { name: /计划详情与授权有效期/ }));
    expect(screen.getByRole("button", { name: "到期日期" })).toHaveTextContent("2001年1月1日");
    expect(screen.getByRole("button", { name: "到期时刻" })).toHaveTextContent("12:00");
    fireEvent.click(screen.getByText("授权并启用"));
    expect(await screen.findByRole("alert")).toHaveTextContent("请选择将来的到期时间");
    expect(invoke).not.toHaveBeenCalledWith("confirm_schedule_plan", expect.anything());
    fireEvent.click(screen.getByRole("button", { name: "清除" }));
    expect(screen.getByRole("button", { name: "长期有效" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.queryByRole("button", { name: "到期日期" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "指定时间" }));
    expect(screen.getByRole("button", { name: "到期日期" })).not.toHaveTextContent("2001年1月1日");
    fireEvent.click(screen.getByRole("button", { name: "长期有效" }));
    fireEvent.click(screen.getByText("授权并启用"));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("confirm_schedule_plan", expect.objectContaining({ expires: null })));
});

it("preserves the proposed destination and exact cutoff when editing an existing draft", async () => {
    const endsAt = "2099-12-31T03:00:00+00:00";
    const changed = {...draft,task:{...draft.task, ends_at:endsAt, deliver_to:"conversation" as const,deliver_conversation_id:34}};
    mockInvokeHandler("preview_schedule", () => ({scheduleText:"每小时",upcomingText:["12:55"]}));
    const submit = vi.fn();
    render(<ScheduleTaskEditor open task={{...task,operations:{stamp:"x",draft:changed,original:true}}}
        assistants={[{id:1,name:"助手"}]} saving={false} onOpenChange={() => {}} onSubmit={submit} />);
    const save = screen.getByText("保存待核对方案");
    await waitFor(() => expect(save).toBeEnabled());
    fireEvent.click(save);
    expect(submit).toHaveBeenCalledWith(expect.objectContaining({
        endsAt,deliverTo:"conversation",deliverConversationId:34,enabled:false,
    }));
});

it("never offers authorization if preflight fails", async () => {
    mockInvokeHandler("review_schedule_plan", () => {
        throw new Error("步骤 1 找不到程序");
    });
    render(<PlanReview task={task} onEdit={() => {}} />);
    fireEvent.click(screen.getByText("核对授权"));
    expect(await screen.findByRole("alert")).toHaveTextContent("找不到程序");
    expect(screen.queryByText("授权并启用")).toBeNull();
});

it("never starts a changed automation from an older Butler card", async () => {
    const current = { ...task, operations: { stamp: "approved", approved: draft, original: false } };
    mockInvokeHandler("get_scheduled_task", () => current);
    mockInvokeHandler("scheduled_task_card_result", () => JSON.stringify([{ json: { created: { task_id: task.id } } }]));
    render(<ScheduleResult callId={12} />);
    const run = await screen.findByText("立即运行");
    mockInvokeHandler("get_scheduled_task", () => task);
    fireEvent.click(run);
    expect(await screen.findByText("核对授权")).toBeVisible();
    expect(invoke).not.toHaveBeenCalledWith("run_scheduled_task_now", expect.anything());
});

it("only launches the approved revision and run count shown by a verified card", async () => {
    mockInvokeHandler("scheduled_task_card_result", () => JSON.stringify({
        action_id: "schedule.create", success: true, result: {created:{task_id:task.id}}
    }));
    mockInvokeHandler("get_scheduled_task", () => ({
        ...task, runCount: 6, operations: {stamp:"v2",approved:draft,original:false},
    }));
    mockInvokeHandler("run_scheduled_task_now", () => "run");
    render(<ScheduleResult callId={12} />);
    fireEvent.click(await screen.findByText("立即运行"));
    expect(await screen.findByText("已启动")).toBeDisabled();
    expect(invoke).toHaveBeenCalledWith("run_scheduled_task_now", {taskId:task.id,stamp:"v2",runCount:6});
});

it("does not trust a same-name external tool result", async () => {
    mockInvokeHandler("scheduled_task_card_result", () => null);
    render(<ScheduleResult callId={17} result={JSON.stringify({created:{task_id:task.id}})} />);
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("scheduled_task_card_result", {callId:17}));
    expect(invoke).not.toHaveBeenCalledWith("get_scheduled_task", expect.anything());
});

it("requires a second action to save a command for one task", async () => {
    mockInvokeHandler("operation_commands", () => ({ rules: [], history: [] }));
    mockInvokeHandler("save_operation_command", () => ({ token: "token", proof: { program: { path: "python" } } }));
    const scope = { assistantId: 1, taskId: 3 };
    render(<CommandRules scope={scope} initial={spec} />);
    fireEvent.click(screen.getByText("核对命令"));
    fireEvent.click(await screen.findByText("确认授权"));
    await waitFor(() =>
        expect(invoke).toHaveBeenCalledWith("save_operation_command", {
            rule: { scope, name: "python", spec, expires: null },
            token: "token",
        })
    );
    expect(await screen.findByText("新增命令授权")).toBeVisible();
});
