import { parseStreamRetryMeta } from "@/utils/streamRetryAttempts";
import { backgroundMessageKind, type Message } from "@/data/Conversation";
import { isButlerInteractionTool, isResultCardTool } from "./ButlerPresentationContext";
import { quoteExcerpt } from "./ButlerQuote";
import { findQuotedMessage, splitReplyQuote } from "./butlerReplyQuote";
import { visibleText } from "@/utils/turnContext";
import type { ProgressReport } from "./reportedProgress";

// Kept in sync with BUTLER_SILENT_REPLY in src-tauri/src/api/butler_api.rs.
export const BUTLER_SILENT_REPLY = "[[NO_REPLY]]";

const toolSegments = /(`+)[\s\S]*?\1|(~{3,})[\s\S]*?\2|<!--\s*MCP_TOOL_CALL(?:_STREAMING)?\s*:(?:"(?:\\.|[^"\\])*(?:"|\\?$)|[^"])*?(?:-->|$)|<mcp_tool_call(?:\s[^>]*)?>[\s\S]*?(?:<\/mcp_tool_call>|$)/gi;

// Rendering only. Conversation history, runtime and export retain the original messages.
export function butlerTranscript(messages: Message[], unpublished = new Set<number>(), questionIds = new Set<string>(),
    calls?: ReadonlyMap<number, { tool_name?: string }>, reports?: ReadonlyMap<number, ProgressReport[]>,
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
    const responseIsInternal = new Map<number, boolean>();
    for (const message of messages) {
        const background = backgroundMessageKind(message);
        if (background === "trigger" || background === "prompt_update") continue;
        const delivery = background === "delivery";
        if (message.message_type === "user") {
            internalTurn = false;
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
        if (message.message_type === "user") result.push(message);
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
                if ((name === "preview_message" || name === "show_artifact") && !(callId && positionedCalls?.has(callId))) shownPreviews.push(segment);
            }
        }
        if (body.trim() === BUTLER_SILENT_REPLY) {
            if (shownPreviews.length) result.push({ ...message, content: shownPreviews.join("\n\n"), large_message_preview: null });
            continue;
        }
        const content = /MCP_TOOL_CALL/i.test(body) ? body.replace(
            toolSegments,
            (segment, backticks, tildes) => {
                if (backticks || tildes) return segment;
                const { name, callId } = completeTool(segment, calls);
                if (callId && positionedCalls?.has(callId)) return "";
                if (isButlerInteractionTool(name) || (!pending && isResultCardTool(name) && !segment.startsWith("<!-- MCP_TOOL_CALL_STREAMING"))) {
                    if (delivery && !pending) return segment;
                    shownPreviews.push(segment);
                }
                return "";
            },
        ) : body;
        const hasTool = content !== body
            || (toolOwners?.has(message.id) && message.butler_final_text == null && !/"agent_(?:activities|final)"/.test(message.metadata_json ?? ""))
            || (!!message.tool_calls_json && !["[]", "null"].includes(message.tool_calls_json.trim()))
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
