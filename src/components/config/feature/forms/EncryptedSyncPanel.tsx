import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { Loader2 } from "lucide-react";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { openUrl } from "@tauri-apps/plugin-opener";
import { save } from "@tauri-apps/plugin-dialog";
import { writeFile } from "@tauri-apps/plugin-fs";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Progress } from "@/components/ui/progress";
import { withConsent, type Consent } from "@/utils/consent";
import { PasswordInput } from "@/components/ui/password-input";
import { getErrorMessage } from "@/utils/error";

interface SpaceInfo {
    email?: string;
    used: number;
    capacity?: number;
    expires?: number;
}
interface LoginProgress {
    requestId: string;
    phase: "browser" | "exchange" | "space" | "estimate" | "cancelling";
    done: number;
    total: number;
}
const loginLabels = {
    browser: "请在浏览器中完成授权…",
    exchange: "已收到浏览器授权，正在验证登录…",
    space: "登录成功，正在检查同步空间…",
    estimate: "正在预估首次同步用量…",
    cancelling: "正在取消登录…",
};
interface Setup {
    estimated_bytes?: number | null;
    id: string;
    info: SpaceInfo;
    known: boolean;
    existing: boolean;
    generated?: string;
    conversations: number;
    messages: number;
}
interface Props {
    official: boolean;
    connected: boolean;
    url: string;
    token: string;
    email?: string;
    memberError?: string;
    lastSync?: string | null;
    onChanged: () => Promise<void>;
}
const memberService = (import.meta.env.VITE_AIPP_MEMBER_URL || "https://aipp.xiejingyang.com")
    .trim().replace(/\/+$/, "");

export function EncryptedSyncPanel({official, connected, url, token, email, memberError, lastSync, onChanged}: Props) {
    const [profile, setProfile] = useState<SpaceInfo>();
    const [setup, setSetup] = useState<Setup>();
    const [key, setKey] = useState("");
    const [reconnectToken, setReconnectToken] = useState("");
    const [saved, setSaved] = useState(false);
    const [confirmed, setConfirmed] = useState(false);
    const [busy, setBusy] = useState("");
    const [progress, setProgress] = useState<LoginProgress>();
    const [error, setError] = useState("");
    const [leaving, setLeaving] = useState(false);
    const [forget, setForget] = useState(false);
    const generation = useRef(0);
    const login = useRef<string | undefined>(undefined);
    const file = useRef<HTMLInputElement>(null);
    const service = official ? memberService : url.trim();
    const accessToken = connected ? reconnectToken.trim() : token.trim();

    useEffect(() => {
        if (!connected || official) return;
        let live = true;
        void invoke<SpaceInfo>("encrypted_space_info").then(value => {
            if (live) setProfile(value);
        }).catch(reason => { if (live) setError(getErrorMessage(reason)); });
        return () => { live = false; };
    }, [connected, official, lastSync, email]);

    useEffect(() => () => {
        generation.current++;
        if (login.current) void invoke("control_member_login", {id:login.current, reopen:false});
        if (setup) void invoke("cancel_encrypted_space", {id: setup.id});
    }, [setup]);

    const run = async (label: string, fn: () => Promise<void>) => {
        setError("");
        setBusy(label);
        try { await fn(); }
        catch (reason) { setError(getErrorMessage(reason)); }
        finally { setBusy(""); }
    };
    const inspect = () => run(official ? "正在打开浏览器…" : "正在检查空间…", async () => {
        const request = ++generation.current;
        const requestId = crypto.randomUUID();
        let unlisten: UnlistenFn | undefined;
        let value: Setup;
        try {
            if (official) {
                unlisten = await listen<LoginProgress>("member-login-progress", ({payload}) => {
                    if (request === generation.current && payload.requestId === requestId) {
                        setProgress(payload);
                    }
                }, {target: "config"});
                if (request !== generation.current) return;
                login.current = requestId;
                setProgress({requestId, phase:"browser", done:0, total:0});
            }
            value = await invoke<Setup>("inspect_encrypted_space", {
                serverUrl: service, token: official ? null : accessToken, requestId,
            });
        } catch (reason) {
            if (request === generation.current) throw reason;
            return;
        } finally {
            unlisten?.();
            login.current = undefined;
            setProgress(undefined);
        }
        if (request !== generation.current) {
            await invoke("cancel_encrypted_space", {id:value.id});
            return;
        }
        setReconnectToken(""); setKey(""); setSaved(false); setConfirmed(false); setSetup(value);
    });
    const connect = () => run("正在核对密钥、备份并连接…", async () => {
        await invoke("connect_encrypted_space", {id:setup!.id, key:key.trim() || null, confirmed});
        setSetup(undefined); setKey(""); await onChanged();
    });
    const backup = (copy: boolean) => run("正在保存…", async () => {
        if (!setup?.generated) return;
        if (copy) await writeText(setup.generated);
        else {
            const path = await save({defaultPath:"AIPP-空间密钥.txt"});
            if (!path) return;
            await writeFile(path,new TextEncoder().encode(setup.generated));
        }
        setSaved(true);
    });
    const info = setup?.info ?? profile;
    const estimate = setup?.estimated_bytes;
    const shortfall = estimate != null && info?.capacity != null
        ? Math.max(0, estimate + info.used - info.capacity) : 0;
    // Connected members are represented by the compact account popover in the sync status row.
    if (official && connected && !setup && !leaving && !progress && !error && !memberError) return null;
    return <div className="space-y-3 px-4 py-3 text-sm">
        <div className="font-medium">{official ? info?.email || email || "登录AIPP账号" : "全量加密同步"}</div>
        {info?.capacity ? <div className="space-y-1.5">
            <p>{info.expires === -1 ? "永久会员" : (info.expires ?? 0) * 1000 > Date.now()
                ? "会员至 " + new Date(info.expires! * 1000).toLocaleDateString() : "普通账号"}
                {" · "}{(info.used / 1e6).toFixed(2)} MB / {info.capacity / 1e9} GB</p>
            <div className="h-1.5 overflow-hidden rounded-full bg-muted">
                <div className="h-full bg-primary" style={{width:Math.min(100,100*info.used/info.capacity)+"%"}}/>
            </div>
            {info.used > info.capacity && <p>容量已超额。云端内容保留，新增内容暂存本机。</p>}
        </div> : null}
        {estimate != null && <p className="text-xs text-muted-foreground">
            首次导入预计占用 {(estimate / 1e6).toFixed(2)} MB，实际用量以同步后的密文为准。
        </p>}
        {setup && shortfall > 0 ? <>
            <p role="alert" className="text-destructive">
                剩余容量预计还差 {Math.ceil(shortfall / 1e6)} MB，当前连接和资料未更改。可先调整额度，或新建空资料试用。
            </p>
            <Button type="button" variant="outline" onClick={()=>{setSetup(undefined);setError("");}}>返回</Button>
        </> : setup ? <>
            {setup.generated ? <>
                <p>先保存空间密钥。所有已解锁设备和密钥都丢失后，平台无法找回数据。</p>
                <div className="flex flex-wrap gap-2">
                    <Button type="button" variant="outline" disabled={!!busy} onClick={()=>backup(true)}>复制密钥</Button>
                    <Button type="button" variant="outline" disabled={!!busy} onClick={()=>backup(false)}>保存密钥文件</Button>
                </div>
                {saved && <p className="text-xs text-muted-foreground">已复制或保存，请将密钥另存到安全位置。</p>}
            </> : !setup.known ? <>
                <PasswordInput value={key} autoComplete="off" placeholder="粘贴已有空间密钥" onChange={e=>setKey(e.target.value)}/>
                <input type="file" hidden ref={file} onChange={e=>{
                    const item = e.target.files?.[0];
                    if (item) void run("正在读取…",async()=>{
                        if (item.size>1024) throw new Error("请选择 AIPP 空间密钥文件");
                        setKey((await item.text()).trim());
                    });
                    e.target.value="";
                }}/>
                <Button type="button" variant="outline" onClick={()=>file.current?.click()}>导入密钥文件</Button>
            </> : <p>本机已保存该空间的密钥。</p>}
            <p className="text-xs text-muted-foreground">本机有 {setup.conversations} 个会话、{setup.messages} 条消息。
                {setup.existing ? "继续原有同步进度。" : "连接前会备份本机数据库，然后加密合并聊天、配置、提供商 API Key、连接凭据及已开启同步的保险箱条目。不会上传独立附件原件。"}</p>
            <label className="flex items-start gap-2">
                <Checkbox className="mt-1" checked={confirmed}
                    disabled={setup.generated ? !saved : !setup.known && !key.trim()}
                    onCheckedChange={value=>setConfirmed(value === true)} />
                {setup.generated ? "我已妥善保存密钥，确认同步这些资料" : "确认账号和资料范围，开始同步"}
            </label>
            <div className="flex flex-wrap gap-2">
                <Button type="button" disabled={!!busy || !confirmed || (!setup.generated && !setup.known && !key.trim())} onClick={connect}>确认并同步</Button>
                <Button type="button" variant="outline" disabled={!!busy} onClick={()=>{setSetup(undefined);setKey("");setError("");}}>取消</Button>
            </div>
        </> : leaving ? <>
            <p>停止同步并退出当前设备，本机资料和未上传的编辑会保留。</p>
            <label className="flex gap-2"><Checkbox checked={forget} onCheckedChange={value=>setForget(value === true)}/>从本机移除空间密钥，下次需要重新导入</label>
            <div className="flex gap-2">
                <Button type="button" disabled={!!busy} onClick={()=>run("正在退出…",async()=>{
                    await invoke("disconnect_encrypted_space",{removeKey:forget}); await onChanged();
                })}>确认退出</Button>
                <Button type="button" variant="outline" onClick={()=>setLeaving(false)}>取消</Button>
            </div>
        </> : !progress && <div className="flex flex-wrap items-center gap-2">
            {connected && !official && error && <div className="w-full space-y-2">
                <p>如其他设备已换钥，请重新验证服务器身份，再导入新空间密钥。</p>
                <PasswordInput autoComplete="off" value={reconnectToken} onChange={e=>setReconnectToken(e.target.value)}
                    placeholder="重新输入自建服务器访问令牌"/>
            </div>}
            {(!connected || error || memberError) && <Button type="button" variant={official ? "default" : "outline"}
                disabled={!!busy || !service || (!official && !accessToken)} onClick={inspect}>
                {official ? "登录或注册" : "检查并启用加密空间"}</Button>}
            {connected && <>
                <span className="text-xs text-muted-foreground">已启用端到端加密</span>
                {official && <Button type="button" variant="outline" onClick={()=>run("正在打开…",()=>openUrl(url+"/member"))}>账号与设备</Button>}
                <Button type="button" variant="outline" onClick={()=>run("正在复制…",async()=>{
                    const copied = await withConsent(confirmedPrompt =>
                        invoke<Consent<void>>("copy_space_key",{confirmedPrompt}),
                        {title:"复制空间密钥？",confirmText:"复制"});
                    if (copied) toast.success("空间密钥已复制，请妥善保存");
                })}>复制空间密钥</Button>
                <Button type="button" variant="ghost" onClick={()=>setLeaving(true)}>退出同步</Button>
            </>}
        </div>}
        {busy && <div role="status" className="flex items-center gap-2">
            <Loader2 className="size-4 shrink-0 animate-spin" aria-hidden />
            {progress ? loginLabels[progress.phase] : busy}
        </div>}
        {progress?.phase === "estimate" && progress.total > 0 && <div className="space-y-1.5">
            <Progress aria-label="本机资料检查进度" value={100 * progress.done / progress.total} />
            <p className="text-xs text-muted-foreground tabular-nums">
                已检查 {progress.done.toLocaleString()} / {progress.total.toLocaleString()} 条本机记录，尚未上传。
            </p>
        </div>}
        {progress && progress.phase !== "cancelling" && <div className="flex flex-wrap gap-2">
            {progress.phase === "browser" && <Button type="button" variant="outline" onClick={()=>{
                void invoke("control_member_login",{id:progress.requestId,reopen:true})
                    .catch(reason=>setError(getErrorMessage(reason)));
            }}>重新打开浏览器</Button>}
            <Button type="button" variant="ghost" onClick={()=>{
                generation.current++;
                setProgress({...progress, phase:"cancelling"});
                void invoke("control_member_login",{id:progress.requestId,reopen:false})
                    .catch(reason=>setError(getErrorMessage(reason)));
            }}>取消登录</Button>
        </div>}
        {(error || (memberError && !setup && !progress)) && <p className="break-words text-destructive" role="alert">{error || memberError}</p>}
    </div>;
}
