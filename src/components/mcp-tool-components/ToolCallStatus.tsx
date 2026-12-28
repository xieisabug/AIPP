import { useMemo } from "react";
import { CheckCircle, Loader2, XCircle } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import type { McpToolCallStatus, McpToolComponentProps } from "@/services/mcpToolComponentRegistry";

export function useToolCallState(props: McpToolComponentProps, createdCallId: number | null) {
    const matchedStateByLlmCallId = useMemo(() => {
        if (!props.mcpToolCallStates || !props.llmCallId || props.callId) {
            return undefined;
        }
        for (const state of props.mcpToolCallStates.values()) {
            if (state.llm_call_id === props.llmCallId) {
                return state;
            }
        }
        return undefined;
    }, [props.mcpToolCallStates, props.llmCallId, props.callId]);

    const effectiveCallId = props.callId ?? createdCallId ?? matchedStateByLlmCallId?.call_id ?? null;
    const stateOverride = effectiveCallId && props.mcpToolCallStates
        ? props.mcpToolCallStates.get(effectiveCallId)
        : matchedStateByLlmCallId;
    return { effectiveCallId, stateOverride };
}

export function ToolStatusBadge({ state, label }: { state: McpToolCallStatus | "streaming" | "idle"; label: string }) {
    if (state === "success") {
        return (
            <Badge variant="default" className="flex items-center gap-1 bg-success text-success-foreground border-success-border">
                <CheckCircle className="h-3 w-3 text-success-foreground" />
                {label}
            </Badge>
        );
    }
    if (state === "failed") {
        return (
            <Badge variant="destructive" className="flex items-center gap-1">
                <XCircle className="h-3 w-3" />
                {label}
            </Badge>
        );
    }
    if (state === "executing" || state === "streaming") {
        return (
            <Badge variant="secondary" className="flex items-center gap-1">
                <Loader2 className="h-3 w-3 animate-spin" />
                {label}
            </Badge>
        );
    }
    return <Badge variant="outline">{label}</Badge>;
}
