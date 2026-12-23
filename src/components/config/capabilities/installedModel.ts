import { installedSkillSource } from "./catalogFallbacks";
import { connectionNames } from "../apps/connectionNames";
import type { AppConnection } from "@/data/ConnectedApp";
import type { MCPServer } from "@/data/MCP";
import type { ScannedSkill } from "@/data/Skill";
import type { PluginCatalog, PluginSource, Receipt } from "../apps/AgentPluginsConfig";
import type { OfficialIcon } from "../apps/AppIcon";
import { displayStatus, type DisplayStatus } from "../apps/appStatus";
import type { ConnectionCheck } from "../apps/connectionManagement";
import { findOfficeToolGroup } from "../officeToolGroup";

/** `get_capability_usage`：显式启用每个技能 / MCP 服务器的助手 id（服务器 id 序列化成字符串键）。 */
export interface CapabilityUsage {
    skills: Record<string, number[]>;
    servers: Record<string, number[]>;
}

export interface InstalledIcon { icon?: string | null; builtinCommand?: string; official?: OfficialIcon }

export interface InstalledAppRow extends InstalledIcon {
    key: string;
    serverId: number;
    name: string;
    description: string;
    /** 「内置」「自定义」「来自 包名」；从目录装的应用为 null。 */
    badge: string | null;
    status: DisplayStatus;
    inUse: number;
    /** 第二行：「可用 · 2 个助手在用」。 */
    summary: string;
    connection?: AppConnection;
}

export interface InstalledSkillRow extends InstalledIcon, Pick<ScannedSkill, "source_type" | "source_display_name"> {
    catalogId?: string;
    identifier: string;
    name: string;
    description: string;
    inUse: number;
}

export type NeedItem = InstalledIcon & {
    key: string;
    name: string;
    /** 「需要重新登录」「有更新 · v1.0 → v1.1」。 */
    label: string;
    action: string;
} & ({ kind: "connection"; serverId: number } | { kind: "update"; source: PluginSource });

export interface InstalledInput {
    servers: MCPServer[];
    connections: AppConnection[];
    checks?: ConnectionCheck[];
    receipts: Receipt[];
    /** 已安装能力包所在仓库的最新目录（带 version / digest）。 */
    catalogs: PluginCatalog[];
    skills: ScannedSkill[];
    usage?: CapabilityUsage;
    /** 此设备能否执行该服务器；移动端以外恒为 true。 */
    supported?: (server: MCPServer) => boolean;
}

export interface InstalledModel { needs: NeedItem[]; apps: InstalledAppRow[]; skills: InstalledSkillRow[] }

export const sameSource = (a?: PluginSource | null, b?: PluginSource | null) =>
    !!a && !!b && a.repo.toLowerCase() === b.repo.toLowerCase() && a.git_ref === b.git_ref && a.path === b.path;

const tag = (version?: string | null) => (version ? `v${version.replace(/^v/i, "")}` : "");

/** 回执 digest 和目录最新 digest 不同即有更新；目录没有 digest（旧版 helper）时不判断。 */
export function packUpdateLabel(receipt: Receipt, catalogs: PluginCatalog[]): string | null {
    const entry = catalogs.flatMap((catalog) => catalog.entries ?? []).find((e) => sameSource(e.source, receipt.preview.source));
    if (!entry?.digest || entry.digest === receipt.preview.digest) return null;
    const from = tag(receipt.preview.version), to = tag(entry.version);
    if (!from && !to) return "有更新";
    if (!to || from === to) return `有更新 · ${from}（内容有变化）`;
    return from ? `有更新 · ${from} → ${to}` : `有更新 · ${to}`;
}

const CONNECT_LABELS = new Set(["等待授权", "需要重新登录"]);

export function buildInstalledModel(input: InstalledInput): InstalledModel {
    const { servers, connections, checks = [], receipts, catalogs, skills, usage, supported = () => true } = input;
    const entries = catalogs.flatMap((catalog) => catalog.entries ?? []);
    const officialOf = (source?: PluginSource | null): OfficialIcon | undefined => entries.find((e) => sameSource(e.source, source));
    const packOf = (source?: PluginSource | null) => receipts.find((r) => sameSource(r.preview.source, source));
    const office = findOfficeToolGroup(servers);
    const names = connectionNames(connections);

    const apps = servers
        .filter((server) => server.id !== office?.office.id)
        .map((server, index) => {
            const connection = connections.find((c) => c.server_id === server.id);
            const source = connection?.definition.plugin_source;
            const status = displayStatus(server, connection, supported(server), checks.find((c) => c.server_id === server.id));
            const ids = new Set([server.id, ...(server.id === office?.operation.id ? [office.office.id] : [])]
                .flatMap((id) => usage?.servers[String(id)] ?? []));
            const pack = packOf(source);
            const badge = server.is_builtin ? "内置" : !connection ? "自定义" : pack ? `来自 ${pack.preview.name}` : null;
            const inUse = ids.size;
            const row: InstalledAppRow = {
                key: `server:${server.id}`, serverId: server.id, name: names.get(server.id) ?? server.name, description: server.description ?? "",
                icon: connection?.definition.icon, builtinCommand: server.is_builtin ? server.command ?? undefined : undefined,
                official: officialOf(source), badge, status, inUse, connection,
                summary: status.attention ? status.label : `${status.label} · ${inUse > 0 ? `${inUse} 个助手在用` : "还没有助手在用"}`,
            };
            return { row, index };
        })
        .sort((a, b) => Number(b.row.status.attention) - Number(a.row.status.attention) || a.index - b.index)
        .map(({ row }) => row);

    const needs: NeedItem[] = [
        ...apps.filter((app) => app.status.attention).map((app): NeedItem => ({
            kind: "connection", key: app.key, serverId: app.serverId, name: app.name, label: app.status.label,
            action: CONNECT_LABELS.has(app.status.label) ? "连接" : "查看",
            icon: app.icon, builtinCommand: app.builtinCommand, official: app.official,
        })),
        ...receipts.flatMap((receipt): NeedItem[] => {
            const label = packUpdateLabel(receipt, catalogs);
            return label ? [{
                kind: "update", key: `pack:${receipt.preview.key}`, source: receipt.preview.source, name: receipt.preview.name,
                label, action: "更新", icon: receipt.preview.icon, official: officialOf(receipt.preview.source),
            }] : [];
        }),
    ];

    const skillRows = skills.map((skill): InstalledSkillRow => {
        const { preview, catalogId } = installedSkillSource(skill.identifier, receipts);
        return {
            catalogId, icon: preview?.icon, official: officialOf(preview?.source),
            identifier: skill.identifier,
            name: skill.display_name,
            description: skill.metadata.description ?? "",
            source_type: skill.source_type,
            source_display_name: skill.source_display_name,
            inUse: usage?.skills[skill.identifier]?.length ?? 0,
        };
    });

    return { needs, apps, skills: skillRows };
}
