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
            {targetId:"span", kind:"line", rect:[-100,120,201,1], points:[[-100,120],[100,120]], color:"red", caption:"跨屏"},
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
    expect(container.querySelectorAll('.cua-shapes path[stroke="red"]')).toHaveLength(2);
    expect(screen.getAllByText("跨屏")).toHaveLength(1);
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

it("should show progress and reply bubbles cleanly in the overlay above the toolbar", async () => {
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
    expect(screen.getByText("等待页面加载")).toBeVisible();
    await act(async () => {
        await emit("cua:annotation", {...state, seq: 11, notice: "已完成，共整理三条记录"});
    });
    expect(screen.getByText("已完成，共整理三条记录")).toBeVisible();
});

it("should preserve strokes between turns and render themed and custom shapes at monitor scale", () => {
    const shapes: Annotation["shapes"] = [
        {targetId:"1", kind:"arrow", rect:[-1350,-50,151,1], points:[[-1350,-50],[-1200,-50]], color:"#ef4444"},
        {targetId:"2", kind:"path", rect:[-1350,0,180,90], points:[[-1350,0],[-1260,90],[-1170,0]]},
        {targetId:"3", kind:"polygon", rect:[-1350,-50,150,150], points:[[-1350,-50],[-1200,100],[-1350,100]], fill:"#ffcc00"},
        {targetId:"4", kind:"text", rect:[-1200,100,1,1], text:"自由绘图", size:24},
    ];
    const {container, rerender} = render(<Ink data={{...annotation, shapes:shapes.slice(0,1)}} />);
    const arrow = container.querySelector(".cua-shapes path");
    expect(arrow).toHaveAttribute("stroke", "#ef4444");
    expect(arrow?.getAttribute("d")).toContain("M100,100 L200,100 M");
    rerender(<Ink data={{...annotation, turnRev:3, shapes}} />);
    expect(container.querySelector(".cua-shapes path")).toBe(arrow);
    expect(container.querySelector("path[d*=' Q']:not(.cua-halo)")).toHaveAttribute("stroke", "hsl(var(--primary))");
    expect(container.querySelector("path[d$=' Z']")).toHaveAttribute("fill", "#ffcc00");
    expect(screen.getByText("自由绘图").parentElement).toHaveAttribute("x","200");
    expect(screen.getByText("自由绘图").parentElement).toHaveAttribute("y","200");
    const path = container.querySelector("path[d*=' Q']:not(.cua-halo)");
    const recolored = {...shapes[0], color: "#16a34a"};
    rerender(<Ink data={{...annotation, shapes:[recolored, ...shapes.slice(1)]}} />);
    expect(container.querySelector(".cua-shapes path")).toBe(arrow);
    expect(arrow).toHaveAttribute("stroke", "#16a34a");
    rerender(<Ink data={{...annotation, shapes:shapes.slice(1)}} />);
    expect(arrow).not.toBeInTheDocument();
    expect(container.querySelector("path[d*=' Q']:not(.cua-halo)")).toBe(path);
    expect(screen.getByText("自由绘图")).toBeVisible();
    rerender(<Ink data={{...annotation, shapes:[]}} />);
    expect(container.querySelector(".cua-shapes")).toBeNull();
    expect(container.querySelector(".cua-pointer")).not.toBeNull();
});

it("should animate four edges only for the current microphone and fade after silence", async () => {
    const state = {...annotation, sourceName: "显示器 1", voice: true, shapes: [], primary: null};
    mockInvokeHandler("cua_snapshot", () => state);
    const {container} = render(<CuaOverlayWindow />);
    await screen.findByText(/共享中/);
    const spectrum = container.querySelector(".cua-spectrum")!;
    expect(spectrum.querySelectorAll("rect")).toHaveLength(4);
    const bands = Array(16).fill(0.3);
    const level = (sessionId: string, scopeEpoch: number) => act(async () => {
        await emit("cua:level", {sessionId, scopeEpoch, bands});
    });
    await level("0", 1);
    await level("1", 0);
    expect(spectrum).not.toHaveClass("is-speaking");
    vi.useFakeTimers();
    await level("1", 1);
    expect(spectrum).toHaveClass("is-speaking");
    const path = spectrum.querySelector("path")!;
    const before = path.getAttribute("d")!;
    expect(before.match(/M/g)).toHaveLength(1);
    expect(before.match(/Q/g)).toHaveLength(bands.length);
    expect(before).toMatch(/Z$/);
    bands[3] = 1;
    await level("1", 1);
    expect(path.getAttribute("d")).not.toBe(before);
    act(() => { vi.advanceTimersByTime(180); });
    expect(spectrum).not.toHaveClass("is-speaking");
    await level("1", 1);
    await act(async () => {
        await emit("cua:annotation", {...state, seq: 11, voice: false, taskRunning: true});
    });
    expect(container.querySelector(".cua-spectrum")).toBeNull();
    expect(container.querySelector(".cua-frame-glow")).toHaveClass("is-running");
});

it("should travel between positions and reset when switching displays", () => {
    vi.useFakeTimers();
    const {container, rerender} = render(<Ink data={annotation}/>);
    const dest = {...annotation, primary:{targetId:"action", x:-750, y:100, travelMs:200}};
    rerender(<Ink data={dest}/>);
    const pointer = container.querySelector<HTMLElement>(".cua-pointer")!;
    expect(pointer.dataset.moving).toBe("true");
    act(() => vi.advanceTimersByTime(96));
    const x = parseFloat(pointer.style.transform.slice(10));
    expect(x).toBeGreaterThan(100);
    expect(x).toBeLessThan(500);
    act(() => vi.advanceTimersByTime(150));
    expect(pointer.style.transform).toBe("translate(500px, 200px)");
    expect(pointer.dataset.moving).toBeUndefined();
    rerender(<Ink data={{...annotation,scopeEpoch:2}}/>);
    expect(container.querySelector(".cua-pointer")).toHaveStyle({transform:"translate(100px, 100px)"});
});

it("should discard preview requests from a different display generation", async () => {
    mockInvokeHandler("cua_snapshot", () => annotation);
    const receive = vi.fn();
    mockInvokeHandler("cua_drawing_preview", receive);
    const {container} = render(<CuaOverlayWindow />);
    await waitFor(() => expect(container.querySelector(".cua-shapes")).toBeTruthy());
    await act(async () => {
        await emit("cua:preview", {
            id:"old", sessionId:"1", scopeEpoch:0, x:-1500, y:-200, width:1500, height:900, count:3,
        });
    });
    await waitFor(() => expect(receive.mock.calls[0][0]).toEqual({id:"old",png:""}));
});
