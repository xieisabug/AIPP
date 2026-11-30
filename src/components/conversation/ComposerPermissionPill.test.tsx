import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { ComposerPermissionPill, type PermissionPillGroup } from "./ComposerPermissionPill";
import { CODEX_APPROVAL_POLICIES, CODEX_SANDBOX_MODES } from "@/data/agentPermissions";

const codexGroups: PermissionPillGroup[] = [
    { id: "approval_policy", label: "审批策略", value: "on-request", choices: CODEX_APPROVAL_POLICIES },
    { id: "sandbox", label: "沙箱模式", value: "workspace-write", choices: CODEX_SANDBOX_MODES },
];

describe("ComposerPermissionPill", () => {
    it("should summarize every group on one pill and change a single group from its menu", async () => {
        const onChange = vi.fn();
        const user = userEvent.setup();
        render(<ComposerPermissionPill groups={codexGroups} onChange={onChange} />);

        const pill = screen.getByRole("button", { name: /权限模式/ });
        expect(pill).toHaveTextContent("按需询问 · 工作区可写");
        expect(pill).not.toHaveAttribute("data-risk");

        await user.click(pill);
        expect(screen.getByRole("group", { name: "审批策略" })).toBeInTheDocument();
        expect(screen.getByRole("group", { name: "沙箱模式" })).toBeInTheDocument();
        expect(screen.getByText("从不弹确认，超出沙箱的操作直接失败")).toBeInTheDocument();

        await user.click(screen.getByRole("menuitemradio", { name: /只读免审/ }));
        expect(onChange).toHaveBeenCalledWith("approval_policy", "untrusted");
    });

    it("should flag a risky level and show the planning prefix", () => {
        render(
            <ComposerPermissionPill
                groups={[{ ...codexGroups[1], value: "danger-full-access" }]}
                planning
                onChange={() => {}}
            />,
        );
        const pill = screen.getByRole("button", { name: /权限模式/ });
        expect(pill).toHaveAttribute("data-risk", "high");
        expect(pill).toHaveTextContent(/^确认后完全访问$/);
    });

    it("should show progress while switching and render nothing without groups", () => {
        const { container, rerender } = render(<ComposerPermissionPill groups={codexGroups} switching onChange={() => {}} />);
        expect(screen.getByRole("button", { name: /权限模式/ })).toHaveTextContent("正在切换…");

        rerender(<ComposerPermissionPill groups={[]} onChange={() => {}} />);
        expect(container).toBeEmptyDOMElement();
    });
});
