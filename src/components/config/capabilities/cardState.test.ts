import { describe, expect, it } from "vitest";
import type { ScannedSkill } from "@/data/Skill";
import type { Receipt } from "../apps/AgentPluginsConfig";
import { officialIdentifiers, storeCardState, type CardStateContext } from "./cardState";
import type { StoreCard } from "./storeTypes";

const card = (over: Partial<StoreCard>): StoreCard => ({
    id: "x", kind: "app", tab: "apps", name: "X", publisher: "", description: "", icon: null, icon_dark: null, source: null,
    category: "other", featured_rank: null, published_at: null, skill_count: 0, connector_count: 1, version: null, ...over,
}) as StoreCard;
const skill = (identifier: string, source = "Agents") => ({ identifier, source_display_name: source }) as unknown as ScannedSkill;
const receipt = (name: string, repo: string, path: string) =>
    ({ preview: { key: name, name, version: "1.0.0", digest: "d", source: { repo, git_ref: "main", path } } }) as unknown as Receipt;
const ctx = (over: Partial<CardStateContext> = {}): CardStateContext => ({ servers: [], connections: [], receipts: [], skills: [], ...over });

describe("officialIdentifiers", () => {
    it("maps install dirs to agents identifiers and falls back to the id", () => {
        expect(officialIdentifiers("pdf", [{ id: "pdf", name: "PDF", description: "", dirs: [{ from: "skills/pdf", to: "pdf-tools" }] }])).toEqual(["agents:pdf-tools"]);
        expect(officialIdentifiers("pdf")).toEqual(["agents:pdf"]);
    });
});

describe("storeCardState", () => {
    it("reports installing before anything else", () => {
        expect(storeCardState(card({ id: "pdf", kind: "skill", tab: "skills" }), ctx({ installing: "pdf" }))).toEqual({ phase: "installing" });
    });

    it("official skills are installed when their dir was scanned, counting distinct assistants", () => {
        const official = [{ id: "pdf", name: "PDF", description: "", dirs: [{ from: "a", to: "pdf" }, { from: "b", to: "pdf-extra" }] }];
        const target = card({ id: "pdf", kind: "skill", tab: "skills" });
        expect(storeCardState(target, ctx({ officialSkills: official }))).toEqual({ phase: "available" });
        expect(storeCardState(target, ctx({
            officialSkills: official, skills: [skill("agents:pdf"), skill("agents:pdf-extra")],
            usage: { skills: { "agents:pdf": [1, 2], "agents:pdf-extra": [2, 3] }, servers: {} },
        }))).toEqual({ phase: "installed", inUse: 3 });
    });

    it("skill-only packs match receipts case-insensitively and count their skills' assistants", () => {
        const target = card({ kind: "pack", tab: "skills", source: { repo: "acme/kit", git_ref: "main", path: "writer" } });
        expect(storeCardState(target, ctx())).toEqual({ phase: "available" });
        expect(storeCardState(target, ctx({
            receipts: [receipt("Writer", "Acme/Kit", "writer")],
            skills: [skill("agent_plugin:writer/a", "插件 · Writer"), skill("agents:other")],
            usage: { skills: { "agent_plugin:writer/a": [4], "agents:other": [9] }, servers: {} },
        }))).toEqual({ phase: "installed", inUse: 1 });
    });

    it("offers review instead of a new connection when tools change", () => {
        const target = card({});
        const connection = { app_id: target.id, server_id: 8, status: "error", error: "服务工具已变化（新增 0、修改 2、移除 0）" };
        const connections = [connection] as CardStateContext["connections"];
        expect(storeCardState(target, ctx({ connections }))).toEqual({ phase: "update" });
        connection.error = "网络超时";
        expect(storeCardState(target, ctx({ connections }))).toEqual({ phase: "unconnected" });
    });

    it("connector packs that are installed but not connected wait for a connection", () => {
        const target = card({ kind: "pack", tab: "apps", source: { repo: "acme/kit", git_ref: "main", path: "notion" } });
        expect(storeCardState(target, ctx())).toEqual({ phase: "available" });
        expect(storeCardState(target, ctx({ receipts: [receipt("Notion", "acme/kit", "notion")] }))).toEqual({ phase: "waiting" });
    });
});
