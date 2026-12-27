import { invoke } from "@tauri-apps/api/core";
import { useState } from "react";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import { Dialog, DialogContent, DialogDescription, DialogTitle, DialogTrigger } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";

type InputModel = {
    id: number;
    providerId: number;
    provider: string;
    name: string;
    code: string;
    audio: boolean;
    vision: boolean;
    transcription: boolean;
};

export default function ModelInputSettings() {
    const [open, setOpen] = useState(false);
    const [models, setModels] = useState<InputModel[]>();
    const [search, setSearch] = useState("");
    const [busy, setBusy] = useState(false);
    const [error, setError] = useState("");
    const refresh = useDataRefresh({
        events: open ? ["llm_provider_changed"] : [],
        initial: open,
        paused: !open || busy,
        refresh: async isCurrent => {
            const rows = await invoke<InputModel[]>("cua_model_inputs");
            if (isCurrent()) {
                setModels(rows);
                setError("");
            }
        },
        onError: () => setError("读取模型失败"),
    });

    async function toggle(row: InputModel, kind: "audio" | "vision", enabled: boolean) {
        if (busy) return;
        setBusy(true);
        setError("");
        try {
            await invoke("cua_set_model_input", {
                id: row.id, providerId: row.providerId, code: row.code, kind, enabled,
            });
            setModels(list => list?.map(m => m.id === row.id ? {...m, [kind]: enabled} : m));
        } catch (e) {
            setError("更改未保存。" + String(e));
        } finally {
            setBusy(false);
        }
    }

    const filtered = models?.filter(m =>
        [m.provider, m.name, m.code].join(" ").toLowerCase().includes(search.trim().toLowerCase()));
    return <Dialog open={open} onOpenChange={value => {
        if (busy) return;
        if (value) {
            setModels(undefined);
            setError("");
        } else {
            setSearch("");
        }
        setOpen(value);
    }}>
        <DialogTrigger asChild>
            <button type="button" className="mr-4 text-xs text-primary underline underline-offset-2">管理模型输入能力</button>
        </DialogTrigger>
        <DialogContent className="sm:max-w-xl">
            <DialogTitle>模型输入能力</DialogTitle>
            <DialogDescription>
                按提供商和完整型号自动识别。手动修改立即保存，优先于自动识别。请只开启接口实际支持的输入类型。
            </DialogDescription>
            <Input aria-label="搜索模型" placeholder="搜索提供商、模型名称或 ID" value={search}
                onChange={e => setSearch(e.target.value)} />
            {error && <div role="alert" className="text-sm text-destructive">
                {error} <button type="button" className="underline" onClick={refresh}>刷新</button>
            </div>}
            {!models && !error && <p role="status">正在读取模型…</p>}
            {filtered?.length === 0 && <p className="text-sm text-muted-foreground">
                {search ? "未找到匹配的型号" : "请先到模型提供商中添加并启用模型"}
            </p>}
            {!!filtered?.length && <div className="max-h-[48vh] overflow-y-auto divide-y pr-2">
                {filtered.map(row => <div key={row.id} className="flex items-center gap-4 py-3">
                    <div className="min-w-0 flex-1">
                        <div className="truncate text-sm font-medium" title={row.name}>{row.name}</div>
                        <div className="break-all text-xs text-muted-foreground">{row.provider} · {row.code}</div>
                    </div>
                    {row.transcription ? <span className="text-xs text-muted-foreground">专用语音转写</span> :
                    (["audio", "vision"] as const).map(kind => {
                        const label = kind === "vision" ? "视觉输入" : "音频输入";
                        return <label key={kind} className="flex shrink-0 flex-col items-center gap-1 text-xs">
                            {label}
                            <Switch aria-label={[row.provider, row.code, label].join(" ")}
                                checked={row[kind]} disabled={busy}
                                onCheckedChange={checked => void toggle(row, kind, checked)} />
                        </label>;
                    })}
                </div>)}
            </div>}
        </DialogContent>
    </Dialog>;
}
