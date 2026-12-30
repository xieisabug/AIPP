import { fireEvent, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { AntigravityModels } from "./AntigravityModels";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

it("should refresh with the latest directory after an external login error", async () => {
    vi.mocked(invoke).mockRejectedValueOnce("请在 agy 中登录").mockResolvedValueOnce(3);
    let dir = "/a";
    render(<AntigravityModels providerId={8} settings={() => ({ agent_dir_GEMINI_HOME: dir })} />);
    const button = screen.getByRole("button", { name: "刷新模型" });
    fireEvent.click(button);
    expect((await screen.findByRole("alert")).textContent).toContain("请在 agy 中登录");
    dir = "/b";
    fireEvent.click(button);
    expect((await screen.findByRole("status")).textContent).toContain("3 个模型");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(vi.mocked(invoke).mock.calls).toEqual(["/a", "/b"].map(path => [
        "refresh_antigravity_models", { providerId: 8, settings: { agent_dir_GEMINI_HOME: path } },
    ]));
});

it("should require an explicit external configuration check for a retired key", async () => {
    vi.mocked(invoke).mockReset().mockRejectedValueOnce("认证失败").mockResolvedValueOnce(2);
    render(<AntigravityModels providerId={2} pending="key" settings={() => ({})} />);
    expect(screen.getByRole("alert")).toHaveTextContent("专用 Key 已停用");
    expect(invoke).not.toHaveBeenCalled();
    const button = screen.getByRole("button", { name: "确认外部配置并刷新模型" });
    fireEvent.click(button);
    await screen.findByText("认证失败");
    expect(invoke).toHaveBeenCalledWith("refresh_antigravity_models", {
        providerId: 2, settings: {}, confirmExternal: true,
    });
    fireEvent.click(button);
    expect(await screen.findByRole("status")).toHaveTextContent("2 个模型");
});

it.each([
    ["environment", "当前环境中的 Google 凭据"],
    ["missing", "找不到原来的 agy 登录目录"],
])("should explain a pending %s migration without starting a probe", (pending, reason) => {
    vi.mocked(invoke).mockClear();
    render(<AntigravityModels providerId={3} pending={pending} settings={() => ({})} />);
    expect(screen.getByRole("alert")).toHaveTextContent(reason);
    expect(screen.getByRole("button", { name: "确认外部配置并刷新模型" })).toBeEnabled();
    expect(invoke).not.toHaveBeenCalled();
});
