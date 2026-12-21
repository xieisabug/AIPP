import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AlertTriangle, ChevronDown, FolderOpen, MoreHorizontal, ShieldCheck } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
    Dialog,
    DialogTitle,
    CompactDialogContent,
    CompactDialogHeader,
    CompactDialogBody,
    CompactDialogFooter,
} from "@/components/ui/dialog";
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import type { ScheduledTask, SchedulePreview } from "./scheduleTypes";
import { kindLabel, type Revision } from "./automation";

function cleanDisplayPath(path?: string): string {
    if (!path) return "";
    if (path.startsWith("\\\\?\\UNC\\")) return "\\\\" + path.slice(8);
    if (path.startsWith("\\\\?\\")) return path.slice(4);
    return path;
}

function shortProgramName(path: string): string {
    const cleaned = cleanDisplayPath(path);
    const parts = cleaned.split(/[\\/]/).filter(Boolean);
    return parts[parts.length - 1] || cleaned;
}

function formatLocalDateTime(ms: number): string {
    const date = new Date(ms);
    return new Date(date.getTime() - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
}

export function PlanSummary({ revision }: { revision: Revision }) {
    const [error, setError] = useState("");
    const [expandedSteps, setExpandedSteps] = useState<Record<number, boolean>>({});

    async function locate(path: string) {
        setError("");
        try {
            await invoke("reveal_chat_file", { path });
        } catch (e) {
            setError(String(e));
        }
    }

    function toggleStep(index: number) {
        setExpandedSteps((prev) => ({ ...prev, [index]: !prev[index] }));
    }

    return (
        <ol className="divide-y divide-border/70 overflow-hidden rounded-lg border border-border bg-background text-xs">
            {revision.plan.steps.map((s, i) => {
                const proof = revision.proof[i];
                const source = revision.plan.steps.findIndex((other) => s.input?.step === other.id);
                const fullProgram = cleanDisplayPath(proof?.program?.path || s.command?.program);
                const workingDir = cleanDisplayPath(proof?.cwd || s.command?.cwd);
                const hasParams = s.kind === "mcp" && s.params !== undefined && Object.keys(s.params).length > 0;
                const hasDetails = Boolean(
                    fullProgram ||
                        workingDir ||
                        proof?.program ||
                        proof?.description ||
                        hasParams ||
                        s.input ||
                        s.contains?.length ||
                        s.condition
                );
                const expanded = !!expandedSteps[i];
                const stepTitle = s.name || kindLabel[s.kind];
                const metaParts = [
                    s.name ? kindLabel[s.kind] : null,
                    `${s.seconds} 秒`,
                    s.continueOnError ? "失败后继续" : null,
                ].filter(Boolean);

                return (
                    <li key={s.id || i} className="p-3">
                        <div className="flex items-center justify-between gap-2">
                            <div className="flex min-w-0 items-center gap-2">
                                <span className="inline-flex size-[18px] shrink-0 items-center justify-center rounded-full bg-muted text-[11px] font-semibold text-foreground/80">
                                    {i + 1}
                                </span>
                                <span className="truncate text-[13px] font-medium text-foreground">{stepTitle}</span>
                            </div>
                            <span className="shrink-0 text-[11px] text-muted-foreground">{metaParts.join(" · ")}</span>
                        </div>

                        {s.command && (
                            <code className="mt-2 block break-all rounded-md border border-border/60 bg-muted/40 px-2.5 py-2 font-mono text-[12px] leading-relaxed text-foreground/85">
                                <span className="font-semibold text-foreground" title={fullProgram}>
                                    {shortProgramName(fullProgram)}
                                </span>
                                {s.command.args.map((arg, index) => (
                                    <span key={index}>
                                        {" "}
                                        {arg ? (
                                            cleanDisplayPath(arg)
                                        ) : (
                                            <span className="inline-block rounded bg-muted px-1 text-[11px] text-muted-foreground">
                                                （空参数）
                                            </span>
                                        )}
                                    </span>
                                ))}
                            </code>
                        )}

                        {s.kind === "mcp" && (
                            <div className="mt-2 break-all rounded-md border border-border/60 bg-muted/40 px-2.5 py-2 font-mono text-[12px] leading-relaxed text-foreground/85">
                                <span className="font-semibold text-foreground">
                                    {proof?.connection ? `${proof.connection} #${s.serverId}` : `#${s.serverId}`}
                                </span>
                                {" · "}
                                {s.tool}
                            </div>
                        )}

                        {(proof?.entry || hasDetails) && (
                            <div className="mt-2 flex items-center justify-between gap-2">
                                <div>
                                    {proof?.entry && (
                                        <button
                                            type="button"
                                            className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                                            onClick={() => void locate(proof.entry!.path)}
                                        >
                                            <FolderOpen className="size-3.5" />
                                            定位脚本
                                        </button>
                                    )}
                                </div>
                                {hasDetails && (
                                    <button
                                        type="button"
                                        aria-expanded={expanded}
                                        className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                                        onClick={() => toggleStep(i)}
                                    >
                                        {expanded ? "收起步骤详情" : "查看步骤详情"}
                                        <ChevronDown
                                            className={`size-3.5 transition-transform duration-150 motion-reduce:transition-none ${expanded ? "rotate-180" : ""}`}
                                        />
                                    </button>
                                )}
                            </div>
                        )}

                        {expanded && hasDetails && (
                            <dl className="mt-2.5 space-y-1.5 border-t border-dashed border-border pt-2.5 text-xs">
                                {fullProgram && (
                                    <div className="flex items-baseline gap-2.5">
                                        <dt className="w-14 shrink-0 text-[11px] text-muted-foreground">程序路径</dt>
                                        <dd className="min-w-0 flex-1 break-all font-mono text-[11.5px] text-foreground/85">
                                            {fullProgram}
                                        </dd>
                                    </div>
                                )}
                                {workingDir && (
                                    <div className="flex items-baseline gap-2.5">
                                        <dt className="w-14 shrink-0 text-[11px] text-muted-foreground">工作目录</dt>
                                        <dd className="min-w-0 flex-1 break-all font-mono text-[11.5px] text-foreground/85">
                                            {workingDir}
                                        </dd>
                                    </div>
                                )}
                                {proof?.description && (
                                    <div className="flex items-baseline gap-2.5">
                                        <dt className="w-14 shrink-0 text-[11px] text-muted-foreground">工具说明</dt>
                                        <dd className="min-w-0 flex-1 break-words text-foreground/85">
                                            {proof.description}
                                        </dd>
                                    </div>
                                )}
                                {s.input && (
                                    <div className="flex items-baseline gap-2.5">
                                        <dt className="w-14 shrink-0 text-[11px] text-muted-foreground">输入映射</dt>
                                        <dd className="min-w-0 flex-1 break-all text-foreground/85">
                                            步骤 {source + 1} 的{" "}
                                            <code className="rounded bg-muted px-1 font-mono text-[11px]">
                                                {s.input.pointer}
                                            </code>{" "}
                                            →{" "}
                                            <code className="rounded bg-muted px-1 font-mono text-[11px]">
                                                {s.input.field}
                                            </code>
                                        </dd>
                                    </div>
                                )}
                                {!!s.contains?.length && (
                                    <div className="flex items-baseline gap-2.5">
                                        <dt className="w-14 shrink-0 text-[11px] text-muted-foreground">输出校验</dt>
                                        <dd className="min-w-0 flex-1 flex-wrap text-foreground/85">
                                            包含{" "}
                                            {s.contains.map((v, idx) => (
                                                <code
                                                    key={idx}
                                                    className="mr-1 inline-block rounded bg-muted px-1.5 py-0.5 font-mono text-[11px]"
                                                >
                                                    {JSON.stringify(v)}
                                                </code>
                                            ))}
                                        </dd>
                                    </div>
                                )}
                                {s.condition && (
                                    <div className="flex items-baseline gap-2.5">
                                        <dt className="w-14 shrink-0 text-[11px] text-muted-foreground">条件判断</dt>
                                        <dd className="min-w-0 flex-1 break-all text-foreground/85">
                                            <code className="rounded bg-muted px-1 font-mono text-[11px]">
                                                {s.condition.pointer}
                                            </code>{" "}
                                            等于{" "}
                                            <code className="rounded bg-muted px-1 font-mono text-[11px]">
                                                {JSON.stringify(s.condition.equals)}
                                            </code>
                                        </dd>
                                    </div>
                                )}
                                {hasParams && (
                                    <div className="flex items-baseline gap-2.5">
                                        <dt className="w-14 shrink-0 text-[11px] text-muted-foreground">调用参数</dt>
                                        <dd className="min-w-0 flex-1">
                                            <pre className="max-h-40 overflow-auto whitespace-pre-wrap break-all rounded bg-muted/50 p-2 font-mono text-[11px] text-foreground/85">
                                                {JSON.stringify(s.params, null, 2)}
                                            </pre>
                                        </dd>
                                    </div>
                                )}
                                {proof?.program && (
                                    <div className="flex items-baseline gap-2.5">
                                        <dt className="w-14 shrink-0 text-[11px] text-muted-foreground">程序指纹</dt>
                                        <dd className="min-w-0 flex-1 break-all font-mono text-[11px] text-muted-foreground">
                                            SHA-256 {proof.program.sha256}
                                        </dd>
                                    </div>
                                )}
                                {proof?.entry && (
                                    <div className="flex items-baseline gap-2.5">
                                        <dt className="w-14 shrink-0 text-[11px] text-muted-foreground">脚本指纹</dt>
                                        <dd className="min-w-0 flex-1 space-y-0.5 break-all font-mono text-[11px] text-muted-foreground">
                                            <div className="text-foreground/80">{cleanDisplayPath(proof.entry.path)}</div>
                                            <div>SHA-256 {proof.entry.sha256}</div>
                                        </dd>
                                    </div>
                                )}
                            </dl>
                        )}
                    </li>
                );
            })}
            {error && (
                <li role="alert" className="px-3 py-2 text-xs text-destructive">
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
    const [customExpiry, setCustomExpiry] = useState(false);
    const [diffOpen, setDiffOpen] = useState(false);
    const [detailsOpen, setDetailsOpen] = useState(false);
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
        if (row.expires) {
            setExpiry(formatLocalDateTime(row.expires * 1000));
            setCustomExpiry(true);
        } else {
            setExpiry("");
            setCustomExpiry(false);
        }
        setDiffOpen(false);
        setDetailsOpen(false);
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
                setDetailsOpen(true);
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
    const proofChanged = Boolean(
        row.approved &&
            result &&
            JSON.stringify(row.approved.proof) !== JSON.stringify(result.revision.proof)
    );
    const showApprovedDiff = Boolean(row.approved && (row.draft || proofChanged));
    const showDraftBanner = Boolean(row.draft && (row.original || row.approved));
    const ownerText = t ? result?.owner || "助手 #" + t.assistant_id : "";
    const targetText = t ? result?.target || "会话 #" + t.deliver_conversation_id : "";
    const deliverPolicyText = t
        ? t.deliver_policy === "never"
            ? "只记录"
            : t.deliver_policy === "always"
              ? "每次通知"
              : result?.revision.plan.ai
                ? "有新内容才发"
                : "仅失败时通知"
        : "";
    const nextRunBrief = result?.preview.upcomingText[0] ?? "";
    const statusBadge =
        !change && (proofChanged && !row.draft ? (
            <Badge variant="destructive" className="shrink-0 text-[11px] font-normal">
                文件已变更
            </Badge>
        ) : row.draft ? (
            <Badge variant="secondary" className="shrink-0 text-[11px] font-normal">
                {row.approved || row.original ? "有修改" : "待首次授权"}
            </Badge>
        ) : null);

    const hasDangerousActions = Boolean(row.approved || showDraftBanner);
    const headerTitle =
        change === "revoke" ? "撤销操作授权" : change ? "放弃修改" : "核对操作授权";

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
                <CompactDialogContent className="sm:max-w-[520px]">
                    <CompactDialogHeader closeDisabled={loading}>
                        <div className="min-w-0 flex-1 py-0.5">
                            <div className="flex items-center gap-2">
                                <DialogTitle className="min-w-0 truncate text-[15px] font-semibold">
                                    {headerTitle}
                                </DialogTitle>
                                {statusBadge}
                            </div>
                            <p className="mt-0.5 truncate text-xs text-muted-foreground">{task.name}</p>
                        </div>
                    </CompactDialogHeader>

                    <CompactDialogBody className="space-y-3.5 text-sm">
                        {loading && (
                            <p role="status" className="text-xs text-muted-foreground">
                                正在核对任务与本机操作…
                            </p>
                        )}
                        {error && (
                            <p
                                role="alert"
                                className="whitespace-pre-wrap rounded-lg border border-destructive/30 bg-destructive/5 px-3 py-2 text-xs text-destructive"
                            >
                                {error}
                            </p>
                        )}

                        {change ? (
                            <div className="rounded-lg border border-destructive/30 bg-destructive/5 px-4 py-3.5">
                                <p className="text-[13px] font-medium text-destructive">
                                    {change === "revoke" ? "确认撤销此任务的操作授权？" : "确认放弃待确认的修改？"}
                                </p>
                                <p className="mt-1 text-xs leading-5 text-foreground/80">
                                    {change === "revoke"
                                        ? "任务会暂停。已执行的操作无法撤回，后续步骤将停止。"
                                        : "删除待确认版本，保留原计划和运行记录。"}
                                </p>
                            </div>
                        ) : (
                            <>
                                {row.approved && !row.draft && proofChanged && (
                                    <div
                                        role="alert"
                                        className="flex items-start gap-2 rounded-lg border border-destructive/30 bg-destructive/5 px-3 py-2 text-xs text-destructive"
                                    >
                                        <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
                                        <span>程序、脚本或工具已变化，原授权无法使用。请核对当前版本。</span>
                                    </div>
                                )}

                                {(result && t) || showDraftBanner || showApprovedDiff ? (
                                    <div className="space-y-1">
                                        {result && t && (
                                            <p className="text-[13px] font-medium text-foreground">
                                                {result.preview.scheduleText} · {ownerText} · {deliverPolicyText}
                                            </p>
                                        )}
                                        {(showDraftBanner || showApprovedDiff) && (
                                            <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
                                                <span>
                                                    {showDraftBanner
                                                        ? `${task.enabled ? "确认前原计划仍会按时执行" : "原任务已暂停"} · ${task.scheduleText}`
                                                        : "可展开查看当前生效版本进行核对"}
                                                </span>
                                                {showApprovedDiff && (
                                                    <button
                                                        type="button"
                                                        aria-expanded={diffOpen}
                                                        className="inline-flex items-center gap-0.5 rounded px-1.5 py-0.5 font-medium text-foreground/80 transition-colors hover:bg-muted hover:text-foreground"
                                                        onClick={() => setDiffOpen((prev) => !prev)}
                                                    >
                                                        {diffOpen ? "收起当前版本" : "对比当前版本"}
                                                        <ChevronDown
                                                            className={`size-3.5 transition-transform duration-150 motion-reduce:transition-none ${diffOpen ? "rotate-180" : ""}`}
                                                        />
                                                    </button>
                                                )}
                                            </div>
                                        )}
                                    </div>
                                ) : null}

                                {diffOpen && row.approved && (
                                    <div className="space-y-1.5 rounded-lg border border-dashed border-border bg-muted/30 p-2.5">
                                        <div className="flex items-center justify-between text-[11px] font-medium text-muted-foreground">
                                            <span>当前已授权版本</span>
                                            <span>共 {row.approved.plan.steps.length} 步</span>
                                        </div>
                                        <PlanSummary revision={row.approved} />
                                    </div>
                                )}

                                {result && t && (
                                    <>
                                        {result.revision.plan.ai && t.task_prompt && (
                                            <div className="space-y-1 rounded-lg border border-border/70 bg-muted/30 px-3 py-2.5">
                                                <p className="text-[11px] font-medium text-muted-foreground">任务指令</p>
                                                <p className="max-h-32 overflow-y-auto whitespace-pre-wrap break-words text-xs leading-5 text-foreground/90">
                                                    {t.task_prompt}
                                                </p>
                                            </div>
                                        )}

                                        <PlanSummary revision={result.revision} />

                                        <div className="overflow-hidden rounded-lg border border-border bg-muted/25">
                                            <button
                                                type="button"
                                                aria-expanded={detailsOpen}
                                                className="flex w-full items-center justify-between gap-2 px-3 py-2.5 text-left transition-colors hover:bg-muted/60"
                                                onClick={() => setDetailsOpen((prev) => !prev)}
                                            >
                                                <span className="text-xs font-medium text-foreground/85">
                                                    计划详情与授权有效期
                                                </span>
                                                <span className="flex min-w-0 items-center gap-1.5 text-[11.5px] text-muted-foreground">
                                                    <span className="truncate">
                                                        {expiry ? `到期 ${expiry.replace("T", " ")}` : "长期有效"}
                                                        {nextRunBrief ? ` · 下次 ${nextRunBrief}` : ""}
                                                    </span>
                                                    <ChevronDown
                                                        className={`size-3.5 shrink-0 transition-transform duration-150 motion-reduce:transition-none ${detailsOpen ? "rotate-180" : ""}`}
                                                    />
                                                </span>
                                            </button>

                                            {detailsOpen && (
                                                <div className="space-y-3 border-t border-border/70 bg-background px-3 py-3 text-xs">
                                                    <dl className="grid grid-cols-1 gap-x-4 gap-y-2.5 sm:grid-cols-2">
                                                        <div className="space-y-0.5">
                                                            <dt className="text-[11px] text-muted-foreground">
                                                                接下来运行（本机）
                                                            </dt>
                                                            <dd className="break-words text-foreground">
                                                                {result.preview.upcomingText.length
                                                                    ? result.preview.upcomingText.join("、")
                                                                    : "计划内没有可运行时间"}
                                                            </dd>
                                                        </div>
                                                        <div className="space-y-0.5">
                                                            <dt className="text-[11px] text-muted-foreground">
                                                                策略与限制
                                                            </dt>
                                                            <dd className="break-words text-foreground">
                                                                {t.missed_policy === "skip" ? "错过不补跑" : "补跑最近一次"}
                                                                {t.max_runs ? ` · 最多 ${t.max_runs} 次` : ""}
                                                                {t.ends_at
                                                                    ? ` · 截止 ${new Date(t.ends_at).toLocaleString()}`
                                                                    : ""}
                                                            </dd>
                                                        </div>
                                                        <div className="space-y-0.5">
                                                            <dt className="text-[11px] text-muted-foreground">
                                                                执行归属
                                                            </dt>
                                                            <dd className="break-words text-foreground">
                                                                {ownerText}
                                                                {t.butler_mode ? " · 管家权限" : ""}
                                                            </dd>
                                                        </div>
                                                        <div className="space-y-0.5">
                                                            <dt className="text-[11px] text-muted-foreground">
                                                                通知去向
                                                            </dt>
                                                            <dd className="break-words text-foreground">
                                                                {t.deliver_policy === "never"
                                                                    ? "只记录"
                                                                    : `${deliverPolicyText} · ${targetText}`}
                                                            </dd>
                                                        </div>
                                                    </dl>

                                                    <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/70 pt-2.5">
                                                        <span className="font-medium text-foreground/85">授权到期时间</span>
                                                        <div className="flex flex-wrap items-center gap-2">
                                                            <div className="inline-flex rounded-md border border-border bg-muted/40 p-0.5">
                                                                <button
                                                                    type="button"
                                                                    className={`rounded px-2 py-0.5 text-[11.5px] font-medium transition-colors ${
                                                                        !customExpiry
                                                                            ? "bg-primary text-primary-foreground"
                                                                            : "text-muted-foreground hover:text-foreground"
                                                                    }`}
                                                                    onClick={() => {
                                                                        setCustomExpiry(false);
                                                                        setExpiry("");
                                                                    }}
                                                                >
                                                                    长期有效
                                                                </button>
                                                                <button
                                                                    type="button"
                                                                    className={`rounded px-2 py-0.5 text-[11.5px] font-medium transition-colors ${
                                                                        customExpiry
                                                                            ? "bg-primary text-primary-foreground"
                                                                            : "text-muted-foreground hover:text-foreground"
                                                                    }`}
                                                                    onClick={() => {
                                                                        setCustomExpiry(true);
                                                                        if (!expiry) {
                                                                            setExpiry(
                                                                                formatLocalDateTime(
                                                                                    Date.now() + 30 * 86400_000
                                                                                )
                                                                            );
                                                                        }
                                                                    }}
                                                                >
                                                                    指定时间
                                                                </button>
                                                            </div>
                                                            {customExpiry && (
                                                                <input
                                                                    className="h-7 rounded-md border border-border bg-background px-2 font-mono text-[11.5px]"
                                                                    type="datetime-local"
                                                                    aria-label="授权到期时间"
                                                                    value={expiry}
                                                                    onChange={(e) => setExpiry(e.target.value)}
                                                                />
                                                            )}
                                                        </div>
                                                    </div>

                                                    <p className="text-[11px] leading-relaxed text-muted-foreground">
                                                        命令按本机账户权限运行。文件指纹不限制网络、文件访问或依赖行为。外部工具可能发送数据或产生费用，请核对连接账号。
                                                    </p>
                                                </div>
                                            )}
                                        </div>

                                        <p className="text-[11.5px] leading-relaxed text-muted-foreground">
                                            命令按本机账户权限运行，请确认脚本与外部工具来源可信。
                                        </p>
                                    </>
                                )}
                            </>
                        )}
                    </CompactDialogBody>

                    <CompactDialogFooter className="justify-between">
                        {change ? (
                            <>
                                <div />
                                <div className="flex items-center gap-2">
                                    <Button
                                        variant="outline"
                                        disabled={loading}
                                        onClick={() => setChange(undefined)}
                                    >
                                        返回
                                    </Button>
                                    <Button
                                        variant="destructive"
                                        disabled={loading}
                                        onClick={() => void save(false)}
                                    >
                                        确认
                                    </Button>
                                </div>
                            </>
                        ) : (
                            <>
                                <DropdownMenu modal={false}>
                                    <DropdownMenuTrigger asChild>
                                        <Button
                                            variant="ghost"
                                            size="sm"
                                            className="text-muted-foreground hover:text-foreground"
                                            disabled={loading}
                                        >
                                            <MoreHorizontal className="size-4" />
                                            更多操作
                                        </Button>
                                    </DropdownMenuTrigger>
                                    <DropdownMenuContent align="start">
                                        {result && (
                                            <DropdownMenuItem onSelect={() => void save(false)}>
                                                {task.enabled ? "授权并暂停" : "授权并保持暂停"}
                                            </DropdownMenuItem>
                                        )}
                                        <DropdownMenuItem
                                            onSelect={() => {
                                                setOpen(false);
                                                onEdit();
                                            }}
                                        >
                                            编辑任务
                                        </DropdownMenuItem>
                                        {hasDangerousActions && <DropdownMenuSeparator />}
                                        {showDraftBanner && (
                                            <DropdownMenuItem onSelect={() => setChange("discard")}>
                                                放弃修改
                                            </DropdownMenuItem>
                                        )}
                                        {row.approved && (
                                            <DropdownMenuItem
                                                variant="destructive"
                                                onSelect={() => setChange("revoke")}
                                            >
                                                撤销授权
                                            </DropdownMenuItem>
                                        )}
                                    </DropdownMenuContent>
                                </DropdownMenu>

                                <div className="flex items-center gap-2">
                                    <Button variant="outline" disabled={loading} onClick={() => setOpen(false)}>
                                        取消
                                    </Button>
                                    {!result && error && (
                                        <Button disabled={loading} onClick={() => void inspect()}>
                                            重新检查
                                        </Button>
                                    )}
                                    {result && (
                                        <Button disabled={loading} onClick={() => void save(true)}>
                                            授权并启用
                                        </Button>
                                    )}
                                </div>
                            </>
                        )}
                    </CompactDialogFooter>
                </CompactDialogContent>
            </Dialog>
        </>
    );
}
