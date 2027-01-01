import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { emit } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { toast } from "sonner";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import type { ArtifactVersionRef } from "@/data/ArtifactCollection";
import ArtifactPreviewWindow from "@/windows/ArtifactPreviewWindow";
import ChatArtifactPane from "./artifact/ChatArtifactPane";
import { artifactPreviewTarget, enableArtifactPane, useArtifactPaneOpen } from "./artifact/artifactPane";
import EmbeddedArtifactPreview from "./EmbeddedArtifactPreview";

vi.mock("@/hooks/useTheme", () => ({ useTheme: () => ({ resolvedTheme: "light" }) }));
vi.mock("@/components/artifact/MarkdownPreview", () => ({ default: ({ code }: { code: string }) => <p>{code}</p> }));
vi.mock("@/components/window/WindowTitleBar", () => ({ WindowControls: () => null, useMacOverlayTitleBar: () => false, useCustomWindowControls: () => false, useFramelessTitleBar: () => false, dragRegionProps: () => ({}) }));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
    getCurrentWebviewWindow: () => ({ label: "artifact_preview", onCloseRequested: async () => () => {} }),
}));
vi.mock("sonner", () => ({ toast: { error: vi.fn(), success: vi.fn() } }));

const firstVersion: ArtifactVersionRef = { conversation_id: 7, artifact_key: "ledger", version: 1 };

function PreviewWindows() {
    return useArtifactPaneOpen() ? <ChatArtifactPane /> : <ArtifactPreviewWindow />;
}

async function showVersion(version: number) {
    const request_id = `preview-${version}`;
    await emit("artifact-preview-reset", { request_id });
    await emit("artifact-preview-data", {
        ...firstVersion, version, request_id, type: "markdown", original_code: `版本 ${version} 正文`,
        db_id: `db-${version}`, read_only: version === 1, entry_file: "ledger.md",
    });
}

describe("opening an embedded Artifact in its own window", () => {
    beforeEach(() => {
        vi.clearAllMocks();
        const storage = new Map<string, string>();
        vi.stubGlobal("localStorage", {
            getItem: (key: string) => storage.get(key) ?? null,
            setItem: (key: string, value: string) => storage.set(key, value),
            removeItem: (key: string) => storage.delete(key),
        });
        mockInvokeHandler("list_artifact_versions", () => [2, 1].map(version => ({ version, created_at: "2026-12-01" })));
        mockInvokeHandler("artifact_get_assistants", () => []);
        mockInvokeHandler("artifact_autofill_unavailable_reason", () => null);
        mockInvokeHandler("save_artifact_to_collection", () => 1);
    });
    afterEach(() => {
        enableArtifactPane(false);
        clearAllMockHandlers();
        vi.unstubAllGlobals();
    });

    it("should open and collect v1 when the pane switched away from the latest v2", async () => {
        const user = userEvent.setup();
        let openedVersion = 2;
        mockInvokeHandler("run_artifacts", args => showVersion(Number(args?.version)));
        mockInvokeHandler("restore_artifact_preview", () => null);
        mockInvokeHandler("pop_out_artifact_preview", args => {
            const source = args?.previewVersion as ArtifactVersionRef | undefined;
            openedVersion = source?.version ?? 2;
            return "";
        });
        enableArtifactPane(true);
        artifactPreviewTarget(1100);
        render(<PreviewWindows />);
        await act(() => showVersion(2));
        await act(() => emit("artifact-manifest-updated", { conversation_id: 7 }));
        expect(invoke).toHaveBeenCalledWith("restore_artifact_preview", { sourceWindow: "chat_ui", followLatest: true });
        await user.click(await screen.findByRole("button", { name: "切换版本" }));
        await user.click(await screen.findByRole("menuitem", { name: /v1/ }));
        expect(await screen.findByText("版本 1 正文")).toBeVisible();
        vi.mocked(invoke).mockClear();
        await act(() => emit("artifact-manifest-updated", { conversation_id: 7 }));
        expect(invoke).not.toHaveBeenCalledWith("restore_artifact_preview", expect.anything());
        await user.click(screen.getByRole("button", { name: "在预览窗口打开" }));
        expect(invoke).toHaveBeenCalledWith("pop_out_artifact_preview", { sourceWindow: "chat_ui", previewVersion: firstVersion });
        expect(screen.queryByRole("button", { name: "在预览窗口打开" })).not.toBeInTheDocument();
        await act(() => showVersion(openedVersion));
        expect(await screen.findByText("版本 1 正文")).toBeVisible();
        expect(await screen.findByText(/旧版只读/)).toBeVisible();
        await user.click(screen.getByRole("button", { name: "收藏" }));
        await user.type(await screen.findByPlaceholderText("输入 artifact 名称"), "第一版");
        // 填写收藏期间，另一个窗口可能会请求打开其他版本。
        await act(() => showVersion(2));
        await user.click(screen.getByRole("button", { name: /^保存$/ }));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("save_artifact_to_collection", {
            request: expect.objectContaining({ source: firstVersion, code: "版本 1 正文", db_id: "db-1" }),
        }));
    });

    it("should save the active diagram before opening that version in a separate window", async () => {
        const user = userEvent.setup();
        const source = vi.spyOn(HTMLIFrameElement.prototype, "src", "get").mockReturnValue("about:blank");
        try {
            mockInvokeHandler("save_drawio", async () => {
                await emit("artifact-manifest-updated", { conversation_id: 7 });
                return 3;
            });
            mockInvokeHandler("pop_out_artifact_preview", () => "");
            render(<EmbeddedArtifactPreview windowLabel="chat_ui" stopOnWindowClose={false} />);
            await act(() => emit("artifact-preview-data", {
                ...firstVersion, version: 2, type: "drawio", original_code: "<mxfile>before</mxfile>",
                read_only: false, entry_file: "flow.drawio",
            }));
            const frame = await screen.findByTitle("Draw.io") as HTMLIFrameElement;
            act(() => {
                window.dispatchEvent(new MessageEvent("message", {
                    source: frame.contentWindow, origin: "https://embed.diagrams.net",
                    data: JSON.stringify({ event: "autosave", xml: "<mxfile>after</mxfile>" }),
                }));
            });
            await user.click(screen.getByRole("button", { name: "在预览窗口打开" }));
            const dialog = await screen.findByRole("dialog");
            await user.click(within(dialog).getByRole("button", { name: "保存" }));
            await waitFor(() => expect(invoke).toHaveBeenCalledWith("pop_out_artifact_preview", {
                sourceWindow: "chat_ui", previewVersion: { ...firstVersion, version: 3 },
            }));
            expect(invoke).not.toHaveBeenCalledWith("restore_artifact_preview", expect.anything());
            expect(screen.getByTitle("Draw.io")).toBe(frame);
        } finally {
            source.mockRestore();
        }
    });

    it("should keep the preview open when its displayed version has been removed", async () => {
        const onPoppedOut = vi.fn();
        mockInvokeHandler("pop_out_artifact_preview", () => { throw new Error("该 Artifact 版本已不存在"); });
        render(<EmbeddedArtifactPreview windowLabel="sidebar" onPoppedOut={onPoppedOut} stopOnWindowClose={false} />);
        await act(() => showVersion(1));
        await userEvent.setup().click(screen.getByRole("button", { name: "在预览窗口打开" }));
        expect(invoke).toHaveBeenCalledWith("pop_out_artifact_preview", { sourceWindow: "sidebar", previewVersion: firstVersion });
        expect(toast.error).toHaveBeenCalledWith(expect.stringContaining("该 Artifact 版本已不存在"));
        expect(onPoppedOut).not.toHaveBeenCalled();
        expect(screen.getByText("版本 1 正文")).toBeVisible();
    });
});
