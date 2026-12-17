import { GripVertical } from "lucide-react";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useRef, useState, type PointerEvent, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import { loadContactOrder } from "@/services/contactOrder";

export interface Row { id: string; label: string; content: ReactNode; hidden?: boolean }

const ROW_EASE = [0.22, 1, 0.36, 1] as const;

export interface ContactSection extends Row {
    members: string[];
    expanded: boolean;
}

interface Props {
    tab?: string;
    sections?: ContactSection[];
    onMoveToSection?: (id: string, section: string | null) => void;
    onSortSections?: (ids: string[]) => void;
    enabled?: boolean;
    rows: Row[];
    onReorderAssistants?: (order: string[]) => void;
}

export default function ButlerSortableList({ rows, onReorderAssistants, sections, onMoveToSection, onSortSections, enabled = true, tab }: Props) {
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
    const [dragging, setDragging] = useState<string>();
    const sectionIds = sections?.map(section => section.id) ?? [];
    const membership = new Map<string, string>();
    for (const section of sections ?? []) {
        byId.set(section.id, section);
        for (const id of section.members) membership.set(id, section.id);
    }
    const visible = all.filter(id => !byId.get(id)?.hidden);
    const siblings = (id: string) => sectionIds.includes(id) ? sectionIds : membersOf(membership.get(id));
    const ungrouped = visible.filter(id => !membership.has(id));
    const ordered = sections ? [
        ...sections.flatMap(section => section.expanded ? [section.id, ...membersOf(section.id)] : [section.id]),
        ...ungrouped,
    ] : visible;
    function membersOf(section: string | undefined) {
        return visible.filter(key => membership.get(key) === section);
    }
    const outside = "drop-outside";

    function move(id: string, to: string, after: boolean) {
        if (id === to || !byId.has(id)) return;
        if (to === outside) {
            if (membership.has(id)) onMoveToSection?.(id, null);
            return;
        }
        if (!byId.has(to)) return;
        const header = sectionIds.includes(id);
        if (!header && sectionIds.includes(to)) {
            if (membership.get(id) !== to) onMoveToSection?.(id, to);
            return;
        }
        if (header && !sectionIds.includes(to)) return;
        const cross = membership.get(id) !== membership.get(to);
        if (cross) onMoveToSection?.(id, membership.get(to) ?? null);
        // 仅重排涉及的槽位，隐藏项、其他分组和另一页保持原位。
        const scope = cross ? visible.filter(key => key === id || membership.get(key) === membership.get(to)) : siblings(id);
        const next = scope.filter(key => key !== id);
        next.splice(next.indexOf(to) + Number(after), 0, id);
        if (next.every((key, index) => key === scope[index])) return;
        if (header) {
            onSortSections?.(next);
            return;
        }
        const slots = new Set(scope);
        let visibleIndex = 0;
        const order = all.map(key => slots.has(key) ? next[visibleIndex++] : key);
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

    function destination(event: PointerEvent<HTMLElement>, source: string) {
        const hit = document.elementFromPoint(event.clientX, event.clientY);
        if (membership.has(source) && hit?.hasAttribute("data-contact-empty-space")
            && hit.closest("nav") === event.currentTarget.closest("nav")) {
            return { id: outside, after: true };
        }
        const row = hit?.closest<HTMLElement>("[data-butler-sort-id]");
        if (!row || row.closest("[data-sort-list]") !== event.currentTarget.closest("[data-sort-list]")) return null;
        const id = row.dataset.butlerSortId!;
        if (id === source || (sectionIds.includes(source) && !sectionIds.includes(id))) return null;
        const rect = row.getBoundingClientRect();
        return { id, after: event.clientY > rect.top + rect.height / 2 };
    }

    // 鼠标可直接拖整行。触屏保留滚动与长按菜单，仅用手柄拖动。
    const start = useRef<{ x: number; y: number; pointer: number; moved: boolean } | undefined>(undefined);
    const suppressClick = useRef(false);
    function dragEvents(id: string, handle: boolean) {
        function reset() {
            start.current = undefined;
            setTarget(null);
            setDragging(undefined);
        }
        return {
            onPointerDown(event: PointerEvent<HTMLElement>) {
                suppressClick.current = false;
                // 右键菜单通过 Portal 挂到 body，事件仍沿 React 树冒泡，不能抢走菜单的点击。
                if (!event.currentTarget.contains(event.target as Node)) return;
                if (!enabled || !loaded || event.button !== 0 || !event.isPrimary) return;
                if (!handle && event.pointerType !== "mouse") return;
                const control = (event.target as HTMLElement).closest("button") ?? event.currentTarget;
                control.setPointerCapture(event.pointerId);
                start.current = { x: event.clientX, y: event.clientY, pointer: event.pointerId, moved: handle };
                if (handle) setDragging(id);
            },
            onPointerMove(event: PointerEvent<HTMLElement>) {
                const press = start.current;
                if (!press || press.pointer !== event.pointerId) return;
                if (!press.moved) {
                    if (Math.hypot(event.clientX - press.x, event.clientY - press.y) < 5) return;
                    press.moved = true;
                    setDragging(id);
                }
                const nav = event.currentTarget.closest<HTMLElement>('[data-aipp-slot="config-list-items"], nav');
                if (nav) {
                    const rect = nav.getBoundingClientRect();
                    if (event.clientY < rect.top + 24) nav.scrollTop -= 16;
                    else if (event.clientY > rect.bottom - 24) nav.scrollTop += 16;
                }
                setTarget(destination(event, id));
            },
            onPointerUp(event: PointerEvent<HTMLElement>) {
                const press = start.current;
                if (!press || press.pointer !== event.pointerId) return;
                if (press.moved) {
                    suppressClick.current = !handle;
                    const drop = destination(event, id);
                    if (drop) move(id, drop.id, drop.after);
                }
                reset();
            },
            onClickCapture(event: React.MouseEvent<HTMLElement>) {
                if (!event.currentTarget.contains(event.target as Node)) return;
                if (!suppressClick.current || event.detail === 0) return;
                event.preventDefault();
                event.stopPropagation();
                suppressClick.current = false;
            },
            onPointerCancel: reset,
            onLostPointerCapture: reset,
        };
    }
    const reduced = useReducedMotion();
    const rowTransition = reduced ? { duration: 0 } : { duration: 0.24, ease: ROW_EASE };

    if (saved === null) return null;
    const rowClass = "group/sort relative flex items-center overflow-hidden";
    const items = ordered.map(id => {
        const header = sectionIds.includes(id);
        const highlight = target?.id === id && header && !sectionIds.includes(dragging ?? "");
        const row = byId.get(id)!;
        const children = <>
            <div {...(sections && !header ? dragEvents(id, false) : {})} className={`min-w-0 flex-1 rounded-lg ${highlight ? "bg-primary/15 ring-1 ring-inset ring-primary" : ""} ${membership.has(id) ? "pl-3" : ""}`}>{row.content}</div>
            {(header ? sectionIds.length > 1 : ordered.length > 1) &&
            <button type="button" disabled={!loaded || !enabled} aria-label={`调整顺序：${row.label}`}
                title="拖动排序，也可用上下方向键移动"
                className="aipp-icon-button shrink-0 touch-none cursor-grab rounded px-0.5 py-2 text-muted-foreground opacity-0 hover:bg-muted group-hover/sort:opacity-100 focus-visible:opacity-100 active:cursor-grabbing [@media(hover:none)]:size-11 [@media(hover:none)]:opacity-100"
                {...dragEvents(id, true)}
                onKeyDown={event => {
                    const delta = event.key === "ArrowUp" ? -1 : event.key === "ArrowDown" ? 1 : 0;
                    if (!delta) return;
                    event.preventDefault();
                    const peers = siblings(id);
                    const to = peers[peers.indexOf(id) + delta];
                    if (to) move(id, to, delta > 0);
                }}><GripVertical size={14}/></button>}
            {target?.id === id && !highlight && <span className={`pointer-events-none absolute inset-x-0 h-0.5 bg-primary ${target.after ? "bottom-0" : "top-0"}`}/>}
        </>;
        // 设置里的选择、搜索和编辑不需要逐行测量布局；拖动和键盘排序沿用同一套逻辑。
        if (assistantsOnly) return <div key={id} data-butler-sort-id={id} className={rowClass}>{children}</div>;
        return <motion.div key={id} data-butler-sort-id={id} layout={reduced ? false : "position"}
            initial={reduced ? false : { opacity: 0, height: 0, y: 6 }}
            animate={{ opacity: 1, height: "auto", y: 0 }}
            exit={reduced ? { opacity: 0 } : { opacity: 0, height: 0, y: -4 }}
            transition={rowTransition}
            className={`${rowClass} ${sections?.length && id === ungrouped[0] ? "mt-1 border-t border-border/60 pt-1" : ""} ${dragging === id ? "opacity-60" : ""}`}>{children}</motion.div>;
    });
    return <div data-sort-list="">
        {assistantsOnly ? items : <AnimatePresence key={tab} initial={false}>{items}</AnimatePresence>}
        {dragging && membership.has(dragging) &&
            <div data-butler-sort-id={outside} className={`sticky bottom-0 z-10 rounded-lg border border-dashed py-3 text-center text-xs ${target?.id === outside ? "border-primary bg-accent font-medium" : "bg-background text-muted-foreground"}`}>
                移出分组
            </div>}
    </div>;
}
