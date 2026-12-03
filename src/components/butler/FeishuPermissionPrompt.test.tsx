import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { expect, it, vi } from "vitest";
import { FeishuPermissionCheck } from "./FeishuPermissionPrompt";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

it("should check attachment grants on demand and show the actual grant after authorization", async () => {
    vi.mocked(invoke).mockClear().mockResolvedValueOnce({
        missing: ["im:message.history:readonly"], url: "https://open.feishu.cn/", svg: "<svg/>",
    }).mockResolvedValueOnce(null);
    render(<FeishuPermissionCheck appId="cli_attach" access="attachments" />);
    expect(invoke).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "检查附件权限" }));
    expect(await screen.findByText("下载群消息里的图片、文件、音频和视频")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "重新检查权限" }));
    expect(await screen.findByText("群附件读取权限已生效。")).toBeVisible();
    expect(invoke).toHaveBeenLastCalledWith("check_feishu_attachment_permission", { appId: "cli_attach" });
});

it("should recheck an existing bot after a failed permission check and clear the QR once granted", async () => {
    vi.mocked(invoke).mockRejectedValueOnce("查询飞书授权失败：连接超时")
        .mockResolvedValueOnce({ app_id: "cli_old", missing: ["im:message.group_at_msg:readonly"], url: "https://open.feishu.cn/", svg: "<svg/>" })
        .mockResolvedValueOnce(null);
    render(<FeishuPermissionCheck appId="cli_old" access="mentions" />);
    expect(await screen.findByRole("alert")).toHaveTextContent("连接超时");
    expect(screen.queryByRole("img")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "重新检查权限" }));
    expect(await screen.findByAltText("当前飞书机器人的补授权二维码")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "重新检查权限" }));
    await waitFor(() => expect(screen.queryByRole("img")).toBeNull());
    expect(invoke).toHaveBeenLastCalledWith("check_feishu_mention_permission", { appId: "cli_old" });
});
