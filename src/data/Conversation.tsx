export interface Conversation {
    id: number;
    name: string;
    assistant_id: number | null;
    assistant_name: string;
    created_time: Date;
    updated_time?: Date | string;
    conversation_kind?: string;
    parent_butler_conversation_id?: number | null;
    source_task_title?: string | null;
    is_hidden_from_normal_chat_list?: boolean;
    channel_source?: string | null;
    butler_task_status?: string | null;
    butler_task_summary?: string | null;
    butler_task_finalized_at?: Date | string | null;
}

// 新增：用于 get_conversation_with_messages API 的响应结构
export interface ConversationWithMessages {
    conversation: Conversation;
    messages: Array<Message>;
}

export interface ButlerReport {
    text: string;
    anchor: number | null;
    request_id?: string;
}

export interface PublishedButlerReport extends ButlerReport {
    currentTurn: boolean;
}

export interface Message {
    clientRequestId?: string;
    sendStatus?: "sending" | "failed";
    sendError?: string;
    /** Display-only communication row in the desktop Butler timeline. */
    butler_interaction?: import("react").ReactNode;
    butler_event_order?: number;
    butler_live_item_key?: string;
    butler_report_request_id?: string;
    butler_published_reports?: PublishedButlerReport[];
    /** Display-only row in the history preceding a context reset. */
    butler_archive?: boolean;
    butler_posts?: import("../components/butler/butlerTimeline").PeerPost[];
    /** Native agents can store commentary and the final answer in the same response. */
    butler_final_text?: string | null;
    id: number;
    conversation_id: number;
    message_type: string;
    content: string;
    llm_model_id: number | null;
    created_time: Date;
    start_time: Date | null;
    finish_time: Date | null;
    token_count: number;
    input_token_count: number;
    output_token_count: number;
    generation_group_id?: string | null;
    parent_group_id?: string | null; // 添加 parent_group_id 字段
    parent_id?: number | null; // 添加 parent_id 字段
    regenerate: Array<Message> | null;
    attachment_list?: Array<any>; // 添加附件列表字段
    tool_calls_json?: string | null; // 添加工具调用 JSON 字段
    metadata_json?: string | null;
    // 性能指标
    first_token_time?: Date | null;
    ttft_ms?: number | null;
    tps?: number | null;
    large_message_preview?: LargeMessagePreviewMetadata | null;
    /** Display-only: an ungrouped error followed by a new reply in the same turn. */
    isSupersededError?: boolean;
    /** Display-only: the earlier message an assistant reply answers (Butler chats, from its leading `[[QUOTE:…]]`). */
    reply_quote?: MessageReplyQuote;
}

// The list checks these rows several times per update. Only parse metadata with an
// origin field, and inspect the top-level value (activity logs may quote other messages).
const originMetadataCache = new Map<string, Record<string, unknown> | null>();

function originMetadata(raw: Message["metadata_json"]): Record<string, unknown> | null {
    if (!raw?.includes('"origin"')) return null;
    const cached = originMetadataCache.get(raw);
    if (cached !== undefined) return cached;
    let result: Record<string, unknown> | null = null;
    try {
        const metadata = JSON.parse(raw);
        if (typeof metadata?.origin === "string") result = metadata;
    } catch {
        result = null;
    }
    if (originMetadataCache.size >= 500) originMetadataCache.clear();
    originMetadataCache.set(raw, result);
    return result;
}

export function readScheduledTaskMetadata(raw: Message["metadata_json"]): Record<string, unknown> | null {
    const metadata = originMetadata(raw);
    return metadata?.origin === "scheduled_task" ? metadata : null;
}

/** Rows inserted independently of the foreground question and its execution. */
export function backgroundMessageKind(message: Message): "trigger" | "delivery" | "wake" | "prompt_update" | null {
    const meta = originMetadata(message.metadata_json);
    if (!meta) return null;
    if (meta.origin === "scheduled_task" || meta.origin === "butler_proactive") {
        if (message.message_type === "user") return "trigger";
        if (message.message_type === "response" && meta.role === "result") return "delivery";
    }
    if (message.message_type === "response" && message.parent_id &&
        (meta.origin === "native_background_wake" || meta.origin === "claude_background_wake")) return "wake";
    if (message.message_type === "user" && meta.origin === "assistant_prompt_update") return "prompt_update";
    return null;
}

export interface MessageReplyQuote {
    label: string;
    /** Displayed id of the quoted message, used to jump to it. */
    target?: number;
}

export interface LargeMessagePreviewMetadata {
    lineCount: number;
    payloadCharCount: number;
    contentHash: string;
    reason: "tool_result" | "mcp_payload";
    shouldPreview: boolean;
    summary: string;
    previewText: string;
}

export type QueuedConversationMessageKind = "normal" | "interrupt";

export interface QueuedConversationMessage {
    id: number;
    conversation_id: number;
    queue_kind: QueuedConversationMessageKind | string;
    status: string;
    request_json: string;
    prompt: string;
    assistant_id: number;
    created_time: Date | string;
    updated_time: Date | string;
}

// 流式事件数据类型
export interface StreamEvent {
    end_reason?: string;
    message_id: number;
    message_type: 'reasoning' | 'response' | 'error';
    content: string;
    is_done: boolean;
    duration_ms?: number; // 后端提供的持续时间
    end_time?: Date; // 后端提供的结束时间
    // Token 计数（可选，仅在 is_done=true 时有值）
    token_count?: number;
    input_token_count?: number;
    output_token_count?: number;
    // 性能指标（可选，仅在 is_done=true 时有值）
    ttft_ms?: number;
    tps?: number;
}

// 新增：Conversation 事件类型
export interface ConversationEvent {
    type: string;
    data: any;
}

export interface MessageAddEvent {
    message_id: number;
    message_type: string;
    message?: Message; // 已入库的完整用户消息，旧事件只携带 ID。
}

export interface MessageUpdateEvent {
    end_reason?: string;
    message_id: number;
    message_type: string;
    content: string;
    is_done: boolean;
    // Token 计数（可选，仅在 is_done=true 时有值）
    token_count?: number;
    input_token_count?: number;
    output_token_count?: number;
    // 性能指标（可选，仅在 is_done=true 时有值）
    ttft_ms?: number;
    tps?: number;
}

export interface MessageTypeEndEvent {
    message_id: number;
    message_type: string;
    duration_ms: number;
    end_time: Date;
}

export interface GroupMergeEvent {
    original_group_id: string;
    new_group_id: string;
    is_regeneration: boolean;
    first_message_id?: number;
    conversation_id?: number;
}

export interface MCPToolCallUpdateEvent {
    call_id: number;
    conversation_id: number;
    message_id?: number;
    status: 'pending' | 'executing' | 'success' | 'failed' | 'unknown';
    llm_call_id?: string;
    server_name?: string;
    tool_name?: string;
    parameters?: string;
    result?: string;
    error?: string;
    started_time?: Date;
    finished_time?: Date;
}

export interface AgentActivityEvent {
    conversation_id: number;
    response_message_id: number;
    agent_kind: "codex_app_server" | "claude_sdk" | string;
    session_id?: string | null;
    item_id: string;
    sequence: number;
    /** Immutable first-seen position; sequence is only the item's update revision. */
    order?: number;
    started_at?: string;
    finished_at?: string;
    kind: "tool" | "command" | "patch" | "approval" | "status" | "sub_agent" | string;
    status: "pending" | "executing" | "success" | "failed" | "cancelled" | string;
    title?: string | null;
    input?: unknown;
    output?: string | null;
    error?: string | null;
    metadata?: unknown;
    /** item 开始时已输出的正文字符数，用于把活动卡片穿插到正文对应位置；旧数据缺失时列在正文之后 */
    content_offset?: number | null;
}

export interface ConversationCancelEvent {
    conversation_id: number;
    cancelled_at: Date;
}

export interface StreamCompleteEvent {
    conversation_id: number;
    response_message_id?: number | null;
    reasoning_message_id?: number | null;
    has_response: boolean;
    has_reasoning: boolean;
    has_plan?: boolean;
    response_length?: number;
    reasoning_length?: number;
}

// 活动焦点类型 - 用于控制闪亮边框的显示
export type ActivityFocus =
    | { focus_type: 'none' }
    | { focus_type: 'user_pending'; message_id: number }
    | { focus_type: 'assistant_streaming'; message_id: number }
    | { focus_type: 'mcp_executing'; call_id: number };

// 活动焦点变化事件
export interface ActivityFocusChangeEvent {
    conversation_id: number;
    focus: ActivityFocus;
}

export type ConversationRuntimePhase =
    | "idle"
    | "user_pending"
    | "assistant_streaming"
    | "mcp_executing";

export interface ConversationRuntimeState {
    conversation_id: number;
    is_running: boolean;
    phase: ConversationRuntimePhase;
    epoch: number;
    revision: number;
}

/** pending_approval：有等待用户审批的权限请求或工具调用，优先于其他状态。 */
export type ConversationListItemStatus = "idle" | "responding" | "completed_unread" | "pending_approval";

export interface ConversationListActivityEvent {
    conversation_id: number;
    kind: "runtime_state" | "stream_complete";
    is_running?: boolean;
}

export interface RuntimeStateSnapshotEvent {
    state: ConversationRuntimeState;
}

export type ShineTarget =
    | { target_type: 'none' }
    | { target_type: 'message'; message_id: number; reason: string }
    | { target_type: 'mcp_call'; call_id: number; reason: string };

export interface ConversationShineState {
    conversation_id: number;
    epoch: number;
    revision: number;
    primary_target: ShineTarget;
}

export interface ShineStateSnapshotEvent {
    state: ConversationShineState;
}

export interface AcpSessionMode {
    id: string;
    name: string;
    description?: string | null;
}

export interface AcpSessionConfigChoice {
    value: string;
    name: string;
    description?: string | null;
    group_name?: string | null;
}

export interface AcpSessionConfigOption {
    id: string;
    name: string;
    description?: string | null;
    category?: string | null;
    current_value: string;
    options: AcpSessionConfigChoice[];
}

export interface AcpPromptCapabilities {
    image: boolean;
    audio: boolean;
    embedded_context: boolean;
}

export interface AcpPlanEntry {
    content: string;
    priority: "high" | "medium" | "low" | string;
    status: "pending" | "in_progress" | "completed" | string;
}

export interface AcpAvailableCommand {
    name: string;
    description: string;
    input_hint?: string | null;
}

export type AgentCapabilitySupport = "supported" | "unsupported" | "unknown";
export type AgentCapabilitySource = "adapter" | "session" | "unknown";

export interface AgentCapability {
    support: AgentCapabilitySupport;
    source: AgentCapabilitySource;
}

/** Local implementation support is distinct from negotiated session support. */
export interface AgentCapabilityDeclaration {
    send_prompt: boolean;
    cancel_prompt: boolean;
    set_config_option: boolean;
    respond_permission: boolean | null;
    attachment_input: "structured" | "prompt_text" | "prompt_text_with_images" | "prompt_text_with_images_and_pdf";
    image_input: boolean | null;
    audio_input: boolean | null;
    embedded_context_input: boolean | null;
    load_session: boolean | null;
    resume_session: boolean | null;
    config_catalog_complete: boolean;
}

export interface AgentCapabilities {
    schema_version: number;
    driver_id: string;
    discovery: "baseline" | "session";
    adapter: AgentCapabilityDeclaration;
    operations: {
        send_prompt: AgentCapability;
        cancel_prompt: AgentCapability;
        set_config_option: AgentCapability;
        respond_permission: AgentCapability;
    };
    attachments: {
        input: "structured" | "prompt_text" | "prompt_text_with_images" | "prompt_text_with_images_and_pdf";
        structured: AgentCapability;
        image: AgentCapability;
        audio: AgentCapability;
        embedded_context: AgentCapability;
    };
    sessions: { load: AgentCapability; resume: AgentCapability };
    configuration: {
        source: AgentCapabilitySource;
        complete: boolean;
        options: AcpSessionConfigOption[];
    };
}

export interface AcpConversationSessionState {
    /** Optional for persisted events and older backends; absence is unknown. */
    agent_capabilities?: AgentCapabilities | null;
    conversation_id: number;
    agent_kind?: "acp" | "codex_app_server" | string;
    session_id?: string | null;
    title?: string | null;
    updated_at?: string | null;
    load_session_supported?: boolean;
    session_resume_supported?: boolean;
    restored_session_method?: "resume" | "load" | string | null;
    connection_event_id?: string | null;
    prompt_capabilities: AcpPromptCapabilities;
    current_mode_id?: string | null;
    modes: AcpSessionMode[];
    config_options: AcpSessionConfigOption[];
    plan: AcpPlanEntry[];
    available_commands: AcpAvailableCommand[];
    has_active_prompt: boolean;
    context_tokens_used?: number | null;
    context_window_size?: number | null;
    model?: string | null;
    permission_mode?: string | null;
    collaboration_mode?: string | null;
    reasoning_effort?: string | null;
    plan_explanation?: string | null;
    session_cost_amount?: number | null;
    session_cost_currency?: string | null;
}

export interface AcpSessionStateSnapshotEvent {
    state: AcpConversationSessionState | null;
}

// 消息类型枚举
export type MessageType = 'system' | 'user' | 'assistant' | 'reasoning' | 'response' | 'error';

export interface AddAttachmentResponse {
    attachment_id: number;
    attachment_type?: AttachmentType;
    path?: string;
    thumbnail?: string;
}

export interface FileInfo {
    id: number;
    name: string;
    path: string;
    type: AttachmentType;
    thumbnail?: string;
}

export type PendingAttachment = Pick<FileInfo, "id" | "name" | "type"> & { pending: true };
export type ComposerAttachment = FileInfo | PendingAttachment;

export enum AttachmentType { // 添加AttachmentType枚举
    Image = 1,
    Text = 2,
    PDF = 3,
    Word = 4,
    PowerPoint = 5,
    Excel = 6,
    Skill = 7,
    File = 9,
}

// Token统计相关类型
// 口径：输入含缓存读写，输出含思考，总量 = 输入 + 输出；总量含委派工作与辅助模型调用。
export interface ConversationTokenStats {
    opencode_go_allowance?: number | null;
    total_tokens: number;
    input_tokens: number;
    output_tokens: number;
    thought_tokens: number;
    cached_input_tokens?: number;
    cached_read_tokens: number;
    cached_write_tokens: number;
    by_model: ModelTokenBreakdown[];
    estimated_message_count: number;
    missing_agent_usage_count?: number;
    /** 以下消息数只统计本会话（群聊为成员执行会话）自身的消息，不含委派 */
    message_count: number;
    system_message_count: number;
    user_message_count: number;
    response_message_count: number;
    reasoning_message_count: number;
    tool_result_message_count: number;
    error_message_count?: number;
    other_message_count?: number;
    /** 覆盖本会话与委派工作中带用量的回复；没有样本时为 null */
    avg_ttft_ms?: number | null;
    avg_tps?: number | null;
    ttft_sample_count?: number;
    tps_sample_count?: number;
    start_time?: Date | null;
    finish_time?: Date | null;
    /** 已计入上述总量的助手协作用量（管家任务、Bot 间协作，含多层转派） */
    delegated?: DelegatedTokenUsage;
    /** 已计入上述总量的辅助模型调用（上下文压缩、群聊调度） */
    auxiliary?: AuxiliaryTokenUsage[];
    /** 普通模型会话的当前上下文占用；Agent 会话与群聊为 null */
    context?: ContextUsage | null;
}

export interface DelegatedTokenUsage {
    run_count: number;
    total_tokens: number;
    input_tokens: number;
    output_tokens: number;
    thought_tokens: number;
    cached_input_tokens: number;
    cached_read_tokens: number;
    cached_write_tokens: number;
    estimated_message_count: number;
}

export interface AuxiliaryTokenUsage {
    purpose: "context_compaction" | "group_dispatch" | string;
    call_count: number;
    total_tokens: number;
    input_tokens: number;
    output_tokens: number;
}

export interface ContextUsage {
    latest_input_tokens: number;
    latest_message_id: number;
    context_window_size: number;
    effective_input_limit: number;
    compaction_trigger: number;
    compaction_enabled: boolean;
    checkpoint_count: number;
}

export interface ModelTokenBreakdown {
    model_id: number | null;
    model_name: string;
    total_tokens: number;
    input_tokens: number;
    output_tokens: number;
    thought_tokens: number;
    cached_input_tokens?: number;
    cached_read_tokens: number;
    cached_write_tokens: number;
    /** 带用量的调用次数（一次模型请求或一个 Agent 回合记一次） */
    request_count: number;
    percentage?: number; // 用于UI显示的百分比
}

export interface OpenCodeGoBilling {
    billing_source?: string;
    allowance?: number;
    cost?: number;
    list_cost?: number;
    estimated?: boolean;
}

export interface MessageTokenStats {
    message_id: number;
    total_tokens: number;
    input_tokens: number;
    output_tokens: number;
    thought_tokens: number;
    cached_input_tokens?: number;
    cached_read_tokens: number;
    cached_write_tokens: number;
    usage_source?: "reported" | "estimated" | string | null;
    model_name: string | null;
    opencode_go?: OpenCodeGoBilling | null;
    // 性能指标
    ttft_ms?: number;
    tps?: number;
    // 时间戳信息
    start_time?: Date | null;
    finish_time?: Date | null;
}

// ============ 对话导出相关类型 ============

// 导出选项接口
export interface ConversationExportOptions {
    includeSystemPrompt: boolean;    // 是否导出 system prompt
    includeReasoning: boolean;       // 是否导出 reasoning
    includeToolParams: boolean;      // 是否导出工具使用参数
    includeToolResults: boolean;     // 是否导出工具使用结果
}

// 工具调用数据接口（从 tool_calls_json 解析）
export interface ToolCallData {
    call_id: string;
    fn_name: string;
    fn_arguments: Record<string, unknown>;
}

// MCP 工具调用接口
export interface MCPToolCall {
    id: number;
    conversation_id: number;
    message_id?: number;
    server_id: number;
    server_name: string;
    tool_name: string;
    parameters: string;
    status: 'pending' | 'executing' | 'success' | 'failed' | 'unknown';
    result?: string;
    error?: string;
    created_time: string;
    started_time?: string;
    finished_time?: string;
    llm_call_id?: string;
}

export interface ConversationSearchHit {
    conversation_id: number;
    conversation_name: string;
    assistant_name: string;
    message_id: number | null;
    message_type: string | null;
    created_time: Date;
    snippet: string;
    hit_type: "title" | "summary" | "message";
    /** 发言者标签（管家搜索提供，如“用户”“审稿”）；缺省时按 message_type 展示 */
    speaker?: string;
}

/** 管家窗口搜索命中：在通用命中基础上携带跳转所需的会话类型与助手 */
export interface ButlerMessageSearchHit extends ConversationSearchHit {
    /** 归档属于一条可验证的重置历史时，定位到对应的当前私聊。 */
    current_conversation_id?: number;
    conversation_kind: "butler_main" | "butler_contact" | "butler_contact_archive" | "butler_task" | "butler_group";
    assistant_id: number | null;
}
