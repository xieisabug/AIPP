import { useCallback } from 'react';
import { extractPromptToolParameters } from '@/utils/promptToolCall';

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

export const useCustomTagParser = () => {
    const parseCustomTags = useCallback((markdown: string) => {
        let result = markdown;

        Object.keys(ALL_CUSTOM_TAGS).forEach((tag) => {
            const completeRegex = new RegExp(
                `<${tag}([^>]*)>([\\s\\S]*?)<\\/${tag}>`,
                'g',
            );
            let match;
            while ((match = completeRegex.exec(markdown)) !== null) {
                const replacement = ALL_CUSTOM_TAGS[tag](match);
                result = result.replace(match[0], replacement);
            }
        });

        return result;
    }, []);

    return { parseCustomTags };
};