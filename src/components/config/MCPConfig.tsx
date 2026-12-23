import { SettingsListLoading, SettingsLoading } from "./SettingsLoading";
import { useConnectionRefresh } from './apps/useConnectionRefresh';
import { importDisabled } from './apps/connectionManagement';
import { useDataRefresh } from "@/hooks/useDataRefresh";
import React, { useCallback, useState, useMemo } from 'react';
import { invoke } from "@tauri-apps/api/core";
import { Button } from "../ui/button";
import { Switch } from "../ui/switch";
import { Badge } from "../ui/badge";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "../ui/tabs";
import { Trash2, Edit, RefreshCw, Zap } from "lucide-react";
import MCP from "@/assets/mcp.svg?react";
import { Tooltip, TooltipTrigger, TooltipContent } from "../ui/tooltip";
import { toast } from 'sonner';
import ConfirmDialog from "../ConfirmDialog";
import MCPServerDialog from "./MCPServerDialog";
import MCPActionDropdown from "./MCPActionDropdown";
import JSONImportDialog from "./JSONImportDialog";
import MCPToolItem from "./MCPToolItem";
import MCPToolTable, { type ToolDialogOptions } from "./mcp/MCPToolTable";
import { appendOfficeEditTool, findOfficeToolGroup, OFFICE_EDIT_TOOL } from "./officeToolGroup";
import BuiltinToolDialog from "./BuiltinToolDialog";
import MobileMCPServerDetail from "./mcp/MobileMCPServerDetail";
import { useIsMobile } from "@/hooks/use-mobile";

// 导入公共组件
import {
    ConfigPageLayout,
    SidebarList,
    ListItemButton,
    EmptyState,
    SelectOption
} from "../common";

import { MCPServer, MCPServerTool, MCPServerResource, MCPServerPrompt, MCPServerRequest } from "../../data/MCP";
import { MCPTemplate } from "../../data/MCPTemplates";
import { useSkillsMcpValidation, DisableOperationMcpCheckResult, AGENT_MCP_COMMAND } from "../../hooks/useSkillsMcpValidation";
import { PinyinFilter, usePinyinReady } from "../../utils/pinyinFilter";
import { useIsMobilePlatform } from "@/hooks/use-platform";
import { visibleSearchTools, MOBILE_UNEXECUTABLE_LABEL, isMobileExecutableMcpServer, isMobileUnexecutableBuiltinTool } from "@/lib/mobileUnsupported";

/**
 * `compact` (with detailOnly) is the app-detail embedding: the surrounding sheet owns name/status/delete,
 * so only the enable switch, refresh, edit and the capability lists render here.
 * `onRefreshManaged` routes refresh through app-connection verification so its status updates too.
 */
interface MCPConfigProps {
    initialServerId?: number;
    detailOnly?: boolean;
    compact?: boolean;
    toolDialog?: ToolDialogOptions;
    onEditManaged?: () => void;
    onRefreshManaged?: () => Promise<void>;
}

const MCPConfig: React.FC<MCPConfigProps> = ({
    initialServerId, detailOnly = false, compact = false, toolDialog, onEditManaged, onRefreshManaged,
}) => {
    const { refreshConnection, refreshDialog } = useConnectionRefresh();
    const isMobilePlatform = useIsMobilePlatform();
    // 移动端（移动平台或窄屏）使用列表 → 详情布局与紧凑详情页
    const isNarrow = useIsMobile();
    const isMobileLayout = isMobilePlatform || (isNarrow && !toolDialog);
    const [mcpServers, setMcpServers] = useState<MCPServer[]>([]);
    const [selectedServer, setSelectedServer] = useState<MCPServer | null>(null);
    const [rawServerTools, setServerTools] = useState<MCPServerTool[]>([]);
    const [serverResources, setServerResources] = useState<MCPServerResource[]>([]);
    const [serverPrompts, setServerPrompts] = useState<MCPServerPrompt[]>([]);
    const [searchQuery, setSearchQuery] = useState('');
    // 有搜索输入时才动态加载 pinyin-pro，加载完成后触发重新过滤
    const pinyinReady = usePinyinReady(searchQuery.trim().length > 0);
    // 所有服务器的工具缓存，用于搜索穿透
    const [rawAllServerTools, setAllServerTools] = useState<Map<number, MCPServerTool[]>>(new Map());

    const officeGroup = findOfficeToolGroup(mcpServers);
    const groupedOffice = compact && selectedServer?.id === officeGroup?.operation.id ? officeGroup?.office : undefined;
    const groupedOfficeTools = groupedOffice ? rawAllServerTools.get(groupedOffice.id) : undefined;
    const serverTools = useMemo(() => {
        const tools = visibleSearchTools(rawServerTools, selectedServer?.command, isMobilePlatform);
        return groupedOffice ? appendOfficeEditTool(tools, groupedOffice, groupedOfficeTools) : tools;
    }, [rawServerTools, selectedServer?.command, isMobilePlatform, groupedOffice, groupedOfficeTools]);
    const allServerTools = useMemo(() => new Map(Array.from(rawAllServerTools, ([id, tools]) =>
        [id, visibleSearchTools(tools, mcpServers.find(server => server.id === id)?.command, isMobilePlatform)])), [rawAllServerTools, mcpServers, isMobilePlatform]);

    // Dialog states
    const [serverDialogOpen, setServerDialogOpen] = useState(false);
    const [editingServer, setEditingServer] = useState<MCPServer | null>(null);
    const [jsonImportDialogOpen, setJsonImportDialogOpen] = useState(false);
    const [confirmDialogOpen, setConfirmDialogOpen] = useState(false);
    const [builtinDialogOpen, setBuiltinDialogOpen] = useState(false);
    const [deletingServerId, setDeletingServerId] = useState<number | null>(null);
    const [builtinEditOpen, setBuiltinEditOpen] = useState(false);
    const [builtinEditEnv, setBuiltinEditEnv] = useState<string>("");
    const [builtinEditName, setBuiltinEditName] = useState<string>("");
    const [builtinEditTimeout, setBuiltinEditTimeout] = useState<number | null>(null);

    // Dialog initial data
    const [dialogInitialServerType, setDialogInitialServerType] = useState<string | undefined>(undefined);
    const [dialogInitialConfig, setDialogInitialConfig] = useState<Partial<MCPServerRequest> | undefined>(undefined);

    // Loading states
    const [isRefreshing, setIsRefreshing] = useState(false);
    // 首次读取完成前不渲染空状态，避免先闪「还没有配置MCP服务器」
    const [readFailed, setReadFailed] = useState(false);
    const [serversLoaded, setServersLoaded] = useState(false);

    // Tool expansion states
    const [expandedTools, setExpandedTools] = useState<Set<number>>(new Set());

    // Skills/MCP 联动校验
    const { checkDisableAgentMcp, disableAgentMcpWithSkills } = useSkillsMcpValidation();

    // 关闭操作 MCP 确认对话框
    const [disableOperationMcpConfirmOpen, setDisableOperationMcpConfirmOpen] = useState(false);
    const [disableOperationMcpCheckResult, setDisableOperationMcpCheckResult] = useState<DisableOperationMcpCheckResult | null>(null);
    const [pendingServerToggle, setPendingServerToggle] = useState<{ serverId: number; isEnabled: boolean } | null>(null);

    // Toggle tool expansion
    const toggleToolExpansion = useCallback((toolId: number) => {
        setExpandedTools(prev => {
            const newSet = new Set(prev);
            if (newSet.has(toolId)) {
                newSet.delete(toolId);
            } else {
                newSet.add(toolId);
            }
            return newSet;
        });
    }, []);

    // Utility function to truncate text to specified number of lines
    const truncateText = useCallback((text: string, maxLines: number = 2) => {
        if (!text) return '';
        const words = text.split(' ');
        const maxWordsPerLine = 12; // Approximate words per line
        const maxWords = maxWordsPerLine * maxLines;

        if (words.length <= maxWords) return text;
        return words.slice(0, maxWords).join(' ') + '...';
    }, []);

    // 获取MCP服务器列表
    const getMcpServers = useCallback(() => {
        invoke<MCPServer[]>('get_mcp_servers')
            .then((servers) => {
                setMcpServers(servers);
                // 如果没有选中的服务器，选择第一个
                if (!selectedServer && servers.length > 0) {
                    setSelectedServer(servers.find(server => server.id === initialServerId) ?? (detailOnly ? null : servers[0]));
                }
                // 如果当前选中的服务器已被删除，选择第一个
                if (selectedServer && !servers.find(s => s.id === selectedServer.id)) {
                    setSelectedServer(!detailOnly && servers.length > 0 ? servers[0] : null);
                }
                // 加载所有服务器的工具用于搜索
                loadAllServerTools(servers);
            })
            .catch((e) => {
                toast.error('获取MCP服务器失败: ' + e);
            });
    }, [selectedServer, initialServerId, detailOnly]);

    // 加载所有服务器的工具（用于搜索穿透）
    const loadAllServerTools = useCallback(async (servers: MCPServer[]) => {
        const toolsMap = new Map<number, MCPServerTool[]>();
        await Promise.all(servers.map(async (server) => {
            try {
                const tools = await invoke<MCPServerTool[]>('get_mcp_server_tools', { serverId: server.id });
                toolsMap.set(server.id, tools);
            } catch {
                // 忽略单个服务器的工具加载失败
            }
        }));
        setAllServerTools(toolsMap);
    }, []);

    const retry = useDataRefresh({
        events: ["mcp_state_changed"],
        identity: `${selectedServer?.id ?? initialServerId ?? ""}:${editingServer?.id ?? ""}`,
        initial: true,
        refresh: async (isCurrent) => {
            setReadFailed(false);
            await refreshMcpState(isCurrent);
            if (isCurrent()) setServersLoaded(true);
        },
        onError: (error) => {
            setReadFailed(true);
            toast.error(`读取 MCP 配置失败: ${String(error)}`);
        },
    });

    async function refreshMcpState(isCurrent: () => boolean) {
        const servers = await invoke<MCPServer[]>("get_mcp_servers");
        const selected = servers.find((server) => server.id === (selectedServer?.id ?? initialServerId)) ?? (detailOnly ? null : servers[0]) ?? null;
        if (!isCurrent()) return;
        // 详情只需要当前服务和合并展示的 Office 工具。完整列表才需要全部工具用于搜索。
        const group = compact ? findOfficeToolGroup(servers) : undefined;
        const office = group && group.operation.id === selected?.id ? group.office : undefined;
        const toolServers = detailOnly
            ? servers.filter(server => server.id === selected?.id || server.id === office?.id)
            : servers;
        const [resources, prompts, toolEntries] = await Promise.all([
            selected ? invoke<MCPServerResource[]>("get_mcp_server_resources", { serverId: selected.id }) : Promise.resolve([]),
            selected ? invoke<MCPServerPrompt[]>("get_mcp_server_prompts", { serverId: selected.id }) : Promise.resolve([]),
            Promise.all(toolServers.map(async (server) => [server.id, await invoke<MCPServerTool[]>("get_mcp_server_tools", { serverId: server.id })] as const)),
        ]);
        if (!isCurrent()) return;
        setMcpServers(servers);
        setSelectedServer(selected);
        const toolsByServer = new Map(toolEntries);
        setServerTools(selected ? toolsByServer.get(selected.id) ?? [] : []);
        setServerResources(resources);
        setServerPrompts(prompts);
        setAllServerTools(toolsByServer);
        if (editingServer) {
            const updated = servers.find((server) => server.id === editingServer.id) ?? null;
            setEditingServer(updated);
            setBuiltinEditEnv(updated?.environment_variables ?? "");
            setBuiltinEditName(updated?.name ?? "");
            setBuiltinEditTimeout(updated?.timeout ?? null);
            if (!updated) { setServerDialogOpen(false); setBuiltinEditOpen(false); }
        }
        if (deletingServerId && !servers.some((server) => server.id === deletingServerId)) {
            setConfirmDialogOpen(false);
            setDeletingServerId(null);
        }
    }


    // 切换服务器启用状态
    const handleToggleServer = useCallback(async (serverId: number, isEnabled: boolean) => {
        // 如果是关闭 Agent MCP，先检查是否有 Skills 依赖
        if (!isEnabled) {
            const server = mcpServers.find(s => s.id === serverId);
            if (server) {
                const isAgent = server.command === AGENT_MCP_COMMAND;
                if (isAgent) {
                    try {
                        const checkResult = await checkDisableAgentMcp();
                        if (checkResult.affected_assistants.length > 0) {
                            setDisableOperationMcpCheckResult(checkResult);
                            setPendingServerToggle({ serverId, isEnabled });
                            setDisableOperationMcpConfirmOpen(true);
                            return;
                        }
                    } catch (e) {
                        console.error('检查工具集依赖失败:', e);
                    }
                }
            }
        }

        try {
            await invoke('toggle_mcp_server', { id: serverId, isEnabled });
            setMcpServers(prev => prev.map(server =>
                server.id === serverId ? { ...server, is_enabled: isEnabled } : server
            ));
            if (selectedServer && selectedServer.id === serverId) {
                setSelectedServer(prev => prev ? { ...prev, is_enabled: isEnabled } : null);
            }
            toast.success(`服务器已${isEnabled ? '启用' : '禁用'}`);
        } catch (e) {
            toast.error('切换服务器状态失败: ' + e);
        }
    }, [selectedServer, mcpServers, checkDisableAgentMcp]);

    // 确认关闭操作 MCP 并同时关闭所有 Skills
    const handleConfirmDisableOperationMcp = useCallback(async () => {
        if (!pendingServerToggle) return;

        try {
            await disableAgentMcpWithSkills();
            
            // 更新 UI 状态
            setMcpServers(prev => prev.map(s =>
                s.id === pendingServerToggle.serverId ? { ...s, is_enabled: false } : s
            ));
            if (selectedServer && selectedServer.id === pendingServerToggle.serverId) {
                setSelectedServer(prev => prev ? { ...prev, is_enabled: false } : null);
                // 清空已选服务器的能力数据，避免显示旧的启用数量
                setServerTools([]);
                setServerResources([]);
                setServerPrompts([]);
            }
            // 重新获取列表，确保显示的启用数量更新
            getMcpServers();

            toast.success('已关闭 Agent 工具集和相关Skills');
        } catch (e) {
            toast.error('关闭失败: ' + e);
        } finally {
            setDisableOperationMcpConfirmOpen(false);
            setDisableOperationMcpCheckResult(null);
            setPendingServerToggle(null);
        }
    }, [pendingServerToggle, selectedServer, disableAgentMcpWithSkills, getMcpServers]);

    // 打开新增服务器对话框
    const openAddServerDialog = useCallback((initialServerType?: string, initialConfig?: Partial<MCPServerRequest>) => {
        setEditingServer(null);
        setDialogInitialServerType(initialServerType);
        setDialogInitialConfig(initialConfig);
        setServerDialogOpen(true);
    }, []);

    // 打开编辑服务器对话框
    const openEditServerDialog = useCallback((server: MCPServer) => {
        if (onEditManaged) { onEditManaged(); return; }
        // Built-in servers (identified by is_builtin or aipp:* command) use env-only dialog
        const isBuiltin = server.is_builtin || (!!server.command && server.command.startsWith('aipp:'));
        if (isBuiltin) {
            setEditingServer(server);
            setBuiltinEditEnv(server.environment_variables || "");
            setBuiltinEditName(server.name || "");
            setBuiltinEditTimeout(server.timeout);
            setBuiltinEditOpen(true);
            return;
        }
        setEditingServer(server);
        setServerDialogOpen(true);
    }, [onEditManaged]);

    // 关闭服务器对话框
    const closeServerDialog = useCallback(() => {
        setServerDialogOpen(false);
        setEditingServer(null);
        setDialogInitialServerType(undefined);
        setDialogInitialConfig(undefined);
    }, []);

    // 服务器对话框提交
    const handleServerDialogSubmit = useCallback(() => {
        closeServerDialog();
        getMcpServers();
    }, [closeServerDialog, getMcpServers]);

    // 删除服务器
    const handleDeleteServer = useCallback((serverId: number) => {
        setDeletingServerId(serverId);
        setConfirmDialogOpen(true);
    }, []);

    const confirmDeleteServer = useCallback(async () => {
        if (!deletingServerId) return;

        try {
            await invoke('delete_mcp_server', { id: deletingServerId });
            toast.success('删除服务器成功');
            getMcpServers();
        } catch (e) {
            toast.error('删除服务器失败: ' + e);
        }

        setConfirmDialogOpen(false);
        setDeletingServerId(null);
    }, [deletingServerId, getMcpServers]);

    // 选择服务器
    const handleSelectServer = useCallback((server: MCPServer) => {
        setSelectedServer(server);
    }, []);

    // 刷新服务器能力
    const handleRefreshServerCapabilities = useCallback(async (serverId: number) => {
        setIsRefreshing(true);
        if (onRefreshManaged) {
            // Verification refreshes capabilities and emits mcp_state_changed, which reloads this view.
            try { await onRefreshManaged(); } finally { setIsRefreshing(false); }
            return;
        }
        try {
            if (!selectedServer?.is_builtin) {
                if (await refreshConnection(serverId)) toast.success('工具列表已更新');
                return;
            }
            const [tools, resources, prompts] = await invoke<[MCPServerTool[], MCPServerResource[], MCPServerPrompt[]]>(
                'refresh_mcp_server_capabilities',
                { serverId }
            );
            setServerTools(tools);
            setServerResources(resources);
            setServerPrompts(prompts);
            toast.success('服务器能力刷新成功');
        } catch (e) {
            toast.error('刷新服务器能力失败: ' + e);
        } finally {
            setIsRefreshing(false);
        }
    }, [onRefreshManaged, selectedServer?.is_builtin, refreshConnection]);

    // 更新工具配置
    const handleUpdateTool = useCallback(async (toolId: number, isEnabled: boolean, isAutoRun: boolean) => {
        const tool = serverTools.find(t => t.id === toolId);
        if (groupedOffice && tool?.server_id === groupedOffice.id && tool.tool_name === OFFICE_EDIT_TOOL) {
            await handleToggleServer(groupedOffice.id, isEnabled);
            return;
        }

        // 关闭 Agent 的 load_skill 时先确认
        if (!isEnabled && selectedServer?.command === AGENT_MCP_COMMAND) {
            if (tool && tool.tool_name === 'load_skill') {
                try {
                    const checkResult = await checkDisableAgentMcp();
                    if (checkResult.affected_assistants.length > 0) {
                        setDisableOperationMcpCheckResult(checkResult);
                        setPendingServerToggle({ serverId: selectedServer.id, isEnabled: false });
                        setDisableOperationMcpConfirmOpen(true);
                        return;
                    }
                } catch (e) {
                    console.error('检查 Agent 依赖失败:', e);
                }
            }
        }

        try {
            await invoke('update_mcp_server_tool', { toolId, isEnabled, isAutoRun });
            setServerTools(prev => prev.map(tool =>
                tool.id === toolId ? { ...tool, is_enabled: isEnabled, is_auto_run: isAutoRun } : tool
            ));
        } catch (e) {
            toast.error('更新工具配置失败: ' + e);
        }
    }, [selectedServer, serverTools, checkDisableAgentMcp, groupedOffice, handleToggleServer]);

    // 更新提示配置
    const handleUpdatePrompt = useCallback(async (promptId: number, isEnabled: boolean) => {
        try {
            await invoke('update_mcp_server_prompt', { promptId, isEnabled });
            setServerPrompts(prev => prev.map(prompt =>
                prompt.id === promptId ? { ...prompt, is_enabled: isEnabled } : prompt
            ));
        } catch (e) {
            toast.error('更新提示配置失败: ' + e);
        }
    }, []);

    // 处理模板选择
    const handleTemplateSelect = useCallback((template: MCPTemplate) => {
        if (template.id === 'builtin-search') {
            setBuiltinDialogOpen(true);
            return;
        }
        openAddServerDialog(template.template.transport_type, template.template);
    }, [openAddServerDialog]);

    // 处理JSON导入
    const handleJSONImport = useCallback(() => {
        setJsonImportDialogOpen(true);
    }, []);

    // 处理JSON导入确认  
    const handleJSONImportConfirm = useCallback(async (configs: MCPServerRequest[]) => {
        await importDisabled(configs);
        setJsonImportDialogOpen(false);
        getMcpServers();
        toast.success('连接已保存为停用状态');
    }, [getMcpServers]);

    // 关闭JSON导入对话框
    const closeJSONImportDialog = useCallback(() => {
        setJsonImportDialogOpen(false);
    }, []);

    // 下拉菜单选项
    const selectOptions: SelectOption[] = useMemo(() =>
        mcpServers.map(server => {
            const unexecutable = isMobilePlatform && !isMobileExecutableMcpServer(server);
            if (!isMobileLayout) {
                return {
                    id: server.id.toString(),
                    label: server.name,
                    description: unexecutable ? MOBILE_UNEXECUTABLE_LABEL : undefined,
                    icon: server.is_enabled ? <Zap className="h-4 w-4" /> : <MCP className="h-4 w-4" />
                };
            }
            // 移动端列表行：工具数 + 状态说明，右侧直接开关
            const tools = allServerTools.get(server.id);
            const summary = [
                tools ? `${tools.filter(tool => tool.is_enabled).length}/${tools.length} 个工具` : null,
                unexecutable ? MOBILE_UNEXECUTABLE_LABEL : server.transport_type,
            ].filter(Boolean).join(" · ");
            return {
                id: server.id.toString(),
                label: server.name,
                description: summary,
                icon: <MCP className="h-5 w-5" />,
                trailing: (
                    <Switch
                        checked={server.is_enabled}
                        aria-label={`启用 ${server.name}`}
                        onCheckedChange={(checked) => handleToggleServer(server.id, checked)}
                    />
                ),
            };
        }), [mcpServers, isMobilePlatform, isMobileLayout, allServerTools, handleToggleServer]);

    // 下拉菜单选择回调
    const handleSelectFromDropdown = useCallback((serverId: string) => {
        const server = mcpServers.find(s => s.id.toString() === serverId);
        if (server) {
            handleSelectServer(server);
        }
    }, [mcpServers, handleSelectServer]);

    // 新增按钮组件
    const addButton = useMemo(() => (
        <MCPActionDropdown
            onTemplateSelect={handleTemplateSelect}
            onJSONImport={handleJSONImport}
            className="bg-primary hover:bg-primary/90 text-primary-foreground shadow-sm hover:shadow-md transition-all"
        />
    ), [handleTemplateSelect, handleJSONImport]);

    // 侧边栏内容 - 使用 useMemo 避免重复创建（必须在条件返回之前）
    const filteredMcpServers = useMemo(() => {
        if (!searchQuery.trim()) return mcpServers;
        return mcpServers.filter(server => {
            if (PinyinFilter.matches(server.name, searchQuery)) return true;
            if (server.description && PinyinFilter.matches(server.description, searchQuery)) return true;
            const tools = allServerTools.get(server.id) || [];
            return tools.some(tool =>
                PinyinFilter.matches(tool.tool_name, searchQuery) ||
                (tool.tool_description && PinyinFilter.matches(tool.tool_description, searchQuery))
            );
        });
    }, [mcpServers, allServerTools, searchQuery, pinyinReady]);

    const sidebar = useMemo(() => (
        <SidebarList
            title="MCP列表"
            description="选择MCP进行配置"
            icon={<MCP className="h-5 w-5" />}
            searchValue={searchQuery}
            onSearchChange={setSearchQuery}
            searchPlaceholder="搜索MCP..."
            addButton={
                <MCPActionDropdown
                    onTemplateSelect={handleTemplateSelect}
                    onJSONImport={handleJSONImport}
                    variant="outline"
                    size="sm"
                    showIcon={false}
                />
            }
        >
            {!serversLoaded && !readFailed && <SettingsListLoading label="正在读取 MCP 列表" />}
            {filteredMcpServers.map((server) => (
                <ListItemButton
                    key={server.id}
                    isSelected={selectedServer?.id === server.id}
                    onClick={() => handleSelectServer(server)}
                >
                    <div className="flex items-center w-full">
                        <div className="flex-1 truncate">
                            <div className="truncate">{server.name}</div>
                            {isMobilePlatform && !isMobileExecutableMcpServer(server) && (
                                <div className="text-[10px] text-muted-foreground truncate">此设备不可执行</div>
                            )}
                        </div>
                        {server.is_enabled && (
                            <Zap className="h-3 w-3 ml-2 flex-shrink-0" />
                        )}
                    </div>
                </ListItemButton>
            ))}
        </SidebarList>
    ), [serversLoaded, readFailed, filteredMcpServers, selectedServer?.id, handleSelectServer, handleTemplateSelect, handleJSONImport, searchQuery, isMobilePlatform]);

    // 右侧内容 - 使用 useMemo 避免重复创建（必须在条件返回之前）
    const content = useMemo(() => selectedServer ? (isMobileLayout ? (
        <MobileMCPServerDetail
            server={selectedServer}
            tools={serverTools}
            prompts={serverPrompts}
            resources={serverResources}
            isRefreshing={isRefreshing}
            serverUnexecutable={isMobilePlatform && !isMobileExecutableMcpServer(selectedServer)}
            isToolUnexecutable={(toolName) => isMobilePlatform && isMobileUnexecutableBuiltinTool(selectedServer.command, toolName)}
            fixedAutoRunServerId={groupedOffice?.id}
            expandedTools={expandedTools}
            onToggleToolExpansion={toggleToolExpansion}
            onToggleServer={handleToggleServer}
            onRefresh={handleRefreshServerCapabilities}
            onEdit={openEditServerDialog}
            onDelete={handleDeleteServer}
            onUpdateTool={handleUpdateTool}
            onUpdatePrompt={handleUpdatePrompt}
            truncateText={truncateText}
        />
    ) : (
        <div className={toolDialog ? "flex min-h-0 flex-1 flex-col gap-3 px-5 pb-5" : compact ? "space-y-4" : "space-y-6"}>
            {compact ? (
                <div className={toolDialog ? "flex shrink-0 flex-wrap items-center justify-between gap-2 pt-3" : "flex flex-wrap items-center justify-between gap-3 rounded-lg border px-4 py-3"}>
                    <label className="flex items-center gap-3 text-sm">
                        <Switch
                            aria-label={toolDialog && selectedServer.is_builtin ? "启用工具集" : "启用此连接"}
                            checked={selectedServer.is_enabled}
                            onCheckedChange={(checked) => handleToggleServer(selectedServer.id, checked)}
                        />
                        {toolDialog ? (selectedServer.is_builtin ? '启用工具集' : '启用此连接') : selectedServer.is_enabled ? '已启用' : '已停用'}
                        <span className="text-xs text-muted-foreground">{selectedServer.transport_type} · 超时 {selectedServer.timeout ?? 30000}ms</span>
                    </label>
                    <div className="flex items-center gap-1">
                        <Button variant="ghost" size="sm" onClick={() => handleRefreshServerCapabilities(selectedServer.id)} disabled={isRefreshing} aria-label="测试连接并刷新能力">
                            <RefreshCw className={`h-4 w-4 ${isRefreshing ? 'animate-spin' : ''}`} />刷新工具
                        </Button>
                        <Button variant="ghost" size="sm" onClick={() => openEditServerDialog(selectedServer)} aria-label="编辑MCP">
                            <Edit className="h-4 w-4" />{onEditManaged ? '重新配置' : '编辑配置'}
                        </Button>
                    </div>
                </div>
            ) : (
            <div className="bg-background rounded-lg border border-border p-6">
                <div className="flex items-center justify-between mb-4">
                    <div className='mr-8 mb-5'>
                        <h3 className="text-lg font-semibold text-foreground">{selectedServer.name}</h3>
                        <p className="text-sm text-muted-foreground">{selectedServer.description || '暂无描述'}</p>
                        {isMobilePlatform && !isMobileExecutableMcpServer(selectedServer) && (
                            <p className="text-xs text-amber-600 dark:text-amber-400 mt-1">
                                此 MCP 依赖外部进程，移动端不可执行（可查看配置；HTTP 与 aipp:* 内置仍可用）。
                            </p>
                        )}
                    </div>
                    <div className="flex items-center gap-1">
                        <Switch
                            checked={selectedServer.is_enabled}
                            onCheckedChange={(checked) => handleToggleServer(selectedServer.id, checked)}
                        />
                        <Tooltip delayDuration={500}>
                            <TooltipTrigger asChild>
                                <Button
                                    variant="ghost"
                                    size="sm"
                                    onClick={() => handleRefreshServerCapabilities(selectedServer.id)}
                                    disabled={isRefreshing}
                                    iconLabel="测试连接并刷新能力"
                                >
                                    <RefreshCw className={`h-4 w-4 ${isRefreshing ? 'animate-spin' : ''}`} />
                                    {isMobilePlatform && <span>测试连接</span>}
                                </Button>
                            </TooltipTrigger>
                            <TooltipContent>重新获取能力</TooltipContent>
                        </Tooltip>

                        <Tooltip delayDuration={500}>
                            <TooltipTrigger asChild>
                                <Button
                                    variant="ghost"
                                    size="sm"
                                    onClick={() => openEditServerDialog(selectedServer)}
                                    iconLabel="编辑MCP"
                                >
                                    <Edit className="h-4 w-4" />
                                </Button>
                            </TooltipTrigger>
                            <TooltipContent>编辑MCP</TooltipContent>
                        </Tooltip>

                        {/* 系统内置工具集不显示删除按钮（is_deletable = false） */}
                        {selectedServer.is_deletable && (
                            <Tooltip delayDuration={500}>
                                <TooltipTrigger asChild>
                                    <Button
                                        variant="ghost"
                                        size="sm"
                                        onClick={() => handleDeleteServer(selectedServer.id)}
                                        iconLabel="删除MCP"
                                    >
                                        <Trash2 className="h-4 w-4 text-destructive" />
                                    </Button>
                                </TooltipTrigger>
                                <TooltipContent>删除MCP</TooltipContent>
                            </Tooltip>
                        )}
                    </div>
                </div>

                <div className="grid grid-cols-2 gap-4 text-sm">
                    <div>
                        <span className="font-medium text-foreground">传输类型:</span>
                        <Badge variant="secondary" className="ml-2">
                            {selectedServer.transport_type}
                        </Badge>
                    </div>
                    <div>
                        <span className="font-medium text-foreground">长期运行:</span>
                        <Badge variant={selectedServer.is_long_running ? "default" : "secondary"} className="ml-2">
                            {selectedServer.is_long_running ? "是" : "否"}
                        </Badge>
                    </div>
                    {selectedServer.timeout && (
                        <div>
                            <span className="font-medium text-foreground">超时时间:</span>
                            <span className="ml-2 text-muted-foreground">{selectedServer.timeout}ms</span>
                        </div>
                    )}
                </div>
            </div>

            )}

            {/* 能力列表 - 使用 Tabs */}
            <div className={toolDialog ? "flex min-h-0 flex-1 flex-col" : compact ? "" : "bg-background rounded-lg border border-border p-6"}>
                {!compact && <h4 className="text-md font-semibold text-foreground mb-4">MCP能力</h4>}

                {/* 动态计算需要显示的tabs */}
                {(() => {
                    const availableTabs = [];
                    if (serverTools.length > 0) availableTabs.push("tools");
                    if (serverPrompts.length > 0) availableTabs.push("prompts");
                    if (serverResources.length > 0) availableTabs.push("resources");

                    const defaultValue = availableTabs.length > 0 ? availableTabs[0] : "tools";
                    const gridCols = availableTabs.length === 1 ? "grid-cols-1" :
                        availableTabs.length === 2 ? "grid-cols-2" : "grid-cols-3";

                    return availableTabs.length > 0 ? (
                        <Tabs key={defaultValue} defaultValue={defaultValue} className={toolDialog ? "min-h-0 flex-1" : "w-full"}>
                            <TabsList className={`grid w-full ${gridCols} ${compact && availableTabs.length === 1 ? 'hidden' : ''}`}>
                                {serverTools.length > 0 && (
                                    <TabsTrigger value="tools">
                                        工具 ({serverTools.length})
                                    </TabsTrigger>
                                )}
                                {serverPrompts.length > 0 && (
                                    <TabsTrigger value="prompts">
                                        提示 ({serverPrompts.length})
                                    </TabsTrigger>
                                )}
                                {serverResources.length > 0 && (
                                    <TabsTrigger value="resources">
                                        资源 ({serverResources.length})
                                    </TabsTrigger>
                                )}
                            </TabsList>

                            {/* 工具列表 */}
                            {serverTools.length > 0 && (
                                <TabsContent value="tools" className={toolDialog ? "flex min-h-0 flex-col data-[state=inactive]:hidden" : compact && availableTabs.length === 1 ? "mt-0" : "mt-4"}>
                                    {toolDialog ? <MCPToolTable tools={serverTools} officeServerId={groupedOffice?.id}
                                        busy={toolDialog.busy || isRefreshing} onSetAll={toolDialog.onSetAll}
                                        onUpdate={handleUpdateTool} truncateText={truncateText} /> :
                                        <div className="space-y-3">
                                            {serverTools.map((tool) => (
                                                <MCPToolItem
                                                    key={tool.id}
                                                    tool={tool}
                                                    isExpanded={expandedTools.has(tool.id)}
                                                    onToggleExpansion={toggleToolExpansion}
                                                    onUpdateTool={handleUpdateTool}
                                                    truncateText={truncateText}
                                                    showAutoRun={tool.server_id !== groupedOffice?.id}
                                                    mobileUnexecutable={
                                                        isMobilePlatform
                                                        && isMobileUnexecutableBuiltinTool(selectedServer?.command, tool.tool_name)
                                                    }
                                                />
                                            ))}
                                        </div>}
                                </TabsContent>
                            )}

                            {/* 提示列表 */}
                            {serverPrompts.length > 0 && (
                                <TabsContent value="prompts" className={toolDialog ? "min-h-0 overflow-y-auto overscroll-contain" : "mt-4"}>
                                    <div className="space-y-3">
                                        {serverPrompts.map((prompt) => (
                                            <div key={prompt.id} className="flex items-center justify-between p-3 bg-muted rounded-lg">
                                                <div className="flex-1">
                                                    <div className="font-medium text-foreground">{prompt.prompt_name}</div>
                                                    {prompt.prompt_description && (
                                                        <div className="text-sm text-muted-foreground mt-1">{prompt.prompt_description}</div>
                                                    )}
                                                </div>
                                                <div className="flex items-center gap-2">
                                                    <span className="text-sm text-foreground">启用</span>
                                                    <Switch
                                                        checked={prompt.is_enabled}
                                                        onCheckedChange={(checked) =>
                                                            handleUpdatePrompt(prompt.id, checked)
                                                        }
                                                    />
                                                </div>
                                            </div>
                                        ))}
                                    </div>
                                </TabsContent>
                            )}

                            {/* 资源列表 */}
                            {serverResources.length > 0 && (
                                <TabsContent value="resources" className={toolDialog ? "min-h-0 overflow-y-auto overscroll-contain" : "mt-4"}>
                                    <div className="space-y-3">
                                        {serverResources.map((resource) => (
                                            <div key={resource.id} className="p-3 bg-muted rounded-lg">
                                                <div className="font-medium text-foreground">{resource.resource_name}</div>
                                                <div className="text-sm text-muted-foreground mt-1">{resource.resource_uri}</div>
                                                {resource.resource_description && (
                                                    <div className="text-sm text-muted-foreground mt-1">{resource.resource_description}</div>
                                                )}
                                                <Badge variant="outline" className="mt-2">{resource.resource_type}</Badge>
                                            </div>
                                        ))}
                                    </div>
                                </TabsContent>
                            )}

                        </Tabs>
                    ) : (
                        <div className="text-center py-8">
                            <MCP className="h-12 w-12 text-muted-foreground mx-auto mb-4" />
                            <p className="text-sm text-muted-foreground">暂无能力数据</p>
                            <p className="text-xs text-muted-foreground mt-1">点击上方"{compact ? '刷新工具' : '刷新能力'}"按钮获取服务器能力</p>
                        </div>
                    );
                })()}
            </div>
        </div>
    )) : (
        <EmptyState
            icon={<MCP className="h-8 w-8 text-muted-foreground" />}
            title="选择一个MCP服务器"
            description="从左侧列表中选择一个服务器开始配置"
        />
    ), [selectedServer, serverTools, serverPrompts, serverResources, expandedTools, isRefreshing, handleToggleServer, handleRefreshServerCapabilities, openEditServerDialog, handleDeleteServer, toggleToolExpansion, handleUpdateTool, handleUpdatePrompt, truncateText, isMobilePlatform, isMobileLayout, compact, toolDialog, onEditManaged, groupedOffice?.id]);

    if (!serversLoaded) {
        if (detailOnly) return <SettingsLoading retry={readFailed ? retry : undefined} />;
        return <ConfigPageLayout sidebar={sidebar} selectOptions={[]} content={<SettingsLoading retry={readFailed ? retry : undefined} />} />;
    }

    // 空状态
    if (mcpServers.length === 0) {
        return (
            <>
                <ConfigPageLayout
                    sidebar={null}
                    content={null}
                    emptyState={
                        <EmptyState
                            icon={<MCP className="h-8 w-8 text-muted-foreground" />}
                            title="还没有配置MCP服务器"
                            description="开始添加你的第一个MCP服务器，扩展AI助手的能力"
                            action={
                                <MCPActionDropdown
                                    onTemplateSelect={handleTemplateSelect}
                                    onJSONImport={handleJSONImport}
                                    className="bg-primary hover:bg-primary/90 text-primary-foreground shadow-lg hover:shadow-xl transition-all"
                                />
                            }
                        />
                    }
                    showEmptyState={true}
                />

                {/* MCP服务器对话框 - 空状态时也需要渲染 */}
                <MCPServerDialog
                    isOpen={serverDialogOpen}
                    onClose={closeServerDialog}
                    onSubmit={handleServerDialogSubmit}
                    editingServer={editingServer}
                    initialServerType={dialogInitialServerType}
                    initialConfig={dialogInitialConfig}
                />

                {/* JSON导入对话框 */}
                <JSONImportDialog
                    isOpen={jsonImportDialogOpen}
                    onClose={closeJSONImportDialog}
                    onImport={handleJSONImportConfirm}
                />

                {/* 内置工具对话框 - 空状态时也需要渲染 */}
                <BuiltinToolDialog
                    isOpen={builtinDialogOpen}
                    onClose={() => setBuiltinDialogOpen(false)}
                    onSubmit={() => {
                        setBuiltinDialogOpen(false);
                        getMcpServers();
                    }}
                />
            </>
        );
    }

    return (
        <>
            {refreshDialog}
            {detailOnly ? content : <ConfigPageLayout
                sidebar={sidebar}
                content={content}
                selectOptions={selectOptions}
                selectedOptionId={selectedServer?.id.toString()}
                onSelectOption={handleSelectFromDropdown}
                selectPlaceholder="选择MCP服务器"
                addButton={addButton}
            />}

            {/* MCP服务器对话框 */}
            <MCPServerDialog
                isOpen={serverDialogOpen}
                onClose={closeServerDialog}
                onSubmit={handleServerDialogSubmit}
                editingServer={editingServer}
                initialServerType={dialogInitialServerType}
                initialConfig={dialogInitialConfig}
            />

            {/* JSON导入对话框 */}
            <JSONImportDialog
                isOpen={jsonImportDialogOpen}
                onClose={closeJSONImportDialog}
                onImport={handleJSONImportConfirm}
            />

            {/* 内置工具对话框 */}
            <BuiltinToolDialog
                isOpen={builtinDialogOpen}
                onClose={() => setBuiltinDialogOpen(false)}
                onSubmit={() => {
                    setBuiltinDialogOpen(false);
                    getMcpServers();
                }}
            />

            {/* 内置工具编辑对话框 */}
            {editingServer && (
                <BuiltinToolDialog
                    isOpen={builtinEditOpen}
                    editing
                    initialName={editingServer.name}
                    initialDescription={editingServer.description || ''}
                    initialCommand={editingServer.command || ''}
                    initialEnvText={builtinEditEnv}
                    initialTimeout={editingServer.timeout}
                    onEnvChange={setBuiltinEditEnv}
                    onNameChange={setBuiltinEditName}
                    onTimeoutChange={setBuiltinEditTimeout}
                    onClose={() => setBuiltinEditOpen(false)}
                    onSubmit={async () => {
                        // Save name and env changes via update API
                        try {
                            const req: MCPServerRequest = {
                                name: builtinEditName || editingServer.name,
                                description: editingServer.description || undefined,
                                transport_type: editingServer.transport_type,
                                command: editingServer.command || undefined,
                                environment_variables: builtinEditEnv,
                                url: editingServer.url || undefined,
                                timeout: builtinEditTimeout ?? editingServer.timeout ?? undefined,
                                is_long_running: editingServer.is_long_running,
                                is_enabled: editingServer.is_enabled,
                                is_builtin: editingServer.is_builtin,
                                proxy_enabled: editingServer.proxy_enabled || false,
                            };
                            await invoke('update_mcp_server', { id: editingServer.id, request: req });

                            // 立即更新 selectedServer 以确保下次编辑时显示最新数据
                            if (selectedServer && selectedServer.id === editingServer.id) {
                                setSelectedServer({
                                    ...selectedServer,
                                    name: builtinEditName || editingServer.name,
                                    environment_variables: builtinEditEnv,
                                    timeout: builtinEditTimeout ?? editingServer.timeout,
                                });
                            }

                            toast.success('已保存内置工具配置');
                            setBuiltinEditOpen(false);
                            getMcpServers();
                        } catch (e) {
                            toast.error('保存失败: ' + e);
                        }
                    }}
                />
            )}

            {/* 确认删除对话框 */}
            <ConfirmDialog
                isOpen={confirmDialogOpen}
                title="确认删除"
                confirmText="确定要删除这个MCP服务器吗？删除后相关配置将无法恢复。"
                onConfirm={confirmDeleteServer}
                onCancel={() => setConfirmDialogOpen(false)}
            />

            {/* 关闭 Agent MCP 确认对话框 */}
            <ConfirmDialog
                isOpen={disableOperationMcpConfirmOpen}
                title="确认关闭 Agent 工具集"
                confirmText={
                    disableOperationMcpCheckResult
                        ? `关闭该工具集将同时禁用以下助手的Skills：\n${
                            disableOperationMcpCheckResult.affected_assistants
                                .map(a => `• ${a.assistant_name}（${a.enabled_skills_count}个Skills）`)
                                .join('\n')
                          }\n\n确定要继续吗？`
                        : "关闭 Agent 工具集将同时禁用相关的Skills。确定要继续吗？"
                }
                onConfirm={handleConfirmDisableOperationMcp}
                onCancel={() => {
                    setDisableOperationMcpConfirmOpen(false);
                    setDisableOperationMcpCheckResult(null);
                    setPendingServerToggle(null);
                }}
            />
        </>
    );
};

export default MCPConfig;
