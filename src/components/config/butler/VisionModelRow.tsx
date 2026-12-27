import { invoke } from "@tauri-apps/api/core";
import { useState } from "react";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import { FormItem } from "@/components/ui/form";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { SettingRowText, settingRowClassName } from "../SettingsGroup";
import ModelInputSettings from "./ModelInputSettings";
import SettingsLink from "../SettingsLink";

type Model = { name: string; code: string; llm_provider_id: number };
const key = (model: Model) => `${model.code}%%${model.llm_provider_id}`;
const none = "__none__";

export default function VisionModelRow({ value, onChange, disabled, navigateTo }: {
    value: string;
    onChange: (value: string) => void;
    disabled: boolean;
    navigateTo?: (menu: string, subNav?: string) => void;
}) {
    const [models, setModels] = useState<Model[]>([]);
    const [status, setStatus] = useState<"loading" | "ready" | "error">("loading");
    const refresh = useDataRefresh({
        events: ["llm_provider_changed"],
        initial: true,
        refresh: async isCurrent => {
            setStatus("loading");
            try {
                const list = await invoke<Model[]>("get_vision_models_for_select");
                if (!isCurrent()) return;
                setModels(list);
                setStatus("ready");
            } catch {
                if (isCurrent()) setStatus("error");
            }
        },
    });
    const missing = value && !models.some(model => key(model) === value);
    return (
        <FormItem className={settingRowClassName} id="butler-cua-vision">
            <div className="min-w-0">
                <SettingRowText label="实时协助视觉模型" description="直接接收你的指令，查看共享画面、规划操作并核对结果。" />
                <ModelInputSettings />
                {status === "ready" && (!models.length || missing) && (
                    <SettingsLink menu="llm-provider-config" variant="link" navigateTo={navigateTo}>
                        {missing ? "检查已停用或未开启视觉的模型" : "添加支持图片输入的模型"}
                    </SettingsLink>
                )}
                {status === "error" && <button type="button" className="text-xs text-destructive underline"
                    onClick={() => refresh()}>模型列表加载失败，重试</button>}
            </div>
            <div className="w-64 shrink-0">
                <Select value={value || none} disabled={disabled || status !== "ready" || (!models.length && !value)}
                    onValueChange={next => onChange(next === none ? "" : next)}>
                    <SelectTrigger className="w-full" aria-label="实时协助视觉模型">
                        <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                        <SelectItem value={none}>{status === "loading" ? "加载中…" : "不使用"}</SelectItem>
                        {missing && <SelectItem value={value} disabled>
                            {status === "loading" ? "加载中…" : "已选模型不可用"}
                        </SelectItem>}
                        {models.map(model => <SelectItem key={key(model)} value={key(model)}>{model.name}</SelectItem>)}
                    </SelectContent>
                </Select>
            </div>
        </FormItem>
    );
}
