import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Check, MessageSquarePlus, MessageSquareShare, Quote, X } from "lucide-react";
import { toast } from "sonner";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { OfficeFormatIcon } from "@/components/office/OfficePreviewPane";
import { describeSelectionLocation } from "@/utils/officeSelection";
import { useConversationSelections } from "@/hooks/useConversationDraft";
import type { ChatSelectionComposerApi } from "./chatSelectionContext";
import {
    MAX_CHAT_SELECTION_CONTEXT,
    composerSelectionChipLabel,
    composerSelectionPreviewText,
    composerSelectionTitle,
    describeChatSelectionSource,
    type ChatTextSelection,
    type ComposerSelectionItem,
    type InlineOfficeSuggestionItem,
} from "@/utils/chatSelection";
import "@/styles/ChatSelectionReview.css";

export interface ViewportPoint {
    x: number;
    y: number;
}

export interface ResolvedMessageSelectionMeta {
    messageId?: number;
    groupSeq?: number;
    role: "user" | "assistant";
    speaker: string;
    assistantId?: number | null;
}

export interface ActiveTextSelection {
    selection: ChatTextSelection;
    assistantId?: number | null;
    point: ViewportPoint;
}

const EXIT_ANIMATION_MS = 130;

function prefersReducedMotion(): boolean {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") return false;
    return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/** 保持最后一次内容直到退场动画结束，让浮层进出都平滑。 */
export function useAnimatedOverlay<T>(value: T | null) {
    const lastRef = useRef<T | null>(value);
    if (value) lastRef.current = value;
    const isPresent = Boolean(value);
    const [exiting, setExiting] = useState(false);

    useEffect(() => {
        if (isPresent) {
            setExiting(false);
            return;
        }
        if (!lastRef.current) return;
        if (prefersReducedMotion()) {
            lastRef.current = null;
            setExiting(false);
            return;
        }
        setExiting(true);
        const timer = window.setTimeout(() => {
            lastRef.current = null;
            setExiting(false);
        }, EXIT_ANIMATION_MS);
        return () => window.clearTimeout(timer);
    }, [isPresent]);

    const rendered = value ?? (exiting ? lastRef.current : null);
    return { rendered, state: isPresent ? ("open" as const) : ("closed" as const) };
}

function asElement(node: Node | null): HTMLElement | null {
    if (!node) return null;
    return node.nodeType === Node.ELEMENT_NODE ? (node as HTMLElement) : node.parentElement;
}

const IGNORED_SELECTION_SELECTOR = [
    "input",
    "textarea",
    "button",
    "[contenteditable='true']",
    "[contenteditable='']",
    "[data-aipp-no-selection-toolbar]",
    "[data-aipp-slot='message-action-buttons']",
    "[data-testid='message-office-selection']",
    "[data-testid='message-text-selection']",
].join(",");

const BLOCK_CONTEXT_SELECTOR = "p, li, pre, blockquote, td, th, h1, h2, h3, h4, h5, h6, [data-message-item]";

function extractSurroundingContext(range: Range, messageEl: HTMLElement): { before?: string; after?: string } {
    try {
        const commonEl = asElement(range.commonAncestorContainer);
        const block = commonEl?.closest<HTMLElement>(BLOCK_CONTEXT_SELECTOR) ?? messageEl;
        const scope = messageEl.contains(block) ? block : messageEl;

        const beforeRange = document.createRange();
        beforeRange.selectNodeContents(scope);
        beforeRange.setEnd(range.startContainer, range.startOffset);
        const rawBefore = beforeRange.toString().replace(/\s+/g, " ").trim();

        const afterRange = document.createRange();
        afterRange.selectNodeContents(scope);
        afterRange.setStart(range.endContainer, range.endOffset);
        const rawAfter = afterRange.toString().replace(/\s+/g, " ").trim();

        return {
            ...(rawBefore ? { before: rawBefore.slice(-MAX_CHAT_SELECTION_CONTEXT) } : {}),
            ...(rawAfter ? { after: rawAfter.slice(0, MAX_CHAT_SELECTION_CONTEXT) } : {}),
        };
    } catch {
        return {};
    }
}

function selectionPoint(range: Range): ViewportPoint {
    const rects = typeof range.getClientRects === "function" ? range.getClientRects() : null;
    const rect = rects && rects.length > 0 ? rects[rects.length - 1] : range.getBoundingClientRect();
    if (rect && (rect.width > 0 || rect.height > 0)) {
        return { x: rect.left + rect.width / 2, y: rect.top };
    }
    return { x: window.innerWidth / 2, y: window.innerHeight / 2 };
}

/**
 * 监听聊天消息容器内的文本框选：
 * - 不抢焦点，不影响 Ctrl+C 复制；
 * - 框选自己或 AI 的消息正文后记录选区与坐标，供悬浮工具条显示「提意见」「在 Chat 界面讨论」。
 */
export function useMessageTextSelection({
    enabled,
    containerRef,
    resolveMeta,
    suspended = false,
}: {
    enabled: boolean;
    containerRef: React.RefObject<HTMLElement | null>;
    resolveMeta: (messageEl: HTMLElement) => ResolvedMessageSelectionMeta | null;
    suspended?: boolean;
}) {
    const [activeSelection, setActiveSelection] = useState<ActiveTextSelection | null>(null);
    const resolveMetaRef = useRef(resolveMeta);
    resolveMetaRef.current = resolveMeta;

    const clearSelection = useCallback(() => {
        setActiveSelection(null);
    }, []);

    const inspectSelection = useCallback(
        (mousePoint?: ViewportPoint) => {
            if (!enabled || suspended) {
                setActiveSelection(null);
                return;
            }
            const container = containerRef.current;
            const sel = window.getSelection();
            if (!container || !sel || sel.isCollapsed || sel.rangeCount === 0) {
                setActiveSelection(null);
                return;
            }
            const selectedText = sel.toString().trim();
            if (!selectedText) {
                setActiveSelection(null);
                return;
            }

            const anchorEl = asElement(sel.anchorNode);
            const focusEl = asElement(sel.focusNode);
            if (!anchorEl || !focusEl || !container.contains(anchorEl) || !container.contains(focusEl)) {
                setActiveSelection(null);
                return;
            }
            if (anchorEl.closest(IGNORED_SELECTION_SELECTOR) || focusEl.closest(IGNORED_SELECTION_SELECTOR)) {
                setActiveSelection(null);
                return;
            }

            const anchorMessage = anchorEl.closest<HTMLElement>("[data-message-item]");
            const focusMessage = focusEl.closest<HTMLElement>("[data-message-item]");
            if (!anchorMessage || !focusMessage) {
                setActiveSelection(null);
                return;
            }

            const anchorMeta = resolveMetaRef.current(anchorMessage);
            const focusMeta = focusMessage === anchorMessage ? anchorMeta : resolveMetaRef.current(focusMessage);
            if (!anchorMeta || !focusMeta) {
                setActiveSelection(null);
                return;
            }
            // 不允许跨越用户和 AI 或不同发言人的消息边界，保证来源精确
            if (
                anchorMessage !== focusMessage
                && (anchorMeta.role !== focusMeta.role || anchorMeta.speaker !== focusMeta.speaker)
            ) {
                setActiveSelection(null);
                return;
            }

            const range = sel.getRangeAt(0);
            const { before, after } = extractSurroundingContext(range, anchorMessage);
            const point = mousePoint ?? selectionPoint(range);
            setActiveSelection({
                selection: {
                    messageId: anchorMeta.messageId,
                    groupSeq: anchorMeta.groupSeq,
                    role: anchorMeta.role,
                    speaker: anchorMeta.speaker,
                    selectedText,
                    contextBefore: before,
                    contextAfter: after,
                },
                assistantId: anchorMeta.assistantId,
                point,
            });
        },
        [containerRef, enabled, suspended],
    );

    useEffect(() => {
        if (!enabled || suspended) {
            setActiveSelection(null);
            return;
        }

        const onMouseUp = (event: MouseEvent) => {
            const target = event.target as HTMLElement | null;
            if (target?.closest("[data-aipp-no-selection-toolbar]")) return;
            const point = { x: event.clientX, y: event.clientY };
            requestAnimationFrame(() => inspectSelection(point));
        };

        const onKeyUp = (event: KeyboardEvent) => {
            if (event.key === "Escape" && !event.isComposing) {
                setActiveSelection(null);
                return;
            }
            if (event.shiftKey || event.key === "Shift") {
                requestAnimationFrame(() => inspectSelection());
            }
        };

        const onSelectionChange = () => {
            const sel = window.getSelection();
            if (!sel || sel.isCollapsed || !sel.toString().trim()) {
                setActiveSelection(null);
            }
        };

        const container = containerRef.current;
        const onScroll = () => setActiveSelection(null);

        document.addEventListener("mouseup", onMouseUp);
        document.addEventListener("keyup", onKeyUp);
        document.addEventListener("selectionchange", onSelectionChange);
        container?.addEventListener("scroll", onScroll, { passive: true, capture: true });
        return () => {
            document.removeEventListener("mouseup", onMouseUp);
            document.removeEventListener("keyup", onKeyUp);
            document.removeEventListener("selectionchange", onSelectionChange);
            container?.removeEventListener("scroll", onScroll, true);
        };
    }, [containerRef, enabled, inspectSelection, suspended]);

    return { activeSelection, clearSelection };
}

function useDismissSuggestion(formRef: React.RefObject<HTMLFormElement | null>, open: boolean, onCancel: () => void, hasDraft = false) {
    useEffect(() => {
        if (!open) return;
        const panel = formRef.current?.closest<HTMLElement>('[role="dialog"]');
        const requestDismiss = () => {
            if (!hasDraft) {
                onCancel();
                return;
            }
            formRef.current?.querySelector("textarea")?.focus({ preventScroll: true });
            const frames = prefersReducedMotion()
                ? [{ boxShadow: "0 0 0 2px var(--ring)" }, { boxShadow: "none" }]
                : [0, -5, 4, -3, 2, 0].map(x => ({ translate: `${x}px 0` }));
            panel?.animate?.(frames, { duration: 280, easing: "ease-in-out" });
        };
        const onOutside = (event: MouseEvent) => {
            if (panel?.contains(event.target as Node)) return;
            if (hasDraft) {
                // 阻止同一次点击触发底层的会话切换等操作。
                if (event.type !== "pointerdown") event.preventDefault();
                event.stopPropagation();
            }
            if (event.type === "mousedown") requestDismiss();
        };
        const onKeyDown = (event: KeyboardEvent) => {
            if (event.key === "Escape" && !event.isComposing) {
                event.preventDefault();
                if (hasDraft) event.stopPropagation();
                requestDismiss();
            }
        };
        document.addEventListener("mousedown", onOutside, true);
        document.addEventListener("keydown", onKeyDown, true);
        if (hasDraft) {
            document.addEventListener("pointerdown", onOutside, true);
            document.addEventListener("click", onOutside, true);
        }
        return () => {
            document.removeEventListener("mousedown", onOutside, true);
            document.removeEventListener("keydown", onKeyDown, true);
            document.removeEventListener("pointerdown", onOutside, true);
            document.removeEventListener("click", onOutside, true);
        };
    }, [formRef, open, onCancel, hasDraft]);
}

interface InlineSuggestion {
    active: ActiveTextSelection;
    range?: Range;
    toolbarWidth: number;
}

function InlineSuggestionInput({ range, onConfirm, onCancel }: {
    range?: Range;
    onConfirm: (comment: string) => void;
    onCancel: () => void;
}) {
    const [comment, setComment] = useState("");
    const formRef = useRef<HTMLFormElement>(null);
    const hasDraft = comment.length > 0;
    useDismissSuggestion(formRef, true, onCancel, hasDraft);

    React.useLayoutEffect(() => {
        // WebView 将焦点移入输入框后会隐藏原生选区，用原 Range 保留正文高亮。
        if (!range || !globalThis.CSS?.highlights || typeof Highlight === "undefined") return;
        const highlight = new Highlight(range);
        CSS.highlights.set("chat-suggestion", highlight);
        return () => {
            if (CSS.highlights.get("chat-suggestion") === highlight) CSS.highlights.delete("chat-suggestion");
        };
    }, [range]);

    return (
        <form
            ref={formRef}
            data-testid="chat-selection-popover"
            className="aipp-selection-editor flex w-full items-end gap-1"
            onSubmit={(event) => {
                event.preventDefault();
                if (comment.trim()) onConfirm(comment.trim());
            }}
        >
            <textarea
                autoFocus
                rows={1}
                aria-label="修改意见"
                className="field-sizing-content min-h-7 max-h-[35vh] min-w-0 flex-1 resize-none bg-transparent px-2 py-1 text-sm leading-5 outline-none"
                value={comment}
                onChange={(event) => setComment(event.target.value)}
                onKeyDown={(event) => {
                    if (event.key !== "Escape") event.stopPropagation();
                    if (event.key === "Enter" && !event.nativeEvent.isComposing && !event.shiftKey) {
                        event.preventDefault();
                        event.currentTarget.form?.requestSubmit();
                    }
                }}
            />
            {hasDraft && (
                <Button type="button" variant="ghost" size="icon" aria-label="取消" onClick={onCancel}
                    className="size-7 rounded-full text-muted-foreground">
                    <X className="size-4" />
                </Button>
            )}
            <Button type="submit" size="icon" aria-label="确定" disabled={!comment.trim()} className="size-7 rounded-full">
                <Check className="size-4" />
            </Button>
        </form>
    );
}

/** 划词后出现在选区旁的轻量操作条：不抢焦点，方便继续 Ctrl+C 复制。 */
export const FloatingSelectionToolbar: React.FC<{
    active: ActiveTextSelection | null;
    onAddSuggestion: (suggestion: InlineSuggestion) => void;
    editor?: React.ReactNode;
    toolbarWidth?: number;
    onDiscussInChat?: (active: ActiveTextSelection) => void;
}> = ({ active, onAddSuggestion, onDiscussInChat, editor, toolbarWidth }) => {
    const overlay = useAnimatedOverlay(active ? { active, editing: Boolean(editor) } : null);
    const { state } = overlay;
    const rendered = overlay.rendered?.active;
    const toolbarRef = useRef<HTMLDivElement>(null);
    const showDiscuss = Boolean(onDiscussInChat);
    const editorWidth = toolbarWidth == null ? undefined : Math.round(Math.max(220, toolbarWidth) * 1.5);

    React.useLayoutEffect(() => {
        if (!toolbarWidth || !editorWidth || prefersReducedMotion()) return;
        const animation = toolbarRef.current?.animate?.(
            [{ width: `${toolbarWidth}px` }, { width: `${editorWidth}px` }],
            { duration: 195, easing: "cubic-bezier(0.22, 1, 0.36, 1)" },
        );
        return () => animation?.cancel();
    }, [toolbarWidth, editorWidth]);

    React.useLayoutEffect(() => {
        const toolbar = toolbarRef.current;
        if (!toolbar || !rendered) return;
        const initialHeight = toolbar.offsetHeight;
        const position = () => {
            const { x, y } = rendered.point;
            // 使用布局尺寸，避免入场动画的缩放影响定位。
            const width = toolbar.offsetWidth;
            const height = toolbar.offsetHeight;
            const gap = 10;
            // 输入变高时保持原来的展开方向，不从鼠标上方跳到下方。
            const top = y >= initialHeight + gap + 8 ? y - height - gap : y + gap;
            toolbar.style.left = `${Math.max(12, Math.min(x - width / 2, window.innerWidth - width - 12))}px`;
            toolbar.style.top = `${Math.max(8, Math.min(top, window.innerHeight - height - 8))}px`;
        };
        position();
        const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(position);
        observer?.observe(toolbar);
        window.addEventListener("resize", position);
        return () => {
            observer?.disconnect();
            window.removeEventListener("resize", position);
        };
    }, [rendered, showDiscuss, editorWidth]);

    if (!active && overlay.rendered?.editing) return null;
    if (!rendered || typeof document === "undefined") return null;

    return createPortal(
        <div
            role={editor ? "dialog" : "toolbar"}
            style={{ width: editorWidth, maxWidth: "calc(100vw - 24px)", borderRadius: editor ? 19 : undefined }}
            aria-label="选区操作"
            data-aipp-no-selection-toolbar="true"
            data-testid="chat-selection-toolbar"
            data-state={state}
            className="aipp-selection-float fixed z-50 flex items-center gap-1 rounded-full border border-border bg-popover/95 px-1.5 py-1 text-popover-foreground shadow-lg backdrop-blur-sm"
            ref={toolbarRef}
            onMouseDown={editor ? undefined : (event) => {
                // 不清空当前选区、不打断用户选字状态
                event.preventDefault();
            }}
        >
            <div
                className="aipp-selection-actions flex items-center gap-1"
                inert={Boolean(editor)}
                aria-hidden={editor ? true : undefined}
            >
                <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    className="h-7 gap-1 rounded-full px-2.5 text-xs font-medium"
                    data-testid="chat-selection-suggest-btn"
                    onClick={() => {
                        const selection = window.getSelection();
                        onAddSuggestion({
                            active: rendered,
                            range: selection?.rangeCount ? selection.getRangeAt(0).cloneRange() : undefined,
                            toolbarWidth: toolbarRef.current?.offsetWidth ?? 220,
                        });
                    }}
                >
                    <MessageSquarePlus className="size-3.5" />
                    提意见
                </Button>
                {onDiscussInChat && (
                    <>
                        <span className="h-3.5 w-px bg-border" aria-hidden="true" />
                        <Button
                            type="button"
                            size="sm"
                            variant="ghost"
                            className="h-7 gap-1 rounded-full px-2.5 text-xs font-medium"
                            data-testid="chat-selection-discuss-btn"
                            onClick={() => onDiscussInChat(rendered)}
                        >
                            <MessageSquareShare className="size-3.5" />
                            在 Chat 界面讨论
                        </Button>
                    </>
                )}
            </div>
            {editor}
        </div>,
        document.body,
    );
};

export interface SelectionDraftState {
    editingId: number;
    kind: "chat_suggestion" | "chat_quote" | "office_suggestion";
    title: string;
    subtitle?: string;
    previewText: string;
    comment: string;
    point: ViewportPoint;
}

/** 选区提意见 / 编辑已有建议浮窗（定位在视口内，防止被溢出裁切）。 */
export const SelectionSuggestionPopover: React.FC<{
    draft: SelectionDraftState | null;
    onChangeComment: (comment: string) => void;
    onConfirm: () => void;
    onCancel: () => void;
}> = ({ draft, onChangeComment, onConfirm, onCancel }) => {
    const { rendered, state } = useAnimatedOverlay(draft);
    const formRef = useRef<HTMLFormElement>(null);

    useDismissSuggestion(formRef, Boolean(draft), onCancel);

    if (!rendered || typeof document === "undefined") return null;

    const allowEmpty = rendered.kind === "chat_quote";
    const canSubmit = allowEmpty || Boolean(rendered.comment.trim());
    const popoverWidth = 304;
    const left = Math.max(12, Math.min(rendered.point.x + 6, window.innerWidth - popoverWidth - 12));
    const placeBelow = rendered.point.y < window.innerHeight * 0.55;
    const verticalStyle = placeBelow
        ? { top: Math.min(window.innerHeight - 240, Math.max(12, rendered.point.y + 10)) }
        : { bottom: Math.min(window.innerHeight - 240, Math.max(12, window.innerHeight - rendered.point.y + 10)) };

    return createPortal(
        <form
            ref={formRef}
            role="dialog"
            aria-label={rendered.title}
            data-aipp-no-selection-toolbar="true"
            data-testid="chat-selection-popover"
            data-state={state}
            onSubmit={(event) => {
                event.preventDefault();
                if (canSubmit) onConfirm();
            }}
            className="aipp-selection-float fixed z-50 flex max-h-[60vh] w-[304px] max-w-[calc(100vw-24px)] flex-col gap-2 overflow-auto rounded-lg border border-border bg-popover p-3 text-popover-foreground shadow-xl"
            style={{ left, ...verticalStyle }}
        >
            <div className="flex items-center justify-between gap-2">
                <div className="min-w-0">
                    <div className="truncate text-xs font-medium text-foreground">{rendered.title}</div>
                    {rendered.subtitle && (
                        <div className="truncate text-[11px] text-muted-foreground">{rendered.subtitle}</div>
                    )}
                </div>
                <button
                    type="button"
                    aria-label="关闭"
                    onClick={onCancel}
                    className="aipp-icon-button inline-flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground hover:text-foreground"
                >
                    <X className="size-3.5" />
                </button>
            </div>
            <pre className="max-h-20 overflow-auto whitespace-pre-wrap break-words border-l-2 border-border pl-2 font-sans text-xs text-muted-foreground">
                {rendered.previewText}
            </pre>
            <Textarea
                autoFocus
                aria-label="修改意见"
                placeholder={allowEmpty ? "可选：补充你对这段文字的问题或说明" : "写下这处的修改意见"}
                value={rendered.comment}
                onChange={(event) => onChangeComment(event.target.value)}
                onKeyDown={(event) => {
                    if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                        event.preventDefault();
                        if (canSubmit) onConfirm();
                    }
                }}
                className="min-h-16 max-h-28 resize-none text-xs"
            />
            <div className="flex justify-end gap-1.5">
                <Button type="button" size="sm" variant="ghost" className="h-7 px-2.5 text-xs" onClick={onCancel}>
                    取消
                </Button>
                <Button type="submit" size="sm" className="h-7 px-3 text-xs" disabled={!canSubmit}>
                    确定
                </Button>
            </div>
        </form>,
        document.body,
    );
};

/** 输入框顶部的建议 / 选择文本徽章栏。 */
export const ComposerSelectionBar: React.FC<{
    items: readonly ComposerSelectionItem[];
    disabled?: boolean;
    onEdit: (item: ComposerSelectionItem, point: ViewportPoint) => void;
    onRemove: (itemId: number) => void;
}> = ({ items, disabled = false, onEdit, onRemove }) => {
    if (items.length === 0) return null;

    return (
        <div
            className="flex max-h-[68px] flex-wrap items-center gap-1.5 overflow-y-auto py-0.5"
            data-testid="composer-selection-bar"
            data-aipp-no-selection-toolbar="true"
        >
            {items.map((item) => {
                const label = composerSelectionChipLabel(item);
                const tooltip = composerSelectionTitle(item);
                return (
                    <Badge
                        key={item.id}
                        variant="secondary"
                        title={tooltip}
                        className="aipp-selection-chip max-w-[220px] gap-1 py-0.5 pl-2 pr-1 text-xs font-normal"
                        data-testid={`composer-selection-chip-${item.id}`}
                    >
                        <button
                            type="button"
                            disabled={disabled}
                            className="inline-flex min-w-0 items-center gap-1 text-left hover:text-foreground disabled:opacity-50"
                            onClick={(event) => {
                                const rect = event.currentTarget.getBoundingClientRect();
                                onEdit(item, { x: rect.left, y: rect.top });
                            }}
                        >
                            {item.kind === "office_suggestion" ? (
                                <OfficeFormatIcon ext={item.format} className="size-3 shrink-0 text-muted-foreground" />
                            ) : item.kind === "chat_quote" ? (
                                <Quote className="size-3 shrink-0 text-muted-foreground" />
                            ) : (
                                <MessageSquarePlus className="size-3 shrink-0 text-muted-foreground" />
                            )}
                            <span className="truncate">{label}</span>
                        </button>
                        <button
                            type="button"
                            disabled={disabled}
                            aria-label={`删除 ${label}`}
                            title={`删除 ${label}`}
                            className="aipp-icon-button inline-flex size-4 shrink-0 items-center justify-center rounded-full text-muted-foreground hover:bg-muted-foreground/15 hover:text-foreground disabled:opacity-50"
                            onClick={() => onRemove(item.id)}
                        >
                            <X className="size-3" />
                        </button>
                    </Badge>
                );
            })}
        </div>
    );
};

export function createDraftFromExistingItem(item: ComposerSelectionItem, point: ViewportPoint): SelectionDraftState {
    if (item.kind === "office_suggestion") {
        return {
            editingId: item.id,
            kind: "office_suggestion",
            title: `建议 ${item.id} · ${item.fileName}`,
            subtitle: describeSelectionLocation(item.selection),
            previewText: composerSelectionPreviewText(item),
            comment: item.comment,
            point,
        };
    }
    if (item.kind === "chat_quote") {
        return {
            editingId: item.id,
            kind: "chat_quote",
            title: "选择文本",
            subtitle: describeChatSelectionSource(item.selection),
            previewText: composerSelectionPreviewText(item),
            comment: item.comment ?? "",
            point,
        };
    }
    return {
        editingId: item.id,
        kind: "chat_suggestion",
        title: `建议 ${item.id}`,
        subtitle: describeChatSelectionSource(item.selection),
        previewText: composerSelectionPreviewText(item),
        comment: item.comment,
        point,
    };
}

/**
 * 普通聊天、管家私聊、管家群聊共用的划词提意见 + 跨窗讨论 + 输入框徽章编排 Hook。
 */
export function useChatSelectionReview({
    enabled,
    conversationKey,
    composerLabel,
    containerRef,
    resolveMeta,
    onDiscussInChat,
    disabled = false,
}: {
    enabled: boolean;
    conversationKey: string;
    composerLabel: string;
    containerRef: React.RefObject<HTMLElement | null>;
    resolveMeta: (messageEl: HTMLElement) => ResolvedMessageSelectionMeta | null;
    onDiscussInChat?: (active: ActiveTextSelection) => void;
    disabled?: boolean;
}) {
    const {
        items,
        addSelection,
        updateSelection,
        removeSelection,
        clearSelections,
        setSelections,
    } = useConversationSelections(conversationKey);
    const [draft, setDraft] = useState<SelectionDraftState | null>(null);

    const [suggestion, setSuggestion] = useState<InlineSuggestion | null>(null);

    // 切换会话时自动收起未提交的意见浮窗
    useEffect(() => {
        setDraft(null);
        setSuggestion(null);
    }, [conversationKey, enabled]);

    const { activeSelection, clearSelection } = useMessageTextSelection({
        enabled,
        containerRef,
        resolveMeta,
        suspended: Boolean(draft || suggestion),
    });

    const cancelSuggestion = useCallback(() => setSuggestion(null), []);

    const handleDiscuss = useCallback((active: ActiveTextSelection) => {
        clearSelection();
        window.getSelection()?.removeAllRanges();
        onDiscussInChat?.(active);
    }, [clearSelection, onDiscussInChat]);

    const handleEditItem = useCallback((item: ComposerSelectionItem, point: ViewportPoint) => {
        clearSelection();
        setDraft(createDraftFromExistingItem(item, point));
    }, [clearSelection]);

    const handleConfirmDraft = useCallback(() => {
        if (!draft) return;
        const trimmed = draft.comment.trim();
        if (draft.kind !== "chat_quote" && !trimmed) return;
        updateSelection(draft.editingId, trimmed);
        setDraft(null);
    }, [draft, updateSelection]);

    const handleCancelDraft = useCallback(() => {
        setDraft(null);
    }, []);

    const addOfficeSuggestion = useCallback(
        (item: Omit<InlineOfficeSuggestionItem, "id">) => {
            addSelection(item);
            toast.success(`已添加到${composerLabel}输入框`);
        },
        [addSelection, composerLabel],
    );

    const composerApi = useMemo<ChatSelectionComposerApi | null>(
        () => (enabled ? { addOfficeSuggestion, label: composerLabel } : null),
        [addOfficeSuggestion, composerLabel, enabled],
    );

    const selectionBar = items.length > 0 ? (
        <ComposerSelectionBar
            items={items}
            disabled={disabled}
            onEdit={handleEditItem}
            onRemove={removeSelection}
        />
    ) : undefined;

    const overlays = (
        <>
            {enabled && (
                <FloatingSelectionToolbar
                    active={suggestion?.active ?? activeSelection}
                    onAddSuggestion={setSuggestion}
                    toolbarWidth={suggestion?.toolbarWidth}
                    editor={suggestion && (
                        <InlineSuggestionInput
                            range={suggestion.range}
                            onCancel={cancelSuggestion}
                            onConfirm={(comment) => {
                                addSelection({ kind: "chat_suggestion", selection: suggestion.active.selection, comment });
                                setSuggestion(null);
                            }}
                        />
                    )}
                    onDiscussInChat={onDiscussInChat ? handleDiscuss : undefined}
                />
            )}
            <SelectionSuggestionPopover
                draft={draft}
                onChangeComment={(comment) => setDraft((prev) => (prev ? { ...prev, comment } : null))}
                onConfirm={handleConfirmDraft}
                onCancel={handleCancelDraft}
            />
        </>
    );

    return {
        items,
        hasSelectionItems: items.length > 0,
        addSelection,
        updateSelection,
        removeSelection,
        clearSelections,
        setSelections,
        composerApi,
        selectionBar,
        overlays,
    };
}
