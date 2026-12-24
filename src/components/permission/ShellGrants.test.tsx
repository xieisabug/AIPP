import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { clearAllMockHandlers, invoke, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { ApprovalActions } from "./ApprovalActions";
import { ShellGrants } from "./ShellGrants";

const preview = { signature: "fixed", command: "cd project; uv run export.py | head", shell: "pwsh", cwd: "D:/test", timeout: 60000, assistant: 7, conversation: 2 };
describe("ShellGrants", () => {
    beforeEach(() => {
        vi.clearAllMocks();
        clearAllMockHandlers();
        mockInvokeHandler("shell_grant_preview", () => preview);
    });
    it("should save the reviewed snapshot before allowing the current command", async () => {
        const user = userEvent.setup();
        const allow = vi.fn();
        mockInvokeHandler("save_shell_grant", () => { throw new Error("命令已变化"); });
        render(<ApprovalActions source={{call_id: 9}} toolName="execute_bash" actions={[{role:"allow",onClick:allow}]} />);
        await user.click(await screen.findByText("记住此命令…"));
        expect(screen.getByText(preview.command)).toBeInTheDocument();
        expect(screen.queryByText("允许一次")).toBeNull();
        await user.click(screen.getByText("允许并记住"));
        expect(await screen.findByRole("alert")).toHaveTextContent("命令已变化");
        expect(allow).not.toHaveBeenCalled();
        mockInvokeHandler("save_shell_grant", () => null);
        await user.click(screen.getByLabelText(/所有普通聊天/));
        await user.click(screen.getByText("允许并记住"));
        expect(invoke).toHaveBeenCalledWith("save_shell_grant", {callId:9, preview, persistent:true});
        expect(allow).toHaveBeenCalledTimes(1);
    });
    it("should remove the selected rule only after confirmation", async () => {
        const user = userEvent.setup();
        mockInvokeHandler("shell_grants", (args: any) => args.revoke ? [] : [{id:5,command:preview.command,uses:1,conversation:0}]);
        render(<ShellGrants assistantId={7}/>);
        await user.click(await screen.findByText("撤销"));
        await user.click(screen.getByText("确认撤销"));
        await waitFor(() => expect(screen.queryByText(preview.command)).toBeNull());
        expect(invoke).toHaveBeenCalledWith("shell_grants", { assistantId:7, revoke:5 });
    });
});
