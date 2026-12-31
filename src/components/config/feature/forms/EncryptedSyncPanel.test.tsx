import { act, render, screen, fireEvent, waitFor } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { mockInvokeHandler, clearAllMockHandlers } from "@/__tests__/mocks/tauri";
import { EncryptedSyncPanel } from "./EncryptedSyncPanel";

const copy = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({writeText: copy}));
const details = {id:"setup", info:{email:"test@example.org", used:0, capacity:1e9}, conversations:3, messages:40};

describe("EncryptedSyncPanel", () => {
    beforeEach(() => {
        clearAllMockHandlers();
        copy.mockResolvedValue(undefined);
    });
    it("should leave account loading to the menu when signed in and retain the reconnect action", () => {
        const load = vi.fn();
        mockInvokeHandler("encrypted_space_info", load);
        const props = { official: true, connected: true, url: "", token: "", onChanged: vi.fn() };
        const { rerender } = render(<EncryptedSyncPanel {...props} />);
        rerender(<EncryptedSyncPanel {...props} lastSync="2026-12-31" />);
        expect(load).not.toHaveBeenCalled();
        rerender(<EncryptedSyncPanel {...props} memberError="请重新登录" />);
        expect(screen.getByRole("button", { name: "登录或注册" })).toBeEnabled();
    });
    it("only shows the account title and login action before member sign-in", () => {
        render(<EncryptedSyncPanel official connected={false} url="https://old.invalid" token="" onChanged={vi.fn()} />);
        expect(screen.getByText("登录AIPP账号")).toBeInTheDocument();
        expect(screen.getAllByRole("button")).toHaveLength(1);
        expect(screen.getByRole("button", {name: "登录或注册"})).toBeEnabled();
        expect(screen.queryByText("会员服务地址")).toBeNull();
        expect(screen.queryByRole("textbox", {hidden: true})).toBeNull();
        expect(screen.queryByText(/浏览器只用于登录/)).toBeNull();
    });
    it("requires saving the generated key and confirming the import before connecting", async () => {
        const connect=vi.fn();
        const inspect=vi.fn().mockResolvedValue({...details,generated:"demo"});
        mockInvokeHandler("inspect_encrypted_space",inspect);
        mockInvokeHandler("connect_encrypted_space",connect);
        render(<EncryptedSyncPanel official connected={false} url="https://old.invalid" token="old" onChanged={vi.fn()} />);
        fireEvent.click(screen.getByText("登录或注册"));
        const checkbox = await screen.findByRole("checkbox");
        expect(checkbox).toBeDisabled();
        expect(inspect.mock.calls[0][0].token).toBeNull();
        expect(inspect.mock.calls[0][0].serverUrl).toBe(
            (import.meta.env.VITE_AIPP_MEMBER_URL || "https://aipp.xiejingyang.com").replace(/\/+$/, "")
        );
        fireEvent.click(screen.getByText("复制密钥"));
        await waitFor(()=>expect(checkbox).not.toBeDisabled());
        expect(screen.getByText("确认并同步")).toBeDisabled();
        fireEvent.click(checkbox);
        fireEvent.click(screen.getByText("确认并同步"));
        await waitFor(()=>expect(connect).toHaveBeenCalledOnce());
    });
    it("stops before changing the connection if the initial import exceeds remaining capacity", async () => {
        const connect = vi.fn();
        mockInvokeHandler("connect_encrypted_space",connect);
        mockInvokeHandler("cancel_encrypted_space",vi.fn());
        mockInvokeHandler("inspect_encrypted_space",()=>({
            ...details, generated:"sample", estimated_bytes:970e6, info:{...details.info,used:70e6},
        }));
        render(<EncryptedSyncPanel official connected={false} url="" token="" onChanged={vi.fn()} />);
        fireEvent.click(screen.getByText("登录或注册"));
        expect(await screen.findByRole("alert")).toHaveTextContent("还差 40 MB");
        expect(screen.queryByText("确认并同步")).toBeNull();
        fireEvent.click(screen.getByText("返回"));
        expect(connect).not.toHaveBeenCalled();
    });
    it("tracks only this login through authorization, sizing and retry", async () => {
        let reject!: (e: Error) => void;
        const inspect = vi.fn().mockImplementationOnce(() => new Promise((_, fail) => {reject = fail;}))
            .mockResolvedValueOnce(details);
        mockInvokeHandler("inspect_encrypted_space", inspect);
        mockInvokeHandler("cancel_encrypted_space", vi.fn());
        render(<EncryptedSyncPanel official connected={false} url="" token="" onChanged={vi.fn()} />);
        fireEvent.click(screen.getByText("登录或注册"));
        expect(await screen.findByText("重新打开浏览器")).toBeVisible();
        const {requestId} = inspect.mock.calls[0][0];
        const report = (phase: string, id = requestId) => act(async () => {
            await emit("member-login-progress", {requestId: id, phase, done: 25, total: 100});
        });
        await report("estimate", "stale");
        expect(screen.queryByRole("progressbar")).toBeNull();
        await report("exchange");
        expect(screen.getByRole("status")).toHaveTextContent("已收到浏览器授权");
        expect(screen.queryByText("重新打开浏览器")).toBeNull();
        await report("space");
        expect(screen.getByRole("status")).toHaveTextContent("正在检查同步空间");
        await report("estimate");
        expect(screen.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "25");
        expect(screen.getByText(/已检查 25 \/ 100/)).toBeVisible();
        expect(screen.getByText("取消登录")).toBeEnabled();
        reject(new Error("本机容量预估失败，原连接未更改"));
        expect(await screen.findByRole("alert")).toHaveTextContent("原连接未更改");
        await report("estimate");
        expect(screen.queryByRole("progressbar")).toBeNull();
        fireEvent.click(screen.getByText("登录或注册"));
        expect(await screen.findByPlaceholderText("粘贴已有空间密钥")).toBeVisible();
    });
    it("reopens the same login and ignores a callback after cancellation", async () => {
        let complete!: (value: typeof details) => void;
        mockInvokeHandler("inspect_encrypted_space",()=>new Promise(resolve=>{complete=resolve;}));
        const control = vi.fn();
        mockInvokeHandler("control_member_login", control);
        render(<EncryptedSyncPanel official connected={false} url="" token="" onChanged={vi.fn()} />);
        fireEvent.click(screen.getByText("登录或注册"));
        fireEvent.click(await screen.findByText("重新打开浏览器"));
        fireEvent.click(screen.getByText("取消登录"));
        expect(control.mock.calls[0][0].reopen).toBe(true);
        expect(control.mock.calls[1][0]).toEqual({id:control.mock.calls[0][0].id,reopen:false});
        mockInvokeHandler("cancel_encrypted_space", vi.fn());
        complete(details);
        await waitFor(()=>expect(screen.getByText("登录或注册")).not.toBeDisabled());
        expect(screen.queryByPlaceholderText("粘贴已有空间密钥")).toBeNull();
    });
    it("allows another self-hosted device to reauthenticate after rotation", async () => {
        mockInvokeHandler("encrypted_space_info",()=>{throw new Error("空间已重置");});
        const inspect = vi.fn().mockResolvedValue(details);
        mockInvokeHandler("inspect_encrypted_space",inspect);
        mockInvokeHandler("cancel_encrypted_space",vi.fn());
        render(<EncryptedSyncPanel official={false} connected url="https://test.invalid" token="" onChanged={vi.fn()} />);
        const input=await screen.findByPlaceholderText("重新输入自建服务器访问令牌");
        fireEvent.change(input,{target:{value:"new-token"}});
        fireEvent.click(screen.getByText("检查并启用加密空间"));
        expect(await screen.findByPlaceholderText("粘贴已有空间密钥")).toBeInTheDocument();
        expect(inspect.mock.calls[0][0].token).toBe("new-token");
    });
    it("keeps a rejected key in the local unlock step and lets the user retry", async () => {
        mockInvokeHandler("inspect_encrypted_space",()=>details);
        mockInvokeHandler("connect_encrypted_space",()=>{throw new Error("密钥不正确");});
        const onChanged=vi.fn();
        render(<EncryptedSyncPanel official connected={false} url="" token="" onChanged={onChanged} />);
        fireEvent.click(screen.getByText("登录或注册"));
        const input=await screen.findByPlaceholderText("粘贴已有空间密钥");
        fireEvent.change(input,{target:{value:"bad"}});
        fireEvent.click(screen.getByRole("checkbox"));
        fireEvent.click(screen.getByText("确认并同步"));
        expect(await screen.findByRole("alert")).toHaveTextContent("密钥不正确");
        expect(onChanged).not.toHaveBeenCalled();
        expect(input).toBeInTheDocument();
    });
});
