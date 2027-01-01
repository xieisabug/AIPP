import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { clearAllMockHandlers, invoke, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { AcpPermissionDialog } from "../OperationPermissionDialog";
import { ToolGrantsButton } from "./ToolGrants";
import { ApprovalActions } from "./ApprovalActions";

const ctx = { assistant_id: 1, server_id: 2, conversation_id: 3, tool: "generate_speech", fingerprint: "bound" };
const catalog = {
    assistants: [{ id: 1, name: "AI 自媒体编辑" }],
    servers: [{ id: 2, name: "Runway", tools: [
        { name: "generate_speech", fingerprint: "bound", fields: ["model"] },
        { name: "complete_upload", fingerprint: "other", fields: [] },
    ] }],
    rules: [], history: [],
};
const request = {
    request_id: "r1", tool_call_id: "t", agent_kind: "antigravity", conversation_id: 3,
    options: [{ option_id: "once", kind: "allow_once", name: "Allow" }],
};
describe("ToolGrants", () => {
    beforeEach(() => {
        vi.clearAllMocks();
        mockInvokeHandler("tool_grant_context", () => ctx);
        mockInvokeHandler("tool_grant_catalog", () => catalog);
        mockInvokeHandler("save_tool_grants", () => null);
        mockInvokeHandler("revoke_tool_grants", () => null);
    });
    afterEach(clearAllMockHandlers);
    it("should respond once to the original Antigravity request after saving session scope", async () => {
        const choose = vi.fn();
        render(<AcpPermissionDialog request={request} isOpen inline onDecision={choose} />);
        await userEvent.setup().click(await screen.findByText("本会话允许"));
        expect(invoke).toHaveBeenCalledWith("save_tool_grants", { change: {
            assistant_id: 1, server_id: 2, conversation_id: 3, source: { request_id: "r1" },
            tools: [{ name: "generate_speech", conditions: {}, fingerprint: "bound" }],
        } });
        expect(choose).toHaveBeenCalledWith("r1", "once", false);
    });
    it("should keep the current request pending if approval storage failed", async () => {
        mockInvokeHandler("save_tool_grants", () => { throw new Error("连接已变更"); });
        const allow = vi.fn();
        render(<ApprovalActions source={{ call_id: 8 }} actions={[{ role: "allow", onClick: allow }]} />);
        await userEvent.setup().click(await screen.findByText("本会话允许"));
        expect(await screen.findByRole("alert")).toHaveTextContent("连接已变更");
        expect(allow).not.toHaveBeenCalled();
        expect(screen.getByText("允许一次")).toBeEnabled();
    });
    it("should snapshot the checked tools only when a user confirms a batch", async () => {
        const user = userEvent.setup();
        const choose = vi.fn();
        render(<AcpPermissionDialog request={request} isOpen inline onDecision={choose} />);
        await user.click(await screen.findByLabelText("更多授权方式"));
        await user.click(await screen.findByText("选择应用工具…"));
        expect(await screen.findByRole("checkbox", { name: "generate_speech" })).toBeDisabled();
        await user.click(screen.getByText("complete_upload"));
        expect(choose).not.toHaveBeenCalled();
        await user.click(screen.getByText("授权并允许本次"));
        expect(invoke).toHaveBeenCalledWith("save_tool_grants", { change: expect.objectContaining({
            assistant_id: 1, server_id: 2, tools: [
                { name: "generate_speech", fingerprint: "bound", conditions: {} },
                { name: "complete_upload", fingerprint: "other", conditions: {} },
            ],
        }) });
        expect(choose).toHaveBeenCalledTimes(1);
    });
    it.each([false, true])("should expose the interactive shell whitelist only in the assistant's local command tab (task=%s)", async task => {
        const user = userEvent.setup();
        mockInvokeHandler("operation_commands", () => ({ rules: [], history: [] }));
        mockInvokeHandler("shell_grants", () => [{ id: 8, command: "uv run report.py", conversation: 0, uses: 3 }]);
        render(<ToolGrantsButton {...(task ? { taskId: 42 } : { assistantId: 1 })} />);
        await user.click(screen.getByText("操作授权"));
        await user.click(await screen.findByText("本地命令"));
        expect(await screen.findByText("新增命令授权")).toBeVisible();
        if (task) {
            expect(screen.queryByText("命令白名单")).toBeNull();
            expect(invoke).not.toHaveBeenCalledWith("shell_grants", expect.anything());
        } else {
            expect(await screen.findByText("uv run report.py")).toBeVisible();
            expect(screen.getByText(/已放行 3 次/)).toBeVisible();
        }
    });
    it("should show the connection list above the task grant dialog and load the selected tools", async () => {
        const user = userEvent.setup();
        mockInvokeHandler("tool_grant_catalog", () => ({
            ...catalog,
            servers: [...catalog.servers, {
                id: 4, name: "搜索", tools: [{ name: "search", fingerprint: "search", fields: [] }],
            }],
        }));
        render(<ToolGrantsButton taskId={42} />);
        await user.click(screen.getByText("操作授权"));
        await user.click(await screen.findByText("新增授权"));
        const connection = screen.getByRole("combobox", { name: "应用连接" });
        await user.click(connection);
        expect(document.querySelector('[data-slot="dialog-positioner"]')).toHaveClass("z-[200]");
        expect(await screen.findByRole("listbox")).toHaveClass("z-[201]");
        await user.click(screen.getByRole("option", { name: "搜索" }));
        expect(connection).toHaveTextContent("搜索");
        expect(await screen.findByRole("checkbox", { name: "search" })).toBeEnabled();
    });
    it("should save the selected local date and minute above the task grant dialog", async () => {
        vi.useFakeTimers({ toFake: ["Date"] });
        try {
            vi.setSystemTime(new Date(2030, 4, 12, 9));
            render(<ToolGrantsButton taskId={42} />);
            fireEvent.click(screen.getByText("操作授权"));
            fireEvent.click(await screen.findByText("新增授权"));
            fireEvent.click(screen.getByText("generate_speech"));
            const time = screen.getByRole("button", { name: "到期时刻" });
            expect(time).toBeDisabled();
            fireEvent.click(screen.getByRole("button", { name: "到期日期" }));
            const days = screen.getByRole("grid");
            expect(days.closest('[data-slot="popover-content"]')).toHaveClass("z-[201]");
            expect(within(days).getByText("11")).toBeDisabled();
            fireEvent.click(within(days).getByText("15"));
            expect(time).toHaveTextContent("23:59");
            fireEvent.click(screen.getByRole("button", { name: "到期日期" }));
            fireEvent.click(within(screen.getByRole("grid")).getByText("15"));
            expect(screen.queryByRole("grid")).toBeNull();
            expect(time).toHaveTextContent("23:59");
            fireEvent.click(time);
            const hours = screen.getByRole("listbox", { name: "小时" });
            expect(hours.closest('[data-slot="popover-content"]')).toHaveClass("z-[201]");
            // happy-dom 不做布局，模拟一列可向下滚动的选项，检查外层弹窗没有吞掉滚轮。
            hours.style.overflowY = "auto";
            Object.defineProperties(hours, { clientHeight: { value: 224 }, scrollHeight: { value: 720 } });
            expect(fireEvent.wheel(hours, { deltaY: 60, cancelable: true })).toBe(true);
            fireEvent.click(within(hours).getByText("08"));
            fireEvent.click(within(screen.getByRole("listbox", { name: "分钟" })).getByText("07"));
            fireEvent.click(screen.getByText("保存授权"));
            expect(invoke).toHaveBeenCalledWith("save_tool_grants", { change: expect.objectContaining({
                task_id: 42, expires: new Date(2030, 4, 15, 8, 7).getTime() / 1000,
            }) });
            await screen.findByText("新增授权");
        } finally {
            vi.useRealTimers();
        }
    });
    it("should save exact parameters in task scope and reject unnamed parameters", async () => {
        const user = userEvent.setup();
        render(<ToolGrantsButton taskId={42} />);
        await user.click(screen.getByText("操作授权"));
        await user.click(await screen.findByText("新增授权"));
        await user.click(screen.getByText("generate_speech"));
        await user.click(screen.getByText("限制参数"));
        await user.click(screen.getByText("添加条件"));
        await user.click(screen.getByText("保存授权"));
        expect(await screen.findByRole("alert")).toHaveTextContent("参数名");
        fireEvent.change(screen.getByLabelText("参数名"), { target: { value: "model" } });
        fireEvent.change(screen.getByLabelText("参数值"), { target: { value: "a" } });
        await user.click(screen.getByText("保存授权"));
        expect(invoke).toHaveBeenCalledWith("save_tool_grants", { change: expect.objectContaining({
            task_id: 42, tools: [{ name: "generate_speech", fingerprint: "bound", conditions: { model: "a" } }],
        }) });
    });
    it("should retain limits and expiry when editing an older grant after a same-name update", async () => {
        mockInvokeHandler("tool_grant_catalog", () => ({ ...catalog, rules: [
            { ...ctx, fingerprint: "previous-definition", id: 12, conversation_id: 0, conditions: { model: "a", count: 2 }, expires: 2145916800 },
        ] }));
        const user = userEvent.setup();
        render(<ToolGrantsButton serverId={2} />);
        await user.click(screen.getByText("操作授权"));
        await user.click(await screen.findByText("编辑"));
        expect(screen.getByDisplayValue("a")).toBeInTheDocument();
        await user.click(screen.getByText("保存授权"));
        expect(invoke).toHaveBeenCalledWith("save_tool_grants", { change: expect.objectContaining({
            edit_id: 12, expires: 2145916800, tools: [{ name: "generate_speech", fingerprint: "bound", conditions: { model: "a", count: 2 } }],
        }) });
    });
    it("should keep a same-name grant active in chat and check the definition for an independent task", async () => {
        mockInvokeHandler("tool_grant_catalog", () => ({ ...catalog, rules: [
            { ...ctx, id: 9, conversation_id: 0, conditions: {}, fingerprint: "previous-definition" },
        ] }));
        const user = userEvent.setup();
        const view = render(<ToolGrantsButton assistantId={1} />);
        await user.click(screen.getByText("操作授权"));
        expect(await screen.findByText("长期有效")).toBeVisible();
        expect(screen.getByText("编辑")).toBeEnabled();
        view.unmount();
        render(<ToolGrantsButton taskId={42} />);
        await user.click(screen.getByText("操作授权"));
        expect(await screen.findByText("已失效，请撤销后重新授权")).toBeVisible();
        expect(screen.queryByText("编辑")).toBeNull();
    });
    it("should let the user revoke a rule even when the tool is unavailable", async () => {
        mockInvokeHandler("tool_grant_catalog", () => ({ ...catalog, servers: [], rules: [
            { ...ctx, id: 9, conditions: {} },
        ] }));
        const user = userEvent.setup();
        render(<ToolGrantsButton assistantId={1} />);
        await user.click(screen.getByText("操作授权"));
        expect(await screen.findByText("工具不可用，授权已保留")).toBeVisible();
        expect(screen.queryByText("编辑")).toBeNull();
        expect(screen.getByText("撤销")).toBeEnabled();
    });
    it("should revoke only the displayed rule after confirmation", async () => {
        mockInvokeHandler("tool_grant_catalog", () => ({ ...catalog, rules: [{ ...ctx, id: 9, conditions: {} }] }));
        const user = userEvent.setup();
        render(<ToolGrantsButton assistantId={1} />);
        await user.click(screen.getByText("操作授权"));
        await user.click(await screen.findByText("撤销"));
        expect(invoke).not.toHaveBeenCalledWith("revoke_tool_grants", expect.anything());
        await user.click(screen.getByText("确认撤销"));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("revoke_tool_grants", { ids: [9] }));
    });
});
