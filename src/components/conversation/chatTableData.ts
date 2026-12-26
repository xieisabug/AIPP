import type { Bounds } from "../file-preview/delimitedData";

export interface ChatTableSnapshot {
    title: string;
    rows: string[][];
    widths: number[];
}

export const MIN_COLUMN_WIDTH = 112;

function cellText(cell: HTMLTableCellElement) {
    if (!cell.childElementCount) return cell.textContent ?? "";
    const copy = cell.cloneNode(true) as HTMLElement;
    copy.querySelectorAll('button, [aria-hidden="true"], [hidden]').forEach(node => node.remove());
    copy.querySelectorAll("br").forEach(node => node.replaceWith("\n"));
    copy.querySelectorAll("img").forEach(node => node.replaceWith(node.alt));
    return copy.textContent ?? "";
}

// 对当前渲染出来的表格取一次快照。流式后续内容不改变正在阅读的选区。
export function readChatTable(table: HTMLTableElement): ChatTableSnapshot {
    const headings = table.closest(".prose")?.querySelectorAll("h1,h2,h3,h4,h5,h6") ?? [];
    let title = "表格预览";
    for (const heading of headings) {
        if (heading.compareDocumentPosition(table) & Node.DOCUMENT_POSITION_FOLLOWING) {
            title = heading.textContent?.trim() || title;
        }
    }
    const rows = Array.from(table.rows, row => Array.from(row.cells, cellText));
    const widths: number[] = [];
    for (const row of rows) {
        row.forEach((value, col) => {
            // 估算中英文宽度，不在消息里逐个触发布局测量。
            const units = value.slice(0, 70).replace(/[^\x00-\xff]/g, "xx").length;
            const width = Math.min(540, 36 + units * 8);
            widths[col] = Math.max(widths[col] ?? MIN_COLUMN_WIDTH, width);
        });
    }
    for (const row of rows) {
        while (row.length < widths.length) row.push("");
    }
    return { title, rows, widths };
}

// Excel 可能把外部文本识别为公式。XLSX 直接声明字符串类型，分隔文本单独保护。
function delimitedCell(text: string, delimiter: string) {
    const formula = /^\s*[=+@\-＝＋＠－]/u.test(text) && !/^[+-]?\d+(\.\d+)?$/.test(text);
    const value = formula ? "'" + text : text;
    if (value.includes(delimiter) || /["\r\n\t]/.test(value)) {
        return '"' + value.replace(/"/g, '""') + '"';
    }
    return value;
}

export function copyTableRange(rows: string[][], bounds: Bounds) {
    return rows.slice(bounds.top, bounds.bottom + 1)
        .map(row => row.slice(bounds.left, bounds.right + 1).map(value => delimitedCell(value, "\t")).join("\t"))
        .join("\n");
}

export async function encodeTable(snapshot: ChatTableSnapshot, format: "xlsx" | "csv") {
    const { rows, widths } = snapshot;
    if (format === "csv") {
        const csv = rows.map(row => row.map(value => delimitedCell(value, ",")).join(",")).join("\r\n");
        return new TextEncoder().encode("\uFEFF" + csv);
    }

    if (rows.length > 1048576 || widths.length > 16384 || rows.some(row => row.some(value => value.length > 32767))) {
        throw new Error("行数、列数或单元格长度超过 Excel 限制，请导出 CSV");
    }
    const { default: writeXlsx } = await import("write-excel-file/universal-single-thread");
    const data = rows.map((row, index) => row.map(value => ({
        value,
        type: String,
        wrap: true,
        alignVertical: "top" as const,
        fontWeight: index === 0 ? "bold" as const : undefined,
    })));
    const buffer = await writeXlsx(data, {
        stickyRowsCount: 1,
        columns: widths.map(width => ({ width: Math.round(width / 8) })),
    }).toArrayBuffer();
    return new Uint8Array(buffer);
}
