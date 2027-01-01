import { toolDecisionLabel } from "@/utils/toolOutcome";
import React, { createContext, useState, useCallback, useMemo, useEffect, useRef, useLayoutEffect, useContext } from "react";
import { Play, Loader2, CheckCircle, XCircle, Blocks, ChevronDown, ChevronUp, RotateCcw, Square, ArrowRight } from "lucide-react";
import { Button } from "@/components/ui/button";
import { ApprovalActions } from "./permission/ApprovalActions";
import { PendingMcpDetails } from "./permission/ToolCallDetails";
import { batchApprovalLabel, describeToolCall, parseJson } from "./permission/toolCallView";
import { Badge } from "@/components/ui/badge";
import { ShineBorder } from "@/components/magicui/shine-border";
import { MotionMetaRow, MotionStatusSlot, MotionToolCard } from "@/components/mcp-tool-components/McpToolMotion";
import { DEFAULT_SHINE_BORDER_CONFIG } from "@/utils/shineConfig";
import { invoke } from "@tauri-apps/api/core";
import { loadMcpToolCall } from "@/services/conversationResourceCache";
import { MCPToolCall } from "@/data/MCPToolCall";
import { MCPToolCallUpdateEvent } from "@/data/Conversation";
import { useAntiLeakage } from "@/contexts/AntiLeakageContext";
import { maskToolCall } from "@/utils/antiLeakage";
import { getErrorMessage } from "@/utils/error";
import { ToolReviewNotice } from "@/components/mcp-tool-components/ToolReviewNotice";
import { useIsToolCallHeld } from "@/hooks/useApprovalAttention";
import { noteToolReview, useToolReview } from "@/hooks/toolReviewStore";
import { useIsMobilePlatform } from "@/hooks/use-platform";

interface McpToolCallProps {
    /** Ask 过程页中用户主动选择了“手动处理”。 */
    manualReview?: boolean;
    onFailureContinued?: (callId: number) => void;
    serverName?: string;
    toolName?: string;
    parameters?: string;
    llmCallId?: string;
    status?: MCPToolCallUpdateEvent["status"];
    error?: string;
    conversationId?: number;
    messageId?: number;
    callId?: number; // If provided, this is an existing call
    mcpToolCallStates?: Map<number, MCPToolCallUpdateEvent>; // Global MCP states
    shiningMcpCallId?: number | null;
    isLastCall?: boolean; // 是否是消息中的最后一个工具调用
    isStreaming?: boolean; // 流式工具调用（LLM正在生成参数）
}

export type ExecutionState = "idle" | "pending" | "executing" | "success" | "failed" | "streaming" | "cancelled";

const ToolErrorContinueContext = createContext(true);

export const ToolErrorContinueProvider = ToolErrorContinueContext.Provider;

export const useToolErrorContinueEnabled = () => useContext(ToolErrorContinueContext);

export function stopMcpToolCall(callId: number) {
    return invoke<void>("stop_mcp_tool_call", { callId });
}

// The model receives the binary blocks separately. Keep the readable result in the card.
function displayToolResult(raw: string): string {
    if (!raw.includes('"image"')) return raw;
    try {
        const blocks = JSON.parse(raw);
        if (!Array.isArray(blocks) || !blocks.some(block => block?.type === "image")) return raw;
        const visible = blocks.filter(block => block?.type !== "image");
        if (!visible.length) return `返回了 ${blocks.length} 张图片`;
        if (visible.every(block => block?.type === "text" && typeof block.text === "string")) {
            return visible.map(block => block.text).join("\n");
        }
        return JSON.stringify(visible);
    } catch {
        return raw;
    }
}

export const JsonDisplay: React.FC<{ content: string; maxHeight?: string; className?: string }> = ({
    content,
    maxHeight = "120px",
    className = "",
}) => {
    const formattedJson = useMemo(() => {
        try {
            const parsed = JSON.parse(content);
            return JSON.stringify(parsed, null, 2);
        } catch {
            return content;
        }
    }, [content]);

    return (
        // overscroll-contain：触控滚到参数底部时不把滚动传给外层消息列表
        <div className={`${className} overflow-auto overscroll-contain`} style={{ maxHeight: maxHeight }}>
            <pre className="text-xs font-mono p-2 whitespace-pre-wrap break-words mt-0 mb-0 bg-muted text-foreground rounded-md">{formattedJson}</pre>
        </div>
    );
};

export const StatusIndicator: React.FC<{ state: ExecutionState }> = ({ state }) => {
    switch (state) {
        case "idle":
            return null;
        case "cancelled":
            return (
                <Badge variant="outline" className="flex items-center gap-1 ml-3">
                    已取消
                </Badge>
            );
        case "streaming":
            return (
                <Badge variant="secondary" className="flex items-center gap-1 ml-3">
                    <Loader2 className="h-3 w-3 animate-spin" />
                    生成中
                </Badge>
            );
        case "pending":
            return (
                <Badge variant="outline" className="flex items-center gap-1 ml-3">
                    待执行
                </Badge>
            );
        case "executing":
            return (
                <Badge variant="secondary" className="flex items-center gap-1 ml-3">
                    <Loader2 className="h-3 w-3 animate-spin" />
                    执行中
                </Badge>
            );
        case "success":
            return (
                <Badge
                    variant="default"
                    className="flex items-center gap-1 bg-success text-success-foreground border-success-border ml-3"
                >
                    <CheckCircle className="h-3 w-3 text-success-foreground" />
                    成功
                </Badge>
            );
        case "failed":
            return (
                <Badge variant="destructive" className="flex items-center gap-1 ml-3">
                    <XCircle className="h-3 w-3" />
                    失败
                </Badge>
            );
        default:
            return null;
    }
};

const McpToolCall: React.FC<McpToolCallProps> = ({
    manualReview = false,
    onFailureContinued,
    serverName = "未知服务器",
    toolName = "未知工具",
    parameters = "{}",
    llmCallId,
    status,
    error,
    conversationId,
    messageId,
    callId,
    mcpToolCallStates,
    shiningMcpCallId = null,
    isStreaming = false, // 默认非流式
}) => {
    const continueOnToolErrorEnabled = useToolErrorContinueEnabled();
    const [createdCallId, setCreatedCallId] = useState<number | null>(null);
    const matchedStateByLlmCallId = useMemo(() => {
        if (!mcpToolCallStates || !llmCallId || callId || createdCallId) {
            return undefined;
        }
        for (const state of mcpToolCallStates.values()) {
            if (state.llm_call_id === llmCallId) {
                return state;
            }
        }
        return undefined;
    }, [mcpToolCallStates, llmCallId, callId, createdCallId]);
    const effectiveCallId = callId ?? createdCallId ?? matchedStateByLlmCallId?.call_id ?? null;
    const metaOverride = (effectiveCallId && mcpToolCallStates ? mcpToolCallStates.get(effectiveCallId) : undefined) ?? matchedStateByLlmCallId;
    const effectiveServerName = metaOverride?.server_name ?? serverName;
    const effectiveToolName = metaOverride?.tool_name ?? toolName;
    const effectiveParameters = metaOverride?.parameters ?? parameters;

    // 防泄露模式
    const { enabled: antiLeakageEnabled, isRevealed } = useAntiLeakage();
    const shouldMask = antiLeakageEnabled && !isRevealed;

    // 脱敏处理
    const maskedData = useMemo(() => {
        if (!shouldMask) {
            return { serverName: effectiveServerName, toolName: effectiveToolName, parameters: effectiveParameters };
        }
        return maskToolCall(effectiveServerName, effectiveToolName, effectiveParameters);
    }, [shouldMask, effectiveServerName, effectiveToolName, effectiveParameters]);

    const displayServerName = maskedData.serverName;
    const displayToolName = maskedData.toolName;
    const displayParameters = maskedData.parameters;
    const headerTitle = `${displayServerName} - ${displayToolName}`;

    const protocolStatus = metaOverride?.status ?? status;
    const initialProtocolState: ExecutionState =
        protocolStatus === "pending" || protocolStatus === "executing" || protocolStatus === "success" || protocolStatus === "failed"
            ? protocolStatus
            : isStreaming
              ? "streaming"
              : "idle";
    const [executionState, setExecutionState] = useState<ExecutionState>(initialProtocolState);
    const [executionResult, setExecutionResult] = useState<string | null>(null);
    const [executionError, setExecutionError] = useState<string | null>(
        initialProtocolState === "failed" ? (error || "执行失败") : null
    );
    const toolReview = useToolReview(effectiveCallId);
    const isReviewing = toolReview?.phase === "reviewing";
    const [isRejecting, setIsRejecting] = useState(false);
    // 默认展开：流式调用和新工具调用默认展开，历史调用根据状态决定
    const shouldInitiallyExpand = isStreaming || !callId || initialProtocolState === "failed";
    const [isExpanded, setIsExpanded] = useState<boolean>(shouldInitiallyExpand);
    const [shouldRenderDetails, setShouldRenderDetails] = useState<boolean>(shouldInitiallyExpand);
    // 自动收起定时器引用
    const collapseTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
    // 用户手动展开后，后续自动收起不能覆盖用户正在查看详情的意图。
    const userExpandedRef = useRef(false);
    // 移除前端自动执行，避免与后端 detect_and_process_mcp_calls 的自动执行叠加

    const setAutoExpanded = useCallback((nextExpanded: boolean) => {
        if (nextExpanded) {
            setShouldRenderDetails(true);
        }
        if (!nextExpanded && userExpandedRef.current) {
            return;
        }
        setIsExpanded(nextExpanded);
        if (!nextExpanded) {
            setShouldRenderDetails(false);
        }
    }, []);

    // 监听全局MCP状态变化
    useEffect(() => {
        if (!mcpToolCallStates) return;

        if (!effectiveCallId) {
            return;
        }

        if (mcpToolCallStates.has(effectiveCallId)) {
            const globalState = mcpToolCallStates.get(effectiveCallId)!;

            // 同步全局状态到本地状态
            switch (globalState.status) {
                case "pending":
                    setExecutionState("pending");
                    setExecutionResult(null);
                    setExecutionError(null);
                    setAutoExpanded(true); // 待执行的调用默认展开
                    break;
                case "executing":
                    setExecutionState("executing");
                    setExecutionResult(null);
                    setExecutionError(null);
                    setAutoExpanded(true); // 执行中的调用默认展开
                    break;
                case "success":
                    setExecutionState("success");
                    setExecutionResult((prev) => globalState.result ?? prev ?? null);
                    setExecutionError(null);
                    // 成功后不改变展开状态，保持用户的选择或使用3秒自动收起逻辑
                    break;
                case "failed":
                    setExecutionState("failed");
                    // 检查是否为用户主动停止
                    if (globalState.error?.includes("Stopped by user")) {
                        setExecutionError("用户已停止");
                    } else {
                        setExecutionError(globalState.error || "执行失败");
                    }
                    setExecutionResult(null);
                    setAutoExpanded(!continueOnToolErrorEnabled); // 开启失败继续时，失败调用会自动续写并收起
                    break;
                case "unknown":
                default:
                    break;
            }
        }
    }, [mcpToolCallStates, effectiveCallId, conversationId, messageId, serverName, toolName, llmCallId, continueOnToolErrorEnabled, setAutoExpanded]);

    useEffect(() => {
        if (effectiveCallId || status !== "failed") {
            return;
        }
        setExecutionState("failed");
        setExecutionError(error || "执行失败");
        setExecutionResult(null);
        setAutoExpanded(true);
    }, [effectiveCallId, status, error, setAutoExpanded]);

    // 检查执行状态
    const isFailed = executionState === "failed";
    const isExecuting = executionState === "executing";
    const canExecute = (executionState === "idle" && !effectiveCallId) || isFailed;
    const isProtocolFailureWithoutCall = !effectiveCallId && isFailed && (status === "failed" || Boolean(error));
    const decision = isFailed ? toolDecisionLabel(metaOverride?.error ?? executionError ?? error) : undefined;
    const shouldHideFailedActions = isFailed && (continueOnToolErrorEnabled || Boolean(decision));
    const held = useIsToolCallHeld(
        metaOverride?.conversation_id ?? conversationId,
        executionState === "pending" ? effectiveCallId : null,
    );
    const pendingApproval = executionState === "pending" && (held || (manualReview && isReviewing));
    const approvalView = useMemo(() => pendingApproval
        ? describeToolCall(displayToolName, parseJson(displayParameters), displayServerName)
        : null, [pendingApproval, displayToolName, displayParameters, displayServerName]);
    const canShowExecutionActions = !pendingApproval && canExecute && !shouldHideFailedActions && !isProtocolFailureWithoutCall;
    const canReject = pendingApproval && Boolean(effectiveCallId);
    const canContinueWithError = isFailed && !shouldHideFailedActions && Boolean(effectiveCallId);
    // 移动端：执行/继续不挤在头部图标里，而是在头部下方常驻一行带文字的 44px 按钮（展开/收起都可用）
    const isMobilePlatform = useIsMobilePlatform();
    const showMobileActionRow = isMobilePlatform && !isExecuting && (canShowExecutionActions || canContinueWithError);
    const isRunning = effectiveCallId !== null && shiningMcpCallId === effectiveCallId; // 闪亮由全局 shine snapshot 决定

    // 如果提供了 callId，尝试获取已有的执行结果
    useEffect(() => {
        if (effectiveCallId && executionState === "idle") {
            const fetchExistingResult = async () => {
                try {
                    const result = await loadMcpToolCall(effectiveCallId);

                    if (result.status === "success") {
                        setExecutionResult((prev) => result.result ?? prev ?? null);
                        setExecutionError(null);
                        setExecutionState("success");
                        if (result.result) {
                            setAutoExpanded(false); // 历史成功默认收起
                        }
                    } else if (result.status === "failed") {
                        setExecutionError(result.error || "执行失败");
                        setExecutionResult(null);
                        setExecutionState("failed");
                        setAutoExpanded(!continueOnToolErrorEnabled);
                    } else if (result.status === "executing") {
                        setExecutionState("executing");
                        setExecutionResult(null);
                        setExecutionError(null);
                        setAutoExpanded(true);
                    } else if (result.status === "pending") {
                        setExecutionState("pending");
                        setExecutionResult(null);
                        setExecutionError(null);
                        setAutoExpanded(true);
                    }
                } catch (error) {
                    console.warn("Failed to fetch existing tool call result:", error);
                }
            };

            fetchExistingResult();
        }
    }, [effectiveCallId, executionState, continueOnToolErrorEnabled, setAutoExpanded]);

    useEffect(() => {
        if (executionState === "failed") {
            setAutoExpanded(!effectiveCallId && (status === "failed" || Boolean(error))
                ? true
                : !continueOnToolErrorEnabled);
        }
    }, [executionState, effectiveCallId, status, error, continueOnToolErrorEnabled, setAutoExpanded]);

    // 成功后3秒自动收起
    useEffect(() => {
        // 清除之前的定时器
        if (collapseTimerRef.current) {
            clearTimeout(collapseTimerRef.current);
            collapseTimerRef.current = null;
        }

        // 只有当状态变为 success 时才启动定时器
        if (executionState === "success") {
            collapseTimerRef.current = setTimeout(() => {
                setAutoExpanded(false);
            }, 3000);
        }

        return () => {
            if (collapseTimerRef.current) {
                clearTimeout(collapseTimerRef.current);
            }
        };
    }, [executionState, setAutoExpanded]);

    // 注意：后端 `detect_and_process_mcp_calls` 已根据助手配置自动执行，这里不再做自动执行

    // 展开/收起动画相关
    const contentRef = useRef<HTMLDivElement>(null);
    const innerContentRef = useRef<HTMLDivElement>(null);
    const [contentHeight, setContentHeight] = useState<number>(0);

    // 计算内容高度用于动画（使用内部容器的高度）
    useLayoutEffect(() => {
        const innerContent = innerContentRef.current;
        if (!shouldRenderDetails || !innerContent) {
            setContentHeight(0);
            return;
        }

        const resizeObserver = new ResizeObserver((entries) => {
            for (const entry of entries) {
                setContentHeight(entry.contentRect.height);
            }
        });
        resizeObserver.observe(innerContent);
        // 初始设置高度
        setContentHeight(innerContent.offsetHeight);
        return () => resizeObserver.disconnect();
    }, [shouldRenderDetails]);

    // 切换展开/收起状态，同时清除自动收起的定时器
    const handleToggleExpand = useCallback(() => {
        if (collapseTimerRef.current) {
            clearTimeout(collapseTimerRef.current);
            collapseTimerRef.current = null;
        }
        setIsExpanded((prev) => {
            const nextExpanded = !prev;
            if (nextExpanded) {
                setShouldRenderDetails(true);
            } else {
                setShouldRenderDetails(false);
            }
            userExpandedRef.current = nextExpanded;
            return nextExpanded;
        });
    }, []);

    const executeLabel = isFailed ? "重新执行" : "执行";
    const reviewReason = toolReview?.phase === "done" ? toolReview.reason.trim() : "";

    const handleReject = useCallback(async () => {
        if (!canReject || !effectiveCallId || isRejecting) return;
        setIsRejecting(true);
        try {
            if (isReviewing) {
                noteToolReview(effectiveCallId, {
                    phase: "done",
                    callId: effectiveCallId,
                    verdict: "cancelled",
                    reason: "用户已手动介入，已停止自动审核",
                });
            }
            await invoke("reject_mcp_tool_call", { callId: effectiveCallId });
            const reason = reviewReason || "用户拒绝执行";
            setExecutionState("failed");
            setExecutionError(reason.startsWith("用户拒绝执行") ? reason : `用户拒绝执行：${reason}`);
        } catch (rejectError) {
            setExecutionError(getErrorMessage(rejectError) || "拒绝失败");
        } finally {
            setIsRejecting(false);
        }
    }, [canReject, effectiveCallId, isRejecting, isReviewing, reviewReason]);

    const handleExecute = useCallback(async () => {
        if (!conversationId) {
            console.error("conversation_id is required for execution");
            return;
        }

        try {
            userExpandedRef.current = false;
            setShouldRenderDetails(true);
            setIsExpanded(true);
            setExecutionState("executing");
            setExecutionResult(null);
            setExecutionError(null);

            let currentCallId = effectiveCallId;
            if (isReviewing && currentCallId) {
                noteToolReview(currentCallId, {
                    phase: "done",
                    callId: currentCallId,
                    verdict: "cancelled",
                    reason: "用户已手动介入，已停止自动审核",
                });
            }

            // Create tool call if it doesn't exist
            if (!currentCallId) {
                const createdCall = await invoke<MCPToolCall>("create_mcp_tool_call", {
                    conversationId: conversationId,
                    messageId: messageId,
                    serverName: serverName,
                    toolName: toolName,
                    parameters,
                });
                currentCallId = createdCall.id;
                setCreatedCallId(currentCallId);
            }

            // Execute the tool call
            // 后端根据整轮工具状态决定是否续写，与卡片位置无关。
            const result = await invoke<MCPToolCall>("execute_mcp_tool_call", {
                callId: currentCallId,
                triggerContinuation: true,
                pendingOnly: !isFailed,
            });

            if (result.status === "success") {
                setExecutionResult((prev) => result.result ?? prev ?? null);
                setExecutionError(null);
                setExecutionState("success");
            } else if (result.status === "failed") {
                setExecutionError(result.error || "执行失败");
                setExecutionResult(null);
                setExecutionState("failed");
                setAutoExpanded(!continueOnToolErrorEnabled);
            } else if (result.status === "pending") {
                setExecutionState("pending");
                setExecutionResult(null);
                setExecutionError(null);
            } else if (result.status === "executing") {
                setExecutionState("executing");
                setExecutionResult(null);
                setExecutionError(null);
            }
        } catch (error) {
            const errorMessage = getErrorMessage(error) || "执行失败";
            setExecutionError(errorMessage);
            setExecutionState("failed");
            setAutoExpanded(!continueOnToolErrorEnabled);
        }
    }, [conversationId, messageId, serverName, toolName, parameters, effectiveCallId, isFailed, isReviewing, continueOnToolErrorEnabled, setAutoExpanded]);

    const handleStop = useCallback(async () => {
        if (!effectiveCallId) {
            console.error("Cannot stop: no tool call ID");
            return;
        }

        try {
            await stopMcpToolCall(effectiveCallId);
            // 状态会通过 mcp_tool_call_update 事件自动更新
        } catch (error) {
            const errorMessage = getErrorMessage(error) || "停止失败";
            console.error("Failed to stop tool call:", errorMessage);
            setExecutionError(errorMessage);
            setExecutionState("failed");
        }
    }, [effectiveCallId]);

    const [continuing, setContinuing] = useState(false);
    const handleContinueWithError = useCallback(async () => {
        if (!effectiveCallId) {
            console.error("Cannot continue: no tool call ID");
            return;
        }

        try {
            setContinuing(true);
            await invoke("continue_with_error", { callId: effectiveCallId, errorMessage: executionError });
            onFailureContinued?.(effectiveCallId);
        } catch (error) {
            const errorMessage = getErrorMessage(error) || "继续失败";
            console.error("Failed to continue with error:", errorMessage);
            setExecutionError(errorMessage);
        } finally {
            setContinuing(false);
        }
    }, [effectiveCallId, executionError, onFailureContinued]);

    const renderResult = () => {
        // 防泄露模式：结果也需要脱敏
        const displayResult = executionResult && (shouldMask ? "******" : displayToolResult(executionResult));
        const displayError = shouldMask && executionError ? "******" : executionError;

        if (displayResult) {
            return (
                <MotionMetaRow show={Boolean(displayResult)} className="mt-2">
                    <span className="text-xs text-muted-foreground">结果:</span>
                    <JsonDisplay content={displayResult} maxHeight="288px" className="mt-1" />
                </MotionMetaRow>
            );
        }

        if (displayError) {
            return (
                <MotionMetaRow show={Boolean(displayError)} className="mt-2">
                    <span className="text-xs text-muted-foreground">错误:</span>
                    <JsonDisplay content={displayError} maxHeight="200px" className="mt-1" />
                </MotionMetaRow>
            );
        }

        return null;
    };

    if (onFailureContinued && !decision) {
        return <div className="px-4 pb-2 text-sm">
            <div className="break-words font-medium">{displayServerName} · {displayToolName}</div>
            <div className="my-2 whitespace-pre-wrap break-all text-xs text-destructive" role="alert">
                {shouldMask ? "******" : executionError}
            </div>
            <details className="text-xs"><summary className="cursor-pointer">查看参数</summary>
                <JsonDisplay content={displayParameters} />
            </details>
            <div className="ask-actions flex justify-end gap-2 pt-2">
                <Button size="sm" variant="outline" disabled={!isFailed || continuing} onClick={handleContinueWithError}>以错误继续</Button>
                <Button size="sm" disabled={!isFailed || continuing} onClick={handleExecute}>重试</Button>
            </div>
        </div>;
    }

    return (
        <MotionToolCard data-reminder-card="" animateEntrance={isRunning || isStreaming}>
            {(isRunning || isStreaming) && (
                <ShineBorder
                    shineColor={DEFAULT_SHINE_BORDER_CONFIG.shineColor}
                    borderWidth={DEFAULT_SHINE_BORDER_CONFIG.borderWidth}
                    duration={DEFAULT_SHINE_BORDER_CONFIG.duration}
                />
            )}
            <div className="flex items-start justify-between gap-2">
                <button
                    type="button"
                    className="flex min-h-11 min-w-0 flex-1 items-start gap-2 rounded-md p-1 text-left text-sm hover:bg-muted/60"
                    title={isExpanded ? "收起完整工具名与参数" : "展开完整工具名与参数"}
                    aria-expanded={isExpanded}
                    data-aipp-slot="mcp-tool-call-header"
                    onClick={handleToggleExpand}
                >
                    <Blocks className="mt-0.5 h-4 w-4 flex-shrink-0" />
                    <span className={`min-w-0 flex-1 ${isExpanded ? "break-words whitespace-normal" : "truncate"}`} title={headerTitle}>
                        <span title={displayServerName}>{displayServerName}</span>
                        <span className="text-xs font-bold text-muted-foreground"> - </span>
                        <span title={displayToolName}>{displayToolName}</span>
                    </span>
                </button>
                <div className="flex flex-shrink-0 flex-wrap items-center justify-end gap-1">
                    <MotionStatusSlot stateKey={executionState} present={executionState !== "idle"}>
                        {decision ? <Badge variant="outline">{decision}</Badge> : <StatusIndicator state={executionState} />}
                    </MotionStatusSlot>
                    {isExecuting && (
                        <Button
                            onClick={handleStop}
                            size="sm"
                            variant="ghost"
                            className="h-11 w-11 min-h-11 min-w-11 p-0 flex-shrink-0 text-destructive"
                            iconLabel="停止"
                        >
                            <Square className="h-4 w-4 fill-current" />
                        </Button>
                    )}
                    {!isMobilePlatform && !isExpanded && canShowExecutionActions && (
                        <Button
                            onClick={handleExecute}
                            disabled={isExecuting || isRejecting}
                            size="sm"
                            variant="ghost"
                            className="h-11 w-11 min-h-11 min-w-11 p-0 flex-shrink-0"
                            iconLabel={executeLabel}
                        >
                            {isExecuting ? (
                                <Loader2 className="h-4 w-4 animate-spin" />
                            ) : isFailed ? (
                                <RotateCcw className="h-4 w-4" />
                            ) : (
                                <Play className="h-4 w-4" />
                            )}
                        </Button>
                    )}
                    {!isMobilePlatform && !isExpanded && canContinueWithError && (
                        <Button
                            onClick={handleContinueWithError}
                            size="sm"
                            variant="ghost"
                            className="h-11 w-11 min-h-11 min-w-11 p-0 flex-shrink-0"
                            iconLabel="以错误继续对话"
                        >
                            <ArrowRight className="h-4 w-4" />
                        </Button>
                    )}
                    <Button
                        onClick={handleToggleExpand}
                        size="sm"
                        variant="ghost"
                        className="h-11 w-11 min-h-11 min-w-11 p-0 flex-shrink-0"
                        iconLabel={isExpanded ? "收起详情" : "展开详情"}
                    >
                        {isExpanded ? <ChevronUp className="h-4 w-4" /> : <ChevronDown className="h-4 w-4" />}
                    </Button>
                </div>
            </div>

            {showMobileActionRow && (
                <div className="mt-1 flex flex-wrap items-center gap-2" data-aipp-slot="mcp-tool-call-mobile-actions">
                    {canShowExecutionActions && (
                        <Button
                            onClick={handleExecute}
                            disabled={isRejecting}
                            size="sm"
                            className="flex min-h-11 items-center gap-1 px-4"
                        >
                            {isFailed ? <RotateCcw className="h-4 w-4" /> : <Play className="h-4 w-4" />}
                            {executeLabel}
                        </Button>
                    )}
                    {canContinueWithError && (
                        <Button
                            onClick={handleContinueWithError}
                            size="sm"
                            variant="outline"
                            className="flex min-h-11 items-center gap-1 px-4"
                            aria-label="以错误继续对话"
                        >
                            <ArrowRight className="h-4 w-4" />
                            继续
                        </Button>
                    )}
                </div>
            )}

            {/* 带动画的可折叠内容区域 */}
            <div
                ref={contentRef}
                className="overflow-hidden transition-all duration-300 ease-in-out"
                style={{
                    height: isExpanded ? `${contentHeight}px` : '0px',
                    opacity: isExpanded ? 1 : 0,
                }}
            >
                {shouldRenderDetails ? (
                    <div ref={innerContentRef} className="mt-2 space-y-2 max-w-full overflow-hidden">
                        <ToolReviewNotice callId={effectiveCallId} />
                        {approvalView ? <PendingMcpDetails view={approvalView} parameters={displayParameters} /> : <div className="max-w-full overflow-hidden">
                            <span className="text-xs font-medium mb-1 text-muted-foreground">参数:</span>
                            <JsonDisplay content={displayParameters} maxHeight="120px" className="mt-1" />
                        </div>}
                        {canShowExecutionActions && !showMobileActionRow && (
                            <div className="flex items-center gap-2">
                                {isExecuting ? (
                                    <>
                                        <Button
                                            onClick={handleStop}
                                            size="sm"
                                            variant="ghost"
                                            className="flex min-h-11 items-center gap-1 px-3 text-xs text-destructive"
                                            title="停止"
                                        >
                                            <Square className="h-3 w-3 fill-current" />
                                            停止
                                        </Button>
                                    </>
                                ) : (
                                    <>
                                        <Button
                                            onClick={handleExecute}
                                            disabled={isRejecting}
                                            size="sm"
                                            className="flex min-h-11 items-center gap-1 px-3 text-xs"
                                        >
                                            {isFailed ? (
                                                <RotateCcw className="h-3 w-3" />
                                            ) : (
                                                <Play className="h-3 w-3" />
                                            )}
                                            {executeLabel}
                                        </Button>
                                        {isFailed && !shouldHideFailedActions && (
                                            <Button
                                                onClick={handleContinueWithError}
                                                size="sm"
                                                variant="outline"
                                                className="flex min-h-11 items-center gap-1 px-3 text-xs"
                                            >
                                                <ArrowRight className="h-3 w-3" />
                                                以错误继续
                                            </Button>
                                        )}
                                    </>
                                )}
                            </div>
                        )}
                        <div className="max-w-full overflow-hidden">{renderResult()}</div>
                    </div>
                ) : null}
            </div>
            {pendingApproval && (
                <div className="mt-2">
                    <ApprovalActions toolName={toolName} source={effectiveCallId && !isReviewing ? { call_id: effectiveCallId } : undefined} disabled={isRejecting} actions={[
                        canReject && { role: "deny", onClick: handleReject },
                        { role: "allow", label: batchApprovalLabel(approvalView?.changes), onClick: handleExecute },
                    ]} />
                </div>
            )}
        </MotionToolCard>
    );
};

export default McpToolCall;
