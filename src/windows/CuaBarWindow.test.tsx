import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { beforeEach, expect, it, vi } from "vitest";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import CuaBarWindow from "./CuaBarWindow";

vi.mock("@tauri-apps/api/webviewWindow", async () => {
    const {listen} = await import("@tauri-apps/api/event");
    return {getCurrentWebviewWindow: () => ({ listen })};
});

const version = {sessionId: "1", scopeEpoch: 1, turnRev: 0};
const active = {...version, seq: 3, phase: "active", voice: false};
beforeEach(() => {
    mockInvokeHandler("cua_snapshot", () => active);
    mockInvokeHandler("cua_bar_width", () => undefined);
});

it("should cancel while connecting without offering microphone access", async () => {
    mockInvokeHandler("cua_snapshot", () => ({...active, phase: "connecting", sourceName: "测试窗口"}));
    const end = vi.fn(() => ({...active, seq: 4, phase: "idle"}));
    mockInvokeHandler("cua_end", end);
    render(<CuaBarWindow />);
    expect(await screen.findByText(/正在连接面壁/)).toBeVisible();
    expect(screen.queryByLabelText("开始语音")).toBeNull();
    fireEvent.click(screen.getByText("取消"));
    await waitFor(() => expect(end).toHaveBeenCalledExactlyOnceWith({expected: version}));
});

it("should start voice on a single click without expanding a text input on hover", async () => {
    const voice = vi.fn(({enabled}) => ({...active, voice: enabled, seq: enabled ? 4 : 5}));
    const widthCalls = vi.fn();
    mockInvokeHandler("cua_set_voice", voice);
    mockInvokeHandler("cua_bar_width", widthCalls);
    render(<CuaBarWindow />);
    const mic = await screen.findByLabelText("开始语音");
    expect(screen.queryByRole("textbox")).toBeNull();
    fireEvent.pointerEnter(screen.getByRole("group"));
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(widthCalls).not.toHaveBeenCalled();

    fireEvent.click(mic);
    await screen.findByLabelText("结束语音");
    expect(voice).toHaveBeenCalledExactlyOnceWith({expected: version, enabled: true});
    await waitFor(() => expect(widthCalls).toHaveBeenCalledWith({width: 141}));

    fireEvent.click(screen.getByLabelText("结束语音"));
    await screen.findByLabelText("开始语音");
    expect(voice).toHaveBeenLastCalledWith({expected: version, enabled: false});
});

it("should keep voice and sharing active during pointer activity and Escape", async () => {
    const voice = vi.fn(({enabled}) => ({...active, voice: enabled, seq: enabled ? 4 : 5}));
    const end = vi.fn(() => ({...active, phase: "idle", seq: 6}));
    mockInvokeHandler("cua_set_voice", voice);
    mockInvokeHandler("cua_end", end);
    render(<CuaBarWindow />);
    fireEvent.click(await screen.findByLabelText("开始语音"));
    await screen.findByLabelText("结束语音");
    fireEvent.pointerMove(window, {clientX: 80, clientY: 50});
    fireEvent.wheel(window, {deltaY: 100});
    for (const key of ["Shift", "a", "Escape"]) {
        fireEvent.keyDown(window, {key});
        fireEvent.keyUp(window, {key});
    }
    expect(voice).toHaveBeenCalledTimes(1);
    expect(end).not.toHaveBeenCalled();
});

it("should drop late snapshots and reconnect cleanly", async () => {
    const reconnect = vi.fn(() => ({...active, sessionId: "2", seq: 9}));
    mockInvokeHandler("cua_reconnect", reconnect);
    render(<CuaBarWindow />);
    await screen.findByLabelText("开始语音");
    await act(async () => {
        await emit("cua:state", {...active, phase: "disconnected", seq: 8});
        await emit("cua:state", {...active, voice: true, seq: 7});
    });
    fireEvent.click(screen.getByText("重新连接"));
    await waitFor(() => expect(screen.getByLabelText("开始语音")).toBeInTheDocument());
    expect(reconnect).toHaveBeenCalledExactlyOnceWith({expected: version});
});
