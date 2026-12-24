import { createContext, useContext, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import type { AssistantListItem } from "@/data/Assistant";
import type { SettingsNavigate } from "./AssistantCapabilityEntry";
import type { CapabilityData } from "./useCapabilityData";
import InstalledSkillGroups from "./InstalledSkillGroups";
import { sameSource, type InstalledModel } from "./installedModel";
import { displayStatus } from "../apps/appStatus";
import { officialIdentifiers } from "./cardState";
import type { StoreCard } from "./storeTypes";
import type { PluginSource } from "../apps/AgentPluginsConfig";

export interface Binding {
    skills: string[];
    server?: number;
    plugin?: string;
}

export function connectionBinding(data: CapabilityData, server?: number, source?: PluginSource | null): Binding | undefined {
    const connection = data.connections.find(c => c.server_id === server);
    const pack = data.receipts.find(r => sameSource(r.preview.source, source ?? connection?.definition.plugin_source));
    if (server !== undefined) {
        const local = data.servers.find(s => s.id === server);
        const check = data.checks.find(c => c.server_id === server);
        if (!local?.is_enabled || displayStatus(local, connection, true, check).tone !== "ok") return;
        if (pack && connection?.app_id.startsWith("agent-plugin:")) {
            return { server, plugin: pack.preview.key, skills: pack.preview.skills.map(s => s.id) };
        }
        return { server, skills: [] };
    }
    if (pack && !pack.preview.servers.length && pack.preview.skills.length) {
        return { plugin: pack.preview.key, skills: pack.preview.skills.map(s => s.id) };
    }
}

export function cardBinding(card: StoreCard, data: CapabilityData): Binding | undefined {
    if (card.kind === "skill") {
        const ids = officialIdentifiers(card.id, data.officialSkills);
        if (ids.length && ids.every(id => data.skills.some(s => s.identifier === id && s.exists !== false))) return { skills: ids };
        return;
    }
    const matches = data.connections.filter(c => c.app_id === card.id || sameSource(c.definition.plugin_source, card.source));
    if (matches.length > 1) return;
    if (!matches.length && card.tab !== "skills") return;
    return connectionBinding(data, matches[0]?.server_id, card.source);
}

export function useAssistantBindings(data: CapabilityData, targetId?: number, navigateTo?: SettingsNavigate) {
    const [assistants, setAssistants] = useState<AssistantListItem[]>([]);
    const [loadError, setLoadError] = useState("");
    const [busy, setBusy] = useState(false);
    const [pending, setPending] = useState<{ assistant: number; server: number }>();
    useEffect(() => {
        let alive = true;
        setLoadError("");
        invoke<AssistantListItem[]>("get_assistants").then(rows => {
            if (!alive || !Array.isArray(rows)) return;
            setAssistants(rows);
            if (targetId && !rows.some(row => row.id === targetId)) setLoadError("助手已不存在，请返回后重新选择");
        }).catch(e => { if (alive) { setAssistants([]); setLoadError("读取助手失败，" + String(e)); } });
        return () => { alive = false; };
    }, [data.usage, targetId]);
    const target = assistants.find(a => a.id === targetId);
    const bound = (b: Binding) => !!target && (!b.server || !!data.usage?.servers[b.server]?.includes(target.id))
        && b.skills.every(id => data.usage?.skills[id]?.includes(target.id));
    const bind = async (b: Binding) => {
        if (!target || busy || bound(b)) return;
        setBusy(true);
        try {
            if (b.plugin) {
                await invoke("set_agent_plugin_assistant", { assistantId: target.id, key: b.plugin, serverId: b.server ?? null, enabled: true });
            } else if (b.server) {
                await invoke("update_assistant_mcp_config", { assistantId: target.id, mcpServerId: b.server, isEnabled: true });
            } else {
                await invoke("bind_assistant_skills", { assistantId: target.id, identifiers: b.skills });
            }
            await data.reload();
            toast.success(`已添加到「${target.name}」`);
        } catch (e) {
            await data.reload();
            toast.error(`添加失败：${String(e)}`);
        }
        finally { setBusy(false); }
    };
    // Only the concrete connection returned by this form can be bound after OAuth.
    useEffect(() => {
        if (!pending || busy) return;
        if (pending.assistant !== targetId || loadError) { setPending(undefined); return; }
        const row = data.connections.find(c => c.server_id === pending.server);
        if (!row || !target || row.status === "connecting") return;
        const binding = connectionBinding(data, row.server_id);
        setPending(undefined);
        if (binding) void bind(binding);
        else toast.info("请先完成连接验证，再添加到助手。");
    }, [pending, data.connections, data.servers, busy, target, targetId, loadError]);
    return { target, targetId, loadError, busy, bind, bound, data, assistants, navigateTo,
        connected: (server: number) => { if (target) setPending({ assistant: target.id, server }); } };
}

export const BindingContext = createContext<ReturnType<typeof useAssistantBindings> | null>(null);

export function AddToAssistant({ binding }: { binding?: Binding }) {
    const ctx = useContext(BindingContext);
    if (!ctx?.target || !binding) return null;
    const done = ctx.bound(binding);
    return <Button type="button" size="sm" disabled={done || ctx.busy} onClick={() => void ctx.bind(binding)}>
        {done ? "已添加" : "添加到这个助手"}
    </Button>;
}

export function InstalledChoices({ model, searching, onApp, onSkill, skillsFirst }: {
    model: InstalledModel;
    onApp: (id: number) => void;
    onSkill: (id: string) => void;
    skillsFirst: boolean;
    searching: boolean;
}) {
    const ctx = useContext(BindingContext);
    if (!ctx?.target) return null;
    const apps = model.apps.length > 0 && <details className="rounded-lg border px-4 py-3">
        <summary className="cursor-pointer font-medium">已安装的应用与工具（{model.apps.length}）</summary>
        <ul className="mt-2 divide-y">
            {model.apps.map(row => {
                const binding = connectionBinding(ctx.data, row.serverId);
                return <li className="flex items-center justify-between gap-3 py-2" key={row.key}>
                    <button className="min-w-0 truncate text-left hover:underline" onClick={() => onApp(row.serverId)}>
                        {row.name}
                    </button>
                    {binding ? <AddToAssistant binding={binding} /> :
                        <Button size="sm" variant="outline" onClick={() => onApp(row.serverId)}>{row.status.label}</Button>}
                </li>;
            })}
        </ul>
    </details>;
    const skills = model.skills.length > 0 && <details className="rounded-lg border px-4 py-3">
        <summary className="cursor-pointer font-medium">已安装的技能（{model.skills.length}）</summary>
        <div className="mt-3">
            <InstalledSkillGroups skills={model.skills} searching={searching}>
                {row => <li className="flex items-center justify-between gap-3 px-4 py-2" key={row.identifier}>
                    <button className="min-w-0 truncate text-left hover:underline" onClick={() => onSkill(row.identifier)}>
                        {row.name}
                    </button>
                    <AddToAssistant binding={{ skills: [row.identifier] }} />
                </li>}
            </InstalledSkillGroups>
        </div>
    </details>;
    if (!apps && !skills) return null;
    return <div className="space-y-2 text-sm">{skillsFirst ? <>{skills}{apps}</> : <>{apps}{skills}</>}</div>;
}

export function AssistantLink({ id, name }: { id: number; name: string }) {
    const ctx = useContext(BindingContext);
    if (!ctx?.navigateTo) return <span className="min-w-0 flex-1 truncate">{name}</span>;
    return <button type="button" className="min-w-0 flex-1 truncate text-left hover:underline" title={`在助手页打开「${name}」`}
        onClick={() => ctx.navigateTo?.("assistant-config", String(id))}>{name}</button>;
}

export function Impact({ servers = [], skills = [] }: { servers?: number[]; skills?: string[] }) {
    const ctx = useContext(BindingContext);
    if (!ctx?.data.usage) return null;
    const { usage } = ctx.data;
    const ids = new Set([...servers.flatMap(id => usage.servers[id] ?? []), ...skills.flatMap(id => usage.skills[id] ?? [])]);
    if (!ids.size) return null;
    return <span className="mt-2 block">受影响的助手包括{[...ids].map(id =>
        ctx.assistants.find(a => a.id === id)?.name ?? `助手 #${id}`).join("、")}。</span>;
}
