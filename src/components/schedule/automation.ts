import type { ScheduledTask } from "./scheduleTypes";

export type CommandSpec = { program: string; cwd: string; args: string[] };
export type Step = {
    id: string;
    name: string;
    kind: "command" | "mcp" | "wait";
    seconds: number;
    continueOnError?: boolean;
    command?: CommandSpec;
    serverId?: number;
    tool?: string;
    params?: Record<string, unknown>;
    contains?: string[];
    condition?: { pointer: string; equals: unknown };
    input?: { step: string; field: string; pointer: string };
};
export type Plan = { ai: boolean; steps: Step[] };
export type Revision = {
    task: {
        name: string;
        assistant_id: number;
        task_prompt: string;
        schedule_expr: string;
        deliver_policy: ScheduledTask["deliverPolicy"];
        deliver_to: ScheduledTask["deliverTo"];
        deliver_conversation_id?: number;
        missed_policy: ScheduledTask["missedPolicy"];
        ends_at?: string;
        max_runs?: number;
        butler_mode: boolean;
    };
    relative?: string;
    plan: Plan;
    proof: {
        cwd?: string;
        program?: { path: string; sha256: string };
        entry?: { path: string; sha256: string };
        connection?: string;
        description?: string;
    }[];
};
export type Operations = { stamp: string; original: boolean; draft?: Revision; approved?: Revision; expires?: number };
export const emptyCommand = (): CommandSpec => ({ program: "", args: [], cwd: "" });
export function newStep(kind: Step["kind"]): Step {
    const step: Step = { id: crypto.randomUUID(), name: "", kind, seconds: kind === "wait" ? 5 : 120 };
    if (kind === "command") step.command = emptyCommand();
    if (kind === "mcp") step.params = {};
    return step;
}
export function editingTask(task: ScheduledTask): ScheduledTask {
    const draft = task.operations?.draft;
    if (!draft) return task;
    const t = draft.task;
    return {
        ...task,
        name: t.name,
        assistantId: t.assistant_id,
        prompt: t.task_prompt,
        schedule: draft.relative || t.schedule_expr,
        deliverPolicy: t.deliver_policy,
        deliverTo: t.deliver_to,
        deliverConversationId: t.deliver_conversation_id,
        missedPolicy: t.missed_policy,
        endsAt: t.ends_at,
        maxRuns: t.max_runs,
    };
}
export const kindLabel = { command: "执行命令", mcp: "调用 MCP 工具", wait: "等待" };
export function parseCommand(text: string): CommandSpec | undefined {
    if (/[;&|<>\n\r$]/.test(text)) return;
    const parts: string[] = [];
    let rest = text.trim();
    while (rest) {
        const match = /^(?:"([^"]*)"|'([^']*)'|([^'"\s]+))(?:\s+|$)/.exec(rest);
        if (!match) return;
        parts.push(match[1] ?? match[2] ?? match[3]);
        rest = rest.slice(match[0].length);
    }
    if (parts[0]) return { program: parts[0], args: parts.slice(1), cwd: "" };
}
