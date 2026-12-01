import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import ChatSidebar from "./ChatSidebar";

const platformState = vi.hoisted(() => ({ platform: "windows" as string }));
vi.mock("@/hooks/use-platform", async (importOriginal) => ({
    ...(await importOriginal<typeof import("@/hooks/use-platform")>()),
    usePlatform: () => platformState.platform,
}));

const todos = [{ content: "整理纪要", status: "pending" as const, activeForm: "整理纪要" }];

describe("ChatSidebar window controls", () => {
    beforeEach(() => {
        platformState.platform = "windows";
    });

    it("should carry the Windows window controls in its header only while expanded", () => {
        const onExpandChange = vi.fn();
        render(<ChatSidebar todos={todos} artifacts={[]} contextItems={[]} conversationId="1"
            showWindowControls onExpandChange={onExpandChange} />);

        const header = document.querySelector('[data-aipp-slot="chat-inline-sidebar-header"]') as HTMLElement;
        expect(header).toHaveAttribute("data-tauri-drag-region");
        expect(document.querySelector('[data-aipp-slot="chat-inline-sidebar-title"]')).toHaveAttribute("data-tauri-drag-region");
        expect(screen.getByTitle("收起")).not.toHaveAttribute("data-tauri-drag-region");
        expect(header).toContainElement(screen.getByRole("button", { name: "关闭" }));

        fireEvent.click(screen.getByTitle("收起"));
        // 收起后由会话标题栏显示按钮（见 ConversationUI.showWindowControls）
        expect(screen.queryByRole("button", { name: "关闭" })).toBeNull();
        expect(onExpandChange).toHaveBeenLastCalledWith(false, expect.any(Number));
    });

    it("should not draw window controls when it is not at the window corner", () => {
        render(<ChatSidebar todos={todos} artifacts={[]} contextItems={[]} conversationId="1" />);
        expect(screen.queryByRole("button", { name: "关闭" })).toBeNull();
        expect(document.querySelector('[data-aipp-slot="chat-inline-sidebar-header"]')).not.toHaveAttribute("data-tauri-drag-region");
        expect(document.querySelector('[data-aipp-slot="chat-inline-sidebar-title"]')).not.toHaveAttribute("data-tauri-drag-region");
    });
});

/** 会话区宽度：ChatSidebar 量的是自己的父元素。 */
function conversationArea(width: number) {
    const area = document.createElement("div");
    area.className = "relative flex";
    Object.defineProperty(area, "clientWidth", { get: () => width, configurable: true });
    document.body.appendChild(area);
    return area;
}

describe("ChatSidebar layout", () => {
    beforeEach(() => {
        platformState.platform = "macos";
        vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
    });
    afterEach(() => {
        vi.unstubAllGlobals();
        document.body.innerHTML = "";
    });

    const artifacts = [{ id: "a", title: "周报预览", language: "html" }];

    it("should auto-expand beside a wide conversation", () => {
        render(<ChatSidebar todos={todos} artifacts={[]} contextItems={[]} conversationId="1" />, { container: conversationArea(1000) });
        expect(document.querySelector('[data-aipp-slot="chat-inline-sidebar-expanded"]')).not.toBeNull();
        expect(document.querySelector('[data-aipp-slot="chat-inline-sidebar-overlay"]')).toBeNull();
    });

    it("should float over a narrow conversation and dismiss after acting on an item", () => {
        const onArtifactClick = vi.fn();
        render(<ChatSidebar todos={todos} artifacts={artifacts} contextItems={[]} conversationId="1" onArtifactClick={onArtifactClick} />,
            { container: conversationArea(600) });
        // 窄时不自动展开，免得盖住会话
        expect(document.querySelector('[data-aipp-slot="chat-inline-sidebar-expanded"]')).toBeNull();

        fireEvent.click(screen.getByRole("button", { name: "展开会话详情" }));
        expect(document.querySelector('[data-aipp-slot="chat-inline-sidebar-overlay"]')).not.toBeNull();
        fireEvent.click(document.querySelector('[data-aipp-slot="chat-inline-sidebar-backdrop"]')!);
        expect(document.querySelector('[data-aipp-slot="chat-inline-sidebar-overlay"]')).toBeNull();

        fireEvent.click(screen.getByRole("button", { name: "展开会话详情" }));
        fireEvent.click(screen.getByRole("button", { name: "周报预览" }));
        expect(onArtifactClick).toHaveBeenCalledWith(artifacts[0]);
        expect(document.querySelector('[data-aipp-slot="chat-inline-sidebar-overlay"]')).toBeNull();
    });
});
