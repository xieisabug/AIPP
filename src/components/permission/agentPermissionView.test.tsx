import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { AcpPermissionDialog } from "../OperationPermissionDialog";
import { acpToolView, openCodeToolView } from "./agentPermissionView";

const pair = { path: "/docs/demo.md", oldText: "原文", newText: "新内容" };
const diff = { type: "diff", ...pair };
const options = [{ option_id: "once", kind: "allow_once", name: "Once" }];
const request = { request_id: "r1", agent_kind: "acp", tool_call_id: "t1", options };

describe("通用 ACP 权限请求", () => {
    it("should retain line numbers and the original request when showing an edit from rawInput", () => {
        const parameters = JSON.stringify({ kind: "edit", rawInput: pair, locations: [{ path: pair.path, line: 12 }], content: [] });
        render(<AcpPermissionDialog isOpen request={{ ...request, title: "edit", parameters }} onDecision={vi.fn()} />);
        expect(screen.getByText("demo.md")).toBeVisible();
        expect(screen.getByText("原文")).toBeVisible();
        expect(screen.getByText("新内容")).toBeVisible();
        expect(screen.getByText("/docs/demo.md · 第 12 行")).toBeVisible();
        fireEvent.click(screen.getByText("请求详情"));
        expect(screen.getByText(parameters)).toBeVisible();
    });

    it("should navigate a batch and identify new files when ACP supplies only diffs", () => {
        const parameters = JSON.stringify({ kind: "edit", rawInput: null, locations: [], content: [
            diff, { type: "diff", path: "/docs/new.md", newText: "附录正文" },
            { type: "content", content: { type: "text", text: "补充说明" } },
        ] });
        const decide = vi.fn();
        render(<AcpPermissionDialog isOpen request={{ ...request, title: "更新文档", parameters }} onDecision={decide} />);
        expect(screen.getByRole("heading")).toHaveTextContent("允许修改 2 个文件吗？");
        expect(screen.getByText("新建文件")).toBeVisible();
        expect(screen.getByText("补充说明")).toBeVisible();
        fireEvent.click(screen.getByLabelText("下一处修改"));
        expect(screen.getByText("附录正文")).toBeVisible();
        fireEvent.click(screen.getByText("允许全部 2 处"));
        expect(decide.mock.calls).toEqual([["r1", "once", false]]);
    });

    it("should show the command and directory when reviewing an execution request", () => {
        const parameters = JSON.stringify({ kind: "execute", rawInput: { command: "npm test", cwd: "/repo" }, content: null, locations: null });
        render(<AcpPermissionDialog inline isOpen request={{ ...request, parameters }} onDecision={vi.fn()} />);
        expect(screen.getByText("npm test")).toBeVisible();
        expect(screen.getByText("/repo")).toBeVisible();
        expect(screen.queryByText("rawInput")).toBeNull();
    });

    it.each([
        { rawInput: { path: pair.path, newText: "缺原文" } },
        { rawInput: { ...pair, command: "other" }, content: [diff] },
        { rawInput: pair, content: [{ ...diff, path: "/other" }] },
        { rawInput: pair, locations: [{ path: "/other" }] },
        { rawInput: null, content: [diff, { type: "diff", path: "/other" }] },
        { rawInput: pair, kind: "delete" },
    ])("should omit partial comparisons when edit evidence is incomplete or conflicting %#", data => {
        const view = acpToolView("edit", { kind: "edit", ...data });
        expect(view).toBeDefined();
        expect(view?.changes).toBeUndefined();
        expect(view!.args.length + view!.context!.length).toBeGreaterThan(0);
    });
});

describe("OpenCode 权限请求", () => {
    const envelope = { id: "p1", sessionID: "s1", permission: "edit", metadata: pair, patterns: [pair.path], always: ["/docs/*"] };
    it("should show both scopes and keep the original option when remembering an OpenCode rule", () => {
        const decide = vi.fn();
        render(<AcpPermissionDialog isOpen request={{ ...request, agent_kind: "opencode", title: "edit",
            parameters: JSON.stringify(envelope), options: [...options, { kind: "allow_always", option_id: "always", name: "Always" }],
        }} onDecision={decide} />);
        expect(screen.getByText("demo.md")).toBeVisible();
        expect(screen.getByText("本次范围")).toBeVisible();
        expect(screen.getByText("/docs/*")).toBeVisible();
        fireEvent.click(screen.getByText("允许并记住规则"));
        expect(decide.mock.calls).toEqual([["r1", "always", false]]);
    });

    it("should preserve patches and unknown fields when unpacking only OpenCode envelopes", () => {
        const view = openCodeToolView("edit", { ...envelope, metadata: { filePath: "/a", diff: "@@ -1 +1 @@" }, extra: 1 });
        expect(view?.changes).toBeUndefined();
        expect(view?.args).toContainEqual(["diff", "@@ -1 +1 @@"]);
        expect(view?.context?.at(-1)?.[1]).toContain("extra");
        expect(openCodeToolView("edit", { metadata: pair })).toBeUndefined();
    });
});
