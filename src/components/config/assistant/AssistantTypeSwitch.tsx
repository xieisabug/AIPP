import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { ArrowRightLeft, LoaderCircle, Square } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { useFilteredModels } from "@/hooks/useFilteredModels";
import { getErrorMessage } from "@/utils/error";

interface Preview {
    provider_id: number | null;
    model_code: string;
    blockers: string[];
    can_stop: boolean;
    settings: [string, string][];
}

export function AssistantTypeSwitch({ assistantId, currentType, disabledReason }: {
    assistantId: number;
    currentType: number;
    disabledReason?: string;
}) {
    const [open, setOpen] = useState(false);
    const targetType = currentType === 4 ? 0 : 4;
    return <>
        <Button type="button" iconLabel="切换类型" variant="ghost" size="sm" disabled={!!disabledReason}
            title={disabledReason ?? (targetType === 4 ? "切换为智能体助手" : "切换为普通对话助手")}
            onClick={() => setOpen(true)}>
            <ArrowRightLeft className="h-4 w-4" />
        </Button>
        {open && <SwitchDialog assistantId={assistantId} targetType={targetType} close={() => setOpen(false)} />}
    </>;
}

function SwitchDialog({ assistantId, targetType, close }: { assistantId: number; targetType: number; close: () => void }) {
    const [preview, setPreview] = useState<Preview | null>(null);
    const [revision, setRevision] = useState(0);
    const [choice, setChoice] = useState<string | null>(null);
    const [error, setError] = useState("");
    const [saving, setSaving] = useState(false);
    const [stopping, setStopping] = useState(false);
    const [stopErrors, setStopErrors] = useState<string[]>([]);
    const [stopRequested, setStopRequested] = useState(false);
    const { models, loading, error: modelError, requestRefresh } = useFilteredModels(targetType);
    const targetName = targetType === 4 ? "智能体助手" : "普通对话助手";
    useEffect(() => {
        let active = true;
        setPreview(null);
        setError("");
        let timer: ReturnType<typeof setTimeout>;
        const check = async (attempt: number) => {
            try {
                const value = await invoke<Preview>("preview_assistant_type_switch", { assistantId, targetType });
                if (!active) return;
                setPreview(value);
                if (stopRequested && value.can_stop && attempt < 3) {
                    timer = setTimeout(() => { void check(attempt + 1); }, 1000 * (attempt + 1));
                }
            } catch (reason) {
                if (active) setError(getErrorMessage(reason));
            }
        };
        void check(0);
        return () => { active = false; clearTimeout(timer); };
    }, [assistantId, targetType, revision, stopRequested]);
    const options = models.map(model => ({
        key: `${model.code}%%${model.llm_provider_id}`, label: model.name, provider: model.llm_provider_id,
        code: targetType === 4 && model.id === 0 && model.code !== preview?.model_code ? "" : model.code,
    }));
    // Native channels can discover model codes that have no local catalog row.
    if (targetType === 4 && preview?.model_code && options.some(m => m.provider === preview.provider_id)
        && !options.some(m => m.provider === preview.provider_id && m.code === preview.model_code)) {
        options.push({ key: `${preview.model_code}%%${preview.provider_id}`, label: `${preview.model_code}（上次使用）`,
            provider: preview.provider_id!, code: preview.model_code });
    }
    const remembered = options.find(m => m.provider === preview?.provider_id && m.code === preview?.model_code);
    const selected = choice === null ? remembered : options.find(m => m.key === choice);
    const stopAll = async () => {
        if (stopping || !preview?.can_stop) return;
        setStopping(true);
        setStopErrors([]);
        try {
            const failures = await invoke<string[]>("stop_assistant_type_switch_work", { assistantId, targetType });
            setStopErrors(failures);
            setStopRequested(failures.length === 0);
        } catch (reason) {
            setStopErrors([getErrorMessage(reason)]);
            setStopRequested(false);
        } finally {
            setPreview(null);
            setStopping(false);
            setRevision(n => n + 1);
        }
    };
    const apply = async () => {
        if (!selected || !preview || saving || stopping || preview.blockers.length) return;
        setSaving(true);
        setError("");
        try {
            await invoke("switch_assistant_type", { assistantId, targetType, providerId: selected.provider, modelCode: selected.code });
            toast.success(`已切换为${targetName}`);
            close();
        } catch (reason) {
            setError(getErrorMessage(reason));
            setSaving(false);
        }
    };
    return <Dialog open onOpenChange={value => { if (!value && !saving && !stopping) close(); }}>
        <DialogContent className="max-h-[calc(100dvh-2rem)] grid-cols-1 overflow-y-auto wrap-anywhere sm:max-w-[34rem]">
            <DialogTitle>切换为{targetName}</DialogTitle>
            <DialogDescription className="text-balance">切换后从新聊天开始，旧聊天可查看。联系人、群成员身份和长期记忆保留。</DialogDescription>
            <Select value={selected?.key ?? ""} onValueChange={setChoice} disabled={saving || loading || !preview}>
                <SelectTrigger
                    aria-label="目标模型或提供商"
                    className="min-h-9 w-full min-w-0 py-1.5 text-left whitespace-normal data-[size=default]:h-auto [&>[data-slot=select-value]]:line-clamp-none"
                >
                    <SelectValue placeholder={loading ? "正在读取模型…" : "选择目标模型或提供商"} />
                </SelectTrigger>
                <SelectContent className="w-[var(--radix-select-trigger-width)] wrap-anywhere">
                    {options.map(m => <SelectItem key={m.key} value={m.key}>{m.label}</SelectItem>)}
                </SelectContent>
            </Select>
            {!loading && !modelError && options.length === 0 && <p>请先在提供商设置中添加可用的{targetType === 4 ? "智能体提供商" : "API 模型"}。</p>}
            {preview?.provider_id != null && !remembered && !loading && <p>上次使用的模型或提供商已不可用，请重新选择。</p>}
            {targetType === 4 && selected && preview?.provider_id != null && selected.provider !== preview.provider_id &&
                <p className="text-sm">将使用新提供商的运行配置，并清除上一个提供商的助手启动参数和环境变量。</p>}
            {preview && selected && (targetType === 0 || selected.provider === preview.provider_id) && preview.settings.length > 0 &&
                <dl className="grid grid-cols-[auto_1fr] gap-x-3 text-sm">{preview.settings.map(([label,value]) =>
                    <div key={label} className="contents"><dt className="text-muted-foreground">{label}</dt><dd className="break-all">{value}</dd></div>)}</dl>}
            {preview?.blockers.length ? <div className="flex items-start gap-2">
                <ul role="alert" className="min-w-0 flex-1 max-h-48 overflow-y-auto list-disc space-y-1 pl-5 text-sm">{preview.blockers.map((reason,i) =>
                    <li key={i}>{reason}</li>)}</ul>
                {preview.can_stop && <Button type="button" variant="outline" size="icon" iconLabel="全部停止"
                    title="停止阻止此助手切换的全部工作" disabled={stopping} onClick={stopAll}>
                    {stopping ? <LoaderCircle className="h-4 w-4 animate-spin" /> : <Square className="h-4 w-4" />}
                </Button>}
            </div> : null}
            {stopRequested && preview?.can_stop && !stopping && <p role="status" className="text-sm text-muted-foreground">已请求停止，仍有工作在收尾。</p>}
            {stopErrors.length > 0 && <p role="alert" className="whitespace-pre-line text-sm text-destructive">{stopErrors.join("\n")}</p>}
            {(error || modelError) && <p role="alert" className="whitespace-pre-line text-sm text-destructive">{error || modelError}</p>}
            <div className="flex flex-wrap justify-end gap-2">
                {(error || modelError || !!preview?.blockers.length) && <Button variant="outline" disabled={saving || stopping} onClick={() => {
                    if (modelError) requestRefresh();
                    setStopErrors([]);
                    setRevision(n => n + 1);
                }}>重新检查</Button>}
                <Button variant="outline" disabled={saving || stopping} onClick={close}>取消</Button>
                <Button disabled={!selected || !preview || !!preview.blockers.length || saving || stopping || loading || !!modelError} onClick={apply}>
                    {saving ? "正在切换…" : "确认切换"}
                </Button>
            </div>
        </DialogContent>
    </Dialog>;
}
