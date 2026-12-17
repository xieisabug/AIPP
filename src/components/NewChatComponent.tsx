import { openOnboarding, useOnboardingEntry } from "./onboarding/OnboardingSetup";
import { askModel } from "./onboarding/onboardingService";
import AskWindowPrepare from "./AskWindowPrepare";
import {
    DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuRadioGroup,
    DropdownMenuRadioItem, DropdownMenuSeparator, DropdownMenuTrigger,
} from "./ui/dropdown-menu";
import {
    Dialog,
    CompactDialogContent,
    CompactDialogHeader,
    CompactDialogBody,
    CompactDialogFooter,
} from "./ui/dialog";
import { Popover, PopoverContent, PopoverTrigger } from "./ui/popover";
import { Button } from "./ui/button";
import { useIsMobile } from "../hooks/use-mobile";
import { useIsMobilePlatform } from "../hooks/use-platform";
import { isMobileExecutableAssistantType } from "../lib/mobileUnsupported";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { navigateMobileConfig } from "@/mobile/navigation";
import { AlertTriangle, Check, ChevronDown, Cpu, Brain, CircleAlert, FolderGit2, FolderOpen, FolderPlus, FolderTree, GitBranch, GitFork, Plus, X } from "lucide-react";
import { newWorkspaceDirectories, selectWorkspaceDirectories, workspaceAddMessage, workspacePathKey } from "@/utils/workspaceDirectories";
import type {
    AssistantWorkspacesPreview,
    ConversationWorkspaceInput,
    RepoWorktreeList,
    WorkspaceEntryInfo,
} from "@/data/AgentWorkspace";
import WorktreeCreateDialog from "./workspace/WorktreeCreateDialog";
import { useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import { getErrorMessage } from "@/utils/error";
import { resolveAgentDefaultSelection } from "@/utils/agentDefaults";
import type { AgentModelOption } from "@/utils/agentDefaults";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import { resolveSetupGuide, type SetupGuide } from "@/utils/newChatSetupGuide";

interface AssistantListItem {
    id: number;
    name: string;
    assistant_type?: number;
}

interface AgentSelectOption {
    value: string;
    label: string;
}

interface AgentCompactSelectProps {
    value: string;
    options: AgentSelectOption[];
    placeholder: string;
    icon: ReactNode;
    disabled?: boolean;
    onChange: (value: string) => void;
}

function AgentCompactSelect({ value, options, placeholder, icon, disabled, onChange }: AgentCompactSelectProps) {
    const [open, setOpen] = useState(false);
    const currentLabel = options.find((option) => option.value === value)?.label ?? (value || placeholder);

    return (
        <Popover open={open} onOpenChange={setOpen}>
            <PopoverTrigger asChild>
                <button
                    type="button"
                    disabled={disabled}
                    className="flex h-8 min-w-0 flex-1 items-center gap-1.5 rounded-md px-2 text-xs text-muted-foreground outline-none transition-colors hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-50"
                    aria-label={placeholder}
                >
                    <span className="shrink-0 text-foreground/70">{icon}</span>
                    <span className="min-w-0 flex-1 truncate text-left">{currentLabel}</span>
                    <ChevronDown className="h-3.5 w-3.5 shrink-0 opacity-60" />
                </button>
            </PopoverTrigger>
            <PopoverContent align="start" className="w-56 p-1">
                {options.map((option) => {
                    const selected = option.value === value;
                    return (
                        <button
                            key={option.value}
                            type="button"
                            className={`flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left text-sm outline-none hover:bg-accent hover:text-accent-foreground ${selected ? "bg-accent text-accent-foreground" : ""}`}
                            onClick={() => {
                                onChange(option.value);
                                setOpen(false);
                            }}
                        >
                            <span className="min-w-0 flex-1 truncate">{option.label}</span>
                            {selected ? <Check className="h-4 w-4 shrink-0" /> : null}
                        </button>
                    );
                })}
            </PopoverContent>
        </Popover>
    );
}

interface SetupGuideNoticeProps {
    guide: SetupGuide;
    /** 移动平台保留 44px 触控高度，桌面用常规小按钮 */
    touchFriendly: boolean;
    onConfigureProviders: () => void;
    onConfigureAssistant: () => void;
}

/** 配置不完整时紧贴助手选择器显示的提示卡：说明原因 + 修复入口。 */
function SetupGuideNotice({ guide, touchFriendly, onConfigureProviders, onConfigureAssistant }: SetupGuideNoticeProps) {
    const canOpen = useOnboardingEntry(!touchFriendly);
    const buttonClassName = touchFriendly ? "min-h-11" : undefined;
    const primary = guide.primary === "providers"
        ? { label: "配置模型提供商", onClick: onConfigureProviders }
        : { label: guide.kind === "no_assistant" ? "创建助手" : "配置助手", onClick: onConfigureAssistant };
    // 助手模型失效也可能是所属提供商被停用，重新启用提供商同样能修好，所以多给一个次要入口；
    // 其余情况只有一个修复方向，不放无关按钮。
    const showProviderShortcut = guide.kind === "assistant_model_invalid";

    return (
        <div
            role="status"
            className="mt-3 flex w-88 max-w-full flex-col gap-3 rounded-lg border bg-background/80 p-3 text-left"
            data-aipp-slot="chat-new-conversation-setup-guide"
        >
            <div className="flex items-start gap-2">
                <CircleAlert className="mt-0.5 h-4 w-4 shrink-0 text-muted-foreground" aria-hidden />
                <div className="min-w-0 space-y-0.5">
                    <p className="text-sm leading-5 font-medium text-foreground">{guide.title}</p>
                    <p className="text-xs leading-5 text-muted-foreground">{guide.detail}</p>
                </div>
            </div>
            <div className="flex flex-wrap justify-end gap-2">
                {canOpen && <Button size="sm" variant="outline" onClick={openOnboarding}>首次使用引导</Button>}
                {showProviderShortcut ? (
                    <Button type="button" size="sm" variant="outline" className={buttonClassName} onClick={onConfigureProviders}>
                        配置模型提供商
                    </Button>
                ) : null}
                <Button type="button" size="sm" className={buttonClassName} onClick={primary.onClick}>
                    {primary.label}
                </Button>
            </div>
        </div>
    );
}

interface NewChatComponentProps {
    quickChat?: boolean;
    selectedText: string;
    selectedAssistant: number;
    setSelectedAssistant: (assistantId: number) => void;
    assistants: AssistantListItem[];
    selectedModel: string;
    selectedEffort: string;
    onAgentConfigChange: (model: string, effort: string) => void;
    onInitialWorkspacesChange?: (entries: ConversationWorkspaceInput[]) => void;
}

const NewChatComponent: React.FC<NewChatComponentProps> = ({
    quickChat = false,
    selectedText,
    selectedAssistant,
    setSelectedAssistant,
    assistants,
    selectedModel,
    selectedEffort,
    onAgentConfigChange,
    onInitialWorkspacesChange,
}: NewChatComponentProps) => {
    const isMobile = useIsMobile();
    const isMobilePlatform = useIsMobilePlatform();
    const [models, setModels] = useState<AgentModelOption[]>([]);
    const [efforts, setEfforts] = useState<string[]>([]);
    const [isAgentAssistant, setIsAgentAssistant] = useState(false);
    const [loadingConfig, setLoadingConfig] = useState(false);
    const [configError, setConfigError] = useState<string | null>(null);
    const [setupGuide, setSetupGuide] = useState<SetupGuide | null>(null);
    const [wsPreview, setWsPreview] = useState<AssistantWorkspacesPreview | null>(null);
    const [draftWorkspaces, setDraftWorkspaces] = useState<WorkspaceEntryInfo[]>([]);
    const [workspaceDialogOpen, setWorkspaceDialogOpen] = useState(false);
    const [hasWorkspaceCustomized, setHasWorkspaceCustomized] = useState(false);
    const draftRef = useRef(draftWorkspaces);
    const selectionVersion = useRef(0);
    const [addingDirectories, setAddingDirectories] = useState(false);
    const [wtPopoverSlot, setWtPopoverSlot] = useState<number | null>(null);
    const [repoWorktrees, setRepoWorktrees] = useState<RepoWorktreeList | null>(null);
    const [createWtTarget, setCreateWtTarget] = useState<{ idx: number; repoPath: string; repoName: string } | null>(null);
    const selectedAssistantInfo = assistants.find((assistant) => assistant.id === selectedAssistant);

    const emitDraftWorkspaces = (list: WorkspaceEntryInfo[]) => {
        draftRef.current = list;
        setDraftWorkspaces(list);
        setHasWorkspaceCustomized(true);
        const entries: ConversationWorkspaceInput[] = list.map((w, idx) => ({
            slot_key: w.slot_key,
            path: w.path,
            worktree_id: w.worktree_id,
            is_primary: idx === 0,
            sort_order: idx,
            origin: w.source === "conversation_added" ? "added" : "override",
            trusted: w.trusted,
        }));
        for (const inherited of wsPreview?.workspaces ?? []) {
            if (!list.some(w => w.slot_key === inherited.slot_key)) {
                entries.push({ slot_key: inherited.slot_key, path: inherited.path, origin: "removed", trusted: false });
            }
        }
        onInitialWorkspacesChange?.(entries);
    };

    useEffect(() => {
        let cancelled = false;
        selectionVersion.current++;
        setAddingDirectories(false);
        setWorkspaceDialogOpen(false);
        setWtPopoverSlot(null);
        setHasWorkspaceCustomized(false);
        draftRef.current = [];
        setWsPreview(null);
        setDraftWorkspaces([]);
        onInitialWorkspacesChange?.([]);
        if (isMobilePlatform || !selectedAssistant || selectedAssistant <= 0) {
            return () => { cancelled = true; };
        }
        invoke<AssistantWorkspacesPreview>("get_assistant_workspaces_preview", {
            assistantId: selectedAssistant,
        })
            .then((preview) => {
                if (cancelled || !preview) return;
                setWsPreview(preview);
                draftRef.current = preview.workspaces ?? [];
                setDraftWorkspaces(draftRef.current);
            })
            .catch(() => {
                if (!cancelled) setWsPreview(null);
            });
        return () => { cancelled = true; selectionVersion.current++; };
    }, [selectedAssistant, isMobilePlatform]);

    const handleOpenSlotWorktrees = (idx: number, entry: WorkspaceEntryInfo) => {
        setWtPopoverSlot(idx);
        setRepoWorktrees(null);
        const repoPath = entry.repo_root || entry.path;
        if (!repoPath) return;
        invoke<RepoWorktreeList>("list_repo_worktrees", { repoPath })
            .then(setRepoWorktrees)
            .catch(() => setRepoWorktrees(null));
    };

    const handleAddExtraWorkspace = async () => {
        const version = selectionVersion.current;
        setAddingDirectories(true);
        try {
            const selected = await selectWorkspaceDirectories();
            if (!selected.length || version !== selectionVersion.current) return;
            const { paths, skipped } = newWorkspaceDirectories(selected, draftRef.current.map(w => w.path));
            const additions: WorkspaceEntryInfo[] = [];
            for (const path of paths) {
                if (version !== selectionVersion.current) return;
                const repo = await invoke<RepoWorktreeList>("list_repo_worktrees", { repoPath: path }).catch(() => null);
                const key = workspacePathKey(path);
                const matched = repo?.worktrees.find(wt => workspacePathKey(wt.path) === key);
                additions.push({
                    slot_key: key, path, is_primary: false, worktree_id: null,
                    is_worktree: Boolean(repo && workspacePathKey(repo.repo_root) !== key),
                    is_repo: Boolean(repo), repo_root: repo?.repo_root ?? null,
                    repo_name: path.split(/[/\\]/).filter(Boolean).pop() || path,
                    branch: matched?.branch ?? null, exists: true, trusted: true,
                    source: "conversation_added", pending_next_turn: false,
                });
            }
            if (version !== selectionVersion.current) return;
            const current = draftRef.current;
            const existing = new Set(current.map(w => workspacePathKey(w.path)));
            const fresh = additions.filter(w => !existing.has(w.slot_key));
            if (fresh.length) {
                fresh[0].is_primary = current.length === 0;
                emitDraftWorkspaces([...current, ...fresh]);
            }
            const duplicates = skipped + additions.length - fresh.length;
            if (duplicates) toast.info(workspaceAddMessage(fresh.length, duplicates));
        } catch (err) {
            if (version === selectionVersion.current) toast.error("选择工作区失败", { description: getErrorMessage(err) });
        } finally {
            if (version === selectionVersion.current) setAddingDirectories(false);
        }
    };

    const [modelRevision, setModelRevision] = useState(0);
    const lastModelRevision = useRef(0);
    useDataRefresh({
        events: ["codex-models-changed"],
        identity: selectedAssistant,
        refresh: async (isCurrent) => {
            if (!isAgentAssistant || isMobilePlatform) return;
            const driver = wsPreview?.driver_id ?? (await invoke<{ agent_kind: string }>(
                "get_agent_runtime_info", { assistantId: selectedAssistant },
            )).agent_kind;
            if (isCurrent() && driver === "codex_app_server") {
                setModelRevision(value => value + 1);
            }
        },
    });

    useEffect(() => {
        let cancelled = false;
        const refreshing = lastModelRevision.current !== modelRevision;
        lastModelRevision.current = modelRevision;
        const load = async () => {
            if (!selectedAssistant || selectedAssistant < 0) {
                setIsAgentAssistant(false);
                setConfigError(null);
                setModels([]); setEfforts([]); onAgentConfigChange("", ""); return;
            }
            setLoadingConfig(true);
            setConfigError(null);
            try {
                const detail = await invoke<any>("get_assistant", { assistantId: selectedAssistant });
                if (cancelled) return;
                const isAgent = detail?.assistant?.assistant_type === 4 || detail?.assistant_type === 4 || selectedAssistantInfo?.assistant_type === 4;
                setIsAgentAssistant(isAgent);
                if (!isAgent) {
                    setModels([]); setEfforts([]); onAgentConfigChange("", ""); return;
                }
                const modelList = await invoke<AgentModelOption[]>("get_agent_model_options", {
                    assistantId: selectedAssistant,
                    providerId: null,
                });
                if (cancelled) return;
                const nextModels = modelList;
                const retained = refreshing
                    ? nextModels.find(model => model.code === selectedModel)
                    : undefined;
                if (retained) {
                    setModels(nextModels);
                    setEfforts(retained.efforts);
                    if (!retained.efforts.includes(selectedEffort)) {
                        onAgentConfigChange(retained.code, resolveAgentDefaultSelection([retained]).effort);
                    }
                    return;
                }
                const configuredCode = detail?.model?.[0]?.model_code;
                const configuredEffort = detail?.model_configs?.find((config: { name?: string; value?: string | null }) => config.name === "reasoning_effort")?.value;
                const { model: initialModel, efforts: firstEfforts, effort: initialEffort } =
                    resolveAgentDefaultSelection(nextModels, configuredCode, configuredEffort);
                setModels(nextModels);
                setEfforts(firstEfforts);
                onAgentConfigChange(initialModel?.code ?? "", initialEffort);
            } catch (error) {
                if (!cancelled) {
                    setIsAgentAssistant(selectedAssistantInfo?.assistant_type === 4);
                    setModels([]);
                    setEfforts([]);
                    setConfigError(`无法读取 Agent 可用模型：${getErrorMessage(error)}`);
                }
            } finally {
                if (!cancelled) setLoadingConfig(false);
            }
        };
        void load();
        return () => { cancelled = true; };
    }, [selectedAssistant, selectedAssistantInfo?.assistant_type, modelRevision]);

    // 首次使用 / 配置不完整引导：提供商、模型、助手及其模型绑定全部可用才算能发送。
    // 订阅配置变更事件，从设置页改完返回后自动刷新，不需要重进页面。
    const selectedAssistantType = selectedAssistantInfo?.assistant_type;
    useDataRefresh({
        events: ["llm_provider_changed", "assistant_list_changed"],
        identity: `${selectedAssistant}:${selectedAssistantType ?? ""}:${assistants.length}`,
        initial: true,
        onError: () => setSetupGuide(null),
        refresh: async (isCurrent) => {
            const [providers, models] = await Promise.all([
                invoke<Array<{ id: number; is_enabled?: boolean }>>("get_llm_providers"),
                invoke<Array<{ code: string; llm_provider_id: number }>>("get_models_for_select"),
            ]);
            let assistantModel: { provider_id: number; model_code: string } | null | undefined;
            // Agent 助手的模型来自本机 CLI，由下方 Agent 选择器单独提示，这里不检查绑定。
            if (selectedAssistant > 0 && selectedAssistantType !== 4) {
                const detail = await invoke<{ assistant?: { assistant_type?: number }; model?: Array<{ provider_id: number; model_code: string }> }>(
                    "get_assistant",
                    { assistantId: selectedAssistant },
                ).catch(() => undefined);
                if (detail && detail.assistant?.assistant_type !== 4) {
                    assistantModel = detail.model?.[0] ?? null;
                }
            }
            if (!isCurrent()) return;
            const guide = resolveSetupGuide({ providers, models, assistantCount: assistants.length, assistantModel });
            // 快速使用助手还要核对 API Key 和本机通道，沿用首次引导的判定。
            if (!guide && quickChat && selectedAssistant === 1 && !(await askModel())) {
                if (isCurrent()) setSetupGuide({
                    kind: "assistant_model_invalid", title: "快速使用助手未就绪",
                    detail: "请检查助手绑定的模型、提供商和密钥", primary: "assistant",
                });
                return;
            }
            if (isCurrent()) setSetupGuide(guide);
        },
    });

    const openConfigMenu = async (menu: string, subNav?: string) => {
        if (isMobilePlatform) {
            navigateMobileConfig(menu, subNav);
            return;
        }
        try {
            await invoke("open_config_window", { navigation: { menu, subNav } });
        } catch (error) {
            toast.error(`打开设置失败：${getErrorMessage(error)}`);
        }
    };
    const createAssistant = () => { void openConfigMenu("assistant-config", "create"); };
    const nameWithAvailability = (assistant: AssistantListItem) => (
        <span className="flex min-w-0 items-center gap-2">
            <span className="truncate">{assistant.name}</span>
            {isMobilePlatform && !isMobileExecutableAssistantType(assistant.assistant_type) && (
                <span className="shrink-0 text-[10px] text-muted-foreground">此设备不可执行</span>
            )}
        </span>
    );

    // 移动平台不需要拖动区域（桌面窄窗口仍保持可拖动）
    const dragProps = isMobilePlatform ? {} : { "data-tauri-drag-region": true };

    const showWorkspaceEntry = !isMobilePlatform && Boolean(wsPreview) && (draftWorkspaces.length > 0 || Boolean(wsPreview?.multi_workspace));
    const hasMissingWorkspace = draftWorkspaces.some((entry) => !entry.exists);
    const primaryWorkspace = draftWorkspaces[0];
    const workspaceTriggerTitle = (() => {
        if (!primaryWorkspace) {
            return hasWorkspaceCustomized ? "本次对话工作区：已清空" : "本次对话工作区（未添加）";
        }
        const branchPart = primaryWorkspace.branch
            ? ` (${primaryWorkspace.is_worktree ? `WT·${primaryWorkspace.branch}` : primaryWorkspace.branch})`
            : "";
        const base = draftWorkspaces.length > 1
            ? `本次对话工作区：${primaryWorkspace.repo_name}${branchPart} 等 ${draftWorkspaces.length} 个目录`
            : `本次对话工作区：${primaryWorkspace.repo_name}${branchPart}`;
        if (hasMissingWorkspace) return `${base}（有目录不存在）`;
        if (hasWorkspaceCustomized) return `${base}（已调整）`;
        return base;
    })();

    return (
        <div
            className={`relative flex h-full min-h-0 flex-col items-center justify-center select-none p-10 theme-background-image ${
                isMobilePlatform || isMobile ? "[@media(max-height:600px)]:justify-start [@media(max-height:600px)]:overflow-y-auto [@media(max-height:600px)]:py-4" : ""
            }`}
            data-aipp-slot="chat-new-conversation"
            {...dragProps}
        >

            <div className="text-sm text-gray-500 text-center mb-4" data-aipp-slot="chat-new-conversation-hint" {...dragProps}>
                <AskWindowPrepare selectedText={selectedText} isMobile={isMobilePlatform} />
                {isMobilePlatform && <p className="mt-4">请选择一个对话，或者在下方选择助手后点击发送开始新聊天</p>}
            </div>
            <DropdownMenu>
                <DropdownMenuTrigger asChild>
                    <Button
                        type="button"
                        variant="outline"
                        className={`mt-4 w-88 max-w-full justify-between font-normal ${isMobilePlatform ? "min-h-11" : ""}`}
                        data-aipp-slot="chat-new-conversation-assistant-select"
                    >
                        {selectedAssistantInfo ? nameWithAvailability(selectedAssistantInfo) : "选择一个助手"}
                        <ChevronDown className="size-4 opacity-50" />
                    </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="start" className="flex w-(--radix-dropdown-menu-trigger-width) flex-col overflow-hidden">
                    {assistants.length > 0 && <>
                        <DropdownMenuRadioGroup value={String(selectedAssistant)} onValueChange={(value) => setSelectedAssistant(Number(value))}
                            className="min-h-0 overflow-y-auto">
                            {assistants.map(assistant => (
                                <DropdownMenuRadioItem key={assistant.id} value={String(assistant.id)} textValue={assistant.name}
                                    className={isMobilePlatform ? "min-h-11" : undefined}>
                                    {nameWithAvailability(assistant)}
                                </DropdownMenuRadioItem>
                            ))}
                        </DropdownMenuRadioGroup>
                        <DropdownMenuSeparator className="shrink-0" />
                    </>}
                    <DropdownMenuItem onSelect={createAssistant} className={isMobilePlatform ? "min-h-11 shrink-0" : "shrink-0"}>
                        <Plus /> 创建助手
                    </DropdownMenuItem>
                </DropdownMenuContent>
            </DropdownMenu>
            {setupGuide ? (
                <SetupGuideNotice
                    guide={setupGuide}
                    touchFriendly={isMobilePlatform}
                    onConfigureProviders={() => { void openConfigMenu("llm-provider-config"); }}
                    onConfigureAssistant={setupGuide.kind === "no_assistant" ? createAssistant : () => { void openConfigMenu("assistant-config", quickChat ? String(selectedAssistant) : undefined); }}
                />
            ) : null}
            {isMobilePlatform && isAgentAssistant ? (
                <p className="mt-3 w-88 max-w-full text-xs text-amber-600 dark:text-amber-400" data-aipp-slot="chat-new-conversation-mobile-agent-warning">
                    当前助手依赖本机 CLI（Codex / Claude Code / ACP），移动端不可执行。请改选普通 API 助手，不会自动换模型或通道。
                </p>
            ) : null}
            {isAgentAssistant && !isMobilePlatform ? (
                <div className="mt-3 flex w-88 max-w-full flex-col gap-1">
                    <div className="flex items-center gap-2">
                        <AgentCompactSelect
                            value={selectedModel}
                            options={models.map((model) => ({ value: model.code, label: model.name }))}
                            placeholder={loadingConfig ? "加载模型" : "选择模型"}
                            icon={<Cpu className="h-3.5 w-3.5" />}
                            disabled={loadingConfig || models.length === 0}
                            onChange={(value) => {
                                const model = models.find((item) => item.code === value);
                                const nextEfforts = model?.efforts ?? [];
                                setEfforts(nextEfforts);
                                const nextEffort = model?.default_effort && nextEfforts.includes(model.default_effort)
                                    ? model.default_effort
                                    : nextEfforts.includes(selectedEffort) ? selectedEffort : (nextEfforts[0] ?? "");
                                onAgentConfigChange(value, nextEffort);
                            }}
                        />
                        <AgentCompactSelect
                            value={selectedEffort}
                            options={efforts.map((effort) => ({ value: effort, label: effort }))}
                            placeholder={loadingConfig ? "加载强度" : "选择强度"}
                            icon={<Brain className="h-3.5 w-3.5" />}
                            disabled={loadingConfig || efforts.length === 0}
                            onChange={(value) => onAgentConfigChange(selectedModel, value)}
                        />
                    </div>
                    {configError ? <span className="text-xs text-muted-foreground">{configError}</span> : null}
                </div>
            ) : null}
            {showWorkspaceEntry ? (
                <div className="mt-1 flex w-88 max-w-full justify-end">
                    <button
                        type="button"
                        aria-label="配置本次对话工作区"
                        aria-haspopup="dialog"
                        aria-expanded={workspaceDialogOpen}
                        title={workspaceTriggerTitle}
                        data-aipp-slot="chat-new-conversation-workspace-trigger"
                        onClick={() => setWorkspaceDialogOpen(true)}
                        className={`aipp-icon-button relative flex h-8 w-8 items-center justify-center rounded-md outline-none transition-colors hover:bg-muted/70 hover:text-foreground focus-visible:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 ${
                            hasMissingWorkspace
                                ? "text-destructive/80"
                                : hasWorkspaceCustomized
                                    ? "text-foreground/75"
                                    : "text-muted-foreground/45"
                        }`}
                    >
                        <FolderTree className="h-4 w-4" />
                        {hasMissingWorkspace ? (
                            <span className="absolute top-1.5 right-1.5 h-1.5 w-1.5 rounded-full bg-destructive" aria-hidden />
                        ) : hasWorkspaceCustomized ? (
                            <span className="absolute top-1.5 right-1.5 h-1.5 w-1.5 rounded-full bg-primary" aria-hidden />
                        ) : null}
                    </button>
                </div>
            ) : null}
            {showWorkspaceEntry && wsPreview ? (
                <Dialog
                    open={workspaceDialogOpen}
                    onOpenChange={(open) => {
                        setWorkspaceDialogOpen(open);
                        if (!open) setWtPopoverSlot(null);
                    }}
                >
                    <CompactDialogContent
                        className="sm:max-w-[440px]"
                        data-aipp-slot="chat-new-conversation-workspaces"
                    >
                        <CompactDialogHeader
                            icon={<FolderTree className="h-4 w-4" />}
                            title="本次对话工作区"
                            subtitle={wsPreview.is_agent ? "发第一条后锁定主目录" : undefined}
                            description={wsPreview.is_agent
                                ? "配置本次对话的工作目录，发送第一条消息后主目录将被锁定。"
                                : "为本次对话附加或调整工作区目录。"}
                        />
                        <CompactDialogBody className="space-y-2.5">
                            {draftWorkspaces.length === 0 ? (
                                <div className="rounded-md border border-dashed border-border px-3 py-6 text-center text-xs text-muted-foreground">
                                    暂未添加工作区目录。添加后，助手可在本次对话中访问所选目录。
                                </div>
                            ) : (
                                <div className="flex flex-col gap-1.5">
                                    {draftWorkspaces.map((entry, idx) => {
                                        const EntryIcon = entry.is_worktree
                                            ? GitFork
                                            : entry.is_repo
                                                ? FolderGit2
                                                : FolderOpen;
                                        return (
                                            <div
                                                key={`${entry.slot_key}-${idx}`}
                                                className="flex items-center gap-2 rounded-md border border-border bg-card px-2.5 py-2 text-xs"
                                            >
                                                <EntryIcon className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
                                                <div className="min-w-0 flex-1">
                                                    <div className="flex items-center gap-1.5">
                                                        <span className="truncate font-medium">{entry.repo_name}</span>
                                                        {wsPreview.multi_workspace && draftWorkspaces.length > 1 ? (
                                                            <span className={`shrink-0 rounded px-1 text-[10px] ${idx === 0 ? "bg-primary/10 text-primary" : "bg-muted text-muted-foreground"}`}>
                                                                {idx === 0 ? "主" : "附"}
                                                            </span>
                                                        ) : null}
                                                        {entry.branch ? (
                                                            <span className="shrink-0 truncate rounded bg-muted px-1 font-mono text-[10px] text-muted-foreground">
                                                                {entry.is_worktree ? `WT·${entry.branch}` : entry.branch}
                                                            </span>
                                                        ) : null}
                                                        {!entry.exists ? (
                                                            <AlertTriangle className="h-3.5 w-3.5 shrink-0 text-destructive" aria-label="目录不存在" />
                                                        ) : null}
                                                    </div>
                                                    <div className="truncate font-mono text-[11px] text-muted-foreground" title={entry.path}>
                                                        {entry.path}
                                                    </div>
                                                </div>
                                                {entry.is_repo ? (
                                                    <Popover
                                                        open={wtPopoverSlot === idx}
                                                        onOpenChange={(open) => {
                                                            if (open) handleOpenSlotWorktrees(idx, entry);
                                                            else setWtPopoverSlot(null);
                                                        }}
                                                    >
                                                        <PopoverTrigger asChild>
                                                            <button
                                                                type="button"
                                                                className="shrink-0 rounded border border-border px-1.5 py-0.5 text-[11px] text-muted-foreground hover:bg-muted hover:text-foreground"
                                                            >
                                                                工作树 ▾
                                                            </button>
                                                        </PopoverTrigger>
                                                        <PopoverContent align="end" className="w-72 p-1">
                                                            <div className="px-2 py-1 text-[11px] font-medium text-muted-foreground">
                                                                {entry.repo_name} 的工作目录
                                                            </div>
                                                            {repoWorktrees === null ? (
                                                                <div className="px-2 py-3 text-center text-xs text-muted-foreground">读取中…</div>
                                                            ) : (
                                                                repoWorktrees.worktrees.map((wt) => {
                                                                    const active = wt.path.toLowerCase() === entry.path.toLowerCase();
                                                                    return (
                                                                        <button
                                                                            key={wt.path}
                                                                            type="button"
                                                                            className={`flex w-full items-start gap-2 rounded px-2 py-1.5 text-left text-xs hover:bg-accent ${active ? "bg-accent" : ""}`}
                                                                            onClick={() => {
                                                                                const next = draftWorkspaces.map((item, i) =>
                                                                                    i === idx
                                                                                        ? {
                                                                                              ...item,
                                                                                              path: wt.path,
                                                                                              worktree_id: wt.worktree_id,
                                                                                              is_worktree: !wt.is_main,
                                                                                              branch: wt.branch,
                                                                                          }
                                                                                        : item
                                                                                );
                                                                                emitDraftWorkspaces(next);
                                                                                setWtPopoverSlot(null);
                                                                            }}
                                                                        >
                                                                            <Check className={`mt-0.5 h-3.5 w-3.5 shrink-0 ${active ? "opacity-100" : "opacity-0"}`} />
                                                                            <div className="min-w-0 flex-1">
                                                                                <div className="flex items-center gap-1">
                                                                                    <span className="truncate font-medium">
                                                                                        {wt.is_main ? "原目录" : wt.branch || "工作树"}
                                                                                    </span>
                                                                                    {wt.is_main && wt.branch ? (
                                                                                        <span className="rounded bg-muted px-1 font-mono text-[10px]">{wt.branch}</span>
                                                                                    ) : null}
                                                                                </div>
                                                                                <div className="truncate font-mono text-[10px] text-muted-foreground">{wt.path}</div>
                                                                            </div>
                                                                        </button>
                                                                    );
                                                                })
                                                            )}
                                                            <div className="my-1 border-t border-border" />
                                                            <button
                                                                type="button"
                                                                className="flex w-full items-center gap-1.5 rounded px-2 py-1.5 text-left text-xs hover:bg-accent"
                                                                onClick={() => {
                                                                    setWtPopoverSlot(null);
                                                                    setCreateWtTarget({
                                                                        idx,
                                                                        repoPath: entry.repo_root || entry.path,
                                                                        repoName: entry.repo_name,
                                                                    });
                                                                }}
                                                            >
                                                                <GitBranch className="h-3.5 w-3.5" />
                                                                新建工作树…
                                                            </button>
                                                        </PopoverContent>
                                                    </Popover>
                                                ) : null}
                                                {(!wsPreview.is_agent || idx > 0) ? (
                                                    <button
                                                        type="button"
                                                        className="shrink-0 rounded p-0.5 text-muted-foreground hover:bg-muted hover:text-destructive"
                                                        title="移除工作区"
                                                        onClick={() => emitDraftWorkspaces(draftWorkspaces.filter((_, i) => i !== idx))}
                                                    >
                                                        <X className="h-3.5 w-3.5" />
                                                    </button>
                                                ) : null}
                                            </div>
                                        );
                                    })}
                                </div>
                            )}
                            {wsPreview.is_agent && !wsPreview.multi_workspace ? (
                                <p className="text-xs text-muted-foreground">
                                    当前 Agent 仅支持单个工作目录；可在上方为该目录选择或新建工作树。
                                </p>
                            ) : null}
                        </CompactDialogBody>
                        <CompactDialogFooter>
                            {wsPreview.multi_workspace ? (
                                <Button
                                    type="button"
                                    size="sm"
                                    variant="outline"
                                    className="mr-auto"
                                    disabled={addingDirectories}
                                    onClick={() => void handleAddExtraWorkspace()}
                                >
                                    <FolderPlus className="h-3.5 w-3.5" />
                                    添加目录
                                </Button>
                            ) : null}
                            <Button type="button" size="sm" onClick={() => setWorkspaceDialogOpen(false)}>
                                完成
                            </Button>
                        </CompactDialogFooter>
                    </CompactDialogContent>
                </Dialog>
            ) : null}
            {createWtTarget ? (
                <WorktreeCreateDialog
                    open={Boolean(createWtTarget)}
                    onOpenChange={(open) => { if (!open) setCreateWtTarget(null); }}
                    repoPath={createWtTarget.repoPath}
                    repoName={createWtTarget.repoName}
                    defaultBranchSlug="chat"
                    createdIn="conversation"
                    onCreated={(res) => {
                        const targetIdx = createWtTarget.idx;
                        const next = draftWorkspaces.map((item, i) =>
                            i === targetIdx
                                ? {
                                      ...item,
                                      path: res.worktree.path,
                                      worktree_id: res.worktree.id,
                                      is_worktree: true,
                                      branch: res.worktree.branch,
                                  }
                                : item
                        );
                        emitDraftWorkspaces(next);
                        setCreateWtTarget(null);
                    }}
                />
            ) : null}
        </div>
    );
};

export default NewChatComponent;
