import { useState } from "react";
import { Pencil, RefreshCw, Trash2, UserMinus, UserPlus } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Dialog, CompactDialogContent, CompactDialogHeader } from "@/components/ui/dialog";
import { Tabs, TabsList, TabsTrigger, TabsContent } from "@/components/ui/tabs";
import type { ButlerGroupMember } from "@/data/ButlerGroup";
import ButlerAvatar from "./ButlerAvatar";
import ButlerGroupAvatar from "./ButlerGroupAvatar";
import ButlerMemoryPanel from "./ButlerMemoryPanel";

interface Props {
    groupId: number;
    name: string;
    members: ButlerGroupMember[];
    onClose: () => void;
    onRename: (name: string) => Promise<void>;
    onRemove: (member: ButlerGroupMember) => Promise<void>;
    onInvite: () => void;
    onReset: () => void;
    onDelete: () => void;
    resetting: boolean;
    canReset: boolean;
}

export default function ButlerGroupInfoDialog({ groupId, name, members, onClose, onRename, onRemove, onInvite,
    onReset, onDelete, resetting, canReset }: Props) {
    const [draft, setDraft] = useState<string | null>(null);
    const [saving, setSaving] = useState(false);
    const [error, setError] = useState("");
    async function saveName() {
        if (!draft?.trim() || saving) return;
        setSaving(true);
        setError("");
        try {
            if (draft.trim() !== name) await onRename(draft.trim());
            setDraft(null);
        } catch (reason) {
            setError(String(reason));
        } finally {
            setSaving(false);
        }
    }
    return <Dialog open onOpenChange={open => { if (!open) onClose(); }}>
        <CompactDialogContent className="h-[min(640px,88dvh)] sm:max-w-[720px]" onCloseAutoFocus={event => {
            event.preventDefault();
            document.querySelector<HTMLButtonElement>('[data-aipp-slot="butler-group-header"] [title="群聊信息"]')?.focus();
        }}>
            <CompactDialogHeader title="群聊信息" description="群成员、记忆与设置" />
            <div className="flex shrink-0 items-center gap-4 px-5 py-4">
                <ButlerGroupAvatar members={members} size={52} />
                <div className="min-w-0 flex-1">
                    {draft === null ? <div className="flex items-center gap-2"><span className="truncate text-lg font-semibold">{name}</span>
                        <Button iconLabel="修改群名" variant="ghost" size="icon" className="size-7" onClick={() => setDraft(name)}><Pencil /></Button>
                    </div> : <form className="flex items-center gap-2" onSubmit={e => { e.preventDefault(); void saveName(); }}>
                        <Input autoFocus aria-label="群聊名称" value={draft} maxLength={60} disabled={saving} onChange={e => setDraft(e.target.value)} />
                        <Button size="sm" type="submit" disabled={saving || !draft.trim()}>{saving ? "保存中…" : "保存"}</Button>
                        <Button size="sm" variant="ghost" type="button" disabled={saving} onClick={() => { setDraft(null); setError(""); }}>取消</Button>
                    </form>}
                    {error && <p role="alert" className="text-xs text-destructive">保存群名失败：{error}</p>}
                    <span className="text-xs text-muted-foreground">{members.length} 位成员</span>
                </div>
            </div>
            <Tabs defaultValue="members" className="min-h-0 flex-1 gap-0">
                <TabsList className="mx-5 mb-2 grid w-auto shrink-0 grid-cols-3">
                    <TabsTrigger value="members">成员</TabsTrigger><TabsTrigger value="memory">记忆</TabsTrigger><TabsTrigger value="settings">设置</TabsTrigger>
                </TabsList>
                <TabsContent value="members" className="min-h-0 overflow-y-auto border-t border-border px-5 py-3">
                    <section className="space-y-1">
                        <div className="flex items-center justify-between">
                            <span className="text-xs text-muted-foreground">成员 · {members.length}</span>
                            <Button variant="ghost" size="sm" className="h-7 gap-1 px-2 text-xs" onClick={onInvite}>
                                <UserPlus className="size-3.5" />邀请成员
                            </Button>
                        </div>
                        {members.map(member => <div key={member.id} className="group flex items-center gap-2.5 rounded-lg px-1.5 py-1.5 hover:bg-muted">
                            <ButlerAvatar id={member.assistant_id} chief={member.is_chief} size={28} figure />
                            <span className="min-w-0 flex-1 truncate text-sm">{member.name}</span>
                            {members.length > 1 && <button type="button" title={`将 ${member.name} 移出群聊`} aria-label={`将 ${member.name} 移出群聊`}
                                className="aipp-icon-button rounded p-1 text-muted-foreground opacity-0 transition-opacity hover:bg-background hover:text-foreground group-hover:opacity-100 focus-visible:opacity-100"
                                onClick={() => void onRemove(member)}><UserMinus className="size-3.5" /></button>}
                        </div>)}
                    </section>
                </TabsContent>
                <TabsContent value="memory" className="min-h-0 overflow-y-auto border-t border-border px-5 py-3">
                    <ButlerMemoryPanel conversationId={groupId} scope="group" />
                </TabsContent>
                <TabsContent value="settings" className="min-h-0 space-y-3 overflow-y-auto border-t border-border px-5 py-3">
                    <Button variant="ghost" className="flex" disabled={!canReset} onClick={onReset}><RefreshCw />重置群成员上下文</Button>
                    <Button variant="ghost" className="text-destructive" disabled={resetting} onClick={onDelete}><Trash2 />解散群聊</Button>
                </TabsContent>
            </Tabs>
            <p className="shrink-0 border-t border-border px-5 py-3 text-xs text-muted-foreground">每位成员在本群拥有独立的对话上下文。</p>
        </CompactDialogContent>
    </Dialog>;
}
