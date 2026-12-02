import { useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { AtSign } from "lucide-react";
import { createPortal } from "react-dom";
import { Button } from "@/components/ui/button";
import { ShineBorder } from "@/components/magicui/shine-border";
import { DEFAULT_SHINE_BORDER_CONFIG } from "@/utils/shineConfig";

export interface GroupReminder {
    key: string;
    seq?: number;
    mention?: boolean;
}

interface Props {
    groupId: number;
    items: GroupReminder[];
    container: RefObject<HTMLDivElement | null>;
    jumpToRow: (seq: number) => void;
    jumpingRow: boolean;
    stopFollowing: () => void;
}

export default function GroupReminderButton({ groupId, items, container, jumpToRow, jumpingRow, stopFollowing }: Props) {
    const storageKey = `butler-group-viewed-mentions-${groupId}`;
    const [viewed, setViewed] = useState<Set<string>>(() => {
        try { return new Set(JSON.parse(localStorage.getItem(storageKey) ?? "[]")); }
        catch { return new Set(); }
    });
    const pending = useMemo(() => items.filter(item => !item.mention || !viewed.has(item.key)), [items, viewed]);
    const [jump, setJump] = useState<GroupReminder | null>(null);
    const last = useRef<string | null>(null);
    const successors = useRef<string[]>([]);
    const [highlighted, setHighlighted] = useState<HTMLElement | null>(null);
    const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
    useEffect(() => () => clearTimeout(timer.current), []);
    useLayoutEffect(() => {
        if (!highlighted) return;
        highlighted.setAttribute("data-group-reminder-highlight", "");
        return () => highlighted.removeAttribute("data-group-reminder-highlight");
    }, [highlighted]);

    // The shared list mounts a virtual row first. Only then scroll to the exact card inside it.
    useLayoutEffect(() => {
        if (!jump || jumpingRow || !container.current) return;
        const root = container.current;
        if (!pending.some(item => item.key === jump.key)) { setJump(null); return; }
        const locate = () => {
            const row = Array.from(root.querySelectorAll<HTMLElement>("[data-group-reminder]"))
                .find(node => node.dataset.groupReminder === jump.key);
            if (!row) return false;
            const target = row.querySelector<HTMLElement>(jump.mention ? "[data-bubble-entry-id]" : "[data-reminder-card]") ?? row;
            target.scrollIntoView({ block: target.offsetHeight > root.clientHeight / 2 ? "start" : "center", behavior: "instant" });
            clearTimeout(timer.current);
            setHighlighted(target);
            timer.current = setTimeout(() => setHighlighted(null), 2000);
            if (jump.mention) {
                const next = new Set(items.filter(item => item.mention && (viewed.has(item.key) || item.key === jump.key)).map(item => item.key));
                localStorage.setItem(storageKey, JSON.stringify([...next]));
                setViewed(next);
            }
            setJump(null);
            return true;
        };
        if (locate()) return;
        const observer = new MutationObserver(() => { if (locate()) observer.disconnect(); });
        observer.observe(root, { childList: true, subtree: true });
        return () => observer.disconnect();
    }, [jump, jumpingRow, container, pending, items, storageKey, viewed]);

    const border = highlighted && createPortal(<ShineBorder {...DEFAULT_SHINE_BORDER_CONFIG} aria-hidden="true" />, highlighted);
    if (!pending.length) return border;
    const label = `群主提醒，${pending.length} 条，点击定位下一条`;
    const next = () => {
        const positions = new Map(pending.map((item, index) => [item.key, index]));
        const previous = last.current === null ? undefined : positions.get(last.current);
        const successor = successors.current.find(key => positions.has(key));
        let index = successor === undefined ? 0 : positions.get(successor)!;
        if (previous !== undefined) index = (previous + 1) % pending.length;
        const item = pending[index];
        last.current = item.key;
        successors.current = [...pending.slice(index + 1), ...pending.slice(0, index + 1)].map(target => target.key);
        stopFollowing();
        const mounted = Array.from(container.current?.querySelectorAll<HTMLElement>("[data-group-reminder]") ?? [])
            .some(node => node.dataset.groupReminder === item.key);
        if (!mounted && item.seq !== undefined) jumpToRow(item.seq);
        setJump({ ...item });
    };
    return <>{border}<Button type="button" variant="outline" aria-label={label} title={label} onClick={next}
        className="absolute right-4 z-20 h-11 min-w-11 gap-1 rounded-full bg-background px-3 shadow-md"
        style={{ bottom: "calc(6.5rem + var(--aipp-composer-grow, 0px) + var(--aipp-composer-footer, 0px) + env(safe-area-inset-bottom, 0px))" }}>
        <AtSign className="size-4" /><span className="text-xs tabular-nums">{pending.length}</span>
    </Button></>;
}
