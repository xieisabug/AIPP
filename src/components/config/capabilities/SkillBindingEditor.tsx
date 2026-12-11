import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";

export interface AssistantBinding { id: number; name: string; enabled: boolean }

/**
 * 技能详情「使用情况」区块和安装后的绑定步骤共用：勾选给哪些助手用。
 * 一组标识（例如一个技能库装出的多个技能）只有全部启用才算已绑定。
 */
export default function SkillBindingEditor({ identifiers, onSaved, onLoaded }: {
    identifiers: string[];
    onSaved?: (assistantIds: number[]) => void;
    /** 读到当前绑定后回调，供详情页统计「N 个助手在用」。 */
    onLoaded?: (rows: AssistantBinding[]) => void;
}) {
    const key = identifiers.join("\n");
    const [rows, setRows] = useState<AssistantBinding[]>();
    const [selected, setSelected] = useState<Set<number>>(new Set());
    const [error, setError] = useState("");
    const [saving, setSaving] = useState(false);

    useEffect(() => {
        let alive = true;
        setRows(undefined); setError("");
        invoke<AssistantBinding[]>("get_skill_bindings", { identifiers: key.split("\n") })
            .then((result) => {
                if (!alive) return;
                setRows(result);
                setSelected(new Set(result.filter((row) => row.enabled).map((row) => row.id)));
                onLoaded?.(result);
            })
            .catch((e) => { if (alive) setError(String(e)); });
        return () => { alive = false; };
        // onLoaded is a notification; re-reading on every parent render is not wanted.
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [key]);

    const dirty = useMemo(() => !!rows && rows.some((row) => row.enabled !== selected.has(row.id)), [rows, selected]);

    const toggle = (id: number, checked: boolean) => setSelected((old) => {
        const next = new Set(old);
        if (checked) next.add(id); else next.delete(id);
        return next;
    });

    const save = async () => {
        if (!rows) return;
        const assistantIds = rows.filter((row) => selected.has(row.id)).map((row) => row.id);
        setSaving(true); setError("");
        try {
            await invoke("set_skill_bindings", { identifiers, assistantIds });
            const next = rows.map((row) => ({ ...row, enabled: selected.has(row.id) }));
            setRows(next);
            onLoaded?.(next);
            onSaved?.(assistantIds);
            toast.success(assistantIds.length ? `已给 ${assistantIds.length} 个助手使用` : "已取消所有助手的使用");
        } catch (e) {
            setError(String(e));
        } finally {
            setSaving(false);
        }
    };

    return (
        <div className="space-y-3">
            <p className="text-xs leading-5 text-muted-foreground">总管家和管家模式下的助手自动拥有全部技能，不需要在这里勾选。</p>
            {error && <p role="alert" className="rounded-lg border border-destructive/30 px-3 py-2 text-sm text-destructive">{error}</p>}
            {!rows && !error && <div aria-label="正在读取助手" className="space-y-2">{[0, 1].map((i) => <div key={i} className="h-10 animate-pulse rounded-lg bg-muted" />)}</div>}
            {rows && !rows.length && <p className="rounded-lg border border-dashed p-4 text-center text-sm text-muted-foreground">还没有助手。</p>}
            {rows && rows.length > 0 && (
                <div className="divide-y rounded-lg border">
                    {rows.map((row) => (
                        <label key={row.id} className="flex cursor-pointer items-center gap-3 px-4 py-2.5 text-sm">
                            <Checkbox checked={selected.has(row.id)} disabled={saving} aria-label={`给 ${row.name} 使用`}
                                onCheckedChange={(checked) => toggle(row.id, checked === true)} />
                            <span className="min-w-0 flex-1 truncate">{row.name}</span>
                        </label>
                    ))}
                </div>
            )}
            {rows && rows.length > 0 && (
                <div className="flex items-center justify-end gap-2">
                    <span className="text-xs text-muted-foreground">已选 {selected.size} / {rows.length}</span>
                    <Button size="sm" disabled={!dirty || saving} onClick={() => void save()}>{saving ? "正在保存…" : "保存"}</Button>
                </div>
            )}
        </div>
    );
}
