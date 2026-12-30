import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { FolderPicker } from "../FolderPicker";
import { agentDirectories, openCodeDirectories, saveOpenCodeDirectories } from "../agentDirectories";

const fields = agentDirectories("opencode");

export function OpenCodeDirectories({ providerId, saved }: {
    providerId: number;
    saved: Record<string, string>;
}) {
    const [draft, setDraft] = useState<Record<string, string>>();
    const [busy, setBusy] = useState(false);
    const [error, setError] = useState("");
    const values = draft ?? saved;
    const dirty = fields.some(({ key }) => (values[key] ?? "") !== (saved[key] ?? ""));
    useEffect(() => {
        if (draft && !dirty) setDraft(undefined);
    }, [draft, dirty]);

    const save = async () => {
        setBusy(true);
        setError("");
        try {
            await saveOpenCodeDirectories(providerId, values);
            // The provider change event reloads the saved snapshot. Never
            // publish a partial draft to the live detection hooks.
            setDraft(openCodeDirectories(values));
        } catch (cause) {
            setError("目录未保存，仍使用原来的整组配置。" + String(cause));
        } finally {
            setBusy(false);
        }
    };
    const render = ({ key, config }: typeof fields[number]) => (
        <div key={key} className="space-y-1">
            <div className="text-xs text-muted-foreground">{config.label}</div>
            <FolderPicker value={values[key] ?? ""} placeholder={config.placeholder} disabled={busy}
                onChange={path => {
                    setError("");
                    setDraft({ ...values, [key]: path });
                }} />
        </div>
    );
    return <div className="space-y-3">
        {fields.slice(0, 2).map(render)}
        <p className="text-xs text-muted-foreground">选择 opencode 文件夹的上级目录。凭据和会话保存在数据根目录下。</p>
        <details>
            <summary className="cursor-pointer text-xs">缓存与状态目录</summary>
            <div className="mt-2 space-y-2">{fields.slice(2).map(render)}</div>
        </details>
        {error && <p role="alert" className="break-all text-xs text-destructive">{error}</p>}
        {(dirty || busy) && <div className="flex items-center gap-2">
            <Button type="button" size="sm" disabled={busy} onClick={save}>{busy ? "正在保存…" : "保存目录"}</Button>
            <Button type="button" size="sm" variant="ghost" disabled={busy}
                onClick={() => { setDraft(undefined); setError(""); }}>取消</Button>
            <span className="text-xs text-muted-foreground">保存后四个目录一起生效</span>
        </div>}
    </div>;
}
