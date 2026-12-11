import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { Brain, History, Loader2, Pencil, Quote, RotateCcw, Sparkles, Trash2 } from "lucide-react";
import { listMemoryTidyLogs, runMemoryTidy, undoMemoryTidyLog, undoProactiveMemory } from "./proactiveApi";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import {
    BUTLER_MEMORY_MAX_CHARS,
    butlerMemoryLength,
    type ButlerMemory,
    type ButlerMemorySource,
    type ButlerMemoryTidyLog,
} from "@/data/ButlerMemory";
import * as memoryApi from "@/services/butlerMemoryService";

interface Props {
    /** 私聊/总管家会话或群聊的会话 id，决定能看到哪些记忆。 */
    conversationId?: number;
    /** 按助手身份直接读取记忆（传 null 表示总管家），无需已有私聊会话。 */
    assistantId?: number | null;
    /** assistant：私聊与总管家（该助手 + 全局）；group：群聊（本群 + 全局）；chief：总管家设置页文案。 */
    scope: "assistant" | "group" | "chief";
}

type SourceState = ButlerMemorySource | "loading" | { error: string };

const COPY = {
    assistant: {
        intro: "在聊天里说“记住……”，助手会把你的偏好、事实和决定记在这里。每轮对话会带上与当前内容最相关的几条，修改和删除立即生效。",
        ownTitle: "该助手的记忆", ownHint: "只有这位助手能看到", forgetter: "助手",
        emptyHint: "在聊天里对助手说“记住……”，它记下的偏好和决定会出现在这里。",
    },
    chief: {
        intro: "在总管家主会话里说“记住……”，总管家会把你的偏好、工作约定与长期事实记在这里，修改和删除立即生效。",
        ownTitle: "总管家私有记忆", ownHint: "仅总管家可见", forgetter: "总管家",
        emptyHint: "在总管家主会话里说“记住……”，记下的偏好和决定会出现在这里。",
    },
    group: {
        intro: "在群里说“大家记住……”，成员会把约定记在这里，本群成员共享；成员回复时也会参考各自的个人记忆。修改和删除立即生效。",
        ownTitle: "本群记忆", ownHint: "本群成员共享", forgetter: "群成员",
        emptyHint: "在群里说“大家记住……”，成员记下的约定会出现在这里。",
    },
};

const errorText = (error: unknown) => error instanceof Error ? error.message : String(error);

function formatTime(ms: number) {
    const date = new Date(ms);
    const pad = (n: number) => String(n).padStart(2, "0");
    const day = `${date.getMonth() + 1}月${date.getDate()}日 ${pad(date.getHours())}:${pad(date.getMinutes())}`;
    return date.getFullYear() === new Date().getFullYear() ? day : `${date.getFullYear()}年${day}`;
}

function ErrorBox({ children }: { children: ReactNode }) {
    return <div role="alert" className="whitespace-pre-wrap break-words rounded-md border border-destructive/30 bg-destructive/5 px-3 py-2 text-sm text-destructive">
        {children}
    </div>;
}

function SourceBlock({ state }: { state: SourceState }) {
    let body: ReactNode;
    if (state === "loading") {
        body = <span className="inline-flex items-center gap-1.5 text-muted-foreground"><Loader2 className="size-3.5 animate-spin" />正在读取来源…</span>;
    } else if ("error" in state) {
        body = <span role="alert" className="text-destructive">{state.error}</span>;
    } else if (state.sources && state.sources.length > 1) {
        body = (
            <div className="space-y-2.5">
                {state.sources.map((entry, index) => (
                    <div key={index} className={index > 0 ? "border-t border-border/60 pt-2" : undefined}>
                        {entry.status === "deleted" ? (
                            <span className="text-xs text-muted-foreground">来源 {index + 1}：原消息已删除，记忆仍然保留</span>
                        ) : (
                            <>
                                <span className="block text-xs text-muted-foreground">来源 {index + 1}：{entry.label}</span>
                                <span className="mt-1 block whitespace-pre-wrap break-words leading-6 text-foreground/80">
                                    {entry.text}{entry.truncated ? "…" : ""}
                                </span>
                            </>
                        )}
                    </div>
                ))}
            </div>
        );
    } else if (state.status === "none") {
        body = <span className="text-muted-foreground">没有记录来源</span>;
    } else if (state.status === "deleted") {
        body = <span className="text-muted-foreground">原消息已删除，记忆仍然保留</span>;
    } else {
        body = <>
            <span className="block text-xs text-muted-foreground">来源：{state.label}</span>
            <span className="mt-1 block whitespace-pre-wrap break-words leading-6 text-foreground/80">{state.text}{state.truncated ? "…" : ""}</span>
        </>;
    }
    return <div className="mt-3 border-l-2 border-border pl-3 text-sm" data-aipp-slot="butler-memory-source">{body}</div>;
}

/** 长期记忆列表：查看来源、修改与删除，改动立即生效。 */
export default function ButlerMemoryPanel({ conversationId, assistantId, scope }: Props) {
    const copy = COPY[scope];
    const [memories, setMemories] = useState<ButlerMemory[] | null>(null);
    const [loadError, setLoadError] = useState("");
    const [actionError, setActionError] = useState("");
    const [editing, setEditing] = useState<{ id: number; draft: string } | null>(null);
    const [confirmingId, setConfirmingId] = useState<number | null>(null);
    const [busyId, setBusyId] = useState<number | null>(null);
    const [sources, setSources] = useState<Record<number, SourceState>>({});
    const [tidying, setTidying] = useState(false);
    const [tidyNotice, setTidyNotice] = useState("");
    const [logsOpen, setLogsOpen] = useState(false);
    const [tidyLogs, setTidyLogs] = useState<ButlerMemoryTidyLog[] | null>(null);
    const [loadingLogs, setLoadingLogs] = useState(false);
    const [undoingLogId, setUndoingLogId] = useState<number | null>(null);
    const request = useRef(0);

    const load = useCallback(async () => {
        const current = ++request.current;
        try {
            const list = conversationId !== undefined
                ? await memoryApi.listButlerMemories(conversationId)
                : await memoryApi.listAssistantButlerMemories(assistantId);
            if (current !== request.current) return;
            setMemories(list);
            setLoadError("");
        } catch (error) {
            if (current === request.current) {
                const targetLabel = conversationId !== undefined ? `会话 ${conversationId}` : assistantId ? `助手 ${assistantId}` : "总管家";
                setLoadError(`读取记忆失败（${targetLabel}）：${errorText(error)}`);
            }
        }
    }, [conversationId, assistantId]);

    useEffect(() => {
        void load();
        let disposed = false;
        let unlisten: (() => void) | undefined;
        memoryApi.onButlerMemoryChanged(() => void load())
            .then(stop => { if (disposed) stop(); else unlisten = stop; })
            .catch(error => console.warn("监听记忆变化失败", error));
        return () => { disposed = true; unlisten?.(); };
    }, [load]);

    const save = async (memory: ButlerMemory, draft: string) => {
        setBusyId(memory.id);
        setActionError("");
        try {
            await memoryApi.updateButlerMemory(memory.id, draft.trim(), memory.revision);
            setEditing(null);
            await load();
        } catch (error) {
            setActionError(`保存记忆 #${memory.id} 失败：${errorText(error)}`);
        } finally {
            setBusyId(null);
        }
    };

    const remove = async (memory: ButlerMemory) => {
        setBusyId(memory.id);
        setActionError("");
        try {
            await memoryApi.deleteButlerMemory(memory.id, memory.revision);
            setConfirmingId(null);
            await load();
        } catch (error) {
            setActionError(`删除记忆 #${memory.id} 失败：${errorText(error)}`);
        } finally {
            setBusyId(null);
        }
    };

    const toggleSource = async (id: number) => {
        if (sources[id]) {
            setSources(previous => {
                const next = { ...previous };
                delete next[id];
                return next;
            });
            return;
        }
        setSources(previous => ({ ...previous, [id]: "loading" }));
        try {
            const source = await memoryApi.getButlerMemorySource(id);
            setSources(previous => ({ ...previous, [id]: source }));
        } catch (error) {
            setSources(previous => ({ ...previous, [id]: { error: `读取来源失败：${errorText(error)}` } }));
        }
    };

    const loadTidyLogs = useCallback(async () => {
        setLoadingLogs(true);
        try {
            const logs = await listMemoryTidyLogs({ conversationId, assistantId, limit: 20 });
            setTidyLogs(logs);
        } catch (error) {
            setActionError(`读取整理记录失败：${errorText(error)}`);
        } finally {
            setLoadingLogs(false);
        }
    }, [conversationId, assistantId]);

    const handleToggleLogs = async () => {
        const next = !logsOpen;
        setLogsOpen(next);
        if (next) await loadTidyLogs();
    };

    const handleRunTidy = async () => {
        const ownMemories = (memories ?? []).filter((m) => m.scope_type !== "global");
        const scopeType: "global" | "assistant" | "group" =
            ownMemories.length === 0
                ? "global"
                : scope === "group"
                    ? "group"
                    : "assistant";
        const scopeId =
            scopeType === "global"
                ? null
                : scope === "group"
                    ? (conversationId ?? ownMemories[0]?.scope_id ?? null)
                    : scope === "chief"
                        ? null
                        : (assistantId ?? ownMemories[0]?.scope_id ?? null);
        setTidying(true);
        setActionError("");
        setTidyNotice("");
        try {
            const summary = await runMemoryTidy(scopeType, scopeId);
            setTidyNotice(summary || "已完成记忆整理");
            await load();
            if (logsOpen) await loadTidyLogs();
        } catch (error) {
            setActionError(`整理记忆失败：${errorText(error)}`);
        } finally {
            setTidying(false);
        }
    };

    const handleUndoLog = async (logId: number) => {
        setUndoingLogId(logId);
        setActionError("");
        try {
            await undoMemoryTidyLog(logId);
            await Promise.all([load(), loadTidyLogs()]);
        } catch (error) {
            setActionError(`撤销整理失败：${errorText(error)}`);
        } finally {
            setUndoingLogId(null);
        }
    };

    const iconButton = "size-8 text-muted-foreground hover:text-foreground";

    const item = (memory: ButlerMemory) => {
        const draft = editing && editing.id === memory.id ? editing.draft : null;
        const busy = busyId === memory.id;
        // 不用 textarea 的 maxLength：它按 UTF-16 单元计数，和后端按字符计的上限不一致。
        const draftLength = draft === null ? 0 : butlerMemoryLength(draft);
        const tooLong = draftLength > BUTLER_MEMORY_MAX_CHARS;
        return <li key={memory.id} data-aipp-slot="butler-memory-item"
            className="group/memory rounded-lg border border-border bg-background px-4 py-3 transition-colors hover:border-foreground/20">
            {draft !== null ? <div className="space-y-2">
                <Textarea aria-label={`编辑记忆 #${memory.id}`} value={draft} rows={3} autoFocus aria-invalid={tooLong}
                    className="min-h-20 text-sm leading-6" onChange={event => setEditing({ id: memory.id, draft: event.target.value })} />
                <div className="flex items-center justify-between gap-2">
                    <span className={`text-xs tabular-nums ${tooLong ? "text-destructive" : "text-muted-foreground"}`}>{draftLength} / {BUTLER_MEMORY_MAX_CHARS}</span>
                    <div className="flex gap-2">
                        <Button type="button" size="sm" variant="ghost" disabled={busy} onClick={() => setEditing(null)}>取消</Button>
                        <Button type="button" size="sm" disabled={busy || !draft.trim() || tooLong} onClick={() => void save(memory, draft)}>
                            {busy && <Loader2 className="size-3.5 animate-spin" />}保存
                        </Button>
                    </div>
                </div>
            </div> : <div className="flex items-start gap-3">
                <div className="min-w-0 flex-1"><p className="whitespace-pre-wrap break-words text-sm leading-6">{memory.content}</p>
                    {memory.origin === "proactive" && <div className="mt-1 flex items-center gap-2 text-xs text-muted-foreground">
                        管家整理 <Button type="button" size="sm" variant="ghost" disabled={busy} onClick={async () => {
                            setBusyId(memory.id);
                            try { await undoProactiveMemory(memory.id, memory.revision); await load(); }
                            catch (error) { setActionError(errorText(error)); }
                            finally { setBusyId(null); }
                        }}>撤销这次整理</Button></div>}
                </div>
                {/* 操作在悬停或键盘聚焦时出现，平时只看内容。 */}
                <div className="-mr-2 -mt-1 flex shrink-0 items-center opacity-0 transition-opacity group-hover/memory:opacity-100 group-focus-within/memory:opacity-100">
                    <Button type="button" variant="ghost" size="icon" className={iconButton} title="查看来源" aria-label="查看来源"
                        aria-expanded={Boolean(sources[memory.id])} onClick={() => void toggleSource(memory.id)}><Quote className="size-4" /></Button>
                    <Button type="button" variant="ghost" size="icon" className={iconButton} title="修改" aria-label={`修改记忆 #${memory.id}`}
                        onClick={() => { setEditing({ id: memory.id, draft: memory.content }); setConfirmingId(null); }}><Pencil className="size-4" /></Button>
                    <Button type="button" variant="ghost" size="icon" className={iconButton} title="删除" aria-label={`删除记忆 #${memory.id}`}
                        onClick={() => { setConfirmingId(memory.id); setEditing(null); }}><Trash2 className="size-4" /></Button>
                </div>
            </div>}
            <p className="mt-1.5 text-xs text-muted-foreground">更新于 {formatTime(memory.updated_at)}</p>
            {sources[memory.id] && <SourceBlock state={sources[memory.id]} />}
            {confirmingId === memory.id && <div className="mt-3 flex flex-wrap items-center justify-between gap-2 rounded-md bg-muted px-3 py-2">
                <span className="text-sm">删除后{copy.forgetter}不再记得这条。</span>
                <div className="flex gap-2">
                    <Button type="button" size="sm" variant="ghost" disabled={busy} onClick={() => setConfirmingId(null)}>取消</Button>
                    <Button type="button" size="sm" variant="destructive" disabled={busy} onClick={() => void remove(memory)}>
                        {busy && <Loader2 className="size-3.5 animate-spin" />}确认删除
                    </Button>
                </div>
            </div>}
        </li>;
    };

    const section = (title: string, hint: string, list: ButlerMemory[], empty: string) => <section aria-label={title} className="space-y-2.5">
        <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-0.5">
            <h3 className="text-sm font-medium">{title}<span className="ml-2 text-xs font-normal tabular-nums text-muted-foreground">{list.length}</span></h3>
            <span className="text-xs text-muted-foreground">{hint}</span>
        </div>
        {list.length ? <ul className="space-y-2">{list.map(item)}</ul>
            : <p className="rounded-lg border border-dashed border-border px-4 py-3 text-sm text-muted-foreground">{empty}</p>}
    </section>;

    let content: ReactNode;
    if (memories === null) {
        content = !loadError && <div className="flex flex-1 items-center justify-center gap-2 py-12 text-sm text-muted-foreground">
            <Loader2 className="size-4 animate-spin" />正在读取记忆…
        </div>;
    } else if (memories.length === 0) {
        content = <div className="flex flex-1 flex-col items-center justify-center gap-3 rounded-xl border border-dashed border-border px-6 py-12 text-center">
            <div className="flex size-12 items-center justify-center rounded-full bg-muted"><Brain className="size-6 text-muted-foreground" /></div>
            <div className="space-y-1">
                <p className="text-sm font-medium">还没有记忆</p>
                <p className="max-w-xs text-sm leading-6 text-muted-foreground">{copy.emptyHint}</p>
            </div>
        </div>;
    } else {
        content = <>
            {section(copy.ownTitle, copy.ownHint, memories.filter(memory => memory.scope_type !== "global"), "还没有记忆。")}
            {section("全局记忆", "所有助手都能看到，包括群聊", memories.filter(memory => memory.scope_type === "global"), "还没有全局记忆。")}
        </>;
    }

    return <div className="flex min-h-full flex-col gap-5" data-aipp-slot="butler-memory-panel">
        <div className="flex flex-wrap items-start justify-between gap-3">
            <p className="min-w-0 flex-1 text-sm leading-6 text-muted-foreground">{copy.intro}</p>
            <div className="flex shrink-0 items-center gap-1.5">
                {Boolean(memories && memories.length > 0) && (
                    <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        disabled={tidying}
                        onClick={() => void handleRunTidy()}
                        className="h-8 gap-1.5 text-xs"
                    >
                        {tidying ? <Loader2 className="size-3.5 animate-spin" /> : <Sparkles className="size-3.5" />}
                        {tidying ? "整理中…" : "整理记忆"}
                    </Button>
                )}
                <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    aria-expanded={logsOpen}
                    onClick={() => void handleToggleLogs()}
                    className="h-8 gap-1.5 text-xs text-muted-foreground hover:text-foreground"
                >
                    <History className="size-3.5" />
                    整理记录
                </Button>
            </div>
        </div>
        {tidyNotice && (
            <div role="status" className="rounded-md border border-border bg-muted/40 px-3 py-2 text-xs leading-5 text-foreground/85">
                {tidyNotice}
            </div>
        )}
        {logsOpen && (
            <section aria-label="记忆整理记录" className="space-y-2 rounded-lg border border-border bg-muted/20 p-3">
                <div className="flex items-center justify-between text-xs text-muted-foreground">
                    <span className="font-medium text-foreground">近期记忆整理记录</span>
                    <span>每日复盘或手动整理产生的合并与移除均可一键撤销</span>
                </div>
                {loadingLogs ? (
                    <div className="flex items-center gap-1.5 py-2 text-xs text-muted-foreground">
                        <Loader2 className="size-3.5 animate-spin" />正在读取整理记录…
                    </div>
                ) : !tidyLogs || tidyLogs.length === 0 ? (
                    <p className="py-1 text-xs text-muted-foreground">暂无存量记忆整理记录。</p>
                ) : (
                    <ul className="space-y-2">
                        {tidyLogs.map((log) => {
                            const actionLabel = log.action === "forget"
                                ? "已移除"
                                : log.before_contents.length > 1
                                    ? `合并 ${log.before_contents.length} 条`
                                    : "已精炼";
                            return (
                                <li key={log.id} className="rounded-md border border-border/80 bg-background px-3 py-2 text-xs">
                                    <div className="flex flex-wrap items-center justify-between gap-2">
                                        <div className="flex items-center gap-2">
                                            <span className="rounded bg-muted px-1.5 py-0.5 font-medium text-foreground">{actionLabel}</span>
                                            <span className="text-muted-foreground">{formatTime(log.created_at)}</span>
                                            {log.undone_at && <span className="text-muted-foreground">· 已撤销</span>}
                                        </div>
                                        {log.can_undo && (
                                            <Button
                                                type="button"
                                                size="sm"
                                                variant="ghost"
                                                disabled={undoingLogId === log.id}
                                                onClick={() => void handleUndoLog(log.id)}
                                                className="h-6 gap-1 px-2 text-xs"
                                            >
                                                {undoingLogId === log.id ? <Loader2 className="size-3 animate-spin" /> : <RotateCcw className="size-3" />}
                                                撤销
                                            </Button>
                                        )}
                                    </div>
                                    {log.reason && <p className="mt-1 text-muted-foreground">原因：{log.reason}</p>}
                                    {log.after_content && (
                                        <p className="mt-1 whitespace-pre-wrap break-words text-foreground">整理后：{log.after_content}</p>
                                    )}
                                    <ul className="mt-1 space-y-0.5 border-l-2 border-border pl-2 text-muted-foreground">
                                        {log.before_contents.map((text, idx) => (
                                            <li key={idx} className="whitespace-pre-wrap break-words">原：{text}</li>
                                        ))}
                                    </ul>
                                </li>
                            );
                        })}
                    </ul>
                )}
            </section>
        )}
        {loadError && <ErrorBox>{loadError}</ErrorBox>}
        {actionError && <ErrorBox>{actionError}</ErrorBox>}
        {content}
    </div>;
}
