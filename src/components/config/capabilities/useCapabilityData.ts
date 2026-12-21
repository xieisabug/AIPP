import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { AppConnection } from "@/data/ConnectedApp";
import type { MCPServer } from "@/data/MCP";
import type { ScannedSkill } from "@/data/Skill";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import type { PluginCatalog, Receipt } from "../apps/AgentPluginsConfig";
import type { ConnectionCheck } from "../apps/connectionManagement";
import type { OfficialSkill } from "./cardState";
import type { CapabilityUsage } from "./installedModel";

/**
 * 能力页的本机数据：连接、能力包回执、技能和在用统计，变化时自动刷新；
 * 另外按仓库取能力包最新目录（判断「有更新」、显示官方图标）和官方技能列表（判断技能卡是否已安装）。
 */
export function useCapabilityData(skillsAvailable: boolean) {
    const [servers, setServers] = useState<MCPServer[]>([]);
    const [connections, setConnections] = useState<AppConnection[]>([]);
    const [checks, setChecks] = useState<ConnectionCheck[]>([]);
    const [receipts, setReceipts] = useState<Receipt[]>([]);
    const [usage, setUsage] = useState<CapabilityUsage>();
    const [skills, setSkills] = useState<ScannedSkill[]>([]);
    const [catalogMap, setCatalogMap] = useState<Record<string, PluginCatalog>>({});
    const [officialSkills, setOfficialSkills] = useState<OfficialSkill[]>();
    const [loading, setLoading] = useState(true);
    const [error, setError] = useState("");

    const refresh = useCallback(async (isCurrent: () => boolean = () => true) => {
        const [nextServers, nextConnections, nextChecks, nextReceipts, nextUsage, nextSkills] = await Promise.all([
            invoke<MCPServer[]>("get_mcp_servers"),
            invoke<AppConnection[]>("list_app_connections"),
            invoke<ConnectionCheck[]>("list_connection_checks"),
            invoke<Receipt[]>("list_agent_plugins"),
            invoke<CapabilityUsage>("get_capability_usage"),
            // list_skills 不发 skills-registry-changed；用 scan_skills 会和下面的事件监听互相触发。
            skillsAvailable ? invoke<ScannedSkill[]>("list_skills") : Promise.resolve<ScannedSkill[]>([]),
        ]);
        if (!isCurrent()) return;
        setServers(nextServers); setConnections(nextConnections); setChecks(nextChecks);
        setReceipts(nextReceipts); setUsage(nextUsage); setSkills(nextSkills);
        setError(""); setLoading(false);
    }, [skillsAvailable]);
    useDataRefresh({
        events: ["mcp_state_changed", "skills-registry-changed"], initial: true, refresh,
        onError: (e) => { setLoading(false); setError(String(e)); },
    });
    const reload = useCallback(async () => {
        try { await refresh(); } catch (e) { setError(String(e)); }
    }, [refresh]);

    // 已安装能力包和能力包连接所在的仓库；只在仓库集合变化时重新取目录。
    const repositories = new Map<string, { repo: string; gitRef: string }>();
    for (const source of [...receipts.map((receipt) => receipt.preview.source), ...connections.flatMap((c) => c.definition.plugin_source ? [c.definition.plugin_source] : [])]) {
        repositories.set(JSON.stringify([source.repo.toLowerCase(), source.git_ref]), { repo: source.repo, gitRef: source.git_ref });
    }
    const repositoryKey = JSON.stringify([...repositories.entries()].sort(([a], [b]) => a.localeCompare(b)));
    useEffect(() => {
        let active = true;
        const entries: [string, { repo: string; gitRef: string }][] = JSON.parse(repositoryKey);
        for (const [key, args] of entries) {
            const save = (catalog: PluginCatalog) => { if (active) setCatalogMap((old) => ({ ...old, [key]: catalog })); };
            void (async () => {
                // 先用缓存显示，再取最新目录：「有更新」要和最新的 digest 比。
                const cached = await invoke<{ catalog: PluginCatalog; fetched_at: string } | null>("get_cached_agent_plugin_catalog", args);
                if (cached?.catalog) save(cached.catalog);
                if (!active) return;
                save(await invoke<PluginCatalog>("fetch_agent_plugin_catalog", args));
            })().catch((e) => console.warn("读取能力包目录失败", e));
        }
        return () => { active = false; };
    }, [repositoryKey]);

    useEffect(() => {
        if (!skillsAvailable) return;
        let active = true;
        invoke<OfficialSkill[]>("fetch_official_skills", { useProxy: false })
            .then((items) => { if (active) setOfficialSkills(items); })
            .catch((e) => console.warn("读取官方技能目录失败", e));
        return () => { active = false; };
    }, [skillsAvailable]);

    const catalogs = useMemo(() => Object.values(catalogMap), [catalogMap]);
    return { servers, connections, checks, receipts, usage, skills, catalogs, officialSkills, loading, error, reload };
}

export type CapabilityData = ReturnType<typeof useCapabilityData>;
