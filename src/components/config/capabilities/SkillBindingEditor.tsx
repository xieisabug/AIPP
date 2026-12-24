import AssistantList, { isOrdinaryAssistant } from "./AssistantList";
import { AssistantLink, BindingContext } from "./assistantBindings";
import { useContext, useEffect, useMemo, useState } from "react";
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
    const ctx = useContext(BindingContext);
    const key = identifiers.join("\n");
    const [rows, setRows] = useState<AssistantBinding[]>();
    const [open, setOpen] = useState(false);
    const ordinary = rows?.filter(isOrdinaryAssistant) ?? [];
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
                onLoaded?.(result.filter(isOrdinaryAssistant));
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

    const count = ordinary.filter(row => selected.has(row.id)).length;
    const changeOpen = (next: boolean) => {
        setOpen(next);
        if (!next && rows) {
            setSelected(new Set(rows.filter(row => row.enabled).map(row => row.id)));
            setError("");
        }
    };

    const save = async () => {
        if (!rows) return;
        const assistantIds = rows.filter((row) => selected.has(row.id)).map((row) => row.id);
        setSaving(true); setError("");
        try {
            await invoke("set_skill_bindings", { identifiers, assistantIds });
            const next = rows.map((row) => ({ ...row, enabled: selected.has(row.id) }));
            setRows(next);
            setOpen(false);
            onLoaded?.(next.filter(isOrdinaryAssistant));
            onSaved?.(assistantIds);
            void ctx?.data.reload();
            toast.success(count ? `已给 ${count} 个助手使用` : "已取消所有助手的使用");
        } catch (e) {
            setError(String(e));
        } finally {
            setSaving(false);
        }
    };

    return <AssistantList key={key} open={open} busy={saving} onOpenChange={changeOpen}
        rows={ordinary.sort((a, b) => Number(b.enabled) - Number(a.enabled))}
        note="勾选可以在普通聊天中使用此技能的助手，保存后生效。管家模式自动使用全部技能。"
        count={rows ? `已选 ${count} / ${ordinary.length}` : undefined}
        loading={!rows && !error} error={error}
        footer={ordinary.length > 0 && <Button size="sm" disabled={!dirty || saving}
            onClick={() => void save()}>{saving ? "正在保存…" : "保存"}</Button>}>
        {row => <div key={row.id} className="flex items-center gap-3 px-4 py-3 text-sm">
            <Checkbox checked={selected.has(row.id)} disabled={saving} aria-label={`给 ${row.name} 使用`}
                onCheckedChange={(checked) => toggle(row.id, checked === true)} />
            <AssistantLink {...row} />
        </div>}
    </AssistantList>;
}
