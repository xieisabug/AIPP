import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useImperativeHandle, type Ref, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, Loader2, PanelRightOpen, Users } from "lucide-react";
import { toast } from "sonner";
import IconButton from "@/components/IconButton";
import useFileManagement from "@/hooks/useFileManagement";
import useFileDropHandler from "@/hooks/useFileDropHandler";
import FileDropArea from "@/components/FileDropArea";
import { AttachmentType } from "@/data/Conversation";
import InputArea, { type InputAreaRef } from "@/components/conversation/InputArea";
import { useConversationDraft } from "@/hooks/useConversationDraft";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import { reuseEquivalentRows } from "@/utils/streamingMessageState";
import type { LoadedPlugin } from "@/services/PluginRuntime";
import type { MentionCandidate } from "@/components/conversation/AssistantCompletionList";
import { Button } from "@/components/ui/button";
import { afterSendMotion } from "@/components/conversation/sendMotion";
import ButlerGroupInfoDialog from "./ButlerGroupInfoDialog";
import {
    AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
    AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import type { AssistantListItem } from "@/data/Assistant";
import { type ButlerGroupDetail, type ButlerGroupMember, type ButlerGroupMessage } from "@/data/ButlerGroup";
import * as groups from "@/services/butlerGroupService";
import { ConversationStatsDialog } from "@/components/token-statistics";
import ButlerAvatar from "./ButlerAvatar";
import ButlerGroupAvatar from "./ButlerGroupAvatar";
import ButlerGroupMemberPicker from "./ButlerGroupMemberPicker";
import type { GroupPermission } from "./GroupPermissionCard";
import { useGroupResults } from "./butlerGroupResults";
import ButlerGroupSidebar from "./ButlerGroupSidebar";
import ButlerGroupTranscript from "./ButlerGroupTranscript";
import { ButlerQuoteChip, ButlerQuoteContext, type ButlerQuoteTarget } from "./ButlerQuote";
import { useFocusedWindow } from "@/hooks/useFocusedWindow";
import { FloatingWindowControls, WINDOW_HEADER_HEIGHT, WindowControls, dragRegionProps, useFramelessTitleBar } from "@/components/window/WindowTitleBar";
import { OnboardingSetupChip } from "@/components/onboarding/OnboardingSetup";
import { groupReadKey, mentionTargets, mergeMessages } from "./butlerGroupModel";

interface Props {
    ref?: Ref<{ toggleSidebar: () => void }>;
    groupId: number;
    pluginList?: LoadedPlugin[];
    sourceSeq?: number;
    permissions?: GroupPermission[];
    onSourceLocated?: () => void;
    chiefName: string;
    assistants: AssistantListItem[];
    onDeleted: () => void;
}

/** 打开群聊时一次取回全部历史（与私聊一样交给虚拟列表），不再分页“查看更早的消息”。 */
const HISTORY_PAGE_SIZE = 200;

export default function ButlerGroupChat({ ref, groupId, pluginList, chiefName, assistants, onDeleted, permissions, sourceSeq, onSourceLocated }: Props) {
    const [detail, setDetail] = useState<(ButlerGroupDetail & { synced: boolean }) | null>(null);
    const [loadError, setLoadError] = useState("");
    const { fileInfoList, composerAttachments, clearFileInfoList, returnFiles, handleChooseFile, handlePaste, handleDeleteFile, handleDropFiles, addLocalPaths } = useFileManagement();
    const { isDragging, setIsDragging, dropRef } = useFileDropHandler(handleDropFiles, addLocalPaths, !!detail);
    const [draft, setDraft] = useConversationDraft(`butler-group-${groupId}`);
    const inputRef = useRef<InputAreaRef>(null);
    const openedGroupId = detail?.id;
    useLayoutEffect(() => {
        if (openedGroupId === groupId) inputRef.current?.focus();
    }, [openedGroupId, groupId]);
    // 引用与私聊共用同一套组件：悬浮条/右键菜单的“引用回复”写入这里，输入框上方显示引用标签。id 是群消息序号。
    const [quote, setQuote] = useState<ButlerQuoteTarget | null>(null);
    const quoteState = useMemo(() => ({ quote, setQuote }), [quote]);
    const [sending, setSending] = useState(false);
    const [stopping, setStopping] = useState(false);
    const [panelOpen, setPanelOpen] = useState(false);
    // 无系统标题栏时头部空白处可拖动窗口；群聊头部贴着窗口右上角，Windows 窗口控制按钮排在末尾
    const framelessTitleBar = useFramelessTitleBar();
    const drag = dragRegionProps(framelessTitleBar);
    const [inviteOpen, setInviteOpen] = useState(false);
    const [confirmation, setConfirmation] = useState<"reset" | "delete" | null>(null);
    const [resetting, setResetting] = useState(false);
    const [narrow, setNarrow] = useState(true);
    const [sidebarOverride, setSidebarOverride] = useState<boolean>();
    const [sidebarSeq, setSidebarSeq] = useState<number>();
    const expanded = sidebarOverride ?? !narrow;
    const toggleSidebar = useCallback(() => setSidebarOverride(!expanded), [expanded]);
    useImperativeHandle(ref, () => ({ toggleSidebar }), [toggleSidebar]);
    const ready = !!detail;
    useLayoutEffect(() => {
        const root = dropRef.current;
        if (!root || !ready) return;
        let previous: boolean | undefined;
        const measure = () => {
            const next = root.clientWidth < 720;
            if (previous === next) return;
            previous = next;
            setNarrow(next);
            setSidebarOverride(undefined);
        };
        measure();
        const observer = new ResizeObserver(measure);
        observer.observe(root);
        return () => observer.disconnect();
    }, [ready, dropRef]);
    const pendingPost = useRef<{ signature: string; key: string } | null>(null);
    const [localPost, setLocalPost] = useState<ButlerGroupMessage>();
    const historyLoaded = useRef(false);
    const loadedThrough = useRef(0);
    const revision = useRef(0);
    const replying = !!detail && (detail.routing || detail.turns.length > 0);

    const refresh = useCallback(async (syncIsCurrent?: () => boolean) => {
        const loadFullHistory = !!syncIsCurrent || !historyLoaded.current;
        const version = ++revision.current;
        const current = () => version === revision.current && (!syncIsCurrent || syncIsCurrent());
        try {
            const next = await groups.getButlerGroup(groupId);
            const pages: ButlerGroupMessage[][] = [next.messages];
            let before = next.messages[0]?.seq ?? 0;
            while (next.has_more && before > 0 && (loadFullHistory || before > loadedThrough.current + 1)) {
                if (!current()) return false;
                const page = await groups.listOlderButlerGroupMessages(groupId, before, HISTORY_PAGE_SIZE);
                if (!page.length || page[0].seq >= before) break;
                pages.push(page);
                before = page[0].seq;
                if (page.length < HISTORY_PAGE_SIZE) break;
            }
            if (syncIsCurrent) await new Promise<void>(resolve => afterSendMotion(resolve));
            if (!current()) return false;
            const incoming = pages.reverse().flat();
            historyLoaded.current = true;
            loadedThrough.current = next.messages.at(-1)?.seq ?? 0;
            setDetail(previous => {
                const messages = mergeMessages(previous?.messages ?? [], incoming, loadFullHistory);
                return {
                    ...next, messages,
                    members: reuseEquivalentRows(previous?.members ?? [], next.members, member => member.id),
                    synced: !!previous && !!syncIsCurrent && messages !== previous.messages,
                };
            });
            setLoadError("");
        } catch (error) {
            if (!current()) return false;
            if (syncIsCurrent) throw error;
            setLoadError(String(error));
        }
        return true;
    }, [groupId]);

    const requestSync = useDataRefresh({
        events: ["conversation_data_changed"], identity: groupId, paused: sending || replying,
        refresh: async isCurrent => {
            // A local group event can supersede the full read with a newer tail page.
            // Retry the sync so older edits and deletions are still applied.
            if (!await refresh(isCurrent) && isCurrent()) requestSync();
        },
    });

    useEffect(() => {
        let timer: ReturnType<typeof setTimeout> | undefined;
        void refresh();
        const subscription = groups.onButlerGroupChanged(changed => {
            if (changed !== groupId) return;
            clearTimeout(timer);
            timer = setTimeout(() => afterSendMotion(() => void refresh()), 80);
        });
        return () => {
            clearTimeout(timer);
            ++revision.current;
            void subscription.then(stop => stop()).catch(() => {});
        };
    }, [groupId, refresh]);

    const messages = detail?.messages ?? [];
    const displayMessages = useMemo(() =>
        localPost?.group_id === groupId && !messages.some(row => row.request_key === localPost.request_key)
            ? [...messages, localPost] : messages, [localPost, groupId, messages]);
    const focused = useFocusedWindow();
    const lastSeq = messages.length ? messages[messages.length - 1].seq : 0;
    const marked = useRef(new Set<number>());
    useEffect(() => { marked.current = new Set(); }, [groupId]);
    useEffect(() => {
        if (!lastSeq || !focused || !document.hasFocus() || document.hidden) return;
        const receipts = marked.current;
        const visible = messages.filter(m => m.sender_member != null && m.kind === "message" && !receipts.has(m.seq)).map(m => m.seq);
        if (!visible.length) return;
        for (const seq of visible) receipts.add(seq);
        void groups.markRepliesRead(groupId, lastSeq, true, visible).catch(error => {
            for (const seq of visible) receipts.delete(seq);
            console.warn("记录群聊已读失败", error);
        });
    }, [groupId, messages, lastSeq, focused]);

    const members = useMemo(() => detail?.members ?? [], [detail?.members]);
    const speakers = useMemo(() => {
        const map = new Map(members.map(m => [m.conversation_id, m]));
        for (const message of displayMessages) {
            if (message.source_conversation_id && message.sender_member != null && message.sender_assistant != null && !map.has(message.source_conversation_id)) {
                map.set(message.source_conversation_id, { id: message.sender_member!, conversation_id: message.source_conversation_id,
                    assistant_id: message.sender_assistant, name: message.sender_name, is_chief: false });
            }
        }
        return map;
    }, [displayMessages, members]);
    const results = useGroupResults([...speakers.keys()].sort((a, b) => a - b).join(","));
    const running = useMemo(() => {
        const ids = new Set((detail?.turns ?? []).filter(turn => turn.state === "running").map(turn => turn.member_id));
        return members.filter(member => ids.has(member.id));
    }, [detail?.turns, members]);

    // @ 候选交给通用输入框过滤（支持拼音/首字母），这里只提供本群成员与头像。
    const mentionCandidates = useMemo<MentionCandidate[]>(() => mentionTargets(members).map(target => ({
        id: target.id,
        name: target.name,
        description: target.description,
        icon: target.member
            ? <ButlerAvatar id={target.member.assistant_id} chief={target.member.is_chief} size={20} figure />
            : <Users className="size-4 text-muted-foreground" />,
    })), [members]);

    const send = async (body: string) => {
        const files = fileInfoList ?? [];
        if ((!body && !files.length) || sending || resetting) return;
        const ids = files.map(file => file.id);
        const replyTo = quote?.id ?? null;
        const signature = JSON.stringify([body, replyTo, ids]);
        if (pendingPost.current?.signature !== signature) {
            pendingPost.current = { signature, key: crypto.randomUUID() };
        }
        const requestKey = pendingPost.current.key;
        setLocalPost({
            group_id: groupId, seq: Number.MAX_SAFE_INTEGER, request_key: requestKey, sendStatus: "sending",
            sender_member: null, sender_assistant: null, sender_name: "", kind: "message", body,
            attachment_list: files.map(file => ({ id: file.id, attachment_url: file.path, attachment_type: AttachmentType[file.type], attachment_content: file.thumbnail })),
            reply_to: replyTo, created_at: new Date().toISOString(), source_conversation_id: null, source_message_id: null,
        });
        setSending(true);
        setDraft("");
        setQuote(null);
        clearFileInfoList();
        try {
            const message = await groups.postButlerGroupMessage(groupId, requestKey, body, replyTo, ids);
            pendingPost.current = null;
            // 用同一 request_key 将正式序号交给已经上屏的气泡；等发送动画结束再换，避免整表重渲染掉帧。
            afterSendMotion(() => {
                setLocalPost(current => current?.request_key === requestKey ? undefined : current);
                setDetail(previous => previous ? { ...previous, routing: true, synced: false, messages: mergeMessages(previous.messages, [message]) } : previous);
                void refresh();
            });
        } catch (error) {
            setLocalPost(current => current && { ...current, sendStatus: "failed", sendError: String(error) });
            setDraft(current => current || body);
            if (quote) setQuote(current => current ?? quote);
            returnFiles(files);
            // 草稿保留，重试时沿用同一个 request key，后端不会重复入群
            toast.error(`发送群消息失败：${error}`);
        } finally {
            setSending(false);
        }
    };

    const stop = async () => {
        setStopping(true);
        try {
            const result = await groups.stopButlerGroupReplies(groupId);
            if (result.errors.length) toast.error(result.errors.join("\n"));
        } catch (error) {
            toast.error(`停止回复失败：${error}`);
        } finally {
            setStopping(false);
            void refresh();
        }
    };

    // 与私聊同一套发送键语义：有内容就发送（成员回复中也可以插话）；输入为空且有人在回复时，按钮/回车是停止。
    const handleSend = (emptyPrompt?: string) => {
        const body = draft.trim();
        if (body || fileInfoList?.length) void send(body);
        else if (!replying && emptyPrompt) void send(emptyPrompt);
        else if (replying && !stopping) void stop();
    };

    const removeMember = async (member: ButlerGroupMember) => {
        try {
            await groups.removeButlerGroupMember(groupId, member.id);
            await refresh();
        } catch (error) {
            toast.error(String(error));
        }
    };

    const deleteGroup = async () => {
        try {
            await groups.deleteButlerGroup(groupId);
            setDraft("");
            localStorage.removeItem(groupReadKey(groupId));
            onDeleted();
        } catch (error) {
            toast.error(String(error));
        }
    };

    const resetContext = async () => {
        setResetting(true);
        try {
            const result = await groups.resetButlerGroupContext(groupId, members.map(member => member.conversation_id));
            await refresh();
            if (result.errors.length) toast.warning(`群成员上下文已重置，停止旧回复时出错：${result.errors.join("；")}`);
            else toast.success("已重置群成员上下文");
        } catch (error) {
            toast.error(String(error));
        } finally {
            setResetting(false);
        }
    };

    if (!detail) {
        return <div className="flex h-full select-none items-center justify-center p-6 text-sm text-muted-foreground" {...drag}>
            <FloatingWindowControls centerY={WINDOW_HEADER_HEIGHT / 2} right={12} />
            {loadError ? <div className="space-y-3 text-center"><p className="whitespace-pre-wrap text-destructive">{loadError}</p>
                <Button variant="outline" size="sm" onClick={() => void refresh()}>重试</Button></div> : "正在打开群聊…"}
        </div>;
    }

    const discussion = detail.turns.filter(turn => turn.rounds > 1).sort((a, b) => b.round - a.round)[0];
    const typing = running.length ? `${running.map(member => member.name).join("、")} 正在输入…` : "";
    const subtitle = discussion
        ? [`讨论中 · 第 ${discussion.round}/${discussion.rounds} 轮`, typing].filter(Boolean).join(" · ")
        : typing || `${members.length} 位成员`;

    return <div ref={dropRef} className="relative flex h-full min-h-0 min-w-0" data-aipp-slot="butler-group-chat">
        {isDragging && <FileDropArea onDragChange={setIsDragging} onFilesSelect={handleDropFiles} />}
        <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
            <div className="grid flex-none select-none grid-cols-[minmax(0,1fr)_minmax(0,auto)_minmax(max-content,1fr)] items-center gap-2 border-b border-border px-3" style={{ height: WINDOW_HEADER_HEIGHT }}
                {...drag} data-aipp-slot="butler-group-header">
                <div className="self-stretch" {...drag} />
                <button type="button" onClick={() => setPanelOpen(true)}
                    className="flex min-w-0 max-w-[26rem] items-center gap-2 rounded-lg px-2 py-1 text-left transition-colors hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring"
                    title="群聊信息">
                    <ButlerGroupAvatar members={members} size={28} />
                    <span className="flex min-w-0 flex-col">
                        <span className="truncate text-sm font-medium leading-4">{detail.name}</span>
                        <span className={`truncate text-[11px] leading-[14px] ${running.length || discussion ? "text-foreground/70" : "text-muted-foreground"}`}>{subtitle}</span>
                    </span>
                    <ChevronDown className="size-3 shrink-0 text-muted-foreground" />
                </button>
                <div className="flex items-center justify-end gap-1 self-stretch" {...drag}>
                    <OnboardingSetupChip />
                    <ConversationStatsDialog groupId={groupId} />
                    {!expanded && <IconButton icon={<PanelRightOpen className="size-4" />} ghost title="展开会话详情" onClick={toggleSidebar} />}
                    {!expanded && <WindowControls className="ml-2" />}
                </div>
            </div>

            <ButlerQuoteContext.Provider value={quoteState}>
            {/* 消息列表与私聊同一套（见 ButlerGroupTranscript）：输入框悬浮在列表底部之上，尾部空间由列表留出。 */}
            <ButlerGroupTranscript results={results} speakers={speakers} permissions={permissions} historyLoaded={detail.id === groupId && historyLoaded.current} groupId={groupId}
                pluginList={pluginList} syncedHistory={detail.synced && displayMessages === messages}
                sourceSeq={sidebarSeq ?? sourceSeq} onSourceLocated={sidebarSeq === undefined ? onSourceLocated : () => setSidebarSeq(undefined)}
                messages={displayMessages} members={members} running={running} turns={detail.interaction_turns} />

            <InputArea
                ref={inputRef}
                sidebarVisible={expanded && !narrow}
                permissionConversationIds={members.map(member => member.conversation_id)}
                allowAttachmentOnlySend
                fileInfoList={composerAttachments}
                handleChooseFile={handleChooseFile}
                handlePaste={handlePaste}
                handleDeleteFile={handleDeleteFile}
                inputText={draft}
                setInputText={setDraft}
                handleSend={handleSend}
                aiIsResponsing={replying}
                placement="bottom"
                sendButtonIcon={sending || stopping ? <Loader2 size={20} className="animate-spin text-action-foreground" /> : undefined}
                commandMode="butler"
                onContextCommand={async command => {
                    if (!members.length) throw new Error("群聊没有成员");
                    const failures: string[] = [];
                    for (const member of members) {
                        try {
                            await invoke("run_conversation_context_command", { conversationId: member.conversation_id, command });
                        } catch (error) {
                            failures.push(`${member.name}：${String(error)}`);
                        }
                    }
                    if (failures.length) throw new Error(failures.join("；"));
                    toast.success(command === "reload" ? "群成员会话已重新加载" : "已向群成员会话执行压缩命令");
                }}
                mentionCandidates={mentionCandidates}
                placeholder="发消息，输入 @ 可以点名"
                ariaLabel="群聊消息"
                topChip={quote ? <ButlerQuoteChip quote={quote} onClear={() => setQuote(null)} /> : undefined}
            />
            </ButlerQuoteContext.Provider>
        </div>
        <ButlerGroupSidebar expanded={expanded} narrow={narrow} onToggle={toggleSidebar} detail={detail}
            speakers={speakers} results={results} onLocate={seq => { if (narrow) setSidebarOverride(false); setSidebarSeq(seq); }} />
        {panelOpen && <ButlerGroupInfoDialog groupId={groupId} name={detail.name} members={members}
            onClose={() => setPanelOpen(false)} onInvite={() => setInviteOpen(true)} onRemove={removeMember}
            onRename={async name => { await groups.renameButlerGroup(groupId, name); await refresh(); }}
            onReset={() => setConfirmation("reset")} onDelete={() => setConfirmation("delete")}
            resetting={resetting} canReset={!sending && !resetting && members.length > 0} />}

        <ButlerGroupMemberPicker open={inviteOpen} onOpenChange={setInviteOpen} mode="invite" chiefName={chiefName} assistants={assistants}
            existingAssistantIds={members.map(member => member.assistant_id)} chiefInGroup={members.some(member => member.is_chief)}
            onConfirm={async result => {
                await groups.addButlerGroupMembers(groupId, result.assistantIds, result.includeChief);
                await refresh();
            }} />

        <AlertDialog open={confirmation !== null} onOpenChange={open => { if (!open) setConfirmation(null); }}>
            <AlertDialogContent className="flex flex-col gap-0 overflow-hidden p-0 sm:max-w-md">
                <AlertDialogHeader className="border-b border-border px-4 py-3 text-left sm:px-5">
                    <AlertDialogTitle className="text-base font-semibold">{confirmation === "reset" ? `重置「${detail.name}」的成员上下文？` : `解散群聊「${detail.name}」？`}</AlertDialogTitle>
                </AlertDialogHeader>
                <div className="px-4 py-4 sm:px-5">
                    <AlertDialogDescription className="text-sm leading-relaxed text-muted-foreground">
                        {confirmation === "reset"
                            ? "将停止当前回复。所有成员从新的上下文开始，群消息和群记忆会保留，旧消息仍可搜索和翻阅。"
                            : "群消息和成员在本群的执行记录都会删除，成员的私聊不受影响。正在进行的回复会先停止。"}
                    </AlertDialogDescription>
                </div>
                <AlertDialogFooter className="flex-row items-center justify-end gap-2 border-t border-border bg-background px-4 pt-2.5 pb-[calc(0.625rem+env(safe-area-inset-bottom))] sm:px-5">
                    <AlertDialogCancel className="min-h-11 px-4 sm:min-h-9">取消</AlertDialogCancel>
                    <AlertDialogAction className={confirmation === "delete" ? "min-h-11 bg-destructive px-5 text-white hover:bg-destructive/90 sm:min-h-9" : "min-h-11 px-5 sm:min-h-9"}
                        onClick={() => void (confirmation === "reset" ? resetContext() : deleteGroup())}>{confirmation === "reset" ? "重置" : "解散"}</AlertDialogAction>
                </AlertDialogFooter>
            </AlertDialogContent>
        </AlertDialog>
    </div>;
}
