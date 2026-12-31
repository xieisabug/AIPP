import { BindingContext, Impact } from "../capabilities/assistantBindings";
import { useContext } from "react";
import { ToolGrantsButton } from "@/components/permission/ToolGrants";
import { ConfigSheetBody } from "@/components/common/ConfigSaveFooter";
import { useConnectionRefresh } from './useConnectionRefresh';
import { writeText } from '@tauri-apps/plugin-clipboard-manager';
import { shareConfig, type ConnectionCheck } from './connectionManagement';
import { CatalogEndpoints } from './CatalogCapabilities';
import { ReactNode, useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { openUrl } from '@tauri-apps/plugin-opener';
import { toast } from 'sonner';
import { AlertTriangle, ArrowLeft, CircleSlash, Info, KeyRound, Loader2, LogIn, MoreHorizontal, Plug, Power, RefreshCw, Unplug, Users } from 'lucide-react';
import { AppConnection, AppDefinition, isInstanceUrlField, missingCredentialHint, visibleAppFields } from '@/data/ConnectedApp';
import { MCPServer, MCPServerTool } from '@/data/MCP';
import { isMobileExecutableMcpServer } from '@/lib/mobileUnsupported';
import { cn } from '@/utils/utils';
import { Button } from '@/components/ui/button';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '@/components/ui/sheet';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from '@/components/ui/dropdown-menu';
import ConfirmDialog from '../../ConfirmDialog';
import MCPConfig from '../MCPConfig';
import AppIcon from './AppIcon';
import AppStatusBadge from './AppStatusBadge';
import LocalMcpConnect from './LocalMcpConnect';
import { installCompanion } from './appCompanion';
import ManagedCliConnect from './ManagedCliConnect';
import AppConnectForm from './AppConnectForm';
import { connectionIdentity, connectionNames } from './connectionNames';
import RenameConnectionDialog from './RenameConnectionDialog';
import SourceLink from '../capabilities/SourceLink';
import AppAssistantAccess from './AppAssistantAccess';
import AppRelatedSkills from './AppRelatedSkills';
import AppTransportSettings from './AppTransportSettings';
import AgentPluginsConfig, { PluginCatalog, PluginSource } from './AgentPluginsConfig';
import { authLabel, displayStatus, toolSummary } from './appStatus';
import { InfoList, Notice } from '../catalog/DetailParts';

export type Selection = { kind: 'app'; appId: string; connect?: boolean } | { kind: 'server'; serverId: number } | { kind: 'plugin'; source: PluginSource; name: string };

const safeOrigin = (url: string) => { try { return new URL(url).origin; } catch { return '（地址格式无效）'; } };

export const sourceMatches = (a?: PluginSource | null, b?: PluginSource | null) => !!a && !!b && a.repo.toLowerCase() === b.repo.toLowerCase() && a.path === b.path;

export interface AppDetailProps {
    directoryCards?: {id:string; source?: PluginSource | null}[];
    checks?: ConnectionCheck[];
    selection?: Selection;
    onSelect: (selection?: Selection) => void;
    apps: AppDefinition[];
    servers: MCPServer[];
    connections: AppConnection[];
    tools: Map<number, MCPServerTool[]>;
    pluginCatalog?: PluginCatalog;
    mobile: boolean;
    refresh: () => Promise<void>;
    onOpenPluginManager: (source?: PluginSource) => void;
}

export interface MenuAction { key: string; label: string; onSelect: () => void; danger?: boolean; disabled?: boolean }

function Panel({ title, description, children, danger = false }: { title: string; description?: ReactNode; children: ReactNode; danger?: boolean }) {
    return <section className={cn('space-y-4 rounded-lg border p-4', danger && 'border-destructive/30')}>
        <div className="space-y-1">
            <h4 className={cn('text-sm font-medium', danger && 'text-destructive')}>{title}</h4>
            {description && <p className="text-xs leading-5 text-muted-foreground">{description}</p>}
        </div>
        {children}
    </section>;
}

/** Detail state, actions and content pieces; rendered by the mobile sheet and the desktop capability page. */
export function useAppDetail({ directoryCards, checks, selection, onSelect, apps, servers, connections, tools, pluginCatalog, mobile, refresh, onOpenPluginManager }: AppDetailProps, { toolDialog = false } = {}) {
    const { refreshConnection, refreshDialog } = useConnectionRefresh();
    const [tab, setTab] = useState('overview');
    // Connect view replaces the tabs: `connection` set = re-login/reconfigure of that instance.
    const [activeForm, setConnectView] = useState<{ connection?: AppConnection; update?: AppDefinition; generation: number }>();
    const [busy, setBusy] = useState('');
    const [renaming, setRenaming] = useState<number>();
    const [removing, setRemoving] = useState<MCPServer>();
    const [justConnected, setJustConnected] = useState<number>();

    const catalogApp = selection?.kind === 'app' ? apps.find(a => a.id === selection.appId) : undefined;
    const requestedSource = selection?.kind === 'plugin' ? selection.source : catalogApp?.plugin_source;
    const matching = connections.filter(c => (catalogApp && c.app_id === catalogApp.id) || sourceMatches(c.definition.plugin_source, requestedSource));
    // A catalog entry and its sole local connection share one detail view; several connections are listed instead.
    const serverId = selection?.kind === 'server' ? selection.serverId : matching.length === 1 ? matching[0].server_id : undefined;
    const server = servers.find(s => s.id === serverId);
    const connection = connections.find(c => c.server_id === serverId);
    const appSupported = (definition: AppDefinition) => !mobile || definition.platforms.includes('android');
    const quickConnect = selection?.kind === 'app' && selection.connect && catalogApp
        && appSupported(catalogApp) && catalogApp.connection.transport !== 'stdio';
    const app = quickConnect ? catalogApp : connection?.definition ?? catalogApp;
    const localCli = app?.connection.transport === 'managed_cli' && (connection
        ? connection.config.mode === 'local'
        : app.connection.managed_cli?.tools?.some(tool => tool.local));
    const pluginSource = requestedSource ?? app?.plugin_source ?? apps.find(a => a.id === app?.id)?.plugin_source;
    const official = pluginCatalog?.entries.find(entry => sourceMatches(entry.source, pluginSource));
    const localMcp = app?.connection.transport === 'local_mcp';
    const pluginOverview = !mobile && !!pluginSource && !localMcp;
    const [installedCompanion, setInstalledCompanion] = useState<string>();
    const companion = localMcp && !mobile && server ? app.plugin_source : undefined;
    useEffect(() => {
        let active = true;
        if (companion) {
            invoke<{preview: {source: PluginSource}}[]>('list_agent_plugins').then(items => {
                if (active) setInstalledCompanion(items.some(i => sourceMatches(i.preview.source, companion)) ? companion.path : undefined);
            }).catch(() => {});
        }
        return () => { active = false; };
    }, [companion, serverId]);
    const deviceSupported = !server || !mobile || isMobileExecutableMcpServer(server);
    const connectView = activeForm ?? (quickConnect ? { generation: 0, connection: undefined, update: undefined } : undefined);
    const cancelConnect = () => {
        setConnectView(undefined);
        if (selection?.kind === 'app' && selection.connect) onSelect({ kind: 'app', appId: selection.appId });
    };
    const check = checks?.find(c => c.server_id === serverId);
    const status = server ? displayStatus(server, connection, deviceSupported, check) : undefined;
    const serverTools = server ? tools.get(server.id) : undefined;
    const summary = server ? toolSummary(serverTools, server, connection) : undefined;
    const isCustom = !!server && !server.is_builtin && !connection;

    const reset = () => { setRenaming(undefined); setTab('overview'); setConnectView(undefined); setBusy(''); };
    const go = (next?: Selection) => { reset(); onSelect(next); };
    const close = () => { reset(); setJustConnected(undefined); onSelect(undefined); void refresh().catch(() => {}); };

    const run = async (label: string, action: () => Promise<unknown>) => {
        setBusy(label);
        try {
            const result = await action();
            if (typeof result === 'string') toast.success(result);
        } catch (e) { toast.error(String(e)); }
        finally { setBusy(''); await refresh().catch(() => {}); }
    };

    const startConnect = (existing?: AppConnection) => { setTab('overview'); setConnectView(old => ({ connection: existing, generation: (old?.generation ?? 0) + 1 })); };

    const openPluginConnection = (definition: AppDefinition) => run('', async () => {
        const items = await invoke<{ preview: { key: string; source: PluginSource } }[]>('list_agent_plugins');
        const found = items.find(i => definition.id.startsWith(`agent-plugin:${i.preview.key}:`));
        if (!found) throw new Error('能力包已卸载，请从能力包来源重新安装');
        onOpenPluginManager(found.preview.source);
    });

    /** OAuth without secret inputs re-authorizes in one click; anything needing a secret goes through the form. */
    const reconnect = (target: AppConnection) => {
        const definition = target.definition;
        if (definition.connection.transport === 'managed_cli') { startConnect(target); return; }
        if (definition.connection.transport === 'stdio') { void openPluginConnection(definition); return; }
        const needsInput = !!definition.form || definition.connection.auth !== 'oauth'
            || visibleAppFields(definition.fields, target.config).some(f => f.secret || (f.required && !target.config[f.key]));
        if (needsInput) { startConnect(target); return; }
        void run('正在打开授权页面…', async () => {
            const result = await invoke<{ server_id: number; authorization_url: string | null }>('connect_catalog_app', {
                request: { app_id: target.app_id, request_id: crypto.randomUUID(), label: target.label, values: target.config, server_id: target.server_id },
            });
            if (result.authorization_url) await openUrl(result.authorization_url);
            await installCompanion(definition, result.server_id);
        });
    };
    const continueAuthorization = (target: AppConnection) => void run('正在打开授权页面…', async () => {
        const url = await invoke<string | null>('get_app_authorization_url', { serverId: target.server_id });
        if (!url) { if (!target.replacement) reconnect(target); return; }
        await openUrl(url);
    });
    const verify = (id: number) => run('正在测试连接…', async () => { if (await refreshConnection(id)) return '连接可用，工具列表已更新'; });
    const disconnect = (id: number, revokeRemote = true) => run('正在断开连接…', () => invoke<string>('disconnect_app_connection', { serverId: id, revokeRemote }));
    const enable = (id: number) => run('正在启用…', async () => { await invoke('toggle_mcp_server', { id, isEnabled: true }); });

    const bindingContext = useContext(BindingContext);
    const onConnected = (id: number) => {
        if (selection?.kind === 'app' && selection.connect) bindingContext?.connected(id);
        const isNew = !connectView?.connection;
        setConnectView(undefined); setTab('overview');
        if (isNew) setJustConnected(id);
        void refresh().then(() => onSelect({ kind: 'server', serverId: id })).catch(e => toast.error(String(e)));
    };

    const names = connectionNames(connections);
    const title = (connection && names.get(connection.server_id)) ?? app?.name ?? server?.name ?? (selection?.kind === 'plugin' ? selection.name : '应用详情');
    const subtitle = connection ? [...new Set([app?.publisher, app?.category])].filter(part => part && part !== title).join(' · ')
        : server?.is_builtin ? '内置工具 · AIPP'
            : server ? `自定义 MCP · ${server.transport_type}`
                : app ? [app.publisher, app.category, app.version && `版本 ${app.version}`].filter(Boolean).join(' · ')
                    : '应用';

    const busyIcon = (label: string) => busy === label ? <Loader2 className="h-4 w-4 animate-spin" /> : null;
    const notice = (() => {
        if (!server || connectView) return null;
        if (!deviceSupported) return <Notice icon={<CircleSlash />} title="此设备不能执行">此连接依赖本机进程。可以查看配置和授权，但只能在桌面端运行。</Notice>;
        if (!connection?.replacement && status?.tone === 'update') return <div role="note" className="flex flex-wrap items-center gap-x-3 gap-y-2 rounded-lg bg-muted/50 px-4 py-2 text-sm">
            <RefreshCw className="size-4 shrink-0 text-muted-foreground" />
            <span className="font-medium">{status.label}</span>
            <span className="text-muted-foreground">{status.updateSummary}</span>
            <Button className="ml-auto" size="sm" variant="outline" disabled={!!busy} onClick={() => void verify(server.id)}>
                {busyIcon('正在测试连接…')}查看更新
            </Button>
        </div>;
        if (connection) {
            const error = connection.error && <p className="font-mono text-xs leading-5">{connection.error}</p>;
            if (connection.replacement) {
                const pending = connection.replacement === 'pending';
                return <Notice icon={pending ? <Loader2 className="animate-spin" /> : <AlertTriangle />}
                    title={pending ? '等待新连接授权' : '重新配置失败'}
                    actions={<>
                        {pending && <Button size="sm" disabled={!!busy} onClick={() => continueAuthorization(connection)}>继续授权</Button>}
                        <Button size="sm" variant="outline" disabled={!!busy} onClick={() => void run('', () =>
                            invoke('cancel_app_replacement', { serverId: connection.server_id }))}>{pending ? '取消重配' : '关闭'}</Button>
                    </>}>
                    {pending ? '完成授权和验证前，原连接保持原状。' : '已保留原连接。' + connection.replacement}
                </Notice>;
            }
            // No re-login here on purpose: a new credential would replace the one the other device uses.
            if (connection.credential_on_device === false && connection.status !== 'disconnected') {
                const hint = missingCredentialHint(connection.credential_sync);
                return <Notice tone={hint.actionable ? 'warn' : 'neutral'} icon={<KeyRound />} title={hint.title}>
                    <p>{hint.body}</p>
                    <p className="mt-1 text-xs">不建议在这台设备重新配置：新凭据会替换其他设备正在使用的凭据。</p>
                </Notice>;
            }
            switch (connection.status) {
                case 'connecting': return <Notice icon={<Loader2 className="animate-spin" />} title="等待浏览器授权"
                    actions={<Button size="sm" variant="outline" disabled={!!busy} onClick={() => continueAuthorization(connection)}>{busyIcon('正在打开授权页面…')}继续授权</Button>}>
                    在浏览器中完成登录后，这里会自动更新。没有看到授权页面时可以重新打开。</Notice>;
                case 'auth_required':
                    if (connection.definition.fields.some(field => field.query_param)) {
                        return <Notice tone="warn" icon={<AlertTriangle />} title="需要重新填写凭据"
                            actions={<Button size="sm" disabled={!!busy} onClick={() => reconnect(connection)}>重新填写</Button>}>
                            {error ?? '连接已停用，保存新凭据后将重新验证。'}</Notice>;
                    }
                    return <Notice tone="warn" icon={<AlertTriangle />} title="登录已失效，需要重新授权"
                    actions={<Button size="sm" disabled={!!busy} onClick={() => reconnect(connection)}>{busyIcon('正在打开授权页面…') ?? <LogIn className="h-4 w-4" />}重新登录</Button>}>
                    {error ?? '连接已停用，助手暂时无法使用它的工具。'}</Notice>;
                case 'disconnected': return connection.error
                    ? <Notice tone="warn" icon={<AlertTriangle />} title="断开未完成" actions={<>
                        <Button size="sm" variant="outline" disabled={!!busy} onClick={() => void disconnect(connection.server_id)}>{busyIcon('正在断开连接…')}重试断开</Button>
                        <Button size="sm" variant="ghost" disabled={!!busy} onClick={() => void disconnect(connection.server_id, false)}>删除凭据，不撤销授权</Button>
                    </>}>{error}</Notice>
                    : <Notice icon={<Unplug />} title="连接已断开" actions={<Button size="sm" disabled={!!busy} onClick={() => reconnect(connection)}><Plug className="h-4 w-4" />重新连接</Button>}>
                        {localMcp ? '助手无法使用此连接。重新连接会沿用已有的助手授权。' : '本机凭据已删除，助手无法使用此连接。重新连接后请检查助手授权。'}</Notice>;
            }
            if (!server.is_enabled) return <Notice icon={<Power />} title="连接已停用" actions={<Button size="sm" variant="outline" disabled={!!busy} onClick={() => void enable(server.id)}>{busyIcon('正在启用…')}启用</Button>}>
                停用期间助手不会调用它的工具。</Notice>;
            if (connection.status === 'error') return <Notice tone="error" icon={<AlertTriangle />} title={status?.label ?? '连接失败'} actions={<>
                <Button size="sm" variant="outline" disabled={!!busy} onClick={() => void verify(server.id)}>{busyIcon('正在测试连接…') ?? <RefreshCw className="h-4 w-4" />}重新测试</Button>
                <Button size="sm" variant="ghost" disabled={!!busy} onClick={() => reconnect(connection)}>重新配置</Button>
            </>}>{error}</Notice>;
        } else if (!server.is_enabled) {
            return <Notice icon={<Power />} title="已停用" actions={<Button size="sm" variant="outline" disabled={!!busy} onClick={() => void enable(server.id)}>{busyIcon('正在启用…')}启用</Button>}>停用期间助手不会调用它的工具。</Notice>;
        }
        if (isCustom && check?.error) return <Notice tone="error" icon={<AlertTriangle />} title={status?.label ?? '连接失败'}
            actions={<Button size="sm" disabled={!!busy} onClick={() => void verify(server.id)}>重新测试</Button>}>{check.error}</Notice>;
        if (!bindingContext?.targetId && justConnected === server.id && !server.is_builtin && tab !== 'access') return <Notice icon={<Users />} title="下一步：选择可以使用它的助手"
            actions={<Button size="sm" variant="outline" onClick={() => { setTab('access'); setJustConnected(undefined); }}>去授权</Button>}>
            请先在「工具」启用需要的工具，再选择允许使用它们的助手。</Notice>;
        return null;
    })();

    /** Secondary actions as data: the sheet renders a dropdown, the desktop page the 管理 card. */
    const menuActions: MenuAction[] = [];
    if (!connectView) {
        if (connection) menuActions.push({ key: 'rename', label: '重命名连接', disabled: !!busy, onSelect: () => setRenaming(connection.server_id) });
        if (server && !server.is_builtin) menuActions.push({ key: 'share', label: '复制分享配置', onSelect: () => void run('正在复制…', async () => {
            const publicUrl = !connection && server.transport_type === 'http' ? await invoke<string|null>('public_connection_endpoint',{serverId:server.id}) : undefined;
            const directoryId = directoryCards?.find(card => sourceMatches(card.source, connection?.definition.plugin_source))?.id;
            const config = shareConfig(server, connection, publicUrl, directoryId);
            await writeText(JSON.stringify(config, null, 2));
            return config.app ? '已复制应用配置，对方可从 JSON 导入后连接自己的账号' : '已复制配置模板，对方导入时填写服务地址或本地命令';
        }) });
        if (connection && connection.definition.connection.transport !== 'stdio') menuActions.push({ key: 'reconfigure', label: '重新配置', onSelect: () => startConnect(connection) });
        if (connection?.definition.connection.transport === 'http' && !connection.app_id.startsWith('agent-plugin:') && !mobile) {
            menuActions.push({ key: 'update-form', label: '使用最新连接表单', disabled: !!busy, onSelect: () => void run('正在读取连接表单…', async () => {
                const latest = await invoke<AppDefinition>('get_app_directory_detail', { id: connection.app_id });
                if (!latest.form || latest.connection.transport !== 'http') return '目录暂未提供新版连接表单';
                setConnectView(old => ({ connection, update: latest, generation: (old?.generation ?? 0) + 1 }));
            }) });
        }
        if (connection?.definition.connection.transport === 'http_api') {
            menuActions.push({ key: 'update-definition', label: '更新接口定义', onSelect: () => void run('正在读取接口定义…', async () => {
                const latest = await invoke<AppDefinition>('get_app_directory_detail', { id: connection.app_id });
                if (latest.version === connection.definition.version) return '已安装最新接口定义';
                setConnectView(old => ({ connection, update: latest, generation: (old?.generation ?? 0) + 1 }));
            }) });
        }
        if (app && connection && appSupported(app) && app.connection.transport !== 'stdio') menuActions.push({ key: 'another', label: '添加另一个连接', onSelect: () => startConnect() });
        if (server?.is_deletable) menuActions.push({ key: 'delete', label: '删除连接', danger: true, disabled: !!busy, onSelect: () => setRemoving(server) });
    }

    const primaryAction = !connectView && !server && app
        ? app.connection.transport === 'stdio'
            ? <Button size="sm" variant="outline" onClick={() => void openPluginConnection(app)}>管理能力包本地连接</Button>
            : <Button size="sm" disabled={!appSupported(app)} onClick={() => startConnect()}><Plug className="h-4 w-4" />{matching.length ? '添加连接' : '连接'}</Button>
        : null;
    const testConnection = !connectView && connection && server?.is_enabled && !status?.attention
        && connection.status !== 'disconnected' && connection.credential_on_device !== false
        ? () => void verify(server.id)
        : undefined;

    const headerActions = (() => {
        if (connectView) return null;
        const menu: ReactNode[] = menuActions.flatMap(action => [
            ...(action.danger && menuActions.some(other => !other.danger) ? [<DropdownMenuSeparator key={`${action.key}-sep`} />] : []),
            <DropdownMenuItem key={action.key} className={action.danger ? 'text-destructive' : undefined} disabled={action.disabled} onSelect={action.onSelect}>{action.label}</DropdownMenuItem>,
        ]);
        return <div className="flex shrink-0 items-center gap-1">
            {primaryAction}
            {testConnection && <Button size="sm" variant="outline" disabled={!!busy} onClick={testConnection}>
                {busyIcon('正在测试连接…') ?? <RefreshCw className="h-4 w-4" />}测试连接
            </Button>}
            {menu.length > 0 && <DropdownMenu><DropdownMenuTrigger asChild><Button variant="ghost" size="icon" className="h-8 w-8" aria-label="更多连接操作"><MoreHorizontal className="h-4 w-4" /></Button></DropdownMenuTrigger>
                <DropdownMenuContent align="end">{menu}</DropdownMenuContent></DropdownMenu>}
        </div>;
    })();

    const appInfo = (definition: AppDefinition): [string, ReactNode][] => [
        ['提供方', definition.publisher || '—'],
        ['分类', definition.category || '—'],
        ['版本', definition.version || '—'],
        ['登录方式', localCli ? '无需登录' : definition.connection.transport === 'managed_cli' ? 'CLI 用户授权' : authLabel(definition.connection.auth)],
        ...(definition.connection.auth === 'oauth' ? [['授权范围', definition.connection.scopes?.length ? definition.connection.scopes.join('、') : '由服务商决定，以授权页面为准'] as [string, ReactNode]] : []),
        ['工具', summary?.label ?? '连接后检测实际可用工具'],
        ['支持平台', definition.platforms.map(p => ({ windows: 'Windows', macos: 'macOS', linux: 'Linux', android: 'Android' } as Record<string, string>)[p] ?? p).join('、') || '—'],
        ...(definition.homepage?.startsWith('https://') ? [['服务说明', <SourceLink url={definition.homepage}>打开网站</SourceLink>] as [string, ReactNode]] : []),
    ];
    const serverInfo = (target: MCPServer): [string, ReactNode][] => [
        ['类型', target.is_builtin ? '内置工具' : `自定义 MCP（${target.transport_type}）`],
        // Origin only: user-entered URLs and commands may carry tokens in query strings or arguments.
        ...(target.url ? [['服务地址', <span className="font-mono text-xs">{safeOrigin(target.url)}</span>] as [string, ReactNode]] : []),
        ['调用超时', `${target.timeout ?? 30000} 毫秒`],
        ['工具', summary?.label ?? '—'],
    ];

    const description = app ? app.notice || app.description : server?.description;
    const descriptionNode = description && <p className="text-sm leading-7">{description}</p>;
    const builtinNote = server?.is_builtin && <p className="text-sm leading-6 text-muted-foreground">内置工具由 AIPP 提供。工具适用场景、平台限制和系统保护继续生效；总管家专用能力不会向普通助手开放。</p>;
    const unsupportedNotice = !server && app && !appSupported(app) && <Notice icon={<CircleSlash />} title="当前设备暂不支持">此应用尚未支持当前设备的安全凭据存储，暂不能在此设备建立认证连接。</Notice>;
    const connectionsList = !server && matching.length > 1 && <section className="space-y-3">
            <h4 className="text-sm font-medium">我的连接 <span className="font-normal text-muted-foreground">{matching.length}</span></h4>
            <div className="divide-y rounded-lg border">{matching.map(item => {
                const itemServer = servers.find(s => s.id === item.server_id);
                return <button key={item.server_id} type="button" className="flex w-full items-center gap-3 px-4 py-3 text-left transition-colors hover:bg-muted/40" onClick={() => go({ kind: 'server', serverId: item.server_id })}>
                    <span className="min-w-0 flex-1 truncate text-sm">{names.get(item.server_id)}</span>
                    <AppStatusBadge status={displayStatus(itemServer, item)} />
                </button>;
            })}</div>
        </section>;
    const endpoints = app && <CatalogEndpoints entries={[{ name: app.name, description: ['stdio','managed_cli','local_mcp'].includes(app.connection.transport) ? '本地程序' : (app.fields.some(isInstanceUrlField) || (app.form && app.form.endpoint.kind !== 'fixed')) ? '连接时填写实例地址' : app.connection.url }]} />;
    const localActions = localMcp && app && server && !mobile && <div className="flex flex-wrap gap-2">
            {app.id === 'jianying' && server.is_enabled && !status?.attention && <Button size="sm" variant="outline" disabled={!!busy}
                onClick={() => void run('正在查询草稿…', () => invoke<string>('check_jianying_drafts', { serverId: server.id }))}>
                {busyIcon('正在查询草稿…')}验证草稿查询
            </Button>}
            {companion && installedCompanion === companion.path && <span className="self-center text-xs text-muted-foreground">配套技能已安装，可在助手设置中启用</span>}
            {companion && installedCompanion !== companion.path && <Button size="sm" variant="outline" disabled={!!busy}
                onClick={() => void run('正在安装配套技能…', async () => { await installCompanion(app, server.id); setInstalledCompanion(companion.path); return '配套技能已安装'; })}>
                {busyIcon('正在安装配套技能…')}安装配套技能
            </Button>}
        </div>;
    const pluginProps = pluginOverview ? {
        embedded: true, directoryCatalog: pluginCatalog, hasConnection: !!connection || matching.length > 0,
        initialSource: pluginSource, app, onChanged: () => void refresh().catch(() => {}),
    } : undefined;
    const includesContent = pluginProps && <AgentPluginsConfig key={JSON.stringify(pluginSource)} {...pluginProps} />;
    const relatedSkills = app?.skill_ids && app.skill_ids.length > 0 && <AppRelatedSkills
        key={app.id} ids={app.skill_ids} serverId={connection?.server_id ?? matching[0]?.server_id} />;
    const overview = <div className="space-y-8">
        {descriptionNode}
        {builtinNote}
        {unsupportedNotice}
        {connectionsList}
        {endpoints}
        {localActions}
        {includesContent}
        {relatedSkills}
        {app && <InfoList rows={appInfo(app)} />}
        {isCustom && server && <InfoList rows={serverInfo(server)} />}
    </div>;

    const connectViewContent = connectView && app && <div className="space-y-5">
        <Button variant="ghost" size="sm" className="-ml-2 text-muted-foreground" onClick={cancelConnect}><ArrowLeft className="h-4 w-4" />返回</Button>
        <div className="space-y-1">
            <h3 className="text-base font-semibold">{connectView.connection ? `重新配置「${names.get(connectView.connection.server_id)}」` : `连接 ${app.name}`}</h3>
            {!connectView.connection && matching.length > 0 && <p className="text-sm text-muted-foreground">将新建一个独立连接，不影响已有的 {matching.length} 个连接。</p>}
        </div>
        {appSupported(app)
            ? localMcp
                ? <LocalMcpConnect key={`${app.id}-${connectView.generation}`} app={app} connection={connectView.connection} names={names}
                    onConnected={onConnected} onSelect={id => { reset(); onSelect({ kind: 'server', serverId: id }); }} />
                : app.connection.transport === 'managed_cli'
                ? <ManagedCliConnect key={`${app.id}-${connectView.generation}`} app={app} serverId={connectView.connection?.server_id}
                    alias={connectView.connection ? connectionIdentity(connectView.connection).alias : undefined}
                    localConnection={connectView.connection ? connectView.connection.config.mode === 'local' : undefined} onConnected={onConnected} />
                : <AppConnectForm key={`${app.id}-${connectView.connection?.server_id ?? 'new'}-${connectView.generation}`} app={connectView.update ?? connectView.connection?.definition ?? catalogApp ?? app} updateDefinition={!!connectView.update} connection={connectView.connection} onConnected={onConnected} onCancel={cancelConnect} />
            : <p className="text-sm text-muted-foreground">当前平台不支持此应用的认证连接。</p>}
    </div>;

    const accessContent = server && !server.is_builtin && <div className="flex flex-wrap gap-2">
        <ToolGrantsButton serverId={server.id} />
        {!bindingContext?.targetId && <AppAssistantAccess serverId={server.id} autoOpen={!mobile && tab === 'access'} />}
    </div>;

    const setAllTools = server && !server.is_builtin ? (enabled: boolean) => run('正在更新工具开关…', () =>
        invoke('set_connection_tools_enabled', { serverId: server.id, isEnabled: enabled })) : undefined;
    const toolsContent = server && <>
        {!toolDialog && setAllTools && !!serverTools?.length && <div className="mb-4 flex flex-wrap justify-end gap-2">
            {[true, false].map(enabled => <Button key={String(enabled)} size="sm" variant="outline"
                disabled={!!busy || !deviceSupported || serverTools.every(tool => tool.is_enabled === enabled)}
                onClick={() => void setAllTools(enabled)}>
                {enabled ? '全部开启' : '全部关闭'}
            </Button>)}
        </div>}
        <MCPConfig key={server.id} initialServerId={server.id} detailOnly compact
            toolDialog={toolDialog ? { onSetAll: setAllTools, busy: !!busy } : undefined}
            onEditManaged={connection ? () => connection.definition.connection.transport === 'stdio' ? void openPluginConnection(connection.definition) : startConnect(connection) : undefined}
            onRefreshManaged={!server.is_builtin ? () => verify(server.id) : undefined} />
    </>;

    const connectionSettings = connection && server && <>
        <Panel title={localMcp || localCli ? '本地工具' : '账号与凭据'} description={localMcp ? '重新配置时会检测本机环境并确认安装版本。' : localCli ? '工具使用本机 CLI 内置资料。' : connection.definition.connection.transport === 'managed_cli' ? '登录凭据由本机 CLI 管理。' : connection.credential_status}>
            <div className="flex flex-wrap items-center justify-between gap-3 text-sm">
                <div className="space-y-0.5"><p>{connectionIdentity(connection).account || title}</p><p className="text-xs text-muted-foreground">{localCli ? '无需登录' : connection.definition.connection.transport === 'managed_cli' ? 'CLI 用户授权' : authLabel(connection.definition.connection.auth)}</p></div>
                {connection.definition.connection.transport !== 'stdio'
                    ? <Button size="sm" variant="outline" onClick={() => startConnect(connection)}>重新配置</Button>
                    : <Button size="sm" variant="outline" onClick={() => void openPluginConnection(connection.definition)}>管理能力包本地连接</Button>}
            </div>
        </Panel>
        {['http', 'http_api'].includes(server.transport_type) && <Panel title="网络" description="调整超时和代理不需要重新授权。">
            <AppTransportSettings key={`${server.id}-${server.timeout}-${server.proxy_enabled}`} server={server} onSaved={() => { toast.success('网络设置已保存'); void refresh().catch(() => {}); }} />
        </Panel>}
    </>;

    const disconnectDescription = !connection ? '' : localMcp ? '断开后，助手将无法调用此连接。已安装的技能和本地文件会保留。' : localCli ? '断开后，助手将停用此连接的工具。已安装的 CLI 和 Skills 会保留。' : connection.definition.connection.transport === 'managed_cli'
        ? '断开会停用这个账号在 AIPP 中的工具。CLI 和 Skills 保留在本机，终端账号可继续使用。'
        : connection.credential_on_device === false
        ? '这台设备没有此连接的凭据，无法撤销服务商授权；断开会停用连接并同步到其他设备。建议在保存凭据的设备上断开。'
        : '断开会停用连接、删除本机凭据，并尝试撤销服务商支持的 OAuth 授权；已执行的操作不会回滚。启用同步时，断开和凭据删除会同步到其他设备。';
    const disconnectPanel = connection && <Panel danger title="断开连接" description={disconnectDescription}>
        {connection.status === 'disconnected'
            ? <p className="text-sm text-muted-foreground">{connection.error ? '上次断开未完成，请在页面顶部重试或选择不撤销授权。' : '此连接已断开。'}</p>
            : <div className="flex justify-end"><Button size="sm" variant="outline" className="border-destructive/40 text-destructive hover:bg-destructive/5 hover:text-destructive" disabled={!!busy} onClick={() => void disconnect(connection.server_id)}>{busyIcon('正在断开连接…') ?? <Unplug className="h-4 w-4" />}断开连接</Button></div>}
    </Panel>;

    const renameDialog = connection && renaming === connection.server_id && <RenameConnectionDialog
        key={connection.server_id} connection={connection} name={title}
        onClose={() => setRenaming(undefined)} onSaved={refresh} />;
    const removeDialog = <ConfirmDialog isOpen={!!removing} title="删除连接" confirmText={`删除「${removing ? names.get(removing.id) ?? removing.name : ''}」的连接、工具配置和凭据。聊天历史、服务商账号、共享技能和其他连接会保留。`}
        onCancel={() => { if (!busy) setRemoving(undefined); }}
        onConfirm={() => {
            if (!removing || busy) return;
            const id = removing.id;
            setBusy('正在删除…');
            void invoke('delete_mcp_server', { id }).then(async () => { setRemoving(undefined); close(); await refresh(); toast.success('连接已删除'); })
                .catch(e => { setRemoving(undefined); toast.error(String(e)); })
                .finally(() => setBusy(''));
        }}>{removing && <Impact servers={[removing.id]} />}</ConfirmDialog>;

    return { tab, setTab, connectView, setConnectView, busy, setBusy, removing, setRemoving, justConnected, setJustConnected, catalogApp, matching, serverId, server, connection, app, localCli, pluginSource, official, pluginOverview, deviceSupported, check, status, serverTools, summary, isCustom, appSupported, quickConnect, cancelConnect, reset, go, close, run, startConnect, openPluginConnection, reconnect, continueAuthorization, verify, disconnect, enable, onConnected, title, subtitle, busyIcon, notice, menuActions, headerActions, appInfo, serverInfo, description, overview, connectViewContent, refreshDialog,
        primaryAction, testConnection, descriptionNode, builtinNote, unsupportedNotice, connectionsList, endpoints, localActions, pluginProps, includesContent, relatedSkills,
        toolsContent, accessContent, connectionSettings, disconnectDescription, disconnectPanel, renameDialog, removeDialog };
}

export type AppDetail = ReturnType<typeof useAppDetail>;

export default function AppDetailSheet(props: AppDetailProps) {
    const { selection, apps } = props;
    const { tab, setTab, setJustConnected, server, connection, app, official, pluginOverview, status, summary, connectView, close, title, subtitle, notice, headerActions, overview, connectViewContent, refreshDialog,
        toolsContent, accessContent, connectionSettings, disconnectPanel, renameDialog, removeDialog } = useAppDetail(props);
    return <>
        <Sheet open={!!selection} onOpenChange={open => { if (!open) close(); }}>
            <SheetContent className="w-full gap-0 overflow-hidden p-0 wrap-anywhere sm:max-w-2xl">
                <ConfigSheetBody>
                    <SheetHeader className="space-y-4 border-b px-6 pb-0 pt-6">
                        <div className="aipp-catalog-detail-heading flex items-start gap-4 pr-6">
                            <AppIcon size="lg" builtinCommand={server?.is_builtin ? server.command : undefined} icon={apps.find(entry => entry.id === app?.id)?.icon ?? app?.icon} official={official} />
                            <div className="min-w-0 flex-1 space-y-1">
                                <SheetTitle className="truncate text-lg">{title}</SheetTitle>
                                <SheetDescription className="truncate">{subtitle}</SheetDescription>
                                {status && summary && <div className="flex flex-wrap items-center gap-x-3 gap-y-1 pt-1 text-xs text-muted-foreground">
                                    <AppStatusBadge status={status} />
                                    <span aria-hidden>·</span><span>{summary.known ? `${summary.enabled} / ${summary.total} 个工具已启用` : '工具尚未检测，验证连接后显示'}</span>
                                </div>}
                            </div>
                            {headerActions}
                        </div>
                        {notice}
                        {server && !connectView ? <Tabs value={tab} onValueChange={value => { setTab(value); if (value === 'access') setJustConnected(undefined); }}>
                            <TabsList className="h-auto gap-4 rounded-none bg-transparent p-0">
                                {[['overview', '概览'], ['tools', summary?.known ? `工具 ${summary.total}` : '工具'], ...(!server.is_builtin ? [['access', '助手授权']] : []), ...(connection ? [['settings', '连接设置']] : [])].map(([value, label]) =>
                                    <TabsTrigger key={value} value={value} className="-mb-px h-9 flex-none rounded-none border-0 border-b-2 border-transparent px-0 shadow-none data-[state=active]:border-foreground data-[state=active]:bg-transparent data-[state=active]:shadow-none dark:data-[state=active]:bg-transparent">{label}</TabsTrigger>)}
                            </TabsList>
                        </Tabs> : <div className="pb-2" />}
                    </SheetHeader>
                    <div className="px-6 py-6">
                        {connectView ? connectViewContent : server ? <Tabs value={tab} onValueChange={setTab}>
                            <TabsContent value="overview" className="mt-0">{overview}</TabsContent>
                            <TabsContent value="tools" className="mt-0">{toolsContent}</TabsContent>
                            {accessContent && <TabsContent value="access" className="mt-0">{accessContent}</TabsContent>}
                            {connection && <TabsContent value="settings" className="mt-0 space-y-4">{connectionSettings}{disconnectPanel}</TabsContent>}
                        </Tabs> : overview}
                        {!server && !connectView && !app && !pluginOverview && <p className="flex items-center gap-2 text-sm text-muted-foreground"><Info className="h-4 w-4" />连接配置已移除。</p>}
                    </div>
                </ConfigSheetBody>
            </SheetContent>
        </Sheet>
        {renameDialog}
        {removeDialog}
        {refreshDialog}
    </>;
}
