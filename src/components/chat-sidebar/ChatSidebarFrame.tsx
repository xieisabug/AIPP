import React, { useState, useEffect, useCallback, useRef } from 'react';
import { cn } from '@/utils/utils';
import { Button } from '@/components/ui/button';
import { PanelRightClose, ExternalLink, ChevronLeft } from 'lucide-react';
import { WINDOW_HEADER_HEIGHT, WindowControls, dragRegionProps, useFramelessTitleBar } from '@/components/window/WindowTitleBar';

export const DEFAULT_SIDEBAR_WIDTH = 320;
export const MIN_SIDEBAR_WIDTH = 200;
export const MAX_SIDEBAR_WIDTH = 500;
export const COLLAPSED_WIDTH = 24;

interface ChatSidebarFrameProps {
    expanded: boolean;
    onToggle: () => void;
    count?: number;
    title?: string;
    /** 会话区太窄：收起条仍占一列，展开后浮在会话上方（点遮罩收起），不再挤压消息列表。 */
    overlay?: boolean;
    /** 挂在占位列上，用来测量会话区宽度（父元素）。 */
    rootRef?: React.Ref<HTMLDivElement>;
    className?: string;
    onOpenWindow?: () => void;
    showWindowControls?: boolean;
    onExpandChange?: (expanded: boolean, width: number) => void;
    children: React.ReactNode;
}

export function ChatSidebarFrame({ expanded: isExpanded, onToggle: handleToggle, count: dataCount = 0,
    title = "会话详情", overlay = false, rootRef, className, onOpenWindow, showWindowControls = false,
    onExpandChange, children }: ChatSidebarFrameProps) {
    const framelessTitleBar = useFramelessTitleBar();
    const canDragHeader = showWindowControls && framelessTitleBar;
    const headerDrag = dragRegionProps(canDragHeader);
    const [sidebarWidth, setSidebarWidth] = useState(DEFAULT_SIDEBAR_WIDTH);
    const [isResizing, setIsResizing] = useState(false);
    const resizeRef = useRef<{ startX: number; startWidth: number } | null>(null);

    // Notify parent when expansion state or width changes
    useEffect(() => {
        onExpandChange?.(isExpanded, isExpanded && !overlay ? sidebarWidth : COLLAPSED_WIDTH);
    }, [isExpanded, sidebarWidth, onExpandChange, overlay]);

    // Handle resize drag
    const handleResizeStart = useCallback((e: React.MouseEvent) => {
        e.preventDefault();
        setIsResizing(true);
        resizeRef.current = { startX: e.clientX, startWidth: sidebarWidth };
    }, [sidebarWidth]);

    useEffect(() => {
        if (!isResizing) return;

        const handleMouseMove = (e: MouseEvent) => {
            if (!resizeRef.current) return;
            // Dragging left increases width (since sidebar is on the right)
            const delta = resizeRef.current.startX - e.clientX;
            const newWidth = Math.min(MAX_SIDEBAR_WIDTH, Math.max(MIN_SIDEBAR_WIDTH, resizeRef.current.startWidth + delta));
            setSidebarWidth(newWidth);
        }

        const handleMouseUp = () => {
            setIsResizing(false);
            resizeRef.current = null;
        }

        document.addEventListener('mousemove', handleMouseMove);
        document.addEventListener('mouseup', handleMouseUp);

        return () => {
            document.removeEventListener('mousemove', handleMouseMove);
            document.removeEventListener('mouseup', handleMouseUp);
        };
    }, [isResizing]);

    const collapsedToggle = (
        <button type="button" aria-label="展开会话详情" title="展开会话详情"
            className="absolute inset-0 flex items-center justify-center cursor-pointer hover:bg-muted/50 transition-colors rounded-l-lg border-l border-border"
            onClick={handleToggle}
            data-aipp-slot="chat-inline-sidebar-collapsed-toggle"
        >
            <div className="flex flex-col items-center gap-2">
                <ChevronLeft className="h-4 w-4 text-muted-foreground" />
                {dataCount > 0 && (
                    <span className="text-xs text-muted-foreground writing-mode-vertical">
                        {dataCount}
                    </span>
                )}
            </div>
        </button>
    );

    // 首帧就按展开宽度排版，只做淡入，避免文字在收起条的 24px 宽度内逐字换行。
    const panel = (
        <div className="h-full flex flex-col bg-background border-l border-border rounded-l-lg overflow-hidden motion-safe:animate-in motion-safe:fade-in-0"
            data-aipp-slot="chat-inline-sidebar-expanded">
            {/* Resize handle */}
            <div
                className={cn(
                    "absolute left-0 top-0 bottom-0 w-1 cursor-ew-resize z-10 transition-colors",
                    "hover:bg-primary/50",
                    isResizing && "bg-primary/50"
                )}
                onMouseDown={handleResizeStart}
                data-aipp-slot="chat-inline-sidebar-resize-handle"
            />

            {/* Header */}
            <div
                className={cn(
                    "flex flex-none items-center justify-between border-b border-border pl-4 pr-3",
                    canDragHeader && "select-none",
                )}
                style={{ height: WINDOW_HEADER_HEIGHT }}
                {...headerDrag}
                data-aipp-slot="chat-inline-sidebar-header"
            >
                <span className="truncate text-sm font-medium" {...headerDrag} data-aipp-slot="chat-inline-sidebar-title">{title}</span>
                <div className="flex items-center gap-1 self-stretch" {...headerDrag}>
                    {onOpenWindow && <Button
                        variant="ghost"
                        size="icon"
                        className="h-7 w-7"
                        onClick={onOpenWindow}
                        title="在新窗口打开"
                        data-aipp-slot="chat-inline-sidebar-open-window"
                    >
                        <ExternalLink className="h-4 w-4" />
                    </Button>}
                    <Button
                        variant="ghost"
                        size="icon"
                        className="h-7 w-7"
                        onClick={handleToggle}
                        title="收起"
                        data-aipp-slot="chat-inline-sidebar-collapse"
                    >
                        <PanelRightClose className="h-4 w-4" />
                    </Button>
                    {/* 详情栏展开时窗口控制按钮从会话标题栏移到这里，与上面两个按钮同排 */}
                    {showWindowControls && <WindowControls className="ml-2" />}
                </div>
            </div>

            {/* Content */}
            <div className="flex flex-1 min-h-0 flex-col overflow-hidden" data-aipp-slot="chat-inline-sidebar-content">
                {children}
            </div>
        </div>
    );

    if (overlay) {
        // 收起条留在原位占一列；遮罩与浮层相对会话区（父元素须是 relative）定位，不参与 flex 排布。
        return <>
            <div ref={rootRef} className="relative h-full flex-shrink-0" style={{ width: COLLAPSED_WIDTH }} data-aipp-slot="chat-inline-sidebar">
                {collapsedToggle}
            </div>
            {isExpanded && <>
                <div aria-hidden className="absolute inset-0 z-20 bg-black/10 motion-safe:animate-in motion-safe:fade-in-0" onClick={handleToggle} data-aipp-slot="chat-inline-sidebar-backdrop" />
                <div className={cn("absolute inset-y-0 right-0 z-30 max-w-full shadow-lg", className)} style={{ width: sidebarWidth }}
                    data-aipp-slot="chat-inline-sidebar-overlay">
                    {panel}
                </div>
            </>}
        </>;
    }

    return (
        <div
            ref={rootRef}
            className={cn("relative flex-shrink-0 h-full", className)}
            style={{ width: isExpanded ? sidebarWidth : COLLAPSED_WIDTH }}
            data-aipp-slot="chat-inline-sidebar"
        >
            {isExpanded ? panel : collapsedToggle}
        </div>
    );
}
