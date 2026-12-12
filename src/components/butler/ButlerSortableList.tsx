import { GripVertical } from "lucide-react";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useRef, useState, type PointerEvent, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import { loadContactOrder } from "@/services/contactOrder";

interface Row { id: string; label: string; content: ReactNode; hidden?: boolean }

const ROW_EASE = [0.22, 1, 0.36, 1] as const;

interface Props {
    rows: Row[];
    onReorderAssistants?: (order: string[]) => void;
}

export default function ButlerSortableList({ rows, onReorderAssistants }: Props) {
    // 纯助手列表的首屏已由 get_assistants 排序。混合列表还需等群聊位置，避免先画错再移动。
    const assistantsOnly = !!onReorderAssistants;
    const [saved, setSaved] = useState<string[] | null>(assistantsOnly ? [] : null);
    const [loaded, setLoaded] = useState(assistantsOnly);
    const writes = useRef(Promise.resolve());
    const revision = useRef(0);
    const refresh = useDataRefresh({
        events: assistantsOnly ? [] : ["assistant_order_changed", "assistant_list_changed", "conversation_data_changed"],
        initial: !assistantsOnly,
        refresh: async isCurrent => {
            const version = revision.current;
            await writes.current;
            const order = await loadContactOrder();
            if (!isCurrent() || version !== revision.current) return;
            setSaved(order);
            setLoaded(true);
        },
        onError: error => {
            setSaved(previous => previous ?? []);
            setLoaded(false);
            toast.error(`读取联系人顺序失败：${String(error)}`);
        },
    });
    const [target, setTarget] = useState<{ id: string; after: boolean } | null>(null);
    const byId = new Map(rows.map(row => [row.id, row]));
    const all = [...new Set([...(saved ?? []).filter(id => byId.has(id)), ...byId.keys()])];
    const ordered = all.filter(id => !byId.get(id)?.hidden);

    function move(id: string, to: string, after: boolean) {
        if (id === to || !byId.has(id) || !byId.has(to)) return;
        const next = ordered.filter(key => key !== id);
        next.splice(next.indexOf(to) + Number(after), 0, id);
        if (next.every((key, index) => key === ordered[index])) return;
        // 搜索结果只交换命中项的槽位，清除搜索后其余助手仍在原处。
        let visibleIndex = 0;
        const order = all.map(key => byId.get(key)?.hidden ? key : next[visibleIndex++]);
        if (onReorderAssistants) {
            onReorderAssistants(order);
            return;
        }
        const version = ++revision.current;
        setSaved(order);
        writes.current = writes.current.then(() => invoke<void>("save_butler_contact_order", { order }))
            .catch(error => toast.error(`保存联系人顺序失败：${String(error)}`))
            .then(() => { if (version === revision.current) refresh(); });
    }

    function destination(event: PointerEvent<HTMLButtonElement>) {
        const row = document.elementFromPoint(event.clientX, event.clientY)?.closest<HTMLElement>("[data-butler-sort-id]");
        if (!row || row.parentElement !== event.currentTarget.parentElement?.parentElement) return null;
        const id = row.dataset.butlerSortId!;
        const source = event.currentTarget.parentElement?.dataset.butlerSortId;
        if (!source || id === source) return null;
        const rect = row.getBoundingClientRect();
        return { id, after: event.clientY > rect.top + rect.height / 2 };
    }

    const reduced = useReducedMotion();
    const rowTransition = reduced ? { duration: 0 } : { duration: 0.24, ease: ROW_EASE };

    if (saved === null) return null;
    const rowClass = "group/sort relative flex items-center overflow-hidden";
    const items = ordered.map((id, index) => {
        const row = byId.get(id)!;
        const children = <>
            <div className="min-w-0 flex-1">{row.content}</div>
            {ordered.length > 1 &&
            <button type="button" disabled={!loaded} aria-label={`调整顺序：${row.label}`}
                title="拖动排序，也可用上下方向键移动"
                className="aipp-icon-button shrink-0 touch-none cursor-grab rounded px-0.5 py-2 text-muted-foreground opacity-0 hover:bg-muted group-hover/sort:opacity-100 focus-visible:opacity-100 active:cursor-grabbing [@media(hover:none)]:size-11 [@media(hover:none)]:opacity-100"
                onPointerDown={event => { if (event.button === 0 && event.isPrimary) event.currentTarget.setPointerCapture(event.pointerId); }}
                onPointerMove={event => {
                    if (!event.currentTarget.hasPointerCapture(event.pointerId)) return;
                    const nav = event.currentTarget.closest<HTMLElement>('[data-aipp-slot="config-list-items"], nav');
                    if (nav) {
                        const rect = nav.getBoundingClientRect();
                        if (event.clientY < rect.top + 24) nav.scrollTop -= 16;
                        else if (event.clientY > rect.bottom - 24) nav.scrollTop += 16;
                    }
                    setTarget(destination(event));
                }}
                onPointerUp={event => {
                    if (!event.currentTarget.hasPointerCapture(event.pointerId)) return;
                    const drop = destination(event);
                    if (drop) move(id, drop.id, drop.after);
                    setTarget(null);
                }}
                onLostPointerCapture={() => setTarget(null)}
                onKeyDown={event => {
                    const delta = event.key === "ArrowUp" ? -1 : event.key === "ArrowDown" ? 1 : 0;
                    if (!delta) return;
                    event.preventDefault();
                    if (ordered[index + delta]) move(id, ordered[index + delta], delta > 0);
                }}><GripVertical size={14}/></button>}
            {target?.id === id && <span className={`pointer-events-none absolute inset-x-0 h-0.5 bg-primary ${target.after ? "bottom-0" : "top-0"}`}/>}
        </>;
        // 设置里的选择、搜索和编辑不需要逐行测量布局；拖动和键盘排序沿用同一套逻辑。
        if (assistantsOnly) return <div key={id} data-butler-sort-id={id} className={rowClass}>{children}</div>;
        return <motion.div key={id} data-butler-sort-id={id} layout={reduced ? false : "position"}
            initial={reduced ? false : { opacity: 0, height: 0, y: 6 }}
            animate={{ opacity: 1, height: "auto", y: 0 }}
            exit={reduced ? { opacity: 0 } : { opacity: 0, height: 0, y: -4 }}
            transition={rowTransition}
            className={rowClass}>{children}</motion.div>;
    });
    return <div>{assistantsOnly ? items : <AnimatePresence initial={false}>{items}</AnimatePresence>}</div>;
}
