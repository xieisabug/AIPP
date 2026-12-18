import { useMotionValue } from "motion/react";
import { useEffect, useRef, useState, type PointerEvent } from "react";

export const OUTSIDE = "drop-outside";
export interface DropTarget { id: string; after: boolean }
interface Slot { id: string; top: number; bottom: number }
interface Press {
    id: string;
    pointer: number;
    x: number;
    y: number;
    handle: boolean;
    rect: DOMRect;
    slots?: Slot[];
}

// 用起拖时的行位置命中，避免正在让位的行反复改变同一鼠标位置的落点。
function measureSlots(list: HTMLElement) {
    const origin = list.getBoundingClientRect().top;
    return Array.from(list.querySelectorAll<HTMLElement>("[data-butler-sort-id]"), row => {
        const rect = row.getBoundingClientRect();
        return { id: row.dataset.butlerSortId!, top: rect.top - origin, bottom: rect.bottom - origin };
    });
}

function destination(event: PointerEvent<HTMLElement>, press: Press, membership: Map<string, string>, headers: string[]) {
    const list = event.currentTarget;
    const hit = document.elementFromPoint(event.clientX, event.clientY);
    if (membership.has(press.id) && hit?.hasAttribute("data-contact-empty-space")
        && hit.closest("nav") === list.closest("nav")) {
        return { id: OUTSIDE, after: true };
    }
    if (hit?.closest("[data-sort-list]") !== list) return null;
    const row = hit.closest<HTMLElement>("[data-butler-sort-id]");
    if (row?.dataset.butlerSortId === OUTSIDE) return { id: OUTSIDE, after: true };
    const y = event.clientY - list.getBoundingClientRect().top;
    const slot = press.slots?.find(item => y >= item.top && y < item.bottom);
    const id = slot?.id ?? row?.dataset.butlerSortId;
    if (!id || id === press.id) return null;
    if (headers.includes(press.id) && !headers.includes(id)) return null;
    if (slot) return { id, after: y > (slot.top + slot.bottom) / 2 };
    const rect = row!.getBoundingClientRect();
    return { id, after: event.clientY > rect.top + rect.height / 2 };
}

export function useSortableDrag(enabled: boolean, directory: boolean, membership: Map<string, string>,
    headers: string[], move: (id: string, to: string, after: boolean) => void) {
    const start = useRef<Press | null>(null);
    const suppressClick = useRef(false);
    const [dragging, setDragging] = useState<Press | null>(null);
    const [target, setTarget] = useState<DropTarget | null>(null);
    const x = useMotionValue(0);
    const y = useMotionValue(0);

    function reset() {
        start.current = null;
        setTarget(null);
        setDragging(null);
    }

    useEffect(() => {
        if (!dragging) return;
        const cancel = (event: KeyboardEvent) => {
            if (event.key === "Escape") reset();
        };
        window.addEventListener("keydown", cancel);
        window.addEventListener("blur", reset);
        return () => {
            window.removeEventListener("keydown", cancel);
            window.removeEventListener("blur", reset);
        };
    }, [dragging]);

    function begin(event: PointerEvent<HTMLElement>, id: string, handle: boolean) {
        // 右键菜单通过 Portal 挂到 body，事件仍沿 React 树冒泡。
        if (!event.currentTarget.contains(event.target as Node)) return;
        suppressClick.current = false;
        if (!enabled || event.button !== 0 || !event.isPrimary) return;
        if (!handle && event.pointerType !== "mouse") return;
        const control = (event.target as HTMLElement).closest("button") ?? event.currentTarget;
        control.setPointerCapture(event.pointerId);
        const rect = event.currentTarget.closest("[data-butler-sort-id]")!.getBoundingClientRect();
        start.current = { id, handle, x: event.clientX, y: event.clientY, pointer: event.pointerId, rect };
    }

    const events = {
        onPointerMove(event: PointerEvent<HTMLElement>) {
            const press = start.current;
            if (!press || press.pointer !== event.pointerId) return;
            const dx = event.clientX - press.x;
            const dy = event.clientY - press.y;
            const list = event.currentTarget;
            if (!press.slots) {
                if (!press.handle && Math.hypot(dx, dy) < 5) return;
                // 预排时源行可能换位。由固定的列表接收后续事件，直到松手。
                if (directory) list.setPointerCapture(event.pointerId);
                press.slots = directory ? measureSlots(list) : [];
                suppressClick.current = true;
                setDragging(press);
            }
            x.set(press.rect.left + dx);
            y.set(press.rect.top + dy);
            const nav = list.closest<HTMLElement>('[data-aipp-slot="config-list-items"], nav');
            if (nav) {
                const rect = nav.getBoundingClientRect();
                if (event.clientY < rect.top + 24) nav.scrollTop -= 16;
                else if (event.clientY > rect.bottom - 24) nav.scrollTop += 16;
            }
            const next = destination(event, press, membership, headers);
            setTarget(previous => previous?.id === next?.id && previous?.after === next?.after ? previous : next);
        },
        onPointerUp(event: PointerEvent<HTMLElement>) {
            const press = start.current;
            if (!press || press.pointer !== event.pointerId) return;
            if (enabled && (press.slots || press.handle)) {
                const drop = destination(event, press, membership, headers);
                if (drop) move(press.id, drop.id, drop.after);
            }
            reset();
        },
        onClickCapture(event: React.MouseEvent<HTMLElement>) {
            if (!suppressClick.current || event.detail === 0 || !event.currentTarget.contains(event.target as Node)) return;
            event.preventDefault();
            event.stopPropagation();
            suppressClick.current = false;
        },
        onPointerCancel: reset,
        onLostPointerCapture(event: PointerEvent<HTMLElement>) {
            if (event.target === event.currentTarget || !directory) reset();
        },
    };
    return { begin, events, dragging, target, x, y };
}
