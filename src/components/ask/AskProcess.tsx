import { toolDecisionLabel } from "@/utils/toolOutcome";
import { useState } from "react";
import { useDisplayConfig } from "@/hooks/useDisplayConfig";
import { useToolReview } from "@/hooks/toolReviewStore";
import { useAntiLeakage } from "@/contexts/AntiLeakageContext";
import { maskContent, maskToolCall } from "@/utils/antiLeakage";
import type { AgentActivityEvent, Message, MCPToolCallUpdateEvent, StreamEvent } from "@/data/Conversation";
import { AgentActivityTranscript } from "../conversation/AgentActivityTranscript";
import { ReasoningDisplay } from "../ReasoningDisplay";
import { getErrorMessage } from "@/utils/error";
import { JsonDisplay, stopMcpToolCall, useToolErrorContinueEnabled } from "../McpToolCall";

export function callLabel(call: MCPToolCallUpdateEvent, masked: boolean) {
    const server = call.server_name || "";
    const tool = call.tool_name || "工具";
    return masked ? "工具" : [server, tool].filter(Boolean).join(" · ");
}

function CallDetails({ call, intervene }: {
    call: MCPToolCallUpdateEvent;
    intervene: (id: number) => void;
}) {
    const { enabled, isRevealed } = useAntiLeakage();
    const mask = enabled && !isRevealed;
    const review = useToolReview(call.call_id);
    const autoContinue = useToolErrorContinueEnabled();
    const [stopping, setStopping] = useState(false);
    const [stopError, setStopError] = useState("");
    async function stop() {
        setStopping(true);
        setStopError("");
        try {
            await stopMcpToolCall(call.call_id);
        } catch (error) {
            setStopError(getErrorMessage(error) || "停止失败");
            setStopping(false);
        }
    }
    const reviewing = call.status === "pending" && review?.phase === "reviewing";
    const status = { pending: reviewing ? "审核中" : "待执行", executing: "执行中", success: "已完成",
        failed: toolDecisionLabel(call.error) ?? (autoContinue ? "失败 · 自动继续" : "失败"), unknown: "状态未知" }[call.status];
    const start = new Date(call.started_time ?? "").getTime();
    const duration = new Date(call.finished_time ?? "").getTime() - start;
    return <div className="py-3 text-sm">
        <div className="flex items-center gap-2">
            <b className="min-w-0 flex-1 break-all font-medium">{callLabel(call, mask)}</b>
            <span className="text-xs text-muted-foreground">{duration >= 0 && (duration / 1000).toFixed(1) + " 秒 · "}{status}</span>
            {call.status === "executing" && <button disabled={stopping} className="text-xs text-destructive"
                onClick={stop}>{stopping ? "正在停止" : "停止工具"}</button>}
            {reviewing && <button className="text-xs underline" onClick={() => intervene(call.call_id)}>手动处理</button>}
        </div>
        {call.status === "executing" && stopError && <p role="alert" className="text-xs text-destructive">
            {mask ? "停止失败" : stopError}
        </p>}
        {!mask && review?.phase === "done" && review.reason && <p className="my-1 text-xs text-muted-foreground">{review.reason}</p>}
        {call.error && !toolDecisionLabel(call.error) && <p className="my-1 break-words text-xs text-destructive">{mask ? "******" : call.error}</p>}
        <details className="mt-1 text-xs">
            <summary className="cursor-pointer text-muted-foreground">查看参数{call.result && "和结果"}</summary>
            <JsonDisplay content={mask ? maskToolCall("", "", call.parameters ?? "{}").parameters : call.parameters ?? "{}"} />
            {call.result && <JsonDisplay content={mask ? "******" : call.result} />}
        </details>
    </div>;
}

function Thought({ row, stream }: { row: Message; stream?: StreamEvent }) {
    const [expanded, setExpanded] = useState(false);
    const { enabled, isRevealed } = useAntiLeakage();
    const masked = enabled && !isRevealed;
    const content = stream?.content ?? row.content;
    return <ReasoningDisplay message={row} streamEvent={stream} conversationId={row.conversation_id}
        displayedContent={masked ? maskContent(content) : content} useRawTextRenderer={masked}
        isReasoningExpanded={expanded} onToggleReasoningExpand={() => setExpanded(!expanded)} />;
}

export function AskProcess({ rows, calls, streams, activities, intervene }: {
    rows: Message[];
    calls: MCPToolCallUpdateEvent[];
    streams: Map<number, StreamEvent>;
    activities: AgentActivityEvent[];
    intervene: (id: number) => void;
}) {
    const { enabled, isRevealed } = useAntiLeakage();
    const { isShowThinking } = useDisplayConfig();
    const ids = new Set(rows.map(row => row.id));
    const renderCall = (call: MCPToolCallUpdateEvent) => <CallDetails key={call.call_id} call={call} intervene={intervene} />;
    return <>
        {rows.map(row => {
            const native = activities.filter(a => a.response_message_id === row.id && (isShowThinking || a.kind !== "reasoning"));
            return <div key={row.id} className="divide-y empty:hidden">
                {row.message_type === "reasoning" && isShowThinking && <Thought row={row} stream={streams.get(row.id)} />}
                {native.length > 0 && (enabled && !isRevealed ? <span>******</span> : <AgentActivityTranscript message={row} activities={native}
                    responseComplete={row.finish_time != null || streams.get(row.id)?.is_done === true}
                    useRawTextRenderer={enabled && !isRevealed} conversationId={row.conversation_id} />)}
                {calls.filter(call => call.message_id === row.id).map(renderCall)}
            </div>;
        })}
        {calls.filter(call => !ids.has(call.message_id ?? 0)).map(renderCall)}
    </>;
}
