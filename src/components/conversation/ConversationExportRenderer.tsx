import React, { useEffect, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import ReactMarkdown, { defaultUrlTransform } from "react-markdown";
import remarkBreaks from "remark-breaks";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import rehypeKatex from "rehype-katex";
import { invoke } from "@tauri-apps/api/core";
import remarkCodeBlockMeta, { resolveCodeBlockMeta } from "@/react-markdown/remarkCodeBlockMeta";
import remarkCodexFileCitation, {
    replaceCodexFileCitationsWithMarkdownLinks,
} from "@/react-markdown/remarkCodexFileCitation";
import { MarkdownLink } from "@/components/conversation/MarkdownLink";
import type { ExportData, ConversationExportOptions } from "@/utils/exportFormatters";
import {
    parseToolCalls,
    mapToolCallsToMessages,
    stripMcpToolCallMarkers,
    extractMcpToolCallHints,
    formatJsonContent,
} from "@/utils/exportFormatters";
import { visibleText } from "@/utils/turnContext";
import { resolveExportTheme, type ExportColorScheme } from "@/utils/exportTheme";

const PLAIN_TEXT_LANGUAGES = new Set(["", "text", "txt", "plain", "plaintext"]);

const ExportCodeBlock: React.FC<{
    language: string;
    code: string;
    metaLabel: string | null;
    isDark: boolean;
}> = ({ language, code, metaLabel, isDark }) => {
    const [highlightedHtml, setHighlightedHtml] = useState<string | null>(null);
    const shouldHighlight = !PLAIN_TEXT_LANGUAGES.has(language.trim().toLowerCase());

    useEffect(() => {
        if (!shouldHighlight) return;
        let cancelled = false;
        void invoke<string>("highlight_code", {
            lang: language || "text",
            code,
            isDark,
            themeHint: null,
        })
            .then((html) => {
                if (!cancelled && typeof html === "string" && html.trim()) {
                    setHighlightedHtml(html);
                }
            })
            .catch(() => undefined);
        return () => {
            cancelled = true;
        };
    }, [language, code, isDark, shouldHighlight]);

    return (
        <div className="my-3 overflow-hidden rounded-lg border border-border bg-muted">
            {metaLabel && (
                <div className="border-b border-border px-3 py-1.5 font-mono text-xs text-muted-foreground">
                    {metaLabel}
                </div>
            )}
            {highlightedHtml ? (
                <div
                    className="aipp-code-content overflow-x-auto font-mono text-[13px] leading-5"
                    dangerouslySetInnerHTML={{ __html: highlightedHtml }}
                />
            ) : (
                <pre className="!m-0 overflow-x-auto bg-transparent p-3 font-mono text-[13px] leading-5 text-foreground">
                    <code className="whitespace-pre-wrap break-words bg-transparent p-0 text-inherit">
                        {code}
                    </code>
                </pre>
            )}
        </div>
    );
};

const createExportMarkdownComponents = (theme: ExportColorScheme) => ({
    a: ({ node, ...props }: any) => (
        <MarkdownLink node={node} enableLocalFileLinks={false} {...props} />
    ),
    img: ({ node: _node, src, alt, style, ...props }: any) => (
        <img
            src={src}
            alt={alt || ""}
            loading="eager"
            className="my-3 max-w-full rounded-lg border border-border object-contain"
            style={style}
            {...props}
        />
    ),
    code: ({ className, children, node, ...props }: any) => {
        const match = /language-([^\s]+)/.exec(className || "");
        const meta = resolveCodeBlockMeta(props as Record<string, unknown>, node);
        const dataLanguage =
            typeof (props as Record<string, unknown>)["data-language"] === "string"
                ? ((props as Record<string, unknown>)["data-language"] as string)
                : undefined;
        const language = match?.[1] ?? dataLanguage ?? "text";
        const isBlock = Boolean(match || meta || dataLanguage);
        const metaLabel = meta
            ? [
                meta.title || meta.filename,
                meta.line ? `line ${meta.line}` : null,
                meta.highlight ? `highlight ${meta.highlight}` : null,
            ]
                .filter(Boolean)
                .join(" · ")
            : null;

        if (isBlock) {
            return (
                <ExportCodeBlock
                    language={language}
                    code={String(children).replace(/\n$/, "")}
                    metaLabel={metaLabel}
                    isDark={theme.isDark}
                />
            );
        }

        return (
            <code className={className} {...props}>
                {children}
            </code>
        );
    },
    pre: ({ children }: any) => <>{children}</>,
    table: ({ node: _node, children, style, ...props }: any) => (
        <table
            {...props}
            style={{
                borderCollapse: "collapse",
                width: "100%",
                ...style,
            }}
        >
            {children}
        </table>
    ),
    th: ({ node: _node, children, style, ...props }: any) => (
        <th
            {...props}
            style={{
                border: `1px solid ${theme.border}`,
                padding: "8px 12px",
                backgroundColor: theme.tableHeaderBg,
                fontWeight: 600,
                textAlign: "left",
                color: theme.foreground,
                ...style,
            }}
        >
            {children}
        </th>
    ),
    td: ({ node: _node, children, style, ...props }: any) => (
        <td
            {...props}
            style={{
                border: `1px solid ${theme.border}`,
                padding: "8px 12px",
                color: theme.foreground,
                ...style,
            }}
        >
            {children}
        </td>
    ),
});

/**
 * 导出专用的 Markdown 渲染器 — 直接复用当前页面主题、prose 排版与 MarkdownLink 图标
 */
const ExportMarkdown: React.FC<{ children: string; theme: ExportColorScheme }> = ({
    children,
    theme,
}) => {
    const components = createExportMarkdownComponents(theme);
    return (
        <div
            className="prose prose-sm max-w-none text-foreground break-words [&>*:first-child]:mt-0 [&>*:last-child]:mb-0"
            style={{ fontFamily: theme.fontFamily }}
        >
            <ReactMarkdown
                remarkPlugins={[remarkMath, remarkBreaks, remarkGfm, remarkCodeBlockMeta, remarkCodexFileCitation]}
                rehypePlugins={[rehypeKatex]}
                components={components}
                urlTransform={(url) =>
                    /^data:image\/(png|jpeg|gif|webp);base64,/i.test(url)
                        ? url
                        : defaultUrlTransform(url)
                }
            >
                {children}
            </ReactMarkdown>
        </div>
    );
};

interface ConversationExportRendererProps {
    data: ExportData;
    options: ConversationExportOptions;
    conversationName: string;
    assistantName: string;
    createdTime: Date;
    theme?: ExportColorScheme;
}

/**
 * 完整对话导出渲染器 — 使用当前激活主题样式与真实气泡排版，置于主题渐变背景相框内
 */
const ConversationExportRenderer: React.FC<ConversationExportRendererProps> = ({
    data,
    options,
    conversationName,
    assistantName,
    createdTime,
    theme: providedTheme,
}) => {
    const theme = providedTheme ?? resolveExportTheme();
    const { conversation, toolCalls } = data;
    const { messages } = conversation;

    const toolCallMap = mapToolCallsToMessages(toolCalls);
    const toolCallById = new Map<number, (typeof toolCalls)[number]>();
    for (const tc of toolCalls) {
        toolCallById.set(tc.id, tc);
    }

    const filteredMessages = messages.filter((msg) => {
        if (msg.message_type === "tool_result") return false;
        if (msg.message_type === "user" && msg.content?.startsWith("Tool execution results:\n")) {
            return false;
        }
        if (msg.message_type === "system") return options.includeSystemPrompt;
        if (msg.message_type === "reasoning") return options.includeReasoning;
        return true;
    });

    const formatDate = (date: Date) => {
        return new Date(date).toLocaleString("zh-CN", {
            year: "numeric",
            month: "2-digit",
            day: "2-digit",
            hour: "2-digit",
            minute: "2-digit",
        });
    };

    const getMessageLabel = (messageType: string) => {
        const labels: Record<string, string> = {
            system: "系统提示",
            user: "用户",
            assistant: "助手",
            reasoning: "推理过程",
            response: "回复",
            error: "错误",
        };
        return labels[messageType] || messageType;
    };

    const isUserMessage = (type: string) => type === "user";
    const isSystemMessage = (type: string) => type === "system";
    const isReasoningMessage = (type: string) => type === "reasoning";

    const getBubbleClassName = (messageType: string) => {
        const base = "rounded-2xl border border-border px-5 py-4 text-foreground";
        if (isUserMessage(messageType)) {
            return `${base} max-w-[82%] bg-secondary`;
        }
        if (isSystemMessage(messageType)) {
            return `${base} w-full bg-muted`;
        }
        if (isReasoningMessage(messageType)) {
            return `${base} max-w-[88%] border-dashed bg-muted/80 opacity-95`;
        }
        return `${base} max-w-[88%] bg-background`;
    };

    return (
        <div
            id="conversation-export-container"
            className="w-full rounded-2xl border border-border bg-background p-6 text-foreground"
            style={{
                fontFamily: theme.fontFamily,
                boxShadow: theme.backdrop.cardShadow,
                boxSizing: "border-box",
            }}
        >
            {/* 标题区域 */}
            <div className="mb-6 border-b border-border pb-4">
                <h1 className="m-0 mb-2 text-2xl font-semibold text-foreground">
                    {conversationName}
                </h1>
                <p className="m-0 text-sm text-muted-foreground">
                    助手: {assistantName} | 创建时间: {formatDate(createdTime)}
                </p>
            </div>

            {/* 消息列表 */}
            <div className="flex flex-col gap-4">
                {filteredMessages.map((message, index) => {
                    const isUser = isUserMessage(message.message_type);
                    const isSystem = isSystemMessage(message.message_type);

                    return (
                        <div
                            key={message.id || index}
                            className={`flex flex-col ${
                                isSystem
                                    ? "items-stretch"
                                    : isUser
                                        ? "items-end"
                                        : "items-start"
                            }`}
                        >
                            {/* 消息标签 */}
                            <div
                                className={`mb-1.5 text-xs font-medium text-muted-foreground ${
                                    isUser ? "text-right" : "text-left"
                                }`}
                            >
                                {getMessageLabel(message.message_type)}
                            </div>

                            {/* 消息气泡 */}
                            <div className={getBubbleClassName(message.message_type)}>
                                <ExportMarkdown theme={theme}>
                                    {stripMcpToolCallMarkers(visibleText(message.content || ""))}
                                </ExportMarkdown>

                                {/* 图片附件 */}
                                {message.attachment_list && message.attachment_list.length > 0 && (() => {
                                    const imageAttachments = message.attachment_list.filter(
                                        (att: any) => att.attachment_type === "Image",
                                    );
                                    if (imageAttachments.length === 0) return null;

                                    return (
                                        <div className="mt-3 flex flex-col gap-2">
                                            {imageAttachments.map((att: any, attIndex: number) => (
                                                <img
                                                    key={attIndex}
                                                    src={att.attachment_content || att.attachment_url}
                                                    alt="Attachment"
                                                    loading="eager"
                                                    className="max-h-[300px] max-w-full rounded-lg border border-border object-contain"
                                                />
                                            ))}
                                        </div>
                                    );
                                })()}

                                {/* 工具调用参数 */}
                                {options.includeToolParams && (() => {
                                    const nativeToolCalls = message.tool_calls_json
                                        ? parseToolCalls(message.tool_calls_json)
                                        : [];
                                    const hintCalls = extractMcpToolCallHints(message.content || "");
                                    if (nativeToolCalls.length === 0 && hintCalls.length === 0) return null;

                                    return (
                                        <div className="mt-3 flex flex-col gap-2">
                                            {nativeToolCalls.map((tc, tcIndex) => {
                                                const parts = tc.fn_name.split("__");
                                                const toolName =
                                                    parts.length > 1 ? parts.slice(1).join("__") : tc.fn_name;
                                                const serverName = parts[0] || "unknown";

                                                return (
                                                    <div
                                                        key={`native-${tcIndex}`}
                                                        className="rounded-lg border border-border bg-muted p-3"
                                                    >
                                                        <div className="mb-2 flex items-center gap-2 text-xs font-medium text-foreground">
                                                            <span>🔧</span>
                                                            <span>{serverName}</span>
                                                            <span className="text-muted-foreground">-</span>
                                                            <span>{toolName}</span>
                                                            <span className="rounded border border-border bg-background px-1.5 py-0.5 text-[11px] text-muted-foreground">
                                                                参数
                                                            </span>
                                                        </div>
                                                        <pre className="m-0 max-h-[200px] overflow-auto rounded-md bg-background p-2 font-mono text-xs whitespace-pre-wrap break-words text-foreground">
                                                            {JSON.stringify(tc.fn_arguments, null, 2)}
                                                        </pre>
                                                    </div>
                                                );
                                            })}
                                            {hintCalls.map((hint, hintIndex) => {
                                                const fromDb = hint.call_id
                                                    ? toolCallById.get(hint.call_id)
                                                    : undefined;
                                                const serverName =
                                                    fromDb?.server_name ?? hint.server_name ?? "unknown";
                                                const toolName =
                                                    fromDb?.tool_name ?? hint.tool_name ?? "unknown";
                                                const paramsText =
                                                    fromDb?.parameters ?? hint.parameters ?? "{}";
                                                return (
                                                    <div
                                                        key={`hint-${hintIndex}`}
                                                        className="rounded-lg border border-border bg-muted p-3"
                                                    >
                                                        <div className="mb-2 flex items-center gap-2 text-xs font-medium text-foreground">
                                                            <span>🔧</span>
                                                            <span>{serverName}</span>
                                                            <span className="text-muted-foreground">-</span>
                                                            <span>{toolName}</span>
                                                            <span className="rounded border border-border bg-background px-1.5 py-0.5 text-[11px] text-muted-foreground">
                                                                参数
                                                            </span>
                                                        </div>
                                                        <pre className="m-0 max-h-[200px] overflow-auto rounded-md bg-background p-2 font-mono text-xs whitespace-pre-wrap break-words text-foreground">
                                                            {formatJsonContent(paramsText)}
                                                        </pre>
                                                    </div>
                                                );
                                            })}
                                        </div>
                                    );
                                })()}

                                {/* 工具执行结果 */}
                                {options.includeToolResults && (() => {
                                    const relatedById = new Map<number, (typeof toolCalls)[number]>();
                                    const mappedCalls = toolCallMap.get(message.id) || [];
                                    for (const tc of mappedCalls) {
                                        relatedById.set(tc.id, tc);
                                    }
                                    const hintCalls = extractMcpToolCallHints(message.content || "");
                                    for (const hint of hintCalls) {
                                        if (!hint.call_id) continue;
                                        const call = toolCallById.get(hint.call_id);
                                        if (call) {
                                            relatedById.set(call.id, call);
                                        }
                                    }
                                    const relatedCalls = Array.from(relatedById.values());
                                    if (relatedCalls.length === 0) return null;

                                    return (
                                        <div className="mt-3 flex flex-col gap-2">
                                            {relatedCalls.map((tc, tcIndex) => (
                                                <div
                                                    key={tcIndex}
                                                    className="rounded-lg border border-border bg-muted p-3"
                                                >
                                                    <div className="mb-2 flex items-center gap-2 text-xs font-medium text-foreground">
                                                        <span>🔧</span>
                                                        <span>{tc.server_name}</span>
                                                        <span className="text-muted-foreground">-</span>
                                                        <span>{tc.tool_name}</span>
                                                        <span
                                                            className="rounded px-1.5 py-0.5 text-[11px]"
                                                            style={
                                                                tc.status === "success"
                                                                    ? {
                                                                        backgroundColor: theme.success,
                                                                        color: "#ffffff",
                                                                    }
                                                                    : tc.status === "failed"
                                                                        ? {
                                                                            backgroundColor: theme.error,
                                                                            color: "#ffffff",
                                                                        }
                                                                        : {
                                                                            backgroundColor: theme.background,
                                                                            color: theme.mutedForeground,
                                                                            border: `1px solid ${theme.border}`,
                                                                        }
                                                            }
                                                        >
                                                            {tc.status === "success"
                                                                ? "成功"
                                                                : tc.status === "failed"
                                                                    ? "失败"
                                                                    : "执行中"}
                                                        </span>
                                                    </div>
                                                    {tc.status === "success" && tc.result && (
                                                        <pre className="m-0 max-h-[200px] overflow-auto rounded-md bg-background p-2 font-mono text-xs whitespace-pre-wrap break-words text-foreground">
                                                            {formatJsonContent(tc.result)}
                                                        </pre>
                                                    )}
                                                    {tc.status === "failed" && tc.error && (
                                                        <div
                                                            className="mt-2 text-xs"
                                                            style={{ color: theme.error }}
                                                        >
                                                            错误: {tc.error}
                                                        </div>
                                                    )}
                                                </div>
                                            ))}
                                        </div>
                                    );
                                })()}
                            </div>
                        </div>
                    );
                })}
            </div>
        </div>
    );
};

interface SingleMessageExportRendererProps {
    content: string;
    messageType: string;
    theme?: ExportColorScheme;
}

const SingleMessageExportRenderer: React.FC<SingleMessageExportRendererProps> = ({
    content,
    messageType,
    theme: providedTheme,
}) => {
    const theme = providedTheme ?? resolveExportTheme();
    const specialLabels: Record<string, string> = {
        system: "系统提示",
        reasoning: "推理过程",
        error: "错误",
    };
    const specialLabel = specialLabels[messageType];

    return (
        <div
            id="single-message-export-container"
            className="w-full rounded-2xl border border-border bg-background px-5 py-4 text-foreground"
            style={{
                fontFamily: theme.fontFamily,
                boxShadow: theme.backdrop.cardShadow,
                boxSizing: "border-box",
            }}
        >
            {specialLabel && (
                <div className="mb-2.5 inline-flex items-center rounded-full border border-border bg-muted px-2.5 py-1 text-xs font-medium leading-none text-muted-foreground">
                    {specialLabel}
                </div>
            )}
            <ExportMarkdown theme={theme}>
                {stripMcpToolCallMarkers(visibleText(content || ""))}
            </ExportMarkdown>
        </div>
    );
};

/**
 * 渲染导出内容到指定的 DOM 容器（用于图片导出）
 */
export function renderExportContent(
    container: HTMLElement,
    data: ExportData,
    options: ConversationExportOptions,
    theme?: ExportColorScheme,
): Root {
    const resolvedTheme = theme ?? resolveExportTheme();
    const root = createRoot(container);
    root.render(
        <ConversationExportRenderer
            data={data}
            options={options}
            conversationName={data.conversation.conversation.name}
            assistantName={data.conversation.conversation.assistant_name}
            createdTime={new Date(data.conversation.conversation.created_time)}
            theme={resolvedTheme}
        />,
    );
    return root;
}

/**
 * 渲染单条消息导出内容到指定 DOM 容器（当真实气泡不在 DOM 或处于折叠状态时的回退渲染）
 */
export function renderSingleMessageExportContent(
    container: HTMLElement,
    content: string,
    messageType: string,
    theme?: ExportColorScheme,
): Root {
    const resolvedTheme = theme ?? resolveExportTheme();
    const root = createRoot(container);
    root.render(
        <SingleMessageExportRenderer
            content={content}
            messageType={messageType}
            theme={resolvedTheme}
        />,
    );
    return root;
}

/**
 * 生成 PDF 导出的 HTML 内容（简洁文档样式，无气泡）
 * 适合打印和阅读的纯文档格式
 */
export function renderPdfExportContent(
    container: HTMLElement,
    data: ExportData,
    options: ConversationExportOptions,
): void {
    // PDF 始终使用浅色主题，更适合打印
    const { conversation, toolCalls } = data;
    const { messages } = conversation;

    // 构建工具调用映射
    const toolCallMap = mapToolCallsToMessages(toolCalls);

    // 过滤消息
    const filteredMessages = messages.filter((msg) => {
        if (msg.message_type === "tool_result") return false;
        if (msg.message_type === "user" && msg.content?.startsWith("Tool execution results:\n")) return false;
        if (msg.message_type === "system") return options.includeSystemPrompt;
        if (msg.message_type === "reasoning") return options.includeReasoning;
        return true;
    });

    const formatDate = (date: Date) => {
        return new Date(date).toLocaleString("zh-CN", {
            year: "numeric",
            month: "2-digit",
            day: "2-digit",
            hour: "2-digit",
            minute: "2-digit",
        });
    };

    const getMessageLabel = (messageType: string) => {
        const labels: Record<string, string> = {
            system: "系统提示",
            user: "用户",
            assistant: "助手",
            reasoning: "推理过程",
            response: "回复",
            error: "错误",
        };
        return labels[messageType] || messageType;
    };

    const escapeHtml = (str: string) => {
        return str
            .replace(/&/g, "&amp;")
            .replace(/</g, "&lt;")
            .replace(/>/g, "&gt;")
            .replace(/"/g, "&quot;")
            .replace(/'/g, "&#39;");
    };

    // 简单的 Markdown 转 HTML（保留基本格式）
    const markdownToHtml = (md: string) => {
        let html = escapeHtml(replaceCodexFileCitationsWithMarkdownLinks(md));

        // 代码块 ```
        html = html.replace(/```(\w*)\n([\s\S]*?)```/g, (_match, _lang, code) => {
            return `<pre style="background: #f5f5f5; padding: 10px; border-radius: 4px; margin: 8px 0; border: 1px solid #e0e0e0; overflow-x: auto;"><code style="font-family: Consolas, Monaco, monospace; font-size: 11px; color: #333; white-space: pre-wrap; word-break: break-word;">${code}</code></pre>`;
        });

        // 行内代码
        html = html.replace(/`([^`]+)`/g, '<code style="background: #f5f5f5; padding: 1px 4px; border-radius: 3px; font-family: Consolas, Monaco, monospace; font-size: 0.9em; color: #333;">$1</code>');

        // 标题
        html = html.replace(/^### (.*$)/gm, '<h4 style="font-size: 13px; font-weight: 600; margin: 10px 0 5px; color: #111;">$1</h4>');
        html = html.replace(/^## (.*$)/gm, '<h3 style="font-size: 14px; font-weight: 600; margin: 10px 0 5px; color: #111;">$1</h3>');
        html = html.replace(/^# (.*$)/gm, '<h2 style="font-size: 15px; font-weight: 600; margin: 10px 0 5px; color: #111;">$1</h2>');

        // 粗体和斜体
        html = html.replace(/\*\*\*(.+?)\*\*\*/g, "<strong><em>$1</em></strong>");
        html = html.replace(/\*\*(.+?)\*\*/g, "<strong>$1</strong>");
        html = html.replace(/\*(.+?)\*/g, "<em>$1</em>");

        // 无序列表
        html = html.replace(/^\s*[-*+]\s+(.*)$/gm, '<li style="margin: 2px 0;">$1</li>');
        html = html.replace(/(<li[^>]*>.*<\/li>\n?)+/g, '<ul style="margin: 5px 0; padding-left: 18px;">$&</ul>');

        // 有序列表
        html = html.replace(/^\s*\d+\.\s+(.*)$/gm, '<li style="margin: 2px 0;">$1</li>');

        // 图片
        html = html.replace(
            /!\[([^\]]*)\]\(([^)]+)\)/g,
            '<img src="$2" alt="$1" style="max-width: 100%; height: auto; border: 1px solid #e5e5e5; border-radius: 6px; margin: 8px 0;" />',
        );

        // 链接
        html = html.replace(/\[([^\]]+)\]\(([^)]+)\)/g, '<a href="$2" style="color: #2563eb; text-decoration: underline;">$1</a>');

        // 换行
        html = html.replace(/\n\n/g, '</p><p style="margin: 5px 0;">');
        html = html.replace(/\n/g, "<br>");

        return `<p style="margin: 5px 0;">${html}</p>`;
    };

    // 生成消息 HTML（简洁文档样式，无气泡）
    const generateMessagesHtml = () => {
        return filteredMessages.map((message) => {
            const label = getMessageLabel(message.message_type);

            let toolCallsHtml = "";
            let imageAttachmentsHtml = "";

            // 工具调用参数
            if (options.includeToolParams) {
                const parsedCalls = message.tool_calls_json ? parseToolCalls(message.tool_calls_json) : [];
                if (parsedCalls.length > 0) {
                    toolCallsHtml += parsedCalls.map((tc) => {
                        const parts = tc.fn_name.split("__");
                        const toolName = parts.length > 1 ? parts.slice(1).join("__") : tc.fn_name;
                        const serverName = parts[0] || "unknown";
                        return `
                            <div style="margin-top: 8px; padding: 8px; background: #f9f9f9; border-left: 3px solid #2563eb; font-size: 11px;">
                                <div style="font-weight: 500; margin-bottom: 4px; color: #333;">🔧 ${escapeHtml(serverName)} / ${escapeHtml(toolName)}</div>
                                <pre style="background: #f0f0f0; padding: 6px; border-radius: 3px; margin: 0; overflow-x: auto;"><code style="font-family: Consolas, Monaco, monospace; font-size: 10px; color: #333; white-space: pre-wrap; word-break: break-word;">${escapeHtml(JSON.stringify(tc.fn_arguments, null, 2))}</code></pre>
                            </div>
                        `;
                    }).join("");
                } else if (toolCallMap.has(message.id)) {
                    const mappedCalls = toolCallMap.get(message.id) || [];
                    toolCallsHtml += mappedCalls.map((tc) => {
                        return `
                            <div style="margin-top: 8px; padding: 8px; background: #f9f9f9; border-left: 3px solid #2563eb; font-size: 11px;">
                                <div style="font-weight: 500; margin-bottom: 4px; color: #333;">🔧 ${escapeHtml(tc.server_name)} / ${escapeHtml(tc.tool_name)}</div>
                                <pre style="background: #f0f0f0; padding: 6px; border-radius: 3px; margin: 0; overflow-x: auto;"><code style="font-family: Consolas, Monaco, monospace; font-size: 10px; color: #333; white-space: pre-wrap; word-break: break-word;">${escapeHtml(formatJsonContent(tc.parameters))}</code></pre>
                            </div>
                        `;
                    }).join("");
                }
            }

            // 工具执行结果
            if (options.includeToolResults && toolCallMap.has(message.id)) {
                const relatedCalls = (toolCallMap.get(message.id) || []).filter(
                    (call) => call.status === "success" && call.result,
                );
                if (relatedCalls.length > 0) {
                    toolCallsHtml += relatedCalls.map((tc) => {
                        const statusText = tc.status === "success" ? "✓" : tc.status === "failed" ? "✗" : "...";
                        let resultHtml = "";
                        if (tc.result) {
                            resultHtml = `<pre style="background: #f0f0f0; padding: 6px; border-radius: 3px; margin: 4px 0 0; overflow-x: auto;"><code style="font-family: Consolas, Monaco, monospace; font-size: 10px; color: #333; white-space: pre-wrap; word-break: break-word;">${escapeHtml(formatJsonContent(tc.result))}</code></pre>`;
                        }
                        return `
                            <div style="margin-top: 8px; padding: 8px; background: #f9f9f9; border-left: 3px solid ${tc.status === "success" ? "#22c55e" : tc.status === "failed" ? "#dc2626" : "#666"}; font-size: 11px;">
                                <div style="font-weight: 500; margin-bottom: 4px; color: #333;">${statusText} ${escapeHtml(tc.server_name)} / ${escapeHtml(tc.tool_name)}</div>
                                ${resultHtml}
                            </div>
                        `;
                    }).join("");
                }
            }

            if (Array.isArray(message.attachment_list)) {
                const imageAttachments = message.attachment_list.filter(
                    (att: any) => att?.attachment_type === "Image",
                );
                if (imageAttachments.length > 0) {
                    imageAttachmentsHtml = imageAttachments
                        .map((att: any) => {
                            const imageSrc = att?.attachment_content || att?.attachment_url;
                            if (!imageSrc) return "";
                            const imageAlt =
                                att?.attachment_url?.split(/[\\/]/).pop() || "attachment-image";
                            return `
                                <div style="margin-top: 8px;">
                                    <img src="${escapeHtml(String(imageSrc))}" alt="${escapeHtml(String(imageAlt))}" style="max-width: 100%; height: auto; border: 1px solid #e5e5e5; border-radius: 6px;" />
                                </div>
                            `;
                        })
                        .join("");
                }
            }

            return `
                <div style="margin-bottom: 16px; padding-bottom: 12px; border-bottom: 1px solid #e5e5e5; page-break-inside: avoid; break-inside: avoid;">
                    <div style="font-size: 11px; font-weight: 600; color: #666; margin-bottom: 6px;">${escapeHtml(label)}</div>
                    <div style="color: #111; font-size: 12px; line-height: 1.6;">${markdownToHtml(stripMcpToolCallMarkers(visibleText(message.content || "")))}</div>
                    ${imageAttachmentsHtml}
                    ${toolCallsHtml}
                </div>
            `;
        }).join("");
    };

    // 设置容器样式并填充内容
    container.style.fontFamily = '-apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Helvetica Neue", Arial, "Microsoft YaHei", sans-serif';
    container.style.lineHeight = "1.5";
    container.style.color = "#111";
    container.style.background = "#ffffff";
    container.style.fontSize = "12px";
    container.style.padding = "24px";

    container.innerHTML = `
        <div style="margin-bottom: 20px; padding-bottom: 12px; border-bottom: 2px solid #111;">
            <h1 style="font-size: 18px; font-weight: 600; margin: 0 0 6px 0; color: #111;">${escapeHtml(data.conversation.conversation.name)}</h1>
            <p style="font-size: 11px; color: #666; margin: 0;">
                助手: ${escapeHtml(data.conversation.conversation.assistant_name)} | 
                创建时间: ${formatDate(new Date(data.conversation.conversation.created_time))}
            </p>
        </div>
        ${generateMessagesHtml()}
    `;
}

export default ConversationExportRenderer;
