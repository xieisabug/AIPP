import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getErrorMessage } from "@/utils/error";

export interface FeishuRuntimeStatus {
    bot_name?: string | null;
    messaging_verified?: boolean;
    verified_user?: { open_id: string; verified_at: string } | null;
    group_user_configured?: boolean;
    pairing_only?: boolean;
    butler_enabled: boolean;
    enabled: boolean;
    configured: boolean;
    secret_configured: boolean;
    running: boolean;
    connected: boolean;
    app_id?: string | null;
    base_url?: string | null;
    allow_p2p: boolean;
    allow_group: boolean;
    group_require_mention: boolean;
    last_error?: string | null;
    last_event_at?: string | null;
    last_status_at?: string | null;
    status_detail?: string | null;
    status_text: string;
}

export function useFeishuRuntimeStatus() {
    const [status, setStatus] = useState<FeishuRuntimeStatus | null>(null);
    const [readError, setReadError] = useState("");
    const [loading, setLoading] = useState(false);

    const applyStatus = useCallback((next: FeishuRuntimeStatus) => {
        setReadError("");
        // A command can return its initial snapshot after the handshake event has arrived.
        setStatus(current => current?.last_status_at && next.last_status_at &&
            current.last_status_at > next.last_status_at ? current : next);
    }, []);

    const refresh = useCallback(async () => {
        setLoading(true);
        try {
            applyStatus(await invoke<FeishuRuntimeStatus>("get_butler_feishu_runtime_status"));
        } catch (error) {
            setReadError("读取飞书连接状态失败：" + getErrorMessage(error));
        } finally {
            setLoading(false);
        }
    }, [applyStatus]);

    useEffect(() => {
        let active = true;
        const subscription = listen<FeishuRuntimeStatus>("butler_feishu_status_changed", ({ payload }) => {
            if (active) applyStatus(payload);
        });
        void subscription.then(() => {
            if (active) void refresh();
        }).catch(error => {
            if (active) setReadError("监听飞书连接状态失败：" + getErrorMessage(error));
        });
        return () => {
            active = false;
            void subscription.then(unlisten => unlisten()).catch(() => {});
        };
    }, [applyStatus, refresh]);

    return { status, readError, loading, applyStatus, refresh };
}
