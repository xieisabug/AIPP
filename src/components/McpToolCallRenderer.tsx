import { ScheduleResult } from "./schedule/ScheduleResult";
import { toolDecisionLabel } from "@/utils/toolOutcome";
import { AskPresentationContext, isAskDelivery } from "./ask/AskPresentationContext";
import ButlerInteractionResult from "./butler/ButlerInteractionResult";
import React, { useContext } from "react";
import { ButlerResultsOnlyContext, isButlerInteractionTool, isResultCardTool } from "./butler/ButlerPresentationContext";
import McpToolCall from "@/components/McpToolCall";
import { ToolReviewNotice } from "@/components/mcp-tool-components/ToolReviewNotice";
import { useSettledFlag } from "@/hooks/useStablePresence";
import { HELD_TOOL_CALL_DELAY_MS, useToolReview } from "@/hooks/toolReviewStore";
import { useDisplayConfig } from "@/hooks/useDisplayConfig";
import { ensureBuiltinMcpToolComponentsRegistered } from "@/services/builtinMcpToolComponents";
import {
    AUTO_MCP_TOOL_COMPONENT_ID,
    mcpToolComponentRegistry,
    useMcpToolComponentRegistrySnapshot,
    type McpToolComponentProps,
    type McpToolComponentToolCall,
} from "@/services/mcpToolComponentRegistry";

ensureBuiltinMcpToolComponentsRegistered();

class McpToolComponentErrorBoundary extends React.Component<
    { fallback: React.ReactNode; children: React.ReactNode },
    { hasError: boolean }
> {
    state = { hasError: false };

    static getDerivedStateFromError() {
        return { hasError: true };
    }

    componentDidCatch(error: unknown) {
        console.warn("[McpToolCallRenderer] MCP tool component failed, falling back to default", error);
    }

    render() {
        if (this.state.hasError) {
            return this.props.fallback;
        }
        return this.props.children;
    }
}

const resolveCurrentToolCall = (props: McpToolComponentProps): McpToolComponentToolCall | undefined => {
    if (props.currentToolCall) {
        return props.currentToolCall;
    }

    const byCallId = props.callId && props.mcpToolCallStates
        ? props.mcpToolCallStates.get(props.callId)
        : undefined;
    if (byCallId) {
        return { ...byCallId, id: byCallId.id ?? byCallId.call_id };
    }

    if (props.llmCallId && props.mcpToolCallStates) {
        for (const state of props.mcpToolCallStates.values()) {
            if (state.llm_call_id === props.llmCallId) {
                return { ...state, id: state.id ?? state.call_id };
            }
        }
    }

    if (!props.callId || !props.conversationId) {
        return undefined;
    }

    return {
        id: props.callId,
        call_id: props.callId,
        conversation_id: props.conversationId,
        message_id: props.messageId,
        status: props.status ?? "unknown",
        llm_call_id: props.llmCallId,
        server_name: props.serverName,
        tool_name: props.toolName,
        parameters: props.parameters,
        error: props.error,
    };
};

const renderDefaultMcpToolCall = (props: McpToolComponentProps) => (
    <McpToolCall
        serverName={props.currentToolCall?.server_name ?? props.serverName}
        toolName={props.currentToolCall?.tool_name ?? props.toolName}
        parameters={props.currentToolCall?.parameters ?? props.parameters}
        llmCallId={props.llmCallId}
        status={props.currentToolCall?.status ?? props.status}
        error={props.currentToolCall?.error ?? props.error}
        conversationId={props.currentToolCall?.conversation_id ?? props.conversationId}
        messageId={props.messageId}
        callId={props.currentToolCall?.call_id ?? props.currentToolCall?.id ?? props.callId}
        mcpToolCallStates={props.mcpToolCallStates}
        shiningMcpCallId={props.shiningMcpCallId}
        isLastCall={props.isLastCall}
        isStreaming={props.isStreaming}
    />
);

const McpToolCallRenderer: React.FC<McpToolComponentProps> = (props) => {
    const resultsOnly = useContext(ButlerResultsOnlyContext);
    const ask = useContext(AskPresentationContext);
    if (ask) {
        const state = resolveCurrentToolCall(props);
        const name = state?.tool_name ?? props.toolName;
        // 审批按会话中的真实调用独立展示，不能因正文标记的缺失或重复而丢失或重复审批。
        if (state?.status === "pending") return null;
        if (state?.status === "failed" && state.call_id) return null;
        if (props.status === "failed" && !state?.call_id && !props.callId) return renderDefaultMcpToolCall(props);
        if (!isAskDelivery(name)) return null;
        if (isButlerInteractionTool(name)) return <ButlerInteractionResult {...props} toolName={name} />;
    }
    const call = resolveCurrentToolCall(props);
    const name = call?.tool_name ?? props.toolName;
    const scheduleCard = name === "schedule_task"
        || (name === "superadmin_execute" && /"schedule\.(create|update)"/.test(call?.parameters ?? ""));
    if (scheduleCard && call && (call.status === "success" || call.status === "unknown")) {
        const card = <ScheduleResult result={call.result} callId={call.call_id ?? call.id ?? props.callId} />;
        return resultsOnly || ask ? card : <>{card}<ExecutionToolCall {...props} resultsOnly={false} /></>;
    }
    if (resultsOnly && isButlerInteractionTool(props.toolName)) return <ButlerInteractionResult {...props} />;
    if (resultsOnly && !isResultCardTool(props.toolName)) return null;
    return <ExecutionToolCall {...props} resultsOnly={resultsOnly} />;
};

const ExecutionToolCall: React.FC<McpToolComponentProps & { resultsOnly: boolean }> = ({ resultsOnly, ...props }) => {
    useMcpToolComponentRegistrySnapshot();
    const { config } = useDisplayConfig();
    // 结果类工具的卡片就是内容本身，不受“统一使用默认工具卡片”的显示设置影响。
    const selectedComponentId = isResultCardTool(props.toolName) || props.toolName === "present_choices"
        ? AUTO_MCP_TOOL_COMPONENT_ID
        : config?.mcp_tool_call_component_id || AUTO_MCP_TOOL_COMPONENT_ID;
    const enhancedProps = {
        ...props,
        currentToolCall: resolveCurrentToolCall(props),
    };
    const effectiveCallId = enhancedProps.currentToolCall?.call_id
        ?? enhancedProps.currentToolCall?.id ?? enhancedProps.callId;
    const review = useToolReview(effectiveCallId);
    const currentStatus = enhancedProps.currentToolCall?.status ?? props.status;
    const resolvedComponent = mcpToolComponentRegistry.resolve(enhancedProps, selectedComponentId);
    const heldForManualApproval = useSettledFlag(
        !resultsOnly && Boolean(resolvedComponent) && currentStatus === "pending" && !review,
        HELD_TOOL_CALL_DELAY_MS,
    );
    const fallback = renderDefaultMcpToolCall(enhancedProps);

    // Specialized cards do not implement the review confirmation controls.
    if (currentStatus === "failed" && toolDecisionLabel(enhancedProps.currentToolCall?.error ?? props.error)) return fallback;
    if (!resolvedComponent || heldForManualApproval || (currentStatus === "pending" && review)) {
        return fallback;
    }

    return (
        <div className="space-y-2">
            <ToolReviewNotice callId={enhancedProps.callId} />
            <McpToolComponentErrorBoundary
                key={resolvedComponent.id}
                fallback={fallback}
            >
                {resolvedComponent.render(enhancedProps)}
            </McpToolComponentErrorBoundary>
        </div>
    );
};

export default McpToolCallRenderer;
