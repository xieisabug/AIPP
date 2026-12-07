import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { clearAllMockHandlers, invoke, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import ArtifactQuickPanel from "./ArtifactQuickPanel";

vi.mock("@tauri-apps/api/core", async () => ({ ...(await import("@/__tests__/mocks/tauri")) }));

function record(id: number, name: string, extra: Record<string, unknown> = {}) {
    return { id, name, icon: "📦", description: "", artifact_type: "html", created_time: "2026-11-01 00:00:00", use_count: 0, ...extra };
}

async function openPanel() {
    render(
        <ArtifactQuickPanel>
            <button type="button">Artifact</button>
        </ArtifactQuickPanel>,
    );
    await act(async () => {
        fireEvent.click(screen.getByRole("button", { name: "Artifact" }));
    });
}

const itemNames = () =>
    Array.from(document.querySelectorAll("[data-aipp-slot='artifact-quick-panel-item'] .truncate")).map((row) => row.textContent);

describe("ArtifactQuickPanel", () => {
    beforeEach(() => {
        clearAllMockHandlers();
        vi.mocked(invoke).mockClear();
        mockInvokeHandler("prewarm_artifact_windows", () => null);
    });

    it("should prewarm the artifact windows when the panel opens", async () => {
        mockInvokeHandler("get_artifacts_collection", () => []);
        await openPanel();
        expect(vi.mocked(invoke)).toHaveBeenCalledWith("prewarm_artifact_windows");
    });

    it("should list saved artifacts with the most recently used first", async () => {
        mockInvokeHandler("get_artifacts_collection", () => [
            record(1, "记账本", { last_used_time: "2026-11-02 00:00:00" }),
            record(2, "番茄钟", { last_used_time: "2026-11-20 00:00:00" }),
        ]);
        await openPanel();
        await waitFor(() => expect(itemNames()).toEqual(["番茄钟", "记账本"]));
    });

    it("should open an artifact directly and close the panel when clicking it", async () => {
        const open = vi.fn();
        mockInvokeHandler("get_artifacts_collection", () => [record(7, "番茄钟")]);
        mockInvokeHandler("open_artifact_window", open);
        await openPanel();
        fireEvent.click(await screen.findByRole("button", { name: /番茄钟/ }));
        expect(open).toHaveBeenCalledWith({ artifactId: 7 });
        await waitFor(() => expect(document.querySelector("[data-aipp-slot='artifact-quick-panel']")).toBeNull());
    });

    it("should open the management window only from the manage button", async () => {
        const manage = vi.fn();
        mockInvokeHandler("get_artifacts_collection", () => [record(1, "番茄钟")]);
        mockInvokeHandler("open_artifact_collections_window", manage);
        await openPanel();
        await screen.findByRole("button", { name: /番茄钟/ });
        expect(manage).not.toHaveBeenCalled();
        fireEvent.click(screen.getByRole("button", { name: /管理/ }));
        expect(manage).toHaveBeenCalledOnce();
    });

    it("should search when there are many artifacts and open the first match on Enter", async () => {
        const open = vi.fn();
        mockInvokeHandler("get_artifacts_collection", () =>
            ["记账本", "番茄钟", "汇率换算", "周报模板", "架构图", "倒计时", "图表"].map((name, index) => record(index + 1, name)),
        );
        mockInvokeHandler("open_artifact_window", open);
        await openPanel();
        const search = await screen.findByRole("searchbox", { name: "搜索 Artifact" });
        fireEvent.change(search, { target: { value: "汇率" } });
        expect(itemNames()).toEqual(["汇率换算"]);
        fireEvent.keyDown(search, { key: "Enter" });
        expect(open).toHaveBeenCalledWith({ artifactId: 3 });
    });

    it("should not show search for a short list", async () => {
        mockInvokeHandler("get_artifacts_collection", () => [record(1, "番茄钟")]);
        await openPanel();
        await screen.findByRole("button", { name: /番茄钟/ });
        expect(screen.queryByRole("searchbox")).toBeNull();
    });

    it("should show the underlying reason when loading fails", async () => {
        mockInvokeHandler("get_artifacts_collection", () => {
            throw "Database connection failed: locked";
        });
        await openPanel();
        expect(await screen.findByRole("alert")).toHaveTextContent("读取 Artifact 合集失败：Database connection failed: locked");
    });
});
