import React, { memo } from "react";
import type { Message } from "@/data/Conversation";
import { isSendMotionRunning } from "./sendMotion";
import MessageItem from "../MessageItem";
import { ButlerQuoteContext } from "../butler/ButlerQuote";
import { exchangeEntry } from "./useMessageListElements";
import { LAST_REPLY_CONTAINER_MIN_HEIGHT } from "./layoutConstants";
import { findVisibleRange, VIRTUAL_ROW_GAP_PX as GAP } from "./virtualizedMessageListLayout";

interface Props {
    rows: Message[];
    container: HTMLDivElement | null;
    highlight: Set<number>;
    target: number | null;
    empty: boolean;
    actions?: (row: Message) => React.ReactNode;
}

const HistoryRow = memo(function HistoryRow({ row, highlighted, actions, latestReset }: {
    actions: Props["actions"];
    row: Message;
    highlighted: boolean;
    latestReset: boolean;
}) {
    return <div className="flow-root shrink-0" data-reset-row={row.id}
        style={latestReset ? { minHeight: LAST_REPLY_CONTAINER_MIN_HEIGHT } : undefined}>
        {row.message_type === "butler_reset" ? (
            <div className="flex items-center justify-center gap-3 py-1 text-xs text-muted-foreground"
                data-aipp-slot="butler-context-reset">
                <span className="w-12 border-t" />{row.content}<span className="w-12 border-t" />
            </div>
        ) : row.butler_posts || row.butler_interaction || row.message_type === "butler_report"
            ? <ButlerQuoteContext.Provider value={null}>{exchangeEntry(row).messageElement}</ButlerQuoteContext.Provider>
            : <MessageItem message={row} messageActions={actions?.(row)} conversationId={row.conversation_id} shouldShowShineBorder={highlighted} />}
    </div>;
});

const OVERSCAN = 480;
type Range = { skip: number; end: number };
type Anchor = { node: Element; offset: number; bottom: boolean };

// Count from the newest row: prepending pages leaves all existing indices intact.
// Only the visible range and a small overscan are mounted. The rest is represented
// by two paddings, including messages that have never been measured.
export class ResetHistoryPrefix extends React.PureComponent<Props, Range> {
    state = { skip: 0, end: 10 };
    private root = React.createRef<HTMLDivElement>();
    private heights = new Map<number, number>();
    private layout = { heights: [] as number[], tops: [0], totalHeight: 0 };
    private dirtyFrom = 0;
    private indexed?: Message[];
    private expandedResetId?: number;
    private anchor?: Anchor;
    private resize = new ResizeObserver(() => {
        this.restore(this.anchor);
        this.measure();
        this.onScroll();
    });

    private index() {
        const { rows, empty } = this.props;
        const { heights, tops } = this.layout;
        const last = rows.at(-1);
        const expandedResetId = empty && last?.message_type === "butler_reset" ? last.id : undefined;
        if (this.expandedResetId !== expandedResetId) {
            // Sending while reading older history can leave the reset row unmounted.
            // Drop its viewport-sized measurement before calculating the new padding.
            if (this.expandedResetId !== undefined) this.heights.delete(this.expandedResetId);
            this.expandedResetId = expandedResetId;
            this.dirtyFrom = 0;
        }
        if (this.indexed !== rows) {
            this.indexed = rows;
            this.dirtyFrom = 0;
            heights.length = rows.length;
            tops.length = rows.length;
        }
        // Previously measured rows nearer the tail keep the same offsets.
        if (this.dirtyFrom === rows.length) return this.layout;
        for (let i = this.dirtyFrom; i < rows.length; i++) {
            const row = rows[rows.length - i - 1];
            heights[i] = this.heights.get(row.id) ?? (row.message_type === "butler_reset" ? 24 : 104);
            tops[i] = i === 0 ? 0 : tops[i - 1] + heights[i - 1] + GAP;
        }
        this.dirtyFrom = rows.length;
        this.layout.totalHeight = tops[rows.length - 1] + heights[rows.length - 1];
        return this.layout;
    }

    private searchRange() {
        const { rows, target } = this.props;
        if (target == null) return;
        const index = rows.findIndex(row => row.id === target);
        if (index < 0) return;
        const distance = rows.length - index;
        return { skip: Math.max(0, distance - 7), end: Math.min(rows.length, distance + 6) };
    }

    private measure() {
        const root = this.root.current;
        if (!root) return;
        const first = this.searchRange()?.skip ?? this.state.skip;
        for (const row of root.children) {
            const id = Number(row.getAttribute("data-reset-row"));
            const height = row.getBoundingClientRect().height;
            if (height > 0 && height !== this.heights.get(id)) {
                this.heights.set(id, height);
                this.dirtyFrom = Math.min(this.dirtyFrom, first);
            }
        }
    }

    private capture(): Anchor | undefined {
        const root = this.root.current;
        const { container } = this.props;
        if (!root || !container) return;
        const top = container.getBoundingClientRect().top;
        const bounds = root.getBoundingClientRect();
        const bottom = container.scrollHeight - container.scrollTop - container.clientHeight < 2;
        for (const row of root.children) {
            const rect = row.getBoundingClientRect();
            if (rect.bottom <= top) continue;
            // An image can finish loading inside a partially visible long reply.
            // Track the paragraph the user is reading rather than its bubble.
            if (rect.top < top) {
                for (const block of row.querySelectorAll("p,pre,li,table,h1,h2,h3,blockquote")) {
                    const y = block.getBoundingClientRect().top;
                    if (y >= top) return { node: block, offset: y - bounds.top, bottom };
                }
            }
            return { node: row, offset: rect.top - bounds.top, bottom };
        }
        return { node: root, offset: bounds.height, bottom };
    }

    private restore(anchor?: Anchor) {
        const root = this.root.current;
        const { container } = this.props;
        if (!root || !container || !anchor?.node.isConnected || isSendMotionRunning() || container.dataset.sendPhase) return;
        const bounds = root.getBoundingClientRect();
        const offset = anchor.node === root ? bounds.height : anchor.node.getBoundingClientRect().top - bounds.top;
        const delta = offset - anchor.offset;
        if (anchor.bottom && this.props.empty) container.scrollTop = container.scrollHeight;
        else if (Math.abs(delta) >= 0.5) container.scrollTop += delta;
    }

    private onScroll = () => {
        const { container } = this.props;
        const root = this.root.current;
        if (!root || !container || !container.clientHeight) return;
        this.anchor = this.capture();
        if (container.dataset.sendPhase || isSendMotionRunning()) return;
        const viewport = container.getBoundingClientRect();
        const bottom = root.getBoundingClientRect().bottom;
        const { startIndex, endIndex } = findVisibleRange(
            this.index(), bottom - viewport.bottom, container.clientHeight, OVERSCAN,
        );
        const { skip, end } = this.searchRange() ?? { skip: startIndex, end: endIndex };
        if (skip !== this.state.skip || end !== this.state.end) this.setState({ skip, end });
    };

    private observe() {
        const root = this.root.current;
        if (!root) return;
        this.resize.disconnect();
        this.resize.observe(root);
        for (const child of root.children) this.resize.observe(child);
        this.measure();
        this.onScroll();
    }

    componentDidMount() {
        const { container, empty } = this.props;
        if (!container) return;
        const added = (this.root.current?.offsetHeight ?? 0) + (parseFloat(getComputedStyle(container).rowGap) || 0);
        const atBottom = container.scrollHeight - added - container.clientHeight - container.scrollTop <= 2;
        container.scrollTop = empty || atBottom ? container.scrollHeight : container.scrollTop + added;
        container.addEventListener("scroll", this.onScroll, { passive: true });
        this.observe();
    }

    componentWillUnmount() {
        this.resize.disconnect();
        this.props.container?.removeEventListener("scroll", this.onScroll);
    }

    getSnapshotBeforeUpdate() {
        return this.capture() ?? null;
    }

    componentDidUpdate(previous: Props, _state: Range, snapshot: Anchor | null) {
        if (previous.container !== this.props.container) {
            previous.container?.removeEventListener("scroll", this.onScroll);
            this.props.container?.addEventListener("scroll", this.onScroll, { passive: true });
        }
        if (snapshot && previous.empty === this.props.empty && !this.props.target) this.restore(snapshot);
        this.observe();
    }

    render() {
        const { rows, highlight, actions } = this.props;
        const { tops, totalHeight } = this.index();
        const range = this.searchRange() ?? this.state;
        const skip = Math.min(range.skip, rows.length - 1);
        const end = Math.min(range.end, rows.length);
        return <div ref={this.root} className="flex flex-none flex-col" style={{
            gap: GAP, paddingTop: end === rows.length ? 0 : totalHeight + GAP - tops[end],
            paddingBottom: tops[skip],
        }}>
            {rows.slice(rows.length - end, rows.length - skip).map(row => (
                <HistoryRow key={row.id} row={row} actions={actions} highlighted={highlight.has(row.id)}
                    latestReset={row.id === this.expandedResetId} />
            ))}
        </div>;
    }
}
