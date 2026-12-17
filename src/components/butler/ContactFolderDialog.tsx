import { useState } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, CompactDialogContent, CompactDialogHeader, CompactDialogBody, CompactDialogFooter } from "@/components/ui/dialog";
import type { ContactFolder, ContactKind } from "./useContactFolders";

export interface FolderEditor {
    kind: ContactKind;
    rename?: ContactFolder;
    target?: ContactFolder;
    selected?: string;
}

interface Props {
    editor: FolderEditor;
    folders: ContactFolder[];
    rows: { id: string; label: string }[];
    onClose: () => void;
    onSave: (name: string, ids: string[]) => void;
}

export default function ContactFolderDialog({ editor, folders, rows, onClose, onSave }: Props) {
    const { rename, target, kind } = editor;
    const [name, setName] = useState(rename?.name ?? "");
    const [selected, setSelected] = useState(editor.selected ? [editor.selected] : []);
    const trimmed = name.trim();
    const duplicate = ["特别关心", "未分组"].includes(trimmed)
        || folders.some(f => f.kind === kind && f.id !== rename?.id && f.name === trimmed);
    const group = kind === "group";
    const action = target ? "移入" : rename ? "保存" : selected.length ? "创建并移入" : "创建";
    const title = target ? `移入「${target.name}」` : rename ? "重命名分组" : group ? "新建群聊分组" : "新建助手分组";
    const valid = target ? selected.length > 0 : !!trimmed && !duplicate;
    const membership = new Map(folders.flatMap(f => f.members.map(id => [id, f.name] as const)));
    const candidates = rows.filter(row => row.id.startsWith(kind + ":") && !target?.members.includes(row.id))
        .sort((a, b) => Number(membership.has(a.id)) - Number(membership.has(b.id)));
    return <Dialog open onOpenChange={value => { if (!value) onClose(); }}>
        <CompactDialogContent className="sm:max-w-md">
            <CompactDialogHeader title={title} description={title}/>
            <CompactDialogBody className="space-y-3">
                {!target && <>
                    <Input aria-label="分组名称" placeholder="分组名称" value={name} maxLength={32}
                        onChange={event => setName(event.target.value)}
                        onKeyDown={event => {
                            if (event.key === "Enter" && !event.nativeEvent.isComposing && valid) onSave(trimmed, selected);
                        }}/>
                    {duplicate && <p role="alert" className="text-xs text-destructive">分组名称已使用，请换一个名称。</p>}
                </>}
                {!rename && <div role="group" aria-label={group ? "选择群聊" : "选择助手"} className="max-h-72 overflow-y-auto">
                    {candidates.map(row => <label key={row.id} className="flex min-h-11 cursor-pointer items-center gap-3 rounded-lg px-2 hover:bg-muted">
                        <Checkbox aria-label={row.label} checked={selected.includes(row.id)} onCheckedChange={checked =>
                            setSelected(old => checked ? [...old, row.id] : old.filter(id => id !== row.id))}/>
                        <span className="min-w-0 flex-1 truncate text-sm">{row.label}</span>
                        <span className="max-w-[40%] truncate text-xs text-muted-foreground">{membership.get(row.id)}</span>
                    </label>)}
                    {target && !candidates.length && <p className="text-sm text-muted-foreground">所有{group ? "群聊" : "助手"}都已在组内</p>}
                </div>}
            </CompactDialogBody>
            <CompactDialogFooter>
                {!rename && <span className="mr-auto text-xs text-muted-foreground">已选 {selected.length}</span>}
                <Button variant="outline" onClick={onClose}>取消</Button>
                <Button disabled={!valid} onClick={() => onSave(trimmed, selected)}>{action}</Button>
            </CompactDialogFooter>
        </CompactDialogContent>
    </Dialog>;
}
