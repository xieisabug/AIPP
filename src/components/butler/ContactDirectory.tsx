import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useReducedMotion } from "motion/react";
import { ChevronRight, FolderPlus, Star } from "lucide-react";
import { Button } from "@/components/ui/button";
import { ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuSeparator, ContextMenuTrigger,
    ContextMenuSub, ContextMenuSubContent, ContextMenuSubTrigger } from "@/components/ui/context-menu";
import { confirmDialog } from "@/components/common/ConfirmHost";
import { cn } from "@/utils/utils";
import { useContactFolders, type ContactKind, type ContactFolder } from "./useContactFolders";
import ContactFolderDialog, { type FolderEditor } from "./ContactFolderDialog";
import ButlerSortableList from "./ButlerSortableList";

export interface ContactRow {
    id: string;
    label: string;
    render: (menu: ReactNode) => ReactNode;
    unread: boolean;
    pending: boolean;
}

export interface ContactJump {
    id: string;
    from?: { left: number; centerY: number; directoryTop: number };
}

export function completedContactJump(id: string, shortcut: HTMLButtonElement): ContactJump {
    const directory = shortcut.closest("nav")?.querySelector("[data-contact-directory]");
    if (!directory) return { id };
    const rect = shortcut.getBoundingClientRect();
    const directoryTop = directory.getBoundingClientRect().top;
    return { id, from: { left: rect.left, centerY: rect.top + rect.height / 2, directoryTop } };
}

interface Props {
    rows: ContactRow[];
    selected?: string;
    jump?: ContactJump;
    onCreateGroup: (ids: number[]) => void;
    renderAddAssistant: (onAdded: (id: number) => void, close: () => void) => ReactNode;
}

function moveFromShortcut(directory: HTMLElement, row: HTMLElement, from: NonNullable<ContactJump["from"]>) {
    const button = row.querySelector<HTMLElement>(".butler-contact");
    if (!button?.animate) return;
    // 目录收起顶部空位并滚到目标行，联系人从快捷入口移动到原位。
    // 两段位移共用同一条缓动曲线，扣除父级位移后，头像不会先反向移动。
    const directoryY = from.directoryTop - directory.getBoundingClientRect().top;
    const to = button.getBoundingClientRect();
    const x = from.left - to.left;
    const y = from.centerY - to.top - to.height / 2 - directoryY;
    const timing = { duration: 340, easing: "cubic-bezier(.28,.08,.2,1)" };
    row.dataset.contactFlight = "";
    const movement = button.animate([
        { transform: `translate(${x}px, ${y}px)`, clipPath: "inset(7px 4px round 9px)" },
        { transform: "translate(0, 0)", clipPath: "inset(0 round 10px)" },
    ], timing);
    const avatar = button.querySelector<HTMLElement>("[data-avatar-shape]");
    const name = button.querySelector<HTMLElement>("[data-contact-name]");
    const animations = [
        movement,
        directory.animate([{ transform: `translateY(${directoryY}px)` }, { transform: "none" }], timing),
        avatar?.animate([{ transform: "translateX(-6px) scale(.667)" }, { transform: "none" }], timing),
        name?.animate([{ transform: "translate(-14px, 8px)" }, { transform: "none" }], timing),
        name?.nextElementSibling?.animate([{ opacity: 0 }, { opacity: 1 }], { delay: 100, duration: 180, fill: "backwards" }),
    ];
    const clear = () => { delete row.dataset.contactFlight; };
    movement.onfinish = clear;
    return () => {
        clear();
        animations.forEach(animation => animation?.cancel());
    };
}

function signals(rows: ContactRow[]) {
    return <>
        {rows.some(row => row.pending) && <span aria-label="待处理" className="size-2 shrink-0 rounded-full bg-amber-500"/>}
        {rows.some(row => row.unread) && <span aria-label="未读" className="size-2 shrink-0 rounded-full bg-primary"/>}
    </>;
}

export default function ContactDirectory({ rows, selected, jump, onCreateGroup, renderAddAssistant }: Props) {
    const model = useContactFolders();
    const { folders, stars, open, ready } = model;
    const [kind, setKind] = useState<ContactKind>(() => localStorage.getItem("butler-contact-tab") === "group" ? "group" : "assistant");
    const [editor, setEditor] = useState<FolderEditor>();
    const [adding, setAdding] = useState<string>();
    const directory = useRef<HTMLDivElement>(null);
    const reducedMotion = useReducedMotion();
    const cancelMove = useRef<(() => void) | undefined>(undefined);
    const tabRows = rows.filter(row => row.id.startsWith(kind + ":"));
    const sections = folders.filter(f => f.kind === kind);
    const starred = tabRows.filter(row => stars.includes(row.id));
    const starKey = "star:" + kind;
    const keys = sections.map(f => f.id);
    if (starred.length) keys.unshift(starKey);
    const showTab = (next: ContactKind) => {
        setKind(next);
        localStorage.setItem("butler-contact-tab", next);
    };
    // 跟随外部定位和顶部快捷入口。手动切换列表不改变聊天或已读状态。
    const [lastTarget, setLastTarget] = useState({ selected, jump });
    const [locate, setLocate] = useState<ContactJump | undefined>(jump ?? (selected ? { id: selected } : undefined));
    if (lastTarget.selected !== selected || lastTarget.jump !== jump) {
        setLastTarget({ selected, jump });
        const selection = selected ? { id: selected } : undefined;
        setLocate(lastTarget.jump !== jump ? jump : selection);
    }
    useLayoutEffect(() => () => {
        cancelMove.current?.();
        cancelMove.current = undefined;
    }, [selected, jump]);
    useLayoutEffect(() => {
        if (!locate || !ready) return;
        const { id, from } = locate;
        const next = id.startsWith("group:") ? "group" : "assistant";
        if (next !== kind) showTab(next);
        const folder = folders.find(f => f.members.includes(id));
        if (folder && !open.includes(folder.id)) model.expand([folder.id]);
        const node = directory.current;
        if (!node) return;
        const reveal = () => {
            const row = node.querySelector<HTMLElement>(`[data-butler-sort-id="${id}"]`);
            if (!row) return false;
            row.scrollIntoView?.({ block: "nearest" });
            if (from && !reducedMotion && !node.closest("nav")?.querySelector(`[data-butler-active-id="${id}"]`)) {
                cancelMove.current = moveFromShortcut(node, row, from);
            }
            setLocate(undefined);
            return true;
        };
        if (reveal()) return;
        const observer = new MutationObserver(() => {
            if (reveal()) observer.disconnect();
        });
        observer.observe(node, { childList: true, subtree: true });
        const timer = setTimeout(() => setLocate(undefined), 1500);
        return () => { observer.disconnect(); clearTimeout(timer); };
    }, [locate, ready, folders, kind, open, reducedMotion]);

    function actions(id: string) {
        if (!ready) return null;
        const current = sections.find(folder => folder.members.includes(id));
        return <>
            <ContextMenuItem onSelect={() => model.toggleStar(id)}>{stars.includes(id) ? "取消特别关心" : "设为特别关心"}</ContextMenuItem>
            <ContextMenuSub>
                <ContextMenuSubTrigger>移动到</ContextMenuSubTrigger>
                <ContextMenuSubContent>
                    {sections.filter(f => f !== current).map(f =>
                        <ContextMenuItem key={f.id} onSelect={() => model.move([id], f.id)}>{f.name}</ContextMenuItem>)}
                    {current && <ContextMenuItem onSelect={() => model.move([id], null)}>移出分组</ContextMenuItem>}
                    {sections.length > 0 && <ContextMenuSeparator/>}
                    <ContextMenuItem onSelect={() => setEditor({ kind, selected: id })}>新建分组</ContextMenuItem>
                </ContextMenuSubContent>
            </ContextMenuSub>
            <ContextMenuSeparator/>
        </>;
    }
    function saveEditor(name: string, ids: string[]) {
        if (!editor) return;
        if (editor.rename) {
            model.update(folders.map(f => f.id === editor.rename!.id ? { ...f, name } : f));
        } else if (editor.target) {
            model.move(ids, editor.target.id);
        } else {
            const folder = { kind: editor.kind, name, members: ids, id: crypto.randomUUID() };
            model.move(ids, folder.id, folder);
        }
        setEditor(undefined);
    }
    async function remove(folder: ContactFolder) {
        if (await confirmDialog({
            title: `删除分组「${folder.name}」？`,
            description: "组内的联系人将移到列表外层，聊天记录和特别关心会保留。",
            destructive: true, confirmText: "删除分组",
        })) model.update(folders.filter(f => f.id !== folder.id));
    }
    const listActions = <>
        <ContextMenuItem disabled={!ready} onSelect={() => setEditor({ kind })}>新建分组</ContextMenuItem>
        {!!keys.length && <>
            <ContextMenuItem onSelect={() => model.expand(keys)}>全部展开</ContextMenuItem>
            <ContextMenuItem onSelect={() => model.expand(keys, false)}>全部折叠</ContextMenuItem>
        </>}
    </>;
    function header(id: string, name: string, members: ContactRow[]) {
        const expanded = open.includes(id);
        return <button type="button" aria-expanded={expanded} aria-label={name}
            className="flex min-h-9 w-full items-center gap-1.5 rounded-lg px-1.5 text-left text-sm hover:bg-muted [@media(hover:none)]:min-h-11"
            onClick={() => model.expand([id], !expanded)}>
            <ChevronRight className={cn("size-3.5 shrink-0 transition-transform", expanded && "rotate-90")}/>
            {id === starKey && <Star className="size-3.5 shrink-0 fill-amber-500 text-amber-500"/>}
            <span className="truncate" title={name}>{name}</span>
            {!expanded && signals(members)}
        </button>;
    }
    const sortableSections = sections.map(folder => {
        const members = tabRows.filter(row => folder.members.includes(row.id));
        const content = <ContextMenu>
            <ContextMenuTrigger asChild>{header(folder.id, folder.name, members)}</ContextMenuTrigger>
            <ContextMenuContent>
                {kind === "assistant" && <>
                    <ContextMenuItem onSelect={() => setAdding(folder.id)}>添加助手</ContextMenuItem>
                    <ContextMenuItem disabled={!members.length}
                        onSelect={() => onCreateGroup(members.map(row => Number(row.id.split(":")[1])))}>发起群聊</ContextMenuItem>
                </>}
                <ContextMenuItem onSelect={() => setEditor({ kind, target: folder })}>{kind === "assistant" ? "移入助手" : "移入群聊"}</ContextMenuItem>
                <ContextMenuItem onSelect={() => setEditor({ kind, rename: folder })}>重命名分组</ContextMenuItem>
                <ContextMenuSeparator/>
                {listActions}
                <ContextMenuSeparator/>
                <ContextMenuItem variant="destructive" onSelect={() => void remove(folder)}>删除分组</ContextMenuItem>
            </ContextMenuContent>
        </ContextMenu>;
        return { ...folder, label: folder.name, expanded: open.includes(folder.id), content };
    });
    return <div ref={directory} data-contact-directory="" className="flex min-h-40 flex-1 flex-col">
        <div className="mb-1 flex items-center gap-1">
            <div data-slot="tabs-list" className="flex min-w-0 flex-1 rounded-lg bg-muted p-0.5">
                {(["assistant", "group"] as const).map(tab => <button key={tab} type="button" data-slot="tabs-trigger" data-state={kind === tab ? "active" : "inactive"} aria-pressed={kind === tab}
                    aria-label={tab === "assistant" ? "助手" : "群聊"}
                    className="flex min-h-7 flex-1 items-center justify-center gap-1 rounded-md text-[13px] text-muted-foreground aria-pressed:bg-background aria-pressed:font-medium aria-pressed:text-foreground aria-pressed:shadow-xs [@media(hover:none)]:min-h-11"
                    onClick={() => { setLocate(undefined); showTab(tab); }}>
                    {tab === "assistant" ? "助手" : "群聊"}
                    {kind !== tab && signals(rows.filter(row => row.id.startsWith(tab + ":")))}
                </button>)}
            </div>
            <Button type="button" variant="ghost" size="icon" iconLabel="新建分组" disabled={!ready}
                className="size-8 text-muted-foreground [@media(hover:none)]:size-11" onClick={() => setEditor({ kind })}><FolderPlus/></Button>
        </div>
        {model.failed && <Button variant="ghost" onClick={model.refresh}>重新读取分组</Button>}
        {!!starred.length && <>
            {header(starKey, "特别关心", starred)}
            {open.includes(starKey) && starred.map(row => <div className="pl-3" key={row.id}>{row.render(actions(row.id))}</div>)}
        </>}
        <ButlerSortableList enabled={ready} tab={kind} sections={sortableSections} onSortSections={model.sort}
            movingFromShortcut={!!locate?.from}
            onMoveToSection={(id, target) => model.move([id], target)}
            rows={rows.map(row => ({
                id: row.id, label: row.label, hidden: !row.id.startsWith(kind + ":"),
                content: row.id.startsWith(kind + ":") ? row.render(actions(row.id)) : null,
            }))}/>
        <ContextMenu>
            <ContextMenuTrigger data-contact-empty-space="" className="min-h-12 flex-1"/>
            <ContextMenuContent>{listActions}</ContextMenuContent>
        </ContextMenu>
        {editor && <ContactFolderDialog editor={editor} folders={folders} rows={rows} onClose={() => setEditor(undefined)} onSave={saveEditor}/>}
        {adding && renderAddAssistant(id => model.move(["assistant:" + id], adding), () => setAdding(undefined))}
    </div>;
}
