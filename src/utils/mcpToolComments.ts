// Consume a whole JSON string (including escapes) before looking for the outer
// "-->". XML, HTML and even other tool markers can be literal file contents.
// Captures: streaming suffix, payload, closing delimiter (empty while streaming).
const payload = String.raw`(?:"(?:\\[\s\S]|[^"\\])*(?:"|\\?$)|[^"])*?`;
export const mcpToolComment = new RegExp(
    String.raw`<!--\s*MCP_TOOL_CALL(_STREAMING)?\s*:(${payload})(-->)`, "g",
);
export const mcpToolCommentOrPartial = new RegExp(
    String.raw`<!--\s*MCP_TOOL_CALL(_STREAMING)?\b\s*:?(${payload})(-->|$)`, "g",
);
