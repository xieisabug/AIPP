import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import CapabilityCard, { cardPresentation } from "./CapabilityCard";
import type { StoreCard } from "./storeTypes";

const base: StoreCard = {
    id: "notion", kind: "pack", tab: "apps", name: "Notion", publisher: "Notion Labs", description: "读写 Notion 页面和数据库。",
    icon: null, icon_dark: null, source: { repo: "openai/plugins", git_ref: "main", path: "plugins/notion" }, category: "productivity",
    featured_rank: 1, published_at: "2026-12-01", skill_count: 3, connector_count: 1, version: "1.0.0",
};
const skill: StoreCard = { ...base, id: "remotion", kind: "skill", tab: "skills", name: "Remotion Skills", publisher: "Remotion", skill_count: 0, connector_count: 0, source: null };

describe("cardPresentation", () => {
    it("follows the design table for apps", () => {
        expect(cardPresentation(base, { phase: "available" })).toMatchObject({ typeLabel: "应用", note: "含 3 个技能", action: { label: "安装", style: "primary" } });
        expect(cardPresentation({ ...base, kind: "app", skill_count: 0 }, { phase: "available" }).action.label).toBe("连接");
        expect(cardPresentation(base, { phase: "update" })).toMatchObject({ note: "工具有更新", action: { label: "查看更新", style: "outline" } });
        expect(cardPresentation(base, { phase: "unconnected" })).toMatchObject({ note: "未连接", action: { label: "连接", style: "primary" } });
        expect(cardPresentation(base, { phase: "connected", inUse: 2 })).toMatchObject({ note: "已连接 · 2 个助手在用", action: { label: "已连接", style: "done" } });
    });

    it("follows the design table for skills", () => {
        expect(cardPresentation(skill, { phase: "available" })).toMatchObject({ typeLabel: "技能", note: "Remotion", action: { label: "安装" } });
        expect(cardPresentation(skill, { phase: "installed" })).toMatchObject({ note: "0 个助手在用", action: { label: "已安装", style: "done" } });
        // A skills-only pack lives on the skills tab and reads as a skill.
        expect(cardPresentation({ ...base, tab: "skills", connector_count: 0 }, { phase: "installed", inUse: 1 }).typeLabel).toBe("技能");
    });

    it("shows install progress and the waiting-for-connection step", () => {
        expect(cardPresentation(base, { phase: "installing", progress: { done: 2, total: 3 } }).action).toEqual({ label: "正在安装 2/3", style: "outline", disabled: true });
        expect(cardPresentation(base, { phase: "installing", progress: { done: 0, total: 1 } }).action.label).toBe("正在安装");
        expect(cardPresentation(base, { phase: "waiting" }).action).toEqual({ label: "等待连接", style: "outline", disabled: false });
    });
});

describe("CapabilityCard", () => {
    it("opens the detail from the card and runs the primary action separately", () => {
        const onOpen = vi.fn();
        const onPrimary = vi.fn();
        render(<CapabilityCard card={base} state={{ phase: "available" }} categoryName="效率与协作" onOpen={onOpen} onPrimary={onPrimary} />);
        expect(screen.getByText("应用 · 效率与协作")).toBeTruthy();
        fireEvent.click(screen.getByRole("button", { name: "安装" }));
        expect(onPrimary).toHaveBeenCalledTimes(1);
        expect(onOpen).not.toHaveBeenCalled();
        fireEvent.click(screen.getByRole("button", { name: "查看 Notion" }));
        expect(onOpen).toHaveBeenCalledTimes(1);
    });

    it("falls back to opening the detail and disables the button while installing", () => {
        const onOpen = vi.fn();
        const { rerender } = render(<CapabilityCard card={skill} state={{ phase: "installed" }} onOpen={onOpen} />);
        fireEvent.click(screen.getByRole("button", { name: "已安装" }));
        expect(onOpen).toHaveBeenCalledTimes(1);
        rerender(<CapabilityCard card={skill} state={{ phase: "installing", progress: { done: 1, total: 2 } }} onOpen={onOpen} />);
        expect((screen.getByRole("button", { name: "正在安装 1/2" }) as HTMLButtonElement).disabled).toBe(true);
    });
});
