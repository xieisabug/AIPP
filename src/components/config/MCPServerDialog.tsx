import React, { useState, useEffect, useCallback } from 'react';
import { invoke } from "@tauri-apps/api/core";
import { Button } from '../ui/button';
import { Switch } from '../ui/switch';
import { Textarea } from '../ui/textarea';
import { Input } from '../ui/input';
import { Label } from '../ui/label';
import {
    Dialog,
    CompactDialogContent,
    CompactDialogHeader,
    CompactDialogBody,
    CompactDialogFooter,
} from '../ui/dialog';
import { Accordion, AccordionContent, AccordionItem, AccordionTrigger } from '../ui/accordion';
import { toast } from 'sonner';
import { MCPServer, MCPServerRequest, MCP_TRANSPORT_TYPES } from '../../data/MCP';
import CustomSelect from '../CustomSelect';
import { useIsMobilePlatform } from '@/hooks/use-platform';
import { isAippBuiltinCommand, isMobileExecutableMcpServer } from '@/lib/mobileUnsupported';
import { KeyRound } from 'lucide-react';
import { useVaultItems } from '@/hooks/useVaultItems';
import VaultRefField from './vault/VaultRefField';
import VaultPickerDialog, { type VaultPick } from './vault/VaultPickerDialog';
import { containsVaultRef, envVaultRefs, formatVaultRef } from './vault/vaultRefs';

interface MCPServerDialogProps {
    isOpen: boolean;
    onClose: () => void;
    onSubmit: () => void;
    editingServer?: MCPServer | null;
    initialServerType?: string;
    initialConfig?: Partial<MCPServerRequest>;
}

const MCPServerDialog: React.FC<MCPServerDialogProps> = ({
    isOpen,
    onClose,
    onSubmit,
    editingServer,
    initialServerType,
    initialConfig
}) => {
    const isMobilePlatform = useIsMobilePlatform();
    const readOnly = isMobilePlatform && !!editingServer && !isMobileExecutableMcpServer(editingServer);
    // Form state
    const [formData, setFormData] = useState<MCPServerRequest>({
        name: '',
        description: '',
        transport_type: 'http',
        command: '',
        environment_variables: '',
        headers: '',
        url: '',
        timeout: 30000,
        is_long_running: false,
        is_enabled: true,
        proxy_enabled: false,
    });

    // 保险箱引用：只给用户自己配置的 HTTP / stdio 连接使用
    const vault = useVaultItems(isOpen);
    const [envPickerOpen, setEnvPickerOpen] = useState(false);

    // UI state
    const [isSubmitting, setIsSubmitting] = useState(false);
    const [fieldError, setFieldError] = useState<{ field: string; message: string } | null>(null);
    // Header rows state for HTTP
    type HeaderRow = { id: string; key: string; value: string };
    const [headerRows, setHeaderRows] = useState<HeaderRow[]>([]);

    // helpers for headers KV <-> JSON string
    const parseHeadersToRows = useCallback((headersStr?: string | null): HeaderRow[] => {
        if (!headersStr) return [];
        try {
            const v = JSON.parse(headersStr);
            if (v && typeof v === 'object' && !Array.isArray(v)) {
                const entries = Object.entries(v as Record<string, unknown>)
                    .filter(([, val]) => typeof val === 'string') as Array<[string, string]>;
                return entries.map(([k, v], idx) => ({ id: `${Date.now()}-${idx}-${k}`, key: k, value: v }));
            }
        } catch (_) {
            // ignore invalid JSON; keep empty rows
        }
        return [];
    }, []);

    const rowsToHeadersString = useCallback((rows: HeaderRow[]) => {
        const obj: Record<string, string> = {};
        rows.forEach(r => {
            const key = r.key.trim();
            if (key) obj[key] = r.value;
        });
        return Object.keys(obj).length ? JSON.stringify(obj, null, 2) : '';
    }, []);

    // 初始化界面数据
    useEffect(() => {
        if (editingServer) {
            // 尝试对已保存的 headers 进行 JSON pretty-print（仅当是合法 JSON 对象时）
            let prettyHeaders = editingServer.headers || '';
            if (prettyHeaders) {
                try {
                    const parsed = JSON.parse(prettyHeaders);
                    if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
                        prettyHeaders = JSON.stringify(parsed, null, 2);
                    }
                } catch (_) {
                    // 保留原始字符串（用户可能保存了暂时不合法的内容，我们不强制格式化）
                }
            }
            setFormData({
                name: editingServer.name,
                description: editingServer.description || '',
                transport_type: editingServer.transport_type,
                command: editingServer.command || '',
                environment_variables: editingServer.environment_variables || '',
                headers: prettyHeaders,
                url: editingServer.url || '',
                timeout: editingServer.timeout || 30000,
                is_long_running: editingServer.is_long_running,
                is_enabled: editingServer.is_enabled,
                proxy_enabled: editingServer.proxy_enabled || false,
            });
            // initialize header rows from existing headers
            setHeaderRows(parseHeadersToRows(prettyHeaders));
        } else {
            // 重置表单，使用可选的初始配置
            const defaultConfig: MCPServerRequest = {
                name: '',
                description: '',
                transport_type: initialServerType || (isMobilePlatform ? 'http' : 'stdio'),
                command: '',
                environment_variables: '',
                headers: '',
                url: '',
                timeout: 30000,
                is_long_running: false,
                is_enabled: true,
                proxy_enabled: false,
            };

            // 合并初始配置
            const finalConfig = initialConfig ? { ...defaultConfig, ...initialConfig } : defaultConfig;

            setFormData(finalConfig);
            // initialize rows from default/initial config
            setHeaderRows(parseHeadersToRows(finalConfig.headers));
        }
    }, [editingServer, isOpen, initialServerType, initialConfig, isMobilePlatform]);

    // 更新表单字段
    const updateField = useCallback((field: keyof MCPServerRequest, value: any) => {
        setFormData(prev => ({
            ...prev,
            [field]: value
        }));
    }, []);

    // Keep formData.headers in sync with headerRows for http
    useEffect(() => {
        if (formData.transport_type === 'http') {
            const headersStr = rowsToHeadersString(headerRows);
            if (headersStr !== (formData.headers || '')) {
                setFormData(prev => ({ ...prev, headers: headersStr }));
            }
        }
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [headerRows, formData.transport_type]);

    // 用户切换类型时才重建请求头行：切到 HTTP 用已保存的字符串重建，切走则清空行（字符串保留）。
    // 不能写成依赖 transport_type 的 effect：挂载时它会和初始化 effect 在同一次提交里运行，
    // 读到旧的空 headers，把初始化刚设置的行清掉。
    const changeTransportType = useCallback((value: string) => {
        setFormData(prev => ({ ...prev, transport_type: value }));
        setHeaderRows(value === 'http' ? parseHeadersToRows(formData.headers) : []);
    }, [formData.headers, parseHeadersToRows]);

    const addHeaderRow = useCallback(() => {
        setHeaderRows(prev => [...prev, { id: `${Date.now()}-${prev.length}`, key: '', value: '' }]);
    }, []);
    const removeHeaderRow = useCallback((id: string) => {
        setHeaderRows(prev => prev.filter(r => r.id !== id));
    }, []);
    const updateHeaderRow = useCallback((id: string, patch: Partial<HeaderRow>) => {
        setHeaderRows(prev => prev.map(r => (r.id === id ? { ...r, ...patch } : r)));
    }, []);

    const vaultCapable = formData.transport_type === 'http'
        || (formData.transport_type === 'stdio' && !isAippBuiltinCommand(formData.command) && !formData.command?.startsWith('agent-plugin-stdio:'));
    // 保存后会被确认的目标：HTTP 是地址的 origin，stdio 是这条启动命令
    const vaultTarget = (() => {
        if (formData.transport_type === 'http') {
            try { return new URL(formData.url || '').origin; } catch { return null; }
        }
        const command = formData.command?.trim();
        return command ? `本机程序 ${command.length > 60 ? `${command.slice(0, 60)}…` : command}` : null;
    })();
    const envRefs = envVaultRefs(formData.environment_variables);
    const usesVault = containsVaultRef(formData.environment_variables) || containsVaultRef(formData.headers);

    const insertEnvReference = useCallback(({ ref, prefix, variableName }: VaultPick) => {
        setFormData(prev => {
            const current = prev.environment_variables || '';
            const line = `${variableName}=${formatVaultRef(ref, prefix)}`;
            return { ...prev, environment_variables: current.trim() ? `${current.replace(/\s+$/, '')}\n${line}` : line };
        });
    }, []);

    // 处理表单提交
    const handleSubmit = useCallback(async () => {
        if (readOnly) return;
        // Validation
        if (!formData.name.trim()) {
            setFieldError({ field: 'name', message: '请输入MCP服务器名称' });
            toast.error('请输入MCP服务器名称');
            return;
        }

        if (formData.transport_type === 'stdio' && !formData.command?.trim()) {
            toast.error('Stdio类型需要提供命令');
            return;
        }

        if (
            isMobilePlatform
            && formData.transport_type === 'stdio'
            && !isAippBuiltinCommand(formData.command)
        ) {
            toast.error('MOBILE_UNSUPPORTED: 外部 stdio MCP 不支持移动平台；请使用 HTTP MCP 或 aipp:* 内置工具');
            return;
        }

        if ((formData.transport_type === 'http') && !formData.url?.trim()) {
            setFieldError({ field: 'url', message: 'HTTP类型需要提供URL' });
            toast.error('HTTP类型需要提供URL');
            return;
        }

        if (formData.transport_type === 'http') {
            try {
                const parsed = new URL(formData.url || '');
                if (!['https:', 'http:'].includes(parsed.protocol) || parsed.username || parsed.password) throw new Error('地址必须使用 HTTP/HTTPS；认证请使用请求头');
            } catch (error) {
                setFieldError({ field: 'url', message: `无效的 MCP 地址：${String(error)}` });
                return;
            }
        }
        setFieldError(null);

        setIsSubmitting(true);

        try {
            let serverId: number;

            if (editingServer) {
                await invoke('update_mcp_server', {
                    id: editingServer.id,
                    request: formData
                });
                serverId = editingServer.id;
                toast.success('更新MCP服务器成功');
            } else {
                serverId = await invoke<number>('add_mcp_server', {
                    request: formData
                });
                toast.success('添加MCP服务器成功');

                // 新增服务器后自动获取能力
                if (formData.is_enabled) try {
                    await invoke('refresh_mcp_server_capabilities', { serverId });
                    toast.success('自动获取服务器能力成功');
                } catch (e) {
                    console.warn('自动获取能力失败:', e);
                    toast.warning(`服务器 ${serverId} 已保存，但连接/获取能力失败：${String(e)}`);
                }
            }

            onSubmit();
        } catch (e) {
            toast.error(`${editingServer ? '更新' : '添加'}MCP服务器失败: ${e}`);
        } finally {
            setIsSubmitting(false);
        }
    }, [formData, editingServer, onSubmit, isMobilePlatform, readOnly]);

    // 处理取消
    const handleCancel = useCallback(() => {
        onClose();
    }, [onClose]);

    return (
        <Dialog open={isOpen} onOpenChange={(open) => !open && !isSubmitting && handleCancel()}>
            <CompactDialogContent className="h-[min(760px,88dvh)] sm:max-w-3xl">
                <CompactDialogHeader
                    title={editingServer ? '编辑 MCP 服务器' : '新增 MCP 服务器'}
                    subtitle={editingServer?.name}
                    description="配置 MCP 服务器连接参数与高级选项"
                    closeDisabled={isSubmitting}
                />
                <CompactDialogBody className="flex flex-col gap-4">
                    {fieldError && (
                        <p role="alert" className="rounded-md border border-destructive/30 bg-destructive/5 px-3 py-2 text-xs text-destructive">
                            {fieldError.field}: {fieldError.message}
                        </p>
                    )}
                    {readOnly && (
                        <p role="status" className="rounded-md border border-border bg-muted/40 px-3 py-2 text-xs text-muted-foreground">
                            此工具依赖桌面执行能力，移动端只读保留原配置。
                        </p>
                    )}
                    <fieldset disabled={readOnly} className="space-y-5">
                    {/* 基本信息 */}
                    <div className="space-y-4">
                        <div className="space-y-2">
                            <Label htmlFor="name">ID *</Label>
                            <Input
                                id="name"
                                aria-invalid={fieldError?.field === 'name'}
                                placeholder="例如：fetch-mcp"
                                value={formData.name}
                                onChange={(e) => updateField('name', e.target.value)}
                            />
                        </div>

                        <div className="space-y-2">
                            <Label htmlFor="description">描述</Label>
                            <Textarea
                                id="description"
                                placeholder="MCP功能描述..."
                                rows={2}
                                value={formData.description}
                                onChange={(e) => updateField('description', e.target.value)}
                            />
                        </div>


                        <div className="space-y-2">
                            <label className="text-sm font-medium text-foreground">MCP类型 *</label>
                            <CustomSelect
                                options={MCP_TRANSPORT_TYPES}
                                value={formData.transport_type}
                                onChange={changeTransportType}
                            />
                            {isMobilePlatform && formData.transport_type === 'stdio' && !isAippBuiltinCommand(formData.command) && (
                                <p className="text-xs text-amber-600 dark:text-amber-400">
                                    移动端外部 stdio 进程不可执行。请改用 HTTP，或将命令设为 aipp:* 内置工具（不会与外部 stdio 一并禁用）。
                                </p>
                            )}
                        </div>


                        {/* Stdio specific fields */}
                        {formData.transport_type === 'stdio' && (
                            <div className="space-y-2">
                                <Label htmlFor="command">命令 *</Label>
                                <Textarea
                                    id="command"
                                    placeholder="例如：npx @modelcontextprotocol/server-filesystem /path/to/directory"
                                    rows={3}
                                    value={formData.command}
                                    onChange={(e) => updateField('command', e.target.value)}
                                />
                            </div>
                        )}

                        {/* HTTP specific fields */}
                        {(formData.transport_type === 'http') && (
                            <div className="space-y-2">
                                <Label htmlFor="url">URL *</Label>
                                <Input
                                    id="url"
                                    aria-invalid={fieldError?.field === 'url'}
                                    type="url"
                                    placeholder="例如：http://localhost:3000/mcp"
                                    value={formData.url}
                                    onChange={(e) => updateField('url', e.target.value)}
                                />
                            </div>
                        )}

                        <div className="space-y-2">
                            <div className="flex items-center justify-between gap-2">
                                <Label htmlFor="environment_variables">环境变量</Label>
                                {vault.available && vaultCapable && (
                                    <Button type="button" variant="ghost" size="sm" className="h-7 gap-1 px-2" onClick={() => setEnvPickerOpen(true)}>
                                        <KeyRound className="h-3.5 w-3.5" />
                                        插入保险箱凭据
                                    </Button>
                                )}
                            </div>
                            <Textarea
                                id="environment_variables"
                                placeholder="KEY1=value1&#10;KEY2=value2"
                                rows={5}
                                className="font-mono text-xs resize-none h-40 overflow-auto leading-5"
                                value={formData.environment_variables}
                                onChange={(e) => updateField('environment_variables', e.target.value)}
                            />
                            {envRefs.length > 0 && (
                                <ul className="space-y-1 text-xs" data-aipp-slot="mcp-env-vault-refs">
                                    {envRefs.map((ref, index) => {
                                        const item = vault.items.find(i => i.id === ref.id);
                                        return (
                                            <li key={`${ref.name}-${index}`} className="flex items-center gap-1.5">
                                                <span className="font-mono">{ref.name}</span>
                                                <span className="text-muted-foreground">→</span>
                                                <KeyRound className="h-3 w-3 text-muted-foreground" />
                                                {item
                                                    ? <span>{item.name}</span>
                                                    : <span className="text-destructive">{vault.available ? '条目已删除，请重新选择' : '此设备不支持凭据保险箱'}</span>}
                                            </li>
                                        );
                                    })}
                                </ul>
                            )}
                            <VaultPickerDialog
                                open={envPickerOpen}
                                onClose={() => setEnvPickerOpen(false)}
                                items={vault.items}
                                suggestedName={`MCP ${formData.name || ''} · 环境变量`}
                                targetHint={vaultTarget}
                                askVariableName
                                onPick={insertEnvReference}
                            />
                        </div>
                    </div>

                    {/* 高级设置 */}
                    <Accordion type="single" collapsible>
                        <AccordionItem value="advanced">
                            <AccordionTrigger>高级设置</AccordionTrigger>
                            <AccordionContent className="space-y-4">
                                <div className="space-y-2">
                                    <Label htmlFor="timeout">请求超时 (毫秒)</Label>
                                    <Input
                                        id="timeout"
                                        type="number"
                                        min="1000"
                                        max="300000"
                                        step="1000"
                                        value={formData.timeout || 30000}
                                        onChange={(e) => updateField('timeout', parseInt(e.target.value) || 30000)}
                                    />
                                </div>

                                <div className="flex items-center justify-between gap-3">
                                    <div className="min-w-0">
                                        <Label>是否长期运行</Label>
                                        <p className="text-sm text-muted-foreground mt-1">长期运行的服务器会保持连接状态</p>
                                    </div>
                                    <Switch
                                        checked={formData.is_long_running}
                                        onCheckedChange={(checked) => updateField('is_long_running', checked)}
                                    />
                                </div>

                                {(formData.transport_type === 'http') && (
                                    <div className="space-y-2">
                                        <Label>自定义请求头</Label>
                                        <div className="space-y-2">
                                            {headerRows.map((row) => (
                                                <div key={row.id} className="flex gap-2 items-center">
                                                    <Input
                                                        placeholder="Header 名称，例如 Authorization"
                                                        value={row.key}
                                                        onChange={(e) => updateHeaderRow(row.id, { key: e.target.value })}
                                                        className="flex-[0.45]"
                                                    />
                                                    <div className="flex-1 min-w-0">
                                                        <VaultRefField
                                                            vault={vault}
                                                            ariaLabel={`${row.key || 'Header'} 的值`}
                                                            placeholder="Header 值，例如 Bearer ${API_KEY}"
                                                            value={row.value}
                                                            onChange={(value) => updateHeaderRow(row.id, { value })}
                                                            allowPrefix
                                                            headerName={row.key}
                                                            suggestedName={`MCP ${formData.name || ''} · ${row.key || '请求头'}`}
                                                            targetHint={vaultTarget}
                                                        />
                                                    </div>
                                                    <Button
                                                        type="button"
                                                        variant="outline"
                                                        onClick={() => removeHeaderRow(row.id)}
                                                    >
                                                        删除
                                                    </Button>
                                                </div>
                                            ))}
                                            <div>
                                                <Button type="button" variant="secondary" onClick={addHeaderRow}>
                                                    添加Header
                                                </Button>
                                            </div>
                                        </div>
                                        <p className="text-xs text-muted-foreground">支持 ${'{'}VAR{'}'} 环境变量占位符；重复键以最后一次填写为准；空键将被忽略</p>
                                    </div>
                                )}

                                {(formData.transport_type === 'http') && (
                                    <div className="flex items-center justify-between gap-3">
                                        <div className="min-w-0">
                                            <Label>使用网络代理进行请求</Label>
                                            <p className="text-sm text-muted-foreground mt-1">启用后将使用全局网络代理配置</p>
                                        </div>
                                        <Switch
                                            checked={formData.proxy_enabled || false}
                                            onCheckedChange={(checked) => updateField('proxy_enabled', checked)}
                                        />
                                    </div>
                                )}
                            </AccordionContent>
                        </AccordionItem>
                    </Accordion>
                </fieldset>
                {usesVault && vaultTarget && (
                    <p className="rounded-lg bg-muted/50 px-3 py-2 text-xs text-muted-foreground" data-aipp-slot="mcp-vault-confirm-hint">
                        保存后，引用的保险箱凭据将被确认用于 {vaultTarget}
                    </p>
                )}
                </CompactDialogBody>
                <CompactDialogFooter>
                    <Button
                        type="button"
                        variant="outline"
                        onClick={handleCancel}
                        disabled={isSubmitting}
                        className="min-h-11 px-4 sm:min-h-9"
                    >
                        取消
                    </Button>
                    <Button
                        type="button"
                        onClick={handleSubmit}
                        disabled={isSubmitting || readOnly}
                        className="min-h-11 px-5 sm:min-h-9"
                    >
                        {isSubmitting ? '保存中...' : '确定'}
                    </Button>
                </CompactDialogFooter>
            </CompactDialogContent>
        </Dialog>
    );
};

export default MCPServerDialog;
