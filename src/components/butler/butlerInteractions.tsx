import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
    fetchButlerInteractions,
    getCachedButlerInteractions,
    invalidateConversationSnapshot,
} from "@/services/conversationSnapshotCache";
import { AskUserQuestionCard, PreviewFileCard, type AskUserQuestionRequest, type PreviewFileRequest } from "@/components/InlineInteractionCards";
import type { InlineInteractionItem } from "@/components/ConversationUI";
import type { AgentActivityEvent, MCPToolCallUpdateEvent } from "@/data/Conversation";
import ButlerInteractionResult from "./ButlerInteractionResult";
import InlineCodePreviewCard from "@/components/InlineCodePreviewCard";
import MessagePreviewToolCall, { receiptMessageId } from "@/components/mcp-tool-components/MessagePreviewToolCall";
import { isRecord, splitToolName } from "@/components/permission/toolCallView";
import InlineChoicesCard from "@/components/choices/InlineChoicesCard";
import ArtifactToolCall, { parseShowArtifactResult, type ShowArtifactResult } from "@/components/mcp-tool-components/ArtifactToolCall";

type Position = { id: number; request_id: string; anchor: number | null; occurred_ms: number };
export type InteractionRow = Position & (
    { kind: "question"; request: AskUserQuestionRequest; answers: Record<string, string> | null }
    | { kind: "file"; request?: { title?: string; count?: number } | null }
    | { kind: "choices" }
    | { kind: "code"; request: { parameters: string; status?: string } }
    | { kind: "message_preview"; request: { message_id: number } }
    | { kind: "artifact"; request: ShowArtifactResult }
    | { kind: "task" }
    | { kind: "report"; request: { text: string; call_id?: number } }
);

export function useButlerInteractions(conversationId: number, enabled: boolean) {
    const [snapshot, setSnapshot] = useState<{ id: number; rows: InteractionRow[] }>();
    useEffect(() => {
        if (!enabled || !conversationId) return;
        let active = true;
        let revision = 0;
        const cached = getCachedButlerInteractions(conversationId);
        if (cached) {
            setSnapshot({ id: conversationId, rows: cached });
        }
        async function refresh(force = false) {
            const ticket = ++revision;
            try {
                const rows = await fetchButlerInteractions(conversationId, { force });
                if (active && ticket === revision) setSnapshot({ id: conversationId, rows });
            } catch (error) {
                if (active) console.error("读取管家交互记录失败", conversationId, error);
            }
        }
        const onChanged = () => {
            invalidateConversationSnapshot(conversationId);
            void refresh(true);
        };
        const subscriptions = [
            listen<number>("butler_interactions_changed", e => { if (e.payload === conversationId) onChanged(); }),
            ...["ask-user-question-request", "preview-file-request", "preview-code-request"].map(event =>
                listen<{ conversation_id?: number }>(event, e => { if (e.payload.conversation_id === conversationId) onChanged(); })),
        ];
        void refresh(Boolean(cached));
        return () => { active = false; subscriptions.forEach(p => void p.then(off => off()).catch(console.error)); };
    }, [conversationId, enabled]);
    if (!enabled || !conversationId) return undefined;
    if (snapshot?.id === conversationId) return snapshot.rows;
    return getCachedButlerInteractions(conversationId);
}

function HistoricalFile({ requestId, conversationId }: { requestId: string; conversationId: number }) {
    const [file, setFile] = useState<PreviewFileRequest>();
    const [error, setError] = useState("");
    useEffect(() => {
        let active = true;
        invoke<PreviewFileRequest>("prepare_butler_file_preview", { conversationId, requestId })
            .then(result => { if (active) setFile(result); })
            .catch(reason => { if (active) setError(String(reason)); });
        return () => { active = false; };
    }, [conversationId, requestId]);
    if (error) return <div role="alert">{error}</div>;
    return file ? <PreviewFileCard request={file} isOpen /> : null;
}

export function interactionContent(row: InteractionRow, live: InlineInteractionItem | undefined, conversationId: number) {
    if (row.kind === "artifact") return <ArtifactToolCall key={row.request_id} conversationId={conversationId}
        publication={row.request} status="success" />;
    if (row.kind === "message_preview") return <MessagePreviewToolCall key={row.request_id}
        conversationId={conversationId} parameters={JSON.stringify(row.request)} status="success" />;
    if (row.kind === "choices") return <InlineChoicesCard key={row.request_id} conversationId={conversationId} requestId={row.request_id} />;
    if (row.kind === "question" && row.answers) {
        return <AskUserQuestionCard request={row.request} isOpen readOnly viewMode="summary"
            completedAnswers={row.answers} onSubmit={() => {}} onCancel={() => {}} />;
    }
    if (live) return live.content;
    if (row.kind === "file") return <HistoricalFile key={row.request_id} requestId={row.request_id} conversationId={conversationId} />;
    if (row.kind === "code" && row.request.status !== "failed") return <InlineCodePreviewCard key={row.request_id}
        conversationId={conversationId} messageId={row.anchor ?? undefined} parameters={row.request.parameters}
        sourceRequestId={row.request_id} savedStatus={row.request.status} isLastMessage={!row.request.status} />;
    return null;
}

export function storedCallContent(call: MCPToolCallUpdateEvent) {
    if (call.tool_name === "show_artifact") return <ArtifactToolCall currentToolCall={call} />;
    if (call.tool_name === "preview_message") return <MessagePreviewToolCall
        conversationId={call.conversation_id} parameters={call.parameters} currentToolCall={call} />;
    return <ButlerInteractionResult toolName={call.tool_name} callId={call.call_id} status={call.status}
        conversationId={call.conversation_id} messageId={call.message_id} llmCallId={call.llm_call_id}
        parameters={call.parameters} isLastMessage={call.status === "executing"} />;
}

/** Some native drivers also project a successful bridge call into the ordinary MCP call list. */
export function representedArtifactCalls(rows: InteractionRow[]) {
    const published = rows.filter(row => row.kind === "artifact");
    return (owner: number, result?: string, parameters?: string) => {
        const card = parseShowArtifactResult(result, parameters);
        if (!card) return false;
        const index = published.findIndex(row => row.anchor === owner && row.request.artifact_key === card.artifact_key
            && row.request.version === card.version && row.request.updated_at === card.updated_at);
        if (index < 0) return false;
        published.splice(index, 1);
        return true;
    };
}

/** Older native turns can contain a successful tool receipt without a separate interaction row. */
export function nativeMessagePreview(activity: AgentActivityEvent) {
    if (activity.kind !== "tool" || activity.status !== "success") return;
    const meta = isRecord(activity.metadata) ? activity.metadata : {};
    const tool = meta.display_tool ?? meta.tool ?? activity.title;
    if (typeof tool !== "string") return;
    const parsed = splitToolName(tool);
    if (parsed.name !== "preview_message" || (parsed.server && parsed.server !== "aipp")) return;
    const id = receiptMessageId(meta.rawResult) ?? receiptMessageId(meta.result) ?? receiptMessageId(activity.output);
    if (!id) return;
    const args = activity.input ?? meta.arguments;
    return { message_id: id, title: isRecord(args) && typeof args.title === "string" ? args.title : undefined };
}
