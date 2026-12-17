import { GroupAgentCard, GroupOperationCard } from "@/components/butler/GroupPermissionCard";
import { useEffect, useMemo, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { useFocusedWindow } from "@/hooks/useFocusedWindow";
import { pluginRuntime, type LoadedPlugin } from "@/services/PluginRuntime";
import type { InlineInteractionItem } from "@/components/ConversationUI";
import {
    AcpPermissionDialog,
    agentPermissionTitle,
    OperationPermissionDialog,
} from "../components/OperationPermissionDialog";
import {
    AskUserQuestionCard,
    PreviewFileCard,
} from "../components/InlineInteractionCards";
import {
    useAcpPermission,
    useOperationPermission,
} from "./useOperationPermission";
import { useApprovalSurface } from "./useApprovalAttention";
import { useAcpElicitation } from "./useAcpElicitation";
import { useAskUserQuestion, usePreviewFile } from "./useInlineInteraction";
import { useVaultUseRequests } from "./useVaultUseRequests";
import { useVaultInputRequests } from "./useVaultInputRequests";
import { vaultInlineItems } from "../components/conversation/VaultUseCard";
import { vaultInputInlineItems } from "../components/conversation/VaultInputCard";

const EMPTY_INLINE_INTERACTION_ITEMS: InlineInteractionItem[] = [];

export function useChatWindowPlugins() {
    const [pluginList, setPluginList] = useState<LoadedPlugin[]>([]);
    useEffect(() => {
        let mounted = true;
        const loadPlugins = async (forceReload = false) => {
            try {
                const plugins = forceReload
                    ? await pluginRuntime.reloadPlugins()
                    : await pluginRuntime.loadPlugins();
                if (mounted) {
                    setPluginList(plugins);
                }
            } catch (error) {
                console.error("[ChatUIWindow] Failed to load plugins:", error);
                if (mounted) {
                    setPluginList([]);
                }
            }
        };
        loadPlugins();

        const unlistenRegistryChanged = listen("plugin_registry_changed", () => {
            loadPlugins(true);
        });

        return () => {
            mounted = false;
            unlistenRegistryChanged.then((unlisten) => unlisten());
        };
    }, []);
    return pluginList;
}

export function useChatInteractions(selectedConversation: string, ask = false) {
    // 空白 Ask 不接管其他窗口的审批或提问。
    const conversationId = selectedConversation ? Number(selectedConversation) : (ask ? 0 : undefined);
    // 只为当前会话弹审批（权限弹窗与工具调用确认卡片），聚焦时这个会话的审批不再发系统通知。
    useApprovalSurface(conversationId ? [conversationId] : []);

    const focused = useFocusedWindow();
    const acceptBackgroundRequests = !ask && focused;

    const inlineConversationIds = ask && conversationId ? [conversationId] : undefined;
    // 操作权限对话框
    const {
        inlineRequests: operations, removeRequestById: removeOperation,
        pendingRequest,
        isDialogOpen,
        decisionError,
        isSubmitting,
        handleDecision,
    } = useOperationPermission({
        inlineConversationIds,
        acceptBackgroundRequests,
        conversationId,
    });
    const {
        inlineRequests: agents, removeRequestById: removeAgent,
        pendingRequest: pendingAcpRequest,
        isDialogOpen: isAcpDialogOpen,
        decisionError: acpDecisionError,
        isSubmitting: isAcpSubmitting,
        handleDecision: handleAcpDecision,
    } = useAcpPermission({
        inlineConversationIds,
        acceptBackgroundRequests,
        conversationId,
    });
    const {
        questionRequest: elicitationQuestionRequest,
        decisionError: elicitationDecisionError,
        handleSubmit: handleElicitationSubmit,
        handleCancel: handleElicitationCancel,
    } = useAcpElicitation({
        conversationId,
    });
    const {
        pendingRequest: pendingAskUserRequest,
        isDialogOpen: isAskUserDialogOpen,
        viewMode: askUserViewMode,
        completedAnswers: askUserCompletedAnswers,
        readOnly: isAskUserReadOnly,
        callId: askUserCallId,
        messageId: askUserMessageId,
        handleSubmit: handleAskUserSubmit,
        handleCancel: handleAskUserCancel,
    } = useAskUserQuestion({
        conversationId,
    });
    const {
        pendingRequest: pendingPreviewFileRequest,
        isDialogOpen: isPreviewFileDialogOpen,
        callId: previewFileCallId,
        messageId: previewFileMessageId,
        handleOpenChange: handlePreviewFileOpenChange,
        reopenPersistedPreview: reopenPersistedPreviewFile,
    } = usePreviewFile({
        conversationId,
    });
    const { requests: vaultUseRequests, respond: respondVaultUse } = useVaultUseRequests(conversationId || null);
    const vaultInput = useVaultInputRequests(conversationId || null);
    const inlineInteractionItems = useMemo(() => {
        const items: InlineInteractionItem[] = [];
        items.push(...vaultInlineItems(vaultUseRequests, respondVaultUse));
        items.push(...vaultInputInlineItems(vaultInput.requests, vaultInput.submit, vaultInput.decline));
        if (isAskUserDialogOpen && pendingAskUserRequest) {
            items.push({
                key: `ask-user-question-${pendingAskUserRequest.request_id}`,
                callId: askUserCallId,
                messageId: askUserMessageId,
                content: (
                    <AskUserQuestionCard
                        request={pendingAskUserRequest}
                        isOpen={isAskUserDialogOpen}
                        viewMode={askUserViewMode}
                        completedAnswers={askUserCompletedAnswers}
                        readOnly={isAskUserReadOnly}
                        onSubmit={handleAskUserSubmit}
                        onCancel={handleAskUserCancel}
                    />
                ),
            });
        }
        if (elicitationQuestionRequest) {
            items.push({
                key: `acp-elicitation-${elicitationQuestionRequest.request_id}`,
                callId: null,
                messageId: null,
                content: (
                    <AskUserQuestionCard
                        request={elicitationQuestionRequest}
                        isOpen
                        viewMode="questionnaire"
                        errorMessage={elicitationDecisionError}
                        onSubmit={handleElicitationSubmit}
                        onCancel={handleElicitationCancel}
                    />
                ),
            });
        }
        if (isPreviewFileDialogOpen && pendingPreviewFileRequest) {
            items.push({
                key: `preview-file-${pendingPreviewFileRequest.request_id}`,
                callId: previewFileCallId,
                messageId: previewFileMessageId,
                content: (
                    <PreviewFileCard
                        request={pendingPreviewFileRequest}
                        isOpen={isPreviewFileDialogOpen}
                        onOpenChange={handlePreviewFileOpenChange}
                    />
                ),
            });
        }
        return items.length === 0 ? EMPTY_INLINE_INTERACTION_ITEMS : items;
    }, [
        askUserCallId,
        askUserCompletedAnswers,
        askUserMessageId,
        askUserViewMode,
        elicitationDecisionError,
        elicitationQuestionRequest,
        handleAskUserCancel,
        handleAskUserSubmit,
        handleElicitationCancel,
        handleElicitationSubmit,
        handlePreviewFileOpenChange,
        isAskUserDialogOpen,
        isAskUserReadOnly,
        isPreviewFileDialogOpen,
        pendingAskUserRequest,
        pendingPreviewFileRequest,
        previewFileCallId,
        previewFileMessageId,
        respondVaultUse,
        vaultInput.decline,
        vaultInput.requests,
        vaultInput.submit,
        vaultUseRequests,
    ]);
    const hasInlineInteraction = inlineInteractionItems.length > 0;

    const permissionDialogs = (
        <>
            <OperationPermissionDialog
                request={pendingRequest}
                isOpen={isDialogOpen}
                isSubmitting={isSubmitting}
                errorMessage={decisionError}
                onDecision={handleDecision}
            />
            <AcpPermissionDialog
                request={pendingAcpRequest}
                isOpen={isAcpDialogOpen}
                isSubmitting={isAcpSubmitting}
                errorMessage={acpDecisionError}
                onDecision={handleAcpDecision}
            />
        </>
    );
    const askTasks: InlineInteractionItem[] = [];
    if (ask) {
        for (const request of operations) askTasks.push({
            key: "operation-" + request.request_id, label: [request.assistant_name, "操作审批"].filter(Boolean).join(" · "),
            content: <GroupOperationCard request={request} remove={removeOperation} />,
        });
        for (const request of agents) askTasks.push({
            key: "agent-" + request.request_id, label: [request.assistant_name, agentPermissionTitle(request.agent_kind)].filter(Boolean).join(" · "),
            content: <GroupAgentCard request={request} remove={removeAgent} />,
        });
        for (const item of inlineInteractionItems) {
            if (item.key.startsWith("preview-file-")) continue;
            if (item.key.startsWith("ask-user-question-") && isAskUserReadOnly) continue;
            const label = item.key.startsWith("vault-use-") ? "保险箱审批"
                : item.key.startsWith("vault-input-") ? "填写凭据" : "需要你回答";
            askTasks.push({ ...item, label });
        }
    }
    return { permissionDialogs, inlineInteractionItems, hasInlineInteraction, isPreviewFileDialogOpen, reopenPersistedPreviewFile, askTasks };
}
