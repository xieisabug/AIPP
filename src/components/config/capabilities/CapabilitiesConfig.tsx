import { InstalledChoices, BindingContext, cardBinding, useAssistantBindings } from "./assistantBindings";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { MoreHorizontal, Search } from "lucide-react";
import { toast } from "sonner";
import type { AppDefinition } from "@/data/ConnectedApp";
import type { MCPServerRequest, MCPServerTool } from "@/data/MCP";
import { getQuickStartTemplates } from "@/data/MCPTemplates";
import { skillSourceLabel, type OfficialSkill, type ScannedSkill } from "@/data/Skill";
import { ConfigSheetBody } from "@/components/common/ConfigSaveFooter";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import { useFeatureAvailableOnPlatform, visibleSearchTools } from "@/lib/mobileUnsupported";
import { cn } from "@/utils/utils";
import MCPServerDialog from "../MCPServerDialog";
import JSONImportDialog from "../JSONImportDialog";
import SkillInstallGuideDialog from "../SkillInstallGuideDialog";
import AgentPluginsConfig, { type PluginCatalog, type PluginSource } from "../apps/AgentPluginsConfig";
import { sourceMatches, type Selection } from "../apps/AppDetailSheet";
import { importDisabled } from "../apps/connectionManagement";
import { appendOfficeEditTool, findOfficeToolGroup } from "../officeToolGroup";
import AppCapabilityDetail from "./AppCapabilityDetail";
import CapabilityInstalledView from "./CapabilityInstalledView";
import CapabilityStoreHome from "./CapabilityStoreHome";
import SkillDetail from "./SkillDetail";
import StoreSearchResults from "./StoreSearchResults";
import { parseCapabilityRoute, type CapabilityRoute, type CapabilityView } from "./capabilityNav";
import { officialIdentifiers, storeCardState } from "./cardState";
import { buildInstalledModel, type InstalledModel, type NeedItem } from "./installedModel";
import type { StoreCard, StoreTab } from "./storeTypes";
import { useCapabilityData } from "./useCapabilityData";

interface CapabilitiesConfigProps {
    navigateTo?: (menu: string, subNav?: string) => void;
    subNav?: string;
    onSubNavConsumed?: () => void;
}

/** 详情：应用 / 能力包 / 自定义连接走应用详情，技能走技能详情。card 是从「发现」点进来时的目录卡片。 */
type Detail =
    | { kind: "app"; selection: Selection; card?: StoreCard }
    | { kind: "skill"; identifier?: string; card?: StoreCard };

type Dialog = "mcp" | "json" | "skill" | "plugins" | null;

const VIEWS: { id: CapabilityView; name: string }[] = [{ id: "discover", name: "发现" }, { id: "installed", name: "已安装" }];

const matches = (query: string, ...texts: (string | undefined | null)[]) => texts.join(" ").toLowerCase().includes(query);

/** 桌面端「能力」页（需求 306 P1）：发现 / 已安装两个视图，点开都是同一个详情。 */
export default function CapabilitiesConfig({ navigateTo, subNav, onSubNavConsumed }: CapabilitiesConfigProps) {
    const skillsAvailable = useFeatureAvailableOnPlatform("skills_manager");
    const tabs = useMemo<StoreTab[]>(() => skillsAvailable ? ["apps", "skills"] : ["apps"], [skillsAvailable]);
    const [route, setRoute] = useState<CapabilityRoute>(() => parseCapabilityRoute(subNav));
    const [detail, setDetail] = useState<Detail>();
    const [query, setQuery] = useState("");
    const [apps, setApps] = useState<AppDefinition[]>([]);
    const [tools, setTools] = useState<Map<number, MCPServerTool[]>>(new Map());
    const [installing, setInstalling] = useState<string | null>(null);
    const [skillSource, setSkillSource] = useState<{ card: StoreCard; entry: OfficialSkill }>();
    const [dialog, setDialog] = useState<Dialog>(null);
    /** 「⋯」菜单里选了 MCP 模板时预填的配置；直接添加自定义连接时为空。 */
    const [mcpTemplate, setMcpTemplate] = useState<Partial<MCPServerRequest>>();
    const [pluginSource, setPluginSource] = useState<PluginSource>();
    const scroll = useRef<HTMLDivElement>(null);
    const listScroll = useRef(0);
    const detailRequest = useRef(0);
    const data = useCapabilityData(skillsAvailable);
    const match = /^assistant-(\d+)$/.exec(route.anchor ?? "");
    const targetId = match ? Number(match[1]) : undefined;
    const bindings = useAssistantBindings(data, targetId, navigateTo);

    useEffect(() => {
        if (subNav === undefined) return;
        setQuery("");
        setRoute(parseCapabilityRoute(subNav));
        setDetail(undefined);
        onSubNavConsumed?.();
    }, [subNav, onSubNavConsumed]);

    // 打开详情时记住列表滚动位置，返回时恢复。
    const openDetail = (next: Detail) => {
        if (!detail && scroll.current) listScroll.current = scroll.current.scrollTop;
        setDetail(next);
        requestAnimationFrame(() => { if (scroll.current) scroll.current.scrollTop = 0; });
    };
    const closeDetail = () => {
        setDetail(undefined);
        requestAnimationFrame(() => { if (scroll.current) scroll.current.scrollTop = listScroll.current; });
    };
    const switchView = (view: CapabilityView) => { setRoute({ view }); setDetail(undefined); };

    const model = useMemo(() => buildInstalledModel({
        servers: data.servers, connections: data.connections, checks: data.checks, receipts: data.receipts,
        catalogs: data.catalogs, skills: data.skills, usage: data.usage,
    }), [data.servers, data.connections, data.checks, data.receipts, data.catalogs, data.skills, data.usage]);
    const q = query.trim().toLowerCase();
    const visibleModel: InstalledModel = !q ? model : {
        needs: model.needs.filter((item) => matches(q, item.name, item.label)),
        apps: model.apps.filter((row) => matches(q, row.name, row.description, row.badge, row.connection?.label, row.connection?.definition.name)),
        skills: model.skills.filter((row) => matches(q, row.name, row.description, skillSourceLabel(row))),
    };

    const baseState = useCallback((card: StoreCard) => storeCardState(card, {
        servers: data.servers, connections: data.connections, checks: data.checks, receipts: data.receipts,
        skills: data.skills, usage: data.usage, officialSkills: data.officialSkills, installing,
    }), [data.servers, data.connections, data.checks, data.receipts, data.skills, data.usage, data.officialSkills, installing]);

    const stateOf = (card: StoreCard) => {
        const state = baseState(card);
        if (!targetId || state.phase === "installing") return state;
        const binding = cardBinding(card, data);
        if (binding) {
            const added = bindings.bound(binding);
            return { ...state, assistantAction: added ? "已添加" : "添加到这个助手", disabled: added || !bindings.target || bindings.busy };
        }
        const label = card.kind === "skill" ? "安装并添加"
            : card.kind === "app" && state.phase === "available" ? "连接并添加" : "查看详情";
        return { ...state, assistantAction: label, disabled: !bindings.target || bindings.busy };
    };

    const openCard = async (card: StoreCard, connect = false) => {
        if (card.kind === "skill") {
            const identifier = officialIdentifiers(card.id, data.officialSkills).find((id) => data.skills.some((skill) => skill.identifier === id));
            openDetail({ kind: "skill", identifier, card });
            return;
        }
        if (card.kind === "pack") {
            if (card.source) openDetail({ kind: "app", selection: { kind: "plugin", source: card.source, name: card.name }, card });
            return;
        }
        const request = ++detailRequest.current;
        try {
            const app = await invoke<AppDefinition>("get_app_directory_detail", { id: card.id, version: null });
            if (request !== detailRequest.current) return;
            setApps((old) => [...old.filter((item) => item.id !== app.id), app]);
            openDetail({ kind: "app", selection: { kind: "app", appId: app.id, connect }, card });
        } catch (e) {
            if (request === detailRequest.current) toast.error(String(e));
        }
    };

    const installOfficial = async (card: StoreCard) => {
        if (installing) return;
        setInstalling(card.id);
        try {
            const list = data.officialSkills ?? await invoke<OfficialSkill[]>("fetch_official_skills", { useProxy: false });
            const entry = list.find((skill) => skill.id === card.id);
            if (!entry) throw new Error("没有找到这个技能，请刷新目录");
            if (!entry.source || entry.dirs?.length !== 1 || entry.dirs.some(d => data.skills.some(s => s.identifier === "agents:" + d.to))) {
                setSkillSource({ card, entry });
                setDialog("skill");
                return;
            }
            await invoke("install_skill_archive_source", { source: entry.source, selections: entry.dirs.map(({ from, to }) => ({ from, to })), useProxy: false });
            if (bindings.target) {
                await bindings.bind({ skills: entry.dirs.map(d => `agents:${d.to}`) });
                setDetail(undefined);
                return;
            }
            await data.reload();
            toast.success(`已安装「${card.name}」，接着选择给哪些助手用`);
            openDetail({ kind: "skill", identifier: `agents:${entry.dirs[0].to}`, card });
        } catch (e) {
            toast.error(`安装失败：${e instanceof Error ? e.message : String(e)}`);
        } finally {
            setInstalling(null);
        }
    };

    const primary = (card: StoreCard) => {
        const { phase } = stateOf(card);
        if (targetId) {
            const binding = cardBinding(card, data);
            if (binding) { void bindings.bind(binding); return; }
            if (card.kind === "skill") void installOfficial(card);
            else void openCard(card, card.kind === "app" && phase === "available");
            return;
        }
        if (card.kind === "skill") { if (phase === "available") void installOfficial(card); else void openCard(card); return; }
        void openCard(card, card.kind === "app" && (phase === "available" || phase === "unconnected"));
    };

    const onNeed = (item: NeedItem) => openDetail(item.kind === "connection"
        ? { kind: "app", selection: { kind: "server", serverId: item.serverId } }
        : { kind: "app", selection: { kind: "plugin", source: item.source, name: item.name } });

    const openPackOf = (skill?: ScannedSkill) => {
        const name = skill?.source_display_name.replace(/^插件 · /, "");
        const receipt = data.receipts.find((item) => item.preview.name === name);
        if (receipt) openDetail({ kind: "app", selection: { kind: "plugin", source: receipt.preview.source, name: receipt.preview.name } });
        else toast.error("没有找到这个技能所属的能力包");
    };

    // 应用详情要用的工具列表：只取当前详情涉及的服务器；Office 的编辑工具合并到操作服务器下面。
    const selection = detail?.kind === "app" ? detail.selection : undefined;
    useEffect(() => {
        if (!selection) return;
        let active = true;
        const targets = data.servers.filter((server) => selection.kind === "server" ? selection.serverId === server.id
            : data.connections.some((c) => c.server_id === server.id && (selection.kind === "app" ? c.app_id === selection.appId : sourceMatches(c.definition.plugin_source, selection.source))));
        const office = findOfficeToolGroup(data.servers);
        if (office && targets.some((server) => server.id === office.operation.id) && !targets.includes(office.office)) targets.push(office.office);
        void Promise.all(targets.map(async (server) => [server.id, visibleSearchTools(await invoke<MCPServerTool[]>("get_mcp_server_tools", { serverId: server.id }), server.command, false)] as const))
            .then((entries) => { if (active) setTools(new Map(entries)); })
            .catch((e) => { if (active) toast.error(String(e)); });
        return () => { active = false; };
    }, [selection, data.servers, data.connections]);
    const listedTools = useMemo(() => {
        const listed = new Map(tools);
        const office = findOfficeToolGroup(data.servers);
        if (office) listed.set(office.operation.id, appendOfficeEditTool(tools.get(office.operation.id) ?? [], office.office, tools.get(office.office.id)));
        return listed;
    }, [tools, data.servers]);

    const card = detail?.card;
    const pluginCatalog = useMemo<PluginCatalog>(() => ({
        revision: "",
        entries: [
            ...(card?.source ? [{ name: card.name, description: card.description, category: "", source: card.source, icon: card.icon, icon_dark: card.icon_dark }] : []),
            ...data.catalogs.flatMap((catalog) => catalog.entries ?? []),
        ],
    }), [card, data.catalogs]);

    const scanSkills = async () => {
        try { await invoke("scan_skills"); await data.reload(); toast.success("技能目录已重新扫描"); }
        catch (e) { toast.error("扫描失败: " + e); }
    };
    const importConfigs = async (configs: MCPServerRequest[]) => {
        await importDisabled(configs);
        setDialog(null); await data.reload(); setRoute({ view: "installed", tab: "apps" }); setDetail(undefined);
        toast.success("连接已保存为停用状态");
    };

    const renderDetail = () => {
        if (!detail) return null;
        if (detail.kind === "app") {
            return <AppCapabilityDetail directoryCards={detail.card ? [{ id: detail.card.id, source: detail.card.source }] : []} checks={data.checks}
                selection={detail.selection} onSelect={(next) => next ? setDetail((old) => ({ kind: "app", selection: next, card: old?.card })) : closeDetail()}
                apps={apps} servers={data.servers} connections={data.connections} tools={listedTools} pluginCatalog={pluginCatalog} mobile={false}
                refresh={data.reload} onOpenPluginManager={(source) => { setPluginSource(source); setDialog("plugins"); }} />;
        }
        const skill = data.skills.find((item) => item.identifier === detail.identifier);
        const target = detail.card;
        return <SkillDetail key={detail.identifier ?? target?.id} skill={skill} card={target} onBack={closeDetail}
            onInstall={target?.kind === "skill" ? () => void installOfficial(target) : undefined} installing={!!target && installing === target.id}
            onDeleted={() => { closeDetail(); void data.reload(); }} onOpenPack={() => openPackOf(skill)} />;
    };

    const needs = model.needs.length;
    return <BindingContext.Provider value={bindings}><div ref={scroll} className="relative min-h-0 flex-1 overflow-y-auto overscroll-contain bg-background [scrollbar-gutter:stable] [&_button:enabled]:cursor-pointer" data-aipp-slot="capabilities-page">
        <div className="config-page-top space-y-6 px-4 py-6 sm:px-6">
            {targetId && <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl bg-foreground px-4 py-3 text-sm text-background">
                <div>
                    <p className="font-medium">{bindings.target ? `正在为「${bindings.target.name}」添加能力` : bindings.loadError || "正在核对助手信息"}</p>
                    <p className="mt-1 text-xs opacity-80">可连续添加。普通聊天使用这里的授权，管家模式沿用全局设置。</p>
                </div>
                <Button size="sm" variant="secondary" onClick={() => navigateTo?.("assistant-config", String(targetId))}>完成，回到助手</Button>
            </div>}
            <header className="flex flex-wrap items-center gap-3">
                <h2 className="text-xl font-semibold tracking-tight">能力</h2>
                <div className="ml-auto flex items-center gap-2">
                    {!targetId && <><div role="group" aria-label="视图" data-slot="tabs-list" className="flex rounded-lg border p-0.5">
                        {VIEWS.map((view) => <button key={view.id} type="button" data-slot="tabs-trigger" data-state={route.view === view.id ? "active" : "inactive"} aria-pressed={route.view === view.id} onClick={() => switchView(view.id)}
                            className={cn("flex items-center gap-1.5 rounded-md px-3 py-1 text-sm transition-colors",
                                route.view === view.id ? "bg-muted font-medium text-foreground" : "text-muted-foreground hover:text-foreground")}>
                            {view.name}
                            {view.id === "installed" && needs > 0 && <span aria-label={`${needs} 项需要处理`}
                                title={`${needs} 项需要处理`} className="size-2 rounded-full bg-orange-500" />}
                        </button>)}
                    </div>
                    <DropdownMenu>
                        <DropdownMenuTrigger asChild><Button variant="ghost" size="icon" aria-label="更多操作"><MoreHorizontal className="h-4 w-4" /></Button></DropdownMenuTrigger>
                        <DropdownMenuContent align="end" className="w-52">
                            {skillsAvailable && <>
                                <DropdownMenuItem onSelect={() => void scanSkills()}>扫描技能目录</DropdownMenuItem>
                                <DropdownMenuItem onSelect={() => void invoke("open_skills_folder").catch((e) => toast.error("打开文件夹失败: " + e))}>打开技能目录</DropdownMenuItem>
                                <DropdownMenuItem onSelect={() => setDialog("skill")}>导入技能压缩包</DropdownMenuItem>
                                <DropdownMenuSeparator />
                            </>}
                            <DropdownMenuItem onSelect={() => { setMcpTemplate(undefined); setDialog("mcp"); }}>添加自定义连接（MCP）</DropdownMenuItem>
                            {getQuickStartTemplates().map((template) =>
                                <DropdownMenuItem key={template.id} onSelect={() => { setMcpTemplate(template.template); setDialog("mcp"); }}>{template.name} 模板</DropdownMenuItem>)}
                            <DropdownMenuItem onSelect={() => setDialog("json")}>从 JSON 导入连接</DropdownMenuItem>
                            <DropdownMenuItem onSelect={() => { setPluginSource(undefined); setDialog("plugins"); }}>管理能力包来源</DropdownMenuItem>
                        </DropdownMenuContent>
                    </DropdownMenu></>}
                </div>
            </header>
            <div className="relative">
                <Search className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-muted-foreground" />
                <Input className="pl-9" aria-label="搜索能力" placeholder={bindings.target ? `搜索要添加给「${bindings.target.name}」的应用和技能` : skillsAvailable ? "搜索应用和技能" : "搜索应用"} value={query}
                    onChange={(e) => { setQuery(e.target.value); if (detail) closeDetail(); }} />
            </div>
            {data.error && <p role="alert" className="rounded-lg border border-destructive/30 px-4 py-3 text-sm text-destructive">{data.error}</p>}

            {targetId && !detail && <InstalledChoices model={visibleModel} searching={!!q} skillsFirst={route.tab === "skills"}
                onApp={serverId => openDetail({ kind: "app", selection: { kind: "server", serverId } })}
                onSkill={identifier => openDetail({ kind: "skill", identifier })} />}
            {renderDetail()}
            <div className={cn(detail && "hidden")}>
                {route.view === "discover"
                    ? q
                        ? <StoreSearchResults query={query} tabs={tabs} stateOf={stateOf} onOpen={(item) => void openCard(item)} onPrimary={primary} />
                        : <CapabilityStoreHome choosing={!!targetId} key={route.tab ?? "home"} paused={!!detail || !!dialog} tabs={tabs} initialTab={route.tab}
                            stateOf={stateOf} onOpen={(item) => void openCard(item)} onPrimary={primary} />
                    : data.loading
                        ? <div className="space-y-2" aria-busy>{[0, 1, 2].map((i) => <div key={i} className="h-16 animate-pulse rounded-lg bg-muted" />)}</div>
                        : <CapabilityInstalledView key={route.tab ?? "all"} model={visibleModel} searching={!!q} skillsAvailable={skillsAvailable} initialTab={route.tab}
                            onOpenApp={(row) => openDetail({ kind: "app", selection: { kind: "server", serverId: row.serverId } })}
                            onOpenSkill={(row) => openDetail({ kind: "skill", identifier: row.identifier })}
                            onNeed={onNeed} onBrowse={(tab) => { setQuery(""); setRoute({ view: "discover", tab }); }} />}
            </div>
        </div>

        <MCPServerDialog isOpen={dialog === "mcp"} initialConfig={mcpTemplate} onClose={() => setDialog(null)}
            onSubmit={() => { setDialog(null); setRoute({ view: "installed", tab: "apps" }); setDetail(undefined); void data.reload(); }} />
        <JSONImportDialog isOpen={dialog === "json"} onClose={() => setDialog(null)} onImport={importConfigs} onCatalog={async (id) => {
            const app = await invoke<AppDefinition>("get_app_directory_detail", { id });
            setApps((old) => [...old.filter((item) => item.id !== app.id), app]); setDialog(null);
            openDetail({ kind: "app", selection: { kind: "app", appId: app.id } });
        }} />
        {skillsAvailable && <SkillInstallGuideDialog isOpen={dialog === "skill"} initialSkill={skillSource?.entry}
            onClose={() => { setDialog(null); setSkillSource(undefined); }}
            onSkillInstalled={identifiers => {
                if (skillSource && identifiers.length && bindings.target) {
                    void bindings.bind({skills:identifiers});
                    setDetail(undefined);
                } else {
                    void data.reload();
                    if (skillSource && identifiers.length) openDetail({ kind: "skill", identifier: identifiers[0], card: skillSource.card });
                }
            }} />}
        <Sheet open={dialog === "plugins"} onOpenChange={(open) => setDialog(open ? "plugins" : null)}>
            <SheetContent className="w-full overflow-hidden sm:max-w-3xl">
                <ConfigSheetBody>
                    <SheetHeader>
                        <SheetTitle>能力包</SheetTitle>
                        <SheetDescription>能力包一次装好一组连接和技能，供助手使用。这里管理来源；详情与安装请从「发现」进入。</SheetDescription>
                    </SheetHeader>
                    {dialog === "plugins" && <div className="px-5 pb-8"><AgentPluginsConfig directoryCatalog={pluginCatalog} initialSource={pluginSource} onChanged={() => void data.reload()} /></div>}
                </ConfigSheetBody>
            </SheetContent>
        </Sheet>
    </div></BindingContext.Provider>;
}
