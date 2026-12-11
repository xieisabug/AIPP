import { useState } from "react";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import { open } from "@tauri-apps/plugin-dialog";
import { TrustedWorkspaceEditor } from "./TrustedWorkspaceEditor";
import type { TrustedWorkspace } from "./butlerWorkspaceConfig";

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

it("adds extra trusted directories together and keeps each description on its own row", async () => {
    function Settings() {
        const [rows, setRows] = useState<TrustedWorkspace[]>([{ path: "D:/docs", description: "已有描述" }]);
        return <TrustedWorkspaceEditor mainPath="D:/main" workspaces={rows} onChange={setRows} />;
    }
    vi.mocked(open).mockResolvedValueOnce(["D:/MAIN", "D:/docs", "D:/app", "D:/lib"]);
    const user = userEvent.setup();
    render(<Settings />);
    await user.click(screen.getByRole("button", { name: "选择文件夹" }));
    await user.click(screen.getByRole("button", { name: "添加 4 个" }));
    expect(screen.queryByRole("button", { name: "移除 D:/MAIN" })).toBeNull();
    expect(screen.getByLabelText("D:/docs 的描述")).toHaveValue("已有描述");
    await user.type(screen.getByLabelText("D:/app 的描述"), "app");
    expect(screen.getByLabelText("D:/lib 的描述")).toHaveValue("");
    await user.click(screen.getByRole("button", { name: "移除 D:/lib" }));
    expect(screen.getByLabelText("D:/app 的描述")).toHaveValue("app");
});
