/** 管家长期记忆（后端 `db::butler_memory::Memory`）。 */
export interface ButlerMemory {
    id: number;
    uuid?: string;
    content: string;
    /** assistant：仅该助手；group：本群成员共享；global：所有助手。 */
    scope_type: "assistant" | "group" | "global";
    scope_id: number | null;
    author_assistant_id: number | null;
    source_message_id: number | null;
    source_group_id: number | null;
    source_group_seq: number | null;
    revision: number;
    origin?: "user_turn" | "proactive" | "manual_ui";
    /** 毫秒时间戳。 */
    created_at: number;
    updated_at: number;
}

/** 单条关联来源消息。 */
export interface ButlerMemorySourceItem {
    status: "available" | "deleted";
    label: string | null;
    text: string | null;
    truncated: boolean;
}

/** 记忆来源原话。deleted：原消息或会话已删除；none：没有记录来源。 */
export interface ButlerMemorySource {
    status: "available" | "deleted" | "none";
    label: string | null;
    text: string | null;
    truncated: boolean;
    /** 一条记忆关联的多条来源消息（兼容旧接口：缺省时回退到顶层字段）。 */
    sources?: ButlerMemorySourceItem[];
}

/** 主动整理产生的存量记忆整理记录（支持一键撤销删除与合并）。 */
export interface ButlerMemoryTidyLog {
    id: number;
    scope_type: "assistant" | "group" | "global";
    scope_id: number | null;
    action: "update" | "forget";
    reason: string;
    before_contents: string[];
    after_content: string | null;
    created_at: number;
    undone_at: number | null;
    can_undo: boolean;
}

/** 单条记忆字数上限（与后端 `MAX_CONTENT_CHARS` 一致）。 */
export const BUTLER_MEMORY_MAX_CHARS = 300;

/**
 * 记忆字数：去掉首尾空白后按字符（Unicode 码点）计，与后端 `chars().count()` 一致。
 * 不能用 `string.length`（UTF-16 单元）：emoji 等会被算成两个字，和后端的上限对不上。
 */
export const butlerMemoryLength = (text: string) => Array.from(text.trim()).length;
