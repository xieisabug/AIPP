import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { save } from "@tauri-apps/plugin-dialog";
import { writeFile } from "@tauri-apps/plugin-fs";
import { openUrl } from "@tauri-apps/plugin-opener";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { PasswordInput } from "@/components/ui/password-input";
import { getErrorMessage } from "@/utils/error";

interface Preview { account: string; key: string; count: number; devices: number; resume: boolean }
interface Progress { phase: string; done?: number; total?: number }
interface Props { encrypted: boolean; member: boolean; url: string; onChanged: () => Promise<void> }

export function SpaceTransition({ encrypted, member, url, onChanged }: Props) {
    const [preview, setPreview] = useState<Preview>();
    const [error, setError] = useState("");
    const [saved, setSaved] = useState(false);
    const [confirmed, setConfirmed] = useState(false);
    const [code, setCode] = useState("");
    const [busy, setBusy] = useState(false);
    const [progress, setProgress] = useState<Progress>();
    const [stopping, setStopping] = useState(false);

    useEffect(() => {
        if (!progress) return;
        const unlisten = listen<Progress>("sync-transition-progress", e => setProgress(e.payload));
        return () => { void unlisten.then(stop => stop()); };
    }, [!!progress]);

    const reset = () => {
        setPreview(undefined);
        setConfirmed(false);
        setCode("");
        setSaved(false);
        setError("");
    };

    const run = async (action: () => Promise<void>) => {
        setBusy(true);
        setError("");
        try { await action(); }
        catch (reason) { setError(getErrorMessage(reason)); }
        finally { setBusy(false); setProgress(undefined); setStopping(false); }
    };

    const backup = (copy: boolean) => run(async () => {
        if (!preview) return;
        if (copy) await writeText(preview.key);
        else {
            const path = await save({ defaultPath: "AIPP-新空间密钥.txt" });
            if (!path) return;
            await writeFile(path, new TextEncoder().encode(preview.key));
        }
        setSaved(true);
    });

    const start = () => run(async () => {
        setProgress({ phase: "正在检查本机同步状态" });
        await invoke("perform_space_transition", { code: code.trim(), confirmed });
        reset();
        toast.success("已切换到新空间密钥，其他设备请重新连接并导入新密钥");
        await onChanged();
    });

    return <div className="space-y-3 px-4 py-3 text-sm">
        {!preview && !encrypted && <p className="text-xs text-muted-foreground">
            当前资料尚未启用全量加密。如果其他设备已完成迁移，请在上方重新填写访问令牌，再导入空间密钥。
        </p>}
        {!preview ? <Button type="button" variant="outline" disabled={busy}
            onClick={()=>run(async()=>setPreview(await invoke<Preview>("prepare_space_transition")))}>
            {busy ? "正在检查空间…" : encrypted ? "更换空间密钥" : "迁移到全量加密"}
        </Button> : <>
            <div className="font-medium break-all">{preview.account} · {preview.count} 个对象 · {preview.devices} 台已登记设备</div>
            <p>请先让其他设备完成同步。处理期间暂停云端写入，本机可继续编辑。核对通过后，旧客户端将无法继续同步。其他设备需导入新密钥。</p>
            <p className="text-xs text-muted-foreground">本机将备份数据库。请保留原密钥和备份，直到所有设备已切换。丢失全部密钥和已解锁设备后无法找回资料。</p>
            {!progress ? <>
                <div className="flex flex-wrap gap-2">
                    <Button type="button" variant="outline" disabled={busy} onClick={()=>backup(false)}>保存新密钥文件</Button>
                    <Button type="button" variant="outline" disabled={busy} onClick={()=>backup(true)}>复制新密钥</Button>
                </div>
                <label className="flex items-start gap-2"><Checkbox checked={confirmed} disabled={!saved || busy}
                    onCheckedChange={v=>setConfirmed(v === true)}/>我已保存新密钥，并确认所有设备已同步</label>
                {!preview.resume && <>
                    {member ? <Button type="button" variant="link" className="h-auto px-0"
                        onClick={()=>run(()=>openUrl(url+"/member"))}>前往账号中心获取换钥授权码</Button> :
                        <p className="text-xs text-muted-foreground">在自建服务器部署目录执行以下命令，获取 15 分钟内有效的授权码。多账号需在末尾添加目标账号标识。</p>}
                    {!member && <code className="block break-all text-xs">docker compose exec sync python -m app.member_admin transition-code</code>}
                    <PasswordInput autoComplete="off" value={code} onChange={e=>setCode(e.target.value)}
                        placeholder="一次性授权码（请勿填写空间密钥）" />
                </>}
                <div className="flex flex-wrap gap-2">
                    <Button type="button" disabled={busy || !confirmed || (!preview.resume && !/^[\w-]{43}$/.test(code.trim()))}
                        onClick={start}>{preview.resume ? "继续上次任务" : encrypted ? "确认换钥" : "备份并迁移"}</Button>
                    <Button type="button" variant="ghost" disabled={busy} onClick={reset}>返回</Button>
                </div>
            </> : <>
                <div role="status">{progress.phase} {progress.total != null && `${progress.done} / ${progress.total}`}</div>
                {!progress.phase.includes("切换密钥") && <Button type="button" variant="outline" disabled={stopping} onClick={()=>{
                    setStopping(true);
                    void invoke("cancel_space_transition").catch(e=>{ setError(getErrorMessage(e)); setStopping(false); });
                }}>{stopping ? "正在停止…" : "取消任务"}</Button>}
            </>}
        </>}
        {error && <p role="alert" className="text-destructive break-words">{error}</p>}
    </div>;
}
