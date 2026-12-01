import { newComposerMessage, type ComposerReceipt } from "@/utils/composerMessage";
import { describeAskAiError } from "@/lib/askAiError";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import { invoke } from "@tauri-apps/api/core";
import { useState, useEffect, useRef } from "react";
import { Conversation, ConversationWithMessages, Message, FileInfo } from "../data/Conversation";
import { AssistantDetail } from "../data/Assistant";

export interface UseAssistantRuntimeProps {
    conversation?: Conversation;
    selectedAssistant: number;
    beginComposerMessage: (row: Message) => void;
    finishComposerMessage: (key: string, receipt: ComposerReceipt) => boolean;
    inputText: string;
    fileInfoList?: FileInfo[];
    setMessages: React.Dispatch<React.SetStateAction<Message[]>>;
    onChangeConversationId: (conversationId: string) => void;
    smartScroll: (forceScroll?: boolean, behaviorOverride?: ScrollBehavior) => void;
    updateShiningMessages: () => void;
    clearShiningMessages: () => void;
    setAiIsResponsing: (isResponsing: boolean) => void;
}

export interface UseAssistantRuntimeReturn {
    assistantRunApi: AssistantRunApi;
    resolvedAssistant: { id: number; type: number; modelCode: string } | null;
}

export function useAssistantRuntime({
    conversation,
    selectedAssistant, beginComposerMessage, finishComposerMessage,
    inputText,
    fileInfoList: _fileInfoList,
    setMessages,
    onChangeConversationId,
    smartScroll,
    updateShiningMessages: _updateShiningMessages,
    clearShiningMessages,
    setAiIsResponsing,
}: UseAssistantRuntimeProps): UseAssistantRuntimeReturn {
    const [resolvedAssistant, setResolvedAssistant] = useState<UseAssistantRuntimeReturn["resolvedAssistant"]>(null);

    // Internal conversation state for dynamically created conversations
    const [runtimeConversation, setRuntimeConversation] = useState<Conversation | null>(null);

    // A ref that always points to the most up-to-date effective conversation,
    // avoiding stale-closure issues when calling API methods right after creation.
    const effectiveConversationRef = useRef<Conversation | null>(null);

    // Helper function to get the effective conversation (prefers ref to avoid stale closures)
    const getEffectiveConversation = () =>
        effectiveConversationRef.current || runtimeConversation || conversation || null;

    // Keep the ref in sync when props.conversation changes
    useEffect(() => {
        if (conversation && conversation.id) {
            effectiveConversationRef.current = conversation;
        } else if (!runtimeConversation) {
            // Only clear when we also don't have a runtime conversation
            effectiveConversationRef.current = null;
        }
    }, [conversation, runtimeConversation]);

    useDataRefresh({
        events: ["assistant_list_changed", "llm_provider_changed"],
        identity: `${conversation?.assistant_id}:${selectedAssistant}:${runtimeConversation?.assistant_id}`,
        initial: true,
        refresh: async (isCurrent) => {
            const assistantId = getEffectiveConversation()?.assistant_id || selectedAssistant;
            if (!assistantId || assistantId <= 0) { setResolvedAssistant(null); return; }
            const detail = await invoke<AssistantDetail>("get_assistant", { assistantId });
            if (isCurrent()) setResolvedAssistant({
                id: assistantId, type: detail.assistant.assistant_type, modelCode: detail.model[0]?.model_code ?? "",
            });
        },
        onError: (error) => { setResolvedAssistant(null); console.error("读取当前助手配置失败", error); },
    });

    // 助手运行时API接口，提供给插件在运行时使用
    const assistantRunApi: AssistantRunApi = {
        askAssistant: function (options: AskAssistantOptions): Promise<AiResponse> {
            const {
                question,
                assistantId,
                conversationId,
                fileInfoList: fileInfoListParam,
                overrideModelConfig,
                overrideSystemPrompt,
                overrideModelId,
                overrideMcpConfig,
                onCustomUserMessage,
                onCustomUserMessageComing: _onCustomUserMessageComing,
                onStreamMessageListener: _onStreamMessageListener,
                suppressConversationSwitch,
            } = options;

            let clientRequestId: string | undefined;
            if (onCustomUserMessage) {
                onCustomUserMessage(question, assistantId, conversationId);
            } else if (!suppressConversationSwitch || Number(conversationId) === conversation?.id) {
                const row = newComposerMessage(Number(conversationId) || 0, question, fileInfoListParam);
                clientRequestId = row.clientRequestId;
                beginComposerMessage(row);
            }

            return invoke<AiResponse & {user_message_id?: number}>("ask_ai", {
                request: {
                    client_request_id: clientRequestId,
                    prompt: question,
                    conversation_id: conversationId,
                    assistant_id: +assistantId,
                    override_model_id: overrideModelId,
                    attachment_list: fileInfoListParam?.map((i) => i.id),
                },
                overrideModelConfig: overrideModelConfig,
                overridePrompt: overrideSystemPrompt,
                overrideMcpConfig: overrideMcpConfig,
            })
                .then((res) => {
                    if (clientRequestId) finishComposerMessage(clientRequestId, {
                        conversationId: res.conversation_id, messageId: res.user_message_id,
                    });
                    console.log("ask assistant response", res);

                    if (!suppressConversationSwitch && conversationId != res.conversation_id + "") {
                        onChangeConversationId(res.conversation_id + "");
                    }
                    // 对话已创建但请求在调用模型前失败（如未配置模型）：错误已写入对话，这里结束响应状态
                    if (res.error_message) {
                        setAiIsResponsing(false);
                        clearShiningMessages();
                    }

                    // 事件处理现在由共享的 useConversationEvents hook 处理

                    return res;
                })
                .catch((e) => {
                    if (clientRequestId) finishComposerMessage(clientRequestId, {
                        conversationId: Number(conversationId) || 0, error: describeAskAiError(e),
                    });
                    console.error("ask assistant error", e);
                    setAiIsResponsing(false);
                    clearShiningMessages();
                    throw e;
                });
        },
        getUserInput: function (): string {
            return inputText;
        },
        getModelId: function (): string {
            return resolvedAssistant?.modelCode ?? "";
        },
        getField: async function (assistantId: string, fieldName: string): Promise<string> {
            return await invoke<string>("get_assistant_field_value", {
                assistantId: +assistantId,
                fieldName,
            });
        },
        appendAiResponse: function (messageId: number, response: string): void {
            console.log("append ai response", messageId, response);
            setMessages((prevMessages) => {
                const newMessages = [...prevMessages];
                const index = newMessages.findIndex((msg) => msg.id === messageId);
                if (index !== -1) {
                    newMessages[index] = {
                        ...newMessages[index],
                        content: newMessages[index].content + response,
                    };
                    smartScroll();
                }
                return newMessages;
            });
        },
        setAiResponse: function (messageId: number, response: string): void {
            console.log("set ai response", messageId, response);
            setMessages((prevMessages) => {
                const newMessages = [...prevMessages];
                const index = newMessages.findIndex((msg) => msg.id === messageId);
                if (index !== -1) {
                    newMessages[index] = {
                        ...newMessages[index],
                        content: response,
                    };
                    smartScroll();
                }
                return newMessages;
            });
        },
        getAssistantId: function (): string {
            const effectiveConversation = getEffectiveConversation();
            if (!effectiveConversation || !effectiveConversation.id) {
                return selectedAssistant + "";
            } else {
                return effectiveConversation.assistant_id + "";
            }
        },
        getConversationId: function (): string {
            const effectiveConversation = getEffectiveConversation();
            if (!effectiveConversation || !effectiveConversation.id) {
                return "";
            } else {
                return effectiveConversation.id + "";
            }
        },
        getConversationWithMessages: async function (
            conversationId: number
        ): Promise<ConversationWithMessages> {
            return await invoke<ConversationWithMessages>("get_conversation_with_messages", {
                conversationId,
            });
        },
        getMcpProvider: async function (providerId: string): Promise<McpProviderInfo | null> {
            console.log("get mcp provider", providerId);
            try {
                const result = await invoke<McpProviderInfo | null>("get_mcp_provider", {
                    providerId,
                });
                return result;
            } catch (error) {
                console.error("Failed to get MCP provider:", error);
                return null;
            }
        },
        buildMcpPrompt: async function (providerIds: string[]): Promise<string> {
            console.log("build mcp prompt", providerIds);
            try {
                const result = await invoke<string>("build_mcp_prompt", {
                    providerIds,
                });
                return result;
            } catch (error) {
                console.error("Failed to build MCP prompt:", error);
                return "Failed to build MCP prompt.";
            }
        },
        createMessage: async function (markdownText: string, conversationId: number): Promise<Message> {
            console.log("create message", markdownText, conversationId);
            try {
                const createdMessage = await invoke<Message>("create_message", {
                    markdownText,
                    conversationId,
                });

                // Convert the created message to frontend format
                const newMessage: Message = {
                    id: createdMessage.id,
                    conversation_id: createdMessage.conversation_id,
                    llm_model_id: createdMessage.llm_model_id,
                    content: createdMessage.content,
                    token_count: createdMessage.token_count,
                    input_token_count: 0,
                    output_token_count: 0,
                    message_type: createdMessage.message_type,
                    created_time: new Date(createdMessage.created_time),
                    start_time: createdMessage.start_time ? new Date(createdMessage.start_time) : null,
                    finish_time: createdMessage.finish_time ? new Date(createdMessage.finish_time) : null,
                    generation_group_id: createdMessage.generation_group_id,
                    parent_group_id: createdMessage.parent_group_id,
                    parent_id: createdMessage.parent_id,
                    attachment_list: [],
                    regenerate: null,
                };

                setMessages((prevMessages) => [...prevMessages, newMessage]);
                smartScroll();

                return newMessage;
            } catch (error) {
                console.error("Failed to create message:", error);
                throw error;
            }
        },
        updateAssistantMessage: async function (messageId: number, markdownText: string): Promise<void> {
            console.log("update assistant message", messageId, markdownText);
            try {
                await invoke<void>("update_assistant_message", {
                    messageId,
                    markdownText,
                });

                // Update local state
                setMessages((prevMessages) => {
                    const newMessages = [...prevMessages];
                    const index = newMessages.findIndex((msg) => msg.id === messageId);
                    if (index !== -1) {
                        newMessages[index] = {
                            ...newMessages[index],
                            content: markdownText,
                        };
                        smartScroll();
                    }
                    return newMessages;
                });
            } catch (error) {
                console.error("Failed to update assistant message:", error);
                throw error;
            }
        },

        // 保留MCP查询方法
        getMcpToolCalls: async function (conversationId?: number): Promise<McpToolCall[]> {
            const effectiveConversation = getEffectiveConversation();
            const targetConversationId =
                conversationId || (effectiveConversation?.id ? +effectiveConversation.id : undefined);
            if (!targetConversationId) {
                console.warn("No conversation ID available for getMcpToolCalls");
                return [];
            }

            console.log("Getting MCP tool calls for conversation:", targetConversationId);
            try {
                const result = await invoke<McpToolCall[]>("get_mcp_tool_calls", {
                    conversationId: targetConversationId,
                });
                return result;
            } catch (error) {
                console.error("Failed to get MCP tool calls:", error);
                return [];
            }
        },

        getMcpToolCall: async function (callId: number): Promise<McpToolCall | null> {
            console.log("Getting MCP tool call:", callId);
            try {
                const result = await invoke<McpToolCall | null>("get_mcp_tool_call", {
                    callId,
                });
                return result;
            } catch (error) {
                console.error("Failed to get MCP tool call:", error);
                return null;
            }
        },

        createConversation: async function (
            systemPrompt: string,
            userPrompt: string
        ): Promise<CreateConversationResponse> {
            // Validation: prevent creating conversation when one already exists
            const effectiveConversation = getEffectiveConversation();
            if (effectiveConversation?.id) {
                throw new Error("Cannot create conversation: conversation already exists");
            }

            console.log("Creating conversation with system and user prompts");
            try {
                const assistantId = effectiveConversation?.assistant_id || selectedAssistant;
                if (!assistantId) {
                    throw new Error("No assistant selected");
                }

                const result = await invoke<CreateConversationResponse>("create_conversation_with_messages", {
                    assistantId: +assistantId,
                    systemPrompt: systemPrompt.trim() || undefined,
                    userMessage: userPrompt.trim() || undefined,
                    conversationName: undefined, // 使用默认名称
                });

                console.log("Conversation created:", result);

                // Update runtime conversation state with the newly created conversation
                const newConversation: Conversation = {
                    id: result.conversation_id,
                    name: "", // Will be set by backend with default name
                    assistant_id: +assistantId,
                    assistant_name: "", // Will be populated by backend
                    created_time: new Date(),
                };
                // Update ref immediately to make it available to subsequent API calls
                effectiveConversationRef.current = newConversation;
                setRuntimeConversation(newConversation);

                // Notify parent component of conversation change
                onChangeConversationId(result.conversation_id + "");

                return result;
            } catch (error) {
                console.error("Failed to create conversation:", error);
                throw error;
            }
        },
        createDetachedConversation: async function (
            options: CreateDetachedConversationOptions
        ): Promise<CreateConversationResponse> {
            const assistantId = +(options.assistantId || selectedAssistant);
            if (!assistantId) {
                throw new Error("No assistant selected for detached conversation");
            }
            return await invoke<CreateConversationResponse>("create_conversation_with_messages", {
                assistantId,
                systemPrompt: options.systemPrompt?.trim() || undefined,
                userMessage: options.userPrompt?.trim() || undefined,
                conversationName: options.conversationName?.trim() || undefined,
            });
        },
        askAssistantForText: async function (
            options: AskAssistantForTextOptions
        ): Promise<AskAssistantForTextResult> {
            const {
                question,
                assistantId,
                overrideModelConfig,
                overrideSystemPrompt,
                overrideModelId,
                overrideMcpConfig,
                systemPrompt,
                conversationName,
                maxWaitMs = 120000,
                pollIntervalMs = 600,
            } = options;

            const conversation = await assistantRunApi.createDetachedConversation({
                assistantId,
                systemPrompt,
                userPrompt: "",
                conversationName,
            });
            const detachedConversationId = String(conversation.conversation_id);

            const mergedOverrideConfig = new Map<string, any>([["stream", false]]);
            if (overrideModelConfig instanceof Map) {
                overrideModelConfig.forEach((value, key) => {
                    mergedOverrideConfig.set(key, value);
                });
            }

            await assistantRunApi.askAssistant({
                question,
                assistantId,
                conversationId: detachedConversationId,
                overrideModelConfig: mergedOverrideConfig,
                overrideSystemPrompt,
                overrideModelId,
                overrideMcpConfig,
                onCustomUserMessage: () => null,
                suppressConversationSwitch: true,
            });

            const start = Date.now();
            let latestContent = "";
            while (Date.now() - start <= maxWaitMs) {
                const detail = await assistantRunApi.getConversationWithMessages(
                    Number(detachedConversationId)
                );
                const candidates = detail.messages.filter(
                    (message) =>
                        (message.message_type === "response" ||
                            message.message_type === "assistant") &&
                        typeof message.content === "string"
                );
                const latestMessage = candidates.sort((a, b) => b.id - a.id)[0];

                if (latestMessage?.content) {
                    latestContent = latestMessage.content;
                }
                if (latestMessage?.finish_time && latestMessage.content?.trim()) {
                    return {
                        conversationId: Number(detachedConversationId),
                        responseMessageId: latestMessage.id,
                        text: latestMessage.content,
                    };
                }

                await new Promise((resolve) => window.setTimeout(resolve, pollIntervalMs));
            }

            if (latestContent.trim()) {
                return {
                    conversationId: Number(detachedConversationId),
                    text: latestContent,
                };
            }

            throw new Error("Timed out waiting for assistant response");
        },

        runSubTask: async function (_code: string, _taskPrompt: string): Promise<SubTaskRunResult> {
            throw new Error("SubTask feature has been removed");
        },

        runSubTaskWithMcpLoop: async function (_code: string, _taskPrompt: string, _options: McpLoopOptions): Promise<SubTaskRunWithMcpResult> {
            throw new Error("SubTask feature has been removed");
        },
    };

    return {
        assistantRunApi,
        resolvedAssistant,
    };
}
