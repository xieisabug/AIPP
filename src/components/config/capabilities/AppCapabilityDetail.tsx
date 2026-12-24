import AgentPluginsConfig, { type PackOverview } from '../apps/AgentPluginsConfig';
import SourceLink, { githubUrl } from './SourceLink';
import AppAssistantAccess from '../apps/AppAssistantAccess';
import AssistantList from './AssistantList';
import { AddToAssistant, AssistantLink, BindingContext, connectionBinding, Impact } from './assistantBindings';
import { useContext, useEffect, useState, type ReactNode } from 'react';
import { Info, SlidersHorizontal } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Dialog, DialogTrigger, CompactDialogContent, CompactDialogHeader } from '@/components/ui/dialog';
import ConfirmDialog from '../../ConfirmDialog';
import AppIcon from '../apps/AppIcon';
import AppStatusBadge from '../apps/AppStatusBadge';
import { useAppDetail, type AppDetailProps } from '../apps/AppDetailSheet';
import CapabilityDetail, { ManageItem, ManageNote, type DetailBlock } from './CapabilityDetail';

/**
 * 桌面能力页里的应用详情：状态和动作全部来自 useAppDetail（与移动端 Sheet 共用），
 * 这里只负责按设计稿 §4.5 的区块和右栏重新排布。
 */
export default function AppCapabilityDetail(props: AppDetailProps) {
    const d = useAppDetail(props, { toolDialog: true });
    const ctx = useContext(BindingContext);
    const [confirmDisconnect, setConfirmDisconnect] = useState(false);
    const { server, connection, app, tab, setTab } = d;

    // 「去授权」在 Sheet 里切到授权标签页；桌面没有标签页，改为滚到「使用情况」区块。
    useEffect(() => {
        if (tab !== 'access') return;
        document.querySelector('[data-block="usage"]')?.scrollIntoView({ behavior: 'smooth', block: 'start' });
        setTab('overview');
    }, [tab, setTab]);

    if (d.connectView) return <>{d.connectViewContent}{d.refreshDialog}</>;

    const removed = !server && !app && !d.pluginOverview;
    const hasIntro = !!(d.descriptionNode || d.builtinNote || d.unsupportedNotice || d.endpoints);
    const intro = removed
        ? <p className="flex items-center gap-2 text-sm text-muted-foreground"><Info className="h-4 w-4" />连接配置已移除。</p>
        : hasIntro && <div className="space-y-4">{d.descriptionNode}{d.builtinNote}{d.unsupportedNotice}{d.endpoints}{d.localActions}</div>;

    const enabled = server && ctx?.data.usage?.servers[server.id];
    const access = server?.is_builtin && ctx && !ctx.targetId
        ? <AssistantList title="查看助手" note="以下助手在普通聊天中显式启用了此工具。动态加载的助手也可能按需调用，管家模式沿用全局设置。"
            rows={(enabled ?? []).map(id => ({ id, name: ctx.assistants.find(row => row.id === id)?.name ?? "助手 #" + id }))}>
            {row => <div key={row.id} className="flex px-4 py-3 text-sm"><AssistantLink {...row} /></div>}
        </AssistantList> : d.accessContent;
    const binding = ctx && connectionBinding(ctx.data, server?.id, d.pluginSource);
    const actions = ctx?.target && binding
        ? <><AddToAssistant binding={binding} />{d.primaryAction}</> : d.primaryAction;
    const usage = (d.connectionsList || access) && <div className="space-y-6">{d.connectionsList}{access}</div>;

    const settings = server && <div className="space-y-4">
        <div className="flex flex-wrap items-center gap-3">
            <Dialog key={server.id}>
                <DialogTrigger asChild>
                    <Button size="sm" variant="outline"><SlidersHorizontal />工具设置</Button>
                </DialogTrigger>
                <CompactDialogContent className="h-[min(44rem,86dvh)] sm:max-w-3xl [&_button:enabled]:cursor-pointer">
                    <CompactDialogHeader title="工具设置" subtitle={d.title} description="查看工具和参数，调整启用与自动运行设置。" />
                    {d.toolsContent}
                </CompactDialogContent>
            </Dialog>
            <span className="text-xs text-muted-foreground">{d.summary?.known
                ? `已启用 ${d.summary.enabled} / ${d.summary.total} 个工具`
                : '工具尚未检测，可在工具设置中刷新'}</span>
        </div>
        {d.connectionSettings}
    </div>;

    const blocks: DetailBlock[] = [
        { id: 'intro', title: '简介', content: intro },
        { id: 'usage', title: '使用情况', content: usage },
        { id: 'settings', title: '设置', content: settings },
        { id: 'related', title: '相关', content: !ctx?.targetId && d.relatedSkills },
    ];

    const info: [string, ReactNode][] = [
        ...(d.status ? [['状态', <AppStatusBadge status={d.status} />] as [string, ReactNode]] : []),
        ...(app ? d.appInfo(app) : server ? d.serverInfo(server) : []),
    ];

    const canDisconnect = !!connection && connection.status !== 'disconnected';
    const plain = d.menuActions.filter(action => !action.danger);
    const danger = d.menuActions.filter(action => action.danger);
    const items = [
        ...plain.map(action => <ManageItem key={action.key} disabled={action.disabled} onClick={action.onSelect}>{action.label}</ManageItem>),
        ...(canDisconnect ? [<ManageItem key="disconnect" danger disabled={!!d.busy} onClick={() => setConfirmDisconnect(true)}>断开连接</ManageItem>] : []),
        ...danger.map(action => <ManageItem key={action.key} danger disabled={action.disabled} onClick={action.onSelect}>{action.label}</ManageItem>),
    ];

    const icon = <AppIcon size="xl" catalogId={app?.id ?? d.pluginSource?.path} builtinCommand={server?.is_builtin ? server.command : undefined}
        icon={props.apps.find(entry => entry.id === app?.id)?.icon ?? app?.icon} official={d.official} />;

    const renderDetail = (pack?: PackOverview) => {
        const standalone = pack && !app && !server;
        const preview = pack?.preview;
        const rows = [...info];
        if (standalone) {
            rows.push(['类型', '能力包']);
            if (preview) {
                rows.push(['状态', pack.installed ? '已安装' : '未安装'], ['发布者', preview.publisher || preview.source.repo]);
                if (preview.version) rows.push(['版本', preview.version]);
                if (preview.servers.length) rows.push(['工具', '连接后检测实际可用工具']);
            }
        } else if (pack?.installed) {
            rows.push(['配套技能', `已安装 ${pack.installed.preview.version}`]);
        }
        const source = preview?.source ?? d.pluginSource;
        if (source) {
            const url = githubUrl(source.repo, preview?.revision ?? source.git_ref, source.path);
            rows.push(['来源', <SourceLink url={url}>{source.repo}</SourceLink>]);
        }
        const detailBlocks: DetailBlock[] = pack?.settings
            ? [{ id: 'settings', title: '设置', content: pack.settings }]
            : [...blocks, { id: 'includes', content: pack?.contents }];
        if (standalone && pack.installed && !pack.settings && !pack.installed.preview.servers.length && !ctx?.targetId) {
            detailBlocks.unshift({ id: 'usage', title: '使用情况', content: <AppAssistantAccess pluginKey={pack.installed.preview.key} /> });
        }
        const maintenance = pack?.manage;
        const management = standalone && !maintenance ? null : <>
            {d.testConnection && <ManageItem disabled={!!d.busy} onClick={d.testConnection}>
                {d.busy === '正在测试连接…' ? d.busy : '测试连接'}
            </ManageItem>}
            {maintenance && <ManageItem disabled={maintenance.busy} onClick={maintenance.check}>检查能力包更新</ManageItem>}
            {maintenance?.update && <ManageItem disabled={maintenance.busy || preview?.locally_modified} onClick={maintenance.update}>更新能力包</ManageItem>}
            {!standalone && items}
            {maintenance && <ManageItem danger disabled={maintenance.busy} onClick={maintenance.uninstall}>卸载应用</ManageItem>}
            {!maintenance && !items.length && !d.testConnection && <ManageNote>
                {server?.is_builtin ? '内置，不需要管理' : !server ? '连接后可以在这里重新配置、断开和删除' : '没有可用的管理操作'}
            </ManageNote>}
        </>;
        return <CapabilityDetail icon={icon} name={d.title} meta={standalone ? '能力包' : d.subtitle}
            tagline={standalone ? pack.description || d.official?.description : undefined}
            actions={pack?.actions ? <>{actions}{pack.actions}</> : actions}
            notice={<>{d.notice}{pack?.notice}</>} onBack={d.close} blocks={detailBlocks} info={rows}
            manage={management} />;
    };
    return <>
        {d.pluginProps
            ? <AgentPluginsConfig key={JSON.stringify(d.pluginSource)} {...d.pluginProps} renderOverview={renderDetail} />
            : renderDetail()}
        <ConfirmDialog isOpen={confirmDisconnect} title="断开连接" confirmText={d.disconnectDescription} confirmLabel="断开连接" busy={!!d.busy}
            onCancel={() => setConfirmDisconnect(false)}
            onConfirm={() => { setConfirmDisconnect(false); if (connection) void d.disconnect(connection.server_id); }}>
            {connection && <Impact servers={[connection.server_id]} />}
        </ConfirmDialog>
        {d.renameDialog}
        {d.removeDialog}
        {d.refreshDialog}
    </>;
}
