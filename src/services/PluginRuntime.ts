import { groupPluginApi, showPluginForm } from "./plugins/groupApi";
import React from "react";
import ReactDOM from "react-dom";
import { invoke, convertFileSrc } from "@tauri-apps/api/core";
import { hasPluginPermission } from "./plugins/pluginPermissions";
import { createPluginInvoke } from "./mobilePluginInvoke";
import { emit, listen } from "@tauri-apps/api/event";
import { appDataDir } from "@tauri-apps/api/path";
import { Alert, AlertDescription, AlertTitle } from "../components/ui/alert";
import { Badge } from "../components/ui/badge";
import { Button } from "../components/ui/button";
import { Card, CardContent, CardDescription, CardFooter, CardHeader, CardTitle } from "../components/ui/card";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "../components/ui/dialog";
import { Input } from "../components/ui/input";
import {
    Select,
    SelectContent,
    SelectItem,
    SelectLabel,
    SelectSeparator,
    SelectTrigger,
    SelectValue,
} from "../components/ui/select";
import { Separator } from "../components/ui/separator";
import { Table, TableBody, TableCaption, TableCell, TableHead, TableHeader, TableRow } from "../components/ui/table";
import { Textarea } from "../components/ui/textarea";
import IconButton from "../components/IconButton";
import { toast } from "sonner";
import type { AssistantDetail, AssistantPrompt } from "@/data/Assistant";
import type { ConversationWithMessages } from "@/data/Conversation";
import { markdownRegistry, type MarkdownTagRegistration } from "./markdownRegistry";
import {
    mcpToolComponentRegistry,
    type McpToolComponentRegistration,
} from "./mcpToolComponentRegistry";
import { avatarRegistry } from "@/components/avatar/avatarRegistry";

type PluginConstructor = new () => AippPlugin | AippAssistantTypePlugin;

interface BackendPluginItem {
    isolated?: boolean;
    pluginId: number;
    name: string;
    version: string;
    code: string;
    pluginType: string[];
    permissions: string[];
    runtime?: {
        type: string;
        entry: string;
        protocol?: string | null;
        checksum?: string | null;
    } | null;
    contributions?: PluginContributions;
    isActive: boolean;
}

export interface PluginSelectOption {
    value: string;
    label: string;
    tooltip?: string | null;
}

export interface PluginViewContribution {
    id: string;
    location: string;
    title: string;
    description?: string | null;
}

export interface PluginActionContribution {
    command?: string;
    when?: "user" | "member";
    id: string;
    location: string;
    title: string;
    description?: string | null;
    order?: number | null;
}

export interface PluginSlotContribution {
    id: string;
    location: string;
    title?: string | null;
    description?: string | null;
    order?: number | null;
}

export interface PluginAssistantFormFieldContribution {
    key: string;
    label: string;
    type: string;
    placeholder?: string | null;
    description?: string | null;
    tooltip?: string | null;
    defaultValue?: unknown;
    options?: PluginSelectOption[];
}

export interface PluginContributions {
    groupApp?: { title: string };
    hooks?: Array<{
        name: string;
        kind?: string;
        priority?: number;
        timeoutMs?: number;
        failurePolicy?: string;
        isActive?: boolean;
    }>;
    views?: PluginViewContribution[];
    actions?: PluginActionContribution[];
    slots?: PluginSlotContribution[];
    assistantFormFields?: PluginAssistantFormFieldContribution[];
}

interface PluginDataItem {
    dataId: number;
    pluginId: number;
    sessionId: string;
    dataKey: string;
    dataValue: string | null;
    createdAt: string;
    updatedAt: string;
}

interface PluginAssistantConfigItem {
    configId: number;
    pluginId: number;
    assistantId: number;
    configKey: string;
    configValue: string | null;
    updatedAt: string;
}

interface PluginUpdateAssistantPromptRequest {
    assistantId: number | string;
    prompt: string;
    expectedPromptId?: number;
    expectedOldPrompt?: string;
}

interface AssistantSystemItem {
    id: number;
    name: string;
    assistant_type: number;
}

interface ModelSystemItem {
    id: number;
    name: string;
    code: string;
    llm_provider_id: number;
}

interface TextRunUsage {
    prompt_tokens?: number | null;
    completion_tokens?: number | null;
    total_tokens?: number | null;
}

interface TextRunResponse {
    content: string;
    model: string;
    usage?: TextRunUsage | null;
}

interface RunAssistantTextOptions {
    assistantId: number | string;
    prompt: string;
    systemPrompt?: string;
    context?: string;
}

interface RunModelTextOptions {
    modelId: string;
    prompt: string;
    systemPrompt?: string;
    context?: string;
}

interface PluginSqlQueryRequest {
    sql: string;
    params?: unknown[];
    maxRows?: number;
}

interface PluginDataQueryRequest extends PluginSqlQueryRequest {
    database: string;
}

interface PluginSqlQueryResult {
    columns: string[];
    rows: unknown[][];
    rowCount: number;
    truncated: boolean;
}

interface PluginSqlExecuteRequest {
    sql: string;
    params?: unknown[];
}

interface PluginSqlExecuteResult {
    rowsAffected: number;
    lastInsertRowid: number;
}

interface PluginCreateConversationRequest {
    assistantId: number;
    conversationName?: string;
}

interface PluginAppendMessageRequest {
    conversationId: number;
    messageType: string;
    content: string;
    metadata?: unknown;
}

interface PluginUpdateMessageMetadataRequest {
    messageId: number;
    metadata?: unknown;
}

interface PluginComfyUiConnectionRequest {
    baseUrl: string;
}

interface PluginComfyUiGenerateRequest {
    baseUrl: string;
    workflow: unknown;
    prompt: string;
    promptNodeId?: string;
    promptInputName?: string;
    conversationId: number;
    messageId: number;
}

interface PluginComfyUiGenerateResult {
    promptId: string;
    attachmentId: number;
    fileName: string;
}

interface PluginHttpRequestSpec {
    method: string;
    url: string;
    headers?: Record<string, string>;
    query?: Record<string, string>;
    body?: unknown;
}

interface PluginImageTaskRequest {
    create: PluginHttpRequestSpec;
    poll: {
        request: PluginHttpRequestSpec;
        taskIdPath: string;
        statusPath: string;
        successValues?: string[];
        failureValues?: string[];
        resultPath: string;
        resultUrlsPath?: string;
        parseJsonString?: boolean;
        intervalMs?: number;
        timeoutMs?: number;
    };
    conversationId: number;
    messageId: number;
}

interface PluginImageTaskResult {
    taskId: string;
    attachmentId: number;
    fileName: string;
}

interface PluginDatabaseColumnSchema {
    name: string;
    dataType: string;
    notNull: boolean;
    defaultValue?: string | null;
    primaryKey: boolean;
}

interface PluginDatabaseTableSchema {
    name: string;
    objectType: string;
    sql?: string | null;
    columns: PluginDatabaseColumnSchema[];
}

interface PluginDatabaseSchema {
    database: string;
    tables: PluginDatabaseTableSchema[];
}

type HookAction = "continue" | "replace" | "patch" | "block" | "approvalRequired";

interface PluginHookResult {
    action?: HookAction;
    context?: unknown;
    patch?: unknown;
    message?: string | null;
    metadata?: unknown;
}

type PluginHookHandler = (context: unknown) => PluginHookResult | void | Promise<PluginHookResult | void>;

interface JsPluginHookRequest {
    requestId: string;
    pluginCode: string;
    hookName: string;
    context: unknown;
}

type PluginThemeMode = "light" | "dark" | "both";

interface PluginThemeDefinition {
    id: string;
    label: string;
    mode?: PluginThemeMode;
    variables: Record<string, string>;
    description?: string;
    extraCss?: string;
    windowCss?: Record<string, string>;
}

interface RegisteredPluginTheme extends PluginThemeDefinition {
    ownerCode: string;
}

interface FeatureConfigListItem {
    id: number;
    feature_code: string;
    key: string;
    value: string;
}

interface DisplayConfigSnapshot {
    theme: string;
    color_mode: string;
    user_message_markdown_render: string;
    code_theme_light: string;
    code_theme_dark: string;
}

const BUILTIN_THEME_IDS = new Set<string>(["default", "newyear"]);
const PLUGIN_THEME_REGISTRY_STORAGE_KEY = "aipp-plugin-theme-registry";

interface StoredPluginThemeDefinition {
    label: string;
    mode: PluginThemeMode;
    variables: Record<string, string>;
    description?: string;
    extraCss?: string;
    windowCss?: Record<string, string>;
}

export interface LoadedPlugin {
    pluginId: number;
    name: string;
    version: string;
    code: string;
    pluginType: string[];
    contributions?: PluginContributions;
    instance: AippPlugin | AippAssistantTypePlugin | null;
    loadError?: string;
    fileAccessDenied?: boolean;
}

class PluginFilePermissionError extends Error {}

class PluginRuntime {
    private readonly isolatedStops = new Map<string, () => void>();
    private plugins: LoadedPlugin[] = [];
    private loadPromise: Promise<LoadedPlugin[]> | null = null;
    private refreshQueued = false;
    private loadedScripts = new Set<string>();
    private pluginThemes = new Map<string, RegisteredPluginTheme>();
    private hookHandlers = new Map<string, PluginHookHandler>();
    private hookBridgeStarted = false;

    async loadPlugins(forceReload = false): Promise<LoadedPlugin[]> {
        if (!forceReload && this.plugins.length > 0) {
            return this.plugins;
        }
        if (this.loadPromise) {
            if (forceReload) this.refreshQueued = true;
            return this.loadPromise;
        }

        const load = async () => {
            let force = forceReload;
            let result: LoadedPlugin[];
            do {
                this.refreshQueued = false;
                result = await this.loadPluginsInternal(force);
                force = true;
            } while (this.refreshQueued);
            return result;
        };
        this.loadPromise = load().finally(() => {
            this.loadPromise = null;
        });
        return this.loadPromise;
    }

    async reloadPlugins(): Promise<LoadedPlugin[]> {
        return this.loadPlugins(true);
    }

    private async loadPluginsInternal(forceReload: boolean): Promise<LoadedPlugin[]> {
        this.exposeReactGlobals();
        const pluginItems = await invoke<BackendPluginItem[]>("get_enabled_plugins");
        const activeItems = pluginItems.filter((plugin) => {
            const runtimeType = plugin.runtime?.type ?? "js";
            return plugin.isActive && runtimeType === "js";
        });
        const activeCodes = new Set(activeItems.map((plugin) => plugin.code));
        const baseDir = await appDataDir();
        const normalizedBaseDir = baseDir.endsWith("/") ? baseDir.slice(0, -1) : baseDir;
        const loaded: LoadedPlugin[] = [];

        for (const [code, stop] of this.isolatedStops) {
            if (forceReload || !activeCodes.has(code)) { stop(); this.isolatedStops.delete(code); }
        }
        if (forceReload) {
            this.plugins.forEach((loadedPlugin) => this.clearPluginThemesForPlugin(loadedPlugin.code));
            this.plugins.forEach((loadedPlugin) => this.clearMarkdownTagsForPlugin(loadedPlugin.code));
            this.plugins.forEach((loadedPlugin) => this.clearMcpToolComponentsForPlugin(loadedPlugin.code));
            this.plugins.forEach((loadedPlugin) => this.clearHookHandlersForPlugin(loadedPlugin.code));
            this.plugins = [];
        }
        this.clearStalePluginThemes(activeCodes);
        this.clearStaleMarkdownTags(activeCodes);
        this.clearStaleMcpToolComponents(activeCodes);
        this.clearStaleHookHandlers(activeCodes);
        this.startHookBridge();

        for (const plugin of activeItems) {
            try {
                const loadedPlugin = await this.loadSinglePlugin(plugin, normalizedBaseDir, forceReload);
                loaded.push(loadedPlugin);
            } catch (error) {
                console.error(`[PluginRuntime] Failed to load plugin '${plugin.code}':`, error);
                loaded.push({
                    pluginId: plugin.pluginId,
                    name: plugin.name,
                    version: plugin.version,
                    code: plugin.code,
                    pluginType: plugin.pluginType,
                    contributions: plugin.contributions,
                    instance: null,
                    loadError: `plugin_id=${plugin.pluginId}; plugin=${plugin.code}; stage=load: ${error instanceof Error ? error.message : String(error)}`,
                    fileAccessDenied: error instanceof PluginFilePermissionError,
                });
            }
        }

        this.plugins = loaded;
        await avatarRegistry.syncFromBackend();
        return loaded;
    }

    private exposeReactGlobals(): void {
        const globalWindow = window as Window & {
            React?: typeof React;
            ReactDOM?: typeof ReactDOM;
        };
        globalWindow.React = React;
        globalWindow.ReactDOM = ReactDOM;
    }

    private async loadSinglePlugin(
        plugin: BackendPluginItem,
        normalizedBaseDir: string,
        forceReload: boolean
    ): Promise<LoadedPlugin> {
        const entry = plugin.runtime?.entry || "dist/main.js";
        const pluginScriptPath = `${normalizedBaseDir}/plugin/${plugin.code}/${entry}`;
        const readSource = () => invoke<string>("read_plugin_script", {
            pluginId: plugin.pluginId, entry, isolated: !!plugin.isolated, permissions: plugin.permissions,
        });
        if (plugin.isolated) {
            const { startIsolatedPlugin } = await import("./plugins/isolatedPlugin");
            const source = await readSource();
            const api = this.createSystemApi(plugin, normalizedBaseDir);
            type Method = (...args: never[]) => unknown;
            const methods = new Map<string, Method>();
            const expose = (permission: string, entries: Record<string, Method>) => {
                if (hasPluginPermission(plugin.permissions, permission)) {
                    for (const [name, method] of Object.entries(entries)) {
                        methods.set(name, async (...args) => {
                            await invoke("validate_isolated_plugin_access", { pluginId: plugin.pluginId, permission });
                            return method(...args);
                        });
                    }
                }
            };
            expose("conversation.read", { "group.messages.byUid": api.group.messages.byUid });
            expose("group.records", { "group.get": api.group.get, "group.locate": api.group.locate,
                "group.records.list": api.group.records.list, "group.records.put": api.group.records.put,
                "group.records.remove": api.group.records.remove, "ui.form": showPluginForm });
            expose("group.post", { "group.postCard": api.group.postCard });
            expose("group.receipts.read", { "group.receipts": api.group.receipts });
            expose("plugin.storage", { getData: api.getData, getAllData: api.getAllData, setData: api.setData,
                "storage.query": api.storage.query, "storage.execute": api.storage.execute, "storage.schema": api.storage.schema });
            expose("assistant.config", { "assistantConfig.get": api.assistantConfig.get, "assistantConfig.getAll": api.assistantConfig.getAll, "assistantConfig.set": api.assistantConfig.set });
            expose("assistant.read", { "assistants.getDetail": api.assistants.getDetail, listAssistants: api.listAssistants });
            expose("assistant.prompt.write", { "assistants.updatePrompt": api.assistants.updatePrompt });
            expose("conversation.read", { "conversations.getWithMessages": api.conversations.getWithMessages });
            expose("conversation.write", { "actions.createConversation": api.actions.createConversation, "actions.appendMessage": api.actions.appendMessage,
                "actions.updateMessageMetadata": api.actions.updateMessageMetadata });
            for (const p of plugin.permissions.filter(p => p === "*" || p.startsWith("data.read.") || p === "data.*")) {
                expose(p, { "data.query": api.data.query, "data.schema": api.data.schema });
            }
            expose("network.comfyui", { "comfyui.testConnection": api.comfyui.testConnection, "comfyui.generateAndAttach": api.comfyui.generateAndAttach });
            expose("network.image-generation", { "imageGeneration.executeTask": api.imageGeneration.executeTask });
            const sandbox = await startIsolatedPlugin(plugin, source, methods);
            try {
                for (const name of sandbox.hookNames) {
                    this.registerHookHandler(plugin,name, context => sandbox.hook(name, context) as Promise<PluginHookResult>);
                }
            } catch (error) {
                sandbox.stop();
                this.clearHookHandlersForPlugin(plugin.code);
                throw error;
            }
            this.isolatedStops.set(plugin.code, sandbox.stop);
            return { ...plugin, instance: sandbox.instance };
        }
        if (forceReload) {
            this.loadedScripts.delete(pluginScriptPath);
            this.removeInjectedScripts(pluginScriptPath);
        }

        if (!this.loadedScripts.has(pluginScriptPath)) {
            this.clearPluginGlobals(plugin);
            try {
                this.injectScript(pluginScriptPath, await readSource());
            } catch (error) {
                if (typeof error === "string" && error.startsWith("PLUGIN_FILE_PERMISSION_DENIED:")) {
                    throw new PluginFilePermissionError(error);
                }
                throw error;
            }
            this.loadedScripts.add(pluginScriptPath);
        }

        const PluginCtor = this.findPluginConstructor(plugin);
        if (!PluginCtor) {
            throw new Error(`入口 ${entry} 未导出插件构造函数（${plugin.code}）。`);
        }

        try {
            const instance = new PluginCtor();
            await this.callOnPluginLoad(instance, plugin, normalizedBaseDir);
            return {
                pluginId: plugin.pluginId,
                name: plugin.name,
                version: plugin.version,
                code: plugin.code,
                pluginType: plugin.pluginType,
                contributions: plugin.contributions,
                instance,
            };
        } catch (error) {
            throw new Error(`插件初始化失败：${error instanceof Error ? error.message : String(error)}`);
        }
    }

    private clearPluginGlobals(plugin: BackendPluginItem): void {
        const globalWindow = window as unknown as Record<string, unknown> & Window;
        const pascalCode = this.toPascalCase(plugin.code);
        const pascalName = this.toPascalCase(plugin.name || "");
        const keys = new Set<string>([
            plugin.code,
            pascalCode,
            `${pascalCode}Plugin`,
            pascalName,
            `${pascalName}Plugin`,
            "SamplePlugin",
        ]);

        keys.forEach((key) => {
            if (key) {
                globalWindow[key] = undefined;
            }
        });
    }

    private removeInjectedScripts(pluginScriptPath: string): void {
        const scripts = document.querySelectorAll<HTMLScriptElement>("script[data-plugin-script-path]");
        scripts.forEach((script) => {
            if (script.dataset.pluginScriptPath === pluginScriptPath) {
                script.remove();
            }
        });
    }

    private async callOnPluginLoad(
        instance: AippPlugin | AippAssistantTypePlugin,
        plugin: BackendPluginItem,
        normalizedBaseDir: string
    ): Promise<void> {
        const pluginInstance = instance as {
            onPluginLoad?: (systemApi: SystemApi) => void | Promise<void>;
        };
        if (typeof pluginInstance.onPluginLoad !== "function") {
            return;
        }
        const systemApi = this.createSystemApi(plugin, normalizedBaseDir);
        await Promise.resolve(pluginInstance.onPluginLoad(systemApi));
    }

    private createSystemApi(plugin: BackendPluginItem, normalizedBaseDir: string): SystemApi {
        const pluginId = plugin.pluginId;
        // All SDK commands (including the generic bridge) share the same mobile contract.
        const pluginInvoke = createPluginInvoke(pluginId);
        const pluginCode = plugin.code;
        const normalizePositiveId = (value: number | string, fieldName: string): number => {
            const normalizedValue = Number(value);
            if (!Number.isFinite(normalizedValue) || normalizedValue <= 0) {
                throw new Error(`${fieldName} must be a positive number`);
            }
            return normalizedValue;
        };

        const comfyuiApi = {
            testConnection: async (request: PluginComfyUiConnectionRequest) => {
                this.assertPluginPermission(plugin, "network.comfyui");
                await pluginInvoke("plugin_comfyui_test_connection", { pluginId, request });
            },
            generateAndAttach: async (request: PluginComfyUiGenerateRequest) => {
                this.assertPluginPermission(plugin, "network.comfyui");
                this.assertPluginPermission(plugin, "conversation.write");
                return pluginInvoke<PluginComfyUiGenerateResult>("plugin_comfyui_generate_and_attach", { pluginId, request });
            },
        };

        const imageGenerationApi = {
            testConnection: async (request: { provider: string; baseUrl: string; apiKey?: string }) => {
                if (request.provider !== "comfyui") {
                    this.assertPluginPermission(plugin, "network.image-generation");
                    if (!request.apiKey?.trim()) throw new Error("图片供应商 API Key 不能为空");
                    const url = new URL(request.baseUrl);
                    if (!/^https?:$/.test(url.protocol) || url.username || url.password || url.search || url.hash) throw new Error("图片供应商地址必须是无凭据的 http/https URL");
                    return;
                }
                return comfyuiApi.testConnection({ baseUrl: request.baseUrl });
            },
            generateAndAttach: async (request: PluginComfyUiGenerateRequest & { provider: "comfyui" }) => {
                return comfyuiApi.generateAndAttach(request);
            },
            executeTask: async (request: PluginImageTaskRequest) => {
                this.assertPluginPermission(plugin, "network.image-generation");
                this.assertPluginPermission(plugin, "conversation.write");
                return pluginInvoke<PluginImageTaskResult>("plugin_execute_image_task", { pluginId, request });
            },
        };

        return {
            pluginId,
            pluginCode,
            group: groupPluginApi(pluginId, pluginInvoke),
            listAssistants: async () => pluginInvoke<AssistantSystemItem[]>("get_assistants"),
            listModels: async () => pluginInvoke<ModelSystemItem[]>("get_models_for_select"),
            getData: async (key: string, sessionId = "global") => {
                const dataMap = await this.getPluginDataMap(pluginId, sessionId);
                return dataMap.get(key) ?? null;
            },
            assetUrl: (relativePath: string) => {
                const normalizedRelativePath = this.normalizePluginAssetPath(relativePath);
                return convertFileSrc(`${normalizedBaseDir}/plugin/${pluginCode}/${normalizedRelativePath}`);
            },
            getAllData: async (sessionId = "global") => {
                const dataMap = await this.getPluginDataMap(pluginId, sessionId);
                const result: Record<string, string | null> = {};
                dataMap.forEach((value, key) => {
                    result[key] = value;
                });
                return result;
            },
            setData: async (key: string, value: string | null, sessionId = "global") => {
                await pluginInvoke("set_plugin_data", {
                    pluginId,
                    sessionId,
                    key,
                    value,
                });
            },
            runAssistantText: async (options: RunAssistantTextOptions) => {
                const assistantId = Number(options.assistantId);
                if (!Number.isFinite(assistantId) || assistantId <= 0) {
                    throw new Error("assistantId must be a positive number");
                }
                return pluginInvoke<TextRunResponse>("artifact_ai_ask", {
                    request: {
                        assistant_id: assistantId,
                        prompt: options.prompt,
                        system_prompt: options.systemPrompt,
                        context: options.context,
                    },
                });
            },
            runModelText: async (options: RunModelTextOptions) => {
                const modelId = String(options.modelId || "").trim();
                if (!modelId) {
                    throw new Error("modelId is required");
                }
                return pluginInvoke<TextRunResponse>("artifact_model_ask", {
                    request: {
                        model_id: modelId,
                        prompt: options.prompt,
                        system_prompt: options.systemPrompt,
                        context: options.context,
                    },
                });
            },
            registerTheme: (theme: PluginThemeDefinition) => {
                this.registerPluginTheme(plugin, theme);
            },
            unregisterTheme: (themeId: string) => {
                this.unregisterPluginThemeForOwner(plugin.code, themeId);
            },
            listThemes: async () => this.listDisplayThemes(),
            registerMarkdownTag: (registration: MarkdownTagRegistration) => {
                this.assertPluginPermission(plugin, "markdown.register");
                markdownRegistry.registerTag(plugin.code, registration);
            },
            unregisterMarkdownTag: (tagName: string) => {
                markdownRegistry.unregisterTag(plugin.code, tagName);
            },
            listMarkdownTags: async () =>
                markdownRegistry
                    .listTags()
                    .filter((tag) => tag.ownerCode === plugin.code)
                    .map((tag) => ({
                        tagName: tag.tagName,
                        attributes: [...tag.attributes],
                        render: tag.render,
                    })),
            registerMcpToolComponent: (registration: McpToolComponentRegistration) => {
                this.assertPluginPermission(plugin, "mcp.tool-component.register");
                mcpToolComponentRegistry.register(plugin.code, registration);
            },
            unregisterMcpToolComponent: (componentId: string) => {
                mcpToolComponentRegistry.unregister(plugin.code, componentId);
            },
            listMcpToolComponents: async () =>
                mcpToolComponentRegistry
                    .listComponents()
                    .filter((component) => component.ownerCode === plugin.code)
                    .map((component) => ({
                        id: component.id,
                        label: component.label,
                        description: component.description,
                        match: component.match.map((matcher) => ({ ...matcher })),
                        priority: component.priority,
                        render: component.render,
                    })),
            hooks: {
                register: (hookName: string, handler: PluginHookHandler) => {
                    this.registerHookHandler(plugin, hookName, handler);
                },
                unregister: (hookName: string) => {
                    this.unregisterHookHandler(plugin.code, hookName);
                },
            },
            data: {
                query: async (request: PluginDataQueryRequest) => {
                    const database = this.normalizeDataDatabaseName(request.database);
                    this.assertPluginPermission(plugin, `data.read.${database}`);
                    return pluginInvoke<PluginSqlQueryResult>("plugin_data_query", {
                        pluginId,
                        request: {
                            ...request,
                            database,
                        },
                    });
                },
                schema: async (databaseName: string) => {
                    const database = this.normalizeDataDatabaseName(databaseName);
                    this.assertPluginPermission(plugin, `data.read.${database}`);
                    return pluginInvoke<PluginDatabaseSchema>("plugin_data_schema", {
                        pluginId,
                        database,
                    });
                },
            },
            storage: {
                query: async (request: PluginSqlQueryRequest) => {
                    this.assertPluginPermission(plugin, "plugin.storage");
                    return pluginInvoke<PluginSqlQueryResult>("plugin_storage_query", {
                        pluginId,
                        request,
                    });
                },
                execute: async (request: PluginSqlExecuteRequest) => {
                    this.assertPluginPermission(plugin, "plugin.storage");
                    return pluginInvoke<PluginSqlExecuteResult>("plugin_storage_execute", {
                        pluginId,
                        request,
                    });
                },
                schema: async () => {
                    this.assertPluginPermission(plugin, "plugin.storage");
                    return pluginInvoke<PluginDatabaseSchema>("plugin_storage_schema", {
                        pluginId,
                    });
                },
            },
            conversations: {
                getWithMessages: async (conversationId: number | string) => {
                    this.assertPluginPermission(plugin, "conversation.read");
                    return pluginInvoke<ConversationWithMessages>("plugin_get_conversation_with_messages", {
                        pluginId,
                        conversationId: normalizePositiveId(conversationId, "conversationId"),
                    });
                },
            },
            assistants: {
                getDetail: async (assistantId: number | string) => {
                    this.assertPluginPermission(plugin, "assistant.read");
                    return pluginInvoke<AssistantDetail>("plugin_get_assistant_detail", {
                        pluginId,
                        assistantId: normalizePositiveId(assistantId, "assistantId"),
                    });
                },
                updatePrompt: async (request: PluginUpdateAssistantPromptRequest) => {
                    this.assertPluginPermission(plugin, "assistant.prompt.write");
                    const prompt = String(request.prompt || "").trim();
                    if (!prompt) {
                        throw new Error("prompt is required");
                    }
                    return pluginInvoke<AssistantPrompt>("plugin_update_assistant_prompt", {
                        pluginId,
                        request: {
                            assistantId: normalizePositiveId(request.assistantId, "assistantId"),
                            prompt,
                            expectedPromptId: request.expectedPromptId,
                            expectedOldPrompt: request.expectedOldPrompt,
                        },
                    });
                },
            },
            assistantConfig: {
                get: async (assistantId: number | string, key: string) => {
                    this.assertPluginPermission(plugin, "assistant.config");
                    const normalizedAssistantId = normalizePositiveId(assistantId, "assistantId");
                    const configs = await pluginInvoke<PluginAssistantConfigItem[]>("get_plugin_assistant_configs", {
                        pluginId,
                        assistantId: normalizedAssistantId,
                    });
                    return configs.find((item) => item.configKey === key)?.configValue ?? null;
                },
                getAll: async (assistantId: number | string) => {
                    this.assertPluginPermission(plugin, "assistant.config");
                    const normalizedAssistantId = normalizePositiveId(assistantId, "assistantId");
                    const configs = await pluginInvoke<PluginAssistantConfigItem[]>("get_plugin_assistant_configs", {
                        pluginId,
                        assistantId: normalizedAssistantId,
                    });
                    const result: Record<string, string | null> = {};
                    configs.forEach((item) => {
                        result[item.configKey] = item.configValue ?? null;
                    });
                    return result;
                },
                set: async (assistantId: number | string, key: string, value: string | null) => {
                    this.assertPluginPermission(plugin, "assistant.config");
                    const normalizedAssistantId = normalizePositiveId(assistantId, "assistantId");
                    await pluginInvoke("set_plugin_assistant_config", {
                        pluginId,
                        assistantId: normalizedAssistantId,
                        key,
                        value,
                    });
                },
            },
            actions: {
                createConversation: async (request: PluginCreateConversationRequest) => {
                    this.assertPluginPermission(plugin, "conversation.write");
                    return pluginInvoke<number>("plugin_create_conversation", {
                        pluginId,
                        request,
                    });
                },
                appendMessage: async (request: PluginAppendMessageRequest) => {
                    this.assertPluginPermission(plugin, "conversation.write");
                    return pluginInvoke<Message>("plugin_append_message", {
                        pluginId,
                        request,
                    });
                },
                updateMessageMetadata: async (request: PluginUpdateMessageMetadataRequest) => {
                    this.assertPluginPermission(plugin, "conversation.write");
                    return pluginInvoke<Message>("plugin_update_message_metadata", {
                        pluginId,
                        request,
                    });
                },
            },
            comfyui: comfyuiApi,
            imageGeneration: imageGenerationApi,
            getDisplayConfig: async () => this.getDisplayConfig(),
            applyTheme: async (themeId: string) => this.applyDisplayTheme(themeId),
            toast: {
                success: (message: string) => toast.success(message),
                error: (message: string) => toast.error(message),
                info: (message: string) => toast.info(message),
                warning: (message: string) => toast.warning(message),
            },
            ui: {
                form: showPluginForm,
                Alert,
                AlertDescription,
                AlertTitle,
                Badge,
                Button,
                IconButton,
                Card,
                CardContent,
                CardDescription,
                CardFooter,
                CardHeader,
                CardTitle,
                Dialog,
                DialogContent,
                DialogDescription,
                DialogHeader,
                DialogTitle,
                Input,
                Select,
                SelectContent,
                SelectItem,
                SelectLabel,
                SelectSeparator,
                SelectTrigger,
                SelectValue,
                Separator,
                Table,
                TableBody,
                TableCaption,
                TableCell,
                TableHead,
                TableHeader,
                TableRow,
                Textarea,
            },
            invoke: async <T = unknown>(
                command: string,
                args?: Record<string, unknown>
            ): Promise<T> => pluginInvoke<T>(command, args ?? {}),
        };
    }

    renderSendButtonSlot(
        plugins: LoadedPlugin[],
        location: "chat.input.send-button-visual" | "chat.input.send-button-icon",
        context: Record<string, unknown> & { activeTheme: string },
    ): React.ReactNode {
        return this.renderInputSlot(plugins, location, context);
    }

    renderInputSlot(
        plugins: LoadedPlugin[],
        location: "chat.input.send-button-visual" | "chat.input.send-button-icon" | "chat.input.decoration",
        context: Record<string, unknown> & { activeTheme: string },
    ): React.ReactNode {
        const themeOwner = this.pluginThemes.get(context.activeTheme)?.ownerCode;
        const entries = plugins
            .filter((plugin) => plugin.code === themeOwner ||
                (location !== "chat.input.decoration" && !plugin.pluginType.includes("themeType")))
            .flatMap((plugin) => (plugin.contributions?.slots ?? [])
                .filter((slot) => slot.location === location)
                .map((slot) => ({ plugin, slot })))
            .sort((a, b) => (a.slot.order ?? 100) - (b.slot.order ?? 100) || a.plugin.code.localeCompare(b.plugin.code));

        for (const { plugin, slot } of entries) {
            const instance = plugin.instance;
            if (!instance || !("renderSlot" in instance) || typeof instance.renderSlot !== "function") continue;
            try {
                const rendered = instance.renderSlot(slot.id, context);
                if (rendered) return rendered;
            } catch (error) {
                console.error(`[PluginRuntime] Failed to render slot '${slot.id}' from '${plugin.code}':`, error);
            }
        }
        return null;
    }

    async listDisplayThemes(): Promise<PluginThemeDefinition[]> {
        return [...this.pluginThemes.values()]
            .map((theme) => ({
                id: theme.id,
                label: theme.label,
                mode: theme.mode,
                variables: { ...theme.variables },
                description: theme.description,
                extraCss: theme.extraCss,
                windowCss: theme.windowCss ? { ...theme.windowCss } : undefined,
            }))
            .sort((a, b) => a.label.localeCompare(b.label));
    }

    /** 某个插件当前注册的主题变量（插件市场用来画配色预览）。 */
    listThemeVariablesOf(pluginCode: string): Record<string, string>[] {
        return [...this.pluginThemes.values()]
            .filter((theme) => theme.ownerCode === pluginCode)
            .map((theme) => ({ ...theme.variables }));
    }

    private registerPluginTheme(plugin: BackendPluginItem, theme: PluginThemeDefinition): void {
        const themeId = this.normalizeThemeId(theme.id);
        if (!themeId) {
            throw new Error("theme.id is required");
        }
        const existing = this.pluginThemes.get(themeId);
        if (existing && existing.ownerCode !== plugin.code) {
            throw new Error(`theme.id '${themeId}' is already registered by plugin '${existing.ownerCode}'`);
        }
        const registeredTheme: RegisteredPluginTheme = {
            id: themeId,
            label: String(theme.label || "").trim() || themeId,
            mode: this.normalizeThemeMode(theme.mode),
            variables: this.normalizeThemeVariables(theme.variables),
            description: theme.description ? String(theme.description).trim() : undefined,
            extraCss: this.normalizeThemeExtraCss(theme.extraCss),
            windowCss: this.normalizeThemeWindowCss(theme.windowCss),
            ownerCode: plugin.code,
        };
        this.pluginThemes.set(themeId, registeredTheme);
        this.upsertThemeStyleElement(registeredTheme);
        this.persistPluginThemeRegistryToStorage();
    }

    private unregisterPluginThemeForOwner(pluginCode: string, themeId: string): void {
        const normalizedId = this.normalizeThemeId(themeId);
        const existing = this.pluginThemes.get(normalizedId);
        if (!existing || existing.ownerCode !== pluginCode) {
            return;
        }
        this.pluginThemes.delete(normalizedId);
        this.removeThemeStyleElement(normalizedId);
        this.persistPluginThemeRegistryToStorage();
    }

    private clearPluginThemesForPlugin(pluginCode: string): void {
        const themeIds = [...this.pluginThemes.entries()]
            .filter(([, theme]) => theme.ownerCode === pluginCode)
            .map(([themeId]) => themeId);
        themeIds.forEach((themeId) => {
            this.pluginThemes.delete(themeId);
            this.removeThemeStyleElement(themeId);
        });
        if (themeIds.length > 0) {
            this.persistPluginThemeRegistryToStorage();
        }
    }

    private clearMarkdownTagsForPlugin(pluginCode: string): void {
        markdownRegistry.clearTagsForPlugin(pluginCode);
    }

    private clearMcpToolComponentsForPlugin(pluginCode: string): void {
        mcpToolComponentRegistry.clearForOwner(pluginCode);
    }

    private clearStalePluginThemes(activePluginCodes: Set<string>): void {
        const staleThemeIds = [...this.pluginThemes.entries()]
            .filter(([, theme]) => !activePluginCodes.has(theme.ownerCode))
            .map(([themeId]) => themeId);
        staleThemeIds.forEach((themeId) => {
            this.pluginThemes.delete(themeId);
            this.removeThemeStyleElement(themeId);
        });
        if (staleThemeIds.length > 0) {
            this.persistPluginThemeRegistryToStorage();
        }
    }

    private clearStaleMarkdownTags(activePluginCodes: Set<string>): void {
        markdownRegistry.clearStaleTags(activePluginCodes);
    }

    private clearStaleMcpToolComponents(activePluginCodes: Set<string>): void {
        mcpToolComponentRegistry.clearStaleOwners(activePluginCodes);
    }

    private hookHandlerKey(pluginCode: string, hookName: string): string {
        return `${pluginCode}:${String(hookName || "").trim()}`;
    }

    private registerHookHandler(
        plugin: BackendPluginItem,
        hookName: string,
        handler: PluginHookHandler
    ): void {
        const normalizedHookName = String(hookName || "").trim();
        if (!normalizedHookName) {
            throw new Error("hookName is required");
        }
        if (typeof handler !== "function") {
            throw new Error(`hook handler for '${normalizedHookName}' must be a function`);
        }
        this.assertHookPermission(plugin, normalizedHookName);
        this.hookHandlers.set(this.hookHandlerKey(plugin.code, normalizedHookName), handler);
    }

    private unregisterHookHandler(pluginCode: string, hookName: string): void {
        this.hookHandlers.delete(this.hookHandlerKey(pluginCode, hookName));
    }

    private clearHookHandlersForPlugin(pluginCode: string): void {
        [...this.hookHandlers.keys()]
            .filter((key) => key.startsWith(`${pluginCode}:`))
            .forEach((key) => this.hookHandlers.delete(key));
    }

    private clearStaleHookHandlers(activePluginCodes: Set<string>): void {
        [...this.hookHandlers.keys()].forEach((key) => {
            const [pluginCode] = key.split(":", 1);
            if (!activePluginCodes.has(pluginCode)) {
                this.hookHandlers.delete(key);
            }
        });
    }

    private startHookBridge(): void {
        if (this.hookBridgeStarted || typeof window === "undefined") {
            return;
        }
        this.hookBridgeStarted = true;
        listen<JsPluginHookRequest>("plugin_hook_request", async (event) => {
            await this.handleHookBridgeRequest(event.payload);
        }).catch((error) => {
            this.hookBridgeStarted = false;
            console.error("[PluginRuntime] Failed to start JS hook bridge:", error);
        });
    }

    private async handleHookBridgeRequest(payload: JsPluginHookRequest): Promise<void> {
        if (this.loadPromise) {
            await this.loadPromise.catch((error) => {
                console.warn("[PluginRuntime] Plugin load failed before hook dispatch:", error);
            });
        }

        const handler = this.hookHandlers.get(this.hookHandlerKey(payload.pluginCode, payload.hookName));
        if (!handler) {
            console.debug(
                `[PluginRuntime] Ignoring hook '${payload.hookName}' for plugin '${payload.pluginCode}' in this window because no handler is registered.`
            );
            return;
        }

        try {
            const rawResult = await Promise.resolve(handler(payload.context));
            await this.submitHookBridgeResult(payload.requestId, this.normalizeHookResult(rawResult), null);
        } catch (error) {
            const message = error instanceof Error ? error.message : String(error);
            await this.submitHookBridgeResult(payload.requestId, null, message);
        }
    }

    private normalizeHookResult(result: PluginHookResult | void): PluginHookResult {
        if (!result) {
            return { action: "continue", metadata: {} };
        }
        return {
            action: result.action || "continue",
            context: result.context,
            patch: result.patch,
            message: result.message ?? null,
            metadata: result.metadata ?? {},
        };
    }

    private async submitHookBridgeResult(
        requestId: string,
        result: PluginHookResult | null,
        error: string | null
    ): Promise<void> {
        try {
            await invoke("submit_js_plugin_hook_result", {
                requestId,
                result,
                error,
            });
        } catch (submitError) {
            if (String(submitError).includes("Unknown or expired JS hook request")) {
                return;
            }
            console.warn("[PluginRuntime] Failed to submit JS hook result:", submitError);
        }
    }

    /**
     * Hooks can rewrite requests and replies, and the backend only dispatches to an exact
     * `hook.<name>` grant. Wildcards (`*`, `hook.*`) must not make registration look successful
     * while the hook silently never fires.
     */
    private assertHookPermission(plugin: BackendPluginItem, hookName: string): void {
        const required = `hook.${hookName}`.toLowerCase();
        const permissions = Array.isArray(plugin.permissions)
            ? plugin.permissions.map((item) => String(item || "").trim().toLowerCase())
            : [];
        if (!permissions.includes(required)) {
            throw new Error(
                `plugin '${plugin.code}' must declare permission '${required}' to register hook '${hookName}' (wildcards do not grant hooks)`
            );
        }
    }

    private assertPluginPermission(plugin: BackendPluginItem, permission: string): void {
        const required = String(permission || "").trim().toLowerCase();
        if (hasPluginPermission(plugin.permissions, required)) {
            return;
        }
        throw new Error(`plugin '${plugin.code}' lacks required permission '${required}'`);
    }

    private normalizeDataDatabaseName(database: string): string {
        const normalized = String(database || "").trim().toLowerCase();
        if (["scheduled_task", "scheduled-tasks", "scheduledtasks"].includes(normalized)) {
            return "conversation";
        }
        if (["model", "models"].includes(normalized)) {
            return "llm";
        }
        if (normalized === "artifact") {
            return "artifacts";
        }
        return normalized;
    }

    private upsertThemeStyleElement(theme: RegisteredPluginTheme): void {
        const styleId = this.getThemeStyleElementId(theme.id);
        let styleElement = document.getElementById(styleId) as HTMLStyleElement | null;
        if (!styleElement) {
            styleElement = document.createElement("style");
            styleElement.id = styleId;
            styleElement.dataset.pluginTheme = theme.id;
            document.head.appendChild(styleElement);
        }
        styleElement.textContent = this.buildThemeCss(theme);
        document.getElementById(`aipp-plugin-theme-preload-${theme.id}`)?.remove();
    }

    private removeThemeStyleElement(themeId: string): void {
        const styleElement = document.getElementById(this.getThemeStyleElementId(themeId));
        styleElement?.remove();
        document.getElementById(`aipp-plugin-theme-preload-${themeId}`)?.remove();
    }

    private getThemeStyleElementId(themeId: string): string {
        return `aipp-plugin-theme-${themeId}`;
    }

    private buildThemeCss(theme: RegisteredPluginTheme): string {
        const selector = this.getThemeSelector(theme);
        const declarations = Object.entries(theme.variables)
            .map(([name, value]) => `    ${name}: ${value};`)
            .join("\n");
        const baseRule = `${selector} {\n${declarations}\n}`;
        const extraCss = this.resolveThemeExtraCss(theme.extraCss, selector);
        const windowCss = this.resolveThemeWindowCss(theme.windowCss, selector);
        return [baseRule, extraCss, windowCss].filter(Boolean).join("\n");
    }

    private getThemeSelector(theme: RegisteredPluginTheme): string {
        const rootClass = `.theme-${theme.id}`;
        if (theme.mode === "dark") {
            return `${rootClass}.dark`;
        }
        if (theme.mode === "both") {
            return rootClass;
        }
        return `${rootClass}:not(.dark)`;
    }

    private normalizeThemeMode(mode?: string): PluginThemeMode {
        if (mode === "dark" || mode === "both") {
            return mode;
        }
        return "light";
    }

    private normalizeThemeExtraCss(extraCss?: string): string | undefined {
        if (typeof extraCss !== "string") {
            return undefined;
        }
        const normalized = extraCss.trim();
        return normalized || undefined;
    }

    private resolveThemeExtraCss(extraCss: string | undefined, selector: string): string {
        const normalized = this.normalizeThemeExtraCss(extraCss);
        if (!normalized) {
            return "";
        }
        if (normalized.includes(":scope")) {
            return normalized.replace(/:scope/g, selector);
        }
        return normalized;
    }

    private resolveThemeWindowCss(
        windowCss: Record<string, string> | undefined,
        selector: string
    ): string {
        if (!windowCss || typeof windowCss !== "object") {
            return "";
        }
        const scopedRules: string[] = [];
        Object.entries(windowCss).forEach(([rawWindowLabel, rawCss]) => {
            const windowLabel = this.normalizeWindowLabel(rawWindowLabel);
            const css = this.normalizeThemeExtraCss(rawCss);
            if (!windowLabel || !css) {
                return;
            }
            const windowScopeSelector = `${selector}.aipp-window-${windowLabel}`;
            if (css.includes(":scope")) {
                scopedRules.push(css.replace(/:scope/g, windowScopeSelector));
                return;
            }
            scopedRules.push(`${windowScopeSelector} ${css}`);
        });
        return scopedRules.join("\n");
    }

    private normalizeThemeVariables(variables: Record<string, string>): Record<string, string> {
        if (!variables || typeof variables !== "object") {
            throw new Error("theme.variables is required");
        }
        const normalized: Record<string, string> = {};
        Object.entries(variables).forEach(([rawName, rawValue]) => {
            const name = String(rawName || "").trim();
            const value = String(rawValue ?? "").trim();
            if (!name || !value) {
                return;
            }
            const cssVarName = name.startsWith("--") ? name : `--${name}`;
            normalized[cssVarName] = value;
        });
        if (Object.keys(normalized).length === 0) {
            throw new Error("theme.variables must contain at least one CSS variable");
        }
        return normalized;
    }

    private normalizeThemeWindowCss(windowCss?: Record<string, string>): Record<string, string> | undefined {
        if (!windowCss || typeof windowCss !== "object") {
            return undefined;
        }
        const normalized: Record<string, string> = {};
        Object.entries(windowCss).forEach(([rawWindowLabel, rawCss]) => {
            const windowLabel = this.normalizeWindowLabel(rawWindowLabel);
            const css = this.normalizeThemeExtraCss(rawCss);
            if (!windowLabel || !css) {
                return;
            }
            normalized[windowLabel] = css;
        });
        return Object.keys(normalized).length > 0 ? normalized : undefined;
    }

    private normalizeWindowLabel(rawWindowLabel: string): string {
        return String(rawWindowLabel || "")
            .trim()
            .toLowerCase()
            .replace(/[^a-z0-9_-]+/g, "-")
            .replace(/-{2,}/g, "-")
            .replace(/^[-_]+|[-_]+$/g, "");
    }

    private normalizePluginAssetPath(relativePath: string): string {
        const normalized = String(relativePath || "")
            .trim()
            .replace(/\\/g, "/")
            .replace(/^\/+/, "");
        if (!normalized || normalized.split("/").some((segment) => segment === "..")) {
            throw new Error("asset path must be a relative plugin path");
        }
        return normalized;
    }

    private normalizeThemeId(rawThemeId: string): string {
        return String(rawThemeId || "")
            .trim()
            .toLowerCase()
            .replace(/[^a-z0-9_-]+/g, "-")
            .replace(/-{2,}/g, "-")
            .replace(/^[-_]+|[-_]+$/g, "");
    }

    private persistPluginThemeRegistryToStorage(): void {
        if (typeof window === "undefined") {
            return;
        }
        try {
            const storedRegistry: Record<string, StoredPluginThemeDefinition> = {};
            this.pluginThemes.forEach((theme) => {
                storedRegistry[theme.id] = {
                    label: theme.label,
                    mode: theme.mode || "light",
                    variables: { ...theme.variables },
                    description: theme.description,
                    extraCss: theme.extraCss,
                    windowCss: theme.windowCss ? { ...theme.windowCss } : undefined,
                };
            });
            window.localStorage.setItem(PLUGIN_THEME_REGISTRY_STORAGE_KEY, JSON.stringify(storedRegistry));
        } catch (error) {
            console.warn("[PluginRuntime] Failed to persist plugin theme registry:", error);
        }
    }

    private resolveIsDarkMode(colorMode: string): boolean {
        if (colorMode === "dark") {
            return true;
        }
        if (colorMode === "light") {
            return false;
        }
        if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
            return window.matchMedia("(prefers-color-scheme: dark)").matches;
        }
        return false;
    }

    private applyThemeClassImmediate(themeName: string, colorMode: string): void {
        if (typeof document === "undefined") {
            return;
        }
        const root = document.documentElement;
        if (this.resolveIsDarkMode(colorMode)) {
            root.classList.add("dark");
        } else {
            root.classList.remove("dark");
        }

        [...root.classList].forEach((cls) => {
            if (cls.startsWith("theme-")) {
                root.classList.remove(cls);
            }
        });
        if (themeName && themeName !== "default") {
            root.classList.add(`theme-${themeName}`);
        }
    }

    private async getDisplayConfig(): Promise<DisplayConfigSnapshot> {
        const featureConfigList = await invoke<FeatureConfigListItem[]>("get_all_feature_config");
        const displayConfigMap = new Map<string, string>();
        featureConfigList
            .filter((item) => item.feature_code === "display")
            .forEach((item) => {
                displayConfigMap.set(item.key, item.value);
            });

        return {
            theme: displayConfigMap.get("theme") || "default",
            color_mode: displayConfigMap.get("color_mode") || "system",
            user_message_markdown_render: displayConfigMap.get("user_message_markdown_render") || "enabled",
            code_theme_light: displayConfigMap.get("code_theme_light") || "github",
            code_theme_dark: displayConfigMap.get("code_theme_dark") || "github-dark",
        };
    }

    private async applyDisplayTheme(themeId: string): Promise<void> {
        const normalizedThemeId = this.normalizeThemeId(themeId);
        const nextTheme = normalizedThemeId || "default";
        if (!BUILTIN_THEME_IDS.has(nextTheme) && !this.pluginThemes.has(nextTheme)) {
            throw new Error(`Theme '${nextTheme}' is not registered`);
        }
        const currentConfig = await this.getDisplayConfig();
        const nextConfig: DisplayConfigSnapshot = {
            ...currentConfig,
            theme: nextTheme,
        };
        await invoke("save_feature_config", {
            featureCode: "display",
            config: nextConfig,
        });
        if (typeof window !== "undefined") {
            window.localStorage.setItem("theme-mode", nextConfig.color_mode);
            window.localStorage.setItem("theme-name", nextTheme);
        }
        this.applyThemeClassImmediate(nextTheme, nextConfig.color_mode);
        await emit("theme-changed", {
            mode: nextConfig.color_mode,
            theme: nextTheme,
            code_theme_light: nextConfig.code_theme_light,
            code_theme_dark: nextConfig.code_theme_dark,
        });
    }

    private async getPluginDataMap(
        pluginId: number,
        sessionId: string
    ): Promise<Map<string, string | null>> {
        const rows = await invoke<PluginDataItem[]>("get_plugin_data", {
            pluginId,
            sessionId,
        });
        const dataMap = new Map<string, string | null>();
        for (const row of rows) {
            dataMap.set(row.dataKey, row.dataValue ?? null);
            }
        return dataMap;
    }

    private injectScript(pluginScriptPath: string, source: string): void {
        // Use the exact bytes verified under the registry lock, even if an update already replaced the directory.
        const script = document.createElement("script");
        const bootstrap = document.querySelector<HTMLScriptElement>("script#aipp-bootstrap");
        if (bootstrap?.nonce) script.nonce = bootstrap.nonce;
        script.textContent = source;
        script.dataset.pluginScriptPath = pluginScriptPath;
        document.body.appendChild(script);
    }

    private findPluginConstructor(plugin: BackendPluginItem): PluginConstructor | null {
        const globalWindow = window as unknown as Record<string, unknown> & Window;
        const pascalCode = this.toPascalCase(plugin.code);
        const pascalName = this.toPascalCase(plugin.name || "");
        const candidates: unknown[] = [
            globalWindow[plugin.code],
            globalWindow[pascalCode],
            globalWindow[`${pascalCode}Plugin`],
            globalWindow[pascalName],
            globalWindow[`${pascalName}Plugin`],
            globalWindow.SamplePlugin,
        ];
        for (const candidate of candidates) {
            if (typeof candidate === "function") {
                return candidate as PluginConstructor;
            }
            if (candidate && typeof candidate === "object") {
                const defaultCtor = (candidate as Record<string, unknown>).default;
                if (typeof defaultCtor === "function") {
                    return defaultCtor as PluginConstructor;
                }
            }
        }
        return null;
    }

    private toPascalCase(value: string): string {
        return value
            .replace(/(^|[-_\s]+)([a-zA-Z0-9])/g, (_, __, c: string) => c.toUpperCase())
            .replace(/[^a-zA-Z0-9]/g, "");
    }
}

export const pluginRuntime = new PluginRuntime();
