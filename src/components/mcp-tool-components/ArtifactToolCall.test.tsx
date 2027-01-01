import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";

const mockInvoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => mockInvoke(...args) }));
const toastError = vi.fn();
vi.mock("sonner", () => ({ toast: { error: (...args: unknown[]) => toastError(...args) } }));

import ArtifactToolCall, { parseShowArtifactError, parseShowArtifactResult } from "./ArtifactToolCall";

const RESULT = JSON.stringify([
    {
        type: "json",
        json: {
            artifact_key: "tools/ledger",
            title: "记账本",
            language: "tsx",
            preview_type: "tsx",
            entry_file: "App.tsx",
            db_id: "ledger",
            assistant_id: 3,
        },
    },
]);

function call(status: string, extra: Record<string, unknown> = {}) {
    return { call_id: 1, conversation_id: 9, status, ...extra } as never;
}

describe("ArtifactToolCall", () => {
    beforeEach(() => {
        mockInvoke.mockReset();
        toastError.mockReset();
    });

    it("should parse stored results and tool errors", () => {
        expect(parseShowArtifactResult(RESULT)?.artifact_key).toBe("tools/ledger");
        expect(parseShowArtifactResult("not json")).toBeNull();
        expect(
            parseShowArtifactError('工具执行错误: [{"type":"text","text":"Artifact entry file does not exist: C:/x/App.tsx"}]'),
        ).toBe("Artifact entry file does not exist: C:/x/App.tsx");
        expect(parseShowArtifactError(undefined)).toBe("未说明原因");
    });

    it("should show progress until the artifact is published", () => {
        render(
            <ArtifactToolCall
                toolName="show_artifact"
                status="executing"
                currentToolCall={call("executing", { parameters: JSON.stringify({ title: "记账本" }) })}
            />,
        );
        expect(screen.getByTestId("artifact-card")).toHaveAttribute("data-state", "running");
        expect(screen.getByText(/记账本/)).toBeInTheDocument();
    });

    it("should offer the latest diagram without changing the published version button", async () => {
        mockInvoke.mockImplementation(async name => name === "list_artifact_versions" ? [{ version: 3 }] : null);
        render(<ArtifactToolCall toolName="show_artifact" status="success" conversationId={9}
            publication={{ artifact_key: "flow", language: "drawio", version: 1 }} />);
        fireEvent.click(await screen.findByText("打开最新版 v3"));
        expect(mockInvoke).toHaveBeenCalledWith("run_artifacts", expect.objectContaining({ version: 3 }));
        await waitFor(() => expect(screen.getByText("打开")).toBeEnabled());
        fireEvent.click(screen.getByText("打开"));
        expect(mockInvoke).toHaveBeenCalledWith("run_artifacts", expect.objectContaining({ version: 1 }));
    });

    it("should flag runtime errors found by the publish check", () => {
        const withErrors = JSON.stringify([
            {
                type: "json",
                json: {
                    artifact_key: "tools/ledger",
                    title: "记账本",
                    preview_type: "react",
                    diagnostics: { status: "errors", errors: ["TypeError: a", "ReferenceError: b"] },
                },
            },
        ]);
        render(
            <ArtifactToolCall
                toolName="show_artifact"
                status="success"
                conversationId={9}
                currentToolCall={call("success", { result: withErrors })}
            />,
        );
        expect(screen.getByText(/运行检查发现 2 个错误/)).toBeInTheDocument();
    });

    it("should not mention the check when it passed", () => {
        render(
            <ArtifactToolCall toolName="show_artifact" status="success" conversationId={9} currentToolCall={call("success", { result: RESULT })} />,
        );
        expect(screen.queryByText(/运行检查/)).toBeNull();
    });

    it("should explain why publishing failed", () => {
        render(
            <ArtifactToolCall
                toolName="show_artifact"
                status="failed"
                currentToolCall={call("failed", { error: '工具执行错误: [{"type":"text","text":"Unsupported artifact language \'py\'"}]' })}
            />,
        );
        expect(screen.getByTestId("artifact-card")).toHaveAttribute("data-state", "failed");
        expect(screen.getByText("Unsupported artifact language 'py'")).toBeInTheDocument();
    });

    it("should open the latest version with its database and assistant bindings", async () => {
        mockInvoke.mockImplementation(async (command: string) => {
            if (command === "list_conversation_artifacts") {
                return [
                    {
                        artifact_key: "tools/ledger",
                        title: "记账本",
                        language: "tsx",
                        preview_type: "tsx",
                        entry_file: "App.tsx",
                        code: "export default function App() { return <div /> }",
                        updated_at: "",
                        db_id: "ledger",
                        assistant_id: 3,
                    },
                ];
            }
            return "ok";
        });
        render(<ArtifactToolCall toolName="show_artifact" status="success" currentToolCall={call("success", { result: RESULT })} />);
        expect(screen.getByText("记账本")).toBeInTheDocument();
        expect(screen.getByText("React · Artifact")).toBeInTheDocument();

        fireEvent.click(screen.getByRole("button", { name: "打开" }));
        await waitFor(() =>
            expect(mockInvoke).toHaveBeenCalledWith("run_artifacts", {
                lang: "tsx",
                inputStr: "export default function App() { return <div /> }",
                conversationId: 9,
                dbId: "ledger",
                assistantId: 3,
                artifactKey: "tools/ledger",
                entryFile: "App.tsx",
            }),
        );
        expect(mockInvoke).toHaveBeenCalledWith("list_conversation_artifacts", { conversationId: 9 });
    });

    it("should open the exact saved version even after it is removed from the sidebar", async () => {
        mockInvoke.mockResolvedValue("ok");
        const versioned = JSON.stringify([
            { type: "json", json: { artifact_key: "tools/ledger", title: "记账本", preview_type: "tsx", version: 3 } },
        ]);
        render(<ArtifactToolCall toolName="show_artifact" status="success" currentToolCall={call("success", { result: versioned })} />);
        expect(screen.getByText(/v3/)).toBeInTheDocument();
        fireEvent.click(screen.getByRole("button", { name: "打开" }));
        await waitFor(() =>
            expect(mockInvoke).toHaveBeenCalledWith("run_artifacts", expect.objectContaining({ artifactKey: "tools/ledger", version: 3 })),
        );
        expect(mockInvoke).not.toHaveBeenCalledWith("list_conversation_artifacts", expect.anything());
        expect(mockInvoke.mock.calls[0][1]).not.toHaveProperty("dbId");
    });

    it("should tell the user when the artifact no longer exists", async () => {
        mockInvoke.mockResolvedValue([]);
        render(<ArtifactToolCall toolName="show_artifact" status="success" currentToolCall={call("success", { result: RESULT })} />);
        fireEvent.click(screen.getByRole("button", { name: "打开" }));
        await waitFor(() => expect(toastError).toHaveBeenCalledWith("找不到 Artifact「记账本」，可能已被删除"));
        expect(mockInvoke).not.toHaveBeenCalledWith("run_artifacts", expect.anything());
    });
});
