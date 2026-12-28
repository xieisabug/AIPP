import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useTheme } from "@/hooks/useTheme";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
    Dialog,
    CompactDialogContent,
    CompactDialogHeader,
    CompactDialogBody,
    CompactDialogFooter,
} from "@/components/ui/dialog";
import { ConfigPageLayout, SidebarList, ListItemButton, EmptyState } from "@/components/common";
import ConfirmDialog from "@/components/ConfirmDialog";
import { AssistantListItem } from "@/data/Assistant";
import { useAssistantListListener } from "@/hooks/useAssistantListListener";
import { SCHEDULE_FOCUS_TASK_EVENT, consumePendingScheduleRequest, type ScheduleFocusTaskPayload } from "@/lib/scheduleTaskFocus";
import ScheduleTaskDetail, { RunStatusDot } from "@/components/schedule/ScheduleTaskDetail";
import ScheduleTaskEditor from "@/components/schedule/ScheduleTaskEditor";
import { parseToolLogPayload, taskGroup, taskGroupLabels, type TaskGroup } from "@/components/schedule/scheduleFormat";
import type {
    ScheduledRun,
    ScheduledTask,
    ScheduledTaskInput,
    ScheduledTaskLog,
    ScheduledTaskRunEvent,
} from "@/components/schedule/scheduleTypes";
import { Calendar, Clock, HelpCircle, Plus, RefreshCw } from "lucide-react";
import { WindowTopBar } from "@/components/window/WindowTitleBar";

const GROUP_ORDER: TaskGroup[] = ["attention", "active", "paused", "finished"];
const LOG_LIMIT = 500;

const errorText = (error: unknown) => (error instanceof Error ? error.message : String(error));

const formatToolLogValue = (value: unknown): string => {
    if (typeof value === "string") return value;
    try {
        return JSON.stringify(value, null, 2);
    } catch {
        return String(value ?? "");
    }
};

function TaskListRow({ task, selected, onSelect }: { task: ScheduledTask; selected: boolean; onSelect: () => void }) {
    // 列表一项一行：状态点 + 名称；暂停时同一行标出。周期、下次运行等在右侧详情里。
    return (
        <ListItemButton isSelected={selected} onClick={onSelect}>
            {task.lastRun && <RunStatusDot status={task.lastRun.status} />}
            <span className="min-w-0 flex-1 truncate">{task.name}</span>
            {!task.enabled && <span className="shrink-0 text-xs text-muted-foreground">{task.operations?.draft?"待授权":"已暂停"}</span>}
        </ListItemButton>
    );
}

export default function ScheduleWindow() {
    useTheme("schedule");
    const [loadError, setLoadError] = useState<string | null>(null);
    const [saveError, setSaveError] = useState<string | null>(null);
    const loadSequence = useRef(0);

    const [tasks, setTasks] = useState<ScheduledTask[]>([]);
    const [assistants, setAssistants] = useState<AssistantListItem[]>([]);
    const [isLoading, setIsLoading] = useState(true);
    const [search, setSearch] = useState("");
    const [activeTaskId, setActiveTaskId] = useState<number | null>(null);
    // 其他窗口（如管家窗口）请求定位的任务；任务列表加载到它之后再选中
    const [pendingFocus, setPendingFocus] = useState(consumePendingScheduleRequest);
    const [editor, setEditor] = useState<{ open: boolean; task: ScheduledTask | null }>({ open: false, task: null });
    const [isSaving, setIsSaving] = useState(false);
    const [isStarting, setIsStarting] = useState(false);
    const [isStopping, setIsStopping] = useState(false);
    const [isHelpOpen, setIsHelpOpen] = useState(false);
    const [runs, setRuns] = useState<ScheduledRun[]>([]);
    const [reviewStamp, setReviewStamp] = useState<string>();
    const [selectedRunId, setSelectedRunId] = useState<string | null>(null);
    const [logs, setLogs] = useState<ScheduledTaskLog[]>([]);
    const [isRunsLoading, setIsRunsLoading] = useState(false);
    const [isLogsLoading, setIsLogsLoading] = useState(false);
    const [selectedToolLog, setSelectedToolLog] = useState<ScheduledTaskLog | null>(null);
    const [deleteTarget, setDeleteTarget] = useState<ScheduledTask | null>(null);
    const activeTaskIdRef = useRef<number | null>(null);
    activeTaskIdRef.current = activeTaskId;
    const selectedRunIdRef = useRef<string | null>(null);
    selectedRunIdRef.current = selectedRunId;

    const selectedTask = useMemo(() => tasks.find((task) => task.id === activeTaskId) ?? null, [tasks, activeTaskId]);
    const assistantOptions = useMemo(
        () => assistants.filter((assistant) => [0, 4].includes(assistant.assistant_type ?? 0)).map((a) => ({ id: a.id, name: a.name })),
        [assistants],
    );

    const loadTasks = useCallback(async () => {
        const sequence = ++loadSequence.current;
        if (activeTaskIdRef.current === null) setIsLoading(true);
        try {
            // 管家与各助手创建的任务都在这里统一查看与管理
            const result = await invoke<ScheduledTask[]>("list_scheduled_tasks");
            if (sequence !== loadSequence.current) return;
            setLoadError(null);
            setTasks(result);
            setActiveTaskId((current) => {
                if (current !== null && result.some((task) => task.id === current)) return current;
                const first = GROUP_ORDER.flatMap((group) => result.filter((task) => taskGroup(task) === group))[0];
                return first?.id ?? null;
            });
        } catch (error) {
            if (sequence === loadSequence.current) setLoadError(errorText(error));
        } finally {
            if (sequence === loadSequence.current) setIsLoading(false);
        }
    }, []);

    useAssistantListListener({ initial: true, onAssistantListChanged: setAssistants });

    useEffect(() => {
        void loadTasks();
    }, [loadTasks]);

    useEffect(() => {
        const unlisten = listen<ScheduleFocusTaskPayload>(SCHEDULE_FOCUS_TASK_EVENT, (event) => {
            // 事件已带上任务 id，清掉同一请求留在 localStorage 里的副本
            consumePendingScheduleRequest();
            setPendingFocus(event.payload);
            void loadTasks();
        });
        return () => {
            void unlisten.then((fn) => fn());
        };
    }, [loadTasks]);

    useEffect(() => {
        if (!pendingFocus || isLoading) return;
        if (tasks.some((task) => task.id === pendingFocus.taskId)) {
            setActiveTaskId(pendingFocus.taskId);
            setReviewStamp(pendingFocus.reviewStamp);
            setPendingFocus(null);
        }
    }, [pendingFocus, tasks, isLoading]);

    const loadRuns = useCallback(async (taskId: number | null, silent = false) => {
        if (!taskId) {
            setRuns([]);
            setSelectedRunId(null);
            return;
        }
        if (!silent) setIsRunsLoading(true);
        try {
            const result = await invoke<ScheduledRun[]>("list_scheduled_task_runs", { taskId, limit: 50 });
            if (activeTaskIdRef.current !== taskId) return;
            setRuns(result);
            setSelectedRunId((prev) => (prev && result.some((run) => run.runId === prev) ? prev : result[0]?.runId ?? null));
        } catch (error) {
            console.error("加载运行记录失败:", error);
            setRuns([]);
        } finally {
            if (!silent) setIsRunsLoading(false);
        }
    }, []);

    const loadLogs = useCallback(async (taskId: number | null, runId: string | null) => {
        if (!taskId || !runId) {
            setLogs([]);
            return;
        }
        setIsLogsLoading(true);
        try {
            setLogs(await invoke<ScheduledTaskLog[]>("list_scheduled_task_logs", { taskId, runId, limit: LOG_LIMIT }));
        } catch (error) {
            console.error("加载运行过程失败:", error);
            setLogs([]);
        } finally {
            setIsLogsLoading(false);
        }
    }, []);

    useEffect(() => {
        void loadRuns(selectedTask?.id ?? null);
    }, [loadRuns, selectedTask?.id]);

    useEffect(() => {
        void loadLogs(selectedTask?.id ?? null, selectedRunId);
    }, [loadLogs, selectedTask?.id, selectedRunId]);

    // 任务与运行的变化：列表整体刷新（状态、下次时间、上次结果都可能变），当前任务的运行记录静默刷新
    useEffect(() => {
        const onRunEvent = (event: { payload: ScheduledTaskRunEvent }) => {
            void loadTasks();
            if (event.payload.taskId === activeTaskIdRef.current) void loadRuns(event.payload.taskId, true);
        };
        const subscriptions = [
            listen("scheduled_task_changed", () => void loadTasks()),
            listen<ScheduledTaskRunEvent>("scheduled_task_run_created", (event) => {
                onRunEvent(event);
                if (event.payload.taskId === activeTaskIdRef.current) setSelectedRunId(event.payload.runId);
            }),
            listen<ScheduledTaskRunEvent>("scheduled_task_run_updated", onRunEvent),
            listen<ScheduledTaskLog>("scheduled_task_log_added", (event) => {
                const log = event.payload;
                if (log.taskId !== activeTaskIdRef.current || log.runId !== selectedRunIdRef.current) return;
                setLogs((prev) => (prev.some((item) => item.id === log.id) ? prev : [...prev, log].slice(-LOG_LIMIT)));
            }),
        ];
        return () => {
            subscriptions.forEach((subscription) => void subscription.then((unlisten) => unlisten()));
        };
    }, [loadRuns, loadTasks]);

    const handleSave = useCallback(
        async (input: ScheduledTaskInput) => {
            setSaveError(null);
            setIsSaving(true);
            try {
                const saved = editor.task
                    ? await invoke<ScheduledTask>("update_scheduled_task", { taskId: editor.task.id, patch: input, stamp: editor.task.operations?.stamp })
                    : await invoke<ScheduledTask>("create_scheduled_task", { input });
                setActiveTaskId(saved.id);
                setEditor({ open: false, task: null });
                if (saved.operations?.draft) setReviewStamp(saved.operations.stamp);
                else toast.success(editor.task ? "已保存" : "已创建", { description: `${saved.scheduleText}；${saved.upcomingText[0] ? `下次 ${saved.upcomingText[0]}` : "未安排运行"}` });
                await loadTasks();
            } catch (error) {
                setSaveError(errorText(error));
            } finally {
                setIsSaving(false);
            }
        },
        [editor.task, loadTasks],
    );

    const handleToggleEnabled = useCallback(
        async (task: ScheduledTask, enabled: boolean) => {
            try {
                const updated = await invoke<ScheduledTask>("set_scheduled_task_enabled", { taskId: task.id, enabled, stamp: task.operations?.stamp });
                setTasks((prev) => prev.map((item) => (item.id === task.id ? updated : item)));
            } catch (error) {
                toast.error(enabled ? "启用失败" : "暂停失败", { description: errorText(error) });
            }
        },
        [],
    );

    const handleRunNow = useCallback(
        async (task: ScheduledTask) => {
            setIsStarting(true);
            try {
                const runId = await invoke<string>("run_scheduled_task_now", { taskId: task.id, stamp: task.operations?.stamp, runCount: task.runCount });
                setSelectedRunId(runId);
                toast.success("已开始运行", { description: `结果会按设置发到${task.deliverTargetText}` });
                await loadRuns(task.id, true);
            } catch (error) {
                toast.error("无法运行", { description: errorText(error) });
            } finally {
                setIsStarting(false);
            }
        },
        [loadRuns],
    );

    const handleStop = useCallback(
        async (run: ScheduledRun) => {
            if (!selectedTask) return;
            setIsStopping(true);
            try {
                await invoke<boolean>("stop_scheduled_task_run", { taskId: selectedTask.id, runId: run.runId });
                toast.success("已请求停止", { description: "已经产生的外部操作不会撤销" });
            } catch (error) {
                toast.error("停止失败", { description: errorText(error) });
            } finally {
                setIsStopping(false);
            }
        },
        [selectedTask],
    );

    const filteredTasks = useMemo(() => {
        const keyword = search.trim().toLowerCase();
        if (!keyword) return tasks;
        return tasks.filter((task) =>
            [task.name, task.assistantName, task.prompt, task.scheduleText].some((text) => text.toLowerCase().includes(keyword)),
        );
    }, [search, tasks]);

    const grouped = useMemo(
        () => GROUP_ORDER.map((group) => ({ group, items: filteredTasks.filter((task) => taskGroup(task) === group) })).filter((entry) => entry.items.length > 0),
        [filteredTasks],
    );

    const openEditor = (task: ScheduledTask | null) => {
        setSaveError(null);
        setEditor({ open: true, task });
    };
    const openCreate = () => openEditor(null);

    const addButton = (
        <div className="flex items-center gap-2">
            <Button variant="ghost" size="icon" onClick={() => setIsHelpOpen(true)} title="使用说明">
                <HelpCircle className="h-4 w-4" />
            </Button>
            <Button variant="outline" size="icon" onClick={() => void loadTasks()} title="刷新">
                <RefreshCw className="h-4 w-4" />
            </Button>
            <Button size="icon" onClick={openCreate} title="新建任务">
                <Plus className="h-4 w-4" />
            </Button>
        </div>
    );

    const sidebar = (
        <SidebarList
            title="定时任务"
            description="让助手按时提醒、检查和汇报"
            icon={<Clock className="h-5 w-5" />}
            addButton={addButton}
            searchValue={search}
            onSearchChange={setSearch}
            searchPlaceholder="搜索名称、助手或指令"
        >
            {isLoading ? (
                <div className="flex items-center justify-center py-6 text-sm text-muted-foreground">
                    <RefreshCw className="mr-2 h-3.5 w-3.5 animate-spin" />
                    加载中...
                </div>
            ) : filteredTasks.length === 0 ? (
                <div className="py-6 text-center text-sm text-muted-foreground">{tasks.length ? "没有匹配的任务" : "暂无定时任务"}</div>
            ) : (
                <div className="space-y-4" data-aipp-slot="schedule-task-groups">
                    {grouped.map(({ group, items }) => (
                        <div key={group} className="space-y-0.5">
                            <div className={`px-3 pb-1 text-[11px] font-medium ${group === "attention" ? "text-status-error" : "text-muted-foreground"}`}>
                                {taskGroupLabels[group]} · {items.length}
                            </div>
                            {items.map((task) => (
                                <TaskListRow key={task.id} task={task} selected={task.id === activeTaskId} onSelect={() => setActiveTaskId(task.id)} />
                            ))}
                        </div>
                    ))}
                </div>
            )}
        </SidebarList>
    );

    const content = selectedTask ? (
        <ScheduleTaskDetail
            autoReview={selectedTask.operations?.stamp === reviewStamp && !!reviewStamp}
            onReviewed={() => setReviewStamp(undefined)}
            task={selectedTask}
            runs={runs}
            selectedRunId={selectedRunId}
            isRunsLoading={isRunsLoading}
            logs={logs}
            isLogsLoading={isLogsLoading}
            isStarting={isStarting}
            isStopping={isStopping}
            onSelectRun={setSelectedRunId}
            onRefreshRuns={() => void loadRuns(selectedTask.id)}
            onToggleEnabled={(enabled) => void handleToggleEnabled(selectedTask, enabled)}
            onEdit={() => openEditor(selectedTask)}
            onRunNow={() => void handleRunNow(selectedTask)}
            onStop={(run) => void handleStop(run)}
            onDelete={() => setDeleteTarget(selectedTask)}
            onOpenToolLog={setSelectedToolLog}
        />
    ) : (
        <EmptyState
            icon={<Calendar className="h-8 w-8 text-muted-foreground" />}
            title="选择一个任务"
            description="从左侧列表中选择一个定时任务查看详情"
        />
    );

    const toolPayload = selectedToolLog ? parseToolLogPayload(selectedToolLog) : null;

    return (
        <div className="flex h-screen items-center justify-center bg-background" data-aipp-window="schedule" data-aipp-slot="window-root">
            <div className="flex h-screen w-full flex-col overflow-hidden bg-card shadow-none" data-aipp-slot="schedule-main-panel">
                {/* 桌面统一标题栏：与聊天 / 管家窗口头部同高，承担拖动与窗口按钮 */}
                <WindowTopBar title="定时任务" icon={<Clock />} data-aipp-slot="schedule-titlebar" />
                {loadError && (
                    <div role="alert" className="flex items-center justify-center gap-3 p-4 text-sm">
                        <span className="min-w-0 max-h-32 overflow-auto [overflow-wrap:anywhere] text-status-error">加载定时任务失败 · {loadError}</span>
                        <Button variant="outline" size="sm" disabled={isLoading} onClick={() => void loadTasks()}>
                            {isLoading ? "正在重试…" : "重试"}
                        </Button>
                    </div>
                )}
                <div className="min-h-0 flex-1">
                    {(!loadError || tasks.length > 0) && (
                        <ConfigPageLayout
                            sidebar={sidebar}
                            content={content}
                            selectOptions={tasks.map((task) => ({ id: String(task.id), label: task.name, icon: <Clock className="h-4 w-4" /> }))}
                            selectedOptionId={activeTaskId ? String(activeTaskId) : undefined}
                            onSelectOption={(id) => setActiveTaskId(Number(id))}
                            selectPlaceholder="选择任务"
                            addButton={addButton}
                            emptyState={
                                <EmptyState
                                    icon={<Clock className="h-8 w-8 text-muted-foreground" />}
                                    title="还没有定时任务"
                                    description="可以在这里新建，也可以直接在聊天里让助手帮你安排，比如「每天早上 9 点提醒我看日程」。"
                                    action={
                                        <Button size="sm" onClick={openCreate}>
                                            <Plus className="h-4 w-4" />
                                            新建任务
                                        </Button>
                                    }
                                />
                            }
                            showEmptyState={!isLoading && tasks.length === 0}
                        />
                    )}
                </div>
            </div>

            <ScheduleTaskEditor
                open={editor.open}
                task={editor.task}
                assistants={assistantOptions}
                saving={isSaving}
                saveError={saveError}
                onOpenChange={(open) => setEditor((prev) => ({ open, task: open ? prev.task : null }))}
                onSubmit={(input) => void handleSave(input)}
            />

            <Dialog open={!!selectedToolLog} onOpenChange={(open) => !open && setSelectedToolLog(null)}>
                <CompactDialogContent className="sm:max-w-2xl">
                    <CompactDialogHeader
                        title="工具调用详情"
                        subtitle={toolPayload ? `${toolPayload.serverName ?? "-"} / ${toolPayload.toolName ?? "-"}` : undefined}
                        description="查看本次定时任务工具调用的参数与返回结果"
                    />
                    <CompactDialogBody>
                        {toolPayload ? (
                            <div className="space-y-3 text-xs">
                                <div className="rounded-lg border border-border bg-muted/30 px-3 py-2">
                                    <div>
                                        <span className="text-muted-foreground">工具：</span>
                                        {toolPayload.serverName ?? "-"} / {toolPayload.toolName ?? "-"}
                                    </div>
                                    {"success" in toolPayload && (
                                        <div>
                                            <span className="text-muted-foreground">状态：</span>
                                            {toolPayload.success ? "成功" : "未执行或失败"}
                                        </div>
                                    )}
                                </div>
                                <div className="space-y-1">
                                    <div className="font-medium">参数</div>
                                    <pre className="max-h-44 overflow-auto whitespace-pre-wrap break-all rounded-lg border border-border bg-muted/30 p-2.5 font-mono">
                                        {formatToolLogValue(toolPayload.parameters)}
                                    </pre>
                                </div>
                                {"result" in toolPayload && (
                                    <div className="space-y-1">
                                        <div className="font-medium">返回结果</div>
                                        <pre className="max-h-56 overflow-auto whitespace-pre-wrap break-all rounded-lg border border-border bg-muted/30 p-2.5 font-mono">
                                            {formatToolLogValue(toolPayload.result)}
                                        </pre>
                                    </div>
                                )}
                            </div>
                        ) : (
                            <pre className="max-h-[60vh] overflow-auto whitespace-pre-wrap break-all rounded-lg border border-border bg-muted/30 p-2.5 font-mono text-xs">
                                {selectedToolLog?.content ?? ""}
                            </pre>
                        )}
                    </CompactDialogBody>
                </CompactDialogContent>
            </Dialog>

            <Dialog open={isHelpOpen} onOpenChange={setIsHelpOpen}>
                <CompactDialogContent className="sm:max-w-lg">
                    <CompactDialogHeader
                        icon={<HelpCircle className="h-4 w-4" />}
                        title="定时任务怎么工作"
                        description="了解定时任务的运行、审核与通知机制"
                    />
                    <CompactDialogBody className="space-y-3 text-xs leading-relaxed text-muted-foreground">
                        <p>
                            到点后，执行助手会在一个全新的会话里完成指令，然后把结果以它的身份发给你：默认发到它的管家私聊，也可以让结果单独出现在聊天列表里。
                            助手看不到之前的聊天，所以背景和要求都要写进指令。
                        </p>
                        <p>
                            运行时你不在场：普通的读取和查询直接执行；有副作用的操作由审核模型对照指令判断，超出指令范围的会交给总管家裁决，删除类操作一律需要你本人处理。
                        </p>
                        <p>
                            每次到点都会留下记录：已发送、无新内容、失败、跳过或错过，并写明原因。连续失败 2 次会提醒你，5 次会自动暂停。应用没开时错过的时段默认补跑最近一次。
                        </p>
                        <p>也可以直接在聊天里让助手安排，例如「每周四下午 4 点提醒我今天休息」「工作日每天 9 点帮我看一下 X 有没有更新，有变化再告诉我」。</p>
                    </CompactDialogBody>
                    <CompactDialogFooter>
                        <Button type="button" className="min-h-11 px-5 sm:min-h-9" onClick={() => setIsHelpOpen(false)}>
                            知道了
                        </Button>
                    </CompactDialogFooter>
                </CompactDialogContent>
            </Dialog>

            <ConfirmDialog
                isOpen={!!deleteTarget}
                title="删除任务"
                confirmText={`确认删除定时任务「${deleteTarget?.name ?? ""}」吗？运行记录会一起删除。`}
                onCancel={() => setDeleteTarget(null)}
                onConfirm={async () => {
                    if (!deleteTarget) return;
                    try {
                        await invoke("delete_scheduled_task", { taskId: deleteTarget.id, stamp: deleteTarget.operations?.stamp });
                        setDeleteTarget(null);
                        if (activeTaskId === deleteTarget.id) setActiveTaskId(null);
                        toast.success("已删除");
                        await loadTasks();
                    } catch (error) {
                        toast.error("删除失败", { description: errorText(error) });
                    }
                }}
            />
        </div>
    );
}
