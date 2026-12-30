import { useMemo } from "react";
import { localLightWarning } from "@/components/onboarding/onboardingService";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { useModels, type ModelForSelect } from "@/hooks/useModels";
import { SettingRowText, settingRowClassName } from "./SettingsGroup";

const NONE = "__none__";

export function useLightModelOptions(agents: ModelForSelect[], enabled = true) {
    const { models, loading } = useModels(enabled);
    const options = useMemo(() => {
        const option = (model: ModelForSelect, local: boolean) => ({
            value: `${model.code}%%${model.llm_provider_id}`,
            label: model.name,
            local,
        });
        return [
            ...models.map(model => option(model, false)),
            ...agents.filter(model => model.id > 0).map(model => option(model, true)),
        ];
    }, [models, agents]);
    return { options, loading };
}

interface LightModelRowProps {
    options: ReturnType<typeof useLightModelOptions>["options"];
    value: string;
    onChange: (value: string) => void;
    disabled: boolean;
}

export function LightModelRow({ options, value, onChange, disabled }: LightModelRowProps) {
    const selected = options.find(option => option.value === value);
    const usage = selected?.local ? localLightWarning :
        "用于标题生成、表单填写、对话总结、MCP 摘要、管家进度总结与主动整理初筛。";
    return (
        <div className={`${settingRowClassName} flex-wrap`}>
            <div className="min-w-0 flex-[1_1_16rem]">
                <SettingRowText
                    label="小型辅助模型"
                    description={`${usage}「总管家」和「AI 与自动化」共用此设置。`}
                />
            </div>
            <div className="w-64 max-w-full">
                <Select disabled={disabled} value={value || NONE} onValueChange={v => onChange(v === NONE ? "" : v)}>
                    <SelectTrigger className="w-full" aria-label="小型辅助模型">
                        <SelectValue placeholder="加载中…" />
                    </SelectTrigger>
                    <SelectContent>
                        <SelectItem value={NONE}>未设置</SelectItem>
                        {value && !disabled && !selected && (
                            <SelectItem disabled value={value}>{value.split("%%")[0]}（不可用）</SelectItem>
                        )}
                        {options.map(option => (
                            <SelectItem key={option.value} value={option.value}>{option.label}</SelectItem>
                        ))}
                    </SelectContent>
                </Select>
            </div>
        </div>
    );
}
