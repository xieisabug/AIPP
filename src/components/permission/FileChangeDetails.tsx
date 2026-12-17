import { useMemo, useState } from "react";
import { ChevronLeft, ChevronRight, FileText } from "lucide-react";
import type { EditBlock, FileChanges } from "./fileChanges";

const styles = {
    same: "text-muted-foreground",
    del: "bg-red-50 text-red-900 dark:bg-red-950/50 dark:text-red-200",
    add: "bg-emerald-50 text-emerald-950 dark:bg-emerald-950/60 dark:text-emerald-200",
};
const marks = { same: "", del: "−", add: "+" };
const navButton = "grid size-8 shrink-0 place-items-center rounded-md hover:bg-muted disabled:opacity-30 pointer-coarse:size-11";
const selectStyle = "min-w-0 cursor-pointer rounded bg-transparent py-1 hover:bg-muted pointer-coarse:min-h-11 [&>option]:bg-background [&>option]:text-foreground";

function ChangeLines({ block }: { block: EditBlock }) {
    const [expanded, setExpanded] = useState(false);
    const { lines } = block;
    const preview = useMemo(() => {
        const shown = { del: 0, add: 0, same: 0 };
        return lines.length > 8 ? lines.filter(line => ++shown[line.kind] <= 3) : lines;
    }, [lines]);
    const markdown = /\.md$/i.test(block.path);
    // 替换可能只改动 Markdown 标记，对照时保留这些字符。
    const emphasize = markdown && !lines.some(line => line.kind === "del");
    return <>
        <div key={String(expanded)} className="max-h-60 overflow-y-auto text-[13px] leading-relaxed" aria-live="polite">
            {(expanded ? lines : preview).map(({ kind, text }, i) => (
                <div key={i} className={`grid grid-cols-[1.75rem_minmax(0,1fr)] py-1.5 pr-3 ${styles[kind]}`}>
                    <span className="select-none text-center font-mono font-semibold">{marks[kind]}</span>
                    <span className={`whitespace-pre-wrap [overflow-wrap:anywhere] ${markdown ? "text-sm" : "font-mono"}`}>
                        {emphasize ? text.split(/(\*\*[^*]+\*\*)/g).map((part, index) =>
                            index % 2 ? <strong key={index}>{part.slice(2, -2)}</strong> : part
                        ) : text}
                    </span>
                </div>
            ))}
        </div>
        {preview.length < lines.length && <button type="button" aria-expanded={expanded}
            className="w-full border-t bg-muted/40 py-2 text-xs text-muted-foreground hover:bg-muted pointer-coarse:min-h-11"
            onClick={() => setExpanded(!expanded)}>
            {expanded ? "收起长段落" : `展开剩余 ${lines.length - preview.length} 行`}
        </button>}
    </>;
}

export function FileChangeDetails({ changes }: { changes: FileChanges }) {
    const [position, setPosition] = useState(0);
    const { blocks, paths, added, removed, replaceAll } = changes;
    const index = Math.min(position, blocks.length - 1);
    const block = blocks[index];
    const path = block.path;
    const split = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\")) + 1;
    const indexes = paths.get(path)!;
    const names = useMemo(() => {
        const counts = new Map<string, number>();
        const files = [...paths].map(([file, items]) => {
            const name = file.split(/[\\/]/).pop() || file;
            counts.set(name, (counts.get(name) ?? 0) + 1);
            return { file, items, name };
        });
        return files.map(({ file, name, items }) => ({
            file, label: counts.get(name) === 1 ? name : file, count: items.length,
        }));
    }, [paths]);
    const multiple = blocks.length > 1;
    const counts = <span className="flex shrink-0 gap-2 text-xs font-medium tabular-nums">
        {added > 0 && <span className="text-emerald-700 dark:text-emerald-400">+{added} 行</span>}
        {removed > 0 && <span className="text-red-700 dark:text-red-400">−{removed} 行</span>}
    </span>;
    return <div className="min-w-0 space-y-2 text-[13px]">
        {(multiple || replaceAll) && <div className="flex flex-wrap items-center justify-between gap-1">
            <span>{replaceAll ? "含全部匹配项替换，实际数量取决于文件内容" : `共 ${blocks.length} 处修改`}</span>
            {!replaceAll && counts}
        </div>}
        <div className="overflow-hidden rounded-lg border">
            <div className="space-y-1 border-b bg-muted/45 px-3.5 py-2.5">
                <div className="flex items-center gap-2">
                    <FileText aria-hidden className="size-4 shrink-0 text-muted-foreground" />
                    {paths.size > 1
                        ? <select aria-label="选择文件" className={`${selectStyle} flex-1 text-sm font-semibold`}
                            value={path} onChange={event => setPosition(paths.get(event.target.value)![0])}>
                            {names.map(({ file, label, count }) => <option key={file} value={file}>
                                {label} · {count} 处
                            </option>)}
                        </select>
                        : <span className="min-w-0 flex-1 text-sm font-semibold [overflow-wrap:anywhere]">{path.slice(split)}</span>}
                    {!multiple && !replaceAll && counts}
                </div>
                {split > 0 && <div className="pl-6 text-xs text-muted-foreground [overflow-wrap:anywhere]">{paths.size > 1 ? path : path.slice(0, split)}</div>}
            </div>
            {multiple && <div className="flex items-center justify-between gap-1 border-b py-1 pr-1 pl-2 text-xs">
                <select aria-label="选择修改位置" className={selectStyle} value={index} onChange={event => setPosition(Number(event.target.value))}>
                    {indexes.map((id, i) => <option key={id} value={id}>
                        {blocks[id].line ? `第 ${blocks[id].line} 行` : `修改 ${i + 1}`}{blocks[id].all ? " · 全部匹配项" : ""}
                    </option>)}
                </select>
                <div className="flex shrink-0 items-center">
                    <span className="mr-1 text-muted-foreground tabular-nums">{index + 1} / {blocks.length}</span>
                    <button type="button" className={navButton} aria-label="上一处修改" disabled={!index} onClick={() => setPosition(index - 1)}><ChevronLeft className="size-4" /></button>
                    <button type="button" className={navButton} aria-label="下一处修改" disabled={index + 1 === blocks.length} onClick={() => setPosition(index + 1)}><ChevronRight className="size-4" /></button>
                </div>
            </div>}
            <ChangeLines key={index} block={block} />
        </div>
    </div>;
}
