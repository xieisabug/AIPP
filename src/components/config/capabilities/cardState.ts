import type { AppConnection } from "@/data/ConnectedApp";
import type { MCPServer } from "@/data/MCP";
import type { ScannedSkill } from "@/data/Skill";
import type { Receipt } from "../apps/AgentPluginsConfig";
import { displayStatus } from "../apps/appStatus";
import type { ConnectionCheck } from "../apps/connectionManagement";
import type { CardState } from "./CapabilityCard";
import { sameSource, type CapabilityUsage } from "./installedModel";
import type { StoreCard } from "./storeTypes";

/** `fetch_official_skills` 的条目：安装用 source + dirs。 */
export interface OfficialSkill {
    id: string;
    name: string;
    description: string;
    version?: string | null;
    source?: { type?: string; repo?: string | null; url?: string | null } | null;
    source_url?: string | null;
    dirs?: { from: string; to: string }[] | null;
}

/** 官方技能装到 `~/.agents/skills/<to>`，扫描出来的 identifier 是 `agents:<to>`；目录还没取到时按 id 猜。 */
export function officialIdentifiers(id: string, official?: OfficialSkill[]): string[] {
    const dirs = official?.find((skill) => skill.id === id)?.dirs;
    return dirs?.length ? dirs.map((dir) => `agents:${dir.to}`) : [`agents:${id}`];
}

/** 能力包带来的技能：来源名是「插件 · 包名」。 */
export const packSkillsOf = (receipt: Receipt, skills: ScannedSkill[]) =>
    skills.filter((skill) => skill.source_display_name === `插件 · ${receipt.preview.name}`);

const countAssistants = (lists: (number[] | undefined)[]) => new Set(lists.flatMap((list) => list ?? [])).size;

export interface CardStateContext {
    servers: MCPServer[];
    connections: AppConnection[];
    checks?: ConnectionCheck[];
    receipts: Receipt[];
    skills: ScannedSkill[];
    usage?: CapabilityUsage;
    officialSkills?: OfficialSkill[];
    /** 正在安装的卡片 id。 */
    installing?: string | null;
}

/** 发现页卡片在本机的状态（设计稿 §4.3）。 */
export function storeCardState(card: StoreCard, ctx: CardStateContext): CardState {
    if (ctx.installing === card.id) return { phase: "installing" };
    if (card.kind === "skill") {
        const installed = officialIdentifiers(card.id, ctx.officialSkills)
            .filter((identifier) => ctx.skills.some((skill) => skill.identifier === identifier));
        return installed.length
            ? { phase: "installed", inUse: countAssistants(installed.map((identifier) => ctx.usage?.skills[identifier])) }
            : { phase: "available" };
    }
    const receipt = card.source ? ctx.receipts.find((item) => sameSource(item.preview.source, card.source)) : undefined;
    if (card.tab === "skills") {
        if (!receipt) return { phase: "available" };
        return { phase: "installed", inUse: countAssistants(packSkillsOf(receipt, ctx.skills).map((skill) => ctx.usage?.skills[skill.identifier])) };
    }
    const connections = ctx.connections.filter((connection) =>
        (card.kind === "app" && connection.app_id === card.id) || sameSource(connection.definition.plugin_source, card.source));
    if (!connections.length) return { phase: receipt ? "waiting" : "available" };
    const working: number[] = [];
    let hasToolUpdate = false;
    for (const connection of connections) {
        const id = connection.server_id;
        const server = ctx.servers.find((item) => item.id === id);
        const check = ctx.checks?.find((item) => item.server_id === id);
        const { tone } = displayStatus(server, connection, true, check);
        if (tone === "ok") working.push(id);
        if (tone === "update") hasToolUpdate = true;
    }
    if (!working.length) return { phase: hasToolUpdate ? "update" : "unconnected" };
    return { phase: "connected", inUse: countAssistants(working.map((id) => ctx.usage?.servers[String(id)])) };
}
