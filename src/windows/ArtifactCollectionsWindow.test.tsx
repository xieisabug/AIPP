import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { ConfirmHost } from "@/components/common/ConfirmHost";
import ArtifactCollectionsWindow from "./ArtifactCollectionsWindow";

vi.mock("@tauri-apps/api/core", async () => ({ ...(await import("@/__tests__/mocks/tauri")) }));
vi.mock("@/hooks/useTheme", () => ({ useTheme: () => {} }));
vi.mock("@/components/window/WindowTitleBar", () => ({
    WindowTopBar: () => null,
}));
vi.mock("@/components/ui/emoji-picker", () => ({
    default: ({ value, onChange }: { value: string; onChange: (value: string) => void }) => (
        <input aria-label="图标" value={value} onChange={(event) => onChange(event.target.value)} />
    ),
}));
const chat = vi.hoisted(() => ({ startConversationInChat: vi.fn().mockResolvedValue(undefined), openConversationInChat: vi.fn().mockResolvedValue(undefined) }));
vi.mock("@/utils/openConversationInChat", () => chat);

const source = (version: number) => JSON.stringify({ conversation_id: 7, artifact_key: "timer", version });

function collection() {
    return [
        { id: 1, name: "记账本", icon: "📒", description: "按月记录收支", artifact_type: "react", tags: "财务", created_time: "2026-11-01 00:00:00", last_used_time: "2026-11-20 00:00:00", use_count: 1, source: null },
        { id: 2, name: "番茄钟", icon: "⏱", description: "", artifact_type: "html", tags: "效率", created_time: "2026-11-02 00:00:00", last_used_time: null, use_count: 6, source: source(1) },
        { id: 3, name: "周报模板", icon: "📝", description: "", artifact_type: "markdown", tags: "写作", created_time: "2026-11-03 00:00:00", last_used_time: null, use_count: 3, source: null },
    ];
}

const rowNames = () =>
    Array.from(document.querySelectorAll("[data-aipp-slot='config-list-item']")).map(
        (row) => row.querySelector(".truncate")?.textContent,
    );
const detailTitle = () => document.querySelector("[data-aipp-slot='artifact-collection-overview'] h2")?.textContent;

describe("ArtifactCollectionsWindow", () => {
    beforeEach(() => {
        clearAllMockHandlers();
        // 宽窗口：左列表 + 右详情
        Object.defineProperty(window, "innerWidth", { value: 1400, configurable: true });
        mockInvokeHandler("get_artifacts_collection", collection);
        mockInvokeHandler("get_collection_source_updates", () => [{ id: 2, current_version: 1, latest_version: 3 }]);
        mockInvokeHandler("artifact_get_assistants", () => []);
    });

    it("should group items with a newer source version first and sort the rest by use count", async () => {
        render(<ArtifactCollectionsWindow />);
        await waitFor(() => expect(rowNames()).toEqual(["番茄钟", "周报模板", "记账本"]));
        const groups = document.querySelectorAll("[data-aipp-slot='config-list-group']");
        expect(groups).toHaveLength(2);
        expect(groups[0]).toHaveTextContent("有新版本");
        // 默认选中第一项
        expect(detailTitle()).toBe("番茄钟");
    });

    it("should filter by search text including tags", async () => {
        render(<ArtifactCollectionsWindow />);
        await waitFor(() => expect(rowNames()).toHaveLength(3));
        fireEvent.change(screen.getByRole("searchbox"), { target: { value: "写作" } });
        expect(rowNames()).toEqual(["周报模板"]);
        expect(detailTitle()).toBe("周报模板");
    });

    it("should show details of the selected item and open it", async () => {
        const open = vi.fn();
        mockInvokeHandler("open_artifact_window", open);
        render(<ArtifactCollectionsWindow />);
        await waitFor(() => expect(rowNames()).toHaveLength(3));
        fireEvent.click(screen.getByRole("button", { name: /记账本/ }));
        expect(detailTitle()).toBe("记账本");
        expect(screen.getByLabelText("名称")).toHaveValue("记账本");
        fireEvent.click(screen.getByRole("button", { name: "打开" }));
        expect(open).toHaveBeenCalledWith({ artifactId: 1 });
    });

    it("should update a tool from its source conversation", async () => {
        const update = vi.fn(() => 3);
        mockInvokeHandler("update_collection_from_source", update);
        render(<ArtifactCollectionsWindow />);
        await waitFor(() => expect(detailTitle()).toBe("番茄钟"));
        expect(screen.getByText("原会话已有新版本 v3")).toBeTruthy();

        mockInvokeHandler("get_artifacts_collection", () =>
            collection().map((item) => (item.id === 2 ? { ...item, source: source(3) } : item)),
        );
        mockInvokeHandler("get_collection_source_updates", () => []);
        fireEvent.click(screen.getByRole("button", { name: "更新到 v3" }));

        await waitFor(() => expect(update).toHaveBeenCalledWith({ id: 2 }));
        await waitFor(() => expect(screen.queryByText("原会话已有新版本 v3")).toBeNull());
        expect(document.querySelectorAll("[data-aipp-slot='config-list-group']")).toHaveLength(0);
    });

    it("should go back to the source conversation or start a new one depending on the source", async () => {
        render(<ArtifactCollectionsWindow />);
        await waitFor(() => expect(detailTitle()).toBe("番茄钟"));
        fireEvent.click(screen.getByRole("button", { name: "回到原会话" }));
        expect(chat.openConversationInChat).toHaveBeenCalledWith(7);

        fireEvent.click(screen.getByRole("button", { name: /记账本/ }));
        fireEvent.click(screen.getByRole("button", { name: "在新会话里修改" }));
        expect(chat.startConversationInChat).toHaveBeenCalledWith("#记账本 ");
    });

    it("should save edits against the saved baseline", async () => {
        const save = vi.fn();
        mockInvokeHandler("update_artifact_collection", save);
        render(<ArtifactCollectionsWindow />);
        await waitFor(() => expect(detailTitle()).toBe("番茄钟"));
        const saveButton = screen.getByRole("button", { name: "保存修改" });
        expect(saveButton).toBeDisabled();

        fireEvent.change(screen.getByLabelText("名称"), { target: { value: "专注计时" } });
        expect(saveButton).toBeEnabled();
        await act(async () => {
            fireEvent.click(saveButton);
        });
        expect(save).toHaveBeenCalledWith({
            request: expect.objectContaining({ id: 2, name: "专注计时", db_id: null, assistant_id: null }),
        });
    });

    it("should confirm before deleting from the more menu", async () => {
        const remove = vi.fn();
        mockInvokeHandler("delete_artifact_collection", remove);
        render(<><ArtifactCollectionsWindow /><ConfirmHost /></>);
        await waitFor(() => expect(detailTitle()).toBe("番茄钟"));

        const more = screen.getByRole("button", { name: "更多操作" });
        fireEvent.pointerDown(more, { button: 0, ctrlKey: false });
        fireEvent.click(await screen.findByRole("menuitem", { name: "删除" }));
        const dialog = await screen.findByRole("alertdialog");
        expect(dialog).toHaveTextContent("确定删除「番茄钟」吗？");
        await act(async () => {
            fireEvent.click(within(dialog).getByRole("button", { name: "删除" }));
        });
        expect(remove).toHaveBeenCalledWith({ id: 2 });
    });

    it("should show an empty state when nothing is saved", async () => {
        mockInvokeHandler("get_artifacts_collection", () => []);
        mockInvokeHandler("get_collection_source_updates", () => []);
        render(<ArtifactCollectionsWindow />);
        expect(await screen.findByText("还没有保存的 Artifact")).toBeTruthy();
    });
});
