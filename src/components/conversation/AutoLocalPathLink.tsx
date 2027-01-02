import React, { useContext } from "react";
import { encodeLocalFileHref } from "@/react-markdown/localFileLink";
import { useLocalPathStatus } from "@/services/localPathInspector";
import { InsideLinkContext, MarkdownLink } from "./MarkdownLink";

export interface AutoLocalPathLinkProps {
    path: string;
    isRelative?: boolean;
    conversationId?: number;
    isStreaming?: boolean;
    variant: "inline-code" | "text";
    className?: string;
    rawTitle?: string;
    children: React.ReactNode;
}

/**
 * 将聊天正文或行内代码中的本地路径在确认存在后渲染为可点击的 `MarkdownLink`。
 * 未确认存在、流式输出中或已处于链接内部时，原样回退为 `<code>` 或普通文本。
 */
export function AutoLocalPathLink({
    path,
    isRelative = false,
    conversationId,
    isStreaming = false,
    variant,
    className,
    rawTitle,
    children,
}: AutoLocalPathLinkProps) {
    const insideLink = useContext(InsideLinkContext);
    const enabled = !insideLink && !isStreaming && (!isRelative || conversationId !== undefined);
    const status = useLocalPathStatus(path, conversationId, enabled);

    if (status === "file" || status === "directory") {
        const href = encodeLocalFileHref(path);
        return (
            <MarkdownLink
                href={href}
                conversationId={conversationId}
                resolvedKind={status}
                title={rawTitle ?? path}
                className={variant === "inline-code" ? "font-mono text-[0.9em]" : undefined}
            >
                {children}
            </MarkdownLink>
        );
    }

    if (variant === "inline-code") {
        return (
            <code className={className} style={{ overflow: "auto" }}>
                {children}
            </code>
        );
    }

    return <>{children}</>;
}
