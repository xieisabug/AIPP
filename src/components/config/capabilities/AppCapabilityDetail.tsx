import { useEffect, useState, type ReactNode } from 'react';
import { ChevronDown, ChevronRight, Info } from 'lucide-react';
import ConfirmDialog from '../../ConfirmDialog';
import AppIcon from '../apps/AppIcon';
import AppStatusBadge from '../apps/AppStatusBadge';
import AppAssistantAccess from '../apps/AppAssistantAccess';
import { useAppDetail, type AppDetailProps } from '../apps/AppDetailSheet';
import CapabilityDetail, { ManageItem, ManageNote, type DetailBlock } from './CapabilityDetail';

/**
 * 桌面能力页里的应用详情：状态和动作全部来自 useAppDetail（与移动端 Sheet 共用），
 * 这里只负责按设计稿 §4.5 的区块和右栏重新排布。
 */
export default function AppCapabilityDetail(props: AppDetailProps) {
    const d = useAppDetail(props);
    const [toolsOpen, setToolsOpen] = useState(false);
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
        : hasIntro && <div className="space-y-4">{d.descriptionNode}{d.builtinNote}{d.unsupportedNotice}{d.endpoints}</div>;

    const access = server && !server.is_builtin && <AppAssistantAccess serverId={server.id} />;
    const usage = (d.connectionsList || access) && <div className="space-y-6">{d.connectionsList}{access}</div>;

    const toolsLabel = d.summary?.known ? `工具 ${d.summary.enabled} / ${d.summary.total} 个已启用` : '工具尚未检测，验证连接后显示';
    const settings = server && <div className="space-y-4">
        <div className="rounded-lg border">
            <button type="button" className="flex w-full items-center gap-2 px-4 py-3 text-left text-sm transition-colors hover:bg-muted/40"
                aria-expanded={toolsOpen} onClick={() => setToolsOpen(open => !open)}>
                <span className="min-w-0 flex-1 truncate">{toolsLabel}</span>
                {toolsOpen ? <ChevronDown className="h-4 w-4 text-muted-foreground" /> : <ChevronRight className="h-4 w-4 text-muted-foreground" />}
            </button>
            {toolsOpen && <div className="border-t p-4">{d.toolsContent}</div>}
        </div>
        {d.connectionSettings}
    </div>;

    const blocks: DetailBlock[] = [
        { id: 'intro', title: '简介', content: intro },
        { id: 'includes', title: '包含', content: d.includesContent },
        { id: 'usage', title: '使用情况', content: usage },
        { id: 'settings', title: '设置', content: settings },
        { id: 'related', title: '相关', content: d.relatedSkills },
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
    const manage = items.length ? items
        : <ManageNote>{server?.is_builtin ? '内置，不需要管理' : !server ? '连接后可以在这里重新配置、断开和删除' : '没有可用的管理操作'}</ManageNote>;

    const icon = <AppIcon size="xl" builtinCommand={server?.is_builtin ? server.command : undefined}
        icon={props.apps.find(entry => entry.id === app?.id)?.icon ?? app?.icon} official={d.official} />;

    return <>
        <CapabilityDetail icon={icon} name={d.title} meta={d.subtitle} actions={d.primaryAction} notice={d.notice}
            onBack={d.close} blocks={blocks} info={info} manage={manage} />
        <ConfirmDialog isOpen={confirmDisconnect} title="断开连接" confirmText={d.disconnectDescription} confirmLabel="断开连接" busy={!!d.busy}
            onCancel={() => setConfirmDisconnect(false)}
            onConfirm={() => { setConfirmDisconnect(false); if (connection) void d.disconnect(connection.server_id); }} />
        {d.removeDialog}
        {d.refreshDialog}
    </>;
}
