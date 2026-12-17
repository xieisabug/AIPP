import { SettingsListLoading, SettingsLoading } from "./SettingsLoading";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import React, { useCallback, useState, useMemo, useRef } from 'react';
import { invoke } from "@tauri-apps/api/core";
import { withConsent, type Consent } from '@/utils/consent';
import LLMProviderConfigForm from "./LLMProviderConfigForm";
import ConfirmDialog from "../ConfirmDialog";
import { importProvider, populateImported, detail, explain } from "@/components/onboarding/onboardingService";
import type { OnboardingPreset } from "@/utils/modelRecommend";
import NewProviderWizard from "./NewProviderWizard";
import { ProviderLogo } from "./BrandLogo";
import { PROVIDER_API_TYPES } from "./providerApiTypes";
import ShareDialog from "../ShareDialog";
import ImportDialog from "../ImportDialog";
import PasswordDialog from "../PasswordDialog";
import { Button } from "../ui/button";
import { Tooltip, TooltipTrigger, TooltipContent } from "../ui/tooltip";
import { Settings, Cloud, ClipboardPaste, Plus } from "lucide-react";
import { toast } from 'sonner';
import { PinyinFilter, usePinyinReady } from "../../utils/pinyinFilter";
import { useFeatureAvailableOnPlatform } from "@/lib/mobileUnsupported";

// 导入公共组件
import {
    ConfigPageLayout,
    SidebarList,
    ListItemButton,
    EmptyState,
    SelectOption
} from "../common";

// 启用状态用小圆点表示，与「应用与工具」的 AppStatusBadge 一致：只有圆点带颜色
function ProviderStatusDot({ enabled }: { enabled: boolean }) {
    const label = enabled ? "已启用" : "未启用";
    return (
        <span
            role="img"
            aria-label={label}
            title={label}
            className={`h-1.5 w-1.5 flex-shrink-0 rounded-full ${enabled ? "bg-emerald-500" : "bg-muted-foreground/40"}`}
        />
    );
}

interface LLMProvider {
    id: number;
    name: string;
    api_type: string;
    description: string;
    is_official: boolean;
    is_enabled: boolean;
}

interface LLMProviderConfigProps {
    subNav?: string;
    onSubNavConsumed?: () => void;
}

const LOCAL_API_TYPES = new Set(
    PROVIDER_API_TYPES.filter((type) => type.kind === "local").map((type) => type.value)
);

const LLMProviderConfig: React.FC<LLMProviderConfigProps> = ({ subNav, onSubNavConsumed }) => {
    const [LLMProviders, setLLMProviders] = useState<Array<LLMProvider>>([]);
    const [selectedProvider, setSelectedProvider] = useState<LLMProvider | null>(null);
    const [providerFilter, setProviderFilter] = useState<"all" | "api" | "local">("all");
    // 首次列表读取完成前不渲染空状态，避免先闪「还没有配置提供商」
    const [providersLoaded, setProvidersLoaded] = useState(false);
    const [providerReadFailed, setProviderReadFailed] = useState(false);
    const [searchQuery, setSearchQuery] = useState('');
    // 有搜索输入时才动态加载 pinyin-pro，加载完成后触发重新过滤
    const pinyinReady = usePinyinReady(searchQuery.trim().length > 0);

    // 首次读取期间也能新建或导入，迟到的旧列表不能覆盖新选择。
    const listRevision = useRef(0);
    const getLLMProviderList = useCallback((isCurrent: () => boolean = () => true, preferredId?: number) => {
        const revision = ++listRevision.current;
        setProviderReadFailed(false);
        return invoke<Array<LLMProvider>>('get_llm_providers')
            .then((providers) => {
                if (!isCurrent() || revision !== listRevision.current) return;
                setLLMProviders(providers);
                setProvidersLoaded(true);
                setSelectedProvider(current =>
                    providers.find(provider => provider.id === (preferredId ?? current?.id)) ?? providers[0] ?? null
                );
            })
            .catch((e) => {
                if (!isCurrent() || revision !== listRevision.current) return;
                setProviderReadFailed(true);
                toast.error('获取大模型提供商失败: ' + e);
            });
    }, []);

    const refreshProviders = useDataRefresh({
        events: ["llm_provider_changed"],
        initial: true,
        refresh: async (isCurrent) => { await getLLMProviderList(isCurrent); },
    });

    const handleToggle = useCallback(async (index: number) => {
        const provider = LLMProviders[index];
        try {
            await invoke('update_llm_provider', {
                id: provider.id,
                name: provider.name,
                apiType: provider.api_type,
                description: provider.description,
                isEnabled: !provider.is_enabled,
            });
            refreshProviders();
        } catch (error) {
            toast.error(`更新提供商「${provider.name}」的启用状态失败：${error}`);
        }
    }, [LLMProviders, refreshProviders]);

    const [newProviderDialogOpen, setNewProviderDialogOpen] = useState(false);
    // 本地 CLI Agent 类型仅桌面可新建；已有记录仍按完整类型表显示名称
    const localCliAgentAvailable = useFeatureAvailableOnPlatform("local_cli_agent");
    const creatableApiTypes = useMemo(() => localCliAgentAvailable
        ? PROVIDER_API_TYPES
        : PROVIDER_API_TYPES.filter((type) => type.kind !== "local"), [localCliAgentAvailable]);

    const openNewProviderDialog = useCallback(() => {
        setNewProviderDialogOpen(true);
    }, []);

    const closeNewProviderDialog = useCallback(() => {
        setNewProviderDialogOpen(false);
    }, []);

    // 向导完成：刷新列表并选中新提供商
    const handleProviderCreated = useCallback((providerId: number) => {
        void getLLMProviderList(undefined, providerId);
    }, [getLLMProviderList]);

    const [confirmDialogIsOpen, setConfirmDialogIsOpen] = useState(false);
    const [deleteLLMProviderId, setDeleteLLMProviderId] = useState<number | null>(null);

    const onConfirmDeleteProvider = useCallback(() => {
        if (deleteLLMProviderId === null) {
            return;
        }
        invoke('delete_llm_provider', { llmProviderId: deleteLLMProviderId }).then(() => {
            toast.success('删除大模型提供商成功');
            getLLMProviderList();
        }).catch(e => {
            toast.error('删除大模型提供商失败: ' + e);
        });
        closeConfirmDialog();
    }, [deleteLLMProviderId, getLLMProviderList]);

    const openConfirmDialog = useCallback((providerId: number) => {
        setConfirmDialogIsOpen(true)
        setDeleteLLMProviderId(providerId);
    }, []);

    const closeConfirmDialog = useCallback(() => {
        setConfirmDialogIsOpen(false)
    }, []);

    // 分享和导入相关状态
    const [shareDialogOpen, setShareDialogOpen] = useState(false);
    const [importDialogOpen, setImportDialogOpen] = useState(false);
    const [passwordDialogOpen, setPasswordDialogOpen] = useState(false);
    const [shareCode, setShareCode] = useState('');

    const [sharePassword, setSharePassword] = useState("");

    // 重命名提供商
    const handleRenameProvider = useCallback(async (newName: string) => {
        if (!selectedProvider) return;

        try {
            await invoke('update_llm_provider', {
                id: selectedProvider.id,
                name: newName,
                apiType: selectedProvider.api_type,
                description: selectedProvider.description,
                isEnabled: selectedProvider.is_enabled
            });
            toast.success('重命名成功');

            // 立即更新 selectedProvider 的名称
            setSelectedProvider(prev => prev ? { ...prev, name: newName } : null);

            // 同时更新列表
            getLLMProviderList();
        } catch (error) {
            toast.error('重命名失败: ' + error);
        }
    }, [selectedProvider, getLLMProviderList]);

    // 分享提供商
    const handleShareProvider = useCallback(async () => {
        if (!selectedProvider) return;
        setPasswordDialogOpen(true);
    }, [selectedProvider]);

    // 确认导出（设置密码后）
    const handleConfirmExport = useCallback(async (password: string) => {
        if (!selectedProvider) return false;
        const exported = await withConsent(confirmedPrompt => invoke<Consent<string>>('export_llm_provider', {
            providerId: selectedProvider.id,
            password,
            confirmedPrompt,
        }), { title: '确认分享保险箱凭据', confirmText: '包含 API Key 并生成分享码' });
        if (!exported) return false;
        setShareCode(exported.value);
        setSharePassword(password);
        setShareDialogOpen(true);
        return true;
    }, [selectedProvider]);

    // 导入提供商
    const handleImportProvider = useCallback(async (
        shareCode: string,
        password?: string,
        newName?: string
    ) => {
        if (!password) {
            throw new Error('请输入密码');
        }

        const provider = await importProvider(shareCode, password, false, newName).catch(error => {
            throw new Error(explain(error));
        });
        let showDefaultSuccess = true;
        if (provider.already_exists) {
            toast.info("你已经有这个配置了");
            showDefaultSuccess = false;
        }
        try {
            await populateImported(provider, await invoke<OnboardingPreset>("get_onboarding_preset"));
        } catch (error) {
            toast.warning(`已导入，但没能获取或保存模型列表：${detail(error)}`);
            showDefaultSuccess = false;
        }

        // 导入成功后重新获取提供商列表
        getLLMProviderList();
        return showDefaultSuccess;
    }, [getLLMProviderList]);

    // 关闭分享对话框
    const closeShareDialog = useCallback(() => {
        setShareDialogOpen(false);
        setShareCode('');
        setSharePassword('');
    }, []);

    // 关闭导入对话框
    const closeImportDialog = useCallback(() => {
        setImportDialogOpen(false);
    }, []);

    // 关闭密码对话框
    const closePasswordDialog = useCallback(() => {
        setPasswordDialogOpen(false);
    }, []);

    // 选择提供商
    const handleSelectProvider = useCallback((provider: LLMProvider) => {
        setSelectedProvider(provider);
    }, []);

    // 下拉菜单选项
    const selectOptions: SelectOption[] = useMemo(() =>
        LLMProviders.map(provider => ({
            id: String(provider.id),
            label: provider.name,
            icon: (
                <span className="relative inline-flex shrink-0">
                    <ProviderLogo apiType={provider.api_type} size={18} />
                    <span className="absolute -bottom-0.5 -right-0.5 flex rounded-full bg-background p-px">
                        <ProviderStatusDot enabled={provider.is_enabled} />
                    </span>
                </span>
            ),
        })), [LLMProviders]);

    // 下拉菜单选择回调
    const handleSelectFromDropdown = useCallback((providerId: string) => {
        const provider = LLMProviders.find(p => String(p.id) === providerId);
        if (provider) {
            handleSelectProvider(provider);
        }
    }, [LLMProviders, handleSelectProvider]);

    // 新增按钮组件
    const addButton = useMemo(() => (
        <div className="flex gap-2">
            <Tooltip delayDuration={500}>
                <TooltipTrigger asChild>
                    <Button
                        onClick={openNewProviderDialog}
                        iconLabel="添加提供商"
                        className="gap-2 bg-primary hover:bg-primary/90 text-primary-foreground shadow-sm hover:shadow-md transition-all"
                    >
                        <Plus className="h-4 w-4" />
                    </Button>
                </TooltipTrigger>
                <TooltipContent>添加提供商</TooltipContent>
            </Tooltip>
            <Tooltip delayDuration={500}>
                <TooltipTrigger asChild>
                    <Button
                        variant="outline"
                        onClick={() => setImportDialogOpen(true)}
                        iconLabel="导入提供商"
                        className="shadow-sm hover:shadow-md transition-all"
                    >
                        <ClipboardPaste className="h-4 w-4" />
                    </Button>
                </TooltipTrigger>
                <TooltipContent>导入提供商</TooltipContent>
            </Tooltip>
        </div>
    ), [openNewProviderDialog]);

    // 侧边栏内容 - 使用 useMemo 避免重复创建（必须在条件返回之前）
    React.useEffect(() => {
        if (!subNav || !providersLoaded) return;
        const targetId = subNav.split("#")[0];
        const found = LLMProviders.find((p) => String(p.id) === targetId);
        if (found) {
            setSelectedProvider(found);
            setProviderFilter("all");
        }
        onSubNavConsumed?.();
    }, [subNav, providersLoaded, LLMProviders, onSubNavConsumed]);

    const filteredProviders = useMemo(() => {
        let list = LLMProviders;
        if (providerFilter === "api") {
            list = list.filter((p) => !LOCAL_API_TYPES.has(p.api_type));
        } else if (providerFilter === "local") {
            list = list.filter((p) => LOCAL_API_TYPES.has(p.api_type));
        }
        if (!searchQuery.trim()) return list;
        return list.filter(provider =>
            PinyinFilter.matches(provider.name, searchQuery) ||
            PinyinFilter.matches(provider.api_type, searchQuery)
        );
    }, [LLMProviders, providerFilter, searchQuery, pinyinReady]);

    const renderProviderButton = useCallback((provider: LLMProvider) => (
        <ListItemButton
            key={provider.id}
            isSelected={selectedProvider?.id === provider.id}
            onClick={() => handleSelectProvider(provider)}
        >
            <div className="flex w-full items-center gap-2">
                <ProviderLogo apiType={provider.api_type} size={18} />
                <span className="min-w-0 flex-1 truncate">{provider.name}</span>
                {provider.is_enabled && (
                    <ProviderStatusDot enabled />
                )}
            </div>
        </ListItemButton>
    ), [selectedProvider?.id, handleSelectProvider]);

    const apiProviders = useMemo(
        () => filteredProviders.filter((p) => !LOCAL_API_TYPES.has(p.api_type)),
        [filteredProviders]
    );
    const localAgentProviders = useMemo(
        () => filteredProviders.filter((p) => LOCAL_API_TYPES.has(p.api_type)),
        [filteredProviders]
    );
    const hasLocalProviders = useMemo(
        () => LLMProviders.some((p) => LOCAL_API_TYPES.has(p.api_type)),
        [LLMProviders]
    );

    const sidebar = useMemo(() => (
        <SidebarList
            title="模型与提供商"
            description="选择提供商进行配置"
            icon={<Cloud className="h-5 w-5" />}
            searchValue={searchQuery}
            onSearchChange={setSearchQuery}
            searchPlaceholder="搜索提供商..."
            addButton={addButton}
        >
            {!providersLoaded && !providerReadFailed && <SettingsListLoading label="正在加载提供商列表" />}
            {hasLocalProviders ? (
                <div className="mb-2 flex items-center gap-1 px-1">
                    {([
                        ["all", "全部"],
                        ["api", "模型 API"],
                        ["local", "本地智能体"],
                    ] as const).map(([key, label]) => (
                        <button
                            key={key}
                            type="button"
                            onClick={() => setProviderFilter(key)}
                            className={`rounded-md px-2 py-1 text-[11px] font-medium transition-colors ${
                                providerFilter === key
                                    ? "bg-primary/10 text-primary"
                                    : "text-muted-foreground hover:bg-muted/60 hover:text-foreground"
                            }`}
                        >
                            {label}
                        </button>
                    ))}
                </div>
            ) : null}

            {providerFilter === "all" && apiProviders.length > 0 && localAgentProviders.length > 0 ? (
                <div className="space-y-3">
                    <div className="space-y-1">
                        <div className="px-2 text-[11px] font-medium text-muted-foreground">云端 / API 模型</div>
                        {apiProviders.map(renderProviderButton)}
                    </div>
                    <div className="space-y-1">
                        <div className="px-2 text-[11px] font-medium text-muted-foreground">本地智能体</div>
                        {localAgentProviders.map(renderProviderButton)}
                    </div>
                </div>
            ) : (
                filteredProviders.map(renderProviderButton)
            )}
        </SidebarList>
    ), [providersLoaded, providerReadFailed, filteredProviders, apiProviders, localAgentProviders, hasLocalProviders, providerFilter, renderProviderButton, addButton, searchQuery]);

    const selectedProviderApiType = selectedProvider ? PROVIDER_API_TYPES.find(type => type.value === selectedProvider.api_type)?.label || selectedProvider.api_type : "";

    // 右侧内容 - 使用 useMemo 避免重复创建（必须在条件返回之前）
    const content = useMemo(() => selectedProvider ? (
        <div className="space-y-6">
            <LLMProviderConfigForm
                key={selectedProvider.api_type === "vertex" ? selectedProvider.id : undefined}
                id={selectedProvider.id}
                index={LLMProviders.findIndex(p => p.id === selectedProvider.id)}
                apiType={selectedProvider.api_type}
                name={selectedProvider.name}
                description={selectedProvider.description || `${selectedProviderApiType} 提供商配置`}
                isOffical={selectedProvider.is_official}
                enabled={selectedProvider.is_enabled}
                onToggleEnabled={handleToggle}
                onDelete={() => openConfirmDialog(selectedProvider.id)}
                onShare={handleShareProvider}
                onRename={handleRenameProvider}
            />
        </div>
    ) : (
        <EmptyState
            icon={<Settings className="h-8 w-8 text-muted-foreground" />}
            title="选择一个提供商"
            description="从左侧列表中选择一个提供商开始配置"
        />
    ), [selectedProvider, LLMProviders, selectedProviderApiType, handleToggle, openConfirmDialog, handleShareProvider, handleRenameProvider]);

    // 空状态与列表共用同一棵树：向导创建草稿后列表从空变为非空时，向导不能被卸载
    return (
        <>
            {providersLoaded && LLMProviders.length === 0 ? (
                <ConfigPageLayout
                    sidebar={null}
                    content={
                        <EmptyState
                            icon={<Cloud className="h-8 w-8 text-muted-foreground" />}
                            title="还没有配置提供商"
                            description="开始添加你的第一个 AI 模型提供商，享受智能助手的强大功能"
                            action={
                                <div className="flex flex-col gap-3">
                                    <div className="flex gap-2 justify-center">
                                        <Button
                                            onClick={openNewProviderDialog}
                                            className="gap-2 bg-primary hover:bg-primary/90 text-primary-foreground shadow-lg hover:shadow-xl transition-all"
                                        >
                                            <Plus className="h-4 w-4" />
                                            添加第一个提供商
                                        </Button>
                                        <Tooltip delayDuration={500}>
                                            <TooltipTrigger asChild>
                                                <Button
                                                    variant="outline"
                                                    onClick={() => setImportDialogOpen(true)}
                                                    iconLabel="导入提供商"
                                                    className="shadow-lg hover:shadow-xl transition-all"
                                                >
                                                    <ClipboardPaste className="h-4 w-4" />
                                                </Button>
                                            </TooltipTrigger>
                                            <TooltipContent>导入提供商</TooltipContent>
                                        </Tooltip>
                                    </div>
                                </div>
                            }
                        />
                    }
                />
            ) : (
                <ConfigPageLayout
                    sidebar={sidebar}
                    content={providersLoaded ? content : <SettingsLoading retry={providerReadFailed ? refreshProviders : undefined} />}
                    selectOptions={selectOptions}
                    selectedOptionId={selectedProvider?.id.toString()}
                    onSelectOption={handleSelectFromDropdown}
                    selectPlaceholder="选择提供商"
                    addButton={addButton}
                />
            )}

            {/* 新增提供商向导 */}
            <NewProviderWizard
                open={newProviderDialogOpen}
                onClose={closeNewProviderDialog}
                apiTypes={creatableApiTypes}
                existingProviders={LLMProviders}
                onCreated={handleProviderCreated}
            />

            {/* 确认删除对话框 */}
            <ConfirmDialog
                isOpen={confirmDialogIsOpen}
                title='确认删除'
                confirmText='确定要删除这个提供商吗？删除后相关配置将无法恢复。'
                onConfirm={onConfirmDeleteProvider}
                onCancel={closeConfirmDialog}
            />

            {/* 密码设置对话框 */}
            <PasswordDialog
                title={selectedProvider?.name || "提供商"}
                isOpen={passwordDialogOpen}
                onClose={closePasswordDialog}
                onConfirm={handleConfirmExport}
            />

            {/* 分享对话框 */}
            <ShareDialog
                title="提供商配置"
                provider={{name:selectedProvider?.name ?? "提供商", password:sharePassword}}
                shareCode={shareCode}
                isOpen={shareDialogOpen}
                onClose={closeShareDialog}
            />

            {/* 导入对话框 */}
            <ImportDialog
                title="提供商配置"
                isOpen={importDialogOpen}
                provider
                requiresPassword={true}
                onClose={closeImportDialog}
                onImport={handleImportProvider}
            />
        </>
    );
}

export default LLMProviderConfig;
