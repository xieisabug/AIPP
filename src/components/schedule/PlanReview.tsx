import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ShieldCheck } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
    Dialog,
    CompactDialogContent,
    CompactDialogHeader,
    CompactDialogBody,
    CompactDialogFooter,
} from "@/components/ui/dialog";
import type { ScheduledTask, SchedulePreview } from "./scheduleTypes";
import { kindLabel, type Revision } from "./automation";

export function PlanSummary({ revision }: { revision: Revision }) {
    const [error, setError] = useState("");
    async function locate(path: string) {
        setError("");
        try {
            await invoke("reveal_chat_file", { path });
        } catch (e) {
            setError(String(e));
        }
    }
    return (
        <ol className="divide-y rounded-md border px-3 text-xs">
            {revision.plan.steps.map((s, i) => {
                const proof = revision.proof[i];
                const source = revision.plan.steps.findIndex((other) => s.input?.step === other.id);
                return (
                    <li key={i} className="space-y-1 break-all py-2">
                        <div className="flex flex-wrap items-center justify-between gap-1">
                            <span className="font-medium">
                                {i + 1}. {kindLabel[s.kind]} {s.name}
                            </span>
                            <span className="text-muted-foreground">
                                {s.seconds} 秒 {s.continueOnError ? "· 失败后继续" : ""}
                            </span>
                        </div>
                        {s.command && (
                            <>
                                <code className="block whitespace-pre-wrap">
                                    {proof?.program?.path || s.command.program}{" "}
                                    {s.command.args.map((arg, index) => (
                                        <span key={index} className="mr-1 inline-block rounded bg-muted px-1">
                                            {arg || "（空参数）"}
                                        </span>
                                    ))}
                                </code>
                                <p>工作目录　{proof?.cwd || s.command.cwd}</p>
                                {proof?.entry && (
                                    <Button size="sm" variant="outline" onClick={() => void locate(proof.entry!.path)}>
                                        定位脚本文件
                                    </Button>
                                )}
                                {proof?.program && (
                                    <details>
                                        <summary className="cursor-pointer text-muted-foreground">文件指纹</summary>
                                        <p>程序 SHA-256　{proof.program.sha256}</p>
                                        {proof.entry && (
                                            <p>
                                                {proof.entry.path}　SHA-256　{proof.entry.sha256}
                                            </p>
                                        )}
                                    </details>
                                )}
                            </>
                        )}
                        {s.kind === "mcp" && (
                            <>
                                <p>
                                    {proof?.connection} #{s.serverId} · {s.tool}
                                </p>
                                <p>{proof?.description}</p>
                                <pre className="whitespace-pre-wrap">{JSON.stringify(s.params, null, 2)}</pre>
                            </>
                        )}
                        {s.input && (
                            <p>
                                步骤 {source + 1} 的 {s.input.pointer} → {s.input.field}
                            </p>
                        )}
                        {!!s.contains?.length && <p>输出包含 {s.contains.map((v) => JSON.stringify(v)).join("、")}</p>}
                        {s.condition && (
                            <p>
                                {s.condition.pointer} 等于 {JSON.stringify(s.condition.equals)}
                            </p>
                        )}
                    </li>
                );
            })}
            {error && (
                <li role="alert" className="text-destructive">
                    {error}
                </li>
            )}
        </ol>
    );
}

type Review = { revision: Revision; token: string; owner?: string; target?: string; preview: SchedulePreview };
export function PlanReview({
    task,
    onEdit,
    autoReview,
    onReviewed,
}: {
    task: ScheduledTask;
    onEdit: () => void;
    autoReview?: boolean;
    onReviewed?: () => void;
}) {
    const row = task.operations!;
    const [open, setOpen] = useState(false);
    const [loading, setLoading] = useState(false);
    const [error, setError] = useState("");
    const [result, setResult] = useState<Review>();
    const [expiry, setExpiry] = useState("");
    const [change, setChange] = useState<"revoke" | "discard">();
    const args = { taskId: task.id, stamp: row.stamp };
    const opened = useRef(false);
    useEffect(() => {
        if (!autoReview) opened.current = false;
        if (autoReview && !opened.current) {
            opened.current = true;
            onReviewed?.();
            void inspect();
        }
    }, [autoReview, onReviewed]);
    async function inspect() {
        setExpiry("");
        if (row.expires) {
            const date = new Date(row.expires * 1000);
            setExpiry(new Date(date.getTime() - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16));
        }
        setOpen(true);
        setError("");
        setResult(undefined);
        setChange(undefined);
        setLoading(true);
        try {
            setResult(await invoke<Review>("review_schedule_plan", args));
        } catch (e) {
            setError(String(e));
        } finally {
            setLoading(false);
        }
    }
    async function save(enable: boolean) {
        setLoading(true);
        setError("");
        try {
            if (!change && expiry && !(Date.parse(expiry) > Date.now())) {
                setError("请选择将来的到期时间，或清空后长期有效。");
                return;
            }
            if (change) await invoke("change_schedule_plan", { ...args, revoke: change === "revoke" });
            else if (result)
                await invoke("confirm_schedule_plan", {
                    ...args,
                    token: result.token,
                    enable,
                    expires: expiry ? Math.floor(new Date(expiry).getTime() / 1000) : null,
                });
            setOpen(false);
        } catch (e) {
            setError(String(e));
            setResult(undefined);
        } finally {
            setLoading(false);
        }
    }
    const t = result?.revision.task;
    return (
        <>
            <Button size="sm" variant={row.draft ? "default" : "outline"} onClick={() => void inspect()}>
                <ShieldCheck />
                {row.draft ? "核对授权" : row.approved?.plan.ai ? "必需操作授权" : "操作授权"}
            </Button>
            <Dialog
                open={open}
                onOpenChange={(v) => {
                    if (!loading) setOpen(v);
                }}
            >
                <CompactDialogContent className="sm:max-w-2xl">
                    <CompactDialogHeader
                        title={change === "revoke" ? "撤销操作授权" : change ? "放弃修改" : "核对操作授权"}
                        subtitle={task.name}
                    />
                    <CompactDialogBody className="space-y-3 text-sm">
                        {loading && <p role="status">正在核对任务与本机操作…</p>}
                        {error && (
                            <p role="alert" className="whitespace-pre-wrap text-destructive">
                                {error}
                            </p>
                        )}
                        {change ? (
                            <p>
                                {change === "revoke"
                                    ? "任务会暂停。已执行的操作无法撤回，后续步骤将停止。"
                                    : "删除待确认版本，保留原计划和运行记录。"}
                            </p>
                        ) : (
                            <>
                                {row.draft && (row.original || row.approved) && (
                                    <p className="rounded-md bg-muted p-2">
                                        {task.enabled ? "确认前原计划仍会按时执行" : "原任务已暂停"} ·{" "}
                                        {task.scheduleText}
                                    </p>
                                )}
                                {row.approved && (row.draft || (result && JSON.stringify(row.approved.proof) !== JSON.stringify(result.revision.proof))) && (
                                    <details>
                                        <summary>查看当前版本</summary>
                                        <PlanSummary revision={row.approved} />
                                    </details>
                                )}
                                {result && t && (
                                    <>
                                        <p className="font-medium">
                                            {t.name} · 本机 · {result.preview.scheduleText}
                                        </p>
                                        <p className="text-xs text-muted-foreground">
                                            {result.preview.upcomingText.length
                                                ? "预计 " + result.preview.upcomingText.join("、")
                                                : "计划内没有可运行时间"}{" "}
                                            · {t.missed_policy === "skip" ? "错过不补跑" : "补跑最近一次"}
                                            {t.max_runs ? " · 最多 " + t.max_runs + " 次" : ""}
                                            {t.ends_at ? " · 截止 " + new Date(t.ends_at).toLocaleString() : ""}
                                        </p>
                                        <p>
                                            {result.owner || "助手 #" + t.assistant_id}{" "}
                                            {t.butler_mode ? "· 管家权限" : ""} ·{" "}
                                            {t.deliver_policy === "never"
                                                ? "只记录"
                                                : (t.deliver_policy === "always"
                                                      ? "每次通知"
                                                      : result.revision.plan.ai
                                                      ? "有新内容才发"
                                                      : "仅失败时通知") +
                                                  " · " +
                                                  (result.target || "会话 #" + t.deliver_conversation_id)}
                                        </p>
                                        {result.revision.plan.ai && (
                                            <p className="whitespace-pre-wrap">{t.task_prompt}</p>
                                        )}
                                        {row.approved && !row.draft &&
                                            JSON.stringify(row.approved.proof) !==
                                                JSON.stringify(result.revision.proof) && (
                                                <p role="alert" className="text-destructive">
                                                    程序、脚本或工具已变化，原授权无法使用。请核对当前版本。
                                                </p>
                                            )}
                                        <PlanSummary revision={result.revision} />
                                        <p className="text-xs text-muted-foreground">
                                            命令按本机账户权限运行。文件指纹不限制网络、文件访问或依赖行为。外部工具可能发送数据或产生费用，请核对连接账号。
                                        </p>
                                        <label className="flex items-center gap-2 text-xs">
                                            到期时间
                                            <input
                                                className="rounded-md border bg-background px-2 py-1"
                                                type="datetime-local"
                                                aria-label="授权到期时间"
                                                value={expiry}
                                                onChange={(e) => setExpiry(e.target.value)}
                                            />
                                            {!expiry && "长期有效"}
                                        </label>
                                    </>
                                )}
                                <div className="flex gap-2">
                                    {row.approved && (
                                        <Button
                                            size="sm"
                                            variant="ghost"
                                            disabled={loading}
                                            onClick={() => setChange("revoke")}
                                        >
                                            撤销授权
                                        </Button>
                                    )}
                                    {row.draft && (row.original || row.approved) && (
                                        <Button
                                            size="sm"
                                            variant="ghost"
                                            disabled={loading}
                                            onClick={() => setChange("discard")}
                                        >
                                            放弃修改
                                        </Button>
                                    )}
                                </div>
                            </>
                        )}
                    </CompactDialogBody>
                    <CompactDialogFooter>
                        <Button variant="outline" disabled={loading} onClick={() => setOpen(false)}>
                            取消
                        </Button>
                        {change ? (
                            <Button variant="destructive" disabled={loading} onClick={() => void save(false)}>
                                确认
                            </Button>
                        ) : (
                            <>
                                <Button
                                    variant="outline"
                                    disabled={loading}
                                    onClick={() => {
                                        setOpen(false);
                                        onEdit();
                                    }}
                                >
                                    编辑
                                </Button>
                                {!result && error && <Button onClick={() => void inspect()}>重新检查</Button>}
                                {result && (
                                    <>
                                        <Button variant="outline" disabled={loading} onClick={() => void save(false)}>
                                            {task.enabled ? "授权并暂停" : "授权并保持暂停"}
                                        </Button>
                                        <Button disabled={loading} onClick={() => void save(true)}>
                                            授权并启用
                                        </Button>
                                    </>
                                )}
                            </>
                        )}
                    </CompactDialogFooter>
                </CompactDialogContent>
            </Dialog>
        </>
    );
}
