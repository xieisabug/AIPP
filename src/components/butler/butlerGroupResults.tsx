import { ScheduleResult, taskFromResult } from "../schedule/ScheduleResult";
import { useEffect, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { toast } from "sonner";
import type { MCPToolCall } from "@/data/MCPToolCall";
import type { ButlerReport, PublishedButlerReport } from "@/data/Conversation";
import { parseGroupTime, type ButlerGroupInteractionTurn, type ButlerGroupMessage } from "@/data/ButlerGroup";
import { parsePreviewFileRequest, parsePreviewFileRequestId } from "@/hooks/useInlineInteraction";
import { interactionContent, representedArtifactCalls, type InteractionRow } from "./butlerInteractions";
import { isButlerInteractionTool } from "./ButlerPresentationContext";
import ButlerInteractionResult from "./ButlerInteractionResult";
import McpToolCall from "@/components/McpToolCall";
import ArtifactToolCall, { parseShowArtifactResult, type ShowArtifactResult } from "@/components/mcp-tool-components/ArtifactToolCall";
import { ReportBubble } from "./ButlerProgressRow";

export type GroupDelivery = { kind: "artifact"; title: string; artifact: ShowArtifactResult } | { kind: "file"; title: string };

export interface GroupResult {
    delivery?: GroupDelivery;
    key: string;
    conversation: number;
    owner: number;
    time: number;
    content: ReactNode;
    report?: ButlerReport;
    questionCall?: number;
    liveQuestion?: boolean;
    reminderKey?: string;
}

export interface GroupQuestion {
    key: string;
    call?: number;
    owner?: number;
    content: ReactNode;
    time: number;
    answered: boolean;
}

/** 成员执行会话对用户不可见，发布的 Artifact 只能靠群里的成果卡打开。 */
const isGroupResultCard = (tool?: string) => tool === "show_artifact";

function resultCard(conversation: number, owner: number, call: MCPToolCall): ReactNode {
    if ((call.tool_name === "schedule_task" || call.tool_name === "superadmin_execute")) return <ScheduleResult result={call.result} callId={call.id}/>;
    if (isGroupResultCard(call.tool_name)) {
        return <ArtifactToolCall toolName={call.tool_name} status={call.status} conversationId={conversation} messageId={owner}
            currentToolCall={{ call_id: call.id, conversation_id: call.conversation_id, status: call.status,
                tool_name: call.tool_name, parameters: call.parameters, result: call.result, error: call.error }} />;
    }
    return <ButlerInteractionResult toolName={call.tool_name} callId={call.id} status={call.status} conversationId={conversation}
        messageId={owner} parameters={call.parameters} />;
}

function groupResults(conversation: number, calls: MCPToolCall[], rows: InteractionRow[], held: Set<number>): GroupResult[] {
    const events: GroupResult[] = [];
    const requests = new Set<string>();
    const represented = new Set<number>();
    const representedArtifact = representedArtifactCalls(rows);
    for (const row of rows) {
        if (row.anchor == null || row.kind === "task") continue;
        const report = row.kind === "report" ? { text: row.request.text, anchor: row.anchor, request_id: row.request_id } : undefined;
        const content = report ? <ReportBubble text={report.text} /> : interactionContent(row, undefined, conversation);
        if (!content && row.kind !== "question") continue;
        requests.add(row.request_id);
        if ((row.kind === "question" || row.kind === "report") && row.request.call_id) represented.add(row.request.call_id);
        let delivery: GroupDelivery | undefined;
        if (row.kind === "artifact") {
            delivery = { kind: "artifact", title: row.request.title || row.request.artifact_key, artifact: row.request };
        } else if (row.kind === "file") {
            const title = row.request?.title || "文件预览";
            const count = row.request?.count ?? 0;
            delivery = { kind: "file", title: count > 1 ? `${title} 等 ${count} 个文件` : title };
        }
        events.push({ delivery, key: row.request_id, conversation, owner: row.anchor, time: row.occurred_ms, report, content,
            questionCall: row.kind === "question" ? row.request.call_id ?? undefined : undefined });
    }
    for (const call of calls) {
        const owner = call.assistant_message_id ?? call.message_id;
        if (call.conversation_id !== conversation || represented.has(call.id)) continue;
        if (call.status === "pending" && held.has(call.id)) {
            const key = `tool-${call.id}`;
            events.push({ key, reminderKey: key, conversation, owner: owner ?? 0, time: parseGroupTime(call.created_time).getTime(),
                content: <McpToolCall callId={call.id} conversationId={conversation} messageId={owner} status="pending"
                    serverName={call.server_name} toolName={call.tool_name} parameters={call.parameters} /> });
            continue;
        }
        if (!owner) continue;
        const pendingQuestion = call.tool_name === "ask_user_question" && call.status === "executing";
        if (call.status !== "success" && !((call.tool_name === "preview_code" || call.tool_name === "present_choices") && (call.status === "executing" || (call.tool_name === "present_choices" && call.status === "failed"))) && !pendingQuestion) continue;
        let report: string | undefined;
        if (call.tool_name === "report_progress") {
            try { report = JSON.parse(call.parameters)?.text; } catch { continue; }
            if (typeof report !== "string" || !report.trim()) continue;
        } else if (!isButlerInteractionTool(call.tool_name) && !isGroupResultCard(call.tool_name) && !((call.tool_name === "schedule_task" || call.tool_name === "superadmin_execute") && taskFromResult(call.result))) continue;
        if (call.tool_name === "preview_file" && requests.has(parsePreviewFileRequestId(call.result) ?? "")) continue;
        let delivery: GroupDelivery | undefined;
        if (isGroupResultCard(call.tool_name)) {
            if (representedArtifact(owner, call.result, call.parameters)) continue;
            const artifact = parseShowArtifactResult(call.result, call.parameters);
            if (artifact) delivery = { kind: "artifact", title: artifact.title || artifact.artifact_key, artifact };
        } else if (call.tool_name === "preview_file") {
            const files = parsePreviewFileRequest(call.parameters, conversation, String(call.id))?.files;
            if (files?.length) delivery = { kind: "file", title: files.length === 1 ? files[0].title : `${files[0].title} 等 ${files.length} 个文件` };
        }
        const stamp = call.started_time || call.created_time;
        events.push({ delivery, key: `call-${call.id}`, conversation, owner, time: stamp ? parseGroupTime(stamp).getTime() : NaN,
            report: report ? { text: report, anchor: owner } : undefined,
            questionCall: call.tool_name === "ask_user_question" ? call.id : undefined,
            content: pendingQuestion ? null : report ? <ReportBubble text={report} /> : resultCard(conversation, owner, call) });
    }
    return events;
}

export function useGroupResults(conversations: string) {
    const [events, setEvents] = useState<Map<number, GroupResult[]>>(new Map());
    useEffect(() => {
        let active = true;
        setEvents(new Map());
        const subscriptions: Promise<() => void>[] = [];
        for (const id of conversations.split(",").filter(Boolean)) {
            const conversationId = Number(id);
            let revision = 0;
            async function refresh() {
                const current = ++revision;
                try {
                    const [calls, rows, held] = await Promise.all([
                        invoke<MCPToolCall[]>("get_mcp_tool_calls_by_conversation", { conversationId }),
                        invoke<InteractionRow[]>("list_butler_interactions", { conversationId }),
                        invoke<number[]>("list_held_tool_call_ids", { conversationId }),
                    ]);
                    if (active && current === revision) {
                        const results = groupResults(conversationId, calls, rows, new Set(held));
                        setEvents(previous => new Map(previous).set(conversationId, results));
                    }
                } catch (error) {
                    if (active && current === revision) toast.error(`读取群成员交互记录失败（会话 ${conversationId}）：${String(error)}`, {
                        id: `group-interactions-${conversationId}`,
                        action: { label: "重试", onClick: () => { if (active) void refresh(); } },
                    });
                }
            }
            const changed = listen<number>("butler_interactions_changed", e => { if (e.payload === conversationId) void refresh(); });
            const previews = ["preview-file-request", "preview-code-request"].map(event => listen<{ conversation_id?: number }>(event, e => {
                if (e.payload.conversation_id === conversationId) void refresh();
            }));
            const updates = listen<{ type: string; data?: { tool_name?: string } }>(`conversation_event_${id}`, ({ payload }) => {
                const tool = payload.data?.tool_name;
                if (payload.type === "mcp_tool_call_update" && (!tool || tool === "report_progress" || isButlerInteractionTool(tool) || isGroupResultCard(tool))) void refresh();
            });
            const approvals = listen<{ conversation_id: number }>("approval_attention_changed", e => {
                if (e.payload.conversation_id === conversationId) void refresh();
            });
            const listeners = [changed, approvals, ...previews, updates, listen("conversation_data_changed", refresh)];
            subscriptions.push(...listeners);
            void Promise.all(listeners).then(() => { if (active) void refresh(); }).catch(console.error);
        }
        return () => { active = false; subscriptions.forEach(p => void p.then(off => off()).catch(console.error)); };
    }, [conversations]);
    return events;
}

// 群时间线和详情索引共用轮次边界，忽略停止后的迟到交付。
export function visibleGroupTurn(event: GroupResult, turns: ButlerGroupInteractionTurn[], bySeq: ReadonlyMap<number, ButlerGroupMessage>) {
    const turn = turns.find(t => t.conversation_id === event.conversation && t.input_id <= event.owner);
    if (!turn) return undefined;
    if (turn.reply_seq !== null) {
        const reply = bySeq.get(turn.reply_seq);
        if (!reply?.source_message_id || event.owner > reply.source_message_id) return undefined;
    } else if (turn.ended_at && (event.liveQuestion || !Number.isFinite(event.time) || event.time > parseGroupTime(turn.ended_at).getTime())) {
        return undefined;
    }
    return turn;
}

export function positionGroupResults(events: ReadonlyMap<number, GroupResult[]>, turns: ButlerGroupInteractionTurn[],
    messages: ButlerGroupMessage[], questions: ReadonlyMap<number, readonly GroupQuestion[]>) {
    const before = new Map<number, GroupResult[]>();
    const tail: GroupResult[] = [];
    const currentReports = new Map<number, PublishedButlerReport[]>();
    const bySeq = new Map(messages.map(message => [message.seq, message]));
    const ordered = [...events.values()].flat();
    for (const [conversation, items] of questions) {
        for (const question of items) {
            const reminderKey = question.answered ? undefined : `ask-${conversation}-${question.key}`;
            const index = ordered.findIndex(e => e.conversation === conversation &&
                (e.key === question.key || (question.call != null && e.questionCall === question.call)));
            if (index === -1) {
                ordered.push({ key: question.key, conversation, owner: question.owner ?? 0, time: question.time,
                    content: question.content, reminderKey, liveQuestion: !question.answered });
            } else if (!question.answered || !ordered[index].content) {
                ordered[index] = { ...ordered[index], content: question.content, reminderKey, liveQuestion: !question.answered };
            }
        }
    }
    ordered.sort((a, b) => a.time - b.time || a.owner - b.owner);
    for (const event of ordered) {
        if (!event.content) continue;
        // The backend returns turns newest first. Only events preceding a stop belong in chat.
        const turn = visibleGroupTurn(event, turns, bySeq);
        if (!turn) {
            if (event.reminderKey && !turns.some(t => t.conversation_id === event.conversation && t.input_id <= event.owner)) tail.push(event);
            continue;
        }
        const reply = turn.reply_seq === null ? undefined : bySeq.get(turn.reply_seq);
        if (!reply && !turn.ended_at && event.report) {
            const reports = currentReports.get(event.conversation) ?? [];
            reports.push({ ...event.report, currentTurn: true });
            currentReports.set(event.conversation, reports);
        }
        const next = messages.find(message => message.seq > turn.trigger_seq &&
            (message.seq === reply?.seq || parseGroupTime(message.created_at).getTime() >= event.time));
        if (next) {
            const items = before.get(next.seq) ?? [];
            items.push(event);
            before.set(next.seq, items);
        } else tail.push(event);
    }
    return { before, tail, currentReports };
}
