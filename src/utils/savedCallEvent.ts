import type { MCPToolCall } from "@/data/MCPToolCall";
import type { MCPToolCallUpdateEvent } from "@/data/Conversation";
import { parseDatabaseTime } from "./messageOrdering";

export function savedCallEvent(call: MCPToolCall): MCPToolCallUpdateEvent {
    return {
        call_id: call.id,
        conversation_id: call.conversation_id,
        message_id: call.assistant_message_id ?? call.message_id,
        status: call.status,
        llm_call_id: call.llm_call_id,
        server_name: call.server_name,
        tool_name: call.tool_name,
        parameters: call.parameters,
        result: call.result,
        error: call.error,
        started_time: call.started_time || call.created_time ? parseDatabaseTime(call.started_time || call.created_time) : undefined,
        finished_time: call.finished_time ? parseDatabaseTime(call.finished_time) : undefined,
    };
}
