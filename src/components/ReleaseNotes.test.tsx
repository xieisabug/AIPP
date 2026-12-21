import { StrictMode } from "react";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useForm } from "react-hook-form";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { __resetPlatformCacheForTests } from "@/hooks/use-platform";
import { AboutConfigForm } from "./config/feature/forms/AboutConfigForm";
import ReleaseNotice from "./ReleaseNotes";

const focused = vi.hoisted(() => vi.fn(() => true));
const release = vi.hoisted(() => ({ version: "2.1.0", featured: true }));
vi.mock("@/hooks/useFocusedWindow", () => ({ useFocusedWindow: focused }));
vi.mock("@/data/releaseNotes", async importOriginal => {
    const original = await importOriginal<typeof import("@/data/releaseNotes")>();
    return {
        ...original,
        get installedRelease() {
            return original.prepareRelease({
                version: release.version,
                notes: "- 支持按需授权",
                highlights: release.featured ? {
                    version: "2.1.0",
                    date: "2026-12-18",
                    body: "# 工具授权\n\n常用工具\n## 会话\n\n按需授权\n- 查看说明",
                    cover: "QUlQUA==",
                } : undefined,
                patches: release.version === "2.1.3" ? [
                    { version: "2.1.3", date: "2026-12-21", notes: "- 支持按需授权" },
                    { version: "2.1.1", date: "2026-12-20", notes: "- 修复提醒" },
                ] : [],
            });
        },
    };
});

describe("ReleaseNotice", () => {
    const claim = vi.fn(() => true);
    beforeEach(() => {
        __resetPlatformCacheForTests();
        focused.mockReturnValue(true);
        release.version = "2.1.0";
        release.featured = true;
        claim.mockClear();
        mockInvokeHandler("get_platform", () => "windows");
        mockInvokeHandler("claim_app_release", claim);
    });

    it("should wait for focus and stay closed after dismissal when a preloaded window is shown again", async () => {
        focused.mockReturnValue(false);
        const view = render(<StrictMode><ReleaseNotice /></StrictMode>);
        expect(claim).not.toHaveBeenCalled();
        focused.mockReturnValue(true);
        view.rerender(<StrictMode><ReleaseNotice /></StrictMode>);
        const dialog = within(await screen.findByRole("dialog", { name: "AIPP 更新亮点" }));
        expect(dialog.getByText("v2.1.0")).toBeVisible();
        const date = dialog.getByText("2026-12-18");
        expect(dialog.queryByText(/系列首发/)).toBeNull();
        expect(date).toHaveAttribute("datetime", "2026-12-18");
        expect(date.closest('[data-slot="compact-dialog-header"]')).toContainElement(dialog.getByText("AIPP 更新亮点"));
        expect(dialog.queryByText("版本更新记录")).toBeNull();
        expect(dialog.getByRole("heading", { name: "工具授权" })).toBeVisible();
        expect(dialog.getByText("按需授权")).toBeVisible();
        fireEvent.click(dialog.getByRole("button", { name: "关闭" }));
        focused.mockReturnValue(false);
        view.rerender(<StrictMode><ReleaseNotice /></StrictMode>);
        focused.mockReturnValue(true);
        view.rerender(<StrictMode><ReleaseNotice /></StrictMode>);
        expect(screen.queryByRole("dialog")).toBeNull();
        expect(claim).toHaveBeenCalledTimes(1);
    });

    it("should show the series highlights when upgrading directly to a patch from an older series", async () => {
        release.version = "2.1.3";
        render(<ReleaseNotice />);
        const dialog = within(await screen.findByRole("dialog"));
        expect(dialog.getByText("v2.1 系列")).toBeVisible();
        expect(dialog.getByText("工具授权")).toBeVisible();
        expect(dialog.getByText("2026-12-18")).toBeVisible();
        const history = within(dialog.getByRole("region", { name: "版本更新记录" }));
        expect(history.getAllByRole("heading", { level: 4 }).map(h => h.textContent)).toEqual(["v2.1.3", "v2.1.1"]);
        expect(history.getByText("当前版本").parentElement).toHaveTextContent("v2.1.3");
        expect(history.getByText("2026-12-21")).toHaveAttribute("datetime", "2026-12-21");
        expect(history.getByText("2026-12-20")).toBeVisible();
        expect(history.getByText("支持按需授权")).toBeVisible();
        expect(history.getByText("修复提醒")).toBeVisible();
        expect(history.queryByText("更新内容")).toBeNull();
    });

    it("should stay silent when this series was already seen", async () => {
        release.version = "2.1.3";
        claim.mockReturnValueOnce(false);
        render(<ReleaseNotice />);
        await waitFor(() => expect(claim).toHaveBeenCalledTimes(1));
        expect(screen.queryByRole("dialog")).toBeNull();
    });

    it("should skip the desktop notice and update controls when running on Android", async () => {
        function About() { return <AboutConfigForm form={useForm()} />; }
        const readStatus = vi.fn();
        mockInvokeHandler("get_platform", () => "android");
        mockInvokeHandler("get_app_version", () => release.version);
        mockInvokeHandler("get_app_update_status", readStatus);
        render(<><ReleaseNotice /><About /></>);
        expect(await screen.findByText(release.version)).toBeVisible();
        expect(screen.queryByRole("button", { name: "查看亮点" })).toBeNull();
        expect(claim).not.toHaveBeenCalled();
        expect(readStatus).not.toHaveBeenCalled();
    });

    it("should show short notes without offering or claiming a popup for a legacy release", async () => {
        release.version = "1.9.2";
        release.featured = false;
        function About() { return <AboutConfigForm form={useForm()} />; }
        mockInvokeHandler("get_app_version", () => "1.9.2");
        mockInvokeHandler("get_app_update_status", () => ({ phase: "up_to_date", revision: 1 }));
        render(<><ReleaseNotice /><About /></>);
        expect(await screen.findByText("支持按需授权")).toBeVisible();
        expect(screen.queryByRole("button", { name: "查看亮点" })).toBeNull();
        expect(screen.queryByRole("dialog")).toBeNull();
        expect(claim).not.toHaveBeenCalled();
    });

    it("should reopen the offline highlights from settings when the app is up to date", async () => {
        release.version = "2.1.3";
        function About() { return <AboutConfigForm form={useForm()} />; }
        mockInvokeHandler("get_app_version", () => release.version);
        mockInvokeHandler("get_app_update_status", () => ({ phase: "up_to_date", revision: 1 }));
        render(<About />);
        expect(await screen.findByText("支持按需授权")).toBeVisible();
        expect(screen.queryByText("常用工具")).toBeNull();
        expect(screen.queryByRole("dialog")).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: "查看亮点" }));
        const dialog = within(await screen.findByRole("dialog"));
        expect(dialog.getByText("工具授权")).toBeVisible();
        expect(dialog.getByText("修复提醒")).toBeVisible();
        expect(claim).not.toHaveBeenCalled();
    });
});
