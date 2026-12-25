import React, { memo } from "react";
import type { MessageScrollAlign } from "./scrollHighlight";
import VirtuosoMessageList from "./VirtuosoMessageList";
import NewChatComponent from "../NewChatComponent";
import { AgentActivityEvent, Message, StreamEvent } from "../../data/Conversation";
import { AssistantListItem } from "../../data/Assistant";
import type { ConversationWorkspaceInput } from "../../data/AgentWorkspace";
import type { InlineInteractionItem } from "../ConversationUI";

export interface ConversationContentProps {
    conversationId: string;
    historyLoaded?: boolean;
    resetHistory?: Message[];
    butlerBubbleMotion?: boolean;
    isMobile?: boolean;
    quickChat?: boolean;
    // MessageList props
    allDisplayMessages: Message[];
    streamingMessages: Map<number, StreamEvent>;
    shiningMessageIds: Set<number>;
    shiningMcpCallId: number | null;
    reasoningExpandStates: Map<number, boolean>;
    mcpToolCallStates: Map<number, any>;
    agentActivities?: Map<string, AgentActivityEvent>;
    generationGroups: Map<string, any>;
    selectedVersions: Map<string, number>;
    getGenerationGroupControl: (message: Message) => any;
    handleGenerationVersionChange: (groupId: string, versionIndex: number) => void;
    onCodeRun: (lang: string, inputStr: string) => void;
    onMessageRegenerate: (messageId: number) => void;
    onMessageEdit: (message: Message) => void;
    onMessageFork: (messageId: number) => void;
    onQueuedMessagePromote?: (queueId: number) => void;
    onQueuedMessageSendNow?: (queueId: number) => void;
    onQueuedMessageCancel?: (queueId: number) => void;
    onToggleReasoningExpand: (messageId: number) => void;
    inlineInteractionItems?: InlineInteractionItem[];
    allowFeishuDebugResend?: boolean;
    renderMessageActions?: (message: Message) => React.ReactNode;
    actionableAgentPlanMessageId?: number | null;
    agentPlanModeSwitching?: boolean;
    onContinueAgentPlan?: () => void;
    onApproveAgentPlan?: () => void;
    scrollContainerRef?: React.RefObject<HTMLDivElement | null>;
    pendingScrollMessageId?: number | null;
    pendingScrollAlign?: MessageScrollAlign;
    clearPendingScrollMessageId?: (messageId: number | null) => void;
    setShiningMessageIds?: React.Dispatch<React.SetStateAction<Set<number>>>;
    onScrollStateChange?: (container?: HTMLDivElement | null) => void;
    smartScroll?: (forceScroll?: boolean, behaviorOverride?: ScrollBehavior) => void;
    // NewChatComponent props
    mobileAssistantTarget?: HTMLElement | null;
    selectedAssistant: number;
    assistants: AssistantListItem[] | null;
    setSelectedAssistant: (assistantId: number) => void;
    selectedModel?: string;
    selectedEffort?: string;
    onAgentConfigChange?: (model: string, effort: string) => void;
    onInitialWorkspacesChange?: (entries: ConversationWorkspaceInput[]) => void;
}

const ConversationContent: React.FC<ConversationContentProps> = memo(({
    conversationId,
    historyLoaded = false,
    resetHistory,
    butlerBubbleMotion = false,
    isMobile = false,
    quickChat = false,
    // MessageList props
    allDisplayMessages,
    streamingMessages,
    shiningMessageIds,
    shiningMcpCallId,
    reasoningExpandStates,
    mcpToolCallStates,
    agentActivities = new Map(),
    generationGroups,
    selectedVersions,
    getGenerationGroupControl,
    handleGenerationVersionChange,
    onCodeRun,
    onMessageRegenerate,
    onMessageEdit,
    onMessageFork,
    onQueuedMessagePromote,
    onQueuedMessageSendNow,
    onQueuedMessageCancel,
    onToggleReasoningExpand,
    inlineInteractionItems,
    allowFeishuDebugResend = false,
    renderMessageActions,
    actionableAgentPlanMessageId = null,
    agentPlanModeSwitching = false,
    onContinueAgentPlan,
    onApproveAgentPlan,
    scrollContainerRef,
    pendingScrollMessageId = null,
    pendingScrollAlign,
    clearPendingScrollMessageId,
    setShiningMessageIds,
    onScrollStateChange,
    smartScroll,
    // NewChatComponent props
    mobileAssistantTarget,
    selectedAssistant,
    assistants,
    setSelectedAssistant,
    selectedModel = "",
    selectedEffort = "",
    onAgentConfigChange = () => {},
    onInitialWorkspacesChange,
}) => {
    const sharedMessageListProps = {
        isMobile,
        answerOnly: quickChat,
        allDisplayMessages,
        streamingMessages,
        shiningMessageIds,
        shiningMcpCallId,
        reasoningExpandStates,
        mcpToolCallStates,
        agentActivities,
        generationGroups,
        selectedVersions,
        getGenerationGroupControl,
        handleGenerationVersionChange,
        onCodeRun,
        onMessageRegenerate,
        onMessageEdit,
        onMessageFork,
        onQueuedMessagePromote,
        onQueuedMessageSendNow,
        onQueuedMessageCancel,
        onToggleReasoningExpand,
        inlineInteractionItems,
        allowFeishuDebugResend,
        renderMessageActions,
        actionableAgentPlanMessageId,
        agentPlanModeSwitching,
        onContinueAgentPlan,
        onApproveAgentPlan,
    };

    if (conversationId) {
        return (
            <>
                {scrollContainerRef
                    && clearPendingScrollMessageId
                    && setShiningMessageIds
                    && smartScroll ? (
                    <VirtuosoMessageList
                        {...sharedMessageListProps}
                        conversationId={conversationId}
                        resetHistory={resetHistory}
                        historyLoaded={historyLoaded}
                        butlerBubbleMotion={butlerBubbleMotion}
                        scrollContainerRef={scrollContainerRef}
                        pendingScrollMessageId={pendingScrollMessageId}
                        pendingScrollAlign={pendingScrollAlign}
                        clearPendingScrollMessageId={
                            clearPendingScrollMessageId
                        }
                        setShiningMessageIds={setShiningMessageIds}
                        onScrollStateChange={onScrollStateChange}
                        smartScroll={smartScroll}
                    />
                ) : null}
            </>
        );
    }

    return (
        <NewChatComponent
            quickChat={quickChat}
            mobileAssistantTarget={mobileAssistantTarget}
            selectedAssistant={selectedAssistant}
            assistants={assistants}
            setSelectedAssistant={setSelectedAssistant}
            selectedModel={selectedModel}
            selectedEffort={selectedEffort}
            onAgentConfigChange={onAgentConfigChange}
            onInitialWorkspacesChange={onInitialWorkspacesChange}
        />
    );
});

ConversationContent.displayName = "ConversationContent";

export default ConversationContent;
