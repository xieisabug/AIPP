import { useEffect, useState, type ReactNode, type RefObject } from "react";
import { Link2, Link2Off, Loader2, Pencil, RefreshCw, Trash2, UserMinus, UserPlus } from "lucide-react";
import { Button } from "@/components/ui/button";
import { listen } from "@tauri-apps/api/event";
import { openSettings } from "@/lib/pendingSettingsRoute";
import { Input } from "@/components/ui/input";
import { Dialog, CompactDialogContent, CompactDialogHeader } from "@/components/ui/dialog";
import { Tabs, TabsList, TabsTrigger, TabsContent } from "@/components/ui/tabs";
import type { ButlerGroupMember } from "@/data/ButlerGroup";
import { FeishuPermissionPrompt } from "./FeishuPermissionPrompt";
import ButlerAvatar from "./ButlerAvatar";
import ButlerGroupAvatar from "./ButlerGroupAvatar";
import { GroupAppSettings } from "./groupApps";
import ButlerMemoryPanel from "./ButlerMemoryPanel";
import ButlerGroupWorkspaceTab from "./ButlerGroupWorkspaceTab";
import { getGroupFeishu, onButlerGroupChanged, syncGroupToFeishu, unbindGroupFeishu, type GroupFeishuState, type FeishuPermissionTicket } from "@/services/butlerGroupService";

interface Props {
    groupId: number;
    name: string;
    members: ButlerGroupMember[];
    /** 关闭后把焦点还给打开弹框的群名按钮。 */
    returnFocusRef?: RefObject<HTMLElement | null>;
    onClose: () => void;
    onRename: (name: string) => Promise<void>;
    /** 由调用方确认并执行；返回后本行结束“移出中”状态。 */
    onRemove: (member: ButlerGroupMember) => Promise<unknown>;
    onInvite: () => void;
    onReset: () => void;
    onDelete: () => void;
    resetting: boolean;
    canReset: boolean;
}

function SettingRow({ title, description, children }: { title: string; description: string; children: ReactNode }) {
    return <div className="flex items-center gap-4 px-4 py-3">
        <div className="min-w-0 flex-1">
            <p className="text-sm font-medium">{title}</p>
            <p className="mt-0.5 text-xs leading-relaxed text-muted-foreground">{description}</p>
        </div>
        {children}
    </div>;
}

const errorText = (reason: unknown) => reason instanceof Error ? reason.message : String(reason);

/** 与飞书群双向同步。也可以在飞书群里发送 /bind、/unbind，所以群有变化时重新读取状态。 */
export function GroupFeishuRow({ groupId }: { groupId: number }) {
    const [state, setState] = useState<GroupFeishuState | null>(null);
    const [busy, setBusy] = useState(false);
    const [ticket, setTicket] = useState<FeishuPermissionTicket | null>(null);
    const [error, setError] = useState("");
    useEffect(() => {
        let alive = true;
        setTicket(null);
        const load = () => getGroupFeishu(groupId)
            .then(next => { if (alive) { setState(next); if (next.bound) setTicket(null); } })
            .catch(reason => { if (alive) setError(`读取飞书同步状态失败：${errorText(reason)}`); });
        void load();
        const unlisten = onButlerGroupChanged(changed => { if (changed === groupId) void load(); });
        const settings = listen("feature_config_changed", load);
        return () => { alive = false; void unlisten.then(stop => stop()); void settings.then(stop => stop()); };
    }, [groupId]);
    async function toggle() {
        if (!state || busy) return;
        setBusy(true);
        setError("");
        try {
            const next = state.bound ? await unbindGroupFeishu(groupId)
                : ticket ? await syncGroupToFeishu(groupId, ticket.app_id) : await syncGroupToFeishu(groupId);
            setState(next);
            setTicket(next.authorization ?? null);
            if (ticket && next.authorization) setError("飞书尚未授予所需权限，请在授权页确认或等待组织审批后再试。");
        } catch (reason) {
            setError(errorText(reason));
        } finally {
            setBusy(false);
        }
    }
    const description = !state ? "正在读取…"
        : state.bound ? "已与飞书群双向同步：在飞书群里直接说话就会交给群成员，成员的回复也会发到飞书。"
        : state.unavailable ?? "机器人新建一个同名飞书群并拉你进去，之后两边的消息同步。也可以自己在飞书拉群、加入机器人后 @ 它并发送 /bind。";
    return <div>
        <SettingRow title="飞书群" description={description}>
            {state?.unavailable && !state.bound ? <Button variant="outline" size="sm" className="shrink-0"
                onClick={() => void openSettings("butler-config", "feishu#butler-feishu").catch(e => setError(errorText(e)))}>打开飞书接入</Button>
            : <Button variant="outline" size="sm" className="shrink-0" onClick={() => void toggle()}
                disabled={!state || busy}>
                {busy ? <Loader2 className="animate-spin" /> : state?.bound ? <Link2Off /> : <Link2 />}
                {state?.bound ? "解除同步" : ticket ? "已授权，继续同步" : "同步到飞书"}
            </Button>}
        </SettingRow>
        {ticket && !state?.bound && <div className="space-y-1 px-4 pb-3">
            <FeishuPermissionPrompt ticket={ticket} />
            <Button type="button" size="sm" variant="ghost" disabled={busy} onClick={() => { setTicket(null); setError(""); }}>取消</Button>
        </div>}
        {error && <p role="alert" className="-mt-1 break-words px-4 pb-3 text-xs text-destructive">{error}</p>}
    </div>;
}

export default function ButlerGroupInfoDialog({ groupId, name, members, returnFocusRef, onClose, onRename, onRemove, onInvite,
    onReset, onDelete, resetting, canReset }: Props) {
    const [draft, setDraft] = useState<string | null>(null);
    const [saving, setSaving] = useState(false);
    const [error, setError] = useState("");
    const [removingId, setRemovingId] = useState<number>();
    const cancelRename = () => { setDraft(null); setError(""); };
    async function saveName() {
        const next = draft?.trim();
        if (!next || saving) return;
        setSaving(true);
        setError("");
        try {
            if (next !== name) await onRename(next);
            setDraft(null);
        } catch (reason) {
            setError(reason instanceof Error ? reason.message : String(reason));
        } finally {
            setSaving(false);
        }
    }
    async function remove(member: ButlerGroupMember) {
        setRemovingId(member.id);
        try {
            await onRemove(member);
        } finally {
            setRemovingId(undefined);
        }
    }
    return <Dialog open onOpenChange={open => { if (!open && !saving) onClose(); }}>
        <CompactDialogContent className="h-[min(640px,88dvh,var(--aipp-vv-height,88dvh))] sm:max-w-[640px]"
            onEscapeKeyDown={event => {
                // 改名时 Esc 只取消改名，不关闭整个弹框
                if (draft === null) return;
                event.preventDefault();
                if (!saving) cancelRename();
            }}
            onCloseAutoFocus={event => {
                if (!returnFocusRef?.current) return;
                event.preventDefault();
                returnFocusRef.current.focus();
            }}>
            <CompactDialogHeader title="群聊信息" description="群成员、工作区、记忆与设置" showCloseButton={!saving} />
            <div className="flex shrink-0 items-center gap-4 px-4 pt-4 pb-3 sm:px-5">
                <ButlerGroupAvatar members={members} size={52} />
                <div className="min-w-0 flex-1">
                    {draft === null ? <div className="flex min-w-0 items-center gap-1">
                        <span className="truncate text-lg font-semibold" title={name}>{name}</span>
                        <Button iconLabel="修改群名" variant="ghost" size="icon" className="size-7 shrink-0 text-muted-foreground"
                            onClick={() => setDraft(name)}><Pencil className="size-3.5" /></Button>
                    </div> : <form className="flex items-center gap-2" onSubmit={e => { e.preventDefault(); void saveName(); }}>
                        <Input autoFocus autoComplete="off" aria-label="群聊名称" value={draft} maxLength={60} disabled={saving}
                            className="h-8" onChange={e => setDraft(e.target.value)} />
                        <Button size="sm" type="submit" disabled={saving || !draft.trim()}>
                            {saving && <Loader2 className="animate-spin" />}{saving ? "保存中…" : "保存"}
                        </Button>
                        <Button size="sm" variant="ghost" type="button" disabled={saving} onClick={cancelRename}>取消</Button>
                    </form>}
                    {error ? <p role="alert" className="mt-1 break-words text-xs text-destructive">保存群名失败：{error}</p>
                        : <p className="mt-0.5 text-xs text-muted-foreground">{members.length} 位成员</p>}
                </div>
            </div>
            <Tabs defaultValue="members" className="min-h-0 flex-1 gap-0">
                <div className="shrink-0 border-b border-border/60 px-4 pb-2.5 sm:px-5">
                    <TabsList className="grid w-full auto-cols-fr grid-flow-col">
                        <TabsTrigger value="members">成员</TabsTrigger>
                        <TabsTrigger value="workspace">工作区</TabsTrigger>
                        <TabsTrigger value="memory">记忆</TabsTrigger>
                        <TabsTrigger value="apps">群应用</TabsTrigger>
                        <TabsTrigger value="settings">设置</TabsTrigger>
                    </TabsList>
                </div>
                <TabsContent value="members" className="min-h-0 overflow-y-auto px-2 py-2 sm:px-3">
                    <ul className="space-y-0.5">
                        <li>
                            <button type="button" onClick={onInvite}
                                className="flex w-full items-center gap-3 rounded-lg px-2 py-2 text-left text-sm transition-colors hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring">
                                <span className="flex size-8 shrink-0 items-center justify-center rounded-full border border-dashed border-border text-muted-foreground">
                                    <UserPlus className="size-4" />
                                </span>
                                邀请成员
                            </button>
                        </li>
                        {members.map(member => {
                            const removing = removingId === member.id;
                            return <li key={member.id} className="flex items-center gap-3 rounded-lg px-2 py-2 hover:bg-muted/60">
                                <ButlerAvatar id={member.assistant_id} chief={member.is_chief} size={32} figure />
                                <span className="min-w-0 flex-1 truncate text-sm">{member.name}</span>
                                {members.length > 1 && <Button variant="ghost" size="icon" className="size-8 shrink-0 text-muted-foreground hover:text-foreground"
                                    iconLabel={`将 ${member.name} 移出群聊`} disabled={removingId !== undefined || resetting}
                                    onClick={() => void remove(member)}>
                                    {removing ? <Loader2 className="size-4 animate-spin" /> : <UserMinus className="size-4" />}
                                </Button>}
                            </li>;
                        })}
                    </ul>
                </TabsContent>
                <TabsContent value="workspace" className="min-h-0 overflow-y-auto px-4 py-4 sm:px-5">
                    <ButlerGroupWorkspaceTab groupId={groupId} />
                </TabsContent>
                <TabsContent value="memory" className="min-h-0 overflow-y-auto px-4 py-4 sm:px-5">
                    <ButlerMemoryPanel conversationId={groupId} scope="group" />
                </TabsContent>
                <TabsContent value="apps" className="min-h-0 overflow-y-auto px-4 py-4 sm:px-5"><GroupAppSettings /></TabsContent>
                <TabsContent value="settings" className="min-h-0 overflow-y-auto px-4 py-4 sm:px-5">
                    <div className="divide-y divide-border rounded-lg border border-border">
                        <GroupFeishuRow key={groupId} groupId={groupId} />
                        <SettingRow title="重置成员上下文"
                            description="每位成员在本群有独立的对话上下文。重置后从新的上下文开始，群消息和群记忆保留。">
                            <Button variant="outline" size="sm" className="shrink-0" disabled={!canReset} onClick={onReset}>
                                {resetting ? <Loader2 className="animate-spin" /> : <RefreshCw />}重置
                            </Button>
                        </SettingRow>
                        <SettingRow title="解散群聊" description="删除群消息和成员在本群的执行记录，成员的私聊不受影响。">
                            <Button variant="outline" size="sm" className="shrink-0 text-destructive hover:text-destructive"
                                disabled={resetting} onClick={onDelete}><Trash2 />解散</Button>
                        </SettingRow>
                    </div>
                </TabsContent>
            </Tabs>
        </CompactDialogContent>
    </Dialog>;
}
