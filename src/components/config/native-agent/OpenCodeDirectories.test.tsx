import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { OpenCodeDirectories } from "./OpenCodeDirectories";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

it("should submit the whole directory set only on save and keep a failed draft for retry", async () => {
    const saved = { agent_dir_XDG_CONFIG_HOME: "/one", agent_dir_XDG_DATA_HOME: "/one-data", agent_dir_XDG_STATE_HOME: "/state" };
    const { rerender } = render(<OpenCodeDirectories providerId={7} saved={saved} />);
    const edit = (placeholder: string, value: string) =>
        fireEvent.change(screen.getByPlaceholderText(placeholder), { target: { value } });
    edit("留空使用 ~/.config", "/two");
    edit("留空使用 ~/.local/share", "/two-data");
    expect(invoke).not.toHaveBeenCalled();
    vi.mocked(invoke).mockRejectedValueOnce("写入失败").mockResolvedValueOnce(undefined);
    const button = screen.getByRole("button", { name: "保存目录" });
    fireEvent.click(button);
    expect(await screen.findByRole("alert")).toHaveTextContent("目录未保存");
    rerender(<OpenCodeDirectories providerId={7} saved={{ ...saved }} />);
    expect(screen.getByPlaceholderText("留空使用 ~/.config")).toHaveValue("/two");
    expect(screen.getByRole("alert")).toHaveTextContent("写入失败");
    fireEvent.click(button);
    const directories = { ...saved, agent_dir_XDG_CONFIG_HOME: "/two", agent_dir_XDG_DATA_HOME: "/two-data", agent_dir_XDG_CACHE_HOME: "" };
    expect(vi.mocked(invoke).mock.calls).toEqual([1, 2].map(() => [
        "save_opencode_directories", { llmProviderId: 7, directories },
    ]));
    rerender(<OpenCodeDirectories providerId={7} saved={directories} />);
    await waitFor(() => expect(screen.queryByRole("button", { name: "取消" })).toBeNull());
    expect(screen.queryByRole("alert")).toBeNull();
    edit("留空使用 ~/.config", "");
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(screen.getByPlaceholderText("留空使用 ~/.config")).toHaveValue("/two");
    expect(invoke).toHaveBeenCalledTimes(2);
});
