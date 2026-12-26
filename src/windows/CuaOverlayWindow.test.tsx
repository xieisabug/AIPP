import { act, render, screen, waitFor } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { afterEach, expect, it, vi } from "vitest";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import type { Annotation } from "@/components/butler/cua/useCua";
import CuaOverlayWindow, { Ink } from "./CuaOverlayWindow";

vi.mock("@tauri-apps/api/webviewWindow", async () => {
    const {listen} = await import("@tauri-apps/api/event");
    return {getCurrentWebviewWindow: () => ({listen})};
});

const annotation: Annotation = {
    phase:"active", voice:false, conversationId:1, sessionId:"1", sourceId:"local-test",
    seq:10, scopeEpoch:1, turnRev:2, scale:1.5, origin:[-1500,-200],
    primary:{targetId:"schedule",x:-1350,y:-50},caption:"搜索",
    shapes:[
        {targetId:"schedule",kind:"ellipse",rect:[-1380,-80,60,60]},
        {targetId:"recipient",kind:"rect",rect:[-1200,100,120,60]},
        {targetId:"attachment",kind:"rect",rect:[-1200,250,180,60]},
    ],
};

afterEach(() => vi.useRealTimers());

it("should draw three targets with halos relative to the scaled monitor origin", () => {
    const {container} = render(<Ink data={annotation}/>);
    expect(container.querySelectorAll("g")).toHaveLength(3);
    expect(container.querySelectorAll(".cua-halo")).toHaveLength(3);
    expect(container.querySelector("ellipse")).toHaveAttribute("cx","100");
    expect(container.querySelector("ellipse")).toHaveAttribute("rx","26");
    expect(container.querySelector("rect")).toHaveAttribute("x","196");
    expect(container.querySelector(".cua-pointer")).toHaveStyle({transform:"translate(100px, 100px)"});
});

it("should clear animations and discard an old reply after correction", async () => {
    mockInvokeHandler("cua_snapshot", () => annotation);
    const {container} = render(<CuaOverlayWindow />);
    await waitFor(()=>expect(container.querySelectorAll("g")).toHaveLength(3));
    await act(async () => {
        await emit("cua:annotation", {...annotation,seq:12,turnRev:3,primary:null,caption:"",shapes:[]});
        await emit("cua:annotation", {...annotation,seq:11});
    });
    expect(container.querySelector("svg")).toBeNull();
    expect(screen.queryByText("搜索")).toBeNull();
});

it("should show step progress alongside speech until disconnected", async () => {
    const current = {...annotation, sourceName:"示例文档", notice:"第 1 步", message:"继续查找"};
    mockInvokeHandler("cua_snapshot", () => current);
    render(<CuaOverlayWindow />);
    expect(await screen.findByText("第 1 步")).toBeVisible();
    expect(screen.getByText("继续查找")).toBeVisible();
    expect(screen.queryByText(/请确认操作/)).toBeNull();
    await act(async () => {
        await emit("cua:annotation",{...current,seq:11,phase:"disconnected"});
    });
    expect(screen.queryByText("第 1 步")).toBeNull();
    expect(screen.queryByText(/共享中/)).toBeNull();
});

it("should never split a grapheme and stop the old timer on replacement", () => {
    vi.useFakeTimers();
    const {container,rerender} = render(<Ink data={{...annotation,caption:"👩‍💻搜索"}} />);
    const caption = () => container.querySelector(".cua-caption span:last-child")?.textContent;
    expect(caption()).toBe("👩‍💻");
    rerender(<Ink data={{...annotation,turnRev:3,caption:"帮助"}} />);
    act(() => vi.advanceTimersByTime(200));
    expect(caption()).toBe("帮助");
});

it("should keep labels and a single pointer on their own selected monitors", async () => {
    const state:Annotation = {
        ...annotation, origin:[-1500,-200], scale:1.5,
        regions:[[-1500,-200,1500,900],[0,0,1920,1080]],
        shapes:[
            {...annotation.shapes[0],caption:"选择收件人"},
            {...annotation.shapes[1],rect:[150,100,80,40],caption:"添加附件"},
        ],
    };
    mockInvokeHandler("cua_snapshot", () => state);
    const {container} = render(<CuaOverlayWindow/>);
    await screen.findByText("添加附件");
    const regions = container.querySelectorAll(".cua-region");
    expect(regions).toHaveLength(2);
    expect(regions[0]).toHaveTextContent("选择收件人");
    expect(regions[0]).not.toHaveTextContent("添加附件");
    expect(regions[1]).toHaveStyle({left:"1000px"});
    expect(regions[1]).toHaveTextContent("添加附件");
    expect(container.querySelectorAll(".cua-pointer")).toHaveLength(1);
    await act(async () => {await emit("cua:annotation",{...state,seq:11,shapes:[],primary:null});});
    expect(container.querySelectorAll(".cua-labels span")).toHaveLength(0);
});

it("should render action pulse ripple on pointer and hide answer banner on secondary overlays", async () => {
    const pulse: Annotation = {
        ...annotation,
        sourceName: "示例窗口",
        notice: "第 1 步 · 已执行操作",
        message: "正在点击",
        shapes: [],
        caption: "点击 · 搜索",
        actionPulse: true,
        first: false,
    };
    mockInvokeHandler("cua_snapshot", () => pulse);
    const {container} = render(<CuaOverlayWindow />);
    await waitFor(() => expect(container.querySelector(".cua-ripple")).not.toBeNull());
    expect(container.querySelector(".cua-pointer")).not.toBeNull();
    expect(screen.queryByText("正在点击")).toBeNull();
});

it("should keep routine progress in the bar and only show a separate answer when needed", async () => {
    const state: Annotation = {
        ...annotation,
        sourceName: "浏览器",
        progress: "等待页面加载", notice: "等待页面加载",
        taskPaused: true,
        foregroundAllowed: true,
    };
    mockInvokeHandler("cua_snapshot", () => state);
    render(<CuaOverlayWindow />);
    expect(await screen.findByText("共享中 · 浏览器 · 已暂停")).toBeVisible();
    expect(screen.queryByText("等待页面加载")).toBeNull();
    await act(async () => {
        await emit("cua:annotation", {...state, seq: 11, notice: "已完成，共整理三条记录"});
    });
    expect(screen.getByText("已完成，共整理三条记录")).toBeVisible();
});
