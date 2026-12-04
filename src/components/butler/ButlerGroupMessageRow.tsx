import { memo, useCallback, useMemo, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import MessageItem from "@/components/MessageItem";
import { GroupAppMessageActions, GroupAppMessageFooter, useGroupCardTitle } from "./groupApps";
import type { Message } from "@/data/Conversation";
import type { usePluginMessageActions } from "@/components/conversation/usePluginMessageActions";
import { isUserGroupMessage, parseGroupTime, type ButlerGroupMember, type ButlerGroupMessage } from "@/data/ButlerGroup";
import { groupMessageExcerpt } from "./butlerGroupModel";
import ButlerAvatar from "./ButlerAvatar";
import { ButlerQuoteButton, quoteExcerpt } from "./ButlerQuote";
import { GroupReactionActions, GroupReactionFooter, GroupReactionMenu, useToggleGroupReaction, type ReactionPanel } from "./GroupMessageReactions";
import { useGroupReactionSummary } from "./groupReactionStore";

export const groupSpeaker = (message: ButlerGroupMessage) => isUserGroupMessage(message) ? "我" : message.sender_name;

/** 群成员发言、正在输入、提问共用的发言人行：小头像 + 名字，放在内容上方，不占用左侧宽度。 */
export function ButlerGroupSpeaker({ assistantId, chief, label, children }: {
    assistantId: number;
    chief: boolean;
    label: string;
    children?: ReactNode;
}) {
    return <div className="mb-1.5 flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground" data-aipp-slot="butler-group-speaker">
        {children ?? <ButlerAvatar id={assistantId} chief={chief} size={20} figure />}
        <span className="truncate">{label}</span>
    </div>;
}

/**
 * 把群消息转成私聊使用的消息结构，交给同一个 MessageItem 渲染（Markdown、代码预览、右键菜单、悬浮操作）。
 * 成员发言指向它执行会话里的那条最终回复，“消息信息”和代码运行都落在真实会话上；
 * 用户发言没有对应的会话消息，用负数序号作为本地标识。
 * 引用（用户引用或成员引用）以私聊相同的引用标签显示，标签指向被引用消息的群序号，点击可跳过去。
 */
export function toChatMessage(groupId: number, message: ButlerGroupMessage, quoted?: ButlerGroupMessage): Message {
    const time = parseGroupTime(message.created_at);
    const fromUser = isUserGroupMessage(message);
    const quote = message.reply_to === null ? null : {
        label: quoted ? `${groupSpeaker(quoted)}：${quoteExcerpt(groupMessageExcerpt(quoted), 40)}` : "引用的消息",
        target: quoted ? quoted.seq : undefined,
    };
    return {
        clientRequestId: fromUser ? message.request_key : undefined,
        sendStatus: message.sendStatus,
        sendError: message.sendError,
        id: !fromUser && message.source_message_id ? message.source_message_id : -message.seq,
        conversation_id: message.source_conversation_id ?? groupId,
        message_type: fromUser ? "user" : message.source_message_id ? "response" : "assistant",
        content: message.body,
        llm_model_id: null,
        created_time: time,
        start_time: time,
        finish_time: time,
        token_count: 0,
        input_token_count: 0,
        output_token_count: 0,
        regenerate: null,
        attachment_list: message.attachment_list ?? [],
        metadata_json: fromUser && quote
            ? JSON.stringify({ quote: quote.target === undefined ? { label: quote.label } : { label: quote.label, kind: "message", id: quote.target } })
            : null,
        reply_quote: !fromUser && quote ? quote : undefined,
    };
}

interface Props {
    groupId: number;
    message: ButlerGroupMessage;
    chatMessage: Message;
    renderPluginActions?: ReturnType<typeof usePluginMessageActions>;
    sender?: ButlerGroupMember;
    chiefAssistantId?: number;
    /** 从引用标签跳过来时短暂高亮。 */
    highlighted?: boolean;
}

function ButlerGroupMessageRow({ groupId, message, chatMessage, renderPluginActions, sender, chiefAssistantId, highlighted = false }: Props) {
    const row = useRef<HTMLDivElement>(null);
    const [panel, setPanel] = useState<ReactionPanel | null>(null);
    const summary = useGroupReactionSummary(message.seq, message.reactions);
    const canReact = message.kind === "message" && !message.sendStatus;
    const toggle = useToggleGroupReaction(groupId, message.seq, summary);
    const renderMenuHeader = useCallback((dismiss: () => void) =>
        <GroupReactionMenu summary={summary} choose={emoji => { void toggle(emoji); dismiss(); }} />, [summary,toggle]);
    const open = useCallback((anchor?: HTMLElement, emoji?: string) => {
        const target = anchor ?? row.current?.querySelector<HTMLElement>("[data-bubble-entry-id]");
        if (target) setPanel({ anchor: target, emoji });
    }, []);
    const close = useCallback(() => setPanel(null), []);
    const hasReactions = !!summary?.items.length;
    const actions = useMemo(() => <>{renderPluginActions?.(chatMessage, {
        groupId, groupMessageSeq: message.seq, messageUid: message.message_uid, sourceMessageId: message.source_message_id,
    })}<GroupAppMessageActions message={message} />{canReact && <GroupReactionActions open={open} hasReactions={hasReactions} />}<ButlerQuoteButton variant="toolbar" target={{
        kind: "message", id: message.seq, label: groupSpeaker(message), excerpt: quoteExcerpt(groupMessageExcerpt(message)),
    }} /></>, [chatMessage, groupId, message, renderPluginActions, canReact, open, hasReactions]);
    // 和私聊一样运行/预览代码；成员发言在它自己的执行会话里运行，产物归属不变。
    const runCode = useCallback((lang: string, code: string) => {
        invoke("run_artifacts", { lang, inputStr: code, conversationId: message.source_conversation_id })
            .catch(error => toast.error(`运行失败：${String(error)}`));
    }, [message.source_conversation_id]);
    const title = useGroupCardTitle(message.seq);
    const visibleMessage = useMemo(() => title ? { ...chatMessage, content: title } : chatMessage, [chatMessage,title]);
    const item = <MessageItem message={visibleMessage} conversationId={chatMessage.conversation_id}
        renderContextMenuHeader={canReact ? renderMenuHeader : undefined}
        bubbleFooter={canReact && <><GroupAppMessageFooter message={message} /><GroupReactionFooter groupId={groupId} seq={message.seq} summary={summary}
            panel={panel} open={open} close={close} toggle={toggle} chiefAssistantId={chiefAssistantId} /></>}
        onCodeRun={runCode} messageActions={actions} shouldShowShineBorder={highlighted} />;
    if (isUserGroupMessage(message)) {
        return <div ref={row} data-aipp-slot="butler-group-user-message">{item}</div>;
    }
    // 与私聊同宽：气泡贴左边缘按整行宽度排版，只在上方多一行发言人（小头像 + 助手名）。
    return <div ref={row} data-aipp-slot="butler-group-member-message">
        <ButlerGroupSpeaker assistantId={message.sender_assistant ?? 0} chief={sender?.is_chief ?? false} label={message.sender_name} />
        {item}
    </div>;
}

export default memo(ButlerGroupMessageRow);
