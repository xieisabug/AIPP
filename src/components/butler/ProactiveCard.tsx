import { useEffect, useState } from "react";
import { toast } from "sonner";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "@/components/ui/button";
import MessagePreviewToolCall from "@/components/mcp-tool-components/MessagePreviewToolCall";
import { accept, changeItem, showConversation, type Confirmation, type Delivery, type ProactiveSource } from "./proactiveApi";

interface CardItem {
    revision: number;
    title: string;
    reason?: string | null;
    sources?: ProactiveSource[];
}

interface CardRecord extends CardItem {
    item: number;
    delivery?: number;
    state: string;
    status: string;
    sent?: boolean;
}

export default function ProactiveCard({ data, conversation, message, grouped }: { data: Delivery; conversation: number; message: number; grouped?: boolean }) {
    const [local, setLocal] = useState(false);
    const [confirmation, setConfirmation] = useState<Confirmation>();
    const [busy, setBusy] = useState(false);
    const [receipt, setReceipt] = useState("");
    const [showBrief, setShowBrief] = useState(false);
    const [showSources, setShowSources] = useState(false);
    const [showPlan, setShowPlan] = useState(false);
    const [draft, setDraft] = useState<string>();
    const [draftAssistant, setDraftAssistant] = useState<number>();
    const [item, setItem] = useState<CardItem>();
    useEffect(() => {
        let live = true;
        void invoke<CardRecord | null>("get_butler_proactive_card",
            { uuid: data.uuid, conversation, message }).then(async row => {
            if (!live) return;
            if (!row || row.item !== data.item || row.delivery !== data.delivery) { setReceipt("此提醒可在发出它的设备上管理"); return; }
            setLocal(true);
            setItem({ revision: row.revision, title: row.title, reason: row.reason?.trim(), sources: row.sources });
            setShowPlan(row.revision !== data.revision);
            if (row.state === "dismissed" || row.status === "cancelled") { setReceipt("已停止跟进"); return; }
            if (row.state === "done" && data.kind === "proposal" && !row.sent) { setReceipt("已标记为已解决"); return; }
            if (row.status === "acknowledged" || (row.state === "done" && data.kind !== "proposal")) { setReceipt("已确认本次提醒"); return; }
            if (row.status === "queued") { setReceipt("已推迟提醒"); return; }
            if (data.kind === "proposal") {
                const reply = await accept(data.item, data.revision);
                if (live) setConfirmation(reply);
            }
        }).catch(error => { if (live) setReceipt(String(error)); });
        return () => { live = false; };
    }, [data.item, data.kind, data.revision, data.uuid, data.delivery, conversation, message]);
    useEffect(() => {
        if (confirmation?.status !== "pending") return;
        let live=true;
        const poll=window.setInterval(() => {
            void accept(data.item,data.revision).then(result => {
                if (live) setConfirmation(result);
            }).catch(error => { if(live) setReceipt(String(error)); });
        },3000);
        return () => {live=false;window.clearInterval(poll);};
    }, [confirmation?.status,data.item,data.revision]);
    async function act(action: string) {
        setBusy(true);
        try {
            if (action === "edit" && draft !== undefined && confirmation?.revision) {
                const nextOwner = draftAssistant !== undefined && draftAssistant !== confirmation.assistant
                    ? draftAssistant
                    : undefined;
                await changeItem(data.item, confirmation.revision, "edit_proposal", undefined, draft, undefined, nextOwner);
                setConfirmation(await accept(data.item, confirmation.revision));
                setShowPlan(true);
                setDraft(undefined);
                setDraftAssistant(undefined);
            } else if (action === "accept" && confirmation?.assistant && confirmation.revision) {
                const reply = await accept(data.item, confirmation.revision, confirmation.assistant, confirmation.instruction);
                setConfirmation(reply);
                if (reply.status === "sent" && reply.conversation) showConversation(reply.conversation, reply.message);
            } else {
                await changeItem(data.item, confirmation?.revision ?? item?.revision ?? data.revision, action, data.delivery);
                setReceipt(
                    action === "dismiss"
                        ? "已停止跟进"
                        : action === "resolve"
                            ? "已标记为已解决"
                            : "已确认本次提醒",
                );
            }
        } catch (error) { toast.error(String(error)); }
        finally { setBusy(false); }
    }
    const sources = (item?.sources ?? []).filter(s => s.conversation > 0 && s.position > 0);
    const hasMultiSources = sources.length > 1;
    // 详情优先展开简报；有多条原始依据时展开依据列表；没有简报时跳回触发它的原话。
    const proposal = data.kind === "proposal";
    const detail = !local ? undefined : data.brief
        ? { label: showBrief ? "收起详情" : "查看详情", run: () => setShowBrief(!showBrief) }
        : hasMultiSources
            ? { label: showSources ? "收起依据" : `查看依据（${sources.length}）`, run: () => setShowSources(!showSources) }
            : data.position > 0
                ? { label: proposal ? "查看相关对话" : "查看详情", run: () => showConversation(data.source, data.position) }
                : undefined;
    // 老卡片可能只留下了执行指令。没有解释时仍直接展示指令供用户核对。
    const reason = proposal && !data.includes_reason ? item?.reason : undefined;
    const canCollapse = Boolean(reason || data.includes_reason);
    const expanded = showPlan || !canCollapse;
    const small = "h-6 px-2 text-xs";
    const detailButton = detail && <Button size="sm" variant="ghost" className={small} onClick={detail.run}>{detail.label}</Button>;
    if (draft !== undefined && confirmation?.status === "confirm") {
        const candidates = confirmation.candidates ?? [];
        return <div className="mt-2 space-y-2 border-t pt-2 text-xs [overflow-wrap:anywhere]">
            <div className="flex flex-wrap items-center gap-2">
                <span>{confirmation.redirected ? "原联系人不可用，改由" : "交给"}</span>
                {candidates.length > 1 ? (
                    <select
                        aria-label="目标助手"
                        className="h-7 rounded-md border bg-background px-2 text-xs"
                        disabled={busy}
                        value={draftAssistant ?? confirmation.assistant ?? ""}
                        onChange={e => setDraftAssistant(Number(e.target.value))}
                    >
                        {candidates.map(c => (
                            <option key={c.id} value={c.id}>{c.name}</option>
                        ))}
                    </select>
                ) : (
                    <span>{confirmation.name}</span>
                )}
                <span>执行</span>
            </div>
            <textarea aria-label="待执行指令" className="block min-h-20 w-full rounded-md border bg-background p-2 text-sm"
                value={draft} disabled={busy} onChange={e => setDraft(e.target.value)} />
            <div className="flex gap-2">
                <Button size="sm" disabled={busy || !draft.trim()} onClick={() => void act("edit")}>保存并核对</Button>
                <Button size="sm" variant="ghost" disabled={busy} onClick={() => { setDraft(undefined); setDraftAssistant(undefined); }}>取消</Button>
            </div>
        </div>;
    }
    return <div className="mt-2 space-y-2 border-t pt-2 text-xs [overflow-wrap:anywhere]">
        {grouped && item?.title && <p className="font-medium">{item.title}</p>}
        {reason && <p className="whitespace-pre-wrap text-sm leading-relaxed">{reason}</p>}
        {showBrief && data.brief && <MessagePreviewToolCall conversationId={conversation} parameters={JSON.stringify({ message_id: data.brief, title: "预研简报" })} />}
        {showSources && hasMultiSources && (
            <ul className="space-y-1 rounded-md bg-muted/40 p-2">
                {sources.map((s, idx) => (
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
        )}
        {!receipt && confirmation?.status === "confirm" && <>
            <div className="flex flex-wrap items-center gap-x-2">
                <span>{confirmation.redirected ? "原联系人不可用，改由" : "交给"} {confirmation.name} 执行</span>
                {detailButton}
                {data.brief && hasMultiSources && (
                    <Button size="sm" variant="ghost" className={small} onClick={() => setShowSources(!showSources)}>
                        {showSources ? "收起依据" : `相关依据（${sources.length}）`}
                    </Button>
                )}
                {canCollapse && expanded && <Button size="sm" variant="ghost" className={small} aria-expanded onClick={() => setShowPlan(false)}>收起执行方案</Button>}
            </div>
            {expanded && <p className="whitespace-pre-wrap leading-relaxed">{confirmation.instruction}</p>}
        </>}
        {receipt || confirmation?.status === "sent" || confirmation?.status === "pending"
            ? <div className="flex flex-wrap items-center gap-1">
                <p role="status" className="text-muted-foreground">{receipt || (confirmation?.status === "sent" ? "已派发" : "等待目标会话空闲")}</p>
                {detailButton}
            </div>
            : local && <div className="flex flex-wrap items-center gap-1">
                {proposal ? <>
                    {expanded
                        ? <Button key="accept" size="sm" className={small} disabled={busy || !confirmation} onClick={() => void act("accept")}>采纳并执行</Button>
                        : <Button key="preview" size="sm" className={small} disabled={busy || !confirmation} aria-expanded={false} onClick={() => setShowPlan(true)}>查看执行方案</Button>}
                    <Button size="sm" variant="ghost" className={small} disabled={busy || !confirmation} onClick={() => {
                        setDraft(confirmation?.instruction);
                        setDraftAssistant(confirmation?.assistant);
                    }}>改一下再发</Button>
                    <Button size="sm" variant="ghost" className={small} disabled={busy} onClick={() => void act("resolve")}>已解决</Button>
                    <Button size="sm" variant="ghost" className={small} disabled={busy} onClick={() => void act("dismiss")}>暂不需要</Button></>
                    : <Button size="sm" variant="outline" className={small} disabled={busy} onClick={() => void act("done")}>知道了</Button>}
                {!proposal && detailButton}
            </div>}
    </div>;
}
