import { Check, ChevronRight, Loader2, Plus, ShieldCheck } from 'lucide-react';
import type { LoadedPlugin } from '@/services/PluginRuntime';
import AppStatusBadge from '../apps/AppStatusBadge';
import CatalogCard, { CatalogTag } from '../catalog/CatalogCard';
import { CatalogRowAction, MobileCatalogRow } from '../catalog/MobileCatalog';
import PluginPreview, { pluginTypeIcon } from './PluginPreview';
import { pluginCardAction, pluginDisplayStatus, pluginTypeLabel, type PluginEntry, type PluginInstallState } from './pluginCatalog';

/** 「官方」标记：只给官方目录条目和后端核对过的官方安装。 */
export function OfficialBadge({ large = false }: { large?: boolean }) {
    return <span title="AIPP 官方发布，安装包已校验" className={`inline-flex shrink-0 items-center gap-0.5 rounded border border-foreground/20 px-1.5 font-medium text-foreground ${large ? 'h-5 text-[11px]' : 'h-[18px] text-[10.5px]'}`}>
        <ShieldCheck className={large ? 'h-3 w-3' : 'h-[11px] w-[11px]'} strokeWidth={2.2} />官方
    </span>;
}

export function PluginTypeIcon({ type, size = 'xs' }: { type: string; size?: 'xs' | 'sm' | 'lg' }) {
    const Icon = pluginTypeIcon(type);
    const box = size === 'xs' ? 'h-6 w-6 rounded-md' : size === 'sm' ? 'h-9 w-9 rounded-lg' : 'h-14 w-14 rounded-2xl';
    const glyph = size === 'xs' ? 'h-3.5 w-3.5' : size === 'sm' ? 'h-4 w-4' : 'h-6 w-6';
    return <span className={`grid shrink-0 place-items-center border bg-muted/40 text-muted-foreground ${box}`}><Icon className={glyph} /></span>;
}

export default function PluginCard({ entry, install, loaded, mobile, onOpen, onInstall, canQuickInstall }: {
    entry: PluginEntry; install?: PluginInstallState; loaded?: LoadedPlugin; mobile: boolean; onOpen: () => void;
    onInstall: () => void; canQuickInstall: boolean;
}) {
    const status = pluginDisplayStatus(entry, { install, loaded, mobile });
    if (mobile) {
        let action = <CatalogRowAction icon={ChevronRight} label={`查看 ${entry.name}`} onClick={onOpen} />;
        if (install?.status === 'installing') {
            action = <CatalogRowAction icon={Loader2} label={`正在安装 ${entry.name}`} busy onClick={onOpen} />;
        } else if (!status.attention && entry.installed?.isInstalled) {
            action = <CatalogRowAction icon={Check} label={`管理 ${entry.name}`} onClick={onOpen} />;
        } else if (!status.attention && !entry.installed && entry.official?.source) {
            action = <CatalogRowAction icon={Plus} label={`安装 ${entry.name}`} disabled={!canQuickInstall} onClick={onInstall} />;
        }
        return <MobileCatalogRow name={entry.name} icon={<PluginTypeIcon type={entry.primaryType} size="sm" />} onOpen={onOpen}
            description={status.attention || install || entry.installed?.mobileUnavailableReason ? status.label : entry.description} trailing={action} />;
    }
    return <CatalogCard compactHeader descriptionLines={1} onClick={onOpen}
        media={<PluginPreview entry={entry} />}
        icon={<PluginTypeIcon type={entry.primaryType} />}
        name={entry.name}
        badges={<>{entry.verifiedOfficial && <OfficialBadge />}{entry.official?.isExperimental && <CatalogTag>实验</CatalogTag>}</>}
        trailing={<span className="shrink-0 text-xs text-muted-foreground">{pluginTypeLabel(entry.primaryType)}</span>}
        description={entry.description || '暂无描述'}
        status={<AppStatusBadge status={status} />}
        action={pluginCardAction(entry, status)} />;
}
