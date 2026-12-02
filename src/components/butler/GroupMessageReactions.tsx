import { useCallback, useContext, useEffect, useRef, useState } from "react";
import { ChevronDown, List, UserRound } from "lucide-react";
import { toast } from "sonner";
import { useMessageActionSurface } from "@/components/message-item/messageActionSurface";
import { Button } from "@/components/ui/button";
import { DropdownMenuItem } from "@/components/ui/dropdown-menu";
import { Popover, PopoverAnchor, PopoverContent } from "@/components/ui/popover";
import type { GroupReactionDetail, GroupReactionSummary } from "@/data/ButlerGroup";
import { listGroupReactions, setGroupReaction } from "@/services/butlerGroupService";
import defaults from "@/data/group-reaction-defaults.json";
import { EmojiGlyph, useGroupEmojiCatalog } from "./GroupEmojiCatalog";
import { parseDatabaseTime } from "@/utils/messageOrdering";
import ButlerAvatar from "./ButlerAvatar";
import { formatDivider } from "./butlerGroupModel";
import { GroupReactionContext } from "./groupReactionStore";

export interface ReactionPanel { anchor: HTMLElement; emoji?: string }
type OpenPanel = (anchor?: HTMLElement, emoji?: string) => void;
const shortcutsKey = "butler.groupReactionShortcuts";

function readShortcuts(): Record<string,string> {
    try {
        const value: unknown = JSON.parse(localStorage.getItem(shortcutsKey) ?? "{}");
        if (value && typeof value === "object" && !Array.isArray(value)) {
            return Object.fromEntries(Object.entries(value).filter(([slot, key]) => defaults.includes(slot) && typeof key === "string"));
        }
    } catch { /* Storage may be unavailable. The default picker remains usable. */ }
    return {};
}

export function GroupReactionActions({ open, hasReactions }: { open: OpenPanel; hasReactions: boolean }) {
    const surface = useMessageActionSurface();
    if (surface === "toolbar" || !hasReactions) return null;
    return <DropdownMenuItem className="basis-full" onSelect={() => window.setTimeout(() => open(), 0)}>
            <List className="size-4" />查看全部回应
        </DropdownMenuItem>;
}

export function GroupReactionMenu({ summary, choose }: { summary?: GroupReactionSummary; choose: (emoji: string) => void }) {
    const [expanded, setExpanded] = useState(false);
    const { images, error, reload } = useGroupEmojiCatalog();
    const [problem, setProblem] = useState("");
    const [shortcuts, setShortcuts] = useState(readShortcuts);
    const [placing, setPlacing] = useState("");
    const slots = defaults.map(emoji => images.has(shortcuts[emoji]) ? shortcuts[emoji] : emoji);
    const changeShortcut = (slot?: string) => {
        const next = Object.fromEntries(Object.entries(shortcuts).filter(([,key]) => key !== placing));
        if (slot) next[slot] = placing;
        try {
            localStorage.setItem(shortcutsKey,JSON.stringify(next));
            setShortcuts(next);
            setPlacing("");
        } catch { setProblem("无法保存本机快捷表情"); }
    };
    const button = (emoji: string) => <DropdownMenuItem key={emoji} role="menuitemcheckbox"
        aria-label={images.get(emoji)?.name ?? emoji}
        title={images.has(emoji) ? `${images.get(emoji)!.name} · 右键设置快捷位置` : undefined}
        onContextMenu={images.has(emoji) ? event => {
            event.preventDefault(); event.stopPropagation(); setPlacing(emoji);
        } : undefined}
        aria-checked={summary?.items.some(item => item.emoji === emoji && item.mine) ?? false}
        onSelect={() => choose(emoji)}
        className="flex size-8 cursor-pointer items-center justify-center rounded-full p-0 text-xl focus:bg-accent aria-checked:bg-primary/15">
        <EmojiGlyph emoji={emoji} />
    </DropdownMenuItem>;
    return <div role="group" aria-label="选择表情" data-aipp-slot="group-reaction-menu"
        className={`w-fit max-w-full border bg-popover p-1 shadow-md ${expanded ? "rounded-xl" : "rounded-full"}`}>
        {placing ? <div className="p-1">
            <p className="mb-1 text-xs">为「{images.get(placing)?.name}」选择快捷位置</p>
            <div className="grid grid-cols-8">{slots.map((emoji,i) =>
                <button type="button" className="flex size-8 items-center justify-center rounded hover:bg-accent" key={defaults[i]}
                    aria-label={`替换 ${images.get(emoji)?.name ?? emoji}`} onClick={() => changeShortcut(defaults[i])}><EmojiGlyph emoji={emoji} /></button>
            )}</div>
            <div className="flex justify-end">{slots.includes(placing) &&
                <Button size="sm" variant="ghost" onClick={() => changeShortcut()}>移出快捷栏</Button>}
                <Button size="sm" variant="ghost" onClick={() => setPlacing("")}>取消</Button></div>
        </div> : <>
            <div className={expanded ? "grid grid-cols-8 justify-items-center" : "flex items-center"}>
                {(expanded ? slots : slots.slice(0,6)).map(button)}
                <DropdownMenuItem aria-label={expanded ? "收起表情" : "更多表情"} aria-expanded={expanded}
                    className="flex size-8 cursor-pointer items-center justify-center rounded-full p-0 text-muted-foreground"
                    onSelect={event => { event.preventDefault(); setExpanded(value => !value); }}>
                    <ChevronDown className={expanded ? "rotate-180" : undefined} />
                </DropdownMenuItem>
            </div>
            {expanded && images.size > 0 && <div aria-label="其他表情" role="group" className="mt-1 grid max-h-[35vh] grid-cols-8 justify-items-center overflow-y-auto border-t pt-1">
                {[...images.keys(), ...defaults].filter(emoji => !slots.includes(emoji)).map(button)}
            </div>}
            {error && <Button variant="ghost" size="sm" onClick={reload}>重新读取自定义表情</Button>}
        </>}
        {problem && <p role="alert" className="p-1 text-xs text-destructive">{problem}</p>}
    </div>;
}

function Details({ groupId, seq, emoji, version, chiefAssistantId }: {
    groupId: number; seq: number; emoji?: string; version: number; chiefAssistantId?: number;
}) {
    const [rows, setRows] = useState<GroupReactionDetail[]>();
    const [error, setError] = useState("");
    const [attempt, setAttempt] = useState(0);
    useEffect(() => {
        let current = true;
        setError("");
        void listGroupReactions(groupId, seq).then(list => {
            if (current) setRows(list);
        }).catch(reason => { if (current) setError(String(reason)); });
        return () => { current = false; };
    }, [groupId, seq, version, attempt]);
    if (error) return <div role="alert" className="space-y-1 p-2 text-xs">
        <p className="break-words text-destructive">{error}</p>
        <Button size="sm" variant="outline" onClick={() => setAttempt(n => n + 1)}>重试</Button>
    </div>;
    const visible = emoji ? rows?.filter(r => r.emoji === emoji) : rows;
    if (!visible?.length) return <p role="status" className="p-2 text-xs text-muted-foreground">
        {rows ? "暂无回应" : "正在读取回应…"}</p>;
    return <ul className="max-h-[min(19rem,50vh)] overflow-y-auto">
        {visible.map(r => <li key={r.id} className="flex items-center gap-2.5 rounded-md px-2 py-1.5">
            {r.assistant_id != null ? <ButlerAvatar id={r.assistant_id} chief={r.assistant_id === chiefAssistantId} size={30} figure />
                : <span aria-hidden="true" className="flex size-[30px] shrink-0 items-center justify-center rounded-full bg-muted text-muted-foreground">
                    {r.mine ? <UserRound className="size-4" /> : r.name.slice(0, 1)}
                </span>}
            <div className="min-w-0 flex-1">
                <div className="truncate text-sm font-medium">{r.name}</div>
                <time className="block text-xs tabular-nums text-muted-foreground"
                    dateTime={r.reacted_at} title={parseDatabaseTime(r.reacted_at).toLocaleString()}>{formatDivider(r.reacted_at)}</time>
            </div>
            <span className="text-lg"><EmojiGlyph emoji={r.emoji} /></span>
        </li>)}
    </ul>;
}

export function useToggleGroupReaction(groupId: number, seq: number, summary?: GroupReactionSummary) {
    const store = useContext(GroupReactionContext);
    const pending = useRef(new Map<string, { active: boolean }>());
    return useCallback(async (emoji: string) => {
        const previous = pending.current.get(emoji);
        if (previous) { previous.active = !previous.active; return; }
        const confirmed = store?.get(seq, summary) ?? summary;
        const intent = { active: !confirmed?.items.some(item => item.emoji === emoji && item.mine) };
        pending.current.set(emoji, intent);
        try {
            // Coalesce fast clicks on the same badge while its last write is in flight.
            let sent: boolean;
            do {
                sent = intent.active;
                const update = await setGroupReaction(groupId, seq, emoji, sent);
                store?.apply(update);
            } while (sent !== intent.active);
        } catch (reason) {
            toast.error(`设置表情回应失败：${reason}`);
        } finally {
            pending.current.delete(emoji);
        }
    }, [store, groupId, seq, summary]);
}

export function GroupReactionFooter({ groupId, seq, summary, panel, open, close, toggle, chiefAssistantId }: {
    groupId: number; seq: number; summary?: GroupReactionSummary; panel: ReactionPanel | null;
    open: OpenPanel; close: () => void; toggle: (emoji: string) => void; chiefAssistantId?: number;
}) {
    const { images } = useGroupEmojiCatalog();
    const label = (emoji: string) => images.get(emoji)?.name ?? (emoji.startsWith("custom:") ? "自定义表情" : emoji);
    return <>
        {!!summary?.items.length && <div role="group" aria-label="表情回应" className="mt-2 flex flex-wrap gap-1">
            {summary.items.map(item => <button type="button" key={item.emoji} aria-pressed={item.mine}
                aria-label={`${label(item.emoji)} ${item.count} 人回应`} title={`${label(item.emoji)} · 右键查看回应者`}
                onClick={() => void toggle(item.emoji)}
                onContextMenu={event => { event.preventDefault(); event.stopPropagation(); open(event.currentTarget, item.emoji); }}
                className="inline-flex h-6 items-center gap-1 rounded-full border border-transparent bg-muted px-2 text-xs font-medium tabular-nums text-muted-foreground hover:border-border focus-visible:ring-2 focus-visible:ring-ring aria-pressed:border-primary/40 aria-pressed:bg-primary/15 aria-pressed:text-primary">
                <span className="text-sm leading-none"><EmojiGlyph emoji={item.emoji} className="size-4 object-contain" /></span>{item.count}
            </button>)}
        </div>}
        {panel && <Popover open onOpenChange={value => { if (!value) close(); }}>
            <PopoverAnchor virtualRef={{ current: panel.anchor }} />
            <PopoverContent aria-label={panel.emoji ? `${label(panel.emoji)} 的回应者` : "全部回应"}
                side="bottom" align="start" collisionPadding={8} className="w-56 p-1"
                onCloseAutoFocus={event => { event.preventDefault(); if (panel.anchor.isConnected) panel.anchor.focus({ preventScroll: true }); }}>
                <Details groupId={groupId} seq={seq} emoji={panel.emoji} version={summary?.version ?? 0} chiefAssistantId={chiefAssistantId} />
            </PopoverContent>
        </Popover>}
    </>;
}
