type PluginThemeMode = 'light' | 'dark' | 'both';

export interface StoredPluginThemeDefinition {
    mode?: PluginThemeMode;
    variables?: Record<string, string>;
    extraCss?: string;
    windowCss?: Record<string, string>;
}

export function normalizeWindowLabel(rawWindowLabel: string): string {
    return String(rawWindowLabel || '')
        .trim()
        .toLowerCase()
        .replace(/[^a-z0-9_-]+/g, '-')
        .replace(/-{2,}/g, '-')
        .replace(/^[-_]+|[-_]+$/g, '');
}

export function buildPluginThemeCss(id: string, theme: StoredPluginThemeDefinition, activeWindow?: string) {
    const declarations: string[] = [];
    for (const [key, raw] of Object.entries(theme.variables ?? {})) {
        const name = key.trim();
        const value = String(raw ?? "").trim();
        if (name && value) declarations.push('    ' + (name.startsWith("--") ? name : "--" + name) + ": " + value + ";");
    }
    if (!declarations.length) return "";
    const root = ".theme-" + id;
    const selector = theme.mode === "dark" ? root + ".dark" : theme.mode === "both" ? root : root + ":not(.dark)";
    const rules = [selector + " {\n" + declarations.join("\n") + "\n}"];
    if (typeof theme.extraCss === "string" && theme.extraCss.trim()) {
        rules.push(theme.extraCss.trim().replace(/:scope/g, selector));
    }
    const active = normalizeWindowLabel(activeWindow ?? "");
    for (const [label, raw] of Object.entries(theme.windowCss ?? {})) {
        const windowName = normalizeWindowLabel(label);
        if (!windowName || (active && active !== windowName)) continue;
        if (typeof raw !== "string" || !raw.trim()) continue;
        const css = raw.trim();
        const scope = selector + ".aipp-window-" + windowName;
        rules.push(css.includes(":scope") ? css.replace(/:scope/g, scope) : scope + " " + css);
    }
    return rules.join("\n");
}
