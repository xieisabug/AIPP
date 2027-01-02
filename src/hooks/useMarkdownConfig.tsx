import { createContext, useContext, useMemo, useCallback } from "react";
import React from "react";
import { Components } from "react-markdown";
import { MarkdownLink } from "@/components/conversation/MarkdownLink";
import { AutoLocalPathLink } from "@/components/conversation/AutoLocalPathLink";
import ChatMarkdownTable from "@/components/conversation/ChatMarkdownTable";
import { rehypeLocalFileLinks } from "@/react-markdown/localFileLink";
import { extractLocalPathFromInlineCode } from "@/react-markdown/localPathDetection";
import remarkAutoLocalPaths from "@/react-markdown/remarkAutoLocalPaths";
import rehypeRaw from "rehype-raw";
import rehypeKatex from "rehype-katex";
import rehypeSanitize from "rehype-sanitize";
import {
    REMARK_PLUGINS,
    MARKDOWN_COMPONENTS_BASE,
    buildSanitizeSchema,
} from "@/constants/markdown";
import CodeBlock from "@/components/RustCodeBlock";
import LazyImage from "@/components/common/LazyImage";
import { resolveCodeBlockMeta } from "@/react-markdown/remarkCodeBlockMeta";
import { useMarkdownRegistrySnapshot } from "@/services/markdownRegistry";
import { useIsMobilePlatform } from "@/hooks/use-platform";

type ChatMarkdownComponents = Components & {
    autolocalpath?: React.FC<React.PropsWithChildren<{
        "data-path"?: string;
        "data-relative"?: string;
        dataPath?: string;
        dataRelative?: string;
    }>>;
};

interface UseMarkdownConfigOptions {
    conversationId?: number;
    scrollTables?: boolean | "chat";
    onCodeRun?: (lang: string, code: string) => void;
    disableMarkdownSyntax?: boolean;
}

/**
 * 代码块是否处于流式输出中（影响自动折叠和高亮节奏）。
 * 走 Context 而不是放进 components，流式状态变化时 components 引用保持稳定，
 * 已 memo 的 Markdown 片段也能收到变化。
 */
export const MarkdownStreamingContext = createContext(false);

function StreamingAwareCodeBlock(props: Omit<React.ComponentProps<typeof CodeBlock>, "isStreaming">) {
    const isStreaming = useContext(MarkdownStreamingContext);
    return <CodeBlock {...props} isStreaming={isStreaming} />;
}

function extractPlainText(children: React.ReactNode): string | null {
    if (typeof children === "string") return children;
    if (Array.isArray(children) && children.every((child) => typeof child === "string")) {
        return children.join("");
    }
    return null;
}

function StreamingAwareAutoLocalPath(
    props: Omit<React.ComponentProps<typeof AutoLocalPathLink>, "isStreaming">,
) {
    const isStreaming = useContext(MarkdownStreamingContext);
    return <AutoLocalPathLink {...props} isStreaming={isStreaming} />;
}

function extractMarkdownAttributes(props: Record<string, unknown>): Record<string, string> {
    const attributes: Record<string, string> = {};
    Object.entries(props).forEach(([key, value]) => {
        if (value === undefined || value === null) {
            return;
        }
        if (typeof value === "string" || typeof value === "number" || typeof value === "boolean") {
            attributes[key] = String(value);
        }
    });
    return attributes;
}

export const useMarkdownConfig = ({ onCodeRun, disableMarkdownSyntax = false, conversationId, scrollTables = false }: UseMarkdownConfigOptions = {}) => {
    const registeredMarkdownTags = useMarkdownRegistrySnapshot();
    // 移动端始终使用局部滚动，桌面聊天优先在气泡内排下所有列。
    const isMobilePlatform = useIsMobilePlatform();

    // 换行处理函数 - 完全按原样展示文本，保留所有换行和空行
    const renderTextWithBreaks = useCallback((children: React.ReactNode): React.ReactNode => {
        if (typeof children === "string") {
            return <span style={{ whiteSpace: "pre-wrap" }}>{children}</span>;
        }
        return children;
    }, []);

    const pluginMarkdownComponents = useMemo(() => {
        const components = {} as Record<string, React.ElementType>;
        registeredMarkdownTags.forEach((tag) => {
            components[tag.tagName] = ({ node, children, ...props }: any) =>
                tag.render({
                    node,
                    children,
                    attributes: extractMarkdownAttributes(props as Record<string, unknown>),
                    props,
                });
        });
        return components;
    }, [registeredMarkdownTags]);

    const markdownComponents = useMemo(
        (): ChatMarkdownComponents => ({
            ...MARKDOWN_COMPONENTS_BASE,
            ...pluginMarkdownComponents,
            ...(disableMarkdownSyntax
                ? {
                    h1: ({ children }: any) => <span># {renderTextWithBreaks(children)}</span>,
                    h2: ({ children }: any) => <span>## {renderTextWithBreaks(children)}</span>,
                    h3: ({ children }: any) => <span>### {renderTextWithBreaks(children)}</span>,
                    h4: ({ children }: any) => <span>#### {renderTextWithBreaks(children)}</span>,
                    h5: ({ children }: any) => <span>##### {renderTextWithBreaks(children)}</span>,
                    h6: ({ children }: any) => <span>###### {renderTextWithBreaks(children)}</span>,
                    strong: ({ children }: any) => <span>**{children}**</span>,
                    em: ({ children }: any) => <span>*{children}*</span>,
                    blockquote: ({ children }: any) => <span>{"> "}{renderTextWithBreaks(children)}</span>,
                    ul: ({ children }: any) => <div>{children}</div>,
                    ol: ({ children }: any) => <div>{children}</div>,
                    li: ({ children }: any) => <div>- {renderTextWithBreaks(children)}</div>,
                    p: ({ children }: any) => <div>{renderTextWithBreaks(children)}</div>,
                    br: () => <br />,
                }
                : {}),
            code: ({ className, children, node, ...props }) => {
                const match = /language-(\w+)/.exec(className || "");
                const meta = resolveCodeBlockMeta(props as Record<string, unknown>, node);
                const dataLanguage = typeof (props as Record<string, unknown>)["data-language"] === "string"
                    ? ((props as Record<string, unknown>)["data-language"] as string)
                    : undefined;
                const language = match?.[1] ?? dataLanguage ?? "text";
                const isBlock = Boolean(match || meta || dataLanguage);

                if (disableMarkdownSyntax) {
                    return isBlock ? (
                        <span>```{language}{"\n"}{children}{"\n"}```</span>
                    ) : (
                        <span>`{children}`</span>
                    );
                }

                if (isBlock) {
                    return (
                        <StreamingAwareCodeBlock
                            language={language}
                            meta={meta}
                            onCodeRun={onCodeRun || (() => { })}
                        >
                            {String(children).replace(/\n$/, "")}
                        </StreamingAwareCodeBlock>
                    );
                }

                if (!isMobilePlatform) {
                    const plainText = extractPlainText(children);
                    const detected = plainText ? extractLocalPathFromInlineCode(plainText) : null;
                    if (detected) {
                        return (
                            <StreamingAwareAutoLocalPath
                                path={detected.path}
                                isRelative={detected.isRelative}
                                conversationId={conversationId}
                                variant="inline-code"
                                className={className}
                                rawTitle={detected.raw}
                            >
                                {children}
                            </StreamingAwareAutoLocalPath>
                        );
                    }
                }

                return (
                    <code className={className} style={{ overflow: "auto" }}>
                        {children}
                    </code>
                );
            },
            autolocalpath: ({ children, ...props }) => {
                if (isMobilePlatform || disableMarkdownSyntax) {
                    return <>{children}</>;
                }
                const path = typeof props["data-path"] === "string"
                    ? props["data-path"]
                    : typeof props.dataPath === "string"
                        ? props.dataPath
                        : "";
                if (!path) return <>{children}</>;
                const isRelative = (props["data-relative"] ?? props.dataRelative) === "true";
                const rawText = extractPlainText(children) ?? path;
                return (
                    <StreamingAwareAutoLocalPath
                        path={path}
                        isRelative={isRelative}
                        conversationId={conversationId}
                        variant="text"
                        rawTitle={rawText}
                    >
                        {children}
                    </StreamingAwareAutoLocalPath>
                );
            },
            a: (props) => <MarkdownLink {...props} enableLocalFileLinks={!isMobilePlatform} conversationId={conversationId} />,
            img: ({ src, alt, ...props }: any) => <LazyImage src={src} alt={alt} {...props} />,
            ...((isMobilePlatform || scrollTables) && !disableMarkdownSyntax
                ? {
                    table: ({ node: _node, ...props }: any) => scrollTables === "chat" && !isMobilePlatform
                        ? <ChatMarkdownTable {...props} />
                        : (
                            <div className="aipp-markdown-table-scroll" data-no-action-toggle>
                                <table {...props} />
                            </div>
                        ),
                }
                : {}),
        }),
        [
            conversationId,
            isMobilePlatform,
            scrollTables,
            disableMarkdownSyntax,
            onCodeRun,
            pluginMarkdownComponents,
            renderTextWithBreaks,
        ],
    );

    const remarkPlugins = useMemo(() => {
        if (disableMarkdownSyntax) {
            return [
                REMARK_PLUGINS.find((plugin) => plugin.name === "remarkCustomCompenent") || REMARK_PLUGINS[3],
            ].filter(Boolean);
        }
        return isMobilePlatform
            ? REMARK_PLUGINS
            : [...REMARK_PLUGINS, remarkAutoLocalPaths];
    }, [disableMarkdownSyntax, isMobilePlatform]);

    const rehypePlugins = useMemo(() => {
        const sanitizeSchema = buildSanitizeSchema(
            registeredMarkdownTags.map((tag) => ({
                tagName: tag.tagName,
                attributes: tag.attributes,
            })),
        );
        return [
            rehypeRaw,
            ...(!isMobilePlatform ? [rehypeLocalFileLinks] : []),
            [rehypeSanitize, sanitizeSchema],
            ...(!disableMarkdownSyntax ? [rehypeKatex] : []),
        ];
    }, [disableMarkdownSyntax, isMobilePlatform, registeredMarkdownTags]);

    return useMemo(() => ({
        remarkPlugins,
        rehypePlugins,
        markdownComponents,
    }), [remarkPlugins, rehypePlugins, markdownComponents]);
};
