import { describe, expect, it } from "vitest";
import type { AppConnection } from "@/data/ConnectedApp";
import type { MCPServer } from "@/data/MCP";
import type { ScannedSkill } from "@/data/Skill";
import type { PluginCatalog, Receipt } from "../apps/AgentPluginsConfig";
import { buildInstalledModel, packUpdateLabel } from "./installedModel";

const notion = { repo: "openai/plugins", git_ref: "main", path: "plugins/notion" };
const server = (id: number, name: string, extra: Partial<MCPServer> = {}) =>
    ({ id, name, description: "", command: "", is_enabled: true, is_builtin: false, ...extra }) as unknown as MCPServer;
const connection = (server_id: number, status: string) =>
    ({ server_id, app_id: "notion", status, credential_on_device: true, definition: { plugin_source: notion, icon: null } }) as unknown as AppConnection;
const receipt = (version: string, digest: string) =>
    ({ preview: { key: "k-notion", source: notion, name: "Notion", version, digest, icon: null }, installed_at: "" }) as unknown as Receipt;
const catalog = (version?: string, digest?: string): PluginCatalog =>
    ({ revision: "r", entries: [{ name: "Notion", description: "", category: "", source: { ...notion, repo: "OpenAI/plugins" }, version, digest }] });
const skill = (identifier: string, source_type: string, source_display_name: string) =>
    ({ identifier, source_type, source_display_name, display_name: identifier, metadata: { description: "说明" } }) as unknown as ScannedSkill;

describe("packUpdateLabel", () => {
    it("compares digests and shows versions", () => {
        expect(packUpdateLabel(receipt("1.0.0", "a"), [catalog("1.1.0", "b")])).toBe("有更新 · v1.0.0 → v1.1.0");
        expect(packUpdateLabel(receipt("1.0.0", "a"), [catalog("1.0.0", "b")])).toBe("有更新 · v1.0.0（内容有变化）");
    });
    it("is silent when current or when the catalog has no digest", () => {
        expect(packUpdateLabel(receipt("1.0.0", "a"), [catalog("1.1.0", "a")])).toBeNull();
        expect(packUpdateLabel(receipt("1.0.0", "a"), [catalog()])).toBeNull();
        expect(packUpdateLabel(receipt("1.0.0", "a"), [])).toBeNull();
    });
});

describe("buildInstalledModel", () => {
    const model = buildInstalledModel({
        servers: [server(1, "搜索", { is_builtin: true }), server(2, "自建"), server(3, "Notion")],
        connections: [connection(3, "auth_required")],
        receipts: [receipt("1.0.0", "a")],
        catalogs: [catalog("1.1.0", "b")],
        skills: [skill("agent_plugin:notion/search", "agent_plugin", "插件 · Notion"), skill("agents:mine", "agents", "本地")],
        usage: { skills: { "agents:mine": [1, 2] }, servers: { "1": [1, 2], "3": [4] } },
    });

    it("uses the same readable names for installed rows and attention items, leaving custom names intact", () => {
        const input = [connection(12, "auth_required"), connection(5, "available")];
        const result = buildInstalledModel({
            servers: [server(12, "Notion · 85c403f1"), server(5, "Notion · aabbccdd"), server(9, "本地 · deadbeef")],
            connections: input.map(c => ({ ...c, label: "Notion", definition: { ...c.definition, name: "Notion" } })),
            receipts: [], catalogs: [], skills: [],
        });
        expect(result.apps.map(row => row.name)).toEqual(["Notion · 连接 2", "Notion · 连接 1", "本地 · deadbeef"]);
        expect(result.needs[0].name).toBe("Notion · 连接 2");
    });

    it("lists connection problems and pack updates as needs", () => {
        expect(model.needs.map((n) => [n.kind, n.name, n.label, n.action])).toEqual([
            ["connection", "Notion", "需要重新登录", "连接"],
            ["update", "Notion", "有更新 · v1.0.0 → v1.1.0", "更新"],
        ]);
    });

    it("puts problems first and labels the source of each app", () => {
        expect(model.apps.map((a) => [a.name, a.badge, a.summary])).toEqual([
            ["Notion", "来自 Notion", "需要重新登录"],
            ["搜索", "内置", "已启用 · 2 个助手在用"],
            ["自建", "自定义", "已启用 · 还没有助手在用"],
        ]);
        expect(model.apps[0].official).toBeDefined();
    });

    it("preserves raw skill sources and counts assistants", () => {
        expect(model.skills.map((s) => [s.identifier, s.source_display_name, s.inUse])).toEqual([
            ["agent_plugin:notion/search", "插件 · Notion", 0],
            ["agents:mine", "本地", 2],
        ]);
    });
});
