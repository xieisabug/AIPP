import { useApprovalPrivacy } from "../permission/useApprovalPrivacy";
import { ArrowLeftRight, ChevronDown, ChevronUp, ShieldCheck } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { InlineInteractionItem } from "../ConversationUI";

export function AskTasks({ items, folded, onFold }: {
    items: InlineInteractionItem[];
    folded: boolean;
    onFold: (next: boolean) => void;
}) {
    // New requests stay behind the one being read, regardless of which channel sent them.
    const reveal = useApprovalPrivacy();
    const masked = Boolean(reveal);
    const order = useRef<string[]>([]);
    const [selected, select] = useState("");
    const keys = items.map(item => item.key);
    const sequence = order.current.filter(key => keys.includes(key));
    for (const key of keys) if (!sequence.includes(key)) sequence.push(key);
    const index = Math.max(0, sequence.indexOf(selected));
    const active = sequence[index];
    const current = items.find(item => item.key === active);
    const [locked, setLocked] = useState(false);
    const previous = useRef<string | undefined>(undefined);
    useLayoutEffect(() => {
        order.current = sequence;
    });
    useLayoutEffect(() => {
        // A double click on one approval must never approve the following request.
        setLocked(Boolean(previous.current && active && previous.current !== active));
        previous.current = active;
        const timer = window.setTimeout(() => setLocked(false), 400);
        return () => window.clearTimeout(timer);
    }, [active]);
    useEffect(() => {
        if (!current || folded) return;
        function close(event: KeyboardEvent) {
            if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;
            if (document.querySelector('[role="dialog"],[role="alertdialog"],[role="menu"],[role="listbox"]')) return;
            event.preventDefault();
            onFold(true);
        }
        document.addEventListener("keydown", close);
        return () => document.removeEventListener("keydown", close);
    }, [current, folded, onFold]);

    if (!current) return null;
    return <section className="ask-tasks" aria-label="待处理请求">
        <div className="flex items-center gap-2 bg-amber-500/5 px-4 text-xs">
            <button type="button" className="flex h-9 min-w-0 flex-1 items-center gap-2 font-medium"
                onClick={() => onFold(!folded)} aria-expanded={!folded}>
                <ShieldCheck size={15} className="text-amber-600" />
                <span className="truncate" title={masked ? undefined : current.label} aria-live="polite">{masked ? "待处理请求" : current.label}</span>
                {items.length > 1 && <span className="shrink-0 text-muted-foreground">{index + 1} / {items.length}</span>}
                {folded ? <ChevronUp size={14} /> : <ChevronDown size={14} />}
            </button>
            {items.length > 1 && <button type="button" aria-label="切换请求" title="切换请求" className="p-2 hover:bg-muted"
                onClick={() => { select(sequence[(index + 1) % sequence.length]); onFold(false); }}>
                <ArrowLeftRight size={15} />
            </button>}
        </div>
        {reveal && !folded && <div className="px-4">{reveal}</div>}
        {/* Keep forms mounted so collapsing a panel or inspecting another request preserves local input. */}
        {items.map(item => <div key={item.key} hidden={masked || folded || item.key !== active}
            inert={locked || masked || folded || item.key !== active} className="ask-request">
            {item.content}
        </div>)}
    </section>;
}
