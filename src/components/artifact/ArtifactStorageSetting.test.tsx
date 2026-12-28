import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { ArtifactStorageSetting } from "./ArtifactStorageSetting";

afterEach(clearAllMockHandlers);

it("keeps the binding on cancel or failure and applies an explicit selection on retry", async () => {
    const user = userEvent.setup();
    const target = { kind: "collection" as const, id: 7 };
    const initial = { db_id: "own", private_id: "own", read_only: false };
    mockInvokeHandler("artifact_storage_binding", () => initial);
    mockInvokeHandler("artifact_storage_choices", () => [{ id: "shared", title: "家庭账本" }]);
    const save = vi.fn().mockRejectedValueOnce(Error("保存失败")).mockResolvedValue({ ...initial, db_id: "shared", title: "家庭账本" });
    mockInvokeHandler("set_artifact_storage", save);
    render(<ArtifactStorageSetting target={target} />);
    const pick = async () => {
        await user.click(await screen.findByRole("button", { name: "更换" }));
        await waitFor(() => expect(screen.getByLabelText("选择数据库")).toBeEnabled());
        await user.click(screen.getByLabelText("选择数据库"));
        await user.click(await screen.findByRole("option", { name: "家庭账本" }));
    };
    await pick();
    await user.click(screen.getByRole("button", { name: "取消" }));
    expect(save).not.toHaveBeenCalled();
    await pick();
    await user.click(screen.getByRole("button", { name: "应用更改" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("保存失败");
    expect(screen.getByText("此工具的专用库", { selector: "span" })).toBeVisible();
    await user.click(screen.getByRole("button", { name: "应用更改" }));
    await waitFor(() => expect(screen.queryByLabelText("选择数据库")).not.toBeInTheDocument());
    expect(screen.getByText("家庭账本")).toBeVisible();
    expect(save).toHaveBeenLastCalledWith({ target, existingId: "shared", expectedId: "own" });
});

it("offers a private database on first use and does not offer to rebind a historical version", async () => {
    const user = userEvent.setup();
    mockInvokeHandler("artifact_storage_binding", args => ({
        private_id: null, db_id: (args?.target as { kind: string })?.kind === "version" ? "历史账本" : null,
        read_only: (args?.target as { kind: string })?.kind === "version",
    }));
    mockInvokeHandler("artifact_storage_choices", () => []);
    const view = render(<ArtifactStorageSetting target={{ kind: "collection", id: 3 }} />);
    await user.click(await screen.findByRole("button", { name: "连接" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "应用更改" })).toBeEnabled());
    view.rerender(<ArtifactStorageSetting key="old" target={{ kind: "version", conversation_id: 4, artifact_key: "tool", version: 1 }} />);
    expect(await screen.findByText("历史账本")).toBeVisible();
    expect(screen.queryByRole("button", { name: "更换" })).not.toBeInTheDocument();
});
