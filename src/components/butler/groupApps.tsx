import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";
import { Checkbox } from "@/components/ui/checkbox";
import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { toast } from "sonner";
import type { LoadedPlugin } from "@/services/PluginRuntime";
import { CheckCheck, ListPlus, Star } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { Dialog, CompactDialogContent, CompactDialogHeader, CompactDialogBody, CompactDialogFooter } from "@/components/ui/dialog";
import { isUserGroupMessage, parseGroupTime, type ButlerGroupMember, type ButlerGroupMessage } from "@/data/ButlerGroup";

interface AppRecord {
    collection: string;
    key: string;
    data: unknown;
    seq: number | null;
    messageUid: string | null;
    speaker: string | null;
    excerpt: string | null;
    createdAt: string | null;
}
interface AppCard {
    createLabel: string;
    topicLabel: string;
    closeLabel: string;
    choices: boolean;
}
interface Installed {
    id: number;
    code: string;
    enabled: boolean;
    error?: string;
    app: {
        title: string;
        decorations?: { collection: string; label: string }[];
        marker?: { add: string; remove: string; badge: string; list: string };
        receipts?: string;
        card?: AppCard;
    };
    records: AppRecord[];
}
interface CardState {
    topic: string;
    participants: { uid: string; name: string }[];
    options: string[];
    status: "open" | "closed";
    answered?: Record<string,boolean>;
}

function action<T = void>(groupId: number, pluginId: number, payload: object) {
    return invoke<T>("group_app_action", { groupId, pluginId, action: payload });
}
const report = (error: unknown) => toast.error(String(error));
interface State {
    apps: Installed[];
    plugins: LoadedPlugin[];
    byMessage: Map<number, Map<number, AppRecord[]>>;
    groupId: number;
    error: string;
    loading: boolean;
    reload: () => void;
}
const Context = createContext<State | null>(null);
export function GroupAppsProvider({ groupId, plugins = [], children }: { groupId: number; plugins?: LoadedPlugin[]; children: ReactNode }) {
    const [apps, setApps] = useState<Installed[]>([]);
    const [error, setError] = useState("");
    const [loading, setLoading] = useState(true);
    const [version, setVersion] = useState(0);
    const reload = useCallback(() => setVersion(v => v + 1), []);
    useEffect(() => {
        let active = true;
        void invoke<Installed[]>("list_group_apps", { groupId }).then(list => {
            if (active) { setApps(list ?? []); setError(""); }
        }).catch(reason => { if (active) { setApps([]); setError(String(reason)); } })
            .finally(() => { if (active) setLoading(false); });
        return () => { active = false; };
    }, [groupId, version]);
    useEffect(() => {
        const changes = listen<number | null>("group_apps_changed", event => {
            if (event.payload == null || event.payload === groupId) reload();
        });
        const registry = listen("plugin_registry_changed", reload);
        return () => { void changes.then(stop => stop()); void registry.then(stop => stop()); };
    }, [groupId, reload]);
    const byMessage = useMemo(() => {
        const index = new Map<number, Map<number, AppRecord[]>>();
        for (const app of apps) {
            if (!app.enabled || app.error) continue;
            const rows = new Map<number, AppRecord[]>();
            index.set(app.id, rows);
            for (const record of app.records) {
                if (record.seq === null) continue;
                const records = rows.get(record.seq) ?? [];
                records.push(record);
                rows.set(record.seq, records);
            }
        }
        return index;
    }, [apps]);
    return <Context.Provider value={{ apps, plugins, byMessage, groupId, error, loading, reload }}>{children}</Context.Provider>;
}

function customPlugins(state: State, location: string) {
    return state.plugins.filter(p => p.instance && state.apps.some(a => a.id === p.pluginId && a.enabled && !a.error) &&
        [...(p.contributions?.views ?? []), ...(p.contributions?.actions ?? [])].some(c => c.location === location));
}

function CustomGroupUi({ state, location, message, application }: { state: State; location: string; message?: ButlerGroupMessage; application?: number }) {
    return <>{customPlugins(state, location).filter(p => application === undefined || p.pluginId === application).map(p => {
        const instance = p.instance;
        if (!instance || !("renderView" in instance || "renderAction" in instance || "onCommand" in instance)) return null;
        const records = state.apps.find(a => a.id === p.pluginId)?.records ?? [];
        const reference = message && records.find(r => r.seq === message.seq && r.collection === "@customCards")?.data as
            { cardType: string; collection: string; key: string } | undefined;
        const ctx = { cardType: reference?.cardType, groupId: state.groupId, messageUid: message?.message_uid, groupMessageSeq: message?.seq,
            records: records.filter(r => !message || r.seq === message.seq || (reference && r.collection === reference.collection && r.key === reference.key)).map(({ collection, key, data, messageUid }) => ({ collection, key, data, messageUid })) };
        try {
            return <span key={p.code} className="contents">
                {p.contributions?.actions?.filter(c => c.location === location && (!c.when || (!!message &&
                    (isUserGroupMessage(message) ? c.when === "user" : c.when === "member")))).map(c =>
                    c.command && instance.onCommand
                        ? <Button key={c.id} size="sm" variant="ghost" onClick={() => void Promise.resolve()
                            .then(() => instance.onCommand?.(c.command!,ctx)).catch(report)}>{c.title}</Button>
                        : <span key={c.id}>{instance.renderAction?.(c.id, ctx)}</span>)}
                {p.contributions?.views?.filter(c => c.location === location).map(c => <span key={c.id} className="contents">{instance.renderView?.(c.id, ctx)}</span>)}
            </span>;
        } catch (e) { return <span key={p.code} role="alert">{p.name} · {String(e)}{location === "group.card" && <span className="block whitespace-pre-wrap">{message?.body}</span>}</span>; }
    })}</>;
}

export function GroupAppSettings() {
    const state = useContext(Context);
    const [busy, setBusy] = useState<number>();
    if (!state) return null;
    if (state.error) return <div role="alert">{state.error} <Button size="sm" onClick={state.reload}>重试</Button></div>;
    if (!state.apps.length) return <p className="text-sm text-muted-foreground">{state.loading ? "正在读取群应用…" : "可在「设置 → 插件」安装并启用群应用。"}</p>;
    return <div className="divide-y">{state.apps.map(item => <label key={item.id} className="flex items-center justify-between gap-3 py-3 text-sm">
        <span>{item.app.title}{item.error && <span role="alert" className="block text-xs text-destructive">{item.error}</span>}</span><Switch aria-label={item.app.title} checked={item.enabled} disabled={busy !== undefined}
            onCheckedChange={async enabled => {
                setBusy(item.id);
                try { await action(state.groupId, item.id, { type: "enable", enabled }); state.reload(); }
                catch (error) { report(error); } finally { setBusy(undefined); }
            }} />
    </label>)}</div>;
}

function ComposerDialog({ groupId, plugin, members, close }: { groupId: number; plugin: Installed; members: ButlerGroupMember[]; close: () => void }) {
    const card = plugin.app.card!;
    const [key] = useState(() => crypto.randomUUID());
    const [topic, setTopic] = useState("");
    const [options, setOptions] = useState(["", ""]);
    const [selected, setSelected] = useState(() => members.map(m => m.id));
    const [error, setError] = useState("");
    const [busy, setBusy] = useState(false);
    const participants = members.filter(m => selected.includes(m.id));
    const validOptions = !card.choices || (options.every(o => o.trim()) && new Set(options.map(o => o.trim())).size === options.length);
    const submit = async () => {
        if (busy) return;
        setBusy(true);
        setError("");
        try {
            await action(groupId, plugin.id, { type: "create", key, topic, members: participants.map(m => m.id), options: card.choices ? options.map(o => o.trim()) : [] });
            close();
        } catch (reason) { setError(String(reason)); } finally { setBusy(false); }
    };
    return <Dialog open onOpenChange={open => { if (!open && !busy) close(); }}>
        <CompactDialogContent className="h-[min(470px,85dvh)] sm:max-w-md">
            <CompactDialogHeader title={card.createLabel} />
            <CompactDialogBody className="space-y-4">
                <label className="grid gap-2 text-sm">{card.topicLabel}<Textarea autoFocus maxLength={2000} value={topic} onChange={e => setTopic(e.target.value)} /></label>
                {card.choices && <fieldset className="space-y-2"><legend className="text-sm">选项</legend>
                    {options.map((value, i) => <div key={i} className="flex gap-1"><Input aria-label={`选项 ${i + 1}`} value={value} maxLength={160}
                        onChange={e => setOptions(options.map((o, n) => n === i ? e.target.value : o))} />
                        <Button variant="ghost" disabled={options.length <= 2} onClick={() => setOptions(options.filter((_, n) => n !== i))}>移除</Button></div>)}
                    <Button variant="outline" size="sm" disabled={options.length >= 30} onClick={() => setOptions([...options, ""])}>添加选项</Button>
                </fieldset>}
                <fieldset className="space-y-2"><legend className="text-sm">参与成员</legend>
                    <label className="flex items-center gap-2 text-sm"><Checkbox checked={participants.length === members.length}
                        onCheckedChange={next => setSelected(next === true ? members.map(m => m.id) : [])} />所有人</label>
                    {members.map(m => <label key={m.id} className="flex items-center gap-2 text-sm"><Checkbox checked={selected.includes(m.id)}
                        onCheckedChange={next => setSelected(next === true ? [...selected, m.id] : selected.filter(id => id !== m.id))} />{m.name}</label>)}
                </fieldset>
                {error && <p role="alert" className="text-sm text-destructive">{error}</p>}
            </CompactDialogBody>
            <CompactDialogFooter><Button size="sm" disabled={busy || !topic.trim() || !participants.length || !validOptions} onClick={() => void submit()}>{busy ? "正在发布…" : "发布"}</Button></CompactDialogFooter>
        </CompactDialogContent>
    </Dialog>;
}

export function GroupAppComposer({ members }: { members: ButlerGroupMember[] }) {
    const state = useContext(Context);
    const [selected, setSelected] = useState<number>();
    const apps = state?.apps.filter(p => p.enabled && !p.error && p.app.card) ?? [];
    const chosen = apps.find(p => p.id === selected);
    return <>{state && <CustomGroupUi state={state} location="group.composer-actions" />}{apps.map(p => <Button key={p.code} type="button" size="sm" variant="outline" className="h-6 gap-1 rounded-full px-2 text-xs shadow-none"
        onClick={() => setSelected(p.id)}><ListPlus className="size-3.5" />{p.app.card!.createLabel}</Button>)}
        {chosen && state && <ComposerDialog groupId={state.groupId} plugin={chosen} members={members} close={() => setSelected(undefined)} />}</>;
}
export function useGroupAppComposer(members: ButlerGroupMember[]) {
    const state = useContext(Context);
    return state && (state.apps.some(p => p.enabled && !p.error && p.app.card) || customPlugins(state,"group.composer-actions").length > 0) ? <GroupAppComposer members={members} /> : undefined;
}

function Receipts({ groupId, plugin, seq, close }: { groupId: number; plugin: Installed; seq: number; close: () => void }) {
    const [rows, setRows] = useState<{ name: string; confirmed: boolean }[]>();
    const [error, setError] = useState("");
    useEffect(() => {
        let active = true, latest = 0;
        function load() {
            const ticket = ++latest;
            void action<NonNullable<typeof rows>>(groupId, plugin.id, { type: "receipts", seq }).then(r => {
                if (active && ticket === latest) { setRows(r); setError(""); }
            }).catch(e => { if (active && ticket === latest) setError(String(e)); });
        }
        const group = listen<{ group_id: number }>("butler_group_changed", e => { if (e.payload.group_id === groupId) load(); });
        const receipts = listen<number>("group_receipts_changed", e => { if (e.payload === groupId) load(); });
        const sync = listen("group_apps_changed", load);
        load();
        return () => { active = false; void group.then(stop => stop()); void sync.then(stop => stop()); void receipts.then(stop => stop()); };
    }, [groupId, plugin.id, seq]);
    return <Dialog open onOpenChange={open => { if (!open) close(); }}><CompactDialogContent className="h-[min(380px,85dvh)] sm:max-w-sm">
        <CompactDialogHeader title="消息已读状态" /><CompactDialogBody>
            {error ? <p role="alert">{error}</p> : !rows ? "正在读取…" : !rows.length ? "该消息未记录发送时的成员名单。" :
                [true, false].map(confirmed => { const members = rows.filter(r => r.confirmed === confirmed); return <section key={String(confirmed)} className="mb-4">
                    <h3 className="mb-1 text-sm font-medium">{confirmed ? "已读" : "未确认已读"} · {members.length}</h3>
                    <p className="text-sm text-muted-foreground">{members.map(m => m.name).join("、") || "无"}</p></section>; })}
        </CompactDialogBody></CompactDialogContent></Dialog>;
}

export function GroupAppMessageActions({ message }: { message: ButlerGroupMessage }) {
    const state = useContext(Context);
    const [open, setOpen] = useState<number>();
    if (!state || message.kind !== "message" || message.sendStatus) return null;
    return <><CustomGroupUi state={state} location="group.message-actions" message={message} />{state.apps.filter(p => p.enabled && !p.error).map(p => {
        const marked = state.byMessage.get(p.id)?.get(message.seq)?.some(r => r.collection === "@markers") ?? false;
        return <span key={p.code} className="inline-flex">
            {p.app.marker && <Button size="icon" variant="ghost" className="size-7" iconLabel={marked ? p.app.marker.remove : p.app.marker.add}
                onClick={() => void action(state.groupId, p.id, { type: "mark", seq: message.seq, active: !marked }).catch(report)}>
                <Star className={marked ? "size-3.5 fill-current" : "size-3.5"} /></Button>}
            {p.app.receipts && isUserGroupMessage(message) && <Button size="icon" variant="ghost" className="size-7" iconLabel={p.app.receipts} onClick={() => setOpen(p.id)}><CheckCheck className="size-3.5" /></Button>}
            {open === p.id && <Receipts groupId={state.groupId} seq={message.seq} plugin={p} close={() => setOpen(undefined)} />}
        </span>;
    })}</>;
}

export function useGroupCardTitle(seq: number) {
    const state = useContext(Context);
    return state?.apps.find(p => p.enabled && !p.error && p.app.card && state.byMessage.get(p.id)?.get(seq)?.some(r => r.collection === "@cards"))?.app.title;
}

type Totals = Record<number,[number,number]>;
const ReceiptCounts = createContext<Totals>({});

export function GroupReceiptCounts({ messages, children }: { messages: ButlerGroupMessage[]; children: ReactNode }) {
    const state = useContext(Context);
    const plugin = state?.apps.find(p => p.enabled && !p.error && p.app.receipts)?.id;
    const group = state?.groupId;
    const positions = useMemo(() => JSON.stringify(messages.filter(m => isUserGroupMessage(m) && !m.sendStatus).map(m => m.seq)), [messages]);
    const [counts,setCounts] = useState<Totals>({});
    useEffect(() => {
        if (!group || !plugin) return;
        let active = true, version = 0;
        const load = () => {
            const request = ++version;
            void action<Totals>(group,plugin,{ type: "receiptTotals", seqs: JSON.parse(positions) })
                .then(rows => { if (active && request === version) setCounts(rows ?? {}); })
                .catch(() => { if (active && request === version) setCounts({}); });
        };
        load();
        const receipts = listen<number>("group_receipts_changed", e => { if (e.payload === group) load(); });
        const sync = listen<number | null>("group_apps_changed", e => { if (!e.payload || e.payload === group) load(); });
        const changed = listen<{ group_id: number }>("butler_group_changed", e => { if (e.payload.group_id === group) load(); });
        return () => { active = false; void receipts.then(stop => stop()); void sync.then(stop => stop()); void changed.then(stop => stop()); };
    },[plugin,group,positions]);
    return <ReceiptCounts.Provider value={counts}>{children}</ReceiptCounts.Provider>;
}

export function GroupAppMessageFooter({ message }: { message: ButlerGroupMessage }) {
    const seq = message.seq;
    const counts = useContext(ReceiptCounts)[seq];
    const [receipts,setReceipts] = useState<number>();
    const state = useContext(Context);
    if (!state) return null;
    return <>{state.apps.filter(p => p.enabled && !p.error).map(p => {
        const rows = state.byMessage.get(p.id)?.get(seq) ?? [];
        const showCount = !!counts && !!p.app.receipts && isUserGroupMessage(message);
        if (!rows.length && !showCount) return null;
        const card = rows.find(r => r.collection === "@cards");
        const data = card?.data as CardState | undefined;
        const closed = data?.status === "closed" && !!data.answered;
        const collection = `@${closed ? "closed" : "answers"}/${card?.key}`;
        const answers = new Map(rows.filter(r => r.collection === collection && (!closed || data.answered?.[r.key])).map(r => [r.key, String(r.data)]));
        const marked = rows.some(r => r.collection === "@markers");
        return <div key={p.code}>
            {showCount && <button className="text-xs text-muted-foreground hover:underline" onClick={() => setReceipts(p.id)}>已读 {counts[0]}/{counts[1]}</button>}
            {receipts === p.id && <Receipts groupId={state.groupId} plugin={p} seq={seq} close={() => setReceipts(undefined)} />}
            {p.app.decorations?.filter(d => rows.some(r => r.collection === d.collection)).map(d =>
                <span key={d.collection} className="mr-1 rounded bg-muted px-1.5 py-0.5 text-xs">{d.label}</span>)}
            {marked && p.app.marker && <span className="inline-flex items-center gap-1 text-xs text-primary"><Star className="size-3 fill-current" />{p.app.marker.badge}</span>}
            {(card || rows.some(r => r.collection === "@customCards")) && <CustomGroupUi state={state} application={p.id} location="group.card" message={message} />}
            {p.app.card && card && data && !customPlugins(state,"group.card").some(plugin => plugin.pluginId === p.id) && <section className="my-2 min-w-48 space-y-2 rounded-lg border bg-card p-3 text-left text-card-foreground">
                <h3 className="whitespace-pre-wrap break-words font-medium">{data.topic}</h3>
                <p className="text-xs text-muted-foreground">{data.status === "closed" ? "已结束 · " : ""}已答 {answers.size}/{data.participants.length}</p>
                {data.options.length > 0 && <ul>{data.options.map(o => <li key={o}>{o} · {[...answers.values()].filter(v => v === o).length} 票</li>)}</ul>}
                <dl className="space-y-1 text-sm">{data.participants.map(m => <div key={m.uid} className="flex gap-2">
                    <dt className="shrink-0 font-medium">{m.name}</dt><dd className="whitespace-pre-wrap break-words">{answers.get(m.uid) ?? "未答"}</dd></div>)}</dl>
                {data.status === "open" && data.participants.some(m => m.uid === "user") && <UserResponse key={card.key} options={data.options}
                    value={answers.get("user") ?? ""} save={value => action(state.groupId,p.id,{ type:"respond", key:card.key, value })} />}
                {data.status === "open" && <Button size="sm" variant="outline"
                    onClick={() => void action(state.groupId, p.id, { type: "close", key: card.key }).catch(report)}>{p.app.card.closeLabel}</Button>}
            </section>}
        </div>;
    })}</>;
}

function UserResponse({ options, value, save }: { options: string[]; value: string; save: (value: string) => Promise<void> }) {
    const [draft,setDraft] = useState(value);
    const [saving,setSaving] = useState(false);
    return <form className="grid gap-2" onSubmit={async e => {
        e.preventDefault(); setSaving(true);
        try { await save(draft); } catch (reason) { report(reason); } finally { setSaving(false); }
    }}>
        {options.length ? <RadioGroup value={draft} onValueChange={setDraft} aria-label="我的答复">
            {options.map(o => <label key={o} className="flex gap-2"><RadioGroupItem value={o} />{o}</label>)}
        </RadioGroup> : <Textarea aria-label="我的答复" value={draft} onChange={e => setDraft(e.target.value)} />}
        <Button type="submit" size="sm" disabled={saving || !draft.trim() || draft === value}>提交</Button>
    </form>;
}

export function useGroupAppLists(locate: (seq: number) => void) {
    const state = useContext(Context);
    return state && (state.apps.some(p => p.enabled && !p.error && p.app.marker) || customPlugins(state,"group.sidebar").length > 0)
        ? <div className="max-h-[40dvh] overflow-y-auto"><GroupAppLists locate={locate} /></div> : undefined;
}

export function GroupAppLists({ locate }: { locate: (seq: number) => void }) {
    const state = useContext(Context);
    return <>{state && <CustomGroupUi state={state} location="group.sidebar" />}{state?.apps.filter(p => p.enabled && !p.error && p.app.marker).map(p => {
        const entries = p.records.filter(r => r.collection === "@markers" && r.seq !== null);
        return <details key={p.code} className="border-b px-4 py-2 text-sm" open>
            <summary className="cursor-pointer font-medium">{p.app.marker!.list} · {entries.length}</summary>
            {entries.map(r => <button className="block w-full rounded py-2 text-left hover:bg-muted" key={r.key} onClick={() => locate(r.seq!)}>
                <span className="block text-xs text-muted-foreground">{r.speaker} · {r.createdAt && parseGroupTime(r.createdAt).toLocaleString()}</span>
                <span className="line-clamp-2">{r.excerpt}</span></button>)}
        </details>;
    })}</>;
}
