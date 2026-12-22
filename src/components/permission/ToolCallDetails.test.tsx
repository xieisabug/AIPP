import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { PendingMcpDetails } from "./ToolCallDetails";
import { describeToolCall } from "./toolCallView";

vi.mock("@/hooks/useCodeTheme", () => ({ useCodeTheme: () => ({ resolvedTheme: "light" }) }));

function renderRequest(name: string, args: Record<string, unknown>) {
    const view = describeToolCall(name, args);
    const { container } = render(<div className="prose">
        <PendingMcpDetails view={view} parameters={JSON.stringify(args)} />
    </div>);
    return container.querySelector("dd pre")!;
}

describe("审批卡代码展示", () => {
    it("should highlight PowerShell in execute_bash and preserve the complete request", () => {
        const command = "Get-Process python | Stop-Process -Force;\r\nWrite-Output 'C:\\tmp\\<tag> & test'";
        const pre = renderRequest("execute_bash", { command });
        expect(pre.textContent).toBe(command);
        expect(screen.getByText("Get-Process").style.color).toBeTruthy();
        expect(screen.getByText("'C:\\tmp\\<tag> & test'").style.color).toBeTruthy();
        expect(pre).toHaveClass("text-foreground", "whitespace-pre-wrap");
        fireEvent.click(screen.getByText("请求详情"));
        const raw = screen.getByText(JSON.stringify({ command }));
        expect(raw).toBeVisible();
        expect(raw).toHaveClass("text-foreground");
    });

    it("should cap the height of a long plain-text purpose", () => {
        const purpose = "很长的说明文字\n".repeat(40).trim();
        const view = describeToolCall("custom", { toolSummary: purpose, note: "ok" });
        const { container } = render(<div className="prose">
            <PendingMcpDetails view={view} parameters={JSON.stringify({ note: "ok" })} />
        </div>);
        const block = [...container.querySelectorAll("dd span")].find(el => el.textContent === purpose);
        expect(block).toHaveClass("max-h-48", "overflow-y-auto", "overscroll-contain", "whitespace-pre-wrap");
    });

    it.each([
        ["Bash", { command: "echo '$HOME'" }],
        ["execute_bash", { command: "export FOO=bar" }],
        ["run_command", { CommandLine: "$x = 123", shell: "C:\\bin\\pwsh.exe" }],
        ["custom", { script: "#!/usr/bin/env bash\necho ok" }],
        ["custom", { code: "const x = 42;", language: "ts" }],
        ["write_file", { content: "print('hi')", file_path: "demo.py" }],
    ] as const)("should highlight recognized code in %s", (name, args) => {
        const pre = renderRequest(name, args);
        expect(pre.querySelector(".token[style]")).not.toBeNull();
        expect(pre.textContent).toBe(Object.values(args)[0]);
    });

    it.each([
        { command: "unknown --foo 'bar'" },
        { command: "Get-Process python", shell: "unsupported-shell" },
        { code: "const x = 42;", language: "unrecognized" },
        { content: "plain text", path: "notes.txt" },
    ] as const)("should keep unknown or plain code in the theme foreground", args => {
        const pre = renderRequest("execute_bash", args);
        expect(pre).toHaveClass("text-foreground");
        expect(pre.childElementCount).toBe(0);
        expect(pre.textContent).toBe(Object.values(args)[0]);
    });
});
