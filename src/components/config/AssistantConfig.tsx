import AssistantItemContextMenu, { type AssistantItemAction } from "./assistant/AssistantItemContextMenu";
import { useAssistantItemActions } from "@/hooks/assistant/useAssistantItemActions";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { toast } from "sonner";
import { useInView } from "motion/react";
import { invoke } from "@tauri-apps/api/core";
import { emit } from "@tauri-apps/api/event";
import { AssistantDetail, AssistantListItem } from "../../data/Assistant";
import { Bot, Settings, ClipboardPaste, Loader2, Plus } from "lucide-react";
import ButlerAvatar from "@/components/butler/ButlerAvatar";
import ButlerSortableList from "@/components/butler/ButlerSortableList";
import { ButlerAppearanceContext } from "@/components/butler/butlerAppearance";
import { useFeatureConfig } from "@/hooks/feature/useFeatureConfig";
import { Button } from "../ui/button";
import { Skeleton } from "../ui/skeleton";
import { SettingsListLoading } from "./SettingsLoading";
import { Tooltip, TooltipTrigger, TooltipContent } from "../ui/tooltip";
import { useForm } from "react-hook-form";
import { validateConfig } from "../../utils/validate";
import { PinyinFilter, usePinyinReady } from "../../utils/pinyinFilter";
import AddAssistantDialog from "./AddAssistantDialog";

// 导入公共组件
import { ConfigPageLayout, SidebarList, ListItemButton, EmptyState } from "../common";

// 导入新的 hooks 和组件
import { useAssistantTypePlugin } from "@/hooks/assistant/useAssistantTypePlugin";
import { useAssistantOperations } from "@/hooks/assistant/useAssistantOperations";
import { useAssistantFormConfig } from "@/hooks/assistant/useAssistantFormConfig";
import { useDialogStates } from "@/hooks/assistant/useDialogStates";
import { AssistantFormRenderer } from "./assistant/AssistantFormRenderer";
import { AssistantDialogs } from "./assistant/AssistantDialogs";
import { AssistantConfigApi } from "@/types/forms";
import type { LoadedPlugin } from "@/services/PluginRuntime";
import { getErrorMessage } from "@/utils/error";
import { registerConfigBeforeLeave } from "@/lib/configLeaveGuard";
import { isAssistantFormDirty } from "./assistant/assistantFormDirty";
import {
    AGENT_MODEL_OPTION_KINDS,
    buildAssistantFormValues,
    buildAssistantSaveDetail,
    collectPluginAssistantFormFields,
    fetchPluginAssistantConfigValues,
    savePluginAssistantConfigValues,
} from "./assistant/assistantEditorModel";
import {
    AlertDialog,
    AlertDialogContent,
    AlertDialogDescription,
    AlertDialogFooter,
    AlertDialogHeader,
    AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { resolveAgentDefaultSelection } from "@/utils/agentDefaults";
import type { AgentModelOption } from "@/utils/agentDefaults";

interface AssistantConfigProps {
    pluginList: LoadedPlugin[];
    navigateTo: (menuKey: string, subNav?: string) => void;
    /** 助手 id 或打开添加界面的 create。 */
    subNav?: string;
    onSubNavConsumed?: () => void;
}

function parseAssistantSubNav(subNav?: string): number | null {
    const id = Number(subNav);
    return Number.isInteger(id) && id > 0 ? id : null;
}

const emptyAppearances = new Map<string, string>();

interface AssistantRowActions {
    open: (assistant: AssistantListItem) => void;
    run: (assistant: AssistantListItem, action: AssistantItemAction) => void;
    preload: (id: number) => Promise<AssistantDetail>;
}

// 长列表保留每一行的键盘、搜索和拖动目标，复杂的矢量头像在接近可见区域时再挂载。
function DeferredAvatar({ id }: { id: number }) {
    const ref = useRef<HTMLSpanElement>(null);
    const visible = useInView(ref, { once: true, margin: "240px 0px" });
    return (
        <span ref={ref} className="inline-flex size-8 shrink-0">
            {visible && <ButlerAvatar id={id} size={32} compact figure />}
        </span>
    );
}

const AssistantRow = React.memo(function AssistantRow({ assistant, selected, switching, actions, deferAvatar }: {
    assistant: AssistantListItem;
    selected: boolean;
    switching: boolean;
    deferAvatar: boolean;
    actions: React.RefObject<AssistantRowActions>;
}) {
    const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
    const cancel = () => clearTimeout(timer.current);
    useEffect(() => cancel, []);
    const prepare = () => {
        cancel();
        if (selected) return;
        // 略过鼠标快速划过的条目。预读失败留给实际选择时重试。
        timer.current = setTimeout(() => { void actions.current.preload(assistant.id).catch(() => {}); }, 60);
    };
    return (
        <AssistantItemContextMenu assistant={assistant} onAction={(item, action) => actions.current.run(item, action)}>
            <div onMouseEnter={prepare} onMouseLeave={cancel} onFocus={prepare} onBlur={cancel}>
                <ListItemButton isSelected={selected} onClick={() => {
                    cancel();
                    actions.current.open(assistant);
                }}>
                    {deferAvatar ? <DeferredAvatar id={assistant.id} /> : <ButlerAvatar id={assistant.id} size={32} compact figure />}
                    <span className="truncate">{assistant.name}</span>
                    {switching && (
                        <span className="ml-auto animate-in fade-in [animation-delay:150ms] [animation-fill-mode:backwards]" aria-hidden>
                            <Loader2 className="size-3.5 animate-spin text-muted-foreground" />
                        </span>
                    )}
                </ListItemButton>
            </div>
        </AssistantItemContextMenu>
    );
});

function AssistantDetailsLoading({ assistant }: { assistant?: AssistantListItem }) {
    return (
        <div role="status" className="rounded-xl border bg-card py-6">
            <span className="sr-only">正在加载助手配置…</span>
            <div className="flex items-center gap-3.5 border-b px-6 pb-6">
                <div className="flex size-16 shrink-0 items-center justify-center rounded-xl bg-muted/40">
                    {assistant
                        ? <ButlerAvatar id={assistant.id} size={54} figure />
                        : <Skeleton className="size-16 rounded-xl" />}
                </div>
                <div className="min-w-0 flex-1 space-y-2">
                    {assistant
                        ? <h2 className="truncate text-lg font-semibold">{assistant.name}</h2>
                        : <Skeleton className="h-5 w-28" />}
                    <Skeleton className="h-3 w-2/3 max-w-64" />
                </div>
            </div>
            <div className="space-y-6 px-6 pt-6">
                <Skeleton className="h-9 w-full" />
                <Skeleton className="h-10 w-2/3" />
                <Skeleton className="h-32 w-full" />
            </div>
        </div>
    );
}

/** Clone form values so later edits cannot mutate the discard snapshot. */
const cloneFormSnapshot = <T extends Record<string, any>>(values: T): T =>
    structuredClone(values);

const AssistantConfig: React.FC<AssistantConfigProps> = ({ pluginList, navigateTo, subNav, onSubNavConsumed }) => {
    const form = useForm();
    const { featureConfig } = useFeatureConfig();
    const butlerEnabled = featureConfig.get("experimental")?.get("butler_experiment_enabled") === "true";
    const [leavePrompt, setLeavePromptState] = useState<null | { proceed: () => void }>(null);
    const leavePromptRef = useRef<typeof leavePrompt>(null);
    const setLeavePrompt = useCallback((prompt: typeof leavePrompt) => {
        // Update immediately so a canceled/replaced prompt cannot navigate when
        // an older save resolves before the next render.
        leavePromptRef.current = prompt;
        setLeavePromptState(prompt);
    }, []);
    useEffect(() => () => { leavePromptRef.current = null; }, []);
    /** Last loaded/saved form values — discard must restore this, not empty useForm defaults. */
    const loadedFormSnapshotRef = useRef<Record<string, unknown>>({});
    // Dirty = current values differ from the loaded/saved baseline (not RHF isDirty, see assistantFormDirty).
    // Guards evaluate it on demand; the badge state follows value changes asynchronously.
    const isFormDirtyNow = useCallback(
        () => isAssistantFormDirty(form.getValues(), loadedFormSnapshotRef.current),
        [form]
    );
    const [isDirty, setIsDirty] = useState(false);
    const [isSaving, setIsSaving] = useState(false);
    const saveInFlightRef = useRef<Promise<void> | null>(null);
    const dirtyCheckQueuedRef = useRef(false);
    const scheduleDirtyCheck = useCallback(() => {
        if (dirtyCheckQueuedRef.current) return;
        dirtyCheckQueuedRef.current = true;
        // Field registration can emit during render; never setState synchronously from it.
        queueMicrotask(() => {
            dirtyCheckQueuedRef.current = false;
            setIsDirty(isFormDirtyNow());
        });
    }, [isFormDirtyNow]);
    useEffect(
        () => form.subscribe({ formState: { values: true }, callback: scheduleDirtyCheck }),
        [form, scheduleDirtyCheck]
    );
    /** Values just loaded or saved become the clean baseline. */
    const commitFormBaseline = useCallback((values: Record<string, unknown>) => {
        loadedFormSnapshotRef.current = cloneFormSnapshot(values);
        scheduleDirtyCheck();
    }, [scheduleDirtyCheck]);
    const [searchQuery, setSearchQuery] = useState('');
    // 有搜索输入时才动态加载 pinyin-pro，加载完成后触发重新过滤
    const pinyinReady = usePinyinReady(searchQuery.trim().length > 0);
    const [pluginAssistantConfigValues, setPluginAssistantConfigValues] = useState<Record<string, string | boolean>>({});
    const [agentModelOptions, setAgentModelOptions] = useState<AgentModelOption[]>([]);
    const [agentModelLoading, setAgentModelLoading] = useState(false);
    const [agentModelError, setAgentModelError] = useState<string | null>(null);

    const {
        assistantTypes,
        assistantTypePluginMap,
        assistantTypeNameMap,
        assistantTypeCustomField,
        setAssistantTypeCustomField,
        assistantTypeCustomLabel,
        assistantTypeCustomTips,
        assistantTypeHideField,
        assistantTypeApi,
    } = useAssistantTypePlugin(pluginList);

    const {
        assistants,
        setAssistants,
        currentAssistant,
        setCurrentAssistant,
        saveAssistant,
        copyAssistant,
        deleteAssistant,
        loadAssistants,
        loadAssistantDetail,
        invalidateDetails,
        shareAssistant,
        importAssistant,
        updateAssistantInfo,
        addAssistant,
    } = useAssistantOperations();

    const {
        dialogStates,
        shareCode,
        openConfirmDeleteDialog,
        closeConfirmDeleteDialog,
        openUpdateFormDialog,
        closeUpdateFormDialog,
        openShareDialog,
        closeShareDialog,
        openImportDialog,
        closeImportDialog,
    } = useDialogStates();

    const pluginAssistantFormFields = useMemo(() => collectPluginAssistantFormFields(pluginList), [pluginList]);

    // 详情和插件配置都按助手 ID 查询。双方返回前不改动正在显示的表单。
    const loadAssistantForm = useCallback((id: number) => Promise.all([
        loadAssistantDetail(id),
        fetchPluginAssistantConfigValues(pluginAssistantFormFields, id),
    ]), [loadAssistantDetail, pluginAssistantFormFields]);

    // 助手配置 API
    const assistantConfigApi: AssistantConfigApi = useMemo(
        () => ({
            clearFieldValue: function (fieldName: string): void {
                handleConfigChange(fieldName, "", "");
            },
            changeFieldValue: function (fieldName: string, value: any, valueType: string): void {
                console.log("changeFieldValue", fieldName, value, valueType);
                handleConfigChange(fieldName, value, valueType);
            },
        }),
        [currentAssistant]
    );

    const applyAgentModelSelection = useCallback(
        (modelValue: string, effort?: string) => {
            const [modelCode, providerValue] = modelValue.split("%%");
            const providerId = Number.parseInt(providerValue, 10);
            form.setValue("agent_model", modelValue);
            if (effort !== undefined) form.setValue("reasoning_effort", effort);
            setCurrentAssistant((previous) => {
                if (!previous || !Number.isFinite(providerId) || providerId <= 0) return previous;
                const existingModel = previous.model[0];
                const nextModel = {
                    id: existingModel?.id ?? 0,
                    assistant_id: existingModel?.assistant_id ?? previous.assistant.id,
                    model_code: modelCode,
                    provider_id: providerId,
                    alias: existingModel?.alias ?? "",
                };
                if (effort === undefined) return { ...previous, model: [nextModel] };
                const configIndex = previous.model_configs.findIndex(
                    (config) => config.name === "reasoning_effort"
                );
                const nextConfig = {
                    id: configIndex >= 0 ? previous.model_configs[configIndex].id : 0,
                    assistant_id: previous.assistant.id,
                    assistant_model_id: existingModel?.id ?? 0,
                    name: "reasoning_effort",
                    value: effort,
                    value_type: "string",
                };
                const modelConfigs = configIndex >= 0
                    ? previous.model_configs.map((config, index) => index === configIndex ? nextConfig : config)
                    : [...previous.model_configs, nextConfig];
                return { ...previous, model: [nextModel], model_configs: modelConfigs };
            });
        },
        [form, setCurrentAssistant]
    );

    const modelRequest = useRef(0);
    const loadAgentModelOptions = useCallback(
        async (
            assistantDetail: AssistantDetail, agentKind: string, providerId: number | null = null,
            isCurrent: () => boolean = () => true, refreshOptionsOnly = false,
        ) => {
            const request = ++modelRequest.current;
            const isActive = () => request === modelRequest.current && isCurrent();
            const selectedProviderId = providerId ?? assistantDetail.model[0]?.provider_id ?? 0;
            if (assistantDetail.assistant.assistant_type !== 4 || selectedProviderId <= 0) {
                setAgentModelOptions([]);
                setAgentModelError(null);
                return;
            }
            setAgentModelLoading(true);
            setAgentModelError(null);
            try {
                const options = await invoke<AgentModelOption[]>("get_agent_model_options", {
                    assistantId: assistantDetail.assistant.id,
                    providerId,
                });
                if (!isActive()) return;
                const useConfiguredValues = providerId == null
                    || providerId === assistantDetail.model[0]?.provider_id;
                const configuredModel = useConfiguredValues
                    ? assistantDetail.model[0]?.model_code
                    : null;
                const configuredEffort = useConfiguredValues
                    ? assistantDetail.model_configs.find((config) => config.name === "reasoning_effort")?.value
                    : null;
                const ownOptions = options.filter(option => option.provider_id === selectedProviderId);
                setAgentModelOptions(ownOptions);
                // 目录变化不能覆盖用户尚未保存的选择，也不能把编辑中的表单标为已保存。
                if (refreshOptionsOnly) return;
                const selection = resolveAgentDefaultSelection(
                    ownOptions,
                    configuredModel,
                    configuredEffort,
                );
                if (selection.model) {
                    const genericEffort = ["claude_sdk", "antigravity"].includes(agentKind) ? undefined : selection.effort;
                    applyAgentModelSelection(selection.model.code, genericEffort);
                    // 加载时自动解析的默认模型/推理强度属于已加载状态，不是用户编辑
                    if (providerId == null) {
                        commitFormBaseline({
                            ...loadedFormSnapshotRef.current,
                            agent_model: selection.model.code,
                            ...(genericEffort !== undefined && { reasoning_effort: genericEffort }),
                        });
                    }
                }
            } catch (error) {
                if (!isActive()) return;
                const message = `无法读取 Agent 默认配置：${getErrorMessage(error)}`;
                setAgentModelOptions([]);
                setAgentModelError(message);
                toast.error(message);
            } finally {
                if (isActive()) setAgentModelLoading(false);
            }
        },
        [applyAgentModelSelection, commitFormBaseline]
    );

    const launchArgsDrafts = useRef(new Map<number, string>());
    const handleAgentProviderChange = useCallback(
        (providerValue: string, apiType?: string) => {
            const providerId = Number.parseInt(providerValue, 10);
            ++modelRequest.current;
            setAgentModelLoading(false);
            form.setValue("agent_model", "");
            form.setValue("acp_provider", providerValue);
            // Drafts live only for this edit. Never send one CLI's options to another provider.
            const previousId = currentAssistant?.model[0]?.provider_id;
            if (previousId && previousId !== providerId) {
                launchArgsDrafts.current.set(previousId, form.getValues("acp_additional_args") ?? "");
            }
            if (apiType === "cursor" || previousId !== providerId) {
                const args = apiType === "cursor" ? "" : launchArgsDrafts.current.get(providerId) ?? "";
                form.setValue("acp_additional_args", args);
            }
            setAgentModelOptions([]);
            setAgentModelError(null);
            setCurrentAssistant((previous) => {
                if (!previous || !Number.isFinite(providerId) || providerId <= 0) return previous;
                const existingModel = previous.model[0];
                return {
                    ...previous,
                    model: [{
                        id: existingModel?.id ?? 0,
                        assistant_id: existingModel?.assistant_id ?? previous.assistant.id,
                        model_code: "",
                        provider_id: providerId,
                        alias: existingModel?.alias ?? "",
                    }],
                };
            });
            if (apiType === "codex_app_server") {
                form.setValue("codex_approval_policy", "default");
                form.setValue("codex_sandbox", "default");
                form.setValue("codex_approvals_reviewer", "default");
            }
            if (
                AGENT_MODEL_OPTION_KINDS.includes(apiType ?? "")
                && currentAssistant
                && Number.isFinite(providerId)
                && providerId > 0
            ) {
                void loadAgentModelOptions(currentAssistant, apiType ?? "", providerId);
            }
        },
        [currentAssistant, form, loadAgentModelOptions, setCurrentAssistant]
    );

    const [listState, setListState] = useState<"loading" | "ready" | "error">("loading");
    const [opening, setOpening] = useState<{ assistant: AssistantListItem; failed?: boolean } | null>(null);
    const [addOpen, setAddOpen] = useState(false);
    const [mobileDetailRequest, setMobileDetailRequest] = useState(0);
    const openAddAssistant = useCallback(() => {
        if (isFormDirtyNow()) {
            setLeavePrompt({ proceed: () => setAddOpen(true) });
            return;
        }
        setAddOpen(true);
    }, [isFormDirtyNow, setLeavePrompt]);
    useEffect(() => {
        if (subNav !== "create") return;
        openAddAssistant();
        onSubNavConsumed?.();
    }, [subNav, openAddAssistant, onSubNavConsumed]);
    // 打开设置时指定的助手。在渲染阶段写入，这样列表请求返回时一定读得到；
    // 不要在副作用里立刻清掉父组件传来的 subNav，否则开发模式重放副作用后第二次只会选中第一个助手。
    const requestedAssistantIdRef = useRef<number | null>(null);
    const choosingAssistantIdRef = useRef<number | null>(null);
    const requestedFromProp = parseAssistantSubNav(subNav);
    if (requestedFromProp != null) requestedAssistantIdRef.current = requestedFromProp;

    // Only explicit selections invalidate a refresh. Its own fallback selection
    // must finish loading plugin values and resetting the form.
    const [selectionRevision, setSelectionRevision] = useState(0);
    const selectionRequestRef = useRef(0);
    const invalidateSelection = useCallback(() => {
        selectionRequestRef.current += 1;
        setOpening(null);
        setSelectionRevision((revision) => revision + 1);
    }, []);
    // 选择助手
    const handleChooseAssistant = useCallback(
        (assistant: AssistantListItem, force = false, isCurrent: () => boolean = () => true) => {
            if (force || !currentAssistant || currentAssistant.assistant.id !== assistant.id) {
                const request = ++selectionRequestRef.current;
                const switching = currentAssistant?.assistant.id !== assistant.id;
                if (switching) setOpening({ assistant });
                if (!force) setSelectionRevision((revision) => revision + 1);
                const isSelectionCurrent = () => request === selectionRequestRef.current && isCurrent();
                return loadAssistantForm(assistant.id).then(async ([assistantDetail, pluginConfigValues]) => {
                    if (!isSelectionCurrent()) return;
                    launchArgsDrafts.current.clear();
                    form.reset(buildAssistantFormValues(assistantDetail, assistantTypeCustomField, pluginConfigValues));
                    commitFormBaseline(form.getValues());
                    setCurrentAssistant(assistantDetail);
                    setPluginAssistantConfigValues(pluginConfigValues);
                    setOpening(null);
                    if (switching) {
                        setAgentModelOptions([]);
                        setAgentModelError(null);
                        setAgentModelLoading(false);
                    }
                    if (
                        assistantDetail.assistant.assistant_type === 4
                        && (assistantDetail.model[0]?.provider_id ?? 0) > 0
                    ) {
                        const providerRequest = ++modelRequest.current;
                        try {
                            const runtime = await invoke<{ agent_kind: string }>("get_agent_runtime_info", {
                                assistantId: assistantDetail.assistant.id,
                            });
                            if (!isSelectionCurrent() || providerRequest !== modelRequest.current) return;
                            if (AGENT_MODEL_OPTION_KINDS.includes(runtime.agent_kind)) {
                                await loadAgentModelOptions(assistantDetail, runtime.agent_kind, null, isSelectionCurrent);
                            }
                        } catch (error) {
                            if (!isSelectionCurrent() || providerRequest !== modelRequest.current) return;
                            setAgentModelError(`无法识别 Agent 提供商：${getErrorMessage(error)}`);
                        }
                    }
                    if (!isSelectionCurrent()) return;
                    setAssistantTypeCustomField([]);
                    const plugin = assistantTypePluginMap.get(assistantDetail.assistant.assistant_type);
                    plugin?.onAssistantTypeSelect?.(assistantTypeApi);
                }).catch(error => {
                    if (!isSelectionCurrent()) return;
                    if (!switching) throw error;
                    setOpening({ assistant, failed: true });
                });
            }
        },
        [
            currentAssistant,
            assistantTypeCustomField,
            assistantTypePluginMap,
            assistantTypeApi,
            form,
            loadAssistantForm,
            setCurrentAssistant,
            loadAgentModelOptions,
            commitFormBaseline,
        ]
    );

    // 列表返回后即可搜索和选择。首项的详情、插件配置和 Agent 型号都不阻塞列表。
    const retryList = useDataRefresh({
        events: [],
        initial: true,
        onInvalidate: () => setListState("loading"),
        refresh: async isCurrent => {
            const revision = selectionRequestRef.current;
            const unchanged = () => isCurrent() && revision === selectionRequestRef.current;
            const list = await loadAssistants(unchanged);
            if (!isCurrent()) return;
            setListState("ready");
            if (!unchanged() || !list.length) return;
            const requested = requestedAssistantIdRef.current;
            const target = list.find(item => item.id === requested) ?? list[0];
            choosingAssistantIdRef.current = target.id;
            void handleChooseAssistant(target, true, isCurrent);
        },
        onError: () => setListState("error"),
    });

    const finishAssistantNavigation = useCallback((id: number) => {
        requestedAssistantIdRef.current = null;
        choosingAssistantIdRef.current = null;
        void emit("config-assistant-ready", { assistantId: id });
        onSubNavConsumed?.();
    }, [onSubNavConsumed]);

    // 窗口已经停在助手页时再收到导航。同一个编号只加载一次，避免先画出一个助手再跳到另一个。
    useEffect(() => {
        const id = parseAssistantSubNav(subNav);
        if (id == null || listState !== "ready") return;
        if (Number(currentAssistant?.assistant.id) === id) {
            setMobileDetailRequest(value => value + 1);
            finishAssistantNavigation(id);
            return;
        }
        const assistant = assistants.find(item => Number(item.id) === id);
        if (!assistant) {
            toast.error(`设置里没有编号为 ${id} 的助手，已打开助手列表`);
            finishAssistantNavigation(id);
            return;
        }
        if (isFormDirtyNow() && currentAssistant) {
            setLeavePrompt({ proceed: () => { void handleChooseAssistant(assistant, true); } });
            finishAssistantNavigation(id);
            return;
        }
        if (choosingAssistantIdRef.current === id) return;
        choosingAssistantIdRef.current = id;
        void handleChooseAssistant(assistant, true);
    }, [subNav, listState, assistants, currentAssistant, handleChooseAssistant, isFormDirtyNow, finishAssistantNavigation]);


    useEffect(() => {
        return registerConfigBeforeLeave((proceed) => {
            if (!isFormDirtyNow()) {
                proceed();
                return;
            }
            setLeavePrompt({ proceed });
        });
    }, [isFormDirtyNow]);

    // 窄窗口打开详情会卸载列表。按设置页的生命周期保留即时排序和待保存的操作。
    const orderWrites = useRef(Promise.resolve());
    const refreshOrder = useDataRefresh({
        events: ["assistant_order_changed"],
        refresh: async isCurrent => {
            const pending = orderWrites.current;
            await pending;
            const stillCurrent = () => isCurrent() && pending === orderWrites.current;
            if (stillCurrent()) await loadAssistants(stillCurrent);
        },
    });
    const reorderAssistants = useCallback((order: string[]) => {
        const positions = new Map(order.map((id, index) => [id, index]));
        const position = (assistant: AssistantListItem) => positions.get(`assistant:${assistant.id}`) ?? order.length;
        setAssistants(previous => [...previous].sort((a, b) => position(a) - position(b)));
        orderWrites.current = orderWrites.current
            .then(() => invoke<void>("save_butler_contact_order", { order, assistantsOnly: true }))
            .catch(error => {
                toast.error(`保存助手顺序失败：${String(error)}`);
                refreshOrder();
            });
    }, [refreshOrder, setAssistants]);

    useDataRefresh({
        events: ["assistant_list_changed", "llm_provider_changed", "mcp_state_changed"],
        identity: selectionRevision,
        onInvalidate: invalidateDetails,
        refresh: async (isCurrent) => {
            const list = await loadAssistants(isCurrent);
            if (!isCurrent()) return;
            if (isFormDirtyNow() && currentAssistant) {
                toast.warning("助手配置已更新，未保存的编辑已保留；保存或切换助手后可重新加载。");
                return;
            }
            const requested = requestedAssistantIdRef.current ?? opening?.assistant.id;
            const selected = (requested == null ? undefined : list.find(assistant => Number(assistant.id) === requested))
                ?? list.find((a) => a.id === currentAssistant?.assistant.id)
                ?? list[0];
            if (selected) await handleChooseAssistant(selected, true, () => isCurrent() && !isFormDirtyNow());
            else {
                selectionRequestRef.current += 1;
                setOpening(null);
                setCurrentAssistant(null);
                setPluginAssistantConfigValues({});
                form.reset({});
                commitFormBaseline({});
            }
        },
        onError: (error) => toast.error(`同步后刷新助手配置失败: ${getErrorMessage(error)}`),
    });

    // 修改配置
    const handleConfigChange = useCallback(
        (key: string, value: string | boolean, value_type: string) => {
            console.log("handleConfigChange", key, value, value_type, currentAssistant);
            if (currentAssistant) {
                const index = currentAssistant.model_configs.findIndex((config) => config.name === key);
                const { isValid, parsedValue } = validateConfig(value, value_type);
                if (!isValid) return;

                // 更新表单值
                form.setValue(key, parsedValue);

                // 更新模型配置
                setCurrentAssistant((prev) => {
                    if (!prev) return prev;
                    const newConfigs =
                        index !== -1
                            ? prev.model_configs.map((config, i) =>
                                i === index
                                    ? {
                                        ...config,
                                        value: parsedValue.toString(),
                                    }
                                    : config
                            )
                            : [
                                ...prev.model_configs,
                                {
                                    name: key,
                                    value: parsedValue.toString(),
                                    value_type: value_type,
                                    id: 0,
                                    assistant_id: prev.assistant.id,
                                    assistant_model_id: prev.model[0]?.id ?? 0,
                                },
                            ];
                    return { ...prev, model_configs: newConfigs };
                });
            }
        },
        [currentAssistant, form, setCurrentAssistant]
    );

    // 修改 prompt
    const handlePromptChange = useCallback(
        (value: string) => {
            if (!currentAssistant?.prompts.length) return;
            form.setValue("prompt", value, { shouldDirty: true });

            setCurrentAssistant((prev) => {
                if (!prev) return prev;
                return {
                    ...prev,
                    prompts: [
                        {
                            ...prev.prompts[0],
                            prompt: value,
                        },
                    ],
                };
            });
        },
        [currentAssistant, form, setCurrentAssistant]
    );

    const handlePluginConfigChange = useCallback(
        (formKey: string, value: string | boolean) => {
            form.setValue(formKey, value);
            setPluginAssistantConfigValues((prev) => ({
                ...prev,
                [formKey]: value,
            }));
        },
        [form]
    );

    // 使用新的 hook 生成表单配置
    const { formConfig, agentProvider } = useAssistantFormConfig({
        currentAssistant,
        assistantTypeNameMap,
        assistantTypeCustomField,
        assistantTypeCustomLabel,
        assistantTypeCustomTips,
        assistantTypeHideField,
        navigateTo,
        onConfigChange: handleConfigChange,
        onPromptChange: handlePromptChange,
        pluginAssistantFormFields,
        pluginAssistantConfigValues,
        onPluginConfigChange: handlePluginConfigChange,
        agentModelOptions,
        agentModelLoading,
        agentModelError,
        onAgentProviderChange: handleAgentProviderChange,
        onAgentModelChange: applyAgentModelSelection,
    });

    useDataRefresh({
        events: ["codex-models-changed"],
        identity: `${currentAssistant?.assistant.id}:${agentProvider?.id}`,
        refresh: async (isCurrent) => {
            if (!currentAssistant || agentProvider?.api_type !== "codex_app_server") return;
            await loadAgentModelOptions(currentAssistant, agentProvider.api_type, agentProvider.id, isCurrent, true);
        },
    });

    // 保存助手 — returns a Promise so leave-save can await before proceed
    const performAssistantFormSave = useCallback(async () => {
        if (!currentAssistant) return;

        const values = cloneFormSnapshot(form.getValues());
        const selection = selectionRequestRef.current;
        const isSameSelection = () => selection === selectionRequestRef.current;
        const canRefreshSavedValues = () => isSameSelection() && !isAssistantFormDirty(form.getValues(), values);

        try {
            // Older Cursor assistants can still contain a hidden CLI option.
            const payload = agentProvider?.api_type === "cursor" && values.acp_additional_args
                ? { ...values, acp_additional_args: "" }
                : values;
            await saveAssistant(buildAssistantSaveDetail(currentAssistant, payload, assistantTypeCustomField));
            await savePluginAssistantConfigValues(pluginAssistantFormFields, currentAssistant.assistant.id, values);
            toast.success("保存成功");
            // Only the submitted values were persisted. Later edits stay dirty and must
            // not be replaced by a delayed detail/plugin refresh.
            if (isSameSelection()) commitFormBaseline(values);
            if (canRefreshSavedValues()) {
                launchArgsDrafts.current.clear();
                const [detail, pluginValues] = await loadAssistantForm(currentAssistant.assistant.id);
                if (!canRefreshSavedValues()) return;
                setCurrentAssistant(detail);
                setPluginAssistantConfigValues(pluginValues);
            }
        } catch (error) {
            toast.error("保存失败: " + error);
            throw error;
        }
    }, [currentAssistant, agentProvider, form, saveAssistant, assistantTypeCustomField, loadAssistantForm, setCurrentAssistant, pluginAssistantFormFields, commitFormBaseline]);

    // Every save entry point shares one in-flight operation, including leave-save.
    const handleAssistantFormSave = useCallback((): Promise<void> => {
        if (saveInFlightRef.current) return saveInFlightRef.current;
        setIsSaving(true);
        const pending = performAssistantFormSave().finally(() => {
            saveInFlightRef.current = null;
            setIsSaving(false);
        });
        saveInFlightRef.current = pending;
        return pending;
    }, [performAssistantFormSave]);

    // 删除助手
    const handleDelete = useCallback(() => {
        invalidateSelection();
        deleteAssistant()
            .then((result) => {
                if (result.shouldSelectFirst && result.assistants.length > 0) {
                    handleChooseAssistant(result.assistants[0]);
                }
                closeConfirmDeleteDialog();
            })
            .catch(() => {
                // 错误已在 hook 中处理
            });
    }, [deleteAssistant, closeConfirmDeleteDialog, handleChooseAssistant, invalidateSelection]);

    const handleCopyAssistant = useCallback(async () => {
        invalidateSelection();
        const copied = await copyAssistant();
        invalidateSelection();
        await handleChooseAssistant(copied.assistant, true);
    }, [copyAssistant, handleChooseAssistant, invalidateSelection]);

    // 添加新助手处理：向导可能已保存高级/扩展配置，按正常选择流程加载助手详情与插件配置
    const handleAssistantAdded = useCallback(
        (assistantDetail: AssistantDetail) => {
            invalidateSelection();
            addAssistant(assistantDetail);
            // 向导可能在首次列表请求返回之前完成，保留新增项的选择并补齐其他助手。
            if (listState !== "ready") {
                setListState("ready");
                void loadAssistants().catch(() => undefined);
            }
            void handleChooseAssistant(assistantDetail.assistant, true);
            setMobileDetailRequest(value => value + 1);
        },
        [addAssistant, invalidateSelection, handleChooseAssistant, listState, loadAssistants]
    );

    // 分享助手
    const handleShareAssistant = useCallback(async () => {
        try {
            const code = await shareAssistant();
            openShareDialog(code);
        } catch (error) {
            // 错误已在 hook 中处理
        }
    }, [shareAssistant, openShareDialog]);

    const openAssistant = (assistant: AssistantListItem) => {
        const proceed = () => {
            if (requestedFromProp != null && requestedFromProp !== assistant.id) {
                requestedAssistantIdRef.current = null;
                choosingAssistantIdRef.current = null;
                onSubNavConsumed?.();
            }
            if (opening && currentAssistant?.assistant.id === assistant.id) {
                invalidateSelection();
            } else if (opening?.assistant.id !== assistant.id || opening.failed) {
                void handleChooseAssistant(assistant, !!opening?.failed);
            }
            setMobileDetailRequest(value => value + 1);
        };
        if (isFormDirtyNow() && currentAssistant && currentAssistant.assistant.id !== assistant.id) {
            setLeavePrompt({ proceed });
            return;
        }
        proceed();
    };

    const handleLeaveSave = useCallback(async () => {
        const prompt = leavePromptRef.current;
        if (!prompt) return;
        try {
            await handleAssistantFormSave();
            // Cancellation or a newer destination supersedes this leave request.
            if (leavePromptRef.current !== prompt || isFormDirtyNow()) return;
            setLeavePrompt(null);
            prompt.proceed();
        } catch {
            // Stay on the page with the dialog open; toast already shown by save.
        }
    }, [handleAssistantFormSave, isFormDirtyNow, setLeavePrompt]);

    const handleDiscardForm = useCallback(() => {
        launchArgsDrafts.current.clear();
        // Fresh clone: RHF can mutate the values object passed into reset().
        form.reset(cloneFormSnapshot(loadedFormSnapshotRef.current));
        scheduleDirtyCheck();
        // The provider also determines visible fields and the asynchronous model list.
        if (currentAssistant?.assistant.assistant_type === 4
            && String(currentAssistant.model[0]?.provider_id) !== loadedFormSnapshotRef.current.acp_provider) {
            ++modelRequest.current;
            void handleChooseAssistant(currentAssistant.assistant, true, () => !isFormDirtyNow());
        }
    }, [form, scheduleDirtyCheck, currentAssistant, handleChooseAssistant, isFormDirtyNow]);

    const handleLeaveDiscard = useCallback(() => {
        const proceed = leavePrompt?.proceed;
        setLeavePrompt(null);
        handleDiscardForm();
        proceed?.();
    }, [leavePrompt, handleDiscardForm]);

    // 新增按钮组件
    const addButton = useMemo(
        () => (
            <div className="flex gap-2">
                <Button iconLabel="添加助手" onClick={openAddAssistant}
                    className="gap-2 bg-primary hover:bg-primary/90 text-primary-foreground shadow-sm hover:shadow-md transition-all">
                    <Plus className="h-4 w-4" />
                </Button>
                <Tooltip delayDuration={500}>
                    <TooltipTrigger asChild>
                        <Button
                            variant="outline"
                            onClick={openImportDialog}
                            iconLabel="导入助手"
                            className="shadow-sm hover:shadow-md transition-all"
                        >
                            <ClipboardPaste className="h-4 w-4" />
                        </Button>
                    </TooltipTrigger>
                    <TooltipContent>导入助手</TooltipContent>
                </Tooltip>
            </div>
        ),
        [openAddAssistant, openImportDialog]
    );

    // 按搜索词过滤助手（支持拼音）
    const hiddenAssistants = useMemo(() => {
        const hidden = new Set<number>();
        if (searchQuery.trim()) {
            for (const assistant of assistants) {
                if (!PinyinFilter.matches(assistant.name, searchQuery)) hidden.add(assistant.id);
            }
        }
        return hidden;
    }, [assistants, searchQuery, pinyinReady]);

    const itemActions = useAssistantItemActions({
        onCopied: async detail => {
            invalidateSelection();
            await loadAssistants();
            await handleChooseAssistant(detail.assistant, true);
        },
    });
    const handleItemAction = (assistant: AssistantListItem, action: AssistantItemAction) => {
        const proceed = () => { void itemActions.run(assistant, action); };
        if (isFormDirtyNow()) { setLeavePrompt({ proceed }); return; }
        proceed();
    };

    const selected = opening?.assistant ?? currentAssistant?.assistant;
    const switchingId = currentAssistant && !opening?.failed ? opening?.assistant.id : undefined;
    // 表单编辑时保持排序列表不变。点击和右键操作始终使用最新的选择和未保存检查。
    const actions = useRef<AssistantRowActions>({ open: openAssistant, run: handleItemAction, preload: loadAssistantDetail });
    React.useLayoutEffect(() => {
        actions.current = { open: openAssistant, run: handleItemAction, preload: loadAssistantDetail };
    });
    const assistantList = useMemo(() => (
        <ButlerSortableList onReorderAssistants={reorderAssistants} rows={assistants.map((assistant, index) => ({
            id: `assistant:${assistant.id}`,
            label: assistant.name,
            hidden: hiddenAssistants.has(assistant.id),
            content: <AssistantRow assistant={assistant} selected={selected?.id === assistant.id}
                deferAvatar={index >= 20 && !hiddenAssistants.size && typeof IntersectionObserver !== "undefined"}
                switching={switchingId === assistant.id} actions={actions} />,
        }))} />
    ), [assistants, hiddenAssistants, selected?.id, switchingId, reorderAssistants]);
    const sidebar = (
        <SidebarList title="助手列表" description="选择助手进行配置" icon={<Bot className="h-5 w-5" />} addButton={addButton}
            searchValue={searchQuery} onSearchChange={setSearchQuery} searchPlaceholder="搜索助手...">
            {listState === "loading" && <SettingsListLoading label="正在加载助手列表" />}
            {listState === "error" && <Button variant="outline" onClick={retryList}>重新加载助手列表</Button>}
            {listState === "ready" && assistantList}
            {assistants.length > 0 && hiddenAssistants.size === assistants.length &&
                <p className="py-4 text-center text-sm text-muted-foreground">没有匹配的助手</p>}
        </SidebarList>
    );

    // 右侧内容 - 使用 useMemo 避免重复创建（必须在条件返回之前）
    const content = useMemo(() => currentAssistant ? (
        <AssistantFormRenderer
            butlerEnabled={butlerEnabled}
            currentAssistant={currentAssistant}
            formConfig={formConfig}
            form={form}
            isDirty={isDirty}
            isSaving={isSaving}
            isSwitching={!!opening}
            assistantConfigApi={assistantConfigApi}
            onSave={() => { void handleAssistantFormSave().catch(() => undefined); }}
            onDiscard={handleDiscardForm}
            onCopy={currentAssistant.assistant.id === 1 ? undefined : handleCopyAssistant}
            onDelete={currentAssistant.assistant.id === 1 ? undefined : openConfirmDeleteDialog}
            onEdit={openUpdateFormDialog}
            onShare={handleShareAssistant}
            navigateTo={navigateTo}
        />
    ) : (
        <EmptyState
            icon={<Settings className="h-8 w-8 text-muted-foreground" />}
            title="选择一个助手"
            description="从左侧列表中选择一个助手开始配置"
        />
    ), [currentAssistant, formConfig, form, isDirty, isSaving, opening, assistantConfigApi, handleAssistantFormSave, handleDiscardForm, handleCopyAssistant, openConfirmDeleteDialog, openUpdateFormDialog, handleShareAssistant, navigateTo, butlerEnabled]);

    const leaveDialog = (
        <>{itemActions.dialogs}<AlertDialog open={!!leavePrompt} onOpenChange={(open) => { if (!open) setLeavePrompt(null); }}>
            <AlertDialogContent className="flex flex-col gap-0 overflow-hidden p-0 sm:max-w-md" data-aipp-slot="assistant-leave-dialog">
                <AlertDialogHeader className="border-b border-border px-4 py-3 text-left sm:px-5">
                    <AlertDialogTitle className="text-base font-semibold">有未保存的助手配置</AlertDialogTitle>
                </AlertDialogHeader>
                <div className="px-4 py-4 sm:px-5">
                    <AlertDialogDescription className="text-sm leading-relaxed text-muted-foreground">
                        离开当前页或切换助手前，请选择保存或放弃更改。未保存时界面上的模型选择不会写入实际请求。
                    </AlertDialogDescription>
                </div>
                <AlertDialogFooter className="flex-row items-center justify-end gap-2 border-t border-border bg-background px-4 pt-2.5 pb-[calc(0.625rem+env(safe-area-inset-bottom))] sm:px-5">
                    <Button type="button" variant="outline" className="min-h-11 px-4 sm:min-h-9" onClick={() => setLeavePrompt(null)}>取消</Button>
                    <Button type="button" variant="secondary" className="min-h-11 px-4 sm:min-h-9" disabled={isSaving} onClick={handleLeaveDiscard}>放弃</Button>
                    <Button type="button" className="min-h-11 px-5 sm:min-h-9" disabled={isSaving} onClick={() => { void handleLeaveSave(); }}>{isSaving ? "保存中…" : "保存"}</Button>
                </AlertDialogFooter>
            </AlertDialogContent>
        </AlertDialog></>
    );

    const addDialog = (
        <AddAssistantDialog open={addOpen} onOpenChange={setAddOpen} assistantTypes={assistantTypes}
            onAssistantAdded={handleAssistantAdded} pluginList={pluginList} navigateTo={navigateTo} />
    );

    // 空状态
    if (listState === "ready" && assistants.length === 0) {
        return (
            <>
                <ConfigPageLayout
                    sidebar={null}
                    content={
                        <EmptyState
                            icon={<Bot className="h-8 w-8 text-muted-foreground" />}
                            title="还没有配置助手"
                            description="创建你的第一个AI助手，开始享受个性化的智能对话体验"
                            action={addButton}
                        />
                    }
                />

                <AssistantDialogs
                    dialogStates={dialogStates}
                    shareCode={shareCode}
                    currentAssistant={currentAssistant}
                    onConfirmDelete={handleDelete}
                    onCancelDelete={closeConfirmDeleteDialog}
                    onSave={saveAssistant}
                    onAssistantUpdated={updateAssistantInfo}
                    onImportAssistant={importAssistant}
                    onCloseUpdateForm={closeUpdateFormDialog}
                    onCloseShare={closeShareDialog}
                    onCloseImport={closeImportDialog}
                />
                {leaveDialog}
                {addDialog}
            </>
        );
    }

    let details = content;
    if (opening?.failed) {
        details = <div role="alert" className="flex items-center gap-3 p-6">
            读取「{opening.assistant.name}」配置失败
            <Button variant="outline" onClick={() => openAssistant(opening.assistant)}>重试</Button>
        </div>;
    } else if (listState === "error") {
        details = <p role="alert" className="p-6 text-sm text-muted-foreground">读取助手列表失败</p>;
    } else if (!currentAssistant && (listState === "loading" || opening || requestedFromProp != null)) {
        details = <AssistantDetailsLoading assistant={opening?.assistant} />;
    }

    return (
        <>
            <ButlerAppearanceContext.Provider value={featureConfig.get("butler_appearance") ?? emptyAppearances}>
                <ConfigPageLayout
                    sidebar={sidebar}
                    content={details}
                    selectPlaceholder="选择助手"
                    sidebarSelection={{
                        label: selected?.name ?? "",
                        icon: selected && <ButlerAvatar id={selected.id} size={28} compact figure />,
                    }}
                    addButton={addButton}
                    mobileDetailRequest={mobileDetailRequest}
                />
            </ButlerAppearanceContext.Provider>

            <AssistantDialogs
                dialogStates={dialogStates}
                shareCode={shareCode}
                currentAssistant={currentAssistant}
                onConfirmDelete={handleDelete}
                onCancelDelete={closeConfirmDeleteDialog}
                onSave={saveAssistant}
                onAssistantUpdated={updateAssistantInfo}
                onImportAssistant={importAssistant}
                onCloseUpdateForm={closeUpdateFormDialog}
                onCloseShare={closeShareDialog}
                onCloseImport={closeImportDialog}
            />

            {leaveDialog}
            {addDialog}
        </>
    );
};

export default AssistantConfig;
