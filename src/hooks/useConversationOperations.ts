import type { ComposerSnapshot } from "./composerDraft";
import { newComposerMessage, type ComposerReceipt } from "@/utils/composerMessage";
import { useCallback, useLayoutEffect, useRef, useState } from "react";
import type { ButlerQuoteState } from "@/components/butler/ButlerQuote";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { throttle } from "lodash";
import { Message, Conversation, FileInfo, QueuedConversationMessage } from "../data/Conversation";
import { AssistantListItem } from "../data/Assistant";
import { extractAssistantFromMessage } from "../utils/assistantMentions";
import useConversationManager from "./useConversationManager";
import { useIsMobilePlatform } from "./use-platform";
import { isMobileExecutableAssistantType } from "../lib/mobileUnsupported";
import { AskAiResponse, describeAskAiError } from "../lib/askAiError";
import { splitTurnContext, withTurnContext } from "../utils/turnContext";
import type { ArtifactRunBinding } from "../components/chat-sidebar/types";
import { artifactPreviewTarget } from "@/components/artifact/artifactPane";
import type { ConversationWorkspaceInput } from "@/data/AgentWorkspace";

export interface UseConversationOperationsProps {
    conversation?: Conversation;
    viewConversationId?: string;
    recoverDraft?: (snapshot: ComposerSnapshot, key: string) => void;
    submittedSelections?: ComposerSnapshot["selections"];
    onQueuedAccepted?: (row: QueuedConversationMessage) => void;
    onComposerMessage?: (row: Message) => void;
    onComposerResult?: (key: string, receipt: ComposerReceipt) => boolean | void;
    selectedAssistant: number;
    assistants: AssistantListItem[];
    onMessageSaved: (messageId: number) => void;
    inputText: string;
    setInputText: React.Dispatch<React.SetStateAction<string>>;
    fileInfoList?: FileInfo[];
    clearFileInfoList: () => void;
    /** Puts the files of a failed send back into an empty composer. */
    returnFileInfoList?: (files: FileInfo[]) => void;
    aiIsResponsing: boolean;
    setAiIsResponsing: (isResponsing: boolean) => void;
    onChangeConversationId: (conversationId: string) => void;
    setShiningMessageIds: React.Dispatch<React.SetStateAction<Set<number>>>;
    setManualShineMessage: (messageId: number | null) => void;
    updateShiningMessages: () => void;
    clearShiningMessages: () => void;
    assistantTypePluginMap: Map<number, any>;
    assistantRunApi: any;
    busySendBehavior?: "queue" | "interrupt";
    quietRuntimeErrors?: boolean;
    selectedAgentModel?: string;
    selectedAgentEffort?: string;
    codexOverrides?: { approval_policy?: string; sandbox?: string; collaboration_mode?: string };
    claudePermissionMode?: string;
    initialReviewMode?: "off" | "auto_model" | "always";
    /** 管家会话中的引用回复：发送时携带稳定身份，发送后清除 */
    quote?: ButlerQuoteState["quote"];
    setQuote?: ButlerQuoteState["setQuote"];
    draftSubmission?: { current: string | undefined };
    initialWorkspaces?: ConversationWorkspaceInput[];
}

export interface UseConversationOperationsReturn {
    // 对话管理
    handleDeleteConversationSuccess: () => void;

    // 消息操作
    handleMessageRegenerate: (regenerateMessageId: number) => void;
    handleMessageEdit: (message: Message) => void;
    handleMessageFork: (messageId: number) => void;
    handleEditSave: (content: string) => void;
    handleEditSaveAndRegenerate: (content: string) => void;
    handleSend: (
        emptyPrompt?: string,
        busyOverride?: "queue" | "interrupt",
        direct?: { prompt: string },
        composed?: { prompt: string; onClear?: () => void; onRestore?: () => void },
    ) => void;
    sendAgentCommand: (prompt: string) => Promise<void>;
    handleArtifact: (lang: string, inputStr: string, binding?: ArtifactRunBinding) => void;

    // 编辑对话框状态
    editDialogIsOpen: boolean;
    editingMessage: Message | null;
    closeEditDialog: () => void;

    // 标题编辑
    titleEditDialogIsOpen: boolean;
    openTitleEditDialog: () => void;
    closeTitleEditDialog: () => void;
}

export function useConversationOperations({
    conversation,
    recoverDraft, submittedSelections,
    viewConversationId, onComposerMessage, onComposerResult, onQueuedAccepted,
    selectedAssistant,
    assistants,
    onMessageSaved,
    inputText,
    setInputText,
    fileInfoList,
    clearFileInfoList,
    returnFileInfoList,
    aiIsResponsing,
    setAiIsResponsing,
    onChangeConversationId,
    setShiningMessageIds: _setShiningMessageIds,
    setManualShineMessage,
    updateShiningMessages,
    clearShiningMessages,
    assistantTypePluginMap,
    assistantRunApi,
    busySendBehavior = "queue",
    quietRuntimeErrors = false,
    selectedAgentModel = "",
    selectedAgentEffort = "",
    codexOverrides,
    claudePermissionMode,
    initialReviewMode,
    quote = null,
    setQuote,
    draftSubmission,
    initialWorkspaces,
}: UseConversationOperationsProps): UseConversationOperationsReturn {
    const isMobilePlatform = useIsMobilePlatform();
    const viewId = viewConversationId ?? String(conversation?.id ?? "");
    const latestComposer = useRef({ viewId, fileInfoList });
    latestComposer.current = { viewId, fileInfoList };
    // 管家发送回执跟随原草稿，切走后也能恢复；同一草稿再次发送后，旧回执失效。
    const localSubmission = useRef<string | undefined>(undefined);
    const lastQuoteSubmission = draftSubmission ?? localSubmission;
    useLayoutEffect(() => () => { localSubmission.current = undefined; }, [viewId]);
    const clearSubmittedQuote = () => {
        if (quote) setQuote?.(current => current === quote ? null : current);
    };
    const clearAcceptedMobileInput = () => {
        setInputText(current => current === inputText ? "" : current);
        if (latestComposer.current.viewId === viewId && latestComposer.current.fileInfoList === fileInfoList) clearFileInfoList();
    };

    const beginSend = (
        text: string,
        direct: { prompt: string } | undefined,
        composed?: { onClear?: () => void },
    ) => {
        if (direct || !onComposerMessage) return;
        const row = newComposerMessage(conversation?.id ?? 0, text, fileInfoList, quote);
        onComposerMessage(row);
        lastQuoteSubmission.current = row.clientRequestId;
        clearSubmittedQuote();
        // 桌面端文字与附件一起随气泡离开输入框（附件已画在气泡里）；回执要等后端处理完附件，不能等它再清。
        if (!isMobilePlatform) {
            setInputText("");
            composed?.onClear?.();
            if (fileInfoList?.length) clearFileInfoList();
        }
        return row.clientRequestId;
    };
    const finishSend = (
        key: string | undefined,
        receipt: ComposerReceipt,
        composed?: { onClear?: () => void; onRestore?: () => void },
    ) => {
        if (!key) return;
        const accepted = onComposerResult?.(key, receipt);
        if (receipt.error && !accepted) {
            if (recoverDraft && !isMobilePlatform) {
                recoverDraft({ text: inputText, files: fileInfoList ?? [], quote, selections: submittedSelections ?? [] }, key);
                return accepted;
            }
            if (draftSubmission && draftSubmission.current !== key) return accepted;
            // setInputText is bound to the draft in which this submission was made.
            setInputText(text => text || inputText);
            composed?.onRestore?.();
            if (quote && lastQuoteSubmission.current === key) setQuote?.(current => current ?? quote);
            if (!isMobilePlatform && fileInfoList?.length && (draftSubmission || latestComposer.current.viewId === viewId)) {
                returnFileInfoList?.(fileInfoList);
            }
            return accepted;
        }
        // 桌面管家已在发送时清空。成功回执到达时用户可能正在选下一份附件。
        if (draftSubmission && !isMobilePlatform) return accepted;
        if (isMobilePlatform) {
            setInputText(text => text === inputText ? "" : text);
            composed?.onClear?.();
        }
        const current = latestComposer.current;
        if (current.viewId === viewId) {
            if (current.fileInfoList === fileInfoList) clearFileInfoList();
        }
        return accepted;
    };

    // 对话标题管理相关状态
    const [titleEditDialogIsOpen, setTitleEditDialogIsOpen] = useState<boolean>(false);

    // 消息编辑相关状态
    const [editDialogIsOpen, setEditDialogIsOpen] = useState<boolean>(false);
    const [editingMessage, setEditingMessage] = useState<Message | null>(null);
    useLayoutEffect(() => {
        setEditingMessage(null);
        setEditDialogIsOpen(false);
        setTitleEditDialogIsOpen(false);
    }, [viewId]);

    // 对话管理相关操作
    const handleDeleteConversationSuccess = useCallback(() => {
        // 删除成功后清空会话ID，返回新建对话界面
        onChangeConversationId("");
    }, [onChangeConversationId]);

    // 消息重新生成处理
    const handleMessageRegenerate = useCallback(
        (regenerateMessageId: number) => {
            if (isMobilePlatform && navigator.onLine === false) return;
            // 设置AI响应状态
            setAiIsResponsing(true);

            // 点击的消息先闪亮，等待后端 activity_focus 接管
            setManualShineMessage(regenerateMessageId);

            invoke<AskAiResponse>("regenerate_ai", {
                messageId: regenerateMessageId,
            })
                .then((res) => {
                    if (res.error_message) throw new Error(res.error_message);
                })
                .catch((error) => {
                    console.error("Regenerate error:", error);
                    toast.error("重新生成失败", { description: describeAskAiError(error) });
                    setAiIsResponsing(false);
                    // Regenerate sets optimistic manual shine first; must clear on invoke failure.
                    clearShiningMessages();
                });
        },
        [isMobilePlatform, setAiIsResponsing, setManualShineMessage, clearShiningMessages],
    );

    // 消息分支处理函数
    const { forkConversation } = useConversationManager();
    const handleMessageFork = useCallback(
        async (messageId: number) => {
            if (!conversation?.id) {
                toast.error("无法分支对话：当前对话不存在");
                return;
            }

            try {
                const newConversationId = await forkConversation(conversation.id, messageId);
                toast.success("对话分支创建成功");
                // 导航到新对话
                onChangeConversationId(newConversationId.toString());
            } catch (error) {
                console.error("Fork conversation error:", error);
                toast.error("创建对话分支失败: " + error);
            }
        },
        [conversation?.id, forkConversation, onChangeConversationId]
    );

    // 消息编辑相关处理函数
    const handleMessageEdit = useCallback((message: Message) => {
        setEditingMessage(message);
        setEditDialogIsOpen(true);
    }, []);

    const closeEditDialog = useCallback(() => {
        setEditDialogIsOpen(false);
        setEditingMessage(null);
    }, []);

    const saveMessageEdit = useCallback(
        async (edited: string, regenerate: boolean) => {
            if (!editingMessage) return;
            // 编辑框里只有用户原话；保存时把原来的本轮附加上下文接回去，模型回放时仍然看得到当时附带的内容。
            const content = withTurnContext(edited, splitTurnContext(editingMessage.content).block);
            try {
                await invoke("update_message_content", { messageId: editingMessage.id, content });
            } catch (error) {
                toast.error("更新消息失败: " + error);
                return;
            }
            onMessageSaved(editingMessage.id);
            if (regenerate) handleMessageRegenerate(editingMessage.id);
            toast.success("消息已更新");
        },
        [editingMessage, handleMessageRegenerate, onMessageSaved],
    );

    // 代码运行处理
    const handleArtifact = useCallback((lang: string, inputStr: string, binding?: ArtifactRunBinding) => {
        const conversationId = conversation?.id;
        invoke("run_artifacts", { lang, inputStr, conversationId, ...binding, ...artifactPreviewTarget() })
            .then((res) => {
                console.log(res);
            })
            .catch((error) => {
                toast.error("运行失败: " + JSON.stringify(error));
            });
    }, [conversation?.id]);

    // 打开标题编辑对话框
    const openTitleEditDialog = useCallback(() => {
        setTitleEditDialogIsOpen(true);
    }, []);

    // 关闭标题编辑对话框
    const closeTitleEditDialog = useCallback(() => {
        setTitleEditDialogIsOpen(false);
    }, []);

    // 新对话界面的 Agent 会话级覆盖（模型/思考强度/审批策略/沙箱/模式），仅在当前选中助手一致时下发
    const buildAgentOverrides = (parsedAssistantId: number) => {
        const agentOverrideConfig: Record<string, string> = {};
        if (parsedAssistantId === +selectedAssistant) {
            if (selectedAgentEffort) {
                agentOverrideConfig.reasoning_effort = selectedAgentEffort;
                agentOverrideConfig.claude_effort = selectedAgentEffort;
            }
        }
        if (codexOverrides && parsedAssistantId === (conversation?.assistant_id ?? selectedAssistant)) {
            Object.assign(agentOverrideConfig, codexOverrides);
        }
        if (claudePermissionMode && parsedAssistantId === (conversation?.assistant_id ?? selectedAssistant)) {
            agentOverrideConfig.permission_mode = claudePermissionMode;
            delete agentOverrideConfig.collaboration_mode;
        }
        return {
            overrideModelId: parsedAssistantId === +selectedAssistant ? selectedAgentModel || undefined : undefined,
            overrideModelConfig: Object.keys(agentOverrideConfig).length > 0 ? agentOverrideConfig : undefined,
        };
    };

    /**
     * 界面动作（如详情面板的“压缩上下文”“生成提交信息”）直接给当前会话的助手发一条消息：
     * 不读写输入框、附件和引用，失败时抛出带具体原因的错误由调用方展示。
     */
    const sendAgentCommand = async (prompt: string) => {
        if (!conversation?.id) {
            throw new Error("当前没有已打开的会话");
        }
        if (aiIsResponsing) {
            throw new Error(`会话 ${conversation.id} 正在回复，请结束后再试`);
        }
        if (conversation.assistant_id == null) {
            throw new Error(`会话 ${conversation.id} 没有绑定助手`);
        }
        const assistantId = conversation.assistant_id;
        const agentOverrides = buildAgentOverrides(assistantId);
        setAiIsResponsing(true);
        let response: AskAiResponse;
        try {
            response = await invoke<AskAiResponse>("ask_ai", {
                request: {
                    prompt,
                    conversation_id: String(conversation.id),
                    assistant_id: assistantId,
                    override_model_id: agentOverrides.overrideModelId,
                },
                overrideModelConfig: agentOverrides.overrideModelConfig,
            });
        } catch (error) {
            setAiIsResponsing(false);
            clearShiningMessages();
            throw new Error(describeAskAiError(error));
        }
        if (response.error_message) {
            setAiIsResponsing(false);
            clearShiningMessages();
            throw new Error(response.error_message);
        }
    };

    // 发送消息的主要处理函数，使用节流防止频繁点击。
    // `direct`：由界面其他入口（如 Office 预览的“让 AI 修改”）直接发送一段内容，不读取也不清空输入框、附件和引用。
    // `composed`：由输入框连同选区建议/引用组装出的最终正文，保留附件/引用/乐观上屏/失败恢复逻辑。
    const handleSend = throttle(async (
        emptyPrompt?: string,
        busyOverride?: "queue" | "interrupt",
        direct?: { prompt: string },
        composed?: { prompt: string; onClear?: () => void; onRestore?: () => void },
    ) => {
        if (viewConversationId && conversation?.id !== Number(viewConversationId)) return;
        const composerText = direct ? direct.prompt : composed ? composed.prompt : inputText;
        const hasAttachments = !direct && Boolean(fileInfoList?.length);
        const isStopAction = aiIsResponsing && !composerText.trim() && !hasAttachments;
        if (!isStopAction && isMobilePlatform && navigator.onLine === false) return;
        const composerFiles = direct ? undefined : fileInfoList;
        const composerQuote = direct ? null : quote;
        if (aiIsResponsing) {
            if (!conversation?.id) {
                toast.info("正在创建会话，请稍后再试");
                return;
            }
            if (!isStopAction) {
                let assistantId = conversation.assistant_id ?? selectedAssistant;
                let finalPrompt = composerText;
                let parsedAssistantId = assistantId;
                try {
                    const parsed = extractAssistantFromMessage(assistants, composerText, assistantId);
                    parsedAssistantId = parsed.assistantId;
                    finalPrompt = parsed.cleanedPrompt;
                } catch (e) {
                    console.warn("extractAssistantFromMessage failed for queued message, fallback original", e);
                }
                const assistantData = assistants.find((assistant) => assistant.id === parsedAssistantId);
                const assistantType = assistantData?.assistant_type;
                const isPluginAssistant = assistantType !== undefined && assistantType !== 0 && assistantType !== 4;
                if (isPluginAssistant) {
                    toast.error("插件助手暂不支持消息排队");
                    return;
                }

                const overrides = buildAgentOverrides(parsedAssistantId);
                const key = beginSend(finalPrompt, direct, composed);
                invoke<QueuedConversationMessage>("enqueue_conversation_message", {
                    overrideModelConfig: overrides.overrideModelConfig,
                    request: {
                        client_request_id: key,
                        prompt: finalPrompt,
                        conversation_id: String(conversation.id),
                        assistant_id: parsedAssistantId,
                        override_model_id: overrides.overrideModelId,
                        attachment_list: composerFiles?.map((i) => i.id),
                        quote: composerQuote ? { kind: composerQuote.kind, id: composerQuote.id } : undefined,
                    },
                    queueKind: (busyOverride ?? busySendBehavior) === "interrupt" ? "interrupt" : "normal",
                })
                    .then((queued) => {
                        if (key) {
                            if (!finishSend(key, { conversationId: conversation.id }, composed)) onQueuedAccepted?.(queued);
                            return;
                        }
                        if (direct) return;
                        clearSubmittedQuote();
                        if (isMobilePlatform) {
                            clearAcceptedMobileInput();
                            composed?.onClear?.();
                        } else {
                            setInputText("");
                            composed?.onClear?.();
                            clearFileInfoList();
                        }
                    })
                    .catch((error) => {
                        finishSend(key, { conversationId: conversation.id, error: describeAskAiError(error) }, composed);
                        console.error("Queue message error:", error);
                        toast.error("消息排队失败: " + describeAskAiError(error));
                    });
                return;
            }

            // AI正在响应时，点击取消
            console.log("Cancelling AI");
            console.log(conversation?.id);
            invoke("cancel_ai", { conversationId: +(conversation?.id || 0) })
                .then(() => {
                    setAiIsResponsing(false);
                    // 立即清理本地闪烁状态，避免后端事件未到导致残留
                    clearShiningMessages();
                    // 再次触发智能边框更新，确保 UI 与状态一致
                    updateShiningMessages();
                })
                .catch((err) => {
                    console.error("cancel_ai invoke failed:", err);
                    toast.error("停止失败", { description: describeAskAiError(err) });
                });
        } else {
            // 正常发送消息流程
            const submittedText = composerText.trim() ? composerText : emptyPrompt ?? "";
            if (!submittedText && !hasAttachments) {
                setInputText("");
                return;
            }
            setAiIsResponsing(true);

            let conversationId = "";
            let assistantId: string;
            if (!conversation || !conversation.id) {
                assistantId = String(selectedAssistant);
            } else {
                conversationId = String(conversation.id);
                assistantId = String(conversation.assistant_id);
            }
            // 解析 @assistant ，不直接修改 props 参数，使用局部最终 prompt 变量
            let finalPrompt = submittedText;
            let parsedAssistantId = +assistantId;
            let mentionParsed = false;
            try {
                const parsed = extractAssistantFromMessage(assistants, submittedText, +assistantId);
                parsedAssistantId = parsed.assistantId;
                finalPrompt = parsed.cleanedPrompt;
                if (parsedAssistantId !== +assistantId) {
                    assistantId = String(parsedAssistantId);
                    mentionParsed = true;
                }
            } catch (e) {
                console.warn("extractAssistantFromMessage failed, fallback original", e);
            }

            const assistantData = assistants.find((a) => a.id === parsedAssistantId);
            // ACP 助手 (assistant_type === 4) 走后端 ask_ai 路径，不作为插件处理
            // 注意：如果 assistantData 为 undefined（助手不在列表中），应该走普通 ask_ai 路径
            const assistantType = assistantData?.assistant_type;
            // 移动端：本地 CLI Agent / 插件助手不可执行，明确报错且不静默换模型或通道
            if (isMobilePlatform && !isMobileExecutableAssistantType(assistantType)) {
                setAiIsResponsing(false);
                toast.error(
                    assistantType === 4
                        ? "MOBILE_UNSUPPORTED: 本地 CLI Agent（Codex/Claude/ACP）不支持移动平台，请改选普通 API 助手"
                        : "MOBILE_UNSUPPORTED: 该助手类型在移动端不可执行，请改选普通 API 助手",
                );
                return;
            }
            const isPluginAssistant = assistantType !== undefined && assistantType !== 0 && assistantType !== 4;
            if (isMobilePlatform) {
                try {
                    const capability = await invoke<import("../lib/mobileUnsupported").AssistantExecutionCapability>(
                        "get_assistant_execution_capability", { assistantId: parsedAssistantId },
                    );
                    if (!capability.available) {
                        setAiIsResponsing(false);
                        toast.error(capability.issues.map((issue) => `${issue.code}: ${issue.reason}`).join("\n"));
                        return;
                    }
                } catch (error) {
                    setAiIsResponsing(false);
                    toast.error(`移动执行能力检查失败（assistant_id=${parsedAssistantId}）: ${String(error)}`);
                    return;
                }
            }
            
            console.log("[SEND DEBUG] Assistant info:", {
                parsedAssistantId,
                assistantData: assistantData ? { id: assistantData.id, name: assistantData.name, type: assistantData.assistant_type } : undefined,
                assistantType,
                isPluginAssistant,
                assistantsCount: assistants.length,
            });

            if (isPluginAssistant) {
                // 如果是通过 @ 指定的插件助手，但当前选中的助手与其不同，
                // 原始 assistantRunApi.getAssistantId() / getModelId() 仍会返回旧值，需要包装。
                const needWrap = mentionParsed;
                if (needWrap) {
                    // 预取模型ID，避免插件刚进入时拿到旧模型
                    invoke<any>("get_assistant", { assistantId: parsedAssistantId })
                        .then((detail) => {
                            const wrappedModelId: string = detail?.model?.[0]?.model_code ?? "";
                            const runtimeApi = {
                                ...assistantRunApi,
                                getAssistantId: () => String(parsedAssistantId),
                                getUserInput: () => finalPrompt,
                                getModelId: () => wrappedModelId || "",
                                getField: (_assistantId: string, fieldName: string) =>
                                    assistantRunApi.getField(String(parsedAssistantId), fieldName),
                                askAssistant: (options: any) => {
                                    const merged = {
                                        ...options,
                                        assistantId: String(parsedAssistantId),
                                        question: options?.question ?? finalPrompt,
                                    };
                                    return assistantRunApi.askAssistant(merged);
                                },
                            };

                            assistantTypePluginMap
                                .get(assistantData?.assistant_type ?? 0)
                                ?.onAssistantTypeRun(runtimeApi);
                        })
                        .catch((e) => {
                            console.warn("prefetch assistant detail failed, run plugin without model id override", e);
                            const runtimeApi = {
                                ...assistantRunApi,
                                getAssistantId: () => String(parsedAssistantId),
                                getUserInput: () => finalPrompt,
                                getField: (_assistantId: string, fieldName: string) =>
                                    assistantRunApi.getField(String(parsedAssistantId), fieldName),
                                askAssistant: (options: any) => {
                                    const merged = {
                                        ...options,
                                        assistantId: String(parsedAssistantId),
                                        question: options?.question ?? finalPrompt,
                                    };
                                    return assistantRunApi.askAssistant(merged);
                                },
                            };
                            assistantTypePluginMap
                                .get(assistantData?.assistant_type ?? 0)
                                ?.onAssistantTypeRun(runtimeApi);
                        });
                } else {
                    assistantTypePluginMap
                        .get(assistantData?.assistant_type ?? 0)
                        ?.onAssistantTypeRun(submittedText === inputText ? assistantRunApi
                            : { ...assistantRunApi, getUserInput: () => finalPrompt });
                }
            } else {
                console.log("[ACP DEBUG] Calling ask_ai with:", {
                    prompt: finalPrompt,
                    conversation_id: conversationId,
                    assistant_id: parsedAssistantId,
                    assistant_type: assistantData?.assistant_type,
                });
                const agentOverrides = buildAgentOverrides(parsedAssistantId);
                const key = beginSend(finalPrompt, direct, composed);
                await invoke<AskAiResponse>("ask_ai", {
                    request: {
                        client_request_id: key,
                        prompt: finalPrompt,
                        conversation_id: conversationId,
                        assistant_id: parsedAssistantId,
                        attachment_list: composerFiles?.map((i) => i.id),
                        override_model_id: agentOverrides.overrideModelId,
                        quote: composerQuote ? { kind: composerQuote.kind, id: composerQuote.id } : undefined,
                        initial_workspaces: !conversationId && initialWorkspaces?.length ? initialWorkspaces : undefined,
                    },
                    ...(!isMobilePlatform && !conversationId && initialReviewMode && parsedAssistantId === Number(selectedAssistant)
                        ? { overrideMcpConfig: { initial_review_mode: initialReviewMode } } : {}),
                    overrideModelConfig: agentOverrides.overrideModelConfig,
                })
                    .then((res) => {
                        console.log("ask ai response", res);
                        // 先切到对话（新对话也能立即出现在列表和消息区），再处理请求前失败
                        finishSend(key, { conversationId: res.conversation_id, messageId: res.user_message_id }, composed);
                        if (conversationId != String(res.conversation_id) && latestComposer.current.viewId === viewId) {
                            onChangeConversationId(String(res.conversation_id));
                        }
                        if (res.error_message) {
                            if (latestComposer.current.viewId === viewId || latestComposer.current.viewId === String(res.conversation_id)) {
                                setAiIsResponsing(false);
                                clearShiningMessages();
                            }
                            console.error("Ask AI preparation error:", {conversationId: res.conversation_id, error: res.error_message});
                            if (!quietRuntimeErrors) toast.error(`${assistantData?.name ?? "Agent"} 运行失败`, {
                                description: res.error_message,
                            });
                        } else if (isMobilePlatform && !direct && !key) {
                            clearAcceptedMobileInput();
                            composed?.onClear?.();
                        }
                    })
                    .catch((error) => {
                        finishSend(key, { conversationId: Number(conversationId), error: describeAskAiError(error) }, composed);
                        console.error("Send message error:", error);
                        if (latestComposer.current.viewId === viewId) {
                            setAiIsResponsing(false);
                            clearShiningMessages();
                        }
                        const assistantName = assistantData?.name ?? "Agent";
                        if (!quietRuntimeErrors) toast.error(`${assistantName} 运行失败`, {
                            description: describeAskAiError(error),
                        });
                    });
                if (key) return;
            }

            if (!direct) {
                clearSubmittedQuote();
                if (!isMobilePlatform) {
                    setInputText("");
                    composed?.onClear?.();
                    clearFileInfoList();
                }
            }
        }
    }, 200, { trailing: false });

    return {
        // 对话管理
        handleDeleteConversationSuccess,

        // 消息操作
        handleMessageRegenerate,
        handleMessageEdit,
        handleMessageFork,
        handleEditSave: edited => saveMessageEdit(edited, false),
        handleEditSaveAndRegenerate: edited => saveMessageEdit(edited, true),
        handleSend,
        sendAgentCommand,
        handleArtifact,

        // 编辑对话框状态
        editDialogIsOpen,
        editingMessage,
        closeEditDialog,

        // 标题编辑
        titleEditDialogIsOpen,
        openTitleEditDialog,
        closeTitleEditDialog,
    };
}
