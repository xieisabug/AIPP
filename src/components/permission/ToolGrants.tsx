import { Checkbox } from "@/components/ui/checkbox";
import { OptionSelect } from "@/components/ui/OptionSelect";
import {CommandRules} from "../schedule/CommandRules";
import { ShellGrants } from "./ShellGrants";
import { GrantExpiryPicker } from "./GrantExpiryPicker";
import {useIsMobilePlatform} from "@/hooks/use-platform";
import { useEffect, useId, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ChevronDown, ShieldCheck, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";

type Scope = { assistantId?: number; serverId?: number; taskId?: number };
export type ApprovalSource = { call_id?: number; request_id?: string };
type Target = { assistant_id: number; server_id: number; conversation_id: number; tool: string; fingerprint: string };
type Rule = Target & { id: number; expires?: number; last_used?: number; conditions: Record<string, unknown> };
type Tool = { name: string; description?: string; fields: string[]; fingerprint: string };
type Catalog = {
    servers: { id: number; name: string; tools: Tool[] }[];
    assistants: { id: number; name: string }[];
    rules: Rule[];
    history: (Target & { id: number; reason: string; used: number })[];
};
type Mode = "manage" | "single" | "batch";
type Pending = { target: Target; source: ApprovalSource; allow: () => void };
const time = (seconds: number) => new Date(seconds * 1000).toLocaleString();
const localDate = (seconds: number) => {
    const date = new Date(seconds * 1000);
    return new Date(date.getTime() - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
};

export function GrantApproval({ source, allow, disabled }: { source: ApprovalSource; allow: () => void; disabled?: boolean }) {
    const [target, setTarget] = useState<Target | null>(null);
    const [busy, setBusy] = useState(false);
    const [error, setError] = useState("");
    const [mode, setMode] = useState<Mode>();
    const { call_id, request_id } = source;
    useEffect(() => {
        let active = true;
        setTarget(null);
        void invoke<Target | null>("tool_grant_context", { source: { call_id, request_id } })
            .then(result => { if (active && result?.fingerprint) setTarget(result); })
            .catch(() => {}); // The original one-time actions stay available.
        return () => { active = false; };
    }, [call_id, request_id]);
    if (!target) return null;
    const session = async () => {
        setBusy(true);
        setError("");
        try {
            await invoke("save_tool_grants", { change: {
                source, assistant_id: target.assistant_id, server_id: target.server_id, conversation_id: target.conversation_id,
                tools: [{ name: target.tool, fingerprint: target.fingerprint, conditions: {} }],
            } });
            allow();
        } catch (err) { setError(String(err)); }
        finally { setBusy(false); }
    };
    return <>
        <Button type="button" size="sm" variant="outline" disabled={disabled || busy}
            className="order-first min-h-9 max-sm:min-h-11" onClick={() => void session()}>本会话允许</Button>
        <DropdownMenu>
            <DropdownMenuTrigger asChild>
                <Button type="button" size="icon" disabled={disabled || busy} aria-label="更多授权方式"
                    className="-ml-1.5 size-9 max-sm:size-11"><ChevronDown /></Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="z-[200]">
                <DropdownMenuItem onSelect={() => setMode("single")}>始终允许此助手使用此工具…</DropdownMenuItem>
                <DropdownMenuItem onSelect={() => setMode("batch")}>选择应用工具…</DropdownMenuItem>
                <DropdownMenuSeparator />
                <DropdownMenuItem onSelect={() => setMode("manage")}>管理授权规则</DropdownMenuItem>
            </DropdownMenuContent>
        </DropdownMenu>
        {error && <span role="alert" className="basis-full text-xs text-destructive">{error}</span>}
        {mode && <GrantDialog scope={{ assistantId: target.assistant_id, serverId: target.server_id }}
            pending={mode === "manage" ? undefined : { target, source, allow }} initial={mode} close={() => setMode(undefined)} />}
    </>;
}

export function ToolGrantsButton(scope: Scope) {
    const [open, setOpen] = useState(false);
    return <>
        <Button type="button" variant="outline" size="sm" className="max-sm:min-h-11" onClick={() => setOpen(true)}>
            <ShieldCheck />操作授权
        </Button>
        {open && <GrantDialog scope={scope} initial="manage" close={() => setOpen(false)} />}
    </>;
}

// 下拉列表通过 Portal 挂在弹窗外，层级需高于授权弹窗的定位层（200）。
const grantSelectProps = { className: "px-2", contentClassName: "z-[201]" };

type Condition = { name: string; type: string; value: string };
function matchingValues(rows: Condition[]) {
    const values = new Map<string, string | number | boolean>();
    for (const row of rows) {
        const key = row.name.trim();
        if (!key || values.has(key)) throw new Error("请填写不重复的参数名");
        if (row.type === "number") {
            if (!row.value.trim() || !Number.isFinite(Number(row.value))) throw new Error("请填写有效数字");
            values.set(key, Number(row.value));
        } else if (row.type === "boolean") values.set(key, row.value === "true");
        else values.set(key, row.value);
    }
    return Object.fromEntries(values);
}

function ParameterLimits({ fields, rows, update }: { fields: string[]; rows: Condition[]; update: (rows: Condition[]) => void }) {
    const id = useId();
    const patch = (index: number, change: Partial<Condition>) => update(rows.map((row, i) => i === index ? { ...row, ...change } : row));
    return <details open={rows.length > 0}>
        <summary className="cursor-pointer py-1">限制参数{rows.length ? " · " + rows.length : ""}</summary>
        <p className="mb-2 text-xs text-muted-foreground">所有条件都要精确匹配，其他参数可变。请勿填入凭据。</p>
        <datalist id={id}>{fields.map(name => <option key={name} value={name} />)}</datalist>
        {rows.map((row, i) => <div key={i} className="mb-2 grid grid-cols-[minmax(0,1fr)_5rem_auto] items-center gap-2 sm:grid-cols-[minmax(0,1fr)_5rem_minmax(0,1.3fr)_auto]">
            <Input aria-label="参数名" placeholder="参数名" list={id} value={row.name} onChange={e => patch(i, { name: e.target.value })} />
            <OptionSelect {...grantSelectProps} aria-label="参数类型" value={row.type}
                onValueChange={value => patch(i, { type: value, value: value === "boolean" ? "true" : "" })}
                options={[{ value: "string", label: "文本" }, { value: "number", label: "数字" }, { value: "boolean", label: "布尔值" }]}
            />
            <div className="col-span-full row-start-2 min-w-0 sm:col-auto sm:row-auto">
                {row.type === "boolean" ? <OptionSelect {...grantSelectProps} aria-label="参数值" value={row.value} onValueChange={value => patch(i, { value })}
                      options={[{ value: "true", label: "是" }, { value: "false", label: "否" }]}
                  /> : <Input aria-label="参数值" placeholder="精确值" type={row.type === "number" ? "number" : "text"}
                    value={row.value} onChange={e => patch(i, { value: e.target.value })} />}
            </div>
            <Button type="button" variant="ghost" size="icon" className="max-sm:size-11" aria-label="移除条件" onClick={() => update(rows.filter((_, n) => n !== i))}><X /></Button>
        </div>)}
        <Button type="button" size="sm" variant="outline" className="max-sm:min-h-11" onClick={() => update([...rows, { name: "", type: "string", value: "" }])}>添加条件</Button>
    </details>;
}

function GrantDialog({ scope, initial, close, pending }: {
    scope: Scope; initial: Mode; close: () => void; pending?: Pending;
}) {
    const { assistantId, serverId, taskId } = scope;
    const [data, setData] = useState<Catalog>();
    const [error, setError] = useState("");
    const [busy, setBusy] = useState(false);
    const [version, setVersion] = useState(0);
    const [mode, setMode] = useState(initial);
    const [commands,setCommands]=useState(false);
    const mobile=useIsMobilePlatform();
    const [edit, setEdit] = useState<Rule>();
    const [assistant, setAssistant] = useState(assistantId);
    const [server, setServer] = useState(serverId);
    const [chosen, setChosen] = useState<string[]>(pending ? [pending.target.tool] : []);
    const [expires, setExpires] = useState("");
    const [conditions, setConditions] = useState<Condition[]>([]);
    const [confirm, setConfirm] = useState<number[]>([]);
    useEffect(() => {
        let active = true;
        setError("");
        void invoke<Catalog>("tool_grant_catalog", { assistantId, serverId, taskId })
            .then(result => {
                if (!active) return;
                setData(result);
                if (result.assistants.length === 1) setAssistant(result.assistants[0].id);
                const available = result.servers.filter(s => s.tools.length);
                if (!serverId && available.length === 1) setServer(available[0].id);
            }).catch(e => { if (active) setError(String(e)); });
        return () => { active = false; };
    }, [assistantId, serverId, taskId, version]);
    const connection = data?.servers.find(s => s.id === server);
    const tools = connection?.tools ?? [];
    const selected = tools.filter(t => chosen.includes(t.name));
    const assistantName = (id: number) => data?.assistants.find(a => a.id === id)?.name ?? "助手 #" + id;
    const serverName = (id: number) => data?.servers.find(s => s.id === id)?.name ?? "连接 #" + id;
    function start(rule?: Rule) {
        setError("");
        setConfirm([]);
        setEdit(rule);
        setMode(rule ? "single" : "batch");
        setChosen(rule ? [rule.tool] : []);
        setAssistant(rule?.assistant_id ?? assistantId ?? (data?.assistants.length === 1 ? data.assistants[0].id : undefined));
        const available = data?.servers.filter(s => s.tools.length);
        setServer(rule?.server_id ?? serverId ?? (available?.length === 1 ? available[0].id : undefined));
        setExpires(rule?.expires ? localDate(rule.expires) : "");
        setConditions(Object.entries(rule?.conditions ?? {}).map(([name, value]) => ({ name, type: typeof value, value: String(value) })));
    }
    function refresh() {
        setMode("manage");
        setConfirm([]);
        setData(undefined);
        setVersion(n => n + 1);
    }
    async function submit() {
        setBusy(true);
        setError("");
        try {
            if (confirm.length) {
                await invoke("revoke_tool_grants", { ids: confirm });
                refresh();
                return;
            }
            if (mode === "manage") return;
            if (!assistant || !server || !selected.length) throw new Error("请选择助手、连接和工具");
            const expiry = expires ? Date.parse(expires) : undefined;
            if (expiry !== undefined && (!Number.isFinite(expiry) || expiry <= Date.now())) throw new Error("请设置未来的到期时间");
            const limits = matchingValues(conditions);
            await invoke("save_tool_grants", { change: {
                assistant_id: assistant, server_id: server, task_id: taskId,
                edit_id: edit?.id, conversation_id: edit?.conversation_id, source: pending?.source,
                expires: expiry ? Math.floor(expiry / 1000) : null,
                tools: selected.map(t => ({ name: t.name, fingerprint: t.fingerprint, conditions: limits })),
            } });
            if (pending) { close(); pending.allow(); }
            else refresh();
        } catch (e) { setError(String(e)); }
        finally { setBusy(false); }
    }
    const rules = data?.rules ?? [];
    const description = taskId ? "仅对这个定时任务生效。修改任务指令或更换助手后需重新授权。"
        : "仅对本机交互会话生效。同一连接下的同名工具更新后仍免审核。";
    return <Dialog open onOpenChange={value => { if (!value && !busy) close(); }}>
        <DialogContent positionerClassName="z-[200]" className="grid max-h-[90dvh] min-w-0 grid-rows-[auto_minmax(0,1fr)_auto] overflow-hidden sm:max-w-xl">
            <DialogHeader>
                <DialogTitle>{taskId ? "定时任务操作授权" : "操作授权"}</DialogTitle>
                <DialogDescription>{description}</DialogDescription>
            </DialogHeader>
            <div className="min-h-0 min-w-0 space-y-3 overflow-y-auto overscroll-contain pr-1 text-sm">
                {!data && !error && <p role="status">正在读取授权…</p>}
                {data && mode==="manage" && !serverId && !mobile && assistant && <div className="flex gap-2">
                    <Button size="sm" variant={commands?"ghost":"secondary"} onClick={()=>setCommands(false)}>外部 MCP 工具</Button>
                    <Button size="sm" variant={commands?"secondary":"ghost"} onClick={()=>setCommands(true)}>本地命令</Button>
                </div>}
                {commands && assistant && !taskId && <ShellGrants key={assistant} assistantId={assistant} />}
                {commands&&assistant&&<CommandRules scope={{assistantId:assistant,taskId}}/>}
                {data && mode === "manage" && !commands && <>
                    <div className="flex flex-wrap items-center justify-between gap-2">
                        <span className="font-medium">{assistantId || taskId ? data.assistants[0]?.name : serverId ? serverName(serverId) : "授权规则"}</span>
                        <Button type="button" size="sm" variant="outline" onClick={() => start()}>新增授权</Button>
                    </div>
                    {!rules.length && <p className="py-4 text-center text-muted-foreground">暂无授权规则</p>}
                    {rules.map(rule => {
                        const current = data.servers.find(s => s.id === rule.server_id)?.tools.find(t => t.name === rule.tool);
                        const stale = !!taskId && !!current && current.fingerprint !== rule.fingerprint;
                        let status = "长期有效";
                        if (stale) status = "已失效，请撤销后重新授权";
                        else if (rule.expires && rule.expires * 1000 <= Date.now()) status = "已过期";
                        else if (!current) status = "工具不可用，授权已保留";
                        else if (rule.conversation_id) status = "本会话 #" + rule.conversation_id;
                        else if (rule.expires) status = time(rule.expires) + " 到期";
                        return <div key={rule.id} className="flex flex-wrap items-center gap-2 rounded-lg border p-3">
                            <div className="min-w-0 flex-1 basis-48 space-y-1 break-all">
                                <div>{assistantName(rule.assistant_id)} · {serverName(rule.server_id)}</div>
                                <p className="font-mono text-xs">{rule.tool}</p>
                                <p className="text-xs text-muted-foreground">{status}
                                    {rule.last_used ? " · 上次放行 " + time(rule.last_used) : ""}</p>
                                {!!Object.keys(rule.conditions).length && <code className="text-xs">{JSON.stringify(rule.conditions)}</code>}
                            </div>
                            {current && !stale && <Button type="button" variant="ghost" size="sm" onClick={() => start(rule)}>编辑</Button>}
                            <Button type="button" variant="outline" size="sm" onClick={() => setConfirm([rule.id])}>撤销</Button>
                        </div>;
                    })}
                    {data.history.length > 0 && <details>
                        <summary className="cursor-pointer py-2">最近放行记录</summary>
                        {data.history.map((h, i) => <div key={i} className="break-all border-t py-2 text-xs">
                            {time(h.used)} · {assistantName(h.assistant_id)} · {serverName(h.server_id)} · {h.tool}
                            <div className="text-muted-foreground">{h.reason} · 会话 #{h.conversation_id}
                                {rules.some(rule => rule.id === h.id) && <Button type="button" variant="link" size="sm" onClick={() => setConfirm([h.id])}>撤销此授权</Button>}
                            </div>
                        </div>)}
                    </details>}
                </>}
                {data && mode !== "manage" && <>
                    <div className="grid min-w-0 grid-cols-1 gap-2 sm:grid-cols-2">
                        <label>助手<OptionSelect {...grantSelectProps} aria-label="助手" value={assistant ?? ""} disabled={!!assistantId || !!taskId || !!edit}
                            onValueChange={value => { setAssistant(value ? Number(value) : undefined); setChosen([]); setConditions([]); }}
                            options={[{ value: "", label: "选择助手" }, ...data.assistants.map(a => ({ value: a.id, label: a.name }))]}
                        /></label>
                        <label>应用连接<OptionSelect {...grantSelectProps} aria-label="应用连接" value={server ?? ""} disabled={!!serverId || !!edit}
                            onValueChange={value => { setServer(value ? Number(value) : undefined); setChosen([]); setConditions([]); }}
                            options={[{ value: "", label: "选择连接" }, ...data.servers.filter(s => s.tools.length || s.id === server).map(s => ({ value: s.id, label: s.name }))]}
                        /></label>
                    </div>
                    {(!data.servers.some(s => s.tools.length) || (server && !tools.length)) && <p>没有可用工具，请先连接应用并启用工具。</p>}
                    {tools.length>0 && <div className="divide-y rounded-lg border">
                        {(mode === "single" ? selected : tools).map(t => {
                            const exists = !edit && rules.some(r => r.assistant_id === assistant && r.server_id === server && !r.conversation_id && r.tool === t.name);
                            return <label key={t.name} className="flex min-h-11 cursor-pointer items-start gap-2 p-3">
                                <Checkbox className="mt-1 size-4 shrink-0" checked={chosen.includes(t.name)}
                                    disabled={exists || mode === "single" || pending?.target.tool === t.name || conditions.length > 0}
                                    onCheckedChange={next => {
                                        setConditions([]);
                                        setChosen(next === true ? [...chosen, t.name] : chosen.filter(n => n !== t.name));
                                    }} />
                                <span className="min-w-0 break-words"><span className="font-medium">{t.name}</span>
                                    {exists && <span className="ml-2 text-xs text-muted-foreground">已有规则，请在管理中编辑</span>}
                                    {t.description && <span className="mt-0.5 block whitespace-pre-wrap text-xs text-muted-foreground">{t.description}</span>}
                                </span>
                            </label>;
                        })}
                    </div>}
                    <fieldset className="min-w-0">
                        <legend className="mb-1">到期时间</legend>
                        <GrantExpiryPicker value={expires} onChange={setExpires} />
                        <p className="mt-1 text-xs text-muted-foreground">{edit?.conversation_id ? "最晚在退出应用后失效" : "留空则长期有效"}</p>
                    </fieldset>
                    {selected.length === 1 && <ParameterLimits rows={conditions} fields={selected[0].fields} update={setConditions} />}
                    {conditions.length > 0 && mode === "batch" && <p className="text-xs text-muted-foreground">设置条件后只授权这一个工具，移除全部条件可继续多选。</p>}
                    <p className="text-xs text-muted-foreground">后续调用所选工具时将自动允许，包括上传、写入或计费操作。新增工具仍需审核。</p>
                </>}
            </div>
            <div className="min-w-0 space-y-2">
                {error && <p role="alert" className="break-words text-sm text-destructive">{error}</p>}
                {confirm.length>0 && <p>撤销所选的 {confirm.length} 条授权后，后续调用将恢复常规审核。</p>}
                <DialogFooter>
                    {!data && error && <Button type="button" variant="outline" onClick={refresh}>重试</Button>}
                    {!!confirm.length ? <>
                        <Button type="button" variant="outline" disabled={busy} onClick={() => setConfirm([])}>取消</Button>
                        <Button type="button" variant="destructive" disabled={busy} onClick={() => void submit()}>确认撤销</Button>
                    </> : mode === "manage" ? <>
                        {!commands && rules.length > 1 && <Button type="button" variant="ghost" onClick={() => setConfirm(rules.map(r => r.id))}>撤销全部授权</Button>}
                        <Button type="button" onClick={close}>完成</Button>
                    </> : <>
                        <Button type="button" variant="outline" disabled={busy} onClick={pending ? close : refresh}>取消</Button>
                        <Button type="button" disabled={busy || !assistant || !selected.length || (!edit && selected.some(t =>
                            rules.some(r => r.assistant_id === assistant && r.server_id === server && !r.conversation_id && r.tool === t.name)))} onClick={() => void submit()}>
                            {busy ? "正在保存…" : pending ? "授权并允许本次" : "保存授权"}
                        </Button>
                    </>}
                </DialogFooter>
            </div>
        </DialogContent>
    </Dialog>;
}
