import { GripVertical } from "lucide-react";
import { AnimatePresence, motion, useIsPresent, usePresenceData, useReducedMotion, type HTMLMotionProps } from "motion/react";
import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { OUTSIDE, useSortableDrag, type DropTarget } from "./useSortableDrag";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import { loadContactOrder } from "@/services/contactOrder";

export interface Row { id: string; label: string; content: ReactNode; hidden?: boolean }

const ROW_EASE = [0.22, 1, 0.36, 1] as const;
const FOLDER_TRANSITION = {
    opacity: { duration: 0.18 },
    y: { duration: 0.3, ease: [0.25, 1.5, 0.45, 1] as const },
};

function ContactListRow(props: HTMLMotionProps<"div">) {
    const present = useIsPresent();
    const skipExit = usePresenceData();
    // 即使退场时长为零，Motion 仍会保留旧行一帧，导致新分组下方的列表跳动。
    if (!present && skipExit) return null;
    return <motion.div {...props} />;
}

export interface ContactSection extends Row {
    members: string[];
    expanded: boolean;
}

function insertAtTarget(ids: string[], source: string, target: DropTarget) {
    const next = ids.filter(id => id !== source);
    next.splice(next.indexOf(target.id) + Number(target.after), 0, source);
    return next;
}

interface Props {
    tab?: string;
    movingFromShortcut?: boolean;
    sections?: ContactSection[];
    onMoveToSection?: (id: string, section: string | null) => void;
    onSortSections?: (ids: string[]) => void;
    enabled?: boolean;
    rows: Row[];
    onReorderAssistants?: (order: string[]) => void;
}

export default function ButlerSortableList({ rows, onReorderAssistants, sections, onMoveToSection, onSortSections, enabled = true, tab, movingFromShortcut }: Props) {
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
    const byId = new Map(rows.map(row => [row.id, row]));
    const all = [...new Set([...(saved ?? []).filter(id => byId.has(id)), ...byId.keys()])];
    const sectionIds = sections?.map(section => section.id) ?? [];
    const membership = new Map<string, string>();
    for (const section of sections ?? []) {
        byId.set(section.id, section);
        for (const id of section.members) membership.set(id, section.id);
    }
    const visible = all.filter(id => !byId.get(id)?.hidden);
    const siblings = (id: string) => sectionIds.includes(id) ? sectionIds : membersOf(membership.get(id));
    const ungrouped = visible.filter(id => !membership.has(id));
    const expanded = new Set(sections?.filter(section => section.expanded).map(section => section.id));
    function directoryOrder(ids: string[]) {
        return ids.flatMap(id => expanded.has(id) ? [id, ...membersOf(id)] : [id]).concat(ungrouped);
    }
    const ordered = sections ? directoryOrder(sectionIds) : visible;
    function membersOf(section: string | undefined) {
        return visible.filter(key => membership.get(key) === section);
    }

    function move(id: string, to: string, after: boolean) {
        if (id === to || !byId.has(id)) return;
        if (to === OUTSIDE) {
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
        const next = insertAtTarget(scope, id, { id: to, after });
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

    const { begin, events, dragging, target, x, y } = useSortableDrag(enabled && loaded, !!sections, membership, sectionIds, move);
    const source = dragging?.id;
    const floating = sections && source ? byId.get(source) : undefined;
    const dragFolder = !!source && sectionIds.includes(source);
    let preview = ordered;
    let firstLoose = ungrouped[0];
    let dropLabel: string | undefined;
    if (floating && target && ordered.includes(target.id)) {
        if (dragFolder) {
            preview = directoryOrder(insertAtTarget(sectionIds, floating.id, target));
        } else if (sectionIds.includes(target.id)) {
            if (membership.get(floating.id) !== target.id) dropLabel = byId.get(target.id)?.label;
        } else {
            preview = insertAtTarget(ordered, floating.id, target);
            firstLoose = preview.find(id => !sectionIds.includes(id) && !membership.has(id === source ? target.id : id)) ?? "";
        }
    }
    function moveByKey(event: React.KeyboardEvent, id: string) {
        if (!enabled || !loaded || dragging || !event.currentTarget.contains(event.target as Node)) return;
        const delta = event.key === "ArrowUp" ? -1 : event.key === "ArrowDown" ? 1 : 0;
        if (!delta) return;
        event.preventDefault();
        const peers = siblings(id);
        const to = peers[peers.indexOf(id) + delta];
        if (to) move(id, to, delta > 0);
    }
    const reduced = useReducedMotion();
    // 新建时直接排好收起后的列表，只让分组标题淡入，移入的成员不再逐行收起。
    const previousSectionCount = useRef(0);
    const addingFolder = sectionIds.length > previousSectionCount.current;
    useLayoutEffect(() => {
        previousSectionCount.current = sectionIds.length;
    }, [sectionIds.length]);
    const rowTransition = reduced ? { duration: 0 } : { duration: 0.24, ease: ROW_EASE };

    if (saved === null) return null;
    const rowClass = "group/sort relative flex items-center overflow-hidden";
    const showHandle = !sections || window.matchMedia("(hover: none) and (pointer: coarse)").matches;
    const items = preview.map(id => {
        const header = sectionIds.includes(id);
        const highlight = target?.id === id && header && !dragFolder;
        const placeholder = floating?.id === id;
        const row = byId.get(id)!;
        const children = <>
            <div onPointerDown={sections ? event => begin(event, id, false) : undefined}
                onDragStart={sections ? event => event.preventDefault() : undefined}
                onKeyDown={sections ? event => { if (event.altKey) moveByKey(event, id); } : undefined}
                className={`min-w-0 flex-1 rounded-lg ${highlight ? "bg-primary/15 ring-1 ring-inset ring-primary" : ""} ${membership.has(id) ? "pl-3" : ""} ${placeholder ? "opacity-0" : ""}`}>{row.content}</div>
            {showHandle && (header ? sectionIds.length > 1 : ordered.length > 1) &&
            <button type="button" disabled={!loaded || !enabled} aria-label={`调整顺序：${row.label}`}
                title="拖动排序，也可用上下方向键移动"
                className="aipp-icon-button shrink-0 touch-none cursor-grab rounded px-0.5 py-2 text-muted-foreground opacity-0 hover:bg-muted group-hover/sort:opacity-100 focus-visible:opacity-100 active:cursor-grabbing [@media(hover:none)]:size-11 [@media(hover:none)]:opacity-100"
                onPointerDown={event => begin(event, id, true)}
                onKeyDown={event => moveByKey(event, id)}><GripVertical size={14}/></button>}
            {placeholder && <span className="pointer-events-none absolute inset-1 rounded-lg border border-dashed border-primary/35 bg-primary/5"/>}
            {!sections && target?.id === id && <span className={`pointer-events-none absolute inset-x-0 h-0.5 bg-primary ${target.after ? "bottom-0" : "top-0"}`}/>}
        </>;
        // 设置里的选择、搜索和编辑不需要逐行测量布局；拖动和键盘排序沿用同一套逻辑。
        if (assistantsOnly) return <div key={id} data-butler-sort-id={id} className={rowClass}>{children}</div>;
        const enter = header ? { opacity: 0, y: -6 } : { opacity: 0, height: 0, y: 6 };
        // 从已完成入口定位时由目录整体移动，分组内的目标行需要直接按完整高度测量。
        return <ContactListRow key={id} data-butler-sort-id={id} layout={reduced || addingFolder || movingFromShortcut ? false : "position"}
            initial={reduced || movingFromShortcut ? false : enter}
            animate={{ opacity: 1, height: "auto", y: 0 }}
            exit={{ opacity: 0, height: 0, y: -4 }}
            transition={header && addingFolder && !reduced ? FOLDER_TRANSITION : rowTransition}
            className={`${rowClass} ${sections?.length && id === firstLoose ? "mt-1 border-t border-border/60 pt-1" : ""}`}>{children}</ContactListRow>;
    });
    return <div data-sort-list="" {...events} className={sections ? "select-none" : undefined}>
        {assistantsOnly ? items : <AnimatePresence key={tab} initial={false} custom={reduced || addingFolder}>{items}</AnimatePresence>}
        {floating && dragging && createPortal(
            <motion.div inert aria-hidden="true" data-contact-drag-preview=""
                className="pointer-events-none fixed left-0 top-0 z-[100] rounded-xl bg-background shadow-lg ring-1 ring-border"
                style={{ x, y, width: dragging.rect.width }}>
                {dropLabel && <span className="absolute bottom-full right-1 mb-1 max-w-full truncate rounded-md bg-primary px-2 py-1 text-xs text-primary-foreground shadow-sm">
                    移入「{dropLabel}」
                </span>}
                {floating.content}
            </motion.div>, document.body)}
        {source && membership.has(source) &&
            <div data-butler-sort-id={OUTSIDE} className={`sticky bottom-0 z-10 rounded-lg border border-dashed py-3 text-center text-xs ${target?.id === OUTSIDE ? "border-primary bg-accent font-medium" : "bg-background text-muted-foreground"}`}>
                移出分组
            </div>}
    </div>;
}
