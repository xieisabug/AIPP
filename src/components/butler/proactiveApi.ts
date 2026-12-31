import { invoke } from "@tauri-apps/api/core";
import type { ButlerMemoryTidyLog } from "@/data/ButlerMemory";

export interface ProactiveConfig {
    release_pending?: boolean;
    enabled: boolean; private_chats: boolean; groups: boolean; normal_chats: boolean; scheduled_tasks: boolean;
    allow_notifications: boolean; custom_instructions: string; pulse_hours: number; daily_limit: number;
    quiet_start: string; quiet_end: string; release: string; digest: string; deep_model: string;
    adaptive_window: boolean;
}
export interface ProactiveSource {
    conversation: number;
    position: number;
    title?: string;
    quote?: string;
}
export interface ProactiveItem {
    id: number; kind: string; title: string; detail: string; tracking?: string; status: string; date?: string;
    next?: string; revision: number; owner?: number; instruction: string; source: number; position: number;
    yearly: boolean; calendar: string; lead: number;
    sources?: ProactiveSource[];
}
export interface ProactiveWatch {
    id: number;
    uuid: string;
    watch_kind: "pr_mr" | "repo" | "project" | "external_thread" | "custom" | string;
    title: string;
    target_ref: string;
    check_instruction: string;
    check_interval_hours: number;
    next_check_at: number;
    last_checked_at?: number | null;
    check_status?: "checking" | "retry" | null;
    last_state_json: string;
    last_summary: string;
    status: "active" | "paused" | "resolved" | string;
    source_conversation_id?: number | null;
    source_message_id?: number | null;
    owner_assistant_id?: number | null;
    revision: number;
    created_at: number;
    updated_at: number;
}
export interface ProactiveRunTrace {
    scout_conversation?: number;
    tier?: "light_only" | "escalated" | "deep_only" | string;
    tool_calls_total?: number;
    read_conversations?: { id: number; label: string }[];
    checked_watches?: { id: number; label: string }[];
    inspected_scheduled_tasks?: { id: number; label: string }[];
    mcp_servers?: string[];
    skills?: string[];
    escalation?: { reason?: string };
}
export interface Center {
    deliveries: {title:string;status:string;date:string;stage:string;fallback?:string;external?:string;error?:string}[];
    window?: { release: string; digest: string; days: number };
    items: ProactiveItem[];
    watches?: ProactiveWatch[];
    runs: { id: string; trigger: string; status: string; summary: string; scanned: number; time: number; conversation?: number; trace?: ProactiveRunTrace }[];
}
export interface Delivery {
    origin: "butler_proactive"; role: "result"; uuid: string; item: number; delivery: number; source: number;
    position: number; revision: number; kind: string; brief?: number; stage: string; cards?: Delivery[];
    includes_reason?: boolean;
}
export function deliveryMetadata(raw?: string | null): Delivery | null {
    try {
        const data = JSON.parse(raw || "null");
        const valid = (card: Partial<Delivery> | null): boolean =>
            card?.origin === "butler_proactive" && card.role === "result" && typeof card.uuid === "string"
            && [card.item,card.delivery,card.revision,card.source,card.position].every(Number.isSafeInteger);
        if (!valid(data)) return null;
        if (data.cards !== undefined && (!Array.isArray(data.cards) || !data.cards.every(valid))) return null;
        return data;
    } catch { return null; }
}
export const center = () => invoke<Center>("get_butler_proactive_center");
export const changeItem = (id: number, revision: number, action: string, deliveryId?: number, title?: string,
    timing?: {date:string;yearly:boolean;calendar:string;lead:number}, ownerAssistantId?: number) =>
    invoke<void>("update_butler_proactive_item", { id, revision, action, deliveryId, title, timing, ownerAssistantId });
export const upsertWatch = (payload: {
    watchKind: string;
    title: string;
    targetRef: string;
    checkInstruction?: string;
    checkIntervalHours?: number;
}) => invoke<{ watch: ProactiveWatch; created: boolean }>("upsert_butler_proactive_watch", payload);
export const changeWatch = (id: number, revision: number, action: "pause" | "resume" | "resolve" | "check_now" | "delete") =>
    invoke<void>("update_butler_proactive_watch", { id, revision, action });
export const runWatchNow = (id: number) => invoke<string>("run_butler_proactive_watch_now", { id });
export const undoProactiveMemory = (id: number, revision: number) => invoke<void>("undo_butler_proactive_memory", { id, revision });
export const listMemoryTidyLogs = (params: { conversationId?: number; assistantId?: number | null; limit?: number }) =>
    invoke<ButlerMemoryTidyLog[]>("list_butler_memory_tidy_logs", params);
export const undoMemoryTidyLog = (id: number) =>
    invoke<void>("undo_butler_memory_tidy_log", { id });

export interface Confirmation {
    status: "confirm" | "sent" | "pending"; assistant?: number; name?: string; instruction?: string;
    revision?: number; redirected?: boolean; conversation?: number; message?: number;
    candidates?: { id: number; name: string }[];
}
export const accept = (id: number, revision: number, confirmedAssistant?: number, confirmedInstruction?: string) =>
    invoke<Confirmation>("accept_butler_proactive_proposal", { id, revision, confirmedAssistant, confirmedInstruction });
export const showConversation = (conversation: number, position?: number) =>
    window.dispatchEvent(new CustomEvent("butler-proactive-open", { detail: { conversation, position } }));
