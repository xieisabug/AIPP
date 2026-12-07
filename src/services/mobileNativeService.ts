import { invoke } from "@tauri-apps/api/core";
import type { ImportedMobileFile } from "./mobileFileService";

export type MobileNotificationPermissionState =
    | "granted"
    | "denied"
    | "prompt"
    | "permanently_denied";

export interface MobileNotificationPermissionStatus {
    status: MobileNotificationPermissionState;
    notificationsEnabled: boolean;
    apiLevel: number;
}

export type MobileShortcutTarget = "new_chat" | "collections" | "tasks";

export interface PendingMobileImportItem {
    name: string;
    mime?: string;
}

export interface MobileImportStartDetail {
    batchId: string;
    source?: "pick" | "camera" | "share";
    items?: PendingMobileImportItem[];
}

export interface MobileImportCancelDetail {
    batchId: string;
}

export type MobileIncomingIntent =
    | {
        kind: "open_conversation";
        intentId: string;
        conversationId: number;
        notificationKind?: string;
    }
    | {
        kind: "share";
        intentId: string;
        text?: string;
        subject?: string;
        files?: ImportedMobileFile[];
        errors?: string[];
        unsupportedMimeTypes?: string[];
    }
    | {
        kind: "share_start";
        intentId: string;
        batchId: string;
        text?: string;
        subject?: string;
        pendingItems?: PendingMobileImportItem[];
    }
    | {
        kind: "share_ready";
        intentId: string;
        batchId: string;
        files?: ImportedMobileFile[];
        errors?: string[];
        unsupportedMimeTypes?: string[];
    }
    | {
        kind: "shortcut";
        intentId: string;
        target: MobileShortcutTarget;
    }
    | {
        kind: "invalid";
        intentId: string;
        reason?: string;
    };

export type MobileHapticStyle = "send" | "long_press" | "delete" | "confirm" | "reject" | "tick" | "light";

export const MOBILE_INCOMING_INTENT_EVENT = "aipp:mobile-incoming-intent";
export const MOBILE_OPEN_CONVERSATION_EVENT = "aipp:mobile-open-conversation";
export const MOBILE_NEW_CHAT_EVENT = "aipp:mobile-new-chat";
export const MOBILE_INCOMING_SHARE_EVENT = "aipp:mobile-incoming-share";
export const MOBILE_IMPORT_START_EVENT = "aipp:mobile-import-start";
export const MOBILE_IMPORT_CANCEL_EVENT = "aipp:mobile-import-cancel";

export async function getMobileNotificationPermissionStatus(): Promise<MobileNotificationPermissionStatus> {
    return invoke<MobileNotificationPermissionStatus>("mobile_get_notification_permission_status");
}

export async function requestMobileNotificationPermission(): Promise<MobileNotificationPermissionStatus> {
    return invoke<MobileNotificationPermissionStatus>("mobile_request_notification_permission");
}

export async function openMobileNotificationSettings(): Promise<boolean> {
    return invoke<boolean>("mobile_open_notification_settings");
}

export async function takePendingMobileIntents(): Promise<MobileIncomingIntent[]> {
    const res = await invoke<{ intents?: MobileIncomingIntent[] }>("mobile_take_pending_intents");
    return Array.isArray(res?.intents) ? res.intents : [];
}

export async function cleanupImportedMobileFile(path: string): Promise<boolean> {
    if (!path) return false;
    try {
        return await invoke<boolean>("mobile_cleanup_imported_file", { path });
    } catch {
        return false;
    }
}

export async function setBackGestureInterceptEnabled(enabled: boolean): Promise<void> {
    try {
        await invoke("mobile_set_back_gesture_intercept_enabled", { enabled });
    } catch {
        // Non-Android or early boot: ignore safely.
    }
}

export async function markMobileWebViewReady(): Promise<void> {
    try {
        await invoke("mobile_mark_webview_ready");
    } catch {
        // Non-Android: ignore safely.
    }
}

export async function triggerMobileHapticNative(style: MobileHapticStyle): Promise<boolean> {
    try {
        return await invoke<boolean>("mobile_trigger_haptic", { style });
    } catch {
        return false;
    }
}
