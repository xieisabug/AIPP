import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Checkbox } from "@/components/ui/checkbox";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { confirmDialog } from "@/components/common/ConfirmHost";
import { useFeishuRuntimeStatus } from "@/hooks/useFeishuRuntimeStatus";
import { getErrorMessage } from "@/utils/error";

interface Ticket { url: string; svg: string; interval: number }
type Progress = { state: "waiting"; interval: number } | { state: "ready"; app_id: string; owner_known: boolean };
const pause = (seconds: number) => new Promise(resolve => setTimeout(resolve, seconds * 1000));

export default function StepFeishuGuide() {
    const connection = useFeishuRuntimeStatus();
    return <FeishuConnectionGuide connection={connection} />;
}

export function FeishuConnectionGuide({ connection }: { connection: ReturnType<typeof useFeishuRuntimeStatus> }) {
    const { status, readError, refresh } = connection;
    const [manual, setManual] = useState(false);
    const [changing, setChanging] = useState(false);
    const [platform, setPlatform] = useState("feishu");
    const [appId, setAppId] = useState("");
    const [secret, setSecret] = useState("");
    const [owner, setOwner] = useState("");
    const [groupMentions, setGroupMentions] = useState(false);
    const [ticket, setTicket] = useState<Ticket | null>(null);
    const [busy, setBusy] = useState("");
    const [error, setError] = useState("");
    const [candidate, setCandidate] = useState<{ app: string; previous: string } | null>(null);
    const session = useRef<string | null>(null);
    const company = status?.base_url === "https://open.larksuite.com" ? "larksuite.com" : "feishu.cn";
    const showSetup = !status?.configured || changing;

    function cancel() {
        const id = session.current;
        session.current = null;
        if (id) void invoke("cancel_feishu_registration", { id }).catch(() => {});
    }
    useEffect(() => cancel, []);

    function dismiss() {
        cancel();
        setCandidate(null);
        setTicket(null);
        setBusy("");
        setError("");
    }
    async function link(url: string) {
        try { await openUrl(url); } catch (e) { setError(getErrorMessage(e)); }
    }
    async function apply(id: string, app: string, previous: string) {
        setBusy("正在验证应用凭证…");
        setError("");
        setCandidate({ app, previous });
        if (previous && previous !== app && !await confirmDialog({
            title: "更换飞书机器人？", description: `当前应用 ${previous}\n新应用 ${app}\n连接成功后，总管家将使用新应用接收消息。`,
            confirmText: "更换机器人",
        })) {
            if (session.current === id) dismiss();
            return;
        }
        if (session.current !== id) return;
        try {
            await invoke("apply_feishu_registration", { id, expectedApp: previous });
            if (session.current !== id) return;
            dismiss();
            setSecret("");
            setManual(false);
            setChanging(false);
            await refresh();
        } catch (e) {
            if (session.current === id) { setBusy(""); setError(getErrorMessage(e)); }
        }
    }

    async function connect(useManual: boolean) {
        dismiss();
        const id = crypto.randomUUID();
        const previous = status?.app_id || "";
        session.current = id;
        setBusy(useManual ? "正在读取应用配置…" : "正在获取二维码…");
        try {
            if (useManual) {
                await invoke("prepare_existing_feishu_app", { id, appId, secret, international: platform === "lark", owner });
                if (session.current === id) await apply(id, appId.trim(), previous);
                return;
            }
            const code = await invoke<Ticket>("begin_feishu_registration", { id, groupMentions });
            if (session.current !== id) return;
            setTicket(code);
            setBusy("等待飞书确认");
            let interval = code.interval;
            while (session.current === id) {
                await pause(interval);
                if (session.current !== id) return;
                const next = await invoke<Progress>("poll_feishu_registration", { id });
                if (session.current !== id) return;
                if (next.state === "ready") {
                    setTicket(null);
                    await apply(id, next.app_id, previous);
                    return;
                }
                interval = next.interval;
            }
        } catch (e) {
            if (session.current !== id) return;
            dismiss();
            setError(getErrorMessage(e));
        }
    }
    return <div className="min-w-0 space-y-3">
        {status?.configured && <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="min-w-0 space-y-1">
                <p className="break-words text-sm font-medium">{status.bot_name || "机器人连接"}</p>
                {status.status_text && <p className="flex items-center gap-2 text-xs text-muted-foreground">
                    <span aria-hidden className={`size-2 shrink-0 rounded-full ${status.connected ? "bg-emerald-500" : "bg-muted-foreground"}`} />
                    {status.status_text}
                </p>}
                {status.connected && <p className="text-xs text-muted-foreground">{status.messaging_verified ? "消息收发已验证" : "在飞书给总管家发一句「你好」，收到回复后即可验证收发。"}</p>}
                {!status.enabled && <p className="text-sm text-muted-foreground">机器人已保存。请在管家设置中核对允许用户并启用接入。</p>}
                {status.enabled && !status.butler_enabled && <p className="text-sm">机器人已保存，完成管家设置后连接。</p>}
            </div>
            <div className="flex flex-wrap gap-2">
                {status.connected && <Button type="button" size="sm" variant="outline" onClick={() => void openUrl(`https://applink.${company}/client/bot/open?appId=${encodeURIComponent(status.app_id || "")}`)
                    .catch(() => setError(`无法打开对话，请在飞书中搜索「${status.bot_name || "应用名称"}」。`))}>打开机器人对话</Button>}
                {!busy && !candidate && <Button type="button" size="sm" variant="outline" onClick={() => {
                    setChanging(!changing); setManual(false); setSecret(""); setError("");
                }}>{changing ? "收起接入选项" : "更换机器人"}</Button>}
            </div>
        </div>}
        {!status?.configured && status?.status_text && (status.configured !== false || status.last_error) && <p className="text-sm text-muted-foreground">{status.status_text}</p>}
        {(readError || status?.last_error) && <p role="alert" className="whitespace-pre-wrap break-words text-sm text-destructive">{readError || status?.last_error}</p>}
        {readError && <Button type="button" variant="outline" onClick={() => void refresh()}>重新读取状态</Button>}
        {!status?.configured && !manual && !busy && <p className="text-sm text-muted-foreground">用飞书或 Lark 扫码创建机器人，之后就能在私聊里使用总管家。</p>}
        {showSetup && !busy && !manual && !candidate && <label className="flex items-center gap-2 text-sm">
            <Checkbox checked={groupMentions} onCheckedChange={value => setGroupMentions(value === true)} />
            同时接收群内 @ 机器人的消息
        </label>}
        {showSetup && !busy && !candidate && <div className="flex flex-wrap gap-2">
            <Button type="button" disabled={!status} onClick={() => { setManual(false); void connect(false); }}>{status?.configured ? "扫码创建并更换机器人" : "扫码创建机器人"}</Button>
            <Button type="button" variant="outline" disabled={!status} onClick={() => { setManual(!manual); setError(""); }}>{manual ? "收起手动配置" : "使用已有应用"}</Button>
        </div>}
        {ticket && <div className="space-y-2">
            <img className="w-64 max-w-full" alt="飞书创建机器人二维码" src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(ticket.svg)}`} />
            <p className="text-sm">请确认组织和应用权限。{groupMentions ? "接入后扫码人可以私聊或在群内 @ 机器人。" : "接入后仅允许扫码人私聊。"}</p>
            <Button type="button" variant="outline" onClick={() => void link(ticket.url)}>打开授权页面</Button>
        </div>}
        {busy && <p role="status" className="text-sm">{busy}</p>}
        {(busy || candidate) && <div className="flex gap-2">
            {candidate && !busy && <Button type="button" onClick={() => { if (session.current) void apply(session.current, candidate.app, candidate.previous); }}>重试连接</Button>}
            <Button type="button" variant="ghost" onClick={dismiss}>取消接入</Button>
        </div>}
        {showSetup && manual && !busy && !candidate && <div className="grid gap-3 rounded-lg border p-4">
            <Select value={platform} onValueChange={setPlatform}><SelectTrigger aria-label="应用所属平台"><SelectValue /></SelectTrigger>
                <SelectContent><SelectItem value="feishu">飞书</SelectItem><SelectItem value="lark">Lark（国际版）</SelectItem></SelectContent></Select>
            <label className="text-sm">App ID<Input value={appId} onChange={e => setAppId(e.target.value)} placeholder="cli_xxx" /></label>
            <label className="text-sm">App Secret<Input type="password" autoComplete="off" value={secret} onChange={e => setSecret(e.target.value)} /></label>
            {(!status?.configured || status.app_id !== appId.trim()) && <label className="text-sm">允许私聊的用户 Open ID<Input value={owner} onChange={e => setOwner(e.target.value)} placeholder="ou_xxx，留空将仅保存应用" /></label>}
            <Button type="button" disabled={!appId.trim() || !secret.trim()} onClick={() => void connect(true)}>验证并保存</Button>
        </div>}
        {error && <p role="alert" className="text-sm text-destructive">{error}</p>}
        <details className="text-sm text-muted-foreground"><summary className="cursor-pointer">权限、事件与发布</summary>
            <div className="mt-2 space-y-2">
                <p>启用机器人能力。私聊需要 im:message.p2p_msg:readonly 和 im:message:send_as_bot，用于读取私聊和回复文本或卡片。</p>
                <p>用长连接订阅 im.message.receive_v1 和机器人菜单事件 application.bot.menu_v6，在「回调配置」中用长连接订阅 card.action.trigger 以接收卡片作答。</p>
                <p>勾选群内 @ 时会一并申请 im:message.group_at_msg:readonly。已有应用可在开放平台补充权限并发布。若组织要求审批，待发布生效后重连。</p>
                <Button type="button" variant="outline" onClick={() => void link(`https://open.${manual ? (platform === "lark" ? "larksuite.com" : "feishu.cn") : company}/app/${encodeURIComponent((manual ? appId : status?.app_id) || "")}`)}>打开应用管理</Button>
            </div>
        </details>
    </div>;
}
