import type { ModelForSelect } from "@/hooks/useModels";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { SettingRowText, settingRowClassName } from "./SettingsGroup";
import { isDecisionRequestMode } from "./llmModelTypes";

const NONE = "__none__";

interface DecisionModelRowProps {
    models: ModelForSelect[];
    value: string;
    onChange: (value: string) => void;
    disabled: boolean;
}

export function DecisionModelRow({ models, value, onChange, disabled }: DecisionModelRowProps) {
    const options = models.map(model => ({
        value: `${model.code}%%${model.llm_provider_id}`,
        label: model.is_decision || isDecisionRequestMode(model.request_mode)
            ? `${model.name} [决策]` : model.name,
    }));
    const unavailable = value && !disabled && !options.some(option => option.value === value);
    return (
        <div className={`${settingRowClassName} flex-wrap`}>
            <div className="min-w-0 flex-[1_1_16rem]">
                <SettingRowText
                    label="默认决策 / 审核模型"
                    description="用于工具自动审核、管家群聊选人、讨论轮数判断和接力循环审核。在「总管家」或「AI 与自动化」中保存后全局生效。"
                />
            </div>
            <div className="w-64 max-w-full">
                <Select disabled={disabled} value={value || NONE} onValueChange={v => onChange(v === NONE ? "" : v)}>
                    <SelectTrigger className="w-full" aria-label="默认决策与审核模型">
                        <SelectValue placeholder="加载中…" />
                    </SelectTrigger>
                    <SelectContent>
                        <SelectItem value={NONE}>未设置</SelectItem>
                        {unavailable && <SelectItem disabled value={value}>{value.split("%%")[0]}（不可用）</SelectItem>}
                        {options.map(option => (
                            <SelectItem key={option.value} value={option.value}>{option.label}</SelectItem>
                        ))}
                    </SelectContent>
                </Select>
            </div>
        </div>
    );
}
