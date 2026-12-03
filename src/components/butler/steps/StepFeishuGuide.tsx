import { useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Check, ChevronRight, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Checkbox } from "@/components/ui/checkbox";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { confirmDialog } from "@/components/common/ConfirmHost";
import { useFeishuRuntimeStatus } from "@/hooks/useFeishuRuntimeStatus";
import { getErrorMessage } from "@/utils/error";

interface Ticket { url: string; svg: string; interval: number }
type Progress = { state: "waiting"; interval: number } | { state: "ready"; app_id: string; owner_known: boolean };
const pause = (seconds: number) => new Promise(resolve => setTimeout(resolve, seconds * 1000));

/** 开放平台应用管理页。international 为 Lark（国际版）。 */
export function feishuAppConsoleUrl(appId: string, international: boolean) {
    return `https://open.${international ? "larksuite.com" : "feishu.cn"}/app/${encodeURIComponent(appId)}`;
}

/** 接入已有应用或排查收不到消息时才需要看的开放平台配置清单。 */
export function FeishuPermissionNotes({ consoleUrl, onOpenError }: { consoleUrl: string; onOpenError?: (message: string) => void }) {
    const items: [string, ReactNode][] = [
        ["私聊收发", <>权限 <code>im:message.p2p_msg:readonly</code>、<code>im:message:send_as_bot</code></>],
        ["事件（长连接）", <><code>im.message.receive_v1</code>、菜单 <code>application.bot.menu_v6</code></>],
        ["卡片作答（长连接回调）", <code>card.action.trigger</code>],
        ["群内 @ 机器人", <code>im:message.group_at_msg:readonly</code>],
        ["对接管家群（不用 @）", <code>im:message.group_msg</code>],
        ["下载群消息附件（按需）", <code>im:message.history:readonly</code>],
        ["桌面「同步到飞书」建群（可选）", <code>im:chat:create</code>],
    ];
    return <div className="space-y-2 text-xs text-muted-foreground">
        <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1">
            {items.map(([label, value]) => <div key={label} className="contents">
                <dt className="text-foreground">{label}</dt>
                <dd className="min-w-0 break-words">{value}</dd>
            </div>)}
        </dl>
        <p>改完需在开放平台发布版本；组织要求审批的，审批通过后点「重连」。首次扫码包含私聊、卡片和群内 @ 权限。绑定管家群时按需补充权限。</p>
        <Button type="button" size="sm" variant="outline" onClick={() => void openUrl(consoleUrl).catch(e => onOpenError?.(getErrorMessage(e)))}>
            打开开放平台
        </Button>
    </div>;
}

type StepState = "done" | "active" | "todo" | "error";

function SetupStep({ index, state, title, detail, last, children }: {
    index: number; state: StepState; title: ReactNode; detail?: ReactNode; last?: boolean; children?: ReactNode;
}) {
    const marker = {
        done: "bg-primary text-primary-foreground",
        active: "border border-primary text-primary",
        todo: "border border-border text-muted-foreground",
        error: "border border-destructive text-destructive",
    }[state];
    return <li className="flex gap-3" data-state={state}>
        <div className="flex flex-col items-center">
            <span aria-hidden className={`flex size-6 shrink-0 items-center justify-center rounded-full text-xs font-medium ${marker}`}>
                {state === "done" ? <Check className="size-3.5" /> : state === "error" ? <X className="size-3.5" /> : index}
            </span>
            {!last && <span aria-hidden className="mt-1 w-px flex-1 bg-border" />}
        </div>
        <div className={`min-w-0 flex-1 space-y-2 pt-0.5 ${last ? "" : "pb-5"}`}>
            <div className="space-y-0.5">
                <p className={`text-sm font-medium ${state === "todo" ? "text-muted-foreground" : ""}`}>{title}</p>
                {detail && <div className="text-xs text-muted-foreground">{detail}</div>}
            </div>
            {children}
        </div>
    </li>;
}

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
    const [confirming, setConfirming] = useState(false);
    const [accountError, setAccountError] = useState("");
    useEffect(() => setAccountError(""), [status?.app_id, status?.verified_user?.open_id]);
    async function confirmAccount() {
        if (!status?.app_id || !status.verified_user || confirming) return;
        setConfirming(true);
        setAccountError("");
        try {
            await invoke("confirm_feishu_group_user", { appId: status.app_id, openId: status.verified_user.open_id });
        } catch (e) {
            setAccountError(getErrorMessage(e));
        } finally {
            await refresh();
            setConfirming(false);
        }
    }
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

    const inFlight = Boolean(busy || candidate);
    const errorText = error && <p role="alert" className="whitespace-pre-wrap break-words text-sm text-destructive">{error}</p>;

    // 第 1 步进行中：扫码 / 手动填写 / 等待确认，同一时间只出现一种。
    const setupBody = <div className="space-y-3">
        {ticket && <div className="flex w-fit max-w-full flex-wrap items-start gap-4 rounded-lg border p-4">
            <img className="size-40 shrink-0 rounded-md bg-white p-1" alt="飞书创建机器人二维码" src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(ticket.svg)}`} />
            <div className="min-w-0 flex-1 space-y-1">
                <p className="text-sm font-medium">用飞书扫一扫</p>
                <p className="text-xs text-muted-foreground">
                    在手机上确认组织和权限，完成后这里会自动继续。{groupMentions ? "创建后可私聊，也可在未绑定群里 @ 机器人。" : "创建后可私聊，之后可在设置中开启群内 @ 回复。"}
                </p>
                <Button type="button" variant="link" size="sm" className="h-auto px-0" onClick={() => void link(ticket.url)}>无法扫码？在浏览器中打开</Button>
                {busy && <p role="status" className="pt-2 text-sm">{busy}</p>}
                <Button type="button" variant="outline" size="sm" onClick={dismiss}>取消接入</Button>
            </div>
        </div>}
        {busy && !ticket && <p role="status" className="text-sm text-muted-foreground">{busy}</p>}
        {inFlight && !ticket && <div className="flex flex-wrap gap-2">
            {candidate && !busy && <Button type="button" onClick={() => { if (session.current) void apply(session.current, candidate.app, candidate.previous); }}>重试连接</Button>}
            <Button type="button" variant="outline" onClick={dismiss}>取消接入</Button>
        </div>}
        {!inFlight && !manual && <>
            <div className="flex flex-wrap gap-2">
                <Button type="button" disabled={!status} onClick={() => void connect(false)}>{status?.configured ? "扫码创建新机器人" : "扫码创建机器人"}</Button>
                {changing && <Button type="button" variant="outline" onClick={() => { setChanging(false); setError(""); }}>取消更换</Button>}
            </div>
            <label className="flex w-fit items-center gap-2 text-sm text-muted-foreground">
                <Checkbox checked={groupMentions} onCheckedChange={value => setGroupMentions(value === true)} />
                在未绑定的群里，@ 机器人时回复
            </label>
        </>}
        {!inFlight && manual && <div className="grid gap-3 rounded-lg border p-4">
            <div className="space-y-0.5">
                <p className="text-sm font-medium">使用已有应用</p>
                <p className="text-xs text-muted-foreground">在飞书开放平台打开应用的「凭证与基础信息」，复制 App ID 和 App Secret。</p>
            </div>
            <label className="grid gap-1.5 text-sm">所属平台
                <Select value={platform} onValueChange={setPlatform}><SelectTrigger aria-label="应用所属平台" className="w-48"><SelectValue /></SelectTrigger>
                    <SelectContent><SelectItem value="feishu">飞书</SelectItem><SelectItem value="lark">Lark（国际版）</SelectItem></SelectContent></Select>
            </label>
            <label className="grid gap-1.5 text-sm">App ID<Input value={appId} onChange={e => setAppId(e.target.value)} placeholder="cli_ 开头" /></label>
            <label className="grid gap-1.5 text-sm">App Secret<Input type="password" autoComplete="off" value={secret} onChange={e => setSecret(e.target.value)} /></label>
            {(!status?.configured || status.app_id !== appId.trim()) && <label className="grid gap-1.5 text-sm">
                <span>你的 Open ID <span className="text-muted-foreground">（可选）</span></span>
                <Input value={owner} onChange={e => setOwner(e.target.value)} placeholder="ou_ 开头" />
                <span className="text-xs text-muted-foreground">可以留空。连接后给机器人发私聊，再回到这里确认账号。</span>
            </label>}
            <Collapsible>
                <CollapsibleTrigger className="group flex items-center gap-1 text-xs text-muted-foreground hover:text-foreground">
                    <ChevronRight className="size-3.5 transition-transform group-data-[state=open]:rotate-90" />
                    应用需要开通的权限与事件
                </CollapsibleTrigger>
                <CollapsibleContent className="pt-2">
                    <FeishuPermissionNotes consoleUrl={feishuAppConsoleUrl(appId.trim(), platform === "lark")} onOpenError={setError} />
                </CollapsibleContent>
            </Collapsible>
            <div className="flex flex-wrap gap-2">
                <Button type="button" disabled={!appId.trim() || !secret.trim()} onClick={() => void connect(true)}>验证并保存</Button>
                <Button type="button" variant="ghost" onClick={() => { setManual(false); setError(""); }}>返回扫码</Button>
            </div>
        </div>}
        {errorText}
    </div>;


    let connectionStep: { state: StepState; title: ReactNode; detail: ReactNode };
    if (showSetup) {
        const detail = status?.status_text && (status.configured !== false || status.last_error)
            ? status.status_text : "创建后自动连接，无需其他操作。";
        connectionStep = { state: "todo", title: "连接飞书", detail };
    } else if (!status?.enabled) {
        connectionStep = { state: "active", title: "接入未启用", detail: "在「接入设置」中启用后开始连接。" };
    } else if (!status.butler_enabled) {
        connectionStep = { state: "active", title: "等待总管家启用", detail: "启用总管家模式后会自动连接。" };
    } else if (status.connected) {
        connectionStep = { state: "done", title: "已连接飞书", detail: status.last_event_at ? `最近消息：${status.last_event_at}` : undefined };
    } else {
        connectionStep = { state: status.last_error ? "error" : "active", title: "连接飞书", detail: status.status_text };
    }
    const consoleUrl = feishuAppConsoleUrl(status?.app_id || "", company === "larksuite.com");
    const connected = !showSetup && Boolean(status?.connected);
    const verified = !showSetup && Boolean(status?.messaging_verified);
    const account = verified && !status?.group_user_configured ? status?.verified_user : null;
    const needsMessage = verified && status?.group_user_configured === false && !account;

    return <div className="min-w-0 space-y-3">
        {readError && <div className="space-y-2">
            <p role="alert" className="whitespace-pre-wrap break-words text-sm text-destructive">{readError}</p>
            <Button type="button" variant="outline" size="sm" onClick={() => void refresh()}>重新读取状态</Button>
        </div>}
        <ol className="space-y-0">
            <SetupStep
                index={1}
                state={showSetup ? "active" : "done"}
                title={showSetup ? (changing ? "更换机器人" : "扫码创建机器人") : (status?.bot_name || "机器人已创建")}
                detail={showSetup
                    ? (manual ? undefined : "用飞书或 Lark 扫码，在手机上确认即可，不用填写任何信息。")
                    : <span className="flex flex-wrap items-center gap-x-2">
                        机器人已创建
                        {!inFlight && <Button type="button" variant="link" size="sm" className="h-auto px-0 text-xs" onClick={() => {
                            setChanging(true); setManual(false); setSecret(""); setError("");
                        }}>更换</Button>}
                    </span>}
            >
                {showSetup ? setupBody : errorText}
            </SetupStep>
            <SetupStep index={2} state={connectionStep.state} title={connectionStep.title} detail={connectionStep.detail}>
                {status?.last_error && <div className="space-y-1">
                    <p role="alert" className="whitespace-pre-wrap break-words text-xs text-destructive">{status.last_error}</p>
                    {status.configured && <Button type="button" variant="link" size="sm" className="h-auto px-0 text-xs" onClick={() => void link(consoleUrl)}>
                        去开放平台检查权限与发布状态
                    </Button>}
                </div>}
            </SetupStep>
            <SetupStep
                index={3}
                last
                state={verified ? "done" : connected ? "active" : "todo"}
                title={verified ? "消息收发已验证" : "给机器人发一句「你好」"}
                detail={!showSetup && status?.allow_p2p === false && (!verified || needsMessage)
                    ? "请先在接入设置中开启私聊并保存。"
                    : needsMessage ? "旧版验证记录未能匹配到唯一账号。再发一条私聊，收到回复后可在这里确认。"
                    : verified ? (status?.group_user_configured ? "已设置群同步账号。" : undefined)
                    : status?.pairing_only ? "给机器人发一条私聊，它会回复账号尾号。回到这里确认后就能使用助手。"
                    : "在飞书里打开机器人对话发消息，收到回复即完成验证。"}
            >
                {account && <div className="space-y-2">
                    <p className="text-xs text-muted-foreground">验证私聊的账号尾号为 <strong className="text-foreground">{account.open_id.slice(-6)}</strong>，回复时间为 {new Date(account.verified_at.replace(" ", "T") + "Z").toLocaleString()}。确认后，这个账号可以在对接群中使用助手，私聊也将仅对允许的用户开放。</p>
                    <Button type="button" size="sm" disabled={confirming} onClick={() => void confirmAccount()}>
                        {confirming ? "正在保存…" : "允许这个账号使用群同步"}
                    </Button>
                </div>}
                {accountError && <p role="alert" className="text-xs text-destructive">{accountError}</p>}
                {connected && status?.allow_p2p !== false && <Button type="button" size="sm" variant={verified ? "outline" : "default"} onClick={() => void openUrl(`https://applink.${company}/client/bot/open?appId=${encodeURIComponent(status?.app_id || "")}`)
                    .catch(() => setError(`无法打开对话，请在飞书中搜索「${status?.bot_name || "应用名称"}」。`))}>打开机器人对话</Button>}
            </SetupStep>
        </ol>
        {showSetup && !manual && !inFlight && <p className="border-t pt-3 text-xs text-muted-foreground">
            已有飞书应用？
            <Button type="button" variant="link" size="sm" className="h-auto px-1 text-xs" disabled={!status} onClick={() => { setManual(true); setError(""); }}>使用已有应用</Button>
        </p>}
    </div>;
}
