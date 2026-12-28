import { useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Blocks, Check } from 'lucide-react';
import { Button } from '@/components/ui/button';
import type { OfficialSkill, ScannedSkill } from '@/data/Skill';
import { useDataRefresh } from '@/hooks/useDataRefresh';

export default function AppRelatedSkills({ ids, serverId }: { ids: string[]; serverId?: number }) {
    const [catalog, setCatalog] = useState<OfficialSkill[]>();
    const [installed, setInstalled] = useState(new Set<string>());
    const [error, setError] = useState('');
    const [installError, setInstallError] = useState('');
    const [busy, setBusy] = useState(false);
    const refresh = useDataRefresh({
        identity: ids.join('\n'),
        events: ['skills-registry-changed'],
        initial: true,
        refresh: async isCurrent => {
            const [entries, local] = await Promise.all([
                catalog ?? invoke<OfficialSkill[]>('fetch_official_skills', { useProxy: false }),
                invoke<ScannedSkill[]>('list_skills'),
            ]);
            if (isCurrent()) {
                setCatalog(entries);
                setInstalled(new Set(local.filter(s => s.exists).map(s => s.identifier)));
                setError('');
            }
        },
        onError: e => setError(String(e)),
    });

    const repair = async () => {
        if (busy || serverId === undefined) return;
        setBusy(true);
        setInstallError('');
        try {
            await invoke('install_app_skills', { serverId });
        } catch (e) {
            setInstallError(String(e));
        } finally {
            setBusy(false);
            refresh();
        }
    };

    const rows = ids.map(id => {
        const skill = catalog?.find(item => item.id === id);
        const dirs = skill?.dirs ?? [];
        const ready = dirs.length > 0 && dirs.every(dir => installed.has('agents:' + dir.to));
        return { id, skill, ready };
    });
    const missing = rows.some(row => !row.ready);
    return <section className="space-y-3">
        <h4 className="text-sm font-medium">配套技能 <span className="font-normal text-muted-foreground">{ids.length}</span></h4>
        {error ? <div role="alert" className="text-sm text-destructive">
            读取配套技能失败：{error}
            <Button size="sm" variant="link" className="h-11" onClick={refresh}>重试</Button>
        </div> : !catalog ? <div className="h-14 animate-pulse rounded-lg bg-muted" aria-label="正在查询技能目录" /> : <>
            <div className="divide-y rounded-lg border">
                {rows.map(({ id, skill, ready }) => <div key={id} className="flex items-start gap-3 px-4 py-3">
                    <Blocks className="mt-0.5 h-4 w-4 shrink-0 text-muted-foreground" />
                    <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
                            <p className="break-words text-sm font-medium">{skill?.name ?? id}</p>
                            {ready && <span className="inline-flex items-center gap-1 text-xs text-muted-foreground"><Check className="size-3.5" />已安装</span>}
                            {!ready && skill && <span className="text-xs text-muted-foreground">{serverId === undefined ? '随应用安装' : '待补装'}</span>}
                        </div>
                        <p className="mt-0.5 text-xs leading-5 text-muted-foreground">{skill?.description ?? '技能目录中缺少此项，请刷新目录。'}</p>
                    </div>
                </div>)}
            </div>
            {installError && <p role="alert" className="whitespace-pre-wrap break-words text-sm text-destructive">{installError}</p>}
            {serverId !== undefined && (missing || installError) && <Button size="sm" variant="outline" className="h-11" disabled={busy} onClick={() => void repair()}>
                {busy ? '正在安装配套技能…' : installError ? '重试安装技能' : '补装配套技能'}
            </Button>}
        </>}
    </section>;
}
