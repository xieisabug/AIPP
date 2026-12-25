import { invoke } from "@tauri-apps/api/core";
import { useState } from "react";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import { FormItem } from "@/components/ui/form";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { SettingRowText, settingRowClassName } from "../SettingsGroup";
import SettingsLink from "../SettingsLink";

type Model = { name: string; code: string; llm_provider_id: number };
const key = (model: Model) => `${model.code}%%${model.llm_provider_id}`;
const none = "__none__";

export default function DuplexModelRow({ value, onChange, disabled, navigateTo }: {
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
                const list = await invoke<Model[]>("get_duplex_models_for_select");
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
        <FormItem className={settingRowClassName} id="butler-duplex">
            <div className="min-w-0">
                <SettingRowText label="全双工模型" description="用于实时协助中的全双工语音对话、打断和播报。" />
                {status === "ready" && (!models.length || missing) && (
                    <SettingsLink menu="llm-provider-config" variant="link" navigateTo={navigateTo}>
                        {missing ? "检查已停用或移除的模型" : "在模型提供商中添加全双工模型"}
                    </SettingsLink>
                )}
                {status === "error" && <button type="button" className="text-xs text-destructive underline"
                    onClick={() => refresh()}>模型列表加载失败，重试</button>}
            </div>
            <div className="w-64 shrink-0">
                <Select value={value || none} disabled={disabled || status !== "ready" || (!models.length && !value)}
                    onValueChange={next => onChange(next === none ? "" : next)}>
                    <SelectTrigger className="w-full" aria-label="全双工模型">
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
