import { agentDirectories, saveOpenCodeDirectories } from "./agentDirectories";
import { checkAgent, loginAgent, type Provider } from "@/components/onboarding/onboardingService";
import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { ModelIndicators } from "./ModelIndicators";
import { AlertTriangle, Check, ChevronDown, ChevronLeft, Loader2, Plus, RefreshCw, Search, X } from "lucide-react";
import { CompactDialogBody, Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from "../ui/dialog";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { PasswordInput } from "../ui/password-input";
import { ProviderProxySwitch, useProviderProxyConfigured } from "./ProviderProxySwitch";
import { ProviderLogo } from "./BrandLogo";
import { VertexFields, emptyVertex, vertexConnectionError, vertexCatalogHint, useVertexDrafts } from "./VertexFields";
import { Checkbox } from "../ui/checkbox";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "../ui/collapsible";
import VaultRefField from "./vault/VaultRefField";
import { useVaultItems } from "@/hooks/useVaultItems";
import { getProviderEndpointStatus } from "@/utils/providerEndpoint";
import { PinyinFilter, usePinyinReady } from "@/utils/pinyinFilter";
import { cn } from "@/utils/utils";
import { visibleProviderModels, type ModelForSelection, type ModelSelectionResponse } from "./llmModelTypes";
import {
    LOCAL_AGENT_DEFAULTS_READABLE,
    newProviderNameError,
    suggestProviderName,
    type LocalAgentDefaults,
    type ProviderApiTypeOption,
} from "./providerApiTypes";
import { useLocalAgentDetection, type LocalAgentStatus } from "./useLocalAgentDetection";
import LocalAgentSetup, { type DefaultsState } from "./LocalAgentSetup";
import type { MCPServer } from "@/data/MCP";
import { connectDeepSeekSearch, findSearchServer, hideKey, searchServiceLabel } from "./deepseekSuite";
import { parseVaultValue } from "./vault/vaultRefs";
import { describeBalance, useDeepSeekBalance, type BalanceState } from "./useDeepSeekBalance";

export interface NewProviderWizardProps {
    open: boolean;
    embedded?: "expert" | "lie_flat";
    onClose: () => void;
    /** 当前平台可新建的类型。 */
    apiTypes: readonly ProviderApiTypeOption[];
    /** 已有提供商：名称查重（向导自己创建的草稿会被排除）与「已添加」标识。 */
    existingProviders: ReadonlyArray<{ id: number; name: string; api_type?: string }>;
    /** 完成向导：提供商已写入连接信息与模型并启用。 */
    onCreated: (providerId: number) => void;
}

type Step = 1 | 2 | 3;
type FetchState = { status: "idle" | "loading" | "done" } | { status: "error"; message: string };

/**
 * 新增模型提供商向导：① 选择 API 类型 → ② 名称 / 接口地址 / API Key → ③ 获取并勾选模型。
 * DeepSeek 在第三步可一并把内置搜索（Search / Fetch）接到同一把 Key 上（需求 335）。
 *
 * 第二步「下一步」时创建一个未启用的草稿提供商并写入连接信息，第三步复用已有的
 * `preview_model_list`（保险箱引用、代理、各类型路由都沿用设置页链路）；完成时写入模型并启用。
 * 未完成就关闭（取消、Esc、离开设置页）会删除草稿。
 */
const NewProviderWizard: React.FC<NewProviderWizardProps> = ({ open, onClose, embedded, ...rest }) => embedded ? (
    open ? <WizardContent embedded={embedded} onClose={onClose} {...rest} /> : null
) : (
    <Dialog open={open} onOpenChange={(next) => !next && onClose()}>
        <DialogContent
            showCloseButton={false}
            // 向导有多步输入，点到外面不关闭；用关闭按钮或 Esc 退出
            onInteractOutside={(event) => event.preventDefault()}
            className="flex flex-col gap-0 overflow-hidden p-0 sm:max-w-2xl !max-h-[min(88dvh,var(--aipp-vv-height,88dvh))] top-[max(1rem,var(--aipp-vv-offset-top,0px))] bottom-auto my-0 data-[state=open]:slide-in-from-top-2 sm:top-0 sm:bottom-0 sm:my-auto"
            data-aipp-slot="new-provider-wizard"
        >
            <WizardContent onClose={onClose} {...rest} />
        </DialogContent>
    </Dialog>
);

const LOCAL_DEFAULT_VALUES: Readonly<Record<string, string>> = {
    codex_approval_policy: "on-request",
    codex_sandbox: "workspace-write",
    acp_cli_command: "",
};

/** 各本地智能体写入提供商的设置键。 */
const LOCAL_SETTING_KEYS: Record<string, readonly string[]> = {
    codex_app_server: ["codex_approval_policy", "codex_sandbox"],
    acp: ["acp_cli_command"],
};

const isEnterSubmit = (event: React.KeyboardEvent) =>
    event.key === "Enter" && !event.nativeEvent.isComposing && event.keyCode !== 229;

/** 未选择的模型默认使用第一个可用协议（与选择模型弹窗一致）。 */
const normalizeModels = (models: ModelForSelection[], keepSelected: ReadonlySet<string>) =>
    models.map((model) => {
        const base = !model.is_selected && model.available_modes?.length
            ? { ...model, request_mode: model.available_modes[0] }
            : model;
        return keepSelected.has(model.code) && base.request_mode !== "unsupported" ? { ...base, is_selected: true } : base;
    });

const WizardContent: React.FC<Omit<NewProviderWizardProps, "open">> = ({ onClose, apiTypes, existingProviders, onCreated, embedded }) => {
    const [step, setStep] = useState<Step>(1);
    const [apiType, setApiType] = useState<ProviderApiTypeOption | null>(null);
    const [name, setName] = useState("");
    const [agentError, setAgentError] = useState<{message: string; login?: Provider}>();
    const [nameError, setNameError] = useState<string | null>(null);
    const [endpoint, setEndpoint] = useState("");
    const [apiKey, setApiKey] = useState("");
    const [vertex, setVertex] = useState(emptyVertex);
    const vertexDrafts = useVertexDrafts();
    const [vertexError, setVertexError] = useState("");
    const [showVertexErrors, setShowVertexErrors] = useState(false);
    const [proxyEnabled, setProxyEnabled] = useState(false);
    const proxyConfigured = useProviderProxyConfigured();
    const [advancedOpen, setAdvancedOpen] = useState(false);
    const [busy, setBusy] = useState(false);
    const [fetchState, setFetchState] = useState<FetchState>({ status: "idle" });
    const [models, setModels] = useState<ModelForSelection[]>([]);
    const [customCodes, setCustomCodes] = useState<string[]>([]);
    const [customInput, setCustomInput] = useState("");
    const [search, setSearch] = useState("");
    const pinyinReady = usePinyinReady(search.trim().length > 0);
    const vault = useVaultItems();
    const detection = useLocalAgentDetection(apiTypes);
    // DeepSeek 全家桶：一并接入内置搜索
    const [suiteSearch, setSuiteSearch] = useState(true);
    const [searchServers, setSearchServers] = useState<MCPServer[] | null>(null);
    const [suiteError, setSuiteError] = useState<string | null>(null);
    // 本地智能体写入新提供商的设置；初值与详情页表单默认值一致，读到智能体自身配置后覆盖
    const [localValues, setLocalValues] = useState<Record<string, string>>(LOCAL_DEFAULT_VALUES);
    const [localDefaults, setLocalDefaults] = useState<DefaultsState>();
    const localType = apiType?.value ?? "";
    const directoryKey = agentDirectories(localType, localValues.acp_cli_command)[0]?.key;
    const configDir = directoryKey ? localValues[directoryKey]?.trim() : undefined;
    const readingDefaults = LOCAL_AGENT_DEFAULTS_READABLE.has(localType) && localDefaults?.status === "loading";
    // 用户手动改过的设置，读取结果晚到时不覆盖
    const touchedLocalRef = useRef(new Set<string>());

    // 已创建的草稿；卸载时（任何方式关闭）若未完成则删除
    const draftRef = useRef<{ id: number; apiType: string } | null>(null);
    const finishedRef = useRef(false);
    const fetchSeqRef = useRef(0);
    // 自动预填的值：用户没改过时，切换类型会跟着替换
    const autoFillRef = useRef({ name: "", endpoint: "" });
    // 已成功写入的自定义模型，完成失败后重试不重复添加
    const addedCustomRef = useRef(new Set<string>());

    useEffect(() => () => {
        const draft = draftRef.current;
        if (draft && !finishedRef.current) {
            invoke("delete_llm_provider", { llmProviderId: draft.id }).catch((error) => {
                toast.error(`删除未完成的提供商草稿失败（provider=${draft.id}）: ${String(error)}`);
            });
        }
    }, []);

    const isHttp = apiType?.kind === "http";
    const isVertex = apiType?.value === "vertex";
    const credentialLabel = "API Key";
    const totalSteps = embedded === "lie_flat" || (apiType && !isHttp) ? 2 : 3;
    const stepLabel = step === 1
        ? "选择 API 类型"
        : step === 2
            ? (isHttp ? "填写连接信息" : apiType?.kind === "local" ? "确认本机配置" : "命名提供商")
            : "选择模型";
    const endpointStatus = useMemo(() => getProviderEndpointStatus(endpoint), [endpoint]);
    const vaultTarget = useMemo(() => {
        try {
            return endpoint.trim() ? new URL(endpoint.trim()).origin : "该 Provider 的默认接口地址";
        } catch {
            return null;
        }
    }, [endpoint]);

    const otherNames = useMemo(() => {
        const draftId = draftRef.current?.id;
        return existingProviders
            .filter((provider) => provider.id !== draftId)
            .map((provider) => provider.name);
        // draftRef 变化总伴随 existingProviders 刷新（llm_provider_changed）
    }, [existingProviders]);

    const deleteDraft = useCallback(async () => {
        const draft = draftRef.current;
        if (!draft) return;
        await invoke("delete_llm_provider", { llmProviderId: draft.id });
        draftRef.current = null;
    }, []);

    const chooseType = useCallback(async (type: ProviderApiTypeOption) => {
        if (busy) return;
        if (draftRef.current && draftRef.current.apiType !== type.value) {
            // 草稿的类型不能改：换类型时删掉旧草稿，下一步重新创建
            setBusy(true);
            try {
                await deleteDraft();
            } catch (error) {
                toast.error(`更换类型失败：删除之前创建的提供商草稿出错: ${String(error)}`);
                return;
            } finally {
                setBusy(false);
            }
            setModels([]);
            setCustomCodes([]);
            setFetchState({ status: "idle" });
            addedCustomRef.current.clear();
        }
        const auto = autoFillRef.current;
        if (!name.trim() || name === auto.name) {
            const suggested = suggestProviderName(type.label, otherNames);
            setName(suggested);
            auto.name = suggested;
        }
        const switchingVertex = isVertex !== (type.value === "vertex");
        const switchingModelBest = (apiType?.value === "modelbest") !== (type.value === "modelbest");
        const switchingMoss = (apiType?.value === "moss") !== (type.value === "moss");
        const resetConnection = switchingVertex || switchingModelBest || switchingMoss;
        if (resetConnection) {
            vertexDrafts.current = {};
            setVertex(emptyVertex);
            setVertexError("");
            setApiKey("");
            setShowVertexErrors(false);
        }
        if (resetConnection || !endpoint.trim() || endpoint === auto.endpoint) {
            const suggested = type.defaultEndpoint ?? "";
            setEndpoint(suggested);
            auto.endpoint = suggested;
        }
        setNameError(null);
        setAgentError(undefined);
        setApiType(type);
        setStep(2);
    }, [busy, deleteDraft, name, endpoint, otherNames, isVertex, vertexDrafts, apiType]);

    useEffect(() => {
        if (!LOCAL_AGENT_DEFAULTS_READABLE.has(localType)) {
            setLocalDefaults(undefined);
            return;
        }
        let active = true;
        setLocalDefaults({ status: "loading" });
        const applyDefaults = (settings: Record<string, string>) => {
            setLocalValues(prev => {
                const next = { ...prev };
                for (const key of LOCAL_SETTING_KEYS[localType] ?? []) {
                    if (!touchedLocalRef.current.has(key)) next[key] = settings[key] ?? LOCAL_DEFAULT_VALUES[key];
                }
                return next;
            });
        };
        const load = async () => {
            try {
                const defaults = await invoke<LocalAgentDefaults>("read_local_agent_defaults", {
                    apiType: localType, ...(configDir ? { configDir } : {}),
                });
                if (!active) return;
                setLocalDefaults({ status: "done", defaults });
                applyDefaults(defaults.settings);
            } catch (error) {
                if (!active) return;
                setLocalDefaults({ status: "error", message: String(error) });
                // Do not retain approval or sandbox defaults from another directory.
                applyDefaults({});
            }
        };
        const timer = configDir ? setTimeout(load, 300) : undefined;
        if (!timer) void load();
        return () => { active = false; clearTimeout(timer); };
    }, [localType, configDir]);

    // ACP 默认选中第一个已安装的 CLI
    useEffect(() => {
        const installed = detection.acpClis?.find((cli) => cli.installed);
        if (!installed || touchedLocalRef.current.has("acp_cli_command")) return;
        setLocalValues((prev) => (prev.acp_cli_command ? prev : { ...prev, acp_cli_command: installed.value }));
    }, [detection.acpClis]);

    const changeLocalValue = useCallback((key: string, value: string) => {
        if (key.startsWith("agent_dir_") && key === directoryKey) {
            for (const setting of LOCAL_SETTING_KEYS[localType] ?? []) {
                if (setting !== "acp_cli_command") touchedLocalRef.current.delete(setting);
            }
        }
        touchedLocalRef.current.add(key);
        setLocalValues((prev) => ({ ...prev, [key]: value }));
    }, [directoryKey, localType]);

    const loadModels = useCallback(async (providerId: number, keepSelected: ReadonlySet<string>) => {
        const seq = ++fetchSeqRef.current;
        setFetchState({ status: "loading" });
        try {
            const data = await invoke<ModelSelectionResponse>("preview_model_list", { llmProviderId: providerId });
            if (seq !== fetchSeqRef.current) return;
            const visible = visibleProviderModels(data.available_models, apiType?.value);
            setModels(normalizeModels(visible, keepSelected));
            setFetchState({ status: "done" });
        } catch (error) {
            if (seq !== fetchSeqRef.current) return;
            setFetchState({ status: "error", message: typeof error === "object" && error && "message" in error ? String(error.message) : String(error) });
        }
    }, [apiType?.value]);

    /** 创建或更新草稿并写入连接信息，返回提供商 ID。 */
    const saveConnection = useCallback(async (type: ProviderApiTypeOption, trimmedName: string): Promise<number> => {
        let id = draftRef.current?.id;
        if (id === undefined) {
            id = await invoke<number>("add_llm_provider", { name: trimmedName, apiType: type.value, ...(embedded ? {onboardingDraft:true} : {}) });
            draftRef.current = { id, apiType: type.value };
            if (embedded) await invoke("track_onboarding_provider", {providerId:id,owned:true});
        } else {
            await invoke("update_llm_provider", { id, name: trimmedName, apiType: type.value, description: "", isEnabled: false });
        }
        const write = (key: string, value: string) =>
            invoke("update_llm_provider_config", { llmProviderId: id, name: key, value });
        // 接口地址先于 API Key 写入：保险箱引用按当前地址确认去向
        if (type.value === "vertex") await write("vertex_connection", JSON.stringify(vertex));
        else if (type.kind === "http" && !type.noEndpoint) await write("endpoint", endpoint.trim());
        await write("proxy_enabled", proxyConfigured && proxyEnabled ? "true" : "false");
        if (type.kind === "http" && type.value !== "vertex") await write("api_key", apiKey.trim());
        const dirs = agentDirectories(type.value, localValues.acp_cli_command);
        if (type.value === "opencode") {
            if (dirs.some(({ key }) => key in localValues)) await saveOpenCodeDirectories(id, localValues);
        } else {
            for (const { key } of dirs) {
                if (key in localValues) await write(key, localValues[key].trim());
            }
        }
        for (const key of LOCAL_SETTING_KEYS[type.value] ?? []) {
            const value = localValues[key]?.trim();
            if (value || (embedded && key in localValues)) await write(key, value ?? "");
        }
        return id;
    }, [endpoint, apiKey, vertex, proxyConfigured, proxyEnabled, localValues, embedded]);

    const enableProvider = useCallback(async (id: number, type: ProviderApiTypeOption, trimmedName: string, close = true) => {
        if (embedded !== "lie_flat") {
            await invoke("update_llm_provider", { id, name: trimmedName, apiType: type.value, description: "", isEnabled: true });
            if (embedded) await invoke("track_onboarding_provider", { providerId: id, owned: false });
        }
        finishedRef.current = true;
        if (embedded !== "lie_flat") {
            toast.success("添加大模型提供商成功");
        }
        onCreated(id);
        if (close) onClose();
    }, [onCreated, onClose, embedded]);

    const isDeepSeek = apiType?.value === "deepseek";
    // 第三步时草稿与 Key 已保存：查余额同时验证 Key 是否可用
    const balance = useDeepSeekBalance(step === 3 && isDeepSeek && apiKey.trim() ? draftRef.current?.id ?? null : null, true);
    useEffect(() => {
        if (step !== 3 || !isDeepSeek || searchServers) return;
        // 仅用于提示「当前使用 X」；读不到时不提示，不影响向导
        invoke<MCPServer[]>("get_mcp_servers")
            .then((list) => setSearchServers(Array.isArray(list) ? list : []))
            .catch(() => setSearchServers([]));
    }, [step, isDeepSeek, searchServers]);

    /** 能力单独执行、单独报告：失败不回滚已启用的服务商，可重试或跳过。 */
    const connectSuite = useCallback(async (providerId: number) => {
        setSuiteError(null);
        try {
            await connectDeepSeekSearch({ providerId, providerName: name.trim(), apiKey, endpoint, vault });
            toast.success("内置搜索已改用 DeepSeek");
            onClose();
        } catch (error) {
            setSuiteError(hideKey(String(error), apiKey));
        }
    }, [name, apiKey, endpoint, vault, onClose]);

    const submitConnection = useCallback(async () => {
        if (!apiType || busy || readingDefaults) return;
        setVertexError("");
        const error = newProviderNameError(name, otherNames);
        if (error) {
            setNameError(error);
            return;
        }
        if (isVertex && vertexConnectionError(vertex)) {
            setShowVertexErrors(true);
            return;
        }
        if (apiType.value === "moss" && !apiKey.trim()) return;
        if (isHttp && !isVertex && !apiType.noEndpoint && endpointStatus.kind === "invalid") return;
        const trimmedName = name.trim();
        setBusy(true);
        try {
            const id = await saveConnection(apiType, trimmedName);
            if (embedded && apiType.kind === "local") {
                setAgentError(undefined);
                const provider = { id, api_type: apiType.value, name: trimmedName, is_enabled: false };
                try {
                    await checkAgent(provider);
                } catch (error) {
                    const message = error && typeof error === "object" && "message" in error ? String(error.message) : String(error);
                    const login = error && typeof error === "object" && "kind" in error && error.kind === "login" ? provider : undefined;
                    setAgentError({ message, login });
                    return;
                }
            }
            if (!isHttp || embedded === "lie_flat") {
                await enableProvider(id, apiType, trimmedName);
                return;
            }
            setStep(3);
            const keep = new Set(models.filter((model) => model.is_selected).map((model) => model.code));
            void loadModels(id, keep);
        } catch (e) {
            const detail = e && typeof e === "object" && "message" in e ? String(e.message) : String(e);
            const credential = isVertex ? vertex.api_key : apiKey.trim();
            const safe = credential ? detail.split(credential).join("[已隐藏]") : detail;
            if (isVertex) setVertexError(safe);
            else toast.error(`保存提供商失败: ${safe}`);
        } finally {
            setBusy(false);
        }
    }, [apiType, busy, readingDefaults, name, otherNames, isHttp, embedded, endpointStatus.kind, saveConnection, enableProvider, models, loadModels, apiKey, isVertex, vertex]);

    const selectedCount = models.filter((model) => model.is_selected).length + customCodes.length;
    const finishDisabled = busy || fetchState.status === "loading" || (!finishedRef.current && selectedCount === 0);

    const finish = useCallback(async () => {
        const draft = draftRef.current;
        if (!apiType || !draft || finishDisabled) return;
        const withSearch = apiType.value === "deepseek" && suiteSearch && !!apiKey.trim();
        setBusy(true);
        try {
            // 服务商已启用（能力接入失败后重试）时只重试能力
            if (!finishedRef.current) {
                if (models.some((model) => model.is_selected)) {
                    await invoke("update_selected_models", { llmProviderId: draft.id, selectedModels: models, selectionOnly: true });
                }
                for (const code of customCodes) {
                    if (addedCustomRef.current.has(code)) continue;
                    await invoke("add_llm_model", { code, llmProviderId: draft.id });
                    addedCustomRef.current.add(code);
                }
                await enableProvider(draft.id, apiType, name.trim(), !withSearch);
            }
            if (withSearch) await connectSuite(draft.id);
        } catch (error) {
            toast.error(`保存模型失败: ${String(error)}`);
        } finally {
            setBusy(false);
        }
    }, [apiType, finishDisabled, models, customCodes, enableProvider, name, suiteSearch, apiKey, connectSuite]);

    const addCustomModel = useCallback(() => {
        const code = customInput.trim();
        if (!code) return;
        if (isVertex && !/^(gemini|claude)-[\w.@-]+$/.test(code)) {
            toast.error("请输入以 gemini- 或 claude- 开头的模型 ID");
            return;
        }
        if (isVertex && vertex.auth === "api_key" && !code.startsWith("gemini-")) {
            toast.error("Vertex AI API Key 仅支持 Gemini");
            return;
        }
        const fetched = models.find((model) => model.code === code);
        if (fetched) {
            if (fetched.request_mode === "unsupported") {
                toast.error(`模型 ${code} 的协议暂不支持`);
                return;
            }
            setModels((prev) => prev.map((model) => model.code === code ? { ...model, is_selected: true } : model));
        } else if (!customCodes.includes(code)) {
            setCustomCodes((prev) => [...prev, code]);
        }
        setCustomInput("");
    }, [customInput, models, customCodes, isVertex, vertex.auth]);

    const toggleModel = useCallback((code: string, checked: boolean) => {
        setModels((prev) => prev.map((model) =>
            model.code === code && (!checked || model.request_mode !== "unsupported") ? { ...model, is_selected: checked } : model));
    }, []);

    const filteredModels = useMemo(() => {
        const query = search.trim();
        if (!query) return models;
        return models.filter((model) => PinyinFilter.matches(model.name, query) || PinyinFilter.matches(model.code, query));
        // pinyinReady：拼音库加载完成后重新过滤
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [models, search, pinyinReady]);

    const addedCounts = useMemo(() => {
        const draftId = draftRef.current?.id;
        const counts = new Map<string, number>();
        for (const provider of existingProviders) {
            if (!provider.api_type || provider.id === draftId) continue;
            counts.set(provider.api_type, (counts.get(provider.api_type) ?? 0) + 1);
        }
        return counts;
    }, [existingProviders]);

    const apiGroups = useMemo(() => [
        { title: "模型 API", local: false, items: apiTypes.filter((type) => type.kind !== "local") },
        { title: "本地智能体", local: true, items: apiTypes.filter((type) => type.kind === "local") },
    ].filter((group) => group.items.length > 0), [apiTypes]);

    return (
        <>
            {/* 紧凑标题栏：标题 + 当前步骤，底边是进度条 */}
            <div className="relative flex shrink-0 items-center gap-3 border-b border-border px-4 py-2.5 sm:px-5">
                {embedded ? <h3 className="text-sm font-semibold">添加提供商</h3> : <DialogTitle className="truncate text-base font-semibold">新增模型提供商</DialogTitle>}
                <span className="truncate text-xs text-muted-foreground" data-testid="wizard-step">
                    {step}/{totalSteps} · {stepLabel}
                </span>
                {!embedded && <DialogDescription className="sr-only">选择 API 类型，填写连接信息并选择模型</DialogDescription>}
                {embedded ? <Button variant="ghost" size="sm" className="ml-auto" onClick={onClose}>返回</Button> : <DialogClose asChild>
                    <button
                        title="关闭"
                        type="button"
                        aria-label="关闭"
                        className="aipp-icon-button ml-auto flex h-8 w-8 flex-shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                    >
                        <X className="h-4 w-4" />
                    </button>
                </DialogClose>}
                <div
                    aria-hidden
                    className="absolute bottom-[-1px] left-0 h-0.5 bg-foreground/70 transition-[width] duration-300"
                    style={{ width: `${(step / totalSteps) * 100}%` }}
                />
            </div>

            <CompactDialogBody className={cn(
                embedded && "flex-1",
                step === 3 && "flex min-h-[min(60dvh,26rem)] flex-col",
            )}>
                {step === 1 && (
                    <div className="space-y-4">
                        {apiGroups.map((group) => (
                            <section key={group.title} className="space-y-2">
                                <h3 className="flex items-center gap-1.5 text-xs font-medium text-muted-foreground">
                                    {group.title}
                                    {group.local && Object.values(detection.statuses).some((status) => status.state === "detecting") && (
                                        <span className="flex items-center gap-1 font-normal"><Loader2 className="h-3 w-3 animate-spin" />检测本机安装…</span>
                                    )}
                                </h3>
                                <div className="grid grid-cols-2 gap-2 sm:grid-cols-3">
                                    {group.items.map((type) => (
                                        <button
                                            key={type.value}
                                            type="button"
                                            disabled={busy}
                                            aria-pressed={apiType?.value === type.value}
                                            onClick={() => void chooseType(type)}
                                            className="flex min-w-0 flex-col items-start gap-0.5 rounded-lg border border-border px-3 py-2.5 text-left transition-colors hover:border-foreground/30 hover:bg-muted/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-60 aria-[pressed=true]:border-foreground/60 aria-[pressed=true]:bg-muted/60"
                                        >
                                            <span className="flex w-full items-center gap-2 text-sm font-medium text-foreground">
                                                <ProviderLogo apiType={type.value} />
                                                <span className="min-w-0 truncate">{type.value === "vertex" ? <><span className="max-sm:sr-only">Google </span>Vertex AI</> : type.label}</span>
                                            </span>
                                            <span className="w-full truncate text-xs text-muted-foreground">{type.description}</span>
                                            <TypeBadges installed={detection.statuses[type.value]} added={addedCounts.get(type.value) ?? 0} />
                                        </button>
                                    ))}
                                </div>
                            </section>
                        ))}
                    </div>
                )}

                {step === 2 && apiType && (
                    <div className="space-y-4">
                        <div className="flex items-center justify-between gap-3 rounded-lg bg-muted/60 px-3 py-2">
                            <ProviderLogo apiType={apiType.value} />
                            <div className="min-w-0 flex-1">
                                <div className="truncate text-sm font-medium">{apiType.label}</div>
                                <div className="truncate text-xs text-muted-foreground">{apiType.description}</div>
                            </div>
                            <Button type="button" variant="ghost" size="sm" className="h-7 shrink-0 px-2 text-xs" disabled={busy} onClick={() => setStep(1)}>
                                更换
                            </Button>
                        </div>

                        <div className="space-y-1.5">
                            <label htmlFor="new-provider-name" className="text-sm font-medium text-foreground">提供商名称</label>
                            <Input autoComplete="off"
                                id="new-provider-name"
                                autoFocus
                                autoCapitalize="none"
                                enterKeyHint={isHttp ? "next" : "done"}
                                placeholder="例如：我的 OpenAI"
                                value={name}
                                aria-invalid={nameError ? true : undefined}
                                aria-describedby={nameError ? "new-provider-name-error" : undefined}
                                onChange={(event) => {
                                    setName(event.target.value);
                                    if (nameError) setNameError(null);
                                }}
                                onKeyDown={(event) => {
                                    if (!isEnterSubmit(event)) return;
                                    event.preventDefault();
                                    void submitConnection();
                                }}
                            />
                            {nameError && (
                                <p id="new-provider-name-error" role="alert" className="text-xs text-destructive">{nameError}</p>
                            )}
                        </div>

                        {isVertex && <VertexFields value={vertex} vault={vault} name={name} showErrors={showVertexErrors}
                            drafts={vertexDrafts} disabled={busy}
                            onChange={next => {
                                setVertexError("");
                                if (vertex.auth !== next.auth) {
                                    setShowVertexErrors(false);
                                    setModels([]);
                                    setCustomCodes([]);
                                    setCustomInput("");
                                }
                                setVertex(next);
                            }} />}
                        {isVertex && vertexError && <p role="alert" className="text-xs text-destructive">{vertexError}</p>}
                        {isHttp && !isVertex && !apiType.noEndpoint && (
                            <div className="space-y-1.5">
                                <label htmlFor="new-provider-endpoint" className="text-sm font-medium text-foreground">接口地址</label>
                                <Input autoComplete="off"
                                    id="new-provider-endpoint"
                                    inputMode="url"
                                    autoCapitalize="none"
                                    spellCheck={false}
                                    placeholder={apiType.value === "magpie" ? "留空连接本机 magpie" : apiType.defaultEndpoint}
                                    value={endpoint}
                                    aria-invalid={endpointStatus.kind === "invalid" ? true : undefined}
                                    onChange={(event) => setEndpoint(event.target.value)}
                                />
                                {endpointStatus.kind === "invalid" ? (
                                    <p role="alert" className="text-xs text-destructive">{endpointStatus.message}</p>
                                ) : apiType.value === "magpie" && endpointStatus.kind === "unset" ? (
                                    <p className="text-xs text-muted-foreground">留空则连接本机 magpie（默认 127.0.0.1:3425，端口以 settings.json 为准）。</p>
                                ) : apiType.defaultEndpoint ? (
                                    <p className="text-xs text-muted-foreground">已填入默认地址，使用代理或中转服务时可修改。</p>
                                ) : null}
                            </div>
                        )}

                        {isHttp && !isVertex && (
                            <div className="space-y-1.5">
                                <label htmlFor="new-provider-api-key" className="text-sm font-medium text-foreground">{credentialLabel}</label>
                                {apiType.value === "magpie" ? (
                                    <PasswordInput
                                        id="new-provider-api-key"
                                        autoComplete="off"
                                        value={apiKey}
                                        onChange={(event) => setApiKey(event.target.value)}
                                    />
                                ) : (
                                    <VaultRefField
                                        vault={vault}
                                        id="new-provider-api-key"
                                        ariaLabel={credentialLabel}
                                        placeholder={apiType.value === "ollama" ? "本机 Ollama 通常无需填写" : undefined}
                                        value={apiKey}
                                        onChange={setApiKey}
                                        suggestedName={`${name.trim() || apiType.label} · ${credentialLabel}`}
                                        targetHint={vaultTarget}
                                    />
                                )}
                                {apiType.value === "magpie" ? (
                                    <p className="text-xs text-muted-foreground">留空时使用 magpie-aipp。访问另一台电脑上的网关时，填写那里的网关密钥。</p>
                                ) : apiType.value === "moss" ? (
                                    <a className="text-xs text-muted-foreground underline underline-offset-2" href="https://platform.moss.cn/app/api-keys" target="_blank" rel="noreferrer">
                                        从 MOSS 控制台获取 API Key
                                    </a>
                                ) : apiType.value === "opencode_go" ? (
                                    <a className="text-xs text-muted-foreground underline underline-offset-2" href="https://opencode.ai/auth" target="_blank" rel="noreferrer">
                                        从 OpenCode Console 获取订阅 API Key
                                    </a>
                                ) : null}
                            </div>
                        )}

                        {apiType.kind === "copilot" && (
                            <p className="text-xs text-muted-foreground">创建后在提供商详情页完成 GitHub 授权并获取模型。</p>
                        )}

                        {apiType.kind === "local" && (
                            <LocalAgentSetup
                                apiType={apiType}
                                status={detection.statuses[apiType.value]}
                                acpClis={detection.acpClis}
                                defaults={localDefaults}
                                values={localValues}
                                onChange={changeLocalValue}
                            />
                        )}

                        {embedded && apiType.kind === "local" && (
                            <div className="space-y-2 text-xs text-muted-foreground">
                                <p>完成时会检查本机配置并读取智能体的模型列表。</p>
                                {agentError && <div role="alert" className="text-destructive">
                                    {agentError.message}
                                    {agentError.login && <Button type="button" size="sm" variant="link" disabled={busy}
                                        onClick={async () => {
                                            setBusy(true);
                                            try {
                                                await loginAgent(agentError.login!);
                                                setAgentError(undefined);
                                            } catch (error) {
                                                setAgentError({ ...agentError, message: String(error) });
                                            } finally { setBusy(false); }
                                        }}>登录 {agentError.login.name}</Button>}
                                </div>}
                            </div>
                        )}

                        <Collapsible open={advancedOpen} onOpenChange={setAdvancedOpen}>
                            <CollapsibleTrigger asChild>
                                <button type="button" className="flex items-center gap-1 text-xs font-medium text-muted-foreground hover:text-foreground">
                                    高级配置
                                    <ChevronDown className={cn("h-3.5 w-3.5 transition-transform", advancedOpen && "rotate-180")} />
                                </button>
                            </CollapsibleTrigger>
                            <CollapsibleContent className="mt-2">
                                <div className="rounded-lg border border-border px-3 py-2.5">
                                    <ProviderProxySwitch
                                        id="new-provider-proxy"
                                        description={apiType.kind === "local" ? "使用全局网络代理启动此 Agent" : "使用全局网络代理配置请求模型与获取模型列表"}
                                        configured={proxyConfigured}
                                        checked={proxyEnabled}
                                        onCheckedChange={setProxyEnabled}
                                        busy={busy}
                                        externalWindow={!!embedded}
                                        onLeaveWizard={embedded ? undefined : onClose}
                                    />
                                </div>
                            </CollapsibleContent>
                        </Collapsible>
                    </div>
                )}

                {step === 3 && (
                    <div className="flex min-h-0 flex-1 flex-col gap-3">
                        {isVertex && <p className="text-xs text-muted-foreground">{vertexCatalogHint}</p>}
                        <div className="flex gap-2">
                            <Input autoComplete="off"
                                aria-label="自定义模型"
                                placeholder="输入模型 ID 添加自定义模型"
                                enterKeyHint="done"
                                value={customInput}
                                onChange={(event) => setCustomInput(event.target.value)}
                                onKeyDown={(event) => {
                                    if (!isEnterSubmit(event)) return;
                                    event.preventDefault();
                                    addCustomModel();
                                }}
                            />
                            <Button type="button" variant="outline" className="shrink-0 gap-1" disabled={!customInput.trim()} onClick={addCustomModel}>
                                <Plus className="h-4 w-4" />
                                添加
                            </Button>
                        </div>

                        {customCodes.length > 0 && (
                            <div className="flex flex-wrap gap-1.5">
                                {customCodes.map((code) => (
                                    <span key={code} className="inline-flex max-w-full items-center gap-1 rounded-md border border-border bg-muted/60 py-0.5 pl-2 pr-1 text-xs">
                                        <span className="truncate">{code}</span>
                                        <button
                                            title={`移除 ${code}`}
                                            type="button"
                                            aria-label={`移除 ${code}`}
                                            className="aipp-icon-button rounded p-0.5 text-muted-foreground hover:bg-background hover:text-foreground"
                                            onClick={() => setCustomCodes((prev) => prev.filter((item) => item !== code))}
                                        >
                                            <X className="h-3 w-3" />
                                        </button>
                                    </span>
                                ))}
                            </div>
                        )}

                        {fetchState.status === "loading" && (
                            <div className="flex flex-1 items-center justify-center gap-2 py-10 text-sm text-muted-foreground">
                                <Loader2 className="h-4 w-4 animate-spin" />
                                正在获取模型列表…
                            </div>
                        )}

                        {fetchState.status === "error" && (
                            <div role="alert" className="space-y-2 rounded-lg border border-border bg-muted/40 p-3">
                                <div className="flex items-center gap-2 text-sm font-medium">
                                    <AlertTriangle className="h-4 w-4 text-muted-foreground" />
                                    获取模型列表失败
                                </div>
                                <p className="break-all text-xs text-muted-foreground">{fetchState.message}</p>
                                <p className="text-xs text-muted-foreground">{isVertex ? "请检查网络或代理设置后重试，也可以直接添加自定义模型。" : "可返回上一步检查接口地址、API Key 或代理设置，也可以直接添加自定义模型。"}</p>
                                <Button
                                    type="button"
                                    variant="outline"
                                    size="sm"
                                    className="gap-1"
                                    onClick={() => draftRef.current && void loadModels(draftRef.current.id, new Set(models.filter((m) => m.is_selected).map((m) => m.code)))}
                                >
                                    <RefreshCw className="h-3.5 w-3.5" />
                                    重试
                                </Button>
                            </div>
                        )}

                        {fetchState.status === "done" && (
                            models.length === 0 ? (
                                <p className="py-8 text-center text-sm text-muted-foreground">接口没有返回模型，可在上方添加自定义模型。</p>
                            ) : (
                                <>
                                    <div className="flex items-center gap-2">
                                        <div className="relative flex-1">
                                            <Search className="absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
                                            <Input autoComplete="off" value={search} onChange={(event) => setSearch(event.target.value)} placeholder="搜索模型..." className="h-8 pl-8 text-sm" />
                                        </div>
                                        <Button
                                            type="button"
                                            variant="ghost"
                                            size="sm"
                                            className="h-8 px-2 text-xs"
                                            onClick={() => setModels((prev) => prev.map((model) => ({ ...model, is_selected: model.request_mode !== "unsupported" })))}
                                        >
                                            全选
                                        </Button>
                                        <Button
                                            type="button"
                                            variant="ghost"
                                            size="sm"
                                            className="h-8 px-2 text-xs"
                                            onClick={() => setModels((prev) => prev.map((model) => ({ ...model, is_selected: false })))}
                                        >
                                            清空
                                        </Button>
                                    </div>
                                    <div className="grid min-h-0 grid-cols-1 content-start gap-1.5 overflow-y-auto sm:grid-cols-2" data-testid="wizard-model-list">
                                        {filteredModels.map((model) => (
                                            <label
                                                key={model.code}
                                                className={cn(
                                                    "flex min-w-0 cursor-pointer items-center gap-2.5 rounded-md border border-border px-2.5 py-2 transition-colors hover:bg-muted/60",
                                                    model.is_selected && "border-foreground/40 bg-muted/60",
                                                    model.request_mode === "unsupported" && !model.is_selected && "cursor-not-allowed text-muted-foreground hover:bg-transparent",
                                                )}
                                            >
                                                <Checkbox
                                                    aria-label={model.name}
                                                    checked={model.is_selected}
                                                    disabled={model.request_mode === "unsupported" && !model.is_selected}
                                                    onCheckedChange={(checked) => toggleModel(model.code, checked === true)}
                                                />
                                                <span className="min-w-0 flex-1 truncate text-sm" title={model.name === model.code ? model.code : `${model.name}\n${model.code}`}>
                                                    {model.name}
                                                </span>
                                                <ModelIndicators model={model} />
                                            </label>
                                        ))}
                                    </div>
                                </>
                            )
                        )}

                        {isDeepSeek && (
                            <DeepSeekSuiteOptions
                                checked={suiteSearch}
                                onCheckedChange={setSuiteSearch}
                                disabled={busy || finishedRef.current}
                                hasKey={!!apiKey.trim()}
                                keyIsRef={!!parseVaultValue(apiKey.trim())}
                                vaultAvailable={vault.available}
                                currentSearch={searchServers ? searchServiceLabel(findSearchServer(searchServers)) : null}
                                error={suiteError}
                                onSkip={onClose}
                                balance={apiKey.trim() ? balance.state : null}
                            />
                        )}
                    </div>
                )}
            </CompactDialogBody>

            {step > 1 && (
                // 底部内边距 = 顶部 + 安全区；不用 .safe-bottom（未分层 CSS 会把 pb 覆盖成 0）
                <div className="flex shrink-0 items-center gap-2 border-t border-border px-4 pt-2.5 pb-[calc(0.625rem+env(safe-area-inset-bottom))] sm:px-5">
                    <Button type="button" variant="ghost" className="min-h-11 gap-1 px-3 sm:min-h-9" disabled={busy || finishedRef.current} onClick={() => setStep(step === 3 ? 2 : 1)}>
                        <ChevronLeft className="h-4 w-4" />
                        上一步
                    </Button>
                    <div className="ml-auto flex items-center gap-3">
                        {step === 3 && !finishedRef.current && (
                            <span role="status" className="text-xs text-muted-foreground">
                                {selectedCount === 0 ? "请至少选择一个模型" : `已选 ${selectedCount} 个模型`}
                            </span>
                        )}
                        {step === 2 ? (
                            <Button type="button" className="min-h-11 px-5 sm:min-h-9" disabled={busy || readingDefaults || (apiType?.value === "moss" && !apiKey.trim())} onClick={() => void submitConnection()}>
                                {busy && <Loader2 className="h-4 w-4 animate-spin" />}
                                {busy && embedded && apiType?.kind === "local" ? "正在验证智能体…" : isHttp && embedded !== "lie_flat" ? "下一步" : "完成"}
                            </Button>
                        ) : (
                            <Button type="button" className="min-h-11 px-5 sm:min-h-9" disabled={finishDisabled} onClick={() => void finish()}>
                                {busy && <Loader2 className="h-4 w-4 animate-spin" />}
                                {suiteError ? "重试" : "完成"}
                            </Button>
                        )}
                    </div>
                </div>
            )}
        </>
    );
};

export default NewProviderWizard;

/** 第三步底部「一并启用」：目前只有搜索工具；对话内联网、语音等后续能力加在这里。 */
const DeepSeekSuiteOptions: React.FC<{
    checked: boolean;
    onCheckedChange: (checked: boolean) => void;
    disabled: boolean;
    hasKey: boolean;
    keyIsRef: boolean;
    vaultAvailable: boolean;
    currentSearch: string | null;
    error: string | null;
    onSkip: () => void;
    /** 账户余额（同时说明 Key 是否可用）；没有 Key 时为 null。 */
    balance: BalanceState | null;
}> = ({ checked, onCheckedChange, disabled, hasKey, keyIsRef, vaultAvailable, currentSearch, error, onSkip, balance }) => {
    const notes: string[] = ["助手的 search_http 与 fetch_url 改用 DeepSeek Search / Fetch，按成功次数计费（每千次 5 元）。"];
    if (!hasKey) notes.push("需要先在上一步填写 API Key。");
    else if (!keyIsRef) notes.push(vaultAvailable ? "API Key 将存入凭据保险箱，模型与搜索共用同一条目。" : "此设备不支持凭据保险箱，搜索设置中会保存一份 Key。");
    if (currentSearch && currentSearch !== "DeepSeek") notes.push("当前使用 " + currentSearch + "，将改为 DeepSeek。");
    return (
        <section className="shrink-0 space-y-1.5 border-t border-border pt-3" data-aipp-slot="deepseek-suite-options">
            <div className="flex items-baseline justify-between gap-3">
                <h3 className="text-xs font-medium text-muted-foreground">一并启用</h3>
                {balance && balance.status !== "idle" && (
                    <span className="flex min-w-0 items-center gap-1 truncate text-xs text-muted-foreground" data-testid="wizard-deepseek-balance">
                        {balance.status === "done" && balance.balance.available && <Check className="h-3 w-3 shrink-0" />}
                        <span className="truncate">账户余额 {describeBalance(balance)}</span>
                    </span>
                )}
            </div>
            <label className={cn("flex items-start gap-2.5 rounded-md border border-border px-2.5 py-2", checked && hasKey && "border-foreground/40 bg-muted/60")}>
                <Checkbox
                    aria-label="同时用于搜索工具"
                    className="mt-0.5"
                    checked={checked && hasKey}
                    disabled={disabled || !hasKey}
                    onCheckedChange={(value) => onCheckedChange(value === true)}
                />
                <span className="min-w-0 flex-1">
                    <span className="block text-sm">同时用于搜索工具</span>
                    <span className="block text-xs text-muted-foreground">{notes.join(" ")}</span>
                </span>
            </label>
            {error && (
                <div role="alert" className="flex items-start gap-2 rounded-md border border-border bg-muted/40 px-2.5 py-2 text-xs">
                    <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0 text-muted-foreground" />
                    <span className="min-w-0 flex-1 break-words">
                        提供商已添加；接入搜索工具失败：{error}
                    </span>
                    <button type="button" className="shrink-0 text-muted-foreground underline underline-offset-2 hover:text-foreground" onClick={onSkip}>
                        跳过
                    </button>
                </div>
            )}
        </section>
    );
};

/** 类型卡片上的「本机已安装」「已添加」标识。 */
const TypeBadges: React.FC<{ installed: LocalAgentStatus | undefined; added: number }> = ({ installed, added }) => {
    const isInstalled = installed?.state === "installed" && (!installed.node || installed.node.ok);
    if (!isInstalled && added === 0) return null;
    return (
        <span className="mt-1 flex flex-wrap gap-1">
            {isInstalled && (
                <span className="inline-flex items-center gap-0.5 rounded border border-border px-1.5 py-px text-[11px] leading-4 text-muted-foreground">
                    <Check className="h-3 w-3" />本机已安装
                </span>
            )}
            {added > 0 && (
                <span className="inline-flex items-center rounded bg-muted px-1.5 py-px text-[11px] leading-4 text-muted-foreground">
                    已添加{added > 1 ? ` ${added} 个` : ""}
                </span>
            )}
        </span>
    );
};
