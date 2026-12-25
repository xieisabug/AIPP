import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import CuaEntry from "./CuaEntry";

vi.mock("@tauri-apps/api/core", async () => ({...(await import("@/__tests__/mocks/tauri")), isTauri: () => true}));
vi.mock("@tauri-apps/api/webviewWindow", async () => {
    const {listen} = await import("@tauri-apps/api/event");
    return {getCurrentWebviewWindow: () => ({listen})};
});
vi.mock("@/hooks/use-platform", () => ({usePlatform: () => "windows", useIsMobilePlatform: () => false}));

const version = {sessionId:"1",scopeEpoch:1,turnRev:0};
const active = {...version, seq: 3, phase:"active",conversationId:10,voice:false,sourceId:"local-test"};
const sources = [
    {id:"screen", name:"显示器 2", screen:true},
    {id:"window", name:"测试记事本"},
];
const model = { llm_provider_id: 4, code: "MiniCPM-o-5.5", name: "工作账号 / MiniCPM-o-5.5" };
const visionModel = { llm_provider_id: 7, code: "deepseek-vl", name: "DeepSeek / deepseek-vl" };
beforeEach(() => {
    mockInvokeHandler("cua_snapshot", () => ({...active, phase:"idle", seq:0, conversationId:null}));
    mockInvokeHandler("cua_list_sources", () => ({sources:[{id:"local-test",name:"本地测试窗口"}],model:null,visionModel:null}));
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

it("should use the configured duplex model and vision model without asking again", async () => {
    mockInvokeHandler("cua_list_sources", () => ({sources, model, visionModel}));
    const start = vi.fn(() => ({...active, sourceName:"测试记事本", sourceId:"window"}));
    mockInvokeHandler("cua_start",start);
    render(<CuaEntry conversationId={10} />);
    fireEvent.click(screen.getByRole("button",{name:"实时协助"}));
    const source = await screen.findByRole("button",{name:/测试记事本/});
    expect(source).toBeEnabled();
    expect(screen.getByText(/麦克风默认关闭/)).toBeVisible();
    expect(screen.queryByLabelText("实时提供商")).toBeNull();
    expect(screen.getByText(`语音：${model.name}`)).toBeVisible();
    expect(screen.getByText(`视觉：${visionModel.name}`)).toBeVisible();
    expect(start).not.toHaveBeenCalled();
    fireEvent.click(source);
    await waitFor(() => expect(start).toHaveBeenCalledExactlyOnceWith({
        sourceId:"window", conversationId:10, duplexModel:"MiniCPM-o-5.5%%4", visionModel:"deepseek-vl%%7",
    }));
});

it("should bind switching a disconnected source to the previous version and owner", async () => {
    mockInvokeHandler("cua_snapshot", () => ({
        ...active, phase:"disconnected", sourceName:"测试记事本", sourceId:"window",
    }));
    mockInvokeHandler("cua_list_sources", () => ({sources, model, visionModel}));
    const change = vi.fn(() => ({...active, seq:5, sessionId:"2", scopeEpoch:2, sourceId:"screen"}));
    mockInvokeHandler("cua_change_source",change);
    render(<CuaEntry conversationId={10} />);
    fireEvent.click(await screen.findByRole("button",{name:"返回正在进行的协助"}));
    fireEvent.click(await screen.findByText("切换共享范围"));
    fireEvent.click(await screen.findByRole("button",{name:/显示器 2/}));
    await waitFor(() => expect(change).toHaveBeenCalledExactlyOnceWith({
        expected:version, sourceId:"screen", conversationId:10, duplexModel:"MiniCPM-o-5.5%%4", visionModel:"deepseek-vl%%7",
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

it("should keep the original owner after switching contacts and allow ending", async () => {
    mockInvokeHandler("cua_snapshot", () => active);
    const end = vi.fn(() => ({...active,seq:5,phase:"idle"}));
    mockInvokeHandler("cua_end", end);
    render(<CuaEntry conversationId={20} />);
    fireEvent.click(await screen.findByRole("button",{name:"返回正在进行的协助"}));
    expect(await screen.findByText(/由其他私聊发起/)).toBeInTheDocument();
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

it("should share only the checked monitors and anchor the bar to the first choice", async () => {
    const monitors = [1, 2, 3].map(i => ({id: "m" + i, name: "屏幕" + i, screen: true}));
    mockInvokeHandler("cua_list_sources", () => ({sources: [...monitors, sources[1]], model, visionModel}));
    const start = vi.fn(() => ({...active,sourceId:"m3",sourceName:"屏幕3、屏幕1"}));
    mockInvokeHandler("cua_start",start);
    render(<CuaEntry conversationId={10} />);
    fireEvent.click(screen.getByRole("button",{name:"实时协助"}));
    fireEvent.click(await screen.findByText("多选显示器"));
    expect(screen.getByText("请选择显示器")).toBeDisabled();
    expect(screen.queryByText("测试记事本")).toBeNull();
    for (const i of [3,2,1,2]) fireEvent.click(screen.getByLabelText("屏幕" + i));
    expect(start).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("共享选中的 2 块屏幕"));
    await waitFor(() => expect(start).toHaveBeenCalledExactlyOnceWith({
        sourceId:"m3", additionalSourceIds:["m1"], conversationId:10, duplexModel:"MiniCPM-o-5.5%%4", visionModel:"deepseek-vl%%7",
    }));
});
