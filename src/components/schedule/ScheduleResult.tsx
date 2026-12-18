import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { CalendarClock } from "lucide-react";
import { openScheduleTask } from "@/lib/scheduleTaskFocus";
import { useIsMobilePlatform } from "@/hooks/use-platform";
import { Button } from "@/components/ui/button";
import type { ScheduledTask } from "./scheduleTypes";

function cardFromResult(raw?: string): { id: number; createdTime?: string } | undefined {
    if (!raw) return;
    try {
        const data = JSON.parse(raw);
        const parts = Array.isArray(data) ? data : data.content ?? [data];
        for (const part of parts) {
            let payload = part?.json ?? part;
            if (typeof part?.text === "string") {
                try {
                    payload = JSON.parse(part.text);
                } catch {
                    continue;
                }
            }
            if (payload?.success && ["schedule.create", "schedule.update"].includes(payload.action_id)) {
                payload = payload.result;
            }
            const card = payload?.created ?? payload?.updated;
            const id = card?.task_id;
            if (Number.isSafeInteger(id) && id > 0) return { id, createdTime: card.created_time };
        }
    } catch {
        return;
    }
}
export function taskFromResult(raw?: string) {
    return cardFromResult(raw)?.id;
}

export function ScheduleResult({ result, callId }: { result?: string; callId?: number }) {
    const [task, setTask] = useState<ScheduledTask>();
    const [running, setRunning] = useState(false);
    const [started, setStarted] = useState(false);
    const [error, setError] = useState("");
    const mobile = useIsMobilePlatform();
    useEffect(() => {
        if (mobile) return;
        setTask(undefined);
        setStarted(false);
        setError("");
        let live = true;
        let card: ReturnType<typeof cardFromResult>;
        let request = 0;
        async function refresh() {
            if (!callId) return;
            const version = ++request;
            card ??= cardFromResult(await invoke<string>("scheduled_task_card_result", { callId }));
            if (!card || !live) return;
            const view = await invoke<ScheduledTask>("get_scheduled_task", { taskId: card.id });
            if (live && request === version) {
                if (card.createdTime && view.createdTime !== card.createdTime) {
                    setTask(undefined);
                    return;
                }
                setTask(view);
                if (view.lastRun && view.lastRun.status !== "running") setStarted(false);
            }
        }
        void refresh().catch(() => {
            if (live) setTask(undefined);
        });
        const unlisten = listen<{ taskId: number }>("scheduled_task_changed", (e) => {
            if (card?.id === e.payload.taskId) void refresh().catch(() => { if (live) setTask(undefined); });
        });
        return () => {
            live = false;
            void unlisten.then((fn) => fn());
        };
    }, [callId, result, mobile]);
    if (!task || mobile) return null;
    async function run(current: ScheduledTask) {
        setRunning(true);
        setError("");
        try {
            const latest = await invoke<ScheduledTask>("get_scheduled_task", { taskId: current.id });
            setTask(latest);
            if (!latest.operations?.approved || latest.operations.draft ||
                latest.operations.stamp !== current.operations?.stamp || latest.runCount !== current.runCount) {
                throw new Error("任务已变化，请重新核对");
            }
            await invoke("run_scheduled_task_now", {
                taskId: current.id, stamp: latest.operations.stamp, runCount: current.runCount,
            });
            setStarted(true);
        } catch (e) {
            setError(String(e));
        } finally {
            setRunning(false);
        }
    }
    return (
        <div className="my-2 flex flex-wrap items-center gap-3 rounded-lg border bg-background p-3 text-sm">
            <CalendarClock className="size-5 text-muted-foreground" />
            <div className="min-w-0 flex-1">
                <strong>{task.name}</strong>
                <p className="text-xs text-muted-foreground">
                    {task.scheduleText} · {task.enabled ? "已启用" : task.pausedReason || "已暂停"}
                </p>
                {task.enabled && task.nextRunAt && (
                    <p className="text-xs">下次运行 {new Date(task.nextRunAt).toLocaleString()}</p>
                )}
                {task.operations?.draft && (
                    <p className="text-xs">
                        {task.operations.draft.plan.ai ? "AI 任务" : "自动化任务"} ·{" "}
                        {task.operations.draft.plan.steps.length} 项步骤待确认{task.enabled ? "，原计划仍在生效" : ""}
                    </p>
                )}
            </div>
            {task.operations?.approved && !task.operations.draft && (
                <Button
                    size="sm"
                    variant="outline"
                    disabled={running || started || task.lastRun?.status === "running"}
                    onClick={() => void run(task)}
                >
                    {started ? "已启动" : running ? "启动中…" : "立即运行"}
                </Button>
            )}
            <Button
                size="sm"
                variant="outline"
                onClick={() =>
                    void openScheduleTask(task.id, task.operations?.draft ? task.operations.stamp : undefined).catch(
                        (e) => setError(String(e))
                    )
                }
            >
                {task.operations?.draft ? "核对授权" : "查看任务"}
            </Button>
            {error && <p role="alert">{error}</p>}
        </div>
    );
}
