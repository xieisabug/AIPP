import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { getQuickStartTemplates } from "@/data/MCPTemplates";
import type { ScannedSkill } from "@/data/Skill";
import CapabilitiesConfig from "./CapabilitiesConfig";
import { resetStoreHomeCache } from "./useStore";
import type { StoreCard, StoreHome } from "./storeTypes";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));
vi.mock("@/hooks/use-platform", () => ({ usePlatform: () => "windows", useIsMobilePlatform: () => false }));
// 菜单换成普通按钮：这里测的是菜单项接到哪里，不是 Radix 的弹出行为。
vi.mock("@/components/ui/dropdown-menu", () => ({
    DropdownMenu: ({ children }: { children: ReactNode }) => <div>{children}</div>,
    DropdownMenuTrigger: ({ children }: { children: ReactNode }) => <>{children}</>,
    DropdownMenuContent: ({ children }: { children: ReactNode }) => <div>{children}</div>,
    DropdownMenuItem: ({ children, onSelect }: { children: ReactNode; onSelect?: (e: Event) => void }) =>
        <button type="button" onClick={() => onSelect?.(new Event("select"))}>{children}</button>,
    DropdownMenuSeparator: () => <hr />,
}));
// 详情和弹窗各有自己的测试；这里只看页面把什么交给了它们。
vi.mock("./AppCapabilityDetail", () => ({
    default: ({ selection, onSelect }: { selection: unknown; onSelect: (next: null) => void }) =>
        <div data-testid="app-detail">{JSON.stringify(selection)}<button type="button" onClick={() => onSelect(null)}>关闭应用详情</button></div>,
}));
vi.mock("./SkillDetail", () => ({
    default: ({ skill, card, onBack }: { skill?: ScannedSkill; card?: StoreCard; onBack: () => void }) =>
        <div data-testid="skill-detail">{`${skill?.identifier ?? "none"}|${card?.id ?? "none"}`}<button type="button" onClick={onBack}>关闭技能详情</button></div>,
}));
vi.mock("../MCPServerDialog", () => ({
    default: ({ isOpen, initialConfig }: { isOpen: boolean; initialConfig?: unknown }) =>
        isOpen ? <div data-testid="mcp-dialog">{JSON.stringify(initialConfig ?? null)}</div> : null,
}));
vi.mock("../JSONImportDialog", () => ({ default: () => null }));
vi.mock("../apps/AgentPluginsConfig", () => ({ default: () => null }));

const card = (id: string, name: string, tab: "apps" | "skills", extra: Partial<StoreCard> = {}): StoreCard => ({
    id, kind: tab === "apps" ? "app" : "skill", tab, name, publisher: "Acme", description: `${name} 简介`, icon: null, icon_dark: null, source: null,
    category: "productivity", featured_rank: 1, published_at: "2026-12-01", skill_count: 0, connector_count: 0, version: "1", ...extra,
});
const notion = card("notion", "Notion", "apps");
const feishu = card("feishu-cli", "飞书", "apps");
const remotion = card("remotion", "Remotion Skills", "skills", { category: "creative" });
const catalog: Record<"apps" | "skills", StoreCard[]> = { apps: [notion, feishu], skills: [remotion] };

const home: StoreHome = {
    schema_version: 2, version: "v-1",
    featured: [{ type: "app", eyebrow: "精选", title: "把笔记接进来", tagline: "", includes: "", icons: [], item: notion }],
    topics: [],
    rankings: { apps: { recommended: [notion], newest: [feishu] }, skills: { recommended: [remotion], newest: [remotion] } },
    tabs: {
        apps: { total: 2, categories: [{ id: "productivity", name: "效率与协作", total: 2 }] },
        skills: { total: 1, categories: [{ id: "creative", name: "创意设计", total: 1 }] },
    },
};

const remotionSource = { type: "zip", url: "https://example.com/remotion.zip" };
const installedSkill = {
    identifier: "agents:remotion-dev", source_type: "agents", source_display_name: "Agents", file_path: "C:/skills/remotion-dev/SKILL.md",
    relative_path: "remotion-dev", display_name: "Remotion", exists: true,
    metadata: { name: "Remotion", description: "用 React 做视频", version: null, author: null, tags: [], requires_files: [] },
} as unknown as ScannedSkill;

let skillInstalled = false;

function mockBackend() {
    skillInstalled = false;
    for (const command of ["get_mcp_servers", "list_app_connections", "list_connection_checks", "list_agent_plugins"]) mockInvokeHandler(command, () => []);
    mockInvokeHandler("get_capability_usage", () => ({ skills: {}, servers: {} }));
    mockInvokeHandler("list_skills", () => skillInstalled ? [installedSkill] : []);
    mockInvokeHandler("scan_skills", () => skillInstalled ? [installedSkill] : []);
    mockInvokeHandler("fetch_official_skills", () => [{
        id: "remotion", name: "Remotion Skills", description: "", source: remotionSource, dirs: [{ from: "skills/remotion", to: "remotion-dev" }],
    }]);
    mockInvokeHandler("install_skill_archive_source", () => { skillInstalled = true; return { installed: ["remotion-dev"] }; });
    mockInvokeHandler("get_app_directory_detail", (args) => ({ id: args?.id, name: String(args?.id), description: "", tools: [] }));
    // 和后端一样：带着当前 ETag 重新校验时首页没变，返回 unchanged（不会让分页从头重取）。
    mockInvokeHandler("fetch_store_home", (args) => args?.etag === "e1" ? { unchanged: true } : { data: home, etag: "e1" });
    mockInvokeHandler("fetch_store_page", (args) => {
        const query = typeof args?.query === "string" ? args.query.toLowerCase() : "";
        const items = catalog[args?.tab as "apps" | "skills"].filter((item) => !query || item.name.toLowerCase().includes(query));
        return { data: { version: "v-1", items, total: items.length, next_cursor: null }, etag: null };
    });
}

const calls = (command: string) => vi.mocked(invoke).mock.calls.filter(([name]) => name === command).map(([, args]) => args as Record<string, unknown>);
const search = (text: string) => fireEvent.change(screen.getByRole("textbox", { name: "搜索能力" }), { target: { value: text } });

describe("CapabilitiesConfig", () => {
    beforeEach(() => { vi.mocked(invoke).mockClear(); vi.mocked(toast.success).mockClear(); resetStoreHomeCache(); mockBackend(); });
    afterEach(clearAllMockHandlers);

    it("shows an orange dot for pending items and counts them only in the installed view", async () => {
        mockInvokeHandler("get_mcp_servers", () => [{ id: 11, name: "Notion", is_enabled: true }]);
        mockInvokeHandler("list_app_connections", () => [{ server_id: 11, app_id: "notion", status: "auth_required", definition: notion }]);
        render(<CapabilitiesConfig />);
        const dot = await screen.findByLabelText("1 项需要处理");
        expect(dot).toHaveClass("bg-orange-500");
        expect(dot).toBeEmptyDOMElement();
        fireEvent.click(dot.closest("button")!);
        expect(await screen.findByText("需要处理 1")).toBeVisible();
    });

    it("adds only to the chosen assistant and returns to that assistant", async () => {
        const navigateTo = vi.fn();
        mockInvokeHandler("get_assistants", () => [{id:3,name:"小李"},{id:8,name:"小吴"}]);
        mockInvokeHandler("bind_assistant_skills", () => null);
        render(<CapabilitiesConfig subNav="discover-skills#assistant-8" navigateTo={navigateTo} />);
        await screen.findByText("正在为「小吴」添加能力");
        expect(screen.queryByText("排行榜")).toBeNull();
        fireEvent.click(await screen.findByRole("button",{name:"安装并添加"}));
        await waitFor(() => expect(calls("bind_assistant_skills")).toEqual([{assistantId:8,identifiers:["agents:remotion-dev"]}]));
        expect(calls("set_skill_bindings")).toHaveLength(0);
        fireEvent.click(screen.getByText("完成，回到助手"));
        expect(navigateTo).toHaveBeenCalledWith("assistant-config","8");
    });

    it("keeps same-named skills from different sources distinct when adding to an assistant", async () => {
        mockInvokeHandler("get_assistants", () => [{ id: 8, name: "小吴" }]);
        mockInvokeHandler("bind_assistant_skills", () => null);
        mockInvokeHandler("list_skills", () => [installedSkill, {
            ...installedSkill, identifier: "codex:remotion-dev", source_type: "codex", source_display_name: "Codex",
        }]);
        render(<CapabilitiesConfig subNav="discover-skills#assistant-8" />);
        const summary = await screen.findByText("已安装的技能（2）");
        fireEvent.click(summary);
        const installed = within(summary.closest("details")!);
        fireEvent.click(installed.getByRole("button", { name: "Agents 1" }));
        fireEvent.click(installed.getByRole("button", { name: "添加到这个助手" }));
        await waitFor(() => expect(calls("bind_assistant_skills")).toEqual([{ assistantId: 8, identifiers: ["codex:remotion-dev"] }]));
    });

    it("requires choosing the exact connection and skips unavailable accounts", async () => {
        mockInvokeHandler("get_assistants", () => [{ id: 8, name: "小吴" }]);
        const accounts = [
            { server_id: 11, label: "工作账号", status: "available" },
            { server_id: 12, label: "个人账号", status: "available" },
            { server_id: 13, label: "新账号", status: "unchecked" },
            { server_id: 14, label: "其他设备", status: "available", credential_on_device: false },
        ];
        mockInvokeHandler("list_app_connections", () => accounts.map(row => ({ ...row, app_id: "notion", definition: notion })));
        mockInvokeHandler("get_mcp_servers", () => accounts.map(row => ({ id: row.server_id, name: "Notion", is_enabled: true })));
        mockInvokeHandler("update_assistant_mcp_config", () => null);
        render(<CapabilitiesConfig subNav="discover-apps#assistant-8" />);
        const card = (await screen.findByRole("button", { name: "查看 Notion" })).closest("article")!;
        expect(within(card).getByRole("button", { name: "查看详情" })).toBeEnabled();
        fireEvent.click(await screen.findByText(/已安装的应用与工具/));
        const account = (label: string) => within(screen.getByText("Notion · " + label).closest("li")!);
        expect(account("新账号").queryByText("添加到这个助手")).toBeNull();
        expect(account("其他设备").queryByText("添加到这个助手")).toBeNull();
        fireEvent.click(account("个人账号").getByText("添加到这个助手"));
        await waitFor(() => expect(calls("update_assistant_mcp_config")).toEqual([
            { assistantId: 8, mcpServerId: 12, isEnabled: true },
        ]));
    });

    it("groups search results by type with their own hit counts and shows the empty state", async () => {
        render(<CapabilitiesConfig />);
        expect(await screen.findByText("把笔记接进来")).toBeInTheDocument();
        search("飞书");
        await waitFor(() => expect(calls("fetch_store_page").filter((args) => args.query === "飞书").map((args) => args.tab).sort()).toEqual(["apps", "skills"]));
        const group = (await screen.findByRole("heading", { name: /^应用\s*1$/ })).closest("section")!;
        expect(within(group).getByRole("button", { name: "查看 飞书" })).toBeInTheDocument();
        expect(screen.queryByRole("heading", { name: /^技能/ })).not.toBeInTheDocument();
        expect(screen.queryByText("把笔记接进来")).not.toBeInTheDocument();

        search("zzz");
        expect(await screen.findByText("没有找到相关的应用或技能")).toBeInTheDocument();
    });

    it("opens app details from a card, connects from the primary button and goes back to search when typing", async () => {
        render(<CapabilitiesConfig />);
        search("notion");
        fireEvent.click(await screen.findByRole("button", { name: "查看 Notion" }));
        await waitFor(() => expect(screen.getByTestId("app-detail")).toHaveTextContent('{"kind":"app","appId":"notion","connect":false}'));
        expect(calls("get_app_directory_detail")).toEqual([{ id: "notion", version: null }]);

        fireEvent.click(screen.getByRole("button", { name: "关闭应用详情" }));
        expect(screen.queryByTestId("app-detail")).not.toBeInTheDocument();
        fireEvent.click(screen.getByRole("button", { name: "连接" }));
        await waitFor(() => expect(screen.getByTestId("app-detail")).toHaveTextContent('"connect":true'));

        search("notio");
        expect(screen.queryByTestId("app-detail")).not.toBeInTheDocument();
        expect(await screen.findByRole("button", { name: "查看 Notion" })).toBeVisible();
    });

    it("should preview the chosen library and install only checked skills when clicking install", async () => {
        const dirs = [{ from: "skills/remotion", to: "remotion-dev" }, { from: "skills/audio", to: "audio" }];
        mockInvokeHandler("fetch_official_skills", () => [{ ...remotion, source: remotionSource, dirs }]);
        mockInvokeHandler("inspect_skill_archive_source", () => ({
            source: remotionSource,
            skills: dirs.map(dir => ({ ...dir, display_name: dir.to, metadata: { tags: [] } })),
        }));
        mockInvokeHandler("install_skill_archive_source", () => {
            skillInstalled = true;
            return { installed_skills: [dirs[0]] };
        });
        render(<CapabilitiesConfig />);
        search("remotion");
        const group = (await screen.findByRole("heading", { name: /^技能\s*1$/ })).closest("section")!;
        fireEvent.click(within(group).getByRole("button", { name: "安装" }));
        const audio = await screen.findByRole("checkbox", { name: "audio" });
        expect(audio).toBeChecked();
        expect(calls("fetch_official_skills")).toHaveLength(1);
        expect(calls("inspect_skill_archive_source")).toEqual([{ source: remotionSource, dirs, useProxy: false }]);
        expect(calls("install_skill_archive_source")).toHaveLength(0);
        expect(screen.queryByText("返回来源列表")).not.toBeInTheDocument();
        fireEvent.click(audio);
        fireEvent.click(screen.getByRole("button", { name: "安装已选 (1)" }));
        await waitFor(() => expect(screen.getByTestId("skill-detail")).toHaveTextContent("agents:remotion-dev|remotion"));
        expect(calls("install_skill_archive_source")).toEqual([{ source: remotionSource, selections: [dirs[0]], useProxy: false }]);
    });

    it("installs an official skill from its card and opens the installed skill", async () => {
        render(<CapabilitiesConfig />);
        await waitFor(() => expect(calls("fetch_official_skills")).toHaveLength(1));
        search("remotion");
        const group = (await screen.findByRole("heading", { name: /^技能\s*1$/ })).closest("section")!;
        fireEvent.click(within(group).getByRole("button", { name: "安装" }));
        await waitFor(() => expect(screen.getByTestId("skill-detail")).toHaveTextContent("agents:remotion-dev|remotion"));
        expect(calls("install_skill_archive_source")).toEqual([
            { source: remotionSource, selections: [{ from: "skills/remotion", to: "remotion-dev" }], useProxy: false },
        ]);
        expect(toast.success).toHaveBeenCalledWith("已安装「Remotion Skills」，接着选择给哪些助手用");
    });

    it("groups installed skills by source and restores folded groups when search clears", async () => {
        const packSkill = (pack: string, name: string) => ({
            ...installedSkill, identifier: `agent_plugin:${pack}/${name}`, display_name: name,
            source_type: { custom: "agent_plugin" }, source_display_name: `插件 · ${pack}`,
        });
        mockInvokeHandler("list_skills", () => [
            packSkill("Superpowers", "计划"), installedSkill, packSkill("Notion", "查找"), packSkill("Superpowers", "调试"),
        ]);
        render(<CapabilitiesConfig subNav="installed-skills" />);
        await screen.findByRole("button", { name: "套件 · Superpowers 2" });
        const headings = () => screen.getAllByRole("heading", { level: 4 });
        const groups = headings();
        expect(groups).toHaveLength(3);
        expect(groups[0]).toHaveAccessibleName("Agents 1");
        expect(groups[1]).toHaveAccessibleName("套件 · Superpowers 2");
        expect(groups[2]).toHaveAccessibleName("套件 · Notion 1");
        fireEvent.click(screen.getByRole("button", { name: "套件 · Superpowers 2" }));
        expect(screen.queryByRole("button", { name: "查看 计划" })).toBeNull();
        expect(screen.getByRole("button", { name: "查看 查找" })).toBeVisible();
        search("计划");
        expect(headings()).toHaveLength(1);
        expect(headings()[0]).toHaveAccessibleName("套件 · Superpowers 1");
        fireEvent.click(screen.getByRole("button", { name: "查看 计划" }));
        expect(screen.getByTestId("skill-detail")).toHaveTextContent("agent_plugin:Superpowers/计划");
        fireEvent.click(screen.getByRole("button", { name: "关闭技能详情" }));
        search("不存在的技能");
        expect(screen.getByText("没有匹配的技能")).toBeVisible();
        search("套件 · superpowers");
        expect(screen.getByRole("button", { name: "查看 调试" })).toBeVisible();
        search("");
        expect(screen.getByRole("button", { name: "套件 · Superpowers 2" })).toHaveAttribute("aria-expanded", "false");
        fireEvent.click(screen.getByRole("button", { name: "全部收起" }));
        expect(screen.queryByRole("button", { name: /^查看 / })).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: "全部展开" }));
        expect(screen.getAllByRole("button", { name: /^查看 / })).toHaveLength(4);
    });

    it("follows deep links into a discover tab and the installed view", async () => {
        const consumed = vi.fn();
        const { rerender } = render(<CapabilitiesConfig subNav="discover-skills" onSubNavConsumed={consumed} />);
        const types = await screen.findByRole("tablist", { name: "能力类型" });
        expect(within(types).getByRole("tab", { name: /技能/ })).toHaveAttribute("aria-selected", "true");
        expect(consumed).toHaveBeenCalled();
        await waitFor(() => expect(calls("fetch_store_page").some((args) => args.tab === "skills")).toBe(true));

        rerender(<CapabilitiesConfig subNav="installed-skills" onSubNavConsumed={consumed} />);
        expect(screen.getByRole("button", { name: "已安装" })).toHaveAttribute("aria-pressed", "true");
        const installed = await screen.findByRole("tablist", { name: "已安装" });
        expect(within(installed).getByRole("tab", { name: /技能/ })).toHaveAttribute("aria-selected", "true");
    });

    it("opens the MCP dialog prefilled from a template and empty for a custom connection", async () => {
        render(<CapabilitiesConfig />);
        const [template] = getQuickStartTemplates();
        fireEvent.click(screen.getByRole("button", { name: `${template.name} 模板` }));
        expect(screen.getByTestId("mcp-dialog")).toHaveTextContent(JSON.stringify(template.template));
        fireEvent.click(screen.getByRole("button", { name: "添加自定义连接（MCP）" }));
        expect(screen.getByTestId("mcp-dialog")).toHaveTextContent("null");

        fireEvent.click(screen.getByRole("button", { name: "扫描技能目录" }));
        await waitFor(() => expect(toast.success).toHaveBeenCalledWith("技能目录已重新扫描"));
        expect(calls("scan_skills")).toHaveLength(1);
    });
});
