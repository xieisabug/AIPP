import { ConfigSaveFooter } from "@/components/common/ConfigSaveFooter";
import { useId, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { openUrl } from '@tauri-apps/plugin-opener';
import { ExternalLink, KeyRound, Loader2, LogIn, ShieldCheck } from 'lucide-react';
import { AppConnection, AppDefinition, visibleAppFields } from '@/data/ConnectedApp';
import { hasCompanion, installCompanion } from './appCompanion';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { PasswordInput } from '@/components/ui/password-input';
import { Label } from '@/components/ui/label';
import { Switch } from '@/components/ui/switch';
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
            {reconfiguring && <p>重新配置会先停用此连接；新凭据保存成功后才删除旧凭据。出于安全原因，已保存的密钥不会回显，需要重新填写。</p>}
            {connection?.credential_on_device === false && <p className="text-foreground">这台设备没有原凭据。重新配置后新凭据替换原凭据；未设置同步口令时，其他设备上的这个连接将无法使用。</p>}
        </div>
    </div>;
}

export default function AppConnectForm({ app, connection, updateDefinition, onConnected, onCancel }: {
    app: AppDefinition; connection?: AppConnection; updateDefinition?: boolean; onConnected: (serverId: number) => void; onCancel?: () => void;
}) {
    const formId = useId();
    const [values, setValues] = useState<Record<string, string>>(() => Object.fromEntries(app.fields.map(f => [f.key, f.secret ? '' : connection?.config[f.key] ?? f.default ?? ''])));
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
    const update = (key: string, value: string) => setValues(old => ({ ...old, [key]: value }));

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
        setBusy(true); setError('');
        try {
            const result = await invoke<{ server_id: number; authorization_url: string | null }>('connect_catalog_app', {
                request: { app_id: app.id, request_id: requestId, label, values, server_id: connection?.server_id ?? null,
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
        {updateDefinition && connection && <section className="rounded-md border p-3 text-sm">
            <h4 className="font-medium">更新后的工具和权限</h4>
            {(app.connection.http_api?.tools ?? []).map(tool => {
                const old = connection.definition.connection.http_api?.tools?.find(t => t.name === tool.name);
                return <p key={tool.name}>{tool.name} · {tool.method} {tool.path} · {old ? JSON.stringify(old) === JSON.stringify(tool) ? '保留' : '定义已变化，保留原设置' : '新增，默认停用'}</p>;
            })}
            {connection.definition.connection.http_api?.tools?.filter(old => !app.connection.http_api?.tools?.some(t => t.name === old.name)).map(t => <p key={t.name}>{t.name} · 将移除</p>)}
            <p>授权范围：{connection.definition.connection.scopes?.join('、') || '无声明'} → {app.connection.scopes?.join('、') || '无声明'}</p>
        </section>}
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
        {visibleAppFields(app.fields, values).map(field => {
            const id = `app-field-${field.key}`;
            const common = { id, disabled: locked, required: field.required };
            return <div key={field.key} className="space-y-2">
                {field.kind === 'boolean'
                    ? <div className="flex items-center justify-between gap-4">
                        <Label htmlFor={id}>{field.label}</Label>
                        <Switch id={id} checked={values[field.key] === 'true'} onCheckedChange={checked => update(field.key, String(checked))} disabled={locked} />
                    </div>
                    : <Label htmlFor={id}>{field.label}{field.required ? ' *' : ''}</Label>}
                {field.kind === 'select'
                    ? <Select disabled={locked} required={field.required} value={values[field.key] ?? ''} onValueChange={value => update(field.key, value)}>
                        <SelectTrigger id={id} className="w-full"><SelectValue placeholder="请选择" /></SelectTrigger>
                        <SelectContent>
                            {/* Radix 不允许空值选项；空值即未选择，由占位文字表示。 */}
                            {field.options?.filter(option => option.value !== '').map(option => <SelectItem key={option.value} value={option.value}>{option.label}</SelectItem>)}
                        </SelectContent>
                    </Select>
                    : field.kind === 'boolean' ? null
                        : field.secret || field.kind === 'password'
                            ? <PasswordInput {...common} value={values[field.key] ?? ''} onChange={e => update(field.key, e.target.value)} autoComplete="off" />
                            : <Input {...common} type={field.kind === 'number' ? 'number' : (field.kind === 'n8n_url' || field.kind === 'metabase_url') ? 'url' : 'text'} value={values[field.key] ?? ''} onChange={e => update(field.key, e.target.value)} autoComplete="off" />}
                {field.help && <p className="text-xs text-muted-foreground">{field.help}</p>}
            </div>;
        })}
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
                {createdId === undefined && <Button form={formId} type="submit" disabled={busy}>{busy && <Loader2 className="h-4 w-4 animate-spin" />}{submitLabel}</Button>}
            </div>
        </ConfigSaveFooter>
    </form>;
}
