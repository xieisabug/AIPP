import { toolDecisionLabel } from "@/utils/toolOutcome";
import { useCallback, useEffect, useLayoutEffect, useMemo, useState, type ReactNode } from "react";
import { ChevronDown, ChevronUp, ListTree, LoaderCircle, X } from "lucide-react";
import { useAntiLeakage } from "@/contexts/AntiLeakageContext";
import type { MCPToolCallUpdateEvent, QueuedConversationMessage } from "@/data/Conversation";
import { useDisplayConfig } from "@/hooks/useDisplayConfig";
import { extractMcpToolCalls } from "@/hooks/useMcpToolCallProcessor";
import { useIsToolCallHeld } from "@/hooks/useApprovalAttention";
import { useToolReview, type ToolReviewView } from "@/hooks/toolReviewStore";
import type { ConversationFooterState, InlineInteractionItem } from "../ConversationUI";
import { HeldToolCallCard } from "../butler/ButlerHeldToolCalls";
import { isHiddenAgentActivity } from "../conversation/AgentActivityList";
import { isAskDelivery } from "./AskPresentationContext";
import McpToolCall, { useToolErrorContinueEnabled } from "../McpToolCall";
import { AskTasks } from "./AskTasks";
import { AskProcess, callLabel } from "./AskProcess";
import "./ask.css";

interface Props extends ConversationFooterState {
    conversationId: string;
    tasks: InlineInteractionItem[];
    children: ReactNode;
    regenerateButton?: ReactNode;
}

type PendingReview = { visible: boolean; review: ToolReviewView | null };

function WatchCall({ call, report }: { call: MCPToolCallUpdateEvent; report: (id: number, value?: PendingReview) => void }) {
    const id = call.call_id;
    const visible = useIsToolCallHeld(call.conversation_id, id);
    const review = useToolReview(id);
    useLayoutEffect(() => {
        report(id, { visible, review });
        return () => report(id);
    }, [id, review, visible, report]);
    return null;
}

function Queue({ queue, promote, cancelQueued, sendNow, running }: Props) {
    return <div className="divide-y">{queue.map((item, index) => {
        const interrupt = item.queue_kind === "interrupt";
        const time = new Date(item.created_time).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
        return <div key={item.id} className="flex flex-wrap items-center gap-3 py-3 text-xs">
            <span className="flex-1">第 {index + 1} 条 · {time}
                {attachmentCount(item)}{item.status === "paused" && " · 已暂停"}</span>
            {item.status === "dispatching" ? "正在发送" : <>
                {!running && <button onClick={() => sendNow(item.id)}>立即发送</button>}
                {interrupt ? <button onClick={() => void cancelQueued(item.id)}>取消插队</button>
                    : running && <button onClick={() => promote(item.id)}>插队</button>}
            </>}
        </div>;
    })}</div>;
}

function attachmentCount(item: QueuedConversationMessage) {
    try {
        const count = JSON.parse(item.request_json).attachment_list?.length;
        return count ? ` · ${count} 个附件` : "";
    } catch { return ""; }
}

function ThinkingTime({ started }: { started?: Date | null }) {
    const [now, setNow] = useState(Date.now);
    useEffect(() => {
        const timer = window.setInterval(() => setNow(Date.now()), 1000);
        return () => window.clearInterval(timer);
    }, []);
    const seconds = Math.floor((now - new Date(started ?? now).getTime()) / 1000);
    return <>正在思考{seconds > 0 && ` · ${seconds} 秒`}</>;
}

export function AskWorkspace(props: Props) {
    const { tasks, turn, calls, activities, streams, messages, conversationId, assistantName,
        running, creating, children, outcome, hasDelivery, queue, regenerate } = props;
    const [page, setPage] = useState<"process" | "queue" | null>(null);
    const [folded, fold] = useState(false);
    const [manual, intervene] = useState<number>();
    const [continued, setContinued] = useState(new Set<number>());
    const [reviews, setReviews] = useState(new Map<number, PendingReview>());
    const report = useCallback((id: number, value?: PendingReview) => {
        setReviews(prev => {
            const next = new Map(prev);
            if (value) next.set(id, value);
            else next.delete(id);
            return next;
        });
    }, []);
    const autoContinue = useToolErrorContinueEnabled();
    const { enabled, isRevealed } = useAntiLeakage();
    const masked = enabled && !isRevealed;
    const { isShowThinking } = useDisplayConfig();
    const rows = turn?.rows ?? [];
    const { tools, native, content, generatingTool } = useMemo(() => {
        const ids = new Set(rows.map(row => row.id));
        const refs = new Set<number>();
        let content = hasDelivery;
        let generatingTool = false;
        for (const row of rows) {
            const text = streams.get(row.id)?.content ?? row.content ?? "";
            const markers = /mcp_tool_call/i.test(text) ? extractMcpToolCalls(text) : [];
            let end = 0;
            let body = "";
            for (const marker of markers) {
                body += text.slice(end, marker.start);
                end = marker.end;
                const { call_id, tool_name, isStreaming, status } = marker.data;
                if (call_id) refs.add(call_id);
                if (isStreaming) generatingTool = true;
                const currentStatus = calls.get(call_id ?? 0)?.status ?? status;
                const delivery = isAskDelivery(tool_name) && currentStatus !== "failed" && currentStatus !== "pending";
                if (row.message_type !== "reasoning" && (delivery
                    || (status === "failed" && !call_id))) content = true;
            }
            body += text.slice(end);
            if (row.message_type !== "reasoning" && (body.trim() || row.attachment_list?.length)) content = true;
        }
        const tools = [...calls.values()].filter(call => call.conversation_id === Number(conversationId)
            && (call.status === "pending" || call.status === "executing"
                || ids.has(call.message_id ?? 0) || refs.has(call.call_id)));
        const native = [...activities.values()].filter(a => ids.has(a.response_message_id) && !isHiddenAgentActivity(a));
        return { tools, native, content, generatingTool };
    }, [activities, calls, conversationId, hasDelivery, rows, streams]);
    const pending = tools.filter(call => call.status === "pending");
    const requests = [...tasks];
    const toolCard = (call: MCPToolCallUpdateEvent) =>
        <McpToolCall callId={call.call_id} conversationId={call.conversation_id} messageId={call.message_id}
            mcpToolCallStates={calls} status={call.status} manualReview={manual === call.call_id}
            onFailureContinued={call.status === "failed"
                ? id => setContinued(previous => new Set(previous).add(id)) : undefined} />;
    for (const call of pending) {
        const state = reviews.get(call.call_id);
        if (state?.visible) requests.push({
            key: "call-" + call.call_id, label: "工具审批",
            content: <HeldToolCallCard call={call} review={state.review}
                showParameters={state.review?.phase === "done" && state.review.verdict === "risky"} />,
        });
        else if (manual === call.call_id && state?.review?.phase === "reviewing") {
            requests.push({ key: "review-" + call.call_id, label: "手动审核", content: toolCard(call) });
        }
    }
    if (!autoContinue && outcome !== "cancelled") {
        for (const call of tools) {
            if (call.status !== "failed" || toolDecisionLabel(call.error) || continued.has(call.call_id) || !call.message_id) continue;
            if (messages.some(row => row.id > call.message_id! && row.content.trim())) continue;
            requests.push({ key: "failure-" + call.call_id, label: "工具执行失败", content: toolCard(call) });
        }
    }
    const waiting = requests.length > 0;
    const busyTool = tools.find(call => call.status === "executing") ?? pending[0];
    const busyAgent = native.find(a => a.status === "executing" || a.status === "pending");
    const busy = running || creating || Boolean(busyTool);
    const last = rows.at(-1);
    const reasoning = last?.message_type === "reasoning" ? last : undefined;
    const thinking = busyAgent?.kind === "reasoning" || (reasoning
        && !reasoning.finish_time && !streams.get(reasoning.id)?.is_done);
    const failed = tools.filter(call => call.status === "failed" && !toolDecisionLabel(call.error));
    const lastTool = tools.at(-1);
    const lastDecision = lastTool?.status === "failed" ? toolDecisionLabel(lastTool.error) : undefined;
    const hasProcess = tools.length > 0 || native.some(a => a.kind !== "reasoning" || isShowThinking)
        || (isShowThinking && rows.some(row => row.message_type === "reasoning"));
    const status = () => {
        if (waiting) return "本轮过程";
        if (busyTool) {
            if (reviews.get(busyTool.call_id)?.review?.phase === "reviewing") return "正在审核工具";
            const done = tools.filter(call => call.status === "success").length;
            return (busyTool.status === "pending" ? "准备执行 " : "正在执行 ") + callLabel(busyTool, masked)
                + (done ? ` · 已完成 ${done} 项` : "");
        }
        if (busy && generatingTool) return "正在准备工具参数";
        if (busy && thinking) return <ThinkingTime started={busyAgent?.started_at
            ? new Date(busyAgent.started_at) : reasoning?.start_time ?? reasoning?.created_time} />;
        if (busy && busyAgent) return masked ? "正在执行" : busyAgent.title || "正在执行";
        if (failed.length) return busy && autoContinue ? "工具失败，正在继续" : `本轮过程 · ${failed.length} 项失败`;
        if (!busy && lastDecision) return "本轮过程 · " + lastDecision;
        if (!busy) return "本轮过程";
        return content ? "正在回答" : "正在等待回复";
    };

    const toggle = (target: "process" | "queue") => {
        if (page !== target && waiting) fold(true);
        setPage(page === target ? null : target);
    };
    useLayoutEffect(() => { setPage(null); }, [turn?.questionId]);
    useLayoutEffect(() => {
        if (!waiting) fold(false);
        if (waiting) setPage(null);
    }, [waiting]);
    useLayoutEffect(() => {
        if ((page === "queue" && !queue.length) || (page === "process" && !hasProcess)) setPage(null);
    }, [page, hasProcess, queue.length]);
    useEffect(() => {
        if (!page) return;
        function escape(event: KeyboardEvent) {
            if (event.key !== "Escape" || event.isComposing || event.defaultPrevented) return;
            if (document.querySelector('[role="menu"],[role="dialog"],[role="alertdialog"]')) return;
            event.preventDefault();
            setPage(null);
        }
        document.addEventListener("keydown", escape);
        return () => document.removeEventListener("keydown", escape);
    }, [page]);

    const progress = <button type="button" className="ask-progress" disabled={!hasProcess}
        aria-expanded={page === "process"} onClick={() => toggle("process")}>
        {busy && !waiting ? <LoaderCircle size={14} className="animate-spin" /> : <ListTree size={14} />}
        <span className="truncate">{status()}</span>
        {hasProcess && (page === "process" ? <ChevronDown size={14} /> : <ChevronUp size={14} />)}
    </button>;
    const first = !content && !waiting && busy && !page;
    const empty = !content && !waiting && !busy && !queue.length && outcome && turn?.questionId;
    return <>
        {pending.map(call => <WatchCall key={call.call_id} call={call} report={report} />)}
        {page ? <section className="ask-pane">
            <div className="sticky top-0 z-10 flex items-center justify-between bg-background py-2 font-medium">
                {page === "queue" ? "排队中的追问" : "本轮过程"}
                <button aria-label="返回回答" className="p-1" onClick={() => setPage(null)}><X size={16} /></button>
            </div>
            {page === "queue" ? <Queue {...props} running={busy || waiting} />
                : <AskProcess rows={rows} streams={streams} calls={tools} activities={native}
                    intervene={id => { intervene(id); setPage(null); fold(false); }} />}
        </section> : first ? <section className="ask-pane pt-3" role="status">{progress}</section>
            : empty ? <section className="ask-pane pt-4" role="status">
                {outcome === "cancelled" ? "本轮已停止" : outcome === "error" ? "本轮执行失败"
                    : lastDecision ? "工具" + lastDecision : "本轮已结束，模型没有返回正文。"}
                <button className="ml-3 text-xs underline" onClick={() => regenerate?.(turn.questionId!)}>重新生成</button>
            </section> : null}
        <AskTasks items={requests} folded={folded} onFold={next => { fold(next); if (!next) setPage(null); }} />
        <div className="flex h-9 shrink-0 items-center gap-1 border-t bg-muted/30 px-2 text-muted-foreground"
            data-tauri-drag-region data-aipp-slot="ask-footer-bar">
            <span className="max-w-[24%] truncate px-2 text-xs" data-tauri-drag-region>{conversationId && assistantName}</span>
            {!first && (hasProcess || (busy && !waiting)) && progress}
            <span className="flex-1" data-tauri-drag-region />
            {props.draftRecovery}
            {queue.length > 0 && <button className="shrink-0 px-1 text-xs" onClick={() => toggle("queue")}>{queue.length} 条排队中</button>}
            {content && !busy && !waiting && props.regenerateButton}
            {children}
        </div>
    </>;
}
