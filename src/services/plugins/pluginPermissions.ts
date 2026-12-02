/** Hooks are always granted by exact name. Other SDK permissions allow namespace wildcards. */
export function hasPluginPermission(permissions: readonly string[] | undefined, name: string): boolean {
    const required = name.trim().toLowerCase();
    return (permissions ?? []).some(value => {
        const granted = value.trim().toLowerCase();
        if (granted === required) return true;
        if (required.startsWith("hook.")) return false;
        return granted === "*" || (granted.endsWith(".*") && required.startsWith(granted.slice(0, -1)));
    });
}
