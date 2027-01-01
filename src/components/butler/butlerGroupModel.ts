import { reuseEquivalentRows } from "@/utils/streamingMessageState";
import { parseGroupTime, type ButlerGroupMember, type ButlerGroupMessage } from "@/data/ButlerGroup";

/** 与后端 `EVERYONE_MENTIONS` 保持一致。 */
export const EVERYONE_MENTION = "所有人";
const EVERYONE_MENTION_ID = -1;

/** 审批只暂停对应成员的输入提示，其他成员可以同时继续回复。 */
export function groupActivity(members: ButlerGroupMember[], typingIds: number[], pending: ReadonlySet<number>) {
    const waiting = members.filter(member => pending.has(member.conversation_id));
    const running = members.filter(member => typingIds.includes(member.id));
    const typing = running.filter(member => !pending.has(member.conversation_id));
    const label = waiting.length
        ? `${waiting.map(member => member.name).join("、")} 待审批`
        : typing.length ? `${typing.map(member => member.name).join("、")} 正在输入…` : "";
    return { waiting, running, typing, label };
}

export interface MentionTarget {
    /** 成员 id；“所有人”用 -1，不会与成员冲突。 */
    id: number;
    name: string;
    description?: string;
    member?: ButlerGroupMember;
}

/**
 * 群聊输入框的 @ 候选：本群成员，多于一人时再加“所有人”。
 * 过滤、插入与键盘选择由通用输入框 InputArea 负责，和私聊的 @ 是同一套。
 */
export function mentionTargets(members: ButlerGroupMember[]): MentionTarget[] {
    const targets: MentionTarget[] = members.map(member => ({ id: member.id, name: member.name, member }));
    if (members.length > 1) targets.push({ id: EVERYONE_MENTION_ID, name: EVERYONE_MENTION, description: "群里每位成员都会回复" });
    return targets;
}

export function ownerMentionKey(message: ButlerGroupMessage, members: readonly ButlerGroupMember[]) {
    if (message.kind !== "message" || message.sender_member === null || !/[@＠](群主|用户)/.test(message.body)) return;
    let fence = false;
    for (const line of message.body.split("\n")) {
        if (line.trimStart().startsWith("```")) { fence = !fence; continue; }
        if (fence) continue;
        const mentioned = line.split("`").some((part, index) => {
            if (index % 2 !== 0) return false;
            for (const match of part.matchAll(/(?<![A-Za-z0-9])[@＠](群主|用户)/g)) {
                const rest = part.slice(match.index + 1);
                if (!members.some(member => member.name.length > match[1].length && rest.startsWith(member.name))) return true;
            }
            return false;
        });
        if (mentioned) return `mention-${message.seq}-${message.source_message_id ?? message.created_at}`;
    }
}

/** 合并向上翻页加载的旧消息与最新一页，按序号去重。 */
export function mergeMessages(older: ButlerGroupMessage[], latest: ButlerGroupMessage[], replaceHistory = false) {
    const bySeq = new Map<number, ButlerGroupMessage>();
    if (!replaceHistory) {
        for (const message of older) bySeq.set(message.seq, message);
    }
    for (const message of latest) bySeq.set(message.seq, message);
    return reuseEquivalentRows(older, [...bySeq.values()].sort((a, b) => a.seq - b.seq), message => message.seq);
}

const DIVIDER_GAP_MS = 5 * 60 * 1000;

/** 和聊天软件一样：第一条消息或与上一条相隔五分钟以上时显示时间。 */
export function showTimeDivider(message: ButlerGroupMessage, previous?: ButlerGroupMessage) {
    if (!previous) return true;
    return parseGroupTime(message.created_at).getTime() - parseGroupTime(previous.created_at).getTime() >= DIVIDER_GAP_MS;
}

export function formatDivider(value: string, now = new Date()) {
    const date = parseGroupTime(value);
    if (Number.isNaN(date.getTime())) return value;
    const time = date.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
    const sameDay = date.toDateString() === now.toDateString();
    if (sameDay) return time;
    const yesterday = new Date(now);
    yesterday.setDate(now.getDate() - 1);
    if (date.toDateString() === yesterday.toDateString()) return `昨天 ${time}`;
    return `${date.toLocaleDateString(undefined, { month: "numeric", day: "numeric" })} ${time}`;
}

export function excerpt(text: string, limit = 60) {
    const flat = text.replace(/\s+/g, " ").trim();
    return flat.length > limit ? `${flat.slice(0, limit)}…` : flat;
}

/** 仅附件消息在引用条与联系人列表中也要有可辨认的标题。 */
export function groupMessageExcerpt(message: ButlerGroupMessage) {
    return message.body || (message.attachment_list ?? []).map(file =>
        file.attachment_url.split(/[\\/]/).pop() || "附件").join("、");
}

/** 联系人列表里的群消息摘要。 */
export function groupPreview(message: ButlerGroupMessage | null) {
    if (!message) return "";
    if (message.kind !== "message") return excerpt(message.body, 40);
    const speaker = message.sender_member === null ? "我" : message.sender_name;
    return `${speaker}：${excerpt(groupMessageExcerpt(message), 40)}`;
}

export const groupReadKey = (groupId: number) => `butler-group-read-${groupId}`;
