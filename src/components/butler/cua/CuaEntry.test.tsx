import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import type { AppPlatform } from "@/hooks/use-platform";
import CuaEntry from "./CuaEntry";

let currentPlatform: AppPlatform | null = "windows";
let currentIsTauri = true;

vi.mock("@tauri-apps/api/core", async () => ({
    ...(await import("@/__tests__/mocks/tauri")),
    isTauri: () => currentIsTauri,
}));
vi.mock("@tauri-apps/api/webviewWindow", async () => {
    const {listen} = await import("@tauri-apps/api/event");
    return {getCurrentWebviewWindow: () => ({listen})};
});
vi.mock("@/hooks/use-platform", () => ({
    usePlatform: () => currentPlatform,
    useIsMobilePlatform: () => currentPlatform === "android" || currentPlatform === "ios",
}));

const version = {sessionId:"1",scopeEpoch:1,turnRev:0};
const active = {...version, seq: 3, phase:"active",conversationId:10,voice:false,sourceId:"local-test"};
const sources = [
    {id:"screen", name:"显示器 2", screen:true},
    {id:"window", name:"测试记事本"},
];
const model = { llm_provider_id: 4, code: "whisper-1", name: "工作账号 / whisper-1" };
const visionModel = { llm_provider_id: 7, code: "deepseek-vl", name: "DeepSeek / deepseek-vl" };

beforeEach(() => {
    const storage = new Map<string, string>();
    vi.stubGlobal("localStorage", {
        getItem: (key: string) => storage.get(key) ?? null,
        setItem: (key: string, value: string) => storage.set(key, value),
    });
    currentPlatform = "windows";
    currentIsTauri = true;
    mockInvokeHandler("cua_snapshot", () => ({...active, phase:"idle", seq:0, conversationId:null}));
    mockInvokeHandler("cua_list_sources", () => ({sources:[{id:"local-test",name:"本地测试窗口"}],model:null,visionModel:null}));
    mockInvokeHandler("cua_capabilities", () => ({available: false, reason: ""}));
});

afterEach(() => vi.unstubAllGlobals());

it("should stop highlighting on the first click even before sharing starts and across private chats", async () => {
    const hint = '[data-aipp-slot="butler-cua-hint"]';
    const {unmount} = render(<CuaEntry conversationId={10} />);
    const entry = screen.getByRole("button", {name:"实时协助"});
    await waitFor(() => expect(entry.querySelector(hint)).toBeInTheDocument());
    const outline = entry.querySelector("svg > path");
    const strokes = entry.querySelectorAll(`svg > ${hint} > path[stroke-dasharray]`);
    expect(strokes.length).toBeGreaterThan(0);
    for (const stroke of strokes) expect(stroke.getAttribute("d")).toBe(outline?.getAttribute("d"));
    fireEvent.click(entry);
    expect(entry.querySelector(hint)).toBeNull();
    expect(outline).toBeInTheDocument();
    await screen.findByRole("button", {name:/本地测试窗口/});
    unmount();
    await act(async () => { render(<CuaEntry conversationId={20} />); });
    expect(screen.getByTitle("实时协助").querySelector(hint)).toBeNull();
});

it("should keep the entry usable when the hint cannot be saved", async () => {
    vi.stubGlobal("localStorage", {
        getItem: () => { throw new Error("storage disabled"); },
        setItem: () => { throw new Error("storage disabled"); },
    });
    render(<CuaEntry conversationId={10} />);
    const entry = screen.getByRole("button", {name:"实时协助"});
    fireEvent.click(entry);
    expect(await screen.findByRole("button", {name:/本地测试窗口/})).toBeVisible();
});

it.each([10,20])("should start only after choosing the local window in private chat %i", async conversationId => {
    const start = vi.fn(() => ({...active,conversationId}));
    mockInvokeHandler("cua_start", start);
    render(<CuaEntry conversationId={conversationId} />);
    fireEvent.click(screen.getByRole("button",{name:"实时协助"}));
    const source = await screen.findByRole("button",{name:/本地测试窗口/});
    expect(start).not.toHaveBeenCalled();
    fireEvent.click(source);
    await screen.findByRole("button",{name:"返回正在进行的协助"});
    expect(start).toHaveBeenCalledExactlyOnceWith({conversationId,sourceId:"local-test"});
});

it("should disable real sources until the provider has a credential", async () => {
    mockInvokeHandler("cua_list_sources", () => ({sources,model:null,visionModel:null}));
    render(<CuaEntry conversationId={10} />);
    fireEvent.click(screen.getByRole("button",{name:"实时协助"}));
    expect(await screen.findByText("配置语音与视觉模型")).toBeVisible();
    expect(screen.getByRole("button",{name:/显示器 2/})).toBeDisabled();
    expect(screen.getByRole("button",{name:/测试记事本/})).toBeDisabled();
});

it("should disable real sources when vision model is missing", async () => {
    mockInvokeHandler("cua_list_sources", () => ({sources, model, visionModel: null, modelError: "请在设置中选择实时协助视觉模型"}));
    render(<CuaEntry conversationId={10} />);
    fireEvent.click(screen.getByRole("button",{name:"实时协助"}));
    expect(await screen.findByText("配置语音与视觉模型")).toBeVisible();
    expect(screen.getByText("请在设置中选择实时协助视觉模型")).toBeVisible();
    expect(screen.getByRole("button",{name:/显示器 2/})).toBeDisabled();
});

it.each(["windows", "macos"] as const)("should start on the primary monitor with all other monitors available without a picker on %s", async platform => {
    currentPlatform = platform;
    mockInvokeHandler("cua_capabilities", () => ({available:true}));
    const allMonitors = [
        {id:"m1", name:"显示器 1（主屏）", screen:true},
        {id:"m2", name:"显示器 2", screen:true},
        {id:"m3", name:"显示器 3", screen:true},
    ];
    mockInvokeHandler("cua_list_sources", () => ({sources: [...allMonitors, sources[1]], model, visionModel}));
    const start = vi.fn(() => ({...active, sourceName:"显示器 1（主屏）", screenCount:3, sourceId:"m1"}));
    mockInvokeHandler("cua_start", start);
    render(<CuaEntry conversationId={10} />);
    fireEvent.click(await screen.findByRole("button", {name:"实时协助"}));
    await waitFor(() => expect(start).toHaveBeenCalledExactlyOnceWith({
        sourceId:"m1", additionalSourceIds:["m2", "m3"], conversationId:10, duplexModel:"whisper-1%%4", visionModel:"deepseek-vl%%7",
    }));
    expect(screen.queryByText("共享什么？")).toBeNull();
});

it("should bind switching a disconnected source to the previous version and owner", async () => {
    mockInvokeHandler("cua_snapshot", () => ({
        ...active, phase:"disconnected", sourceName:"测试记事本", sourceId:"window",
    }));
    mockInvokeHandler("cua_list_sources", () => ({sources, model, visionModel}));
    const change = vi.fn(() => ({...active, seq:5, sessionId:"2", scopeEpoch:2, sourceId:"screen"}));
    mockInvokeHandler("cua_change_source",change);
    render(<CuaEntry conversationId={10} />);
    const activeEntry = await screen.findByRole("button",{name:"返回正在进行的协助"});
    expect(activeEntry).toHaveTextContent(/^$/);
    fireEvent.click(activeEntry);
    fireEvent.click(await screen.findByText("切换共享范围"));
    fireEvent.click(await screen.findByRole("button",{name:/显示器 2/}));
    await waitFor(() => expect(change).toHaveBeenCalledExactlyOnceWith({
        expected:version, sourceId:"screen", conversationId:10, duplexModel:"whisper-1%%4", visionModel:"deepseek-vl%%7",
    }));
});

it("should retry failed source discovery in place without starting", async () => {
    const load = vi.fn().mockRejectedValueOnce(new Error("读取范围失败"))
        .mockResolvedValueOnce(({sources:[{id:"local-test",name:"本地测试窗口"}],model:null}));
    mockInvokeHandler("cua_list_sources",load);
    render(<CuaEntry conversationId={10} />);
    fireEvent.click(screen.getByRole("button",{name:"实时协助"}));
    expect(await screen.findByRole("alert")).toHaveTextContent("读取范围失败");
    fireEvent.click(screen.getByRole("button",{name:"重试"}));
    expect(await screen.findByRole("button",{name:/本地测试窗口/})).toBeVisible();
    expect(screen.queryByRole("alert")).toBeNull();
});

it("should keep the original owner after switching contacts and show task summary", async () => {
    mockInvokeHandler("cua_snapshot", () => ({
        ...active,
        progress: "正在核对订单",
        stepCount: 9,
        visionCalls: 3,
        foregroundAllowed: true,
    }));
    const end = vi.fn(() => ({...active,seq:5,phase:"idle"}));
    mockInvokeHandler("cua_end", end);
    render(<CuaEntry conversationId={20} />);
    fireEvent.click(await screen.findByRole("button",{name:"返回正在进行的协助"}));
    expect(await screen.findByText(/由其他私聊发起/)).toBeInTheDocument();
    expect(screen.getByText(/正在核对订单 · 已执行 9 步 · 视觉调用 3 次 · 已允许前台输入/)).toBeVisible();
    expect(screen.queryByText("共享什么？")).toBeNull();
    fireEvent.click(screen.getByRole("button",{name:"结束共享"}));
    await waitFor(()=>expect(end).toHaveBeenCalledExactlyOnceWith({expected:version}));
});

it("should close the same session if startup completes after cancellation", async () => {
    let resolve!: (value: typeof active) => void;
    mockInvokeHandler("cua_start", () => new Promise(done => { resolve = done; }));
    const end = vi.fn(() => ({...active,seq:4,phase:"idle"}));
    mockInvokeHandler("cua_end", end);
    render(<CuaEntry conversationId={10} />);
    fireEvent.click(screen.getByRole("button",{name:"实时协助"}));
    fireEvent.click(await screen.findByRole("button",{name:/本地测试窗口/}));
    fireEvent.click(await screen.findByRole("button",{name:"取消"}));
    resolve(active);
    await waitFor(()=>expect(end).toHaveBeenCalledExactlyOnceWith({expected:version}));
});

it.each(["windows", "macos"] as const)("should allow switching monitors via multi-select from an active session on %s", async platform => {
    currentPlatform = platform;
    mockInvokeHandler("cua_capabilities", () => ({available:true}));
    const monitors = [1, 2, 3].map(i => ({id: "m" + i, name: "屏幕" + i, screen: true}));
    mockInvokeHandler("cua_snapshot", () => ({...active, sourceId:"m1", sourceName:"屏幕1"}));
    const choices = [...monitors, sources[1]];
    mockInvokeHandler("cua_list_sources", () => ({sources: choices, model, visionModel}));
    const change = vi.fn(() => ({...active, seq:5, sourceId:"m3", sourceName:"屏幕3、屏幕1"}));
    mockInvokeHandler("cua_change_source", change);
    render(<CuaEntry conversationId={10} />);
    fireEvent.click(await screen.findByRole("button",{name:"返回正在进行的协助"}));
    fireEvent.click(await screen.findByText("切换共享范围"));
    expect(await screen.findByText("窗口或显示器")).toBeVisible();
    expect(screen.getByText("测试记事本")).toBeVisible();
    expect(screen.getByText(/前台操作可能切换窗口并短暂移动鼠标/)).toBeVisible();
    fireEvent.click(screen.getByText("多选显示器"));
    expect(screen.getByText("请选择显示器")).toBeDisabled();
    expect(screen.queryByText("测试记事本")).toBeNull();
    fireEvent.click(screen.getByLabelText("屏幕3"));
    expect(screen.getByText("共享选中的屏幕")).toBeEnabled();
    for (const i of [2,1,2]) fireEvent.click(screen.getByLabelText("屏幕" + i));
    expect(change).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("在选中的 2 块屏幕间切换"));
    await waitFor(() => expect(change).toHaveBeenCalledExactlyOnceWith({
        expected:version, sourceId:"m3", additionalSourceIds:["m1"], conversationId:10, duplexModel:"whisper-1%%4", visionModel:"deepseek-vl%%7",
    }));
});

it.each(["windows", "macos"] as const)("should show a single pause reason without probing capabilities on %s", async platform => {
    currentPlatform = platform;
    const cap = vi.fn();
    const capturePauseReason = "检测到密码输入框，已暂停共享画面";
    mockInvokeHandler("cua_capabilities", cap);
    mockInvokeHandler("cua_snapshot", () => ({...active, sourceId:"m1", sourceName:"屏幕1", taskPaused:true,
        capturePauseReason, progress:capturePauseReason}));
    render(<CuaEntry conversationId={10} />);
    fireEvent.click(await screen.findByRole("button", {name:"返回正在进行的协助"}));
    expect(await screen.findByRole("alert")).toHaveTextContent(capturePauseReason);
    expect(screen.getAllByText(/检测到密码输入框/)).toHaveLength(1);
    expect(cap).not.toHaveBeenCalled();
});

it("should show entry on Linux only after cua_capabilities returns available=true", async () => {
    currentPlatform = "linux";
    const cap = vi.fn(() => ({available: true, reason: ""}));
    mockInvokeHandler("cua_capabilities", cap);
    const {unmount} = render(<CuaEntry conversationId={10} />);
    expect(await screen.findByRole("button", {name: "实时协助"})).toBeVisible();
    expect(cap).toHaveBeenCalledTimes(1);
    expect(cap).toHaveBeenCalledWith(undefined);
    unmount();

    const unavailable = vi.fn(() => ({available: false, reason: "缺少录屏权限"}));
    mockInvokeHandler("cua_capabilities", unavailable);
    render(<CuaEntry conversationId={10} />);
    await waitFor(() => expect(unavailable).toHaveBeenCalledTimes(1));
    expect(screen.queryByRole("button", {name: "实时协助"})).toBeNull();
});

it.each(["android", "ios"] as const)("should hide entry on mobile platform %s without probing cua_capabilities", async platform => {
    currentPlatform = platform;
    const cap = vi.fn(() => ({available: true, reason: ""}));
    const snapshot = vi.fn();
    mockInvokeHandler("cua_capabilities", cap);
    mockInvokeHandler("cua_snapshot", snapshot);
    const {container} = render(<CuaEntry conversationId={10} />);
    expect(container).toBeEmptyDOMElement();
    await new Promise(resolve => setTimeout(resolve, 20));
    expect(cap).not.toHaveBeenCalled();
    expect(snapshot).not.toHaveBeenCalled();
});

it("should start sharing with only a vision model when the previous voice model is unavailable", async () => {
    mockInvokeHandler("cua_list_sources", () => ({sources, model:null, voiceError:"请重新选择语音模型", visionModel}));
    const start = vi.fn(() => active);
    mockInvokeHandler("cua_start", start);
    render(<CuaEntry conversationId={10} />);
    fireEvent.click(screen.getByRole("button",{name:"实时协助"}));
    await waitFor(() => expect(start).toHaveBeenCalledExactlyOnceWith({
        sourceId:"screen", conversationId:10, visionModel:"deepseek-vl%%7",
    }));
});

it.each(["windows", "macos"] as const)("should let the owner disable front keyboard and mouse control from the sharing dialog on %s", async platform => {
    currentPlatform = platform;
    mockInvokeHandler("cua_capabilities", () => ({available:true}));
    const current = {...active, sourceId:"window", sourceName:"示例窗口", foregroundAllowed:true};
    mockInvokeHandler("cua_snapshot", () => current);
    const control = vi.fn(() => ({...current, seq:4, foregroundAllowed:false}));
    mockInvokeHandler("cua_control", control);
    render(<CuaEntry conversationId={10} />);
    fireEvent.click(await screen.findByRole("button", {name:"返回正在进行的协助"}));
    fireEvent.click(await screen.findByRole("button", {name:"停用前台键鼠"}));
    await waitFor(() => expect(control).toHaveBeenCalledExactlyOnceWith({expected:version, action:"revoke_foreground"}));
    expect(await screen.findByRole("button", {name:"启用前台键鼠"})).toBeVisible();
});
