import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { open } from "@tauri-apps/plugin-dialog";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import AssistantWorkspaceFieldDisplay from "./AssistantWorkspaceFieldDisplay";

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

beforeEach(() => {
    clearAllMockHandlers();
    mockInvokeHandler("get_assistant_workspaces", () => []);
    vi.mocked(open).mockReset();
});

it("previews native selections, skips existing folders and retries only failed additions", async () => {
    const rows = [{ id: 1, path: "D:/primary", is_primary: true }];
    const writes: string[] = [];
    mockInvokeHandler("get_assistant_workspaces", () => [...rows]);
    mockInvokeHandler("add_assistant_workspace", args => {
        const path = String(args?.path);
        writes.push(path);
        if (path === "D:/docs" && writes.length === 2) throw new Error("目录不可用");
        rows.push({ id: rows.length + 1, path, is_primary: false });
    });
    vi.mocked(open).mockResolvedValueOnce(["d:/PRIMARY/", "D:/repo", "D:/docs", "D:/unused"]).mockResolvedValueOnce(null);
    const user = userEvent.setup();
    render(<AssistantWorkspaceFieldDisplay assistantId={1} />);
    await user.click(await screen.findByRole("button", { name: "管理" }));
    const picker = screen.getByRole("button", { name: "选择文件夹" });
    await user.click(picker);
    expect(open).toHaveBeenCalledWith(expect.objectContaining({ directory: true, multiple: true }));
    await user.click(screen.getByRole("button", { name: "取消选择 D:/unused" }));
    await user.click(picker);
    expect(writes).toEqual([]);
    expect(screen.getByText("1 个目录")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "添加 3 个" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("D:/docs · 目录不可用");
    expect(screen.getByRole("textbox")).toHaveValue("D:/docs");
    expect(screen.getByText("2 个目录")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "添加" }));
    expect(await screen.findByText("3 个目录")).toBeVisible();
    expect(writes).toEqual(["D:/repo", "D:/docs", "D:/docs"]);
    expect(screen.getByText("主工作区").parentElement).toHaveTextContent("D:/primary");
});

it("keeps a single-directory agent's primary editable and inherits the provider on clearing it", async () => {
    const onPrimaryChange = vi.fn();
    const agent = { primaryPath: "", inheritedPath: "/inherited", onPrimaryChange };
    render(<AssistantWorkspaceFieldDisplay assistantId={4} agent={agent} />);
    await userEvent.setup().click(await screen.findByRole("button", { name: "管理" }));
    const dialog = within(screen.getByRole("dialog"));
    fireEvent.change(dialog.getByRole("textbox"), { target: { value: "/own" } });
    expect(onPrimaryChange).toHaveBeenCalledWith("/own");
    expect(dialog.queryByRole("button", { name: "添加" })).toBeNull();
    vi.mocked(open).mockResolvedValueOnce("/picked");
    await userEvent.setup().click(dialog.getByRole("button", { name: "选择文件夹" }));
    await waitFor(() => expect(onPrimaryChange).toHaveBeenCalledWith("/picked"));
    expect(open).toHaveBeenCalledWith({ directory: true, multiple: false });
});
