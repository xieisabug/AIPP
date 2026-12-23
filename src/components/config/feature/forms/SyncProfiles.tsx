import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { getErrorMessage } from "@/utils/error";
import { withConsent, type Consent } from "@/utils/consent";

interface Profiles {
    active: string;
    items: [string, string][];
}

export function SyncProfiles() {
    const [data, setData] = useState<Profiles>();
    const [name, setName] = useState("");
    const [error, setError] = useState("");
    const [busy, setBusy] = useState(false);
    const load = async () => {
        setError("");
        try { setData(await invoke<Profiles>("list_sync_profiles")); }
        catch (reason) { setError(getErrorMessage(reason)); }
    };
    const change = async (id: string | null) => {
        setBusy(true);
        setError("");
        try {
            await withConsent(confirmedPrompt => invoke<Consent<void>>("switch_sync_profile", {
                id, name: id ? null : name.trim(), confirmedPrompt,
            }), {title:"切换本地资料",confirmText:"重启并切换"});
        }
        catch (reason) { setError(getErrorMessage(reason)); }
        finally { setBusy(false); }
    };
    return <details className="space-y-2 px-4 py-3 text-sm" onToggle={e => {
        if (e.currentTarget.open) void load();
    }}>
        <summary className="cursor-pointer font-medium">切换或新建本地资料</summary>
        <p className="text-xs text-muted-foreground">
            试用其他账号时可新建空资料。聊天、配置和同步进度分别保存，切换需要重启 AIPP。
        </p>
        {data?.items.map(([id, title]) =>
            <div className="flex items-center justify-between gap-2" key={id}>
                <span className="min-w-0 break-all">{title}</span>
                {id === data.active ? <span className="text-xs text-muted-foreground">当前</span> :
                    <Button size="sm" variant="outline" type="button" disabled={busy} onClick={()=>change(id)}>切换</Button>}
            </div>)}
        <div className="flex flex-wrap items-center gap-2">
            <Input className="min-w-36 flex-1" maxLength={40} placeholder="新资料名称" value={name}
                onChange={event=>setName(event.target.value)}/>
            <Button type="button" variant="outline" disabled={busy || !name.trim()} onClick={()=>change(null)}>新建并切换</Button>
        </div>
        {error && <p className="text-destructive" role="alert">{error}</p>}
    </details>;
}
