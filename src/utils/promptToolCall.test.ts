import { describe, expect, it } from "vitest";
import { extractPromptToolParameters, findJsonObjectEnd } from "@/utils/promptToolCall";
import { useCustomTagParser } from "@/hooks/useCustomTagParser";
import { renderHook } from "@testing-library/react";

const block = (parametersPart: string) =>
    `<mcp_tool_call>\n  <server_name>操作工具</server_name>\n  <tool_name>execute_bash</tool_name>\n  ${parametersPart}\n</mcp_tool_call>`;

const parseHint = (markdown: string) => {
    const { result } = renderHook(() => useCustomTagParser());
    const output = result.current.parseCustomTags(markdown);
    const match = output.match(/<!-- MCP_TOOL_CALL:([\s\S]*) -->/);
    return match ? JSON.parse(match[1]) : null;
};

describe("extractPromptToolParameters", () => {
    it("keeps standard parameters", () => {
        expect(extractPromptToolParameters('<parameters>{"command":"ls"}</parameters>'))
            .toEqual({ ok: true, parameters: '{"command":"ls"}' });
    });

    it("recovers a complete JSON object when the closing tag is wrong", () => {
        const json = '{"command": "mkdir -p \\"/tmp/a b\\" && echo \'}\'", "description": "创建目录"}';
        expect(extractPromptToolParameters(`<parameters>${json}</atem:parameter>`))
            .toEqual({ ok: true, parameters: json });
    });

    it("reports malformed parameters", () => {
        const result = extractPromptToolParameters('<parameters>{"command": "ls"</atem:parameter>');
        expect(result.ok).toBe(false);
        expect(extractPromptToolParameters('{"command":"ls"}').ok).toBe(false);
        expect(extractPromptToolParameters('<parameters>["ls"]').ok).toBe(false);
    });

    it("finds the matching closing brace", () => {
        expect(findJsonObjectEnd('{"a":{"b":"}"}} tail')).toBe(15);
        expect(findJsonObjectEnd('{"a":1')).toBeNull();
    });
});

describe("mcp_tool_call tag handler", () => {
    it("does not rewrite literal XML tags inside a saved file argument", () => {
        const content = '<!-- sample -->' + block('<parameters>{}</parameters>') + "<fileattachment>example</fileattachment>";
        const payload = { tool_name: "write_file", parameters: JSON.stringify({ content }), call_id: 42 };
        const saved = "<!-- MCP_TOOL_CALL:" + JSON.stringify(payload) + " -->";
        const { result } = renderHook(() => useCustomTagParser());
        const output = result.current.parseCustomTags(saved + block('<parameters>{}</parameters>'));
        expect(output.startsWith(saved)).toBe(true);
        expect(output.slice(saved.length)).toContain('"tool_name":"execute_bash"');
    });

    it("uses recovered parameters instead of an empty object", () => {
        const hint = parseHint(block('<parameters>{"command":"ls"}</atem:parameter>'));
        expect(hint).toEqual({ server_name: "操作工具", tool_name: "execute_bash", parameters: '{"command":"ls"}' });
    });

    it("marks unparseable calls as failed so they cannot run with empty parameters", () => {
        const hint = parseHint(block('<parameters>{"command": "ls"</atem:parameter>'));
        expect(hint.setup_error).toMatch(/^工具调用格式错误：/);
        expect(hint.parameters).toBe('{"command": "ls"</atem:parameter>');
    });
});
