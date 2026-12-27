import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import CuaTestWindow from "./CuaTestWindow";

vi.mock("@tauri-apps/api/webviewWindow", async () => {
    const {listen} = await import("@tauri-apps/api/event");
    return {getCurrentWebviewWindow: () => ({listen})};
});

it("should report all five controls and count each local click once", async () => {
    const state = {sessionId:"1",scopeEpoch:1,turnRev:0,seq:1,phase:"active",voice:false};
    const layout = vi.fn();
    mockInvokeHandler("cua_snapshot", () => state);
    mockInvokeHandler("cua_test_layout", layout);
    mockInvokeHandler("cua_test_disconnect", () => ({...state,seq:2,phase:"disconnected"}));
    render(<CuaTestWindow />);
    await waitFor(()=>expect(layout).toHaveBeenCalled());
    expect(Object.keys(layout.mock.calls[0][0].layout).sort()).toEqual(["attachment","help","recipient","schedule","search"]);
    for (const label of ["定时","收件人","附件"]) {
        const target = screen.getByRole("button",{name:new RegExp("^" + label)});
        fireEvent.click(target);
        expect(target.querySelector("output")).toHaveTextContent("1");
    }
    fireEvent.click(screen.getByText("模拟断线"));
    expect(await screen.findByText("连接已断开")).toBeInTheDocument();
    expect(screen.getByText("模拟断线")).toBeDisabled();
});
