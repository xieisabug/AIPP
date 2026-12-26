import { useMemo, useRef, useState, type KeyboardEvent } from "react";
import { ChevronDown, ChevronUp, Copy, Download, Search, Table2, X } from "lucide-react";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog, DialogClose, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { conversationExportService } from "@/services/conversationExportService";
import { sanitizeFilename } from "@/utils/exportFormatters";
import { columnLabel, selectionBounds, type Cell } from "../file-preview/delimitedData";
import "../file-preview/delimitedTable.css";
import { copyTableRange, encodeTable, type ChatTableSnapshot } from "./chatTableData";
import ChatTableGrid from "./ChatTableGrid";
import "./chatTablePreview.css";

interface Props {
    snapshot: ChatTableSnapshot;
    onClose: () => void;
    returnFocus: () => void;
}

const origin = { row: 0, col: 0 };

export default function ChatTablePreview({ snapshot, onClose, returnFocus }: Props) {
    const { title, rows, widths } = snapshot;
    const grid = useRef<HTMLDivElement>(null);
    const search = useRef<HTMLInputElement>(null);
    const [cell, setCell] = useState(origin);
    const [anchor, setAnchor] = useState(origin);
    const [query, setQuery] = useState("");
    const [exporting, setExporting] = useState(false);
    const bounds = selectionBounds(anchor, cell);
    const selectedCount = (bounds.right - bounds.left + 1) * (bounds.bottom - bounds.top + 1);

    function select(next: Cell, extend = false, scroll = false) {
        const row = Math.max(0, Math.min(rows.length - 1, next.row));
        const col = Math.max(0, Math.min(widths.length - 1, next.col));
        setCell({ row, col });
        if (!extend) setAnchor({ row, col });
        if (scroll) {
            grid.current?.querySelector<HTMLElement>(`[data-row="${row}"][data-col="${col}"]`)
                ?.scrollIntoView({ block: "nearest", inline: "nearest" });
        }
    }

    const matches = useMemo(() => {
        const hits: Cell[] = [];
        const needle = query.toLowerCase();
        if (needle) {
            rows.forEach((values, row) => values.forEach((value, col) => {
                if (value.toLowerCase().includes(needle)) hits.push({ row, col });
            }));
        }
        return hits;
    }, [query, rows]);
    const matchIndex = matches.findIndex(hit => hit.row === cell.row && hit.col === cell.col);

    function find(direction: number) {
        if (!matches.length) return;
        const start = matchIndex < 0 && direction < 0 ? 0 : matchIndex;
        select(matches[(start + direction + matches.length) % matches.length], false, true);
    }

    async function copy() {
        try {
            await writeText(copyTableRange(rows, bounds));
            toast.success("已复制选区");
        } catch (error) {
            toast.error(`复制选区失败，${error}`);
        }
    }

    async function save(format: "xlsx" | "csv") {
        setExporting(true);
        try {
            const bytes = await encodeTable(snapshot, format);
            const name = sanitizeFilename(title) || "表格";
            const path = await conversationExportService.saveFile(bytes, `${name}.${format}`, [
                { name: format.toUpperCase(), extensions: [format] },
            ]);
            if (path) conversationExportService.showExportSuccess(format.toUpperCase(), path);
        } catch (error) {
            toast.error(`表格导出失败，${error}`);
        } finally {
            setExporting(false);
        }
    }

    function keyDown(event: KeyboardEvent) {
        event.stopPropagation();
        if (event.nativeEvent.isComposing) return;
        const mod = event.ctrlKey || event.metaKey;
        if (mod && event.key.toLowerCase() === "f") {
            event.preventDefault();
            search.current?.focus();
            search.current?.select();
            return;
        }
        if (event.target === search.current) {
            if (event.key === "Enter") find(event.shiftKey ? -1 : 1);
            return;
        }
        if (mod && event.key.toLowerCase() === "c") {
            if (window.getSelection()?.toString()) return;
            event.preventDefault();
            void copy();
            return;
        }
        if (event.target !== grid.current) return;
        const next = { ...cell };
        switch (event.key) {
            case "ArrowLeft": next.col--; break;
            case "ArrowRight": next.col++; break;
            case "ArrowUp": next.row--; break;
            case "ArrowDown": next.row++; break;
            case "Home": next.col = 0; break;
            case "End": next.col = widths.length - 1; break;
            default: return;
        }
        event.preventDefault();
        select(next, event.shiftKey, true);
    }

    return (
        <Dialog open onOpenChange={open => { if (!open) onClose(); }}>
            <DialogContent
                className="flex h-full max-w-none flex-col gap-0 overflow-hidden rounded-none border-0 p-0 sm:max-w-none"
                aria-describedby={undefined}
                showCloseButton={false}
                disableAnimation
                data-aipp-no-selection-toolbar
                onOpenAutoFocus={event => { event.preventDefault(); grid.current?.focus({ preventScroll: true }); }}
                onCloseAutoFocus={event => { event.preventDefault(); returnFocus(); }}
                onContextMenu={event => event.stopPropagation()}
                onClick={event => event.stopPropagation()}
                onKeyDown={keyDown}
            >
                <div className="aipp-sheet chat-table-preview">
                    <header className="flex flex-wrap items-center gap-2 border-b px-4 py-3">
                        <DialogTitle className="mr-auto flex min-w-32 flex-1 items-center gap-2 text-base">
                            <Table2 className="size-5 shrink-0 text-[var(--sheet-green)]" />
                            <span className="truncate">{title}</span>
                        </DialogTitle>
                        <div className="sheet-find">
                            <Search className="size-4" />
                            <input ref={search} placeholder="查找表格内容" aria-label="查找表格内容"
                                value={query} onChange={e => setQuery(e.target.value)} />
                            {query && <span role="status" className="whitespace-nowrap text-xs">
                                {!matches.length ? "无匹配" : matchIndex < 0 ? `${matches.length} 项` : `${matchIndex + 1} / ${matches.length}`}
                            </span>}
                            <Button variant="ghost" size="icon" className="size-8" iconLabel="上一个匹配"
                                disabled={!matches.length} onClick={() => find(-1)}><ChevronUp /></Button>
                            <Button variant="ghost" size="icon" className="size-8" iconLabel="下一个匹配"
                                disabled={!matches.length} onClick={() => find(1)}><ChevronDown /></Button>
                        </div>
                        <Button variant="outline" size="sm" onClick={copy}><Copy />复制选区</Button>
                        <DropdownMenu>
                            <DropdownMenuTrigger asChild>
                                <Button variant="outline" size="sm" disabled={exporting}>
                                    <Download />{exporting ? "导出中…" : "导出"}<ChevronDown />
                                </Button>
                            </DropdownMenuTrigger>
                            <DropdownMenuContent align="end">
                                <DropdownMenuItem onSelect={() => void save("xlsx")}>Excel 工作簿 (.xlsx)</DropdownMenuItem>
                                <DropdownMenuItem onSelect={() => void save("csv")}>CSV 文件 (.csv)</DropdownMenuItem>
                            </DropdownMenuContent>
                        </DropdownMenu>
                        <DialogClose asChild>
                            <Button variant="ghost" size="icon" iconLabel="关闭表格预览"><X /></Button>
                        </DialogClose>
                    </header>
                    <div className="sheet-value">
                        <b>{columnLabel(cell.col)}{cell.row + 1}</b>
                        <div>{rows[cell.row]?.[cell.col]}</div>
                    </div>
                    <ChatTableGrid grid={grid} rows={rows} widths={widths} cell={cell} bounds={bounds} select={select} />
                    <footer className="sheet-footer">
                        只读　·　{rows.length} 行 × {widths.length} 列
                        <span>已选 {selectedCount} 个单元格</span>
                    </footer>
                </div>
            </DialogContent>
        </Dialog>
    );
}
