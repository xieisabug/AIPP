import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Button } from "@/components/ui/button";
import { getErrorMessage } from "@/utils/error";

import type { FeishuPermissionTicket } from "@/services/butlerGroupService";

export function FeishuPermissionPrompt({ ticket }: { ticket: FeishuPermissionTicket }) {
    const [error, setError] = useState("");
    const capabilities: Record<string, string> = {
        "im:message.group_msg": "读取群内用户消息，以同步未 @ 机器人的发言",
        "im:chat:create": "创建与管家群同名的飞书群",
        "im:message.group_at_msg:readonly": "接收群内 @ 机器人的消息",
        "im:message.history:readonly": "下载群消息里的图片、文件、音频和视频",
    };
    return <div className="flex flex-wrap items-center gap-3 rounded-lg border p-3">
        <img className="size-40 bg-white" alt="当前飞书机器人的补授权二维码"
            src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(ticket.svg)}`} />
        <div className="min-w-40 flex-1 space-y-1">
            <p className="text-sm font-medium">扫码为当前机器人补充权限</p>
            {ticket.missing.map(scope => <p key={scope} className="text-xs text-muted-foreground">{capabilities[scope] ?? scope}</p>)}
            <Button type="button" variant="link" size="sm" className="h-auto p-0" onClick={() =>
                void openUrl(ticket.url).catch(e => setError(getErrorMessage(e)))}>在飞书授权页打开</Button>
            {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
        </div>
    </div>;
}

/** Check mentions when the group-reply switch is enabled, and attachment access on request. */
export function FeishuPermissionCheck({ appId, access }: { appId: string; access: "mentions" | "attachments" }) {
    const attachments = access === "attachments";
    const [ticket, setTicket] = useState<FeishuPermissionTicket | null>(null);
    const [error, setError] = useState("");
    const [attempt, setAttempt] = useState(0);
    const [busy, setBusy] = useState(false);
    const [checked, setChecked] = useState(false);
    useEffect(() => {
        if (attachments && !attempt) return;
        let active = true;
        setBusy(true);
        setError("");
        const command = attachments ? "check_feishu_attachment_permission" : "check_feishu_mention_permission";
        void invoke<FeishuPermissionTicket | null>(command, { appId })
            .then(result => { if (active) { setTicket(result); setChecked(true); } })
            .catch(e => { if (active) setError(getErrorMessage(e)); })
            .finally(() => { if (active) setBusy(false); });
        return () => { active = false; };
    }, [appId, attempt, attachments]);
    if (!attachments && !ticket && !error) return null;
    return <div className="space-y-2">
        {ticket && <FeishuPermissionPrompt ticket={ticket} />}
        {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
        {attachments && checked && !busy && !ticket && !error && <p className="text-xs text-muted-foreground">群附件读取权限已生效。</p>}
        <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => setAttempt(value => value + 1)}>
            {busy ? "正在检查…" : attachments && !attempt ? "检查附件权限" : "重新检查权限"}
        </Button>
    </div>;
}
