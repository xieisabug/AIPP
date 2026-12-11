import { open } from "@tauri-apps/plugin-dialog";

export function workspacePathKey(path: string): string {
    const trimmed = path.trim();
    if (/^(?:[a-z]:[\\/]|\\\\|\/\/)/i.test(trimmed)) {
        return trimmed.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
    }
    return trimmed.replace(/\/+$/, "") || trimmed;
}

export async function selectWorkspaceDirectories(title = "选择工作区目录"): Promise<string[]> {
    const selected = await open({ directory: true, multiple: true, title });
    if (!selected) return [];
    return Array.isArray(selected) ? selected : [selected];
}

export function newWorkspaceDirectories(selected: string[], existing: string[]) {
    const seen = new Set(existing.map(workspacePathKey));
    const paths: string[] = [];
    let skipped = 0;
    for (const item of selected) {
        const path = item.trim();
        if (!path) continue;
        const key = workspacePathKey(path);
        if (seen.has(key)) {
            skipped++;
        } else {
            seen.add(key);
            paths.push(path);
        }
    }
    return { paths, skipped };
}

export function workspaceAddMessage(added: number, skipped: number) {
    if (!added && skipped) return "所选目录已在工作区中";
    return "已添加 " + added + " 个目录" + (skipped ? "，" + skipped + " 个已存在" : "");
}
