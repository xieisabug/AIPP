import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { beforeEach, expect, it, vi } from "vitest";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import CuaBarWindow, { BAR_MIN_WIDTH, estimateBarWidth } from "./CuaBarWindow";

vi.mock("@tauri-apps/api/webviewWindow", async () => {
    const {listen} = await import("@tauri-apps/api/event");
    return {getCurrentWebviewWindow: () => ({ listen })};
});

const version = {sessionId: "1", scopeEpoch: 1, turnRev: 0};
const active = {
    ...version,
    seq: 3,
    phase: "active",
    voice: false,
    taskPaused: false,
    taskRunning: false,
    foregroundAllowed: false,
    foregroundNeeded: false,
    stepCount: 0,
    visionCalls: 0,
    progress: "",
};

beforeEach(() => {
    mockInvokeHandler("cua_snapshot", () => active);
    mockInvokeHandler("cua_bar_width", () => undefined);
});

it("should prevent manual resume when capture is paused for a protected field", async () => {
    const capturePauseReason = "检测到密码输入框，已暂停共享画面";
    mockInvokeHandler("cua_snapshot", () => ({...active, taskPaused: true, capturePauseReason}));
    render(<CuaBarWindow />);
    const resume = await screen.findByLabelText("继续任务");
    expect(resume).toBeDisabled();
    expect(resume).toHaveAttribute("title", capturePauseReason);
    await act(async () => { await emit("cua:state", {...active, seq: 4, taskPaused: true}); });
    expect(screen.getByLabelText("继续任务")).toBeEnabled();
});

it("should show the pause reason when the first frame is blocked", async () => {
    const capturePauseReason = "屏幕已锁定";
    mockInvokeHandler("cua_snapshot", () => ({...active, phase: "connecting", capturePauseReason}));
    render(<CuaBarWindow />);
    expect(await screen.findByText(capturePauseReason)).toBeVisible();
    expect(screen.getByText("取消")).toBeEnabled();
});

it("should show only the final toolbar width when the first frame arrives quickly", async () => {
    const widths = vi.fn();
    mockInvokeHandler("cua_snapshot", () => ({...active, seq: 2, phase: "connecting"}));
    mockInvokeHandler("cua_bar_width", widths);
    vi.useFakeTimers();
    try {
        await act(async () => { render(<CuaBarWindow />); });
        expect(screen.getByText("取消")).toBeInTheDocument();
        await act(async () => { await vi.advanceTimersByTimeAsync(400); });
        expect(widths).not.toHaveBeenCalled();
        await act(async () => { await emit("cua:state", active); });
        expect(screen.getByLabelText("开始语音")).toBeVisible();
        expect(widths).toHaveBeenCalledExactlyOnceWith({width: 134});
        await act(async () => { await vi.advanceTimersByTimeAsync(500); });
        expect(widths).toHaveBeenCalledTimes(1);
    } finally {
        vi.useRealTimers();
    }
});

it("should cancel while connecting without offering microphone access", async () => {
    mockInvokeHandler("cua_snapshot", () => ({...active, phase: "connecting", sourceName: "测试窗口"}));
    const widths = vi.fn();
    mockInvokeHandler("cua_bar_width", widths);
    const end = vi.fn(() => ({...active, seq: 4, phase: "idle"}));
    mockInvokeHandler("cua_end", end);
    render(<CuaBarWindow />);
    expect(await screen.findByText(/正在准备共享/)).toBeVisible();
    await waitFor(() => expect(widths).toHaveBeenCalledExactlyOnceWith({width: 236}));
    expect(screen.queryByLabelText("开始语音")).toBeNull();
    fireEvent.click(screen.getByText("取消"));
    await waitFor(() => expect(end).toHaveBeenCalledExactlyOnceWith({expected: version}));
});

it("should keep keyboard input available while the microphone starts and after it opens", async () => {
    const opening = {...active, sourceName: "主屏", voiceStarting: true};
    const listening = {...opening, seq: 4, voiceStarting: false, voice: true};
    mockInvokeHandler("cua_snapshot", () => opening);
    const submit = vi.fn(() => ({...listening, seq: 5, turnRev: 1}));
    mockInvokeHandler("cua_submit_text", submit);
    render(<CuaBarWindow />);
    expect(await screen.findByLabelText("正在开启麦克风")).toBeDisabled();
    fireEvent.click(screen.getByLabelText("展开文字输入"));
    const input = screen.getByRole("textbox", {name: "文字指令"});
    expect(input).toHaveFocus();
    fireEvent.change(input, {target: {value: "打开帮助"}});
    await act(async () => { await emit("cua:state", listening); });
    expect(screen.getByLabelText("结束语音")).toBeEnabled();
    expect(input).toHaveValue("打开帮助");
    fireEvent.click(screen.getByLabelText("发送指令"));
    await waitFor(() => expect(submit).toHaveBeenCalledExactlyOnceWith({expected: version, text: "打开帮助"}));
    expect(screen.getByLabelText("结束语音")).toBeEnabled();
});

it("should keep text and manual retry available when automatic microphone startup fails", async () => {
    mockInvokeHandler("cua_snapshot", () => ({...active, voiceStarting: true}));
    const voice = vi.fn(() => ({...active, seq: 5, voice: true}));
    mockInvokeHandler("cua_set_voice", voice);
    render(<CuaBarWindow />);
    await screen.findByLabelText("正在开启麦克风");
    await act(async () => { await emit("cua:state", {...active, seq: 4, notice: "找不到默认麦克风"}); });
    expect(screen.getByLabelText("展开文字输入")).toBeEnabled();
    fireEvent.click(screen.getByLabelText("开始语音"));
    expect(await screen.findByLabelText("结束语音")).toBeEnabled();
    expect(voice).toHaveBeenCalledExactlyOnceWith({expected: version, enabled: true});
});

it("should start voice on a single click without expanding the toolbar or text input", async () => {
    const voice = vi.fn(({enabled}) => ({...active, voice: enabled, seq: enabled ? 4 : 5}));
    const widthCalls = vi.fn();
    mockInvokeHandler("cua_set_voice", voice);
    mockInvokeHandler("cua_bar_width", widthCalls);
    render(<CuaBarWindow />);
    const mic = await screen.findByLabelText("开始语音");
    expect(screen.queryByRole("textbox")).toBeNull();

    await waitFor(() => expect(widthCalls).toHaveBeenCalled());
    const idleWidth = widthCalls.mock.calls.at(-1)?.[0].width as number;
    expect(idleWidth).toBeGreaterThanOrEqual(BAR_MIN_WIDTH);
    expect(idleWidth).toBeLessThanOrEqual(window.screen.width || window.innerWidth);
    const countBeforeHover = widthCalls.mock.calls.length;

    fireEvent.pointerEnter(screen.getByRole("group"));
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(widthCalls).toHaveBeenCalledTimes(countBeforeHover);

    fireEvent.click(mic);
    await screen.findByLabelText("结束语音");
    expect(voice).toHaveBeenCalledExactlyOnceWith({expected: version, enabled: true});
    await waitFor(() => {
        const liveWidth = widthCalls.mock.calls.at(-1)?.[0].width as number;
        expect(liveWidth).toBe(idleWidth);
        expect(liveWidth).toBeLessThanOrEqual(window.screen.width || window.innerWidth);
    });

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

it("should expand text input on click, submit text command, and collapse on Escape without ending session", async () => {
    const submit = vi.fn(({text}) => ({...active, seq: 4, turnRev: 1, taskRunning: true, progress: `已接收：${text}`}));
    const end = vi.fn();
    mockInvokeHandler("cua_submit_text", submit);
    mockInvokeHandler("cua_end", end);
    render(<CuaBarWindow />);

    fireEvent.click(await screen.findByLabelText("展开文字输入"));
    const input = screen.getByLabelText("文字指令");
    expect(input).toBeVisible();
    expect(screen.getByLabelText("发送指令")).toBeDisabled();

    fireEvent.change(input, {target: {value: "   "}});
    expect(screen.getByLabelText("发送指令")).toBeDisabled();

    fireEvent.keyDown(input, {key: "Escape"});
    expect(screen.queryByLabelText("文字指令")).toBeNull();
    expect(end).not.toHaveBeenCalled();

    fireEvent.click(screen.getByLabelText("展开文字输入"));
    const reopened = screen.getByLabelText("文字指令");
    expect(reopened).not.toHaveAttribute("maxlength");
    const text = "画".repeat(2100);
    fireEvent.change(reopened, {target: {value: text}});
    fireEvent.click(screen.getByLabelText("发送指令"));

    await waitFor(() => expect(submit).toHaveBeenCalledExactlyOnceWith({expected: version, text}));
    await waitFor(() => expect(screen.queryByLabelText("文字指令")).toBeNull());
    // Reply/status text is shown in the overlay bubble above the bar, not inside the toolbar.
    expect(screen.queryByText("已接收：" + text)).toBeNull();
});

it("should show pause, resume, stop task controls and inline sensitive confirmation without reply text in bar", async () => {
    const runningState = {
        ...active,
        seq: 4,
        taskRunning: true,
        taskPaused: false,
        stepCount: 12,
        visionCalls: 4,
        progress: "正在核对订单",
    };
    mockInvokeHandler("cua_snapshot", () => runningState);
    const control = vi.fn(({action}) => ({
        ...runningState,
        seq: action === "pause" ? 5 : action === "resume" ? 6 : 9,
        taskRunning: action === "resume" || action === "confirm_action",
        taskPaused: action === "pause",
        confirmPrompt: null,
        progress: action === "pause" ? "已暂停" : "正在核对订单",
    }));
    const stop = vi.fn(() => ({...runningState, seq: 7, taskRunning: false, taskPaused: false, progress: ""}));
    const end = vi.fn(() => ({...runningState, seq: 8, phase: "idle"}));
    mockInvokeHandler("cua_control", control);
    mockInvokeHandler("cua_stop_action", stop);
    mockInvokeHandler("cua_end", end);

    render(<CuaBarWindow />);
    // Toolbar stays minimal: no reply/progress text inside bar, only action buttons.
    expect(await screen.findByLabelText("暂停任务")).toBeVisible();
    expect(screen.queryByText(/正在核对订单/)).toBeNull();

    fireEvent.click(screen.getByLabelText("暂停任务"));
    await waitFor(() => expect(control).toHaveBeenCalledWith({expected: version, action: "pause"}));
    expect(await screen.findByLabelText("继续任务")).toBeVisible();

    fireEvent.click(screen.getByLabelText("继续任务"));
    await waitFor(() => expect(control).toHaveBeenCalledWith({expected: version, action: "resume"}));

    fireEvent.click(screen.getByLabelText("停止任务"));
    await waitFor(() => expect(stop).toHaveBeenCalledWith({expected: version}));

    // Inline high-risk confirmation card appears with 1-click Execute / Skip buttons.
    await act(async () => {
        await emit("cua:state", {...runningState, seq: 8, confirmPrompt: "点击「确认付款」"});
    });
    expect(screen.getByText("确认：点击「确认付款」")).toBeVisible();
    fireEvent.click(screen.getByLabelText("确认执行"));
    await waitFor(() => expect(control).toHaveBeenCalledWith({expected: version, action: "confirm_action"}));

    fireEvent.click(screen.getByLabelText("结束共享"));
    await waitFor(() => expect(end).toHaveBeenCalledExactlyOnceWith({expected: version}));
});

it("should offer to re-enable foreground control only after it was turned off and is needed", async () => {
    const neededState = {
        ...active,
        seq: 4,
        taskRunning: true,
        foregroundNeeded: true,
        foregroundAllowed: false,
        progress: "等待前台输入授权",
    };
    mockInvokeHandler("cua_snapshot", () => neededState);
    const control = vi.fn(({action}) => ({
        ...neededState,
        seq: action === "allow_foreground" ? 5 : 6,
        foregroundAllowed: action === "allow_foreground",
        foregroundNeeded: action !== "allow_foreground",
    }));
    mockInvokeHandler("cua_control", control);

    render(<CuaBarWindow />);
    const allowBtn = await screen.findByRole("button", {name: "启用前台键鼠"});
    expect(allowBtn).toHaveTextContent("启用键鼠");

    fireEvent.click(allowBtn);
    await waitFor(() => expect(control).toHaveBeenCalledWith({expected: version, action: "allow_foreground"}));

    await waitFor(() => expect(screen.queryByRole("button", {name: "启用前台键鼠"})).toBeNull());
    expect(screen.queryByLabelText("撤销前台输入授权")).toBeNull();
});

it("should drop late snapshots, reconnect cleanly, and allow ending share when disconnected", async () => {
    const reconnect = vi.fn(() => ({...active, sessionId: "2", seq: 9}));
    const end = vi.fn(() => ({...active, phase: "idle", seq: 10}));
    mockInvokeHandler("cua_reconnect", reconnect);
    mockInvokeHandler("cua_end", end);
    render(<CuaBarWindow />);
    await screen.findByLabelText("开始语音");
    await act(async () => {
        await emit("cua:state", {...active, phase: "disconnected", seq: 8});
        await emit("cua:state", {...active, voice: true, seq: 7});
    });
    expect(screen.getByLabelText("结束共享")).toBeVisible();
    fireEvent.click(screen.getByText("重新连接"));
    await waitFor(() => expect(screen.getByLabelText("开始语音")).toBeInTheDocument());
    expect(reconnect).toHaveBeenCalledExactlyOnceWith({expected: version});
});

it("should keep estimated bar width above the minimum and honor measured real child widths", async () => {
    const minimal = estimateBarWidth({
        phase: "active",
        hasError: false,
        live: false,
        promptOpen: false,
        foregroundAllowed: false,
        foregroundNeeded: false,
        statusLabel: "",
        recoverText: "",
        hasState: true,
    });
    const full = estimateBarWidth({
        phase: "active",
        hasError: false,
        live: true,
        promptOpen: true,
        foregroundAllowed: false,
        foregroundNeeded: true,
        statusLabel: "正在连续核对这批订单的物流签收状态并过滤未签收项 · 200步",
        recoverText: "",
        hasState: true,
    });
    expect(minimal).toBeGreaterThanOrEqual(BAR_MIN_WIDTH);
    expect(minimal).toBeLessThan(full);
    expect(full).toBeLessThanOrEqual(window.screen.width || window.innerWidth);

    const widthCalls = vi.fn();
    mockInvokeHandler("cua_bar_width", widthCalls);
    const rectSpy = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
        if (this.tagName === "BUTTON") {
            return {width: 40, height: 36, top: 0, left: 0, right: 40, bottom: 36, x: 0, y: 0, toJSON: () => ({})} as DOMRect;
        }
        return {width: 0, height: 0, top: 0, left: 0, right: 0, bottom: 0, x: 0, y: 0, toJSON: () => ({})} as DOMRect;
    });
    try {
        render(<CuaBarWindow />);
        await screen.findByLabelText("开始语音");
        // 3 buttons * 40px + 2 gaps * 4px + 14px outer chrome = 142px
        await waitFor(() => expect(widthCalls).toHaveBeenCalledWith({width: 142}));
    } finally {
        rectSpy.mockRestore();
    }
});

it("should omit foreground control when sharing a view-only Portal stream", async () => {
    mockInvokeHandler("cua_snapshot", () => ({...active, viewOnly: true, visionCalls: 3}));
    render(<CuaBarWindow />);
    expect(await screen.findByLabelText("展开文字输入")).toBeVisible();
    expect(screen.queryByLabelText("启用前台键鼠")).toBeNull();
    expect(screen.getByLabelText("结束共享")).toBeVisible();
});

it("should keep text commands available without a microphone model", async () => {
    mockInvokeHandler("cua_snapshot", () => ({...active, voiceAvailable:false}));
    render(<CuaBarWindow />);
    expect(await screen.findByLabelText("开始语音")).toBeDisabled();
    fireEvent.click(screen.getByLabelText("展开文字输入"));
    expect(screen.getByRole("textbox")).toBeEnabled();
});

it("should sync active user theme class onto document root for toolbar styling", async () => {
    const store = new Map<string, string>([
        ["theme-mode", "dark"],
        ["theme-name", "newyear"],
    ]);
    const original = Object.getOwnPropertyDescriptor(window, "localStorage");
    Object.defineProperty(window, "localStorage", {
        configurable: true,
        value: {
            getItem: (key: string) => store.get(key) ?? null,
            setItem: (key: string, val: string) => store.set(key, val),
        },
    });
    try {
        render(<CuaBarWindow />);
        await screen.findByLabelText("开始语音");
        expect(document.documentElement.classList.contains("dark")).toBe(true);
        expect(document.documentElement.classList.contains("theme-newyear")).toBe(true);

        store.set("theme-mode", "light");
        store.set("theme-name", "default");
        await act(async () => {
            window.dispatchEvent(new StorageEvent("storage", { key: "theme-mode" }));
        });
        expect(document.documentElement.classList.contains("dark")).toBe(false);
        expect(document.documentElement.classList.contains("theme-newyear")).toBe(false);
    } finally {
        if (original) Object.defineProperty(window, "localStorage", original);
    }
});

it("should offer clear only while annotations exist and keep the task running", async () => {
    const running = {...active, taskRunning: true, hasAnnotations: true};
    mockInvokeHandler("cua_snapshot", () => running);
    const clear = vi.fn(() => ({...running, seq: 4, hasAnnotations: false}));
    mockInvokeHandler("cua_control", clear);
    render(<CuaBarWindow />);
    fireEvent.click(await screen.findByLabelText("清空标注"));
    await waitFor(() => expect(screen.queryByLabelText("清空标注")).toBeNull());
    expect(clear).toHaveBeenCalledExactlyOnceWith({expected: version, action: "clear_annotations"});
    expect(screen.getByLabelText("暂停任务")).toBeVisible();
});

it("should shine continuously from transcription through work and stop on completion or pause", async () => {
    const {container} = render(<CuaBarWindow />);
    const bar = await screen.findByRole("group");
    const update = (seq: number, patch: object) => act(async () => {
        await emit("cua:state", {...active, voice: true, seq, ...patch});
    });
    await update(4, {transcribing: true});
    const shine = container.querySelector(".cua-bar-shine");
    expect(shine).not.toBeNull();
    expect(container.querySelector(".cua-wave")).toBeNull();
    expect(screen.queryByLabelText("暂停任务")).toBeNull();
    await update(5, {queryRunning: true});
    expect(container.querySelector(".cua-bar-shine")).toBe(shine);
    expect(screen.queryByLabelText("暂停任务")).toBeNull();
    await update(6, {taskRunning: true, voice: false});
    expect(container.querySelector(".cua-bar-shine")).toBe(shine);
    expect(bar).toHaveAttribute("aria-busy", "true");
    await update(7, {taskPaused: true});
    expect(container.querySelector(".cua-bar-shine")).toBeNull();
    await update(8, {taskRunning: true});
    expect(bar).toHaveAttribute("aria-busy", "true");
    await update(9, {notice: "完成"});
    expect(bar).toHaveAttribute("aria-busy", "false");
    expect(container.querySelector(".cua-bar-shine")).toBeNull();
    await update(10, {transcribing: true});
    await update(11, {notice: "语音转写超时"});
    expect(bar).toHaveAttribute("aria-busy", "false");
});

it("should switch one screen at a time without turning off voice or double switching on drop", async () => {
    const state = {...active, voice: true, screenCount: 3};
    mockInvokeHandler("cua_snapshot", () => state);
    const switchScreen = vi.fn(({expected}) => ({
        ...state, seq: expected.scopeEpoch + 3, scopeEpoch: expected.scopeEpoch + 1,
    }));
    mockInvokeHandler("cua_control", switchScreen);
    render(<CuaBarWindow />);
    const button = await screen.findByLabelText("切换屏幕");
    fireEvent.click(button);
    await waitFor(() => expect(switchScreen).toHaveBeenCalledWith({expected: version, action: "next_screen"}));
    await waitFor(() => expect(button).toBeEnabled());
    fireEvent.pointerDown(button, {button: 0, clientX: 60, clientY: 12});
    fireEvent.pointerUp(button, {button: 0, clientX: -980, clientY: 60});
    fireEvent.click(button, {detail: 1});
    await waitFor(() => expect(switchScreen).toHaveBeenCalledTimes(2));
    expect(switchScreen).toHaveBeenLastCalledWith({expected: {...version, scopeEpoch: 2}, action: "move_screen"});
    expect(screen.getByLabelText("结束语音")).toBeVisible();
});

it("should hide screen switching for a single display or window", async () => {
    render(<CuaBarWindow />);
    await screen.findByLabelText("开始语音");
    expect(screen.queryByLabelText("切换屏幕")).toBeNull();
});
