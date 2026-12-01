import React, { useState, useEffect, useCallback, useRef } from 'react';
import { ChatSidebarFrame } from './ChatSidebarFrame';
export { DEFAULT_SIDEBAR_WIDTH, MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH, COLLAPSED_WIDTH } from './ChatSidebarFrame';
import ChatSidebarContent, { type ChatSidebarContentProps } from './ChatSidebarContent';
import type { SidebarArtifact } from './types';
interface ChatSidebarProps<T extends SidebarArtifact> extends Pick<ChatSidebarContentProps<T>,
    "todos" | "artifacts" | "contextItems" | "pluginList" | "focusedContextId" | "onArtifactClick" | "onContextClick" | "onPreviewFileClick" | "onLocateSource"> {
    conversationId: string;
    toggleRequestVersion?: number;
    className?: string;
    title?: string;
    onOpenWindow?: () => void;
    onExpandChange?: (isExpanded: boolean, width: number) => void;
    /** 固定在详情最顶上的面板（如 Agent 工作区），不参与下方分区的高度分配 */
    topPanel?: React.ReactNode;
    /** 详情栏贴着窗口右上角（聊天窗口）：展开时头部末尾显示 Windows 窗口控制按钮，空白处可拖动窗口。 */
    showWindowControls?: boolean;
}

/** 会话区（详情栏的父元素）窄于此宽度时详情栏改为浮层，不再挤压消息列表。 */
export const SIDEBAR_OVERLAY_BELOW_WIDTH = 720;
type SidebarLayout = "measuring" | "inline" | "overlay";

function ChatSidebar<T extends SidebarArtifact>({
    todos,
    artifacts,
    contextItems,
    conversationId,
    pluginList = [],
    toggleRequestVersion,
    className,
    focusedContextId,
    onOpenWindow,
    onArtifactClick,
    onContextClick,
    onPreviewFileClick,
    onExpandChange,
    topPanel,
    showWindowControls = false,
    title,
    onLocateSource,
}: ChatSidebarProps<T>) {
    const [isExpanded, setIsExpanded] = useState(false);
    const [layout, setLayout] = useState<SidebarLayout>("measuring");
    const overlay = layout === "overlay";
    // 量父元素（整个会话区）而不是自身：详情栏展开/收起不会改变它，不会来回切换。
    const measureParent = useCallback((node: HTMLDivElement | null) => {
        const parent = node?.parentElement;
        if (!parent) return;
        const measure = () => {
            const width = parent.clientWidth;
            setLayout(width > 0 && width < SIDEBAR_OVERLAY_BELOW_WIDTH ? "overlay" : "inline");
        };
        measure();
        if (typeof ResizeObserver === "undefined") return;
        const observer = new ResizeObserver(measure);
        observer.observe(parent);
        return () => observer.disconnect();
    }, []);
    const [hasAutoExpanded, setHasAutoExpanded] = useState(false);
    const prevConversationId = useRef(conversationId);
    const lastToggleRequestVersion = useRef(toggleRequestVersion);
    // Check if there's any data to display
    const hasData = todos.length > 0 || artifacts.length > 0 || contextItems.length > 0;
    const dataCount = todos.length + artifacts.length + contextItems.length;

    // Reset auto-expand state when conversation changes
    useEffect(() => {
        if (conversationId !== prevConversationId.current) {
            setHasAutoExpanded(false);
            setIsExpanded(false);
            prevConversationId.current = conversationId;
        }
    }, [conversationId]);

    useEffect(() => {
        if (toggleRequestVersion === undefined) {
            return;
        }
        if (toggleRequestVersion !== lastToggleRequestVersion.current) {
            setIsExpanded((prev) => !prev);
            lastToggleRequestVersion.current = toggleRequestVersion;
        }
    }, [toggleRequestVersion]);

    // Auto-expand when first data arrives; an overlay would cover the conversation, so wait for room.
    useEffect(() => {
        if (layout === "inline" && hasData && !hasAutoExpanded && conversationId) {
            setIsExpanded(true);
            setHasAutoExpanded(true);
        }
    }, [hasData, hasAutoExpanded, conversationId, layout]);

    // Shrinking into overlay mode must not leave the panel covering the conversation.
    useEffect(() => {
        if (overlay) setIsExpanded(false);
    }, [overlay]);

    // Auto-expand when a focus-context request arrives so the target item is visible.
    useEffect(() => {
        if (focusedContextId) {
            setIsExpanded(true);
        }
    }, [focusedContextId]);

    const handleToggle = useCallback(() => {
        setIsExpanded(prev => !prev);
    }, []);

    // 浮层像移动端详情面板一样：对某一项操作（打开、预览、定位）后收起，让出会话。
    const dismissing = <A extends unknown[]>(handler?: (...args: A) => void) =>
        handler && overlay ? (...args: A) => { setIsExpanded(false); handler(...args); } : handler;

    // Don't render anything if no conversation is selected
    if (!conversationId) {
        return null;
    }

    return (
        <ChatSidebarFrame expanded={isExpanded} onToggle={handleToggle} rootRef={measureParent}
            title={title} overlay={overlay} count={dataCount}
            className={className} showWindowControls={showWindowControls} onOpenWindow={onOpenWindow}
            onExpandChange={onExpandChange}>
            {topPanel}
            <ChatSidebarContent
                className="min-h-0 flex-1"
                separatePlan={Boolean(topPanel)}
                todos={todos}
                artifacts={artifacts}
                contextItems={contextItems}
                pluginList={pluginList}
                conversationId={conversationId}
                focusedContextId={focusedContextId}
                onArtifactClick={dismissing(onArtifactClick)}
                onLocateSource={dismissing(onLocateSource)}
                onContextClick={dismissing(onContextClick)}
                onPreviewFileClick={dismissing(onPreviewFileClick)}
            />
        </ChatSidebarFrame>
    );
};

export default React.memo(ChatSidebar) as typeof ChatSidebar;
