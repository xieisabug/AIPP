import {
    useCallback,
    useEffect,
    useMemo,
    useRef,
    useState,
    memo,
    type MouseEvent as ReactMouseEvent,
    type PointerEvent as ReactPointerEvent,
    type TouchEvent as ReactTouchEvent,
} from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import { listen } from "@tauri-apps/api/event";
import { CircleCheckBig, EllipsisVertical, Loader2, Trash2 } from "lucide-react";
import ConversationTitleEditDialog from "./ConversationTitleEditDialog";
import useConversationManager from "../hooks/useConversationManager";
import { useConversationListStatus } from "../hooks/useConversationListStatus";
import { Conversation, ConversationListItemStatus } from "../data/Conversation";
import { useAntiLeakage } from "../contexts/AntiLeakageContext";
import { maskTitle } from "../utils/antiLeakage";
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuTrigger,
} from "./ui/dropdown-menu";
import { Button } from "./ui/button";
import ConfirmDialog from "./ConfirmDialog";
import ButlerAvatar from "./butler/ButlerAvatar";
import { ConversationDraftPreview } from "./conversation/ConversationDraftPreview";
import { appearanceKey, defaultAppearance, parseAppearance, type ButlerAppearance } from "./butler/butlerAppearance";
import { useFeatureConfig } from "@/hooks/feature/useFeatureConfig";
import { useIsMobilePlatform } from "../hooks/use-platform";
import { useIsMobile } from "../hooks/use-mobile";
import { triggerHaptic } from "@/utils/haptics";
import {
    invalidateConversationSnapshot,
    prefetchConversation,
} from "@/services/conversationSnapshotCache";

const LONG_PRESS_DELAY_MS = 500;
/** 触屏点按菜单外部后，等待这一下合成 click 的最长时间。 */
const TAP_OUTSIDE_CLICK_WINDOW_MS = 800;
const LONG_PRESS_MOVE_TOLERANCE_PX = 10;
const SWIPE_DELETE_WIDTH_PX = 80;
const SWIPE_EDGE_GUARD_PX = 24;
/** 与前景行 transition-transform duration-200 对齐，略长一点，确保回弹动画结束后再隐藏删除层。 */
const SWIPE_SETTLE_MS = 250;
const UNDO_DELETE_DELAY_MS = 5000;

export function isConversationRunningStatus(status: ConversationListItemStatus): boolean {
    return status === "responding" || status === "pending_approval";
}

/**
 * 触屏长按（≈500ms）打开会话菜单；手指移动超过 10px、抬起或系统接管滚动（pointercancel）即取消。
 * 长按触发后吞掉随后的 click，避免同时切换会话。
 */
function useLongPress(enabled: boolean, onLongPress: () => void) {
    const timerRef = useRef<number | null>(null);
    const startRef = useRef<{ x: number; y: number } | null>(null);
    const firedRef = useRef(false);

    const cancel = useCallback(() => {
        if (timerRef.current !== null) {
            window.clearTimeout(timerRef.current);
            timerRef.current = null;
        }
        startRef.current = null;
    }, []);

    useEffect(() => cancel, [cancel]);

    const onPointerDown = useCallback((event: ReactPointerEvent) => {
        firedRef.current = false;
        if (!enabled || event.pointerType === "mouse") return;
        cancel();
        startRef.current = { x: event.clientX, y: event.clientY };
        timerRef.current = window.setTimeout(() => {
            timerRef.current = null;
            startRef.current = null;
            firedRef.current = true;
            triggerHaptic("long_press");
            onLongPress();
        }, LONG_PRESS_DELAY_MS);
    }, [cancel, enabled, onLongPress]);

    const onPointerMove = useCallback((event: ReactPointerEvent) => {
        const start = startRef.current;
        if (!start) return;
        if (Math.hypot(event.clientX - start.x, event.clientY - start.y) > LONG_PRESS_MOVE_TOLERANCE_PX) {
            cancel();
        }
    }, [cancel]);

    /** 返回 true 表示本次 click 来自长按，调用方应忽略。 */
    const consumeClick = useCallback(() => {
        const fired = firedRef.current;
        firedRef.current = false;
        return fired;
    }, []);

    return {
        cancel,
        handlers: enabled
            ? {
                onPointerDown,
                onPointerMove,
                onPointerUp: cancel,
                onPointerCancel: cancel,
                onPointerLeave: cancel,
                onContextMenu: (event: ReactMouseEvent) => event.preventDefault(),
            }
            : { onPointerDown },
        consumeClick,
    };
}

/**
 * 触屏点按菜单外部时只关闭菜单。
 * Radix 在 pointerdown 就关闭菜单并恢复页面点击，而触屏的 click 在抬手后才按落点合成，
 * 会落到手指下的会话上直接打开它。这里在捕获阶段吞掉这一次 click；
 * 如果这一下其实是滚动（不产生 click），下一次按下或超时即撤销，不影响后续点按。
 */
function swallowNextTapClick() {
    const cleanup = () => {
        document.removeEventListener("click", swallow, true);
        document.removeEventListener("pointerdown", cleanup, true);
        window.clearTimeout(timer);
    };
    const swallow = (event: MouseEvent) => {
        event.preventDefault();
        event.stopPropagation();
        cleanup();
    };
    document.addEventListener("click", swallow, true);
    document.addEventListener("pointerdown", cleanup, true);
    const timer = window.setTimeout(cleanup, TAP_OUTSIDE_CLICK_WINDOW_MS);
}

interface ConversationItemProps {
    appearance?: ButlerAppearance;
    conversation: Conversation;
    isSelected: boolean;
    status: ConversationListItemStatus;
    swipeEnabled: boolean;
    isSwipeOpen: boolean;
    onSwipeOpenChange: (id: number | null) => void;
    onSelect: (id: string) => void;
    onOpenTitleEdit: (id: number, title: string) => void;
    onOpenDelete: (id: string, name: string, status: ConversationListItemStatus) => void;
    onSwipeDelete: (id: string, name: string, status: ConversationListItemStatus) => void;
}

const ConversationItem = memo(function ConversationItem({
    conversation,
    appearance,
    isSelected,
    status,
    swipeEnabled,
    isSwipeOpen,
    onSwipeOpenChange,
    onSelect,
    onOpenTitleEdit,
    onOpenDelete,
    onSwipeDelete,
}: ConversationItemProps) {
    const { enabled: antiLeakageEnabled, isRevealed } = useAntiLeakage();
    const isMobilePlatform = useIsMobilePlatform();
    const touchMenuEnabled = isMobilePlatform || swipeEnabled;
    const [menuOpen, setMenuOpen] = useState(false);
    const [dragOffset, setDragOffset] = useState<number | null>(null);
    const swipeStartRef = useRef<{
        x: number;
        y: number;
        baseOffset: number;
        locked: "horizontal" | "vertical" | null;
    } | null>(null);
    const suppressNextClickRef = useRef(false);
    const menuTriggerTouchRef = useRef(false);
    const hoverPrefetchTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
    useEffect(() => () => {
        if (hoverPrefetchTimerRef.current !== null) {
            clearTimeout(hoverPrefetchTimerRef.current);
            hoverPrefetchTimerRef.current = null;
        }
    }, []);

    const openMenu = useCallback(() => {
        onSwipeOpenChange(null);
        setMenuOpen(true);
    }, [onSwipeOpenChange]);
    const longPress = useLongPress(touchMenuEnabled, openMenu);

    const activeOffset = dragOffset ?? (isSwipeOpen ? -SWIPE_DELETE_WIDTH_PX : 0);
    // 删除层只在拖动、展开和回弹过程中绘制：完全收起时即使前景行不透明，
    // 行边缘/圆角的抗锯齿仍会混入底下的红色，露出一圈细边。
    const [deleteLayerLingering, setDeleteLayerLingering] = useState(false);
    useEffect(() => {
        if (activeOffset < 0) {
            setDeleteLayerLingering(true);
            return;
        }
        const timer = window.setTimeout(() => setDeleteLayerLingering(false), SWIPE_SETTLE_MS);
        return () => window.clearTimeout(timer);
    }, [activeOffset]);
    const deleteLayerVisible = activeOffset < 0 || deleteLayerLingering;

    const handleTouchStart = useCallback(
        (event: ReactTouchEvent<HTMLLIElement>) => {
            // 每次新手势重置：上一次横滑若没有产生 click，标记不能残留去吞掉这次点按。
            suppressNextClickRef.current = false;
            if (!swipeEnabled || event.touches.length !== 1) return;
            const touch = event.touches[0];
            // Avoid Android 10+ edge back gesture zone (~20dp).
            if (touch.clientX < SWIPE_EDGE_GUARD_PX) {
                swipeStartRef.current = null;
                return;
            }
            swipeStartRef.current = {
                x: touch.clientX,
                y: touch.clientY,
                baseOffset: isSwipeOpen ? -SWIPE_DELETE_WIDTH_PX : 0,
                locked: null,
            };
        },
        [isSwipeOpen, swipeEnabled],
    );

    const handleTouchMove = useCallback(
        (event: ReactTouchEvent<HTMLLIElement>) => {
            const state = swipeStartRef.current;
            if (!swipeEnabled || !state || event.touches.length !== 1) return;
            const touch = event.touches[0];
            const dx = touch.clientX - state.x;
            const dy = touch.clientY - state.y;

            if (state.locked === null) {
                if (Math.abs(dy) > 10 && Math.abs(dy) >= Math.abs(dx)) {
                    state.locked = "vertical";
                    return;
                }
                if (Math.abs(dx) > 12 && Math.abs(dx) > Math.abs(dy) * 1.4) {
                    state.locked = "horizontal";
                    longPress.cancel();
                } else {
                    return;
                }
            }

            if (state.locked !== "horizontal") return;
            const raw = state.baseOffset + dx;
            const clamped = Math.max(-SWIPE_DELETE_WIDTH_PX, Math.min(0, raw));
            setDragOffset(clamped);
            suppressNextClickRef.current = true;
        },
        [longPress, swipeEnabled],
    );

    const handleTouchEnd = useCallback(() => {
        const state = swipeStartRef.current;
        swipeStartRef.current = null;
        if (!state || state.locked !== "horizontal") {
            setDragOffset(null);
            return;
        }
        const finalOffset = dragOffset ?? state.baseOffset;
        setDragOffset(null);
        if (finalOffset <= -SWIPE_DELETE_WIDTH_PX / 2) {
            onSwipeOpenChange(conversation.id);
        } else {
            onSwipeOpenChange(null);
        }
    }, [conversation.id, dragOffset, onSwipeOpenChange]);

    // 判断是否需要脱敏
    const shouldMask = antiLeakageEnabled && !isRevealed;
    const displayName = shouldMask ? maskTitle(conversation.name) : conversation.name;
    const displayAssistantName = shouldMask ? maskTitle(conversation.assistant_name) : conversation.assistant_name;

    return (
        <li
            className="relative mb-2 overflow-hidden rounded-xl"
            data-aipp-slot="chat-conversation-list-item"
            data-status={status}
            data-swipe-open={isSwipeOpen ? "true" : "false"}
            onTouchStart={handleTouchStart}
            onTouchMove={handleTouchMove}
            onTouchEnd={handleTouchEnd}
            onTouchCancel={handleTouchEnd}
        >
            {swipeEnabled && deleteLayerVisible ? (
                <div
                    className="absolute inset-y-0 right-0 flex items-stretch"
                    style={{ width: SWIPE_DELETE_WIDTH_PX }}
                    aria-hidden={!isSwipeOpen && activeOffset === 0}
                >
                    <button
                        type="button"
                        tabIndex={isSwipeOpen ? 0 : -1}
                        aria-label={`删除对话 ${displayName}`}
                        data-aipp-slot="chat-conversation-item-swipe-delete"
                        className="flex h-full w-full flex-col items-center justify-center gap-0.5 bg-destructive text-xs font-medium text-destructive-foreground active:opacity-90"
                        onClick={(e) => {
                            e.stopPropagation();
                            onSwipeOpenChange(null);
                            onSwipeDelete(conversation.id.toString(), conversation.name, status);
                        }}
                    >
                        <Trash2 className="h-4 w-4" />
                        <span>删除</span>
                    </button>
                </div>
            ) : null}

            <div
                className={`group h-16 w-full mx-0 text-sm border-0 rounded-xl cursor-pointer select-none flex flex-col justify-center p-3 box-border relative ${dragOffset === null ? "transition-transform duration-200" : ""} ${isSelected ? "font-bold text-primary bg-primary-foreground" : `${swipeEnabled ? "bg-background" : "bg-transparent"} hover:bg-muted hover:translate-x-0.5`}`}
                style={swipeEnabled ? { transform: `translateX(${activeOffset}px)` } : undefined}
                data-aipp-slot="chat-conversation-item-row"
                {...longPress.handlers}
                onPointerDown={(event) => {
                    if (hoverPrefetchTimerRef.current !== null) {
                        clearTimeout(hoverPrefetchTimerRef.current);
                        hoverPrefetchTimerRef.current = null;
                    }
                    if (!isSelected) prefetchConversation(conversation.id);
                    longPress.handlers.onPointerDown?.(event);
                }}
                onContextMenu={(event) => {
                    event.preventDefault();
                    event.stopPropagation();
                    openMenu();
                }}
                onPointerEnter={() => {
                    if (isSelected) return;
                    if (hoverPrefetchTimerRef.current !== null) {
                        clearTimeout(hoverPrefetchTimerRef.current);
                    }
                    hoverPrefetchTimerRef.current = setTimeout(() => {
                        hoverPrefetchTimerRef.current = null;
                        prefetchConversation(conversation.id);
                    }, 200);
                }}
                onPointerLeave={() => {
                    if (hoverPrefetchTimerRef.current !== null) {
                        clearTimeout(hoverPrefetchTimerRef.current);
                        hoverPrefetchTimerRef.current = null;
                    }
                }}
                onClick={() => {
                    if (suppressNextClickRef.current) {
                        suppressNextClickRef.current = false;
                        return;
                    }
                    if (longPress.consumeClick()) return;
                    if (isSwipeOpen) {
                        onSwipeOpenChange(null);
                        return;
                    }
                    onSelect(conversation.id.toString());
                }}
            >
                <div className="overflow-hidden text-ellipsis whitespace-nowrap font-medium" data-aipp-slot="chat-conversation-item-title">
                    {displayName}
                </div>
                <div className="flex min-h-[18px] min-w-0 items-center gap-1.5 pr-8 text-xs text-muted-foreground" data-aipp-slot="chat-conversation-item-subtitle">
                    <ConversationDraftPreview draftKey={String(conversation.id)}>
                        <ButlerAvatar id={conversation.assistant_id ?? 0} size={18} appearance={appearance ?? defaultAppearance}
                            animated={status === "pending_approval"} state={status === "pending_approval" ? "alerting" : undefined} />
                        <span className="truncate">{displayAssistantName}</span>
                    </ConversationDraftPreview>
                </div>

                <div className="absolute right-2 top-1/2 size-9 -translate-y-1/2">
                    {status === "pending_approval" && (
                        <div
                            className="pointer-events-none absolute inset-0 flex items-center justify-center group-hover:hidden"
                            data-aipp-slot="chat-conversation-item-status-pending-approval"
                            title="等待审批"
                        >
                            <span aria-label="待审批" className="size-2 rounded-full bg-amber-500" />
                        </div>
                    )}
                    {status === "responding" && (
                        <div
                            className="pointer-events-none absolute inset-0 flex items-center justify-center group-hover:hidden"
                            data-aipp-slot="chat-conversation-item-status-responding"
                        >
                            <Loader2 className="h-4 w-4 animate-spin text-muted-foreground" />
                        </div>
                    )}
                    {status === "completed_unread" && (
                        <div
                            className="pointer-events-none absolute inset-0 flex items-center justify-center group-hover:hidden"
                            data-aipp-slot="chat-conversation-item-status-completed-unread"
                        >
                            <CircleCheckBig className="h-4 w-4 text-muted-foreground" />
                        </div>
                    )}

                    <DropdownMenu open={menuOpen} onOpenChange={setMenuOpen}>
                        <DropdownMenuTrigger asChild>
                            <Button
                                variant="link"
                                size="icon"
                                className="invisible absolute inset-0 h-9 w-9 p-0 group-hover:visible focus-visible:visible data-[state=open]:visible transition-opacity duration-200"
                                aria-label="会话操作"
                                data-aipp-slot="chat-conversation-item-menu-trigger"
                                onPointerDown={(e) => {
                                    // Radix 在 pointerdown 就打开菜单；触屏上手指按在按钮上开始横滑时会误开。
                                    // 非鼠标指针阻止 Radix 默认打开，改为抬起后的 click 再打开。
                                    menuTriggerTouchRef.current = e.pointerType !== "mouse";
                                    if (menuTriggerTouchRef.current) e.preventDefault();
                                }}
                                onClick={(e) => {
                                    // 避免点击菜单按钮时触发列表项选择
                                    e.stopPropagation();
                                    const fromTouch = menuTriggerTouchRef.current;
                                    menuTriggerTouchRef.current = false;
                                    // 鼠标已在 pointerdown 打开；键盘由 Radix onKeyDown 处理。
                                    if (!fromTouch) return;
                                    // 本次手势是横滑，或已由长按打开：不再切换菜单。
                                    if (suppressNextClickRef.current) {
                                        suppressNextClickRef.current = false;
                                        return;
                                    }
                                    if (longPress.consumeClick()) return;
                                    openMenu();
                                }}
                            >
                                <EllipsisVertical className="h-4 w-4 text-icon" />
                            </Button>
                        </DropdownMenuTrigger>
                        <DropdownMenuContent
                            data-aipp-slot="chat-conversation-item-menu"
                            onPointerDownOutside={(event) => {
                                if (event.detail.originalEvent.pointerType !== "mouse") swallowNextTapClick();
                            }}
                            onClick={(e) => {
                                // 阻止菜单内部点击冒泡到列表项
                                e.stopPropagation();
                            }}
                        >
                            <DropdownMenuItem
                                className={touchMenuEnabled ? "min-h-11 px-3 text-sm" : undefined}
                                data-aipp-slot="chat-conversation-item-menu-edit"
                                onClick={(e) => {
                                    e.stopPropagation();
                                    onOpenTitleEdit(conversation.id, conversation.name);
                                }}
                            >
                                修改标题
                            </DropdownMenuItem>
                            <DropdownMenuItem
                                className={touchMenuEnabled ? "min-h-11 px-3 text-sm text-destructive focus:text-destructive" : undefined}
                                data-aipp-slot="chat-conversation-item-menu-delete"
                                onClick={(e) => {
                                    e.stopPropagation();
                                    onOpenDelete(
                                        conversation.id.toString(),
                                        conversation.name,
                                        status,
                                    );
                                }}
                            >
                                删除
                            </DropdownMenuItem>
                        </DropdownMenuContent>
                    </DropdownMenu>
                </div>
            </div>
        </li>
    );
});

interface PendingUndoDelete {
    id: string;
    name: string;
    wasSelected: boolean;
    timerId: number;
    toastId: string | number;
}

interface ConversationListProps {
    onSelectConversation: (conversation: string) => void;
    conversationId: string;
}

const ConversationList = memo(function ConversationList({
    onSelectConversation,
    conversationId,
}: ConversationListProps) {
    const { getItemStatus } = useConversationListStatus(conversationId);
    const { featureConfig } = useFeatureConfig();
    const isMobilePlatform = useIsMobilePlatform();
    const isNarrow = useIsMobile();
    const swipeEnabled = isMobilePlatform || isNarrow;
    const [conversations, setConversations] = useState<Array<Conversation>>([]);
    const [swipedConversationId, setSwipedConversationId] = useState<number | null>(null);
    const [pendingDeleteIds, setPendingDeleteIds] = useState<Set<string>>(() => new Set());
    const pendingUndoRef = useRef<Map<string, PendingUndoDelete>>(new Map());

    const [isLoading, setIsLoading] = useState(false);
    const [hasMoreData, setHasMoreData] = useState(true);
    const [isLoadingMore, setIsLoadingMore] = useState(false);
    const scrollContainerRef = useRef<HTMLDivElement>(null);
    const { deleteConversation, listConversations } = useConversationManager();

    const pageCountRef = useRef(1);
    const refreshList = useDataRefresh({
        events: ["conversation_data_changed", "conversation_created", "conversation_deleted"],
        identity: conversationId,
        initial: true,
        refresh: async (isCurrent) => {
            setIsLoading((value) => conversations.length === 0 ? true : value);
            try {
                const pageCount = pageCountRef.current;
                const rows = await listConversations(1, pageCount * 100);
                if (!isCurrent()) return;
                // A selected conversation can lie outside the loaded range.
                if (conversationId && !rows.some((row) => String(row.id) === conversationId)) {
                    const exists = await invoke<boolean>("conversation_exists", { conversationId: +conversationId });
                    if (!isCurrent()) return;
                    if (!exists) onSelectConversation(rows[0]?.id.toString() ?? "");
                }
                const editing = editingDialogStateRef.current;
                if (editing.isOpen) {
                    const updated = rows.find((row) => row.id === editing.id);
                    if (updated) setEditingConversationTitle(updated.name);
                }
                setConversations(rows);
                setHasMoreData(rows.length === pageCount * 100);
            } finally {
                if (isCurrent()) { setIsLoading(false); setIsLoadingMore(false); }
            }
        },
        onError: (error) => {
            setIsLoading(false);
            setIsLoadingMore(false);
            toast.error(`刷新聊天列表失败: ${String(error)}`);
        },
    });

    const visibleConversations = useMemo(
        () =>
            pendingDeleteIds.size === 0
                ? conversations
                : conversations.filter((item) => !pendingDeleteIds.has(String(item.id))),
        [conversations, pendingDeleteIds],
    );

    const commitPendingDelete = useCallback(
        (id: string) => {
            const entry = pendingUndoRef.current.get(id);
            if (!entry) return;
            window.clearTimeout(entry.timerId);
            pendingUndoRef.current.delete(id);
            toast.dismiss(entry.toastId);
            void deleteConversation(id, {
                onSuccess: () => {
                    setPendingDeleteIds((prev) => {
                        if (!prev.has(id)) return prev;
                        const next = new Set(prev);
                        next.delete(id);
                        return next;
                    });
                    refreshList();
                },
                onError: (error) => {
                    setPendingDeleteIds((prev) => {
                        const next = new Set(prev);
                        next.delete(id);
                        return next;
                    });
                    if (entry.wasSelected) {
                        onSelectConversation(id);
                    }
                    toast.error(`删除对话 "${entry.name}" 失败，已恢复：${String(error)}`);
                },
            });
        },
        [deleteConversation, onSelectConversation, refreshList],
    );

    const undoPendingDelete = useCallback(
        (id: string) => {
            const entry = pendingUndoRef.current.get(id);
            if (!entry) return;
            window.clearTimeout(entry.timerId);
            pendingUndoRef.current.delete(id);
            toast.dismiss(entry.toastId);
            setPendingDeleteIds((prev) => {
                if (!prev.has(id)) return prev;
                const next = new Set(prev);
                next.delete(id);
                return next;
            });
            if (entry.wasSelected) {
                onSelectConversation(id);
            }
            toast.success(`已撤销删除 "${entry.name}"`);
        },
        [onSelectConversation],
    );

    // Flush any uncommitted undo-deletes on unmount so user intent is not silently dropped.
    useEffect(() => {
        return () => {
            const ids = Array.from(pendingUndoRef.current.keys());
            for (const id of ids) {
                const entry = pendingUndoRef.current.get(id);
                if (!entry) continue;
                window.clearTimeout(entry.timerId);
                pendingUndoRef.current.delete(id);
                void deleteConversation(id);
            }
        };
    }, [deleteConversation]);

    // Reload the loaded prefix instead of appending pages fetched against an old ordering.
    const loadNextPage = useCallback(() => {
        if (isLoadingMore || isLoading || !hasMoreData) return;
        setIsLoadingMore(true);
        pageCountRef.current += 1;
        refreshList();
    }, [hasMoreData, isLoading, isLoadingMore, refreshList]);

    // 滚动监听，检测是否滚动到最后10%并收起已展开的左滑项
    useEffect(() => {
        const container = scrollContainerRef.current;
        if (!container) return;

        const handleScroll = () => {
            setSwipedConversationId((current) => (current === null ? null : null));
            const { scrollTop, scrollHeight, clientHeight } = container;
            const scrollPercentage = (scrollTop + clientHeight) / scrollHeight;

            // 当滚动到最后10%时加载下一页
            if (scrollPercentage >= 0.9 && hasMoreData && !isLoadingMore) {
                loadNextPage();
            }
        };

        container.addEventListener("scroll", handleScroll);
        return () => container.removeEventListener("scroll", handleScroll);
    }, [hasMoreData, isLoadingMore, loadNextPage]);

    // Warm up the top 5 most recent conversations on idle so clicking any recent chat is instant.
    useEffect(() => {
        if (conversations.length === 0) return;
        const activeId = Number(conversationId || 0);
        const candidates = conversations
            .filter((item) => item.id > 0 && item.id !== activeId)
            .slice(0, 5)
            .map((item) => item.id);
        if (candidates.length === 0) return;
        let cancelled = false;
        let index = 0;
        let idleId: number | null = null;
        let timerId: ReturnType<typeof setTimeout> | null = null;
        const pump = () => {
            if (cancelled || index >= candidates.length) return;
            prefetchConversation(candidates[index++]);
            if (index < candidates.length) {
                timerId = setTimeout(scheduleNext, 120);
            }
        };
        const scheduleNext = () => {
            if (cancelled) return;
            if (typeof window.requestIdleCallback === "function") {
                idleId = window.requestIdleCallback(pump, { timeout: 1500 });
            } else {
                timerId = setTimeout(pump, 120);
            }
        };
        timerId = setTimeout(scheduleNext, 300);
        return () => {
            cancelled = true;
            if (idleId !== null && typeof window.cancelIdleCallback === "function") {
                window.cancelIdleCallback(idleId);
            }
            if (timerId !== null) clearTimeout(timerId);
        };
    }, [conversations.length > 0 ? conversations[0]?.id : 0]);

    const [titleEditDialogIsOpen, setTitleEditDialogIsOpen] =
        useState<boolean>(false);
    const [editingConversationId, setEditingConversationId] =
        useState<number>(0);
    const [editingConversationTitle, setEditingConversationTitle] =
        useState<string>("");
    const editingDialogStateRef = useRef({ id: 0, isOpen: false });

    useEffect(() => {
        editingDialogStateRef.current = {
            id: editingConversationId,
            isOpen: titleEditDialogIsOpen,
        };
    }, [editingConversationId, titleEditDialogIsOpen]);

    const openTitleEditDialog = useCallback((id: number, title: string) => {
        setSwipedConversationId(null);
        setEditingConversationId(id);
        setEditingConversationTitle(title || "");
        setTitleEditDialogIsOpen(true);
    }, []);

    const closeTitleEditDialog = useCallback(() => {
        setTitleEditDialogIsOpen(false);
        setEditingConversationId(0);
        setEditingConversationTitle("");
    }, []);

    // 监听标题变化事件
    useEffect(() => {
        let unlisten: (() => void) | undefined;

        const setupListener = async () => {
            unlisten = await listen("title_change", (event) => {
                const [conversationIdFromEvent, title] = event.payload as [
                    number,
                    string,
                ];
                invalidateConversationSnapshot(conversationIdFromEvent);

                setConversations((prev) => {
                    const index = prev.findIndex(
                        (conversation) =>
                            conversation.id === conversationIdFromEvent,
                    );
                    if (index === -1) return prev;

                    const updated = [...prev];
                    updated[index] = {
                        ...updated[index],
                        name: title,
                    };
                    return updated;
                });

                const { id, isOpen } = editingDialogStateRef.current;
                if (isOpen && id === conversationIdFromEvent) {
                    setEditingConversationTitle(title);
                }
            });
        };

        setupListener();

        return () => {
            if (unlisten) {
                unlisten();
            }
        };
    }, []);

    const [deleteDialogIsOpen, setDeleteDialogIsOpen] =
        useState<boolean>(false);
    const [deleteConversationId, setDeleteConversationId] =
        useState<string>("");
    const [deleteConversationName, setDeleteConversationName] =
        useState<string>("");
    const [deleteConversationRunning, setDeleteConversationRunning] =
        useState<boolean>(false);

    const openDeleteDialog = useCallback(
        (id: string, name: string, status: ConversationListItemStatus) => {
            setSwipedConversationId(null);
            setDeleteConversationId(id);
            setDeleteConversationName(name);
            setDeleteConversationRunning(isConversationRunningStatus(status));
            setDeleteDialogIsOpen(true);
        },
        [],
    );
    const closeDeleteDialog = useCallback(() => {
        setDeleteDialogIsOpen(false);
        setDeleteConversationId("");
        setDeleteConversationName("");
        setDeleteConversationRunning(false);
    }, []);

    const handleSwipeDelete = useCallback(
        (id: string, name: string, status: ConversationListItemStatus) => {
            // 运行中或等待审批的会话禁止静默删除，必须显式二次确认（#258）
            if (isConversationRunningStatus(status)) {
                triggerHaptic("reject");
                openDeleteDialog(id, name, status);
                return;
            }
            triggerHaptic("delete");

            // 若已有待提交的删除，先结算它
            for (const existingId of Array.from(pendingUndoRef.current.keys())) {
                if (existingId !== id) {
                    commitPendingDelete(existingId);
                }
            }
            if (pendingUndoRef.current.has(id)) return;

            const wasSelected = conversationId === id;
            setPendingDeleteIds((prev) => {
                const next = new Set(prev);
                next.add(id);
                return next;
            });
            if (wasSelected) {
                const fallback = conversations.find(
                    (item) => String(item.id) !== id && !pendingDeleteIds.has(String(item.id)),
                );
                onSelectConversation(fallback ? String(fallback.id) : "");
            }

            const toastId = toast(`已删除对话 "${name}"`, {
                duration: UNDO_DELETE_DELAY_MS,
                action: {
                    label: "撤销",
                    onClick: () => undoPendingDelete(id),
                },
            });
            const timerId = window.setTimeout(() => {
                commitPendingDelete(id);
            }, UNDO_DELETE_DELAY_MS);
            pendingUndoRef.current.set(id, {
                id,
                name,
                wasSelected,
                timerId,
                toastId,
            });
        },
        [
            commitPendingDelete,
            conversationId,
            conversations,
            onSelectConversation,
            openDeleteDialog,
            pendingDeleteIds,
            undoPendingDelete,
        ],
    );

    const handleSelectItem = useCallback(
        (id: string) => {
            setSwipedConversationId(null);
            onSelectConversation(id);
        },
        [onSelectConversation],
    );

    return (
        <div
            className="flex-1 overflow-y-auto overflow-x-hidden px-3 bg-background"
            ref={scrollContainerRef}
            data-aipp-slot="chat-conversation-list"
            onClick={() => {
                if (swipedConversationId !== null) setSwipedConversationId(null);
            }}
        >
            <ul className="list-none p-0 m-0" data-aipp-slot="chat-conversation-list-items">
                {visibleConversations.map((conversation) => (
                    <ConversationItem
                        key={conversation.id}
                        conversation={conversation}
                        appearance={parseAppearance(featureConfig.get("butler_appearance")?.get(appearanceKey(conversation.assistant_id ?? 0)))}
                        isSelected={conversationId === conversation.id.toString()}
                        status={getItemStatus(conversation.id)}
                        swipeEnabled={swipeEnabled}
                        isSwipeOpen={swipedConversationId === conversation.id}
                        onSwipeOpenChange={setSwipedConversationId}
                        onSelect={handleSelectItem}
                        onOpenTitleEdit={openTitleEditDialog}
                        onOpenDelete={openDeleteDialog}
                        onSwipeDelete={handleSwipeDelete}
                    />
                ))}
            </ul>

            {/* 加载指示器 */}
            {isLoading && visibleConversations.length === 0 && (
                <div className="flex justify-center items-center py-8" data-aipp-slot="chat-conversation-list-loading">
                    <div className="text-sm text-muted-foreground">加载中...</div>
                </div>
            )}

            {isLoadingMore && (
                <div className="flex justify-center items-center py-4" data-aipp-slot="chat-conversation-list-loading-more">
                    <div className="text-sm text-muted-foreground">加载更多...</div>
                </div>
            )}

            {!hasMoreData && visibleConversations.length > 0 && (
                <div className="flex justify-center items-center py-4" data-aipp-slot="chat-conversation-list-end">
                    <div className="text-xs text-muted-foreground">已加载全部对话</div>
                </div>
            )}

            <ConversationTitleEditDialog
                isOpen={titleEditDialogIsOpen}
                conversationId={editingConversationId}
                initialTitle={editingConversationTitle}
                onClose={closeTitleEditDialog}
            />

            <ConfirmDialog
                title={deleteConversationRunning ? "会话正在运行中" : "确认删除对话"}
                confirmText={
                    deleteConversationRunning
                        ? `对话 "${deleteConversationName}" 当前正在回复或等待审批，删除将中断当前状态且无法撤销。确定仍要删除吗？`
                        : `确定要删除对话 "${deleteConversationName}" 吗？此操作无法撤销。`
                }
                onConfirm={() => {
                    triggerHaptic("delete");
                    void deleteConversation(deleteConversationId, {
                        onSuccess: () => {
                            refreshList();
                            closeDeleteDialog();
                        },
                        onError: (error) => {
                            toast.error(`删除对话失败：${String(error)}`);
                            closeDeleteDialog();
                        },
                    });
                }}
                onCancel={closeDeleteDialog}
                isOpen={deleteDialogIsOpen}
            />
        </div>
    );
});

ConversationList.displayName = "ConversationList";

export default ConversationList;
