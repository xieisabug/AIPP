import catalog from "./catalogFallbacks.json";
import type { Receipt } from "../apps/AgentPluginsConfig";
import type { StoreCard } from "./storeTypes";

type Fallback = Pick<StoreCard, "examples" | "skill_contents"> & { icon: string; repo?: string };

// 只用于旧目录的展示。安装内容、版本及权限仍由服务端和本机回执决定。
const entries = new Map<string, Fallback>(Object.entries(catalog));
const skillIds = new Map<string, string>();
for (const [id, entry] of entries) {
    if (!entry.repo) continue;
    skillIds.set("agents:" + id, id);
    for (const dir of Object.keys(entry.skill_contents ?? {})) skillIds.set("agents:" + dir, id);
}

export function catalogFallback(id?: string) {
    return id ? entries.get(id) : undefined;
}

export function installedSkillSource(identifier: string, receipts: Receipt[] = []) {
    const preview = receipts.find(r => r.preview.skills?.some(skill => skill.id === identifier))?.preview;
    return { preview, catalogId: preview?.source.path ?? skillIds.get(identifier) };
}
