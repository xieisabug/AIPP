import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import type { ScannedSkill } from "@/data/Skill";
import { BindingContext } from "./assistantBindings";
import type { ContextType } from "react";
import SkillBindingEditor from "./SkillBindingEditor";
import SkillDetail from "./SkillDetail";
import type { StoreCard } from "./storeTypes";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

const skill: ScannedSkill = {
    identifier: "agents:pdf", source_type: "agents", source_display_name: "Agents", file_path: "C:/skills/pdf/SKILL.md",
    relative_path: "pdf", display_name: "PDF", exists: true,
    metadata: { name: "PDF", description: "读写 PDF", version: "1.2", author: null, tags: [], requires_files: [] },
} as ScannedSkill;
const card: StoreCard = {
    id: "remotion", kind: "skill", tab: "skills", name: "Remotion Skills", publisher: "Remotion", description: "用 React 做视频",
    icon: null, icon_dark: null, source: null, category: "creative", featured_rank: null, published_at: "2026-03-10",
    skill_count: 0, connector_count: 0, version: "2026-03-10",
};
const rows = [{ id: 1, name: "写作", enabled: true }, { id: 2, name: "编程", enabled: false }];

function route(handlers: Record<string, unknown>) {
    vi.mocked(invoke).mockImplementation(async (command: string) => {
        if (!(command in handlers)) throw new Error(`unexpected ${command}`);
        const value = handlers[command];
        return typeof value === "function" ? (value as () => unknown)() : value;
    });
}

describe("SkillBindingEditor", () => {
    beforeEach(() => vi.clearAllMocks());

    it("opens the assistant from usage without changing its binding", async () => {
        route({get_skill_bindings: rows});
        const navigateTo = vi.fn();
        const value = { navigateTo } as unknown as ContextType<typeof BindingContext>;
        render(<BindingContext.Provider value={value}><SkillBindingEditor identifiers={["agents:pdf"]} /></BindingContext.Provider>);
        expect(screen.queryByRole("checkbox")).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: "助手授权" }));
        fireEvent.click(await screen.findByRole("button",{name:"写作"}));
        expect(navigateTo).toHaveBeenCalledWith("assistant-config","1");
        expect(screen.getByRole("checkbox",{name:"给 写作 使用"})).toBeChecked();
        expect(invoke).not.toHaveBeenCalledWith("set_skill_bindings",expect.anything());
    });

    it("keeps selections outside the filter and preserves the system binding when searching", async () => {
        const users = Array.from({ length: 9 }, (_, id) => ({ id, name: "用户" + id, enabled: id === 0 }));
        route({ get_skill_bindings: [...users, { id: 30, name: "__aipp_internal_butler_system_assistant__", enabled: true }], set_skill_bindings: undefined });
        render(<SkillBindingEditor identifiers={["agents:pdf"]} />);
        expect(screen.queryByRole("checkbox")).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: "助手授权" }));
        const search = await screen.findByPlaceholderText("搜索助手");
        expect(screen.getAllByRole("checkbox")).toHaveLength(9);
        fireEvent.click(screen.getByRole("checkbox", { name: "给 用户5 使用" }));
        fireEvent.change(search, { target: { value: "用户8" } });
        fireEvent.click(screen.getByRole("checkbox", { name: "给 用户8 使用" }));
        fireEvent.click(screen.getByRole("button", { name: "保存" }));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("set_skill_bindings", { identifiers: ["agents:pdf"], assistantIds: [0, 5, 8, 30] }));
    });

    it("saves the checked assistants only after a change", async () => {
        route({ get_skill_bindings: rows, set_skill_bindings: undefined });
        const onSaved = vi.fn();
        render(<SkillBindingEditor identifiers={["agents:pdf"]} onSaved={onSaved} />);
        expect(screen.queryByRole("checkbox")).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: "助手授权" }));
        const save = await screen.findByRole("button", { name: "保存" });
        expect((save as HTMLButtonElement).disabled).toBe(true);
        fireEvent.click(screen.getByRole("checkbox", { name: "给 编程 使用" }));
        expect((save as HTMLButtonElement).disabled).toBe(false);
        fireEvent.click(save);
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("set_skill_bindings", { identifiers: ["agents:pdf"], assistantIds: [1, 2] }));
        expect(onSaved).toHaveBeenCalledWith([1, 2]);
        expect(invoke).toHaveBeenCalledWith("get_skill_bindings", { identifiers: ["agents:pdf"] });
    });

    it("discards unsaved changes and the filter on close", async () => {
        route({ get_skill_bindings: rows });
        render(<SkillBindingEditor identifiers={["agents:pdf"]} />);
        fireEvent.click(screen.getByRole("button", { name: "助手授权" }));
        fireEvent.click(await screen.findByRole("checkbox", { name: "给 编程 使用" }));
        fireEvent.change(screen.getByRole("searchbox"), { target: { value: "编程" } });
        fireEvent.click(screen.getByRole("button", { name: "关闭" }));
        fireEvent.click(screen.getByRole("button", { name: "助手授权" }));
        expect(screen.getByRole("searchbox")).toHaveValue("");
        expect(screen.getByRole("checkbox", { name: "给 编程 使用" })).not.toBeChecked();
        expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
        expect(invoke).not.toHaveBeenCalledWith("set_skill_bindings", expect.anything());
    });

    it("shows the error when saving fails", async () => {
        route({ get_skill_bindings: rows, set_skill_bindings: () => { throw "助手 9 不存在"; } });
        render(<SkillBindingEditor identifiers={["agents:pdf"]} />);
        expect(screen.queryByRole("checkbox")).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: "助手授权" }));
        fireEvent.click(await screen.findByRole("checkbox", { name: "给 写作 使用" }));
        fireEvent.click(screen.getByRole("button", { name: "保存" }));
        expect((await screen.findByRole("alert")).textContent).toContain("助手 9 不存在");
    });
});

describe("SkillDetail", () => {
    beforeEach(() => vi.clearAllMocks());

    it("shows a catalog skill as not installed with an install action", () => {
        const onInstall = vi.fn();
        const { container } = render(<SkillDetail card={card} onBack={() => {}} onInstall={onInstall} />);
        expect([...container.querySelectorAll("[data-block]")].map((n) => n.getAttribute("data-block"))).toEqual(["intro"]);
        expect(screen.getAllByText(card.description)).toHaveLength(1);
        expect(screen.queryByText("管理")).toBeNull();
        expect(screen.queryByText("已安装")).toBeNull();
        const install = screen.getByRole("button", { name: "安装" });
        expect(install.parentElement).toContainElement(screen.getByRole("heading", { name: card.name }));
        fireEvent.click(install);
        expect(onInstall).toHaveBeenCalled();
        expect(invoke).not.toHaveBeenCalled();
    });

    it("shows examples and a counted skill list before installation without downloading the archive", () => {
        const skill_contents = Object.fromEntries(Array.from({ length: 6 }, (_, i) => ["skill-" + i, "用途 " + i]));
        render(<SkillDetail card={{ ...card, examples: ["制作字幕"], skill_contents }} onBack={vi.fn()} />);
        expect(screen.getByText("制作字幕")).toBeVisible();
        expect(screen.getByRole("heading", { name: "包含的技能 6" })).toBeVisible();
        expect(screen.queryByText("skill-5")).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: "查看另外 1 个技能" }));
        expect(screen.getByText("用途 5")).toBeVisible();
        expect(invoke).not.toHaveBeenCalled();
    });

    it("has an icon, contents and source when the previous directory omits them", () => {
        const { container } = render(<SkillDetail card={{ ...card, id: "aipp-skills", name: "AIPP Skills" }} onBack={vi.fn()} />);
        expect(container.querySelector("img")).toHaveAttribute("src", "/capabilities/icons/aipp.png");
        expect(screen.getByRole("heading", { name: "包含的技能 4" })).toBeVisible();
        expect(screen.getByRole("link", { name: "xieisabug/AIPP-skills" })).toHaveAttribute("href", "https://github.com/xieisabug/AIPP-skills");
    });

    it("shows usage, SKILL.md and lists assistants in use before deleting", async () => {
        route({
            get_skill_content: { content: "# PDF 技能" },
            get_mobile_skill_compatibility: "兼容性未验证",
            get_skill_bindings: rows,
            delete_skill: undefined,
        });
        const onDeleted = vi.fn();
        const { container } = render(<SkillDetail skill={skill} onBack={() => {}} onDeleted={onDeleted} />);
        expect(container.querySelector("header button")).toBeNull();
        expect(container.querySelector("aside dl dt")).toHaveTextContent("状态");
        expect(container.querySelector("aside dl dd")).toHaveTextContent("已安装");
        expect(await screen.findByText("# PDF 技能")).toBeTruthy();
        expect(await screen.findByText("兼容性未验证")).toBeTruthy();
        expect([...container.querySelectorAll("[data-block]")].map((n) => n.getAttribute("data-block"))).toEqual(["intro", "usage", "settings"]);
        await screen.findByText("1 个助手在用");
        fireEvent.click(screen.getByRole("button", { name: /删除/ }));
        expect(await screen.findByText(/正在被 写作 使用/)).toBeTruthy();
        fireEvent.click(screen.getAllByRole("button", { name: "删除" }).at(-1)!);
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("delete_skill", { identifier: "agents:pdf" }));
        await waitFor(() => expect(onDeleted).toHaveBeenCalled());
    });

    it("keeps plugin-pack skills read-only and links to the pack", async () => {
        route({ get_skill_content: { content: "x" }, get_mobile_skill_compatibility: "x", get_skill_bindings: [] });
        const onOpenPack = vi.fn();
        render(<SkillDetail skill={{ ...skill, identifier: "agent_plugin:notion:search", source_type: { custom: "agent_plugin" }, source_display_name: "插件 · Notion" }}
            onBack={() => {}} onOpenPack={onOpenPack} />);
        expect(screen.getByText("套件 · Notion")).toBeVisible();
        expect(screen.queryByText(/插件 · Notion/)).toBeNull();
        expect(screen.getByText("由「Notion」管理，跟着它一起更新和卸载。")).toBeTruthy();
        expect(screen.queryByRole("button", { name: /删除/ })).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: "打开能力包" }));
        expect(onOpenPack).toHaveBeenCalled();
        fireEvent.click(screen.getByRole("button", { name: "助手授权" }));
        await screen.findByText("还没有助手。");
    });
});
