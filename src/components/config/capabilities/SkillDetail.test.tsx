import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import type { ScannedSkill } from "@/data/Skill";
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

    it("saves the checked assistants only after a change", async () => {
        route({ get_skill_bindings: rows, set_skill_bindings: undefined });
        const onSaved = vi.fn();
        render(<SkillBindingEditor identifiers={["agents:pdf"]} onSaved={onSaved} />);
        const save = await screen.findByRole("button", { name: "保存" });
        expect((save as HTMLButtonElement).disabled).toBe(true);
        fireEvent.click(screen.getByRole("checkbox", { name: "给 编程 使用" }));
        expect((save as HTMLButtonElement).disabled).toBe(false);
        fireEvent.click(save);
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("set_skill_bindings", { identifiers: ["agents:pdf"], assistantIds: [1, 2] }));
        expect(onSaved).toHaveBeenCalledWith([1, 2]);
        expect(invoke).toHaveBeenCalledWith("get_skill_bindings", { identifiers: ["agents:pdf"] });
    });

    it("shows the error when saving fails", async () => {
        route({ get_skill_bindings: rows, set_skill_bindings: () => { throw "助手 9 不存在"; } });
        render(<SkillBindingEditor identifiers={["agents:pdf"]} />);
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
        expect(screen.getByText("装好后选择给哪些助手用。")).toBeTruthy();
        expect(screen.getByText("安装后可以在这里更新和卸载。")).toBeTruthy();
        fireEvent.click(screen.getByRole("button", { name: "安装" }));
        expect(onInstall).toHaveBeenCalled();
        expect(invoke).not.toHaveBeenCalled();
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
        render(<SkillDetail skill={{ ...skill, identifier: "agent_plugin:notion:search", source_type: "agent_plugin", source_display_name: "插件 · Notion" }}
            onBack={() => {}} onOpenPack={onOpenPack} />);
        expect(screen.getByText("由「Notion」管理，跟着它一起更新和卸载。")).toBeTruthy();
        expect(screen.queryByRole("button", { name: /删除/ })).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: "打开能力包" }));
        expect(onOpenPack).toHaveBeenCalled();
        await screen.findByText("还没有助手。");
    });
});
