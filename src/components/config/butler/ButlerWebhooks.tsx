import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { ChevronDown, Copy, KeyRound, Plus, RefreshCw } from "lucide-react";
import { toast } from "sonner";
import { confirmDialog } from "@/components/common/ConfirmHost";
import { SettingsGroup, stackedRowClassName } from "@/components/config/SettingsGroup";
import { Button } from "@/components/ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Textarea } from "@/components/ui/textarea";
import { getErrorMessage } from "@/utils/error";

interface Delivery {
    id: string;
    status: string;
    created: number;
    error?: string;
}
interface Hook {
    id: string;
    assistant: string;
    url: string;
    prompt?: string;
    local: boolean;
    enabled: boolean;
    unbound?: boolean;
    used?: number;
    events: Delivery[];
}
interface Quota {
    paid: boolean;
    hooks: number;
    used: number;
    monthly: number;
    minute: number;
    pending: number;
    bytes: number;
}
interface Directory {
    quota?: Quota;
    hooks: Hook[];
    assistants: { key: string; name: string }[];
}
const formatCount = (n: number) => n.toLocaleString("en-US");

function Usage({ quota, count }: { quota: Quota; count: number }) {
    const percent = Math.min(100, Math.floor(quota.used * 100 / quota.monthly));
    return <div className={stackedRowClassName}>
        <div className="flex flex-wrap justify-between gap-2 text-xs text-muted-foreground">
            <span>{quota.paid ? "会员" : "普通用户"} · 已创建 {count} / {quota.hooks} 个</span>
            <span>本月已调用 {formatCount(quota.used)} / {formatCount(quota.monthly)} 次</span>
        </div>
        <div role="progressbar" data-slot="progress" data-tone={percent >= 80 ? "warning" : undefined} aria-label="本月调用额度" aria-valuenow={percent} aria-valuemin={0} aria-valuemax={100}
            className="h-1 overflow-hidden rounded-full bg-muted">
            <div data-slot="progress-indicator" style={{ width: percent + "%" }} className={`h-full rounded-full ${percent >= 80 ? "bg-amber-500" : "bg-primary"}`} />
        </div>
        {percent >= 80 && <p role="status" className="text-xs text-amber-700 dark:text-amber-400">
            {percent >= 100 ? "本月额度已用完，已接收的事件继续处理。" : `本月已使用 ${percent}% 的额度。`}北京时间下月 1 日重置。
        </p>}
        {count >= quota.hooks && <p className="text-xs text-muted-foreground">
            {count > quota.hooks ? "超出当前名额的入口已暂停，可先暂停其他入口再启用。" : "已达到入口上限。"}删除不用的入口后可新增，本月用量保留。
        </p>}
    </div>;
}

const states: Record<string, string> = {
    queued: "等待接收", running: "处理中", delivered: "已送达私聊", silent: "无需通知",
    failed: "执行失败", delivery_failed: "私聊投递失败", sending: "发送中",
    interrupted: "执行中断，需核对", expired: "已过期", cancelled: "已取消",
};
const confirmations: Record<string, [string, string]> = {
    pause: ["暂停 Webhook", "暂停后将拒收新请求并取消尚未开始的事件。地址和提示词会保留。"],
    rotate: ["重置验证密钥", "旧密钥将立即失效，尚未开始的事件会取消。请更新所有共用此地址的发送方。"],
    delete: ["删除 Webhook", "接收地址将失效，待处理事件和调用记录会删除。已发送的私聊消息保留。"],
};

export function ButlerWebhooks({ onLogin }: { onLogin: () => void }) {
    const [directory, setDirectory] = useState<Directory>();
    const [error, setError] = useState("");
    const [busy, setBusy] = useState("");
    const [expanded, setExpanded] = useState("");
    const [creating, setCreating] = useState(false);
    const [assistant, setAssistant] = useState("");
    const [prompt, setPrompt] = useState("");
    const version = useRef(0);

    const refresh = useCallback(async () => {
        const current = ++version.current;
        try {
            const next = await invoke<Directory>("butler_webhooks", { action: "list" });
            if (current !== version.current) return;
            setDirectory(next);
            setError("");
        } catch (reason) {
            if (current === version.current) setError(getErrorMessage(reason));
        }
    }, []);
    useEffect(() => {
        void refresh();
        return () => { version.current++; };
    }, [refresh]);
    useEffect(() => {
        let timer: number | undefined;
        let active = true;
        const scheduleRefresh = () => {
            if (!active || document.visibilityState !== "visible") return;
            window.clearTimeout(timer);
            timer = window.setTimeout(() => void refresh(), 400);
        };
        const subscription = listen("butler-webhook-changed", scheduleRefresh);
        document.addEventListener("visibilitychange", scheduleRefresh);
        return () => {
            active = false;
            window.clearTimeout(timer);
            document.removeEventListener("visibilitychange", scheduleRefresh);
            void subscription.then(off => off());
        };
    }, [refresh]);

    const act = async (action: string, args: Record<string, string> = {}) => {
        const confirmation = confirmations[action];
        if (confirmation && !await confirmDialog({
            title: confirmation[0], description: confirmation[1], confirmText: confirmation[0], cancelText: "取消",
        })) return;
        setBusy(action);
        setError("");
        try {
            const result = await invoke<{ id: string } | null>("butler_webhooks", { action, ...args });
            if (action === "secret") {
                toast.success("验证密钥已复制，请妥善保管");
                return;
            }
            if (action === "create") {
                setExpanded(result?.id ?? "");
                setCreating(false);
                setAssistant("");
                setPrompt("");
            }
            if (action === "rotate") toast.success("已重置，请复制新密钥并更新发送方");
            if (action === "prompt") toast.success("预处理提示词已保存");
            await refresh();
        } catch (reason) {
            setError(getErrorMessage(reason));
        } finally {
            setBusy("");
        }
    };

    const hooks = directory?.hooks ?? [];
    const available = directory?.assistants.filter(a => !hooks.some(h => h.assistant === a.key)) ?? [];
    const quota = directory?.quota;
    const atLimit = !!quota && hooks.length >= quota.hooks;
    const full = !!quota && hooks.filter(h => h.enabled).length >= quota.hooks;
    const showForm = !atLimit && (creating || hooks.length === 0);

    return <SettingsGroup id="butler-webhook" title="Webhook"
        description="外部系统发送事件后，助手在这台设备上独立处理，结果发到你们的管家私聊。"
        action={<div className="flex shrink-0 gap-1">
            <Button type="button" size="icon" variant="ghost" iconLabel="刷新调用记录" disabled={!!busy}
                onClick={() => void refresh()}><RefreshCw className="size-4" /></Button>
            {!showForm && available.length > 0 && <Button type="button" size="sm" variant="outline"
                disabled={atLimit || !!busy} onClick={() => { setExpanded(""); setCreating(true); }}><Plus className="size-4" />新增</Button>}
        </div>}>
        {quota && <Usage count={hooks.length} quota={quota} />}
        {error && <div role="alert" className={stackedRowClassName}>
            <p className="break-words text-sm text-destructive">{error}</p>
            <div className="flex gap-2">
                {error.includes("登录") && <Button type="button" size="sm" onClick={onLogin}>前往数据与同步</Button>}
                <Button type="button" size="sm" variant="outline" onClick={() => void refresh()}>重试</Button>
            </div>
        </div>}
        {!directory && !error && <p className="p-4 text-sm text-muted-foreground">正在读取 Webhook…</p>}
        {directory && showForm && <div className="grid min-w-0 gap-3 p-4">
            {available.length ? <>
                <div className="grid gap-1.5">
                    <label htmlFor="new-hook-assistant" className="text-sm font-medium">执行助手</label>
                    <Select value={assistant} onValueChange={setAssistant}>
                        <SelectTrigger id="new-hook-assistant" aria-label="执行助手" className="w-full">
                            <SelectValue placeholder="选择总管家或联系人" />
                        </SelectTrigger>
                        <SelectContent>{available.map(a => <SelectItem key={a.key} value={a.key}>{a.name}</SelectItem>)}</SelectContent>
                    </Select>
                </div>
                <label className="grid gap-1.5 text-sm font-medium">预处理提示词（可选）
                    <Textarea rows={3} maxLength={8000} className="font-normal" value={prompt}
                        onChange={e => setPrompt(e.target.value)} placeholder="例如：只在流水线失败时通知我，列出失败的作业和排查建议。" />
                </label>
                <p className="text-xs text-muted-foreground">请求参数会经过同步服务并发送给模型。请勿在业务数据中包含密钥等敏感内容。</p>
                <div className="flex gap-2">
                    <Button type="button" size="sm" disabled={!available.some(a => a.key === assistant) || !!busy}
                        onClick={() => void act("create", { assistant, prompt })}>{busy === "create" ? "生成中…" : "生成 Webhook"}</Button>
                    {!!hooks.length && <Button type="button" size="sm" variant="ghost" onClick={() => setCreating(false)}>取消</Button>}
                </div>
            </> : <p className="text-sm">暂无可用助手，请先配置总管家或添加普通助手、智能体助手。</p>}
        </div>}
        {hooks.map(hook => <HookRow key={hook.id} hook={hook} busy={!!busy} act={act}
            expanded={expanded === hook.id} full={full} quota={quota}
            onToggle={() => setExpanded(expanded === hook.id ? "" : hook.id)}
            name={directory?.assistants.find(a => a.key === hook.assistant)?.name} />)}
    </SettingsGroup>;
}

function HookRow({ hook, name, busy, act, expanded, full, quota, onToggle }: {
    expanded: boolean; full: boolean; quota?: Quota; onToggle: () => void;
    hook: Hook; name?: string; busy: boolean;
    act: (action: string, args: Record<string, string>) => Promise<void>;
}) {
    const { id, url, enabled, events } = hook;
    const [draft, setDraft] = useState(hook.prompt ?? "");
    const latest = events[0];
    const copyAddress = async () => {
        try {
            await navigator.clipboard.writeText(url);
            toast.success("接收地址已复制");
        } catch (reason) {
            toast.error("复制失败，请选中地址手动复制：" + getErrorMessage(reason));
        }
    };
    const label = name || (hook.local ? "本机找不到执行助手" : "其他设备上的助手");
    const status = enabled ? "已启用" : "已暂停";
    return <div className="min-w-0">
        <button type="button" className="flex w-full items-center gap-3 px-4 py-3 text-left hover:bg-muted/50 disabled:cursor-default"
            aria-expanded={expanded} disabled={!hook.local} onClick={onToggle}>
            <span className={`size-2 shrink-0 rounded-full ${enabled ? "bg-emerald-500" : "bg-muted-foreground/50"}`} />
            <span className="grid min-w-0 flex-1 gap-1 sm:grid-cols-2 sm:items-center">
                <span className="grid min-w-0 gap-1">
                    <span className="truncate text-sm font-medium" title={label}>{label}</span>
                    <span className="text-xs text-muted-foreground">{status} · 本月 {formatCount(hook.used ?? 0)} 次</span>
                </span>
                <span className="flex flex-wrap gap-x-2 gap-y-1 text-xs text-muted-foreground sm:grid sm:justify-items-end">
                    {!hook.local ? "在其他设备管理" : latest ? <>
                        <span className={["delivery_failed", "failed", "interrupted"].includes(latest.status) ? "text-destructive" : ""}>
                            {states[latest.status] ?? latest.status}
                        </span>
                        <time>最近调用 {new Date(latest.created * 1000).toLocaleString("zh-CN", {month:"numeric",day:"numeric",hour:"2-digit",minute:"2-digit",hour12:false})}</time>
                    </> : "暂无调用"}
                </span>
            </span>
            {hook.local && <ChevronDown className={`size-4 shrink-0 text-muted-foreground transition-transform ${expanded ? "rotate-180" : ""}`} />}
        </button>
        {hook.local && expanded && <div className="grid min-w-0 gap-3 px-4 pb-4">
            {(enabled || name) && !hook.unbound && <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="text-xs text-muted-foreground">{!enabled && full ? "请先暂停一个已启用的入口。" : "由本机接收和处理"}</span>
                <Button type="button" size="sm" variant="outline" disabled={busy || (!enabled && full)}
                    onClick={() => void act(enabled ? "pause" : "resume", { id })}>{enabled ? "暂停" : "启用"}</Button>
            </div>}
            {hook.unbound ? <p className="text-xs text-destructive">本机缺少绑定，请删除此入口后重新创建。</p>
            : !name ? <p className="text-xs text-destructive">事件无法执行。请恢复原助手，或删除此入口后重新创建。</p> : <>
                <div className="flex min-w-0 items-center gap-2 rounded-md bg-muted px-3 py-1.5">
                    <code className="min-w-0 flex-1 select-all break-all text-xs">{url}</code>
                    <Button type="button" size="icon" variant="ghost" iconLabel="复制接收地址" onClick={copyAddress}>
                        <Copy className="size-4" />
                    </Button>
                </div>
                <div className="flex flex-wrap items-center gap-3">
                    <Button type="button" size="sm" variant="outline" disabled={busy} onClick={() => void act("secret", { id })}>
                        <KeyRound className="size-4" />复制验证密钥</Button>
                    <span className="text-xs text-muted-foreground">GitLab 填入 Secret token，GitHub 填入 Secret。</span>
                </div>
                <details className="text-sm">
                    <summary className="cursor-pointer">预处理提示词与接入说明</summary>
                    <div className="mt-3 grid gap-2">
                        <p className="text-xs text-muted-foreground">使用 HTTPS POST 发送 JSON 或表单。脚本请求头使用 Authorization: Bearer &lt;验证密钥&gt; 或 X-Webhook-Token。重试时沿用相同的 Idempotency-Key。</p>
                        {quota && <p className="text-xs text-muted-foreground">账号每分钟最多 {quota.minute} 次，最多积压 {quota.pending} 条。请求正文与查询参数合计最多 {quota.bytes / 1024} KiB。</p>}
                        <Textarea aria-label={`${name}的预处理提示词`} maxLength={8000} rows={3} value={draft} onChange={e => setDraft(e.target.value)} />
                        <Button type="button" size="sm" variant="outline" className="justify-self-start" disabled={busy || draft === (hook.prompt ?? "")}
                            onClick={() => void act("prompt", { id, prompt: draft })}>保存提示词</Button>
                    </div>
                </details>
            </>}
            <details className="group text-sm">
                <summary className="cursor-pointer">调用记录 <span className="text-xs text-muted-foreground group-open:hidden">
                    {latest ? `最近一次 · ${new Date(latest.created * 1000).toLocaleString()} · ${states[latest.status] ?? latest.status}` : "尚未收到请求"}
                </span></summary>
                {!latest && <p className="mt-2 text-xs text-muted-foreground">尚未收到请求。请在发送方发起一次测试。</p>}
                {events.map(e => <div key={e.id} className="mt-2 flex flex-wrap items-center gap-2 text-xs">
                    <time>{new Date(e.created * 1000).toLocaleString()}</time>
                    <span>{states[e.status] ?? e.status}</span>
                    <code className="select-all break-all text-muted-foreground">{e.id}</code>
                    {e.error && <span className="break-all text-destructive">{e.error}</span>}
                    {e.status === "delivery_failed" && <Button type="button" size="sm" variant="outline" disabled={busy || !enabled || !name}
                        onClick={() => void act("retry", { id, event: e.id })}>仅重发结果</Button>}
                </div>)}
            </details>
            <details className="text-sm">
                <summary className="cursor-pointer text-muted-foreground">管理入口</summary>
                <div className="mt-2 flex gap-2">
                    <Button type="button" size="sm" variant="outline" disabled={busy} onClick={() => void act("rotate", { id })}>重置验证密钥</Button>
                    <Button type="button" size="sm" variant="outline" className="text-destructive" disabled={busy} onClick={() => void act("delete", { id })}>删除 Webhook</Button>
                </div>
            </details>
        </div>}
    </div>;
}
