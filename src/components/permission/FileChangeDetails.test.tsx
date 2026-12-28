import userEvent from "@testing-library/user-event";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { AcpPermissionDialog, type AcpPermissionRequest, OperationPermissionDialog } from "../OperationPermissionDialog";
import { ComposerPermissionSlot } from "../conversation/ComposerPermissionSlot";
import { describeToolCall } from "./toolCallView";

const request: AcpPermissionRequest = {
    request_id: "change-1", assistant_name: "AI 自媒体编辑", agent_kind: "antigravity",
    conversation_id: 15, title: "File C:/docs/guide.md", tool_call_id: "edit-1",
    parameters: JSON.stringify({ Path: "C:\\docs\\guide.md", Target: "4. **保留**", Replacement: "4. **保留**\n5. 新增" }),
    options: [{ option_id: "once", kind: "allow_once", name: "accept" }, { option_id: "deny", kind: "reject_once", name: "reject" }],
    review: { verdict: "risky", reason: "自动审核认为需要人工确认：需人工确认（安全概率 95%，用户授权 22% 低于阈值 90%，分类：对外或持久化变更操作）" },
};

describe("file permission review", () => {
    it("shows the same edit and scope after moving between assistants", () => {
        const decide = vi.fn();
        const ui = (id: number) => <>
            <ComposerPermissionSlot conversationIds={id} placement="bottom" />
            <AcpPermissionDialog request={request} isOpen onDecision={decide} />
        </>;
        const { rerender } = render(ui(12));
        expect(screen.getByRole("heading")).toHaveTextContent("允许修改文件吗？AI 自媒体编辑 · Antigravity");
        expect(screen.getByText("guide.md")).toBeVisible();
        expect(screen.getByText("+1 行")).toBeVisible();
        expect(screen.getByText("保留")).toBeVisible();
        expect(screen.getByText("5. 新增")).toBeVisible();
        expect(screen.getByRole("status")).toHaveTextContent("自动审核未能确认授权");
        expect(screen.getByText(request.title!).closest("details")).not.toHaveAttribute("open");
        fireEvent.click(screen.getByText("请求详情"));
        expect(screen.getByText(request.review!.reason)).toBeVisible();
        expect(screen.getByText(request.parameters!)).toBeVisible();
        rerender(ui(15));
        expect(screen.queryByRole("alertdialog")).toBeNull();
        expect(screen.getByText("5. 新增")).toBeVisible();
        fireEvent.click(screen.getByText("允许一次"));
        expect(decide.mock.calls).toEqual([["change-1", "once", false]]);
    });

    it("navigates a complete batch, expands a long hunk and approves the original request once", async () => {
        const user = userEvent.setup();
        const decide = vi.fn();
        const parameters = JSON.stringify({ files: [
            { path: "/a/readme.md", edits: [
                { old_string: "a\nkeep\nb", new_string: "A\nkeep\nB", line: 12 },
                { old_string: "c", new_string: Array.from({ length: 14 }, (_, i) => "新增" + i).join("\n") },
            ] },
            { path: "/b/other.md", before: ["删除本行"], after: [] },
        ] });
        render(<AcpPermissionDialog request={{ ...request, title: "MultiEdit", parameters }} isOpen onDecision={decide} />);
        expect(screen.getByText("共 4 处修改")).toBeVisible();
        expect(screen.getByText("+16 行")).toBeVisible();
        expect(screen.getByText("−4 行")).toBeVisible();
        expect(screen.getByLabelText("上一处修改")).toBeDisabled();
        fireEvent.click(screen.getByLabelText("下一处修改"));
        expect(screen.getByLabelText("选择修改位置")).toHaveTextContent("第 14 行");
        expect(screen.getByText("B")).toBeVisible();
        await user.click(screen.getByLabelText("选择修改位置"));
        await user.click(await screen.findByRole("option", { name: "修改 3" }));
        expect(screen.queryByText("新增13")).toBeNull();
        fireEvent.click(screen.getByText("展开剩余 11 行"));
        expect(screen.getByText("新增13")).toBeVisible();
        fireEvent.click(screen.getByLabelText("下一处修改"));
        expect(screen.getByText("删除本行")).toBeVisible();
        expect(screen.getByLabelText("下一处修改")).toBeDisabled();
        await user.click(screen.getByLabelText("选择文件"));
        await user.click(await screen.findByRole("option", { name: /readme\.md/ }));
        expect(screen.getByText("1 / 4")).toBeVisible();
        expect(decide).not.toHaveBeenCalled();
        fireEvent.click(screen.getByText("允许全部 4 处"));
        expect(decide.mock.calls).toEqual([["change-1", "once", false]]);
    });

    it("does not infer edits from file titles, incomplete batches, conflicting paths or unrelated tools", () => {
        const edit = { old_string: "before", new_string: "" };
        expect(describeToolCall("File a", { Path: "a" }).changes).toBeUndefined();
        expect(describeToolCall("File b", { Path: "a", ...edit }).changes).toBeUndefined();
        expect(describeToolCall("upload", { path: "a", ...edit }).changes).toBeUndefined();
        expect(describeToolCall("MultiEdit", { file_path: "a", edits: [edit, { old_string: "partial" }] }).changes).toBeUndefined();
        expect(describeToolCall("Edit", { path: "a", ...edit, extra: "important" }).changes).toBeUndefined();
        expect(describeToolCall("Edit", { path: "a", old_string: "x", new_string: "x\n" }).changes).toBeUndefined();
    });

    it("keeps replace-all scope visible and does not invent match counts", () => {
        const parameters = JSON.stringify({ tool_name: "Edit", input: {
            file_path: "/a", old_string: "remove", new_string: "", replace_all: true,
        } });
        render(<AcpPermissionDialog request={{ ...request, agent_kind: "claude_sdk", parameters }} isOpen onDecision={vi.fn()} />);
        expect(screen.getByText(/实际数量取决于文件内容/)).toBeVisible();
        expect(screen.queryByText("−1 行")).toBeNull();
        expect(screen.getByText("remove")).toBeVisible();
    });

    it("distinguishes same-name files and keeps a risk warning in view", async () => {
        const user = userEvent.setup();
        const parameters = JSON.stringify({ edits: ["/left/a.ts", "/right/a.ts"].map(path => ({
            path, oldText: "before", newText: "after",
        })) });
        const review = { verdict: "risky", reason: "需人工确认（安全概率 55% 低于阈值 90%，用户授权 22% 低于阈值 90%，分类：对外或持久化变更操作）" };
        render(<AcpPermissionDialog request={{ ...request, agent_kind: "pi", title: "允许 Pi 使用 edit", parameters, review }} isOpen onDecision={vi.fn()} />);
        await user.click(screen.getByLabelText("选择文件"));
        expect(screen.getByRole("option", { name: "/left/a.ts · 1 处" })).toBeInTheDocument();
        expect(screen.getByRole("option", { name: "/right/a.ts · 1 处" })).toBeInTheDocument();
        await user.keyboard("{Escape}");
        expect(screen.getByRole("status")).toHaveTextContent(review.reason);
    });

    it("keeps an external destination and payload visible without changing the decision on retry", () => {
        const decide = vi.fn();
        const external = { ...request, title: "mcp__GitHub__create_issue",
            parameters: JSON.stringify({ repo: "example", title: "fix", body: "details" }) };
        const { rerender } = render(<AcpPermissionDialog isOpen request={external} isSubmitting onDecision={decide} />);
        expect(screen.getByRole("heading")).toHaveTextContent("允许创建 GitHub 议题吗？");
        expect(screen.getByText("create_issue")).toBeVisible();
        expect(screen.getByText("example")).toBeVisible();
        expect(screen.getByText("details")).toBeVisible();
        expect(screen.getByText("允许一次")).toBeDisabled();
        rerender(<AcpPermissionDialog isOpen request={external} errorMessage="提交失败" onDecision={decide} />);
        expect(screen.getByText("提交失败")).toBeVisible();
        fireEvent.click(screen.getByText("拒绝"));
        expect(decide.mock.calls).toEqual([["change-1", "deny", false]]);
    });

    it("keeps management permission one-time only and shows the actual approval scope", () => {
        const decide = vi.fn();
        render(<OperationPermissionDialog request={{ request_id: "manage", operation: "superadmin_execute",
            assistant_name: "总管家", path: "添加目录 /project" }} isOpen onDecision={decide} />);
        expect(screen.getByText("添加目录 /project")).toBeVisible();
        expect(screen.getByText(/5 分钟后失效/)).toBeVisible();
        expect(screen.queryByText("本会话允许")).toBeNull();
        fireEvent.click(screen.getByText("允许一次"));
        expect(decide).toHaveBeenCalledWith("manage", "allow");
    });
});
