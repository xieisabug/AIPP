import { readPersistedAgentActivities, useResetHistory } from "./butler/useResetHistory";
import { CLAUDE_PERMISSION_MODES, SESSION_PERMISSION_OPTIONS, isRiskyPermission } from "@/data/agentPermissions";
import { useClaudeComposerPermissions } from "@/hooks/useClaudeComposerPermissions";
import { useCodexComposerSettings } from "@/hooks/useCodexComposerSettings";
import { useNextAgentPermissions } from "@/hooks/useNextAgentPermissions";
import { composerKey, dropSavedComposerRows, upsertPersistedRow, type ComposerReceipt } from "@/utils/composerMessage";
import { afterSendMotion, isSendMotionRunning } from "./conversation/sendMotion";
import { MessageDeletionProvider } from "./message-item/MessageDeletion";
import { usePluginMessageActions } from "./conversation/usePluginMessageActions";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import { useMobileResume } from "@/hooks/useMobileResume";
import MobileRecoveryNotice from "./conversation/MobileRecoveryNotice";
import { invoke } from "@tauri-apps/api/core";
import {
    fetchConversationWithMessages,
    getCachedConversationSnapshot,
    getCachedQueuedMessages,
    setCachedConversationSnapshot,
    setCachedQueuedMessages,
} from "@/services/conversationSnapshotCache";
import {
    Fragment,
    useCallback,
    useContext,
    useEffect,
    useMemo,
    useRef,
    useState,
    forwardRef,
    useImperativeHandle,
    useLayoutEffect,
    type ReactNode,
} from "react";

import {
    Conversation,
    ConversationCancelEvent,
    MessageAddEvent,
    Message,
    QueuedConversationMessage,
    StreamEvent,
    ConversationWithMessages,
    GroupMergeEvent,
    MCPToolCallUpdateEvent,
    AcpConversationSessionState,
    AcpSessionConfigChoice,
    AcpSessionConfigOption,
    AgentActivityEvent,
} from "../data/Conversation";
import "katex/dist/katex.min.css";
import { listen, emit } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useArtifactFixRequests } from "@/utils/artifactFixRequest";
import FileDropArea from "./FileDropArea";
import useFileDropHandler from "../hooks/useFileDropHandler";
import { describeAskAiError } from "@/lib/askAiError";
import InputArea, { InputAreaRef } from "./conversation/InputArea";
import MessageEditDialog from "./MessageEditDialog";
import ConversationTitleEditDialog from "./ConversationTitleEditDialog";
import { useMessageGroups } from "../hooks/useMessageGroups";
import useFileManagement from "@/hooks/useFileManagement";
import { useConversationEvents } from "@/hooks/useConversationEvents";
import { useAssistantListListener } from "@/hooks/useAssistantListListener";
import { AssistantListItem } from "@/data/Assistant";
import { claimAgentConnectionEvent } from "./conversation/agentSessionNotice";
import { shouldShowPlanToggle } from "@/utils/agentPlanMode";
import {
    MANUAL_COMPACT_PROMPT,
    agentSupportsManualCompact,
} from "@/utils/agentWorkspace";
import AgentWorkspacePanel from "./chat-sidebar/AgentWorkspacePanel";
import type { ConversationWorkspaceInput, ConversationWorkspacesInfo } from "@/data/AgentWorkspace";
import { agentAllowsConfigMutation, agentSessionRestoreUnsupported } from "@/utils/agentCapabilities";

interface AgentRuntimeInfo {
    claude_permission_mode?: string | null;
    agent_kind: string;
    working_directory: string;
}

// 导入新创建的 hooks
import { usePluginManagement } from "@/hooks/usePluginManagement";
import { useSendButtonSlots } from "@/hooks/useSendButtonSlots";
import type { LoadedPlugin } from "@/services/PluginRuntime";
import { useScrollManagement } from "@/hooks/useScrollManagement";
import { useColdStartHold } from "@/hooks/useColdStartReveal";
import { useDraftRecovery } from "@/hooks/useDraftRecovery";
import { ConversationDraftContext, useConversationDraft, useConversationDraftStore } from "@/hooks/useConversationDraft";
import { previewMobile } from "@/mobile/navigation";
import { useAssistantRuntime } from "@/hooks/useAssistantRuntime";
import { ButlerResultsOnlyContext } from "./butler/ButlerPresentationContext";
import { useNativeChoices } from "./choices/useNativeChoices";
import { ButlerQuoteButton, ButlerQuoteChip, ButlerQuoteJumpContext, isQuotableMessage, quoteExcerpt, readMessageQuote, useButlerQuote } from "./butler/ButlerQuote";
import { restoreTranscriptPosition } from "./conversation/restoreTranscriptPosition";
import { useButlerTranscript } from "@/components/butler/useButlerTranscript";
import ButlerHeldToolCalls from "@/components/butler/ButlerHeldToolCalls";
import { useButlerInteractions, type InteractionRow } from "@/components/butler/butlerInteractions";
import { useButlerPeerTimeline } from "@/components/butler/useButlerPeerTimeline";
import { getAskTurn, useMessageProcessing } from "@/hooks/useMessageProcessing";
import { useReasoningExpand } from "@/hooks/useReasoningExpand";
import { webQuestionToResend } from "@/utils/deepSeekWeb";
import { useConversationOperations } from "@/hooks/useConversationOperations";
import { useAntiLeakage } from "@/contexts/AntiLeakageContext";

// 导入新创建的组件
import ConversationHeader from "./conversation/ConversationHeader";
import { FloatingWindowControls, WINDOW_HEADER_HEIGHT, dragRegionProps, useFramelessTitleBar } from "./window/WindowTitleBar";
import ConversationExportDialog from "./conversation/ConversationExportDialog";
import ConversationContent from "./conversation/ConversationContent";
import { isExecutionDetailOnly } from "./conversation/AgentActivityList";
import ConversationTurnRail, { makeTurnPreview } from "./conversation/ConversationTurnRail";
import { visibleText } from "../utils/turnContext";
import MobileTurnScrubber from "./conversation/MobileTurnScrubber";
import type { MessageScrollAlign } from "./conversation/scrollHighlight";
import { ToolErrorContinueProvider } from "./McpToolCall";
import IconButton from "./IconButton";
import { Button } from "./ui/button";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import { Badge } from "@/components/ui/badge";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Input } from "@/components/ui/input";
import { Separator } from "@/components/ui/separator";
import { Bot, Check, ChevronDown, ChevronLeft, LoaderCircle, Undo2, X } from "lucide-react";
import {
    MOBILE_INCOMING_SHARE_EVENT,
    getMobileNotificationPermissionStatus,
    requestMobileNotificationPermission,
} from "@/services/mobileNativeService";
import { drainMobileShares } from "@/mobile/mobileIntentQueue";
import { mergeSharedTextIntoDraft } from "@/mobile/mobileShareDraft";
import { ComposerPermissionPill, type PermissionPillGroup } from "./conversation/ComposerPermissionPill";
import { useChatReviewMode } from "./conversation/ChatReviewMode";
import { toast } from "sonner";
import { cn } from "@/utils/utils";

// 导入 Chat Sidebar 相关
import { ChatSidebar, ChatSidebarContent, type ContextItem, type TodoItem } from "./chat-sidebar";
import { artifactRunBinding, type ArtifactRunBinding } from "./chat-sidebar/types";
import { mapBackendTodo, useTodoList } from "@/hooks/useTodoList";
import { useArtifactExtractor } from "@/hooks/useArtifactExtractor";
import { useExplicitArtifacts } from "@/hooks/useExplicitArtifacts";
import { useContextList } from "@/hooks/useContextList";
import { mergeMessagesWithStreamingState, reuseEquivalentMessages } from "@/utils/streamingMessageState";
import { useFeatureConfig } from "@/hooks/feature/useFeatureConfig";
import { useIsMobilePlatform } from "@/hooks/use-platform";
import { useMobileConversationDetails } from "@/hooks/useMobileConversationDetails";
import { registerOfficeSelectionReceiver } from "@/services/officeSelectionReceiver";
import { buildComposerSelectionPrompt } from "@/utils/chatSelection";
import { parseOfficePreviewError } from "@/utils/officeFile";
import { startDiscussionInChat } from "@/utils/openConversationInChat";
import {
    useChatSelectionReview,
    type ActiveTextSelection,
    type ResolvedMessageSelectionMeta,
} from "./conversation/ChatSelectionReview";
import {
    ChatSelectionComposerContext,
    resolveComposerOfficeRefs,
} from "./conversation/chatSelectionContext";
import {
    ChatSelectionJumpContext,
    type ChatSelectionJumpTarget,
} from "./conversation/MessageTextSelection";

// 暴露给外部的方法接口
export interface ConversationUIRef {
    captureTranscriptPosition: () => void;
    focus: () => void;
    scrollToMessage: (messageId: number) => void;
    openStats: () => void;
    closeStats: () => void;
    openExport: () => void;
    closeExport: () => void;
    toggleSidebar: () => void;
    openSidebarWindow: () => void;
    openSettings: () => void;
    /** 打开当前会话重命名对话框（移动端顶栏点标题） */
    openTitleEdit: () => void;
    /** 移动端：打开会话详情面板（待办/上下文/制品/插件面板） */
    openDetails: () => void;
    /** 预选新会话的助手（例如从其他窗口「在 Chat 界面讨论」跳转过来时自动选中同一助手） */
    selectNewChatAssistant: (assistantId: number | null) => void;
}

export interface InlineInteractionItem {
    label?: string;
    key: string;
    requestId?: string;
    requireCallMarker?: boolean;
    taskQuestionPosition?: [number, number] | null;
    callId?: number | null;
    messageId?: number | null;
    content: ReactNode;
}

export interface PreviewFileContextSelection {
    callId: number;
    conversationId?: number;
    messageId?: number | null;
    requestId?: string | null;
}

interface AcpConfigSelectProps {
    option: AcpSessionConfigOption;
    disabled: boolean;
    onChange: (option: AcpSessionConfigOption, value: string) => void;
}

function formatAcpConfigChoice(choice: AcpSessionConfigChoice) {
    return choice.group_name ? `${choice.group_name} / ${choice.name}` : choice.name;
}

const ACP_CONFIG_VISIBLE_CHOICE_LIMIT = 80;

function AcpConfigSelect({ option, disabled, onChange }: AcpConfigSelectProps) {
    const [open, setOpen] = useState(false);
    const [query, setQuery] = useState("");
    const currentChoice = useMemo(
        () => option.options.find((choice) => choice.value === option.current_value),
        [option.current_value, option.options]
    );
    const currentLabel = currentChoice ? formatAcpConfigChoice(currentChoice) : option.current_value || "选择配置";
    const normalizedQuery = query.trim().toLowerCase();
    const matchingChoices = useMemo(() => {
        if (!normalizedQuery) {
            return option.options;
        }
        return option.options.filter((choice) => {
            const label = formatAcpConfigChoice(choice).toLowerCase();
            return label.includes(normalizedQuery) || choice.value.toLowerCase().includes(normalizedQuery);
        });
    }, [normalizedQuery, option.options]);
    const visibleChoices = matchingChoices.slice(0, ACP_CONFIG_VISIBLE_CHOICE_LIMIT);

    const handleOpenChange = (nextOpen: boolean) => {
        setOpen(nextOpen);
        if (!nextOpen) {
            setQuery("");
        }
    };

    const handleSelect = (value: string) => {
        onChange(option, value);
        setOpen(false);
        setQuery("");
    };

    return (
        <Popover open={open} onOpenChange={handleOpenChange}>
            <PopoverTrigger asChild>
                <button
                    type="button"
                    disabled={disabled}
                    className="border-input focus-visible:border-ring focus-visible:ring-ring/50 flex h-9 w-full items-center justify-between gap-2 rounded-md border bg-transparent px-3 py-2 text-left text-sm shadow-xs outline-none transition-[color,box-shadow] focus-visible:ring-[3px] disabled:cursor-not-allowed disabled:opacity-50"
                >
                    <span className="min-w-0 truncate">{currentLabel}</span>
                    <ChevronDown className="size-4 shrink-0 opacity-50" />
                </button>
            </PopoverTrigger>
            <PopoverContent align="start" className="w-[var(--radix-popover-trigger-width)] p-1">
                <Input
                    value={query}
                    onChange={(event) => setQuery(event.target.value)}
                    placeholder={option.options.length === 0 ? "输入值后按 Enter" : "搜索配置"}
                    className="mb-1 h-8"
                    onKeyDown={(event) => {
                        if (option.options.length === 0 && event.key === "Enter" && query.trim()) {
                            handleSelect(query.trim());
                        }
                    }}
                />
                <div className="max-h-72 overflow-y-auto">
                    {option.options.length === 0 ? (
                        <div className="px-2 py-3 text-xs text-muted-foreground">
                            {option.id === "reasoning_effort" ? "当前模型未返回 supportedReasoningEfforts" : "该配置支持直接输入值"}
                        </div>
                    ) : visibleChoices.length === 0 ? (
                        <div className="px-2 py-6 text-center text-sm text-muted-foreground">无匹配项</div>
                    ) : (
                        visibleChoices.map((choice) => {
                            const selected = choice.value === option.current_value;
                            return (
                                <button
                                    key={`${option.id}:${choice.value}`}
                                    type="button"
                                    className={cn(
                                        "focus:bg-accent focus:text-accent-foreground flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left text-sm outline-none",
                                        selected && "bg-accent text-accent-foreground"
                                    )}
                                    onClick={() => handleSelect(choice.value)}
                                    title={formatAcpConfigChoice(choice)}
                                >
                                    <span className="min-w-0 flex-1 truncate">{formatAcpConfigChoice(choice)}</span>
                                    {selected ? <Check className="size-4 shrink-0" /> : null}
                                </button>
                            );
                        })
                    )}
                </div>
                {matchingChoices.length > visibleChoices.length ? (
                    <div className="border-t px-2 py-1.5 text-xs text-muted-foreground">
                        还有 {matchingChoices.length - visibleChoices.length} 项，输入关键词继续筛选
                    </div>
                ) : null}
            </PopoverContent>
        </Popover>
    );
}

const EMPTY_STREAMS = new Map();
const EMPTY_PLUGINS: LoadedPlugin[] = [];
const EMPTY_ASSISTANTS: AssistantListItem[] = [];

const EMPTY_ASK_ACTIVITIES = new Map<string, AgentActivityEvent>();

export interface ConversationFooterState {
    assistantId: number;
    assistantName?: string;
    messages: Message[];
    turn?: ReturnType<typeof getAskTurn>;
    draftRecovery?: ReactNode;
    calls: Map<number, MCPToolCallUpdateEvent>;
    activities: Map<string, AgentActivityEvent>;
    streams: Map<number, StreamEvent>;
    queue: QueuedConversationMessage[];
    promote: (id: number) => void;
    sendNow: (id: number) => void;
    cancelQueued: (id: number) => Promise<void>;
    outcome?: "complete" | "cancelled" | "error";
    hasDelivery: boolean;
    running: boolean;
    creating: boolean;
    regenerate?: (id: number) => void;
}

interface ConversationUIProps {
    mobileAssistantTarget?: HTMLElement | null;
    renderFooter?: (state: ConversationFooterState) => ReactNode;
    assistantRoster?: AssistantListItem[];
    conversationId: string;
    onChangeConversationId: (conversationId: string) => void;
    pluginList: any[] | null;
    isMobile?: boolean;
    hideHeader?: boolean;
    hideSidebar?: boolean;
    onConversationChange?: (conversation?: Conversation) => void;
    inlineInteractionItems?: InlineInteractionItem[];
    inlineInteractionVisible?: boolean;
    previewFileOpen?: boolean;
    allowRename?: boolean;
    allowDelete?: boolean;
    headerExtraActions?: ReactNode;
    /**
     * 该会话视图贴着窗口右上角（聊天窗口）：Windows 窗口控制按钮排进右上角的头部——
     * 详情栏展开时放在详情栏头部，否则放在会话标题栏末尾。
     */
    showWindowControls?: boolean;
    /**
     * 自定义会话头部（总管家）：渲染在会话列顶部、代替默认标题栏，右侧详情栏因此从顶部占满。
     * `showWindowControls` 为 true 时头部末尾应放 Windows 窗口控制按钮（详情栏展开时为 false）。
     */
    renderHeader?: (state: { showWindowControls: boolean }) => ReactNode;
    allowFeishuDebugResend?: boolean;
    windowLabel?: string;
    showExecutionDetails?: boolean;
    butlerThreadKey?: string;
    busySendBehavior?: "queue" | "interrupt";
    /** 只读查看（如管家搜索打开的归档会话）：隐藏输入框，禁止重新生成/编辑等会改写会话的操作 */
    readOnly?: boolean;
    onPreviewFileContextClick?: (selection: PreviewFileContextSelection) => void;
}

const EMPTY_GENERATION_GROUPS = new Map<string, any>();
const EMPTY_GROUP_ROOT_MESSAGE_IDS = new Map<string, number>();
const showAllMessageVersions = () => ({ shouldShow: true });
const MAX_PLUGIN_MESSAGE_ACTION_CACHE_ENTRIES = 500;

const ConversationUI = forwardRef<ConversationUIRef, ConversationUIProps>(
    (
        {
            conversationId,
            assistantRoster,
            mobileAssistantTarget,
            onChangeConversationId,
            pluginList: loadedPlugins,
            isMobile = false,
            hideHeader = false,
            hideSidebar = false,
            onConversationChange,
            inlineInteractionItems,
            inlineInteractionVisible = false,
            previewFileOpen = false,
            allowRename = true,
            allowDelete = true,
            headerExtraActions,
            showWindowControls = false,
            renderHeader,
            renderFooter,
            allowFeishuDebugResend = false,
            windowLabel = "chat_ui",
            showExecutionDetails = false,
            butlerThreadKey,
            busySendBehavior = "queue",
            readOnly: externalReadOnly = false,
            onPreviewFileContextClick,
        },
        ref
    ) => {
        const pluginList = loadedPlugins ?? EMPTY_PLUGINS;
        const isAsk = windowLabel === "ask";
        const resultOnly = windowLabel === "butler_experiment" && !showExecutionDetails;
        const framelessTitleBar = useFramelessTitleBar();
        const rejectReadOnlyAction = useCallback(() => {
            toast.info("这是只读的历史会话，不能重新生成或编辑消息");
        }, []);
        // ============= 基础状态管理 =============

        const [viewId, setViewId] = useState(conversationId);
        const switching = viewId !== conversationId;
        const initialSnapshotRef = useRef<ConversationWithMessages | undefined | null>(null);
        if (initialSnapshotRef.current === null) {
            initialSnapshotRef.current = conversationId
                ? getCachedConversationSnapshot(Number(conversationId))
                : undefined;
        }
        const cachedSnapshot = switching && conversationId
            ? getCachedConversationSnapshot(Number(conversationId))
            : undefined;
        const [storedConversation, setConversation] = useState<Conversation | undefined>(
            () => initialSnapshotRef.current?.conversation,
        );
        const [storedMessages, setMessages] = useState<Message[]>(
            () => initialSnapshotRef.current?.messages ?? [],
        );
        // 简洁聊天只展示已持久化的快照，常规列表还会合入流式消息。
        const [storedSnapshot, setPersistedSnapshot] = useState<ConversationWithMessages | undefined>(
            () => initialSnapshotRef.current ?? undefined,
        );
        useEffect(() => {
            initialSnapshotRef.current = undefined;
        }, []);

        // 切换时 setState 要到下一次渲染才生效。本次创建的回调可能被复用，
        // 所以从第一遍渲染起就只允许它们引用目标会话，避免逐次保留旧消息。
        const conversation = switching ? cachedSnapshot?.conversation : storedConversation;
        const messages = switching ? cachedSnapshot?.messages ?? [] : storedMessages;
        const persistedSnapshot = switching ? cachedSnapshot : storedSnapshot;
        const typeArchived = conversation?.id === Number(conversationId) && conversation?.conversation_kind === "normal_archive";
        const readOnly = externalReadOnly || typeArchived;
        const newChatAssistant = useRef<number | null>(null);
        // 只有成功读到的空列表才表示需要创建助手。
        const [localAssistants, setAssistants] = useState<AssistantListItem[] | null>(null);
        const loadedAssistants = assistantRoster ?? localAssistants;
        const assistants = loadedAssistants ?? EMPTY_ASSISTANTS;
        const [selectedAssistant, setSelectedAssistant] = useState(isAsk ? 1 : -1);
        const [initialWorkspaces, setInitialWorkspaces] = useState<ConversationWorkspaceInput[]>([]);
        const [normalHasWorkspaces, setNormalHasWorkspaces] = useState(false);
        const [selectedAgentModel, setSelectedAgentModel] = useState("");
        const [selectedAgentEffort, setSelectedAgentEffort] = useState("");
        const handleAgentConfigChange = useCallback((model: string, effort: string) => {
            setSelectedAgentModel(model);
            setSelectedAgentEffort(effort);
        }, []);

        // 对话加载状态
        const [isLoadingShow, setIsLoadingShow] = useState(false);
        const [renderingConversationId, setRenderingConversationId] = useState<string | null>(null);
        // 冷启动时盖住窗口的加载画面等这里读完、排好版再淡出，免得淡出动画和读消息、排版挤在同一段时间里
        useColdStartHold(!!conversationId && (isLoadingShow || renderingConversationId === conversationId || String(conversation?.id) !== conversationId));
        const readingPositions = useRef(new Map<string, number>());
        const restoredReadingConversationRef = useRef<string | null>(null);

        useLayoutEffect(() => {
            if (renderingConversationId !== conversationId || isLoadingShow) return;
            const applyReadingPositionAndClear = () => {
                const saved = readingPositions.current.get(conversationId);
                if (saved !== undefined && scrollContainerRef.current) {
                    handleUserScrollIntent();
                    // Saved relative to the bottom: history above may still be mounting.
                    const container = scrollContainerRef.current;
                    container.scrollTop = container.scrollHeight - saved;
                    syncScrollState();
                }
                restoredReadingConversationRef.current = conversationId;
                setRenderingConversationId(null);
            };
            const isPositioningNow = scrollContainerRef.current?.querySelector(
                "[data-aipp-initial-bottom-positioning='true']",
            );
            if (!isPositioningNow) {
                applyReadingPositionAndClear();
                return;
            }
            const deadline = performance.now() + 2000;
            const finishAfterPositioning = () => {
                const isPositioning = scrollContainerRef.current?.querySelector(
                    "[data-aipp-initial-bottom-positioning='true']",
                );
                if (isPositioning && performance.now() < deadline) {
                    frame = requestAnimationFrame(finishAfterPositioning);
                } else {
                    applyReadingPositionAndClear();
                }
            };
            let frame = requestAnimationFrame(finishAfterPositioning);
            return () => cancelAnimationFrame(frame);
        }, [renderingConversationId, conversationId, isLoadingShow]);

        const persistedSnapshotRevision = useRef(0);
        const [composerRows, setComposerRows] = useState<Message[]>([]);
        // 新会话的首条消息在会话建好之前就已上屏。从这一刻起按「已有会话」布局（标题栏、详情栏、列表），
        // 否则 ID 到达时标题栏与详情栏才出现，把列表压低、挤窄，气泡在发送动画结束后跳一下。
        const viewConversationId = conversationId || (composerRows.some(row => row.conversation_id === 0) ? "0" : "");
        const currentView = useRef(conversationId);
        currentView.current = conversationId;
        // Sends the backend has confirmed. The open conversation drops them when the saved row
        // arrives; one left before that would reopen as a "sending" bubble and replay the send motion.
        const savedComposerKeys = useRef(new Set<string>());
        const removedQueueIds = useRef(new Set<number>());
        const queueLoadUpdates = useRef<Map<number, QueuedConversationMessage> | null>(null);
        const [queuedMessages, setQueuedMessages] = useState<QueuedConversationMessage[]>(() =>
            (conversationId ? getCachedQueuedMessages(Number(conversationId)) : undefined) ?? []
        );
        if (switching) {
            setViewId(conversationId);
            setConversation(conversation);
            setMessages(messages);
            setPersistedSnapshot(persistedSnapshot);
            setComposerRows(rows => dropSavedComposerRows(rows, savedComposerKeys.current, Number(conversationId || 0)));
            const cachedQueue = conversationId ? getCachedQueuedMessages(Number(conversationId)) : undefined;
            setQueuedMessages((cachedQueue ?? []).filter(item => !removedQueueIds.current.has(item.id)));
            setIsLoadingShow(false);
            setRenderingConversationId(null);
        }
        // Only the initiating composer may adopt a newly allocated conversation ID.
        const inputAreaRef = useRef<InputAreaRef>(null);
        const submitting = useRef(new Map<string, { conversationId: number; accepted: boolean; notified: boolean }>());
        // Persistence events and the command reply may arrive in either order.
        // Keep animation delivery separate from the existing row reconciliation flag.
        const notifyInputSent = useCallback((key: string, id: number) => {
            const request = submitting.current.get(key);
            if (!request || request.notified) return;
            request.notified = true;
            const view = Number(currentView.current || 0);
            if (view === id || view === request.conversationId) inputAreaRef.current?.notifyMessageSent();
        }, []);
        useEffect(() => {
            const subscription = listen<{client_request_id: string; conversation_id: number}>("composer_conversation_created", ({payload}) => {
                const request = submitting.current.get(payload.client_request_id);
                if (!request || request.conversationId !== 0) return;
                request.accepted = true;
                notifyInputSent(payload.client_request_id, payload.conversation_id);
                setComposerRows(rows => rows.map(row => row.clientRequestId === payload.client_request_id
                    ? { ...row, conversation_id: payload.conversation_id } : row));
                if (!currentView.current) onChangeConversationId(String(payload.conversation_id));
            });
            return () => { void subscription.then(stop => stop()); };
        }, [onChangeConversationId, notifyInputSent]);
        const beginComposerMessage = useCallback((row: Message) => {
            syncScrollPositionRef.current = null;
            submitting.current.set(row.clientRequestId!, {conversationId: row.conversation_id, accepted: false, notified: false});
            setComposerRows(previous => [...previous.filter(item => item.conversation_id !== row.conversation_id
                || item.sendStatus !== "failed"), row]);
        }, []);
        // Preserve incremental updates that arrive while a full snapshot is in flight.
        const snapshotInFlight = useRef(false);
        const snapshotDeltas = useRef(new Map<number, Message>());
        const rowReads = useRef(new Map<number, symbol>());
        const startSnapshot = useCallback(() => {
            snapshotInFlight.current = true;
            snapshotDeltas.current.clear();
            rowReads.current.clear();
            return ++persistedSnapshotRevision.current;
        }, []);
        // ACP assistant working directory (resolved by backend)
        const [acpWorkingDirectory, setAcpWorkingDirectory] = useState<string | null>(null);
        // 运行时信息按助手记录，换助手后旧助手迟到的结果不会被当成当前助手的 Agent 类型
        const [configuredAgent, setConfiguredAgent] = useState<{ assistantId: number; kind: string | null; permissionMode?: string | null } | null>(null);
        const [acpMutation, setAcpMutation] = useState<{ conversationId: string; key: string } | null>(null);
        const acpMutationKey = acpMutation?.conversationId === conversationId ? acpMutation.key : null;

        const acceptPersistedSnapshot = useCallback((snapshot: ConversationWithMessages, revision: number) => {
            if (revision !== persistedSnapshotRevision.current) return;
            snapshotInFlight.current = false;
            for (const row of snapshotDeltas.current.values()) {
                if (row.conversation_id === snapshot.conversation.id) {
                    snapshot = { ...snapshot, messages: upsertPersistedRow(snapshot.messages, row) };
                }
            }
            snapshotDeltas.current.clear();
            setCachedConversationSnapshot(snapshot.conversation.id, snapshot);
            setPersistedSnapshot((previous) => previous?.conversation.id === snapshot.conversation.id
                ? { ...snapshot, messages: reuseEquivalentMessages(previous.messages, snapshot.messages) }
                : snapshot);
            return snapshot;
        }, []);
        const syncScrollPositionRef = useRef<{ conversationId: string; top: number; messages: Message[] } | null>(null);
        const streamingMessagesRef = useRef<Map<number, StreamEvent>>(new Map());
        const smartScrollRef = useRef<
            ((forceScroll?: boolean, behaviorOverride?: ScrollBehavior) => void) | null
        >(null);

        // 后端运行状态返回前，只沿用本次打开会话期间的发送和流式事件。
        const [localReply, setLocalReply] = useState({ conversationId, running: false });
        if (localReply.conversationId !== conversationId) {
            setLocalReply({ conversationId, running: false });
        }
        const setAiIsResponsing = useCallback((running: boolean) => {
            setLocalReply(previous => previous.conversationId === conversationId && previous.running !== running
                ? { conversationId, running } : previous);
        }, [conversationId]);

        const [showBackToBottom, setShowBackToBottom] = useState(false);
        const [turnJumpReturnOrigin, setTurnJumpReturnOrigin] = useState<{
            conversationId: string;
            scrollTop: number;
        } | null>(null);
        // 管家会话的引用回复状态（普通聊天没有 Provider，为 null）
        const butlerQuote = useButlerQuote();
        const butlerQuoteAvailable = !!butlerQuote;
        const setButlerQuote = butlerQuote?.setQuote;
        const clearButlerQuote = useCallback(() => setButlerQuote?.(null), [setButlerQuote]);
        // 加载请求标识，避免旧请求覆盖最新状态（StrictMode 双调用等场景）
        const loadRequestIdRef = useRef<number>(0);

        // ============= 使用新创建的 hooks =============

        // 插件管理
        const { assistantTypePluginMap, functionMap, setFunctionMapForMessage } = usePluginManagement(pluginList);

        // 桌面附件与文字使用同一个会话键。Android 继续从本机草稿恢复。
        const isMobilePlatform = useIsMobilePlatform();
        const windowDrafts = useContext(ConversationDraftContext);
        const draftStore = useConversationDraftStore();
        const recovery = useDraftRecovery(draftStore, conversationId, butlerQuote?.draft);
        const draftFiles = butlerQuote?.draft?.files ?? (isMobilePlatform ? undefined : windowDrafts?.files(conversationId));
        const {
            fileInfoList,
            composerAttachments,
            clearFileInfoList,
            restoreFiles,
            returnFiles,
            restoreDraftFiles,
            beginMobilePendingBatch,
            handleChooseFile,
            handleCapturePhoto,
            registerImportedMobileFiles,
            handleDeleteFile,
            handlePaste,
            handleDropFiles, addLocalPaths,
        } = useFileManagement(undefined, draftFiles);

        // Readiness belongs to a conversation, not the previous render. On a key
        // change, effects must not save the old attachment list into the new draft.
        const [draftReadyKey, setDraftReadyKey] = useState<string | null>(null);
        const draftReady = draftReadyKey === conversationId;
        useEffect(() => {
            setDraftReadyKey(null);
            if (!draftFiles) restoreFiles([]);
        }, [conversationId, restoreFiles, draftFiles]);

        // 输入相关状态（移动端会把附件 ID 一并写入本机草稿）
        // 草稿里有附件无法恢复时逐项告知，并给出重新选择入口（走系统选择器，不扩大文件权限）
        const notifyMissingDraftAttachments = useCallback(
            (missing: { id: number; name: string }[]) => {
                toast.warning(`${missing.length} 个草稿附件无法恢复，请重新选择`, {
                    id: `draft-missing-attachments-${conversationId}`,
                    description: missing.map((item) => `· ${item.name}`).join("\n"),
                    duration: 15000,
                    closeButton: true,
                    action: { label: "重新选择", onClick: () => void handleChooseFile() },
                });
            },
            [conversationId, handleChooseFile],
        );

        const [inputText, setInputText, saveDraftAttachmentIds] = useConversationDraft(
            conversationId,
            restoreDraftFiles,
            () => setDraftReadyKey(conversationId),
            notifyMissingDraftAttachments,
        );

        // 预览窗口「让 AI 修复」：报错填进本会话输入框（接在已有草稿后），由用户补充后发送
        useArtifactFixRequests(conversationId ? Number(conversationId) : null, (text, attachments) => {
            setInputText((prev) => (prev.trim() ? `${prev}\n\n${text}` : text));
            if (attachments.length > 0) void addLocalPaths(attachments);
            const currentWindow = getCurrentWebviewWindow();
            void currentWindow.unminimize().catch(() => {});
            void currentWindow.show().catch(() => {});
            void currentWindow.setFocus().catch(() => {});
        });

        // 移动端系统分享接入草稿（#253）：
        // share_start 瞬间先把文本填进草稿并把附件作为 loading 占位放进输入框；
        // share_ready 完成后原地替换为带缩略图的正式附件，loading 完成前禁止发送。
        const mobileSharePlatform = useIsMobilePlatform();
        useEffect(() => {
            if (!mobileSharePlatform || readOnly) return;
            const applyPendingShares = async () => {
                const shares = drainMobileShares();
                if (!shares.length) return;
                for (const share of shares) {
                    if (share.phase === "start") {
                        const hasText = Boolean(share.text.trim() || share.subject.trim());
                        if (hasText) {
                            setInputText((prev) => mergeSharedTextIntoDraft(prev, share));
                        }
                        if (share.batchId && share.pendingItems.length > 0) {
                            beginMobilePendingBatch(share.batchId, share.pendingItems);
                        }
                        continue;
                    }

                    if (share.unsupportedMimeTypes.length > 0) {
                        toast.error(`以下分享类型暂不支持：${share.unsupportedMimeTypes.join("、")}`);
                    }
                    for (const err of share.errors) {
                        toast.error(err);
                    }
                    const hasText = Boolean(share.text.trim() || share.subject.trim());
                    if (hasText) {
                        setInputText((prev) => mergeSharedTextIntoDraft(prev, share));
                    }
                    let addedFiles = 0;
                    if (share.files.length > 0 || share.batchId) {
                        const registered = await registerImportedMobileFiles(
                            share.files,
                            undefined,
                            share.batchId,
                        );
                        addedFiles = registered.length;
                    }
                    if (hasText || addedFiles > 0) {
                        toast.success("已添加到草稿，确认后点击发送");
                    }
                }
            };
            void applyPendingShares();
            const onShare = () => {
                void applyPendingShares();
            };
            window.addEventListener(MOBILE_INCOMING_SHARE_EVENT, onShare);
            return () => {
                window.removeEventListener(MOBILE_INCOMING_SHARE_EVENT, onShare);
            };
        }, [mobileSharePlatform, readOnly, beginMobilePendingBatch, registerImportedMobileFiles, setInputText]);

        // 移动端切换会话时清除旧的轮次返回点（#256）
        useEffect(() => {
            setTurnJumpReturnOrigin(null);
        }, [conversationId]);

        // 文件拖拽
        const { isDragging, setIsDragging, dropRef } = useFileDropHandler(handleDropFiles, addLocalPaths);

        useEffect(() => {
            if (!draftReady) return;
            saveDraftAttachmentIds((fileInfoList ?? []).map((file) => file.id).filter((id) => id > 0));
        }, [fileInfoList, draftReady, saveDraftAttachmentIds]);

        // Reasoning 展开状态
        const { reasoningExpandStates, toggleReasoningExpand } = useReasoningExpand();

        // 防泄露模式：获取重置函数
        const { resetReveal } = useAntiLeakage();
        const {
            getConfigValue,
            loading: featureConfigLoading,
        } = useFeatureConfig();
        const continueOnToolErrorEnabled = featureConfigLoading
            ? true
            : !["false", "0"].includes(
                getConfigValue("tool_error_continue", "enabled", "true").trim().toLowerCase(),
            );
        const notificationPermissionNeeded =
            !featureConfigLoading &&
            (["true", "1"].includes(getConfigValue("display", "notification_on_completion", "false")) ||
                !["false", "0"].includes(getConfigValue("display", "notification_on_permission", "true")) ||
                !["false", "0"].includes(getConfigValue("display", "notification_on_butler_reply", "true")));

        // Android 13+ 首次进入通知相关场景时请求通知权限，拒绝不阻塞聊天（#251）
        useEffect(() => {
            if (!mobileSharePlatform || !notificationPermissionNeeded) return;
            const promptedKey = "aipp:mobile-notif-permission-prompted";
            try {
                if (window.localStorage.getItem(promptedKey) === "1") return;
            } catch {
                return;
            }
            let cancelled = false;
            void getMobileNotificationPermissionStatus()
                .then(async (status) => {
                    if (cancelled || status.status !== "prompt") return;
                    try {
                        window.localStorage.setItem(promptedKey, "1");
                    } catch {
                        // Ignore storage errors.
                    }
                    await requestMobileNotificationPermission();
                })
                .catch(() => {
                    // Never block chat on permission check failure.
                });
            return () => {
                cancelled = true;
            };
        }, [mobileSharePlatform, notificationPermissionNeeded]);

        // ============= Chat Sidebar Hooks =============

        // Todo list from built-in agent tool
        const { todos } = useTodoList({
            conversationId: conversationId ? parseInt(conversationId) : null,
        });

        // Sidebar expansion state
        const [sidebarExpanded, setSidebarExpanded] = useState(false);
        const [sidebarToggleRequestVersion, setSidebarToggleRequestVersion] = useState(0);

        // Sidebar window state - when true, hide the inline sidebar
        const [sidebarWindowOpen, setSidebarWindowOpen] = useState(false);

        // Dialog states for shortcut triggering
        const [statsDialogOpen, setStatsDialogOpen] = useState(false);
        const [exportDialogOpen, setExportDialogOpen] = useState(false);

        // 详情栏展开时窗口控制按钮在详情栏头部，否则在会话头部末尾
        const headerShowsWindowControls = showWindowControls && !(sidebarExpanded && !isMobile && !hideSidebar && !sidebarWindowOpen && !!viewConversationId);

        const handleSidebarExpandChange = useCallback((isExpanded: boolean) => {
            setSidebarExpanded(isExpanded);
        }, []);

        // ============= 事件处理逻辑 =============

        const refreshPersistedMessage = useCallback((id: number, persistedRow?: Message) => {
            if (currentView.current !== conversationId) return;
            const token = Symbol();
            rowReads.current.set(id, token);
            const apply = (row: Message | null) => {
                if (currentView.current !== conversationId || rowReads.current.get(id) !== token) return;
                rowReads.current.delete(id);
                if (!row || row.id !== id || row.conversation_id !== Number(conversationId)) return;
                const key = composerKey(row);
                const request = key ? submitting.current.get(key) : undefined;
                if (request) request.accepted = true;
                if (key) notifyInputSent(key, row.conversation_id);
                if (snapshotInFlight.current) snapshotDeltas.current.set(id, row);
                syncScrollPositionRef.current = null;
                setPersistedSnapshot(previous => {
                    if (previous?.conversation.id !== row.conversation_id) return previous;
                    const updated = { ...previous, messages: upsertPersistedRow(previous.messages, row) };
                    setCachedConversationSnapshot(row.conversation_id, updated);
                    return updated;
                });
                setMessages(previous => upsertPersistedRow(previous, row));
            };
            if (persistedRow) apply(persistedRow);
            else void invoke<Message | null>("get_conversation_message", { conversationId: Number(conversationId), messageId: id })
                .then(apply).catch(error => {
                    if (rowReads.current.get(id) !== token) return;
                    rowReads.current.delete(id);
                    toast.error(`读取会话 ${conversationId} 的消息 #${id} 失败：${error}`);
                });
        }, [conversationId, notifyInputSent]);

        const handleMessageAdd = useCallback(
            (messageAddData: Partial<MessageAddEvent>, confirmedByCommand = false) => {
                // 设置函数映射
                if (messageAddData.message_id != null) setFunctionMapForMessage(messageAddData.message_id);

                // 发送新消息时，重置防泄露模式的临时显示状态
                resetReveal();

                const id = messageAddData.message_id;
                if (id != null && (resultOnly || confirmedByCommand || (messageAddData.message && composerKey(messageAddData.message)))) {
                    refreshPersistedMessage(id, messageAddData.message);
                    return;
                }
                const snapshotRevision = startSnapshot();
                // 重新获取对话消息，以确保获得完整的消息数据（包括generation_group_id等）
                fetchConversationWithMessages(+conversationId, { force: true })
                    .then((updatedConversation) => {
                        const accepted = acceptPersistedSnapshot(updatedConversation, snapshotRevision);
                        if (!accepted || currentView.current !== conversationId) return;
                        setMessages((prevMessages) =>
                            mergeMessagesWithStreamingState(accepted.messages, {
                                conversationId: updatedConversation.conversation.id,
                                currentMessages: prevMessages,
                                streamingSnapshot: streamingMessagesRef.current,
                            })
                        );
                    })
                    .catch((error) => {
                        console.error("Failed to reload conversation after message_add:", error);
                        if (currentView.current !== conversationId || windowLabel === "butler_experiment" || messageAddData.message_id == null || !messageAddData.message_type) return;

                        // 降级处理：仍然添加基本的消息信息
                        const newMessage: Message = {
                            id: messageAddData.message_id,
                            conversation_id: +conversationId,
                            message_type: messageAddData.message_type,
                            content: "", // 初始内容为空，会通过后续的message_update事件更新
                            llm_model_id: null,
                            created_time: new Date(),
                            start_time: new Date(),
                            finish_time: null,
                            token_count: 0,
                            input_token_count: 0,
                            output_token_count: 0,
                            generation_group_id: null, // 这些字段会在数据库查询时填充
                            parent_group_id: null,
                            regenerate: null,
                        };

                        setMessages((prevMessages) => [...prevMessages, newMessage]);
                    });
            },
            [conversationId, resetReveal, setFunctionMapForMessage, refreshPersistedMessage, acceptPersistedSnapshot, windowLabel, resultOnly, startSnapshot]
        );

        const finishComposerMessage = useCallback((key: string, { conversationId: id, messageId, error }: ComposerReceipt) => {
            const request = submitting.current.get(key);
            const wasAccepted = request?.accepted ?? false;
            if (error && wasAccepted) {
                submitting.current.delete(key);
                return true;
            }
            if (!error) {
                notifyInputSent(key, id);
                savedComposerKeys.current.add(key);
                const view = Number(currentView.current || 0);
                // Confirmed after the user left: nothing on screen changes, but a motion may run elsewhere.
                if (view !== id && view !== (request?.conversationId ?? id)) {
                    afterSendMotion(() => setComposerRows(rows =>
                        dropSavedComposerRows(rows, savedComposerKeys.current, Number(currentView.current || 0))));
                }
            }
            // Touch the row only when the receipt changes it: a no-op copy re-renders the
            // whole conversation while the send motion is still playing.
            setComposerRows(previous => previous.some(row => row.clientRequestId === key && (error || row.conversation_id !== id))
                ? previous.map(row => row.clientRequestId === key
                    ? { ...row, conversation_id: id, sendStatus: error ? "failed" : row.sendStatus, sendError: error } : row)
                : previous);
            if (wasAccepted || error || !messageId) {
                submitting.current.delete(key);
                return wasAccepted;
            }
            // message_add precedes this receipt but can still be waiting for the send motion to end.
            afterSendMotion(() => {
                submitting.current.delete(key);
                if (request?.accepted || currentView.current !== String(id) || rowReads.current.has(messageId)) return;
                handleMessageAdd({ message_id: messageId, message_type: "user" }, true);
            });
            return false;
        }, [handleMessageAdd, notifyInputSent]);

        const handleGroupMerge = useCallback((groupMergeData: GroupMergeEvent) => {
            // 设置组合并关系
            setGroupMergeMap((prev) => {
                const newMap = new Map(prev);
                newMap.set(groupMergeData.new_group_id, groupMergeData.original_group_id);
                return newMap;
            });
        }, []);

        const [askOutcome, setAskOutcome] = useState<ConversationFooterState["outcome"]>();
        const handleAiResponseStart = useCallback(() => {
            if (isAsk) setAskOutcome(undefined);
            setAiIsResponsing(true);
        }, [isAsk, setAiIsResponsing]);

        const handleAiResponseComplete = useCallback(() => {
            setAiIsResponsing(false);
        }, [setAiIsResponsing]);

        const handleError = useCallback((errorMessage: string) => {
            console.error("Stream error from conversation events:", errorMessage);
            // 确保AI响应状态被重置
            setAiIsResponsing(false);
            // 不再显示toast，错误信息将在对话框中显示
        }, [setAiIsResponsing]);

        const handleMCPToolCallUpdate = useCallback((mcpUpdateData: MCPToolCallUpdateEvent) => {
            console.log("ConversationUI received MCP update:", mcpUpdateData);
            // MCP状态更新已经在useConversationEvents中处理，这里可以添加额外的逻辑
        }, []);

        const upsertQueuedMessage = useCallback((queued: QueuedConversationMessage) => {
            let key: string | undefined;
            try { key = JSON.parse(queued.request_json).client_request_id; } catch { /* Legacy queue record. */ }
            if (key) {
                const request = submitting.current.get(key);
                if (request) request.accepted = true;
                notifyInputSent(key, queued.conversation_id);
                setComposerRows(rows => rows.filter(row => row.clientRequestId !== key));
            }
            if (String(queued.conversation_id) !== currentView.current || removedQueueIds.current.has(queued.id)) return;
            queueLoadUpdates.current?.set(queued.id, queued);
            setQueuedMessages((current) => {
                const withoutCurrent = current.filter((item) => item.id !== queued.id);
                const next = [...withoutCurrent, queued].sort((left, right) => left.id - right.id);
                setCachedQueuedMessages(queued.conversation_id, next);
                return next;
            });
        }, [notifyInputSent]);
        // The enqueue receipt swaps the sending row for its queued row; keep that out of the send motion.
        const acceptQueuedReceipt = useCallback((queued: QueuedConversationMessage) => {
            afterSendMotion(() => upsertQueuedMessage(queued));
        }, [upsertQueuedMessage]);

        const handleQueuedMessageRemove = useCallback(
            (payload: { id: number; conversation_id: number }) => {
                removedQueueIds.current.add(payload.id);
                if (String(payload.conversation_id) !== currentView.current) {
                    const cached = getCachedQueuedMessages(payload.conversation_id);
                    if (cached) setCachedQueuedMessages(payload.conversation_id, cached.filter(item => item.id !== payload.id));
                    return;
                }
                setQueuedMessages(current => {
                    const next = current.filter(item => item.id !== payload.id);
                    setCachedQueuedMessages(payload.conversation_id, next);
                    return next;
                });
            },
            []
        );

        // ============= 消息处理逻辑 =============

        // 处理消息完成时的状态更新，确保消息在streamingMessages清理后仍能显示
        const handleMessageCompletion = useCallback(
            (streamEvent: StreamEvent) => {
                if (windowLabel === "butler_experiment") handleMessageAdd(streamEvent);
                const effectiveConversationId = conversation?.id ?? Number(conversationId || 0);
                setMessages((prevMessages) =>
                    mergeMessagesWithStreamingState(prevMessages, {
                        conversationId: effectiveConversationId,
                        currentMessages: prevMessages,
                        streamingSnapshot: new Map([[streamEvent.message_id, streamEvent]]),
                        finalizeStreaming: true,
                    })
                );
            },
            [conversation?.id, conversationId, windowLabel, handleMessageAdd]
        );

        // 使用 useMemo 稳定 options 对象，避免频繁触发 useConversationEvents 内部的 useEffect
        const conversationEventsOptions = useMemo(() => {
            const handleMessageUpdate = (streamEvent: StreamEvent) => {
                // 处理插件兼容性 - 现在从 ref 中获取最新的 functionMap
                // 这里需要从 useConversationEvents 内部处理，所以暂时移除
                // const streamMessageListener = functionMap.get(
                //     streamEvent.message_id,
                // )?.onStreamMessageListener;
                // if (streamMessageListener) {
                //     streamMessageListener(
                //         streamEvent.content,
                //         { conversation_id: +conversationId, request_prompt_result_with_context: "" },
                //         setAiIsResponsing,
                //     );
                // }

                if (streamEvent.is_done) {
                    // 在清理streamingMessages之前，先将消息添加到messages状态
                    handleMessageCompletion(streamEvent);
                }

                // 每次消息更新时手动触发滚动；流式用 auto，避免 smooth 锁期内假阳性上滑后停在半截
                setTimeout(() => smartScrollRef.current?.(false, "auto"), 0);
            };

            return {
                conversationId: conversationId,
                onMessageAdd: handleMessageAdd,
                onMessageUpdate: handleMessageUpdate,
                onConversationCancel: (
                    cancelData: ConversationCancelEvent,
                    streamingSnapshot: ReadonlyMap<number, StreamEvent>
                ) => {
                    if (isAsk) setAskOutcome("cancelled");
                    if (windowLabel === "butler_experiment") handleMessageAdd({});
                    if (streamingSnapshot.size === 0) {
                        return;
                    }

                    const effectiveConversationId =
                        conversation?.id ?? Number(conversationId || 0);
                    setMessages((prevMessages) =>
                        mergeMessagesWithStreamingState(prevMessages, {
                            conversationId: effectiveConversationId,
                            currentMessages: prevMessages,
                            streamingSnapshot,
                            finalizeStreaming: true,
                            finalizedAt: new Date(cancelData.cancelled_at),
                        })
                    );
                },
                onGroupMerge: handleGroupMerge,
                onMCPToolCallUpdate: handleMCPToolCallUpdate,
                onAiResponseStart: handleAiResponseStart,
                onAiResponseComplete: handleAiResponseComplete,
                onStreamEnd: isAsk ? () => setAskOutcome("complete") : undefined,
                onEmptyResponse: windowLabel !== "chat_ui" ? undefined : () => {
                    toast.info("模型未返回内容，可重新发送这条消息");
                },
                onError: (error: string) => {
                    if (isAsk) setAskOutcome("error");
                    handleError(error);
                },
                onQueuedMessageAdd: upsertQueuedMessage,
                onQueuedMessageUpdate: upsertQueuedMessage,
                onQueuedMessageRemove: handleQueuedMessageRemove,
            };
        }, [
            conversationId,
            handleMessageAdd,
            handleGroupMerge,
            handleMCPToolCallUpdate,
            handleAiResponseStart,
            handleAiResponseComplete,
            handleError,
            handleMessageCompletion,
            upsertQueuedMessage,
            handleQueuedMessageRemove,
            conversation?.id,
            windowLabel,
            // 移除 functionMap 依赖，改为在回调内部访问
        ]);

        // 使用共享的消息事件处理 hook
        const {
            streamingMessages,
            shiningMessageIds,
            setShiningMessageIds,
            setManualShineMessage,
            mcpToolCallStates,
            agentActivities,
            shiningMcpCallId,
            runtimeState,
            updateShiningMessages,
            updateFunctionMap,
            clearStreamingMessages,
            clearShiningMessages,
            setPendingUserMessage,
            acpSessionState: nativeSessionState,
            applyAcpSessionState,
            acpSessionRevision,
        } = useConversationEvents(conversationEventsOptions);
        const acpSessionState = useNextAgentPermissions(
            nativeSessionState?.conversation_id === Number(conversationId) ? nativeSessionState : null
        );

        const acpLoadUnsupportedNoticeRef = useRef<string | null>(null);
        const acpRestoreNoticeRef = useRef<string | null>(null);
        const acpConnectionErrorNoticeRef = useRef<string | null>(null);

        useEffect(() => {
            const conversationIdNum = Number(conversationId);
            if (!conversationIdNum || Number.isNaN(conversationIdNum)) {
                setQueuedMessages([]);
                return;
            }

            let cancelled = false;
            const updates = new Map<number, QueuedConversationMessage>();
            queueLoadUpdates.current = updates;
            invoke<QueuedConversationMessage[]>("list_queued_conversation_messages", {
                conversationId: conversationIdNum,
            })
                .then((items) => {
                    if (cancelled) {
                        return;
                    }
                    const snapshot = new Map(items.map(item => [item.id, item]));
                    updates.forEach((item, id) => snapshot.set(id, item));
                    const sorted = [...snapshot.values()].filter(item => !removedQueueIds.current.has(item.id)).sort((a, b) => a.id - b.id);
                    queueLoadUpdates.current = null;
                    setCachedQueuedMessages(conversationIdNum, sorted);
                    setQueuedMessages(sorted);
                })
                .catch((error) => {
                    if (cancelled) {
                        return;
                    }
                    console.warn("Failed to load queued conversation messages:", error);
                    queueLoadUpdates.current = null;
                });

            return () => {
                cancelled = true;
                queueLoadUpdates.current = null;
            };
        }, [conversationId]);

        const showAcpConnectionError = useCallback(
            (assistantId: number, error: unknown, agentKind?: string | null) => {
                const errorMessage =
                    error instanceof Error
                        ? error.message
                        : typeof error === "string"
                            ? error
                            : JSON.stringify(error) || "未知错误";
                const noticeKey = `${conversationId}:${assistantId}:${errorMessage}`;
                if (acpConnectionErrorNoticeRef.current === noticeKey) {
                    return;
                }

                acpConnectionErrorNoticeRef.current = noticeKey;
                if (resultOnly) {
                    console.error("[Butler] agent connection", {conversationId, assistantId, errorMessage});
                    return;
                }
                const agentLabel = agentKind === "codex_app_server"
                    ? "Codex"
                    : agentKind === "claude_sdk"
                        ? "Claude Code"
                        : "Agent";
                toast.error(`${agentLabel} 会话启动失败`, {
                    description: errorMessage,
                    position: "bottom-right",
                });
            },
            [conversationId, resultOnly]
        );

        useEffect(() => {
            streamingMessagesRef.current = streamingMessages;
        }, [streamingMessages]);

        const unsupportedRestoreSession = acpSessionState?.conversation_id === Number(conversationId)
            && agentSessionRestoreUnsupported(acpSessionState) ? acpSessionState.session_id : null;
        useEffect(() => {
            if (!unsupportedRestoreSession) return;
            const noticeKey = `${conversationId}:${unsupportedRestoreSession}`;
            if (acpLoadUnsupportedNoticeRef.current === noticeKey) {
                return;
            }

            acpLoadUnsupportedNoticeRef.current = noticeKey;
            toast.info("该 Agent 不支持恢复原会话");
        }, [conversationId, unsupportedRestoreSession]);

        useEffect(() => {
            const method = acpSessionState?.restored_session_method;
            if (!acpSessionState?.session_id || !method) {
                return;
            }

            const noticeKey = `${conversationId}:${acpSessionState.session_id}:${method}`;
            const connectionEventId = acpSessionState.connection_event_id;
            if (connectionEventId) {
                if (!claimAgentConnectionEvent(connectionEventId)) {
                    return;
                }
            } else {
                if (acpRestoreNoticeRef.current === noticeKey) {
                    return;
                }
                acpRestoreNoticeRef.current = noticeKey;
            }

            const isCodexSession = acpSessionState.agent_kind === "codex_app_server";
            const isClaudeSession = acpSessionState.agent_kind === "claude_sdk";
            const sessionLabel = isCodexSession ? "Codex" : isClaudeSession ? "Claude Code" : "ACP";
            const methodLabel = method === "resume"
                ? isCodexSession
                    ? "thread/resume"
                    : isClaudeSession
                        ? "--resume"
                        : "session/resume"
                : "session/load";
            const description =
                method === "resume"
                    ? isCodexSession
                        ? "Codex 已恢复线程内部上下文，AIPP 保留本地对话展示。"
                        : isClaudeSession
                            ? "Claude Code 已确认恢复原 session，AIPP 保留本地对话展示。"
                            : "AIPP 保留本地对话展示，Agent 仅恢复内部上下文。"
                    : isCodexSession
                        ? "Codex 已恢复线程，AIPP 已抑制历史回放，避免重复写入当前对话。"
                        : "AIPP 已抑制历史回放，避免重复写入当前对话。";
            toast.success(`已通过 ${methodLabel} 恢复 ${sessionLabel} 会话`, {
                description,
            });
        }, [
            acpSessionState?.agent_kind,
            acpSessionState?.connection_event_id,
            acpSessionState?.restored_session_method,
            acpSessionState?.session_id,
            conversationId,
        ]);

        const effectiveAiIsResponsing = runtimeState?.conversation_id === Number(conversationId || 0)
            ? runtimeState.is_running
            : localReply.conversationId === conversationId && localReply.running;

        const queuedDisplayMessages = useMemo<Message[]>(() => {
            return queuedMessages.map((queued) => {
                const queueKind = queued.queue_kind === "interrupt" ? "interrupt" : "normal";
                const createdTime = queued.created_time ? new Date(queued.created_time) : new Date();
                let payload: { attachment_list?: number[]; recovered_question_id?: string; client_request_id?: string; quote?: { kind: string; id: number } } = {};
                try { payload = JSON.parse(queued.request_json); } catch { /* Legacy queue record. */ }
                const recoveryId = queueKind === "interrupt" ? payload.recovered_question_id : undefined;
                const localRow = payload.quote && payload.client_request_id
                    ? composerRows.find(row => row.clientRequestId === payload.client_request_id) : undefined;
                return {
                    clientRequestId: payload.client_request_id,
                    id: -queued.id,
                    conversation_id: queued.conversation_id,
                    message_type: "user",
                    content: queued.prompt || (payload.attachment_list?.length ? `已添加 ${payload.attachment_list.length} 个附件` : ""),
                    llm_model_id: null,
                    created_time: createdTime,
                    start_time: null,
                    finish_time: null,
                    token_count: 0,
                    input_token_count: 0,
                    output_token_count: 0,
                    generation_group_id: null,
                    parent_group_id: null,
                    parent_id: null,
                    regenerate: null,
                    attachment_list: [],
                    metadata_json: JSON.stringify({
                        quote: payload.quote ? { ...payload.quote, label: (localRow && readMessageQuote(localRow)?.label) || "引用回复" } : undefined,
                        ...(recoveryId ? { origin: "internal", recovered_question_id: recoveryId } : {}),
                        queue_status: queued.status,
                        queue_kind: queueKind,
                        queue_id: queued.id,
                    }),
                };
            });
        }, [queuedMessages, composerRows]);

        const persistedMessages = persistedSnapshot?.conversation.id === Number(conversationId)
            ? persistedSnapshot.messages
            : undefined;
        const savedRows = resultOnly ? persistedMessages : messages;
        const acceptedComposerKeys = useMemo(() => new Set((savedRows ?? []).map(composerKey).filter(Boolean)), [savedRows]);
        const messagesWithQueued = useMemo(() => {
            const pendingInterrupts = new Map<string, Message>();
            queuedDisplayMessages.forEach((row, index) => {
                if (row.clientRequestId && queuedMessages[index].queue_kind === "interrupt") {
                    pendingInterrupts.set(row.clientRequestId, row);
                }
            });
            const rows = [...(savedRows ?? [])];
            if (pendingInterrupts.size) {
                rows.forEach((row, index) => {
                    const key = composerKey(row);
                    const pending = key && pendingInterrupts.get(key);
                    if (pending) rows[index] = { ...row, clientRequestId: key, metadata_json: pending.metadata_json };
                });
            }
            const keys = new Set(acceptedComposerKeys);
            for (const queued of queuedDisplayMessages) {
                if (queued.conversation_id !== Number(conversationId)) continue;
                const key = composerKey(queued);
                if (key && keys.has(key)) continue;
                if (key) keys.add(key);
                rows.push(queued);
            }
            for (const row of composerRows) {
                if (row.conversation_id === Number(conversationId) && !keys.has(row.clientRequestId!)) rows.push(row);
            }
            return rows;
        }, [savedRows, acceptedComposerKeys, queuedDisplayMessages, queuedMessages, composerRows, conversationId]);
        useEffect(() => {
            if (composerRows.some(row => acceptedComposerKeys.has(row.clientRequestId))) {
                setComposerRows(rows => rows.filter(row => !acceptedComposerKeys.has(row.clientRequestId)));
            }
        }, [acceptedComposerKeys, composerRows]);

        // 当 functionMap 变化时更新事件处理器
        useEffect(() => {
            updateFunctionMap(functionMap);
        }, [functionMap, updateFunctionMap]);

        // 消息处理 - 首先需要获取 groupMergeMap
        const [groupMergeMap, setGroupMergeMap] = useState<Map<string, string>>(new Map());

        // 第一步：消息处理 - 获取合并的消息用于分组（跳过冗余的展示列表计算）
        const { combinedMessagesForGrouping } = useMessageProcessing({
            messages: messagesWithQueued,
            // Stream-only messages have no persisted origin yet; never publish them in compact mode.
            streamingMessages: resultOnly ? EMPTY_STREAMS : streamingMessages,
            conversation,
            generationGroups: EMPTY_GENERATION_GROUPS,
            groupRootMessageIds: EMPTY_GROUP_ROOT_MESSAGE_IDS,
            getMessageVersionInfo: showAllMessageVersions,
            skipDisplayMessages: true,
        });

        // 第二步：使用合并后的消息进行分组计算
        const messageGroupsData = useMessageGroups({
            allDisplayMessages: combinedMessagesForGrouping,
            groupMergeMap,
        });

        // 第三步：基于分组信息与选择的版本，计算最终需要展示的消息列表（复用第一步合并结果）
        const { allDisplayMessages } = useMessageProcessing({
            messages: messagesWithQueued,
            // Stream-only messages have no persisted origin yet; never publish them in compact mode.
            streamingMessages: resultOnly ? EMPTY_STREAMS : streamingMessages,
            conversation,
            generationGroups: messageGroupsData.generationGroups,
            groupRootMessageIds: messageGroupsData.groupRootMessageIds,
            getMessageVersionInfo: messageGroupsData.getMessageVersionInfo,
            precombinedMessages: combinedMessagesForGrouping,
        });
        const displayAgentActivities = useMemo(() => {
            const combined = new Map<string, AgentActivityEvent>();
            const includeDetails = isAsk || showExecutionDetails;
            for (const message of allDisplayMessages) {
                for (const activity of readPersistedAgentActivities(message)) {
                    if (!includeDetails && isExecutionDetailOnly(activity)) continue;
                    const key = `${activity.agent_kind}:${activity.session_id ?? ""}:${activity.item_id}`;
                    const existing = combined.get(key);
                    if (!existing || existing.sequence < activity.sequence) {
                        combined.set(key, activity);
                    }
                }
            }
            for (const [key, activity] of agentActivities) {
                if (!includeDetails && isExecutionDetailOnly(activity)) continue;
                const existing = combined.get(key);
                if (!existing || existing.sequence < activity.sequence) {
                    combined.set(key, activity);
                }
            }
            return combined;
        }, [agentActivities, allDisplayMessages, isAsk, showExecutionDetails]);
        const transcriptActivities = useMemo(() => resultOnly
            ? new Map<string, AgentActivityEvent>()
            : displayAgentActivities, [resultOnly, displayAgentActivities]);
        // 交互记录和协作消息可能比正文先到。等当前会话的快照就绪再一起排版，
        // 避免先展示一屏历史进度，并把它当成已定位的聊天记录。实时卡片仍单独接入。
        const interactionHistory = useButlerInteractions(Number(conversationId), resultOnly);
        const savedInteractions = persistedMessages ? interactionHistory : undefined;
        const interactions = useMemo(() => {
            if (!resultOnly) return undefined;
            const rows: InteractionRow[] = [...(savedInteractions ?? [])];
            for (const item of inlineInteractionItems ?? []) {
                if (!item.requestId || !item.taskQuestionPosition) continue;
                const [id, occurred_ms] = item.taskQuestionPosition;
                rows.push({ id, occurred_ms, kind: "task", request_id: item.requestId, anchor: null });
            }
            return rows;
        }, [savedInteractions, inlineInteractionItems, resultOnly]);
        const peerTimeline = useButlerPeerTimeline(Number(conversationId), resultOnly);
        const transcript = useButlerTranscript({
            conversationId: Number(conversationId), compact: resultOnly, running: windowLabel === "butler_experiment" && effectiveAiIsResponsing,
            messages: allDisplayMessages, posts: persistedMessages ? peerTimeline?.posts : undefined,
            interactions, liveItems: inlineInteractionItems,
            calls: mcpToolCallStates, activities: displayAgentActivities,
        });
        const askTurn = useMemo(() => isAsk ? getAskTurn(transcript) : undefined, [isAsk, transcript]);
        const visibleTranscript = askTurn?.answer ?? transcript;
        const nativeChoices = useNativeChoices(Number(conversationId), !resultOnly, askTurn?.questionId);
        const remainingInlineItems = useMemo(() => {
            if (!resultOnly) {
                const current = askTurn ? inlineInteractionItems?.filter(item =>
                    item.messageId == null || item.messageId === askTurn.questionId
                    || askTurn.rows.some(row => row.id === item.messageId)) : inlineInteractionItems;
                return nativeChoices?.length ? [...(current ?? []), ...nativeChoices] : current;
            }
            const positioned = new Set(transcript.map(row => row.butler_live_item_key).filter(Boolean));
            return inlineInteractionItems?.filter(item => !positioned.has(item.key));
        }, [transcript, inlineInteractionItems, resultOnly, nativeChoices, askTurn]);
        // 滚动管理 - 移除依赖项，改为手动调用
        const {
            messagesEndRef,
            scrollContainerRef,
            handleUserScrollIntent,
            syncScrollState,
            smartScroll,
        } = useScrollManagement({
            disableTailObservation: true,
        });
        smartScrollRef.current = smartScroll;
        const transcriptPosition = useRef<{ conversationId: string; fraction: number } | null>(null);
        useLayoutEffect(() => {
            const saved = transcriptPosition.current;
            transcriptPosition.current = null;
            const container = scrollContainerRef.current;
            if (!saved || saved.conversationId !== conversationId || !container) return;
            // 虚拟列表会在切换后的几帧用实测行高替换估算值。
            return restoreTranscriptPosition(container, saved.fraction, syncScrollState);
        }, [conversationId, resultOnly, scrollContainerRef, syncScrollState]);
        const [pendingScrollMessageId, setPendingScrollMessageId] = useState<number | null>(null);
        const historyThread = resultOnly && !readOnly ? butlerThreadKey : undefined;
        const resetHistory = useResetHistory(historyThread, Number(conversationId || 0), transcript, scrollContainerRef,
            pendingScrollMessageId, !isLoadingShow && String(conversation?.id) === conversationId);
        const [pendingScrollAlign, setPendingScrollAlign] = useState<MessageScrollAlign>("center");
        // 点击引用标签：滚到被引用的那条消息并闪烁提示（与消息定位共用同一条滚动链路）。
        const jumpToQuotedMessage = useCallback((messageId: number) => {
            setPendingScrollAlign("center");
            setPendingScrollMessageId(messageId);
        }, []);

        // ============= Chat Sidebar 数据提取 =============

        // Artifacts from messages (code blocks)
        const activeStreamingMessageIds = useMemo(() => {
            const ids = new Set<number>();
            streamingMessages.forEach((event, id) => {
                if (!event.is_done) {
                    ids.add(id);
                }
            });
            return ids;
        }, [streamingMessages]);
        const { artifacts: inferredArtifacts } = useArtifactExtractor({
            messages: allDisplayMessages,
            activeStreamingMessageIds,
        });
        const { artifacts: explicitArtifacts } = useExplicitArtifacts({
            conversationId,
            mcpToolCallStates,
        });
        const artifacts = explicitArtifacts.length > 0 ? explicitArtifacts : inferredArtifacts;

        // Context items (user files + MCP tool calls + message attachments)
        const { contextItems } = useContextList({
            conversationId,
            userFiles: fileInfoList,
            mcpToolCallStates,
            messages,
        });

        const handlePreviewFileContextClick = useCallback((item: ContextItem) => {
            if (!item.previewFileData) {
                return;
            }
            onPreviewFileContextClick?.({
                ...item.previewFileData,
                conversationId: item.previewFileData.conversationId ?? Number(conversationId),
            });
        }, [conversationId, onPreviewFileContextClick]);

        // ============= Sidebar Window 事件处理 =============

        // Inline-mode focus target (used only when the sidebar window is NOT open)
        const [focusedContextId, setFocusedContextId] = useState<string | null>(null);

        // Listen for focus-context requests from inline MCP tool cards. Only react
        // when the separate sidebar window is NOT open — otherwise the sidebar
        // window handles its own focus/scroll/highlight.
        useEffect(() => {
            const unlisten = listen<{ id: string; conversationId?: number }>("sidebar-focus-context", (event) => {
                if (event.payload.conversationId && event.payload.conversationId !== Number(conversationId)) return;
                if (sidebarWindowOpen) return;
                setFocusedContextId(event.payload.id);
            });
            return () => {
                unlisten.then((f) => f());
            };
        }, [sidebarWindowOpen, conversationId]);

        // Auto-clear inline highlight after 1s to match the sidebar window behavior
        useEffect(() => {
            if (!focusedContextId) return;
            const timer = setTimeout(() => setFocusedContextId(null), 1000);
            return () => clearTimeout(timer);
        }, [focusedContextId]);

        // Handle opening the sidebar window
        const handleOpenSidebarWindow = useCallback(() => {
            invoke("open_sidebar_window");
        }, []);

        // 打开已有会话时只认“已加载的这个会话”的助手。加载期间（包括切换会话后 conversation 仍是上一个的那一帧）
        // 不回退到新建页残留的 selectedAssistant，否则会拿别的助手去判断/连接当前会话的 Agent。
        const loadedConversation = conversationId && conversation?.id === Number(conversationId) ? conversation : null;
        const activeAssistantId = conversationId ? (loadedConversation?.assistant_id ?? null) : selectedAssistant;

        const agentSnapshot = acpSessionState;
        const assistantRuntime = configuredAgent?.assistantId === activeAssistantId ? configuredAgent : null;
        const composerScope = JSON.stringify([conversationId, activeAssistantId]);
        const composerKind = agentSnapshot?.agent_kind ?? assistantRuntime?.kind;
        const isClaudeComposer = composerKind === "claude_sdk";
        const pendingCodex = composerKind === "codex_app_server" && !agentSnapshot?.session_id;
        const { defaults: codexDefaults, overrides: codexOverrides, choose: chooseCodex } =
            useCodexComposerSettings(composerScope, activeAssistantId, pendingCodex);
        const handleAcpConfigChange = useCallback(
            async (option: AcpSessionConfigOption, value: string) => {
                const conversationIdNum = Number(conversationId);
                if (!conversationIdNum || Number.isNaN(conversationIdNum)) {
                    return false;
                }

                if (!agentAllowsConfigMutation(acpSessionState?.agent_capabilities)) {
                    toast.error("当前 Agent 会话不支持修改配置", { position: "bottom-right" });
                    return false;
                }

                const mutation = { conversationId, key: `config:${option.id}` };
                setAcpMutation(mutation);
                try {
                    await invoke("set_acp_session_config_option", {
                        conversationId: conversationIdNum,
                        configId: option.id,
                        value,
                        expectedSessionId: acpSessionState?.session_id,
                        expectedDriver: acpSessionState?.agent_kind,
                    });
                    return currentView.current === conversationId;
                } catch (error) {
                    toast.error("更新 Agent 配置失败", {
                        description: String(error),
                        position: "bottom-right",
                    });
                    return false;
                } finally {
                    setAcpMutation(current => current === mutation ? null : current);
                }
            },
            [conversationId, acpSessionState?.agent_capabilities, acpSessionState?.session_id, acpSessionState?.agent_kind]
        );

        const { mode: claudeMode, plan: claudePlan, choose: chooseClaudeMode, initialOverride } = useClaudeComposerPermissions(
            composerScope,
            assistantRuntime?.permissionMode ?? "default",
            isClaudeComposer ? agentSnapshot : null,
            handleAcpConfigChange,
        );

        // 助手运行时API
        const { assistantRunApi, resolvedAssistant } = useAssistantRuntime({
            beginComposerMessage, finishComposerMessage,
            conversation,
            selectedAssistant,
            inputText,
            fileInfoList: fileInfoList || undefined,
            setMessages,
            onChangeConversationId,
            smartScroll,
            updateShiningMessages,
            clearShiningMessages,
            setAiIsResponsing,
        });

        const listedAssistant = assistants.find(item => item.id === activeAssistantId);
        const composerAssistantType = listedAssistant?.assistant_type
            ?? (resolvedAssistant?.id === activeAssistantId ? resolvedAssistant?.type : undefined);
        const chatReview = useChatReviewMode(
            !readOnly && !isAsk && !isMobilePlatform && composerAssistantType === 0 && activeAssistantId
                ? activeAssistantId : 0,
            Number(conversationId || 0),
        );

        const handleQueuedMessagePromote = useCallback((queueId: number) => {
            void invoke<QueuedConversationMessage>("promote_queued_conversation_message", {
                queueId,
            }).catch((error) => {
                toast.error("提升打断消息失败", {
                    description: describeAskAiError(error),
                    position: "bottom-right",
                });
            });
        }, []);

        // 会话空闲时排队消息不会自己发出（如重启后、上一轮报错），给用户一个手动发送入口。
        const handleQueuedMessageSendNow = useCallback((queueId: number) => {
            void invoke("send_queued_conversation_message_now", { queueId }).catch((error) => {
                toast.error("排队消息没有发出", {
                    description: describeAskAiError(error),
                    position: "bottom-right",
                });
            });
        }, []);

        const handleQueuedMessageCancel = useCallback(async (queueId: number) => {
            const id = Number(currentView.current);
            try {
                await invoke("cancel_queued_interrupt", { conversationId: id, queueId });
                handleQueuedMessageRemove({ id: queueId, conversation_id: id });
                toast.success("已取消插队");
            } catch (error) {
                toast.error("未能取消插队", { description: describeAskAiError(error) });
            }
        }, [handleQueuedMessageRemove]);

        // 对话操作
        const {
            handleDeleteConversationSuccess,
            handleMessageRegenerate,
            handleMessageEdit,
            handleMessageFork,
            handleEditSave,
            handleEditSaveAndRegenerate,
            handleSend,
            sendAgentCommand,
            handleArtifact: handleDesktopArtifact,
            editDialogIsOpen,
            editingMessage,
            closeEditDialog,
            titleEditDialogIsOpen,
            openTitleEditDialog,
            closeTitleEditDialog,
        } = useConversationOperations({
            quote: butlerQuote?.quote ?? null,
            setQuote: setButlerQuote,
            draftSubmission: butlerQuote?.draft?.lastSubmission,
            recoverDraft: windowDrafts ? recovery.recover : undefined,
            submittedSelections: draftStore.getSelections(conversationId),
            viewConversationId: conversationId,
            onQueuedAccepted: acceptQueuedReceipt,
            onComposerMessage: beginComposerMessage,
            onComposerResult: finishComposerMessage,
            quietRuntimeErrors: resultOnly,
            conversation,
            selectedAssistant,
            initialWorkspaces,
            assistants,
            onMessageSaved: refreshPersistedMessage,
            inputText,
            setInputText,
            fileInfoList: fileInfoList || undefined,
            clearFileInfoList,
            returnFileInfoList: returnFiles,
            aiIsResponsing: effectiveAiIsResponsing,
            setAiIsResponsing,
            onChangeConversationId,
            setShiningMessageIds,
            setManualShineMessage,
            updateShiningMessages,
            clearShiningMessages,
            assistantTypePluginMap,
            assistantRunApi,
            busySendBehavior,
            selectedAgentModel,
            selectedAgentEffort,
            codexOverrides,
            initialReviewMode: chatReview.initial,
            claudePermissionMode: isClaudeComposer ? initialOverride : undefined,
        });

        const mobilePlatform = useIsMobilePlatform();
        const handleArtifact = useCallback((language: string, code: string, binding?: ArtifactRunBinding) => {
            if (mobilePlatform) {
                previewMobile({ language, code, conversationId: binding?.artifactKey ? Number(conversationId) : undefined });
            }
            else handleDesktopArtifact(language, code, binding);
        }, [mobilePlatform, handleDesktopArtifact, conversationId]);

        // ============= 初始化和生命周期逻辑 =============

        // 移动端：会话详情面板（桌面由右侧 ChatSidebar 承担；轮次导航由 MobileTurnScrubber 承担）
        const {
            detailsOpen: mobileDetailsOpen,
            setDetailsOpen: setMobileDetailsOpen,
            detailsScrollRef,
            detailsRestoreState,
            openDetails,
            suspendDetails,
        } = useMobileConversationDetails({
            conversationId,
            enabled: mobilePlatform,
            previewFileOpen,
        });

        useEffect(() => {
            if (isMobile && focusedContextId?.startsWith("deepseek-web-")) setMobileDetailsOpen(true);
        }, [focusedContextId, isMobile, setMobileDetailsOpen]);

        // 暴露给外部的方法
        useImperativeHandle(
            ref,
            () => ({
                captureTranscriptPosition: () => {
                    const container = scrollContainerRef.current;
                    if (!container) return;
                    const range = container.scrollHeight - container.clientHeight;
                    transcriptPosition.current = { conversationId, fraction: range > 0 ? Math.min(1, Math.max(0, container.scrollTop / range)) : 1 };
                    handleUserScrollIntent();
                },
                focus: () => {
                    inputAreaRef.current?.focus();
                },
                scrollToMessage: (messageId: number) => {
                    setPendingScrollAlign("center");
                    setPendingScrollMessageId(messageId);
                },
                openStats: () => {
                    if (conversationId) setStatsDialogOpen(true);
                },
                closeStats: () => {
                    setStatsDialogOpen(false);
                },
                openExport: () => {
                    if (conversationId) setExportDialogOpen(true);
                },
                closeExport: () => {
                    setExportDialogOpen(false);
                },
                toggleSidebar: () => {
                    setSidebarToggleRequestVersion((current) => current + 1);
                },
                openSidebarWindow: () => {
                    handleOpenSidebarWindow();
                },
                openSettings: () => {
                    invoke("open_config_window");
                },
                openTitleEdit: () => {
                    if (conversationId && allowRename) openTitleEditDialog();
                },
                openDetails,
                selectNewChatAssistant: (assistantId: number | null) => {
                    newChatAssistant.current = assistantId;
                    if (!conversationId && assistantId != null) {
                        setSelectedAssistant((current) =>
                            assistants.some((assistant) => assistant.id === assistantId) ? assistantId : current,
                        );
                    }
                },
            }),
            [conversationId, handleOpenSidebarWindow, allowRename, openTitleEditDialog, openDetails, assistants]
        );

        // 左侧对话轮次导航条：从当前展示的消息中抽取用户提问轮次
        // 纯附件（只有图片/文件、没有正文）也是一次提问，必须有刻度。
        const userTurns = useMemo(
            () =>
                [...resetHistory.rows, ...transcript]
                    .filter(
                        (m) =>
                            m.message_type === "user" &&
                            !m.content?.startsWith("Tool execution results:\n") &&
                            ((m.content?.trim().length ?? 0) > 0 || (m.attachment_list?.length ?? 0) > 0),
                    )
                    .map((m) => ({
                        id: m.id,
                        preview: makeTurnPreview(visibleText(m.content ?? "")),
                    })),
            [resetHistory.rows, transcript],
        );

        // 智能聚焦逻辑 - 无延迟版本
        useLayoutEffect(() => {
            // 只在 InputArea 存在且不在加载状态时聚焦
            if (inputAreaRef.current && !isLoadingShow) {
                inputAreaRef.current.focus();
            }
        }, [conversationId, isLoadingShow]); // 监听对话ID和加载状态变化

        // 通知父组件当前对话信息变化，用于移动端标题展示
        useEffect(() => {
            if (onConversationChange) {
                onConversationChange(conversation);
            }
        }, [conversation, onConversationChange]);

        // 对话加载和管理逻辑
        // 注意：为避免 React StrictMode 下的双调用导致“取消”标记错误触发，使用 requestId 跳过过期请求
        useEffect(() => {
            const requestId = ++loadRequestIdRef.current;
            const snapshotRevision = startSnapshot();
            // 仅依赖 conversationId，保持函数引用稳定
            if (!conversationId) {
                // 无对话 ID时，清理状态并加载助手列表
                setMessages([]);
                setConversation(undefined);
                // 清理流式消息和闪烁状态
                clearStreamingMessages();
                clearShiningMessages();

                Promise.all([
                    invoke<Array<AssistantListItem>>("get_assistants"),
                    isAsk ? 1 : invoke<number | null>("get_default_new_chat_assistant").catch(() => null),
                ]).then(([assistantList, defaultId]) => {
                    if (loadRequestIdRef.current !== requestId) return;
                    setAssistants(assistantList);
                    if (assistantList.length > 0) {
                        setSelectedAssistant(assistantList.find(a => a.id === (newChatAssistant.current ?? defaultId))?.id ?? assistantList[0].id);
                        newChatAssistant.current = null;
                    }
                }).catch(error => {
                    if (loadRequestIdRef.current !== requestId) return;
                    toast.error(`读取助手列表失败：${String(error)}`);
                });
                return;
            }

            // 切换对话时立即清理所有与前一个对话相关的瞬态状态
            setGroupMergeMap(new Map()); // 切换对话时清理组合并状态
            clearStreamingMessages(); // 清理流式消息
            clearShiningMessages(); // 清理闪烁状态
            // 切换对话时，重置防泄露模式的临时显示状态
            resetReveal();
            restoredReadingConversationRef.current = null;

            const conversationIdNum = +conversationId;
            const cached = getCachedConversationSnapshot(conversationIdNum);
            console.log(`[PERF-FRONTEND] conversationId change : ${conversationId} (cache=${cached ? "HIT" : "MISS"})`);
            const frontendStartTime = performance.now();

            // 缓存未命中时仅在超过 120ms 才展示加载遮罩，避免 2~20ms 的快速切换闪烁转圈；
            // 缓存命中时已首帧同步渲染，后台静默刷新并按增量复用。
            let overlayShown = false;
            const loadingOverlayTimer = cached
                ? null
                : window.setTimeout(() => {
                    if (loadRequestIdRef.current === requestId) {
                        overlayShown = true;
                        setIsLoadingShow(true);
                    }
                }, 120);

            fetchConversationWithMessages(conversationIdNum, { force: Boolean(cached) })
                .then((res: ConversationWithMessages) => {
                    if (loadingOverlayTimer !== null) {
                        window.clearTimeout(loadingOverlayTimer);
                    }
                    // 仅处理最新请求
                    if (loadRequestIdRef.current !== requestId) {
                        console.log(`[DEBUG] Skip stale response for conversationId: ${conversationId}, requestId: ${requestId}`);
                        return;
                    }

                    const backendDuration = performance.now() - frontendStartTime;
                    console.log(`[PERF-FRONTEND] 后端返回数据耗时: ${backendDuration.toFixed(2)}ms, 消息数: ${res.messages.length}, cache=${cached ? "HIT" : "MISS"}`);

                    const setStateStartTime = performance.now();
                    const accepted = acceptPersistedSnapshot(res, snapshotRevision);
                    if (accepted) {
                        setMessages((previous) =>
                            cached ? reuseEquivalentMessages(previous, accepted.messages) : accepted.messages,
                        );
                    }
                    setConversation((previous) =>
                        previous
                        && previous.id === res.conversation.id
                        && previous.name === res.conversation.name
                        && previous.updated_time === res.conversation.updated_time
                        && previous.assistant_id === res.conversation.assistant_id
                        && previous.conversation_kind === res.conversation.conversation_kind
                            ? previous
                            : res.conversation,
                    );
                    // 仅在真正进入虚拟列表定位（>80 条消息）或已显示过加载遮罩时等待排版收尾
                    if (!cached && (overlayShown || (accepted?.messages.length ?? res.messages.length) > 80)) {
                        setRenderingConversationId(conversationId);
                    }
                    setIsLoadingShow(false); // 这里会触发 useLayoutEffect 中的聚焦

                    if (res.messages.length === 2) {
                        if (res.messages[0].message_type === "system" && res.messages[1].message_type === "user") {
                            setPendingUserMessage(res.messages[1].id);
                        }
                    }

                    const setStateDuration = performance.now() - setStateStartTime;
                    console.log(`[PERF-FRONTEND] 设置状态耗时: ${setStateDuration.toFixed(2)}ms`);
                })
                .catch((error) => {
                    if (loadingOverlayTimer !== null) {
                        window.clearTimeout(loadingOverlayTimer);
                    }
                    if (loadRequestIdRef.current !== requestId) {
                        console.log(`[DEBUG] Skip stale error for conversationId: ${conversationId}, requestId: ${requestId}`);
                        return;
                    }
                    console.error("Failed to load conversation:", error);
                    setIsLoadingShow(false);
                });

            return () => {
                if (loadingOverlayTimer !== null) {
                    window.clearTimeout(loadingOverlayTimer);
                }
            };
        }, [conversationId]);

        const hasActiveComposerSend = composerRows.some(
            (row) => row.conversation_id === Number(conversationId) && row.sendStatus === "sending",
        );
        const refreshPersistedConversation = useDataRefresh({
            events: ["conversation_data_changed"],
            identity: conversationId,
            paused: effectiveAiIsResponsing || hasActiveComposerSend,
            refresh: async (isCurrent) => {
                if (!conversationId) return;
                const requestId = ++loadRequestIdRef.current;
                const snapshotRevision = startSnapshot();
                const result = await fetchConversationWithMessages(+conversationId, { force: true });
                if (!isCurrent() || requestId !== loadRequestIdRef.current) return;
                const accepted = acceptPersistedSnapshot(result, snapshotRevision);
                if (!accepted) return;
                setConversation(result.conversation);
                resetHistory.invalidate();
                // The local run has finished: the persisted snapshot is authoritative,
                // including remote edits that shorten content or delete messages.
                clearStreamingMessages();
                setMessages((previous) => {
                    const next = reuseEquivalentMessages(previous, accepted.messages);
                    const container = scrollContainerRef.current;
                    if (
                        next !== previous
                        && container
                        && !isSendMotionRunning()
                        && !container.dataset.sendPhase
                        && submitting.current.size === 0
                    ) {
                        syncScrollPositionRef.current = {
                            conversationId,
                            top: container.scrollTop,
                            messages: next,
                        };
                    } else if (next === previous) {
                        syncScrollPositionRef.current = null;
                    }
                    return next;
                });
                setIsLoadingShow(false);
            },
            onError: (error) => toast.error(`同步后刷新聊天失败（conversation=${conversationId}）: ${String(error)}`),
        });
        useMobileResume(refreshPersistedConversation, conversationId);

        useLayoutEffect(() => {
            const position = syncScrollPositionRef.current;
            syncScrollPositionRef.current = null;
            const container = scrollContainerRef.current;
            if (
                position?.conversationId === conversationId
                && position.messages === messages
                && container
                && !isSendMotionRunning()
                && !container.dataset.sendPhase
            ) {
                container.scrollTop = position.top;
                syncScrollState();
                return;
            }
            // 命中缓存或快速切换未走 renderingConversationId 时，首帧绘制前直接恢复上次阅读位置
            if (
                conversationId
                && String(conversation?.id) === conversationId
                && !isLoadingShow
                && renderingConversationId === null
                && restoredReadingConversationRef.current !== conversationId
                && container
            ) {
                restoredReadingConversationRef.current = conversationId;
                const saved = readingPositions.current.get(conversationId);
                if (saved !== undefined) {
                    handleUserScrollIntent();
                    container.scrollTop = container.scrollHeight - saved;
                    syncScrollState();
                }
            }
        }, [messages, conversationId, conversation?.id, isLoadingShow, renderingConversationId, syncScrollState, handleUserScrollIntent]);

        // 监听对话标题变化
        useEffect(() => {
            const unsubscribe = listen("title_change", (event) => {
                const [changedConversationId, title] = event.payload as [number, string];
                const cached = getCachedConversationSnapshot(changedConversationId);
                if (cached) {
                    setCachedConversationSnapshot(changedConversationId, {
                        ...cached,
                        conversation: { ...cached.conversation, name: title },
                    });
                }

                if (conversation && conversation.id === changedConversationId) {
                    const newConversation = { ...conversation, name: title };
                    setConversation(newConversation);
                }
            });

            return () => {
                if (unsubscribe) {
                    unsubscribe.then((f) => f());
                }
            };
        }, [conversation]);

        // 引导可能在预先创建的聊天窗口背后完成。收到明确的默认助手变更时更新空白新对话。
        useEffect(() => {
            if (conversationId || isAsk) return;
            let active = true;
            const subscription = listen<number>("default-new-chat-assistant-changed", ({ payload }) => {
                if (active && payload > 0) setSelectedAssistant(payload);
            });
            return () => { active = false; void subscription.then(stop => stop()); };
        }, [conversationId, isAsk]);

        // 监听助手列表变化
        useAssistantListListener({
            enabled: !assistantRoster,
            onAssistantListChanged: useCallback(
                (assistantList: AssistantListItem[]) => {
                    setAssistants(assistantList);
                    // 如果当前选中的助手不在新列表中，选择第一个助手
                    if (
                        assistantList.length > 0 &&
                        !assistantList.some((assistant) => assistant.id === selectedAssistant)
                    ) {
                        setSelectedAssistant(assistantList[0].id);
                    }
                },
                [selectedAssistant]
            ),
        });

        // true/false：助手列表里查得到；null：助手列表未加载（如直接打开会话的窗口），无法判断
        // 直接打开聊天时列表可能尚未加载，总管家也不在联系人列表。复用运行配置已读取的助手类型。
        const activeAssistantIsAgent = readOnly || !activeAssistantId || activeAssistantId < 0 ? false
            : listedAssistant ? listedAssistant.assistant_type === 4
            : resolvedAssistant?.id === activeAssistantId ? resolvedAssistant.type === 4 : null;
        const isAcpAssistant = activeAssistantIsAgent === true;
        const configuredAgentKind = assistantRuntime?.kind ?? null;

        // 移动端不能连接/启动本机 CLI Agent（MOB-02），不自动连接 ACP 会话

        // Fetch ACP working directory for current assistant
        useEffect(() => {
            const assistantId = activeAssistantId;
            const conversationIdNum = Number(conversationId);
            if (!assistantId || !isAcpAssistant || isMobilePlatform) {
                setAcpWorkingDirectory(null);
                setConfiguredAgent(null);
                if (activeAssistantIsAgent === false || isMobilePlatform) applyAcpSessionState(null);
                return;
            }

            let cancelled = false;
            invoke<AgentRuntimeInfo>("get_agent_runtime_info", { assistantId })
                .then((runtimeInfo) => {
                    if (cancelled) return;
                    setAcpWorkingDirectory(runtimeInfo.working_directory);
                    setConfiguredAgent({ assistantId, kind: runtimeInfo.agent_kind, permissionMode: runtimeInfo.claude_permission_mode });
                    if (!conversationIdNum) {
                        return;
                    }
                    const revision = acpSessionRevision.current;
                    void invoke<AcpConversationSessionState | null>("ensure_acp_session_connected", {
                        conversationId: conversationIdNum,
                        assistantId,
                    })
                        .then((state) => {
                            if (!cancelled && state) applyAcpSessionState(state, revision);
                        })
                        .catch((error) => {
                            if (cancelled) return;
                            console.warn("[ACP] Auto connect failed", { assistantId, conversationIdNum, error });
                            showAcpConnectionError(assistantId, error, runtimeInfo.agent_kind);
                        });
                })
                .catch((error) => {
                    if (cancelled) return;
                    setAcpWorkingDirectory(null);
                    setConfiguredAgent(null);
                    showAcpConnectionError(assistantId, error);
                });
            return () => {
                cancelled = true;
            };
        }, [
            activeAssistantId,
            activeAssistantIsAgent,
            isAcpAssistant,
            isMobilePlatform,
            conversationId,
            applyAcpSessionState,
            acpSessionRevision,
            showAcpConnectionError,
        ]);

        const planModeOption = useMemo(
            () => acpSessionState?.config_options.find((option) =>
                option.category === "mode" &&
                option.options.some((choice) => choice.value.toLowerCase() === "plan")
            ) ?? null,
            [acpSessionState?.config_options]
        );
        const planModeChoice = planModeOption?.options.find(
            (choice) => choice.value.toLowerCase() === "plan"
        ) ?? null;
        const executionModeChoice = planModeOption?.options.find(
            (choice) => choice.value.toLowerCase() === "default"
        ) ?? planModeOption?.options.find((choice) => choice.value !== planModeChoice?.value) ?? null;
        const showPlanModeToggle = (composerKind !== "codex_app_server" || pendingCodex || Boolean(planModeOption)) && shouldShowPlanToggle({
            isAgentAssistant: activeAssistantIsAgent,
            agentKind: acpSessionState?.agent_kind ?? configuredAgentKind,
            hasSessionPlanOption: Boolean(planModeOption),
            isMobilePlatform,
        });
        const isPlanMode = isClaudeComposer ? claudePlan : planModeOption && planModeChoice
            ? planModeOption.current_value === planModeChoice.value
            : codexOverrides?.collaboration_mode === "plan";
        const planModeSwitching = Boolean(
            planModeOption && acpMutationKey === `config:${planModeOption.id}`
        );

        // 规划和权限模式挤在同一个会话选项里时（如 Antigravity），记住规划前/规划中选的执行档位，
        // 关闭规划时回到它，而不是一律回到「每次询问」。Claude Code 由 useClaudeComposerPermissions 处理。
        const executionMemoryKey = `${conversationId ?? ""}:${planModeOption?.id ?? ""}`;
        const [executionMemory, setExecutionMemory] = useState<{ key: string; value: string } | null>(null);
        const planModeCurrentValue = planModeOption?.current_value;
        useEffect(() => {
            if (!planModeCurrentValue || !planModeChoice || planModeCurrentValue === planModeChoice.value) return;
            setExecutionMemory({ key: executionMemoryKey, value: planModeCurrentValue });
        }, [executionMemoryKey, planModeChoice, planModeCurrentValue]);
        const rememberedExecutionChoice = executionMemory?.key === executionMemoryKey
            ? planModeOption?.options.find(choice => choice.value === executionMemory.value && choice.value !== planModeChoice?.value) ?? null
            : null;

        const setAgentPlanMode = useCallback(
            async (enabled: boolean) => {
                if (enabled === isPlanMode) return true;
                if (isClaudeComposer) {
                    return chooseClaudeMode(claudeMode, enabled);
                }
                if (!planModeOption) {
                    if (!pendingCodex) return false;
                    chooseCodex("collaboration_mode", enabled ? "plan" : "default");
                    return true;
                }
                const choice = enabled ? planModeChoice : rememberedExecutionChoice ?? executionModeChoice;
                if (!choice) return false;
                return handleAcpConfigChange(planModeOption, choice.value);
            },
            [chooseClaudeMode, chooseCodex, pendingCodex, claudeMode, isClaudeComposer, executionModeChoice, handleAcpConfigChange, isPlanMode, planModeChoice, planModeOption, rememberedExecutionChoice]
        );

        // 输入框权限胶囊：每个 Agent 只列自己支持的选项。Claude Code 在会话连接前也可选（草稿随首条消息发送）；
        // 其他 Agent 读取会话返回的配置项（统一词表里的 id，或通用 ACP 声明为 permission 的选项）。
        const composerPermissionOptions = useMemo(() => {
            if (isClaudeComposer) return [];
            return (agentSnapshot?.config_options ?? []).filter(option =>
                option.id in SESSION_PERMISSION_OPTIONS || option.category === "permission");
        }, [agentSnapshot?.config_options, isClaudeComposer]);
        const composerPermissionGroups = useMemo<PermissionPillGroup[]>(() => {
            if (codexDefaults) {
                return [
                    { id: "approval_policy", label: "审批策略", value: codexOverrides?.approval_policy ?? codexDefaults.approval_policy, choices: SESSION_PERMISSION_OPTIONS.approval_policy },
                    { id: "sandbox", label: "沙箱模式", value: codexOverrides?.sandbox ?? codexDefaults.sandbox, choices: SESSION_PERMISSION_OPTIONS.sandbox },
                ];
            }
            if (isClaudeComposer) {
                return [{ id: "permission_mode", label: "执行时的权限模式", value: claudeMode, choices: CLAUDE_PERMISSION_MODES }];
            }
            return composerPermissionOptions.map(option => {
                const sharesPlan = option.id === planModeOption?.id;
                return {
                    id: option.id,
                    label: option.name,
                    value: sharesPlan && isPlanMode
                        ? rememberedExecutionChoice?.value ?? executionModeChoice?.value ?? option.current_value
                        : option.current_value,
                    choices: option.options
                        .filter(choice => !sharesPlan || choice.value !== planModeChoice?.value)
                        .map(choice => ({
                            value: choice.value,
                            label: choice.name,
                            description: choice.description ?? undefined,
                            risk: isRiskyPermission(option.id, choice.value),
                        })),
                };
            });
        }, [codexDefaults, codexOverrides, claudeMode, composerPermissionOptions, executionModeChoice, isClaudeComposer, isPlanMode, planModeChoice, planModeOption?.id, rememberedExecutionChoice]);
        const handleComposerPermissionChange = useCallback((optionId: string, value: string) => {
            if (pendingCodex && (optionId === "approval_policy" || optionId === "sandbox")) {
                chooseCodex(optionId, value);
                return;
            }
            if (isClaudeComposer) {
                void chooseClaudeMode(value, claudePlan);
                return;
            }
            const option = composerPermissionOptions.find(item => item.id === optionId);
            if (!option) return;
            if (option.id === planModeOption?.id && isPlanMode) {
                // 规划中只记下来，点方案卡片的「通过」关闭规划时再应用
                setExecutionMemory({ key: executionMemoryKey, value });
                return;
            }
            void handleAcpConfigChange(option, value);
        }, [chooseCodex, pendingCodex, chooseClaudeMode, claudePlan, composerPermissionOptions, executionMemoryKey, handleAcpConfigChange, isClaudeComposer, isPlanMode, planModeOption?.id]);

        // Office 预览里“让 AI 修改”：把修改要求连同选区作为一条消息发到这个会话（不动输入框里的草稿）
        const handleSendRef = useRef(handleSend);
        handleSendRef.current = handleSend;
        const officeReceiverConversationId = conversation?.id ?? null;
        const officeReceiverLabel = conversation
            ? `当前对话「${conversation.name || conversation.assistant_name || "未命名"}」`
            : "当前新对话";
        useEffect(() => {
            if (readOnly) return;
            return registerOfficeSelectionReceiver({
                conversationId: officeReceiverConversationId,
                label: officeReceiverLabel,
                send: async (prompt: string) => {
                    handleSendRef.current(undefined, "queue", { prompt });
                },
            });
        }, [readOnly, officeReceiverConversationId, officeReceiverLabel]);

        const resolveSelectionMeta = useCallback(
            (messageEl: HTMLElement): ResolvedMessageSelectionMeta | null => {
                const rawType = messageEl.dataset.messageType ?? "";
                if (!rawType || rawType === "error" || rawType === "reasoning" || rawType === "system") {
                    return null;
                }
                const rawId = Number(messageEl.dataset.messageId ?? "");
                const messageId = Number.isFinite(rawId) && rawId > 0 ? rawId : undefined;
                const role = rawType === "user" ? "user" : "assistant";
                const speaker = role === "user"
                    ? "我的消息"
                    : (conversation?.assistant_name || "AI 的回复");
                return {
                    messageId,
                    role,
                    speaker,
                    assistantId: conversation?.assistant_id ?? (selectedAssistant || null),
                };
            },
            [conversation?.assistant_id, conversation?.assistant_name, selectedAssistant],
        );

        const handleDiscussSelectionInChat = useCallback(
            (active: ActiveTextSelection) => {
                const targetAssistantId = active.assistantId ?? conversation?.assistant_id ?? (selectedAssistant || null);
                void startDiscussionInChat({
                    assistantId: targetAssistantId,
                    selection: active.selection,
                }).catch((error) => {
                    toast.error(`打开 Chat 界面失败：${String(error)}`);
                });
            },
            [conversation?.assistant_id, selectedAssistant],
        );

        const selectionReview = useChatSelectionReview({
            enabled: !readOnly && !isMobilePlatform,
            conversationKey: conversationId || "",
            composerLabel: conversation ? "当前对话" : "新对话",
            containerRef: scrollContainerRef,
            resolveMeta: resolveSelectionMeta,
            onDiscussInChat: handleDiscussSelectionInChat,
        });

        const handleJumpToSelection = useCallback(
            (target: ChatSelectionJumpTarget) => {
                if (target.messageId != null) {
                    jumpToQuotedMessage(target.messageId);
                }
            },
            [jumpToQuotedMessage],
        );

        const handleSendWithSelections = useCallback(
            async (emptyPrompt?: string, busyOverride?: "queue" | "interrupt") => {
                if (!selectionReview.hasSelectionItems) {
                    const original = emptyPrompt === "继续你的工作" && !inputText.trim() && !effectiveAiIsResponsing
                        ? webQuestionToResend(allDisplayMessages, Number(conversationId))
                        : undefined;
                    if (original) handleMessageRegenerate(original);
                    else handleSend(emptyPrompt, busyOverride);
                    return;
                }
                const submittedItems = selectionReview.items;
                try {
                    const officeRefs = await resolveComposerOfficeRefs(submittedItems, conversation?.id ?? null);
                    const prompt = buildComposerSelectionPrompt(inputText, submittedItems, officeRefs);
                    handleSend(undefined, busyOverride, undefined, {
                        prompt,
                        onClear: () => selectionReview.clearSelections(),
                        onRestore: () => selectionReview.setSelections((current) => current.length ? current : submittedItems),
                    });
                } catch (err) {
                    const parsed = parseOfficePreviewError(err);
                    toast.error(`${parsed.title}：${parsed.message}`);
                }
            },
            [
                allDisplayMessages,
                conversation?.id,
                conversationId,
                effectiveAiIsResponsing,
                handleMessageRegenerate,
                handleSend,
                inputText,
                selectionReview,
            ],
        );

        const pendingPlanExecutionRef = useRef<string | null>(null);
        const planExecutionPrompt = "通过";
        const handleContinuePlanning = useCallback(async () => {
            if (await setAgentPlanMode(true)) {
                inputAreaRef.current?.focus();
            }
        }, [setAgentPlanMode]);
        const handleStartPlanExecution = useCallback(async () => {
            if ((!isPlanMode || await setAgentPlanMode(false)) && currentView.current === conversationId) {
                pendingPlanExecutionRef.current = conversationId;
                setInputText(planExecutionPrompt);
            }
        }, [conversationId, isPlanMode, setAgentPlanMode, setInputText]);
        const handleContinueAgentPlan = useCallback(() => {
            void handleContinuePlanning();
        }, [handleContinuePlanning]);
        const handleApproveAgentPlan = useCallback(() => {
            void handleStartPlanExecution();
        }, [handleStartPlanExecution]);

        const actionableAgentPlanMessageId = useMemo(() => {
            if (!isPlanMode) return null;
            return [...allDisplayMessages]
                .reverse()
                .find((message) =>
                    message.message_type === "agent_plan"
                    && Boolean(message.finish_time)
                    && Boolean(message.content.trim())
                )?.id ?? null;
        }, [allDisplayMessages, isPlanMode]);

        useEffect(() => {
            if (pendingPlanExecutionRef.current !== conversationId || inputText !== planExecutionPrompt) return;
            pendingPlanExecutionRef.current = null;
            handleSend();
        }, [conversationId, handleSend, inputText]);

        useLayoutEffect(() => {
            pendingPlanExecutionRef.current = null;
            setStatsDialogOpen(false);
            setExportDialogOpen(false);
            setPendingScrollMessageId(null);
            setShowBackToBottom(false);
            setFocusedContextId(null);
            setInitialWorkspaces([]);
        }, [conversationId]);

        // ============= 详情面板：工作区（分支/工作树/提交/改动/压缩） =============
        // Agent 会话与配置了工作区的普通助手会话都显示工作区面板；助手列表未加载时以会话快照里的 Agent 类型为准
        const isAgentConversation = activeAssistantIsAgent === true
            || (activeAssistantIsAgent === null && Boolean(acpSessionState?.agent_kind));
        useEffect(() => {
            if (!conversationId || isAgentConversation || readOnly || isMobilePlatform) {
                setNormalHasWorkspaces(false);
                return;
            }
            const convIdNum = Number(conversationId);
            if (!convIdNum) {
                setNormalHasWorkspaces(false);
                return;
            }
            let cancelled = false;
            invoke<ConversationWorkspacesInfo>("get_conversation_workspaces_info", {
                conversationId: convIdNum,
            })
                .then((info) => {
                    if (!cancelled) {
                        setNormalHasWorkspaces((info?.workspaces?.length ?? 0) > 0);
                    }
                })
                .catch(() => {
                    if (!cancelled) setNormalHasWorkspaces(false);
                });
            return () => {
                cancelled = true;
            };
        }, [conversationId, isAgentConversation, readOnly, isMobilePlatform]);

        const showAgentWorkspacePanel = (windowLabel === "chat_ui" || windowLabel === "butler_experiment")
            && Boolean(conversationId)
            && !readOnly
            && !isMobilePlatform
            && (isAgentConversation || normalHasWorkspaces);
        const manualCompactSupported = agentSupportsManualCompact(
            acpSessionState?.agent_kind ?? configuredAgentKind,
            acpSessionState?.available_commands,
        );
        const handleCompactAgentContext = useCallback(
            () => sendAgentCommand(MANUAL_COMPACT_PROMPT),
            [sendAgentCommand]
        );


        const renderAgentWorkspacePanel = (mobile: boolean) => showAgentWorkspacePanel ? (
            <AgentWorkspacePanel
                conversationId={conversationId}
                compactSupported={manualCompactSupported}
                busy={effectiveAiIsResponsing}
                onCompact={handleCompactAgentContext}
                onForkConversation={(newId) => onChangeConversationId(String(newId))}
                mobile={mobile}
            />
        ) : null;

        const pluginHeaderActions = useMemo(() => {
            const actionContext = {
                conversationId: conversation?.id ?? null,
                assistantId: conversation?.assistant_id ?? null,
                conversationName: conversation?.name ?? "",
                assistantName: conversation?.assistant_name ?? "",
            };
            const actionEntries = pluginList
                .flatMap((plugin) =>
                    (plugin.contributions?.actions ?? []).map((action: {
                        id: string;
                        location: string;
                        order?: number | null;
                    }) => ({
                        plugin,
                        action,
                    }))
                )
                .filter(({ action }) => action.location === "conversation.title-actions")
                .sort((left, right) => {
                    const leftOrder = left.action.order ?? 100;
                    const rightOrder = right.action.order ?? 100;
                    if (leftOrder !== rightOrder) {
                        return leftOrder - rightOrder;
                    }
                    return String(left.plugin.code ?? "").localeCompare(String(right.plugin.code ?? ""));
                });

            if (actionEntries.length === 0) {
                return null;
            }

            return actionEntries.map(({ plugin, action }) => {
                const instance = plugin.instance as
                    | {
                        renderAction?: (actionId: string, context?: Record<string, unknown>) => React.ReactNode;
                    }
                    | null;
                if (typeof instance?.renderAction !== "function") {
                    return null;
                }
                try {
                    const rendered = instance.renderAction(action.id, actionContext);
                    if (!rendered) {
                        return null;
                    }
                    return <Fragment key={`${plugin.code}:${action.id}:${conversation?.id ?? "none"}`}>{rendered}</Fragment>;
                } catch (error) {
                    console.error(
                        `[ConversationUI] Failed to render plugin action '${action.id}' from '${plugin.code}':`,
                        error
                    );
                    return null;
                }
            });
        }, [conversation, pluginList]);

        const combinedHeaderActions = useMemo(() => {
            if (!pluginHeaderActions && !headerExtraActions) {
                return null;
            }
            return (
                <>
                    {pluginHeaderActions}
                    {headerExtraActions}
                </>
            );
        }, [headerExtraActions, pluginHeaderActions]);

        const renderPluginMessageActions = usePluginMessageActions(pluginList);
        // 按消息缓存管家引用按钮，保持历史消息的 messageActions 引用稳定。
        const quoteActionCacheRef = useRef(new Map<number, { plugin: React.ReactNode; content: string; rendered: React.ReactNode }>());
        const renderMessageActionsWithQuote = useCallback((message: Message) => {
            const plugin = message.butler_archive ? null : renderPluginMessageActions(message);
            if (!butlerQuoteAvailable || readOnly || !isQuotableMessage(message)) return plugin;
            const cache = quoteActionCacheRef.current;
            const cached = cache.get(message.id);
            if (cached && cached.plugin === plugin && cached.content === message.content) return cached.rendered;
            const rendered = <>{plugin}<ButlerQuoteButton variant="toolbar" target={{
                kind: "message", id: message.id, label: message.message_type === "user" ? "我" : "引用回复",
                excerpt: quoteExcerpt(message.message_type === "user" ? visibleText(message.content) : message.content),
            }} /></>;
            if (cache.size > MAX_PLUGIN_MESSAGE_ACTION_CACHE_ENTRIES) cache.clear();
            cache.set(message.id, { plugin, content: message.content, rendered });
            return rendered;
        }, [butlerQuoteAvailable, readOnly, renderPluginMessageActions]);

        const sendButtonSlots = useSendButtonSlots(loadedPlugins, {
            conversationId: conversation?.id ?? null,
            assistantId: conversation?.assistant_id ?? null,
            conversationName: conversation?.name ?? "",
            assistantName: conversation?.assistant_name ?? "",
            isResponding: effectiveAiIsResponsing,
            inputText,
            fileCount: fileInfoList?.length ?? 0,
            isMobile,
            windowLabel,
        });

        const acpHeaderActions = useMemo(() => {
            if (!isAcpAssistant) {
                return combinedHeaderActions;
            }

            const modelOption = acpSessionState?.config_options.find((option) => option.category === "model");
            const modeOption = acpSessionState?.config_options.find((option) => option.category === "mode");
            const thoughtOption = acpSessionState?.config_options.find((option) => option.category === "thought_level");
            const primaryOptionIds = new Set(
                [modelOption?.id, modeOption?.id, thoughtOption?.id].filter(Boolean)
            );
            const otherOptions = acpSessionState?.config_options.filter(
                (option) => !primaryOptionIds.has(option.id)
            ) ?? [];
            const updatedAtText = acpSessionState?.updated_at
                ? new Date(acpSessionState.updated_at).toLocaleString()
                : null;
            const configOptionCount = acpSessionState?.config_options.length ?? 0;
            const effectiveAgentKind = acpSessionState?.agent_kind ?? configuredAgentKind;
            const isCodexSession = effectiveAgentKind === "codex_app_server";
            const isClaudeSession = effectiveAgentKind === "claude_sdk";
            const isAcpSession = effectiveAgentKind === "acp";
            const sessionLabel = isCodexSession
                ? "Codex 会话"
                : isClaudeSession
                    ? "Claude Code 会话"
                    : isAcpSession
                        ? "ACP 会话"
                        : "Agent 会话";
            const configLabel = isCodexSession
                ? "Codex 配置"
                : isClaudeSession
                    ? "Claude Code 配置"
                    : "会话配置";
            const currentModelLabel = modelOption?.options.find((choice) => choice.value === modelOption.current_value)?.name
                ?? modelOption?.current_value
                ?? acpSessionState?.model
                ?? (selectedAgentModel ? selectedAgentModel.split("%%")[0] : null)
                ?? "未选择模型";
            const renderAcpConfigSelect = (option: AcpSessionConfigOption) => (
                <div key={option.id} className="space-y-1.5">
                    <div className="flex items-center gap-2">
                        <span className="text-xs font-medium">{option.name}</span>
                        {option.category ? (
                            <Badge variant="outline" className="text-[10px]">
                                {option.category}
                            </Badge>
                        ) : null}
                    </div>
                    {option.description ? (
                        <div className="text-xs text-muted-foreground">
                            {option.description}
                        </div>
                    ) : null}
                    <AcpConfigSelect
                        option={isClaudeSession && option.id === "permission_mode" ? {
                            ...option, current_value: claudeMode, options: option.options.filter(choice => choice.value !== "plan"),
                        } : option}
                        disabled={Boolean(acpMutationKey) || !agentAllowsConfigMutation(acpSessionState?.agent_capabilities)}
                        onChange={(option, value) => {
                            if (isClaudeSession && option.id === "permission_mode") chooseClaudeMode(value, claudePlan);
                            else void handleAcpConfigChange(option, value);
                        }}
                    />
                </div>
            );
            return (
                <>
                    {combinedHeaderActions}
                    <Popover>
                        <PopoverTrigger asChild>
                            <span>
                                <IconButton
                                    icon={
                                        acpSessionState?.has_active_prompt ? (
                                            <LoaderCircle size={16} className="text-icon animate-spin" />
                                        ) : (
                                            <Bot size={16} className="text-icon" />
                                        )
                                    }
                                    onClick={() => { }}
                                    ghost
                                    title={`${sessionLabel}控制`}
                                    dataAippSlot="chat-conversation-title-acp"
                                />
                            </span>
                        </PopoverTrigger>
                        <PopoverContent align="end" className="w-80 space-y-3">
                            <div className="space-y-1">
                                <div className="flex items-center justify-between gap-2">
                                    <span className="text-sm font-medium">{sessionLabel}</span>
                                    {acpSessionState?.session_id ? (
                                        <Badge variant="outline">已连接</Badge>
                                    ) : (
                                        <Badge variant="secondary">未启动</Badge>
                                    )}
                                </div>
                                <div className="text-xs text-muted-foreground truncate" title={currentModelLabel}>
                                    当前模型：{currentModelLabel}
                                </div>
                                {acpSessionState?.title ? (
                                    <div className="text-xs text-muted-foreground break-all">
                                        {acpSessionState.title}
                                    </div>
                                ) : null}
                                {updatedAtText ? (
                                    <div className="text-xs text-muted-foreground">
                                        最近活动：{updatedAtText}
                                    </div>
                                ) : null}
                                {acpWorkingDirectory ? (
                                    <div className="text-xs text-muted-foreground break-all">
                                        工作目录：{acpWorkingDirectory}
                                    </div>
                                ) : null}
                                {unsupportedRestoreSession ? (
                                    <div className="text-xs text-muted-foreground">
                                        该 Agent 不支持恢复原会话
                                    </div>
                                ) : null}
                            </div>

                            <Separator />

                            <div className="space-y-2">
                                <div className="flex items-center justify-between gap-2">
                                    <span className="text-xs font-medium">{configLabel}</span>
                                    <Badge variant="secondary" className="text-[10px]">
                                        {configOptionCount} 项
                                    </Badge>
                                </div>
                                {!acpSessionState?.session_id ? (
                                    <div className="text-xs text-muted-foreground">
                                        {isCodexSession || isClaudeSession
                                            ? `发送消息时连接 ${isCodexSession ? "Codex" : "Claude Code"} session；连接成功后会读取会话配置。`
                                            : `正在连接 ${isAcpSession ? "ACP" : "Agent"} session；连接成功后会读取 Agent 返回的配置项。`}
                                    </div>
                                ) : configOptionCount === 0 ? (
                                    <div className="text-xs text-muted-foreground">
                                        {acpSessionState?.restored_session_method
                                            ? `该 Agent 本次通过 session/${acpSessionState.restored_session_method} 恢复，但没有返回可配置的 configOptions。`
                                            : "该 Agent 当前没有返回可配置的 configOptions。"}
                                    </div>
                                ) : (
                                    <div className="space-y-3">
                                        {[modelOption, modeOption, thoughtOption]
                                            .filter((option): option is AcpSessionConfigOption => Boolean(option))
                                            .map(renderAcpConfigSelect)}
                                        {otherOptions.length > 0 ? <Separator /> : null}
                                        {otherOptions.map(renderAcpConfigSelect)}
                                    </div>
                                )}
                            </div>

                            {acpSessionState?.session_id ? (
                                <>
                                    {acpSessionState.available_commands.length > 0 ? (
                                        <>
                                            <Separator />
                                            <div className="text-xs text-muted-foreground">
                                                可用命令：{acpSessionState.available_commands.length} 个，可在输入框输入 / 选择。
                                            </div>
                                        </>
                                    ) : null}
                                </>
                            ) : null}
                        </PopoverContent>
                    </Popover>
                </>
            );
        }, [
            acpMutationKey,
            unsupportedRestoreSession,
            acpSessionState,
            acpWorkingDirectory,
            combinedHeaderActions,
            configuredAgentKind,
            chooseClaudeMode,
            claudeMode,
            claudePlan,
            handleAcpConfigChange,
            isAcpAssistant,
            selectedAgentModel,
        ]);

        const sidebarTodos = useMemo<TodoItem[]>(() => {
            if (!isAcpAssistant) return todos;
            return (acpSessionState?.plan ?? []).map(entry => mapBackendTodo({ ...entry, active_form: "正在执行" }));
        }, [acpSessionState?.plan, isAcpAssistant, todos]);

        const syncSidebarWindow = useCallback(() => emit("sidebar-data-sync", {
            todos: sidebarTodos, artifacts, contextItems, conversationId,
        }), [sidebarTodos, artifacts, contextItems, conversationId]);

        useEffect(() => {
            const unlistenOpened = listen("sidebar-window-opened", () => {
                setSidebarWindowOpen(true);
                void syncSidebarWindow();
            });

            const unlistenClosed = listen("sidebar-window-closed", () => {
                setSidebarWindowOpen(false);
            });

            const unlistenReady = listen("sidebar-window-ready", syncSidebarWindow);

            return () => {
                unlistenOpened.then((f) => f());
                unlistenClosed.then((f) => f());
                unlistenReady.then((f) => f());
            };
        }, [syncSidebarWindow]);

        // Sync sidebar data to window when data changes (if window is open)
        useEffect(() => {
            if (sidebarWindowOpen) void syncSidebarWindow();
        }, [sidebarWindowOpen, syncSidebarWindow]);

        // 监听错误通知事件
        useEffect(() => {
            const unsubscribe = listen<{ conversation_id: number | null, error_message: string }>("conversation-window-error-notification", (event) => {
                if (event.payload.conversation_id != null && String(event.payload.conversation_id) !== conversationId) return;
                const { error_message: errorMessage } = event.payload;
                console.error("Received error notification:", errorMessage);

                // 重置AI响应状态
                setAiIsResponsing(false);

                // Error notification means the run stopped — drop any stuck shine border.
                clearShiningMessages();
            });

            return () => {
                if (unsubscribe) {
                    unsubscribe.then((f) => f());
                }
            };
        }, [conversationId, setAiIsResponsing, clearShiningMessages]);

        useEffect(() => {
            if (!inlineInteractionVisible) {
                return;
            }
            requestAnimationFrame(() => {
                smartScroll();
            });
        }, [inlineInteractionVisible, smartScroll]);

        // 移动端虚拟键盘适配：可视高度明显收缩视为键盘弹起，此时用户刚点了输入框，
        // 强制滚动到底部，保证最新消息与输入框可见
        useEffect(() => {
            if (!isMobile || typeof window === "undefined" || !window.visualViewport) {
                return;
            }
            const viewport = window.visualViewport;
            let lastHeight = viewport.height;
            const onResize = () => {
                const shrunk = lastHeight - viewport.height;
                lastHeight = viewport.height;
                if (shrunk > 150) {
                    requestAnimationFrame(() => smartScroll(false, "auto"));
                }
            };
            viewport.addEventListener("resize", onResize);
            return () => viewport.removeEventListener("resize", onResize);
        }, [isMobile, smartScroll]);

        const handleSelectTurn = useCallback((messageId: number) => {
            // 移动端首次跳转前记录原阅读位置，支持一键返回原位置（#256）
            if (isMobile && scrollContainerRef.current) {
                const currentTop = scrollContainerRef.current.scrollTop;
                setTurnJumpReturnOrigin((prev) =>
                    prev && prev.conversationId === conversationId
                        ? prev
                        : { conversationId, scrollTop: currentTop },
                );
            }
            // 先断开存活的 ResizeObserver + 抑制自动滚动，避免刚跳转就被抢回底部
            handleUserScrollIntent();
            // 轮次导航把提问顶到视口顶部，便于从这一轮开始往下读
            setPendingScrollAlign("start");
            setPendingScrollMessageId(messageId);
        }, [conversationId, handleUserScrollIntent, isMobile]);

        const handleReturnToTurnOrigin = useCallback(() => {
            const origin = turnJumpReturnOrigin;
            if (!origin || origin.conversationId !== conversationId) {
                setTurnJumpReturnOrigin(null);
                return;
            }
            handleUserScrollIntent();
            setPendingScrollMessageId(null);
            const container = scrollContainerRef.current;
            if (container) {
                container.scrollTo({ top: origin.scrollTop, behavior: "auto" });
            }
            setTurnJumpReturnOrigin(null);
        }, [conversationId, handleUserScrollIntent, turnJumpReturnOrigin]);

        // ============= 组件渲染 =============

        return (
            <ToolErrorContinueProvider value={continueOnToolErrorEnabled}>
                <div
                    ref={dropRef}
                    className="h-full min-h-0 relative flex bg-background"
                    data-aipp-slot="chat-conversation-root"
                >
                    {!isMobile && !isAsk && conversationId && (
                        <ConversationTurnRail
                            turns={userTurns}
                            scrollContainerRef={scrollContainerRef}
                            onSelect={handleSelectTurn}
                        />
                    )}
                    {isMobile && conversationId && (
                        <MobileTurnScrubber
                            turns={userTurns}
                            scrollContainerRef={scrollContainerRef}
                            onSelect={handleSelectTurn}
                        />
                    )}
                    {/* Main content area：min-h-0 防止嵌套 flex（如总管家）把滚动区撑破导致占位过高 */}
                    <div className="flex min-h-0 min-w-0 flex-1 flex-col" data-aipp-slot="chat-conversation-main"
                        data-theme-slot="chat-main" data-chat-empty={!visibleTranscript.length && !isLoadingShow}>
                        {isMobilePlatform && conversationId && <MobileRecoveryNotice conversationId={conversationId} />}
                        {/* 移动端不显示 ConversationHeader，因为顶部已有菜单栏；整会话导出对话框仍需挂载供顶栏入口调用 */}
                        {isMobile && conversationId ? (
                            <ConversationExportDialog
                                conversationId={conversationId}
                                externalOpen={exportDialogOpen}
                                onExternalOpenChange={setExportDialogOpen}
                                hideTrigger
                            />
                        ) : null}
                        {renderHeader ? renderHeader({ showWindowControls: headerShowsWindowControls }) : !isMobile && !hideHeader && (
                            <ConversationHeader
                                conversationId={viewConversationId}
                                conversation={conversation}
                                onEdit={openTitleEditDialog}
                                onDelete={handleDeleteConversationSuccess}
                                statsOpen={statsDialogOpen}
                                onStatsOpenChange={setStatsDialogOpen}
                                exportOpen={exportDialogOpen}
                                onExportOpenChange={setExportDialogOpen}
                                allowRename={allowRename && !!conversationId}
                                allowDelete={allowDelete && !!conversationId}
                                extraActions={acpHeaderActions}
                                showWindowControls={headerShowsWindowControls}
                            />
                        )}
                        {/* 没有会话（也没有正在新建的会话）时没有标题栏：Windows 窗口控制按钮浮在右上角、与标题栏同一中线 */}
                        {showWindowControls && !renderHeader && !isMobile && !viewConversationId
                            && <FloatingWindowControls centerY={WINDOW_HEADER_HEIGHT / 2} right={12} />}

                        <div
                            ref={scrollContainerRef}
                            onWheelCapture={handleUserScrollIntent}
                            onTouchMoveCapture={handleUserScrollIntent}
                            onScroll={event => {
                                const container = event.currentTarget;
                                if (!isLoadingShow && renderingConversationId === null && !container.closest('[hidden]')) readingPositions.current.set(conversationId, container.scrollHeight - container.scrollTop);
                                setShowBackToBottom(container.scrollHeight - container.scrollTop - container.clientHeight > 96);
                            }}
                            className={`conversation-scroll-transparent-track min-h-0 h-full flex-1 overflow-y-auto flex flex-col box-border gap-4 ${isAsk ? 'px-5 py-4' : isMobile ? 'p-3' : 'p-6'}`}
                            data-aipp-slot="chat-conversation-scroll"
                            {...dragRegionProps(!viewConversationId && framelessTitleBar)}
                            style={{ overflowAnchor: "none" }}
                        >
                            <ButlerResultsOnlyContext.Provider value={resultOnly}>
                            <ButlerQuoteJumpContext.Provider value={jumpToQuotedMessage}>
                            <ChatSelectionJumpContext.Provider value={handleJumpToSelection}>
                            <ChatSelectionComposerContext.Provider value={selectionReview.composerApi}>
                            <MessageDeletionProvider
                                conversationId={Number(conversationId)}
                                kind={conversation?.conversation_kind}
                                windowLabel={windowLabel}
                                assistantType={composerAssistantType}
                                readOnly={readOnly || conversation?.is_hidden_from_normal_chat_list === true}
                                busy={effectiveAiIsResponsing || hasActiveComposerSend || conversation?.id !== Number(conversationId)}
                            >
                            <ConversationContent
                                quickChat={isAsk}
                                butlerBubbleMotion={windowLabel === "butler_experiment"}
                                historyLoaded={!isLoadingShow && String(conversation?.id) === conversationId}
                                isMobile={isMobile}
                                conversationId={viewConversationId}
                                // MessageList props
                                allDisplayMessages={visibleTranscript}
                                resetHistory={resetHistory.rows}
                                streamingMessages={resultOnly ? EMPTY_STREAMS : streamingMessages}
                                shiningMessageIds={shiningMessageIds}
                                shiningMcpCallId={shiningMcpCallId}
                                reasoningExpandStates={reasoningExpandStates}
                                mcpToolCallStates={mcpToolCallStates}
                                agentActivities={isAsk ? EMPTY_ASK_ACTIVITIES : transcriptActivities}
                                generationGroups={messageGroupsData.generationGroups}
                                selectedVersions={messageGroupsData.selectedVersions}
                                getGenerationGroupControl={messageGroupsData.getGenerationGroupControl}
                                handleGenerationVersionChange={messageGroupsData.handleGenerationVersionChange}
                                onCodeRun={handleArtifact}
                                onMessageRegenerate={readOnly ? rejectReadOnlyAction : handleMessageRegenerate}
                                onMessageEdit={readOnly ? rejectReadOnlyAction : handleMessageEdit}
                                onMessageFork={typeArchived ? rejectReadOnlyAction : handleMessageFork}
                                onQueuedMessagePromote={readOnly || !effectiveAiIsResponsing ? undefined : handleQueuedMessagePromote}
                                onQueuedMessageSendNow={readOnly || effectiveAiIsResponsing ? undefined : handleQueuedMessageSendNow}
                                onQueuedMessageCancel={readOnly ? undefined : handleQueuedMessageCancel}
                                onToggleReasoningExpand={toggleReasoningExpand}
                                inlineInteractionItems={conversationId ? remainingInlineItems : undefined}
                                allowFeishuDebugResend={allowFeishuDebugResend}
                                renderMessageActions={renderMessageActionsWithQuote}
                                actionableAgentPlanMessageId={actionableAgentPlanMessageId}
                                agentPlanModeSwitching={planModeSwitching}
                                onContinueAgentPlan={readOnly ? undefined : handleContinueAgentPlan}
                                onApproveAgentPlan={readOnly ? undefined : handleApproveAgentPlan}
                                scrollContainerRef={scrollContainerRef}
                                pendingScrollMessageId={resetHistory.searching ? null : pendingScrollMessageId}
                                pendingScrollAlign={pendingScrollAlign}
                                clearPendingScrollMessageId={setPendingScrollMessageId}
                                setShiningMessageIds={setShiningMessageIds}
                                onScrollStateChange={syncScrollState}
                                smartScroll={smartScroll}
                                // NewChatComponent props
                                mobileAssistantTarget={mobileAssistantTarget}
                                selectedAssistant={selectedAssistant}
                                assistants={loadedAssistants}
                                setSelectedAssistant={setSelectedAssistant}
                                selectedModel={selectedAgentModel}
                                selectedEffort={selectedAgentEffort}
                                onAgentConfigChange={handleAgentConfigChange}
                                onInitialWorkspacesChange={setInitialWorkspaces}
                            />
                            </MessageDeletionProvider>
                            </ChatSelectionComposerContext.Provider>
                            </ChatSelectionJumpContext.Provider>
                            </ButlerQuoteJumpContext.Provider>
                            </ButlerResultsOnlyContext.Provider>
                            <div ref={messagesEndRef} data-aipp-slot="chat-messages-end-anchor" />
                        </div>

                        {resultOnly &&
                            <ButlerHeldToolCalls conversationId={Number(conversationId)} mcpToolCallStates={mcpToolCallStates}
                                floating={!isMobile} />}
                        {isDragging ? <FileDropArea onDragChange={setIsDragging} onFilesSelect={handleDropFiles} /> : null}

                        {(isMobile || isAsk) && (showBackToBottom || (turnJumpReturnOrigin?.conversationId === conversationId)) ? (
                            <div
                                className={isAsk ? "absolute bottom-10 left-1/2 z-10 -translate-x-1/2" : "flex shrink-0 flex-wrap items-center justify-center gap-2 px-3 py-1"}
                                data-aipp-slot="chat-mobile-scroll-controls"
                            >
                                {turnJumpReturnOrigin?.conversationId === conversationId ? (
                                    <div className="inline-flex items-center overflow-hidden rounded-full border border-border bg-secondary text-secondary-foreground shadow-sm">
                                        <button
                                            type="button"
                                            className="inline-flex min-h-11 items-center gap-1.5 pl-3 pr-2 text-xs font-medium active:bg-muted"
                                            data-aipp-slot="chat-mobile-turn-return-origin"
                                            onClick={handleReturnToTurnOrigin}
                                        >
                                            <Undo2 className="h-3.5 w-3.5" />
                                            返回原位置
                                        </button>
                                        <button
                                            type="button"
                                            aria-label="关闭返回原位置提示"
                                            className="inline-flex min-h-11 min-w-9 items-center justify-center pr-1 text-muted-foreground active:bg-muted"
                                            onClick={() => setTurnJumpReturnOrigin(null)}
                                        >
                                            <X className="h-3.5 w-3.5" />
                                        </button>
                                    </div>
                                ) : null}
                                {showBackToBottom ? (
                                    <Button
                                        type="button"
                                        variant="secondary"
                                        size="sm"
                                        className={isAsk ? "rounded-full shadow-sm" : "min-h-11 rounded-full px-3 text-xs"}
                                        data-aipp-slot="chat-mobile-back-to-bottom"
                                        onClick={() => {
                                            setTurnJumpReturnOrigin(null);
                                            smartScroll(true, "auto");
                                            setShowBackToBottom(false);
                                        }}
                                    >
                                        <ChevronDown className="mr-1 h-4 w-4" />
                                        回到底部
                                    </Button>
                                ) : null}
                            </div>
                        ) : null}
                        {typeArchived && <div className="flex items-center justify-center gap-3 p-3 text-sm text-muted-foreground">
                            助手切换类型后，这段聊天已归档。
                            <Button variant="outline" onClick={() => {
                                newChatAssistant.current = conversation?.assistant_id ?? null;
                                onChangeConversationId("");
                            }}>用当前助手开始新聊天</Button>
                        </div>}
                        {!readOnly && <InputArea
                            permissionConversationIds={Number(conversationId)}
                            ref={inputAreaRef}
                            inputText={inputText}
                            setInputText={setInputText}
                            fileInfoList={composerAttachments}
                            handleChooseFile={handleChooseFile}
                            handleCapturePhoto={isMobilePlatform ? handleCapturePhoto : undefined}
                            handleDeleteFile={handleDeleteFile}
                            handlePaste={handlePaste}
                            handleSend={(emptyPrompt, busyOverride) => {
                                void handleSendWithSelections(emptyPrompt, busyOverride);
                            }}
                            busySendBehavior={busySendBehavior}
                            aiIsResponsing={effectiveAiIsResponsing}
                            allowAttachmentOnlySend
                            placement={isAsk ? "top" : "bottom"}
                            isMobile={isMobile}
                            sidebarVisible={!isMobile && !hideSidebar && Boolean(viewConversationId)}
                            {...sendButtonSlots}
                            commandMode={windowLabel === "butler_experiment" ? "butler" : "chat"}
                            onContextCommand={async command => {
                                if (!conversationId) throw new Error("请先打开已有会话");
                                if (command === "compact" && isAgentConversation) {
                                    if (!manualCompactSupported) throw new Error("当前 Agent 未提供原生压缩命令");
                                    await handleCompactAgentContext();
                                    return;
                                }
                                await invoke("run_conversation_context_command", { conversationId: Number(conversationId), command });
                                toast.success(command === "reload" ? "已重新加载系统提示词、工具和 Skills" : "上下文已压缩");
                            }}
                            acpAvailableCommands={acpSessionState?.available_commands ?? []}
                            permissionControl={chatReview.control ?? (composerPermissionGroups.length > 0 && !isMobilePlatform ? (
                                // 与规划互不影响：规划中选的是方案确认后执行时的权限模式
                                <ComposerPermissionPill
                                    groups={composerPermissionGroups}
                                    planning={isPlanMode}
                                    switching={composerPermissionGroups.some(group => acpMutationKey === `config:${group.id}`)}
                                    disabled={Boolean(acpMutationKey) || (!isClaudeComposer && !agentAllowsConfigMutation(acpSessionState?.agent_capabilities))}
                                    onChange={handleComposerPermissionChange}
                                />
                            ) : undefined)}
                            planMode={isPlanMode}
                            planModeSwitching={planModeSwitching}
                            onPlanModeToggle={showPlanModeToggle
                                ? () => void setAgentPlanMode(!isPlanMode)
                                : undefined}
                            topChip={!isAsk && (recovery.chip || butlerQuote?.quote) ? <>
                                {recovery.chip}
                                {butlerQuote?.quote && <ButlerQuoteChip quote={butlerQuote.quote} onClear={clearButlerQuote} />}
                            </> : undefined}
                            selectionBar={selectionReview.selectionBar}
                            hasSelectionItems={selectionReview.hasSelectionItems}
                        />}
                        {selectionReview.overlays}
                        {renderFooter?.({
                            assistantId: activeAssistantId ?? -1,
                            assistantName: loadedConversation?.assistant_name ?? listedAssistant?.name,
                            messages: visibleTranscript,
                            turn: askTurn,
                            draftRecovery: recovery.chip,
                            calls: mcpToolCallStates,
                            activities: transcriptActivities,
                            streams: streamingMessages,
                            outcome: askOutcome,
                            hasDelivery: Boolean(remainingInlineItems?.length),
                            queue: queuedMessages,
                            promote: handleQueuedMessagePromote,
                            sendNow: handleQueuedMessageSendNow,
                            cancelQueued: handleQueuedMessageCancel,
                            running: effectiveAiIsResponsing || hasActiveComposerSend,
                            creating: !conversationId && hasActiveComposerSend,
                            regenerate: readOnly ? undefined : handleMessageRegenerate,
                        })}
                    </div>

                    {/* Right sidebar - only show on desktop when sidebar window is not open */}
                    {!isMobile && !hideSidebar && viewConversationId && !sidebarWindowOpen && (
                        <ChatSidebar
                            todos={sidebarTodos}
                            artifacts={artifacts}
                            contextItems={contextItems}
                            conversationId={viewConversationId}
                            pluginList={pluginList}
                            toggleRequestVersion={sidebarToggleRequestVersion}
                            focusedContextId={focusedContextId}
                            onExpandChange={handleSidebarExpandChange}
                            onOpenWindow={handleOpenSidebarWindow}
                            onArtifactClick={(artifact) => handleArtifact(artifact.language, artifact.code, artifactRunBinding(artifact))}
                            onPreviewFileClick={handlePreviewFileContextClick}
                            workspace={renderAgentWorkspacePanel(false)}
                            showWindowControls={showWindowControls}
                        />
                    )}

                    {isMobile && conversationId ? (
                        <Sheet open={mobileDetailsOpen} onOpenChange={setMobileDetailsOpen}>
                            <SheetContent
                                side="right"
                                className="w-full max-w-none gap-0 border-l-0 p-0 sm:max-w-none safe-top safe-bottom"
                                aria-describedby={undefined}
                                data-aipp-slot="chat-mobile-details-sheet"
                                hideCloseButton
                            >
                                <div className="flex min-h-14 items-center gap-1 border-b border-border px-2 py-1" data-aipp-slot="chat-mobile-details-header">
                                    <Button
                                        type="button"
                                        variant="ghost"
                                        size="icon"
                                        className="min-h-11 min-w-11"
                                        aria-label="关闭会话详情"
                                        onClick={() => setMobileDetailsOpen(false)}
                                    >
                                        <ChevronLeft className="h-5 w-5" />
                                    </Button>
                                    <SheetTitle className="min-w-0 flex-1 truncate px-2 text-base font-semibold">会话详情</SheetTitle>
                                    <Button
                                        type="button"
                                        variant="ghost"
                                        size="sm"
                                        className="min-h-11 px-3"
                                        onClick={() => {
                                            setMobileDetailsOpen(false);
                                            setExportDialogOpen(true);
                                        }}
                                    >
                                        导出对话
                                    </Button>
                                </div>
                                <div ref={detailsScrollRef} className="min-h-0 flex-1 overflow-y-auto">
                                    <ChatSidebarContent
                                        mobile
                                        workspace={renderAgentWorkspacePanel(true)}
                                        restoreState={detailsRestoreState}
                                        todos={sidebarTodos}
                                        artifacts={artifacts}
                                        contextItems={contextItems}
                                        pluginList={pluginList}
                                        conversationId={conversationId}
                                        focusedContextId={focusedContextId}
                                        onArtifactClick={(artifact) => {
                                            if (mobilePlatform) suspendDetails("artifact");
                                            else setMobileDetailsOpen(false);
                                            handleArtifact(artifact.language, artifact.code, artifactRunBinding(artifact));
                                        }}
                                        onPreviewFileClick={(item) => {
                                            if (mobilePlatform) suspendDetails("context");
                                            else setMobileDetailsOpen(false);
                                            handlePreviewFileContextClick(item);
                                        }}
                                    />
                                </div>
                            </SheetContent>
                        </Sheet>
                    ) : null}

                    <ConversationTitleEditDialog
                        isOpen={titleEditDialogIsOpen}
                        conversationId={conversation?.id || 0}
                        initialTitle={conversation?.name || ""}
                        onClose={closeTitleEditDialog}
                    />

                    <MessageEditDialog
                        isOpen={editDialogIsOpen}
                        initialContent={visibleText(editingMessage?.content || "")}
                        messageType={editingMessage?.message_type || ""}
                        onClose={closeEditDialog}
                        onSave={handleEditSave}
                        onSaveAndRegenerate={handleEditSaveAndRegenerate}
                    />

                    {(isLoadingShow || renderingConversationId === conversationId) && !composerRows.some(row => row.conversation_id === Number(conversationId)) ? (
                        <div
                            className="bg-background/95 inset-0 absolute z-20 flex items-center justify-center gap-2 rounded-xl"
                            data-aipp-slot="chat-loading-overlay"
                            role="status"
                            aria-live="polite"
                        >
                            <div className="loading-icon"></div>
                            <div className="text-primary text-base font-medium">
                                {isLoadingShow ? "正在读取对话…" : "正在排版消息…"}
                            </div>
                        </div>
                    ) : null}
                </div>
            </ToolErrorContinueProvider>
        );
    }
);

export default ConversationUI;
