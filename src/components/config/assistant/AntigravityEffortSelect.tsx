import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Button } from "@/components/ui/button";
import { getErrorMessage } from "@/utils/error";

interface Props {
    assistantId: number;
    providerId: number;
    modelCode: string;
    value: string;
    onChange: (value: string) => void;
    disabled?: boolean;
}

const labels: Record<string, string> = { low: "低", medium: "中", high: "高", xhigh: "极高", max: "最高" };
type Level = { value: string; label: string };

export default function AntigravityEffortSelect(props: Props) {
    // A new model starts with an empty list, even before its discovery effect runs.
    const modelCode = props.modelCode === "__agent_default__" ? "" : props.modelCode;
    return <ModelEffortSelect key={JSON.stringify([props.assistantId, props.providerId, modelCode])} {...props} modelCode={modelCode} />;
}

function ModelEffortSelect({ assistantId, providerId, modelCode, value, onChange, disabled }: Props) {
    const [levels, setLevels] = useState<Level[] | null>(null);
    const [error, setError] = useState("");
    const [attempt, setAttempt] = useState(0);
    useEffect(() => {
        let active = true;
        void invoke<Level[]>("get_antigravity_effort_options", { assistantId, providerId, modelCode })
            .then(items => {
                if (!Array.isArray(items)) throw new Error("智能体返回的档位列表格式无效");
                if (active) setLevels(items);
            })
            .catch(cause => { if (active) setError(getErrorMessage(cause)); });
        return () => { active = false; };
    }, [assistantId, providerId, modelCode, attempt]);

    const unavailable = !!value && !!levels && !levels.some(level => level.value === value);
    const placeholder = error ? "未能读取档位" : !levels ? "正在读取档位…" : "该模型使用固定强度";
    const selectable = !!levels && (levels.length > 0 || !!value);
    return <div className="space-y-1">
        <Select disabled={disabled || !selectable} value={value || (levels?.length ? "inherit" : "")}
            onValueChange={next => {
                if (next === "inherit") onChange("");
                else if (levels?.some(level => level.value === next)) onChange(next);
            }}>
            <SelectTrigger aria-label="默认思考强度" className="w-full"><SelectValue placeholder={placeholder} /></SelectTrigger>
            <SelectContent>
                <SelectItem value="inherit">跟随模型</SelectItem>
                {levels?.map(level => <SelectItem key={level.value} value={level.value}>{labels[level.value] ?? level.label}</SelectItem>)}
                {value && !levels?.some(level => level.value === value) &&
                    <SelectItem value={value} disabled>{labels[value] ?? value}{unavailable ? "（已不可用）" : ""}</SelectItem>}
            </SelectContent>
        </Select>
        {error && <div role="alert" className="text-xs text-destructive">读取思考强度失败：{error}
            <Button type="button" variant="link" size="sm" disabled={disabled}
                onClick={() => { setError(""); setAttempt(n => n + 1); }}>重试</Button></div>}
    </div>;
}
