import { parseStreamRetryMeta } from "@/utils/streamRetryAttempts";
import { mcpToolCommentOrPartial } from "@/utils/mcpToolComments";
import { backgroundMessageKind, type AgentActivityEvent, type Message } from "@/data/Conversation";
import { buildActivitySegments } from "../conversation/agent-activity/activitySegments";
import { isButlerInteractionTool, isResultCardTool } from "./ButlerPresentationContext";
import { quoteExcerpt } from "./ButlerQuote";
import { findQuotedMessage, splitReplyQuote } from "./butlerReplyQuote";
import { visibleText } from "@/utils/turnContext";
import type { ProgressReport } from "./reportedProgress";

// Kept in sync with BUTLER_SILENT_REPLY in src-tauri/src/api/butler_api.rs.
export const BUTLER_SILENT_REPLY = "[[NO_REPLY]]";

function scheduledChange(name?: string, parameters?: string) {
    if (!parameters || (name !== "schedule_task" && name !== "superadmin_execute")) return false;
    try {
        const args = JSON.parse(parameters);
        return name === "schedule_task"
            ? ["create", "update"].includes(args.action)
            : !args.dry_run && ["schedule.create", "schedule.update"].includes(args.action_id);
    } catch {
        return false;
    }
}

const toolSegments = new RegExp(
    /(`+)[\s\S]*?\1|(~{3,})[\s\S]*?\2/.source + "|" + mcpToolCommentOrPartial.source + "|" + /<mcp_tool_call(?:\s[^>]*)?>[\s\S]*?(?:<\/mcp_tool_call>|$)/.source,
    "gi",
);

// Rendering only. Conversation history, runtime and export retain the original messages.
export function butlerTranscript(messages: Message[], unpublished = new Set<number>(), questionIds = new Set<string>(),
    calls?: ReadonlyMap<number, { tool_name?: string; status?: string; parameters?: string }>, reports?: ReadonlyMap<number, ProgressReport[]>,
    interactionRows?: ReadonlyMap<number, Message[]>, positionedCalls?: ReadonlySet<number>, toolOwners?: ReadonlySet<number>): Message[] {
    const result: Message[] = [];
    const lastResponses = new Set<Message>();
    let needLast = true;
    for (let index = messages.length - 1; index >= 0; index--) {
        const message = messages[index];
        // Live delivery can arrive without its hidden trigger. Neither row owns the normal reply.
        if (backgroundMessageKind(message)) continue;
        if (message.message_type === "user" && (message.id > 0 || message.sendStatus === "sending")) needLast = true;
        if (needLast && (message.message_type === "response" || message.message_type === "assistant")) {
            lastResponses.add(message);
            needLast = false;
        }
    }
    let internalTurn = false;
    let visibleTurnStart = -1;
    const responseIsInternal = new Map<number, boolean>();
    for (const [index, message] of messages.entries()) {
        const background = backgroundMessageKind(message);
        if (background === "trigger" || background === "prompt_update") continue;
        const delivery = background === "delivery";
        if (message.message_type === "user") {
            internalTurn = false;
            visibleTurnStart = -1;
            // Older continuations predate origin metadata. Match the generated envelope and a real question in this conversation.
            const recovery = /^\[用户回答已恢复的问题，问题编号 ([\w-]+)\]\n问题：/.exec(message.content);
            if (recovery && questionIds.has(recovery[1]) && visibleText(message.content).trimEnd().endsWith("旧权限不自动恢复。")) continue;
            if (message.metadata_json) {
                try {
                    const metadata = JSON.parse(message.metadata_json);
                    if (metadata?.origin === "butler_peer") {
                        // audience=user: the assistant that took the work answers the user here under its own
                        // name (delegated work, or continuing it after a peer replied). audience=peer: the
                        // answer only goes back to another assistant. Older deliveries carry no audience:
                        // requests were internal, replies/receipts led to a summary for the human.
                        internalTurn = metadata.audience
                            ? metadata.audience !== "user"
                            : metadata.leg !== "reply" && metadata.leg !== "receipt";
                        if (metadata.audience === "user") visibleTurnStart = index;
                        continue;
                    }
                    if (metadata?.origin === "internal") continue;
                } catch { /* Historical metadata can be absent or invalid. */ }
            }
        }
        // A reminder can arrive in the middle of private collaboration. Its delivery does
        // not change the audience of that work; a native wake inherits its parent's audience.
        const internal = background === "wake" ? (responseIsInternal.get(message.parent_id!) ?? internalTurn) : internalTurn && !delivery;
        if (message.message_type === "response" || message.message_type === "assistant") responseIsInternal.set(message.id, internal);
        if (internal) continue;
        if (message.message_type === "user") {
            visibleTurnStart = index;
            result.push(message);
        }
        for (const [index, report] of (reports?.get(message.id) ?? []).entries()) {
            result.push({ ...message, id: -5_000_000_000_000 - message.id * 65536 - index, parent_id: message.id,
                created_time: Number.isFinite(report.time) ? new Date(report.time!) : message.created_time,
                message_type: "butler_report", content: report.text, butler_event_order: report.order });
        }
        // 失败和 ChatUI 一样显示成可展开的一行；之后已有回复的旧错误属于重试过程，简洁聊天不再显示。
        if (message.message_type === "error") {
            if (!unpublished.has(message.id) && !message.isSupersededError) result.push(message);
            continue;
        }
        if (message.message_type !== "response" && message.message_type !== "assistant") {
            if (message.message_type === "agent_plan") result.push(message);
            continue;
        }
        result.push(...(interactionRows?.get(message.id) ?? []));
        const body = message.butler_final_text ?? message.content;
        if (parseStreamRetryMeta(message)?.status === "interrupted") continue;
        const pending = (!background && unpublished.has(message.id)) || message.finish_time === null;
        const publishBody = !pending && (delivery || background === "wake" || lastResponses.has(message)) && !isInterrupted(message);
        // 交互卡可以在当前轮结束前显示，正文仍等到正式交付。
        const shownPreviews: string[] = [];
        // A native final-text boundary can follow an inline result in older transcripts.
        // Keep only the preview marker from the execution text; its surrounding prose stays hidden.
        if (!pending && message.butler_final_text != null && /mcp_tool_call/i.test(message.content)) {
            for (const [segment, code, fence] of message.content.matchAll(toolSegments)) {
                if (code || fence || body.includes(segment) || segment.startsWith("<!-- MCP_TOOL_CALL_STREAMING")) continue;
                const { name, callId } = completeTool(segment, calls);
                if (name === "preview_message" && callId && calls?.get(callId)?.status === "failed") continue;
                if ((name === "preview_message" || name === "show_artifact" || (callId && scheduledChange(name, calls?.get(callId)?.parameters))) && !(callId && positionedCalls?.has(callId))) shownPreviews.push(segment);
            }
        }
        const content = /MCP_TOOL_CALL/i.test(body) ? body.replace(
            toolSegments,
            (segment, backticks, tildes) => {
                if (backticks || tildes) return segment;
                const { name, callId } = completeTool(segment, calls);
                if (callId && positionedCalls?.has(callId)) return "";
                const change = callId && scheduledChange(name, calls?.get(callId)?.parameters);
                if (name === "schedule_task" && !change) return "";
                // 失败的预览和问答没有可见卡片，保留标记只会产生空白气泡。方案比选会显示失败原因。
                if (callId && calls?.get(callId)?.status === "failed"
                    && (name === "preview_message" || isButlerInteractionTool(name)) && name !== "present_choices") return "";
                if (isButlerInteractionTool(name) || (!pending && (isResultCardTool(name) || change) && !segment.startsWith("<!-- MCP_TOOL_CALL_STREAMING"))) {
                    if (delivery && !pending) return segment;
                    shownPreviews.push(segment);
                }
                return "";
            },
        ) : body;
        const recovered = publishBody && !background && visibleTurnStart >= 0 && body.trimEnd().endsWith(BUTLER_SILENT_REPLY)
            ? textBeforeSilentTools(messages, index, visibleTurnStart, toolOwners)
            : undefined;
        if (body.trim() === BUTLER_SILENT_REPLY || recovered !== undefined) {
            const reply = withReplyQuote({ ...message, content: recovered ?? "", tool_calls_json: null, large_message_preview: null }, result);
            const displayed = [...shownPreviews, reply.content].filter(Boolean).join("\n\n");
            if (displayed) result.push({ ...reply, content: displayed });
            continue;
        }
        const hasTool = content !== body
            || hasSeparateToolCall(message, toolOwners)
            || message.large_message_preview?.reason === "mcp_payload";
        if (!content.trim() && !message.attachment_list?.length && !shownPreviews.length) continue;
        if (delivery && publishBody && hasTool) {
            result.push(withReplyQuote({ ...message, content: content.trim(), tool_calls_json: null, large_message_preview: null }, result));
        } else if (hasTool || !publishBody) {
            if (shownPreviews.length) {
                // 只留面向用户的卡片：同一条里的过程说明与其他工具调用仍不显示。
                result.push({ ...message, content: shownPreviews.join("\n\n"), large_message_preview: null });
            } else if (!pending && message.attachment_list?.length) {
                result.push({ ...message, content: "", tool_calls_json: null, large_message_preview: null });
            }
        } else {
            const reply = withReplyQuote(body === message.content ? message : { ...message, content: body }, result);
            result.push(shownPreviews.length ? { ...reply, content: [...shownPreviews, reply.content].filter(Boolean).join("\n\n") } : reply);
        }
    }
    return result;
}

// A response can store tool boundaries inline, as native activity offsets, or as
// structured calls after its text. Keep code examples and Markdown paragraphs intact.
function responseParts(message: Message, toolOwners?: ReadonlySet<number>): Array<string | null> | undefined {
    let text = message.content;
    const final = message.butler_final_text;
    if (final && text.endsWith(final)) text = text.slice(0, -final.length);
    let activities: AgentActivityEvent[] = [];
    if (message.metadata_json?.includes('"agent_activities"')) {
        try {
            const saved = JSON.parse(message.metadata_json).agent_activities;
            if (Array.isArray(saved)) activities = saved.filter(a => a && Number.isInteger(a.content_offset)
                && ["tool", "command", "patch", "sub_agent", "file_read", "file_search", "file_write", "file_delete"].includes(a.kind));
        } catch { /* Older messages can have incomplete metadata. */ }
    }
    const parts: Array<string | null> = [];
    for (const segment of buildActivitySegments(text, activities) ?? [{ text, activities: [] }]) {
        let start = 0;
        for (const match of segment.text.matchAll(toolSegments)) {
            if (match[1] || match[2]) continue;
            if (/^<!--\s*MCP_TOOL_CALL_STREAMING/i.test(match[0])
                || !/(?:-->|<\/mcp_tool_call>)$/i.test(match[0])) return undefined;
            parts.push(segment.text.slice(start, match.index), null);
            start = match.index + match[0].length;
        }
        parts.push(segment.text.slice(start));
        if (segment.activities.length) parts.push(null);
    }
    if (!parts.includes(null) && hasSeparateToolCall(message, toolOwners)) parts.push(null);
    if (final) parts.push(final);
    return parts;
}

function hasSeparateToolCall(message: Message, toolOwners?: ReadonlySet<number>): boolean {
    const calls = message.tool_calls_json?.trim();
    if (calls && calls !== "[]" && calls !== "null") return true;
    return !!toolOwners?.has(message.id) && message.butler_final_text == null
        && !/"agent_(?:activities|final)"/.test(message.metadata_json ?? "");
}

/** Walk back over the terminal marker and its adjacent calls. Never return tool output. */
function textBeforeSilentTools(messages: Message[], end: number, user: number, toolOwners?: ReadonlySet<number>): string | undefined {
    let foundMarker = false;
    let foundCall = false;
    for (let i = end; i > user; i--) {
        const row = messages[i];
        if (backgroundMessageKind(row) || row.message_type === "reasoning") continue;
        if (row.message_type === "tool_result" || row.message_type === "tool_call") {
            foundCall = true;
            continue;
        }
        if (!["assistant", "response"].includes(row.message_type) || row.finish_time === null
            || isInterrupted(row) || parseStreamRetryMeta(row)?.status === "interrupted") break;
        const parts = responseParts(row, toolOwners);
        if (!parts) break;
        for (const part of parts.reverse()) {
            if (part === null) {
                if (!foundMarker) return undefined;
                foundCall = true;
                continue;
            }
            const text = part.trim();
            if (!text) continue;
            if (!foundMarker) {
                if (text !== BUTLER_SILENT_REPLY) return undefined;
                foundMarker = true;
            } else {
                return foundCall && text !== BUTLER_SILENT_REPLY ? text : "";
            }
        }
    }
    return foundMarker ? "" : undefined;
}

function isInterrupted(message: Message): boolean {
    if (!message.metadata_json?.includes("end_reason")) return false;
    try { return ["cancelled", "interrupted", "failed", "goal_superseded"].includes(JSON.parse(message.metadata_json).end_reason); }
    catch { return false; }
}

function completeTool(segment: string, calls?: ReadonlyMap<number, { tool_name?: string }>): { name?: string; callId?: number } {
    const comment = segment.match(/^<!--\s*MCP_TOOL_CALL(?:_STREAMING)?\s*:([\s\S]*)-->$/i);
    if (comment) {
        try {
            const marker = JSON.parse(comment[1]);
            const callId = Number(marker?.call_id ?? marker);
            return { callId, name: marker?.display_tool_name ?? marker?.tool_name ?? calls?.get(callId)?.tool_name };
        } catch {
            return {};
        }
    }
    if (segment.endsWith("</mcp_tool_call>")) {
        return { name: segment.match(/<tool_name>\s*([^<]+?)\s*<\/tool_name>/i)?.[1] };
    }
    return {};
}

/** 回复开头的 `[[QUOTE:原话]]` 显示成引用标签（指向已显示的那条消息），正文里不再出现标记。 */
function withReplyQuote(message: Message, earlier: Message[]): Message {
    const parts = splitReplyQuote(message.content);
    if (!parts) return message;
    const quoted = findQuotedMessage(parts.fragment, earlier);
    const reply_quote = quoted && {
        label: `${quoted.message_type === "user" ? "我：" : ""}${quoteExcerpt(visibleText(quoted.content), 40)}`,
        target: quoted.id,
    };
    return { ...message, content: parts.body, reply_quote };
}
