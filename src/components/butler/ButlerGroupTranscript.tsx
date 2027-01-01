import { type GroupResult, positionGroupResults, type GroupQuestion } from "./butlerGroupResults";
import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ArrowDown } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useVisibleGroupReplies } from "./useVisibleGroupReplies";
import { AskUserQuestionCard } from "@/components/InlineInteractionCards";
import type { InlineInteractionItem } from "@/components/ConversationUI";
import ConversationTurnRail, { makeTurnPreview, type TurnRailItem } from "@/components/conversation/ConversationTurnRail";
import VirtuosoMessageList from "@/components/conversation/VirtuosoMessageList";
import type { MessageScrollAlign } from "@/components/conversation/scrollHighlight";
import type { Message, PublishedButlerReport, StreamEvent } from "@/data/Conversation";
import type { ButlerGroupInteractionTurn, ButlerGroupMember, ButlerGroupMessage } from "@/data/ButlerGroup";
import { useAcpElicitation } from "@/hooks/useAcpElicitation";
import { useAskUserQuestion } from "@/hooks/useInlineInteraction";
import { useVaultUseRequests } from "@/hooks/useVaultUseRequests";
import { useVaultInputRequests } from "@/hooks/useVaultInputRequests";
import { VaultUseCard } from "@/components/conversation/VaultUseCard";
import { VaultInputCard } from "@/components/conversation/VaultInputCard";
import { useScrollManagement } from "@/hooks/useScrollManagement";
import { usePluginMessageActions } from "@/components/conversation/usePluginMessageActions";
import type { LoadedPlugin } from "@/services/PluginRuntime";
import ButlerAvatar from "./ButlerAvatar";
import ButlerGroupMessageRow, { ButlerGroupSpeaker, toChatMessage } from "./ButlerGroupMessageRow";
import { ButlerQuoteButton, ButlerQuoteJumpContext, quoteExcerpt } from "./ButlerQuote";
import { ChatSelectionJumpContext, type ChatSelectionJumpTarget } from "@/components/conversation/MessageTextSelection";
import { HelperSummaryRow, LiveReportBubbles } from "./ButlerProgressRow";
import { useButlerProgress } from "./butlerProgress";
import { formatDivider, ownerMentionKey, showTimeDivider } from "./butlerGroupModel";
import GroupReminderButton, { type GroupReminder } from "./GroupReminderButton";
import type { GroupPermission } from "./GroupPermissionCard";
import { useButlerApprovals } from "./ButlerToolApprovalDialog";
import { groupVaultRequests } from "./groupVaultRequests";

// 群聊只展示成员的最终发言：流式、推理、工具调用、版本切换都留在成员各自的执行会话里，列表的这些输入恒为空。
const NO_STREAMS = new Map<number, StreamEvent>();
const NO_FLAGS = new Map<number, boolean>();
const NO_TOOL_STATES = new Map<number, unknown>();
const NO_GENERATIONS = new Map<string, unknown>();
const NO_VERSIONS = new Map<string, number>();
const noop = () => {};
const noGenerationControl = () => null;
const NO_PLUGINS: LoadedPlugin[] = [];

/** 系统提示与错误单独标类型：既不算用户发言（不进轮次导航、不开启新一轮），也不算成员回复。 */
function toTranscriptMessage(groupId: number, message: ButlerGroupMessage, quoted?: ButlerGroupMessage): Message {
    const chat = toChatMessage(groupId, message, quoted);
    return message.kind === "message" ? chat : { ...chat, message_type: `butler_group_${message.kind}` };
}

function TypingRow({ member, shown }: { member: ButlerGroupMember; shown?: PublishedButlerReport[] }) {
    const progress = useButlerProgress(member.conversation_id);
    const { pending } = useButlerApprovals();
    if (pending.has(member.conversation_id)) {
        // 轮次尚未刷新时，已上报的进度可能只有实时快照，等待审批时仍保留原话。
        if (!progress?.reports.length) return null;
        return <div data-group-speaker-conversation={member.conversation_id}
            className="not-has-[[data-aipp-slot=butler-report]]:hidden">
            <ButlerGroupSpeaker assistantId={member.assistant_id} chief={member.is_chief} label={member.name} />
            <LiveReportBubbles reports={progress.reports} published={shown} />
        </div>;
    }
    return <div role="status" aria-label={`${member.name} 正在输入`} data-aipp-slot="butler-group-typing"
        data-group-speaker-conversation={member.conversation_id}>
        <ButlerGroupSpeaker assistantId={member.assistant_id} chief={member.is_chief} label={member.name}>
            <ButlerAvatar id={member.assistant_id} chief={member.is_chief} size={20} figure animated state="thinking" />
        </ButlerGroupSpeaker>
        <LiveReportBubbles reports={progress?.reports} published={shown} />
        {progress?.helper ? <HelperSummaryRow summary={progress.helper} memberName={member.name} /> : <div className="butler-peer-bubble flex items-center gap-2 text-muted-foreground">
            <span className="butler-typing-dots" aria-hidden="true"><i /><i /><i /></span>
        </div>}
    </div>;
}

/** 成员在执行中向用户提的问题，显示在群聊里，答案回到这位成员的原执行。 */
const MemberAskListener = memo(function MemberAskListener({ conversationId, onChange }: {
    conversationId: number; onChange: (id: number, questions: GroupQuestion[] | null) => void;
}) {
    const question = useAskUserQuestion({ conversationId });
    const { pendingRequest, isDialogOpen, callId, messageId, viewMode, completedAnswers, readOnly, handleSubmit, handleCancel } = question;
    const liveRequests = question.liveRequests;
    useEffect(() => {
        const items = liveRequests.map(request => ({
            key: request.request_id, call: request.call_id ?? (request === pendingRequest ? callId ?? undefined : undefined),
            owner: request.message_id ?? (request === pendingRequest ? messageId ?? undefined : undefined),
            time: Date.now(), answered: false,
            content: <AskUserQuestionCard request={request} isOpen viewMode="questionnaire" onSubmit={handleSubmit} onCancel={handleCancel} />,
        }));
        if (!items.length && pendingRequest && isDialogOpen && viewMode === "summary") {
            items.push({ key: pendingRequest.request_id, call: callId ?? undefined, owner: messageId ?? undefined, time: Date.now(), answered: true,
                content: <AskUserQuestionCard request={pendingRequest} isOpen viewMode={viewMode} readOnly={readOnly}
                    completedAnswers={completedAnswers} onSubmit={handleSubmit} onCancel={handleCancel} /> });
        }
        onChange(conversationId, items.length ? items : null);
        return () => onChange(conversationId, null);
    }, [conversationId, onChange, liveRequests, pendingRequest, isDialogOpen, callId, messageId, viewMode, completedAnswers, readOnly, handleSubmit, handleCancel]);
    return null;
});

function MemberQuestion({ member, onShown, onPending }: { member: ButlerGroupMember; onShown: () => void; onPending: (id: number, key?: string) => void }) {
    const elicitation = useAcpElicitation({ conversationId: member.conversation_id });
    const shown = !!elicitation.questionRequest || !!elicitation.decisionError;
    useEffect(() => {
        if (shown) onShown();
    }, [shown, onShown]);
    const requestId = elicitation.questionRequest?.request_id;
    const key = requestId && `native-question-${member.conversation_id}-${requestId}`;
    useEffect(() => {
        onPending(member.conversation_id, key);
        return () => onPending(member.conversation_id);
    }, [member.conversation_id, key, onPending]);
    if (!shown) return null;
    return <div data-group-reminder={key} data-aipp-slot="butler-group-question">
        <ButlerGroupSpeaker assistantId={member.assistant_id} chief={member.is_chief} label={`${member.name} 想问你`} />
        <div className="min-w-0 max-w-[min(65%,48rem)]">
            {elicitation.questionRequest && <AskUserQuestionCard request={elicitation.questionRequest} isOpen viewMode="questionnaire"
                errorMessage={elicitation.decisionError} onSubmit={elicitation.handleSubmit} onCancel={elicitation.handleCancel} />}
            {!elicitation.questionRequest && elicitation.decisionError &&
                <p role="alert" className="text-sm text-destructive">{elicitation.decisionError}</p>}
        </div>
    </div>;
}

interface Props {
    openingSeq?: number;
    pagedAtOpen?: boolean;
    gapBefore?: number;
    results: ReadonlyMap<number, GroupResult[]>;
    speakers: ReadonlyMap<number, ButlerGroupMember>;
    groupId: number;
    pluginList?: LoadedPlugin[];
    syncedHistory?: boolean;
    historyLoaded?: boolean;
    permissions?: GroupPermission[];
    sourceSeq?: number;
    onSourceLocated?: () => void;
    messages: ButlerGroupMessage[];
    members: ButlerGroupMember[];
    running: ButlerGroupMember[];
    turns: ButlerGroupInteractionTurn[];
}

/**
 * 群聊记录。与私聊（ConversationUI）用同一套消息列表：虚拟化、打开时贴底并跟随晚到的布局、
 * 发送滑动、引用/轮次跳转与高亮、左侧轮次导航、最后一轮布局都来自共享列表；
 * 群聊特有的发言人、时间分隔、系统提示通过自定义行接入，列表的改进会同时作用于私聊和群聊。
 */
export default function ButlerGroupTranscript({ results, speakers, groupId, openingSeq, pagedAtOpen, gapBefore, pluginList = NO_PLUGINS, syncedHistory, permissions, historyLoaded = false, messages, members, running, turns, sourceSeq, onSourceLocated }: Props) {
    const renderPluginActions = usePluginMessageActions(pluginList);
    const { messagesEndRef, scrollContainerRef, handleUserScrollIntent, syncScrollState, smartScroll, scrollToBottomStable } =
        useScrollManagement({ disableTailObservation: true });
    const [pendingScrollMessageId, setPendingScrollMessageId] = useState<number | null>(null);
    const [navigationRequest, setNavigationRequest] = useState(0);
    const readingUnread = useRef(openingSeq !== undefined);
    const startNavigation = useCallback(() => {
        handleUserScrollIntent();
        setNavigationRequest(previous => previous + 1);
    }, [handleUserScrollIntent]);
    const [pendingScrollAlign, setPendingScrollAlign] = useState<MessageScrollAlign>("center");
    const [highlightScrollRow, setHighlightScrollRow] = useState(true);
    const [shiningMessageIds, setShiningMessageIds] = useState<Set<number>>(() => new Set());
    const transcriptKey = `butler-group-${groupId}`;

    const bySeq = useMemo(() => new Map(messages.map(message => [message.seq, message])), [messages]);
    const membersById = useMemo(() => new Map(members.map(member => [member.id, member])), [members]);
    const chiefAssistantId = useMemo(() => members.find(member => member.is_chief)?.assistant_id, [members]);
    const projections = useMemo(() => new WeakMap<ButlerGroupMessage, { quoted?: ButlerGroupMessage; chat: Message }>(), [groupId]);
    const chatMessages = useMemo(() => messages.map(message => {
        const quoted = message.reply_to === null ? undefined : bySeq.get(message.reply_to);
        const cached = projections.get(message);
        if (cached && cached.quoted === quoted) return cached.chat;
        const chat = toTranscriptMessage(groupId, message, quoted);
        projections.set(message, { quoted, chat });
        return chat;
    }), [bySeq, groupId, messages, projections]);
    const groupMessageByChatId = useMemo(
        () => new Map(chatMessages.map((chat, index) => [chat.id, messages[index]])),
        [chatMessages, messages],
    );
    const chatIdBySeq = useMemo(
        () => new Map(chatMessages.map((chat, index) => [messages[index].seq, chat.id])),
        [chatMessages, messages],
    );
    const dividerSeqs = useMemo(
        () => new Set(messages.filter((message, index) => showTimeDivider(message, messages[index - 1])).map(message => message.seq)),
        [messages],
    );

    // Listen once for all member conversations; cards belong to stable group rows, not live tail.
    const vault = useVaultUseRequests(members.map(member => member.conversation_id));
    const vaultInput = useVaultInputRequests(members.map(member => member.conversation_id));
    const useCards = useMemo(() => groupVaultRequests(groupId, messages, vault.requests), [groupId, messages, vault.requests]);
    const inputCards = useMemo(() => groupVaultRequests(groupId, messages, vaultInput.requests), [groupId, messages, vaultInput.requests]);
    const requestMember = (conversationId: number | null) => members.find(member => member.conversation_id === conversationId);

    const [questions, setQuestions] = useState<Map<number, GroupQuestion[]>>(() => new Map());
    const onQuestion = useCallback((id: number, questions: GroupQuestion[] | null) => {
        setQuestions(previous => {
            if (!questions && !previous.has(id)) return previous;
            const next = new Map(previous);
            if (questions) next.set(id, questions);
            else next.delete(id);
            return next;
        });
    }, []);
    const [nativeQuestions, setNativeQuestions] = useState<Map<number, string>>(() => new Map());
    const onNativePending = useCallback((id: number, key?: string) => setNativeQuestions(previous => {
        if (previous.get(id) === key) return previous;
        const next = new Map(previous);
        if (key) next.set(id, key);
        else next.delete(id);
        return next;
    }), []);
    const { before, tail, currentReports } = useMemo(() => positionGroupResults(results, turns, messages, questions), [results, turns, messages, questions]);
    const renderResult = useCallback((event: (typeof tail)[number]) => {
        const member = speakers.get(event.conversation);
        return member && <div key={event.key} data-group-reminder={event.reminderKey} className="mb-2"
            data-group-speaker-conversation={event.conversation} data-aipp-slot={event.liveQuestion ? "butler-group-question" : undefined}>
            <ButlerGroupSpeaker assistantId={member.assistant_id} chief={member.is_chief} label={event.liveQuestion ? `${member.name} 想问你` : member.name} />
            {event.content}
        </div>;
    }, [speakers]);

    const mentionKeys = useMemo(() => {
        const keys = new Map<number, string>();
        for (const message of messages) {
            const key = ownerMentionKey(message, members);
            if (key) keys.set(message.seq, key);
        }
        return keys;
    }, [messages, members]);

    const permissionRows = useMemo(() => {
        const rows = new Map<number, GroupPermission[]>();
        const tail: GroupPermission[] = [];
        for (const request of permissions ?? []) {
            if (!members.some(member => member.conversation_id === request.conversation)) continue;
            // 实时审批无需等待群历史补齐本轮消息。
            if (request.atTail) {
                tail.push(request);
                continue;
            }
            const turn = turns.find(turn => turn.conversation_id === request.conversation && !turn.ended_at && turn.reply_seq === null);
            if (turn && bySeq.has(turn.trigger_seq)) {
                const row = rows.get(turn.trigger_seq) ?? [];
                row.push(request);
                rows.set(turn.trigger_seq, row);
            } else tail.push(request);
        }
        return { bySeq: rows, tail };
    }, [permissions, members, turns, bySeq]);
    const renderPermission = useCallback((permission: GroupPermission) => {
        const member = speakers.get(permission.conversation);
        return member && <div key={permission.key} data-group-reminder={permission.key} className="mb-2 max-w-[min(100%,48rem)]">
            <ButlerGroupSpeaker assistantId={member.assistant_id} chief={member.is_chief} label={member.name} />
            {permission.content}
        </div>;
    }, [speakers]);

    const renderMessageRow = useCallback((chat: Message) => {
        const message = groupMessageByChatId.get(chat.id);
        if (!message) return null;
        const time = message.seq === gapBefore ? <div role="status" className="text-center text-xs text-muted-foreground">正在读取中间的群消息…</div> : dividerSeqs.has(message.seq)
            ? <div className="py-1 text-center text-[11px] text-muted-foreground">{formatDivider(message.created_at)}</div>
            : null;
        const events = before.get(message.seq)?.map(renderResult);
        if (message.kind !== "message") {
            return <div data-group-message-seq={message.seq}>
                {events}
                {permissionRows.bySeq.get(message.seq)?.map(renderPermission)}
                {time}
                <div className="flex justify-center" data-aipp-slot={`butler-group-${message.kind}`}>
                    <span className={`max-w-[80%] whitespace-pre-wrap break-words rounded-lg px-3 py-1 text-center text-xs ${message.kind === "error" ? "bg-destructive/5 text-destructive" : "text-muted-foreground"}`}>
                        {message.body}
                        {message.kind === "notice" && <ButlerQuoteButton target={{
                            kind: "message", id: message.seq, label: "群提示", excerpt: quoteExcerpt(message.body),
                        }} />}
                    </span>
                </div>
            </div>;
        }
        return <div data-group-message-seq={message.seq}>
            {events}
            {time}
            <div data-reading-anchor="" data-group-reply-seq={message.sender_member != null ? message.seq : undefined}
                data-group-reminder={mentionKeys.get(message.seq)}><ButlerGroupMessageRow groupId={groupId} message={message}
                chatMessage={chat} renderPluginActions={renderPluginActions}
                chiefAssistantId={chiefAssistantId}
                sender={message.sender_member ? membersById.get(message.sender_member) : undefined}
                highlighted={shiningMessageIds.has(chat.id)} /></div>
            {permissionRows.bySeq.get(message.seq)?.map(renderPermission)}
            {(useCards.bySeq.get(message.seq) ?? []).map(request => {
                const member = requestMember(request.conversationId);
                return <div key={`vault-use-${request.requestId}`} data-group-reminder={`vault-use-${request.requestId}`} className="min-w-0 max-w-[min(65%,48rem)]" data-aipp-slot="butler-group-vault" data-vault-request-id={request.requestId}>
                    {member && <ButlerGroupSpeaker assistantId={member.assistant_id} chief={member.is_chief} label={`${member.name} 请求使用凭据`} />}
                    <VaultUseCard request={request} onRespond={vault.respond} />
                </div>;
            })}
            {(inputCards.bySeq.get(message.seq) ?? []).map(request => {
                const member = requestMember(request.conversationId);
                return <div key={`vault-input-${request.requestId}`} data-group-reminder={`vault-input-${request.requestId}`} className="min-w-0 max-w-[min(65%,48rem)]" data-aipp-slot="butler-group-vault" data-vault-request-id={request.requestId}>
                    {member && <ButlerGroupSpeaker assistantId={member.assistant_id} chief={member.is_chief} label={`${member.name} 请你填写凭据`} />}
                    <VaultInputCard request={request} onSubmit={vaultInput.submit} onDecline={vaultInput.decline} />
                </div>;
            })}
        </div>;
    }, [permissionRows, renderPermission, mentionKeys, renderPluginActions, dividerSeqs, gapBefore, groupId, groupMessageByChatId, membersById, shiningMessageIds, before, renderResult, useCards, inputCards, chiefAssistantId, vault.respond, vaultInput.submit, vaultInput.decline]);

    // 停在底部时跟到底部（与私聊收到新消息一致），上翻阅读时 smartScroll 不打扰。
    const follow = useCallback(() => {
        requestAnimationFrame(() => { if (!readingUnread.current) smartScroll(false, "auto"); });
    }, [smartScroll]);
    // 成员回复与“正在输入”变化时跟随；用户自己的发言由列表的发送滑动接管，这里不抢。
    const lastReplyId = useMemo(() => {
        for (let index = chatMessages.length - 1; index >= 0; index -= 1) {
            if (chatMessages[index].message_type !== "user") return chatMessages[index].id;
        }
        return null;
    }, [chatMessages]);
    const typingKey = running.map(member => member.id).join(",");
    const approvalKey = permissionRows.tail.map(request => request.key).join(",");
    const latestReply = useMemo(() => {
        for (let i = messages.length - 1; i >= 0; i--) {
            if (messages[i].kind === "message" && messages[i].sender_member !== null) return messages[i];
        }
    }, [messages]);
    const latestBelow = useVisibleGroupReplies(groupId, scrollContainerRef, latestReply?.seq);
    useEffect(() => {
        if (messages.some(m => m.sendStatus === "sending")) readingUnread.current = false;
    }, [messages]);
    useEffect(() => {
        follow();
    }, [follow, lastReplyId, typingKey, approvalKey]);

    const liveTail = useMemo<InlineInteractionItem[]>(() => [{
        key: "butler-group-live-tail",
        content: <>
            {tail.map(renderResult)}
            {running.map(member => <TypingRow key={`typing-${member.id}`} member={member} shown={currentReports.get(member.conversation_id)} />)}
            {permissionRows.tail.map(renderPermission)}
            {members.map(member => <MemberQuestion key={`question-${member.id}`} member={member} onShown={follow} onPending={onNativePending} />)}
        </>,
    }], [follow, members, running, tail, renderResult, currentReports, onNativePending, permissionRows, renderPermission]);

    const railTurns = useMemo<TurnRailItem[]>(
        () => chatMessages.filter(message => message.message_type === "user")
            .map(message => ({ id: message.id, preview: makeTurnPreview(message.content) })),
        [chatMessages],
    );
    const selectTurn = useCallback((messageId: number) => {
        // 先停掉贴底跟随，避免刚跳过去就被拉回底部；轮次导航把这一轮的发言顶到视口顶部。
        handleUserScrollIntent();
        setHighlightScrollRow(true);
        setPendingScrollAlign("start");
        setPendingScrollMessageId(messageId);
    }, [handleUserScrollIntent]);
    // 引用标签里存的是群消息序号，换成列表里的消息 id 后走与私聊相同的跳转 + 闪烁高亮。
    const jumpToGroupMessage = useCallback((seq: number, highlightRow = true) => {
        const messageId = chatIdBySeq.get(seq);
        if (messageId === undefined) return;
        setHighlightScrollRow(highlightRow);
        setPendingScrollAlign("center");
        setPendingScrollMessageId(messageId);
    }, [chatIdBySeq]);
    const handleJumpToSelection = useCallback((target: ChatSelectionJumpTarget) => {
        if (target.groupSeq !== undefined) {
            jumpToGroupMessage(target.groupSeq);
        }
    }, [jumpToGroupMessage]);

    useEffect(() => {
        if (historyLoaded && sourceSeq && chatIdBySeq.has(sourceSeq)) {
            startNavigation();
            jumpToGroupMessage(sourceSeq);
            onSourceLocated?.();
        }
    }, [historyLoaded, sourceSeq, chatIdBySeq, startNavigation, jumpToGroupMessage, onSourceLocated]);

    const reminders = useMemo(() => {
        const items: GroupReminder[] = [];
        for (const message of messages) {
            const seq = message.seq;
            for (const event of before.get(seq) ?? []) {
                if (event.reminderKey) items.push({ key: event.reminderKey, seq });
            }
            const mention = mentionKeys.get(seq);
            if (mention) items.push({ key: mention, seq, mention: true });
            for (const permission of permissionRows.bySeq.get(seq) ?? []) items.push({ key: permission.key, seq });
            for (const request of useCards.bySeq.get(seq) ?? []) items.push({ key: `vault-use-${request.requestId}`, seq });
            for (const request of inputCards.bySeq.get(seq) ?? []) items.push({ key: `vault-input-${request.requestId}`, seq });
        }
        for (const event of tail) if (event.reminderKey) items.push({ key: event.reminderKey });
        for (const permission of permissionRows.tail) items.push({ key: permission.key });
        for (const key of nativeQuestions.values()) items.push({ key });
        return items;
    }, [messages, before, tail, mentionKeys, useCards, inputCards, permissionRows, nativeQuestions]);

    return <div className="relative flex min-h-0 flex-1 flex-col" data-aipp-slot="butler-group-transcript">
        {useCards.pending.length + inputCards.pending.length > 0 && <p role="status" className="px-6 py-2 text-sm text-muted-foreground" data-aipp-slot="butler-group-vault-pending">
            有 {useCards.pending.length + inputCards.pending.length} 个凭据请求等待对应群消息加载，请加载较早消息。
        </p>}
        {members.map(member => <MemberAskListener key={member.conversation_id} conversationId={member.conversation_id} onChange={onQuestion} />)}
        <GroupReminderButton key={groupId} groupId={groupId} items={reminders} container={scrollContainerRef}
            jumpToRow={seq => jumpToGroupMessage(seq, false)} jumpingRow={pendingScrollMessageId !== null} stopFollowing={startNavigation} />
        <ConversationTurnRail turns={railTurns} scrollContainerRef={scrollContainerRef} onSelect={selectTurn} />
        {latestBelow && latestReply && <Button type="button" variant="outline" size="sm"
            className="absolute left-1/2 z-20 -translate-x-1/2 rounded-full bg-background shadow-sm"
            style={{ bottom: "calc(8.5rem + var(--aipp-composer-grow, 0px) + var(--aipp-composer-footer, 0px) + env(safe-area-inset-bottom, 0px))" }}
            onClick={() => {
                readingUnread.current = false;
                startNavigation();
                setPendingScrollMessageId(null);
                requestAnimationFrame(scrollToBottomStable);
            }}>
            <ArrowDown className="size-4" />查看最新回复</Button>}
        <div ref={scrollContainerRef} onWheelCapture={handleUserScrollIntent} onTouchMoveCapture={handleUserScrollIntent}
            className="conversation-scroll-transparent-track box-border flex h-full min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-6"
            style={{ overflowAnchor: "none" }} aria-label="群聊记录" data-aipp-slot="butler-group-messages">
            <ButlerQuoteJumpContext.Provider value={jumpToGroupMessage}>
            <ChatSelectionJumpContext.Provider value={handleJumpToSelection}>
                <VirtuosoMessageList
                    conversationId={transcriptKey}
                    historyLoaded={historyLoaded}
                    openingMessageId={openingSeq === undefined ? undefined : chatIdBySeq.get(openingSeq)}
                    openingSpacer={messagesEndRef}
                    pagedAtOpen={pagedAtOpen}
                    butlerBubbleMotion
                    syncedHistory={syncedHistory}
                    transcriptKey={transcriptKey}
                    allDisplayMessages={chatMessages}
                    streamingMessages={NO_STREAMS}
                    shiningMessageIds={shiningMessageIds}
                    shiningMcpCallId={null}
                    reasoningExpandStates={NO_FLAGS}
                    mcpToolCallStates={NO_TOOL_STATES}
                    generationGroups={NO_GENERATIONS}
                    selectedVersions={NO_VERSIONS}
                    getGenerationGroupControl={noGenerationControl}
                    handleGenerationVersionChange={noop}
                    // 每一行都由 renderMessageRow 渲染（成员发言的代码在它自己的执行会话里运行），默认行的回调不会用到
                    onCodeRun={noop}
                    onMessageRegenerate={noop}
                    onMessageEdit={noop}
                    onMessageFork={noop}
                    onToggleReasoningExpand={noop}
                    inlineInteractionItems={liveTail}
                    mergeAssistantMessages={false}
                    renderMessageRow={renderMessageRow}
                    scrollContainerRef={scrollContainerRef}
                    pendingScrollMessageId={pendingScrollMessageId}
                    navigationRequest={navigationRequest}
                    pendingScrollAlign={pendingScrollAlign}
                    clearPendingScrollMessageId={setPendingScrollMessageId}
                    setShiningMessageIds={highlightScrollRow ? setShiningMessageIds : noop}
                    onScrollStateChange={syncScrollState}
                    smartScroll={smartScroll}
                />
            </ChatSelectionJumpContext.Provider>
            </ButlerQuoteJumpContext.Provider>
            <div ref={messagesEndRef} className="shrink-0" data-aipp-slot="chat-messages-end-anchor" />
        </div>
    </div>;
}
