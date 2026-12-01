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
    expansion?: { expanded: boolean; onToggle: () => void };
    onOpenWindow?: () => void;
    onExpandChange?: (isExpanded: boolean, width: number) => void;
    /** 固定在详情最顶上的面板（如 Agent 工作区），不参与下方分区的高度分配 */
    topPanel?: React.ReactNode;
    /** 详情栏贴着窗口右上角（聊天窗口）：展开时头部末尾显示 Windows 窗口控制按钮，空白处可拖动窗口。 */
    showWindowControls?: boolean;
}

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
    expansion,
    title,
    onLocateSource,
}: ChatSidebarProps<T>) {
    const [isExpanded, setIsExpanded] = useState(false);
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

    // Auto-expand when first data arrives
    useEffect(() => {
        if (!expansion && hasData && !hasAutoExpanded && conversationId) {
            setIsExpanded(true);
            setHasAutoExpanded(true);
        }
    }, [hasData, hasAutoExpanded, conversationId, expansion]);

    // Auto-expand when a focus-context request arrives so the target item is visible.
    useEffect(() => {
        if (focusedContextId) {
            setIsExpanded(true);
        }
    }, [focusedContextId]);

    const handleToggle = useCallback(() => {
        setIsExpanded(prev => !prev);
    }, []);

    // Don't render anything if no conversation is selected
    if (!conversationId) {
        return null;
    }

    return (
        <ChatSidebarFrame expanded={expansion?.expanded ?? isExpanded} onToggle={expansion?.onToggle ?? handleToggle}
            title={title} headerToggle={!!expansion} count={dataCount}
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
                onArtifactClick={onArtifactClick}
                onLocateSource={onLocateSource}
                onContextClick={onContextClick}
                onPreviewFileClick={onPreviewFileClick}
            />
        </ChatSidebarFrame>
    );
};

export default React.memo(ChatSidebar) as typeof ChatSidebar;
