import { useState, type ReactNode } from "react";
import { Users } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
    Dialog, DialogTrigger, CompactDialogContent, CompactDialogHeader, CompactDialogBody, CompactDialogFooter,
} from "@/components/ui/dialog";

export function isOrdinaryAssistant(row: { name: string }) {
    return row.name.trim() !== "__aipp_internal_butler_system_assistant__";
}

export default function AssistantList<T extends { id: number; name: string }>({
    rows, children, title = "助手授权", note, count, loading, error, footer, busy, open, onOpenChange,
}: {
    rows: T[];
    children: (row: T) => ReactNode;
    title?: string;
    note: string;
    count?: string;
    loading?: boolean;
    error?: string;
    footer?: ReactNode;
    busy?: boolean;
    open?: boolean;
    onOpenChange?: (open: boolean) => void;
}) {
    const [query, setQuery] = useState("");
    const filter = query.trim().toLowerCase();
    const matches = rows.filter(row => row.name.toLowerCase().includes(filter));
    const bodyHeight = Math.min(Math.max(rows.length, 1), 9) * 46 + 34;
    return <Dialog open={open} onOpenChange={next => {
        if (busy) return;
        setQuery("");
        onOpenChange?.(next);
    }}>
        <DialogTrigger asChild>
            <Button type="button" variant="outline" size="sm" className="cursor-pointer"><Users />{title}</Button>
        </DialogTrigger>
        <CompactDialogContent onEscapeKeyDown={event => { if (busy) event.preventDefault(); }}
            onInteractOutside={event => { if (busy) event.preventDefault(); }}>
            <CompactDialogHeader title={title} subtitle={count} description={note} closeDisabled={busy} />
            <div className="shrink-0 space-y-3 px-4 pt-4 sm:px-5">
                <p className="text-xs leading-5 text-muted-foreground">{note}</p>
                <Input type="search" aria-label="搜索助手" placeholder="搜索助手" value={query}
                    onChange={event => setQuery(event.target.value)} />
                {error && <p role="alert" className="text-sm text-destructive">{error}</p>}
            </div>
            <CompactDialogBody key={filter} className="max-h-[48dvh]" style={{ height: bodyHeight }}>
                {loading && !rows.length ? <p role="status" className="text-sm text-muted-foreground">正在读取助手…</p>
                    : matches.length ? <div className="divide-y rounded-lg border">{matches.map(children)}</div>
                    : !error && <p className="p-3 text-center text-sm text-muted-foreground">{filter ? "没有匹配的助手" : "还没有助手。"}</p>}
            </CompactDialogBody>
            {footer && <CompactDialogFooter>{footer}</CompactDialogFooter>}
        </CompactDialogContent>
    </Dialog>;
}
