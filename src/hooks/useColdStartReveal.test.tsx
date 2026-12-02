import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
    ColdStartProvider,
    ColdStartSuspense,
    CURTAIN_FADE_MS,
    ENTRANCE,
    IDLE_WAIT_MS,
    MAX_CURTAIN_HOLD_MS,
    useColdStartHold,
} from "./useColdStartReveal";

function mockReducedMotion(reduced: boolean) {
    Object.defineProperty(window, "matchMedia", {
        writable: true,
        configurable: true,
        value: vi.fn().mockImplementation((query: string) => ({
            matches: query === "(prefers-reduced-motion: reduce)" ? reduced : false,
            media: query,
            onchange: null,
            addListener: vi.fn(),
            removeListener: vi.fn(),
            addEventListener: vi.fn(),
            removeEventListener: vi.fn(),
            dispatchEvent: vi.fn(),
        })),
    });
}

let loader: HTMLDivElement;
let root: HTMLDivElement;
let fade: { onfinish: (() => void) | null };
let animate: ReturnType<typeof vi.fn>;
let contentAnimate: ReturnType<typeof vi.fn>;
let rootAnimate: ReturnType<typeof vi.fn>;

/** 模拟 index.html：#root 后面紧跟启动时的 #loading（转圈和文案包在 .aipp-loading-content 里） */
function mountBootLoader() {
    root = document.createElement("div");
    root.id = "root";
    loader = document.createElement("div");
    loader.id = "loading";
    const content = document.createElement("div");
    content.className = "aipp-loading-content";
    loader.append(content);
    document.body.append(root, loader);
    fade = { onfinish: null };
    animate = vi.fn(() => fade);
    contentAnimate = vi.fn();
    rootAnimate = vi.fn();
    loader.animate = animate as unknown as HTMLElement["animate"];
    content.animate = contentAnimate as unknown as HTMLElement["animate"];
    root.animate = rootAnimate as unknown as HTMLElement["animate"];
}

const composerAnimations = new Map<string, ReturnType<typeof vi.fn>>();
/** 输入框：visible=false 模拟被 hidden 的会话（没有布局盒） */
function Composer({ name, visible }: { name: string; visible: boolean }) {
    return <div data-aipp-slot="chat-input-area" ref={element => {
        if (!element) return;
        const spy = vi.fn();
        composerAnimations.set(name, spy);
        element.animate = spy as unknown as HTMLElement["animate"];
        element.getClientRects = () => (visible ? [{}] : []) as unknown as DOMRectList;
    }} />;
}

let renders = 0;
function SampleWindow({ loading }: { loading: boolean }) {
    renders += 1;
    useColdStartHold(loading);
    return <div data-testid="window">window</div>;
}

const renderInRoot = (ui: React.ReactElement) => render(ui, { container: root });
/** 走完「两帧 + 空闲」的等待 */
const flushFrames = () => act(() => { vi.advanceTimersByTime(IDLE_WAIT_MS + 50); });

describe("ColdStartProvider", () => {
    beforeEach(() => {
        vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "requestAnimationFrame", "cancelAnimationFrame", "requestIdleCallback", "cancelIdleCallback"] });
        mockReducedMotion(false);
        mountBootLoader();
        renders = 0;
    });

    afterEach(() => {
        vi.useRealTimers();
        document.body.innerHTML = "";
        composerAnimations.clear();
    });

    it("plays the entrance in one frame: loader shrinks away, window zooms in, visible composer follows", () => {
        renderInRoot(<ColdStartProvider enabled>
            <SampleWindow loading={false} />
            <Composer name="shown" visible />
            <Composer name="hidden" visible={false} />
        </ColdStartProvider>);
        flushFrames();

        expect(contentAnimate.mock.calls[0][0]).toEqual([{ transform: "scale(1)" }, { transform: `scale(${ENTRANCE.curtain.scale})` }]);
        const [windowFrames, windowTiming] = rootAnimate.mock.calls[0];
        expect(windowFrames[0]).toEqual({ opacity: 0, transform: `translateY(${ENTRANCE.window.offsetY}px) scale(${ENTRANCE.window.scale})` });
        expect(windowFrames[1]).toEqual({ opacity: 1, transform: "none" });
        // 播完自动撤掉样式，不残留 transform
        expect(windowTiming).toMatchObject({ duration: ENTRANCE.window.duration, fill: "backwards" });

        expect(composerAnimations.get("shown")).toHaveBeenCalledTimes(1);
        expect(composerAnimations.get("shown")!.mock.calls[0][1]).toMatchObject({ delay: ENTRANCE.composer.delay });
        expect(composerAnimations.get("hidden")).not.toHaveBeenCalled();
    });

    it("skips the entrance in a pre-created hidden window", () => {
        const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
        renderInRoot(<ColdStartProvider enabled><SampleWindow loading={false} /></ColdStartProvider>);
        flushFrames();
        expect(animate).not.toHaveBeenCalled();
        expect(rootAnimate).not.toHaveBeenCalled();
        expect(loader.isConnected).toBe(false);
        visibility.mockRestore();
    });

    it("keeps the boot loader until every hold is released, then fades only the loader", () => {
        const { rerender } = renderInRoot(<ColdStartProvider enabled><SampleWindow loading /></ColdStartProvider>);
        expect(loader).toHaveAttribute("data-aipp-held");

        flushFrames();
        expect(animate).not.toHaveBeenCalled();

        rerender(<ColdStartProvider enabled><SampleWindow loading={false} /></ColdStartProvider>);
        flushFrames();
        expect(animate).toHaveBeenCalledTimes(1);
        expect(animate.mock.calls[0][0]).toEqual([{ opacity: 1 }, { opacity: 0 }]);
        expect(animate.mock.calls[0][1]).toMatchObject({ duration: CURTAIN_FADE_MS });
        expect(loader.isConnected).toBe(true);

        act(() => fade.onfinish?.());
        expect(loader.isConnected).toBe(false);
    });

    it("does not re-render the window while the loader fades out", () => {
        const { rerender } = renderInRoot(<ColdStartProvider enabled><SampleWindow loading /></ColdStartProvider>);
        rerender(<ColdStartProvider enabled><SampleWindow loading={false} /></ColdStartProvider>);
        const rendersWhenReady = renders;

        flushFrames();
        act(() => fade.onfinish?.());
        act(() => { vi.advanceTimersByTime(CURTAIN_FADE_MS + 200); });
        expect(renders).toBe(rendersWhenReady);
    });

    it("waits for the slowest hold and ignores holds that start after the fade", () => {
        function Pair({ a, b }: { a: boolean; b: boolean }) {
            return <><SampleWindow loading={a} /><SampleWindow loading={b} /></>;
        }
        const { rerender } = renderInRoot(<ColdStartProvider enabled><Pair a b /></ColdStartProvider>);
        rerender(<ColdStartProvider enabled><Pair a={false} b /></ColdStartProvider>);
        flushFrames();
        expect(animate).not.toHaveBeenCalled();

        rerender(<ColdStartProvider enabled><Pair a={false} b={false} /></ColdStartProvider>);
        flushFrames();
        expect(animate).toHaveBeenCalledTimes(1);
        act(() => fade.onfinish?.());

        // 之后切换会话等再次加载：不再挡住界面
        rerender(<ColdStartProvider enabled><Pair a b /></ColdStartProvider>);
        flushFrames();
        expect(animate).toHaveBeenCalledTimes(1);
    });

    it("fades out after the safety timeout when a window never becomes ready", () => {
        renderInRoot(<ColdStartProvider enabled><SampleWindow loading /></ColdStartProvider>);
        act(() => { vi.advanceTimersByTime(MAX_CURTAIN_HOLD_MS); });
        expect(animate).toHaveBeenCalledTimes(1);
        // 后台窗口可能不触发 onfinish：按时兜底卸载
        act(() => { vi.advanceTimersByTime(CURTAIN_FADE_MS + 200); });
        expect(loader.isConnected).toBe(false);
    });

    it("removes the loader without animating when reduced motion is preferred", () => {
        mockReducedMotion(true);
        renderInRoot(<ColdStartProvider enabled><SampleWindow loading={false} /></ColdStartProvider>);
        flushFrames();
        expect(animate).not.toHaveBeenCalled();
        expect(loader.isConnected).toBe(false);
    });

    it("leaves the loader to index.html for windows without a cold-start handoff", () => {
        renderInRoot(<ColdStartProvider enabled={false}><SampleWindow loading /></ColdStartProvider>);
        expect(loader).not.toHaveAttribute("data-aipp-held");
        act(() => { vi.advanceTimersByTime(MAX_CURTAIN_HOLD_MS + 500); });
        expect(animate).not.toHaveBeenCalled();
    });

    it("suppresses the inner Suspense fallback only while the loader is held", () => {
        const never = new Promise<never>(() => {});
        function Suspends(): never { throw never; }
        const { rerender } = renderInRoot(<ColdStartProvider enabled>
            <ColdStartSuspense fallback={<p>inner loading</p>}><Suspends /></ColdStartSuspense>
        </ColdStartProvider>);
        expect(screen.queryByText("inner loading")).toBeNull();

        act(() => { vi.advanceTimersByTime(MAX_CURTAIN_HOLD_MS); });
        act(() => fade.onfinish?.());
        rerender(<ColdStartProvider enabled>
            <ColdStartSuspense fallback={<p>inner loading</p>}><Suspends /></ColdStartSuspense>
        </ColdStartProvider>);
        expect(screen.getByText("inner loading")).toBeInTheDocument();
    });
});
