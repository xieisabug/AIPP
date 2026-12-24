import AssistantList, { isOrdinaryAssistant } from '../capabilities/AssistantList';
import { AssistantLink, BindingContext } from '../capabilities/assistantBindings';
import { useContext, useEffect, useState } from 'react';
import { useDataRefresh } from '@/hooks/useDataRefresh';
import { invoke } from '@tauri-apps/api/core';
import { Switch } from '@/components/ui/switch';

interface Row { id: number; name: string; enabled: boolean }

export default function AppAssistantAccess({ serverId, pluginKey, autoOpen }: { autoOpen?: boolean; serverId?: number; pluginKey?: string }) {
    const context = useContext(BindingContext);
    const [open, setOpen] = useState(false);
    useEffect(() => { if (autoOpen) setOpen(true); }, [autoOpen]);
    const [rows, setRows] = useState<Row[]>([]);
    const [error, setError] = useState('');
    const [loading, setLoading] = useState(true);
    const [busy, setBusy] = useState<number>();
    useDataRefresh({
        events: ['assistant_order_changed', 'assistant_list_changed'],
        identity: JSON.stringify([serverId, pluginKey, serverId && context?.data.usage?.servers[serverId]]),
        initial: true,
        paused: busy !== undefined,
        onInvalidate: fromEvent => { if (!fromEvent) setLoading(true); },
        refresh: async isCurrent => {
            const result = pluginKey
                ? await invoke<Row[]>('get_agent_plugin_assistants', { key: pluginKey, serverId: serverId ?? null })
                : await invoke<Row[]>('get_app_assistant_access', { serverId });
            if (!isCurrent()) return;
            setRows(result.filter(isOrdinaryAssistant).sort((a, b) => Number(b.enabled) - Number(a.enabled)));
            setError('');
            setLoading(false);
        },
        onError: error => { setError(String(error)); setLoading(false); },
    });

    const toggle = async (id: number, enabled: boolean) => {
        setBusy(id); setError('');
        try {
            if (pluginKey) await invoke('set_agent_plugin_assistant', { key: pluginKey, serverId: serverId ?? null, assistantId: id, enabled });
            else await invoke('update_assistant_mcp_config', { assistantId: id, mcpServerId: serverId, isEnabled: enabled });
            void context?.data.reload();
            setRows(old => old.map(row => row.id === id ? { ...row, enabled } : row));
        } catch (e) { setError(String(e)); }
        finally { setBusy(undefined); }
    };
    const target = serverId ? '此连接' : '此能力包';
    const allowed = rows.filter(row => row.enabled).length;
    const paired = pluginKey ? '开启时会同时授权配套技能及读取技能所需的 load_skill。' : '';
    return <AssistantList key={serverId ?? pluginKey} open={open} onOpenChange={setOpen}
        rows={rows} loading={loading} error={error} busy={busy !== undefined}
        note={`允许助手在普通聊天中使用${target}，开关立即生效。管家模式沿用全局设置。${paired}具体工具开关和执行审核沿用助手现有设置。`}
        count={loading ? undefined : `已允许 ${allowed} / ${rows.length}`}>
        {row => <div key={row.id} className="flex items-center gap-3 px-4 py-2 text-sm">
            <span aria-hidden className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full bg-muted text-xs text-muted-foreground">{row.name.slice(0, 1)}</span>
            <AssistantLink {...row} />
            <Switch aria-label={`允许 ${row.name} 使用${target}`} checked={row.enabled} disabled={busy !== undefined} onCheckedChange={enabled => void toggle(row.id, enabled)} />
        </div>}
    </AssistantList>;
}
