import React, { createContext, useContext } from "react";
import { Quote } from "lucide-react";

export interface ChatSelectionJumpTarget {
    messageId?: number;
    groupSeq?: number;
}

/**
 * 点击用户消息里的 `<messageselection>` 卡片时跳回原消息。
 * 私聊/普通聊天由 ConversationUI 提供（按 messageId 跳转）；
 * 管家群聊由 ButlerGroupTranscript 提供（按 groupSeq 跳转）。
 */
export const ChatSelectionJumpContext = createContext<((target: ChatSelectionJumpTarget) => void) | null>(null);

interface MessageTextSelectionProps {
    role?: string;
    speaker?: string;
    messageid?: string;
    groupseq?: string;
    excerpt?: string;
}

/**
 * 用户消息里的 `<messageselection>`：划词提意见或跨窗讨论附带的文本选区。
 * 只显示来源和摘录，完整原文与前后文在标签内容里给模型看。
 * 用 span 骨架：气泡的 `.prose` 会按标签名给 p/div 加外边距。
 */
const MessageTextSelection: React.FC<MessageTextSelectionProps> = ({
    role,
    speaker,
    messageid,
    groupseq,
    excerpt,
}) => {
    const jump = useContext(ChatSelectionJumpContext);
    const parsedMessageId = messageid ? Number(messageid) : NaN;
    const parsedGroupSeq = groupseq ? Number(groupseq) : NaN;
    const messageId = Number.isFinite(parsedMessageId) && parsedMessageId > 0 ? parsedMessageId : undefined;
    const groupSeq = Number.isFinite(parsedGroupSeq) && parsedGroupSeq > 0 ? parsedGroupSeq : undefined;
    const canJump = Boolean(jump && (messageId !== undefined || groupSeq !== undefined));

    const label = speaker || (role === "user" ? "我的消息" : "AI 的回复");
    const handleJump = () => {
        if (!canJump || !jump) return;
        jump({ messageId, groupSeq });
    };

    return (
        <span
            role={canJump ? "button" : undefined}
            tabIndex={canJump ? 0 : undefined}
            onClick={canJump ? handleJump : undefined}
            onKeyDown={
                canJump
                    ? (e) => {
                          if (e.key === "Enter" || e.key === " ") {
                              e.preventDefault();
                              handleJump();
                          }
                      }
                    : undefined
            }
            title={canJump ? `定位到原消息 · ${label}` : label}
            className={`mt-2 inline-flex min-w-[200px] max-w-full items-start gap-2 rounded-lg border border-border bg-muted/40 px-3 py-2 text-left text-foreground transition-colors ${
                canJump ? "cursor-pointer hover:bg-muted/70" : ""
            }`}
            data-testid="message-text-selection"
        >
            <Quote className="mt-0.5 h-3.5 w-3.5 shrink-0 text-muted-foreground" />
            <span className="min-w-0">
                <span className="block truncate text-xs font-medium text-foreground">{label}</span>
                {excerpt && (
                    <span className="mt-0.5 line-clamp-2 block text-xs text-muted-foreground">
                        「{excerpt}」
                    </span>
                )}
            </span>
        </span>
    );
};

export default MessageTextSelection;
