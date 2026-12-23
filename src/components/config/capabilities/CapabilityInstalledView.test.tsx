import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import CapabilityInstalledView from "./CapabilityInstalledView";
import type { InstalledModel } from "./installedModel";

const source = { repo: "openai/plugins", git_ref: "main", path: "plugins/notion" };
const ok = { label: "可用", tone: "ok" as const, attention: false };
const model: InstalledModel = {
    needs: [{ kind: "update", key: "pack:k", source, name: "Notion", label: "有更新 · v1.0.0 → v1.1.0", action: "更新" }],
    apps: [{ key: "server:1", serverId: 1, name: "Notion", description: "", badge: "来自 Notion", status: ok, inUse: 1, summary: "可用 · 1 个助手在用" }],
    skills: [{ identifier: "agents:mine", name: "我的技能", description: "", source_type: "agents", source_display_name: "本地", inUse: 2 }],
};
const handlers = () => ({ onOpenApp: vi.fn(), onOpenSkill: vi.fn(), onNeed: vi.fn(), onBrowse: vi.fn() });

describe("CapabilityInstalledView", () => {
    it("shows needs and runs their action", () => {
        const h = handlers();
        render(<CapabilityInstalledView model={model} {...h} />);
        expect(screen.getByText("需要处理 1")).toBeInTheDocument();
        fireEvent.click(screen.getByRole("button", { name: "更新" }));
        expect(h.onNeed).toHaveBeenCalledWith(model.needs[0]);
    });

    it("hides needs when there are none and switches tabs with counts", () => {
        const h = handlers();
        render(<CapabilityInstalledView model={{ ...model, needs: [] }} {...h} />);
        expect(screen.queryByText(/需要处理/)).not.toBeInTheDocument();
        expect(screen.getByText("可用 · 1 个助手在用")).toBeInTheDocument();
        fireEvent.click(screen.getByRole("tab", { name: /技能/ }));
        fireEvent.click(screen.getByRole("button", { name: "查看 我的技能" }));
        expect(h.onOpenSkill).toHaveBeenCalledWith(model.skills[0]);
        expect(screen.getByText("2 个助手在用")).toBeInTheDocument();
    });

    it("offers the store when a tab is empty and hides skills when unavailable", () => {
        const h = handlers();
        render(<CapabilityInstalledView model={{ needs: [], apps: [], skills: [] }} skillsAvailable={false} {...h} />);
        expect(screen.queryByRole("tab")).not.toBeInTheDocument();
        fireEvent.click(screen.getByRole("button", { name: "去「发现」看看" }));
        expect(h.onBrowse).toHaveBeenCalledWith("apps");
    });
});
