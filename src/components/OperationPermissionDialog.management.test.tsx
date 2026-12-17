import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import { OperationPermissionDialog } from "./OperationPermissionDialog";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
describe("management approval",()=>{
 it("should offer only one-time approval when action parameters require consent",()=>{
  const decide=vi.fn();
  render(<OperationPermissionDialog request={{request_id:"one",operation:"superadmin_execute",path:'{"recipient":"example","resource":"file"}',conversation_id:7}} isOpen onDecision={decide}/>);
  expect(screen.getByText(/5 分钟后失效/)).toBeTruthy();
  expect(screen.queryByText("本会话允许")).toBeNull();
  expect(screen.queryByText("添加到助手工作区")).toBeNull();
  expect(screen.queryByText("加入全局白名单")).toBeNull();
  fireEvent.click(screen.getByText("允许一次"));expect(decide).toHaveBeenCalledWith("one","allow");
 });
});

function approval(action: string, args: object, resource: object) {
    const path = JSON.stringify({ 动作: action, 参数: args, 操作对象: resource, 工作会话: 9, 有效期: "5分钟，仅本次" });
    return { request_id: "manage", operation: "superadmin_execute", assistant_name: "总管家", path };
}

describe("管家管理审批", () => {
    it("should distinguish the target and show effective permissions when an override is removed", async () => {
        mockInvokeHandler("get_assistants", () => [{ id: 6, name: "编辑助手" }]);
        const request = approval("assistant.patch_agent_permissions", {
            assistant_id: 6, set: { acp_working_directory: "/docs", codex_sandbox: "workspace-write" },
            remove: ["codex_approval_policy"],
        }, {
            before: { assistant_id: 6, permissions: { codex_sandbox: "read-only", codex_approval_policy: "untrusted", codex_approvals_reviewer: "user" } },
            after: { assistant_id: 6, permissions: { codex_sandbox: "workspace-write", codex_approval_policy: "on-request",
                codex_approvals_reviewer: "user", acp_working_directory: "/docs", agent_workspace: "/docs" } },
        });
        const decide = vi.fn();
        render(<OperationPermissionDialog request={request} isOpen onDecision={decide} />);
        expect(screen.getByRole("heading")).toHaveTextContent("允许修改助手权限吗？总管家");
        expect(await screen.findByText("编辑助手")).toBeVisible();
        expect(screen.getByText("#6")).toBeVisible();
        for (const label of ["只读", "工作区可写", "只读免审", "按需询问", "恢复继承", "工作目录授予的信任范围"]) {
            expect(screen.getByText(label)).toBeVisible();
        }
        expect(screen.queryByText("审批方式")).toBeNull();
        expect(screen.getByText(/持续生效/)).toBeVisible();
        expect(screen.getByText(request.path)).not.toBeVisible();
        fireEvent.click(screen.getByText("请求详情"));
        expect(screen.getByText(request.path)).toBeVisible();
        fireEvent.click(screen.getByText("允许一次"));
        expect(decide.mock.calls).toEqual([["manage", "allow"]]);
    });

    it("should show the requested and trusted paths when the workspace is normalized", async () => {
        mockInvokeHandler("get_assistants", () => []);
        const request = approval("assistant.grant_workspace", { assistant_id: 6, path: "/alias" }, {
            before: { assistant_id: 6, workspace_paths: ["/old"] },
            after: { assistant_id: 6, workspace_paths: ["/old", "/real"] },
        });
        render(<OperationPermissionDialog inline request={request} isOpen onDecision={vi.fn()} />);
        expect(await screen.findByText("#6")).toBeVisible();
        expect(screen.getByText("/alias")).toBeVisible();
        expect(screen.getByText("/real 及其子目录")).toBeVisible();
        expect(screen.getByText("1 个 → 2 个")).toBeVisible();
        expect(screen.getAllByRole("button").map(button => button.textContent)).toEqual(["拒绝", "允许一次"]);
    });

    it.each([
        ["conversation.delete", { conversation_id: 7 }, { conversation_id: 7, message_count: 31 }, "31 条", "无法撤销"],
        ["schedule.delete", { task_id: 7 }, { id: 7, schedule_expr: "0 9 * * *" }, "0 9 * * *", "运行记录"],
    ] as const)("should identify the target and irreversible effects when approving %s", (action, args, target, detail, impact) => {
        const request = approval(action, args, { _type: action, approved_resource: { name: "每日摘要", ...target } });
        const decide = vi.fn();
        render(<OperationPermissionDialog request={request} isOpen onDecision={decide} />);
        expect(screen.getByText("每日摘要")).toBeVisible();
        expect(screen.getByText(detail)).toBeVisible();
        expect(screen.getByText(new RegExp(impact))).toBeVisible();
        fireEvent.click(screen.getByText("拒绝"));
        expect(decide.mock.calls).toEqual([["manage", "deny"]]);
    });

    it("should show the raw request when the preview fails or the target differs", () => {
        const request = approval("assistant.grant_workspace", { assistant_id: 6 }, { error: "目录不存在" });
        const ui = (value: typeof request) => <OperationPermissionDialog request={value} isOpen onDecision={vi.fn()} />;
        const { rerender } = render(ui(request));
        expect(screen.getByRole("alert")).toHaveTextContent("目录不存在");
        expect(screen.getByText(request.path)).toBeVisible();
        const mismatch = approval("schedule.delete", { task_id: 1 }, { _type: "schedule.delete", approved_resource: { id: 2, name: "其他任务" } });
        rerender(ui(mismatch));
        expect(screen.getByText(mismatch.path)).toBeVisible();
        expect(screen.queryByText("其他任务")).toBeNull();
    });
});
