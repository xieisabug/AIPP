import { ResetHistoryPrefix } from "./ResetHistoryPrefix";
import type { Message } from "@/data/Conversation";
import { rowIdentity } from "@/utils/composerMessage";
import { useButlerReplyEntry } from "./useButlerReplyEntry";
import { useOpeningMessage } from "./useOpeningMessage";
import { SendLayoutSnapshot, type SendLayout } from "./SendLayoutSnapshot";
import { flushSync } from "react-dom";
import React, {
    useCallback,
    useEffect,
    useLayoutEffect,
    useMemo,
    useRef,
    useState,
} from "react";
import {
    Virtuoso,
    type Components,
    type VirtuosoHandle,
} from "react-virtuoso";

import {
    applyScrollHighlight,
    MESSAGE_SCROLL_START_GAP_PX,
    scrollMessageIntoView,
    type MessageScrollAlign,
} from "./scrollHighlight";
import {
    VIRTUAL_OVERSCAN_PX,
    VIRTUAL_ROW_GAP_PX,
} from "./virtualizedMessageListLayout";
import { LAST_REPLY_CONTAINER_MIN_HEIGHT } from "./layoutConstants";
import {
    followScrollContainerBottom,
    pinScrollContainerToBottom,
} from "./pinScrollToBottom";
import { startResetScroll, startSendScrollSequence } from "./sendScrollSequence";
import {
    findFirstLiveSuffixIndex,
    useMessageListElements,
    type RenderableConversationItem,
    type UseMessageListElementsProps,
} from "./useMessageListElements";

interface VirtuosoMessageListProps extends UseMessageListElementsProps {
    conversationId: string;
    /** True only after the host has loaded this conversation, even if it is empty. */
    historyLoaded?: boolean;
    openingMessageId?: number;
    openingSpacer?: React.RefObject<HTMLDivElement | null>;
    pagedAtOpen?: boolean;
    resetHistory?: Message[];
    butlerBubbleMotion?: boolean;
    /** A persisted sync snapshot can add user turns from another device. */
    syncedHistory?: boolean;
    /**
     * 列表数据的身份。默认按每条消息的 conversation_id 判断数据是否已属于当前会话
     * （切会话时旧数据还没换掉，不能拿它做打开贴底）。群聊等聚合视图的消息分属多个执行会话，
     * 由宿主直接给出：与 conversationId 相同即视为数据已就绪。
     */
    transcriptKey?: string;
    scrollContainerRef: React.RefObject<HTMLDivElement | null>;
    pendingScrollMessageId: number | null;
    /** Explicit user navigation to an inline card, including cards without a message ID. */
    navigationRequest?: number;
    /** 跳转对齐方式，默认居中；轮次导航使用 start。 */
    pendingScrollAlign?: MessageScrollAlign;
    clearPendingScrollMessageId: (messageId: number | null) => void;
    setShiningMessageIds: React.Dispatch<React.SetStateAction<Set<number>>>;
    onScrollStateChange?: (container?: HTMLDivElement | null) => void;
    smartScroll: (forceScroll?: boolean, behaviorOverride?: ScrollBehavior) => void;
}

interface VirtuosoMessageListContext {
    liveItems: RenderableConversationItem[];
    /** Estimated height of retained rows above that are not mounted yet. */
    pendingPx?: number;
}

const MAX_SCROLL_HIGHLIGHT_ATTEMPTS = 180;
// 首次同步定位也计一帧。Virtuoso 在挂载后第 4 个动画帧才执行初始滚动，
// 至少等到下一帧再判断是否稳定，避免只量到末轮就提前显示。
const INITIAL_BOTTOM_PIN_MIN_FRAME_COUNT = 6;
const INITIAL_BOTTOM_PIN_MAX_FRAME_COUNT = 24;
const INITIAL_BOTTOM_PIN_STABLE_FRAME_COUNT = 2;
/** 硬超时：pin 被打断时也不能永久 visibility:hidden；长对话布局常超过 500ms */
const INITIAL_BOTTOM_PIN_FAILSAFE_MS = 1200;
/** 打开后继续跟随晚到布局（代码高亮 / 图片 / Virtuoso 估高校正） */
const INITIAL_BOTTOM_FOLLOW_MAX_DURATION_MS = 15_000;
/** 流式输出期间持续贴底；实际结束由 streamingMessages 清空时的 effect cleanup 负责 */
const STREAM_FOLLOW_MAX_DURATION_MS = 10 * 60_000;
/** Transcripts within this budget keep every row mounted instead of virtualizing history. */
const RETAINED_HISTORY_MAX_MESSAGES = 80;
const RETAINED_HISTORY_MAX_CHARS = 500_000;
/**
 * Retained transcripts open tail-first: the first commit only lays out about two
 * viewports of rows, older rows are prepended in idle-time slices afterwards.
 * Mounting and laying out a whole rich transcript in one commit took seconds.
 */
const RETAINED_INITIAL_VIEWPORTS = 2;
const RETAINED_INITIAL_MIN_PX = 1200;
const RETAINED_INITIAL_MIN_ROWS = 8;
const RETAINED_SLICE_PX = 600;
const RETAINED_SLICE_MAX_ROWS = 4;
/**
 * A transcript that grew past the retained budget while open (the path is kept per
 * open) releases rows far above a reader who has stayed at the bottom this long. It
 * keeps the same tail as a first open, and the rows come back when the reader scrolls up.
 */
const RETAINED_RELEASE_AFTER_MS = 90_000;
const RETAINED_RELEASE_CHECK_MS = 5_000;
const RETAINED_RELEASE_MIN_ROWS = 8;
const RETAINED_RELEASE_SLICE_ROWS = 8;
/** Same "still at the bottom" distance as the back-to-bottom button. */
const RETAINED_AT_BOTTOM_PX = 96;

function rowSpan(item: RenderableConversationItem): number {
    return item.estimatedHeight + (item.joinsNext ? 0 : VIRTUAL_ROW_GAP_PX);
}

/** First row of the initially mounted tail; 0 mounts everything. */
export function retainedTailStart(items: RenderableConversationItem[], viewportHeight: number): number {
    const budget = Math.max(RETAINED_INITIAL_MIN_PX, viewportHeight * RETAINED_INITIAL_VIEWPORTS);
    let start = items.length;
    let height = 0;
    while (start > 0 && (height < budget || items.length - start < RETAINED_INITIAL_MIN_ROWS)) {
        start -= 1;
        height += rowSpan(items[start]);
    }
    // Never start inside a bubble split across joined rows.
    while (start > 0 && items[start - 1].joinsNext) start -= 1;
    return start;
}

/** First row after prepending one more slice above `start`. */
export function retainedSliceStart(items: RenderableConversationItem[], start: number): number {
    let next = start;
    let height = 0;
    while (next > 0 && start - next < RETAINED_SLICE_MAX_ROWS && height < RETAINED_SLICE_PX) {
        next -= 1;
        height += rowSpan(items[next]);
    }
    while (next > 0 && items[next - 1].joinsNext) next -= 1;
    return next;
}

/** First row after releasing one more slice from the top; never passes `target`. */
export function retainedReleaseSliceStart(items: RenderableConversationItem[], start: number, target: number): number {
    let next = Math.min(target, start + RETAINED_RELEASE_SLICE_ROWS);
    // Never start inside a bubble split across joined rows.
    while (next < target && items[next - 1].joinsNext) next += 1;
    return next;
}

type IdleHandle = { cancel: () => void };
function scheduleIdle(callback: () => void): IdleHandle {
    if (typeof window.requestIdleCallback === "function") {
        const id = window.requestIdleCallback(callback, { timeout: 250 });
        return { cancel: () => window.cancelIdleCallback(id) };
    }
    const id = window.setTimeout(callback, 16);
    return { cancel: () => window.clearTimeout(id) };
}

function readContentWidth(element: HTMLElement): number {
    const style = getComputedStyle(element);
    return Math.max(
        0,
        element.clientWidth
            - (parseFloat(style.paddingLeft) || 0)
            - (parseFloat(style.paddingRight) || 0),
    );
}

function itemMatchesMessageId(
    item: RenderableConversationItem,
    messageId: number,
): boolean {
    return (
        item.messageId === messageId
        || item.messageIds?.includes(messageId)
        || false
    );
}

function useRecordedHeight(
    key: string,
    elementRef: React.RefObject<HTMLDivElement | null>,
    estimatedHeight?: number,
) {
    const estimatedHeightRef = useRef(estimatedHeight);
    estimatedHeightRef.current = estimatedHeight;
    useEffect(() => {
        const element = elementRef.current;
        const recordHeight = window.__AIPP_CHAT_PERF_CAPTURE__?.recordVirtualRowHeight;
        if (!element || !recordHeight) {
            return;
        }

        const observer = new ResizeObserver((entries) => {
            const entry = entries[0];
            if (!entry) return;
            const height = entry.borderBoxSize[0]?.blockSize ?? entry.contentRect.height;
            if (height <= 0) return;
            const parts = Array.from(
                element.querySelectorAll<HTMLElement>("[data-message-id][data-message-type]"),
                (part) => ({
                    id: part.dataset.messageId ?? "",
                    type: part.dataset.messageType ?? "",
                    height: Math.round(part.getBoundingClientRect().height),
                }),
            );
            recordHeight(key, height, estimatedHeightRef.current, parts);
        });
        observer.observe(element, { box: "border-box" });

        return () => {
            observer.disconnect();
        };
    }, [elementRef, key]);
}

interface MeasuredVirtuosoItemProps {
    item: RenderableConversationItem;
    hasGapAfter: boolean;
    minHeight?: number;
}

function historyRowHasGapAfter(
    item: Pick<RenderableConversationItem, "joinsNext">,
    index: number,
    historyCount: number,
    liveCount: number,
): boolean {
    return !item.joinsNext && (index < historyCount - 1 || liveCount > 0);
}

export function getVirtuosoRowMinHeight(
    index: number,
    item: Pick<RenderableConversationItem, "estimatedHeight">,
): number | undefined {
    return index === 0 ? item.estimatedHeight : undefined;
}

const MeasuredVirtuosoItem = React.memo(
    ({ item, hasGapAfter, minHeight }: MeasuredVirtuosoItemProps) => {
        const rowRef = useRef<HTMLDivElement | null>(null);
        useRecordedHeight(
            item.key,
            rowRef,
            item.estimatedHeight + (hasGapAfter ? VIRTUAL_ROW_GAP_PX : 0),
        );

        return (
            <div
                ref={rowRef}
                style={{
                    boxSizing: "border-box",
                    minHeight,
                    paddingBottom: hasGapAfter ? VIRTUAL_ROW_GAP_PX : 0,
                }}
            >
                {item.element}
            </div>
        );
    },
);

MeasuredVirtuosoItem.displayName = "MeasuredVirtuosoItem";

const RowGap = () => (
    <div aria-hidden className="flex-none" style={{ height: VIRTUAL_ROW_GAP_PX }} />
);

interface LiveTurn {
    key: string;
    lastTurn: boolean;
    items: RenderableConversationItem[];
}

function groupLiveTurns(items: RenderableConversationItem[]): LiveTurn[] {
    const turns: LiveTurn[] = [];
    for (const item of items) {
        const key = item.turnKey ?? "head";
        const current = turns[turns.length - 1];
        if (current && current.key === key && current.lastTurn === !!item.lastTurn) {
            current.items.push(item);
        } else {
            turns.push({ key, lastTurn: !!item.lastTurn, items: [item] });
        }
    }
    return turns;
}

const VirtuosoLiveFooter = React.memo(
    ({ context }: { context: VirtuosoMessageListContext }) => {
        const footerRef = useRef<HTMLDivElement | null>(null);
        const { liveItems, pendingPx = 0 } = context;
        const footerKey = useMemo(
            () => `live-tail:${liveItems.map((item) => item.key).join("|")}`,
            [liveItems],
        );
        const turns = useMemo(() => groupLiveTurns(liveItems), [liveItems]);

        useRecordedHeight(footerKey, footerRef);

        if (liveItems.length === 0) {
            return null;
        }

        // Each turn keeps one wrapper keyed by its user message. When a new turn
        // starts, the previous wrapper only loses the last-reply min-height; its
        // rows are not reparented, so their Markdown, code blocks and layout survive.
        return (
            <div ref={footerRef} className="flex flex-col">
                {pendingPx > 0 ? (
                    <div
                        aria-hidden
                        className="flex-none"
                        data-aipp-slot="chat-history-pending"
                        style={{ height: pendingPx }}
                    />
                ) : null}
                {turns.map((turn, turnIndex) => {
                    const lastItem = turn.items[turn.items.length - 1];
                    return (
                        <React.Fragment key={`turn:${turn.key}`}>
                            <div
                                className="flex flex-col"
                                {...(turn.lastTurn ? {
                                    id: "last-reply-container",
                                    "data-aipp-slot": "chat-last-reply-container",
                                    style: { minHeight: LAST_REPLY_CONTAINER_MIN_HEIGHT },
                                } : {})}
                            >
                                {turn.items.map((item, index) => (
                                    <React.Fragment key={item.key}>
                                        {item.element}
                                        {index < turn.items.length - 1 && !item.joinsNext && <RowGap />}
                                    </React.Fragment>
                                ))}
                            </div>
                            {turnIndex < turns.length - 1 && !lastItem.joinsNext && <RowGap />}
                        </React.Fragment>
                    );
                })}
            </div>
        );
    },
);

VirtuosoLiveFooter.displayName = "VirtuosoLiveFooter";

const virtuosoComponents: Components<
    RenderableConversationItem,
    VirtuosoMessageListContext
> = {
    Footer: VirtuosoLiveFooter,
};

function scheduleHighlightAttempt({
    container,
    messageId,
    align,
    setShiningMessageIds,
    clearPendingScrollMessageId,
    mountTarget,
}: {
    container: HTMLElement;
    messageId: number;
    align: MessageScrollAlign;
    setShiningMessageIds: React.Dispatch<React.SetStateAction<Set<number>>>;
    clearPendingScrollMessageId: (messageId: number | null) => void;
    mountTarget?: () => void;
}) {
    let attempts = 0;
    let frame: number;
    const tryHighlight = () => {
        const target = container.querySelector(
            `[data-message-id='${messageId}']`,
        ) as HTMLElement | null;
        if (target) {
            applyScrollHighlight({
                target,
                messageId,
                align,
                container,
                setShiningMessageIds,
                clearPendingScrollMessageId,
            });
            return;
        }

        attempts += 1;
        if (attempts >= MAX_SCROLL_HIGHLIGHT_ATTEMPTS) {
            clearPendingScrollMessageId(null);
            return;
        }

        // 打开长会话时，虚拟列表首次测量及初始贴底可能晚于跳转请求。
        if (attempts % 6 === 1) mountTarget?.();
        frame = requestAnimationFrame(tryHighlight);
    };

    frame = requestAnimationFrame(tryHighlight);
    return () => cancelAnimationFrame(frame);
}

const ActiveMessageList: React.FC<VirtuosoMessageListProps> = ({
    conversationId,
    transcriptKey,
    historyLoaded = false,
    openingMessageId, openingSpacer, pagedAtOpen = false,
    butlerBubbleMotion = false,
    syncedHistory = false,
    resetHistory,
    scrollContainerRef,
    pendingScrollMessageId,
    navigationRequest = 0,
    pendingScrollAlign = "center",
    clearPendingScrollMessageId,
    setShiningMessageIds,
    onScrollStateChange,
    ...messageListProps
}) => {
    useButlerReplyEntry(scrollContainerRef, conversationId, historyLoaded, butlerBubbleMotion, messageListProps.allDisplayMessages, syncedHistory);
    const [listWidth, setListWidth] = useState<number | null>(null);
    const { renderItems } = useMessageListElements({
        ...messageListProps,
        listWidthPx: listWidth || undefined,
    });
    const virtuosoRef = useRef<VirtuosoHandle | null>(null);
    const listWrapperRef = useRef<HTMLDivElement | null>(null);
    const sendLayoutSnapshotRef = useRef<SendLayout | null>(null);
    const scrollSyncFrameRef = useRef<number | null>(null);
    const initialBottomConversationRef = useRef<string | null>(null);
    const initialBottomPinConversationRef = useRef<string | null>(null);
    /** 打开后用户已用滚轮或滚动条上翻；效果重跑时不再钉底或跟滚。 */
    const userReleasedInitialScrollRef = useRef<string | null>(null);
    const lastComposerEntry = useRef<string | null>(null);
    const lastPinnedUserMessageIdRef = useRef<number | string | null>(null);
    const committedUserMessagesRef = useRef<{
        conversationId: string;
        messages: UseMessageListElementsProps["allDisplayMessages"];
        latestId: number | string | null;
    } | null>(null);
    /** 当前这次发送：视觉滑动 + 用户是否已接手；effect 重跑时沿用 */
    const sendScrollStateRef = useRef<{
        messageId: number | string;
        releasedByUser: boolean;
        pinning: boolean;
        bottomOffsetPx: number;
        layout: SendLayout | null;
    } | null>(null);
    /** live-only 分支已把本会话贴底展示过；之后长出 history 属于「发送」，不是重新打开 */
    const liveOnlyShownConversationRef = useRef<string | null>(null);
    /** 本会话已带消息渲染过（在 commit 之后写入），用来区分「打开会话」和「发送」 */
    const renderedConversationRef = useRef<string | null>(null);
    /** 正在进行的发送钉底 + 动画；不随 effect cleanup 停止 */
    const sendScrollStopRef = useRef<(() => void) | null>(null);
    const sendFollowStopRef = useRef<(() => void) | null>(null);
    const onScrollStateChangeRef = useRef(onScrollStateChange);
    onScrollStateChangeRef.current = onScrollStateChange;
    const stopSendScroll = useCallback(() => {
        const stop = sendScrollStopRef.current;
        sendScrollStopRef.current = null;
        stop?.();
        sendFollowStopRef.current?.();
        sendFollowStopRef.current = null;
    }, []);
    const isSendScrollAnimating = useCallback(
        () => sendScrollStateRef.current?.pinning ?? false,
        [],
    );
    const latestUserMessageIdRef = useRef<number | string | null>(null);
    const streamingActiveRef = useRef(false);
    const [scrollParent, setScrollParent] = useState<HTMLDivElement | null>(null);
    const [viewportHeight, setViewportHeight] = useState(0);
    const [
        initialBottomVisibleConversationId,
        setInitialBottomVisibleConversationId,
    ] = useState<string | null>(null);

    const firstLiveIndex = useMemo(
        () => findFirstLiveSuffixIndex(renderItems),
        [renderItems],
    );
    const historyItems = useMemo(
        () =>
            firstLiveIndex >= 0
                ? renderItems.slice(0, firstLiveIndex)
                : renderItems,
        [firstLiveIndex, renderItems],
    );
    const liveItems = useMemo(
        () =>
            firstLiveIndex >= 0 ? renderItems.slice(firstLiveIndex) : [],
        [firstLiveIndex, renderItems],
    );
    const heightEstimates = useMemo(
        () =>
            historyItems.map((item, index) =>
                item.estimatedHeight
                + (historyRowHasGapAfter(item, index, historyItems.length, liveItems.length)
                    ? VIRTUAL_ROW_GAP_PX
                    : 0),
            ),
        [historyItems, liveItems.length],
    );
    const context = useMemo<VirtuosoMessageListContext>(
        () => ({ liveItems }),
        [liveItems],
    );
    const latestUserMessageId = useMemo(() => {
        // A send and its processing/response row can arrive in the same React commit.
        // The last user turn, rather than the last row, identifies the send.
        const messages = messageListProps.allDisplayMessages;
        for (let index = messages.length - 1; index >= 0; index -= 1) {
            if (messages[index].message_type === "user") return rowIdentity(messages[index]);
        }
        return null;
    }, [messageListProps.allDisplayMessages]);
    latestUserMessageIdRef.current = latestUserMessageId;
    const liveItemKeys = useMemo(
        () => liveItems.map((item) => item.key).join("|"),
        [liveItems],
    );
    const streamingMessageCount = messageListProps.streamingMessages.size;
    streamingActiveRef.current = streamingMessageCount > 0;
    const hasCurrentConversationMessages = useMemo(() => {
        if (!conversationId || messageListProps.allDisplayMessages.length === 0) {
            return false;
        }
        if (transcriptKey !== undefined) {
            return transcriptKey === conversationId;
        }

        return messageListProps.allDisplayMessages.every(
            (message) => String(message.conversation_id) === conversationId,
        );
    }, [conversationId, messageListProps.allDisplayMessages, transcriptKey]);
    // 按数据实际所属会话重建 Virtuoso，保证新会话从空 sizeTree 开始并采纳本会话的 heightEstimates。
    const dataConversationKey = transcriptKey ?? String(
        messageListProps.allDisplayMessages[0]?.conversation_id ?? conversationId,
    );
    const transcriptViewKey = `${conversationId}:${dataConversationKey}`;

    // Keep bounded rich transcripts mounted: viewport crossings must not
    // repeatedly recreate code blocks and change the reader's scroll anchor.
    // The path is chosen once when a transcript opens and kept while it stays open.
    // Re-deciding when a reply grows it past the budget would remount every row under
    // the reader and rerun Virtuoso's opening position, jumping the view after a send.
    const fitsRetainedBudget = !pagedAtOpen && messageListProps.allDisplayMessages.length <= RETAINED_HISTORY_MAX_MESSAGES
        && messageListProps.allDisplayMessages.reduce(
            (total, message) => total + (message.content?.length ?? 0), 0,
        ) <= RETAINED_HISTORY_MAX_CHARS;
    const [retainChoice, setRetainChoice] = useState<{ key: string; retain: boolean } | null>(null);
    if (historyLoaded && hasCurrentConversationMessages && retainChoice?.key !== transcriptViewKey) {
        setRetainChoice({ key: transcriptViewKey, retain: fitsRetainedBudget });
    }
    const retainHistory = retainChoice?.key === transcriptViewKey
        ? retainChoice.retain
        : fitsRetainedBudget;

    // scrollParent 解析不能只依赖 ref 对象 identity：Butler 等场景下首帧
    // ref.current 偶发仍为 null，若不再重试会永久停在 minHeight:1 占位，气泡全无。
    useLayoutEffect(() => {
        const sync = () => {
            const el = scrollContainerRef.current;
            setScrollParent((prev) => (prev === el ? prev : el));
            if (el) {
                setViewportHeight((prev) =>
                    prev === el.clientHeight ? prev : el.clientHeight,
                );
                const width = readContentWidth(el);
                setListWidth((prev) => (prev === width ? prev : width));
            }
            return el;
        };

        if (sync()) {
            return;
        }

        const frameId = requestAnimationFrame(() => {
            sync();
        });
        return () => {
            cancelAnimationFrame(frameId);
        };
    }, [
        conversationId,
        messageListProps.allDisplayMessages.length,
        scrollContainerRef,
    ]);

    useLayoutEffect(() => {
        stopSendScroll();
        renderedConversationRef.current = null;
        lastPinnedUserMessageIdRef.current = null;
        committedUserMessagesRef.current = null;
        sendScrollStateRef.current = null;
        liveOnlyShownConversationRef.current = null;
        initialBottomConversationRef.current = null;
        initialBottomPinConversationRef.current = null;
        userReleasedInitialScrollRef.current = null;
        setInitialBottomVisibleConversationId(null);
    }, [conversationId]);

    useLayoutEffect(() => {
        if (!navigationRequest) return;
        stopSendScroll();
        userReleasedInitialScrollRef.current = conversationId;
        setInitialBottomVisibleConversationId(conversationId);
    }, [navigationRequest, conversationId, stopSendScroll]);

    const effectiveScrollParent = scrollParent ?? scrollContainerRef.current;
    const previousConversationId = useRef(conversationId);
    const resetNotice = resetHistory?.at(-1);
    const empty = messageListProps.allDisplayMessages.length === 0;
    useLayoutEffect(() => {
        const previous = previousConversationId.current;
        previousConversationId.current = conversationId;
        // Only a live reset immediately links the new conversation to the one
        // just displayed. Opening a contact or fetching older pages must not replay it.
        if (previous === conversationId || !empty || !effectiveScrollParent || pendingScrollMessageId !== null
            || resetNotice?.message_type !== "butler_reset" || resetNotice.conversation_id !== Number(previous)) return;
        return startResetScroll(effectiveScrollParent, resetNotice.id, sendLayoutSnapshotRef.current);
    }, [conversationId, empty, effectiveScrollParent, pendingScrollMessageId, resetNotice?.id]);

    const mountOpening = useCallback((id: number) => {
        const index = historyItems.findIndex(item => itemMatchesMessageId(item, id));
        if (index >= 0) virtuosoRef.current?.scrollToIndex({ index, align: "start", behavior: "auto" });
    }, [historyItems]);
    const openingReady = useOpeningMessage(effectiveScrollParent, openingMessageId, mountOpening, openingSpacer,
        navigationRequest, messageListProps.allDisplayMessages.some(m => m.sendStatus === "sending"));
    const cancelRestore = useRef<() => void>(undefined);
    useLayoutEffect(() => () => cancelRestore.current?.(), [conversationId, navigationRequest]);
    const restoreVirtualAnchor = (layout: SendLayout) => {
        const container = effectiveScrollParent;
        cancelRestore.current?.();
        if (!container || !layout.anchorId || layout.anchorTop === undefined) return false;
        if (layout.scrollHeight - layout.scrollTop - container.clientHeight <= 2 && openingMessageId === undefined) return false;
        const id = Number(layout.anchorId);
        if (!messageListProps.allDisplayMessages.some(m => m.id === id)) return false;
        // Backfill can briefly put a virtual list at its estimated bottom. Once
        // the reader has moved up, that estimate must not restart opening follow.
        if (openingMessageId === undefined) {
            initialBottomConversationRef.current = null;
            userReleasedInitialScrollRef.current = conversationId;
        }
        const offset = layout.anchorTop;
        let frame = 0;
        let stable = 0;
        let attempts = 0;
        const stop = () => {
            cancelAnimationFrame(frame);
            delete container.dataset.restoringReading;
            for (const event of ["wheel", "touchstart", "pointerdown", "keydown"]) container.removeEventListener(event, stop);
            cancelRestore.current = undefined;
        };
        const align = () => {
            const row = container.querySelector<HTMLElement>(`[data-message-item][data-message-id="${id}"]`);
            if (row) {
                const delta = row.getBoundingClientRect().top - container.getBoundingClientRect().top - offset;
                if (Math.abs(delta) > 1) { container.scrollTop += delta; stable = 0; }
                else stable++;
            } else { mountOpening(id); stable = 0; }
            if (stable >= 5 || ++attempts >= 90) { stop(); onScrollStateChange?.(container); }
            else frame = requestAnimationFrame(align);
        };
        cancelRestore.current = stop;
        container.dataset.restoringReading = "true";
        for (const event of ["wheel", "touchstart", "pointerdown", "keydown"]) container.addEventListener(event, stop, { passive: true });
        align();
        return true;
    };

    useLayoutEffect(() => {
        if (!hasCurrentConversationMessages && messageListProps.allDisplayMessages.length > 0) return;
        const previous = committedUserMessagesRef.current;
        // Sync deletion can reveal an older user turn. ID change alone does not
        // establish a send; preserve the host's restored reading position instead.
        if (
            previous?.conversationId === conversationId
            && previous.latestId !== latestUserMessageId
            && (syncedHistory || latestUserMessageId === null || previous.messages.some(
                (message) => message.message_type === "user" && rowIdentity(message) === latestUserMessageId,
            ))
        ) {
            stopSendScroll();
            lastPinnedUserMessageIdRef.current = latestUserMessageId;
            userReleasedInitialScrollRef.current = conversationId;
            setInitialBottomVisibleConversationId(conversationId);
        }
        committedUserMessagesRef.current = {
            conversationId,
            latestId: latestUserMessageId,
            messages: messageListProps.allDisplayMessages,
        };
    }, [conversationId, hasCurrentConversationMessages, latestUserMessageId,
        messageListProps.allDisplayMessages, stopSendScroll, syncedHistory]);

    useEffect(() => {
        const container = effectiveScrollParent;
        if (!container) {
            return;
        }

        const syncScrollState = () => {
            if (scrollSyncFrameRef.current !== null) {
                return;
            }

            scrollSyncFrameRef.current = requestAnimationFrame(() => {
                scrollSyncFrameRef.current = null;
                setViewportHeight(container.clientHeight);
                onScrollStateChange?.(container);
            });
        };

        syncScrollState();
        container.addEventListener("scroll", syncScrollState, { passive: true });
        const resizeObserver = new ResizeObserver(() => {
            const width = readContentWidth(container);
            setListWidth((prev) => (prev === width ? prev : width));
            syncScrollState();
        });
        resizeObserver.observe(container);

        return () => {
            if (scrollSyncFrameRef.current !== null) {
                cancelAnimationFrame(scrollSyncFrameRef.current);
                scrollSyncFrameRef.current = null;
            }
            container.removeEventListener("scroll", syncScrollState);
            resizeObserver.disconnect();
        };
    }, [onScrollStateChange, effectiveScrollParent]);

    useLayoutEffect(() => {
        const container = effectiveScrollParent;
        if (openingMessageId !== undefined) {
            initialBottomConversationRef.current = conversationId;
            setInitialBottomVisibleConversationId(conversationId);
            return;
        }
        if (userReleasedInitialScrollRef.current === conversationId) {
            return;
        }
        if (pendingScrollMessageId !== null && hasCurrentConversationMessages) {
            initialBottomConversationRef.current = conversationId;
            setInitialBottomVisibleConversationId((currentConversationId) =>
                currentConversationId === conversationId
                    ? currentConversationId
                    : conversationId,
            );
            return;
        }

        // Once the empty/current conversation has been shown, a newly committed
        // user turn belongs to the send controller. Opening must not snap first.
        if (
            renderedConversationRef.current === conversationId
            && latestUserMessageId !== null
            && lastPinnedUserMessageIdRef.current !== latestUserMessageId
        ) {
            liveOnlyShownConversationRef.current = conversationId;
            initialBottomConversationRef.current = conversationId;
            setInitialBottomVisibleConversationId(conversationId);
            return;
        }

        const markInitialScrollReleased = () => {
            userReleasedInitialScrollRef.current = conversationId;
        };
        const markInitialScrollResumed = () => {
            if (userReleasedInitialScrollRef.current === conversationId) {
                userReleasedInitialScrollRef.current = null;
            }
        };
        const startFollow = (target: HTMLDivElement) =>
            followScrollContainerBottom({
                container: target,
                contentElements: [listWrapperRef.current],
                onScrollStateChange,
                shouldContinue: () =>
                    initialBottomConversationRef.current === conversationId,
                maxDurationMs: INITIAL_BOTTOM_FOLLOW_MAX_DURATION_MS,
                onUserPause: markInitialScrollReleased,
                onUserResume: markInitialScrollResumed,
                suspendWhile: isSendScrollAnimating,
            });

        // live-only 无 Virtuoso 贴底闪动：不 pin、不 hide，一次滚动贴底后继续跟随晚到增高。
        // 不写入 initialBottomConversationRef：若随后长出 history，仍走完整 pin 路径。
        if (historyItems.length === 0) {
            if (
                !container
                || !hasCurrentConversationMessages
            ) {
                return;
            }

            setInitialBottomVisibleConversationId(conversationId);
            // 每个会话只在首次展示时瞬间贴底；之后的重跑（含发送动画进行中）不能再 snap
            if (
                liveOnlyShownConversationRef.current !== conversationId
                && !container.closest('[data-aipp-mobile-shell] [hidden]')
            ) {
                container.scrollTop = Math.max(
                    0,
                    container.scrollHeight - container.clientHeight,
                );
                onScrollStateChange?.(container);
                liveOnlyShownConversationRef.current = conversationId;
            }
            // live-only follow：cleanup 时 stop；shouldContinue 不依赖 pin-done ref
            const stopFollow = followScrollContainerBottom({
                container,
                contentElements: [listWrapperRef.current],
                onScrollStateChange,
                shouldContinue: () => true,
                maxDurationMs: INITIAL_BOTTOM_FOLLOW_MAX_DURATION_MS,
                onUserPause: markInitialScrollReleased,
                onUserResume: markInitialScrollResumed,
                suspendWhile: isSendScrollAnimating,
            });
            return () => {
                stopFollow();
            };
        }

        // retainHistory（<=80 条消息的普通 DOM 列表）与 live-only 一样不经过 Virtuoso 估高替换：
        // 在首次绘制前的 useLayoutEffect 里同步贴底即可做到 0 帧隐藏、零闪动，并继续用 follow 跟踪晚到增高。
        if (retainHistory) {
            if (!container || !hasCurrentConversationMessages) {
                return;
            }
            if (initialBottomConversationRef.current !== conversationId) {
                initialBottomConversationRef.current = conversationId;
                initialBottomPinConversationRef.current = null;
                if (latestUserMessageIdRef.current !== null) {
                    lastPinnedUserMessageIdRef.current = latestUserMessageIdRef.current;
                }
                setInitialBottomVisibleConversationId(conversationId);
                if (!container.closest('[data-aipp-mobile-shell] [hidden]')) {
                    container.scrollTop = Math.max(
                        0,
                        container.scrollHeight - container.clientHeight,
                    );
                    onScrollStateChange?.(container);
                }
            }
            const stopFollow = startFollow(container);
            return () => {
                stopFollow();
            };
        }

        if (
            !container
            || listWidth === null
            || !hasCurrentConversationMessages
            || initialBottomPinConversationRef.current === conversationId
        ) {
            return;
        }

        // 已以 live-only 贴底展示过：发送后首轮转入 history，交给发送滑动动画，
        // 不能再走一次「隐藏 + 瞬间钉底」的打开流程。
        if (
            liveOnlyShownConversationRef.current === conversationId
            && initialBottomConversationRef.current !== conversationId
        ) {
            initialBottomConversationRef.current = conversationId;
        }

        // 初始 pin 已完成：effect 因依赖变化 cleanup 后必须重新挂上 follow，
        // 否则晚到的布局增高会把视口留在半截（长对话打开常见）。
        if (initialBottomConversationRef.current === conversationId) {
            const stopFollow = startFollow(container);
            return () => {
                stopFollow();
            };
        }

        initialBottomPinConversationRef.current = conversationId;

        let stopFollow: (() => void) | null = null;
        const stopPin = pinScrollContainerToBottom({
            container,
            onScrollStateChange,
            shouldContinue: () =>
                initialBottomPinConversationRef.current === conversationId,
            onComplete: () => {
                initialBottomConversationRef.current = conversationId;
                initialBottomPinConversationRef.current = null;
                if (latestUserMessageIdRef.current !== null) {
                    lastPinnedUserMessageIdRef.current = latestUserMessageIdRef.current;
                }
                setInitialBottomVisibleConversationId(conversationId);
                stopFollow = startFollow(container);
            },
            onUserRelease: () => {
                userReleasedInitialScrollRef.current = conversationId;
                initialBottomConversationRef.current = conversationId;
                initialBottomPinConversationRef.current = null;
                if (latestUserMessageIdRef.current !== null) {
                    lastPinnedUserMessageIdRef.current = latestUserMessageIdRef.current;
                }
                setInitialBottomVisibleConversationId(conversationId);
            },
            minFrameCount: INITIAL_BOTTOM_PIN_MIN_FRAME_COUNT,
            stableFrameCount: INITIAL_BOTTOM_PIN_STABLE_FRAME_COUNT,
            maxFrameCount: INITIAL_BOTTOM_PIN_MAX_FRAME_COUNT,
            observeMode: "full",
            failsafeTimeoutMs: INITIAL_BOTTOM_PIN_FAILSAFE_MS,
        });

        return () => {
            if (initialBottomPinConversationRef.current === conversationId) {
                initialBottomPinConversationRef.current = null;
            }
            stopPin();
            stopFollow?.();
        };
    }, [
        conversationId,
        hasCurrentConversationMessages,
        navigationRequest,
        // 仅用是否存在 history 区分 live-only / virtuoso；避免 live 长度抖动反复 cancel pin
        openingMessageId,
        historyItems.length > 0,
        retainHistory,
        listWidth === null,
        isSendScrollAnimating,
        onScrollStateChange,
        pendingScrollMessageId,
        effectiveScrollParent,
        latestUserMessageId,
    ]);

    // 发消息后：缓动滑到底部（user 气泡贴近顶部），再用 ResizeObserver 钉底等布局稳定。
    //
    // 钉底的生命周期刻意不挂在 effect cleanup 上：发送后后端很快追加 assistant 消息，
    // liveItemKeys 仍在变化，effect 会反复重跑。
    // 若随 cleanup 停止，动画会停在半路。这里只在用户接手 / 切会话 / 跳转 / 卸载时停止。
    useLayoutEffect(() => {
        const container = effectiveScrollParent;
        if (!hasCurrentConversationMessages || latestUserMessageId === null) {
            return;
        }

        // 群聊可能先挂载完整历史、下一帧才拿到滚动容器。先记住已有用户消息，
        // 避免容器就绪时把它当成新发送的一轮，抢占首次贴底。
        if (renderedConversationRef.current !== conversationId && !messageListProps.allDisplayMessages.some(row => row.sendStatus === "sending")) {
            lastPinnedUserMessageIdRef.current = latestUserMessageId;
            return;
        }

        if (!container) return;
        if (pendingScrollMessageId !== null) {
            stopSendScroll();
            lastPinnedUserMessageIdRef.current = latestUserMessageId;
            return;
        }

        if (initialBottomPinConversationRef.current === conversationId) {
            return;
        }

        if (lastPinnedUserMessageIdRef.current === latestUserMessageId) {
            return;
        }

        // During rapid entry-phase sends, keep the original visible history
        // anchor rather than switching to the first newly inserted bubble.
        let layout = sendLayoutSnapshotRef.current;
        const previousLayout = sendScrollStateRef.current?.layout;
        if (container.dataset.sendPhase === "entry" && layout && previousLayout?.anchorId) {
            layout = { ...layout, anchorId: previousLayout.anchorId, anchorTop: previousLayout.anchorTop };
        }
        stopSendScroll();
        if (typeof latestUserMessageId === "string") {
            if (lastComposerEntry.current === latestUserMessageId) {
                lastPinnedUserMessageIdRef.current = latestUserMessageId;
                return;
            }
            lastComposerEntry.current = latestUserMessageId;
        }
        const pinningMessageId = latestUserMessageId;
        lastPinnedUserMessageIdRef.current = pinningMessageId;
        const sendState = {
            messageId: pinningMessageId,
            releasedByUser: false,
            pinning: true,
            bottomOffsetPx: 0,
            layout,
        };
        sendScrollStateRef.current = sendState;

        const finishPin = () => {
            lastPinnedUserMessageIdRef.current = pinningMessageId;
            sendState.pinning = false;
        };
        const cancelSequence = startSendScrollSequence({
            container,
            content: listWrapperRef.current,
            previousLayout: layout,
            messageId: pinningMessageId,
            butlerBubbleMotion,
            onScrollStateChange: (target) => onScrollStateChangeRef.current?.(target),
            onComplete: () => {
                finishPin();
                const bottomOffsetPx = Math.min(
                    8,
                    Math.max(0, container.scrollHeight - container.clientHeight - container.scrollTop),
                );
                sendState.bottomOffsetPx = bottomOffsetPx;
                sendFollowStopRef.current = followScrollContainerBottom({
                    container,
                    bottomOffsetPx,
                    contentElements: [listWrapperRef.current],
                    shouldContinue: () => sendScrollStateRef.current === sendState,
                    onScrollStateChange: (target) => onScrollStateChangeRef.current?.(target),
                    maxDurationMs: STREAM_FOLLOW_MAX_DURATION_MS,
                    onUserPause: () => {
                        sendState.releasedByUser = true;
                        userReleasedInitialScrollRef.current = conversationId;
                    },
                    onUserResume: () => {
                        sendState.releasedByUser = false;
                        userReleasedInitialScrollRef.current = null;
                    },
                });
            },
            onUserRelease: () => {
                sendState.releasedByUser = true;
                userReleasedInitialScrollRef.current = conversationId;
                finishPin();
            },
        });
        sendScrollStopRef.current = () => {
            sendState.pinning = false;
            cancelSequence();
        };
    }, [
        conversationId,
        hasCurrentConversationMessages,
        liveItemKeys,
        pendingScrollMessageId,
        effectiveScrollParent,
        stopSendScroll,
        latestUserMessageId,
        butlerBubbleMotion,
    ]);

    // 记录「本会话已经带消息渲染过」：之后出现新的 user 消息才算发送
    useEffect(() => {
        if (
            historyLoaded
            && (hasCurrentConversationMessages || messageListProps.allDisplayMessages.length === 0)
        ) {
            renderedConversationRef.current = conversationId;
        } else {
            // An empty loading placeholder is not an opened empty conversation.
            renderedConversationRef.current = null;
        }
    }, [
        conversationId,
        historyLoaded,
        hasCurrentConversationMessages,
        messageListProps.allDisplayMessages.length,
    ]);

    // 换了滚动容器或卸载时停止发送滑动
    useEffect(() => stopSendScroll, [effectiveScrollParent, stopSendScroll]);

    // 流式回复持续长高：follow 贴底；用户上滑暂停、滚回底部恢复（见 followScrollContainerBottom）。
    useLayoutEffect(() => {
        const container = effectiveScrollParent;
        if (
            !container
            || streamingMessageCount === 0
            || !hasCurrentConversationMessages
            || pendingScrollMessageId !== null
        ) {
            return;
        }

        // 打开会话的初始 pin 进行中时不要抢 follow；pin onComplete 会接上打开 follow
        if (initialBottomPinConversationRef.current === conversationId) {
            return;
        }

        return followScrollContainerBottom({
            container,
            bottomOffsetPx: sendScrollStateRef.current?.bottomOffsetPx ?? 0,
            contentElements: [listWrapperRef.current],
            onScrollStateChange,
            shouldContinue: () => streamingActiveRef.current,
            maxDurationMs: STREAM_FOLLOW_MAX_DURATION_MS,
            suspendWhile: isSendScrollAnimating,
            // 发送滑动途中用户已上滑：流式开始时不要再把人拽回底部
            startPaused: sendScrollStateRef.current?.releasedByUser === true,
        });
    }, [
        conversationId,
        hasCurrentConversationMessages,
        isSendScrollAnimating,
        onScrollStateChange,
        pendingScrollMessageId,
        effectiveScrollParent,
        streamingMessageCount,
    ]);

    const overscanPx = useMemo(
        () => Math.max(VIRTUAL_OVERSCAN_PX, viewportHeight * 1.5),
        [viewportHeight],
    );
    const initialBottomOffsetPx = useMemo(() => {
        if (liveItems.length === 0) {
            return 0;
        }

        return -liveItems.reduce((sum, item, index) => {
            const hasGapAfter = index < liveItems.length - 1 && !item.joinsNext;
            return sum + item.estimatedHeight + (hasGapAfter ? VIRTUAL_ROW_GAP_PX : 0);
        }, 0);
    }, [liveItems]);
    // 仅虚拟列表（Virtuoso）在初始贴底时短暂隐藏；
    // live-only 与 retainHistory（<=80 条消息的普通 DOM 列表）在首帧 useLayoutEffect 同步贴底，无需隐藏。
    const shouldHideInitialBottomPositioning =
        !retainHistory
        && historyItems.length > 0
        && !!effectiveScrollParent
        && pendingScrollMessageId === null
        && hasCurrentConversationMessages
        && initialBottomVisibleConversationId !== conversationId;
    const initialBottomPositioningStyle = shouldHideInitialBottomPositioning || !openingReady
        ? {
            visibility: "hidden",
        } satisfies React.CSSProperties
        : undefined;

    // ---- Tail-first mounting of retained history ----
    const retainedKey = transcriptViewKey;
    const [retainedWindow, setRetainedWindow] = useState<{
        key: string;
        firstKey: string | null;
        /** Rows were released under a reader at the bottom; backfill waits until they scroll up. */
        parked?: boolean;
        /** Placeholder height taken from the DOM when rows were released (estimates otherwise). */
        heldPx?: number;
    }>(
        { key: "", firstKey: null },
    );
    const retainedActive = retainHistory && historyItems.length > 0;
    if (retainedActive && retainedWindow.key !== retainedKey) {
        // Only a freshly opened transcript starts tail-first. A conversation that grows
        // into this path after a send already has every row mounted.
        const opening = renderedConversationRef.current !== conversationId
            && hasCurrentConversationMessages
            && pendingScrollMessageId === null;
        const start = opening && openingMessageId === undefined ? retainedTailStart(renderItems, viewportHeight) : 0;
        setRetainedWindow({ key: retainedKey, firstKey: start > 0 ? renderItems[start].key : null });
    } else if (retainedActive && retainedWindow.firstKey !== null && pendingScrollMessageId !== null) {
        // A jump needs its target mounted.
        setRetainedWindow({ key: retainedKey, firstKey: null });
    }
    let retainedStart = 0;
    if (retainedActive && retainedWindow.key === retainedKey && retainedWindow.firstKey !== null) {
        const index = renderItems.findIndex((item) => item.key === retainedWindow.firstKey);
        retainedStart = index > 0 ? index : 0;
    }
    const retainedItems = useMemo(
        () => (retainedStart > 0 ? renderItems.slice(retainedStart) : renderItems),
        [renderItems, retainedStart],
    );
    const retainedPendingPx = useMemo(() => {
        if (retainedStart > 0 && retainedWindow.heldPx !== undefined) return retainedWindow.heldPx;
        let height = 0;
        for (let index = 0; index < retainedStart; index += 1) height += rowSpan(renderItems[index]);
        return height;
    }, [renderItems, retainedStart, retainedWindow.heldPx]);
    const retainedStateRef = useRef({ items: renderItems, start: retainedStart, pendingPx: retainedPendingPx, window: retainedWindow });
    retainedStateRef.current = { items: renderItems, start: retainedStart, pendingPx: retainedPendingPx, window: retainedWindow };
    const moveRetainedWindow = useCallback((firstKey: string | null, parked = false) => {
        const container = scrollContainerRef.current;
        const footer = listWrapperRef.current?.firstElementChild;
        const fromBottom = container ? container.scrollHeight - container.scrollTop : null;
        // Released rows leave a placeholder of exactly their laid-out height, so the
        // scrollbar and the turn rail's remembered positions do not move. A measured
        // placeholder stays exact while rows come back; a first open only has estimates.
        const keepHeight = footer instanceof HTMLElement && firstKey !== null
            && (parked || retainedStateRef.current.window.heldPx !== undefined);
        const heightBefore = keepHeight ? footer.getBoundingClientRect().height : 0;
        flushSync(() => setRetainedWindow((current) => ({ key: current.key, firstKey, parked })));
        if (keepHeight) {
            const pending = footer.querySelector<HTMLElement>("[data-aipp-slot='chat-history-pending']");
            const pendingHeight = pending?.getBoundingClientRect().height ?? 0;
            const heldPx = Math.max(0, heightBefore - (footer.getBoundingClientRect().height - pendingHeight));
            flushSync(() => setRetainedWindow((current) => (
                current.firstKey === firstKey ? { ...current, heldPx } : current
            )));
        }
        // Rows change above the reader; keep what is on screen where it is.
        if (container && fromBottom !== null) {
            const nextScrollTop = container.scrollHeight - fromBottom;
            if (Math.abs(container.scrollTop - nextScrollTop) > 1) {
                container.scrollTop = nextScrollTop;
            }
        }
    }, [scrollContainerRef]);
    const retainedHasPending = retainedStart > 0
        && initialBottomVisibleConversationId === conversationId
        && !!effectiveScrollParent;
    // Backfill after the tail has been shown at the bottom, one idle slice at a time.
    const retainedBackfillReady = retainedHasPending && !retainedWindow.parked;
    useEffect(() => {
        if (!retainedBackfillReady) return;
        const container = effectiveScrollParent;
        let handle: IdleHandle | null = null;
        const run = () => {
            handle = null;
            // Never move rows under a running send slide.
            if (container?.dataset.sendPhase || isSendScrollAnimating()) {
                handle = scheduleIdle(run);
                return;
            }
            const { items, start } = retainedStateRef.current;
            if (start <= 0) return;
            const next = retainedSliceStart(items, start);
            moveRetainedWindow(next > 0 ? items[next].key : null);
        };
        handle = scheduleIdle(run);
        return () => handle?.cancel();
    }, [retainedBackfillReady, retainedStart, effectiveScrollParent, isSendScrollAnimating, moveRetainedWindow]);
    // Scrolling toward rows that are not mounted yet mounts the rest at once.
    useEffect(() => {
        const container = effectiveScrollParent;
        if (!retainedHasPending || !container) return;
        const onScroll = () => {
            const { start, pendingPx } = retainedStateRef.current;
            if (start > 0 && !container.dataset.sendPhase
                && container.scrollTop < pendingPx + container.clientHeight * 0.5) {
                moveRetainedWindow(null);
            }
        };
        container.addEventListener("scroll", onScroll, { passive: true });
        return () => container.removeEventListener("scroll", onScroll);
    }, [retainedHasPending, effectiveScrollParent, moveRetainedWindow]);
    // Release rows far above a reader who keeps chatting at the bottom. Only for a
    // transcript that grew past the retained budget while open; smaller ones stay mounted.
    const retainedReleaseEnabled = retainedActive
        && !fitsRetainedBudget
        && initialBottomVisibleConversationId === conversationId
        && pendingScrollMessageId === null
        && !!effectiveScrollParent;
    useEffect(() => {
        const container = effectiveScrollParent;
        if (!retainedReleaseEnabled || !container) return;
        const atBottom = () => container.scrollHeight - container.scrollTop - container.clientHeight
            <= RETAINED_AT_BOTTOM_PX;
        const busy = () => !!container.dataset.sendPhase || isSendScrollAnimating();
        let bottomSince: number | null = atBottom() ? performance.now() : null;
        let handle: IdleHandle | null = null;
        const setParked = (parked: boolean) => setRetainedWindow((current) => (
            !!current.parked === parked ? current : { ...current, parked }
        ));
        const onScroll = () => {
            if (busy()) return;
            const { start } = retainedStateRef.current;
            if (atBottom()) {
                bottomSince ??= performance.now();
                // Back at the bottom: rows still above can wait for the next scroll up.
                if (start > 0) setParked(true);
                return;
            }
            bottomSince = null;
            handle?.cancel();
            handle = null;
            // The reader went up: bring released rows back ahead of them.
            if (start > 0) setParked(false);
        };
        const release = () => {
            handle = null;
            if (busy() || bottomSince === null || !atBottom()) return;
            const { items, start } = retainedStateRef.current;
            const target = retainedTailStart(items, container.clientHeight);
            if (target - start < RETAINED_RELEASE_MIN_ROWS) return;
            moveRetainedWindow(items[retainedReleaseSliceStart(items, start, target)].key, true);
            handle = scheduleIdle(release);
        };
        const timer = window.setInterval(() => {
            if (handle || busy()) return;
            // Content can grow while the reader is up without any scroll event.
            if (!atBottom()) {
                bottomSince = null;
                return;
            }
            bottomSince ??= performance.now();
            if (performance.now() - bottomSince >= RETAINED_RELEASE_AFTER_MS) handle = scheduleIdle(release);
        }, RETAINED_RELEASE_CHECK_MS);
        container.addEventListener("scroll", onScroll, { passive: true });
        return () => {
            window.clearInterval(timer);
            handle?.cancel();
            container.removeEventListener("scroll", onScroll);
        };
    }, [retainedReleaseEnabled, effectiveScrollParent, isSendScrollAnimating, moveRetainedWindow]);

    const itemContent = useCallback(
        (index: number, item: RenderableConversationItem) => (
            <MeasuredVirtuosoItem
                item={item}
                hasGapAfter={historyRowHasGapAfter(
                    item,
                    index,
                    historyItems.length,
                    liveItems.length,
                )}
                minHeight={getVirtuosoRowMinHeight(index, item)}
            />
        ),
        [historyItems.length, liveItems.length],
    );

    useEffect(() => {
        if (pendingScrollMessageId === null) {
            return;
        }

        const container = effectiveScrollParent;
        if (!container) {
            return;
        }

        const targetIsLive = liveItems.some((item) =>
            itemMatchesMessageId(item, pendingScrollMessageId),
        );
        const archived = resetHistory?.some(row => row.id === pendingScrollMessageId);
        if (targetIsLive || retainHistory || archived) {
            const existingTarget = container.querySelector(
                `[data-message-id='${pendingScrollMessageId}']`,
            ) as HTMLElement | null;
            if (existingTarget) {
                // A distant virtualized destination must be reached before its
                // temporary search range is released by the highlight callback.
                scrollMessageIntoView(existingTarget, pendingScrollAlign, container, archived ? "instant" : "smooth");
            } else {
                container.scrollTo({
                    top: Math.max(0, container.scrollHeight - container.clientHeight),
                    behavior: "smooth",
                });
            }

            return scheduleHighlightAttempt({
                container,
                messageId: pendingScrollMessageId,
                align: pendingScrollAlign,
                setShiningMessageIds,
                clearPendingScrollMessageId,
            });
        }

        const targetIndex = historyItems.findIndex((item) =>
            itemMatchesMessageId(item, pendingScrollMessageId),
        );
        if (targetIndex < 0) {
            clearPendingScrollMessageId(null);
            return;
        }

        const mountTarget = () => virtuosoRef.current?.scrollToIndex({
            index: targetIndex,
            align: pendingScrollAlign,
            // start 对齐时预留顶部空隙；渲染后高亮阶段会按实测位置再精确校正一次
            offset: pendingScrollAlign === "start" ? -MESSAGE_SCROLL_START_GAP_PX : 0,
            behavior: "auto",
        });
        mountTarget();
        return scheduleHighlightAttempt({
            container,
            messageId: pendingScrollMessageId,
            align: pendingScrollAlign,
            setShiningMessageIds,
            clearPendingScrollMessageId,
            mountTarget,
        });
    }, [
        clearPendingScrollMessageId,
        historyItems,
        liveItems,
        pendingScrollMessageId,
        pendingScrollAlign,
        resetHistory,
        effectiveScrollParent,
        setShiningMessageIds,
        retainHistory,
    ]);

    const snapshotProps = {
        wrapperRef: listWrapperRef, container: effectiveScrollParent, snapshotRef: sendLayoutSnapshotRef,
        snapshotKey: `${conversationId}:${latestUserMessageId}`,
        syncedMessages: syncedHistory ? messageListProps.allDisplayMessages : undefined,
        restoreVirtualAnchor: pagedAtOpen ? restoreVirtualAnchor : undefined,
        onScrollStateChange,
    };
    // live-only：不依赖 scrollParent，直接渲染（总管家短会话常见路径）
    // 与 retainHistory 分支保持同一 DOM 结构（wrapper > footer）：首轮转入 history 时
    // 不会整棵重挂载所有消息（那一下的主线程卡顿正好落在发送动画上），发送滑动也需要 wrapper。
    if (historyItems.length === 0) {
        // 重置提示已占据最后一屏，空的消息容器不能再和末尾锚点多隔一个 gap。
        return (
            <SendLayoutSnapshot {...snapshotProps} style={initialBottomPositioningStyle}
                className={resetHistory?.length ? "empty:hidden" : undefined}>
                <VirtuosoLiveFooter context={{ liveItems }} />
            </SendLayoutSnapshot>
        );
    }

    if (retainHistory) {
        return (
            <SendLayoutSnapshot
                {...snapshotProps}
                data-aipp-initial-bottom-positioning={shouldHideInitialBottomPositioning ? "true" : undefined}
                style={initialBottomPositioningStyle}
            >
                <VirtuosoLiveFooter context={{ liveItems: retainedItems, pendingPx: retainedPendingPx }} />
            </SendLayoutSnapshot>
        );
    }

    // history 路径需要 customScrollParent；ref 尚未就绪时：
    // - 短列表可先直出，避免空白
    // - 长列表只露出 live 尾部，避免普通 ChatUI 长会话一次性挂载全部 history
    if (!effectiveScrollParent) {
        const fallbackItems =
            renderItems.length <= 40 ? renderItems : liveItems;
        return <VirtuosoLiveFooter context={{ liveItems: fallbackItems }} />;
    }

    // Virtuoso 只在 sizeTree 为空时采纳第一份非空 heightEstimates，之后的更新全部忽略；
    // 必须等拿到真实列表宽度再挂载，否则按默认宽度估算的高度会被永久固化。
    if (listWidth === null) {
        return <SendLayoutSnapshot {...snapshotProps} style={initialBottomPositioningStyle} />;
    }

    return (
        <SendLayoutSnapshot
            {...snapshotProps}
            data-aipp-initial-bottom-positioning={
                shouldHideInitialBottomPositioning ? "true" : undefined
            }
            style={initialBottomPositioningStyle}
        >
            <Virtuoso
                key={dataConversationKey}
                ref={virtuosoRef}
                customScrollParent={effectiveScrollParent}
                data={historyItems}
                computeItemKey={(_index, item) => item.key}
                itemContent={itemContent}
                components={virtuosoComponents}
                context={context}
                heightEstimates={heightEstimates}
                initialTopMostItemIndex={openingMessageId !== undefined ? {
                    index: Math.max(0, historyItems.findIndex(item => itemMatchesMessageId(item, openingMessageId))),
                    align: "start",
                } : {
                    index: "LAST",
                    align: "end",
                    offset: initialBottomOffsetPx,
                }}
                increaseViewportBy={{
                    top: overscanPx,
                    bottom: overscanPx,
                }}
                minOverscanItemCount={{ top: 4, bottom: 4 }}
                alignToBottom
                style={{ width: "100%" }}
            />
        </SendLayoutSnapshot>
    );
};

function VirtuosoMessageList(props: VirtuosoMessageListProps) {
    const { resetHistory, conversationId, scrollContainerRef, pendingScrollMessageId } = props;
    return <>
        {!!resetHistory?.length && (
            <ResetHistoryPrefix key={conversationId} rows={resetHistory} container={scrollContainerRef.current}
                highlight={props.shiningMessageIds} target={pendingScrollMessageId} actions={props.renderMessageActions}
                empty={!props.allDisplayMessages.length} />
        )}
        <ActiveMessageList {...props} />
    </>;
}

export default React.memo(VirtuosoMessageList);
