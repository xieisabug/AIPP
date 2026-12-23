import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { openUrl } from '@tauri-apps/plugin-opener';
import { Button } from '@/components/ui/button';
import type { AppDefinition } from '@/data/ConnectedApp';

type Account = { id: string; label: string };
type Challenge = { image?: string; url?: string; pending: boolean; retry_after: number };
type Detection = {target:string; compatible:string | null; mismatch?:string; login_unavailable?:string | null; local_tools?:string[]};
type Setup = { url?: string; done: boolean; error?: string };
type Props = { app: AppDefinition; serverId?: number; alias?: string; localConnection?: boolean; onConnected: (id:number) => void };

export default function ManagedCliConnect({ app, serverId, alias, localConnection, onConnected }: Props) {
    const [detection, setDetection] = useState<Detection>();
    const existing = detection?.compatible;
    const local = localConnection ?? !!detection?.local_tools?.length;
    const [binding, setBinding] = useState('');
    const [reuse, setReuse] = useState(false);
    const [account, setAccount] = useState<Account>();
    const [retryProfile, setRetryProfile] = useState(false);
    const [challenge, setChallenge] = useState<Challenge>();
    const [checking, setChecking] = useState(false);
    const [setup, setSetup] = useState<Setup>();
    const [revision, setRevision] = useState(0);
    const storageKey = `aipp.managed-cli.pending.${app.id}.${serverId ?? 'new'}`;
    const needsSetup = !!app.connection.managed_cli?.login.setup && !reuse && (!setup?.done || !!setup?.error);
    const [busy, setBusy] = useState('');
    const [error, setError] = useState('');
    const alive = useRef(true);
    const pending = useRef(false);

    useEffect(() => {
        alive.current = true;
        let active = true;
        async function inspect() {
            setError('');
            const result = await invoke<Detection>('inspect_managed_cli', { id: app.id });
            if (!active) return;
            const saved = sessionStorage.getItem(storageKey);
            if (saved || serverId) {
                const prior = await invoke<{binding:string;reuse:boolean;setup_ready:boolean;local_tools:boolean} | null>('resume_managed_cli', {
                    id:app.id, binding:saved, serverId:serverId ?? null,
                });
                if (!active) return;
                const useLocal = localConnection ?? !!result.local_tools?.length;
                if (prior && (!useLocal || prior.local_tools)) {
                    setBinding(prior.binding); setReuse(prior.reuse);
                    if (prior.setup_ready) setSetup({done:true});
                    if (!useLocal) {
                        try { await check(prior.binding); } catch (e) { if (active) setError(String(e)); }
                    }
                } else { sessionStorage.removeItem(storageKey); }
            }
            if (active) setDetection(result);
        }
        void inspect().catch(e => { if (active) setError(String(e)); });
        return () => { active = false; alive.current = false; };
    }, [app.id, revision, serverId, storageKey, localConnection]);

    async function run(label: string, action: () => Promise<void>) {
        if (pending.current) return;
        pending.current = true;
        setBusy(label); setError('');
        try { await action(); } catch (e) { if (alive.current) setError(String(e)); }
        finally { pending.current = false; if (alive.current) setBusy(''); }
    }

    async function check(id: string) {
        try {
            const identity = await invoke<Account>('managed_cli_identity', { binding: id });
            if (!identity.label?.trim() || identity.label === identity.id) throw new Error('未能读取账号昵称，请重新读取账号资料');
            if (alive.current) { setAccount(identity); setChallenge(undefined); setRetryProfile(false); }
        } catch (e) {
            if (alive.current) { setAccount(undefined); setRetryProfile(true); }
            throw e;
        }
    }

    async function install(useExisting: boolean) {
        const id = await invoke<string>('install_managed_cli', { id: app.id, reuse: useExisting });
        sessionStorage.setItem(storageKey,id);
        if (!alive.current) return;
        setBinding(id); setReuse(useExisting);
        if (local) await connect(id);
        else if (useExisting) await check(id);
    }

    async function login(complete: boolean) {
        setChecking(complete);
        setRetryProfile(false);
        const next = await invoke<Challenge>('managed_cli_login', { binding, complete });
        if (!alive.current) return;
        if (next.pending || next.image || next.url) {
            setChallenge(prev => complete ? { ...next, image: next.image || prev?.image, url: next.url || prev?.url } : next);
        } else { setChallenge(undefined); await check(binding); }
    }

    useEffect(() => {
        if (!checking || !challenge?.pending || busy || error) return;
        const timer = setTimeout(() => void run('正在检查授权…', () => login(true)), 1000 * (challenge.retry_after || 3));
        return () => clearTimeout(timer);
    }, [checking, challenge, busy, error]);

    const waitingForSetup = !!setup && !setup.done;
    useEffect(() => {
        if (!waitingForSetup) return;
        let active = true;
        let timer: ReturnType<typeof setTimeout>;
        async function poll() {
            try {
                const state = await invoke<Setup>('managed_cli_setup_status', { binding });
                if (!active) return;
                setSetup(state);
                if (state.error) setError(state.error);
                if (!state.done) timer = setTimeout(poll, 1000);
            } catch (e) { if (active) { setSetup(undefined); setError(String(e)); } }
        }
        void poll();
        return () => { active = false; clearTimeout(timer); };
    }, [binding, waitingForSetup]);

    async function connect(id = binding) {
        if (!local && !account) return;
        const result = await invoke<{server_id:number}>('connect_catalog_app', { request: {
            app_id: app.id, request_id: id, label: alias || `${app.name} · ${local ? '本地工具' : account!.label}`,
            values: local ? { mode: 'local' } : { account_id: account!.id }, server_id: serverId ?? null,
        } });
        sessionStorage.removeItem(storageKey);
        if (alive.current) onConnected(result.server_id);
    }

    return <div className="space-y-4" aria-busy={!!busy}>
        {!binding && error && existing === undefined && <Button variant="outline" onClick={() => setRevision(n => n + 1)}>重新检测</Button>}
        {!binding && existing === undefined && !error && <p role="status">正在检测本机 CLI…</p>}
        {local && detection?.local_tools?.length ? <ul className="list-disc space-y-1 pl-5 text-sm">{detection.local_tools.map(description => <li key={description}>{description}</li>)}</ul> : null}
        {!local && detection?.login_unavailable && !account && <p className="text-sm text-muted-foreground">{detection.login_unavailable}</p>}
        {!binding && existing !== undefined && <div className="flex flex-wrap items-center gap-2">
            {detection && <p className="w-full text-xs text-muted-foreground">{detection.target} · v{app.version}</p>}
            {detection?.mismatch && <p className="w-full text-sm text-muted-foreground">{detection.mismatch}，可以单独安装。</p>}
            {existing && <p className="w-full break-all text-sm text-muted-foreground">已检测到兼容版本 · {existing}</p>}
            {existing && <Button disabled={!!busy} onClick={() => void run('正在载入配套 Skills…', () => install(true))}>{local ? '使用已有 CLI 并启用本地工具' : '复用已有 CLI 和账号'}</Button>}
            <Button variant={existing ? 'outline' : 'default'} disabled={!!busy} onClick={() => void run('正在校验并安装 CLI 和 Skills…', () => install(false))}>{local ? '安装并启用本地工具' : '单独安装 CLI 和 Skills'}</Button>
        </div>}
        {binding && local && <Button disabled={!!busy} onClick={() => void run('正在验证本地工具…', () => connect())}>启用本地工具</Button>}
        {binding && !local && !account && <div className="flex flex-wrap items-center gap-x-2 gap-y-3">
            <p className="w-full text-sm">CLI 和 Skills 已就绪</p>
            {needsSetup && !detection?.login_unavailable && <Button disabled={!!busy || waitingForSetup} variant="outline" onClick={() => void run('正在准备应用配置…', async () => {
                await invoke('managed_cli_setup', { binding }); setSetup({ done:false });
            })}>配置{app.name}应用</Button>}
            {waitingForSetup && (setup.url ? <Button onClick={() => void openUrl(setup.url!)}>打开应用配置页面</Button> : <p role="status" className="w-full">正在等待应用配置链接…</p>)}
            {!reuse && !needsSetup && !waitingForSetup && detection && !detection.login_unavailable && <Button disabled={!!busy} variant={challenge ? 'outline' : 'default'} onClick={() => void run('正在获取授权信息…', () => login(false))}>{challenge ? '重新授权' : '开始账号授权'}</Button>}
            {!reuse && detection?.login_unavailable && existing && <Button disabled={!!busy} onClick={() => void run('正在核对已有账号…', () => install(true))}>复用已有 CLI 和账号</Button>}
            {challenge?.image && <div className="w-full space-y-2">
                <p role="status" className="text-sm">{app.connection.managed_cli?.login.qr_hint?.trim() || `请打开${app.name}，扫描下方二维码完成授权。`}</p>
                <img className="size-44" src={challenge.image} alt="用手机扫码授权" />
            </div>}
            {challenge && app.connection.managed_cli?.login.instructions_url && <Button variant="link" onClick={() => void openUrl(app.connection.managed_cli!.login.instructions_url!)}>阅读 CLI 使用说明</Button>}
            {challenge?.url && <Button variant="outline" onClick={() => void openUrl(challenge.url!)}>打开账号授权页面</Button>}
            {challenge && <Button disabled={!!busy} onClick={() => void run('正在检查授权…', () => login(true))}>已授权，检查账号</Button>}
            {challenge?.pending && !challenge.image && <p role="status" className="w-full text-sm">等待账号授权</p>}
            {reuse && <Button variant="outline" disabled={!!busy} onClick={() => void run('正在准备单独安装…', () => install(false))}>改为单独安装</Button>}
            {reuse && <Button disabled={!!busy} onClick={() => void run('正在读取账号…', () => check(binding))}>核对终端账号</Button>}
            {retryProfile && !reuse && <Button disabled={!!busy} onClick={() => void run('正在读取账号资料…', () => check(binding))}>重新读取账号资料</Button>}
        </div>}
        {account && <div className="flex flex-wrap items-center gap-2"><p className="w-full">连接账号：{account.label}</p>
            <Button disabled={!!busy} onClick={() => void run('正在验证并注册工具…',connect)}>使用此账号</Button>
            {error && <Button disabled={!!busy} variant="outline" onClick={() => { setAccount(undefined); setChallenge(undefined); setError(''); }}>重新核对账号</Button>}
        </div>}
        {busy && <p role="status" className="text-sm text-muted-foreground">{busy}</p>}
        {error && <p role="alert" className="text-sm text-destructive">{error}</p>}
    </div>;
}
