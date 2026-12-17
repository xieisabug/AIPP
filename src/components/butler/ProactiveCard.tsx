import { useEffect, useState } from "react";
import { toast } from "sonner";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "@/components/ui/button";
import MessagePreviewToolCall from "@/components/mcp-tool-components/MessagePreviewToolCall";
import { accept, changeItem, showConversation, type Confirmation, type Delivery } from "./proactiveApi";

interface CardItem {
    revision: number;
    title: string;
    reason?: string | null;
}

interface CardRecord extends CardItem {
    item: number;
    delivery?: number;
    state: string;
    status: string;
}

export default function ProactiveCard({ data, conversation, message, grouped }: { data: Delivery; conversation: number; message: number; grouped?: boolean }) {
    const [local, setLocal] = useState(false);
    const [confirmation, setConfirmation] = useState<Confirmation>();
    const [busy, setBusy] = useState(false);
    const [receipt, setReceipt] = useState("");
    const [showBrief, setShowBrief] = useState(false);
    const [showPlan, setShowPlan] = useState(false);
    const [draft, setDraft] = useState<string>();
    const [item, setItem] = useState<CardItem>();
    useEffect(() => {
        let live = true;
        void invoke<CardRecord | null>("get_butler_proactive_card",
            { uuid: data.uuid, conversation, message }).then(async row => {
            if (!live) return;
            if (!row || row.item !== data.item || row.delivery !== data.delivery) { setReceipt("此提醒可在发出它的设备上管理"); return; }
            setLocal(true);
            setItem({ revision: row.revision, title: row.title, reason: row.reason?.trim() });
            setShowPlan(row.revision !== data.revision);
            if (row.state === "dismissed" || row.status === "cancelled") { setReceipt("已停止跟进"); return; }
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
                await changeItem(data.item, confirmation.revision, "edit_proposal", undefined, draft);
                setConfirmation(await accept(data.item, confirmation.revision));
                setShowPlan(true);
                setDraft(undefined);
            } else if (action === "accept" && confirmation?.assistant && confirmation.revision) {
                const reply = await accept(data.item, confirmation.revision, confirmation.assistant, confirmation.instruction);
                setConfirmation(reply);
                if (reply.status === "sent" && reply.conversation) showConversation(reply.conversation, reply.message);
            } else {
                await changeItem(data.item, confirmation?.revision ?? item?.revision ?? data.revision, action, data.delivery);
                setReceipt(action === "dismiss" ? "已停止跟进" : "已确认本次提醒");
            }
        } catch (error) { toast.error(String(error)); }
        finally { setBusy(false); }
    }
    // 详情优先展开简报；没有简报时跳回触发它的原话。
    const proposal = data.kind === "proposal";
    const detail = !local ? undefined : data.brief
        ? { label: showBrief ? "收起详情" : "查看详情", run: () => setShowBrief(!showBrief) }
        : data.position > 0 ? { label: proposal ? "查看相关对话" : "查看详情", run: () => showConversation(data.source, data.position) } : undefined;
    // 老卡片可能只留下了执行指令。没有解释时仍直接展示指令供用户核对。
    const reason = proposal && !data.includes_reason ? item?.reason : undefined;
    const canCollapse = Boolean(reason || data.includes_reason);
    const expanded = showPlan || !canCollapse;
    const small = "h-6 px-2 text-xs";
    const detailButton = detail && <Button size="sm" variant="ghost" className={small} onClick={detail.run}>{detail.label}</Button>;
    if (draft !== undefined && confirmation?.status === "confirm") {
        return <div className="mt-2 space-y-2 border-t pt-2 text-xs [overflow-wrap:anywhere]">
            <p>{confirmation.redirected ? "原联系人不可用，改由" : "交给"} {confirmation.name} 执行</p>
            <textarea aria-label="待执行指令" className="block min-h-20 w-full rounded-md border bg-background p-2 text-sm"
                value={draft} disabled={busy} onChange={e => setDraft(e.target.value)} />
            <div className="flex gap-2">
                <Button size="sm" disabled={busy || !draft.trim()} onClick={() => void act("edit")}>保存并核对</Button>
                <Button size="sm" variant="ghost" disabled={busy} onClick={() => setDraft(undefined)}>取消</Button>
            </div>
        </div>;
    }
    return <div className="mt-2 space-y-2 border-t pt-2 text-xs [overflow-wrap:anywhere]">
        {grouped && item?.title && <p className="font-medium">{item.title}</p>}
        {reason && <p className="whitespace-pre-wrap text-sm leading-relaxed">{reason}</p>}
        {showBrief && data.brief && <MessagePreviewToolCall conversationId={conversation} parameters={JSON.stringify({ message_id: data.brief, title: "预研简报" })} />}
        {!receipt && confirmation?.status === "confirm" && <>
            <div className="flex flex-wrap items-center gap-x-2">
                <span>{confirmation.redirected ? "原联系人不可用，改由" : "交给"} {confirmation.name} 执行</span>
                {detailButton}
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
                    <Button size="sm" variant="ghost" className={small} disabled={busy || !confirmation} onClick={() => setDraft(confirmation?.instruction)}>改一下再发</Button>
                    <Button size="sm" variant="ghost" className={small} disabled={busy} onClick={() => void act("dismiss")}>暂不需要</Button></>
                    : <Button size="sm" variant="outline" className={small} disabled={busy} onClick={() => void act("done")}>知道了</Button>}
                {!proposal && detailButton}
            </div>}
    </div>;
}
