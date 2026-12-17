/** 群成员：成员 id 只在本群有效，与助手 id、执行会话 id 不同。 */
export interface ButlerGroupMember {
    id: number;
    assistant_id: number;
    name: string;
    /** 成员在本群的执行会话（问题卡片与审批按会话匹配）。 */
    conversation_id: number;
    is_chief: boolean;
}

export interface GroupReactionSummary {
    version: number;
    items: { emoji: string; count: number; mine: boolean }[];
}

export interface GroupReactionUpdate {
    group_id: number;
    seq: number;
    reactions: GroupReactionSummary;
}

export interface GroupReactionDetail {
    id: string;
    emoji: string;
    mine: boolean;
    name: string;
    assistant_id: number | null;
    reacted_at: string;
}

export interface ButlerGroupMessage {
    message_uid?: string;
    reactions?: GroupReactionSummary;
    request_key?: string;
    attachment_list?: {
        id: number;
        attachment_type: string;
        attachment_url: string;
        attachment_content?: string;
    }[];
    sendStatus?: "sending" | "failed";
    sendError?: string;
    group_id: number;
    seq: number;
    sender_member: number | null;
    sender_assistant: number | null;
    sender_name: string;
    /** message：用户或成员发言；notice / error：系统提示。 */
    kind: "message" | "notice" | "error";
    body: string;
    reply_to: number | null;
    created_at: string;
    /** 成员发言来自哪个执行会话的哪条回复；带附件的用户发言指向群父会话，其他用户发言和系统提示为空。 */
    source_conversation_id: number | null;
    source_message_id: number | null;
}

export interface ButlerGroupSummary {
    id: number;
    name: string;
    members: ButlerGroupMember[];
    unread?: boolean;
    last_reply_seq?: number | null;
    waiting_answer?: boolean;
    last_message: ButlerGroupMessage | null;
    updated_at: string;
    /** 正在回复的成员 id。 */
    typing: number[];
}

export interface ButlerGroupTurn {
    member_id: number;
    state: "queued" | "running";
    /** 多轮讨论的进度；普通回复为 1/1。 */
    round: number;
    rounds: number;
}

export interface ButlerGroupDetail {
    id: number;
    first_unread_seq?: number | null;
    name: string;
    members: ButlerGroupMember[];
    messages: ButlerGroupMessage[];
    has_more: boolean;
    turns: ButlerGroupTurn[];
    interaction_turns: ButlerGroupInteractionTurn[];
    /** 有消息正在等待判断由谁回复。 */
    routing: boolean;
}

export interface ButlerGroupInteractionTurn {
    conversation_id: number;
    input_id: number;
    trigger_seq: number;
    reply_seq: number | null;
    ended_at?: string | null;
}

export interface ButlerGroupStopSummary {
    stopped: number;
    errors: string[];
}

export const isUserGroupMessage = (message: ButlerGroupMessage) =>
    message.kind === "message" && message.sender_member === null;

export { parseDatabaseTime as parseGroupTime } from "@/utils/messageOrdering";
