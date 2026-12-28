import type { PreviewFileRequest } from "@/components/InlineInteractionCards";

export function safeParseJson(value: string): unknown {
    try {
        return JSON.parse(value);
    } catch {
        return null;
    }
}

function normalizePreviewFiles(raw: unknown): PreviewFileRequest["files"] {
    if (!Array.isArray(raw)) return [];
    const files: PreviewFileRequest["files"] = [];
    raw.forEach((item) => {
        if (!item || typeof item !== "object") return;
        const record = item as Record<string, unknown>;
        const title = typeof record.title === "string" ? record.title.trim() : "";
        const type = typeof record.type === "string" ? record.type.trim() : "";
        if (!title || !type) return;
        files.push({
            title,
            type,
            content: typeof record.content === "string" ? record.content : undefined,
            url: typeof record.url === "string" ? record.url : undefined,
            language: typeof record.language === "string" ? record.language : undefined,
            description:
                typeof record.description === "string" ? record.description : undefined,
        });
    });
    return files;
}

export function parsePreviewFiles(parameters?: string): Pick<PreviewFileRequest, "files" | "viewMode" | "metadata"> | null {
    if (!parameters) return null;
    const parsed = safeParseJson(parameters);
    if (!parsed || typeof parsed !== "object") return null;
    const record = parsed as Record<string, unknown>;
    const files = normalizePreviewFiles(record.files);
    if (files.length === 0) return null;

    const rawViewMode =
        typeof record.viewMode === "string"
            ? record.viewMode
            : typeof record.view_mode === "string"
              ? record.view_mode
              : undefined;
    const viewMode =
        rawViewMode === "tabs" || rawViewMode === "list" || rawViewMode === "grid"
            ? rawViewMode
            : undefined;
    const metadata =
        record.metadata && typeof record.metadata === "object"
            ? {
                  origin:
                      typeof (record.metadata as Record<string, unknown>).origin === "string"
                          ? ((record.metadata as Record<string, unknown>).origin as string)
                          : undefined,
              }
            : undefined;

    return {
        files,
        viewMode,
        metadata,
    };
}

export function parsePreviewFileRequest(parameters: string, conversationId: number | undefined, requestId: string): PreviewFileRequest | null {
    const parsed = parsePreviewFiles(parameters);
    return parsed && { ...parsed, request_id: requestId, conversation_id: conversationId };
}

function extractPreviewRequestIdFromNode(node: unknown): string | null {
    if (!node) return null;

    if (typeof node === "string") {
        const parsed = safeParseJson(node);
        if (!parsed) return null;
        return extractPreviewRequestIdFromNode(parsed);
    }

    if (Array.isArray(node)) {
        for (const item of node) {
            const requestId = extractPreviewRequestIdFromNode(item);
            if (requestId) return requestId;
        }
        return null;
    }

    if (typeof node === "object") {
        const record = node as Record<string, unknown>;
        if (typeof record.request_id === "string" && record.request_id.trim()) {
            return record.request_id.trim();
        }
        if (record.json) {
            const fromJson = extractPreviewRequestIdFromNode(record.json);
            if (fromJson) return fromJson;
        }
        if (record.content) {
            const fromContent = extractPreviewRequestIdFromNode(record.content);
            if (fromContent) return fromContent;
        }
        if (record.result) {
            const fromResult = extractPreviewRequestIdFromNode(record.result);
            if (fromResult) return fromResult;
        }
    }

    return null;
}

export function parsePreviewFileRequestId(result?: string): string | null {
    if (!result?.trim()) return null;
    const parsed = safeParseJson(result);
    if (!parsed) return null;
    return extractPreviewRequestIdFromNode(parsed);
}
