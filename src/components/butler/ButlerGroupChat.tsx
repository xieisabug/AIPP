import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useImperativeHandle, type Ref, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, Loader2, Users } from "lucide-react";
import { toast } from "sonner";
import useFileManagement from "@/hooks/useFileManagement";
import useFileDropHandler from "@/hooks/useFileDropHandler";
import { useSendButtonSlots } from "@/hooks/useSendButtonSlots";
import FileDropArea from "@/components/FileDropArea";
import { AttachmentType } from "@/data/Conversation";
import InputArea, { type InputAreaRef } from "@/components/conversation/InputArea";
import { useDraftRecovery } from "@/hooks/useDraftRecovery";
import { ConversationDraftContext, useConversationDraft, useConversationDraftStore } from "@/hooks/useConversationDraft";
import { useColdStartHold } from "@/hooks/useColdStartReveal";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import { reuseEquivalentRows } from "@/utils/streamingMessageState";
import type { LoadedPlugin } from "@/services/PluginRuntime";
import type { MentionCandidate } from "@/components/conversation/AssistantCompletionList";
import { Button } from "@/components/ui/button";
import { afterSendMotion } from "@/components/conversation/sendMotion";
import ButlerGroupInfoDialog from "./ButlerGroupInfoDialog";
import { confirmDialog } from "@/components/common/ConfirmHost";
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
import { GroupAppsProvider, GroupReceiptCounts, useGroupAppComposer } from "./groupApps";
import ButlerGroupTranscript from "./ButlerGroupTranscript";
import { createGroupReactionStore, GroupReactionContext } from "./groupReactionStore";
import { GroupEmojiProvider } from "./GroupEmojiCatalog";
import { ButlerQuoteChip, ButlerQuoteContext, useButlerQuoteDraft } from "./ButlerQuote";
import { buildComposerSelectionPrompt } from "@/utils/chatSelection";
import { parseOfficePreviewError } from "@/utils/officeFile";
import { startDiscussionInChat } from "@/utils/openConversationInChat";
import {
    useChatSelectionReview,
    type ActiveTextSelection,
    type ResolvedMessageSelectionMeta,
} from "@/components/conversation/ChatSelectionReview";
import {
    ChatSelectionComposerContext,
    resolveComposerOfficeRefs,
} from "@/components/conversation/chatSelectionContext";
import { isUserGroupMessage } from "@/data/ButlerGroup";
import { FloatingWindowControls, WINDOW_HEADER_HEIGHT, WindowControls, dragRegionProps, useFramelessTitleBar } from "@/components/window/WindowTitleBar";
import { OnboardingSetupChip } from "@/components/onboarding/OnboardingSetup";
import { groupActivity, groupReadKey, mentionTargets, mergeMessages } from "./butlerGroupModel";
import { GroupToolApprovalCard, useButlerApprovals } from "./ButlerToolApprovalDialog";

interface Props {
    ref?: Ref<{ toggleSidebar: () => void }>;
    groupId: number;
    pluginList?: LoadedPlugin[] | null;
    sourceSeq?: number;
    permissions?: GroupPermission[];
    /** 群详情尚未就绪时，按窗口已经接管的成员会话展示审批。 */
    approvalMembers?: ButlerGroupMember[];
    onSourceLocated?: () => void;
    chiefName: string;
    assistants: AssistantListItem[];
    onDeleted: () => void;
}

/** 首屏就绪后在后台补齐历史。 */
const HISTORY_PAGE_SIZE = 200;

export default function ButlerGroupChat(props: Props) {
    const drafts = useConversationDraftStore();
    return <ConversationDraftContext.Provider value={drafts}>
        <GroupAppsProvider key={props.groupId} groupId={props.groupId} plugins={props.pluginList ?? undefined}>
            <GroupChatContent {...props} />
        </GroupAppsProvider>
    </ConversationDraftContext.Provider>;
}

function GroupChatContent({ ref, groupId, pluginList, chiefName, assistants, onDeleted, permissions, approvalMembers, sourceSeq, onSourceLocated }: Props) {
    const [detail, setDetail] = useState<(ButlerGroupDetail & { synced: boolean }) | null>(null);
    const [loadError, setLoadError] = useState("");
    // 管家窗口冷启动可能直接恢复到群聊：历史读完前继续盖着加载画面
    useColdStartHold(!detail && !loadError);
    const draftKey = `butler-group-${groupId}`;
    const draftStore = useConversationDraftStore();
    const composer = draftStore.butlerComposer(draftKey);
    const recovery = useDraftRecovery(draftStore, draftKey, composer);
    const { fileInfoList, composerAttachments, clearFileInfoList, handleChooseFile, handlePaste, handleDeleteFile, handleDropFiles, addLocalPaths } = useFileManagement(undefined, composer.files);
    const { isDragging, setIsDragging, dropRef } = useFileDropHandler(handleDropFiles, addLocalPaths, !!detail);
    const [draft, setDraft] = useConversationDraft(draftKey);
    const inputRef = useRef<InputAreaRef>(null);
    const transcriptAreaRef = useRef<HTMLDivElement>(null);
    const openedGroupId = detail?.id;
    useLayoutEffect(() => {
        if (openedGroupId === groupId) inputRef.current?.focus();
    }, [openedGroupId, groupId]);
    // 引用与私聊共用同一套组件：悬浮条/右键菜单的“引用回复”写入这里，输入框上方显示引用标签。id 是群消息序号。
    const quoteState = useButlerQuoteDraft(composer);
    const { quote, setQuote } = quoteState;
    const [sending, setSending] = useState(false);
    const [stopping, setStopping] = useState(false);
    const [panelOpen, setPanelOpen] = useState(false);
    // 无系统标题栏时头部空白处可拖动窗口；群聊头部贴着窗口右上角，Windows 窗口控制按钮排在末尾
    const framelessTitleBar = useFramelessTitleBar();
    const drag = dragRegionProps(framelessTitleBar);
    const [inviteOpen, setInviteOpen] = useState(false);
    const [resetting, setResetting] = useState(false);
    // 会话详情与私聊同一套：ChatSidebar 自己管展开、窄窗口浮层和首次自动展开，这里只发切换请求、跟随展开状态。
    const [sidebarToggle, setSidebarToggle] = useState(0);
    const [sidebarExpanded, setSidebarExpanded] = useState(false);
    const [sidebarSeq, setSidebarSeq] = useState<number>();
    useImperativeHandle(ref, () => ({ toggleSidebar: () => setSidebarToggle(version => version + 1) }), []);
    const infoTriggerRef = useRef<HTMLButtonElement>(null);
    const [localPost, setLocalPost] = useState<ButlerGroupMessage>();
    const historyLoaded = useRef(false);
    const openingSource = useRef(sourceSeq);
    const [opening, setOpening] = useState<{ seq?: number; paged: boolean; gap?: number }>();
    const [backfill, setBackfill] = useState<ButlerGroupDetail | null>(null);
    const backfillOwner = useRef<ButlerGroupDetail | null>(null);
    const loadedThrough = useRef(0);
    const revision = useRef(0);
    const reactionStore = useMemo(() => createGroupReactionStore(groupId), [groupId]);
    const replying = !!detail && (detail.routing || detail.turns.length > 0);
    const { sendButtonVisual, sendButtonIcon, sendButtonPending, themeDecoration } = useSendButtonSlots(detail ? pluginList : undefined, {
        conversationId: groupId,
        conversationName: detail?.name ?? "",
        assistantId: null,
        assistantName: "",
        isResponding: replying,
        inputText: draft,
        fileCount: fileInfoList?.length ?? 0,
        isMobile: false,
        windowLabel: "butler_experiment",
    });

    const refresh = useCallback(async (syncIsCurrent?: () => boolean) => {
        const loadFullHistory = !!syncIsCurrent;
        const version = ++revision.current;
        const current = () => version === revision.current && (!syncIsCurrent || syncIsCurrent());
        try {
            const next = await groups.getButlerGroup(groupId);
            if (!current()) return false;
            if (!historyLoaded.current) {
                const seq = openingSource.current ?? next.first_unread_seq;
                let messages = next.messages;
                let gap: number | undefined;
                if (seq != null && next.has_more && seq < (messages[0]?.seq ?? 0)) {
                    const around = await groups.listButlerGroupMessagesAround(groupId, seq);
                    if (!current()) return false;
                    if (around.length && around.at(-1)!.seq < messages[0].seq) gap = messages[0].seq;
                    messages = mergeMessages(around, messages);
                }
                historyLoaded.current = true;
                loadedThrough.current = next.messages.at(-1)?.seq ?? 0;
                setOpening({ seq: messages.some(row => row.seq === seq) ? seq ?? undefined : undefined, paged: next.has_more && next.messages.length >= 80, gap });
                setDetail({ ...next, messages, synced: false });
                backfillOwner.current = next.has_more ? next : null;
                setBackfill(backfillOwner.current);
                setLoadError("");
                return true;
            }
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
            if (syncIsCurrent) {
                backfillOwner.current = null;
                setBackfill(null);
            }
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

    useEffect(() => {
        if (!backfill) return;
        let active = true;
        const fill = async () => {
            const pages = [backfill.messages];
            let before = pages[0][0]?.seq ?? 0;
            while (active && before > 0) {
                const page = await groups.listOlderButlerGroupMessages(groupId, before, HISTORY_PAGE_SIZE);
                if (!active || !page.length || page[0].seq >= before) break;
                pages.push(page);
                before = page[0].seq;
                if (page.length < HISTORY_PAGE_SIZE) break;
            }
            if (!active || backfillOwner.current !== backfill) return;
            const older = pages.reverse().flat();
            setDetail(previous => previous && { ...previous, messages: mergeMessages(older, previous.messages), synced: true });
            backfillOwner.current = null;
            setBackfill(null);
        };
        const run = () => void fill().catch(error => {
            if (active) toast.error(`读取较早群消息失败：${error}`, { action: { label: "重试", onClick: run } });
        });
        run();
        return () => { active = false; };
    }, [backfill, groupId]);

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
        let mounted = true;
        const reactions = groups.onGroupReactionsChanged(reactionStore.apply);
        // Subscribe before the first read so a reaction committed during loading is retained.
        void reactions.catch(error => { if (mounted) toast.error(`订阅表情回应失败：${error}`); })
            .then(() => { if (mounted) void refresh(); });
        const subscription = groups.onButlerGroupChanged(changed => {
            if (changed !== groupId) return;
            clearTimeout(timer);
            timer = setTimeout(() => afterSendMotion(() => void refresh()), 80);
        });
        return () => {
            mounted = false;
            void reactions.then(stop => stop()).catch(() => {});
            clearTimeout(timer);
            ++revision.current;
            void subscription.then(stop => stop()).catch(() => {});
        };
    }, [groupId, refresh, reactionStore]);

    const messages = detail?.messages ?? [];
    const displayMessages = useMemo(() =>
        localPost?.group_id === groupId && !messages.some(row => row.request_key === localPost.request_key)
            ? [...messages, localPost] : messages, [localPost, groupId, messages]);
    const members = useMemo(() => detail?.members ?? [], [detail?.members]);
    const groupActions = useGroupAppComposer(members);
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
    const { pending, queue } = useButlerApprovals();
    const activity = useMemo(() => {
        const ids = (detail?.turns ?? []).filter(turn => turn.state === "running").map(turn => turn.member_id);
        return groupActivity(members, ids, pending);
    }, [detail?.turns, members, pending]);
    const permissionOwners = detail?.members ?? approvalMembers ?? members;
    const groupPermissions = useMemo(() => {
        const items = [...(permissions ?? [])];
        for (const call of queue) {
            if (!permissionOwners.some(member => member.conversation_id === call.conversation_id)) continue;
            items.push({ key: `tool-${call.id}`, conversation: call.conversation_id, atTail: true,
                content: <GroupToolApprovalCard call={call} /> });
        }
        return items;
    }, [permissionOwners, permissions, queue]);

    // 只调整成员列表和 @ 菜单的显示顺序，群聊执行仍使用原始成员记录。
    const displayMembers = useMemo(() => {
        const positions = new Map(assistants.map((assistant, index) => [assistant.id, index]));
        const position = (member: typeof members[number]) =>
            member.is_chief ? -1 : positions.get(member.assistant_id) ?? assistants.length;
        return [...members].sort((a, b) => position(a) - position(b));
    }, [assistants, members]);

    // @ 候选交给通用输入框过滤（支持拼音/首字母），这里只提供本群成员与头像。
    const mentionCandidates = useMemo<MentionCandidate[]>(() => mentionTargets(displayMembers).map(target => ({
        id: target.id,
        name: target.name,
        description: target.description,
        icon: target.member
            ? <ButlerAvatar id={target.member.assistant_id} chief={target.member.is_chief} size={20} figure />
            : <Users className="size-4 text-muted-foreground" />,
    })), [displayMembers]);

    const groupMessagesRef = useRef<ButlerGroupMessage[]>([]);
    groupMessagesRef.current = displayMessages;
    const membersRef = useRef<ButlerGroupMember[]>([]);
    membersRef.current = members;

    const resolveGroupSelectionMeta = useCallback((messageEl: HTMLElement): ResolvedMessageSelectionMeta | null => {
        // 上报可能在实时行中，也可能挂在另一位成员的发言前。它没有独立的群消息序号。
        if (messageEl.dataset.messageType === "butler_report") {
            const host = messageEl.closest<HTMLElement>("[data-group-speaker-conversation]");
            const member = speakers.get(Number(host?.dataset.groupSpeakerConversation));
            return member ? { role: "assistant", speaker: member.name, assistantId: member.assistant_id } : null;
        }
        const seqHost = messageEl.closest<HTMLElement>("[data-group-message-seq]");
        if (!seqHost) return null;
        const seq = Number(seqHost.dataset.groupMessageSeq ?? "");
        if (!Number.isFinite(seq) || seq <= 0) return null;
        const currentMessages = groupMessagesRef.current;
        const groupMessage = currentMessages.find((item) => item.seq === seq);
        if (!groupMessage || groupMessage.kind !== "message") return null;
        const fromUser = isUserGroupMessage(groupMessage);
        const currentMembers = membersRef.current;
        let assistantId: number | null = null;
        if (!fromUser) {
            assistantId = groupMessage.sender_assistant
                ?? currentMembers.find((member) => member.id === groupMessage.sender_member)?.assistant_id
                ?? null;
        } else {
            const replied = groupMessage.reply_to != null
                ? currentMessages.find((item) => item.seq === groupMessage.reply_to)
                : undefined;
            assistantId = replied?.sender_assistant
                ?? currentMembers.find((member) => member.is_chief)?.assistant_id
                ?? currentMembers[0]?.assistant_id
                ?? null;
        }
        return {
            groupSeq: seq,
            role: fromUser ? "user" : "assistant",
            speaker: fromUser ? "我的消息" : (groupMessage.sender_name || "群成员"),
            assistantId,
        };
    }, [speakers]);

    const handleDiscussGroupSelectionInChat = useCallback((active: ActiveTextSelection) => {
        const fallbackAssistantId = membersRef.current.find((member) => member.is_chief)?.assistant_id
            ?? membersRef.current[0]?.assistant_id
            ?? null;
        void startDiscussionInChat({
            assistantId: active.assistantId ?? fallbackAssistantId,
            selection: active.selection,
        }).catch((error) => {
            toast.error(`打开 Chat 界面失败：${String(error)}`);
        });
    }, []);

    const selectionReview = useChatSelectionReview({
        enabled: Boolean(detail),
        conversationKey: draftKey,
        composerLabel: "群聊",
        containerRef: transcriptAreaRef,
        inputRef,
        resolveMeta: resolveGroupSelectionMeta,
        onDiscussInChat: handleDiscussGroupSelectionInChat,
        disabled: sending || resetting,
    });

    const send = async (body: string) => {
        const files = fileInfoList ?? [];
        const selections = selectionReview.items;
        if ((!body && !files.length && !selections.length) || sending || resetting) return;
        let finalBody = body;
        if (selections.length > 0) {
            try {
                const officeRefs = await resolveComposerOfficeRefs(selections, null);
                finalBody = buildComposerSelectionPrompt(body, selections, officeRefs);
            } catch (error) {
                const parsed = parseOfficePreviewError(error);
                toast.error(`${parsed.title}：${parsed.message}`);
                return;
            }
        }
        const ids = files.map(file => file.id);
        const replyTo = quote?.id ?? null;
        const signature = JSON.stringify([finalBody, replyTo, ids]);
        if (composer.groupPost?.signature !== signature) {
            composer.groupPost = { signature, key: crypto.randomUUID() };
        }
        const groupPost = composer.groupPost;
        const requestKey = groupPost.key;
        composer.lastSubmission.current = requestKey;
        setLocalPost({
            group_id: groupId, seq: Number.MAX_SAFE_INTEGER, request_key: requestKey, sendStatus: "sending",
            sender_member: null, sender_assistant: null, sender_name: "", kind: "message", body: finalBody,
            attachment_list: files.map(file => ({ id: file.id, attachment_url: file.path, attachment_type: AttachmentType[file.type], attachment_content: file.thumbnail })),
            reply_to: replyTo, created_at: new Date().toISOString(), source_conversation_id: null, source_message_id: null,
        });
        setSending(true);
        setDraft("");
        setQuote(null);
        if (selections.length > 0) selectionReview.clearSelections();
        clearFileInfoList();
        try {
            const message = await groups.postButlerGroupMessage(groupId, requestKey, finalBody, replyTo, ids);
            inputRef.current?.notifyMessageSent();
            if (composer.groupPost?.key === requestKey) composer.groupPost = null;
            // 用同一 request_key 将正式序号交给已经上屏的气泡；等发送动画结束再换，避免整表重渲染掉帧。
            afterSendMotion(() => {
                setLocalPost(current => current?.request_key === requestKey ? undefined : current);
                setDetail(previous => previous ? { ...previous, routing: true, synced: false, messages: mergeMessages(previous.messages, [message]) } : previous);
                void refresh();
            });
        } catch (error) {
            if (composer.lastSubmission.current !== requestKey) return;
            setLocalPost(current => current && { ...current, sendStatus: "failed", sendError: String(error) });
            recovery.recover({ text: body, files, quote, selections, groupPost }, requestKey);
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
        if (body || fileInfoList?.length || selectionReview.hasSelectionItems) void send(body);
        else if (!replying && emptyPrompt) void send(emptyPrompt);
        else if (replying && !stopping) void stop();
    };

    const removeMember = async (member: ButlerGroupMember) => {
        if (!await confirmDialog({
            title: `将 ${member.name} 移出群聊？`,
            description: "正在进行的回复会先停止。它在本群的发言会保留，之后不再收到本群消息；它的私聊不受影响。",
            confirmText: "移出", destructive: true,
        })) return false;
        try {
            await groups.removeButlerGroupMember(groupId, member.id);
            await refresh();
            return true;
        } catch (error) {
            toast.error(`移出成员失败：${String(error)}`);
            return false;
        }
    };

    const deleteGroup = async () => {
        if (!await confirmDialog({
            title: `解散群聊「${detail?.name ?? ""}」？`,
            description: "群消息和成员在本群的执行记录都会删除，成员的私聊不受影响。正在进行的回复会先停止。",
            confirmText: "解散", destructive: true,
        })) return;
        try {
            await groups.deleteButlerGroup(groupId);
            draftStore.forgetButlerComposer(draftKey);
            localStorage.removeItem(groupReadKey(groupId));
            onDeleted();
        } catch (error) {
            toast.error(String(error));
        }
    };

    const resetContext = async () => {
        if (!await confirmDialog({
            title: `重置「${detail?.name ?? ""}」的成员上下文？`,
            description: "将停止当前回复。所有成员从新的上下文开始，群消息和群记忆会保留，旧消息仍可搜索和翻阅。",
            confirmText: "重置",
        })) return;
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
        return <div className="flex h-full select-none flex-col items-center justify-center-safe gap-4 overflow-y-auto p-6 text-sm text-muted-foreground" {...drag}>
            {groupPermissions.map(request => {
                const owner = permissionOwners.find(member => member.conversation_id === request.conversation);
                return owner && <div key={request.key} className="w-full max-w-3xl">
                    <p className="mb-1.5 text-xs">{owner.name} · 待审批</p>
                    {request.content}
                </div>;
            })}
            <FloatingWindowControls centerY={WINDOW_HEADER_HEIGHT / 2} right={12} />
            {loadError ? <div className="space-y-3 text-center"><p className="whitespace-pre-wrap text-destructive">{loadError}</p>
                <Button variant="outline" size="sm" onClick={() => void refresh()}>重试</Button></div>
                // 与私聊的 chat-loading-overlay 同一套：转圈图标 + 主色文案
                : <div className="flex items-center justify-center gap-2" data-aipp-slot="chat-loading-overlay" role="status" aria-live="polite">
                    <div className="loading-icon"></div>
                    <div className="text-primary text-base font-medium">正在读取对话…</div>
                </div>}
        </div>;
    }

    const discussion = detail.turns.filter(turn => turn.rounds > 1).sort((a, b) => b.round - a.round)[0];
    const subtitle = discussion && !activity.waiting.length
        ? [`讨论中 · 第 ${discussion.round}/${discussion.rounds} 轮`, activity.label].filter(Boolean).join(" · ")
        : activity.label || `${members.length} 位成员`;
    const subtitleColor = activity.waiting.length ? "text-status-warning"
        : activity.typing.length || discussion ? "text-foreground/70" : "text-muted-foreground";

    return <div ref={dropRef} className="relative flex h-full min-h-0 min-w-0" data-aipp-slot="butler-group-chat">
        {isDragging && <FileDropArea onDragChange={setIsDragging} onFilesSelect={handleDropFiles} />}
        <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden"
            data-theme-slot="chat-main" data-chat-empty={!displayMessages.length}>
            <div className="grid flex-none select-none grid-cols-[minmax(0,1fr)_minmax(0,auto)_minmax(max-content,1fr)] items-center gap-2 border-b border-border px-3" style={{ height: WINDOW_HEADER_HEIGHT }}
                {...drag} data-aipp-slot="butler-group-header">
                <div className="self-stretch" {...drag} />
                <button ref={infoTriggerRef} type="button" onClick={() => setPanelOpen(true)}
                    className="flex min-w-0 max-w-[26rem] items-center gap-2 rounded-lg px-2 py-1 text-left transition-colors hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring"
                    title="群聊信息">
                    <ButlerGroupAvatar members={members} size={28} />
                    <span className="flex min-w-0 flex-col">
                        <span className="truncate text-sm font-medium leading-4">{detail.name}</span>
                        <span className={`truncate text-[11px] leading-[14px] ${subtitleColor}`}>{subtitle}</span>
                    </span>
                    <ChevronDown className="size-3 shrink-0 text-muted-foreground" />
                </button>
                <div className="flex items-center justify-end gap-1 self-stretch" {...drag}>
                    <OnboardingSetupChip />
                    <ConversationStatsDialog groupId={groupId} />
                    {!sidebarExpanded && <WindowControls className="ml-2" />}
                </div>
            </div>

            <ButlerQuoteContext.Provider value={quoteState}>
            <ChatSelectionComposerContext.Provider value={selectionReview.composerApi}>
            {/* 消息列表与私聊同一套（见 ButlerGroupTranscript）：输入框悬浮在列表底部之上，尾部空间由列表留出。 */}
            <div ref={transcriptAreaRef} className="relative flex min-h-0 flex-1 flex-col">
            <GroupEmojiProvider><GroupReactionContext.Provider value={reactionStore}>
            <GroupReceiptCounts messages={displayMessages}><ButlerGroupTranscript openingSeq={opening?.seq} pagedAtOpen={opening?.paged} gapBefore={backfill ? opening?.gap : undefined} results={results} speakers={speakers} permissions={groupPermissions} historyLoaded={detail.id === groupId && historyLoaded.current} groupId={groupId}
                pluginList={pluginList ?? undefined} syncedHistory={detail.synced && displayMessages === messages}
                sourceSeq={sidebarSeq ?? sourceSeq} onSourceLocated={sidebarSeq === undefined ? onSourceLocated : () => setSidebarSeq(undefined)}
                messages={displayMessages} members={members} running={activity.running} turns={detail.interaction_turns} /></GroupReceiptCounts>
            </GroupReactionContext.Provider></GroupEmojiProvider>
            </div>

            <InputArea
                ref={inputRef}
                themeDecoration={themeDecoration}
                sidebarVisible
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
                sendButtonPending={sendButtonPending}
                sendButtonVisual={sending || stopping ? undefined : sendButtonVisual}
                sendButtonIcon={sending || stopping ? <Loader2 size={20} className="animate-spin text-action-foreground" /> : sendButtonIcon}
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
                composerActions={groupActions}
                mentionCandidates={mentionCandidates}
                placeholder="发消息，输入 @ 可以点名"
                ariaLabel="群聊消息"
                topChip={recovery.chip || quote ? <>
                    {recovery.chip}
                    {quote && <ButlerQuoteChip quote={quote} onClear={() => setQuote(null)} />}
                </> : undefined}
                selectionBar={selectionReview.selectionBar}
                hasSelectionItems={selectionReview.hasSelectionItems}
            />
            {selectionReview.overlays}
            </ChatSelectionComposerContext.Provider>
            </ButlerQuoteContext.Provider>
        </div>
        <ButlerGroupSidebar toggleRequestVersion={sidebarToggle} onExpandChange={setSidebarExpanded} detail={detail}
            speakers={speakers} results={results} onLocate={setSidebarSeq} />
        {panelOpen && <ButlerGroupInfoDialog groupId={groupId} name={detail.name} members={displayMembers} returnFocusRef={infoTriggerRef}
            onClose={() => setPanelOpen(false)} onInvite={() => setInviteOpen(true)} onRemove={removeMember}
            onRename={async name => { await groups.renameButlerGroup(groupId, name); await refresh(); }}
            onReset={() => void resetContext()} onDelete={() => void deleteGroup()}
            resetting={resetting} canReset={!sending && !resetting && members.length > 0} />}

        <ButlerGroupMemberPicker open={inviteOpen} onOpenChange={setInviteOpen} mode="invite" chiefName={chiefName} assistants={assistants}
            existingAssistantIds={members.map(member => member.assistant_id)} chiefInGroup={members.some(member => member.is_chief)}
            onConfirm={async result => {
                await groups.addButlerGroupMembers(groupId, result.assistantIds, result.includeChief);
                await refresh();
            }} />
    </div>;
}
