import { useId, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Button } from '@/components/ui/button';
import { CompactDialogContent, CompactDialogFooter, CompactDialogHeader, Dialog } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import type { AppConnection } from '@/data/ConnectedApp';
import { connectionIdentity } from './connectionNames';

export default function RenameConnectionDialog({ connection, name, onClose, onSaved }: {
    connection: AppConnection;
    name: string;
    onClose: () => void;
    onSaved: () => Promise<void>;
}) {
    const id = useId();
    const { app, alias } = connectionIdentity(connection);
    const [value, setValue] = useState(alias);
    const [busy, setBusy] = useState(false);
    const [error, setError] = useState('');
    const prefix = app + ' · ';
    const trimmed = value.trim();
    const label = trimmed.startsWith(prefix) ? trimmed.slice(prefix.length).trim() : trimmed;
    const save = async () => {
        if (!label || busy) return;
        setBusy(true);
        setError('');
        try {
            await invoke('rename_app_connection', { serverId: connection.server_id, appId: connection.app_id, label });
            await onSaved();
            onClose();
        } catch (e) {
            setError(String(e));
            setBusy(false);
        }
    };
    return <Dialog open onOpenChange={open => { if (!open && !busy) onClose(); }}>
        <CompactDialogContent className="sm:max-w-md">
            <CompactDialogHeader title="重命名连接" subtitle={name} closeDisabled={busy} description="更改连接名称，无需重新授权。" />
            <form onSubmit={event => { event.preventDefault(); void save(); }}>
                <div className="space-y-2 px-4 py-4 sm:px-5">
                    <Label htmlFor={id}>连接名称</Label>
                    <Input id={id} autoFocus required maxLength={80} value={value} disabled={busy}
                        placeholder="例如，工作账号" onChange={event => { setValue(event.target.value); setError(''); }} />
                    <p className="text-xs text-muted-foreground">只更改显示名称，无需重新授权。</p>
                    {error && <p role="alert" className="text-sm text-destructive">{error}</p>}
                </div>
                <CompactDialogFooter>
                    <Button type="button" variant="outline" size="sm" onClick={onClose} disabled={busy}>取消</Button>
                    <Button type="submit" size="sm" disabled={busy || !label || label === alias}>{busy ? '正在保存…' : '保存'}</Button>
                </CompactDialogFooter>
            </form>
        </CompactDialogContent>
    </Dialog>;
}
