// Chat Sidebar Types
// These types are used for the right sidebar in Chat UI

export interface SidebarMessageSource {
    sender: string;
    seq: number;
}

export interface TodoItem {
    owner?: { id: number; name: string };
    content: string;
    status: 'pending' | 'in_progress' | 'completed' | 'cancelled';
    activeForm: string;
}

export interface TodoUpdateEvent {
    conversation_id: number;
    todos: TodoItem[];
}

export interface SidebarArtifact {
    id: string;
    title: string;
    language: string;
    code?: string;
    version?: number;
    versionCount?: number;
    messageSource?: SidebarMessageSource;
}

export interface CodeArtifact extends SidebarArtifact {
    code: string;
    messageId?: number;
    // Message index (1-based for display)
    messageIndex?: number;
    // Block index within the message (1-based for display)
    blockIndex?: number;
    // Meta title from code block (e.g., ```ts title="App.tsx")
    metaTitle?: string;
    source?: 'inferred' | 'manifest';
    artifactKey?: string;
    entryFile?: string;
    dbId?: string;
    assistantId?: number;
    updatedAt?: string;
}

/** 打开已发布 Artifact 时要带上的发布信息：数据库与助手绑定决定 Artifact 运行时能读写哪个库、调用哪个助手。 */
export type ArtifactRunBinding = Pick<CodeArtifact, "dbId" | "assistantId" | "artifactKey" | "entryFile">;

export function artifactRunBinding(artifact: CodeArtifact): ArtifactRunBinding {
    return {
        dbId: artifact.dbId,
        assistantId: artifact.assistantId,
        artifactKey: artifact.artifactKey,
        entryFile: artifact.entryFile,
    };
}

export interface SearchResultItem {
    title: string;
    url: string;
    snippet?: string;
    displayUrl?: string;
    rank?: number;
}

export type ContextPreviewContentType =
    | 'text'
    | 'code'
    | 'markdown'
    | 'image'
    | 'json'
    | 'directory'
    | 'file-meta';

export type ContextPreviewStatus = 'ready' | 'needs_load' | 'loading' | 'error';

export interface ContextPreviewListItem {
    label: string;
    value?: string;
    description?: string;
    url?: string;
}

export interface ContextPreviewData {
    title?: string;
    subtitle?: string;
    rawValue?: string;
    contentType?: ContextPreviewContentType;
    content?: string;
    language?: string;
    path?: string;
    url?: string;
    items?: ContextPreviewListItem[];
    metadata?: Record<string, string>;
}

export interface ContextItem {
    messageSource?: SidebarMessageSource;
    id: string;
    type:
        | 'user_file'
        | 'generated_image'
        | 'skill'
        | 'read_file'
        | 'preview_file'
        | 'preview_code'
        | 'search'
        | 'list_directory'
        | 'loaded_mcp_tool'
        | 'other';
    name: string;
    // Optional details like file path, search query
    details?: string;
    // Optional search results for search context items
    searchResults?: SearchResultItem[];
    // Optional markdown search result content
    searchMarkdown?: string;
    // Source: user input, assistant response, MCP tool call
    source: 'user' | 'assistant' | 'mcp';
    // Optional timestamp
    timestamp?: Date;
    previewData?: ContextPreviewData;
    previewStatus?: ContextPreviewStatus;
    previewFileData?: {
        callId: number;
        conversationId?: number;
        messageId?: number | null;
        requestId?: string | null;
    };
    // Attachment data for file/image items
    attachmentData?: {
        type: 'Image' | 'Text' | 'PDF' | 'Word' | 'PowerPoint' | 'Excel' | string;
        content?: string; // base64 for images
        url?: string; // file path
    };
    loadedToolData?: {
        loadedToolId: number;
        toolId: number;
        serverName: string;
        toolName: string;
        status: string;
        invalidReason?: string;
        description?: string;
        parameters?: string;
    };
}

// Tool names that represent context operations
export const CONTEXT_TOOL_NAMES = [
    'read_file',
    'preview_file',
    'preview_code',
    'get_file_contents',
    'list_directory',
    'list_allowed_directories',
    'search_files',
    'search',
    'fetch_url',
    'grep',
    'glob',
    'find',
    'view',
];

/** Exact-match-only names (substring match would false-positive, e.g. preview_code contains "view"). */
const CONTEXT_TOOL_EXACT_NAMES = new Set(['view']);

export function isContextToolName(toolName: string): boolean {
    const normalizedName = toolName.toLowerCase();
    if (CONTEXT_TOOL_EXACT_NAMES.has(normalizedName)) {
        return true;
    }
    return CONTEXT_TOOL_NAMES.some((name) => {
        if (CONTEXT_TOOL_EXACT_NAMES.has(name)) {
            return false;
        }
        return normalizedName.includes(name.toLowerCase());
    });
}

export function getContextTypeFromToolName(toolName: string): ContextItem['type'] {
    const normalizedName = toolName.toLowerCase();
    if (normalizedName.includes('preview_code')) {
        return 'preview_code';
    }
    if (normalizedName.includes('preview_file')) {
        return 'preview_file';
    }
    if (normalizedName.includes('read') || normalizedName.includes('get_file') || normalizedName === 'view') {
        return 'read_file';
    }
    if (normalizedName.includes('search') || normalizedName.includes('fetch_url') || normalizedName.includes('grep') || normalizedName.includes('find') || normalizedName.includes('glob')) {
        return 'search';
    }
    if (normalizedName.includes('directory') || normalizedName.includes('list')) {
        return 'list_directory';
    }
    return 'other';
}

// Stable identifiers for the mobile detail panel's independent scroll areas.
export const CHAT_SIDEBAR_SECTION_IDS = ['workspace', 'todo', 'artifact', 'context', 'plugin'] as const;
export type ChatSidebarSectionId = typeof CHAT_SIDEBAR_SECTION_IDS[number];
export type ChatSidebarViewState = Partial<Record<ChatSidebarSectionId, {
    isOpen: boolean;
    scrollTop: number;
}>>;
