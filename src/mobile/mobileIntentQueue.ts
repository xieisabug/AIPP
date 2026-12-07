import type { ImportedMobileFile } from "@/services/mobileFileService";
import {
    MOBILE_INCOMING_SHARE_EVENT,
    MOBILE_NEW_CHAT_EVENT,
    MOBILE_OPEN_CONVERSATION_EVENT,
    type PendingMobileImportItem,
} from "@/services/mobileNativeService";

export interface QueuedMobileShare {
    phase: "complete" | "start" | "ready";
    intentId: string;
    batchId?: string;
    text: string;
    subject: string;
    pendingItems: PendingMobileImportItem[];
    files: ImportedMobileFile[];
    errors: string[];
    unsupportedMimeTypes: string[];
}

export interface QueuedMobileConversationTarget {
    intentId: string;
    conversationId: number;
    notificationKind?: string;
}

const pendingConversationTargets: QueuedMobileConversationTarget[] = [];
const pendingShares: QueuedMobileShare[] = [];
let pendingNewChat = false;

export function enqueueMobileConversationTarget(target: QueuedMobileConversationTarget): void {
    pendingConversationTargets.push(target);
    window.dispatchEvent(new CustomEvent(MOBILE_OPEN_CONVERSATION_EVENT, { detail: target }));
}

export function drainMobileConversationTargets(): QueuedMobileConversationTarget[] {
    return pendingConversationTargets.splice(0, pendingConversationTargets.length);
}

export function enqueueMobileNewChat(): void {
    pendingNewChat = true;
    window.dispatchEvent(new CustomEvent(MOBILE_NEW_CHAT_EVENT));
}

export function consumePendingMobileNewChat(): boolean {
    if (!pendingNewChat) return false;
    pendingNewChat = false;
    return true;
}

export function enqueueMobileShare(share: QueuedMobileShare): void {
    pendingShares.push(share);
    window.dispatchEvent(new CustomEvent(MOBILE_INCOMING_SHARE_EVENT, { detail: share }));
}

export function drainMobileShares(): QueuedMobileShare[] {
    return pendingShares.splice(0, pendingShares.length);
}
