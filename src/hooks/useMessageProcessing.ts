import { useMemo, useState } from "react";
import { backgroundMessageKind, Message, Conversation, StreamEvent } from "../data/Conversation";
import { compareMessagesChronologically, getMessageOrderValue } from "@/utils/messageOrdering";

export interface UseMessageProcessingProps {
    messages: Message[];
    streamingMessages: Map<number, StreamEvent>;
    conversation?: Conversation;
    generationGroups: Map<string, any>;
    groupRootMessageIds: Map<string, number>;
    getMessageVersionInfo: (message: Message) => any;
    /** Skip computing allDisplayMessages when only combinedMessagesForGrouping is needed. */
    skipDisplayMessages?: boolean;
    /** Reuse an already-computed combinedMessagesForGrouping array to avoid duplicating work. */
    precombinedMessages?: Message[];
}

export interface UseMessageProcessingReturn {
    combinedMessagesForGrouping: Message[];
    allDisplayMessages: Message[];
    groupMergeMap: Map<string, string>;
    setGroupMergeMap: React.Dispatch<React.SetStateAction<Map<string, string>>>;
}

const EMPTY_MESSAGES: Message[] = [];

// 排队中的追问和失败的本地草稿不能截断正在阅读的回答。
export function getAskTurn(messages: Message[]) {
    const rows: Message[] = [];
    let questionId: number | undefined;
    for (let index = messages.length - 1; index >= 0; index--) {
        const message = messages[index];
        if (message.message_type === "user") {
            if (message.id <= 0 || message.sendStatus || backgroundMessageKind(message)
                || message.content?.startsWith("Tool execution results:\n")) continue;
            questionId = message.id;
            break;
        }
        rows.push(message);
    }
    rows.reverse();
    const answer = rows.filter(message => ["response", "assistant", "agent_plan", "error"].includes(message.message_type));
    return { questionId, rows, answer };
}

export function useMessageProcessing({
    messages,
    streamingMessages,
    conversation,
    generationGroups,
    groupRootMessageIds,
    getMessageVersionInfo,
    skipDisplayMessages = false,
    precombinedMessages,
}: UseMessageProcessingProps): UseMessageProcessingReturn {
    // 管理组合并关系：new_group_id -> original_group_id
    const [groupMergeMap, setGroupMergeMap] = useState<Map<string, string>>(
        new Map(),
    );

    // 首先合并常规消息和流式消息（不排序）
    const combinedMessagesForGrouping = useMemo(() => {
        if (precombinedMessages) {
            return precombinedMessages;
        }
        if (streamingMessages.size === 0) {
            return messages;
        }
        const combinedMessages = [...messages];

        // 找到最后一个用户消息，用于确定当前对话轮次的基准时间
        const lastUserMessage = [...combinedMessages].reverse().find(msg => msg.message_type === "user");
        const baseTimestamp = lastUserMessage ? new Date(lastUserMessage.created_time).getTime() : Date.now();

        // 为了确保同一轮对话中的所有流式消息使用相同的时间戳，我们使用统一的时间戳。
        // 只存在于流里的消息（刚发出的 user、刚开始的回复）一定是最新的：不能早于已有消息，
        // 否则新 user 气泡会先插进上一轮回复中间，再在重拉后跳到末尾，并把上一轮回复重新分组/重挂载。
        let latestTimestamp = -Infinity;
        for (const message of combinedMessages) {
            const timestamp = getMessageOrderValue(message);
            if (timestamp > latestTimestamp) latestTimestamp = timestamp;
        }
        const uniformStreamTimestamp = Math.max(baseTimestamp + 1000, latestTimestamp + 1);

        // 将流式消息添加到显示列表中
        streamingMessages.forEach((streamEvent) => {
            // 检查是否已经存在同样ID的消息
            const existingIndex = combinedMessages.findIndex(
                (msg) => msg.id === streamEvent.message_id,
            );
            if (existingIndex === -1) {
                const tempMessage: Message = {
                    id: streamEvent.message_id,
                    conversation_id: conversation?.id || 0,
                    message_type: streamEvent.message_type,
                    content: streamEvent.content,
                    llm_model_id: null,
                    created_time: new Date(uniformStreamTimestamp), // 使用统一时间戳
                    start_time: new Date(uniformStreamTimestamp),
                    finish_time: streamEvent.is_done
                        ? streamEvent.end_time || new Date()
                        : null,
                    token_count: 0,
                    input_token_count: 0,
                    output_token_count: 0,
                    generation_group_id: null, // 流式消息暂时不设置generation_group_id
                    parent_group_id: null, // 流式消息暂时不设置parent_group_id
                    regenerate: null,
                };

                combinedMessages.push(tempMessage);
            } else {
                // 存在则更新消息内容，但保持时间戳不变
                combinedMessages[existingIndex] = {
                    ...combinedMessages[existingIndex],
                    content: streamEvent.content,
                    message_type: streamEvent.message_type, // 确保消息类型也被更新
                    finish_time: streamEvent.is_done
                        ? streamEvent.end_time || new Date()
                        : combinedMessages[existingIndex].finish_time,
                };
            }
        });

        return combinedMessages;
    }, [precombinedMessages, messages, streamingMessages, conversation?.id]);

    // 智能排序逻辑：先过滤可见消息，再基于分组基准时间排序
    const allDisplayMessages = useMemo(() => {
        if (skipDisplayMessages) {
            return EMPTY_MESSAGES;
        }
        const planParentMessageIds = new Set(
            combinedMessagesForGrouping
                .filter((message) => message.message_type === "agent_plan" && message.parent_id)
                .map((message) => message.parent_id as number),
        );
        // 首先过滤出可见的消息
        const visibleMessages = combinedMessagesForGrouping.filter((message) => {
            // 跳过系统消息和工具结果
            if (message.message_type === "system" || message.message_type === "tool_result") {
                return false;
            }
            if (
                message.message_type === "response"
                && !message.content.trim()
                && planParentMessageIds.has(message.id)
            ) {
                return false;
            }
            
            // 如果有版本信息检查函数，则检查版本可见性
            if (getMessageVersionInfo) {
                const versionInfo = getMessageVersionInfo(message);
                if (versionInfo && !versionInfo.shouldShow) {
                    return false;
                }
            }
            
            return true;
        });

        // 排序不依赖分组映射，直接按时间/ID稳定排序即可
        // Preparation errors have no generation group, so version switching cannot hide them.
        // Fold only earlier ungrouped errors in this user turn once a new reply has content.
        // Use persisted IDs: provisional streaming timestamps can precede a persisted error.
        const supersededErrors = new Set<number>();
        let hasLaterReply = false;
        for (const message of [...visibleMessages].sort((a, b) => b.id - a.id)) {
            if (backgroundMessageKind(message)) continue;
            if (message.message_type === "user") hasLaterReply = false;
            else if (["response", "assistant", "reasoning"].includes(message.message_type) && message.content.trim()) {
                hasLaterReply = true;
            } else if (message.message_type === "error" && !message.generation_group_id && hasLaterReply) {
                supersededErrors.add(message.id);
            }
        }
        return visibleMessages
            .map(message => message.message_type === "error"
                ? { ...message, isSupersededError: supersededErrors.has(message.id) }
                : message)
            .sort((a, b) => compareMessagesChronologically(a, b));
    }, [skipDisplayMessages, combinedMessagesForGrouping, generationGroups, groupRootMessageIds, getMessageVersionInfo]);

    return {
        combinedMessagesForGrouping,
        allDisplayMessages,
        groupMergeMap,
        setGroupMergeMap,
    };
}
