import { useFocusedWindow } from "@/hooks/useFocusedWindow";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { emit, listen } from "@tauri-apps/api/event";
import ChatUIToolbar from "../components/ChatUIToolbar";
import MobileButlerContacts from "../mobile/MobileButlerContacts";
import MobileOfflineBanner from "../mobile/MobileOfflineBanner";
import ConversationList from "../components/ConversationList";
import ChatUIInfomation from "../components/ChatUIInfomation";
import {
    MAC_TRAFFIC_LIGHTS_SAFE_LEFT,
    FloatingWindowControls,
    dragRegionProps,
    useFramelessTitleBar,
    useMacOverlayTitleBar,
    useWindowControlsInset,
    useWindowTitleBarLayout,
} from "../components/window/WindowTitleBar";
import ConversationSearchDialog from "../components/ConversationSearchDialog";
import { OnboardingSetupChip } from "@/components/onboarding/OnboardingSetup";
import ConversationUI, {
    ConversationUIRef,
    type InlineInteractionItem,
    type PreviewFileContextSelection,
} from "../components/ConversationUI";
import {
    AcpPermissionDialog,
    OperationPermissionDialog,
} from "../components/OperationPermissionDialog";
import {
    AskUserQuestionCard,
    PreviewFileCard,
} from "../components/InlineInteractionCards";
import { Conversation, ConversationSearchHit } from "../data/Conversation";
import { useTheme } from "../hooks/useTheme";
import { useColdStartHold } from "../hooks/useColdStartReveal";
import { useIsMobile } from "../hooks/use-mobile";
import { useIsMobilePlatform, usePlatform } from "../hooks/use-platform";
import {
    useAcpPermission,
    useOperationPermission,
} from "../hooks/useOperationPermission";
import { useApprovalSurface } from "../hooks/useApprovalAttention";
import { useNotificationDestination } from "../hooks/useNotificationDestination";
import { useAcpElicitation } from "../hooks/useAcpElicitation";
import { useAskUserQuestion, usePreviewFile } from "../hooks/useInlineInteraction";
import { useVaultUseRequests } from "../hooks/useVaultUseRequests";
import { useVaultInputRequests } from "../hooks/useVaultInputRequests";
import { vaultInlineItems } from "../components/conversation/VaultUseCard";
import { vaultInputInlineItems } from "../components/conversation/VaultInputCard";
import { useFeatureConfig } from "../hooks/feature/useFeatureConfig";
import { formatShortcutDisplay, useAppShortcuts } from "../hooks/useAppShortcuts";
import { APP_SHORTCUT_KEY_PREFIX, SHORTCUT_ACTIONS } from "../data/Shortcuts";
import useConversationManager from "../hooks/useConversationManager";
import { ConversationDraftContext, createConversationDraftStore } from "../hooks/useConversationDraft";
import { START_CONVERSATION_WITH_DRAFT_EVENT, type StartConversationDraftPayload } from "../utils/openConversationInChat";
import ChatArtifactPane from "../components/artifact/ChatArtifactPane";
import { enableArtifactPane, useArtifactPaneOpen } from "../components/artifact/artifactPane";
import { AntiLeakageProvider } from "../contexts/AntiLeakageContext";
import { Sheet, SheetContent, SheetTitle, SheetTrigger } from "../components/ui/sheet";
import { Button } from "../components/ui/button";
import { Menu, PanelRight, Plus } from "lucide-react";
import { toast } from "sonner";
import { invoke } from "@tauri-apps/api/core";
import {
    MOBILE_NEW_CHAT_EVENT,
    MOBILE_OPEN_CONVERSATION_EVENT,
} from "@/services/mobileNativeService";
import {
    consumePendingMobileNewChat,
    drainMobileConversationTargets,
} from "@/mobile/mobileIntentQueue";
import {
    runScrollPerformanceProbe,
    waitForAnimationFrames,
    waitForCondition,
    type ChatScrollProbeDirection,
    type ChatScrollProbeResult,
} from "../utils/chatScrollPerf";
import type {
    VirtualRowEstimateSummary,
    VirtualRowMessagePart,
} from "../utils/messageItemRenderStats";
import { getErrorMessage } from "../utils/error";

import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { pluginRuntime } from "../services/PluginRuntime";

interface ChatScrollPerfTestOptions {
    conversationIndex?: number;
    conversationId?: number | null;
    direction?: ChatScrollProbeDirection;
    scrollDurationMs?: number;
    includeReturnTrip?: boolean;
    settleFrameCount?: number;
}

interface ChatScrollPerfTestResult extends ChatScrollProbeResult {
    recordedAt: string;
    conversationId: string;
    conversationIndex: number;
    conversationName: string;
    messageItemCount: number;
    messagesRenderedMs: number;
    initialSettleMs: number;
    initialScrollTop: number;
    initialMaxScrollTop: number;
    initialDistanceToBottom: number;
    initialAtBottom: boolean;
    initialMaxDistanceToBottomDuringSettle: number;
    initialMaxVisibleDistanceToBottomDuringSettle: number;
    initialFirstAwayFromBottomFrame: number | null;
    initialFirstVisibleAwayFromBottomFrame: number | null;
    initialSettleSamples: Array<{
        frame: number;
        scrollTop: number;
        maxScrollTop: number;
        distanceToBottom: number;
        isInitialBottomPositioning: boolean;
        visibleDistanceToBottom: number;
    }>;
    rowHeightDrift: Array<{
        key: string;
        changeCount: number;
        minHeight: number;
        maxHeight: number;
        delta: number;
        lastHeight: number;
    }>;
    rowEstimateSummary: VirtualRowEstimateSummary | null;
    viewportWidth: number;
}

interface ChatScrollPerfTestErrorResult {
    recordedAt: string;
    conversationIndex: number;
    error: string;
}

type ChatScrollPerfTestOutcome =
    | ChatScrollPerfTestResult
    | ChatScrollPerfTestErrorResult;

declare global {
    interface Window {
        __AIPP_CHAT_PERF__?: {
            runConversationScrollTest: (
                options?: ChatScrollPerfTestOptions,
            ) => Promise<ChatScrollPerfTestResult>;
            runSecondConversationScrollTest: (
                options?: Omit<ChatScrollPerfTestOptions, "conversationIndex">,
            ) => Promise<ChatScrollPerfTestResult>;
            getLastResult: () => ChatScrollPerfTestOutcome | null;
        };
        __AIPP_CHAT_PERF_CAPTURE__?: {
            recordVirtualRowHeight?: (
                key: string,
                height: number,
                estimatedHeight?: number,
                parts?: VirtualRowMessagePart[],
            ) => void;
            resetVirtualRowHeightDrift?: () => void;
            getVirtualRowHeightDrift?: () => Array<{
                key: string;
                changeCount: number;
                minHeight: number;
                maxHeight: number;
                delta: number;
                lastHeight: number;
            }>;
            recordMessageItemRender?: (messageId: number) => void;
            resetMessageItemRenderCounts?: () => void;
            getMessageItemRenderCounts?: () => Record<string, number>;
            getVirtualRowEstimateSummary?: () => VirtualRowEstimateSummary;
        };
        __AIPP_CHAT_SCROLL_PERF_ACTIVE__?: boolean;
    }
}

async function sampleInitialScrollSettle(
    container: HTMLDivElement,
    frameCount: number,
): Promise<ChatScrollPerfTestResult["initialSettleSamples"]> {
    const samples: ChatScrollPerfTestResult["initialSettleSamples"] = [];

    for (let frame = 0; frame < frameCount; frame += 1) {
        await Promise.race([
            waitForAnimationFrames(1),
            new Promise<void>((resolve) => {
                window.setTimeout(resolve, 50);
            }),
        ]);
        const maxScrollTop = Math.max(
            0,
            container.scrollHeight - container.clientHeight,
        );
        const scrollTop = container.scrollTop;
        const isInitialBottomPositioning = Boolean(
            container.querySelector("[data-aipp-initial-bottom-positioning='true']"),
        );
        const distanceToBottom = Math.max(0, maxScrollTop - scrollTop);
        samples.push({
            frame,
            scrollTop,
            maxScrollTop,
            distanceToBottom,
            isInitialBottomPositioning,
            visibleDistanceToBottom: isInitialBottomPositioning
                ? 0
                : distanceToBottom,
        });
    }

    return samples;
}

const EMPTY_INLINE_INTERACTION_ITEMS: InlineInteractionItem[] = [];

function ChatUIWindow({ mobileEnvironmentSwitch }: { mobileEnvironmentSwitch?: React.ReactNode } = {}) {
    // 集成主题系统
    useTheme("chat_ui");
    // 窗口已挂载即就绪；打开的会话由 ConversationUI 自己登记，读完排好版后冷启动加载画面才淡出
    useColdStartHold(false);

    // 防泄露模式配置
    const { getConfigValue } = useFeatureConfig();
    const antiLeakageEnabled = getConfigValue("anti_leakage", "enabled") === "true";
    // 桌面：搜索与新对话嵌进侧栏标题栏行（macOS 与红黄绿按钮同排），不单独占行
    const titleBarLayout = useWindowTitleBarLayout();
    const framelessTitleBar = useFramelessTitleBar();
    const macOverlayTitleBar = useMacOverlayTitleBar();
    // 窄屏布局的顶部栏：右侧为 Windows 窗口控制按钮留位（顶部栏 px-2）
    const narrowHeaderInset = useWindowControlsInset(8);
    // 侧栏「搜索 / 新对话」悬停提示里的当前快捷键（用户可在设置里改）
    const shortcutHint = (actionId: string) => formatShortcutDisplay(getConfigValue(
        "shortcuts",
        APP_SHORTCUT_KEY_PREFIX + actionId,
        SHORTCUT_ACTIONS.find((action) => action.id === actionId)?.defaultShortcut ?? "",
    ));

    // 检测移动端
    const isNarrow = useIsMobile();
    const isMobilePlatform = useIsMobilePlatform();
    // 移动平台一律走单 WebView 壳；桌面窄屏仅做布局响应（能力仍按平台判断）
    const isMobile = isMobilePlatform || isNarrow;
    const platform = usePlatform();
    const [sidebarOpen, setSidebarOpen] = useState(false);
    const [mobileList, setMobileList] = useState<"chat" | "butler">("chat");
    const [conversationKind, setConversationKind] = useState("");
    const [conversationTitle, setConversationTitle] = useState("");
    const [conversationAssistantName, setConversationAssistantName] = useState("");
    const [searchOpen, setSearchOpen] = useState(false);
    const [pendingScrollMessageId, setPendingScrollMessageId] = useState<number | null>(null);
    const [pendingPreviewFileSelection, setPendingPreviewFileSelection] =
        useState<PreviewFileContextSelection | null>(null);

    const [pluginList, setPluginList] = useState<any[]>([]);

    const [selectedConversation, setSelectedConversation] = useState<string>(() =>
        mobileEnvironmentSwitch ? sessionStorage.getItem("aipp.mobile.localConversation") ?? "" : "");
    const conversationUIRef = useRef<ConversationUIRef>(null);
    // 窗口级草稿：其他窗口可以把一段话放进新会话的输入框（如合集「在新会话里修改」）
    const [conversationDrafts] = useState(createConversationDraftStore);
    // 桌面聊天窗口的 Artifact 分栏：预览显示在右侧面板，不另开预览窗口
    const artifactPaneOpen = useArtifactPaneOpen();
    useEffect(() => {
        enableArtifactPane(!isMobile);
        return () => enableArtifactPane(false);
    }, [isMobile]);
    const selectedConversationRef = useRef(selectedConversation);
    const lastChatPerfResultRef = useRef<ChatScrollPerfTestOutcome | null>(null);
    const virtualRowHeightDriftRef = useRef(
        new Map<string, {
            changeCount: number;
            minHeight: number;
            maxHeight: number;
            lastHeight: number;
            estimatedHeight?: number;
            parts?: VirtualRowMessagePart[];
        }>(),
    );
    const { listConversations } = useConversationManager();

    // 只为当前会话弹审批（权限弹窗与工具调用确认卡片），聚焦时这个会话的审批不再发系统通知。
    useApprovalSurface(selectedConversation ? [parseInt(selectedConversation, 10)] : []);

    const acceptBackgroundRequests = useFocusedWindow();

    // 操作权限对话框
    const {
        pendingRequest,
        isDialogOpen,
        decisionError,
        isSubmitting,
        handleDecision,
    } = useOperationPermission({
        acceptBackgroundRequests,
        conversationId: selectedConversation ? parseInt(selectedConversation) : undefined,
    });
    const {
        pendingRequest: pendingAcpRequest,
        isDialogOpen: isAcpDialogOpen,
        decisionError: acpDecisionError,
        isSubmitting: isAcpSubmitting,
        handleDecision: handleAcpDecision,
    } = useAcpPermission({
        acceptBackgroundRequests,
        conversationId: selectedConversation ? parseInt(selectedConversation) : undefined,
    });
    const {
        questionRequest: elicitationQuestionRequest,
        decisionError: elicitationDecisionError,
        handleSubmit: handleElicitationSubmit,
        handleCancel: handleElicitationCancel,
    } = useAcpElicitation({
        conversationId: selectedConversation ? parseInt(selectedConversation) : undefined,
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
        conversationId: selectedConversation ? parseInt(selectedConversation) : undefined,
    });
    const {
        pendingRequest: pendingPreviewFileRequest,
        isDialogOpen: isPreviewFileDialogOpen,
        callId: previewFileCallId,
        messageId: previewFileMessageId,
        handleOpenChange: handlePreviewFileOpenChange,
        reopenPersistedPreview: reopenPersistedPreviewFile,
    } = usePreviewFile({
        conversationId: selectedConversation ? parseInt(selectedConversation) : undefined,
    });
    const { requests: vaultUseRequests, respond: respondVaultUse } = useVaultUseRequests(
        selectedConversation ? parseInt(selectedConversation) : null,
    );
    const vaultInput = useVaultInputRequests(selectedConversation ? parseInt(selectedConversation) : null);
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

    // 移动端选择对话后自动关闭侧边栏
    const handleSelectConversation = useCallback(
        (conversationId: string) => {
            setSelectedConversation(conversationId);
            if (isMobile) {
                setSidebarOpen(false);
            }
        },
        [isMobile]
    );

    useNotificationDestination(!isMobilePlatform, target => {
        if (target.kind !== "chat") return;
        setSearchOpen(false);
        setSidebarOpen(false);
        setPendingScrollMessageId(null);
        if (target.id !== null) handleSelectConversation(String(target.id));
    });

    // 移动端新对话后自动关闭侧边栏
    const handleNewConversation = useCallback(() => {
        setSelectedConversation("");
        if (isMobile) {
            setSidebarOpen(false);
        }
    }, [isMobile]);

    // 移动端统一入口事件：通知点击定位会话（#251）与桌面图标快捷方式新建对话（#257）
    useEffect(() => {
        if (!isMobilePlatform) return;
        const processConversationTargets = async () => {
            const targets = drainMobileConversationTargets();
            if (!targets.length) return;
            const latest = targets[targets.length - 1];
            setSearchOpen(false);
            setSidebarOpen(false);
            setPendingScrollMessageId(null);
            try {
                const exists = await invoke<boolean>("conversation_exists", {
                    conversationId: latest.conversationId,
                });
                if (!exists) {
                    toast.error(`目标会话 #${latest.conversationId} 已不存在或已被删除`);
                    return;
                }
                handleSelectConversation(String(latest.conversationId));
            } catch (error) {
                toast.error(`打开目标会话失败: ${String(error)}`);
            }
        };
        const processNewChat = () => {
            if (!consumePendingMobileNewChat()) return;
            setSearchOpen(false);
            handleNewConversation();
        };

        void processConversationTargets();
        processNewChat();

        const onOpenConversation = () => {
            void processConversationTargets();
        };
        const onNewChat = () => {
            processNewChat();
        };
        window.addEventListener(MOBILE_OPEN_CONVERSATION_EVENT, onOpenConversation);
        window.addEventListener(MOBILE_NEW_CHAT_EVENT, onNewChat);
        return () => {
            window.removeEventListener(MOBILE_OPEN_CONVERSATION_EVENT, onOpenConversation);
            window.removeEventListener(MOBILE_NEW_CHAT_EVENT, onNewChat);
        };
    }, [isMobilePlatform, handleSelectConversation, handleNewConversation]);

    // 移动端会话抽屉内左滑关闭手势（#258）：避开屏幕边缘系统返回手势，不与列表项左滑删除冲突。
    const drawerSwipeStartRef = useRef<{ x: number; y: number; active: boolean } | null>(null);
    const handleDrawerTouchStart = useCallback((event: React.TouchEvent<HTMLDivElement>) => {
        if (event.touches.length !== 1) return;
        const touch = event.touches[0];
        // Avoid left/right 24px edge zones owned by Android gesture navigation.
        if (touch.clientX < 24) {
            drawerSwipeStartRef.current = null;
            return;
        }
        // If touch originates inside a conversation row with swipe-to-delete enabled, let the row own horizontal left swipes.
        const target = event.target as HTMLElement | null;
        if (target?.closest('[data-aipp-slot="chat-conversation-list-item"]')) {
            drawerSwipeStartRef.current = null;
            return;
        }
        drawerSwipeStartRef.current = { x: touch.clientX, y: touch.clientY, active: true };
    }, []);
    const handleDrawerTouchMove = useCallback((event: React.TouchEvent<HTMLDivElement>) => {
        const start = drawerSwipeStartRef.current;
        if (!start?.active || event.touches.length !== 1) return;
        const touch = event.touches[0];
        const dx = touch.clientX - start.x;
        const dy = touch.clientY - start.y;
        if (Math.abs(dy) > 36 && Math.abs(dy) > Math.abs(dx)) {
            start.active = false;
            return;
        }
        if (dx < -64 && Math.abs(dx) > Math.abs(dy) * 1.5) {
            start.active = false;
            setSidebarOpen(false);
        }
    }, []);
    const handleDrawerTouchEnd = useCallback(() => {
        drawerSwipeStartRef.current = null;
    }, []);

    const handleConversationChange = useCallback((conv?: Conversation) => {
        setConversationKind(conv?.conversation_kind ?? "");
        setConversationTitle(conv?.name || "");
        setConversationAssistantName(conv?.assistant_name || "");
    }, []);

    useEffect(() => {
        selectedConversationRef.current = selectedConversation;
        if (mobileEnvironmentSwitch) sessionStorage.setItem("aipp.mobile.localConversation", selectedConversation);
    }, [selectedConversation, mobileEnvironmentSwitch]);

    const runConversationScrollPerfTest = useCallback(
        async (
            options: ChatScrollPerfTestOptions = {},
        ): Promise<ChatScrollPerfTestResult> => {
            const conversationIndex = Math.max(0, options.conversationIndex ?? 1);
            const testStartedAt = performance.now();
            const emitProgress = (
                phase: string,
                extra: Record<string, unknown> = {},
            ) => {
                void emit("chat-scroll-perf-progress", {
                    recordedAt: new Date().toISOString(),
                    conversationIndex,
                    phase,
                    ...extra,
                });
            };
            const perfWindow = window as Window & {
                __AIPP_CHAT_SCROLL_PERF_ACTIVE__?: boolean;
            };
            perfWindow.__AIPP_CHAT_SCROLL_PERF_ACTIVE__ = true;
            try {
                emitProgress("start");
                if (isMobile) {
                    setSidebarOpen(false);
                }

                const conversations = await listConversations(1, 100);
                emitProgress("conversations-loaded", {
                    conversationCount: conversations.length,
                });
                const targetConversation = options.conversationId != null
                    ? conversations.find((item) => item.id === options.conversationId)
                    : conversations[conversationIndex];
                if (!targetConversation) {
                    throw new Error(
                        options.conversationId != null
                            ? `Conversation id ${options.conversationId} is not among the ${conversations.length} most recent conversation(s).`
                            : `Conversation index ${conversationIndex} is unavailable; only ${conversations.length} conversation(s) were loaded.`,
                    );
                }

                const targetConversationId = targetConversation.id.toString();
                if (selectedConversationRef.current !== targetConversationId) {
                    setSelectedConversation(targetConversationId);
                }

                await waitForCondition(
                    () => selectedConversationRef.current === targetConversationId,
                    { timeoutMs: 4000 },
                );
                emitProgress("conversation-selected", {
                    conversationId: targetConversationId,
                });

                await waitForCondition(() => {
                    const scrollContainer = document.querySelector(
                        "[data-aipp-slot='chat-conversation-scroll']",
                    ) as HTMLDivElement | null;
                    return (
                        !!scrollContainer
                        && scrollContainer.querySelectorAll("[data-message-item]")
                        .length > 0
                    );
                }, { timeoutMs: 10000, intervalMs: 50 });
                const messagesRenderedMs = performance.now() - testStartedAt;
                emitProgress("messages-rendered", { messagesRenderedMs });

                const scrollContainer = document.querySelector(
                    "[data-aipp-slot='chat-conversation-scroll']",
                ) as HTMLDivElement | null;
                if (!scrollContainer) {
                    throw new Error("Chat scroll container was not found.");
                }

                const initialSettleSamples = await sampleInitialScrollSettle(
                    scrollContainer,
                    72,
                );
                const initialSettleMs = performance.now() - testStartedAt - messagesRenderedMs;
                const lastInitialSample =
                    initialSettleSamples[initialSettleSamples.length - 1];
                const initialMaxScrollTop = Math.max(
                    0,
                    lastInitialSample?.maxScrollTop
                    ?? scrollContainer.scrollHeight - scrollContainer.clientHeight,
                );
                const initialScrollTop =
                    lastInitialSample?.scrollTop ?? scrollContainer.scrollTop;
                const initialDistanceToBottom = Math.max(
                    0,
                    lastInitialSample?.distanceToBottom
                    ?? initialMaxScrollTop - initialScrollTop,
                );
                const initialMaxDistanceToBottomDuringSettle = Math.max(
                    0,
                    ...initialSettleSamples.map((sample) => sample.distanceToBottom),
                );
                const initialMaxVisibleDistanceToBottomDuringSettle = Math.max(
                    0,
                    ...initialSettleSamples.map(
                        (sample) => sample.visibleDistanceToBottom,
                    ),
                );
                const initialFirstAwayFromBottomFrame =
                    initialSettleSamples.find(
                        (sample) => sample.distanceToBottom > 4,
                    )?.frame ?? null;
                const initialFirstVisibleAwayFromBottomFrame =
                    initialSettleSamples.find(
                        (sample) => sample.visibleDistanceToBottom > 4,
                    )?.frame ?? null;
                const compactInitialSettleSamples = initialSettleSamples.filter(
                    (sample) =>
                        sample.frame < 8
                        || sample.frame % 4 === 0
                        || sample.distanceToBottom > 4
                        || sample.isInitialBottomPositioning
                        || sample.frame >= initialSettleSamples.length - 4,
                );
                emitProgress("initial-position", {
                    initialScrollTop,
                    initialMaxScrollTop,
                    initialDistanceToBottom,
                    initialMaxDistanceToBottomDuringSettle,
                    initialMaxVisibleDistanceToBottomDuringSettle,
                    initialFirstAwayFromBottomFrame,
                    initialFirstVisibleAwayFromBottomFrame,
                });

                // Match real user scrolling: cancel initial bottom-follow before
                // programmatically driving the probe, otherwise it fights the test.
                scrollContainer.dispatchEvent(new WheelEvent("wheel", { bubbles: true }));
                if (options.direction !== "up") {
                    scrollContainer.scrollTop = 0;
                }
                await waitForAnimationFrames(2);
                window.__AIPP_CHAT_PERF_CAPTURE__?.resetVirtualRowHeightDrift?.();

                const messageItemCount = scrollContainer.querySelectorAll(
                    "[data-message-item]",
                ).length;
                emitProgress("probe-start", {
                    messageItemCount,
                });
                const probeResult = await runScrollPerformanceProbe(scrollContainer, {
                    direction: options.direction,
                    durationMs: options.scrollDurationMs,
                    includeReturnTrip: options.includeReturnTrip,
                    settleFrameCount: options.settleFrameCount,
                });
                emitProgress("probe-complete", {
                    sampleCount: probeResult.sampleCount,
                });

                const result: ChatScrollPerfTestResult = {
                    ...probeResult,
                    recordedAt: new Date().toISOString(),
                    conversationId: targetConversationId,
                    conversationIndex,
                    conversationName: targetConversation.name,
                    messageItemCount,
                    initialScrollTop,
                    messagesRenderedMs,
                    initialSettleMs,
                    initialMaxScrollTop,
                    initialDistanceToBottom,
                    initialAtBottom: initialDistanceToBottom <= 4,
                    initialMaxDistanceToBottomDuringSettle,
                    initialMaxVisibleDistanceToBottomDuringSettle,
                    initialFirstAwayFromBottomFrame,
                    initialFirstVisibleAwayFromBottomFrame,
                    initialSettleSamples: compactInitialSettleSamples,
                    rowHeightDrift:
                        window.__AIPP_CHAT_PERF_CAPTURE__?.getVirtualRowHeightDrift?.()
                        ?? [],
                    rowEstimateSummary:
                        window.__AIPP_CHAT_PERF_CAPTURE__?.getVirtualRowEstimateSummary?.()
                        ?? null,
                    viewportWidth: scrollContainer.clientWidth,
                };

                lastChatPerfResultRef.current = result;
                await emit("chat-scroll-perf-result", result);
                console.log("[AIPP][chat-scroll-perf]", result);
                window.dispatchEvent(
                    new CustomEvent("aipp:chat-scroll-perf-result", {
                        detail: result,
                    }),
                );

                return result;
            } catch (error) {
                const failure: ChatScrollPerfTestErrorResult = {
                    recordedAt: new Date().toISOString(),
                    conversationIndex,
                    error: getErrorMessage(error),
                };
                lastChatPerfResultRef.current = failure;
                await emit("chat-scroll-perf-result", failure);
                console.error("[AIPP][chat-scroll-perf][error]", failure, error);
                window.dispatchEvent(
                    new CustomEvent("aipp:chat-scroll-perf-result", {
                        detail: failure,
                    }),
                );
                throw error;
            } finally {
                perfWindow.__AIPP_CHAT_SCROLL_PERF_ACTIVE__ = false;
            }
        },
        [isMobile, listConversations],
    );

    const handleSearchSelect = useCallback((hit: ConversationSearchHit) => {
        setSelectedConversation(hit.conversation_id.toString());
        if (hit.message_id) {
            setPendingScrollMessageId(hit.message_id);
        }
    }, []);

    const handlePreviewFileContextSelection = useCallback((selection: PreviewFileContextSelection) => {
        if (selection.conversationId) {
            setSelectedConversation(selection.conversationId.toString());
        }
        if (selection.messageId) {
            setPendingScrollMessageId(selection.messageId);
        }
        setPendingPreviewFileSelection(selection);
    }, []);

    useEffect(() => {
        const unsubscribe = listen<PreviewFileContextSelection>("preview-file-context-selected", (event) => {
            handlePreviewFileContextSelection(event.payload);
        });

        return () => {
            unsubscribe.then((unlisten) => unlisten());
        };
    }, [handlePreviewFileContextSelection]);

    useEffect(() => {
        if (!pendingPreviewFileSelection) {
            return;
        }
        if (
            pendingPreviewFileSelection.conversationId &&
            selectedConversation !== pendingPreviewFileSelection.conversationId.toString()
        ) {
            return;
        }

        reopenPersistedPreviewFile(pendingPreviewFileSelection.callId);
        setPendingPreviewFileSelection(null);
    }, [pendingPreviewFileSelection, reopenPersistedPreviewFile, selectedConversation]);

    // 应用内快捷键
    useAppShortcuts("chat", {
        new: handleNewConversation,
        search: () => setSearchOpen(true),
        stats: () => conversationUIRef.current?.openStats(),
        export: () => conversationUIRef.current?.openExport(),
        settings: () => conversationUIRef.current?.openSettings(),
        toggle_sidebar: () => conversationUIRef.current?.toggleSidebar(),
        open_sidebar_window: () => conversationUIRef.current?.openSidebarWindow(),
    });

    useEffect(() => {
        if (!pendingScrollMessageId) {
            return;
        }
        if (!selectedConversation) {
            return;
        }
        let attempts = 0;
        const handle = window.setInterval(() => {
            attempts += 1;
            if (conversationUIRef.current) {
                conversationUIRef.current.scrollToMessage(pendingScrollMessageId);
                setPendingScrollMessageId(null);
                window.clearInterval(handle);
            } else if (attempts >= 10) {
                setPendingScrollMessageId(null);
                window.clearInterval(handle);
            }
        }, 200);
        return () => window.clearInterval(handle);
    }, [pendingScrollMessageId, selectedConversation]);

    // 组件挂载完成后，发送窗口加载事件，通知 AskWindow
    useEffect(() => {
        emit("chat-ui-window-load");

        // 监听 AskWindow 发来的选中对话事件 (只注册一次)
        const unlisten = getCurrentWebviewWindow().listen("select_conversation", (event) => {
            const convId = event.payload;
            if (convId && convId !== "") {
                setSelectedConversation(convId as string);
            }
        });
        // 切到新会话，并把一段话 / 自动选中的助手 / 选区引用文本放进输入框（不自动发送）
        const unlistenDraft = getCurrentWebviewWindow().listen<StartConversationDraftPayload>(START_CONVERSATION_WITH_DRAFT_EVENT, (event) => {
            const payload = event.payload ?? {};
            if (typeof payload.text === "string") {
                conversationDrafts.set("", payload.text);
            } else if (payload.quoteSelection && selectedConversationRef.current !== "") {
                conversationDrafts.set("", "");
            }
            if (payload.quoteSelection) {
                if (selectedConversationRef.current !== "") {
                    conversationDrafts.clearSelections("");
                }
                conversationDrafts.addSelection("", {
                    kind: "chat_quote",
                    selection: payload.quoteSelection,
                });
            }
            if (payload.assistantId != null) {
                conversationUIRef.current?.selectNewChatAssistant(payload.assistantId);
            }
            setSelectedConversation("");
            requestAnimationFrame(() => conversationUIRef.current?.focus());
        });

        // 监听窗口焦点变化
        const windowFocusUnlisten = getCurrentWebviewWindow().onFocusChanged(({ payload: focused }) => {
            if (focused) {
                // 窗口获得焦点时，使用 requestAnimationFrame 聚焦到输入框
                requestAnimationFrame(() => {
                    conversationUIRef.current?.focus();
                });
            }
        });

        // 监听窗口隐藏事件，重置状态准备下次打开
        const unlistenHidden = listen("chat-ui-window-hidden", () => {
            console.log("ChatUIWindow hidden, resetting state");
            // 重置选中的对话，下次打开时显示新对话界面
            setSelectedConversation("");
            setConversationTitle("");
            setSidebarOpen(false);
        });

        return () => {
            unlisten.then((unlisten) => unlisten());
            windowFocusUnlisten.then((unlistenFn) => unlistenFn());
            unlistenHidden.then((unlistenFn) => unlistenFn());
            unlistenDraft.then((unlistenFn) => unlistenFn());
        };
    }, []);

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

    useEffect(() => {
        const api = {
            runConversationScrollTest: runConversationScrollPerfTest,
            runSecondConversationScrollTest: (
                options: Omit<ChatScrollPerfTestOptions, "conversationIndex"> = {},
            ) =>
                runConversationScrollPerfTest({
                    ...options,
                    conversationIndex: 1,
                }),
            getLastResult: () => lastChatPerfResultRef.current,
        };

        window.__AIPP_CHAT_PERF__ = api;

        return () => {
            if (window.__AIPP_CHAT_PERF__ === api) {
                delete window.__AIPP_CHAT_PERF__;
            }
        };
    }, [runConversationScrollPerfTest]);

    useEffect(() => {
        const messageRenderCounts = new Map<number, number>();
        const capture = {
            recordMessageItemRender: (messageId: number) => {
                messageRenderCounts.set(
                    messageId,
                    (messageRenderCounts.get(messageId) ?? 0) + 1,
                );
            },
            resetMessageItemRenderCounts: () => {
                messageRenderCounts.clear();
            },
            getMessageItemRenderCounts: () => Object.fromEntries(messageRenderCounts),
            recordVirtualRowHeight: (
                key: string,
                height: number,
                estimatedHeight?: number,
                parts?: VirtualRowMessagePart[],
            ) => {
                const map = virtualRowHeightDriftRef.current;
                const existing = map.get(key);
                if (!existing) {
                    map.set(key, {
                        changeCount: 1,
                        minHeight: height,
                        maxHeight: height,
                        lastHeight: height,
                        estimatedHeight,
                        parts,
                    });
                    return;
                }

                if (estimatedHeight !== undefined) {
                    existing.estimatedHeight = estimatedHeight;
                }
                if (parts) {
                    existing.parts = parts;
                }
                if (existing.lastHeight === height) {
                    return;
                }

                existing.changeCount += 1;
                existing.minHeight = Math.min(existing.minHeight, height);
                existing.maxHeight = Math.max(existing.maxHeight, height);
                existing.lastHeight = height;
            },
            resetVirtualRowHeightDrift: () => {
                virtualRowHeightDriftRef.current.clear();
            },
            getVirtualRowHeightDrift: () => Array.from(
                virtualRowHeightDriftRef.current,
                ([key, value]) => ({
                    key,
                    changeCount: value.changeCount,
                    minHeight: Math.round(value.minHeight * 100) / 100,
                    maxHeight: Math.round(value.maxHeight * 100) / 100,
                    delta: Math.round((value.maxHeight - value.minHeight) * 100) / 100,
                    lastHeight: Math.round(value.lastHeight * 100) / 100,
                }),
            )
                .sort((a, b) => b.delta - a.delta || b.changeCount - a.changeCount)
                .slice(0, 12),
            getVirtualRowEstimateSummary: () => {
                const rows = Array.from(virtualRowHeightDriftRef.current)
                    .filter(([, value]) => value.estimatedHeight !== undefined)
                    .map(([key, value]) => ({
                        key,
                        estimatedHeight: Math.round(value.estimatedHeight ?? 0),
                        measuredHeight: Math.round(value.lastHeight),
                        parts: value.parts,
                    }));
                return {
                    measuredRowCount: rows.length,
                    totalEstimatedHeight: rows.reduce((sum, row) => sum + row.estimatedHeight, 0),
                    totalMeasuredHeight: rows.reduce((sum, row) => sum + row.measuredHeight, 0),
                    rows: rows
                        .sort((a, b) =>
                            Math.abs(b.estimatedHeight - b.measuredHeight)
                            - Math.abs(a.estimatedHeight - a.measuredHeight))
                        .slice(0, 40),
                };
            },
        };

        window.__AIPP_CHAT_PERF_CAPTURE__ = capture;

        return () => {
            if (window.__AIPP_CHAT_PERF_CAPTURE__ === capture) {
                delete window.__AIPP_CHAT_PERF_CAPTURE__;
            }
        };
    }, []);

    // 移动端布局
    if (isMobile) {
        const mobileButler = isMobilePlatform && (conversationKind === "butler_main" || conversationKind === "butler_contact");
        const mobileTitle = conversationTitle || "新会话";
        const drag = dragRegionProps(framelessTitleBar);

        return (
            <ConversationDraftContext.Provider value={conversationDrafts}>
            <AntiLeakageProvider enabled={antiLeakageEnabled}>
                <div className="flex flex-col h-screen bg-background" data-aipp-window="chat_ui" data-aipp-slot="window-root">
                    {/* 移动端顶部栏 */}
                    <div
                        className={`flex-none flex select-none items-center justify-between gap-1 px-2 py-3 bg-background border-b border-border safe-top${platform === "android" ? " safe-top-android" : ""}`}
                        style={{ ...narrowHeaderInset, ...(macOverlayTitleBar ? { paddingLeft: MAC_TRAFFIC_LIGHTS_SAFE_LEFT } : undefined) }}
                        {...drag}
                        data-aipp-slot="chat-mobile-header"
                    >
                        <Sheet open={sidebarOpen} onOpenChange={setSidebarOpen}>
                            <SheetTrigger asChild>
                                <Button variant="ghost" size="icon" className="min-h-11 min-w-11" aria-label="打开会话列表">
                                    <Menu className="h-5 w-5" />
                                </Button>
                            </SheetTrigger>
                            <SheetContent
                                side="left"
                                className={`w-[300px] max-w-[85vw] p-0 flex flex-col gap-0 overflow-hidden rounded-r-2xl border-r-0 bg-background safe-top${platform === "android" ? " safe-top-android" : ""}`}
                                aria-describedby={undefined}
                                hideCloseButton
                                // 关闭时不把焦点还给菜单按钮：否则从抽屉打开搜索后，约 300ms 的关闭动画结束会抢走搜索框焦点、收起键盘。
                                onCloseAutoFocus={event => event.preventDefault()}
                                onTouchStart={handleDrawerTouchStart}
                                onTouchMove={handleDrawerTouchMove}
                                onTouchEnd={handleDrawerTouchEnd}
                                onTouchCancel={handleDrawerTouchEnd}
                                data-aipp-slot="chat-mobile-sidebar"
                            >
                                <SheetTitle className="sr-only">导航菜单</SheetTitle>
                                <ChatUIInfomation showArtifacts={true} showSchedule={false} isMobile={true} preferInAppNavigation={isMobilePlatform} onNavigate={() => setSidebarOpen(false)} />
                                {isMobilePlatform && <div className="mx-3 grid grid-cols-2 gap-1 rounded-lg bg-muted p-1" data-aipp-slot="chat-mobile-list-switch">
                                    {(["chat", "butler"] as const).map(mode => <Button key={mode} variant="ghost"
                                        aria-pressed={mobileList === mode}
                                        className={`min-h-11 rounded-md font-medium ${mobileList === mode ? "bg-background text-foreground shadow-sm hover:bg-background" : "text-muted-foreground"}`}
                                        onClick={() => setMobileList(mode)}>
                                        {mode === "chat" ? "聊天" : "管家"}
                                    </Button>)}
                                </div>}
                                {isMobilePlatform && mobileList === "butler" ? <MobileButlerContacts onSelect={handleSelectConversation} /> : <>
                                <ChatUIToolbar
                                    onNewConversation={handleNewConversation}
                                    onSearch={() => { setSidebarOpen(false); setSearchOpen(true); }}
                                />
                                <ConversationList
                                    conversationId={selectedConversation}
                                    onSelectConversation={handleSelectConversation}
                                />
                                </>}
                            </SheetContent>
                        </Sheet>
                        {/* 标题 + 助手名副标题；有会话时点击标题重命名，两侧空白和无会话标题可拖动窗口 */}
                        <div className="flex min-w-0 flex-1 items-center justify-start self-stretch" {...drag}>
                            {selectedConversation && !mobileButler ? (
                                <button
                                    type="button"
                                    className="flex min-h-11 max-w-full flex-col items-start justify-center rounded-md px-2 text-left leading-tight active:bg-muted"
                                    data-aipp-slot="chat-mobile-title"
                                    aria-label={`重命名会话：${mobileTitle}`}
                                    onClick={() => conversationUIRef.current?.openTitleEdit()}
                                >
                                    <span className="max-w-full truncate text-base font-semibold text-foreground">{mobileTitle}</span>
                                    {conversationAssistantName ? (
                                        <span className="mt-0.5 max-w-full truncate text-xs text-muted-foreground" data-aipp-slot="chat-mobile-subtitle">
                                            {conversationAssistantName}
                                        </span>
                                    ) : null}
                                </button>
                            ) : (
                                <div
                                    className="flex min-h-11 max-w-full flex-col items-start justify-center px-2 leading-tight"
                                    data-aipp-slot="chat-mobile-title"
                                    {...drag}
                                >
                                    <span className="max-w-full truncate text-base font-semibold text-foreground" {...drag}>{mobileTitle}</span>
                                </div>
                            )}
                        </div>
                        <div className="flex items-center self-stretch" {...drag}>
                            {!isMobilePlatform && <OnboardingSetupChip />}
                            {mobileEnvironmentSwitch}
                            {selectedConversation ? (
                                <Button
                                    variant="ghost"
                                    size="icon"
                                    className="min-h-11 min-w-11"
                                    aria-label="会话详情"
                                    data-aipp-slot="chat-mobile-details"
                                    onClick={() => conversationUIRef.current?.openDetails()}
                                >
                                    <PanelRight className="h-5 w-5" />
                                </Button>
                            ) : null}
                            <Button variant="ghost" size="icon" className="min-h-11 min-w-11" onClick={handleNewConversation} aria-label="新建对话">
                                <Plus className="h-5 w-5" />
                            </Button>
                        </div>
                    </div>
                    {/* 桌面窗口拉窄后同样是无边框窗口，窗口控制按钮与顶部栏同排（顶部栏中线 34） */}
                    <FloatingWindowControls centerY={34} right={8} />
                    {isMobilePlatform && <MobileOfflineBanner />}

                    {/* 主内容区域 */}
                    <div className="flex-1 min-h-0 overflow-hidden" data-aipp-slot="chat-main-content">
                        <ConversationUI
                            ref={conversationUIRef}
                            pluginList={pluginList}
                            conversationId={selectedConversation}
                            onChangeConversationId={setSelectedConversation}
                            isMobile={true}
                            windowLabel={mobileButler ? "butler_experiment" : "chat_ui"}
                            allowRename={!mobileButler}
                            allowDelete={!mobileButler}
                            busySendBehavior={mobileButler ? "interrupt" : "queue"}
                            onConversationChange={handleConversationChange}
                            inlineInteractionItems={inlineInteractionItems}
                            inlineInteractionVisible={hasInlineInteraction}
                            previewFileOpen={isPreviewFileDialogOpen}
                            onPreviewFileContextClick={handlePreviewFileContextSelection}
                        />
                    </div>

                    {/* 操作权限对话框 */}
                    <ConversationSearchDialog
                        open={searchOpen}
                        onOpenChange={setSearchOpen}
                        onSelectResult={handleSearchSelect}
                    />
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
                </div>
            </AntiLeakageProvider>
            </ConversationDraftContext.Provider>
        );
    }

    // 桌面端布局
    const sidebarToolbar = (
        <ChatUIToolbar
            layout={titleBarLayout ? "inline" : "row"}
            onNewConversation={handleNewConversation}
            onSearch={() => setSearchOpen(true)}
            newConversationShortcut={shortcutHint("chat.new")}
            searchShortcut={shortcutHint("chat.search")}
        />
    );
    return (
        <ConversationDraftContext.Provider value={conversationDrafts}>
        <AntiLeakageProvider enabled={antiLeakageEnabled}>
            <div className="flex h-screen bg-background" data-aipp-window="chat_ui" data-aipp-slot="window-root">
                {/* 与总管家窗口统一：侧栏与主区平铺、纯色背景，以分隔线区分，右侧头部与详情栏从窗口顶部占满 */}
                <div className="flex-none w-[280px] flex flex-col border-r border-border bg-muted/30 overflow-hidden" data-aipp-slot="chat-sidebar">
                    {titleBarLayout ? (
                        <ChatUIInfomation titleBarActions={sidebarToolbar} />
                    ) : (
                        <>
                            <ChatUIInfomation />
                            {sidebarToolbar}
                        </>
                    )}
                    <ConversationList
                        conversationId={selectedConversation}
                        onSelectConversation={handleSelectConversation}
                    />
                </div>

                <div className="relative flex flex-1 min-w-0 bg-background" data-aipp-slot="chat-main-content">
                    {/* 会话始终在这一层，开关分栏不会重建会话界面 */}
                    <div className="relative flex-1 min-w-0 overflow-auto" data-aipp-slot="chat-main-conversation">
                        {!selectedConversation && !artifactPaneOpen && <div className={`absolute top-2 z-10 ${platform === "windows" ? "right-36" : "right-4"}`}><OnboardingSetupChip /></div>}
                        <ConversationUI
                            ref={conversationUIRef}
                            pluginList={pluginList}
                            conversationId={selectedConversation}
                            onChangeConversationId={setSelectedConversation}
                            inlineInteractionItems={inlineInteractionItems}
                            inlineInteractionVisible={hasInlineInteraction}
                            onPreviewFileContextClick={handlePreviewFileContextSelection}
                            headerExtraActions={selectedConversation ? <OnboardingSetupChip /> : undefined}
                            // Windows 窗口控制按钮由 ConversationUI 摆放：有标题栏时排进标题栏或展开的详情栏头部，
                            // 没有会话时浮在右上角（新会话发出首条消息后标题栏立即出现，按钮随之移入）；
                            // 打开 Artifact 分栏时按钮移到分栏工具栏末尾
                            showWindowControls={!artifactPaneOpen}
                        />
                    </div>
                    {artifactPaneOpen && <ChatArtifactPane />}
                </div>

                <ConversationSearchDialog
                    open={searchOpen}
                    onOpenChange={setSearchOpen}
                    onSelectResult={handleSearchSelect}
                />

                {/* 操作权限对话框 */}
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
            </div>
        </AntiLeakageProvider>
        </ConversationDraftContext.Provider>
    );
}

export default ChatUIWindow;
