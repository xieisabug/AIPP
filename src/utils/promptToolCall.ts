/**
 * 提示词模式工具调用（`<mcp_tool_call>` 内部）的参数解析。
 * 规则与后端 `src-tauri/src/mcp/detection.rs::extract_prompt_tool_parameters` 保持一致：
 * 标准写法取到 `</parameters>`；结束标签写错时，若紧跟一个完整的 JSON 对象就采用它，否则视为格式错误。
 */
export type PromptToolParameters =
    | { ok: true; parameters: string }
    | { ok: false; error: string; raw: string };

const OPEN_TAG = "<parameters>";
const CLOSE_TAG = "</parameters>";

/** 以 `{` 开头时返回与之配对的 `}` 之后的位置（考虑字符串与转义）。 */
export function findJsonObjectEnd(text: string): number | null {
    if (!text.startsWith("{")) return null;
    let depth = 0;
    let inString = false;
    let escaped = false;
    for (let i = 0; i < text.length; i++) {
        const char = text[i];
        if (inString) {
            if (escaped) escaped = false;
            else if (char === "\\") escaped = true;
            else if (char === '"') inString = false;
            continue;
        }
        if (char === '"') inString = true;
        else if (char === "{") depth += 1;
        else if (char === "}") {
            depth -= 1;
            if (depth === 0) return i + 1;
        }
    }
    return null;
}

export function extractPromptToolParameters(inner: string): PromptToolParameters {
    const start = inner.indexOf(OPEN_TAG);
    if (start === -1) {
        return { ok: false, error: "缺少 <parameters> 标签", raw: inner.trim() };
    }
    const after = inner.slice(start + OPEN_TAG.length);
    const close = after.indexOf(CLOSE_TAG);
    if (close !== -1) {
        return { ok: true, parameters: after.slice(0, close).trim() };
    }
    const candidate = after.trimStart();
    const end = findJsonObjectEnd(candidate);
    if (end !== null) {
        const json = candidate.slice(0, end);
        try {
            const value = JSON.parse(json);
            if (value && typeof value === "object" && !Array.isArray(value)) {
                return { ok: true, parameters: json };
            }
        } catch {
            // 落到格式错误
        }
    }
    return {
        ok: false,
        error: "<parameters> 缺少 </parameters> 结束标签，且其中不是完整的 JSON 对象",
        raw: after.trim(),
    };
}
