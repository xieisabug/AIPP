import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { mockInvokeHandler, clearAllMockHandlers } from "@/__tests__/mocks/tauri";
import { SpaceTransition } from "./SpaceTransition";

const copy = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({writeText: copy}));
vi.mock("@tauri-apps/api/event", () => ({listen: vi.fn().mockResolvedValue(()=>{})}));

const preview = {account:"demo",key:"local-only-key",count:80,devices:3,resume:false};
describe("SpaceTransition",()=>{
    beforeEach(()=>{
        clearAllMockHandlers();
        copy.mockResolvedValue(undefined);
    });

    it("requires a saved key, acknowledgement, and separate approval code",async()=>{
        const perform=vi.fn();
        mockInvokeHandler("prepare_space_transition",()=>preview);
        mockInvokeHandler("perform_space_transition",perform);
        const changed=vi.fn();
        render(<SpaceTransition member={false} encrypted={false} url="" onChanged={changed}/>);
        fireEvent.click(screen.getByText("迁移到全量加密"));
        const check = await screen.findByRole("checkbox");
        expect(check).toBeDisabled();
        fireEvent.click(screen.getByText("复制新密钥"));
        await waitFor(()=>expect(check).not.toBeDisabled());
        expect(copy).toHaveBeenCalledWith(preview.key);
        fireEvent.click(check);
        const start=screen.getByText("备份并迁移");
        const input=screen.getByPlaceholderText(/一次性授权码/);
        fireEvent.change(input,{target:{value:preview.key}});
        expect(start).toBeDisabled();
        const code="x".repeat(43);
        fireEvent.change(input,{target:{value:code}});
        fireEvent.click(start);
        await waitFor(()=>expect(changed).toHaveBeenCalledOnce());
        expect(perform.mock.calls[0][0]).toEqual({code,confirmed:true});
    });

    it("resumes with the same saved key and does not report a failed switch as completed",async()=>{
        mockInvokeHandler("prepare_space_transition",()=>({...preview,resume:true}));
        mockInvokeHandler("perform_space_transition",()=>{throw new Error("核验失败");});
        const changed=vi.fn();
        render(<SpaceTransition member encrypted url="https://example.test" onChanged={changed}/>);
        fireEvent.click(screen.getByText("更换空间密钥"));
        fireEvent.click(await screen.findByText("复制新密钥"));
        const check=screen.getByRole("checkbox");
        await waitFor(()=>expect(check).not.toBeDisabled());
        fireEvent.click(check);
        fireEvent.click(screen.getByText("继续上次任务"));
        expect(await screen.findByRole("alert")).toHaveTextContent("核验失败");
        expect(changed).not.toHaveBeenCalled();
    });
});
