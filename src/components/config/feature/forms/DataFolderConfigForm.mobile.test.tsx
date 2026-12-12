import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useForm } from "react-hook-form";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { DataFolderConfigForm } from "./DataFolderConfigForm";

const platformState = vi.hoisted(() => ({ mobile: false }));
vi.mock("@/hooks/use-platform", () => ({
    useIsMobilePlatform: () => platformState.mobile,
}));

function Harness() {
    const form = useForm<any>({ defaultValues: { mode: "local", server_url: "", token: "" } });
    return <DataFolderConfigForm form={form as any} />;
}

describe("DataFolderConfigForm open-data-folder entry", () => {
    beforeEach(() => {
        clearAllMockHandlers();
        mockInvokeHandler("get_sync_status", () => ({ mode: "local", server_url: "" }));
    });

    it("desktop shows 数据文件夹 / 打开", async () => {
        platformState.mobile = false;
        render(<Harness />);
        await waitFor(() => expect(screen.getByText("数据文件夹")).toBeTruthy());
        expect(await screen.findByText("同步模式")).toBeTruthy();
    });

    it("keeps the local folder available and waits for a successful retry before allowing sync edits", async () => {
        platformState.mobile = false;
        mockInvokeHandler("get_sync_status", () => { throw new Error("offline"); });
        render(<Harness />);
        expect(screen.getByText("数据文件夹")).toBeVisible();
        const retry = await screen.findByRole("button", { name: "重试" });
        expect(screen.queryByText("同步模式")).toBeNull();
        expect(screen.getByRole("button", { name: "保存配置" })).toBeDisabled();
        mockInvokeHandler("get_sync_status", () => ({ mode: "local", server_url: "" }));
        fireEvent.click(retry);
        expect(await screen.findByText("同步模式")).toBeVisible();
    });

    it("mobile hides 数据文件夹 but keeps sync settings", async () => {
        platformState.mobile = true;
        render(<Harness />);
        await waitFor(() => expect(screen.getByText("同步模式")).toBeTruthy());
        expect(screen.queryByText("数据文件夹")).toBeNull();
    });
});
