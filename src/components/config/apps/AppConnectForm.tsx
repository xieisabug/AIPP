import { ConfigSaveFooter } from "@/components/common/ConfigSaveFooter";
import { useId, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { openUrl } from '@tauri-apps/plugin-opener';
import { ExternalLink, KeyRound, Loader2, LogIn, ShieldCheck } from 'lucide-react';
import { AppConnection, AppDefinition, activeValues, formConfirmation, initialValues, mcpDestination } from '@/data/ConnectedApp';
import { hasCompanion, installCompanion } from './appCompanion';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { ConnectionFields } from './ConnectionFields';
import { Label } from '@/components/ui/label';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';

function Intro({ app, connection }: { app: AppDefinition; connection?: AppConnection }) {
    const reconfiguring = !!connection;
    const { auth, scopes } = app.connection;
    const Icon = auth === 'oauth' ? LogIn : auth === 'fields' ? KeyRound : ShieldCheck;
    const text = auth === 'oauth'
        ? `将在系统浏览器打开 ${app.publisher || app.name} 的授权页面。完成登录后回到 AIPP，连接状态会自动更新。`
        : auth === 'fields'
            ? '填写的密钥只保存在本机加密凭据库，不写入普通配置，也不会发送给模型。实际访问权限由你提供的令牌决定。'
            : '此服务不需要登录，保存后会立即验证并获取工具列表。';
    return <div className="flex gap-3 rounded-lg border bg-muted/30 p-3 text-sm">
        <Icon className="mt-0.5 h-4 w-4 shrink-0 text-muted-foreground" />
        <div className="space-y-1 text-muted-foreground">
            <p>{text}</p>
            {hasCompanion(app) && <p>创建连接时会自动安装全部配套技能，不覆盖已有文件。助手授权保持不变。</p>}
            {auth === 'oauth' && <p>请求的授权范围：{scopes?.length ? scopes.join('、') : '由服务商决定'}，实际权限以授权页面为准。</p>}
            {reconfiguring && <p>{app.connection.transport === 'http'
                ? '验证成功后才会替换原连接。更换目标、凭据或重新登录后，需要重新授权助手和自动执行。'
                : '重新配置时需要重新填写密钥。'}</p>}
            {connection?.credential_on_device === false && <p className="text-foreground">这台设备没有原凭据。重新配置后新凭据替换原凭据；未设置同步口令时，其他设备上的这个连接将无法使用。</p>}
        </div>
    </div>;
}

export default function AppConnectForm({ app: source, connection, updateDefinition, onConnected, onCancel }: {
    app: AppDefinition; connection?: AppConnection; updateDefinition?: boolean; onConnected: (serverId: number) => void; onCancel?: () => void;
}) {
    const formId = useId();
    const [method, setMethod] = useState(source.form?.method ?? '');
    const variant = source.form?.alternatives?.find(choice => choice.method === method);
    const app: AppDefinition = variant && source.form ? {
        ...source, connection: variant.connection, fields: variant.fields,
        form: { ...source.form, method, rules: variant.rules },
    } : source;
    const [values, setValues] = useState<Record<string, string>>(() => initialValues(app.fields, connection?.config));
    const [label, setLabel] = useState(connection?.label ?? app.name);
    // One id per form instance: retries of the same submit are idempotent on the backend.
    const [requestId] = useState(() => crypto.randomUUID());
    const [busy, setBusy] = useState(false);
    const [error, setError] = useState('');
    const [authorizationUrl, setAuthorizationUrl] = useState('');
    const [createdId, setCreatedId] = useState<number>();
    const [skillError, setSkillError] = useState('');
    const keyUrl = app.connection.http_api?.key_url;
    const locked = busy || createdId !== undefined;
    const update = (key: string, value: string) => {
        setError('');
        setValues(old => activeValues(app.fields, { ...old, [key]: value }));
    };
    const destination = mcpDestination(app, values);
    const missing = app.fields.find(f => f.required && Object.hasOwn(values, f.key) && !values[f.key].trim());

    const finish = async (id: number, url?: string | null) => {
        setBusy(true);
        setError('');
        setSkillError('');
        try {
            if (url) {
                setAuthorizationUrl(url);
                try { await openUrl(url); }
                catch { setError('无法打开系统浏览器，请点击下方按钮重试。授权尚未完成。'); return; }
                setAuthorizationUrl('');
            }
            if (hasCompanion(app)) {
                try { await installCompanion(app, id); }
                catch (e) { setSkillError(String(e)); return; }
            }
            onConnected(id);
        } finally { setBusy(false); }
    };

    const connect = async () => {
        if (locked) return;
        if (missing) { setError('请填写' + missing.label); return; }
        setBusy(true); setError('');
        try {
            const result = await invoke<{ server_id: number; authorization_url: string | null }>('connect_catalog_app', {
                request: { app_id: app.id, request_id: requestId, label, values,
                    ...formConfirmation(source, app, values), previous_request_id: connection?.request_id,
                    ...(app.form && updateDefinition && {update_http_definition: true}), server_id: connection?.server_id ?? null,
                    ...(app.connection.transport === 'http_api' && {
                        http_definition_version: app.version, http_destination: app.connection.url, update_http_definition: !!updateDefinition,
                    }) },
            });
            setValues(old => Object.fromEntries(Object.entries(old).map(([key, value]) => [key, app.fields.find(f => f.key === key)?.secret ? '' : value])));
            setCreatedId(result.server_id);
            await finish(result.server_id, result.authorization_url);
        } catch (e) { setError(String(e)); }
        finally { setBusy(false); }
    };

    const submitLabel = busy ? '正在准备连接…' : app.connection.auth === 'oauth' ? '登录并连接' : '保存并验证';
    return <form id={formId} className="space-y-5" onSubmit={e => { e.preventDefault(); void connect(); }}>
        {updateDefinition && connection && app.form && <section className="space-y-1 rounded-md border p-3 text-sm">
            <h4 className="font-medium">使用最新连接表单</h4>
            <p className="break-all">当前地址 {connection.definition.connection.url}</p>
            <p>请核对下方的新地址和认证方式。保存并验证成功后才会替换原配置。</p>
        </section>}
        {updateDefinition && connection && !app.form && <section className="rounded-md border p-3 text-sm">
            <h4 className="font-medium">更新后的工具和权限</h4>
            {(app.connection.http_api?.tools ?? []).map(tool => {
                const old = connection.definition.connection.http_api?.tools?.find(t => t.name === tool.name);
                return <p key={tool.name}>{tool.name} · {tool.method} {tool.path} · {old ? JSON.stringify(old) === JSON.stringify(tool) ? '保留' : '定义已变化，保留原设置' : '新增，默认停用'}</p>;
            })}
            {connection.definition.connection.http_api?.tools?.filter(old => !app.connection.http_api?.tools?.some(t => t.name === old.name)).map(t => <p key={t.name}>{t.name} · 将移除</p>)}
            <p>授权范围：{connection.definition.connection.scopes?.join('、') || '无声明'} → {app.connection.scopes?.join('、') || '无声明'}</p>
        </section>}
        {!!source.form?.alternatives?.length && <div className="space-y-2">
            <Label htmlFor={formId + '-method'}>认证方式</Label>
            <Select value={method} disabled={locked} onValueChange={next => {
                setMethod(next);
                const fields = source.form?.alternatives?.find(choice => choice.method === next)?.fields ?? source.fields;
                setValues(activeValues(fields, {}));
                setError('');
            }}>
                <SelectTrigger id={formId + '-method'} className="w-full"><SelectValue /></SelectTrigger>
                <SelectContent>{[source.form, ...source.form.alternatives].map(choice =>
                    <SelectItem key={choice.method} value={choice.method!}>{choice.label}</SelectItem>)}</SelectContent>
            </Select>
        </div>}
        <Intro app={app} connection={connection} />
        {app.connection.transport === 'http_api' && <p className="text-sm">API Key 发送至 {app.connection.url}</p>}
        {keyUrl && <Button type="button" variant="outline"
            onClick={() => void openUrl(keyUrl).catch(e => setError(String(e)))}>
            <ExternalLink className="h-4 w-4" />创建 API Key
        </Button>}
        <div className="space-y-2">
            <Label htmlFor="app-connection-label">连接名称</Label>
            <Input id="app-connection-label" value={label} onChange={e => setLabel(e.target.value)} required maxLength={80} disabled={locked} />
            <p className="text-xs text-muted-foreground">用于区分同一应用的多个账号或工作区。</p>
        </div>
        <ConnectionFields app={app} values={values} locked={locked} update={update} />
        {app.form && <p className="break-all text-sm" aria-live="polite">
            {destination ? <>MCP 地址 <span className="font-mono">{destination}</span></>
                : <span className="text-muted-foreground">填写有效的服务地址或选择目标后，此处会显示实际连接地址。</span>}
        </p>}
        {error && <p role="alert" className="rounded-lg border border-destructive/30 px-3 py-2 text-sm break-words text-destructive">{error}</p>}
        {skillError && <p role="alert" className="whitespace-pre-wrap break-words rounded-lg border border-destructive/30 px-3 py-2 text-sm text-destructive">连接已保存，配套技能安装未完成。{skillError}</p>}
        <ConfigSaveFooter>
            <div className="flex flex-wrap items-center justify-end gap-2">
                {authorizationUrl && createdId !== undefined && !busy && <Button type="button" variant="outline" className="mr-auto" onClick={() => void finish(createdId, authorizationUrl)}>
                    <ExternalLink className="h-4 w-4" />重新打开授权页面
                </Button>}
                {createdId !== undefined && busy && <p role="status" className="mr-auto text-sm text-muted-foreground">{authorizationUrl ? '正在打开授权页面…' : '正在安装配套技能…'}</p>}
                {createdId !== undefined && skillError && <>
                    <Button type="button" variant="outline" onClick={() => onConnected(createdId)}>查看连接</Button>
                    <Button type="button" onClick={() => void finish(createdId)}>重试安装技能</Button>
                </>}
                {onCancel && !skillError && <Button type="button" variant="ghost" disabled={busy} onClick={onCancel}>取消</Button>}
                {createdId === undefined && <Button form={formId} type="submit" disabled={busy || (!!app.form && (!destination || app.form.version !== 2))}>{busy && <Loader2 className="h-4 w-4 animate-spin" />}{submitLabel}</Button>}
            </div>
        </ConfigSaveFooter>
    </form>;
}
