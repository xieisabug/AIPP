import React from 'react';
import type { Message } from '@/data/Conversation';
import { isSendMotionRunning } from './sendMotion';

export interface SendLayout { height: number; scrollTop: number; scrollHeight: number; viewportHeight: number; anchorId?: string; anchorTop?: number }
/** React's pre-mutation lifecycle preserves the actual old layout, including resizes. */
export class SendLayoutSnapshot extends React.Component<React.HTMLAttributes<HTMLDivElement> & {
    snapshotKey: string;
    wrapperRef: React.RefObject<HTMLDivElement | null>;
    container: HTMLDivElement | null;
    snapshotRef: React.RefObject<SendLayout | null>;
    syncedMessages?: Message[];
    restoreVirtualAnchor?: (layout: SendLayout) => boolean;
    onScrollStateChange?: (container: HTMLDivElement) => void;
}> {
    getSnapshotBeforeUpdate(previous: Readonly<typeof this.props>) {
        const {wrapperRef, container, snapshotRef, syncedMessages} = this.props;
        const syncing = !!syncedMessages && previous.syncedMessages !== syncedMessages;
        if (!syncing && previous.snapshotKey === this.props.snapshotKey) return null;
        if (!wrapperRef.current || !container) return null;
        if (syncing && (isSendMotionRunning() || container.dataset.sendPhase)) return null;
        const viewport = container.getBoundingClientRect();
        // A second reset can follow before any new message. Measure the visible
        // divider itself, not the viewport-sized space reserved below it.
        const anchor = [...container.querySelectorAll<HTMLElement>('[data-message-item], [data-aipp-slot="butler-context-reset"]')].filter(row => {
            if (row.parentElement?.closest('[data-message-item]')) return false;
            const rect = row.getBoundingClientRect();
            return rect.bottom > viewport.top && rect.top < viewport.bottom;
        }).at(-1);
        const layout = {
            anchorId: anchor?.dataset.messageId ?? anchor?.parentElement?.dataset.resetRow,
            anchorTop: anchor ? anchor.getBoundingClientRect().top - viewport.top : undefined,
            height: wrapperRef.current.getBoundingClientRect().height,
            scrollTop: container.scrollTop,
            scrollHeight: container.scrollHeight,
            viewportHeight: container.clientHeight - parseFloat(getComputedStyle(container).paddingTop || "0") - parseFloat(getComputedStyle(container).paddingBottom || "0"),
        };
        if (syncing) return layout;
        snapshotRef.current = layout;
        return null;
    }
    componentDidUpdate(_previous: Readonly<typeof this.props>, _state: unknown, layout: SendLayout | null) {
        const { container, onScrollStateChange } = this.props;
        if (!layout || !container || container.dataset.sendPhase || isSendMotionRunning()) return;
        if (this.props.restoreVirtualAnchor?.(layout)) return;
        // Keep the same visible message in place even if a remote edit above it changes height.
        if (layout.scrollHeight - layout.scrollTop - container.clientHeight <= 2) {
            container.scrollTop = container.scrollHeight - container.clientHeight;
        } else {
            const row = layout.anchorId && container.querySelector<HTMLElement>(`[data-message-item][data-message-id="${layout.anchorId}"]`);
            container.scrollTop = row && layout.anchorTop !== undefined
                ? container.scrollTop + row.getBoundingClientRect().top - container.getBoundingClientRect().top - layout.anchorTop
                : layout.scrollTop;
        }
        onScrollStateChange?.(container);
    }
    render() {
        const { wrapperRef, container: _container, snapshotRef: _snapshot, snapshotKey: _key,
            syncedMessages: _messages, restoreVirtualAnchor: _restore, onScrollStateChange: _scroll, ...props } = this.props;
        return <div {...props} ref={wrapperRef} />;
    }
}
