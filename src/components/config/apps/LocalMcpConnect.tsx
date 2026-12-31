import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { openUrl } from '@tauri-apps/plugin-opener';
import { Loader2 } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { ConnectionFields } from './ConnectionFields';
import { activeValues, formConfirmation, initialValues, type AppConnection, type AppDefinition } from '@/data/ConnectedApp';
import { hasCompanion, installCompanion } from './appCompanion';

interface Inspection {
    node: string;
    version: string;
    publisher: string;
    confirmation: string;
    manifest: { package: string; version: string; integrity: string };
    matches: { id: number; name: string; enabled: boolean }[];
}

export default function LocalMcpConnect({ app, connection, names, onConnected, onSelect }: {
    app: AppDefinition;
    connection?: AppConnection;
    names?: ReadonlyMap<number, string>;
    onConnected: (id: number) => void;
    onSelect: (id: number) => void;
}) {
    const [values, setValues] = useState(() => initialValues(app.fields, connection?.config));
    const [attempt, setAttempt] = useState(0);
    const [info, setInfo] = useState<Inspection>();
    const [error, setError] = useState('');
    const [busy, setBusy] = useState('正在检测本机环境…');
    const [connected, setConnected] = useState<number>();
    const [requestId] = useState(() => crypto.randomUUID());
    useEffect(() => {
        let active = true;
        setBusy('正在检测本机环境…');
        setInfo(undefined);
        setError('');
        invoke<Inspection>('inspect_local_mcp', { id: app.id })
            .then(value => { if (active) setInfo(value); })
            .catch(e => { if (active) setError(String(e)); })
            .finally(() => { if (active) setBusy(''); });
        return () => { active = false; };
    }, [app.id, attempt]);

    async function connect() {
        if (!info || busy) return;
        setError('');
        try {
            let id = connected;
            if (!id) {
                setBusy('正在下载、校验并检测工具…');
                const result = await invoke<{ server_id: number }>('connect_catalog_app', { request: {
                    app_id: app.id, label: connection?.label ?? app.name, server_id: connection?.server_id,
                    request_id: requestId, values: { ...values, confirmation: info.confirmation },
                    previous_request_id: connection?.request_id, ...formConfirmation(app, app, values),
                } });
                id = result.server_id;
                setValues({});
                setConnected(id);
            }
            if (hasCompanion(app)) {
                setBusy('正在安装配套技能…');
                await installCompanion(app, id);
            }
            onConnected(id);
        } catch (e) {
            setError(String(e));
        } finally {
            setBusy('');
        }
    }

    const matches = info?.matches.filter(item => item.id !== connection?.server_id) ?? [];
    return <div className="space-y-4 text-sm">
        {info && !connected && <>
            <div className="space-y-1 rounded-lg border p-4">
                <p className="font-medium">{info.manifest.package}@{info.manifest.version}</p>
                <p className="text-muted-foreground">{info.publisher} · registry.npmjs.org</p>
                <p className="text-muted-foreground" title={info.node}>Node.js {info.version}</p>
                <details className="text-xs text-muted-foreground"><summary>安装详情</summary>
                    <p className="break-all py-1">{info.node}</p><p className="break-all">{info.manifest.integrity}</p>
                </details>
            </div>
            {matches.length > 0 && <div>已检测到相关连接，可直接管理
                {matches.map(item => <Button key={item.id} variant="link" disabled={!!busy} onClick={() => onSelect(item.id)}>
                    {names?.get(item.id) ?? item.name}（{item.enabled ? '已启用' : '已停用'}）
                </Button>)}
            </div>}
            <ConnectionFields app={app} values={values} locked={!!busy}
                update={(key, value) => setValues(old => activeValues(app.fields, { ...old, [key]: value }))} />
            <p>确认后将从 npm 官方源下载并在本机运行此程序。程序可访问当前用户有权读取的本机文件。</p>
            {hasCompanion(app) && <p>连接时会自动安装配套技能，保留已安装的版本。</p>}
        </>}
        {connected && <p>应用已连接</p>}
        {busy && <p role="status" className="flex items-center gap-2"><Loader2 className="size-4 animate-spin" />{busy}</p>}
        {error && <p role="alert" className="text-destructive">{error}</p>}
        {!busy && <div className="flex flex-wrap gap-2">
            {info && <Button onClick={() => void connect()}>{connected ? '重试安装技能' : matches.length && !connection ? '另建连接' : '安装并连接'}</Button>}
            {connected && <Button variant="outline" onClick={() => onConnected(connected)}>查看连接</Button>}
            {!connected && <Button variant="outline" onClick={() => setAttempt(n => n + 1)}>重新检测</Button>}
            {!info && error.includes('Node.js') && <Button onClick={() => void openUrl('https://nodejs.org/zh-cn/download')}>下载 Node.js</Button>}
        </div>}
    </div>;
}
