interface SystemApiAssistantItem {
    id: number;
    name: string;
    assistant_type: number;
}

interface SystemApiModelItem {
    id: number;
    name: string;
    code: string;
    llm_provider_id: number;
}

interface SystemApiRunTextUsage {
    prompt_tokens?: number | null;
    completion_tokens?: number | null;
    total_tokens?: number | null;
}

interface SystemApiRunTextResult {
    content: string;
    model: string;
    usage?: SystemApiRunTextUsage | null;
}

interface SystemApiRunAssistantTextOptions {
    assistantId: number | string;
    prompt: string;
    systemPrompt?: string;
    context?: string;
}

interface SystemApiRunModelTextOptions {
    modelId: string;
    prompt: string;
    systemPrompt?: string;
    context?: string;
}

interface SystemApiSqlQueryRequest {
    sql: string;
    params?: unknown[];
    maxRows?: number;
}

interface SystemApiDataQueryRequest extends SystemApiSqlQueryRequest {
    database: string;
}

interface SystemApiSqlQueryResult {
    columns: string[];
    rows: unknown[][];
    rowCount: number;
    truncated: boolean;
}

interface SystemApiSqlExecuteRequest {
    sql: string;
    params?: unknown[];
}

interface SystemApiSqlExecuteResult {
    rowsAffected: number;
    lastInsertRowid: number;
}

interface SystemApiDatabaseColumnSchema {
    name: string;
    dataType: string;
    notNull: boolean;
    defaultValue?: string | null;
    primaryKey: boolean;
}

interface SystemApiDatabaseTableSchema {
    name: string;
    objectType: string;
    sql?: string | null;
    columns: SystemApiDatabaseColumnSchema[];
}

interface SystemApiDatabaseSchema {
    database: string;
    tables: SystemApiDatabaseTableSchema[];
}

interface SystemApiData {
    query(request: SystemApiDataQueryRequest): Promise<SystemApiSqlQueryResult>;
    schema(database: string): Promise<SystemApiDatabaseSchema>;
}

interface SystemApiStorage {
    query(request: SystemApiSqlQueryRequest): Promise<SystemApiSqlQueryResult>;
    execute(request: SystemApiSqlExecuteRequest): Promise<SystemApiSqlExecuteResult>;
    schema(): Promise<SystemApiDatabaseSchema>;
}

interface SystemApiAssistantConfig {
    get(assistantId: number | string, key: string): Promise<string | null>;
    getAll(assistantId: number | string): Promise<Record<string, string | null>>;
    set(assistantId: number | string, key: string, value: string | null): Promise<void>;
}

interface SystemApiAssistantRecord {
    id: number;
    name: string;
    description: string | null;
    assistant_type: number | null;
    is_addition: boolean;
    created_time: string;
}

interface SystemApiAssistantPrompt {
    id: number;
    assistant_id: number;
    prompt: string;
    created_time?: string | null;
}

interface SystemApiAssistantModel {
    id: number;
    assistant_id: number;
    provider_id: number;
    model_code: string;
    alias: string;
}

interface SystemApiAssistantModelConfig {
    id: number;
    assistant_id: number;
    assistant_model_id: number;
    name: string;
    value: string | null;
    value_type: string;
}

interface SystemApiAssistantPromptParam {
    id: number;
    assistant_id: number;
    assistant_prompt_id: number;
    param_name: string;
    param_type: string | null;
    param_value: string | null;
}

interface SystemApiAssistantMcpConfig {
    id: number;
    assistant_id: number;
    mcp_server_id: number;
    is_enabled: boolean;
}

interface SystemApiAssistantMcpToolConfig {
    id: number;
    assistant_id: number;
    mcp_tool_id: number;
    is_enabled: boolean;
    is_auto_run: boolean;
}

interface SystemApiAssistantDetail {
    assistant: SystemApiAssistantRecord;
    prompts: SystemApiAssistantPrompt[];
    model: SystemApiAssistantModel[];
    model_configs: SystemApiAssistantModelConfig[];
    prompt_params: SystemApiAssistantPromptParam[];
    mcp_configs: SystemApiAssistantMcpConfig[];
    mcp_tool_configs: SystemApiAssistantMcpToolConfig[];
}

interface SystemApiAssistantUpdatePromptRequest {
    assistantId: number | string;
    prompt: string;
    expectedPromptId?: number;
    expectedOldPrompt?: string;
}

interface SystemApiAssistants {
    getDetail(assistantId: number | string): Promise<SystemApiAssistantDetail>;
    updatePrompt(request: SystemApiAssistantUpdatePromptRequest): Promise<SystemApiAssistantPrompt>;
}

interface SystemApiConversations {
    getWithMessages(conversationId: number | string): Promise<ConversationWithMessages>;
}

interface SystemApiActions {
    createConversation(request: {
        assistantId: number;
        conversationName?: string;
    }): Promise<number>;
    appendMessage(request: {
        conversationId: number;
        messageType: string;
        content: string;
        metadata?: unknown;
    }): Promise<Message>;
    updateMessageMetadata(request: {
        messageId: number;
        metadata?: unknown;
    }): Promise<Message>;
}

interface SystemApiComfyUi {
    testConnection(request: { baseUrl: string }): Promise<void>;
    generateAndAttach(request: {
        baseUrl: string;
        workflow: unknown;
        prompt: string;
        promptNodeId?: string;
        promptInputName?: string;
        conversationId: number;
        messageId: number;
    }): Promise<{ promptId: string; attachmentId: number; fileName: string }>;
}

interface SystemApiImageGeneration {
    executeTask(request: {
        create: { method: string; url: string; headers?: Record<string, string>; query?: Record<string, string>; body?: unknown };
        poll: { request: { method: string; url: string; headers?: Record<string, string>; query?: Record<string, string>; body?: unknown }; taskIdPath: string; statusPath: string; successValues?: string[]; failureValues?: string[]; resultPath: string; resultUrlsPath?: string; parseJsonString?: boolean; intervalMs?: number; timeoutMs?: number };
        conversationId: number; messageId: number;
    }): Promise<{ taskId: string; attachmentId: number; fileName: string }>;
    testConnection(request: { provider: string; baseUrl: string; apiKey?: string }): Promise<void>;
    generateAndAttach(request: {
        provider: "comfyui";
        baseUrl: string; workflow: unknown; prompt: string; promptNodeId?: string; promptInputName?: string; conversationId: number; messageId: number;
    }): Promise<{ taskId?: string; promptId?: string; attachmentId: number; fileName: string }>;
}

type SystemApiHookAction = "continue" | "replace" | "patch" | "block" | "approvalRequired";

interface SystemApiHookResult {
    action?: SystemApiHookAction;
    context?: unknown;
    patch?: unknown;
    message?: string | null;
    metadata?: unknown;
}

type SystemApiHookHandler = (
    context: unknown
) => SystemApiHookResult | void | Promise<SystemApiHookResult | void>;

interface SystemApiHooks {
    register(hookName: string, handler: SystemApiHookHandler): void;
    unregister(hookName: string): void;
}

type SystemApiThemeMode = "light" | "dark" | "both";

interface SystemApiThemeDefinition {
    id: string;
    label: string;
    mode?: SystemApiThemeMode;
    variables: Record<string, string>;
    description?: string;
    /**
     * Optional global CSS snippet.
     * Use `:scope` as the theme root placeholder and target semantic slots via
     * selectors like `[data-aipp-slot="chat-input-area"]`.
     */
    extraCss?: string;
    /**
     * Optional per-window CSS snippets.
     * Key = window label (e.g. "chat_ui", "ask"), value = CSS snippet.
     * Inside each snippet, `:scope` maps to `.theme-<id>.aipp-window-<label>`.
     */
    windowCss?: Record<string, string>;
}

interface SystemApiDisplayConfig {
    theme: string;
    color_mode: string;
    user_message_markdown_render: string;
    code_theme_light: string;
    code_theme_dark: string;
}

interface SystemApiMarkdownTagRendererProps {
    node?: unknown;
    children?: React.ReactNode;
    attributes: Record<string, string>;
    props: Record<string, unknown>;
}

type SystemApiMarkdownTagRenderer = (
    props: SystemApiMarkdownTagRendererProps,
) => React.ReactNode;

interface SystemApiMarkdownTagRegistration {
    tagName: string;
    attributes?: string[];
    render: SystemApiMarkdownTagRenderer;
}

type SystemApiMcpToolCallStatus = "pending" | "executing" | "success" | "failed" | "unknown";

interface SystemApiMcpToolComponentToolCall {
    id?: number;
    call_id: number;
    conversation_id: number;
    message_id?: number;
    status: SystemApiMcpToolCallStatus;
    llm_call_id?: string;
    server_name?: string;
    tool_name?: string;
    parameters?: string;
    result?: string;
    error?: string;
    started_time?: Date;
    finished_time?: Date;
}

interface SystemApiMcpToolComponentMatcher {
    serverName?: string;
    toolName?: string;
}

interface SystemApiMcpToolComponentProps {
    serverName?: string;
    toolName?: string;
    parameters?: string;
    llmCallId?: string;
    status?: SystemApiMcpToolCallStatus;
    error?: string;
    conversationId?: number;
    messageId?: number;
    callId?: number;
    currentToolCall?: SystemApiMcpToolComponentToolCall;
    mcpToolCallStates?: Map<number, SystemApiMcpToolComponentToolCall>;
    shiningMcpCallId?: number | null;
    isLastCall?: boolean;
    isStreaming?: boolean;
    isLastMessage?: boolean;
    streamingPreviewState?: unknown;
}

type SystemApiMcpToolComponentRenderer = (
    props: SystemApiMcpToolComponentProps,
) => React.ReactNode;

interface SystemApiMcpToolComponentRegistration {
    id: string;
    label: string;
    description?: string | null;
    match?: SystemApiMcpToolComponentMatcher[];
    priority?: number;
    render: SystemApiMcpToolComponentRenderer;
    shouldRender?: (props: SystemApiMcpToolComponentProps) => boolean;
}

interface PluginFormSchema {
    title: string;
    submitLabel?: string;
    fields: { key: string; label: string; type: "text" | "textarea" | "date" | "select" | "members" | "list";
        required?: boolean; options?: {label: string; value: string}[] }[];
}
interface PluginGroupContext {
    groupId: number; groupUid: string;
    members: {memberId: number; assistantId: number; assistantUid: string; name: string; active: boolean}[];
}
interface PluginGroupRecord {
    collection: string; key: string; data: unknown; seq: number | null; messageUid: string | null;
}
type PluginGroupCardInput =
    | { key: string; topic: string; members: number[]; options?: string[] }
    | { key: string; body: string; cardType: string; recordCollection: string; recordKey: string; mentions?: number[] };
interface SystemApiUiKit {
    form(schema: PluginFormSchema): Promise<Record<string,string | string[]> | null>;
    Alert?: React.ComponentType<any>;
    AlertDescription?: React.ComponentType<any>;
    AlertTitle?: React.ComponentType<any>;
    Badge?: React.ComponentType<any>;
    Button?: React.ComponentType<any>;
    IconButton?: React.ComponentType<any>;
    Card?: React.ComponentType<any>;
    CardContent?: React.ComponentType<any>;
    CardDescription?: React.ComponentType<any>;
    CardFooter?: React.ComponentType<any>;
    CardHeader?: React.ComponentType<any>;
    CardTitle?: React.ComponentType<any>;
    Dialog?: React.ComponentType<any>;
    DialogContent?: React.ComponentType<any>;
    DialogDescription?: React.ComponentType<any>;
    DialogHeader?: React.ComponentType<any>;
    DialogTitle?: React.ComponentType<any>;
    Input?: React.ComponentType<any>;
    Select?: React.ComponentType<any>;
    SelectContent?: React.ComponentType<any>;
    SelectItem?: React.ComponentType<any>;
    SelectLabel?: React.ComponentType<any>;
    SelectSeparator?: React.ComponentType<any>;
    SelectTrigger?: React.ComponentType<any>;
    SelectValue?: React.ComponentType<any>;
    Separator?: React.ComponentType<any>;
    Table?: React.ComponentType<any>;
    TableBody?: React.ComponentType<any>;
    TableCaption?: React.ComponentType<any>;
    TableCell?: React.ComponentType<any>;
    TableHead?: React.ComponentType<any>;
    TableHeader?: React.ComponentType<any>;
    TableRow?: React.ComponentType<any>;
    Textarea?: React.ComponentType<any>;
}

interface SystemApi {
    group: {
        get(groupId: number): Promise<PluginGroupContext>;
        messages: { byUid(groupId: number, uids: string[]): Promise<{ messageUid: string; seq: number; body: string; speaker: string; createdAt: string }[]> };
        locate(groupId: number, messageUid: string): Promise<void>;
        receipts(groupId: number, message: string | number): Promise<{ name: string; confirmed: boolean }[]>;
        postCard(groupId: number, card: PluginGroupCardInput): Promise<{ seq: number }>;
        records: {
            list(groupId: number, collection: string): Promise<PluginGroupRecord[]>;
            put(groupId: number, collection: string, key: string, data: unknown, options?: {messageUid?: string}): Promise<void>;
            remove(groupId: number, collection: string, key: string): Promise<void>;
        };
    };
    pluginId: number;
    pluginCode: string;
    listAssistants(): Promise<SystemApiAssistantItem[]>;
    listModels(): Promise<SystemApiModelItem[]>;
    assetUrl(relativePath: string): string;
    getData(key: string, sessionId?: string): Promise<string | null>;
    getAllData(sessionId?: string): Promise<Record<string, string | null>>;
    setData(key: string, value: string | null, sessionId?: string): Promise<void>;
    runAssistantText(options: SystemApiRunAssistantTextOptions): Promise<SystemApiRunTextResult>;
    runModelText(options: SystemApiRunModelTextOptions): Promise<SystemApiRunTextResult>;
    registerTheme(theme: SystemApiThemeDefinition): void;
    unregisterTheme(themeId: string): void;
    listThemes(): Promise<SystemApiThemeDefinition[]>;
    registerMarkdownTag(registration: SystemApiMarkdownTagRegistration): void;
    unregisterMarkdownTag(tagName: string): void;
    listMarkdownTags(): Promise<SystemApiMarkdownTagRegistration[]>;
    registerMcpToolComponent(registration: SystemApiMcpToolComponentRegistration): void;
    unregisterMcpToolComponent(componentId: string): void;
    listMcpToolComponents(): Promise<SystemApiMcpToolComponentRegistration[]>;
    hooks: SystemApiHooks;
    data: SystemApiData;
    storage: SystemApiStorage;
    conversations: SystemApiConversations;
    assistants: SystemApiAssistants;
    assistantConfig: SystemApiAssistantConfig;
    actions: SystemApiActions;
    comfyui: SystemApiComfyUi;
    imageGeneration: SystemApiImageGeneration;
    getDisplayConfig(): Promise<SystemApiDisplayConfig>;
    applyTheme(themeId: string): Promise<void>;
    toast?: {
        success(message: string): void;
        error(message: string): void;
        info(message: string): void;
        warning(message: string): void;
    };
    ui?: SystemApiUiKit;
    invoke<T = unknown>(command: string, args?: Record<string, unknown>): Promise<T>;
}

enum PluginType {
    AssistantType = 1,
    InterfaceType = 2,
    ApplicationType = 3,
}

interface Message {
    id: number;
    conversation_id: number;
    message_type: string;
    content: string;
    llm_model_id: number | null;
    created_time: Date;
    start_time: Date | null;
    finish_time: Date | null;
    token_count: number;
    generation_group_id?: string | null;
    parent_group_id?: string | null;
    parent_id?: number | null;
    regenerate: Array<Message> | null;
    attachment_list?: Array<any>;
    tool_calls_json?: string | null;
    metadata_json?: string | null;
}

interface AddFieldOptions {
    fieldName: string;
    label: string;
    type:
    | "select"
    | "textarea"
    | "input"
    | "password"
    | "checkbox"
    | "radio"
    | "static"
    | "custom"
    | "button"
    | "switch"
    | "model-select"
    | "mcp-select";
    fieldConfig?: FieldConfig;
}

interface AskAssistantOptions {
    question: string;
    assistantId: string;
    conversationId?: string;
    fileInfoList?: FileInfo[];
    overrideModelConfig?: Map<string, any>;
    overrideSystemPrompt?: string;
    overrideModelId?: string;
    overrideMcpConfig?: McpOverrideConfig;

    // 消息处理回调
    onCustomUserMessage?: (question: string, assistantId: string, conversationId?: string) => any;
    onCustomUserMessageComing?: (aiResponse: AiResponse) => void;
    onStreamMessageListener?: (
        payload: string,
        aiResponse: AiResponse,
        responseIsResponsingFunction: (isFinish: boolean) => void
    ) => void;
    suppressConversationSwitch?: boolean;
}

interface SubTaskRunResult {
    success: boolean;
    content?: string;
    error?: string;
    executionId: number;
}

// MCP 循环选项
interface McpLoopOptions {
    enabledServers: string[];
    enabledTools?: Record<string, string[]>;
    maxLoops?: number;
    toolTimeoutMs?: number;
    mcpPromptInjectionMode?: "append" | "prepend";
    continueOnToolError?: boolean;
    hardStopOnMaxLoops?: boolean;
    debug?: boolean;
}

// MCP 循环指标
interface McpLoopMetrics {
    totalCalls: number;
    successCalls: number;
    failedCalls: number;
    totalExecTimeMs: number;
    averageExecTimeMs: number;
}

// MCP 循环结果
interface McpLoopResult {
    finalText: string;
    rawModelOutput: string;
    calls: McpToolCall[];
    loops: number;
    reachedMaxLoops: boolean;
    abortReason?: string;
    metrics: McpLoopMetrics;
    debugLog?: string[];
}

// 扩展的子任务运行结果，包含 MCP 执行信息
interface SubTaskRunWithMcpResult {
    success: boolean;
    content?: string;
    error?: string;
    executionId: number;
    mcpResult?: McpLoopResult;
}

interface SubTaskRegistOptions {
    code: string;
    name: string;
    description: string;
    systemPrompt: string;
    // 子任务的图标组件（仅前端运行期使用，不会持久化到后端），例如 lucide-react 的图标组件
    // 注意：该字段不会通过 Tauri 传输，仅用于前端 UI 渲染
    iconComponent?: React.ReactNode | React.ComponentType<{ className?: string; size?: number }>;
}

interface AssistantTypeApi {
    typeRegist(pluginType: PluginType, code: number, label: string, plugin: AippAssistantTypePlugin): void;
    subTaskRegist(options: SubTaskRegistOptions): void;
    markdownRemarkRegist(component: any): void;
    changeFieldLabel(fieldName: string, label: string): void;
    addField(options: AddFieldOptions): void;
    hideField(fieldName: string): void;
    forceFieldValue(fieldName: string, value: string): void;
    addFieldTips(fieldName: string, tips: string): void;
    runLogic(callback: (assistantRunApi: AssistantRunApi) => void): void;
}

interface AssistantConfigApi {
    clearFieldValue(fieldName: string): void;
    changeFieldValue(fieldName: string, value: string | boolean, valueType: string): void;
}

interface FieldConfig {
    // default none
    position?: "query" | "body" | "header" | "none";
    // default false
    required?: boolean;
    // default false
    hidden?: boolean;
    options?: { value: string; label: string; tooltip?: string }[];
    tips?: string;
    disabled?: boolean;
    onClick?: () => void;
}

interface AssistantRunApi {
    askAssistant(options: AskAssistantOptions): Promise<AiResponse>;
    getUserInput(): string;
    getModelId(): string;
    getAssistantId(): string;
    getConversationId(): string;
    getConversationWithMessages(conversationId: number): Promise<ConversationWithMessages>;
    getField(assistantId: string, fieldName: string): Promise<string>;
    appendAiResponse(messageId: number, response: string): void;
    setAiResponse(messageId: number, response: string): void;
    getMcpProvider(providerId: string): Promise<McpProviderInfo | null>;
    buildMcpPrompt(providerIds: string[]): Promise<string>;
    createMessage(markdownText: string, conversationId: number): Promise<Message>;
    updateAssistantMessage(messageId: number, markdownText: string): Promise<void>;

    getMcpToolCalls(conversationId?: number): Promise<McpToolCall[]>;
    getMcpToolCall(callId: number): Promise<McpToolCall | null>;

    createConversation(systemPrompt: string, userPrompt: string): Promise<CreateConversationResponse>;
    createDetachedConversation(options: CreateDetachedConversationOptions): Promise<CreateConversationResponse>;
    askAssistantForText(options: AskAssistantForTextOptions): Promise<AskAssistantForTextResult>;
    runSubTask(code: string, taskPrompt: string): Promise<SubTaskRunResult>;
    runSubTaskWithMcpLoop(code: string, taskPrompt: string, options: McpLoopOptions): Promise<SubTaskRunWithMcpResult>;
}

interface AiResponse {
    conversation_id: number;
    request_prompt_result_with_context: string;
    /** 对话已创建但在调用模型前失败（如助手未配置模型）时的错误说明；错误也已写入对话。 */
    error_message?: string | null;
}

interface CreateConversationResponse {
    conversation_id: number;
    user_message_id: number | null;
    system_message_id: number | null;
}

interface ConversationSummary {
    id: number;
    name: string;
    assistant_id: number | null;
    assistant_name: string;
    created_time: Date | string;
}

interface ConversationWithMessages {
    conversation: ConversationSummary;
    messages: Array<Message>;
}

interface CreateDetachedConversationOptions {
    assistantId: string;
    systemPrompt?: string;
    userPrompt?: string;
    conversationName?: string;
}

interface AskAssistantForTextOptions {
    question: string;
    assistantId: string;
    overrideModelConfig?: Map<string, any>;
    overrideSystemPrompt?: string;
    overrideModelId?: string;
    overrideMcpConfig?: McpOverrideConfig;
    systemPrompt?: string;
    conversationName?: string;
    maxWaitMs?: number;
    pollIntervalMs?: number;
}

interface AskAssistantForTextResult {
    conversationId: number;
    text: string;
    responseMessageId?: number;
}

interface McpToolInfo {
    name: string;
    description: string;
    parameters: string;
    isEnabled: boolean;
    isAutoRun: boolean;
}

interface McpProviderInfo {
    id: string;
    name: string;
    description?: string;
    transportType: string;
    isEnabled: boolean;
    tools: McpToolInfo[];
}

// MCP配置覆盖
interface McpOverrideConfig {
    // 覆盖所有工具的自动运行配置（优先级高于toolAutoRun）
    allToolAutoRun?: boolean;
    // 覆盖特定工具的自动运行配置
    toolAutoRun?: Record<string, boolean>;  // "serverId/toolName" -> autoRun
    // 覆盖是否使用原生工具调用
    useNativeToolcall?: boolean;
    // 自定义MCP工具调用超时时间
    toolCallTimeout?: number;
}

// 保留原有的McpToolCall接口用于查询
interface McpToolCall {
    id: number;
    conversation_id: number;
    message_id?: number;
    server_name: string;
    tool_name: string;
    parameters: string;
    status: "pending" | "running" | "success" | "failed";
    result?: string;
    error?: string;
    created_time: Date;
    started_time?: Date;
    finished_time?: Date;
}

declare class Config {
    name: string;
    type: string[];
}

declare class AippPlugin {
    onPluginLoad(systemApi: SystemApi): void;
    renderView?(viewId: string, context?: Record<string, unknown>): React.ReactNode;
    onCommand?(command: string, context: Record<string, unknown>): Promise<void> | void;
    renderAction?(actionId: string, context?: Record<string, unknown>): React.ReactNode;
    renderSlot?(slotId: string, context?: Record<string, unknown>): React.ReactNode;
    config(): Config;
}

declare class AippAssistantTypePlugin {
    onAssistantTypeInit(assistantTypeApi: AssistantTypeApi): void;
    onAssistantTypeSelect(assistantTypeApi: AssistantTypeApi): void;
    onAssistantTypeRun(assistantRunApi: AssistantRunApi): void;
}
