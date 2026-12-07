import { act, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { clearAllMockHandlers, invoke, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import ArtifactWindow from "./ArtifactWindow";

vi.mock("@tauri-apps/api/core", async () => ({ ...(await import("@/__tests__/mocks/tauri")) }));
vi.mock("@/hooks/useTheme", () => ({ useTheme: () => {} }));
vi.mock("@/components/artifact/ArtifactViewer", () => ({
    default: ({ title, type }: { title?: string; type: string | null }) => (
        <div data-testid="viewer">{type ? `${title}:${type}` : "empty"}</div>
    ),
}));
vi.mock("../components/EnvironmentInstallDialog", () => ({ default: () => null }));

const bus = vi.hoisted(() => ({
    handlers: new Map<string, Set<(event: { payload: unknown }) => void>>(),
    emitted: [] as string[],
    closeRequested: vi.fn(),
}));
vi.mock("@tauri-apps/api/event", () => ({
    listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
        if (!bus.handlers.has(name)) bus.handlers.set(name, new Set());
        bus.handlers.get(name)!.add(handler);
        return () => bus.handlers.get(name)?.delete(handler);
    }),
    emit: vi.fn(async (name: string) => {
        bus.emitted.push(name);
    }),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
    getCurrentWebviewWindow: () => ({ label: "artifact", onCloseRequested: bus.closeRequested }),
}));

function fire(name: string, payload: unknown = null) {
    act(() => {
        bus.handlers.get(name)?.forEach((handler) => handler({ payload }));
    });
}

describe("ArtifactWindow", () => {
    beforeEach(() => {
        clearAllMockHandlers();
        bus.handlers.clear();
        bus.emitted.length = 0;
        bus.closeRequested.mockClear();
        vi.mocked(invoke).mockClear();
    });

    it("should not register onCloseRequested so closing only hides the window", async () => {
        render(<ArtifactWindow />);
        await waitFor(() => expect(bus.handlers.has("artifact-window-hidden")).toBe(true));
        expect(bus.closeRequested).not.toHaveBeenCalled();
    });

    it("should stop the runtime and clear content when the window is hidden", async () => {
        const closeReact = vi.fn();
        mockInvokeHandler("close_react_artifact", closeReact);
        render(<ArtifactWindow />);
        await waitFor(() => expect(bus.handlers.has("artifact-data")).toBe(true));

        fire("artifact-data", { id: 3, name: "记账本", type: "react", original_code: "export default function App(){}" });
        expect(screen.getByTestId("viewer")).toHaveTextContent("记账本:react");

        fire("artifact-window-hidden");
        expect(screen.getByTestId("viewer")).toHaveTextContent("empty");
        expect(closeReact).toHaveBeenCalledWith({ artifactId: 3 });
    });

    it("should answer a reset with ready right away when reused", async () => {
        render(<ArtifactWindow />);
        await waitFor(() => expect(bus.handlers.has("artifact-data")).toBe(true));
        fire("artifact-data", { id: 1, name: "番茄钟", type: "html", original_code: "<p>hi</p>" });
        bus.emitted.length = 0;

        fire("artifact-preview-reset", { request_id: null });
        expect(bus.emitted).toContain("artifact-ready");
        fire("artifact-data", { id: 2, name: "周报", type: "markdown", original_code: "# 周报" });
        expect(screen.getByTestId("viewer")).toHaveTextContent("周报:markdown");
    });
});
