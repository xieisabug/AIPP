import { useCallback } from 'react';
import { extractPromptToolParameters } from '@/utils/promptToolCall';
import { mcpToolCommentOrPartial } from '@/utils/mcpToolComments';

interface CustomTagHandlers {
    [key: string]: (match: RegExpExecArray) => string;
}

const STANDARD_CUSTOM_TAGS: CustomTagHandlers = {
    fileattachment: (match: RegExpExecArray) =>
        `\n<fileattachment ${match[1]}></fileattachment>\n`,
    bangwebtomarkdown: (match: RegExpExecArray) =>
        `\n<bangwebtomarkdown ${match[1]}></bangwebtomarkdown>\n`,
    bangweb: (match: RegExpExecArray) => `\n<bangweb ${match[1]}></bangweb>\n`,
    // 选区原文只给模型看，气泡只显示卡片
    officeselection: (match: RegExpExecArray) =>
        `\n<officeselection ${match[1]}></officeselection>\n`,
    messageselection: (match: RegExpExecArray) =>
        `\n<messageselection ${match[1]}></messageselection>\n`,
};

const MCP_TOOL_CALL_HANDLER = (match: RegExpExecArray) => {
    const content = match[2] || '';
    const serverMatch = content.match(/<server_name>([^<]*)<\/server_name>/);
    const toolMatch = content.match(/<tool_name>([^<]*)<\/tool_name>/);
    const serverName = serverMatch ? serverMatch[1].trim() : '';
    const toolName = toolMatch ? toolMatch[1].trim() : '';
    const parsed = extractPromptToolParameters(content);
    const formatError = !serverName
        ? '缺少 <server_name>…</server_name>'
        : !toolName
            ? '缺少 <tool_name>…</tool_name>'
            : parsed.ok ? null : parsed.error;

    // 格式错误时标记为失败，界面不会再给出用空参数执行的按钮。
    const payload = formatError
        ? {
            server_name: serverName,
            tool_name: toolName,
            parameters: parsed.ok ? parsed.parameters : parsed.raw,
            setup_error: `工具调用格式错误：${formatError}`,
        }
        : { server_name: serverName, tool_name: toolName, parameters: parsed.ok ? parsed.parameters : '' };

    return `\n<!-- MCP_TOOL_CALL:${JSON.stringify(payload)} -->\n`;
};

const ALL_CUSTOM_TAGS: CustomTagHandlers = {
    ...STANDARD_CUSTOM_TAGS,
    mcp_tool_call: MCP_TOOL_CALL_HANDLER,
};

const tagPatterns = Object.entries(ALL_CUSTOM_TAGS).map(([tag, handler]) => ({
    pattern: new RegExp(`<${tag}([^>]*)>([\\s\\S]*?)<\\/${tag}>`, 'g'),
    handler,
}));

function parseTextTags(text: string): string {
    let result = text;
    for (const { pattern, handler } of tagPatterns) {
        for (const match of text.matchAll(pattern)) {
            result = result.replace(match[0], () => handler(match));
        }
    }
    return result;
}

export const useCustomTagParser = () => {
    const parseCustomTags = useCallback((markdown: string) => {
        // XML in a saved or streaming tool argument is file content, not UI markup.
        let cursor = 0;
        let result = "";
        for (const marker of markdown.matchAll(mcpToolCommentOrPartial)) {
            result += parseTextTags(markdown.slice(cursor, marker.index)) + marker[0];
            cursor = marker.index + marker[0].length;
        }
        return result + parseTextTags(markdown.slice(cursor));
    }, []);

    return { parseCustomTags };
};
