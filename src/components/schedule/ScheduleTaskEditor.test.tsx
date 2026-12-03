import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import ScheduleTaskEditor from "./ScheduleTaskEditor";
import type { ScheduledTask } from "./scheduleTypes";

it("shows the saved executor when the system butler is absent from the assistant picker", () => {
    const task: ScheduledTask = {
        id: 1, name: "公告提醒", enabled: true, schedule: "every 30m", scheduleText: "每 30 分钟",
        upcoming: [], upcomingText: [], assistantId: 40, assistantName: "我的总管家", prompt: "检查公告",
        deliverPolicy: "if_needed", deliverTo: "owner_chat", deliverTargetText: "总管家主会话",
        butlerMode: true, runCount: 5, missedPolicy: "run_once", consecutiveFailures: 0,
        createdTime: "", updatedTime: "", needsAttention: false,
    };
    render(<ScheduleTaskEditor open task={task} assistants={[{ id: 7, name: "其他助手" }]}
        saving={false} onOpenChange={() => {}} onSubmit={() => {}} />);
    expect(screen.getByRole("combobox", { name: "执行助手" })).toHaveTextContent("我的总管家");
});
