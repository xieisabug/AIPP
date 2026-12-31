import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { MemberAccountMenu } from "./MemberAccountMenu";

vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));

const info = { email: "owner@aipp.local", used: 951.48e6, capacity: 20e9, expires: -1 };

describe("MemberAccountMenu", () => {
    beforeEach(() => {
        clearAllMockHandlers();
        mockInvokeHandler("encrypted_space_info", () => info);
    });

    it("shows the member avatar and reveals account details in a popover", async () => {
        const user = userEvent.setup();
        const load = vi.fn(() => info);
        mockInvokeHandler("encrypted_space_info", load);
        render(
            <MemberAccountMenu
                email="owner@aipp.local"
                url="https://member.example.test"
                onChanged={vi.fn()}
            />,
        );
        const trigger = screen.getByRole("button", { name: "账号与空间" });
        expect(trigger).toHaveTextContent("O");
        expect(load).not.toHaveBeenCalled();
        await user.click(trigger);
        expect(await screen.findByText("永久会员")).toBeInTheDocument();
        expect(load).toHaveBeenCalledOnce();
        expect(screen.getByText("AIPP 会员")).toBeInTheDocument();
        expect(screen.getByText("951.48 MB / 20 GB")).toBeInTheDocument();
        expect(screen.getByRole("button", { name: "账号与设备" })).toBeInTheDocument();
        expect(screen.getByRole("button", { name: "复制空间密钥" })).toBeInTheDocument();
        expect(screen.getByRole("button", { name: "退出同步" })).toBeInTheDocument();
    });

    it("asks for confirmation before leaving sync and passes the forget choice", async () => {
        const user = userEvent.setup();
        const changed = vi.fn().mockResolvedValue(undefined);
        mockInvokeHandler("disconnect_encrypted_space", () => undefined);
        render(
            <MemberAccountMenu email="owner@aipp.local" url="https://member.example.test" onChanged={changed} />,
        );
        await user.click(screen.getByRole("button", { name: "账号与空间" }));
        await user.click(await screen.findByRole("button", { name: "退出同步" }));
        const leave = screen.getByRole("button", { name: "确认退出" });
        expect(leave).toBeEnabled();
        await user.click(screen.getByRole("checkbox"));
        fireEvent.click(leave);
        await waitFor(() => expect(changed).toHaveBeenCalledOnce());
    });

    it("shows the space info error inside the popover", async () => {
        const user = userEvent.setup();
        mockInvokeHandler("encrypted_space_info", () => {
            throw new Error("空间信息读取失败");
        });
        render(<MemberAccountMenu email="owner@aipp.local" url="" onChanged={vi.fn()} />);
        await user.click(screen.getByRole("button", { name: "账号与空间" }));
        expect(await screen.findByRole("alert")).toHaveTextContent("空间信息读取失败");
    });
});
