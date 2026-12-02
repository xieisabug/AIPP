import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { listen, once, emitTo } from "@tauri-apps/api/event";
import UnifiedMarkdown from "../components/UnifiedMarkdown";
import { useTheme } from "../hooks/useTheme";
import { Copy, Check, Plus, Settings, Expand } from "lucide-react";

import { askModel, openSettings } from "@/components/onboarding/onboardingService";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import AskWindowPrepare from "../components/AskWindowPrepare";
import AskAIHint from "../components/AskAIHint";
import IconButton from "../components/IconButton";
import { throttle } from "lodash";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import useFileManagement from "../hooks/useFileManagement";
import InputArea, { InputAreaRef } from "../components/conversation/InputArea";
import { useConversationEvents } from "../hooks/useConversationEvents";
import { StreamEvent } from "../data/Conversation";
import { ShineBorder } from "../components/magicui/shine-border";
import { DEFAULT_SHINE_BORDER_CONFIG } from "@/utils/shineConfig";
import { useAppShortcuts } from "../hooks/useAppShortcuts";
import { useAcpPermission, useOperationPermission } from "../hooks/useOperationPermission";
import { useApprovalSurface } from "../hooks/useApprovalAttention";
import { AcpPermissionDialog, OperationPermissionDialog } from "../components/OperationPermissionDialog";
import { pluginRuntime } from "../services/PluginRuntime";
import { describeAskAiError } from "../lib/askAiError";
import { useColdStartHold } from "../hooks/useColdStartReveal";
const appWindow = getCurrentWebviewWindow();

interface AiResponse {
    conversation_id: number;
    error_message?: string | null;
}

function AskWindow() {
    // 集成主题系统
    useTheme("ask");
    useColdStartHold(false);

    const [missingModel, setMissingModel] = useState(false);
    useDataRefresh({events:["llm_provider_changed","assistant_list_changed"], initial:true, refresh:async current => {
        const model = await askModel(); if (current()) setMissingModel(!model);
    }});
    const [query, setQuery] = useState<string>("");
    const [response, setResponse] = useState<string>("");
    const [messageId, setMessageId] = useState<number>(-1);
    const inputRef = useRef<HTMLTextAreaElement>(null);
    const inputAreaRef = useRef<InputAreaRef>(null);
    const [aiIsResponsing, setAiIsResponsing] = useState<boolean>(false);
    const [copySuccess, setCopySuccess] = useState<boolean>(false);
    const [selectedText, setSelectedText] = useState<string>("");
    // 当前对话 id，用于在 ChatUIWindow 中自动选中
    const [conversationId, setConversationId] = useState<string>("");
    const activeRequestId = useRef<string | null>(null);
    useEffect(() => {
        const subscription = listen<{client_request_id: string; conversation_id: number}>("composer_conversation_created", ({payload}) => {
            if (payload.client_request_id === activeRequestId.current) setConversationId(String(payload.conversation_id));
        });
        return () => { void subscription.then(stop => stop()); };
    }, []);
    // 独立的错误状态管理
    const [errorMessage, setErrorMessage] = useState<string>("");
    // 闪亮边框状态管理
    const [shouldShowShineBorder, setShouldShowShineBorder] = useState<boolean>(false);
    const { pendingRequest, isDialogOpen, decisionError, isSubmitting, handleDecision } = useOperationPermission({
        conversationId: Number(conversationId),
    });
    const agentPermission = useAcpPermission({ conversationId: Number(conversationId) });
    useApprovalSurface(conversationId ? [parseInt(conversationId, 10)] : []);

    // 清除错误信息
    const clearError = useCallback(() => {
        setErrorMessage("");
    }, []);

    // 错误处理回调
    const handleError = useCallback((errorMessage: string) => {
        console.error("Stream error in AskWindow:", errorMessage);
        setAiIsResponsing(false);
        setShouldShowShineBorder(false); // 错误时关闭边框
        // 设置错误信息，而不是替换响应内容
        setErrorMessage(errorMessage);
    }, []);

    // 使用共享的消息事件处理 hook
    const { streamingMessages } = useConversationEvents({
        conversationId: conversationId,
        onMessageUpdate: (streamEvent: StreamEvent) => {
            // 处理错误消息类型
            if (streamEvent.message_type === "error") {
                console.error("Stream error in AskWindow:", streamEvent, "conversation Id:", conversationId);
                setAiIsResponsing(false);
                setShouldShowShineBorder(false); // AI 响应完成时关闭边框
                return;
            }

            // 更新正常响应内容
            if (!streamEvent.is_done || (streamEvent.message_type === "response" && streamEvent.content)) {
                setResponse(streamEvent.content);
                setMessageId(streamEvent.message_id);
            }
        },
        onAiResponseComplete: () => {
            setAiIsResponsing(false);
            setShouldShowShineBorder(false); // AI 响应完成时关闭边框
        },
        onError: handleError,
    });

    useEffect(() => {
        invoke<string>("get_selected_text_api").then((text) => {
            console.log("get_selected_text_api", text);
            setSelectedText(text);
        });

        listen<string>("get_selected_text_event", (event) => {
            console.log("get_selected_text_event", event.payload);
            setSelectedText(event.payload);
        });
    }, []);

    useEffect(() => {
        const loadPlugins = async (forceReload = false) => {
            try {
                if (forceReload) {
                    await pluginRuntime.reloadPlugins();
                } else {
                    await pluginRuntime.loadPlugins();
                }
            } catch (error) {
                console.error("Failed to load plugins in AskWindow:", error);
            }
        };

        loadPlugins();
        const unlistenPromise = listen("plugin_registry_changed", () => {
            loadPlugins(true);
        });

        return () => {
            unlistenPromise.then((unlisten) => unlisten()).catch(console.warn);
        };
    }, []);

    // 单独监听错误通知事件，依赖 conversationId
    useEffect(() => {
        const unsubscribe = listen<{ conversation_id: number | null, error_message: string }>("conversation-window-error-notification", (event) => {
            const { conversation_id: errorConversationId, error_message: errorMsg } = event.payload;
            console.log("Received error notification in AskWindow:", { errorConversationId, errorMsg, currentConversationId: conversationId });
            // 只处理匹配当前 conversation 的错误
            // 如果 errorConversationId 为 null，说明是通用错误，也需要处理
            if (errorConversationId !== null && (!conversationId || errorConversationId.toString() !== conversationId)) {
                console.log("Ignoring error notification for different conversation");
                return;
            }

            console.error("Processing error notification in AskWindow:", errorMsg);

            // 重置AI响应状态
            setAiIsResponsing(false);
            setShouldShowShineBorder(false); // 错误时关闭边框

            // 设置错误信息，而不是替换响应内容
            setErrorMessage(errorMsg);
        });

        return () => {
            if (unsubscribe) {
                unsubscribe.then((f) => f());
            }
        };
    }, [conversationId]);

    const handleSubmit = (emptyPrompt?: string) => {
        if (aiIsResponsing) {
            return;
        }
        const prompt = query.trim() ? query : emptyPrompt;
        if (!prompt) {
            setQuery("");
            return;
        }
        setAiIsResponsing(true);
        setShouldShowShineBorder(true); // 开始发送消息时显示边框
        setResponse("");
        setErrorMessage(""); // 清除之前的错误信息

        const requestId = crypto.randomUUID();
        activeRequestId.current = requestId;
        invoke<AiResponse>("ask_ai", {
            request: {
                prompt,
                conversation_id: conversationId,
                assistant_id: 1,
                client_request_id: requestId,
                attachment_list: fileInfoList?.map((i) => i.id),
            },
        })
            .then((res) => {
                if (activeRequestId.current !== requestId) return;
                // 记录新的 conversationId，便于后续在 ChatUIWindow 中定位
                if (res.conversation_id !== undefined && res.conversation_id !== null) {
                    setConversationId(res.conversation_id.toString());
                    console.log("AskWindow 获取到 conversation_id", res.conversation_id);
                }

                console.log("ask ai response", res);
                // 对话已创建但在调用模型前失败（如未配置模型）：直接展示错误并结束响应
                if (res.error_message) {
                    setAiIsResponsing(false);
                    setShouldShowShineBorder(false);
                    setErrorMessage(res.error_message);
                }
                // 事件处理现在由共享的 useConversationEvents hook 管理
            })
            .catch((error) => {
                if (activeRequestId.current !== requestId) return;
                console.error("Ask AI request failed:", error);
                setAiIsResponsing(false);
                setShouldShowShineBorder(false); // 请求失败时关闭边框

                // 显示错误信息
                const errorMsg = describeAskAiError(error);
                setErrorMessage(errorMsg);
            });
    };

    const onSend = throttle((emptyPrompt?: string) => {
        if (aiIsResponsing) {
            console.log("Cancelling AI");
            invoke("cancel_ai", { conversationId: +conversationId })
                .then(() => {
                    setAiIsResponsing(false);
                    setShouldShowShineBorder(false); // 取消AI请求时关闭边框
                })
                .catch((error) => {
                    console.error("Cancel AI failed:", error);
                    setAiIsResponsing(false);
                    setShouldShowShineBorder(false); // 取消失败时也关闭边框
                });
        } else {
            console.log("Sending query to AI");
            handleSubmit(emptyPrompt);
        }
    }, 200);

    useEffect(() => {
        const handleEscape = async (event: KeyboardEvent) => {
            if (event.key === "Escape") {
                await appWindow.hide();
            }
        };

        // 初始聚焦
        if (inputRef.current) {
            inputRef.current.focus();
        }
        // 使用新的 InputAreaRef 进行聚焦
        inputAreaRef.current?.focus();

        // 监听窗口焦点变化
        const unlisten = appWindow.onFocusChanged(({ payload: focused }) => {
            if (focused) {
                // 窗口获得焦点时，使用 requestAnimationFrame 聚焦到输入框
                requestAnimationFrame(() => {
                    inputAreaRef.current?.focus();
                });
            }
        });

        // 监听窗口隐藏事件，重置状态准备下次打开
        const unlistenHidden = listen("ask-window-hidden", () => {
            activeRequestId.current = null;
            console.log("AskWindow hidden, resetting state");
            setQuery("");
            setResponse("");
            setMessageId(-1);
            setAiIsResponsing(false);
            setConversationId("");
            setErrorMessage("");
            setShouldShowShineBorder(false);
            setSelectedText("");
            setCopySuccess(false);
        });

        window.addEventListener("keydown", handleEscape);

        return () => {
            window.removeEventListener("keydown", handleEscape);
            // 清理窗口焦点监听
            unlisten.then((unlistenFn) => unlistenFn());
            // 清理窗口隐藏事件监听
            unlistenHidden.then((unlistenFn) => unlistenFn());
            // 清理逻辑现在由 useConversationEvents hook 处理
        };
    }, []);

    const openConfig = async () => {
        await invoke("open_config_window");
    };

    const openChatUI = async () => {
        const sendSelect = () => {
            if (!conversationId) {
                console.warn("AskWindow：当前 conversationId 为空，无法自动选中对话");
                return;
            }
            emitTo("chat_ui", "select_conversation", conversationId);
        };

        // 注册一次性监听，防止窗口尚未加载完成时事件丢失
        once("chat-ui-window-load", () => {
            sendSelect();
        });

        // 尝试立即发送一次，以覆盖已打开窗口的场景
        sendSelect();

        // 打开 / 显示 Chat UI 窗口
        await invoke("open_chat_ui_window");
    };

    const handleArtifact = useCallback((lang: string, inputStr: string) => {
        invoke("run_artifacts", { lang, inputStr }).then((res) => {
            console.log(res);
        });
    }, []);

    const startNewConversation = () => {
        activeRequestId.current = null;
        setQuery("");
        setResponse("");
        setMessageId(-1);
        setAiIsResponsing(false);
        setConversationId("");
        setErrorMessage(""); // 清除错误信息
        setShouldShowShineBorder(false); // 开始新对话时关闭边框

        // 使用 requestAnimationFrame 确保状态更新完成后聚焦
        requestAnimationFrame(() => {
            inputAreaRef.current?.focus();
        });
    };

    const { fileInfoList, composerAttachments, handleChooseFile, handleDeleteFile, handlePaste } = useFileManagement();

    // 合并响应显示（支持流式和最终响应）
    const displayResponse = useMemo(() => {
        if (messageId !== -1 && streamingMessages.has(messageId)) {
            return streamingMessages.get(messageId)?.content || response;
        }
        return response;
    }, [messageId, streamingMessages, response]);

    // 应用内快捷键（放在所有 handler 定义之后）
    const handleCopyResponse = useCallback(() => {
        if (messageId !== -1 && !aiIsResponsing && displayResponse) {
            writeText(displayResponse);
            setCopySuccess(true);
            setTimeout(() => setCopySuccess(false), 1500);
        }
    }, [messageId, aiIsResponsing, displayResponse]);

    useAppShortcuts("ask", {
        new: startNewConversation,
        fullscreen: () => { openChatUI(); appWindow.hide(); },
        copy: handleCopyResponse,
        settings: openConfig,
    });

    return (
        <div className="flex justify-center items-center h-screen" data-aipp-window="ask" data-aipp-slot="window-root">
            <div
                className="bg-background shadow-lg w-full h-screen flex flex-col"
                data-tauri-drag-region
                data-aipp-slot="ask-main-panel"
            >
                {shouldShowShineBorder && (
                    <ShineBorder
                        shineColor={DEFAULT_SHINE_BORDER_CONFIG.shineColor}
                        borderWidth={DEFAULT_SHINE_BORDER_CONFIG.borderWidth}
                        duration={DEFAULT_SHINE_BORDER_CONFIG.duration}
                    />
                )}
                <InputArea
                    permissionConversationIds={Number(conversationId)}
                    ref={inputAreaRef}
                    inputText={query}
                    setInputText={setQuery}
                    fileInfoList={composerAttachments}
                    handleChooseFile={handleChooseFile}
                    handleDeleteFile={handleDeleteFile}
                    handlePaste={handlePaste}
                    handleSend={onSend}
                    aiIsResponsing={aiIsResponsing}
                    placement="top"
                />
                <div
                    className="p-5 pb-16 bg-background flex-1 overflow-auto"
                    data-tauri-drag-region={messageId === -1 ? true : undefined}
                    data-aipp-slot="ask-content"
                >
                    {/* 错误信息显示区域 */}
                    {errorMessage && (
                        <div
                            className="mb-4 bg-destructive/10 border border-destructive/20 rounded-lg p-4"
                            data-aipp-slot="ask-error-alert"
                        >
                            <div className="flex items-start space-x-3">
                                <div className="flex-shrink-0 w-5 h-5 mt-0.5">
                                    <svg className="w-5 h-5 text-red-500" fill="currentColor" viewBox="0 0 20 20">
                                        <path
                                            fillRule="evenodd"
                                            d="M18 10a8 8 0 11-16 0 8 8 0 0116 0zm-7 4a1 1 0 11-2 0 1 1 0 012 0zm-1-9a1 1 0 00-1 1v4a1 1 0 102 0V6a1 1 0 00-1-1z"
                                            clipRule="evenodd"
                                        />
                                    </svg>
                                </div>
                                <div className="flex-1">
                                    <div className="text-sm font-medium text-destructive mb-1">AI Request Failed</div>
                                    <div className="text-sm text-destructive/80">{errorMessage}</div>
                                </div>
                                <button
                                    onClick={clearError}
                                    className="aipp-icon-button flex-shrink-0 text-destructive/60 hover:text-destructive transition-colors"
                                    title="清除错误信息"
                                >
                                    <svg className="w-4 h-4" fill="currentColor" viewBox="0 0 20 20">
                                        <path
                                            fillRule="evenodd"
                                            d="M4.293 4.293a1 1 0 011.414 0L10 8.586l4.293-4.293a1 1 0 111.414 1.414L11.414 10l4.293 4.293a1 1 0 01-1.414 1.414L10 11.414l-4.293 4.293a1 1 0 01-1.414-1.414L8.586 10 4.293 5.707a1 1 0 010-1.414z"
                                            clipRule="evenodd"
                                        />
                                    </svg>
                                </button>
                            </div>
                        </div>
                    )}
                    {/* 正常内容显示区域 */}
                    {messageId !== -1 ? (
                        response == "" ? (
                            <AskAIHint />
                        ) : (
                            <UnifiedMarkdown onCodeRun={handleArtifact} isStreaming={aiIsResponsing}>
                                {displayResponse}
                            </UnifiedMarkdown>
                        )
                    ) : (
                        <><AskWindowPrepare selectedText={selectedText} />{missingModel && <p className="text-center text-sm text-muted-foreground">请为快速使用助手选择可用的模型或智能体提供商，<button className="text-foreground underline" onClick={() => void openSettings("assistant-config","1")}>前往配置</button></p>}</>
                    )}
                </div>
                <div
                    className="w-full h-8 fixed bottom-0 left-0 flex items-center justify-end pr-2.5 bg-muted"
                    data-tauri-drag-region
                    data-aipp-slot="ask-footer-bar"
                >
                    {messageId !== -1 && !aiIsResponsing && (
                        <IconButton title="新建对话" icon={<Plus size={16} className="text-icon" />} onClick={startNewConversation} dataAippSlot="ask-footer-new-conversation" />
                    )}
                    {messageId !== -1 && !aiIsResponsing ? (
                        <IconButton
                            title="复制回答"
                            icon={
                                copySuccess ? <Check size={16} className="text-icon" /> : <Copy size={16} className="text-icon" />
                            }
                            dataAippSlot="ask-footer-copy-response"
                            onClick={() => {
                                writeText(displayResponse);
                                setCopySuccess(true);
                                setTimeout(() => {
                                    setCopySuccess(false);
                                }, 1500);
                            }}
                        />
                    ) : null}

                    <IconButton title="打开聊天窗口" icon={<Expand size={16} className="text-icon" />} onClick={openChatUI} dataAippSlot="ask-footer-open-chat-ui" />
                    <IconButton title="打开设置" icon={<Settings size={16} className="text-icon" />} onClick={openConfig} dataAippSlot="ask-footer-open-config" />
                </div>
                <AcpPermissionDialog
                    request={agentPermission.pendingRequest}
                    isOpen={agentPermission.isDialogOpen}
                    isSubmitting={agentPermission.isSubmitting}
                    onDecision={agentPermission.handleDecision}
                    errorMessage={agentPermission.decisionError}
                />
                <OperationPermissionDialog
                    request={pendingRequest}
                    isOpen={isDialogOpen}
                    isSubmitting={isSubmitting}
                    onDecision={handleDecision}
                    errorMessage={decisionError}
                />
            </div>
        </div>
    );
}

export default AskWindow;
