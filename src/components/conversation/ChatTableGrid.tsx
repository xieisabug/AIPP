import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { columnLabel, type Bounds, type Cell } from "../file-preview/delimitedData";
import { MIN_COLUMN_WIDTH } from "./chatTableData";

interface Props {
    grid: RefObject<HTMLDivElement | null>;
    rows: string[][];
    widths: number[];
    cell: Cell;
    bounds: Bounds;
    select: (next: Cell, extend: boolean) => void;
}

const gutter = 52;

function fitWidths(widths: number[], available: number) {
    const total = widths.reduce((sum, width) => sum + width, 0);
    if (!total) return [];
    if (available >= total) return widths.map(width => width * available / total);
    // 列太多时允许横向滚动，长说明仍应比短标签宽。
    const floors = widths.map(width => Math.min(width, 240));
    const minimum = floors.reduce((sum, width) => sum + width, 0);
    if (available <= minimum) return floors;
    const ratio = (available - minimum) / (total - minimum);
    return widths.map((width, col) => floors[col] + (width - floors[col]) * ratio);
}

export default function ChatTableGrid({ grid, rows, widths, cell, bounds, select }: Props) {
    const header = useRef<HTMLTableSectionElement>(null);
    const [available, setAvailable] = useState(0);
    const [manual, setManual] = useState<number[] | null>(null);
    const sizes = manual ?? fitWidths(widths, available);
    const resize = useRef<{ x: number; sizes: number[] } | null>(null);
    const dragging = useRef(false);

    useLayoutEffect(() => {
        const port = grid.current!;
        const head = header.current!;
        const measure = () => {
            setAvailable(port.clientWidth - gutter);
            port.style.scrollPaddingTop = head.offsetHeight + "px";
        };
        const observer = new ResizeObserver(measure);
        observer.observe(port);
        observer.observe(head);
        measure();
        return () => observer.disconnect();
    }, [grid]);

    function renderRow(values: string[], row: number) {
        const selected = row >= bounds.top && row <= bounds.bottom;
        return (
            <tr key={row}>
                <th scope="row" data-active={selected}>{row + 1}</th>
                {values.map((value, col) => (
                    <td key={col}
                        role="gridcell"
                        data-row={row}
                        data-col={col}
                        data-current={cell.row === row && cell.col === col}
                        aria-selected={selected && col >= bounds.left && col <= bounds.right}
                        onPointerDown={event => {
                            if (event.button !== 0) return;
                            event.preventDefault();
                            window.getSelection()?.removeAllRanges();
                            grid.current?.focus({ preventScroll: true });
                            dragging.current = true;
                            select({ row, col }, event.shiftKey);
                        }}
                        onPointerEnter={event => {
                            if (dragging.current && event.buttons === 1) select({ row, col }, true);
                        }}
                    >
                        {row === 0 ? <div>{value}</div> : value}
                    </td>
                ))}
            </tr>
        );
    }

    return (
        <div ref={grid} className="chat-sheet-port" tabIndex={0}
            onPointerUp={() => { dragging.current = false; }}
            onPointerLeave={() => { dragging.current = false; }}
            onPointerCancel={() => { dragging.current = false; }}>
            <table role="grid" aria-label="只读表格" aria-readonly="true" aria-multiselectable="true"
                style={{ width: sizes.reduce((sum, width) => sum + width, gutter) }}>
                <colgroup>
                    <col style={{ width: gutter }} />
                    {sizes.map((width, col) => <col key={col} style={{ width }} />)}
                </colgroup>
                <thead ref={header}>
                    <tr>
                        <th />
                        {sizes.map((_, col) => (
                            <th key={col} scope="col" data-active={col >= bounds.left && col <= bounds.right}>
                                {columnLabel(col)}
                                <span className="chat-sheet-resizer" title="拖动调整列宽，双击恢复自动列宽"
                                    onPointerDown={event => {
                                        if (event.button !== 0) return;
                                        event.currentTarget.setPointerCapture(event.pointerId);
                                        resize.current = { x: event.clientX, sizes };
                                    }}
                                    onPointerMove={event => {
                                        const start = resize.current;
                                        if (!start || !event.currentTarget.hasPointerCapture(event.pointerId)) return;
                                        const next = [...start.sizes];
                                        next[col] = Math.max(MIN_COLUMN_WIDTH, next[col] + event.clientX - start.x);
                                        setManual(next);
                                    }}
                                    onLostPointerCapture={() => { resize.current = null; }}
                                    onDoubleClick={() => setManual(null)}
                                />
                            </th>
                        ))}
                    </tr>
                    {rows.length > 0 && renderRow(rows[0], 0)}
                </thead>
                <tbody>{rows.slice(1).map((row, index) => renderRow(row, index + 1))}</tbody>
            </table>
        </div>
    );
}
