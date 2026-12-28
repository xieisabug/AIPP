import { it, expect } from "vitest";
import { buildPluginThemeCss } from "./pluginThemeCss";

it("should agree on selectors while restricting preloaded styles to the current window", () => {
    const theme = { variables: { primary: "0 0% 10%" }, mode: "dark" as const,
        extraCss: ":scope .item { color: red }",
        windowCss: { "Chat UI": ":scope .list { color: blue }", ask: ".row { color: green }" } };
    const css = buildPluginThemeCss("test", theme, "chat-ui");
    expect(css).toContain(".theme-test.dark.aipp-window-chat-ui .list");
    expect(css).toContain(".theme-test.dark .item");
    expect(css).toContain("--primary: 0 0% 10%");
    expect(css).not.toContain("aipp-window-ask");
    expect(buildPluginThemeCss("test", theme)).toContain(".theme-test.dark.aipp-window-ask .row");
});
