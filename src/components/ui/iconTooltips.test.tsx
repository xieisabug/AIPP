import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Search, X } from "lucide-react";
import ChatUIToolbar from "../ChatUIToolbar";
import CircleButton from "../CircleButton";
import IconButton from "../IconButton";
import { Button } from "./button";
import { installIconTooltips } from "./iconTooltips";

let dispose: () => void;
beforeEach(() => {
    vi.useFakeTimers();
    dispose = installIconTooltips();
});
afterEach(() => {
    dispose();
    vi.useRealTimers();
});

const tooltip = () => screen.queryByRole("tooltip");
const hover = (node: Element) => fireEvent.pointerOver(node, { pointerType: "mouse" });

it("should wait 200ms for the first icon, switch immediately and reset after a pause", () => {
    render(<>
        <ChatUIToolbar layout="inline" searchShortcut="Ctrl + F" onSearch={vi.fn()} onNewConversation={vi.fn()} />
        <IconButton icon={<X />} title="关闭" onClick={vi.fn()} />
        <CircleButton icon={<X />} aria-label="停止" />
    </>);
    const search = screen.getByRole("button", { name: "搜索" });
    const close = screen.getByRole("button", { name: "关闭" });
    const stop = screen.getByRole("button", { name: "停止" });
    hover(search);
    expect(search).toHaveAttribute("title", "");
    vi.advanceTimersByTime(199);
    expect(tooltip()).toBeNull();
    vi.advanceTimersByTime(1);
    expect(tooltip()).toHaveTextContent("搜索（Ctrl + F）");
    expect(search).toHaveAccessibleDescription("搜索（Ctrl + F）");
    fireEvent.pointerOut(search);
    expect(tooltip()).toBeNull();
    expect(search).toHaveAttribute("title", "搜索（Ctrl + F）");
    vi.advanceTimersByTime(299);
    hover(close);
    expect(tooltip()).toHaveTextContent("关闭");
    fireEvent.pointerOut(close);
    vi.advanceTimersByTime(301);
    hover(stop);
    expect(tooltip()).toBeNull();
    vi.advanceTimersByTime(200);
    expect(tooltip()).toHaveTextContent("停止");
});

it("should cancel a flyby and keep the same timer across children of an icon", () => {
    render(<button aria-label="下一处修改" disabled><Search /></button>);
    const button = screen.getByRole("button");
    const svg = button.querySelector("svg")!;
    hover(button);
    vi.advanceTimersByTime(180);
    fireEvent.pointerOut(button);
    vi.advanceTimersByTime(50);
    expect(tooltip()).toBeNull();
    hover(svg);
    vi.advanceTimersByTime(150);
    expect(tooltip()).toBeNull();
    fireEvent.pointerOut(svg, { relatedTarget: button });
    hover(button);
    vi.advanceTimersByTime(50);
    expect(tooltip()).toHaveTextContent("下一处修改");
    fireEvent.keyDown(document, { key: "Escape" });
    expect(tooltip()).toBeNull();
});

it("should handle changing titles and unmounts without restoring stale text", async () => {
    const action = (title: string) => <Button size="icon" title={title}><X /></Button>;
    const { rerender, unmount } = render(action("停止"));
    const button = screen.getByRole("button");
    hover(button);
    vi.advanceTimersByTime(200);
    expect(button).toHaveAccessibleName("停止");
    rerender(action("发送"));
    await vi.advanceTimersByTimeAsync(1);
    expect(tooltip()).toHaveTextContent("发送");
    expect(button).toHaveAttribute("title", "");
    fireEvent.pointerDown(button);
    expect(tooltip()).toBeNull();
    fireEvent.pointerOut(button);
    expect(button).toHaveAttribute("title", "发送");
    hover(button);
    expect(tooltip()).toHaveTextContent("发送");
    unmount();
    await vi.advanceTimersByTimeAsync(1);
    expect(tooltip()).toBeNull();
});

it("should support portal indicators without overriding touch, plain text or rich hints", () => {
    render(<>
        <span title="很长的文件名">文件名</span>
        <button data-slot="hover-card-trigger" aria-label="额度"><Search /></button>
        <button data-slot="tooltip-trigger" aria-label="说明"><Search /></button>
        <span role="img" title="语音合成" aria-label="语音合成"><Search /></span>
    </>, { container: document.body.appendChild(document.createElement("section")) });
    const indicator = screen.getByRole("img");
    for (const target of [screen.getByText("文件名"), ...screen.getAllByRole("button")]) {
        hover(target);
        vi.advanceTimersByTime(300);
        expect(tooltip()).toBeNull();
    }
    fireEvent.pointerOver(indicator, { pointerType: "touch" });
    vi.advanceTimersByTime(300);
    expect(tooltip()).toBeNull();
    expect(indicator.title).toBe("语音合成");
    hover(indicator.querySelector("svg")!);
    vi.advanceTimersByTime(200);
    expect(tooltip()).toHaveTextContent("语音合成");
    dispose();
    expect(indicator.title).toBe("语音合成");
    expect(tooltip()).toBeNull();
});

it("should preserve an explicit title removal even if the pointer leaves before React updates settle", () => {
    const { rerender } = render(<button aria-label="保存" title="保存到本机"><X /></button>);
    const button = screen.getByRole("button");
    hover(button);
    rerender(<button aria-label="保存" title=""><X /></button>);
    fireEvent.pointerOut(button);
    expect(button.title).toBe("");
    vi.advanceTimersByTime(200);
    expect(tooltip()).toBeNull();
});

it("should place an SVG hint beside the icon when the window is only 56px high", () => {
    render(<svg role="img" aria-label="ModelContextProtocol"><path /></svg>);
    const icon = screen.getByRole("img");
    vi.spyOn(icon, "getBoundingClientRect").mockReturnValue(new DOMRect(7, 8, 40, 40));
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 64, 30));
    vi.stubGlobal("innerHeight", 56);
    vi.stubGlobal("innerWidth", 134);
    try {
        hover(icon);
        vi.advanceTimersByTime(200);
        expect(tooltip()).toHaveTextContent("ModelContextProtocol");
        expect(tooltip()?.style.left).toBe("53px");
        expect(tooltip()?.style.top).toBe("13px");
        fireEvent.scroll(document);
        expect(tooltip()).toBeNull();
    } finally {
        vi.unstubAllGlobals();
        vi.restoreAllMocks();
    }
});
