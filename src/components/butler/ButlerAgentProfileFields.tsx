import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "@/components/ui/button";
import AntigravityEffortSelect from "@/components/config/assistant/AntigravityEffortSelect";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { useFilteredProviders, type ProviderForSelect } from "@/hooks/useFilteredProviders";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import { buildCodexApprovalFields, buildNativeAgentApprovalFields, usesClaudePermissionMode } from "@/hooks/assistant/nativeAgentApprovalFields";
import { resolveAgentDefaultSelection, type AgentModelOption } from "@/utils/agentDefaults";
import { getErrorMessage } from "@/utils/error";
import type { SelectOption } from "@/types/forms";
import type { ProfileModelChoice, ProfileModelField } from "./ButlerProfileDialog";

interface Props {
    assistantId: number;
    field: ProfileModelField;
    choice: ProfileModelChoice | null;
    changes: Record<string, string>;
    onEdit: (choice: ProfileModelChoice, changes: Record<string, string>) => void;
    disabled: boolean;
}

function ChoiceField({ label, options, value, onChange, disabled, placeholder }: {
    label: string; options: SelectOption[]; value: string; onChange: (value: string) => void;
    disabled?: boolean; placeholder?: string;
}) {
    return <div className="space-y-2">
        <span className="text-sm font-medium">{label}</span>
        <Select value={value} onValueChange={next => {
            if (options.some(option => option.value === next)) onChange(next);
        }} disabled={disabled}>
            <SelectTrigger aria-label={label} className="w-full"><SelectValue placeholder={placeholder} /></SelectTrigger>
            <SelectContent>{options.map(option =>
                <SelectItem key={option.value} value={option.value} title={option.description}>{option.label}</SelectItem>)}</SelectContent>
        </Select>
    </div>;
}

export default function ButlerAgentProfileFields(props: Props) {
    const { providers, loading, error } = useFilteredProviders(4);
    const providerId = props.choice?.providerId ?? 0;
    const provider = providers.find(item => item.id === providerId);
    return <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        <ChoiceField label="智能体提供商" value={provider ? String(provider.id) : ""}
            options={providers.map(item => ({ value: String(item.id), label: item.name }))}
            placeholder={loading ? "正在读取提供商…" : providerId ? "当前提供商不可用" : "选择提供商"}
            disabled={props.disabled || loading || !!error}
            onChange={value => {
                const id = Number(value);
                if (id === props.field.current?.providerId) props.onEdit(props.field.current, {});
                else props.onEdit({ providerId: id, modelCode: "" },
                    providers.find(item => item.id === id)?.api_type === "antigravity" ? { antigravity_effort: "" } : {});
            }} />
        {error && <p role="alert" className="col-span-full text-sm text-destructive">{error}</p>}
        {provider && <ProviderFields key={provider.id} {...props} provider={provider} />}
    </div>;
}

function ProviderFields({ assistantId, provider, field, choice, changes, onEdit, disabled }: Props & { provider: ProviderForSelect }) {
    const [options, setOptions] = useState<AgentModelOption[]>([]);
    const [loading, setLoading] = useState(true);
    const [error, setError] = useState("");
    const [attempt, setAttempt] = useState(0);
    const [modelRevision, setModelRevision] = useState(0);
    useDataRefresh({
        events: ["codex-models-changed"],
        identity: assistantId,
        refresh: () => {
            if (provider.api_type === "codex_app_server") setModelRevision(value => value + 1);
        },
    });
    const needsConfig = provider.api_type === "acp" || provider.api_type === "codex_app_server";
    const [providerConfig, setProviderConfig] = useState<Record<string, string> | null>(null);
    const [configError, setConfigError] = useState("");
    useEffect(() => {
        let active = true;
        setLoading(true);
        setError("");
        void invoke<AgentModelOption[]>("get_agent_model_options", { assistantId, providerId: provider.id })
            .then(rows => { if (active) setOptions(rows.filter(row => row.provider_id === provider.id)); })
            .catch(e => { if (active) setError(getErrorMessage(e)); })
            .finally(() => { if (active) setLoading(false); });
        return () => { active = false; };
    }, [assistantId, provider.id, attempt, modelRevision]);

    useEffect(() => {
        let active = true;
        if (!needsConfig) return;
        setConfigError("");
        void invoke<{ name: string; value: string }[]>("get_llm_provider_config", { id: provider.id })
            .then(rows => {
                if (active) setProviderConfig(Object.fromEntries(rows.filter(row =>
                    ["claude_cli_command", "acp_cli_command", "codex_approval_policy", "codex_approvals_reviewer"].includes(row.name))
                    .map(row => [row.name, row.value])));
            }).catch(e => { if (active) setConfigError(getErrorMessage(e)); });
        return () => { active = false; };
    }, [provider.id, needsConfig, attempt]);

    const api = usesClaudePermissionMode(provider.api_type, providerConfig ?? {}) ? "claude_sdk" : provider.api_type;
    const current = choice ?? { providerId: provider.id, modelCode: "" };
    const get = (key: string, fallback: string) => changes[key] ?? field.configs?.[key] ?? fallback;
    const edit = (key: string, raw: string | boolean) => {
        const value = key.startsWith("codex_") && raw === "default" ? "" : String(raw);
        onEdit(current, { ...changes, [key]: value });
    };
    const approvalFields = api === "codex_app_server"
        ? buildCodexApprovalFields(get, edit, providerConfig ?? {}).filter(item => item.key !== "codex_sandbox")
        : buildNativeAgentApprovalFields(api, get, edit, !!field.reviewModelConfigured, undefined, provider.tool_review_mode);

    const nativeDefaultCode = "__agent_default__";
    const usesDefault = !current.modelCode || current.modelCode === nativeDefaultCode;
    const modelValue = usesDefault ? "inherit" : current.modelCode + "%%" + provider.id;
    const specificModels = options.filter(row => row.code !== nativeDefaultCode + "%%" + provider.id);
    const reportedDefault = !field.current?.modelCode || provider.id !== field.current.providerId
        ? specificModels.find(row => row.is_default) : undefined;
    const modelOptions = [{ value: "inherit", label: reportedDefault ? `跟随智能体默认模型（${reportedDefault.name}）` : "跟随智能体默认模型" },
        ...specificModels.map(row => ({ value: row.code, label: row.name }))];
    if (!usesDefault && !specificModels.some(row => row.code === modelValue)) {
        modelOptions.push({ value: modelValue, label: current.modelCode });
    }
    return <>
        <ChoiceField label="默认模型" value={modelValue} options={modelOptions} disabled={disabled || loading || !!error}
            onChange={value => {
                const model = options.find(row => row.code === value);
                const next = { ...changes };
                const savedNativeDefault = field.current?.providerId === provider.id && field.current.modelCode === nativeDefaultCode;
                const code = model?.code.split("%%")[0] ?? (savedNativeDefault ? nativeDefaultCode : "");
                if (api === "antigravity") {
                    if (code === field.current?.modelCode && provider.id === field.current.providerId) delete next.antigravity_effort;
                    else next.antigravity_effort = "";
                    onEdit({ providerId: provider.id, modelCode: code }, next);
                    return;
                }
                const effortKey = api === "claude_sdk" ? "claude_effort" : "reasoning_effort";
                const effort = field.configs?.[effortKey];
                delete next[effortKey];
                if ((code !== field.current?.modelCode || provider.id !== field.current?.providerId) && effort && !model?.efforts.includes(effort)) {
                    next[effortKey] = api === "claude_sdk" ? "" : resolveAgentDefaultSelection(model ? [model] : []).effort;
                }
                onEdit({ providerId: provider.id, modelCode: code }, next);
            }} />
        {api === "antigravity" && <div className="space-y-2">
            <span className="text-sm font-medium">默认思考强度</span>
            <AntigravityEffortSelect assistantId={assistantId} providerId={provider.id} modelCode={current.modelCode}
                disabled={disabled} value={get("antigravity_effort", "")} onChange={value => edit("antigravity_effort", value)} />
        </div>}
        {loading && <p role="status" className="col-span-full text-xs text-muted-foreground">正在读取可用模型…</p>}
        {!loading && !error && !options.length && <p className="col-span-full text-xs text-muted-foreground">该提供商未返回可选模型。</p>}
        {error && <p role="alert" className="col-span-full text-sm text-destructive">读取模型失败：{error}</p>}
        {configError && <p role="alert" className="col-span-full text-sm text-destructive">读取提供商默认配置失败：{configError}</p>}
        {(error || configError) && <Button type="button" variant="outline" size="sm" disabled={disabled || loading}
            onClick={() => setAttempt(n => n + 1)}>重新读取</Button>}
        {needsConfig && !providerConfig && !configError && <p role="status" className="col-span-full text-xs text-muted-foreground">正在读取默认审批设置…</p>}
        {!configError && (!needsConfig || providerConfig) && approvalFields.map(({ key, config }) =>
            <ChoiceField key={key} label={config.label} value={config.value} options={config.options ?? []}
                disabled={disabled} onChange={value => config.onChange?.(value)} />)}
        {approvalFields.some(f => f.key === "tool_review_mode" && f.config.value === "auto_model") &&
            !field.reviewModelConfigured && <p className="col-span-full text-xs text-muted-foreground">尚未配置审核模型，审批请求会交给你确认。</p>}
    </>;
}
