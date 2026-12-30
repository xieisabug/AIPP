import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "@/components/ui/button";

export function AntigravityModels({ providerId, settings, pending }: {
    pending?: string;
    providerId: number;
    settings: () => Record<string, string>;
}) {
    const [busy, setBusy] = useState(false);
    const [message, setMessage] = useState("");
    const [error, setError] = useState("");
    const refresh = async () => {
        setBusy(true);
        setMessage("");
        setError("");
        try {
            const count = await invoke<number>("refresh_antigravity_models", { providerId, settings: settings(), ...(pending ? { confirmExternal: true } : {}) });
            setMessage("已读取 " + count + " 个模型");
        } catch (cause) {
            setError(String(cause));
        } finally {
            setBusy(false);
        }
    };
    return <div className="space-y-2">
        {pending ? <p role="alert" className="text-xs text-destructive">
            {pending === "key" ? "旧版 AIPP 保存的专用 Key 已停用。"
                : pending === "environment" ? "当前环境中的 Google 凭据可能会替代原来的个人登录。"
                : "找不到原来的 agy 登录目录。"}
            请在 agy 中配置凭据或选择已有目录。确认后将使用当前外部配置，验证成功前暂停此提供商。
        </p> : <p className="text-xs text-muted-foreground">请在 agy 中登录或配置凭据。切换账号后刷新模型，下一轮会重新连接。</p>}
        <Button type="button" variant="outline" size="sm" disabled={busy} onClick={refresh}>
            {busy ? "正在读取模型…" : pending ? "确认外部配置并刷新模型" : "刷新模型"}
        </Button>
        {message && <p role="status" className="text-xs">{message}</p>}
        {error && <p role="alert" className="text-xs break-all text-destructive">{error}</p>}
    </div>;
}
