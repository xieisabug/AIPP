import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { ChevronDown, CircleCheck, Loader2, MessageSquareQuote, Pause, Play, RefreshCw, Trash2 } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { confirmDialog } from "@/components/common/ConfirmHost";
import { Button } from "@/components/ui/button";
import {
    Dialog,
    CompactDialogContent,
    CompactDialogHeader,
    CompactDialogBody,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { getErrorMessage } from "@/utils/error";
import {
    center,
    changeItem,
    changeWatch,
    runWatchNow,
    showConversation,
    upsertWatch,
    type Center,
    type ProactiveItem,
    type ProactiveWatch,
} from "./proactiveApi";

const labels: Record<string, string> = {
    active: "跟进中", dismissed: "已关闭", done: "已完成", paused: "已暂停", resolved: "已闭环",
    acted: "已整理", quiet: "无新事项", failed: "失败",
    partial: "待继续", running: "整理中", digest: "深度复盘", manual: "手动整理", pulse: "定期巡检",
    patrol: "持续关注巡检", idle_after_chat: "聊后整理", wake: "事项重新预研", schedule: "事项排期",
    finding: "整理事项", milestone: "事项唤醒",
    delivery: "提醒投递", proposal: "建议派发", feishu: "飞书投递", queued: "等待送达", delivered: "已送达",
    acknowledged: "已确认", cancelled: "已取消", sent: "已发送", skipped: "未启用飞书",
    pr_mr: "PR / MR", repo: "代码仓库", project: "持续项目", external_thread: "外部跟进", custom: "自定义",
    light_only: "轻量侦察", escalated: "轻量侦察 → 主力深挖", deep_only: "主力深度整理",
};
const label = (key: string) => labels[key] ?? key;

const listClassName = "divide-y rounded-lg border";
const rowClassName = "min-w-0 space-y-1.5 px-4 py-3 text-sm [overflow-wrap:anywhere]";
const watchIcon = "size-8 text-muted-foreground hover:text-foreground";

type Draft = { title: string; date: string; yearly: boolean; calendar: string; lead: number };

function itemTiming(i: ProactiveItem) {
    const parts = [i.date, i.calendar === "lunar" ? "农历" : null, i.yearly ? "每年" : null, i.lead > 0 ? `提前 ${i.lead} 天提醒` : null];
    return parts.filter(Boolean).join(" · ");
}

function ItemEditor({ item, latest, busy, onSave, onCancel }: {
    item: ProactiveItem;
    latest: ProactiveItem;
    busy: boolean;
    onSave: (revision: number, title: string, timing?: Omit<Draft, "title">) => void;
    onCancel: () => void;
}) {
    const [draft, setDraft] = useState<Draft>({ title: item.title, date: item.date ?? "", yearly: item.yearly, calendar: item.calendar, lead: item.lead });
    const { title, ...timing } = draft;
    const timingChanged = timing.date !== (item.date ?? "") || timing.yearly !== item.yearly
        || timing.calendar !== item.calendar || timing.lead !== item.lead;
    const changed = latest.revision !== item.revision;
    // 只有标题没有被他人改过且本地未动排期时，才能将改名安全地应用到新版。
    const canRename = changed && latest.status === "active" && latest.title === item.title
        && title !== item.title && !timingChanged;
    return <div className="grid gap-3">
        <Input aria-label="事项标题" value={draft.title} onChange={e => setDraft({ ...draft, title: e.target.value })} />
        <div className="flex flex-wrap items-center gap-3">
            <Input aria-label="提醒日期" className="w-44" value={draft.date}
                placeholder={draft.yearly ? "MM-DD（闰月 LMM-DD）" : "YYYY-MM-DD"} onChange={e => setDraft({ ...draft, date: e.target.value })} />
            <Select value={draft.calendar} onValueChange={calendar => setDraft({ ...draft, calendar })}>
                <SelectTrigger aria-label="日历" className="w-24"><SelectValue /></SelectTrigger>
                <SelectContent><SelectItem value="solar">公历</SelectItem><SelectItem value="lunar">农历</SelectItem></SelectContent>
            </Select>
            <label className="flex items-center gap-2 text-muted-foreground">
                每年重复<Switch checked={draft.yearly} onCheckedChange={yearly => setDraft({ ...draft, yearly })} />
            </label>
            <label className="flex items-center gap-2 text-muted-foreground">
                提前<Input type="number" aria-label="提前天数" className="h-8 w-16" min={0} max={366} value={draft.lead}
                    onChange={e => setDraft({ ...draft, lead: Number(e.target.value) })} />天
            </label>
        </div>
        {changed && <p role="alert" className={canRename ? "text-xs text-muted-foreground" : "text-xs text-destructive"}>
            {canRename
                ? `事项已更新。仅保存标题将保留最新安排（${itemTiming(latest) || "无日期"}）。`
                : "事项已更新，草稿尚未保存。请复制需要保留的内容，取消后重新编辑。"}
        </p>}
        <div className="flex gap-2">
            {canRename
                ? <Button size="sm" disabled={busy} onClick={() => onSave(latest.revision, title)}>仅保存标题</Button>
                : <Button size="sm" disabled={busy || changed} onClick={() => onSave(item.revision, title, timingChanged ? timing : undefined)}>保存</Button>}
            <Button size="sm" variant="ghost" onClick={onCancel}>取消</Button>
        </div>
    </div>;
}

/** 显示正在跟进的事项、整理手记与投递记录。配置入口为「设置 → 总管家」。 */
export default function ButlerProactiveCenter({ open, onOpenChange, enabled }: {
    open: boolean;
    onOpenChange: (open: boolean) => void;
    /** 已保存的开启状态；关闭时不能立即整理 */
    enabled: boolean;
}) {
    const [content, setContent] = useState<Center>();
    const [loadError, setLoadError] = useState<string>();
    const [busy, setBusy] = useState(false);
    const [running, setRunning] = useState(false);
    const [patrollingWatchId, setPatrollingWatchId] = useState<number>();
    const [editing, setEditing] = useState<ProactiveItem>();
    const [addingWatch, setAddingWatch] = useState(false);
    const [watchDraft, setWatchDraft] = useState({
        watchKind: "project",
        title: "",
        targetRef: "",
        checkInstruction: "",
        checkIntervalHours: 6,
    });

    const reload = useCallback(() => center()
        .then(next => { setContent(next); setLoadError(undefined); })
        .catch(e => setLoadError(`读取主动整理内容失败：${getErrorMessage(e)}`)), []);

    useEffect(() => {
        if (!open) return;
        void reload();
        const unlisten = listen("butler_proactive_changed", () => void reload());
        return () => { void unlisten.then(stop => stop()).catch(console.warn); };
    }, [open, reload]);

    async function work(fn: () => Promise<unknown>, done = "已保存") {
        setBusy(true);
        try { await fn(); toast.success(done); await reload(); }
        catch (e) { toast.error(getErrorMessage(e)); }
        finally { setBusy(false); }
    }

    async function runNow() {
        setRunning(true);
        try { toast.success(await invoke<string>("run_butler_proactive_now") || "整理完成"); await reload(); }
        catch (e) { toast.error(`整理失败：${getErrorMessage(e)}`); }
        finally { setRunning(false); }
    }

    async function openProcess(conversation: number) {
        try {
            await invoke("open_butler_proactive_run", { conversation });
        } catch (error) {
            toast.error(getErrorMessage(error));
        }
    }

    async function patrolWatch(id: number) {
        setPatrollingWatchId(id);
        try { toast.message(await runWatchNow(id) || "本轮巡检已结束"); }
        catch (e) { toast.error(`巡检失败：${getErrorMessage(e)}`); }
        finally { await reload(); setPatrollingWatchId(undefined); }
    }

    const active = content?.items.filter(i => i.status === "active") ?? [];
    const closed = content?.items.filter(i => i.status !== "active") ?? [];
    const activeWatches = content?.watches?.filter(w => w.status === "active") ?? [];
    const inactiveWatches = content?.watches?.filter(w => w.status !== "active") ?? [];

    async function removeWatch(w: ProactiveWatch) {
        const confirmed = await confirmDialog({
            title: "删除关注？",
            description: `将停止巡检「${w.title}」并删除这条关注。若要保留检查结果，可以改用暂停。`,
            confirmText: "删除",
            destructive: true,
        });
        if (confirmed) await work(() => changeWatch(w.id, w.revision, "delete"), "已移除关注");
    }

    const renderWatch = (w: ProactiveWatch) => <article key={w.id} className={rowClassName} data-aipp-slot="butler-proactive-watch">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
            <div className="flex min-w-0 flex-1 basis-48 flex-wrap items-center gap-2">
                <Badge variant="secondary" className="font-normal">{label(w.watch_kind)}</Badge>
                <span className="font-medium">{w.title}</span>
                {w.status !== "active" && <Badge variant="outline" className="font-normal">{label(w.status)}</Badge>}
            </div>
            <div className="ml-auto flex items-center gap-0.5">
                {w.source_conversation_id && <Button size="icon" variant="ghost" iconLabel="来源" className={watchIcon}
                    onClick={() => showConversation(w.source_conversation_id!, w.source_message_id ?? undefined)}><MessageSquareQuote /></Button>}
                {w.status === "active" && <>
                    <Button size="icon" variant="ghost" iconLabel="立即巡检" className="size-8"
                        disabled={!enabled || running || w.check_status === "checking" || patrollingWatchId !== undefined}
                        onClick={() => void patrolWatch(w.id)}>
                        {patrollingWatchId === w.id || w.check_status === "checking" ? <Loader2 className="animate-spin" /> : <RefreshCw />}
                    </Button>
                    <Button size="icon" variant="ghost" iconLabel="暂停" className={watchIcon} disabled={busy}
                        onClick={() => void work(() => changeWatch(w.id, w.revision, "pause"), "已暂停关注")}><Pause /></Button>
                    <Button size="icon" variant="ghost" iconLabel="已闭环" className={watchIcon} disabled={busy}
                        onClick={() => void work(() => changeWatch(w.id, w.revision, "resolve"), "已标记为闭环")}><CircleCheck /></Button>
                </>}
                {w.status !== "active" && <Button size="icon" variant="ghost" iconLabel="恢复" className={watchIcon} disabled={busy}
                    onClick={() => void work(() => changeWatch(w.id, w.revision, "resume"), "已恢复关注")}><Play /></Button>}
                <Button size="icon" variant="ghost" iconLabel="删除" className="size-8 text-muted-foreground hover:text-destructive"
                    disabled={busy} onClick={() => void removeWatch(w)}><Trash2 /></Button>
            </div>
        </div>
        {w.last_summary && <p className="whitespace-pre-wrap">{w.last_summary}</p>}
        <details className="group text-xs text-muted-foreground">
            <summary className="flex cursor-pointer flex-wrap items-center gap-x-3 gap-y-1">
                {w.check_status && <Badge variant="outline" className="font-normal">
                    {w.check_status === "checking" ? "巡检中" : "待补查"}
                </Badge>}
                {w.status === "active" && w.check_status !== "checking" &&
                    <span className="font-medium text-foreground">{w.check_status === "retry" ? "预计补查" : "下次检查"} {new Date(w.next_check_at * 1000).toLocaleString()}</span>}
                {w.last_checked_at == null && <span>暂无检查结果</span>}
                <span className="ml-auto flex items-center gap-1 hover:text-foreground">
                    关注详情<ChevronDown className="size-3.5 group-open:rotate-180" />
                </span>
            </summary>
            <div className="mt-2 space-y-1 rounded-md bg-muted/40 p-2.5">
                <p>每 {w.check_interval_hours} 小时巡检
                    {w.last_checked_at != null && <span> · 上次检查 {new Date(w.last_checked_at * 1000).toLocaleString()}</span>}
                </p>
                <p>{w.target_ref}</p>
                {w.check_instruction && <p className="whitespace-pre-wrap">{w.check_instruction}</p>}
            </div>
        </details>
    </article>;

    const renderItem = (i: ProactiveItem) => <article key={i.id} className={rowClassName} data-aipp-slot="butler-proactive-item">
        {editing?.id === i.id
            ? <ItemEditor item={editing} latest={i} busy={busy} onCancel={() => setEditing(undefined)}
                onSave={(revision, title, timing) => void work(async () => {
                    await changeItem(editing.id, revision, "rename", undefined, title, timing);
                    setEditing(undefined);
                })} />
            : <div className="flex items-start justify-between gap-3">
                <div className="min-w-0 space-y-0.5">
                    <div className="flex flex-wrap items-center gap-2">
                        <span className="font-medium">{i.title}</span>
                        {i.status !== "active" && <Badge variant="outline" className="font-normal">{label(i.status)}</Badge>}
                    </div>
                    {itemTiming(i) && <p className="text-xs text-muted-foreground">{itemTiming(i)}</p>}
                </div>
                <div className="flex shrink-0 items-center">
                    {i.position > 0 && !(i.sources && i.sources.length > 1) && <Button size="sm" variant="ghost" onClick={() => showConversation(i.source, i.position)}>查看原话</Button>}
                    {i.status === "active" && <>
                        <Button size="sm" variant="ghost" onClick={() => setEditing(i)}>编辑</Button>
                        <Button size="sm" variant="ghost" disabled={busy}
                            onClick={() => void work(() => changeItem(i.id, i.revision, "resolve"), "已标记为已解决")}>已解决</Button>
                        <Button size="sm" variant="ghost" disabled={busy}
                            onClick={() => void work(() => changeItem(i.id, i.revision, "dismiss"), "已不再跟进")}>不再跟进</Button>
                    </>}
                </div>
            </div>}
        {i.tracking && <p className="whitespace-pre-wrap text-muted-foreground">{i.tracking}</p>}
        {i.sources && i.sources.length > 1 && <details className="group text-xs">
            <summary className="cursor-pointer text-muted-foreground hover:text-foreground">相关依据（{i.sources.length}）</summary>
            <ul className="mt-1.5 space-y-1 rounded-md bg-muted/40 p-2">
                {i.sources.map((s, idx) => (
                    <li key={`${s.conversation}-${s.position}-${idx}`} className="flex items-start justify-between gap-2">
                        <span className="min-w-0 flex-1 text-muted-foreground">
                            {s.title ? `${s.title}：` : `会话 #${s.conversation}：`}{s.quote || "查看原始记录"}
                        </span>
                        <Button size="sm" variant="ghost" className="h-5 shrink-0 px-1.5 text-xs"
                            onClick={() => showConversation(s.conversation, s.position)}>
                            跳转
                        </Button>
                    </li>
                ))}
            </ul>
        </details>}
        {i.detail && <details className="group">
            <summary className="cursor-pointer text-muted-foreground hover:text-foreground">{i.kind === "prep_topic" ? "查看预研简报" : "事项详情"}</summary>
            <p className="mt-1.5 whitespace-pre-wrap rounded-md bg-muted/40 p-3">{i.detail}</p>
        </details>}
    </article>;

    return <Dialog open={open} onOpenChange={onOpenChange}>
        <CompactDialogContent className="h-[640px] sm:max-w-2xl" data-aipp-slot="butler-proactive-center">
            <CompactDialogHeader title="主动整理" />
            <Tabs defaultValue="items" className="flex min-h-0 flex-1 flex-col gap-0">
                <div className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-b border-border/60 px-4 py-2.5 sm:px-5">
                    <TabsList>
                        <TabsTrigger value="items">跟进事项{active.length > 0 ? ` ${active.length}` : ""}</TabsTrigger>
                        <TabsTrigger value="watches">持续关注{activeWatches.length > 0 ? ` ${activeWatches.length}` : ""}</TabsTrigger>
                        <TabsTrigger value="runs">整理手记</TabsTrigger>
                    </TabsList>
                    <Button size="sm" variant="outline" disabled={!enabled || running} onClick={() => void runNow()}
                        title={enabled ? "立即回顾近期对话并巡检持续关注对象" : "主动整理未开启"}>
                        {running && <Loader2 className="mr-1.5 h-4 w-4 animate-spin" />}立即整理一次
                    </Button>
                </div>
                <CompactDialogBody>
                    {loadError && <p role="alert" className="mb-3 rounded-md border border-destructive/30 bg-destructive/5 px-3 py-2 text-xs text-destructive">{loadError}</p>}
                    {!content && !loadError && <p className="py-6 text-center text-sm text-muted-foreground">正在读取…</p>}
                    {content && <>
                        <TabsContent value="items" className="mt-0 space-y-4">
                            {active.length > 0
                                ? <div className={listClassName}>{active.map(renderItem)}</div>
                                : <p className="rounded-lg border border-dashed px-4 py-6 text-center text-sm text-muted-foreground">
                                    暂无跟进中的事项。管家复盘聊天时，会把纪念日和需要跟进的事情记在这里。
                                </p>}
                            {closed.length > 0 && <details className="group">
                                <summary className="cursor-pointer text-sm text-muted-foreground hover:text-foreground">已完成或关闭（{closed.length}）</summary>
                                <div className={`mt-2 ${listClassName}`}>{closed.map(renderItem)}</div>
                            </details>}
                        </TabsContent>
                        <TabsContent value="watches" className="mt-0 space-y-4">
                            <div className="flex justify-end">
                                <Button size="sm" variant="outline" onClick={() => setAddingWatch(v => !v)}>
                                    {addingWatch ? "收起" : "添加关注"}
                                </Button>
                            </div>
                            {addingWatch && <div className="space-y-2.5 rounded-lg border bg-muted/20 p-3 text-sm">
                                <div className="flex flex-wrap gap-2">
                                    <Select value={watchDraft.watchKind} onValueChange={watchKind => setWatchDraft({ ...watchDraft, watchKind })}>
                                        <SelectTrigger aria-label="关注类型" className="w-32"><SelectValue /></SelectTrigger>
                                        <SelectContent>
                                            <SelectItem value="project">持续项目</SelectItem>
                                            <SelectItem value="external_thread">外部跟进</SelectItem>
                                            <SelectItem value="pr_mr">PR / MR</SelectItem>
                                            <SelectItem value="repo">代码仓库</SelectItem>
                                            <SelectItem value="custom">自定义</SelectItem>
                                        </SelectContent>
                                    </Select>
                                    <Input aria-label="关注标题" className="flex-1 min-w-40" placeholder="标题，如跟进发布审批"
                                        value={watchDraft.title} onChange={e => setWatchDraft({ ...watchDraft, title: e.target.value })} />
                                </div>
                                <Input aria-label="目标标识" placeholder="目标链接、项目标识或本地路径"
                                    value={watchDraft.targetRef} onChange={e => setWatchDraft({ ...watchDraft, targetRef: e.target.value })} />
                                <Input aria-label="巡检说明" placeholder="巡检说明（可选），如检查审批进度"
                                    value={watchDraft.checkInstruction} onChange={e => setWatchDraft({ ...watchDraft, checkInstruction: e.target.value })} />
                                <div className="flex items-center justify-between gap-2">
                                    <label className="flex items-center gap-2 text-xs text-muted-foreground">
                                        每
                                        <Input type="number" aria-label="巡检间隔小时" className="h-8 w-16" min={1} max={168}
                                            value={watchDraft.checkIntervalHours}
                                            onChange={e => setWatchDraft({ ...watchDraft, checkIntervalHours: Number(e.target.value) || 6 })} />
                                        小时巡检一次
                                    </label>
                                    <div className="flex gap-2">
                                        <Button size="sm" variant="ghost" onClick={() => setAddingWatch(false)}>取消</Button>
                                        <Button size="sm" disabled={busy || !watchDraft.title.trim() || !watchDraft.targetRef.trim()}
                                            onClick={() => void work(async () => {
                                                await upsertWatch({
                                                    watchKind: watchDraft.watchKind,
                                                    title: watchDraft.title.trim(),
                                                    targetRef: watchDraft.targetRef.trim(),
                                                    checkInstruction: watchDraft.checkInstruction.trim() || undefined,
                                                    checkIntervalHours: watchDraft.checkIntervalHours,
                                                });
                                                setWatchDraft({ watchKind: "project", title: "", targetRef: "", checkInstruction: "", checkIntervalHours: 6 });
                                                setAddingWatch(false);
                                            }, "已加入持续关注")}>保存关注</Button>
                                    </div>
                                </div>
                            </div>}
                            {activeWatches.length > 0
                                ? <div className={listClassName}>{activeWatches.map(renderWatch)}</div>
                                : <p className="rounded-lg border border-dashed px-4 py-6 text-center text-sm text-muted-foreground">
                                    暂无持续关注的对象。管家在翻看聊天、任务与工作区时会自动登记需要持续跟进的项目与外部线索，也可点击右上角手动添加。
                                </p>}
                            {inactiveWatches.length > 0 && <details className="group">
                                <summary className="cursor-pointer text-sm text-muted-foreground hover:text-foreground">已暂停或已闭环（{inactiveWatches.length}）</summary>
                                <div className={`mt-2 ${listClassName}`}>{inactiveWatches.map(renderWatch)}</div>
                            </details>}
                        </TabsContent>
                        <TabsContent value="runs" className="mt-0 space-y-4">
                            {content.runs.length > 0
                                ? <div className={listClassName}>{content.runs.map(run =>
                                    <RunEntry key={run.id} run={run} openProcess={openProcess} />
                                )}</div>
                                : <p className="rounded-lg border border-dashed px-4 py-6 text-center text-sm text-muted-foreground">暂无整理记录。</p>}
                            {content.deliveries.length > 0 && <details className="space-y-2">
                                <summary className="cursor-pointer text-sm text-muted-foreground hover:text-foreground">
                                    近期投递（{content.deliveries.length}）
                                    {content.deliveries.some(d => d.error) && <span className="text-destructive">有投递失败</span>}
                                </summary>
                                <div className={listClassName}>{content.deliveries.map((d, index) => <article key={index} className={rowClassName}>
                                    <div className="flex flex-wrap items-center gap-2">
                                        <span className="font-medium">{d.title}</span>
                                        <Badge variant="outline" className="font-normal">{label(d.status)}</Badge>
                                        <span className="text-xs text-muted-foreground">{d.date}</span>
                                    </div>
                                    {d.fallback && <p className="text-muted-foreground">总管家代送：{d.fallback}</p>}
                                    {d.external && d.external !== "skipped" && <p className={d.error ? "text-destructive" : "text-muted-foreground"}>
                                        飞书：{label(d.external)}{d.error ? `（${d.error}）` : ""}
                                    </p>}
                                </article>)}</div>
                            </details>}
                        </TabsContent>
                    </>}
                </CompactDialogBody>
            </Tabs>
        </CompactDialogContent>
    </Dialog>;
}

function RunEntry({ run: r, openProcess }: {
    run: Center["runs"][number];
    openProcess: (conversation: number) => Promise<void>;
}) {
    const [expanded, setExpanded] = useState(false);
    const failed = r.status === "failed";
    const summary = r.summary?.trim() ?? "";
    const preview = failed ? summary.split("\n")[0] : summary;
    const hasProcess = !!r.conversation || !!r.trace?.tier || !!r.trace?.tool_calls_total
        || !!r.trace?.checked_watches?.length || !!r.trace?.read_conversations?.length
        || !!r.trace?.inspected_scheduled_tasks?.length || !!r.trace?.mcp_servers?.length || !!r.trace?.skills?.length;
    const hasDetails = hasProcess || summary.length > 50 || summary.includes("\n");
    return <article className={rowClassName}>
        <div className="flex flex-wrap items-center gap-2">
            <span className="font-medium">{label(r.trigger)}</span>
            <Badge variant={failed ? "destructive" : "outline"} className="font-normal">{label(r.status)}</Badge>
            <span className="ml-auto text-xs text-muted-foreground">{new Date(r.time * 1000).toLocaleString()}</span>
            {hasDetails && <button type="button" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}
                className="flex cursor-pointer items-center gap-1 rounded px-1 py-1 text-xs text-muted-foreground hover:bg-muted hover:text-foreground">
                {expanded ? "收起" : "详情"}<ChevronDown className={expanded ? "size-3.5 rotate-180" : "size-3.5"} />
            </button>}
        </div>
        {summary && <p className={expanded || !hasDetails ? "whitespace-pre-wrap" : "line-clamp-2"}>
            {expanded ? summary : preview}
        </p>}
        {expanded && hasProcess && <div className="space-y-1.5 rounded-md bg-muted/40 px-3 py-2">
            <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                {r.trace?.tier && <span>{label(r.trace.tier)}</span>}
                {!!r.trace?.tool_calls_total && <span>{r.trace.tool_calls_total} 次工具调用</span>}
                {r.conversation && <div className="ml-auto flex items-center">
                    {r.trace?.scout_conversation && <Button size="sm" variant="ghost" className="px-2"
                        onClick={() => void openProcess(r.trace!.scout_conversation!)}>查看侦察</Button>}
                    <Button size="sm" variant="ghost" className="px-2" onClick={() => void openProcess(r.conversation!)}>
                        {r.trace?.scout_conversation ? "查看深挖" : "查看过程"}
                    </Button>
                </div>}
            </div>
            {r.trace && (
                (r.trace.read_conversations?.length ?? 0) > 0
                || (r.trace.checked_watches?.length ?? 0) > 0
                || (r.trace.inspected_scheduled_tasks?.length ?? 0) > 0
                || (r.trace.mcp_servers?.length ?? 0) > 0
                || (r.trace.skills?.length ?? 0) > 0
            ) && <div className="flex flex-wrap items-center gap-1.5 pt-0.5 text-xs text-muted-foreground">
                {r.trace.read_conversations?.map(c => (
                    <button key={`conv-${c.id}`} type="button"
                        className="rounded bg-muted px-1.5 py-0.5 hover:bg-muted/80 hover:text-foreground"
                        onClick={() => showConversation(c.id)}>
                        翻看：{c.label}
                    </button>
                ))}
                {r.trace.checked_watches?.map(w => (
                    <span key={`watch-${w.id}`} className="rounded bg-muted px-1.5 py-0.5">
                        巡检：{w.label}
                    </span>
                ))}
                {r.trace.inspected_scheduled_tasks?.map(t => (
                    <span key={`sched-${t.id}`} className="rounded bg-muted px-1.5 py-0.5">
                        定时任务：{t.label}
                    </span>
                ))}
                {r.trace.mcp_servers?.map(s => (
                    <span key={`mcp-${s}`} className="rounded border px-1.5 py-0.5">MCP：{s}</span>
                ))}
                {r.trace.skills?.map(s => (
                    <span key={`skill-${s}`} className="rounded border px-1.5 py-0.5">Skill：{s}</span>
                ))}
            </div>}
        </div>}
    </article>;
}
