import { OptionSelect } from "@/components/ui/OptionSelect";
import { useEffect, useId, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Database } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { useArtifactStorage, type StorageBinding, type StorageTarget } from "@/hooks/useArtifactStorage";

interface Choice { id: string; title: string }
export function ArtifactStorageSetting({ target, legacyId }: { target: StorageTarget; legacyId?: string }) {
    const state = useArtifactStorage(target);
    const id = useId();
    const [editing, setEditing] = useState(false);
    const [choices, setChoices] = useState<Choice[]>([]);
    const [choice, setChoice] = useState("");
    const [loading, setLoading] = useState(false);
    const [saving, setSaving] = useState(false);
    const [error, setError] = useState("");
    const [applied, setApplied] = useState<StorageBinding>();
    useEffect(() => setApplied(undefined), [state.binding]);
    const binding = applied ?? state?.binding;
    const current = binding?.db_id ?? null;
    const isPrivate = !!current && current === binding?.private_id;
    const currentName = isPrivate ? "此工具的专用库" : binding?.title || current;
    useEffect(() => {
        if (!editing) return;
        let active = true;
        setLoading(true);
        invoke<Choice[]>("artifact_storage_choices")
            .then(rows => { if (active) setChoices(rows); })
            .catch(e => { if (active) setError(String(e)); })
            .finally(() => { if (active) setLoading(false); });
        return () => { active = false; };
    }, [editing]);
    const apply = async () => {
        setSaving(true);
        setError("");
        try {
            const next = await invoke<StorageBinding>("set_artifact_storage", {
                target, existingId: choice || null, expectedId: current,
            });
            setApplied(next);
            setEditing(false);
        } catch (e) {
            setError(String(e));
        } finally {
            setSaving(false);
        }
    };
    return <div className="min-w-0 space-y-2">
        <div className="flex items-center gap-1.5 text-xs text-muted-foreground"><Database className="size-3.5" />数据库</div>
        <div className="flex items-center justify-between gap-3">
            <span className="break-all text-sm font-medium">{state?.error || (binding ? currentName || "未绑定" : "正在读取…")}</span>
            {state.error && <Button variant="outline" type="button" size="sm" onClick={state.retry}>重试</Button>}
            {binding && !binding.read_only && !editing && <Button size="sm" variant="outline" type="button" onClick={() => {
                setChoice(isPrivate ? "" : current || ""); setError(""); setEditing(true);
            }}>{current ? "更换" : "连接"}</Button>}
        </div>
        {isPrivate && !editing && <p className="text-xs text-muted-foreground">预览与收藏共用这份数据。</p>}
        {editing && <div className="space-y-2 border-t pt-3">
            <Label htmlFor={id} className="text-xs">选择数据库</Label>
            <OptionSelect id={id} value={choice} onValueChange={value => setChoice(value)} disabled={loading || saving}
                className="h-9 w-full rounded-md border border-input bg-background px-2 text-sm"
                options={[
                    { value: "", label: "此工具的专用库" },
                    ...choices.filter(row => row.id !== binding?.private_id).map(row => ({
                        value: row.id,
                        label: row.title + (choices.filter(other => other.title === row.title).length > 1 ? " · " + row.id : "") +
                            (row.id === legacyId ? "（此会话以前使用）" : ""),
                    })),
                ]}
            />
            <p className="text-xs text-muted-foreground">{loading ? "正在读取已有数据库…" :
                choice ? "应用后读写所选数据库，原库记录会保留。" : "应用后使用此工具的专用库。"}</p>
            {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
            <div className="flex justify-end gap-2">
                <Button type="button" variant="ghost" size="sm" disabled={saving} onClick={() => setEditing(false)}>取消</Button>
                <Button type="button" size="sm" disabled={saving || loading || (choice ? choice === current : isPrivate)} onClick={apply}>
                    {saving ? "正在应用…" : "应用更改"}
                </Button>
            </div>
        </div>}
    </div>;
}
