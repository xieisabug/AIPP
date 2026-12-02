import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { GroupFeishuRow } from "./ButlerGroupInfoDialog";
import { openSettings } from "@/lib/pendingSettingsRoute";
vi.mock("@/lib/pendingSettingsRoute", () => ({ openSettings: vi.fn(async () => {}) }));

const api = vi.hoisted(() => ({
    getGroupFeishu: vi.fn(), syncGroupToFeishu: vi.fn(), unbindGroupFeishu: vi.fn(),
    onButlerGroupChanged: vi.fn(), changed: undefined as undefined | ((groupId: number) => void),
}));
vi.mock("@/services/butlerGroupService", () => ({
    getGroupFeishu: api.getGroupFeishu,
    syncGroupToFeishu: api.syncGroupToFeishu,
    unbindGroupFeishu: api.unbindGroupFeishu,
    onButlerGroupChanged: api.onButlerGroupChanged,
}));
vi.mock("./ButlerMemoryPanel", () => ({ default: () => null }));

beforeEach(() => {
    api.onButlerGroupChanged.mockImplementation(async (callback: (groupId: number) => void) => {
        api.changed = callback;
        return () => {};
    });
});

afterEach(() => {
    cleanup();
    vi.clearAllMocks();
});

describe("GroupFeishuRow", () => {
    it("should sync an unbound group and then offer to unbind", async () => {
        api.getGroupFeishu.mockResolvedValue({ bound: false, unavailable: null });
        api.syncGroupToFeishu.mockResolvedValue({ bound: true, unavailable: null });
        render(<GroupFeishuRow groupId={7} />);
        const sync = await screen.findByRole("button", { name: "同步到飞书" });
        await waitFor(() => expect(sync).toBeEnabled());
        fireEvent.click(sync);
        expect(await screen.findByRole("button", { name: "解除同步" })).toBeInTheDocument();
        expect(api.syncGroupToFeishu).toHaveBeenCalledWith(7);
        expect(screen.getByText(/已与飞书群双向同步/)).toBeInTheDocument();
    });

    it("should resume the same group and app after permission confirmation", async () => {
        api.getGroupFeishu.mockResolvedValue({ bound: false, unavailable: null });
        const authorization = { app_id: "cli_original", url: "https://open.feishu.cn/test", svg: "<svg/>", missing: ["im:message.group_msg"] };
        api.syncGroupToFeishu.mockResolvedValueOnce({ bound: false, authorization })
            .mockResolvedValueOnce({ bound: false, authorization })
            .mockResolvedValueOnce({ bound: true });
        render(<GroupFeishuRow groupId={7} />);
        const sync = screen.getByRole("button", { name: "同步到飞书" });
        await waitFor(() => expect(sync).toBeEnabled());
        fireEvent.click(sync);
        expect(await screen.findByAltText("当前飞书机器人的补授权二维码")).toBeVisible();
        fireEvent.click(screen.getByRole("button", { name: "已授权，继续同步" }));
        expect(await screen.findByRole("alert")).toHaveTextContent("飞书尚未授予");
        expect(api.syncGroupToFeishu).toHaveBeenCalledWith(7, "cli_original");
        await waitFor(() => expect(screen.getByRole("button", { name: "已授权，继续同步" })).toBeEnabled());
        fireEvent.click(screen.getByRole("button", { name: "已授权，继续同步" }));
        expect(await screen.findByRole("button", { name: "解除同步" })).toBeVisible();
    });

    it("opens Feishu settings from a blocked group", async () => {
        api.getGroupFeishu.mockResolvedValue({ bound: false, unavailable: "飞书接入未启用。" });
        render(<GroupFeishuRow groupId={7} />);
        expect(await screen.findByText(/飞书接入未启用/)).toBeInTheDocument();
        fireEvent.click(screen.getByRole("button", { name: "打开飞书接入" }));
        expect(openSettings).toHaveBeenCalledWith("butler-config", "feishu#butler-feishu");
    });

    it("should show the backend error when creating the Feishu group fails", async () => {
        api.getGroupFeishu.mockResolvedValue({ bound: false, unavailable: null });
        api.syncGroupToFeishu.mockRejectedValue("创建飞书群失败(code=99991672): no permission");
        render(<GroupFeishuRow groupId={7} />);
        const sync = await screen.findByRole("button", { name: "同步到飞书" });
        await waitFor(() => expect(sync).toBeEnabled());
        fireEvent.click(sync);
        expect(await screen.findByRole("alert")).toHaveTextContent("code=99991672");
    });

    it("should reload when the group is bound from Feishu", async () => {
        api.getGroupFeishu.mockResolvedValueOnce({ bound: false, unavailable: null })
            .mockResolvedValueOnce({ bound: true, unavailable: null });
        render(<GroupFeishuRow groupId={7} />);
        await screen.findByRole("button", { name: "同步到飞书" });
        await waitFor(() => expect(api.changed).toBeDefined());
        api.changed?.(8);
        api.changed?.(7);
        expect(await screen.findByRole("button", { name: "解除同步" })).toBeInTheDocument();
        expect(api.getGroupFeishu).toHaveBeenCalledTimes(2);
    });
});
